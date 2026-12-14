"""intref: the integer spec's standard answer. Each spec edge from DESIGN v1.1 §4.4 (b) / §4.5 has its own case:
negative-numerator division, sigma = 0 rows, both ends of the shift range, accumulators at the int32 bound."""
import math
from fractions import Fraction

import numpy as np
import pytest

import intref as I

RNG = np.random.Generator(np.random.PCG64(1214))


def py_trunc(a, b):
    return int(Fraction(a, b))                     # int() of a Fraction truncates toward zero


def py_floor(a, b):
    return math.floor(Fraction(a, b))


def py_round_shift(x, n):
    return math.floor(Fraction(x, 2 ** n) + Fraction(1, 2))


# ------------------------------------------------------------------------------------------------- division

class TestDivision:
    def test_negative_numerators_truncate_toward_zero(self):
        a = [-7, -6, -1, -2, 0, 1, 7, I.INT32_MIN, I.INT32_MAX, -(2 ** 31 - 1)]
        b = [2, 4, 3, 2, 5, 3, 2, 7, 7, 2]
        got = I.div_trunc(np.array(a), np.array(b)).tolist()
        assert got == [py_trunc(x, y) for x, y in zip(a, b)]
        assert got[:4] == [-3, -1, 0, -1]          # numpy // would give -4, -2, -1, -1

    def test_trunc_and_floor_differ_only_on_negative_non_multiples(self):
        assert int(I.div_trunc(-7, 2)) == -3 and int(I.div_floor(-7, 2)) == -4
        assert int(I.div_trunc(-8, 2)) == int(I.div_floor(-8, 2)) == -4
        assert int(I.div_trunc(7, 2)) == int(I.div_floor(7, 2)) == 3

    def test_random_against_exact_rationals(self):
        a = RNG.integers(I.INT32_MIN, I.INT32_MAX, 20000, endpoint=True)
        b = RNG.integers(1, I.INT32_MAX, 20000, endpoint=True)
        b[:5000] = RNG.integers(1, 50, 5000)        # small divisors: many non-zero remainders
        t, f = I.div_trunc(a, b).tolist(), I.div_floor(a, b).tolist()
        assert t == [py_trunc(int(x), int(y)) for x, y in zip(a, b)]
        assert f == [py_floor(int(x), int(y)) for x, y in zip(a, b)]

    @pytest.mark.parametrize("b", [0, -1, -7])
    def test_divisor_must_be_positive(self, b):
        # also excludes INT32_MIN / -1 (the only overflowing signed division)
        with pytest.raises(I.IntSpecError):
            I.div_trunc(np.array([I.INT32_MIN, 5]), np.array([1, b]))
        with pytest.raises(I.IntSpecError):
            I.div_floor(5, b)

    def test_operand_width_checked(self):
        with pytest.raises(I.IntRangeError):
            I.div_trunc(2 ** 31, 3)
        assert int(I.div_trunc(-(2 ** 62), 3, bits=63)) == py_trunc(-(2 ** 62), 3)
        assert int(I.div_trunc(I.INT64_MIN + 1, 7, bits=64)) == py_trunc(I.INT64_MIN + 1, 7)
        with pytest.raises(I.IntRangeError):
            I.div_trunc(I.INT64_MIN, 7, bits=64)

    def test_floats_rejected(self):
        with pytest.raises(I.IntSpecError):
            I.div_trunc(np.array([1.0]), np.array([2]))

    def test_mode_switch(self, monkeypatch):
        assert int(I.div(-7, 2)) == -3
        monkeypatch.setattr(I, "DIV_MODE", "floor")
        assert int(I.div(-7, 2)) == -4
        monkeypatch.setattr(I, "DIV_MODE", "nearest")
        with pytest.raises(I.IntSpecError):
            I.div(1, 2)


# ------------------------------------------------------------------------------------------------- shifts

