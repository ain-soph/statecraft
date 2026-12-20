"""T18 / X9 suite (DECISION.md v2 §5.1): positive and negative model packages, input rows, the oracle table and the
golden-vector directory committed in the repo.

    python3 export.py --suite t18 --seed 20261214 --rows 10000 --out "$P"           # packages, inputs, SHA256SUMS
    python3 intref.py --suite "$P" --batch 1,3,64,1000,4096 --order both > oracle.tsv
    python3 t18.py golden --suite "$P" --out golden/t18-v1                          # refresh the committed goldens

Suite directory ($P):
    suite.json                 packages (rows, input dtype / width, output row bytes), negatives (expected refusal)
    <pkg>.scim                 package (package.py layout)
    <pkg>.in                   input rows, row-major, little-endian in the package's input dtype
    perm-<rows>.u32            the fixed shuffle: row i of the shuffled order is original row perm[i]
    neg/<name>.scim            negative packages (exporter and loader must both refuse)
    SHA256SUMS                 sha256 of every file above (sha256sum format)

Oracle row format (§5.1): <pkg> <batch> <order> <requested backend> <actual_backend> <dot variant> <sha256>, where the
sha256 is over the output bytes with the shuffled order restored by the inverse permutation (so every line of one
package carries the same digest). Per-layer digests (to find the first differing layer) go to layers.tsv:
<pkg> <value id> <op kind> <op name> <sha256 of that value's bytes over all rows, original order>.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import shutil
import sys

import numpy as np

import bounds
import intref as I
import package as P

DEFAULT_SEED = 20261214
DEFAULT_ROWS = 10000
ROWS_OVERRIDE = {"w8a8_k200000": 4096}     # 200,000 input bytes a row: 4,096 rows = 819 MB (see README)
RAW_HEAD_ROWS = 64                         # input / output rows kept raw in the repo golden dir
RAW_PKG_MAX = 64 << 10                     # packages up to this size are kept raw in the repo golden dir
RAW_ROW_MAX = 256                          # ... and their head input / output rows when an input row is this small


def sha(b: bytes) -> str:
    return hashlib.sha256(b).hexdigest()


def _rng(seed: int, tag: str) -> np.random.Generator:
    return np.random.Generator(np.random.PCG64([seed, int.from_bytes(hashlib.sha256(tag.encode()).digest()[:8], "little")]))


# ---------------------------------------------------------------------------------------------------------
# package builders

def _w(rng, C, K, lo=-128, hi=127):
    return rng.integers(lo, hi, (C, K), endpoint=True)


def _mn(real: float) -> tuple[int, int]:
    return bounds.quantize_multiplier(real)


def _mn_vec(rng, C: int, real: float) -> tuple[np.ndarray, np.ndarray]:
    """Per-channel (M, n) around `real` (+-25%)."""
    out = [_mn(real * float(rng.uniform(0.75, 1.25))) for _ in range(C)]
    return np.array([m for m, _ in out]), np.array([n for _, n in out])


def _dot_scale(K: int, in_bits: int, out_bits: int) -> float:
    """A rescale that maps a random full-range dot product of length K to about a quarter of the output range."""
    a_rms = I.a_max(in_bits) / math.sqrt(3)
    acc_rms = math.sqrt(K) * a_rms * 74
    return (I.sat_lim(out_bits)[1] / 4) / acc_rms


def linear_op(rng, K, C, in_bits, out_bits, name, seg_len=0, w=None, bias=None, M=None, n=None) -> I.LinearOp:
    w = _w(rng, C, K) if w is None else w
    bias = rng.integers(-(1 << 16), 1 << 16, C) if bias is None else bias
    if out_bits == 32:
        M = n = np.zeros(0, dtype=np.int64)
        scales = np.array([0.01], dtype=np.float32)
    else:
        if M is None:
            M, n = _mn_vec(rng, C, _dot_scale(K, in_bits, out_bits))
        scales = np.full(C, 0.01, dtype=np.float32)
    return I.LinearOp(0, 0, np.asarray(w, dtype=np.int64), np.asarray(bias, dtype=np.int64), np.asarray(M),
                      np.asarray(n), in_bits, out_bits, seg_len, scales, name)


def build_small(seed):
    """§5.1 small: 24 -> 64 -> 64 -> 4, W8A8 + ReLU."""
    rng = _rng(seed, "small")
    ops = [linear_op(rng, 24, 64, 8, 8, "fc0"), I.ReluOp(0, 0, "relu0"),
           linear_op(rng, 64, 64, 8, 8, "fc1"), I.ReluOp(0, 0, "relu1"),
           linear_op(rng, 64, 4, 8, 16, "head")]
    return I.chain(ops, 8, 24, 1 / 64)


def _gelu_table(s_in: float, s_out: float) -> np.ndarray:
    xs = (np.arange(256) - 128) * s_in
    g = 0.5 * xs * (1 + np.tanh(math.sqrt(2 / math.pi) * (xs + 0.044715 * xs ** 3)))
    return np.clip(np.floor(g / s_out + 0.5), -127, 127).astype(np.int64)


def _exp_lut(step: float) -> np.ndarray:
    lut = np.floor(65535 * np.exp(-np.arange(256) * step) + 0.5).astype(np.int64)
    return np.clip(lut, 0, 65535)


def build_mid(seed):
    """§5.1 mid: LayerNorm_int (|beta| at 2^30, gamma -32768), W8A8, ReLU, W8A16 head, Softmax_int on i16 (ds=4) and
    on i8 (ds=0), LUT_i8 (GELU), ResAdd, MaskedSum, Concat, and an unsegmented single-scale i32 logits head."""
    rng = _rng(seed, "mid")
    D = 64
    s = 1 / 32
    V = [I.Value(8, D, s, "input")]
    ops = []

    def val(bits, width, scale=s):
        V.append(I.Value(bits, width, scale))
        return len(V) - 1

    gamma = rng.integers(-32768, 32767, D, endpoint=True)
    gamma[0], gamma[1] = -32768, 32767
    beta = rng.integers(-(1 << 15), 1 << 15, D)          # mostly inside the i8 range after requant
    beta[5], beta[6], beta[7] = 1 << 30, -(1 << 30), (1 << 30) - 1
    M, n = _mn(1 / 512)
    v1 = val(8, D)
    ops.append(I.LayerNormOp(0, v1, gamma, beta, M, n, 8, "ln0"))
    v2 = val(16, 48)
    l1 = linear_op(rng, D, 48, 8, 16, "fc1")
    l1.src, l1.dst = v1, v2
    ops.append(l1)
    v3 = val(16, 48)
    ops.append(I.ReluOp(v2, v3, "relu1"))
    v4 = val(16, 32)
    l2 = linear_op(rng, 48, 32, 16, 16, "w8a16_head")
    l2.src, l2.dst = v3, v4
    ops.append(l2)
    v5 = val(16, 32, 1 / 32767)
    ops.append(I.SoftmaxOp(v4, v5, _exp_lut(16 * 4e-4), 4, 16, "softmax_i16_ds4"))
    v6 = val(16, D, 1 / 32767)
    ops.append(I.SoftmaxOp(v1, v6, _exp_lut(s), 0, 8, "softmax_i8_ds0"))
    v7 = val(8, D)
    ops.append(I.LutOp(v1, v7, _gelu_table(s, s), "gelu"))
    v8 = val(8, D)
    ops.append(I.ResAddOp(v7, v1, v8, 8, "res"))
    v9 = val(16, 8)
    Mm, nm = _mn(24.0)
    ops.append(I.MaskedSumOp(v8, 0, 56, v9, 8, 8, 8, Mm, nm, 16, "pool"))
    v10 = val(32, 6)
    l3 = linear_op(rng, D, 6, 8, 32, "logits_i32")
    l3.src, l3.dst = v8, v10
    ops.append(l3)
    v11 = val(16, 40)
    ops.append(I.ConcatOp((v5, v9), v11, "cat"))
    return I.IntGraph(values=V, ops=ops, outputs=[v11, v6, v10, v4])


def build_k67(seed):
    """§5.1 GPU tail: unsegmented W8A8 K=67 (K % 4 = 3, the 3 tail weights non-zero), i32 fast path.
    Channel 0 reaches exactly INT32_MAX and channel 1 exactly -INT32_MAX on the all -128 row (fast-path bound)."""
    rng = _rng(seed, "k67")
    K, C = 67, 8
    w = _w(rng, C, K)
    w[w == 0] = 1
    edge = I.INT32_MAX - K * 128 * 127
    w[0], w[1] = -127, 127
    bias = rng.integers(-(1 << 16), 1 << 16, C)
    bias[0], bias[1] = edge, -edge
    M, n = _mn_vec(rng, C, _dot_scale(K, 8, 16))
    M[0], n[0] = _mn(2.0 ** -17)
    M[1], n[1] = _mn(2.0 ** -17)
    return I.chain([linear_op(rng, K, C, 8, 16, "k67", w=w, bias=bias, M=M, n=n)], 8, K, 1 / 64)


def build_w8a16_k4099(seed):
    """§5.1 long dot: W8A16 K=4,099, segments of 256 (16 + a 3-item tail). Channel 0: w = -128, every segment of the
    all -32768 row is exactly 2^30; channel 1: +127 / -127 halves (cancellation across segments); channel 3: bias
    INT32_MIN."""
    rng = _rng(seed, "w8a16_k4099")
    K, C = 4099, 4
    w = _w(rng, C, K)
    w[0] = -128
    w[1, :K // 2], w[1, K // 2:] = 127, -127
    bias = rng.integers(-(1 << 20), 1 << 20, C)
    bias[3] = I.INT32_MIN
    M, n = _mn_vec(rng, C, _dot_scale(K, 16, 16))
    M[0], n[0] = _mn(2.0 ** -20)
    return I.chain([linear_op(rng, K, C, 16, 16, "k4099", seg_len=256, w=w, bias=bias, M=M, n=n)], 16, K, 1 / 64)


# ---------------------------------------------------------------------------------------------------------
# SplitMix64 for w8a8_k200000: its package and inputs are too large to commit raw, so they come from a generator
# simple enough to rewrite in another language (golden/t18-v1/README.md "K=200,000 生成器" is the normative spec).
# Draw j (0-based) of a stream is a pure function of (state0, j): mix(state0 + (j + 1) * GAMMA mod 2^64).

U64 = (1 << 64) - 1
SM_GAMMA = 0x9E3779B97F4A7C15
SM_MUL1 = 0xBF58476D1CE4E5B9
SM_MUL2 = 0x94D049BB133111EB
K200K = 200000
K200K_TAG = "w8a8_k200000"                 # package stream; inputs use "input:" + K200K_TAG
K200K_MN = [(32768, 33), (32768, 32), (32768, 32), (56195, 24)]   # (M, n) per channel, constants
K200K_SMALL_MOD = 10                       # a random row is small iff its selector draw % 10 == 0
K200K_SMALL_SPAN = 17                      # small values: (draw >> 32) % 17 - 8, i.e. [-8, 8]


def sm_state0(seed: int, tag: str) -> int:
    """seed XOR (the first 8 bytes of sha256(tag in UTF-8) read as a little-endian u64)."""
    return (seed ^ int.from_bytes(hashlib.sha256(tag.encode()).digest()[:8], "little")) & U64


def sm_mix(z: int) -> int:
    z = ((z ^ (z >> 30)) * SM_MUL1) & U64
    z = ((z ^ (z >> 27)) * SM_MUL2) & U64
    return z ^ (z >> 31)


def sm_draws_ref(state0: int, start: int, count: int) -> list[int]:
    """Scalar reference: draws start .. start + count - 1."""
    return [sm_mix((state0 + (j + 1) * SM_GAMMA) & U64) for j in range(start, start + count)]


def sm_draws(state0: int, start: int, count: int) -> np.ndarray:
    """Vectorised draws start .. start + count - 1 (uint64; numpy uint64 arithmetic wraps mod 2^64)."""
    j = np.arange(start + 1, start + count + 1, dtype=np.uint64)
    z = np.uint64(state0) + j * np.uint64(SM_GAMMA)
    z = (z ^ (z >> np.uint64(30))) * np.uint64(SM_MUL1)
    z = (z ^ (z >> np.uint64(27))) * np.uint64(SM_MUL2)
    return z ^ (z >> np.uint64(31))


def sm_i8(d: np.ndarray) -> np.ndarray:
    """Uniform i8: the top 8 bits of the draw read as a two's-complement byte."""
    return (d >> np.uint64(56)).astype(np.uint8).view(np.int8)


