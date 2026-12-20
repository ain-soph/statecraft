"""RFC 0003 contract 2, including the entity bot's mixed-width output."""
import numpy as np
import pytest
import torch

import bounds
import export
import intref as I
import package
from qat.attention import EntityEncoder, MaskedSoftmax


def test_encoder():
    torch.manual_seed(23)
    model = EntityEncoder()
    rows = torch.randint(-15, 16, (4, 260))
    rows[:, -4:] = torch.tensor([[1, 1, 0, 1], [0]*4, [1]*4, [-1, 0, 0, 0]])
    opt = torch.optim.SGD(model.parameters(), lr=.01)
    y = model(rows)
    y[:, :256].square().mean().backward()
    for p in model.parameters():
        assert p.grad is not None and p.grad.isfinite().all()
    opt.step()
    graph, _ = export.export_encoder(model)
    data = package.write_package(graph)
    loaded, _ = package.read_package(data)
    assert loaded.contract == 2 and package.write_package(loaded) == data
    out = loaded.run(rows.numpy())
    np.testing.assert_array_equal(out, model(rows).detach().numpy())
    assert loaded.out_row_bytes() == 288 and not out[1, 256:].any()
    assert set(type(op) for op in loaded.ops) >= set(I.V2_TYPES)
    with pytest.raises(package.PackageError):
        package.read_package(data[:6] + b"\1\0" + data[8:])


def test_full_mask_excludes_max_and_empty_group():
    x = torch.tensor([[127, -128, -128, 5, 4, 3]])
    mask = torch.tensor([[0, -1, 1, 0, 0, 0]])
    layer = MaskedSoftmax(2)
    op = layer.export(0, 1, 2)
    expected = [[0, 16383, 16383, 0, 0, 0]]
    assert layer(x, mask).tolist() == expected
    assert op([x.numpy(), mask.numpy()]).tolist() == expected


@pytest.mark.parametrize("bits,k", [(8, 131071), (16, 511)])
def test_partial_sum_limit(bits, k):
    for n in (k, k+1):
        values = [I.Value(bits, n), I.Value(8, n), I.Value(8, 1)]
        op = I.BatchMatMulOp(0, 1, 2, 1, 1, n, 1, 32768, 15, 8)
        assert bounds.prove_op(I.IntGraph(values, [op], [2], 2), op).ok == (n == k)


def test_reject_malformed_groups_and_indices():
    graph, _ = export.export_encoder(EntityEncoder())
    graph.ops[2].groups = 0
    with pytest.raises(bounds.BoundError):
        package.write_package(graph)
    graph.ops[2].groups = 4
    graph.ops[0].indices[0] = 260
    with pytest.raises(bounds.BoundError):
        package.write_package(graph)
