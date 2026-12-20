"""Integer reference implementation: the "standard answer" of the integer inference spec.

Spec: integer inference spec `DECISION.md` v2 §2.4 (G0, frozen 3:0). Every backend (Rust CPU, wasm32, wgpu
Metal / Vulkan / DX12) is compared against this module byte for byte (T18, §5.1).

Rules of this module
- Integers only. Values are numpy int64 arrays (or Python ints); nothing on the inference path is a float.
- Every operand and every intermediate is checked against the width the spec gives it *before* numpy could
  wrap it (numpy int64 arithmetic wraps silently). A violation raises IntRangeError / IntSpecError: in a valid
  package the export-time proof (bounds.py) rules all of them out, so hitting one is a bug in the package or the
  proof, never something a backend is allowed to "handle".
- Division is truncation toward zero computed as an unsigned division of magnitudes (`div-trunc`, §2.4.4); numpy's
  `//` is only ever applied to non-negative operands here. Shifts are only applied to non-negative operands.
- Two ranges, never one switch (§2.4.1, `amax-dtype-full` + `sat-narrow-symmetric`):
    in_lim  - inputs, tables and proofs: full two's complement range, A_max = 128 / 32768;
    sat_lim - output saturation of requant and ResAdd: narrow symmetric +-127 / +-32767.
"""
from __future__ import annotations

import argparse
import hashlib
import sys
from dataclasses import dataclass, field
from typing import Sequence

import numpy as np

# ---------------------------------------------------------------------------------------------------------
# widths and constants

INT8_MIN, INT8_MAX = -(1 << 7), (1 << 7) - 1
INT16_MIN, INT16_MAX = -(1 << 15), (1 << 15) - 1
INT32_MIN, INT32_MAX = -(1 << 31), (1 << 31) - 1
INT64_MIN, INT64_MAX = -(1 << 63), (1 << 63) - 1

# requant (`requant-wide-domain`, §2.4.3)
SHIFT_MIN, SHIFT_MAX = 1, 62
M_MIN, M_MAX = 1, 65535
M_CANON = 32768                  # (M < 32768 and n < 62) is not canonical: rejected by exporter and loader
REQ_LIMIT = (1 << 62) - 1        # a*M + 2^(n-1) - [acc<0] < 2^62

# reductions (§2.4.2, §2.4.5)
K_MAX = 262144                   # longest dot product
SEG_MAX = {8: 65536, 16: 256}    # longest segment per activation width
SEG_LIMIT = 1 << 30              # every segment's sum |w|*A_max
NORM_D_MAX = 4096                # 1 <= D <= 4096 for LayerNorm_int and Softmax_int
MASKED_N_MAX = 4096              # MaskedSum items
BETA_MAX = 1 << 30               # |beta| of LayerNorm_int
SOFTMAX_ONE = 32767              # Softmax_int output scale 1/32767
SOFTMAX_DS_MAX = {8: 0, 16: 8}   # i8 input: ds = 0; i16 input: ds in [0, 8]
ISQRT_BITS = 16                  # isqrt domain v < 2^16 (v = var + 1 <= 65026), 8 result bits

ROW_CHUNK = 64                   # rows per numpy step in the heavy ops (memory only; rows are independent)


class IntSpecError(ValueError):
    """An input that the integer spec does not define (divisor <= 0, shift out of range, unknown width...)."""


class IntRangeError(IntSpecError):
    """A value outside the width the spec gives it (would overflow / wrap on some backend)."""


class Refused(IntSpecError):
    """A request the host refuses before charging and queueing (Embedding index out of range, §2.1.5)."""


def lim(bits: int) -> tuple[int, int]:
    """Full inclusive range of a signed `bits`-bit integer."""
    if not 2 <= bits <= 64:
        raise IntSpecError(f"unsupported width {bits}")
    return -(1 << (bits - 1)), (1 << (bits - 1)) - 1


def in_lim(bits: int) -> tuple[int, int]:
    """Input range of an i8 / i16 operand (`amax-dtype-full`): the whole dtype, -128 and -32768 included."""
    if bits not in (8, 16, 32):
        raise IntSpecError(f"activation width int{bits} is not in the spec")
    lo, hi = -(1 << (bits - 1)), (1 << (bits - 1)) - 1
    return lo, hi


def sat_lim(bits: int) -> tuple[int, int]:
    """Output saturation range (`sat-narrow-symmetric`): +-127, +-32767."""
    if bits not in (8, 16):
        raise IntSpecError(f"saturate to int{bits} is not in the spec")
    hi = (1 << (bits - 1)) - 1
    return -hi, hi


def a_max(bits: int) -> int:
    """Largest |activation| of an input width: 128 / 32768 (`amax-dtype-full`)."""
    return -in_lim(bits)[0]


def as_i64(x, bits: int = 64, what: str = "value") -> np.ndarray:
    """Copy `x` (integer array or int) into an int64 ndarray after checking every element fits signed `bits`
    (full range). Rejects floats and bools so that no float ever enters the reference path by accident."""
    if isinstance(x, (bool, np.bool_)):
        raise IntSpecError(f"{what}: bool is not an integer operand")
    if isinstance(x, (int, np.integer)):
        lo, hi = lim(bits)
        if not lo <= int(x) <= hi:
            raise IntRangeError(f"{what}={int(x)} outside int{bits} [{lo}, {hi}]")
        return np.asarray(int(x), dtype=np.int64)
    a = np.asarray(x)
    if a.dtype.kind not in "iu":
        raise IntSpecError(f"{what}: dtype {a.dtype} is not an integer type")
    if a.dtype.kind == "u" and a.dtype.itemsize == 8 and a.size and int(a.max()) > INT64_MAX:
        raise IntRangeError(f"{what}: uint64 value above int64")
    a = a.astype(np.int64, copy=True)
    check_range(a, bits, what)
    return a


