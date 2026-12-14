"""Integer reference implementation: the "standard answer" of the integer inference spec.

DESIGN v1.1 §4.5 (integer spec table), §2.10 (why bit-exactness holds), §2.3 (training/export package);
P0-TASKS Q1. Every backend (CPU, wasm, Metal, CUDA, WebGPU) is compared against this module byte for byte.

Rules of this module
- Integers only. Values are numpy int64 arrays (or Python ints); nothing on the inference path is a float.
- Every operand and every intermediate is checked against the width the spec gives it *before* numpy could
  wrap it (numpy int64 arithmetic wraps silently). A violation raises IntRangeError / IntSpecError: in a
  valid model package the export-time proof (bounds.py) rules all of them out, so hitting one is a bug in the
  package or the proof, never something a backend is allowed to "handle".
- Division and shifts are written out explicitly. numpy's `//` floors, Rust / WGSL / MSL / CUDA truncate toward
  zero; this module never relies on either for a possibly negative operand.
- Items G0 has not frozen are parameters or stubs marked TODO(G0). The defaults follow the DESIGN draft
  (底稿) column of §4.5.
"""
from __future__ import annotations

from dataclasses import dataclass, field
from typing import Sequence

import numpy as np

# ---------------------------------------------------------------------------------------------------------
# widths and constants

INT8_MIN, INT8_MAX = -(1 << 7), (1 << 7) - 1
INT16_MIN, INT16_MAX = -(1 << 15), (1 << 15) - 1
INT32_MIN, INT32_MAX = -(1 << 31), (1 << 31) - 1
INT64_MIN, INT64_MAX = -(1 << 63), (1 << 63) - 1

# Shift amounts allowed in a package (DESIGN §4.5 "移位量": checked at load time, n in [1, 62]).
# TODO(G0): the range follows the requant format G0 picks (int64 semantics vs gemmlowp-style high-mul).
SHIFT_MIN, SHIFT_MAX = 1, 62

# Division rounding (DESIGN §4.5 "除法"): the draft is truncation toward zero; G0 picks trunc or floor, one
# rounding for the whole spec. TODO(G0)
DIV_MODE = "trunc"

# Saturation range of int8/int16 activations. True = symmetric narrow range [-(2^(b-1)-1), 2^(b-1)-1]
# (-127..127, -32767..32767), the range the fake-quant layers train with; False = full two's complement range.
# TODO(G0): DESIGN §4.5 only says "symmetric, zero point 0" and "clamp to int8 or int16".
NARROW = True

# int32 accumulator of the dot product (DESIGN §4.5 "主体层", "累加器不溢出").
ACC_BITS = 32


class IntSpecError(ValueError):
    """An input that the integer spec does not define (divisor <= 0, shift out of range, unknown width...)."""


class IntRangeError(IntSpecError):
    """A value outside the width the spec gives it (would overflow / wrap on some backend)."""


def lim(bits: int, narrow: bool = False) -> tuple[int, int]:
    """Inclusive range of a signed `bits`-bit integer; `narrow` drops the most negative value."""
    if not 2 <= bits <= 64:
        raise IntSpecError(f"unsupported width {bits}")
    lo, hi = -(1 << (bits - 1)), (1 << (bits - 1)) - 1
    return (lo + 1, hi) if narrow else (lo, hi)


def as_i64(x, bits: int = 64, what: str = "value", narrow: bool = False) -> np.ndarray:
    """Copy `x` (integer array or int) into an int64 ndarray after checking every element fits `bits`.

    Rejects floats and bools so that no float ever enters the reference path by accident."""
    if isinstance(x, (bool, np.bool_)):
        raise IntSpecError(f"{what}: bool is not an integer operand")
    if isinstance(x, (int, np.integer)):
        lo, hi = lim(bits, narrow)
        if not lo <= int(x) <= hi:
            raise IntRangeError(f"{what}={int(x)} outside int{bits} [{lo}, {hi}]")
        return np.asarray(int(x), dtype=np.int64)
    a = np.asarray(x)
    if a.dtype.kind not in "iu":
        raise IntSpecError(f"{what}: dtype {a.dtype} is not an integer type")
    if a.dtype.kind == "u" and a.dtype.itemsize == 8 and a.size and int(a.max()) > INT64_MAX:
        raise IntRangeError(f"{what}: uint64 value above int64")
    a = a.astype(np.int64, copy=True)
    check_range(a, bits, what, narrow)
    return a