class TestRoundShift:
    def test_ties_round_half_up_for_both_signs(self):
        x = [1, -1, 3, -3, 2, -2, 5, -5, 0]
        assert I.round_shift(np.array(x), 1).tolist() == [1, 0, 2, -1, 1, -1, 3, -2, 0]
        assert I.round_shift(np.array(x), 1).tolist() == [py_round_shift(v, 1) for v in x]

    def test_random_against_exact_rationals(self):
        n = RNG.integers(1, 62, 20000, endpoint=True)
        x = RNG.integers(-(2 ** 62), 2 ** 62, 20000)
        got = I.round_shift(x, n).tolist()
        assert got == [py_round_shift(int(a), int(b)) for a, b in zip(x, n)]

    def test_shift_range_ends(self):
        # n = 1
        xs = [I.INT64_MAX - 1, I.INT64_MAX - 2, I.INT64_MIN, I.INT64_MIN + 1]
        assert I.round_shift(np.array(xs), 1).tolist() == [py_round_shift(v, 1) for v in xs] == \
            [2 ** 62 - 1, 2 ** 62 - 1, -(2 ** 62), -(2 ** 62) + 1]
        # n = 62
        h = 2 ** 61
        xs = [h, h - 1, -h, -h - 1, I.INT64_MIN, I.INT64_MAX - h]
        assert I.round_shift(np.array(xs), 62).tolist() == [py_round_shift(v, 62) for v in xs] == [1, 0, 0, -1, -2, 1]

    def test_rounding_add_overflow_rejected(self):
        with pytest.raises(I.IntRangeError):
            I.round_shift(I.INT64_MAX - 2 ** 61 + 1, 62)
        with pytest.raises(I.IntRangeError):
            I.round_shift(I.INT64_MAX, 1)

    @pytest.mark.parametrize("n", [0, -1, 63, 64])
    def test_shift_outside_range_rejected(self, n):
        with pytest.raises(I.IntSpecError):
            I.round_shift(np.array([5, 6]), np.array([3, n]))

    def test_per_channel_shift_broadcasts(self):
        x = np.array([[100, 100, 100], [-100, -100, -100]])
        n = np.array([1, 3, 6])
        assert I.round_shift(x, n).tolist() == [[py_round_shift(v, k) for v, k in zip(r, n.tolist())] for r in x.tolist()]


# ------------------------------------------------------------------------------------------------- requant, saturation

class TestRequant:
    def test_matches_exact_formula(self):
        acc = RNG.integers(I.INT32_MIN, I.INT32_MAX, (500, 8), endpoint=True)
        M = RNG.integers(2 ** 30, I.INT32_MAX, 8, endpoint=True)
        n = RNG.integers(31, 62, 8, endpoint=True)
        got = I.requant(acc, M, n, 16)
        lo, hi = I.lim(16, I.NARROW)
        exp = [[min(max(py_round_shift(int(a) * int(m), int(k)), lo), hi) for a, m, k in zip(r, M, n)] for r in acc]
        assert got.tolist() == exp

    def test_saturates_both_ends(self):
        acc = np.array([[I.INT32_MAX, I.INT32_MIN, 0, 1000, -1000]])
        assert I.requant(acc, 2 ** 30, 30, 8).tolist() == [[127, -127, 0, 127, -127]]
        assert I.requant(acc, 2 ** 30, 30, 8, narrow=False).tolist() == [[127, -128, 0, 127, -128]]
        assert I.requant(acc, 2 ** 30, 30, 16).tolist() == [[32767, -32767, 0, 1000, -1000]]
        # exactly at the edge: no clamp needed
        assert I.requant(np.array([127, -127, 128, -128]), 2 ** 30, 30, 8).tolist() == [127, -127, 127, -127]

    def test_extreme_product_stays_in_int64(self):
        acc = np.array([I.INT32_MIN, I.INT32_MAX])
        got = I.requant(acc, I.INT32_MAX, 62, 16).tolist()
        assert got == [py_round_shift(I.INT32_MIN * I.INT32_MAX, 62), py_round_shift(I.INT32_MAX ** 2, 62)] == [-1, 1]
        got = I.requant(acc, I.INT32_MAX, 1, 32)
        assert got.tolist() == [max(py_round_shift(I.INT32_MIN * I.INT32_MAX, 1), I.INT32_MIN + 1),
                                min(py_round_shift(I.INT32_MAX ** 2, 1), I.INT32_MAX)]

    def test_operand_checks(self):
        with pytest.raises(I.IntRangeError):
            I.requant(np.array([2 ** 31]), 1, 1, 8)
        with pytest.raises(I.IntSpecError):
            I.requant(np.array([5]), 0, 1, 8)
        with pytest.raises(I.IntSpecError):
            I.requant(np.array([5]), -3, 1, 8)
        with pytest.raises(I.IntRangeError):
            I.requant(np.array([5]), 2 ** 31, 1, 8)
        with pytest.raises(I.IntSpecError):
            I.saturate(np.array([5]), 12)

    def test_gemmlowp_is_a_g0_stub(self):
        with pytest.raises(NotImplementedError):
            I.requant_gemmlowp(np.array([1]), 1, 1, 8)

    def test_relu(self):
        assert I.relu(np.array([-5, 0, 7])).tolist() == [0, 0, 7]


