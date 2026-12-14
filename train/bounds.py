"""Export-time proofs that no integer op of a model overflows (DESIGN v1.1 §4.5 "累加器不溢出", "移位量", "除法").

The proof is over the *input range*, not over sample data: an activation entering a layer can be any value of its
width (int8 / int16, narrow or not), so the bounds hold for every input a bot can send. A layer whose proof fails is
segmented by G0's rule; if that is still not enough, export is refused (BoundError).

Covered now: dot products (W8A8, W8A16, with bias), the requant product and rounding add, shift range, multiplier
range, int32 bias. TODO(G0): bounds of the non-dot-product reductions (norm sums, square sums, softmax exp sums), of
the isqrt iterates and of the normalize numerator, once G0 freezes those ops; segment length and merge.
"""
from __future__ import annotations

import math
from dataclasses import asdict, dataclass
from fractions import Fraction

import numpy as np

import intref
from intref import INT32_MAX, INT64_MAX, SHIFT_MAX, SHIFT_MIN, lim


class BoundError(ValueError):
    """The model cannot be exported under the integer spec (a bound does not hold and cannot be segmented)."""


@dataclass
class LayerProof:
    """One layer's proof record (goes into the package; TODO(G0): record layout)."""
    name: str
    k: int                      # dot product length
    in_bits: int
    act_absmax: int             # largest |activation| of the input width
    dot_bound: int              # max over outputs of sum_k |w[c,k]| * act_absmax + |bias[c]|
    acc_limit: int              # INT32_MAX
    prod_bound: int             # max over outputs of dot_bound * M[c] + 2^(n[c]-1)  (int64 requant step)
    prod_limit: int             # INT64_MAX
    shift_min: int
    shift_max: int
    ok: bool
    reason: str = ""

    def as_dict(self) -> dict:
        return asdict(self)


def act_absmax(bits: int, narrow: bool | None = None) -> int:
    lo, hi = lim(bits, intref.NARROW if narrow is None else narrow)
    return max(-lo, hi)


def dot_bound(w_q: np.ndarray, bias_q: np.ndarray, in_bits: int, narrow: bool | None = None) -> np.ndarray:
    """Per output channel: sum_k |w[c, k]| * A + |bias[c]|, A = largest |activation|. Exact Python ints.

    This is the tightest bound valid for every input of the width; it bounds every partial sum in any order.
    (DESIGN §4.5 states the looser max_c sum|w| * A + max|bias|; any value <= that passes both.)"""
    A = act_absmax(in_bits, narrow)
    w = np.asarray(w_q, dtype=np.int64)
    b = np.asarray(bias_q, dtype=np.int64)
    return np.array([int(np.abs(w[c]).sum()) * A + abs(int(b[c])) for c in range(w.shape[0])], dtype=object)


def max_safe_len(in_bits: int, narrow: bool | None = None, bias_absmax: int = 0) -> int:
    """Longest dot product guaranteed to fit int32 whatever the int8 weights (DESIGN §4.5: about 131,071 for
    W8A8, 511 for W8A16 with the full-range bound 2^14 / 2^22 per term)."""
    A = act_absmax(in_bits, narrow)
    W = act_absmax(8, narrow)
    return (INT32_MAX - bias_absmax) // (A * W)