def check_range(a, bits: int, what: str = "value", narrow: bool = False) -> None:
    """Raise IntRangeError at the first element of `a` outside signed `bits` (row-major order)."""
    lo, hi = lim(bits, narrow)
    a = np.asarray(a)
    if a.size == 0:
        return
    bad = (a < lo) | (a > hi)
    if bad.any():
        i = np.unravel_index(int(np.argmax(bad)), a.shape) if a.ndim else ()
        raise IntRangeError(f"{what}: element {tuple(int(j) for j in i)} = {int(a[i])} outside int{bits} [{lo}, {hi}]")


# ---------------------------------------------------------------------------------------------------------
# division (DESIGN §4.5 "除法")

def div_trunc(a, b, bits: int = 32) -> np.ndarray:
    """a / b rounded toward zero, b > 0. Negative numerators: |a| // b with the sign put back, which equals the
    native signed truncating division of Rust / WGSL / MSL / CUDA without depending on it. `bits` is the width of
    both operands; INT64_MIN is rejected (its absolute value does not exist in int64)."""
    a = as_i64(a, bits, "dividend")
    if (a == INT64_MIN).any():
        raise IntRangeError("dividend INT64_MIN has no int64 absolute value")
    b = as_i64(b, bits, "divisor")
    if (b <= 0).any():
        raise IntSpecError("divisor must be > 0 (proved at export, DESIGN §4.5)")
    q = np.abs(a) // b            # both operands non-negative here: floor == trunc
    return np.where(a < 0, -q, q)


def div_floor(a, b, bits: int = 32) -> np.ndarray:
    """a / b rounded toward minus infinity, b > 0 (the alternative G0 may pick): spelled out, not numpy's `//`."""
    a = as_i64(a, bits, "dividend")
    if (a == INT64_MIN).any():
        raise IntRangeError("dividend INT64_MIN has no int64 absolute value")
    b = as_i64(b, bits, "divisor")
    if (b <= 0).any():
        raise IntSpecError("divisor must be > 0 (proved at export, DESIGN §4.5)")
    q = np.abs(a) // b
    r = np.abs(a) - q * b
    return np.where(a < 0, -q - (r != 0), q)


def div(a, b, bits: int = 32) -> np.ndarray:
    """The spec's one division (DIV_MODE). TODO(G0): trunc or floor."""
    if DIV_MODE == "trunc":
        return div_trunc(a, b, bits)
    if DIV_MODE == "floor":
        return div_floor(a, b, bits)
    raise IntSpecError(f"unknown DIV_MODE {DIV_MODE!r}")


# ---------------------------------------------------------------------------------------------------------
# shifts, requant, saturation (DESIGN §4.5 "再缩放", "移位量")

def check_shift(n) -> np.ndarray:
    n = as_i64(n, 64, "shift")
    if ((n < SHIFT_MIN) | (n > SHIFT_MAX)).any():
        bad = n[(n < SHIFT_MIN) | (n > SHIFT_MAX)] if n.ndim else n
        raise IntSpecError(f"shift amount {int(np.ravel(bad)[0])} outside [{SHIFT_MIN}, {SHIFT_MAX}]")
    return n


def round_shift(x, n) -> np.ndarray:
    """Draft rounding right shift: (x + 2^(n-1)) >> n with an arithmetic (flooring) shift, the same formula for
    negative x: round half toward +infinity. `x` is an int64 value; the proof must keep x + 2^(n-1) inside int64.
    `n` broadcasts against `x` (per-channel shifts). TODO(G0): the rounding formula is frozen by G0."""
    x = as_i64(x, 64, "round_shift input")
    n = check_shift(n)
    half = np.left_shift(np.int64(1), n - 1)
    if (x > INT64_MAX - half).any():
        raise IntRangeError("round_shift: x + 2^(n-1) overflows int64")
    s = x + half
    # arithmetic right shift == floor(s / 2^n); written as such so it does not depend on numpy's >> semantics
    p = np.left_shift(np.int64(1), n)
    q = np.abs(s) // p
    r = np.abs(s) - q * p
    return np.where(s < 0, -q - (r != 0), q)


