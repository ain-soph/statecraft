"""intref: the integer spec's standard answer (DECISION.md v2 §2.4). Each spec edge has its own case: full-range
inputs vs narrow saturation, negative-numerator division, constant rows (sigma = 1), both ends of the shift range,
ties of both signs, i32::MIN, accumulators at the int32 and segment bounds."""
import math
from fractions import Fraction

import numpy as np
import pytest

import intref as I

RNG = np.random.Generator(np.random.PCG64(1214))


def py_trunc(a, b):
    return int(Fraction(a, b))                     # int() of a Fraction truncates toward zero


def py_requant(acc, M, n, bits=None):
    y = math.floor(Fraction(acc * M + 2 ** (n - 1), 2 ** n))
    if bits is None:
        return y
    q = 2 ** (bits - 1) - 1
    return max(-q, min(q, y))


# ------------------------------------------------------------------------------------------------- ranges

class TestRanges:
    def test_input_range_is_full_and_saturation_is_narrow(self):
        assert I.in_lim(8) == (-128, 127) and I.in_lim(16) == (-32768, 32767)
        assert I.sat_lim(8) == (-127, 127) and I.sat_lim(16) == (-32767, 32767)
        assert I.a_max(8) == 128 and I.a_max(16) == 32768

    def test_all_minus_128_input_is_accepted(self):
        g = I.chain([I.LinearOp(0, 0, np.full((3, 8), 5), np.zeros(3, int), np.full(3, 32768), np.full(3, 20), 8, 8)],
                    8, 8)
        y = g.run(np.full((2, 8), -128))
        assert y.tolist() == [[py_requant(-128 * 5 * 8, 32768, 20, 8)] * 3] * 2
        g16 = I.chain([I.LinearOp(0, 0, np.full((1, 4), -128), np.zeros(1, int), np.array([32768]), np.array([40]),
                                  16, 16)], 16, 4)
        assert g16.run(np.full((1, 4), -32768)).tolist() == [[py_requant(4 * 32768 * 128, 32768, 40, 16)]]

    def test_graph_input_outside_dtype_rejected(self):
        g = I.chain([I.ReluOp(0, 0)], 8, 3)
        with pytest.raises(I.IntRangeError):
            g.run(np.array([[0, 128, 0]]))
        with pytest.raises(I.IntRangeError):
            g.run(np.array([[0, -129, 0]]))
        with pytest.raises(I.IntSpecError):
            g.run(np.array([[0.0, 1.0, 2.0]]))

    def test_saturate_never_produces_the_minimum(self):
        assert I.saturate(np.array([-128, -200, 127, 300]), 8).tolist() == [-127, -127, 127, 127]
        assert I.saturate(np.array([-32768, 32768]), 16).tolist() == [-32767, 32767]
        with pytest.raises(I.IntSpecError):
            I.saturate(np.array([5]), 32)


# ------------------------------------------------------------------------------------------------- division

class TestDivision:
    def test_negative_numerators_truncate_toward_zero(self):
        a = [-7, -6, -1, -2, 0, 1, 7, I.INT32_MIN, I.INT32_MAX, -(2 ** 31 - 1)]
        b = [2, 4, 3, 2, 5, 3, 2, 7, 7, 2]
        got = I.div_trunc(np.array(a), np.array(b)).tolist()
        assert got == [py_trunc(x, y) for x, y in zip(a, b)]
        assert got[:4] == [-3, -1, 0, -1]          # numpy // would give -4, -2, -1, -1

    def test_random_against_exact_rationals(self):
        a = RNG.integers(I.INT32_MIN, I.INT32_MAX, 20000, endpoint=True)
        b = RNG.integers(1, I.INT32_MAX, 20000, endpoint=True)
        b[:5000] = RNG.integers(1, 50, 5000)
        assert I.div_trunc(a, b).tolist() == [py_trunc(int(x), int(y)) for x, y in zip(a, b)]

    @pytest.mark.parametrize("b", [0, -1, -7])
    def test_divisor_must_be_positive(self, b):
        with pytest.raises(I.IntSpecError):
            I.div_trunc(np.array([I.INT32_MIN, 5]), np.array([1, b]))

    def test_udiv_rejects_negative_dividends(self):
        with pytest.raises(I.IntSpecError):
            I.udiv(np.array([-1]), 3)

    def test_operand_width_checked(self):
        with pytest.raises(I.IntRangeError):
            I.div_trunc(2 ** 31, 3)
        with pytest.raises(I.IntRangeError):
            I.div_trunc(I.INT64_MIN, 7, bits=64)


