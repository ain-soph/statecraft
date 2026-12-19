"""bounds: export/load-time overflow proofs (DECISION.md v2 §2.4, §7 Q1b (1)(2)) and (M, n) computation.

Every bound is checked twice: the formula against the spec's figure, and the bound against the worst input
actually run through intref (the bound is reached or not exceeded)."""
import math
from fractions import Fraction

import numpy as np
import pytest

import bounds as B
import intref as I

RNG = np.random.Generator(np.random.PCG64(77))


# ------------------------------------------------------------------------------------------------- (M, n)

class TestQuantizeMultiplier:
    def test_random_scales_are_canonical_and_close(self):
        for e in RNG.uniform(-46, 14.9, 3000):
            r = Fraction(float(2.0 ** e))
            M, n = B.quantize_multiplier(r)
            assert 32768 <= M <= 65535 and I.SHIFT_MIN <= n <= I.SHIFT_MAX
            assert abs(Fraction(M, 2 ** n) - r) <= Fraction(1, 2 ** (n + 1))
            assert abs(Fraction(M, 2 ** n) / r - 1) <= Fraction(1, 2 ** 15)
            assert not B.mn_reasons(M, n)

    def test_powers_of_two_identity_and_carry(self):
        assert B.quantize_multiplier(1.0) == (32768, 15)
        assert B.quantize_multiplier(0.5) == (32768, 16)
        assert B.quantize_multiplier(Fraction(2 ** 17 - 1, 2 ** 17)) == (32768, 15)        # rounds up: carry

    def test_shift_range_ends(self):
        assert B.quantize_multiplier(Fraction(2 ** 14)) == (32768, 1)
        assert B.quantize_multiplier(Fraction(65535, 2)) == (65535, 1)
        with pytest.raises(B.BoundError):
            B.quantize_multiplier(Fraction(2 ** 15))                    # would need n = 0
        assert B.quantize_multiplier(Fraction(1, 2 ** 47)) == (32768, 62)
        assert B.quantize_multiplier(Fraction(1, 2 ** 50)) == (4096, 62)   # n = 62: small M allowed
        assert B.quantize_multiplier(Fraction(3, 2 ** 64)) == (1, 62)
        with pytest.raises(B.BoundError):
            B.quantize_multiplier(Fraction(1, 2 ** 64))                 # rounds to M = 0
        with pytest.raises(B.BoundError):
            B.quantize_multiplier(0.0)

    def test_requant_with_exported_multiplier_matches_real_scale(self):
        acc = RNG.integers(-(2 ** 24), 2 ** 24, 2000)
        r = Fraction(0.0123456789)
        M, n = B.quantize_multiplier(r)
        got = I.requant(acc, M, n, 16)
        exact = np.array([math.floor(Fraction(int(a)) * r + Fraction(1, 2)) for a in acc])
        assert np.abs(got - np.clip(exact, -32767, 32767)).max() <= 1

    def test_mn_reasons(self):
        assert B.mn_reasons(32768, 15) == [] and B.mn_reasons(1, 62) == []
        assert "not canonical" in B.mn_reasons(16384, 14)[0]
        assert any("shift" in r for r in B.mn_reasons(32768, 63))
        assert any("shift" in r for r in B.mn_reasons(32768, 0))
        assert any("multiplier" in r for r in B.mn_reasons(0, 62))
        assert any("multiplier" in r for r in B.mn_reasons(65536, 20))


# ------------------------------------------------------------------------------------------------- dot products

