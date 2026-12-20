//! FASTTRACK D6, M2 S0: the models' input rows (features.rs builds the
//! candidates, context.rs the global context; this file is SDK-free, so the
//! host tests check it). The Python twin is `eval/features.py` in the
//! statecraft repo: its `pack`, `pack_ctx` and quantizers must give the
//! same numbers for the same log fields (both test the same golden rows,
//! `tests` below and `eval/tests/test_features.py`).
//!
//! `CAND_VERSION` 2 (M2 S0, `runs/m2/DECISION.md`): a candidate row is
//! `CAND_LEN` = 96 i8 values, G0 quantization (symmetric, zero point 0,
//! per-tensor scale: the package's input scale reads 1.0 as [`ONE`]; every
//! value saturates to the narrow range ±127):
//! - 0..64 the candidate's own fields (the `cd`/`cx` log fields, as in
//!   version 1, now i8: [`CAND_FEATURES`]);
//! - 64..96 the seat's global context of the decision ([`CTX_LEN`] raw
//!   values, the `ft op=0 g=xa..xd` log groups, quantized by
//!   [`pack_ctx`]: [`CTX_FEATURES`]).
//! The econ model reads the context block alone ([`CTX_LEN`] i8).
//! Selection outcomes (`sel`, `rej`, `pick`) are never features.

/// Lanchester odds (percent) above this are scored as this (100 times
/// stronger; `lanchester_pct` gives 100,000 against nothing).
pub const ODDS_MAX: i64 = 10_000;

/// Values of one candidate row (`vera.models` "prod" and "action", i8).
pub const CAND_LEN: usize = 96;
/// The candidate's own block, before the context.
pub const LOCAL_LEN: usize = 64;
/// Global context values (raw in the log, i8 in a row).
pub const CTX_LEN: usize = 32;
/// Version of the layout below (the model packages' interface: a change
/// needs new models).
pub const CAND_VERSION: u16 = 2;
/// Where the family's one-hot starts; families past `LOCAL_LEN` get none.
pub const FAM_AT: usize = 16;
/// One-hot and flag value ("1.0").
pub const ONE: i64 = 64;
/// Largest magnitude of a quantized value (G0 `sat-narrow-symmetric`).
pub const Q_MAX: i64 = 127;

/// The candidate block's layout: (index, name), for the docs and the
/// Python twin. `lg(x)`: [`lg`]; `slg`: signed [`lg`]; `/d`: truncating
/// division (then clamped to ±127).
#[allow(dead_code)]
pub const CAND_FEATURES: [(usize, &str); 17] = [
    (0, "lg(n)"),
    (1, "lg(val/8)"),
    (2, "lg(bud/8)"),
    (3, "slg(pri)"),
    (4, "lg(eta) (0 without)"),
    (5, "has_eta*ONE"),
    (6, "lg(def/8)"),
    (7, "lg(en/8)"),
    (8, "slg(rule) (net, points)"),
    (9, "ps/8"),
    (10, "lg(lo/8)"),
    (11, "act=go*ONE"),
    (12, "act=hold*ONE"),
    (13, "act=retr*ONE"),
    (14, "act=other*ONE"),
    (15, "act vocabulary index"),
    (FAM_AT, "fam one-hot*ONE (vocabulary index), 48 places"),
];

/// How a context value is quantized.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Q {
    /// [`lg`] of the value divided by this.
    Lg(i64),
    /// Signed [`lg`] of the value divided by this.
    Slg(i64),
    /// The value divided by this (truncating), clamped to ±127.
    Div(i64),
    /// The value times this, clamped to ±127.
    Mul(i64),
    /// [`ONE`] when the value is not 0.
    Flag,
    /// [`ONE`] when the value equals this.
    Is(i64),
}

