"""T18 golden vectors (golden/t18-v1, DECISION.md v2 §5.1): the committed files are reproduced by the current oracle,
and the op-level vectors agree with exact rational arithmetic (independent of intref)."""
import hashlib
import json
import math
import os
from fractions import Fraction

import numpy as np
import pytest

import intref as I
import package as P
import t18

G = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "golden", "t18-v1")
META = json.load(open(os.path.join(G, "suite.json")))
SEED = META["seed"]
SUMS = dict(reversed(line.split("  ", 1)) for line in open(os.path.join(G, "SHA256SUMS")).read().splitlines())
SUMS = {k.strip(): v for k, v in SUMS.items()}


def sha(b):
    return hashlib.sha256(b).hexdigest()


def test_raw_files_match_their_sums():
    for line in open(os.path.join(G, "RAW-SHA256SUMS")).read().splitlines():
        h, rel = line.split("  ", 1)
        assert sha(open(os.path.join(G, rel), "rb").read()) == h, rel


@pytest.mark.parametrize("name", list(t18.POSITIVE))
def test_packages_regenerate_byte_identical(name):
    g = t18.POSITIVE[name](SEED)
    data = P.write_package(g)
    assert sha(data) == SUMS[f"{name}.scim"]
    raw = os.path.join(G, "raw", f"{name}.scim")
    if os.path.exists(raw):
        assert open(raw, "rb").read() == data


def test_negatives_regenerate_and_are_refused():
    neg = t18.negative_bytes(SEED)
    assert set(neg) == set(META["negatives"])
    for name, data in neg.items():
        assert sha(data) == SUMS[f"neg/{name}.scim"]
        assert open(os.path.join(G, "raw", "neg", f"{name}.scim"), "rb").read() == data
        with pytest.raises(P.PackageError):
            P.read_package(data)


@pytest.mark.parametrize("name", ["small", "mid", "w8a8_k67", "edge"])
def test_full_outputs_match_the_oracle_digest(name):
    """Whole 10,000-row input and output of every package with short rows (the long-dot ones are covered by the
    oracle run of the suite directory; their packages and head rows are checked here)."""
    info = META["packages"][name]
    g = t18.POSITIVE[name](SEED)
    x = t18.input_rows(g, info["rows"], SEED, name)
    assert sha(x.astype(t18.in_dtype(g.in_bits)).tobytes()) == SUMS[f"{name}.in"]
    y = g.output_bytes(g.run(x))
    assert sha(y) == SUMS[f"{name}.out"]
    oracle = {l.split("\t")[6] for l in open(os.path.join(G, "oracle.tsv")).read().splitlines() if l.startswith(name + "\t")}
    assert oracle == {sha(y)}
    h = 64
    hin = os.path.join(G, "raw", f"{name}.head{h}.in")
    assert open(hin, "rb").read() == x[:h].astype(t18.in_dtype(g.in_bits)).tobytes()
    assert open(os.path.join(G, "raw", f"{name}.head{h}.out"), "rb").read() == y[:h * info["out_row_bytes"]]


def test_layer_digests_of_short_packages():
    rows = [l.split("\t") for l in open(os.path.join(G, "layers.tsv")).read().splitlines()]
    for name in ("small", "mid", "w8a8_k67", "edge"):
        g = t18.POSITIVE[name](SEED)
        x = t18.input_rows(g, META["packages"][name]["rows"], SEED, name)
        got = [(str(v), op.kind, op.name, h) for v, op, h in t18.layer_digests(g, x)]
        assert got == [tuple(r[1:]) for r in rows if r[0] == name]


def test_long_dot_heads():
    for name, rows in (("w8a16_k4099", 64), ("w8a8_k200000", 16)):
        g = t18.POSITIVE[name](SEED)
        x = t18.input_rows(g, rows, SEED, name)
        y = g.run(x)
        assert np.abs(y).max() <= 32767
    # the designed edges of the K = 200,000 package on the all -128 row
    g = t18.build_w8a8_k200000(SEED)
    op = g.ops[0]
    wide = I.linear_segmented(np.full((1, 200000), -128), op.w, op.bias, 8, 65536)
    assert wide[0, 0] == 3276800000 and wide[0, 1] == I.INT32_MIN