def check_range(a, bits: int, what: str = "value", lo: int | None = None, hi: int | None = None) -> None:
    """Raise IntRangeError at the first element of `a` outside [lo, hi] (default: signed `bits`)."""
    if lo is None or hi is None:
        lo, hi = lim(bits)
    a = np.asarray(a)
    if a.size == 0:
        return
    bad = (a < lo) | (a > hi)
    if bad.any():
        i = np.unravel_index(int(np.argmax(bad)), a.shape) if a.ndim else ()
        raise IntRangeError(f"{what}: element {tuple(int(j) for j in i)} = {int(a[i])} outside [{lo}, {hi}]")


# ---------------------------------------------------------------------------------------------------------
# division (`div-trunc`, §2.4.4): only unsigned divisions

def udiv(a, b) -> np.ndarray:
    """Unsigned division a / b, a >= 0, b > 0, both < 2^63. The only place this module divides."""
    a = np.asarray(a, dtype=np.int64)
    b = np.asarray(b, dtype=np.int64)
    if (a < 0).any():
        raise IntSpecError("udiv: negative dividend")
    if (b <= 0).any():
        raise IntSpecError("udiv: divisor must be > 0 (proved at export)")
    return a // b                                    # non-negative operands: floor == trunc == unsigned div


def div_trunc(a, b, bits: int = 32) -> np.ndarray:
    """q = sign(a) * (|a| / b), b > 0 (`div-trunc`). Equals Rust's signed `/` without depending on it; i32::MIN / -1
    cannot occur because b > 0. INT64_MIN is rejected (no int64 magnitude)."""
    a = as_i64(a, bits, "dividend")
    if (a == INT64_MIN).any():
        raise IntRangeError("dividend INT64_MIN has no int64 absolute value")
    b = as_i64(b, bits, "divisor")
    q = udiv(np.abs(a), b)
    return np.where(a < 0, -q, q)


# ---------------------------------------------------------------------------------------------------------
# requant (`requant-wide-domain`, §2.4.3), saturation

def check_mn(M, n, what: str = "requant") -> tuple[np.ndarray, np.ndarray]:
    """Range and canonical form of (M, n): M in [1, 65535], n in [1, 62], not (M < 32768 and n < 62)."""
    M = as_i64(M, 64, f"{what} multiplier")
    n = as_i64(n, 64, f"{what} shift")
    if ((n < SHIFT_MIN) | (n > SHIFT_MAX)).any():
        bad = np.ravel(n[(n < SHIFT_MIN) | (n > SHIFT_MAX)] if n.ndim else n)[0]
        raise IntSpecError(f"{what}: shift amount {int(bad)} outside [{SHIFT_MIN}, {SHIFT_MAX}]")
    if ((M < M_MIN) | (M > M_MAX)).any():
        raise IntSpecError(f"{what}: multiplier outside [{M_MIN}, {M_MAX}]")
    if ((M < M_CANON) & (n < SHIFT_MAX)).any():
        raise IntSpecError(f"{what}: (M, n) not canonical (M < {M_CANON} with n < {SHIFT_MAX})")
    return M, n


def saturate(x, bits: int) -> np.ndarray:
    """Clamp to the narrow symmetric range of `bits` (8 or 16). One elementwise clamp at the end of an op, never a
    saturating add inside a reduction (§2.4.6)."""
    lo, hi = sat_lim(bits)
    x = as_i64(x, 64, "saturate input")
    return np.clip(x, lo, hi)


def requant_mag(acc, M, n) -> np.ndarray:
    """The unsaturated requant: floor((acc*M + 2^(n-1)) / 2^n) in sign-magnitude form (§2.4.3):
        a = |acc|;  mag = (a*M + 2^(n-1) - [acc<0]) >> n;  y = acc<0 ? -mag : mag;  acc == 0 -> 0.
    `acc` is an i32 accumulator or the wide sum of a segmented dot product; the intermediate stays below 2^62."""
    acc = as_i64(acc, 64, "accumulator")
    M, n = check_mn(M, n)
    M, n = np.broadcast_to(M, acc.shape) if acc.ndim else M, np.broadcast_to(n, acc.shape) if acc.ndim else n
    neg = (acc < 0).astype(np.int64)
    if (acc == INT64_MIN).any():
        raise IntRangeError("accumulator INT64_MIN")
    a = np.abs(acc)
    half = np.left_shift(np.int64(1), n - 1)
    room = udiv(REQ_LIMIT - half + neg, M)           # a*M + half - neg <= REQ_LIMIT  <=>  a <= room
    if (a > room).any():
        raise IntRangeError("requant: a*M + 2^(n-1) reaches 2^62")
    t = a * M + half - neg
    mag = np.right_shift(t, n)                       # t >= 0: logical == arithmetic shift
    y = np.where(neg == 1, -mag, mag)
    return np.where(acc == 0, 0, y)


