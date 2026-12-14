"""Exporter: QAT model -> integer graph (+ proof records) -> model package (DESIGN v1.1 §4.4 point 4, §2.3).

P0 state: builds the in-memory intref.IntGraph from a QLinear/ReLU stack, computes per-channel requant multipliers
and shifts from exact rationals of the float32 scales training used, int32 biases, and the bound proof; refuses
(BoundError) when a proof fails. TODO(G0): the package file format, header fields, sha256 scope, lookup-table
generation for the nonlinear ops, segmenting of over-long dot products.
"""
from __future__ import annotations

import copy
from fractions import Fraction

import numpy as np
import torch
import torch.nn as nn

import bounds
import intref
from qat.fakequant import quant_bias, quant_weight
from qat.layers import QLinear


def _frac(t: torch.Tensor) -> Fraction:
    return Fraction(float(t.detach().to(torch.float32).item()))


def export_sequential(model: nn.Sequential, refuse: bool = True) -> tuple[intref.IntGraph, list[bounds.LayerProof]]:
    """QLinear [ReLU] QLinear [ReLU] ... QLinear(out_bits=...) -> IntGraph. Activation quantizers must be frozen
    (their scales are what the package fixes)."""
    mods = list(model)
    qls = [i for i, m in enumerate(mods) if isinstance(m, QLinear)]
    if not qls or qls[0] != 0:
        raise bounds.BoundError("model must start with a QLinear")
    for i, m in enumerate(mods):
        if not isinstance(m, (QLinear, nn.ReLU)):
            raise NotImplementedError(f"layer {i} {type(m).__name__}: no integer op yet (TODO(G0))")
        if isinstance(m, nn.ReLU) and (i == 0 or not isinstance(mods[i - 1], QLinear)):
            raise bounds.BoundError(f"layer {i}: ReLU must follow a QLinear")
    for i in qls:
        q = mods[i]
        for aq in (q.in_quant, q.out_quant):
            if aq is not None and not (bool(aq.frozen) and bool(aq.initialized)):
                raise bounds.BoundError(f"layer {i}: activation quantizer not frozen/initialised")
    last = mods[qls[-1]]
    if last.out_quant is None:
        raise bounds.BoundError("last QLinear needs out_bits (its requant target)")

    ops = []
    for j, i in enumerate(qls):
        q: QLinear = mods[i]
        s_in = q.in_quant.int_scale()
        nxt = mods[qls[j + 1]].in_quant if j + 1 < len(qls) else q.out_quant
        s_out = nxt.int_scale()
        w_q, s_w = quant_weight(q.weight)
        b = q.bias if q.bias is not None else torch.zeros(q.out_features)
        b_q = quant_bias(b, s_in, s_w)
        M = np.zeros(q.out_features, dtype=np.int64)
        n = np.zeros(q.out_features, dtype=np.int64)
        fin, fout = _frac(s_in), _frac(s_out)
        for c in range(q.out_features):
            M[c], n[c] = bounds.quantize_multiplier(fin * _frac(s_w[c]) / fout)
        relu = i + 1 < len(mods) and isinstance(mods[i + 1], nn.ReLU)
        ops.append(intref.LinearOp(w=w_q.numpy().astype(np.int64), bias=b_q.numpy().astype(np.int64), M=M, n=n,
                                   in_bits=q.in_bits, out_bits=nxt.bits, relu=relu, name=f"linear{j}"))
    graph = intref.IntGraph(ops=ops, in_bits=mods[0].in_bits, in_scale=float(mods[0].in_quant.int_scale()),
                            out_scale=float(last.out_quant.int_scale()))
    proofs = bounds.prove_graph(graph, refuse=refuse)
    return graph, proofs


def quantize_input(model: nn.Sequential, x: torch.Tensor) -> np.ndarray:
    """Float features -> the integer rows the bot would send (same rounding as the fake-quant graph).
    In production this runs in `core` (Rust, integer features); here for tests and the export check."""
    from qat.fakequant import quantize
    first = list(model)[0]
    return quantize(x.to(torch.float32), first.in_quant.int_scale(), first.in_bits).numpy().astype(np.int64)


def fakequant_int_output(model: nn.Sequential, x_q: np.ndarray, dtype=torch.float64) -> np.ndarray:
    """The fake-quant float model's output on integer rows, as the integers of its output quantizer.
    Runs a copy in `dtype` (float64 by default: float32 sums of long dot products are not exact, and a rounding
    difference there would be the float graph's error, not the integer path's). Scales stay the float32 values."""
    m = copy.deepcopy(model).to(dtype).eval()
    mods = list(m)
    s_in = mods[0].in_quant.int_scale().to(dtype)
    last = [q for q in mods if isinstance(q, QLinear)][-1]
    with torch.no_grad():
        y = m(torch.from_numpy(x_q).to(dtype) * s_in)
    s_out = last.out_quant.int_scale().to(dtype)
    return torch.round(y / s_out).to(torch.int64).numpy()


def write_package(graph: intref.IntGraph, proofs: list[bounds.LayerProof], path: str) -> str:
    """TODO(G0): model package file format (header, shapes, scales, proof records, tables), size cap, sha256 scope."""
    raise NotImplementedError("TODO(G0): model package format not frozen")
