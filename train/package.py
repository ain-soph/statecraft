"""Model package bytes (DRAFT layout, see PACKAGE-LAYOUT-draft.md; to be confirmed in the
three-party kernel review round with I1/I2). DECISION.md v2 §2.2, §3 item 10.

write_package = exporter side: graph -> validate -> proofs (refuse on failure) -> bytes.
read_package  = loader side: bytes -> strict parse -> validate -> recompute every proof -> require the stored records
                to be identical and every bound to hold. Both sides refuse independently.

Everything is little-endian; every record starts on a 4-byte boundary and all padding / reserved bytes are zero.
The sha256 of a package is taken over the whole file (§2.2) and is not stored in it.
"""
from __future__ import annotations

import struct

import numpy as np

import bounds
import intref as I

MAGIC = b"SCIM"
FORMAT_VERSION = 1
CONTRACT_VERSION = 1             # quant contract: DECISION v2 §2.4, ops-full-v1
MAX_BYTES = 32 << 20             # single package <= 32 MiB (§2.2)
HEADER = struct.Struct("<4sHHQIIII")          # magic, format, contract, file_len, n_values, n_ops, n_outputs, flags

OPCODES = {"linear": 1, "relu": 2, "lut_i8": 3, "softmax": 4, "layernorm": 5, "resadd": 6, "masked_sum": 7,
           "concat": 8, "embedding": 9, "batch_matmul": 10, "gather": 11, "group_linear": 12,
           "group_layernorm": 13, "masked_softmax": 14}
KINDS = {v: k for k, v in OPCODES.items()}

# proof item keys (u32 ids in the package)
ITEM_KEYS = ["k", "dot_max", "seg_len", "seg_count", "seg_max", "wide_max", "requant_max", "ln_sum_max",
             "ln_diff_max", "ln_sumsq_max", "isqrt_in_max", "isqrt_iter_max", "sigma_max", "ln_cg_max", "ln_beta_max",
             "ln_z_max", "sm_diff_max", "sm_sum_max", "sm_num_max", "ms_sum_max", "ra_sum_max"]
ITEM_ID = {k: i + 1 for i, k in enumerate(ITEM_KEYS)}


class PackageError(ValueError):
    """The loader refuses the package (format, structure or proof)."""


def _pad4(b: bytes) -> bytes:
    return b + b"\0" * (-len(b) % 4)


def _arr(a, dt: str) -> bytes:
    return _pad4(np.ascontiguousarray(np.asarray(a).astype(dt)).tobytes())


def _f32bits(x: float) -> int:
    return struct.unpack("<I", struct.pack("<f", float(x)))[0]


# ---------------------------------------------------------------------------------------------------------
# encode

