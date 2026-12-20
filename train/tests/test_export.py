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
    lin = [op for op in graph.ops if isinstance(op, intref.LinearOp)]
    assert [op.in_bits for op in lin] == [8, 8, 16] and [op.out_bits for op in lin] == [8, 16, 16]
    assert [op.kind for op in graph.ops] == ["linear", "relu", "linear", "relu", "linear"]
    assert all(p.ok for p in proofs) and all(p.tier == "i32" for p in proofs if p.kind == "linear")
    x = edge_rows(16)
    intref.check_batch_invariance(graph, x, [1, 7, 64])
    np.testing.assert_array_equal(export.fakequant_int_output(m, x), graph.run(x))
    for r in export.layer_agreement(m, graph, x):
        assert r["max_lsb"] == 0 and r["equal_frac"] == 1, r


def test_full_range_input_row_is_accepted():
    # amax-dtype-full: the all -128 row is a legal input (the old NARROW check refused it)
    m = trained_mlp()
    graph, _ = export.export_sequential(m)
    y = graph.run(np.full((1, 16), -128))
    assert y.shape == (1, 5) and np.abs(y).max() <= 32767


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
            if hasattr(a, f):
                assert np.array_equal(getattr(a, f), getattr(b, f))
    assert [p.as_dict() for p in p1] == [p.as_dict() for p in p2]
    assert export.write_package(g1) == export.write_package(g2)


def test_unfrozen_model_refused():
    torch.manual_seed(0)
    m = build_mlp(4, [8], 2)
    m(torch.randn(8, 4))
    with pytest.raises(bounds.BoundError):
        export.export_sequential(m)


def test_long_w8a16_layer_is_segmented():
    # W8A16 output layer with 600 inputs of equal weights: 600 * 127 * 32768 > int32 -> segmented (acc-segmented)
    torch.manual_seed(0)
    m = build_mlp(8, [600], 2)
    with torch.no_grad():
        m[2].weight.fill_(0.01)
    m(torch.randn(64, 8))
    freeze_observers(m)
    graph, proofs = export.export_sequential(m)
    lin = [p for p in proofs if p.kind == "linear"]
    assert [p.tier for p in lin] == ["i32", "segmented"]
    assert graph.ops[-1].seg_len == 256 and lin[1].item("seg_count") == 3
    x = edge_rows(8)
    np.testing.assert_array_equal(export.fakequant_int_output(m, x), graph.run(x))
    for r in export.layer_agreement(m, graph, x):
        assert r["max_lsb"] == 0 and r["equal_frac"] == 1, r


def test_package_round_trip(tmp_path):
    import package
    m = trained_mlp()
    g, p = export.export_sequential(m)
    h = export.write_package(g, str(tmp_path / "x.scim"))
    data = (tmp_path / "x.scim").read_bytes()
    assert len(h) == 64 and package.MAGIC == data[:4]
    g2, p2 = package.read_package(data)
    x = edge_rows(16, n_random=200)
    assert np.array_equal(g.run(x), g2.run(x))
    assert [q.items for q in p] == [q.items for q in p2]


def test_compare_raw():
    from compare import compare
    assert compare(b'abc', b'abc', 8) is None
    assert compare(bytes(4), bytes(2) + b'\xff\xff', 16) == 'element 1: expected 0, got -1'
    assert compare(bytes(4), b'', 32) == 'element 0: expected 0, got EOF'
    with pytest.raises(ValueError):
        compare(b'a', b'a', 16)
