"""Export-time (and load-time) proofs that no integer op of a model overflows. Spec: DECISION.md v2 §2.4.

The proofs are over the *input range*, not over sample data: an activation entering an op can be any value of its
dtype, the full range included (`amax-dtype-full`: A_max = 128 for i8, 32768 for i16), so they hold for every
input a bot can send. The exporter and the loader each run them independently (§2.2 "开局校验"); the package
stores the records and the loader requires its own recomputation to be identical.

A proof record is a list of items (key, value, limit): the bound reached by the op's actual parameters and the
width it must fit; every item needs value <= limit. Conditions that are not a numeric bound (D range, ds rule,
canonical (M, n), lut[0] >= 1 ...) go into `reasons`.
"""
from __future__ import annotations

import math
from dataclasses import asdict, dataclass, field
from fractions import Fraction

import numpy as np

import intref as I
from intref import INT32_MAX, SHIFT_MAX, SHIFT_MIN, a_max

U32_MAX = (1 << 32) - 1
I64_MAX = (1 << 63) - 1


class BoundError(ValueError):
    """The model cannot be exported / loaded under the integer spec."""


@dataclass
class OpProof:
    """One op's proof record (serialized into the package, see PACKAGE-LAYOUT-draft.md)."""
    name: str
    kind: str
    tier: str = "-"           # linear: "i32" (fast path) | "segmented" | "refused"
    items: list = field(default_factory=list)      # [(key, value, limit)]
    reasons: list = field(default_factory=list)

    @property
    def ok(self) -> bool:
        return not self.reasons and all(v <= l for _, v, l in self.items)

    @property
    def reason(self) -> str:
        r = list(self.reasons) + [f"{k} = {v} > {l}" for k, v, l in self.items if v > l]
        return "; ".join(r)

    def item(self, key: str) -> int:
        for k, v, _ in self.items:
            if k == key:
                return v
        raise KeyError(key)

    def as_dict(self) -> dict:
        d = asdict(self)
        d["ok"] = self.ok
        return d


def _add(p: OpProof, key: str, value: int, limit: int) -> None:
    p.items.append((key, int(value), int(limit)))


# ---------------------------------------------------------------------------------------------------------
# requant step (§2.4.3)

def mn_reasons(M, n) -> list[str]:
    M = np.atleast_1d(np.asarray(M, dtype=np.int64))
    n = np.atleast_1d(np.asarray(n, dtype=np.int64))
    r = []
    if ((n < SHIFT_MIN) | (n > SHIFT_MAX)).any():
        r.append(f"shift outside [{SHIFT_MIN}, {SHIFT_MAX}]")
    if ((M < I.M_MIN) | (M > I.M_MAX)).any():
        r.append(f"multiplier outside [{I.M_MIN}, {I.M_MAX}]")
    if ((M < I.M_CANON) & (n < SHIFT_MAX)).any():
        r.append("(M, n) not canonical")
    return r


def requant_bound(acc_bound, M, n) -> int:
    """max over channels of acc_bound[c] * M[c] + 2^(n[c]-1): the requant intermediate (< 2^62 required).
    Only meaningful when the (M, n) are in range (else 0; the range reasons reject the op anyway)."""
    ab = np.atleast_1d(np.asarray(acc_bound, dtype=object))
    M = np.atleast_1d(np.asarray(M, dtype=np.int64))
    n = np.atleast_1d(np.asarray(n, dtype=np.int64))
    ab, M, n = np.broadcast_arrays(ab, M, n)
    best = 0
    for a, m, k in zip(ab.ravel(), M.ravel(), n.ravel()):
        if SHIFT_MIN <= int(k) <= SHIFT_MAX and 0 < int(m) <= I.M_MAX:
            best = max(best, int(a) * int(m) + (1 << (int(k) - 1)))
    return best


def prove_requant(p: OpProof, acc_bound, M, n) -> None:
    p.reasons += mn_reasons(M, n)
    _add(p, "requant_max", requant_bound(acc_bound, M, n), I.REQ_LIMIT)