def _op_body(op) -> bytes:
    u = lambda *v: struct.pack(f"<{len(v)}I", *v)  # noqa: E731
    if isinstance(op, I.BatchMatMulOp):
        return u(op.a, op.b, op.dst, op.batch, op.rows, op.inner, op.cols) + struct.pack("<HBB", op.M, op.n, 0)
    if isinstance(op, I.GatherOp):
        return u(op.src, op.dst, len(op.indices)) + _arr(op.indices, "<u4")
    prefix = u(op.groups) if isinstance(op, (I.GroupLinearOp, I.GroupLayerNormOp)) else b""
    if isinstance(op, I.MaskedSoftmaxOp):
        prefix = u(op.groups, op.mask)
    if isinstance(op, I.LinearOp):
        C, K = np.shape(op.w)
        scales = np.asarray(op.w_scales, dtype=np.float32).ravel()
        body = u(op.src, op.dst) + struct.pack("<BBH", op.in_bits, op.out_bits, 0) + u(K, C, op.seg_len, scales.size)
        body += _arr(scales, "<f4") + _arr(op.w, "<i1") + _arr(op.bias, "<i4")
        if op.out_bits != 32:
            body += _arr(op.M, "<u2") + _arr(op.n, "<u1")
        return prefix + body
    if isinstance(op, I.ReluOp):
        return u(op.src, op.dst)
    if isinstance(op, I.LutOp):
        return u(op.src, op.dst) + _arr(op.table, "<i1")
    if isinstance(op, I.SoftmaxOp):
        return prefix + u(op.src, op.dst) + struct.pack("<BBH", op.in_bits, op.ds, 0) + _arr(op.lut, "<u2")
    if isinstance(op, I.LayerNormOp):
        D = int(np.size(op.gamma))
        return prefix + (u(op.src, op.dst) + struct.pack("<BBH", op.out_bits, int(op.n), int(op.M)) + u(D)
                + _arr(op.gamma, "<i2") + _arr(op.beta, "<i4"))
    if isinstance(op, I.ResAddOp):
        return u(op.a, op.b, op.dst) + struct.pack("<BBH", op.bits, 0, 0)
    if isinstance(op, I.MaskedSumOp):
        return (u(op.src, op.mask_src, op.mask_col, op.dst, op.N, op.F)
                + struct.pack("<BBH", op.in_bits, op.out_bits, int(op.M)) + struct.pack("<BBH", int(op.n), 0, 0))
    if isinstance(op, I.ConcatOp):
        return u(op.dst, len(op.parts), *op.parts)
    if isinstance(op, I.EmbeddingOp):
        V, E = np.shape(op.table)
        return (u(op.col, op.dst) + struct.pack("<BBH", op.table_bits, 0, 0) + u(V, E)
                + _arr(op.table, "<i1" if op.table_bits == 8 else "<i2"))
    raise PackageError(f"{type(op).__name__} has no encoding")


def encode(graph: I.IntGraph, proofs: list) -> bytes:
    """Bytes of `graph` with the given proof records. No checks (write_package checks; negative test packages are
    made by calling this directly)."""
    body = b""
    for v in graph.values:
        body += struct.pack("<BBHII", v.bits, 0, 0, v.width, _f32bits(v.scale))
    for op in graph.ops:
        name = _pad4(op.name.encode("ascii"))
        b = _op_body(op)
        body += struct.pack("<HHIHH", OPCODES[op.kind], 0, len(b), len(op.name), 0) + name + b
    body += struct.pack(f"<{len(graph.outputs)}I", *graph.outputs)
    for p in proofs:
        body += struct.pack("<I", len(p.items))
        for k, v, l in p.items:
            body += struct.pack("<IQQ", ITEM_ID[k], v, l)
    total = HEADER.size + len(body)
    return HEADER.pack(MAGIC, FORMAT_VERSION, graph.contract, total, len(graph.values), len(graph.ops),
                       len(graph.outputs), 0) + body


def write_package(graph: I.IntGraph, path: str | None = None) -> bytes:
    """Exporter: validate, prove (BoundError on any failing bound or rule), encode, check the size cap, write."""
    proofs = bounds.prove_graph(graph, refuse=True)
    data = encode(graph, proofs)
    if len(data) > MAX_BYTES:
        raise bounds.BoundError(f"package {len(data)} bytes > {MAX_BYTES}")
    if path:
        with open(path, "wb") as f:
            f.write(data)
    return data


# ---------------------------------------------------------------------------------------------------------
# decode (loader)

class _R:
    def __init__(self, data: bytes, pos: int = 0, end: int | None = None):
        self.d, self.p, self.end = data, pos, len(data) if end is None else end

    def take(self, n: int) -> bytes:
        if n < 0 or self.p + n > self.end:
            raise PackageError(f"truncated: need {n} bytes at {self.p}, record ends at {self.end}")
        b = self.d[self.p:self.p + n]
        self.p += n
        return b

    def u(self, fmt: str):
        s = struct.Struct("<" + fmt)
        return s.unpack(self.take(s.size))

    def arr(self, count: int, dt: str) -> np.ndarray:
        size = count * np.dtype(dt).itemsize
        a = np.frombuffer(self.take(size), dtype=dt).astype(np.int64 if dt[-2] != "f" else np.float32)
        pad = self.take(-size % 4)
        if pad.strip(b"\0"):
            raise PackageError("non-zero padding")
        return a