def k200000_random_rows(seed: int, start: int, count: int) -> np.ndarray:
    """Random input rows start .. start + count - 1 (counted after the boundary rows) as int8 [count, K]. Random row
    r uses draws r*(K+1) .. r*(K+1)+K of the input stream: the first is the selector, then one draw per element."""
    s0 = sm_state0(seed, "input:" + K200K_TAG)
    out = np.empty((count, K200K), dtype=np.int8)
    for i in range(count):
        d = sm_draws(s0, (start + i) * (K200K + 1), K200K + 1)
        if int(d[0]) % K200K_SMALL_MOD == 0:
            out[i] = ((d[1:] >> np.uint64(32)) % np.uint64(K200K_SMALL_SPAN)).astype(np.int8) - 8
        else:
            out[i] = sm_i8(d[1:])
    return out


def build_w8a8_k200000(seed):
    """§5.1 long dot: W8A8 K=200,000, segments of 65,536 (3 + a 3,392-item tail). On the all -128 row channel 0 sums
    to 3,276,800,000 (> 2^31, wide requant) and channel 1 to exactly INT32_MIN; channel 2 alternates +127 / -127 by
    segment (cancellation). Channel 3's weights and the biases of channels 2 and 3 come from the SplitMix64 package
    stream (draws 0 .. K-1: weights, K and K+1: biases); every (M, n) is a constant (K200K_MN)."""
    s0 = sm_state0(seed, K200K_TAG)
    K, C = K200K, 4
    w = np.empty((C, K), dtype=np.int64)
    w[0] = -128
    w[1] = 0
    w[1, :132104] = 127
    for i, (s, e) in enumerate(I.segments(K, 65536)):
        w[2, s:e] = 127 if i % 2 == 0 else -127
    w[3] = sm_i8(sm_draws(s0, 0, K))
    b = sm_draws(s0, K, 2)
    bias = np.array([0, -1024, int(b[0] >> np.uint64(43)) - (1 << 20), int(b[1] >> np.uint64(43)) - (1 << 20)],
                    dtype=np.int64)
    assert -128 * 127 * 132104 - 1024 == I.INT32_MIN
    M = np.array([m for m, _ in K200K_MN], dtype=np.int64)
    n = np.array([k for _, k in K200K_MN], dtype=np.int64)
    return I.chain([linear_op(None, K, C, 8, 16, "k200000", seg_len=65536, w=w, bias=bias, M=M, n=n)], 8, K, 1 / 64)