def requant(acc, M, n, out_bits: int) -> np.ndarray:
    """y = saturate(requant_mag(acc, M, n), out_bits), out_bits in {8, 16} (`requant-out-i8-i16`)."""
    if out_bits not in (8, 16):
        raise IntSpecError(f"requant output int{out_bits} is not in the spec (i32 heads bypass requant)")
    return saturate(requant_mag(acc, M, n), out_bits)


def requant_digits(acc: int, M: int, n: int, out_bits: int) -> int:
    """§2.4.3 "WGSL 写法", one value: the product a*M split into 16-bit digits, each digit in a u32 lane, multiply-add
    with carry; every lane value < 2^32 and every shift amount < 32 (asserted). The wide magnitude is saturated
    *before* it is narrowed to 32 bits ("宽幅值先饱和再收窄"). Reference for I2's shader; must equal `requant`."""
    U32 = 0xFFFFFFFF

    def lane(v: int) -> int:
        assert 0 <= v <= U32, v
        return v

    def shr(v: int, s: int) -> int:
        assert 0 <= s < 32
        return lane(v) >> s

    M, n = (int(v) for v in check_mn(M, n))
    acc = int(acc)
    if acc == 0:
        return 0
    neg = 1 if acc < 0 else 0
    a = -acc if neg else acc
    if a >= 1 << 48:
        raise IntRangeError("requant_digits: |acc| >= 2^48 (wider than any proved accumulator)")
    ad = [(a >> (16 * i)) & 0xFFFF for i in range(3)]          # |acc| < 2^48: three 16-bit digits
    # P = a*M: digits p0..p3 (16 bits each), carry chain in u32 lanes; 65535^2 + 65534 < 2^32
    p, carry = [], 0
    for d in ad:
        t = lane(d * M + carry)
        p.append(t & 0xFFFF)
        carry = shr(t, 16)
    p.append(carry)
    # + 2^(n-1) - neg, as a 4-digit (64-bit) constant; n <= 62 so it fits, and a*M >= 1 keeps the sum >= 0
    h = (1 << (n - 1)) - neg
    hd = [(h >> (16 * i)) & 0xFFFF for i in range(4)]
    s, carry = [], 0
    for i in range(4):
        t = lane(p[i] + hd[i] + carry)
        s.append(t & 0xFFFF)
        carry = shr(t, 16)
    if carry:
        raise IntRangeError("requant_digits: a*M + 2^(n-1) reaches 2^64")
    # >> n over the 4 digits: digit shift q = n // 16, bit shift r = n % 16 (both < 32)
    q, r = n // 16, n % 16
    out = []
    for i in range(4):
        lo_ = s[i + q] if i + q < 4 else 0
        hi_ = s[i + q + 1] if i + q + 1 < 4 else 0
        out.append(lane(shr(lo_, r) | ((hi_ << (16 - r)) & 0xFFFF if r else 0)) & 0xFFFF)
    lo32 = lane(out[0] | (out[1] << 16))
    hi32 = lane(out[2] | (out[3] << 16))
    clamp = sat_lim(out_bits)[1]
    if hi32 != 0 or lo32 >= clamp:                              # saturate the wide magnitude first
        mag = clamp
    else:
        mag = lo32
    return -mag if neg else mag


def relu(x) -> np.ndarray:
    return np.maximum(as_i64(x, 64, "relu input"), 0)


# ---------------------------------------------------------------------------------------------------------
# integer dot products (§2.4.2 Linear, §2.4.5 acc-segmented)

def _matmul(x: np.ndarray, w: np.ndarray) -> np.ndarray:
    """Exact int64 x[B, K] @ w[C, K].T in row chunks (memory only)."""
    out = np.empty((x.shape[0], w.shape[0]), dtype=np.int64)
    wt = w.astype(np.int64).T
    for i in range(0, x.shape[0], ROW_CHUNK):
        out[i:i + ROW_CHUNK] = x[i:i + ROW_CHUNK].astype(np.int64) @ wt
    return out


def _linear_operands(x, w, bias, in_bits: int):
    if in_bits not in (8, 16):
        raise IntSpecError(f"activation width int{in_bits} is not in the spec")
    x = np.asarray(x)
    if x.dtype.kind not in "iu":
        raise IntSpecError("activation is not an integer array")
    check_range(x, in_bits, "activation", *in_lim(in_bits))
    w = as_i64(w, 8, "weight")
    bias = as_i64(bias, 32, "bias")
    if x.ndim != 2 or w.ndim != 2 or bias.shape != (w.shape[0],) or x.shape[1] != w.shape[1]:
        raise IntSpecError(f"shape mismatch x{x.shape} w{w.shape} bias{bias.shape}")
    if w.shape[1] > K_MAX:
        raise IntSpecError(f"dot product length {w.shape[1]} > {K_MAX}")
    return x, w, bias


def linear(x, w, bias, in_bits: int) -> np.ndarray:
    """i32 fast path: acc[b, c] = sum_k x[b, k] * w[c, k] + bias[c] in int32.

    Overflow check: for every (row, output) the witness sum_k |x||w| + |bias| must fit int32. That bounds every
    partial sum in every summation order (§2.4.5 "按三角不等式"), so it is order-independent like the spec."""
    x, w, bias = _linear_operands(x, w, bias, in_bits)
    witness = _matmul(np.abs(x.astype(np.int64)), np.abs(w)) + np.abs(bias)
    if (witness > INT32_MAX).any():
        b, c = np.unravel_index(int(np.argmax(witness > INT32_MAX)), witness.shape)
        raise IntRangeError(f"accumulator bound: row {b} output {c} sum|x*w|+|b| = {int(witness[b, c])} > "
                            f"{INT32_MAX} (needs segmenting)")
    return _matmul(x, w) + bias