def _zero(*vals):
    if any(vals):
        raise PackageError("reserved field not zero")


def _bits(b: int, allowed=(8, 16, 32)) -> int:
    if b not in allowed:
        raise PackageError(f"dtype bits {b}")
    return b


def _decode_op(kind: str, r: _R, name: str, values):
    if kind == "batch_matmul":
        a, b, dst, batch, rows, inner, cols, M, n, zero = r.u("7IHBB")
        _zero(zero)
        if dst >= len(values):
            raise PackageError("matrix output index")
        return I.BatchMatMulOp(a, b, dst, batch, rows, inner, cols, M, n, values[dst].bits, name)
    if kind == "gather":
        src, dst, count = r.u("3I")
        return I.GatherOp(src, dst, r.arr(count, "<u4"), name)
    if kind in ("group_linear", "group_layernorm", "masked_softmax"):
        groups, = r.u("I")
        if kind == "masked_softmax":
            mask, = r.u("I")
            layer = _decode_op("softmax", r, name, values)
            return I.MaskedSoftmaxOp(**vars(layer), groups=groups, mask=mask)
        layer = _decode_op(kind[6:], r, name, values)
        cls = I.GroupLinearOp if kind == "group_linear" else I.GroupLayerNormOp
        return cls(**vars(layer), groups=groups)
    if kind == "linear":
        src, dst = r.u("2I")
        in_bits, out_bits, z = r.u("BBH")
        _zero(z)
        K, C, seg_len, ns = r.u("4I")
        if K < 1 or C < 1 or K > I.K_MAX or C * K > I.INT32_MAX:
            raise PackageError(f"linear shape {C}x{K}")
        scales = r.arr(ns, "<f4")
        w = r.arr(C * K, "<i1").reshape(C, K)
        bias = r.arr(C, "<i4")
        if out_bits == 32:
            M = n = np.zeros(0, dtype=np.int64)
        else:
            M, n = r.arr(C, "<u2"), r.arr(C, "<u1")
        return I.LinearOp(src, dst, w, bias, M, n, _bits(in_bits, (8, 16)), _bits(out_bits), seg_len, scales, name)
    if kind == "relu":
        return I.ReluOp(*r.u("2I"), name=name)
    if kind == "lut_i8":
        src, dst = r.u("2I")
        return I.LutOp(src, dst, r.arr(256, "<i1"), name)
    if kind == "softmax":
        src, dst = r.u("2I")
        in_bits, ds, z = r.u("BBH")
        _zero(z)
        return I.SoftmaxOp(src, dst, r.arr(256, "<u2"), ds, _bits(in_bits, (8, 16)), name)
    if kind == "layernorm":
        src, dst = r.u("2I")
        out_bits, n, M = r.u("BBH")
        (D,) = r.u("I")
        if not 1 <= D <= I.NORM_D_MAX:
            raise PackageError(f"layernorm D = {D}")
        return I.LayerNormOp(src, dst, r.arr(D, "<i2"), r.arr(D, "<i4"), M, n, _bits(out_bits, (8, 16)), name)
    if kind == "resadd":
        a, b, dst = r.u("3I")
        bits, z1, z2 = r.u("BBH")
        _zero(z1, z2)
        return I.ResAddOp(a, b, dst, _bits(bits, (8, 16)), name)
    if kind == "masked_sum":
        src, ms, mc, dst, N, F = r.u("6I")
        in_bits, out_bits, M = r.u("BBH")
        n, z1, z2 = r.u("BBH")
        _zero(z1, z2)
        return I.MaskedSumOp(src, ms, mc, dst, N, F, _bits(in_bits, (8, 16)), M, n, _bits(out_bits, (8, 16)), name)
    if kind == "concat":
        dst, cnt = r.u("2I")
        if not 1 <= cnt <= 1024:
            raise PackageError("concat part count")
        return I.ConcatOp(tuple(r.u(f"{cnt}I")), dst, name)
    if kind == "embedding":
        col, dst = r.u("2I")
        tb, z1, z2 = r.u("BBH")
        _zero(z1, z2)
        V, E = r.u("2I")
        if V < 1 or E < 1 or V * E > I.INT32_MAX:
            raise PackageError("embedding shape")
        t = r.arr(V * E, "<i1" if tb == 8 else "<i2").reshape(V, E)
        return I.EmbeddingOp(col, dst, t, _bits(tb, (8, 16)), name)
    raise PackageError(f"opcode {kind}")