EDGE_MN = [(32768, 16), (32769, 1), (65535, 62), (1, 62), (49152, 17), (65535, 15), (32768, 8), (32768, 7),
           (65535, 7), (32768, 14), (32768, 14), (65535, 15)]


def build_edge(seed):
    """Requant edges at package level: acc = x0 (x0 + 127 * x1 (+ 128) on the last three channels) through a fixed
    (M, n) per channel: exact positive / negative ties (n = 16, n = 1), n = 62 (M normalised and M = 1), i16
    saturation of -32768 to -32767 and of +32768 to +32767, and an i8 output head saturating -128 to -127."""
    C = len(EDGE_MN)
    w = np.zeros((C, 2), dtype=np.int64)
    w[:, 0] = 1
    w[-3:, 1] = 127
    bias = np.zeros(C, dtype=np.int64)
    bias[-2] = 128
    la = I.LinearOp(0, 1, w, bias, np.array([m for m, _ in EDGE_MN]), np.array([k for _, k in EDGE_MN]), 8, 16, 0,
                    np.full(C, 0.01, np.float32), "edge_i16")
    lb = I.LinearOp(0, 2, np.array([[1, 0], [0, 1]]), np.zeros(2, dtype=np.int64), np.array([32768, 32768]),
                    np.array([15, 15]), 8, 8, 0, np.full(2, 0.01, np.float32), "edge_i8")
    V = [I.Value(8, 2, 1 / 64, "input"), I.Value(16, C), I.Value(8, 2)]
    return I.IntGraph(values=V, ops=[la, lb], outputs=[1, 2])