# ------------------------------------------------------------------------------------------------- requant

class TestRequant:
    def test_matches_floor_formula_i32_and_wide(self):
        acc = RNG.integers(I.INT32_MIN, I.INT32_MAX, (400, 8), endpoint=True)
        acc[:50] = RNG.integers(-(2 ** 41), 2 ** 41, (50, 8))
        M = RNG.integers(32768, 65535, 8, endpoint=True)
        n = RNG.integers(1, 62, 8, endpoint=True)
        for bits in (8, 16):
            got = I.requant(acc, M, n, bits)
            exp = [[py_requant(int(a), int(m), int(k), bits) for a, m, k in zip(r, M, n)] for r in acc]
            assert got.tolist() == exp

    def test_ties_round_toward_plus_infinity_for_both_signs(self):
        # M = 2^15, n = 16: y = acc / 2 with ties up
        acc = np.array([1, -1, 3, -3, 5, -5, 0, 2, -2])
        assert I.requant(acc, 32768, 16, 16).tolist() == [1, 0, 2, -1, 3, -2, 0, 1, -1]
        # n = 1, odd M: acc * 32769 / 2
        assert I.requant(np.array([1, -1]), 32769, 1, 16).tolist() == [16385, -16384]

    def test_i32_min_and_extremes(self):
        acc = np.array([I.INT32_MIN, I.INT32_MAX, I.INT32_MIN + 1])
        assert I.requant(acc, 32768, 32, 16).tolist() == [-16384, 16384, -16384]
        assert I.requant(acc, 32768, 15, 16).tolist() == [-32767, 32767, -32767]
        assert I.requant_mag(np.array([I.INT32_MIN]), 65535, 1).tolist() == [py_requant(I.INT32_MIN, 65535, 1)]

    def test_shift_range_ends(self):
        assert I.requant(np.array([I.INT32_MIN, I.INT32_MAX]), 65535, 62, 16).tolist() == [0, 0]
        assert I.requant(np.array([1, 2 ** 40]), 1, 62, 16).tolist() == [0, 0]
        assert I.requant_mag(np.array([2 ** 45]), 65535, 62).tolist() == [py_requant(2 ** 45, 65535, 62)]
        for n in (0, 63):
            with pytest.raises(I.IntSpecError):
                I.requant(np.array([5]), 32768, n, 16)

    def test_identity_scale(self):
        x = np.arange(-32767, 32768, 97)
        assert I.requant(x, 32768, 15, 16).tolist() == x.tolist()

    def test_canonical_form_required(self):
        with pytest.raises(I.IntSpecError):
            I.requant(np.array([5]), 16384, 14, 16)          # == (32768, 15) but not canonical
        with pytest.raises(I.IntSpecError):
            I.requant(np.array([5]), 32767, 61, 16)
        assert I.requant(np.array([2 ** 41]), 32767, 62, 16).tolist() == [0]      # n = 62: small M allowed
        with pytest.raises(I.IntSpecError):
            I.requant(np.array([5]), 0, 62, 16)
        with pytest.raises(I.IntSpecError):
            I.requant(np.array([5]), 65536, 20, 16)

    def test_intermediate_bound(self):
        # a*M + 2^(n-1) must stay below 2^62
        n = 62
        top = ((1 << 62) - 1 - (1 << 61)) // 65535
        I.requant_mag(np.array([top]), 65535, n)
        with pytest.raises(I.IntRangeError):
            I.requant_mag(np.array([top + 1]), 65535, n)

    def test_output_dtype_is_i8_or_i16(self):
        with pytest.raises(I.IntSpecError):
            I.requant(np.array([5]), 32768, 15, 32)

    def test_digit_algorithm_matches(self):
        cases = [(0, 32768, 15), (1, 32769, 1), (-1, 32769, 1), (I.INT32_MIN, 32768, 32), (I.INT32_MAX, 65535, 1),
                 (3276800000, 32768, 32), (-3276800000, 32768, 32), (2 ** 41 + 12345, 65535, 20),
                 (-(2 ** 41) - 7, 65535, 47), (65536, 32768, 16), (-65536, 32768, 16), (1 << 40, 1, 62)]
        for _ in range(4000):
            a = int(RNG.integers(-(2 ** 42), 2 ** 42)) if RNG.random() < .3 else int(RNG.integers(I.INT32_MIN, I.INT32_MAX))
            cases.append((a, int(RNG.integers(32768, 65535, endpoint=True)), int(RNG.integers(1, 62, endpoint=True))))
        for a, m, n in cases:
            for bits in (8, 16):
                assert I.requant_digits(a, m, n, bits) == int(I.requant(np.array([a]), m, n, bits)[0]), (a, m, n, bits)

    def test_digit_algorithm_saturates_wide_magnitude_before_narrowing(self):
        # mag = 2^32 + 5: dropping the high word first would give 5
        a = (1 << 32) + 5
        assert I.requant_digits(a, 32768, 15, 16) == 32767
        assert I.requant_digits(-a, 32768, 15, 16) == -32767