def test_splitmix64_known_answers():
    """Standard SplitMix64 (state 0: e220a8397b1dcdaf, 6e789e6aa1b965f4, 06c45d188009454f); vector = scalar."""
    assert t18.sm_draws_ref(0, 0, 3) == [0xE220A8397B1DCDAF, 0x6E789E6AA1B965F4, 0x06C45D188009454F]
    for tag in (t18.K200K_TAG, "input:" + t18.K200K_TAG):
        s0 = t18.sm_state0(SEED, tag)
        assert [int(v) for v in t18.sm_draws(s0, 0, 300)] == t18.sm_draws_ref(s0, 0, 300)
        assert [int(v) for v in t18.sm_draws(s0, 10**9, 5)] == t18.sm_draws_ref(s0, 10**9, 5)
    assert t18.sm_state0(SEED, t18.K200K_TAG) == 0x4D4F2A9F93BB3E3D             # README "K=200,000 生成器"
    assert t18.sm_state0(SEED, "input:" + t18.K200K_TAG) == 0xBED9263DB1A89148


def test_k200000_generator_matches_the_spec():
    """The package and the whole input file of w8a8_k200000 follow the README generator (scalar SplitMix64 here)."""
    g = t18.build_w8a8_k200000(SEED)
    op = g.ops[0]
    K = t18.K200K
    s0 = t18.sm_state0(SEED, t18.K200K_TAG)
    d = t18.sm_draws_ref(s0, 0, 1000) + t18.sm_draws_ref(s0, K - 5, 7)
    assert op.w[3, :1000].tolist() == [(v >> 56) - 256 * (v >> 63) for v in d[:1000]]
    assert op.w[3, K - 5:].tolist() == [(v >> 56) - 256 * (v >> 63) for v in d[1000:1005]]
    assert op.bias.tolist() == [0, -1024, (d[1005] >> 43) - 2 ** 20, (d[1006] >> 43) - 2 ** 20]
    assert list(zip(op.M.tolist(), op.n.tolist())) == t18.K200K_MN == [
        t18._mn(2.0 ** -18), t18._mn(2.0 ** -17), t18._mn(2.0 ** -17), t18._mn(t18._dot_scale(K, 8, 16))]
    # 19 boundary rows, then the SplitMix64 rows; row r uses draws r*(K+1) (selector) .. r*(K+1)+K
    head = t18.input_rows(g, 21, SEED, t18.K200K_TAG)
    assert np.array_equal(head[19:], t18.k200000_random_rows(SEED, 0, 2))
    si = t18.sm_state0(SEED, "input:" + t18.K200K_TAG)
    rows = META["packages"][t18.K200K_TAG]["rows"]
    small = 0
    for r in range(rows - 19):
        sel = t18.sm_draws_ref(si, r * (K + 1), 1)[0]
        if sel % 10 == 0:
            small += 1
            if small <= 2:                    # spot-check two small rows elementwise against the scalar draws
                e = t18.sm_draws_ref(si, r * (K + 1) + 1, 50)
                assert t18.k200000_random_rows(SEED, r, 1)[0, :50].tolist() == [(v >> 32) % 17 - 8 for v in e]
    assert 0.07 * rows < small < 0.13 * rows
    h = hashlib.sha256(head[:19].astype(np.int8).tobytes())
    for r in range(0, rows - 19, 512):
        h.update(t18.k200000_random_rows(SEED, r, min(512, rows - 19 - r)).tobytes())
    assert h.hexdigest() == SUMS[f"{t18.K200K_TAG}.in"]


def test_op_vectors_are_current():
    for fn, text in t18.op_vectors(SEED).items():
        assert open(os.path.join(G, "ops", fn)).read() == text, fn


def test_requant_vectors_against_exact_rationals():
    lines = open(os.path.join(G, "ops", "requant.tsv")).read().splitlines()[1:]
    seen_min = seen_wide = seen_tie_neg = 0
    for ln in lines:
        a, m, n, b, y = (int(v) for v in ln.split("\t"))
        q = 2 ** (b - 1) - 1
        assert y == max(-q, min(q, math.floor(Fraction(a * m + 2 ** (n - 1), 2 ** n)))), ln
        seen_min += a == I.INT32_MIN
        seen_wide += abs(a) > 2 ** 31
        seen_tie_neg += a < 0 and (a * m) % (2 ** n) == 2 ** (n - 1)
    assert seen_min and seen_wide and seen_tie_neg


def test_div_and_isqrt_vectors_against_python():
    for ln in open(os.path.join(G, "ops", "div_trunc.tsv")).read().splitlines()[1:]:
        a, b, q = (int(v) for v in ln.split("\t"))
        assert q == int(Fraction(a, b))
    for ln in open(os.path.join(G, "ops", "isqrt.tsv")).read().splitlines()[1:]:
        v, r = (int(x) for x in ln.split("\t"))
        assert r == math.isqrt(v)