POSITIVE = {
    "small": build_small,
    "mid": build_mid,
    "w8a16_k4099": build_w8a16_k4099,
    "w8a8_k200000": build_w8a8_k200000,
    "w8a8_k67": build_k67,
    "edge": build_edge,
}


# ---------------------------------------------------------------------------------------------------------
# negative packages: (name, expected refusal, builder). Each builder returns a graph that the exporter refuses;
# the file is written without checks (package.encode with the exporter's own failing proof records).

def _neg_over_bound(seed):
    """The Q1 NARROW counterexample: W8A16 K=512, w = 127, bias 2^24, declared on the i32 fast path. With A_max
    32768 the bound is 2^31 = INT32_MAX + 1 (needs segmenting); with the old 32767 it was 2,147,418,624 (passed)."""
    op = I.LinearOp(0, 0, np.full((1, 512), 127), np.array([1 << 24]), np.array([32768]), np.array([40]), 16, 16, 0,
                    np.full(1, 0.01, np.float32), "k512")
    return I.chain([op], 16, 512)


def _neg_noncanonical(seed):
    g = build_small(seed)
    g.ops[0].M = g.ops[0].M.copy()
    g.ops[0].n = g.ops[0].n.copy()
    g.ops[0].M[3], g.ops[0].n[3] = 16384, int(g.ops[0].n[3]) - 1        # same factor, M < 32768 with n < 62
    return g