def decode(data: bytes) -> tuple[I.IntGraph, list]:
    """Strict parse. Returns the graph and the stored proof items per op ([(key, value, limit)])."""
    if len(data) > MAX_BYTES:
        raise PackageError(f"package {len(data)} bytes > {MAX_BYTES}")
    if len(data) < HEADER.size:
        raise PackageError("truncated header")
    magic, fmt, contract, total, nv, no, nout, flags = HEADER.unpack_from(data, 0)
    if magic != MAGIC:
        raise PackageError("bad magic")
    if fmt != FORMAT_VERSION or contract not in (1, 2):
        raise PackageError(f"format {fmt} / contract {contract} not supported")
    if total != len(data):
        raise PackageError(f"file length {len(data)} != header {total} (truncated or trailing bytes)")
    _zero(flags)
    if not 1 <= nv <= 65536 or not 1 <= no <= 65536 or not 1 <= nout <= 256:
        raise PackageError("counts")
    r = _R(data, HEADER.size)
    values = []
    for _ in range(nv):
        bits, z1, z2, width, sbits = r.u("BBHII")
        _zero(z1, z2)
        if width < 1:
            raise PackageError("value width")
        values.append(I.Value(_bits(bits), width, struct.unpack("<f", struct.pack("<I", sbits))[0]))
    ops = []
    for _ in range(no):
        code, flags_, blen, nlen, z = r.u("HHIHH")
        _zero(flags_, z)
        if code not in KINDS or blen % 4:
            raise PackageError(f"op code {code} / body length {blen}")
        name = r.take(nlen).decode("ascii", errors="strict")
        if r.take(-nlen % 4).strip(b"\0"):
            raise PackageError("non-zero padding")
        sub = _R(data, r.p, r.p + blen)
        r.take(blen)
        ops.append(_decode_op(KINDS[code], sub, name, values))
        if sub.p != sub.end:
            raise PackageError(f"op {name}: {sub.end - sub.p} unread body bytes")
    outputs = list(r.u(f"{nout}I"))
    stored = []
    for _ in range(no):
        (cnt,) = r.u("I")
        if cnt > len(ITEM_KEYS):
            raise PackageError("proof item count")
        items = []
        for _ in range(cnt):
            kid, v, l = r.u("IQQ")
            if not 1 <= kid <= len(ITEM_KEYS):
                raise PackageError(f"proof item key {kid}")
            items.append((ITEM_KEYS[kid - 1], v, l))
        stored.append(items)
    if r.p != len(data):
        raise PackageError("trailing bytes")
    return I.IntGraph(values=values, ops=ops, outputs=outputs, contract=contract), stored


def read_package(data: bytes) -> tuple[I.IntGraph, list]:
    """Loader: decode, validate, recompute every proof independently, compare with the stored records."""
    try:
        graph, stored = decode(data)
        graph.validate()
    except I.IntSpecError as e:
        raise PackageError(f"structure: {e}") from e
    except (struct.error, UnicodeDecodeError, ValueError) as e:
        if isinstance(e, PackageError):
            raise
        raise PackageError(f"format: {e}") from e
    proofs = [bounds.prove_op(graph, op) for op in graph.ops]
    for op, p, st in zip(graph.ops, proofs, stored):
        if not p.ok:
            raise PackageError(f"proof: {p.name}: {p.reason}")
        if [tuple(x) for x in p.items] != st:
            raise PackageError(f"proof: {p.name}: stored record differs from the loader's recomputation")
    return graph, proofs


def load(path: str) -> tuple[I.IntGraph, list]:
    with open(path, "rb") as f:
        return read_package(f.read())
