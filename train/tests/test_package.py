"""package: draft byte layout; exporter and loader refuse independently (DECISION.md v2 §2.2, §5.1 negatives)."""
import struct

import numpy as np
import pytest

import bounds as B
import intref as I
import package as P
import t18

SEED = 5


@pytest.mark.parametrize("name", [n for n in t18.POSITIVE if n != "w8a8_k200000"])
def test_round_trip(name):
    g = t18.POSITIVE[name](SEED)
    data = P.write_package(g)
    g2, proofs = P.read_package(data)
    assert P.encode(g2, proofs) == data                      # re-encoding the parsed graph gives the same bytes
    x = t18.input_rows(g, 200, SEED, name)
    assert np.array_equal(g.run(x), g2.run(x))
    assert g.output_bytes(g.run(x)) == g2.output_bytes(g2.run(x))


def test_long_package_round_trip_header_only():
    g = t18.build_w8a8_k200000(SEED)
    data = P.write_package(g)
    g2, proofs = P.read_package(data)
    assert proofs[0].tier == "segmented" and proofs[0].item("wide_max") == 3276800000


@pytest.mark.parametrize("name", [n for n, _, _ in t18.NEGATIVE])
def test_exporter_refuses_negatives(name):
    build = dict((n, b) for n, _, b in t18.NEGATIVE)[name]
    with pytest.raises(B.BoundError):
        P.write_package(build(SEED))


def test_loader_refuses_negatives():
    neg = t18.negative_bytes(SEED)
    assert set(neg) == {n for n, _, _ in t18.NEGATIVE} | {"truncated"}
    for name, data in neg.items():
        with pytest.raises(P.PackageError):
            P.read_package(data)


def _small():
    return bytearray(P.write_package(t18.build_small(SEED)))


def test_strict_parse():
    data = _small()
    P.read_package(bytes(data))
    with pytest.raises(P.PackageError, match="length"):
        P.read_package(bytes(data) + b"\0\0\0\0")             # trailing bytes
    bad = bytearray(data)
    bad[0:4] = b"XXXX"
    with pytest.raises(P.PackageError, match="magic"):
        P.read_package(bytes(bad))
    bad = bytearray(data)
    bad[4] = 2
    with pytest.raises(P.PackageError, match="format"):
        P.read_package(bytes(bad))
    bad = bytearray(data)
    bad[28] = 1                                               # header flags
    with pytest.raises(P.PackageError, match="reserved"):
        P.read_package(bytes(bad))
    for cut in (1, 7, 100, len(data) - P.HEADER.size):
        with pytest.raises(P.PackageError):
            P.read_package(bytes(data[:-cut]))


def test_loader_recomputes_proofs():
    data = _small()
    g, proofs = P.read_package(bytes(data))
    # the last proof item of the last op is requant_max (u64 value at -16..-8): tamper with it
    bad = bytearray(data)
    v = struct.unpack_from("<Q", bad, len(bad) - 16)[0]
    struct.pack_into("<Q", bad, len(bad) - 16, v - 1)
    with pytest.raises(P.PackageError, match="differs"):
        P.read_package(bytes(bad))


def test_loader_rechecks_bounds_not_only_records():
    # a record that matches the recomputation but fails its limit (the K = 512 counterexample) is refused
    neg = t18.negative_bytes(SEED)["over_bound"]
    with pytest.raises(P.PackageError, match="dot_max"):
        P.read_package(neg)


def test_size_cap():
    with pytest.raises(P.PackageError):
        P.read_package(b"\0" * (P.MAX_BYTES + 1))


def test_all_minus_128_rows_run_through_every_package():
    for name in ("small", "mid", "w8a8_k67", "w8a16_k4099", "edge"):
        g = t18.POSITIVE[name](SEED)
        lo = I.in_lim(g.in_bits)[0]
        g.run(np.full((2, g.values[0].width), lo))