/// The context block: (name, quantization), at `LOCAL_LEN + index` of a
/// row. The names are the elements of the log groups `xa` (0..8), `xb`,
/// `xc`, `xd` (24..32). Values: credits (cost scaled by health), frames,
/// counts; `teta` is `TETA_NONE` without a threat.
pub const CTX_FEATURES: [(&str, Q); CTX_LEN] = [
    // xa: time and money
    ("frame", Q::Div(450)),
    ("cash", Q::Lg(8)),
    ("inc", Q::Lg(8)),
    ("army", Q::Lg(8)),
    ("earmy", Q::Lg(8)),
    ("base", Q::Lg(8)),
    ("ebase", Q::Lg(8)),
    ("def", Q::Lg(8)),
    // xb: forces
    ("edef", Q::Lg(8)),
    ("armyn", Q::Lg(1)),
    ("earmyn", Q::Lg(1)),
    ("harv", Q::Lg(1)),
    ("eharv", Q::Lg(1)),
    ("air", Q::Lg(8)),
    ("eair", Q::Lg(8)),
    ("pwr", Q::Slg(1)),
    // xc: power, threat, strategy
    ("lowp", Q::Flag),
    ("lvl", Q::Mul(16)),
    ("thr", Q::Lg(8)),
    ("teta", Q::Lg(1)),
    ("reach", Q::Lg(8)),
    ("aggr", Q::Div(4)),
    ("homep", Q::Div(1)),
    ("atkp", Q::Div(1)),
    // xd: who
    ("inf", Q::Flag),
    ("allied", Q::Is(0)),
    ("soviet", Q::Is(1)),
    ("yuri", Q::Is(2)),
    ("ctry", Q::Div(1)),
    ("nen", Q::Div(1)),
    ("prof", Q::Mul(16)),
    ("doct", Q::Mul(16)),
];

/// `teta` without a threat (far: `lg` 127).
pub const TETA_NONE: i64 = 65_535;

/// A candidate's numbers: the `cd` and `cx` fields of the log, the
/// vocabulary words as their indices (`fam`, `act`; schema order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vals {
    pub fam: u8,
    pub act: u8,
    pub n: u16,
    pub val: u32,
    pub bud: u32,
    pub pri: i32,
    pub eta: Option<u16>,
    pub def: u32,
    pub en: u32,
    /// The rule's score: `cd net` less `cd adj`.
    pub rule: i32,
    pub ps: u16,
    pub lo: u32,
}

/// Lanchester square law for a force worth `ours` against `theirs`: own
/// and enemy loss fractions, permille (the stronger side loses
/// `1 - sqrt(1 - (weaker/stronger)^2)`, the weaker all).
pub fn lanchester_losses(ours: i64, theirs: i64) -> (u16, u16) {
    if theirs <= 0 {
        return (0, 0);
    }
    if ours <= 0 {
        return (1000, 0);
    }
    let part = |weak: i64, strong: i64| {
        let r = (weak * 1000 / strong).min(1000);
        (1000 - (1_000_000 - r * r).isqrt()) as u16
    };
    if ours >= theirs { (part(theirs, ours), 1000) } else { (1000, part(ours, theirs)) }
}

/// Win share, permille, of Lanchester odds `odds` (percent; 100 = even).
pub fn win_pm(odds: i64) -> u16 {
    let r = odds.clamp(0, 100_000);
    (r * 1000 / (r + 100)) as u16
}

/// A log scale in i8 for a value `x` ≥ 0: 0 for 0, else `1 + 8e + m` with
/// `e` = floor(log2 x) and `m` the 3 bits after the leading one, at most
/// 127 (x below ~61,000 stays apart). Negative `x` gives 0.
pub fn lg(x: i64) -> i64 {
    if x <= 0 {
        return 0;
    }
    let x = x.min(1 << 40);
    let e = 63 - i64::from(x.leading_zeros());
    let m = ((x << 3) >> e) & 7;
    (1 + 8 * e + m).min(Q_MAX)
}

/// [`lg`] with the sign of `x`.
pub fn slg(x: i64) -> i64 {
    if x < 0 { -lg(-x) } else { lg(x) }
}

fn sat(v: i64) -> i8 {
    v.clamp(-Q_MAX, Q_MAX) as i8
}

/// One context value as the row holds it.
pub fn quant(q: Q, x: i64) -> i8 {
    sat(match q {
        Q::Lg(d) => lg(x / d),
        Q::Slg(d) => slg(x / d),
        Q::Div(d) => x / d,
        Q::Mul(m) => x.clamp(-Q_MAX, Q_MAX) * m,
        Q::Flag => {
            if x != 0 {
                ONE
            } else {
                0
            }
        }
        Q::Is(v) => {
            if x == v {
                ONE
            } else {
                0
            }
        }
    })
}

/// The context block of a row (or the econ model's whole input).
pub fn pack_ctx(raw: &[i64; CTX_LEN], out: &mut [i8]) {
    for (i, (&(_, q), &x)) in CTX_FEATURES.iter().zip(raw).enumerate() {
        out[i] = quant(q, x);
    }
}