def segments(K: int, seg_len: int) -> list[tuple[int, int]]:
    """Contiguous segments [i*L, min((i+1)*L, K)); the last one may be short."""
    if seg_len <= 0:
        raise IntSpecError("segment length must be > 0")
    return [(s, min(s + seg_len, K)) for s in range(0, K, seg_len)]


def linear_segmented(x, w, bias, in_bits: int, seg_len: int) -> np.ndarray:
    """acc-segmented (§2.4.5): int32 accumulation inside segments of `seg_len` (A8 <= 65,536, A16 <= 256 items,
    every segment's sum |x||w| <= 2^30), exact wide add between segments (no rounding), the i32 bias added once.
    Returns the wide accumulator (int64 values, |acc| < 2^41)."""
    x, w, bias = _linear_operands(x, w, bias, in_bits)
    if seg_len > SEG_MAX[in_bits]:
        raise IntSpecError(f"segment length {seg_len} > {SEG_MAX[in_bits]} for A{in_bits}")
    wide = np.zeros((x.shape[0], w.shape[0]), dtype=np.int64)
    for s, e in segments(w.shape[1], seg_len):
        xs, ws = x[:, s:e], w[:, s:e]
        witness = _matmul(np.abs(xs.astype(np.int64)), np.abs(ws))
        if (witness > SEG_LIMIT).any():
            raise IntRangeError(f"segment [{s}, {e}) sum |x*w| > 2^30")
        wide += _matmul(xs, ws)                     # each term <= 2^30, at most 1,024 segments: no int64 wrap
    return wide + bias


# ---------------------------------------------------------------------------------------------------------
# integer square root (§2.4.2: floor(sqrt(v)), bit-by-bit restoring method, v <= 65026, 8 result bits)