def saturate(x, bits: int, narrow: bool | None = None) -> np.ndarray:
    """Clamp to the activation range of `bits` (8 or 16). One elementwise clamp at the end of an op: never a
    saturating add inside a reduction (DESIGN §4.5 "禁止")."""
    if bits not in (8, 16, 32):
        raise IntSpecError(f"saturate to int{bits} is not in the spec")
    lo, hi = lim(bits, NARROW if narrow is None else narrow)
    x = as_i64(x, 64, "saturate input")
    return np.clip(x, lo, hi)


def requant(acc, M, n, out_bits: int, narrow: bool | None = None) -> np.ndarray:
    """y = saturate(round_shift(acc * M, n), out_bits) (DESIGN §4.5 "再缩放", draft = int64 semantics).

    acc: int32 accumulators [..., C]; M: int32 multiplier, 0 < M, scalar or per output channel [C];
    n: shift, scalar or [C]. The product is formed in int64 (|acc * M| < 2^62)."""
    acc = as_i64(acc, ACC_BITS, "accumulator")
    M = as_i64(M, 32, "multiplier")
    if (M <= 0).any():
        raise IntSpecError("requant multiplier must be > 0")
    prod = acc * M                              # |acc| <= 2^31, M <= 2^31 - 1: |prod| < 2^62, no int64 wrap
    return saturate(round_shift(prod, n), out_bits, narrow)


def requant_gemmlowp(acc, M, n, out_bits: int):
    """gemmlowp-style requant (saturating rounding doubling high multiply + rounding divide by power of two), the
    32-bit-only alternative for backends without 64-bit integers (WGSL). TODO(G0): only if G0 picks this format;
    the exact high-mul rounding and nudge are G0's to write down."""
    raise NotImplementedError("TODO(G0): requant format (int64 semantics vs gemmlowp high-mul) not frozen")


def relu(x) -> np.ndarray:
    return np.maximum(as_i64(x, 64, "relu input"), 0)


# ---------------------------------------------------------------------------------------------------------
# integer dot products (DESIGN §4.5 "主体层", "精度敏感层", "累加器不溢出", "过长的点积")

def linear(x, w, bias, in_bits: int, acc_bits: int = ACC_BITS, narrow: bool | None = None) -> np.ndarray:
    """acc[b, c] = sum_k x[b, k] * w[c, k] + bias[c], int8 weights x int8 (W8A8) or int16 (W8A16) activations,
    accumulated in `acc_bits` (int32; DESIGN: int64 only where the proof needs it).

    Overflow check: for every (row, output) the witness sum_k |x||w| + |bias| must fit `acc_bits`. That bounds every
    partial sum in every summation order, so the check is order-independent like the spec (a final-value check
    alone would miss an int32 partial sum that wraps and comes back)."""
    if in_bits not in (8, 16):
        raise IntSpecError(f"activation width int{in_bits} is not in the spec")
    x = as_i64(x, in_bits, "activation", NARROW if narrow is None else narrow)
    w = as_i64(w, 8, "weight", NARROW if narrow is None else narrow)
    bias = as_i64(bias, 32, "bias")
    if x.ndim != 2 or w.ndim != 2 or bias.shape != (w.shape[0],) or x.shape[1] != w.shape[1]:
        raise IntSpecError(f"shape mismatch x{x.shape} w{w.shape} bias{bias.shape}")
    # |x| <= 2^15, |w| <= 2^7: each term <= 2^22; int64 matmul of K < 2^40 terms is exact
    witness = np.abs(x) @ np.abs(w).T + np.abs(bias)
    lo, hi = lim(acc_bits)
    if (witness > hi).any():
        b, c = np.unravel_index(int(np.argmax(witness > hi)), witness.shape)
        raise IntRangeError(f"accumulator bound: row {b} output {c} sum|x*w|+|b| = {int(witness[b, c])} > int{acc_bits} "
                            f"max {hi} (needs segmenting, TODO(G0))")
    return x @ w.T + bias


def linear_segmented(x, w, bias, in_bits: int, seg_len: int):
    """Dot products too long for one int32 accumulator: int32 accumulation inside segments of `seg_len`, merged
    between segments. TODO(G0): segment length rule and the merge (int64 add, or requant per segment; WGSL has no
    i64) are not frozen."""
    raise NotImplementedError("TODO(G0): segmenting rule and merge between segments not frozen")