def _neg_shift(seed):
    g = build_small(seed)
    g.ops[4].n = g.ops[4].n.copy()
    g.ops[4].n[0] = 63
    return g


def _neg_beta(seed):
    g = build_mid(seed)
    g.ops[0].beta = g.ops[0].beta.copy()
    g.ops[0].beta[5] = (1 << 30) + 1
    return g


def _neg_ds_i8(seed):
    g = build_mid(seed)
    g.ops[5].ds = 1                       # softmax on i8 input must have ds = 0
    return g


def _neg_ds_i16(seed):
    g = build_mid(seed)
    g.ops[4].ds = 9                       # softmax on i16 input: ds <= 8
    return g


def _neg_i32_segmented(seed):
    rng = _rng(seed, "neg_i32_seg")
    op = linear_op(rng, 600, 4, 16, 32, "head_seg", seg_len=256)
    return I.chain([op], 16, 600)


def _neg_i32_multiscale(seed):
    g = build_mid(seed)
    g.ops[9].w_scales = np.full(6, 0.01, np.float32)
    return g


NEGATIVE = [
    ("over_bound", "proof: dot_max > INT32_MAX on a fast-path layer", _neg_over_bound),
    ("noncanonical_mn", "(M, n) not canonical", _neg_noncanonical),
    ("shift_range", "shift outside [1, 62]", _neg_shift),
    ("ln_beta", "|beta| > 2^30", _neg_beta),
    ("softmax_ds_i8", "ds != 0 on i8 input", _neg_ds_i8),
    ("softmax_ds_i16", "ds > 8 on i16 input", _neg_ds_i16),
    ("i32_head_segmented", "i32 head on a segmented layer", _neg_i32_segmented),
    ("i32_head_multiscale", "i32 head with per-channel weight scales", _neg_i32_multiscale),
    # "truncated" is made from the small package's bytes (file property, the exporter never writes it)
]


def negative_bytes(seed: int) -> dict:
    out = {}
    for name, _, build in NEGATIVE:
        g = build(seed)
        out[name] = P.encode(g, bounds.prove_graph(g, refuse=False) if _valid(g) else [_proof_or_empty(g, op)
                                                                                         for op in g.ops])
    small = P.write_package(build_small(seed))
    out["truncated"] = small[:-7]
    return out


def _valid(g) -> bool:
    try:
        g.validate()
        return True
    except I.IntSpecError:
        return False


def _proof_or_empty(g, op):
    try:
        return bounds.prove_op(g, op)
    except Exception:  # noqa: BLE001
        return bounds.OpProof(name=op.name, kind=op.kind)


# ---------------------------------------------------------------------------------------------------------
# inputs

def first_linear(graph):
    for op in graph.ops:
        if isinstance(op, I.LinearOp) and op.src == 0:
            return op
    return None


def input_rows(graph: I.IntGraph, rows: int, seed: int, tag: str) -> np.ndarray:
    """Boundary rows first (§5.1 "边界输入"), then random rows (90 % uniform over the full range, 10 % small).
    w8a8_k200000's random rows come from SplitMix64 (k200000_random_rows), the others from numpy."""
    bits, K = graph.in_bits, graph.values[0].width
    lo, hi = I.in_lim(bits)
    edge = [np.zeros(K), np.full(K, lo), np.full(K, hi), np.full(K, -hi),
            np.resize([lo, hi], K), np.resize([hi, lo], K), np.full(K, 5), np.full(K, -3), np.arange(K) % 7 - 3]
    oh = np.zeros(K)
    oh[0] = lo
    edge.append(oh)
    oh = np.zeros(K)
    oh[-1] = hi
    edge.append(oh)
    lin = first_linear(graph)
    if lin is not None:
        for c in range(min(4, lin.w.shape[0])):
            s = np.where(lin.w[c] >= 0, 1, -1)
            edge.append(np.where(s > 0, hi, lo))           # largest positive accumulator of channel c
            edge.append(np.where(s > 0, lo, hi))           # largest negative
    if tag == "edge":                                      # exhaustive x0 against a few x1
        for x1 in (lo, -1, 0, 1, hi):
            for x0 in range(lo, hi + 1):
                edge.append(np.array([x0, x1]))
    E = np.array(edge, dtype=np.int64)[:rows]
    R = rows - len(E)
    if tag == K200K_TAG:                                   # SplitMix64 rows (README "K=200,000 生成器")
        return np.concatenate([E, k200000_random_rows(seed, 0, max(R, 0))]).astype(np.int64)
    rng = _rng(seed, "input:" + tag)
    x = np.empty((max(R, 0), K), dtype=np.int64)
    if R > 0:
        x[:] = rng.integers(lo, hi, (R, K), endpoint=True)
        small = rng.random(R) < 0.1
        x[small] = rng.integers(-8, 8, (int(small.sum()), K), endpoint=True)
    return np.concatenate([E, x]).astype(np.int64)