# ---------------------------------------------------------------------------------------------------------
# dot products (§2.4.2 Linear, §2.4.5)

def dot_bound(w_q, bias_q, in_bits: int) -> np.ndarray:
    """Per output channel: sum_k |w[c, k]| * A_max + |bias[c]|. Exact Python ints. Bounds every partial sum of the
    dot product in any order (triangle inequality), so any batching / SIMD / packed dot gives the same bits."""
    A = a_max(in_bits)
    w = np.asarray(w_q, dtype=np.int64)
    b = np.asarray(bias_q, dtype=np.int64)
    return np.array([int(np.abs(w[c]).sum()) * A + abs(int(b[c])) for c in range(w.shape[0])], dtype=object)


def segment_bounds(w_q, in_bits: int, seg_len: int) -> list[int]:
    """Per segment: max over channels of sum_{k in segment} |w[c, k]| * A_max (each must be <= 2^30)."""
    A = a_max(in_bits)
    w = np.abs(np.asarray(w_q, dtype=np.int64))
    return [int(w[:, s:e].sum(axis=1).max()) * A if w.shape[0] else 0 for s, e in I.segments(w.shape[1], seg_len)]


def max_safe_len(in_bits: int, bias_absmax: int = 0) -> int:
    """Longest dot product that fits the i32 fast path whatever the int8 weights (|w| <= 128, |x| <= A_max)."""
    return (INT32_MAX - bias_absmax) // (a_max(in_bits) * 128)


def prove_linear(name: str, w_q, bias_q, M, n, in_bits: int, out_bits: int = 16, seg_len: int | None = None,
                 n_scales: int | None = None) -> OpProof:
    """Three tiers (§3 item 6): "i32" fast path if every channel's sum|w|*A_max + |b| <= 2^31 - 1; else
    "segmented" (K <= 262,144, segments of <= 65,536 (A8) / 256 (A16) items, every segment <= 2^30, exact wide add,
    then the wide requant); else refused.

    seg_len None: the exporter's choice (fast path if it fits, else segment with the longest allowed length).
    seg_len 0 / > 0: check the tier declared in a package. out_bits 32 = i32 head: fast path and one weight scale."""
    w = np.asarray(w_q)
    b = np.asarray(bias_q)
    p = OpProof(name=name, kind="linear")
    if in_bits not in (8, 16):
        p.reasons.append(f"activation width int{in_bits}")
        return p
    if w.ndim != 2 or b.shape != (w.shape[0],):
        p.reasons.append("shape")
        return p
    C, K = w.shape
    if w.size and (int(w.min()) < I.INT8_MIN or int(w.max()) > I.INT8_MAX):
        p.reasons.append("weight outside int8")
    if b.size and (int(b.min()) < I.INT32_MIN or int(b.max()) > INT32_MAX):
        p.reasons.append("bias outside int32")
    _add(p, "k", K, I.K_MAX)
    db = dot_bound(w, b, in_bits)
    dmax = int(max(db)) if C else 0
    fits = dmax <= INT32_MAX
    if seg_len is None:
        seg_len = 0 if fits else I.SEG_MAX[in_bits]
    if seg_len == 0:
        p.tier = "i32"
        _add(p, "dot_max", dmax, INT32_MAX)
    else:
        p.tier = "segmented"
        _add(p, "seg_len", seg_len, I.SEG_MAX[in_bits])
        sb = segment_bounds(w, in_bits, seg_len) if seg_len > 0 else [0]
        _add(p, "seg_count", len(sb), I.K_MAX)
        _add(p, "seg_max", max(sb), I.SEG_LIMIT)
        _add(p, "wide_max", dmax, I64_MAX)      # exact wide add + bias; the requant item below is the real limit
    if out_bits == 32:
        if p.tier != "i32":
            p.reasons.append("i32 head must use the i32 fast path (not segmented)")
        if n_scales is not None and n_scales != 1:
            p.reasons.append(f"i32 head must have one weight scale (has {n_scales})")
        if np.size(M) or np.size(n):
            p.reasons.append("i32 head has no (M, n)")
    elif out_bits in (8, 16):
        Mc = np.broadcast_to(np.asarray(M, dtype=np.int64), (C,))
        nc = np.broadcast_to(np.asarray(n, dtype=np.int64), (C,))
        prove_requant(p, db, Mc, nc)
    else:
        p.reasons.append(f"output int{out_bits}")
    return p