/// `row` with the context `ctx` as the model's input (layout
/// [`CAND_FEATURES`], then [`CTX_FEATURES`]).
pub fn pack(row: &Vals, ctx: &[i64; CTX_LEN], out: &mut [i8; CAND_LEN]) {
    *out = [0; CAND_LEN];
    out[0] = sat(lg(i64::from(row.n)));
    out[1] = sat(lg(i64::from(row.val) / 8));
    out[2] = sat(lg(i64::from(row.bud) / 8));
    out[3] = sat(slg(i64::from(row.pri)));
    out[4] = sat(row.eta.map_or(0, |e| lg(i64::from(e))));
    out[5] = sat(if row.eta.is_some() { ONE } else { 0 });
    out[6] = sat(lg(i64::from(row.def) / 8));
    out[7] = sat(lg(i64::from(row.en) / 8));
    out[8] = sat(slg(i64::from(row.rule)));
    out[9] = sat(i64::from(row.ps) / 8);
    out[10] = sat(lg(i64::from(row.lo) / 8));
    // act: go, hold, retr, other (vocabulary order), and its index.
    out[11 + usize::from(row.act.min(3))] = ONE as i8;
    out[15] = sat(i64::from(row.act));
    let f = FAM_AT + usize::from(row.fam);
    if f < LOCAL_LEN {
        out[f] = ONE as i8;
    }
    pack_ctx(ctx, &mut out[LOCAL_LEN..]);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The golden context (eval/tests/test_features.py has the same).
    pub const GOLDEN_CTX: [i64; CTX_LEN] = [
        12_345, 10_000, 2_345, 23_456, 456_789, 30_000, 0, 1_601, //
        800, 17, 3, 4, 0, 2_000, 99_999_999, -350, //
        1, 2, 7_000, TETA_NONE, 640, 120, 60, 25, //
        0, 1, 1, 1, 7, 3, 2, -1,
    ];

    fn packed(v: &Vals, ctx: &[i64; CTX_LEN]) -> [i8; CAND_LEN] {
        let mut out = [0; CAND_LEN];
        pack(v, ctx, &mut out);
        out
    }

    #[test]
    fn log_scale() {
        let want = [(0, 0), (-5, 0), (1, 1), (2, 9), (3, 13), (7, 23), (8, 25), (1000, 80), (61_439, 127), (1 << 50, 127)];
        for (x, y) in want {
            assert_eq!(lg(x), y, "lg({x})");
        }
        assert_eq!(slg(-1000), -80);
    }

    /// The golden rows (eval/tests/test_features.py has the same).
    #[test]
    fn family_capacity_v2() {
        assert_eq!((CAND_VERSION, FAM_AT, LOCAL_LEN, CAND_LEN), (2, 16, 64, 96));
        assert_eq!(LOCAL_LEN - FAM_AT, 48);
    }

    #[test]
    fn golden_rows() {
        let row = Vals {
            fam: 1,
            act: 1,
            n: 12,
            val: 23_456,
            bud: 70_000,
            pri: 120,
            eta: Some(345),
            def: 1601,
            en: 9999,
            rule: -250,
            ps: 333,
            lo: 4567,
        };
        let mut want = [0i8; CAND_LEN];
        for (i, v) in [(0, 29), (1, 92), (2, 105), (3, 56), (4, 67), (5, 64), (6, 61), (7, 82), (8, -64), (9, 41), (10, 73), (12, 64), (15, 1), (17, 64)] {
            want[i] = v;
        }
        let ctx_want: [i8; CTX_LEN] = [
            27, 82, 66, 92, 126, 95, 0, 61, //
            53, 33, 13, 17, 0, 64, 127, -67, //
            64, 32, 78, 127, 51, 30, 60, 25, //
            0, 0, 64, 0, 7, 3, 32, -16,
        ];
        want[LOCAL_LEN..].copy_from_slice(&ctx_want);
        assert_eq!(packed(&row, &GOLDEN_CTX), want);
        // Saturation, no eta, act `other` (index 30), a family past the
        // one-hot, an empty context.
        let wide = Vals { fam: 50, act: 30, n: 9000, val: 4_000_000, eta: None, rule: -40_000, ps: 1000, pri: -5000, ..row };
        let mut want = [0i8; CAND_LEN];
        for (i, v) in [(0, 105), (1, 127), (2, 105), (3, -98), (6, 61), (7, 82), (8, -122), (9, 125), (10, 73), (14, 64), (15, 30)] {
            want[i] = v;
        }
        // An all-zero context: only `allied` (side 0) is set.
        want[LOCAL_LEN + 25] = 64;
        assert_eq!(packed(&wide, &[0; CTX_LEN]), want);
    }

    #[test]
    fn rule_helpers() {
        assert_eq!(win_pm(100), 500);
        assert_eq!(win_pm(0), 0);
        assert_eq!(lanchester_losses(100, 0), (0, 0));
        assert_eq!(lanchester_losses(0, 100), (1000, 0));
        assert_eq!(lanchester_losses(1000, 600), (200, 1000));
    }
}