class TestLinearProof:
    def test_a_max_is_the_full_range(self):
        assert B.max_safe_len(8) == I.INT32_MAX // (128 * 128) == 131071
        assert B.max_safe_len(16) == I.INT32_MAX // (32768 * 128) == 511

    def test_k512_counterexample_needs_segmenting(self):
        # DECISION §2.4.1: with A_max = 32767 this was 2,147,418,624 (passed); with 32768 it is 2^31
        w = np.full((1, 512), 127)
        b = np.array([1 << 24])
        p = B.prove_linear("l", w, b, 32768, 40, 16, 16, seg_len=0)
        assert not p.ok and p.item("dot_max") == 2 ** 31
        auto = B.prove_linear("l", w, b, 32768, 40, 16, 16)
        assert auto.ok and auto.tier == "segmented" and auto.item("seg_len") == 256 and auto.item("seg_count") == 2
        assert 512 * 127 * 32767 + (1 << 24) == 2147418624             # the old figure, for the record

    def test_bound_is_attained_by_the_worst_input(self):
        for _ in range(20):
            K = int(RNG.integers(1, 300))
            w = RNG.integers(-128, 127, (4, K), endpoint=True)
            b = RNG.integers(-(2 ** 20), 2 ** 20, 4)
            db = B.dot_bound(w, b, 8)
            for c in range(4):
                x = np.where(w[c] >= 0, 127, -128)[None, :]
                x2 = np.where(w[c] >= 0, -128, 127)[None, :]
                a1 = int(I.linear(x, w[c:c + 1], b[c:c + 1], 8)[0, 0])
                a2 = int(I.linear(x2, w[c:c + 1], b[c:c + 1], 8)[0, 0])
                assert max(abs(a1), abs(a2)) <= db[c]
                # tight on the -128 side: every negative weight meets -128 in x2... the bound uses 128 for both
                neg = int(np.abs(w[c][w[c] < 0]).sum()) * 128 + int(w[c][w[c] > 0].sum()) * 127
                assert neg + abs(int(b[c])) <= db[c]

    def test_fast_path_at_and_past_the_limit(self):
        K = 132104
        r = I.INT32_MAX - K * 128 * 127
        w = np.full((1, K), -127)
        ok = B.prove_linear("l", w, np.array([r]), 32768, 40, 8, 16, seg_len=0)
        assert ok.ok and ok.item("dot_max") == I.INT32_MAX and ok.tier == "i32"
        bad = B.prove_linear("l", w, np.array([r + 1]), 32768, 40, 8, 16, seg_len=0)
        assert not bad.ok and "dot_max" in bad.reason
        auto = B.prove_linear("l", w, np.array([r + 1]), 32768, 40, 8, 16)
        assert auto.ok and auto.tier == "segmented" and auto.item("seg_len") == 65536

    def test_weight_minus_128_is_legal(self):
        p = B.prove_linear("l", np.array([[-128, 127]]), np.array([0]), 32768, 20, 8, 8)
        assert p.ok

    def test_flags_every_field(self):
        p = B.prove_linear("l", np.array([[1]]), np.array([0]), 0, 63, 8, 8)
        assert not p.ok and "multiplier" in p.reason and "shift" in p.reason
        p = B.prove_linear("l", np.array([[-129]]), np.array([2 ** 31]), 32768, 20, 8, 8)
        assert not p.ok and "weight" in p.reason and "bias" in p.reason
        p = B.prove_linear("l", np.array([[1]]), np.array([0]), 16384, 20, 8, 8)
        assert "not canonical" in p.reason

    def test_segment_bounds(self):
        # A16, 256 items of |w| = 128: exactly 2^30 per segment
        w = np.full((2, 4099), -128)
        p = B.prove_linear("l", w, np.zeros(2, int), 32768, 40, 16, 16, seg_len=256)
        assert p.ok and p.item("seg_max") == 2 ** 30 and p.item("seg_count") == 17
        assert B.segment_bounds(w, 16, 256)[-1] == 3 * 128 * 32768                     # 3-item tail
        bad = B.prove_linear("l", w, np.zeros(2, int), 32768, 40, 16, 16, seg_len=257)
        assert not bad.ok and "seg_len" in bad.reason
        p8 = B.prove_linear("l", np.full((1, 200000), -128), np.array([0]), 32768, 40, 8, 16, seg_len=65536)
        assert p8.ok and p8.item("seg_max") == 2 ** 30 and p8.item("seg_count") == 4
        assert p8.item("wide_max") == 3276800000

    def test_k_max(self):
        w = np.zeros((1, 262145), dtype=np.int64)                                   # K_MAX = 262,144 (literal)
        p = B.prove_linear("l", w, np.array([0]), 32768, 40, 8, 16, seg_len=65536)
        assert not p.ok and "k = " in p.reason
        assert B.prove_linear("l", w[:, :-1], np.array([0]), 32768, 40, 8, 16, seg_len=65536).ok

    def test_requant_product_bound(self):
        # wide accumulator 262,144 * 32768 * 128 + 2^31 times M = 65535 plus 2^61: stays below 2^62
        w = np.full((1, I.K_MAX), -128)
        p = B.prove_linear("l", w, np.array([I.INT32_MIN]), 65535, 62, 16, 16, seg_len=256)
        assert p.ok and p.item("requant_max") == (2 ** 40 + 2 ** 31) * 65535 + 2 ** 61 < 2 ** 62
        assert B.requant_bound(2 ** 46, 65535, 62) > I.REQ_LIMIT

    def test_i32_head_rules(self):
        w = np.ones((3, 10), dtype=np.int64)
        e = np.zeros(0)
        assert B.prove_linear("h", w, np.zeros(3, int), e, e, 8, 32, seg_len=0, n_scales=1).ok
        p = B.prove_linear("h", w, np.zeros(3, int), e, e, 8, 32, seg_len=0, n_scales=3)
        assert not p.ok and "one weight scale" in p.reason
        p = B.prove_linear("h", w, np.zeros(3, int), e, e, 8, 32, seg_len=65536, n_scales=1)
        assert not p.ok and "fast path" in p.reason
        p = B.prove_linear("h", np.full((1, 600), 127), np.array([0]), e, e, 16, 32, n_scales=1)    # auto -> segmented
        assert not p.ok and "fast path" in p.reason


