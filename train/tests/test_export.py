"""export: QAT model -> integer graph; the integer reference agrees with the fake-quant float graph; over-bound
models are refused; export is deterministic."""
import copy

import numpy as np
import pytest
import torch

import bounds
import export
import intref
from qat import build_mlp, freeze_observers


def trained_mlp(seed=3, hidden=(32, 32), in_dim=16, out_dim=5, steps=30, observer="ema"):
    torch.manual_seed(seed)
    m = build_mlp(in_dim, list(hidden), out_dim, observer=observer)
    opt = torch.optim.AdamW(m.parameters(), lr=1e-2)
    g = torch.Generator().manual_seed(seed)
    for _ in range(steps):
        x = torch.randn(128, in_dim, generator=g)
        loss = (m(x) - x[:, :out_dim]).pow(2).mean()
        opt.zero_grad()
        loss.backward()
        opt.step()
    freeze_observers(m)
    return m.eval()


def edge_rows(in_dim, q=127, n_random=2000, seed=5):
    rng = np.random.Generator(np.random.PCG64(seed))
    rows = [np.zeros(in_dim), np.full(in_dim, q), np.full(in_dim, -q), np.tile([q, -q], in_dim)[:in_dim],
            np.eye(in_dim)[0] * q]
    rows += list(rng.integers(-q, q, (n_random, in_dim), endpoint=True))
    return np.array(rows, dtype=np.int64)


@pytest.mark.parametrize("observer", ["ema", "max", "lsq"])
def test_intref_matches_fakequant_float(observer):
    m = trained_mlp(observer=observer)
    graph, proofs = export.export_sequential(m)
    assert [op.in_bits for op in graph.ops] == [8, 8, 16] and [op.out_bits for op in graph.ops] == [8, 16, 16]
    assert all(p.ok for p in proofs) and graph.ops[0].relu and not graph.ops[-1].relu
    x = edge_rows(16)
    yi = intref.run_rows(graph, x, batch_sizes=[1, 7, 64])
    yf = export.fakequant_int_output(m, x)
    d = np.abs(yi - yf)
    # only the multiplier approximation (relative 2^-31) can move a rounding tie: expect (near-)exact agreement
    assert d.max() <= 1 and (d == 0).mean() >= 0.999


def test_quantize_input_is_the_fake_quant_rounding():
    m = trained_mlp()
    x = torch.randn(50, 16) * 3
    xq = export.quantize_input(m, x)
    assert np.abs(xq).max() <= 127
    s = float(m[0].in_quant.int_scale())
    assert np.array_equal(xq, np.clip(np.floor(x.numpy().astype(np.float64) / np.float32(s) + 0.5), -127, 127))


def test_export_is_deterministic():
    m = trained_mlp()
    g1, p1 = export.export_sequential(m)
    g2, p2 = export.export_sequential(copy.deepcopy(m))
    for a, b in zip(g1.ops, g2.ops):
        for f in ("w", "bias", "M", "n"):
            assert np.array_equal(getattr(a, f), getattr(b, f))
    assert [p.as_dict() for p in p1] == [p.as_dict() for p in p2]


def test_unfrozen_model_refused():
    torch.manual_seed(0)
    m = build_mlp(4, [8], 2)
    m(torch.randn(8, 4))
    with pytest.raises(bounds.BoundError):
        export.export_sequential(m)


def test_over_bound_model_refused():
    # W8A16 output layer with 600 inputs of equal weights: 600 * 127 * 32767 > int32 (DESIGN: W8A16 safe up to ~511)
    torch.manual_seed(0)
    m = build_mlp(8, [600], 2)
    with torch.no_grad():
        m[2].weight.fill_(0.01)
    m(torch.randn(64, 8))
    freeze_observers(m)
    with pytest.raises(bounds.BoundError, match="accumulator bound"):
        export.export_sequential(m)
    graph, proofs = export.export_sequential(m, refuse=False)
    assert proofs[0].ok and not proofs[1].ok


def test_package_format_is_a_g0_stub(tmp_path):
    m = trained_mlp()
    g, p = export.export_sequential(m)
    with pytest.raises(NotImplementedError):
        export.write_package(g, p, str(tmp_path / "x.pkg"))