# ---------------------------------------------------------------------------------------------------------
# non-dot reductions (§2.4.2; DECISION §7 Q1b (2))

def prove_mean_sum(p: OpProof, D: int, in_bits: int = 8) -> None:
    """LayerNorm mean: |sum x| <= D * A_max (D <= 4096: <= 2^19), in i32."""
    _add(p, "ln_sum_max", D * a_max(in_bits), INT32_MAX)


def prove_var_sumsq(p: OpProof, D: int, in_bits: int = 8) -> int:
    """LayerNorm square sum: |x - mu| <= 2*A_max - 1 = 255 (x, mu both in [-128, 127]), sum_sq <= D * 255^2
    (<= 266,342,400 < 2^28). Returns the var bound sum_sq / D."""
    dmax = 2 * a_max(in_bits) - 1
    _add(p, "ln_diff_max", dmax, 255)
    _add(p, "ln_sumsq_max", D * dmax * dmax, INT32_MAX)
    return (D * dmax * dmax) // max(D, 1)


def isqrt_trace_max(v_max: int, bits: int = I.ISQRT_BITS) -> tuple[int, int]:
    """Largest intermediate (rem, res + one) of the restoring isqrt over every input 0..v_max, and the largest
    result. Exhaustive (v_max < 2^16)."""
    v = np.arange(0, v_max + 1, dtype=np.int64)
    rem, res = v.copy(), np.zeros_like(v)
    one, top = 1 << (bits - 2), 0
    for _ in range(bits // 2):
        t = res + one
        top = max(top, int(t.max()), int(rem.max()))
        ge = rem >= t
        rem = np.where(ge, rem - t, rem)
        res = np.where(ge, (res >> 1) + one, res >> 1)
        top = max(top, int(res.max()))
        one >>= 2
    return top, int(res.max())


def prove_isqrt(p: OpProof, var_max: int) -> None:
    """sigma = isqrt(var + 1): input <= 65026 (< 2^16), every iterate < 2^16, result in [1, 255]."""
    v = var_max + 1
    _add(p, "isqrt_in_max", v, (1 << I.ISQRT_BITS) - 1)
    if v < 1 << I.ISQRT_BITS:
        top, res = isqrt_trace_max(v)
        _add(p, "isqrt_iter_max", top, (1 << I.ISQRT_BITS) - 1)
        _add(p, "sigma_max", res, 255)


def prove_layernorm(name: str, D: int, gamma, beta, M, n, out_bits: int) -> OpProof:
    p = OpProof(name=name, kind="layernorm")
    if not 1 <= D <= I.NORM_D_MAX:
        p.reasons.append(f"D = {D} outside [1, {I.NORM_D_MAX}]")
    g = np.asarray(gamma, dtype=np.int64)
    be = np.asarray(beta, dtype=np.int64)
    if g.shape != (D,) or be.shape != (D,):
        p.reasons.append("gamma / beta shape")
        return p
    if D and (int(g.min()) < I.INT16_MIN or int(g.max()) > I.INT16_MAX):
        p.reasons.append("gamma outside int16")
    if out_bits not in (8, 16):
        p.reasons.append(f"output int{out_bits}")
    bmax = int(np.abs(be).max()) if D else 0
    gmax = int(np.abs(g).max()) if D else 0
    prove_mean_sum(p, D)
    var_max = prove_var_sumsq(p, D)
    prove_isqrt(p, var_max)
    cg = 255 * gmax
    _add(p, "ln_cg_max", cg, INT32_MAX)               # |c * gamma| <= 255 * 32768 = 8,355,840
    if bmax > I.BETA_MAX:
        p.reasons.append(f"|beta| = {bmax} > 2^30")
    _add(p, "ln_beta_max", bmax, I.BETA_MAX)
    _add(p, "ln_z_max", cg + bmax, INT32_MAX)         # |q| <= |c*gamma| (sigma >= 1): |z| <= 1,082,097,664
    prove_requant(p, cg + bmax, M, n)
    return p


def prove_softmax(name: str, D: int, in_bits: int, ds: int, lut) -> OpProof:
    p = OpProof(name=name, kind="softmax")
    if not 1 <= D <= I.NORM_D_MAX:
        p.reasons.append(f"D = {D} outside [1, {I.NORM_D_MAX}]")
    if in_bits not in (8, 16):
        p.reasons.append(f"input int{in_bits}")
        return p
    if not 0 <= ds <= I.SOFTMAX_DS_MAX[in_bits]:
        p.reasons.append(f"ds = {ds} not allowed for i{in_bits} input (i8: 0, i16: 0..8)")
    lut = np.asarray(lut, dtype=np.int64)
    if lut.shape != (256,):
        p.reasons.append("lut must have 256 entries")
        return p
    if int(lut.min()) < 0 or int(lut.max()) > 65535:
        p.reasons.append("lut entry outside u16")
    if int(lut[0]) < 1:
        p.reasons.append("lut[0] must be >= 1 (positive divisor)")
    emax = int(lut.max())
    _add(p, "sm_diff_max", 2 * a_max(in_bits) - 1, U32_MAX)     # m - x: 255 / 65535
    _add(p, "sm_sum_max", D * emax, INT32_MAX)                  # <= 4096 * 65535 = 268,431,360
    _add(p, "sm_num_max", emax * I.SOFTMAX_ONE, INT32_MAX)      # <= 2,147,385,345 < 2^31
    return p


def prove_masked_sum(name: str, N: int, in_bits: int, M, n, out_bits: int) -> OpProof:
    p = OpProof(name=name, kind="masked_sum")
    if not 1 <= N <= I.MASKED_N_MAX:
        p.reasons.append(f"N = {N} outside [1, {I.MASKED_N_MAX}]")
    if in_bits not in (8, 16):
        p.reasons.append(f"input int{in_bits}")
        return p
    if out_bits not in (8, 16):
        p.reasons.append(f"output int{out_bits}")
    s = N * a_max(in_bits)
    _add(p, "ms_sum_max", s, 1 << 27)                 # i16: 4096 * 32768 = 2^27
    prove_requant(p, s, M, n)
    return p


def prove_resadd(name: str, bits: int) -> OpProof:
    p = OpProof(name=name, kind="resadd")
    if bits not in (8, 16):
        p.reasons.append(f"input int{bits}")
        return p
    _add(p, "ra_sum_max", 2 * a_max(bits), 65536)     # |a + b| <= 65,536 in i32
    return p


def prove_embedding(name: str, table, table_bits: int) -> OpProof:
    p = OpProof(name=name, kind="embedding")
    t = np.asarray(table, dtype=np.int64)
    lo, hi = I.lim(table_bits) if table_bits in (8, 16) else (0, -1)
    if t.ndim != 2 or t.shape[0] < 1 or (t.size and (int(t.min()) < lo or int(t.max()) > hi)):
        p.reasons.append("embedding table")
    return p


def prove_lut(name: str, table) -> OpProof:
    p = OpProof(name=name, kind="lut_i8")
    t = np.asarray(table, dtype=np.int64)
    if t.shape != (256,) or int(t.min()) < I.INT8_MIN or int(t.max()) > I.INT8_MAX:
        p.reasons.append("LUT_i8 table must be 256 x i8")
    return p


# ---------------------------------------------------------------------------------------------------------

def prove_op(graph: "I.IntGraph", op) -> OpProof:
    name = op.name or op.kind
    groups = getattr(op, "groups", 1)
    if isinstance(op, I.BatchMatMulOp):
        p = OpProof(name=name, kind=op.kind)
        dot = op.inner * I.a_max(graph.values[op.a].bits) * 128
        _add(p, "k", op.inner, I.K_MAX)
        _add(p, "dot_max", dot, I.INT32_MAX)
        prove_requant(p, dot, op.M, op.n)
        return p
    if isinstance(op, I.LinearOp):
        return prove_linear(name, op.w, op.bias, op.M, op.n, op.in_bits, op.out_bits, seg_len=op.seg_len,
                            n_scales=int(np.size(op.w_scales)) if op.out_bits == 32 else None)
    if isinstance(op, I.LayerNormOp):
        return prove_layernorm(name, graph.values[op.src].width // groups, op.gamma, op.beta, op.M, op.n, op.out_bits)
    if isinstance(op, I.SoftmaxOp):
        return prove_softmax(name, graph.values[op.src].width // groups, op.in_bits, op.ds, op.lut)
    if isinstance(op, I.MaskedSumOp):
        return prove_masked_sum(name, op.N, op.in_bits, op.M, op.n, op.out_bits)
    if isinstance(op, I.ResAddOp):
        return prove_resadd(name, op.bits)
    if isinstance(op, I.LutOp):
        return prove_lut(name, op.table)
    if isinstance(op, I.EmbeddingOp):
        return prove_embedding(name, op.table, op.table_bits)
    if isinstance(op, (I.ReluOp, I.ConcatOp, I.GatherOp)):
        return OpProof(name=name, kind=op.kind)
    raise BoundError(f"{type(op).__name__}: not in ops-full-v1")


def prove_graph(graph: "I.IntGraph", refuse: bool = True) -> list[OpProof]:
    """Proof record of every op. With `refuse`, raise BoundError on the first failing op."""
    try:
        graph.validate()
    except I.IntSpecError as e:
        raise BoundError(f"graph: {e}") from e
    out = []
    for op in graph.ops:
        p = prove_op(graph, op)
        out.append(p)
        if refuse and not p.ok:
            raise BoundError(f"{p.name}: {p.reason}")
    return out


# ---------------------------------------------------------------------------------------------------------
# multiplier + shift for a real rescale factor (export side; floats allowed here, exact rationals used)

def quantize_multiplier(real) -> tuple[int, int]:
    """Canonical (M, n) with M / 2^n ~= real (`requant-wide-domain`): M in [32768, 65535] and n in [1, 62], or
    n = 62 with M in [1, 32767] for factors below 2^-47. M = round_half_up(real * 2^n); relative error <= 2^-16.
    Raises BoundError if the factor needs n < 1 (>= 2^15 roughly) or rounds to M = 0 at n = 62."""
    r = Fraction(real)
    if r <= 0:
        raise BoundError(f"rescale factor {float(r)} must be > 0")
    e = 15 - (math.floor(math.log2(r.numerator)) - math.floor(math.log2(r.denominator)))
    while r * Fraction(2) ** e >= 2 ** 16:
        e -= 1
    while r * Fraction(2) ** e < 2 ** 15:
        e += 1
    if e > SHIFT_MAX:                         # tiny factor: n = 62 with a small M (the only non-normalised form)
        e = SHIFT_MAX
    m = math.floor(r * Fraction(2) ** e + Fraction(1, 2))
    if m == 2 ** 16:                          # rounding carried into the next power of two
        m //= 2
        e -= 1
    if e < SHIFT_MIN:
        raise BoundError(f"rescale factor {float(r):.3e} needs shift {e} < {SHIFT_MIN}")
    if m < 1:
        raise BoundError(f"rescale factor {float(r):.3e} rounds to M = 0 at n = {SHIFT_MAX}")
    assert not mn_reasons(m, e), (m, e)
    return int(m), int(e)