# ------------------------------------------------------------------------------------------------- dot products

def py_linear(x, w, b):
    return [[sum(int(a) * int(c) for a, c in zip(r, wr)) + int(bb) for wr, bb in zip(w, b)] for r in x]


class TestLinear:
    @pytest.mark.parametrize("in_bits", [8, 16])
    def test_exact_against_python_ints(self, in_bits):
        q = I.lim(in_bits, True)[1]
        x = RNG.integers(-q, q, (20, 37), endpoint=True)
        w = RNG.integers(-127, 127, (5, 37), endpoint=True)
        b = RNG.integers(-(2 ** 20), 2 ** 20, 5)
        assert I.linear(x, w, b, in_bits).tolist() == py_linear(x, w, b)

    def test_accumulator_at_the_int32_bound(self):
        K = I.INT32_MAX // (127 * 127)                      # 133,144 terms of 127 * 127
        r = I.INT32_MAX - K * 127 * 127
        x = np.full((2, K), 127)
        x[1] = -127
        w = np.full((1, K), 127)
        out = I.linear(x, w, np.array([r]), 8)
        assert out[0, 0] == I.INT32_MAX                       # exactly the largest int32
        out = I.linear(x[1:], w, np.array([-r]), 8)
        assert out[0, 0] == -I.INT32_MAX
        with pytest.raises(I.IntRangeError):
            I.linear(x, w, np.array([r + 1]), 8)              # one past the bound

    def test_partial_sums_count_not_just_the_result(self):
        # final value 0, but in sequential int32 order the first half already overflows: must be rejected
        K = 2 * (I.INT32_MAX // (127 * 127)) + 2
        x = np.full((1, K), 127)
        x[0, K // 2:] = -127
        w = np.full((1, K), 127)
        with pytest.raises(I.IntRangeError):
            I.linear(x, w, np.array([0]), 8)

    def test_w8a16_bound(self):
        K = I.INT32_MAX // (32767 * 127)                      # 516 terms with the narrow range
        x = np.full((1, K), 32767)
        w = np.full((1, K), 127)
        assert I.linear(x, w, np.array([0]), 16)[0, 0] == K * 32767 * 127
        with pytest.raises(I.IntRangeError):
            I.linear(np.full((1, K + 1), 32767), np.full((1, K + 1), 127), np.array([0]), 16)

    def test_operand_ranges(self):
        with pytest.raises(I.IntRangeError):
            I.linear(np.array([[300]]), np.array([[1]]), np.array([0]), 8)       # int16 value into W8A8
        with pytest.raises(I.IntRangeError):
            I.linear(np.array([[1]]), np.array([[-128]]), np.array([0]), 8)      # narrow int8 weights
        with pytest.raises(I.IntSpecError):
            I.linear(np.array([[1, 2]]), np.array([[1]]), np.array([0]), 8)      # shapes
        with pytest.raises(I.IntSpecError):
            I.linear(np.array([[1]]), np.array([[1]]), np.array([0]), 4)

    def test_segmenting_is_a_g0_stub(self):
        with pytest.raises(NotImplementedError):
            I.linear_segmented(np.zeros((1, 4), int), np.zeros((1, 4), int), np.zeros(1, int), 8, 2)


# ------------------------------------------------------------------------------------------------- isqrt

class TestIsqrt:
    def test_exhaustive_small(self):
        n = np.arange(0, 1 << 20)
        assert np.array_equal(I.isqrt(n), np.array([math.isqrt(int(v)) for v in n]))

    def test_around_squares_and_powers_of_two(self):
        ms = sorted({1, 2, 3, 2 ** 15, 2 ** 16 - 1, 2 ** 30, 2 ** 31 - 1} | set(RNG.integers(2, 2 ** 31 - 1, 3000).tolist()))
        ns = [v for m in ms for v in (m * m - 1, m * m, m * m + 1) if 0 <= v < 2 ** 62]
        ns += [2 ** k + d for k in range(62) for d in (-1, 0, 1) if 0 <= 2 ** k + d < 2 ** 62]
        ns += [2 ** 62 - 1]
        got = I.isqrt(np.array(ns, dtype=np.int64)).tolist()
        assert got == [math.isqrt(v) for v in ns]

    def test_random_large(self):
        n = RNG.integers(0, 2 ** 62, 100000)
        assert I.isqrt(n).tolist() == [math.isqrt(int(v)) for v in n]

    def test_iteration_count(self):
        k = I.isqrt_iters(62)
        assert 3 <= k <= 8
        # fewer steps than the proof are not enough for every input
        n = np.array([2 ** 61 + 12345, 2 ** 62 - 1, 3 * 2 ** 59])
        assert I.isqrt(n, iters=1).tolist() != [math.isqrt(int(v)) for v in n]

    def test_domain(self):
        with pytest.raises(I.IntRangeError):
            I.isqrt(np.array([-1]))
        with pytest.raises(I.IntRangeError):
            I.isqrt(np.array([2 ** 62]))


# ------------------------------------------------------------------------------------------------- normalisation pieces

class TestNormPieces:
    def test_sigma_zero_row(self):
        x = np.array([[5, 5, 5, 5], [1, 2, 3, 4], [-7, -7, -7, -7]])
        mu, var = I.mean_var(x)
        sigma = I.isqrt(var)
        assert mu.tolist() == [5, 2, -7] and var.tolist() == [0, 1, 0] and sigma.tolist() == [0, 1, 0]
        with pytest.raises(I.IntSpecError):
            I.normalize(x, mu, sigma, out_shift=8)                          # undefined without a floor
        out = I.normalize(x, mu, sigma, out_shift=8, sigma_min=1)
        assert out[0].tolist() == [0, 0, 0, 0] and out[2].tolist() == [0, 0, 0, 0]
        assert out[1].tolist() == [py_trunc((v - 2) * 256, 1) for v in [1, 2, 3, 4]]

    def test_negative_mean_and_numerators_truncate(self):
        x = np.array([[-3, -2, -2]])
        mu, var = I.mean_var(x)
        assert mu.tolist() == [-2]                                         # -7 / 3 -> -2 (floor would be -3)
        out = I.normalize(np.array([[-3, 4]]), np.array([0]), np.array([3]), out_shift=0)
        assert out.tolist() == [[-1, 1]]

    def test_reduction_bounds(self):
        x = np.full((1, 4), I.INT32_MAX // 2)
        with pytest.raises(I.IntRangeError):
            I.mean_var(x)                                                   # sum |x| over int32
        y = np.array([[-40000, 40000]])
        with pytest.raises(I.IntRangeError):
            I.mean_var(y, sq_bits=32)                                       # square sum over int32
        z = np.array([[I.INT32_MAX, -I.INT32_MAX, I.INT32_MAX, -I.INT32_MAX]])
        with pytest.raises(I.IntRangeError):
            I.mean_var(z, sum_bits=64)                                      # square sum 2^64 - ...: would wrap int64
        mu, var = I.mean_var(z[:, :2], sum_bits=64)                         # two terms: 2^63 - 2^33 + 2, fits
        assert mu.tolist() == [0] and var.tolist() == [I.INT32_MAX ** 2]

    def test_nonlinear_ops_are_g0_stubs(self):
        with pytest.raises(NotImplementedError):
            I.gelu(np.array([1]), None)
        with pytest.raises(NotImplementedError):
            I.softmax(np.array([1]), None)


# ------------------------------------------------------------------------------------------------- graph

def test_graph_rows_independent_of_batch_size():
    w = RNG.integers(-127, 127, (6, 10), endpoint=True)
    op1 = I.LinearOp(w=w, bias=RNG.integers(-1000, 1000, 6), M=np.full(6, 2 ** 30), n=np.full(6, 38), in_bits=8,
                     out_bits=16, relu=True)
    op2 = I.LinearOp(w=RNG.integers(-127, 127, (3, 6), endpoint=True), bias=np.zeros(3, int), M=np.full(3, 2 ** 30),
                     n=np.full(3, 40), in_bits=16, out_bits=16)
    g = I.IntGraph(ops=[op1, op2], in_bits=8)
    x = RNG.integers(-127, 127, (1000, 10), endpoint=True)
    y = I.run_rows(g, x, batch_sizes=[1, 3, 64, 999])
    assert y.shape == (1000, 3)
    with pytest.raises(I.IntRangeError):
        g.run(np.full((1, 10), 128))