def prove_linear(name: str, w_q, bias_q, M, n, in_bits: int, narrow: bool | None = None) -> LayerProof:
    """Proof record of one LinearOp; ok=False with a reason when a bound fails (caller decides: segment or refuse)."""
    w = np.asarray(w_q)
    b = np.asarray(bias_q)
    M = np.broadcast_to(np.asarray(M, dtype=np.int64), (w.shape[0],))
    n = np.broadcast_to(np.asarray(n, dtype=np.int64), (w.shape[0],))
    A = act_absmax(in_bits, narrow)
    reasons = []
    wl = lim(8, intref.NARROW if narrow is None else narrow)
    if w.size and (w.min() < wl[0] or w.max() > wl[1]):
        reasons.append(f"weight outside int8 {wl}")
    if b.size and (int(b.min()) < -INT32_MAX - 1 or int(b.max()) > INT32_MAX):
        reasons.append("bias outside int32")
    if (M <= 0).any() or (M > INT32_MAX).any():
        reasons.append("multiplier outside (0, 2^31)")
    if (n < SHIFT_MIN).any() or (n > SHIFT_MAX).any():
        reasons.append(f"shift outside [{SHIFT_MIN}, {SHIFT_MAX}]")
    db = dot_bound(w, b, in_bits, narrow)
    dmax = max(db) if len(db) else 0
    if dmax > INT32_MAX:
        reasons.append(f"accumulator bound {dmax} > {INT32_MAX} (segmenting: TODO(G0))")
    pb = 0
    for c in range(w.shape[0]):
        if SHIFT_MIN <= int(n[c]) <= SHIFT_MAX:
            pb = max(pb, min(int(db[c]), INT32_MAX + 1) * int(M[c]) + (1 << (int(n[c]) - 1)))
    if pb > INT64_MAX:
        reasons.append(f"requant product bound {pb} > int64")
    return LayerProof(name=name, k=int(w.shape[1]), in_bits=in_bits, act_absmax=A, dot_bound=int(dmax),
                      acc_limit=INT32_MAX, prod_bound=int(pb), prod_limit=INT64_MAX,
                      shift_min=int(n.min()) if n.size else 0, shift_max=int(n.max()) if n.size else 0,
                      ok=not reasons, reason="; ".join(reasons))


def prove_graph(graph: "intref.IntGraph", refuse: bool = True) -> list[LayerProof]:
    """Proof records of every op. With `refuse`, raise BoundError on the first failing op (segmenting is TODO(G0),
    so for now a failing dot product is always a refusal)."""
    out = []
    for i, op in enumerate(graph.ops):
        if not isinstance(op, intref.LinearOp):
            raise BoundError(f"op {i} ({type(op).__name__}): no bound rule yet, TODO(G0)")
        p = prove_linear(op.name or f"op{i}", op.w, op.bias, op.M, op.n, op.in_bits)
        out.append(p)
        if refuse and not p.ok:
            raise BoundError(f"{p.name}: {p.reason}")
    return out


# ---------------------------------------------------------------------------------------------------------
# multiplier + shift for a real rescale factor (export side; floats allowed here, exact rationals used)

def quantize_multiplier(real, mbits: int = 31) -> tuple[int, int]:
    """(M, n) with M / 2^n ~= real, 2^(mbits-1) <= M < 2^mbits, n in [SHIFT_MIN, SHIFT_MAX].

    `real` is a float or Fraction (exact: Fraction(float) has no rounding). M = round_half_up(real * 2^n) with n the
    largest shift that keeps M < 2^mbits; relative error <= 2^-mbits. Raises BoundError if n falls outside the shift
    range (rescale factor too large or too small). TODO(G0): mbits and the normalisation follow the requant format."""
    r = Fraction(real)
    if r <= 0:
        raise BoundError(f"rescale factor {float(r)} must be > 0")
    # find e with 2^(mbits-1) <= r * 2^e < 2^mbits
    e = mbits - 1 - (math.floor(math.log2(r.numerator)) - math.floor(math.log2(r.denominator)))
    while r * Fraction(2) ** e >= 2 ** mbits:
        e -= 1
    while r * Fraction(2) ** e < 2 ** (mbits - 1):
        e += 1
    m = math.floor(r * Fraction(2) ** e + Fraction(1, 2))
    if m == 2 ** mbits:                      # rounding carried into the next power of two
        m //= 2
        e -= 1
    if not SHIFT_MIN <= e <= SHIFT_MAX:
        raise BoundError(f"rescale factor {float(r):.3e} needs shift {e} outside [{SHIFT_MIN}, {SHIFT_MAX}]")
    return int(m), int(e)