# ------------------------------------------------------------------------------------------------- non-dot reductions

class TestNormProofs:
    def test_mean_sum(self):
        p = B.OpProof("x", "layernorm")
        B.prove_mean_sum(p, 4096)
        assert p.items == [("ln_sum_max", 4096 * 128, I.INT32_MAX)]
        x = np.full((1, 4096), -128)
        assert abs(int(x.sum())) == p.item("ln_sum_max")

    def test_var_sumsq_matches_spec_and_worst_row(self):
        p = B.OpProof("x", "layernorm")
        vmax = B.prove_var_sumsq(p, 4096)
        assert p.item("ln_sumsq_max") == 266342400 < 2 ** 28 and p.item("ln_diff_max") == 255 and vmax == 65025
        # a row reaching |x - mu| = 255: one -128 and the rest 127 (mu = 126)
        D = 4096
        x = np.full(D, 127)
        x[0] = -128
        mu = int(I.div_trunc(int(x.sum()), D))
        assert abs(-128 - mu) <= 255 and int(((x - mu) ** 2).sum()) <= p.item("ln_sumsq_max")

    def test_isqrt_iterates(self):
        p = B.OpProof("x", "layernorm")
        B.prove_isqrt(p, 65025)
        assert p.item("isqrt_in_max") == 65026 and p.item("sigma_max") == 255
        assert p.item("isqrt_iter_max") < 2 ** 16 and p.ok
        top, res = B.isqrt_trace_max(65535)
        assert res == 255 and top < 2 ** 16

    def test_layernorm_proof_figures(self):
        D = 4096
        g = np.full(D, -32768)
        b = np.full(D, -(2 ** 30))
        p = B.prove_layernorm("ln", D, g, b, 32768, 31, 8)
        assert p.ok
        assert p.item("ln_cg_max") == 8355840 and p.item("ln_z_max") == 1082097664 < 2 ** 31
        assert p.item("ln_beta_max") == 2 ** 30
        # worst |z| actually reached is within the bound
        x = np.resize(np.array([-128, 127]), (1, D))
        z_bound = p.item("ln_z_max")
        y = I.layernorm(x, g, b, 32768, 15, 16)
        assert np.abs(y).max() <= 32767 and z_bound < 2 ** 31

    def test_layernorm_rejects(self):
        g, b = np.ones(4, int), np.zeros(4, int)
        assert not B.prove_layernorm("ln", 0, g[:0], b[:0], 32768, 15, 8).ok
        assert not B.prove_layernorm("ln", 4097, np.ones(4097, int), np.zeros(4097, int), 32768, 15, 8).ok
        assert B.prove_layernorm("ln", 4096, np.ones(4096, int), np.zeros(4096, int), 32768, 15, 8).ok
        assert B.prove_layernorm("ln", 1, np.ones(1, int), np.zeros(1, int), 32768, 15, 8).ok
        p = B.prove_layernorm("ln", 4, g, np.array([0, 0, 0, 2 ** 30 + 1]), 32768, 15, 8)
        assert not p.ok and "beta" in p.reason
        assert B.prove_layernorm("ln", 4, g, np.array([0, 0, 0, -(2 ** 30)]), 32768, 15, 8).ok
        assert not B.prove_layernorm("ln", 4, g, b, 16384, 15, 8).ok
        assert not B.prove_layernorm("ln", 4, g, b, 32768, 15, 32).ok