# ---------------------------------------------------------------------------------------------------------
# integer square root (DESIGN §4.5 "归一化": fixed-iteration Newton, I-BERT i-sqrt)

ISQRT_MAX_BITS = 62


def isqrt_iters(max_bits: int = ISQRT_MAX_BITS) -> int:
    """Iterations of `isqrt` that give floor(sqrt(n)) for every 0 <= n < 2^max_bits (proof, exact rationals).

    x0 = 2^ceil(b/2) with b = bitlength(n), so sqrt(n) <= x0 < 2 sqrt(n): relative error r0 <= 1. The integer
    iterate never exceeds the real Newton iterate y_k (the map is increasing above sqrt(n) and floors only lower it),
    whose relative error obeys r_{k+1} = r_k^2 / (2 (1 + r_k)). Once sqrt(n) * r_K < 1 the iterate is floor(s) or
    floor(s) + 1, and one more step of x <- min(x, (x + n // x) >> 1) settles floor(s) + 1 (n < x^2 there)."""
    from fractions import Fraction
    if not 1 <= max_bits <= 62:
        raise IntSpecError("isqrt bound must be 1..62 bits")
    smax = Fraction(1 << ((max_bits + 1) // 2))          # sqrt(n) < 2^(max_bits/2) <= this
    r, k = Fraction(1), 0
    while smax * r >= 1:
        r = r * r / (2 * (1 + r))
        k += 1
    return k + 1


def isqrt(n, iters: int | None = None, max_bits: int = ISQRT_MAX_BITS) -> np.ndarray:
    """floor(sqrt(n)) for 0 <= n < 2^max_bits with a fixed number of Newton steps, no data-dependent loop exit:
        x0 = 2^ceil(bitlength(n) / 2);  repeat iters times: x = max(1, min(x, (x + n // x) >> 1));  n == 0 -> 0.
    The `min` makes the sequence monotone (plain Newton oscillates between floor(s) and floor(s)+1 when n + 1 is a
    perfect square). TODO(G0): iteration count, the initial guess, and whether to keep the min form."""
    n = as_i64(n, 64, "isqrt input")
    if (n < 0).any() or (n >= (1 << max_bits)).any():
        raise IntRangeError(f"isqrt input outside [0, 2^{max_bits})")
    iters = isqrt_iters(max_bits) if iters is None else iters
    bl = np.zeros_like(n)
    for k in range(max_bits):
        bl += (np.right_shift(n, k) > 0).astype(np.int64)      # n >= 0: shift semantics irrelevant
    x = np.left_shift(np.int64(1), (bl + 1) // 2)
    for _ in range(iters):
        nx = (x + n // x) >> 1                                 # all operands >= 0 (x >= 1)
        x = np.maximum(np.minimum(x, nx), 1)
    return np.where(n == 0, 0, x)


# ---------------------------------------------------------------------------------------------------------
# normalization building blocks (DESIGN §4.5 "归一化"). The op itself (output format, eps vs sigma >= 1, widths
# of the sums) is TODO(G0); these pieces exist so the sigma = 0 row and the reduction bounds can be tested now.

def mean_var(x, sum_bits: int = 32, sq_bits: int = 64) -> tuple[np.ndarray, np.ndarray]:
    """Row mean and variance over the last axis with the spec's division: mu = div(sum x, D),
    var = div(sum (x - mu)^2, D). Each reduction is checked against its accumulator width with an
    order-independent witness (sum |x| resp. the sum of non-negative squares). TODO(G0): widths, rounding."""
    x = as_i64(x, 32, "norm input")
    D = x.shape[-1]
    if D <= 0:
        raise IntSpecError("empty row")
    witness = np.abs(x).sum(axis=-1)
    check_range(witness, sum_bits, "norm sum witness")
    s = x.sum(axis=-1)
    mu = div(s, D, bits=sum_bits)
    d = x - mu[..., None]
    check_range(np.abs(d), 32, "x - mu")
    sq = d * d                                                  # |d| <= 2^31 - 1 (checked above): d^2 < 2^62
    # partial sums of non-negative terms are bounded by the total; the total is checked without wrapping
    tot = np.zeros(sq.shape[:-1], dtype=object)
    for j in range(D):
        tot = tot + sq[..., j].astype(object)
    if any(int(t) > lim(sq_bits)[1] for t in np.ravel(tot)):
        raise IntRangeError(f"norm square sum exceeds int{sq_bits}")
    ss = sq.sum(axis=-1)
    var = div(ss, D, bits=sq_bits)
    return mu, var


def normalize(x, mu, sigma, out_shift: int, sigma_min: int | None = None, out_bits: int = 32) -> np.ndarray:
    """(x - mu) * 2^out_shift / sigma with the spec's division. sigma = 0 (a constant row) is undefined unless the
    export guarantees sigma >= 1 or the op floors it: `sigma_min=1` floors sigma (then a constant row maps to 0);
    `sigma_min=None` rejects sigma <= 0. TODO(G0): eps-before-sqrt vs sigma >= 1, out_shift and output width."""
    x = as_i64(x, 32, "norm input")
    mu = as_i64(mu, 32, "mu")
    sigma = as_i64(sigma, 32, "sigma")
    if sigma_min is not None:
        sigma = np.maximum(sigma, sigma_min)
    if (sigma <= 0).any():
        raise IntSpecError("normalize: sigma <= 0 (constant row) and no sigma floor; TODO(G0) eps or sigma >= 1")
    if not 0 <= out_shift <= 30:
        raise IntSpecError("normalize out_shift outside [0, 30]")
    d = x - mu[..., None]
    num = d * (1 << out_shift)                                  # multiply, not <<, for negative d
    check_range(num, 63, "normalize numerator")
    out = div(num, np.broadcast_to(sigma[..., None], num.shape), bits=63)
    check_range(out, out_bits, "normalize output")
    return out


# nonlinear ops whose integer form G0 picks (DESIGN §4.5 rows GELU, softmax)

def gelu(x, table_or_coeffs):
    """TODO(G0): 256-entry table for int8 input / i-GELU polynomial for int16, or one of them."""
    raise NotImplementedError("TODO(G0): integer GELU form not frozen")


def softmax(x, params):
    """TODO(G0): I-BERT integer exp + division, or table over the input range."""
    raise NotImplementedError("TODO(G0): integer softmax form not frozen")


# ---------------------------------------------------------------------------------------------------------
# a minimal integer graph (in memory). The package file format is G0's; export.py builds these objects.

@dataclass
class LinearOp:
    """W8A8 / W8A16 linear layer + per-output-channel requant (+ optional ReLU after the requant)."""
    w: np.ndarray            # int8 [C, K]
    bias: np.ndarray         # int32 [C]
    M: np.ndarray            # int32 [C], > 0
    n: np.ndarray            # [C] in [SHIFT_MIN, SHIFT_MAX]
    in_bits: int             # 8 (W8A8) or 16 (W8A16)
    out_bits: int            # 8 or 16
    relu: bool = False
    name: str = ""

    def __call__(self, x: np.ndarray) -> np.ndarray:
        acc = linear(x, self.w, self.bias, self.in_bits)
        y = requant(acc, self.M, self.n, self.out_bits)
        return relu(y) if self.relu else y


@dataclass
class IntGraph:
    """A chain of integer ops. Input: int[in_bits] rows quantized by the bot with `in_scale` (header data).
    TODO(G0): general op graph, op set, header fields and the file format."""
    ops: list = field(default_factory=list)
    in_bits: int = 8
    in_scale: float = 1.0          # header data for the bot's quantizer, never used on the integer path
    out_scale: float = 1.0         # header data for the bot's decoder

    def run(self, x) -> np.ndarray:
        h = as_i64(x, self.in_bits, "graph input", NARROW)
        for op in self.ops:
            h = op(h)
        return h


def run_rows(graph: IntGraph, x, batch_sizes: Sequence[int] = ()) -> np.ndarray:
    """Run `graph` on all rows; with `batch_sizes`, also in chunks of each size and assert identical results
    (the reference is row-independent by construction; this is the shape the T18 harness uses)."""
    full = graph.run(x)
    for bs in batch_sizes:
        parts = [graph.run(x[i:i + bs]) for i in range(0, len(x), bs)]
        if not np.array_equal(np.concatenate(parts), full):
            raise AssertionError(f"batch size {bs} changed the result")
    return full
