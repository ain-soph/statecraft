"""bounds: export-time overflow proofs and the multiplier/shift computation."""
from fractions import Fraction

import numpy as np
import pytest

import bounds as B
import intref as I

RNG = np.random.Generator(np.random.PCG64(77))


class TestQuantizeMultiplier:
    def test_random_scales(self):
        for e in RNG.uniform(-31, 29, 3000):
            r = Fraction(float(2.0 ** e))
            M, n = B.quantize_multiplier(r)
            assert 2 ** 30 <= M < 2 ** 31 and I.SHIFT_MIN <= n <= I.SHIFT_MAX
            assert abs(Fraction(M, 2 ** n) - r) <= Fraction(1, 2 ** (n + 1))       # round to nearest of M
            assert abs(Fraction(M, 2 ** n) / r - 1) <= Fraction(1, 2 ** 31)

    def test_powers_of_two_and_carry(self):
        assert B.quantize_multiplier(1.0) == (2 ** 30, 30)
        assert B.quantize_multiplier(0.5) == (2 ** 30, 31)
        # r * 2^31 rounds up to 2^31: the carry renormalises to (2^30, n - 1)
        assert B.quantize_multiplier(Fraction(2 ** 33 - 1, 2 ** 33)) == (2 ** 30, 30)

    def test_shift_range_ends(self):
        assert B.quantize_multiplier(Fraction(2 ** 29))[1] == 1                # largest factor: n = 1
        assert B.quantize_multiplier(Fraction(2 ** 30 - 1))[1] == 1
        assert B.quantize_multiplier(Fraction(1, 2 ** 32))[1] == 62            # smallest: n = 62
        with pytest.raises(B.BoundError):
            B.quantize_multiplier(Fraction(2 ** 30))                          # would need n = 0
        # just below 2^-32 the rounding carries back to n = 62; clearly below it needs n = 63
        assert B.quantize_multiplier(Fraction(1, 2 ** 32) - Fraction(1, 2 ** 80)) == (2 ** 30, 62)
        with pytest.raises(B.BoundError):
            B.quantize_multiplier(Fraction(3, 2 ** 34))
        with pytest.raises(B.BoundError):
            B.quantize_multiplier(0.0)

    def test_requant_with_exported_multiplier_matches_real_scale(self):
        acc = RNG.integers(-(2 ** 24), 2 ** 24, 2000)
        r = Fraction(0.0123456789)
        M, n = B.quantize_multiplier(r)
        got = I.requant(acc, M, n, 16, narrow=False)
        exact = np.array([int(np.floor(float(Fraction(int(a)) * r) + 0.5)) for a in acc])
        assert np.abs(got - np.clip(exact, -32768, 32767)).max() <= 1


class TestDotBound:
    def test_max_safe_len_matches_design_figures(self):
        assert B.max_safe_len(8, narrow=False) == 131071        # DESIGN §4.5: int8 x int8, 2^14 a term
        assert B.max_safe_len(16, narrow=False) == 511          # W8A16, 2^22 a term
        assert B.max_safe_len(8, narrow=True) == I.INT32_MAX // (127 * 127)

    def test_bound_is_attained_by_the_worst_input(self):
        for _ in range(20):
            K = int(RNG.integers(1, 300))
            w = RNG.integers(-127, 127, (4, K), endpoint=True)
            b = RNG.integers(-(2 ** 20), 2 ** 20, 4)
            db = B.dot_bound(w, b, 8)
            for c in range(4):
                x = np.where(w[c] >= 0, 127, -127)[None, :]
                acc = I.linear(x, w[c:c + 1], b[c:c + 1], 8)[0, 0]
                assert abs(int(acc)) <= db[c]
                if b[c] >= 0:
                    assert acc == db[c]                              # the bound is tight

    def test_prove_linear_at_and_past_the_limit(self):
        K = I.INT32_MAX // (127 * 127)
        r = I.INT32_MAX - K * 127 * 127
        w = np.full((1, K), 127)
        ok = B.prove_linear("l", w, np.array([r]), 2 ** 30, 40, 8)
        assert ok.ok and ok.dot_bound == I.INT32_MAX
        bad = B.prove_linear("l", w, np.array([r + 1]), 2 ** 30, 40, 8)
        assert not bad.ok and "accumulator bound" in bad.reason

    def test_prove_linear_flags_every_field(self):
        p = B.prove_linear("l", np.array([[1]]), np.array([0]), 0, 63, 8)
        assert not p.ok and "multiplier" in p.reason and "shift" in p.reason
        p = B.prove_linear("l", np.array([[-128]]), np.array([2 ** 31]), 1, 1, 8)
        assert not p.ok and "weight" in p.reason and "bias" in p.reason

    def test_requant_product_bound_holds(self):
        p = B.prove_linear("l", np.full((2, 100), 127), np.array([0, 0]), np.array([I.INT32_MAX, 2 ** 30]),
                           np.array([62, 31]), 16)
        assert p.ok and p.prod_bound <= I.INT64_MAX and p.shift_min == 31 and p.shift_max == 62

    def test_prove_graph_refuses(self):
        g = I.IntGraph(ops=[I.LinearOp(w=np.full((1, 600), 127), bias=np.zeros(1, int), M=np.array([2 ** 30]),
                                       n=np.array([40]), in_bits=16, out_bits=16)], in_bits=16)
        with pytest.raises(B.BoundError):
            B.prove_graph(g)
        recs = B.prove_graph(g, refuse=False)
        assert not recs[0].ok and recs[0].as_dict()["k"] == 600
