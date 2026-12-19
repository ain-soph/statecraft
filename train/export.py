"""Exporter: QAT model -> integer graph (+ proof records) -> model package (DESIGN v1.1 §4.4 point 4, §2.3;
DECISION.md v2 §2.2, §2.4).

Builds the intref.IntGraph from a QLinear/ReLU stack: per-channel canonical (M, n) (`requant-wide-domain`) from exact
rationals of the float32 scales training used, int32 biases, a segmented layer where the i32 fast path does not fit
(`acc-segmented`), and the bound proofs; refuses (BoundError) when a proof fails. `write_package` writes the draft
byte layout (package.py, PACKAGE-LAYOUT-draft.md). The T18 suite: `python3 export.py --suite t18 --seed S --rows N
--out DIR` (t18.py).
"""
from __future__ import annotations

import argparse
import copy
import sys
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


def export_sequential(model: nn.Sequential, refuse: bool = True) -> tuple[intref.IntGraph, list[bounds.OpProof]]:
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
        w_np = w_q.numpy().astype(np.int64)
        b_np = b_q.numpy().astype(np.int64)
        tier = bounds.prove_linear("probe", w_np, b_np, M, n, q.in_bits, nxt.bits)       # exporter picks the tier
        seg = 0 if tier.tier == "i32" else intref.SEG_MAX[q.in_bits]
        ops.append(intref.LinearOp(0, 0, w=w_np, bias=b_np, M=M, n=n, in_bits=q.in_bits, out_bits=nxt.bits,
                                   seg_len=seg, w_scales=s_w.detach().numpy().astype(np.float32).ravel(),
                                   name=f"linear{j}"))
        if relu:
            ops.append(intref.ReluOp(0, 0, name=f"relu{j}"))
    graph = intref.chain(ops, mods[0].in_bits, mods[0].in_features, float(mods[0].in_quant.int_scale()))
    graph.values[-1].scale = float(last.out_quant.int_scale())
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


def layer_agreement(model: nn.Sequential, graph: intref.IntGraph, x_q: np.ndarray) -> list[dict]:
    """Teacher-forced check of every exported Linear: on the integer path's own input to the layer, compare its
    requant output with the exact real rescale of the same accumulator, floor(acc * s_in * s_w / s_out + 1/2)
    clamped to +-QMAX (exact rationals of the float32 scales). Only the canonical (M, n) approximation (relative
    <= 2^-16) can differ, by at most 1 LSB. End-to-end comparisons against the float graph also see those 1-LSB
    flips amplified by later layers; QAT has to model M / 2^n to remove them (Q1b QAT layers)."""
    from qat.fakequant import QMAX, quant_weight
    mods = list(model)
    qls = [i for i, m in enumerate(mods) if isinstance(m, QLinear)]
    lin = [op for op in graph.ops if isinstance(op, intref.LinearOp)]
    vals = graph.run_values(x_q)
    out = []
    for j, (i, op) in enumerate(zip(qls, lin)):
        q = mods[i]
        nxt = mods[qls[j + 1]].in_quant if j + 1 < len(qls) else q.out_quant
        _, s_w = quant_weight(q.weight)
        fin, fout = _frac(q.in_quant.int_scale()), _frac(nxt.int_scale())
        x = vals[op.src]
        acc = (intref.linear_segmented(x, op.w, op.bias, op.in_bits, op.seg_len) if op.seg_len
               else intref.linear(x, op.w, op.bias, op.in_bits))
        Q = QMAX[op.out_bits]
        exp = np.empty_like(acc)
        for c in range(acc.shape[1]):
            r = fin * _frac(s_w[c]) / fout
            num, den = r.numerator, r.denominator
            col = [(2 * int(a) * num + den) // (2 * den) for a in acc[:, c]]      # floor(a*r + 1/2), exact
            exp[:, c] = np.clip(np.array(col, dtype=object), -Q, Q).astype(np.int64)
        d = np.abs(vals[op.dst] - exp)
        out.append({"layer": op.name, "max_lsb": int(d.max()), "equal_frac": float((d == 0).mean())})
    return out


def write_package(graph: intref.IntGraph, path: str | None = None) -> str:
    """Write the package (draft layout, package.py); recomputes the proofs and refuses (BoundError) on any failure.
    Returns the sha256 of the file (the identity launch / room settings / replays bind to, §2.2)."""
    import hashlib

    import package
    return hashlib.sha256(package.write_package(graph, path)).hexdigest()


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="exporter (T18 suite)")
    ap.add_argument("--suite", required=True, choices=["t18"])
    ap.add_argument("--seed", type=int, default=20261214)
    ap.add_argument("--rows", type=int, default=10000)
    ap.add_argument("--out", required=True)
    a = ap.parse_args(argv)
    import t18
    t18.export_suite(a.out, a.seed, a.rows, log=lambda m: print(m, file=sys.stderr))
    return 0


if __name__ == "__main__":
    sys.exit(main())