def in_dtype(bits: int) -> str:
    return "<i1" if bits == 8 else "<i2"


def perm(rows: int, seed: int) -> np.ndarray:
    return _rng(seed, f"perm:{rows}").permutation(rows).astype(np.uint32)


# ---------------------------------------------------------------------------------------------------------
# export side: python3 export.py --suite t18 --seed S --rows N --out DIR

def export_suite(out: str, seed: int = DEFAULT_SEED, rows: int = DEFAULT_ROWS, only=None, log=print) -> dict:
    os.makedirs(os.path.join(out, "neg"), exist_ok=True)
    meta = {"suite": "t18", "seed": seed, "rows": rows, "spec": "DECISION.md v2 §5.1", "format": P.FORMAT_VERSION,
            "contract": P.CONTRACT_VERSION, "packages": {}, "negatives": {}}
    files = []
    perms = set()
    for name, build in POSITIVE.items():
        if only and name not in only:
            continue
        g = build(seed)
        data = P.write_package(g)                                   # exporter checks (refuses on failure)
        g2, proofs = P.read_package(data)                           # loader re-checks independently
        r = min(rows, ROWS_OVERRIDE.get(name, rows))
        x = input_rows(g, r, seed, name)
        _write(out, f"{name}.scim", data, files)
        _write(out, f"{name}.in", x.astype(in_dtype(g.in_bits)).tobytes(), files)
        perms.add(r)
        meta["packages"][name] = {
            "rows": r, "in_bits": g.in_bits, "in_width": g.values[0].width, "out_row_bytes": g.out_row_bytes(),
            "outputs": [[g.values[o].bits, g.values[o].width] for o in g.outputs], "bytes": len(data),
            "ops": [{"name": op.name, "kind": op.kind, "tier": p.tier, "dst": op.dst} for op, p in zip(g2.ops, proofs)],
            "segmented": any(p.tier == "segmented" for p in proofs)}
        log(f"package {name}: {len(data)} bytes, {r} rows")
    for r in sorted(perms):
        _write(out, f"perm-{r}.u32", perm(r, seed).astype("<u4").tobytes(), files)
    expected = {n: why for n, why, _ in NEGATIVE}
    expected["truncated"] = "file length != header (truncated)"
    for name, data in negative_bytes(seed).items():
        _write(out, f"neg/{name}.scim", data, files)
        meta["negatives"][name] = {"expect": expected[name], "bytes": len(data)}
    _write(out, "suite.json", (json.dumps(meta, indent=1, sort_keys=True) + "\n").encode(), files)
    write_sums(out, files)
    return meta


def _write(out, rel, data: bytes, files: list) -> None:
    with open(os.path.join(out, rel), "wb") as f:
        f.write(data)
    files.append(rel)


def write_sums(out: str, files) -> None:
    lines = []
    for rel in sorted(set(files)):
        with open(os.path.join(out, rel), "rb") as f:
            lines.append(f"{sha(f.read())}  {rel}\n")
    with open(os.path.join(out, "SHA256SUMS"), "w") as f:
        f.writelines(lines)


# ---------------------------------------------------------------------------------------------------------
# oracle side: python3 intref.py --suite DIR --batch ... --order both

def load_inputs(d: str, name: str, info: dict) -> np.ndarray:
    raw = np.fromfile(os.path.join(d, f"{name}.in"), dtype=in_dtype(info["in_bits"]))
    return raw.reshape(info["rows"], info["in_width"]).astype(np.int64)


