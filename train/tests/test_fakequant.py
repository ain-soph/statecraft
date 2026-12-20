"""qat: fake-quant values, STE / LSQ gradients, per-channel weights, observers and freezing."""
import copy

import pytest
import torch

from qat import ActQuant, QLinear, build_mlp, fake_quant, freeze_observers, quant_bias, quant_weight, quantize, \
    round_half_up, set_fake_quant, weight_scale


def test_round_half_up_matches_the_integer_requant():
    t = torch.tensor([0.5, -0.5, 1.5, -1.5, 2.5, -2.5, 0.49, -0.51])
    assert round_half_up(t).tolist() == [1, 0, 2, -1, 3, -2, 0, -1]     # torch.round would give 0, -0, 2, -2, 2, -2


@pytest.mark.parametrize("bits,q", [(8, 127), (16, 32767)])
def test_fake_quant_values_and_clamp(bits, q):
    s = torch.tensor(0.1)
    x = torch.tensor([0.0, 0.05, -0.05, 0.149, 1e6, -1e6, q * 0.1, -q * 0.1])
    y = fake_quant(x, s, bits)
    assert torch.equal(y, quantize(x, s, bits).to(torch.float32) * s)
    assert quantize(x, s, bits).tolist() == [0, 1, 0, 1, q, -q, q, -q]
    with pytest.raises(ValueError):
        fake_quant(x, s, 4)


def test_ste_gradient_is_clipped():
    s = torch.tensor(1.0)
    x = torch.tensor([0.3, -5.0, 126.9, 127.6, -200.0], requires_grad=True)
    fake_quant(x, s, 8).sum().backward()
    assert x.grad.tolist() == [1.0, 1.0, 1.0, 0.0, 0.0]


def test_lsq_scale_gradient():
    s = torch.tensor(0.5, requires_grad=True)
    x = torch.tensor([0.3, 0.74, 1000.0])
    fake_quant(x, s, 8, learn_scale=True).sum().backward()
    v = x / 0.5
    exp = ((torch.floor(v[:2] + 0.5) - v[:2]).sum() + 127) / (3 * 127) ** 0.5
    assert torch.allclose(s.grad, exp)


def test_weight_quant_per_channel():
    w = torch.tensor([[0.5, -1.0, 0.25], [0.0, 0.0, 0.0], [3.0, 1.5, -3.0]])
    q, s = quant_weight(w)
    assert torch.allclose(s, torch.tensor([1.0, 1.0, 3.0]) / 127)
    assert q[0].tolist() == [64, -127, 32] and q[1].tolist() == [0, 0, 0] and q[2].tolist() == [127, 64, -127]
    assert q.dtype == torch.int64 and int(q.abs().max()) <= 127


def test_bias_quant_uses_the_float32_product_scale():
    b = torch.tensor([0.1, -0.1, 5.0])
    s_in, s_w = torch.tensor(0.01), torch.tensor([0.02, 0.02, 0.5])
    q = quant_bias(b, s_in, s_w)
    assert q.tolist() == [500, -500, 1000]


def test_ema_observer_and_freeze():
    a = ActQuant(8, "ema", momentum=0.5).train()
    a(torch.tensor([1.0, -2.0]))
    assert float(a.absmax) == 2.0                                        # first batch initialises
    a(torch.tensor([4.0]))
    assert float(a.absmax) == 3.0                                        # 0.5 * 2 + 0.5 * 4
    a.freeze()
    a(torch.tensor([100.0]))
    assert float(a.absmax) == 3.0
    assert float(a.int_scale()) == pytest.approx(3.0 / 127)


def test_max_observer_and_eval_does_not_observe():
    a = ActQuant(16, "max").train()
    a(torch.tensor([1.0]))
    a(torch.tensor([-3.0]))
    a(torch.tensor([2.0]))
    assert float(a.absmax) == 3.0
    a.eval()
    a(torch.tensor([50.0]))
    assert float(a.absmax) == 3.0


def test_lsq_observer_learns_then_freezes():
    a = ActQuant(8, "lsq").train()
    y = a(torch.tensor([1.0, 0.3, -0.7]))
    assert float(a.int_scale()) == pytest.approx(1.0 / 127, rel=1e-6)
    y.sum().backward()
    assert a.log_scale.grad is not None
    a.freeze()
    assert not a.log_scale.requires_grad


def test_disabled_quantizer_passes_through_but_observes():
    a = ActQuant(8).train()
    a.enabled.fill_(False)
    x = torch.tensor([0.123, -4.0])
    assert torch.equal(a(x), x) and float(a.absmax) == 4.0


def test_scale_stays_float32_in_a_float64_copy():
    m = build_mlp(8, [16], 4)
    m(torch.randn(32, 8))
    freeze_observers(m)
    d = copy.deepcopy(m).double()
    for a, b in zip(m.modules(), d.modules()):
        if isinstance(a, ActQuant):
            assert a.scale().dtype == b.scale().dtype == torch.float32 and torch.equal(a.scale(), b.scale())
        if isinstance(a, QLinear):
            assert torch.equal(weight_scale(a.weight), weight_scale(b.weight))


def test_qlinear_forward_is_the_integer_affine_map():
    torch.manual_seed(0)
    q = QLinear(5, 3, in_bits=8, out_bits=16).train()
    x = torch.randn(64, 5)
    q(x)
    freeze_observers(q)
    q.eval()
    s_in = q.in_quant.int_scale()
    xq = quantize(x, s_in, 8)
    wq, s_w = quant_weight(q.weight)
    bq = quant_bias(q.bias, s_in, s_w)
    acc = xq @ wq.T + bq                                                 # exact integers
    import export
    graph, _ = export.export_sequential(torch.nn.Sequential(q))
    assert torch.equal(acc, xq @ torch.from_numpy(graph.ops[0].w).T + torch.from_numpy(graph.ops[0].bias))
    with torch.no_grad():
        got = q.double()(x.double())
    assert torch.equal(torch.round(got / q.out_quant.int_scale()), torch.from_numpy(graph.run(xq.numpy())))


def test_set_fake_quant_switches_weights_and_activations():
    m = build_mlp(4, [8], 2)
    x = torch.randn(16, 4)
    m(x)
    set_fake_quant(m, False)
    with torch.no_grad():
        ref = torch.nn.functional.linear(torch.relu(torch.nn.functional.linear(x, m[0].weight, m[0].bias)),
                                         m[2].weight, m[2].bias)
        assert torch.allclose(m(x), ref)
    set_fake_quant(m, True)
    with torch.no_grad():
        assert not torch.allclose(m(x), ref)


def test_integer_layers_roundtrip_and_gradients():
    import intref
    import package
    from qat.layers import IntGELU, IntLayerNorm, IntSoftmax
    for layer, bits, out in [(IntGELU(), 8, 8), (IntSoftmax(), 8, 16),
                             (IntSoftmax(1/512, 16, 4), 16, 16), (IntLayerNorm(16), 8, 8)]:
        x = torch.arange(-128., 128.).reshape(16, 16).requires_grad_()
        g = intref.chain([layer.integer_op()], bits, 16)
        g.values[-1].bits = out
        restored, _ = package.read_package(package.write_package(g))
        y = layer(x)
        assert torch.equal(y, torch.from_numpy(restored.run(x.detach().long().numpy())))
        y[:, 0].sum().backward()
        for t in [x, *layer.parameters()]:
            assert torch.isfinite(t.grad).all() and t.grad.abs().sum() > 0