# ------------------------------------------------------------------------------------------------- dot products

def py_linear(x, w, b):
    return [[sum(int(a) * int(c) for a, c in zip(r, wr)) + int(bb) for wr, bb in zip(w, b)] for r in x]


class TestLinear:
    @pytest.mark.parametrize("in_bits", [8, 16])
    def test_exact_against_python_ints(self, in_bits):
        lo, hi = I.in_lim(in_bits)
        x = RNG.integers(lo, hi, (20, 37), endpoint=True)
        w = RNG.integers(-128, 127, (5, 37), endpoint=True)
        b = RNG.integers(-(2 ** 20), 2 ** 20, 5)
        assert I.linear(x, w, b, in_bits).tolist() == py_linear(x, w, b)

    def test_accumulator_at_the_int32_bound(self):
        K = 132104                                          # 132,104 * 128 * 127 = 2,147,482,624
        r = I.INT32_MAX - K * 128 * 127
        x = np.full((1, K), -128)
        w = np.full((1, K), -127)
        assert I.linear(x, w, np.array([r]), 8)[0, 0] == I.INT32_MAX
        with pytest.raises(I.IntRangeError):
            I.linear(x, w, np.array([r + 1]), 8)

    def test_partial_sums_count_not_just_the_result(self):
        # final value -66,040, but in sequential order the first half already passes int32: must be rejected
        K = 2 * 520
        x = np.full((1, K), 32767)
        x[0, K // 2:] = -32768
        w = np.full((1, K), 127)
        with pytest.raises(I.IntRangeError):
            I.linear(x, w, np.array([0]), 16)
        assert I.linear_segmented(x, w, np.array([0]), 16, 256).tolist() == [[-520 * 127]]

    def test_w8a16_k512_counterexample_needs_segments(self):
        # Q1 NARROW counterexample: 512 * 127 * 32768 + 2^24 = 2^31
        x = np.full((1, 512), -32768)
        w = np.full((1, 512), -127)
        with pytest.raises(I.IntRangeError):
            I.linear(x, w, np.array([1 << 24]), 16)
        wide = I.linear_segmented(x, w, np.array([1 << 24]), 16, 256)
        assert wide.tolist() == [[2 ** 31]]

    def test_segmented_equals_exact_sum(self):
        for in_bits, L, K in ((16, 256, 4099), (8, 65536, 70000), (16, 7, 50)):
            lo, hi = I.in_lim(in_bits)
            x = RNG.integers(lo, hi, (3, K), endpoint=True)
            x[0] = lo
            w = RNG.integers(-128, 127, (2, K), endpoint=True)
            b = np.array([I.INT32_MIN, I.INT32_MAX])
            assert I.linear_segmented(x, w, b, in_bits, L).tolist() == py_linear(x, w, b)

    def test_bias_added_once(self):
        x = np.ones((1, 10), dtype=np.int64)
        w = np.ones((1, 10), dtype=np.int64)
        assert I.linear_segmented(x, w, np.array([1000]), 8, 3).tolist() == [[1010]]

    def test_segment_length_limits(self):
        x = np.zeros((1, 600), dtype=np.int64)
        w = np.zeros((1, 600), dtype=np.int64)
        I.linear_segmented(x, w, np.array([0]), 16, 256)
        with pytest.raises(I.IntSpecError):
            I.linear_segmented(x, w, np.array([0]), 16, 257)
        with pytest.raises(I.IntSpecError):
            I.linear_segmented(np.zeros((1, 10)), np.zeros((1, 10)), np.array([0]), 8, 65537)

    def test_segment_at_2_30(self):
        x = np.full((1, 256), -32768)
        w = np.full((1, 256), -128)
        assert I.linear_segmented(x, w, np.array([0]), 16, 256).tolist() == [[1 << 30]]

    def test_k_max(self):
        with pytest.raises(I.IntSpecError):
            I.linear_segmented(np.zeros((1, I.K_MAX + 1), dtype=np.int8), np.zeros((1, I.K_MAX + 1), dtype=np.int8),
                               np.array([0]), 8, 65536)

    def test_operand_ranges(self):
        with pytest.raises(I.IntRangeError):
            I.linear(np.array([[300]]), np.array([[1]]), np.array([0]), 8)
        assert I.linear(np.array([[-128]]), np.array([[-128]]), np.array([0]), 8).tolist() == [[16384]]
        with pytest.raises(I.IntSpecError):
            I.linear(np.array([[1, 2]]), np.array([[1]]), np.array([0]), 8)
        with pytest.raises(I.IntSpecError):
            I.linear(np.array([[1]]), np.array([[1]]), np.array([0]), 4)


# ------------------------------------------------------------------------------------------------- isqrt

class TestIsqrt:
    def test_exhaustive_domain(self):
        v = np.arange(0, 1 << 16)
        assert I.isqrt(v).tolist() == [math.isqrt(int(a)) for a in v]

    def test_around_squares(self):
        ks = np.arange(1, 256)
        for d in (-1, 0, 1):
            v = ks * ks + d
            assert I.isqrt(v).tolist() == [math.isqrt(int(a)) for a in v]

    def test_wider_domain_parameter(self):
        v = RNG.integers(0, 2 ** 40, 20000)
        assert I.isqrt(v, bits=40).tolist() == [math.isqrt(int(a)) for a in v]

    def test_newton_cross_check(self):
        # the Q1a Newton form, kept only as a cross-reference (DECISION §3 item 8)
        v = np.arange(1, 65027)
        x = np.left_shift(1, (np.ceil(np.log2(v + 1)).astype(np.int64) + 1) // 2)
        for _ in range(6):
            x = np.maximum(np.minimum(x, (x + v // x) >> 1), 1)
        assert np.array_equal(I.isqrt(v), x)

    def test_domain(self):
        with pytest.raises(I.IntRangeError):
            I.isqrt(np.array([-1]))
        with pytest.raises(I.IntRangeError):
            I.isqrt(np.array([1 << 16]))


# ------------------------------------------------------------------------------------------------- LayerNorm_int

def py_layernorm(x, gamma, beta, M, n, bits):
    out = []
    for row in x:
        D = len(row)
        mu = py_trunc(sum(row), D)
        ss = sum((v - mu) ** 2 for v in row)
        var = ss // D
        sigma = math.isqrt(var + 1)
        r = []
        for v, g, b in zip(row, gamma, beta):
            p = (v - mu) * g
            q = py_trunc(p, sigma)
            r.append(py_requant(q + b, M, n, bits))
        out.append(r)
    return out


class TestLayerNorm:
    def test_against_python(self):
        D = 33
        x = RNG.integers(-128, 127, (200, D), endpoint=True)
        x[0], x[1], x[2] = -128, 127, np.resize([-128, 127], D)
        g = RNG.integers(-32768, 32767, D, endpoint=True)
        g[0] = -32768
        b = RNG.integers(-(2 ** 30), 2 ** 30, D, endpoint=True)
        b[1], b[2] = 2 ** 30, -(2 ** 30)
        for bits, (M, n) in ((8, (32768, 23)), (16, (40000, 20))):
            got = I.layernorm(x, g, b, M, n, bits)
            assert got.tolist() == py_layernorm(x.tolist(), g.tolist(), b.tolist(), M, n, bits)

    def test_constant_row_sigma_one(self):
        x = np.array([[5] * 8, [-128] * 8, [127] * 8])
        g = np.arange(8) * 1000 - 4000
        b = np.arange(8) * 7
        y = I.layernorm(x, g, b, 32768, 15, 16)               # var = 0 -> sigma = 1, c = 0 -> y = beta
        assert y.tolist() == [b.tolist()] * 3

    def test_negative_mean_and_numerators_truncate(self):
        x = np.array([[-3, -2, -2]])                           # mu = trunc(-7/3) = -2 (floor would be -3)
        y = I.layernorm(x, np.array([1, 1, 1]), np.zeros(3, int), 32768, 15, 16)
        # c = [-1, 0, 0], sum_sq = 1, var = 0, sigma = 1
        assert y.tolist() == [[-1, 0, 0]]
        x = np.array([[-10, 0, 10, 0]])                        # var = 50, sigma = isqrt(51) = 7
        y = I.layernorm(x, np.array([1, 1, 1, 1]), np.zeros(4, int), 32768, 15, 16)
        assert y.tolist() == [[-1, 0, 1, 0]]                   # -10/7 -> -1 (floor -2)

    def test_beta_and_d_checks(self):
        x = np.zeros((1, 4), dtype=np.int64)
        with pytest.raises(I.IntSpecError):
            I.layernorm(x, np.ones(4, int), np.array([0, 0, 0, 2 ** 30 + 1]), 32768, 15, 16)
        I.layernorm(x, np.ones(4, int), np.array([0, 0, 0, -(2 ** 30)]), 32768, 15, 16)
        with pytest.raises(I.IntSpecError):
            I.layernorm(np.zeros((1, 4097), dtype=np.int64), np.ones(4097, int), np.zeros(4097, int), 32768, 15, 8)
        with pytest.raises(I.IntRangeError):
            I.layernorm(np.full((1, 4), 200), np.ones(4, int), np.zeros(4, int), 32768, 15, 8)

    def test_max_d_extremes(self):
        D = 4096
        x = np.resize(np.array([-128, 127]), (1, D))
        g = np.full(D, -32768)
        b = np.full(D, 2 ** 30)
        y = I.layernorm(x, g, b, 32768, 31, 16)
        assert y.tolist() == py_layernorm(x.tolist(), g.tolist(), b.tolist(), 32768, 31, 16)


# ------------------------------------------------------------------------------------------------- Softmax_int

def py_softmax(x, lut, ds):
    out = []
    for row in x:
        m = max(row)
        e = [lut[min((m - v) >> ds, 255)] for v in row]
        s = sum(e)
        out.append([v * 32767 // s for v in e])
    return out


class TestSoftmax:
    LUT = [max(1, int(65535 * math.exp(-i / 20) + 0.5)) for i in range(256)]

    def test_i8_ds0_against_python(self):
        x = RNG.integers(-128, 127, (100, 17), endpoint=True)
        x[0] = -128
        x[1] = np.resize([-128, 127], 17)
        assert I.softmax(x, self.LUT, 0, 8).tolist() == py_softmax(x.tolist(), self.LUT, 0)

    def test_i16_ds_against_python_with_clamp(self):
        x = RNG.integers(-32768, 32767, (100, 9), endpoint=True)
        x[0] = np.resize([-32768, 32767], 9)                   # d = 65535: >> ds, then clamp to 255
        for ds in (0, 3, 8):
            assert I.softmax(x, self.LUT, ds, 16).tolist() == py_softmax(x.tolist(), self.LUT, ds)

    def test_ds_rule(self):
        with pytest.raises(I.IntSpecError):
            I.softmax(np.zeros((1, 3), int), self.LUT, 1, 8)
        with pytest.raises(I.IntSpecError):
            I.softmax(np.zeros((1, 3), int), self.LUT, 9, 16)
        I.softmax(np.zeros((1, 3), int), self.LUT, 8, 16)

    def test_lut_zero_entry_must_be_positive(self):
        lut = list(self.LUT)
        lut[0] = 0
        with pytest.raises(I.IntSpecError):
            I.softmax(np.zeros((1, 3), int), lut, 0, 8)
        lut = [0] * 256
        lut[0] = 1                                              # one-hot of the max is fine
        assert I.softmax(np.array([[0, -5, 3]]), lut, 0, 8).tolist() == [[0, 0, 32767]]

    def test_d_range_and_extremes(self):
        lut = [65535] * 256
        x = np.zeros((1, 4096), dtype=np.int64)
        assert I.softmax(x, lut, 0, 8).tolist() == [[32767 // 4096] * 4096]
        with pytest.raises(I.IntSpecError):
            I.softmax(np.zeros((1, 4097), int), lut, 0, 8)


# ------------------------------------------------------------------------------------------------- other ops

class TestOtherOps:
    def test_lut_i8(self):
        t = np.arange(256) - 128
        t = -t.clip(-127, 127)
        assert I.lut_i8(np.array([-128, 0, 127]), t).tolist() == [127, 0, -127]

    def test_resadd_saturates_narrow(self):
        a = np.array([127, -128, -128, 100, -1])
        b = np.array([127, -128, 1, -100, 0])
        assert I.resadd(a, b, 8).tolist() == [127, -127, -127, 0, -1]
        assert I.resadd(np.array([-32768]), np.array([-32768]), 16).tolist() == [-32767]

    def test_masked_sum(self):
        x = np.arange(12).reshape(1, 12) - 6                    # 3 items of 4
        assert I.masked_sum(x, np.array([[1, 0, 1]]), 3, 4, 8).tolist() == [[-6 + 2, -5 + 3, -4 + 4, -3 + 5]]
        x = np.full((1, 4096 * 2), -32768)
        s = I.masked_sum(x, np.ones((1, 4096), int), 4096, 2, 16)
        assert s.tolist() == [[-(2 ** 27)] * 2]
        with pytest.raises(I.IntSpecError):
            I.masked_sum(np.zeros((1, 4097), int), np.ones((1, 4097), int), 4097, 1, 8)

    def test_embedding_refuses_out_of_range(self):
        t = np.arange(12).reshape(4, 3)
        assert I.embedding(np.array([3, 0]), t).tolist() == [[9, 10, 11], [0, 1, 2]]
        with pytest.raises(I.Refused):
            I.embedding(np.array([4]), t)
        with pytest.raises(I.Refused):
            I.embedding(np.array([-1]), t)


# ------------------------------------------------------------------------------------------------- graph

def test_graph_rows_independent_of_batch_size():
    w = RNG.integers(-128, 127, (6, 10), endpoint=True)
    ops = [I.LinearOp(0, 0, w, RNG.integers(-1000, 1000, 6), np.full(6, 32768), np.full(6, 20), 8, 16),
           I.ReluOp(0, 0),
           I.LinearOp(0, 0, RNG.integers(-128, 127, (3, 6), endpoint=True), np.zeros(3, int), np.full(3, 32768),
                      np.full(3, 30), 16, 16)]
    g = I.chain(ops, 8, 10)
    x = RNG.integers(-128, 127, (1000, 10), endpoint=True)
    y = I.check_batch_invariance(g, x, [1, 3, 64, 999])
    assert y.shape == (1000, 3)


def test_graph_validation():
    g = I.chain([I.LinearOp(0, 0, np.ones((2, 3), int), np.zeros(2, int), np.full(2, 32768), np.full(2, 15), 8, 8)],
                8, 3)
    g.validate()
    g.ops[0].in_bits = 16
    with pytest.raises(I.IntSpecError):
        g.validate()
    head = I.LinearOp(0, 1, np.ones((2, 3), int), np.zeros(2, int), np.zeros(0), np.zeros(0), 8, 32, 0,
                      np.array([0.1], np.float32))
    g = I.IntGraph([I.Value(8, 3), I.Value(32, 2)], [head], [1])
    g.validate()
    head.seg_len = 256
    with pytest.raises(I.IntSpecError, match="fast path"):
        g.validate()
    head.seg_len = 0
    head.w_scales = np.array([0.1, 0.2], np.float32)
    with pytest.raises(I.IntSpecError, match="single weight scale"):
        g.validate()


def test_output_bytes_mixed_dtypes():
    V = [I.Value(8, 2), I.Value(16, 1), I.Value(32, 1)]
    ops = [I.LinearOp(0, 1, np.array([[1, 1]]), np.array([0]), np.array([32768]), np.array([15]), 8, 16),
           I.LinearOp(0, 2, np.array([[1, -1]]), np.array([-1]), np.zeros(0), np.zeros(0), 8, 32, 0,
                      np.array([1.0], np.float32))]
    g = I.IntGraph(V, ops, [1, 2])
    y = g.run(np.array([[3, 4], [-128, 127]]))
    assert y.tolist() == [[7, -2], [-1, -256]]
    assert g.output_bytes(y) == (np.array([7], "<i2").tobytes() + np.array([-2], "<i4").tobytes()
                                 + np.array([-1], "<i2").tobytes() + np.array([-256], "<i4").tobytes())