def oracle(d: str, batches, orders, out=sys.stdout, layers_out=None, write_out: bool = False) -> dict:
    meta = json.load(open(os.path.join(d, "suite.json")))
    digests = {}
    for name, info in meta["packages"].items():
        graph, _ = P.load(os.path.join(d, f"{name}.scim"))
        x = load_inputs(d, name, info)
        pm = np.fromfile(os.path.join(d, f"perm-{info['rows']}.u32"), dtype="<u4").astype(np.int64)
        inv = np.argsort(pm)
        ref = None
        for b in batches:
            for o in orders:
                xo = x[pm] if o == "shuffled" else x
                y = I.run_rows(graph, xo, b)
                if o == "shuffled":
                    y = y[inv]
                ob = graph.output_bytes(y)
                if ref is None:
                    ref = ob
                elif ob != ref:
                    raise AssertionError(f"{name}: batch {b} order {o} differs from the first oracle pass")
                print(f"{name}\t{b}\t{o}\toracle\toracle\t-\t{sha(ob)}", file=out, flush=True)
        digests[name] = sha(ref)
        if write_out:
            with open(os.path.join(d, f"{name}.out"), "wb") as f:
                f.write(ref)
        if layers_out is not None:
            for vid, op, h in layer_digests(graph, x):
                print(f"{name}\t{vid}\t{op.kind}\t{op.name}\t{h}", file=layers_out, flush=True)
    return digests


def value_bytes(v: I.Value, a: np.ndarray) -> bytes:
    return np.ascontiguousarray(a.astype(f"<i{v.bits // 8}")).tobytes()


def layer_digests(graph: I.IntGraph, x: np.ndarray, chunk: int = 1024):
    hs = {op.dst: hashlib.sha256() for op in graph.ops}
    for i in range(0, len(x), chunk):
        vals = graph.run_values(x[i:i + chunk])
        for op in graph.ops:
            hs[op.dst].update(value_bytes(graph.values[op.dst], vals[op.dst]))
    return [(op.dst, op, hs[op.dst].hexdigest()) for op in graph.ops]


def check_negatives(d: str) -> list[tuple[str, str, str]]:
    """Loader side of every negative package: (name, expected, loader error). Raises if one is accepted."""
    meta = json.load(open(os.path.join(d, "suite.json")))
    res = []
    for name, info in meta["negatives"].items():
        data = open(os.path.join(d, "neg", f"{name}.scim"), "rb").read()
        try:
            P.read_package(data)
        except P.PackageError as e:
            res.append((name, info["expect"], str(e)))
            continue
        raise AssertionError(f"negative package {name} was accepted by the loader")
    return res


# ---------------------------------------------------------------------------------------------------------
# op-level vectors (unit vectors for the Rust kernels, independent of any package)

def op_vectors(seed: int) -> dict[str, str]:
    rng = _rng(seed, "ops")
    out = {}
    # requant: acc M n out_bits y
    rows = []
    accs = [0, 1, -1, 2, -2, 3, -3, I.INT32_MIN, I.INT32_MAX, I.INT32_MIN + 1, 1 << 30, -(1 << 30), 3276800000,
            -3276800000, (1 << 40) + (1 << 31), -((1 << 40) + (1 << 31)), 65535, -65536]
    mns = [(32768, 15), (32768, 16), (32769, 1), (65535, 1), (65535, 62), (1, 62), (32767, 62), (32768, 31),
           (65535, 31), (32768, 32), (49152, 17), (32768, 17)]
    cand = [(a, m, n) for a in accs for m, n in mns]
    # exact ties of both signs (acc * M = odd * 2^(n-1)): odd M with acc = odd * 2^(n-1); M = 2^15 with
    # acc = odd * 2^(n-16)
    for n in (1, 2, 15, 16, 17, 31, 32, 33, 40):
        for k in (1, 3, 5, 1001):
            for m in (32769, 49153, 65535):
                cand += [(k << (n - 1), m, n), (-(k << (n - 1)), m, n)]
            if n >= 16:
                cand += [(k << (n - 16), 32768, n), (-(k << (n - 16)), 32768, n)]
    for _ in range(3000):
        a = int(rng.integers(-(1 << 41), 1 << 41)) if rng.random() < 0.3 else int(rng.integers(I.INT32_MIN, I.INT32_MAX, endpoint=True))
        m = int(rng.integers(32768, 65535, endpoint=True))
        n = int(rng.integers(1, 62, endpoint=True))
        cand.append((a, m, n))
    for a, m, n in cand:
        for ob in (8, 16):
            try:
                y = int(I.requant(a, m, n, ob))
            except I.IntRangeError:
                continue
            assert y == I.requant_digits(a, m, n, ob)
            rows.append(f"{a}\t{m}\t{n}\t{ob}\t{y}\n")
    out["requant.tsv"] = "acc\tM\tn\tout_bits\ty\n" + "".join(rows)
    # div_trunc: a b q
    rows = []
    for a in [0, 1, -1, 7, -7, 8, -8, I.INT32_MAX, I.INT32_MIN, -(1 << 30) - 1] + rng.integers(-(1 << 31), 1 << 31, 500).tolist():
        for b in [1, 2, 3, 7, 255, 4096, I.INT32_MAX]:
            rows.append(f"{a}\t{b}\t{int(I.div_trunc(a, b))}\n")
    out["div_trunc.tsv"] = "a\tb\tq\n" + "".join(rows)
    # isqrt: 0..1023, k^2 - 1, k^2, k^2 + 1 for every k <= 255, and the top of the LayerNorm domain (65026)
    k = np.arange(1, 256)
    v = np.unique(np.concatenate([np.arange(1024), k * k - 1, k * k, k * k + 1, np.arange(65000, 65536)]))
    out["isqrt.tsv"] = "v\tisqrt\n" + "".join(f"{a}\t{b}\n" for a, b in zip(v.tolist(), I.isqrt(v).tolist()))
    return out