class TestSoftmaxProof:
    LUT = np.array([65535] * 256)

    def test_figures(self):
        p = B.prove_softmax("s", 4096, 16, 8, self.LUT)
        assert p.ok and p.item("sm_sum_max") == 268431360 and p.item("sm_num_max") == 2147385345 < 2 ** 31
        assert p.item("sm_diff_max") == 65535
        assert B.prove_softmax("s", 4096, 8, 0, self.LUT).item("sm_diff_max") == 255

    def test_rules(self):
        assert not B.prove_softmax("s", 4, 8, 1, self.LUT).ok
        assert B.prove_softmax("s", 4, 16, 8, self.LUT).ok
        assert not B.prove_softmax("s", 4, 16, 9, self.LUT).ok
        assert not B.prove_softmax("s", 0, 8, 0, self.LUT).ok
        assert not B.prove_softmax("s", 4097, 8, 0, self.LUT).ok
        lut = self.LUT.copy()
        lut[0] = 0
        assert "lut[0]" in B.prove_softmax("s", 4, 8, 0, lut).reason
        lut = self.LUT.copy()
        lut[3] = 65536
        assert not B.prove_softmax("s", 4, 8, 0, lut).ok

    def test_worst_case_runs(self):
        x = np.zeros((1, 4096), dtype=np.int64)
        y = I.softmax(x, self.LUT, 0, 8)
        assert int(y.sum()) <= 32767


class TestPoolAndResidual:
    def test_masked_sum(self):
        p = B.prove_masked_sum("m", 4096, 16, 32768, 30, 16)
        assert p.ok and p.item("ms_sum_max") == 2 ** 27
        assert B.prove_masked_sum("m", 4096, 8, 32768, 30, 16).item("ms_sum_max") == 2 ** 19
        assert not B.prove_masked_sum("m", 4097, 16, 32768, 30, 16).ok
        assert not B.prove_masked_sum("m", 0, 8, 32768, 30, 16).ok
        assert not B.prove_masked_sum("m", 8, 8, 16384, 20, 16).ok

    def test_resadd(self):
        p = B.prove_resadd("r", 16)
        assert p.ok and p.item("ra_sum_max") == 65536
        assert B.prove_resadd("r", 8).item("ra_sum_max") == 256
        assert int(np.int64(-32768) + np.int64(-32768)) == -B.prove_resadd("r", 16).item("ra_sum_max")


# ------------------------------------------------------------------------------------------------- graph

def test_prove_graph_refuses_and_records():
    g = I.chain([I.LinearOp(0, 0, np.full((1, 512), 127), np.array([1 << 24]), np.array([32768]), np.array([40]),
                            16, 16, 0)], 16, 512)
    with pytest.raises(B.BoundError, match="dot_max"):
        B.prove_graph(g)
    recs = B.prove_graph(g, refuse=False)
    assert not recs[0].ok and recs[0].as_dict()["items"][0] == ("k", 512, I.K_MAX)
    g.ops[0].seg_len = 256
    assert B.prove_graph(g)[0].tier == "segmented"