def isqrt(v, bits: int = ISQRT_BITS) -> np.ndarray:
    """floor(sqrt(v)) for 0 <= v < 2^bits (`bits` even) by the restoring digit-by-digit method: bits/2 fixed steps,
    no data-dependent exit, every intermediate < 2^bits."""
    if bits % 2 or not 2 <= bits <= 62:
        raise IntSpecError("isqrt width must be even, 2..62")
    v = as_i64(v, 64, "isqrt input")
    if (v < 0).any() or (v >= (1 << bits)).any():
        raise IntRangeError(f"isqrt input outside [0, 2^{bits})")
    rem = v.copy()
    res = np.zeros_like(v)
    one = 1 << (bits - 2)
    for _ in range(bits // 2):
        t = res + one
        ge = rem >= t
        rem = np.where(ge, rem - t, rem)
        res = np.where(ge, np.right_shift(res, 1) + one, np.right_shift(res, 1))
        one >>= 2
    return res


# ---------------------------------------------------------------------------------------------------------
# non-dot ops (§2.4.2)

def layernorm(x, gamma, beta, M, n, out_bits: int) -> np.ndarray:
    """LayerNorm_int: x i8 [B, D], 1 <= D <= 4096; gamma i16 [D] (full range), beta i32 [D] with |beta| <= 2^30;
    one (M, n) per layer; output i8 / i16.
        mu = div_trunc(sum x, D); sum_sq = sum (x - mu)^2; var = sum_sq / D; sigma = isqrt(var + 1)
        c = x - mu; q = sign(c*gamma) * (|c*gamma| / sigma); z = q + beta; y = requant(z, M, n)"""
    x = as_i64(x, 64, "layernorm input")
    check_range(x, 8, "layernorm input", *in_lim(8))
    if x.ndim != 2:
        raise IntSpecError("layernorm input must be [B, D]")
    D = x.shape[1]
    if not 1 <= D <= NORM_D_MAX:
        raise IntSpecError(f"layernorm D = {D} outside [1, {NORM_D_MAX}]")
    gamma = as_i64(gamma, 16, "gamma")
    beta = as_i64(beta, 32, "beta")
    if gamma.shape != (D,) or beta.shape != (D,):
        raise IntSpecError("gamma / beta shape")
    if (np.abs(beta) > BETA_MAX).any():
        raise IntSpecError(f"|beta| > 2^30")
    s = x.sum(axis=1)                                   # |s| <= 4096 * 128 = 2^19
    mu = div_trunc(s, D)
    c = x - mu[:, None]                                 # |c| <= 255
    sum_sq = (c * c).sum(axis=1)                        # <= 4096 * 255^2 = 266,342,400 < 2^28
    check_range(sum_sq, 32, "layernorm sum_sq")
    var = udiv(sum_sq, D)
    sigma = isqrt(var + 1)                              # in [1, 255]
    p = c * gamma[None, :]                              # |p| <= 255 * 32768 = 8,355,840
    q = udiv(np.abs(p), sigma[:, None])
    q = np.where(p < 0, -q, q)
    z = q + beta[None, :]                               # |z| <= 2^30 + 8,355,840 < 2^31
    check_range(z, 32, "layernorm z")
    return requant(z, M, n, out_bits)


def softmax(x, lut, ds: int, in_bits: int) -> np.ndarray:
    """Softmax_int (`softmax-ds-shift`): x i8 / i16 [B, D], 1 <= D <= 4096; lut 256 x u16 with lut[0] >= 1;
    ds = 0 for i8 input, ds in [0, 8] for i16 input. Output i16 in [0, 32767] (scale 1/32767).
        m = max x; d = m - x; idx = min(d >> ds, 255); e = lut[idx]; y = (e * 32767) / sum e  (unsigned)"""
    if in_bits not in (8, 16):
        raise IntSpecError(f"softmax input int{in_bits} is not in the spec")
    x = as_i64(x, 64, "softmax input")
    check_range(x, in_bits, "softmax input", *in_lim(in_bits))
    if x.ndim != 2 or not 1 <= x.shape[1] <= NORM_D_MAX:
        raise IntSpecError(f"softmax input must be [B, D] with 1 <= D <= {NORM_D_MAX}")
    if not 0 <= int(ds) <= SOFTMAX_DS_MAX[in_bits]:
        raise IntSpecError(f"softmax ds = {ds} not allowed for i{in_bits} input")
    lut = as_i64(lut, 64, "softmax lut")
    if lut.shape != (256,):
        raise IntSpecError("softmax lut must have 256 entries")
    check_range(lut, 32, "softmax lut", 0, 65535)
    if lut[0] < 1:
        raise IntSpecError("softmax lut[0] must be >= 1")
    m = x.max(axis=1)
    d = m[:, None] - x                                  # [0, 255] or [0, 65535]
    idx = np.minimum(np.right_shift(d, int(ds)), 255)
    e = lut[idx]
    total = e.sum(axis=1)                               # <= 4096 * 65535 = 268,431,360
    num = e * SOFTMAX_ONE                               # <= 65535 * 32767 = 2,147,385,345 < 2^31
    check_range(num, 32, "softmax numerator")
    return udiv(num, total[:, None])


def lut_i8(x, table) -> np.ndarray:
    """LUT_i8: 256-entry i8 table indexed by x + 128 (x i8, full range)."""
    x = as_i64(x, 64, "lut input")
    check_range(x, 8, "lut input", *in_lim(8))
    table = as_i64(table, 8, "lut table")
    if table.shape != (256,):
        raise IntSpecError("LUT_i8 table must have 256 entries")
    return table[x + 128]


def resadd(a, b, bits: int) -> np.ndarray:
    """ResAdd: both sides i8 / i16 of the same scale, widened to i32 and added (|a+b| <= 65,536), then saturated to
    the narrow symmetric range."""
    a = as_i64(a, 64, "resadd a")
    b = as_i64(b, 64, "resadd b")
    check_range(a, bits, "resadd a", *in_lim(bits))
    check_range(b, bits, "resadd b", *in_lim(bits))
    if a.shape != b.shape:
        raise IntSpecError("resadd shapes differ")
    return saturate(a + b, bits)


def masked_sum(x, mask, N: int, F: int, in_bits: int) -> np.ndarray:
    """MaskedSum (DeepSets pooling): x [B, N*F] is N items of F features; items with mask[b, i] != 0 are summed
    elementwise. N <= 4096; |sum| <= N * A_max (<= 2^27 for i16). Returns the i32 sum (the op's requant follows)."""
    if not 1 <= N <= MASKED_N_MAX:
        raise IntSpecError(f"MaskedSum items N = {N} outside [1, {MASKED_N_MAX}]")
    x = as_i64(x, 64, "masked_sum input")
    check_range(x, in_bits, "masked_sum input", *in_lim(in_bits))
    mask = as_i64(mask, 64, "masked_sum mask")
    if x.ndim != 2 or x.shape[1] != N * F or mask.shape != (x.shape[0], N):
        raise IntSpecError("masked_sum shapes")
    sel = (mask != 0).astype(np.int64)
    return np.einsum("bnf,bn->bf", x.reshape(x.shape[0], N, F), sel)


def embedding(idx, table) -> np.ndarray:
    """Embedding: rows of `table` [V, E] by index; an index outside [0, V) refuses the whole request (§2.1.5)."""
    idx = as_i64(idx, 64, "embedding index")
    table = as_i64(table, 16, "embedding table")
    V = table.shape[0]
    if ((idx < 0) | (idx >= V)).any():
        raise Refused(f"embedding index outside [0, {V})")
    return table[idx]


# ---------------------------------------------------------------------------------------------------------
# integer graph (`ops-full-v1`). Values: value 0 is the graph input; every op writes one new value. The package
# format (package.py) serializes exactly these objects.

DTYPE_BITS = (8, 16, 32)


@dataclass
class Value:
    bits: int                 # 8, 16 (activations) or 32 (i32 head output, MaskedSum is internal)
    width: int                # row width
    scale: float = 0.0        # real scale (header data for the bot; never used on the integer path)
    name: str = ""


@dataclass
class LinearOp:
    """Linear W8A8 / W8A16. out_bits 8 / 16: per-output-channel requant (M, n). out_bits 32: i32 head, no requant,
    fast path only, one weight scale. seg_len 0 = i32 fast path, > 0 = segmented."""
    src: int
    dst: int
    w: np.ndarray             # int8 [C, K]
    bias: np.ndarray          # int32 [C]
    M: np.ndarray             # u16 [C] (empty for an i32 head)
    n: np.ndarray             # [C] in [1, 62] (empty for an i32 head)
    in_bits: int
    out_bits: int
    seg_len: int = 0
    w_scales: np.ndarray = field(default_factory=lambda: np.zeros(0, dtype=np.float32))   # header data
    name: str = ""
    kind = "linear"

    def srcs(self):
        return (self.src,)

    def __call__(self, vals):
        return self.apply(vals[self.src])

    def apply(self, x):
        if self.seg_len:
            acc = linear_segmented(x, self.w, self.bias, self.in_bits, self.seg_len)
        else:
            acc = linear(x, self.w, self.bias, self.in_bits)
        if self.out_bits == 32:
            if self.seg_len:
                raise IntSpecError("i32 head must not be segmented")
            return acc
        return requant(acc, self.M, self.n, self.out_bits)


@dataclass
class ReluOp:
    src: int
    dst: int
    name: str = ""
    kind = "relu"

    def srcs(self):
        return (self.src,)

    def __call__(self, vals):
        return relu(vals[self.src])


@dataclass
class LutOp:
    src: int
    dst: int
    table: np.ndarray         # int8 [256]
    name: str = ""
    kind = "lut_i8"

    def srcs(self):
        return (self.src,)

    def __call__(self, vals):
        return lut_i8(vals[self.src], self.table)


@dataclass
class SoftmaxOp:
    src: int
    dst: int
    lut: np.ndarray           # u16 [256]
    ds: int
    in_bits: int
    name: str = ""
    kind = "softmax"

    def srcs(self):
        return (self.src,)

    def __call__(self, vals):
        return softmax(vals[self.src], self.lut, self.ds, self.in_bits)


@dataclass
class LayerNormOp:
    src: int
    dst: int
    gamma: np.ndarray         # int16 [D]
    beta: np.ndarray          # int32 [D]
    M: int
    n: int
    out_bits: int
    name: str = ""
    kind = "layernorm"

    def srcs(self):
        return (self.src,)

    def __call__(self, vals):
        return layernorm(vals[self.src], self.gamma, self.beta, self.M, self.n, self.out_bits)


@dataclass
class ResAddOp:
    a: int
    b: int
    dst: int
    bits: int
    name: str = ""
    kind = "resadd"

    def srcs(self):
        return (self.a, self.b)

    def __call__(self, vals):
        return resadd(vals[self.a], vals[self.b], self.bits)


@dataclass
class MaskedSumOp:
    """MaskedSum + one requant per layer (draft: the op's output is i8 / i16 like every other activation)."""
    src: int
    mask_src: int
    mask_col: int             # mask = vals[mask_src][:, mask_col : mask_col + N]
    dst: int
    N: int
    F: int
    in_bits: int
    M: int
    n: int
    out_bits: int
    name: str = ""
    kind = "masked_sum"

    def srcs(self):
        return (self.src, self.mask_src)

    def __call__(self, vals):
        mask = vals[self.mask_src][:, self.mask_col:self.mask_col + self.N]
        s = masked_sum(vals[self.src], mask, self.N, self.F, self.in_bits)
        return requant(s, self.M, self.n, self.out_bits)


@dataclass
class ConcatOp:
    parts: tuple
    dst: int
    name: str = ""
    kind = "concat"

    def srcs(self):
        return tuple(self.parts)

    def __call__(self, vals):
        return np.concatenate([vals[p] for p in self.parts], axis=1)


@dataclass
class EmbeddingOp:
    col: int                  # index column of the graph input (value 0)
    dst: int
    table: np.ndarray         # int8 / int16 [V, E]
    table_bits: int
    name: str = ""
    kind = "embedding"

    def srcs(self):
        return (0,)

    def __call__(self, vals):
        return embedding(vals[0][:, self.col], self.table)


@dataclass
class BatchMatMulOp:
    a: int
    b: int
    dst: int
    batch: int
    rows: int
    inner: int
    cols: int
    M: int
    n: int
    out_bits: int
    name: str = ""
    kind = "batch_matmul"

    def srcs(self):
        return self.a, self.b

    def __call__(self, vals):
        a = vals[self.a].reshape(-1, self.batch, self.rows, self.inner)
        b = vals[self.b].reshape(-1, self.batch, self.inner, self.cols)
        dot = (a @ b).reshape(len(a), -1)
        check_range(dot, 32, "batch matrix product")
        return requant(dot, self.M, self.n, self.out_bits)


@dataclass
class GatherOp:
    src: int
    dst: int
    indices: np.ndarray
    name: str = ""
    kind = "gather"

    def srcs(self):
        return (self.src,)

    def __call__(self, vals):
        return vals[self.src][:, self.indices]


@dataclass
class GroupLinearOp(LinearOp):
    groups: int = 1
    kind = "group_linear"

    def __call__(self, vals):
        x = vals[self.src]
        return self.apply(x.reshape(-1, self.w.shape[1])).reshape(len(x), -1)


@dataclass
class GroupLayerNormOp(LayerNormOp):
    groups: int = 1
    kind = "group_layernorm"

    def __call__(self, vals):
        x = vals[self.src]
        y = layernorm(x.reshape(-1, len(self.gamma)), self.gamma, self.beta, self.M, self.n, self.out_bits)
        return y.reshape(x.shape)


@dataclass
class MaskedSoftmaxOp(SoftmaxOp):
    groups: int = 1
    mask: int = 0
    kind = "masked_softmax"

    def srcs(self):
        return self.src, self.mask

    def __call__(self, vals):
        x = vals[self.src]
        valid = vals[self.mask].reshape(len(x), -1, x.shape[1] // self.groups) != 0
        scores = x.reshape(len(x), self.groups, -1)
        peak = np.where(valid, scores, in_lim(self.in_bits)[0]).max(-1, keepdims=True)
        index = np.minimum(np.maximum(peak - scores, 0) >> self.ds, 255)
        weights = np.where(valid, self.lut[index], 0)
        total = weights.sum(-1, keepdims=True)
        return udiv(weights * SOFTMAX_ONE, np.maximum(total, 1)).reshape(x.shape)


V2_TYPES = (BatchMatMulOp, GatherOp, GroupLinearOp, GroupLayerNormOp, MaskedSoftmaxOp)
OP_TYPES = V2_TYPES + (LinearOp, ReluOp, LutOp, SoftmaxOp, LayerNormOp, ResAddOp, MaskedSumOp, ConcatOp, EmbeddingOp)


@dataclass
class IntGraph:
    """Integer op graph. values[0] is the input (i8 or i16 rows); ops run in order, op i writes values[ops[i].dst];
    the output row is the concatenation of `outputs` (each serialized little-endian in its own dtype)."""
    values: list
    ops: list
    outputs: list
    contract: int = 1

    @property
    def in_bits(self) -> int:
        return self.values[0].bits

    def validate(self) -> None:
        """Structure, dtypes and shapes (the loader runs this before the bound proofs)."""
        V = self.values
        if not V or V[0].bits not in (8, 16):
            raise IntSpecError("graph input must be i8 or i16")
        for v in V:
            if v.bits not in DTYPE_BITS or v.width < 1:
                raise IntSpecError(f"bad value {v}")
        if self.contract not in (1, 2) or (self.contract == 1 and any(isinstance(o, V2_TYPES) for o in self.ops)):
            raise IntSpecError("operator incompatible with contract")
        defined = {0}
        for i, op in enumerate(self.ops):
            if not isinstance(op, OP_TYPES):
                raise IntSpecError(f"op {i}: {type(op).__name__} is not in ops-full-v1")
            for s in op.srcs():
                if s not in defined:
                    raise IntSpecError(f"op {i} reads value {s} before it is written")
            if op.dst in defined or not 0 < op.dst < len(V):
                raise IntSpecError(f"op {i} writes value {op.dst} twice or out of range")
            _check_op_types(op, V, i)
            defined.add(op.dst)
        if len(defined) != len(V):
            raise IntSpecError("unwritten values")
        if not self.outputs or any(o not in defined for o in self.outputs):
            raise IntSpecError("graph outputs")

    def run_values(self, x) -> list:
        x = np.asarray(x)
        if x.dtype.kind not in "iu":
            raise IntSpecError("graph input is not an integer array")
        if x.ndim != 2 or x.shape[1] != self.values[0].width:
            raise IntSpecError(f"graph input shape {x.shape}, expected [B, {self.values[0].width}]")
        check_range(x, self.in_bits, "graph input", *in_lim(self.in_bits))
        vals: list = [None] * len(self.values)
        vals[0] = x.astype(np.int64)
        for op in self.ops:
            y = op(vals)
            v = self.values[op.dst]
            lo, hi = lim(v.bits)
            check_range(y, v.bits, f"{op.kind} {op.name} output", lo, hi)
            vals[op.dst] = y
        return vals

    def run(self, x) -> np.ndarray:
        """Output rows as int64 [B, sum of output widths]."""
        vals = self.run_values(x)
        return np.concatenate([vals[o] for o in self.outputs], axis=1)

    def output_bytes(self, out: np.ndarray) -> bytes:
        """Serialize output rows (from `run`): row by row, each output value little-endian in its own dtype."""
        cols, parts = 0, []
        for o in self.outputs:
            v = self.values[o]
            p = np.ascontiguousarray(out[:, cols:cols + v.width].astype(f"<i{v.bits // 8}"))
            parts.append(p.view(np.uint8).reshape(out.shape[0], -1))
            cols += v.width
        return np.ascontiguousarray(np.concatenate(parts, axis=1)).tobytes()

    def out_row_bytes(self) -> int:
        return sum(self.values[o].width * self.values[o].bits // 8 for o in self.outputs)


def _check_op_types(op, V, i) -> None:
    def need(cond, msg):
        if not cond:
            raise IntSpecError(f"op {i} ({op.kind} {op.name}): {msg}")
    out = V[op.dst]
    groups = getattr(op, "groups", 1)
    need(groups > 0 and out.width % groups == 0, "invalid grouping")
    if isinstance(op, BatchMatMulOp):
        a, b = V[op.a], V[op.b]
        B, R, K, C = op.batch, op.rows, op.inner, op.cols
        need(min(B, R, K, C) > 0 and (a.width, b.width, out.width) == (B * R * K, B * K * C, B * R * C), "matrix shape")
        need(a.bits in (8, 16) and b.bits == 8 and out.bits == op.out_bits in (8, 16), "matrix dtype")
    elif isinstance(op, GatherOp):
        ids = as_i64(op.indices)
        need(ids.shape == (out.width,) and out.bits == V[op.src].bits, "gather shape/type")
        need(ids.min() >= 0 and ids.max() < V[op.src].width, "gather index")
    elif isinstance(op, LinearOp):
        src = V[op.src]
        C, K = np.shape(op.w)
        need(op.in_bits in (8, 16) and src.bits == op.in_bits, "input dtype")
        need(src.width == K * groups and out.width == C * groups and np.shape(op.bias) == (C,), "shape")
        need(op.out_bits in DTYPE_BITS and out.bits == op.out_bits, "output dtype")
        if op.out_bits == 32:
            need(np.size(op.M) == 0 and np.size(op.n) == 0, "i32 head has no (M, n)")
            need(op.seg_len == 0, "i32 head must use the i32 fast path (not segmented)")
            need(np.size(op.w_scales) <= 1, "i32 head must have a single weight scale")
        else:
            need(np.shape(op.M) == (C,) and np.shape(op.n) == (C,), "(M, n) per output channel")
        need(op.seg_len >= 0, "segment length")
    elif isinstance(op, ReluOp):
        need(V[op.src].bits == out.bits and V[op.src].width == out.width, "relu keeps dtype and width")
    elif isinstance(op, LutOp):
        need(V[op.src].bits == 8 and out.bits == 8 and V[op.src].width == out.width, "LUT_i8 is i8 -> i8")
    elif isinstance(op, SoftmaxOp):
        if isinstance(op, MaskedSoftmaxOp):
            mask = V[op.mask]
            need(mask.width in (out.width, out.width // groups) and mask.bits in (8, 16), "mask")
        need(V[op.src].bits == op.in_bits and op.in_bits in (8, 16), "softmax input dtype")
        need(out.bits == 16 and out.width == V[op.src].width, "softmax output is i16 of the same width")
    elif isinstance(op, LayerNormOp):
        need(np.shape(op.gamma) == np.shape(op.beta) == (out.width // groups,), "norm shape")
        need(V[op.src].bits == 8, "layernorm input is i8")
        need(out.bits == op.out_bits and op.out_bits in (8, 16) and out.width == V[op.src].width, "layernorm output")
    elif isinstance(op, ResAddOp):
        a, b = V[op.a], V[op.b]
        need(a.bits == b.bits == out.bits == op.bits and op.bits in (8, 16), "resadd dtypes")
        need(a.width == b.width == out.width, "resadd widths")
        need(a.scale == b.scale, "resadd sides must have the same scale")
    elif isinstance(op, MaskedSumOp):
        need(V[op.src].bits == op.in_bits and op.in_bits in (8, 16), "masked_sum input dtype")
        need(V[op.src].width == op.N * op.F and out.width == op.F, "masked_sum shape")
        need(0 <= op.mask_col and op.mask_col + op.N <= V[op.mask_src].width, "masked_sum mask columns")
        need(out.bits == op.out_bits and op.out_bits in (8, 16), "masked_sum output dtype")
    elif isinstance(op, ConcatOp):
        need(len(op.parts) >= 1 and all(V[p].bits == out.bits for p in op.parts), "concat dtypes")
        need(sum(V[p].width for p in op.parts) == out.width, "concat width")
    elif isinstance(op, EmbeddingOp):
        need(0 <= op.col < V[0].width, "embedding index column of the graph input")
        need(op.table_bits in (8, 16) and out.bits == op.table_bits and np.ndim(op.table) == 2, "embedding table")
        need(out.width == np.shape(op.table)[1], "embedding width")


def chain(ops: list, in_bits: int, in_width: int, in_scale: float = 0.0) -> IntGraph:
    """Graph of a plain chain: op i reads value i and writes value i + 1 (fills src/dst and the value table)."""
    values = [Value(in_bits, in_width, in_scale, "input")]
    for i, op in enumerate(ops):
        op.src, op.dst = i, i + 1
        if isinstance(op, LinearOp):
            values.append(Value(op.out_bits, int(np.shape(op.w)[0])))
        else:
            values.append(Value(values[-1].bits, values[-1].width))
    return IntGraph(values=values, ops=ops, outputs=[len(ops)])


def run_rows(graph: IntGraph, x, batch: int | None = None) -> np.ndarray:
    """Run `graph` on all rows in chunks of `batch` rows (None = one call). Rows are independent by construction."""
    if batch is None:
        return graph.run(x)
    return np.concatenate([graph.run(x[i:i + batch]) for i in range(0, len(x), batch)])


def check_batch_invariance(graph: IntGraph, x, batch_sizes: Sequence[int]) -> np.ndarray:
    full = graph.run(x)
    for bs in batch_sizes:
        if not np.array_equal(run_rows(graph, x, bs), full):
            raise AssertionError(f"batch size {bs} changed the result")
    return full


# ---------------------------------------------------------------------------------------------------------
# T18 oracle CLI (§5): python3 intref.py --suite <dir> --batch 1,3,64,1000,4096 --order both > oracle.tsv

def oracle_suite(suite_dir: str, batches: Sequence[int], orders: Sequence[str], out=sys.stdout,
                 layers_out=None) -> None:
    import t18
    t18.oracle(suite_dir, batches, orders, out=out, layers_out=layers_out)


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="integer reference oracle (T18)")
    ap.add_argument("--suite", required=True, help="directory written by export.py --suite t18")
    ap.add_argument("--batch", default="1,3,64,1000,4096")
    ap.add_argument("--order", default="both", choices=["asis", "shuffled", "both"])
    ap.add_argument("--layers", help="also write per-layer digests (tsv) here")
    a = ap.parse_args(argv)
    orders = ["asis", "shuffled"] if a.order == "both" else [a.order]
    lf = open(a.layers, "w") if a.layers else None
    try:
        oracle_suite(a.suite, [int(b) for b in a.batch.split(",")], orders, layers_out=lf)
    finally:
        if lf:
            lf.close()
    return 0


def sha256(b: bytes) -> str:
    return hashlib.sha256(b).hexdigest()


if __name__ == "__main__":
    sys.exit(main())