# ---------------------------------------------------------------------------------------------------------
# repo golden directory

def make_golden(suite: str, out: str, batches, orders) -> None:
    os.makedirs(os.path.join(out, "raw", "neg"), exist_ok=True)
    os.makedirs(os.path.join(out, "ops"), exist_ok=True)
    meta = json.load(open(os.path.join(suite, "suite.json")))
    with open(os.path.join(out, "oracle.tsv"), "w") as fo, open(os.path.join(out, "layers.tsv"), "w") as fl:
        oracle(suite, batches, orders, out=fo, layers_out=fl, write_out=True)
    with open(os.path.join(out, "negatives.tsv"), "w") as f:
        for name, exp, err in check_negatives(suite):
            f.write(f"{name}\t{exp}\t{err}\n")
    sums = {}
    for name, info in meta["packages"].items():
        x = open(os.path.join(suite, f"{name}.in"), "rb").read()
        y = open(os.path.join(suite, f"{name}.out"), "rb").read()
        pk = open(os.path.join(suite, f"{name}.scim"), "rb").read()
        sums[f"{name}.out"] = sha(y)
        inb = info["in_width"] * info["in_bits"] // 8
        h = min(RAW_HEAD_ROWS, info["rows"])
        if len(pk) <= RAW_PKG_MAX:
            open(os.path.join(out, "raw", f"{name}.scim"), "wb").write(pk)
        if len(pk) <= RAW_PKG_MAX and inb <= RAW_ROW_MAX:
            open(os.path.join(out, "raw", f"{name}.head{h}.in"), "wb").write(x[:h * inb])
            open(os.path.join(out, "raw", f"{name}.head{h}.out"), "wb").write(y[:h * info["out_row_bytes"]])
    for name in meta["negatives"]:
        shutil.copy(os.path.join(suite, "neg", f"{name}.scim"), os.path.join(out, "raw", "neg", f"{name}.scim"))
    # SHA256SUMS: the suite's files + the oracle outputs (outputs are not in the suite dir's SHA256SUMS)
    lines = open(os.path.join(suite, "SHA256SUMS")).read().splitlines(keepends=True)
    lines += [f"{h}  {rel}\n" for rel, h in sorted(sums.items())]
    open(os.path.join(out, "SHA256SUMS"), "w").writelines(sorted(lines, key=lambda s: s.split("  ", 1)[1]))
    shutil.copy(os.path.join(suite, "suite.json"), os.path.join(out, "suite.json"))
    for fn, text in op_vectors(meta["seed"]).items():
        open(os.path.join(out, "ops", fn), "w").write(text)
    raw = sorted(os.path.relpath(os.path.join(dp, f), out) for dp, _, fs in os.walk(os.path.join(out, "raw")) for f in fs)
    raw += sorted(os.path.join("ops", f) for f in os.listdir(os.path.join(out, "ops")))
    with open(os.path.join(out, "RAW-SHA256SUMS"), "w") as f:
        for rel in raw:
            f.write(f"{sha(open(os.path.join(out, rel), 'rb').read())}  {rel}\n")


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="T18 suite tools")
    sub = ap.add_subparsers(dest="cmd", required=True)
    g = sub.add_parser("golden", help="oracle + negatives + raw small vectors into the repo golden dir")
    g.add_argument("--suite", required=True)
    g.add_argument("--out", required=True)
    g.add_argument("--batch", default="1,3,64,1000,4096")
    g.add_argument("--order", default="both", choices=["asis", "shuffled", "both"])
    a = ap.parse_args(argv)
    orders = ["asis", "shuffled"] if a.order == "both" else [a.order]
    make_golden(a.suite, a.out, [int(b) for b in a.batch.split(",")], orders)
    return 0


if __name__ == "__main__":
    sys.exit(main())
