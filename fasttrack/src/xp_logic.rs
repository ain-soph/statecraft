//! M2 S0: the SDK-free part of explore.rs (the host tests check it): the
//! behaviour policy of one decision and its propensities.

/// Probabilities listed in an `xp` line.
pub const LIST: usize = 8;
/// Units of a listed probability.
pub const P_ONE: i64 = 100_000;
/// Profiles 1..=PROFILES (0 neutral).
pub const PROFILES: i32 = 6;
/// A profile's families' weight, in halvings of the temperature.
const PROFILE_HALVINGS: i64 = 2;
/// `round(65536 * 2^(-i/16))`, i = 0..=16.
const EXP2: [i64; 17] = [
    65536, 62757, 60097, 57549, 55109, 52773, 50535, 48393, 46341, 44376, 42495, 40693, 38968, 37316, 35734, 34219, 32768,
];

/// One candidate of a decision.
#[derive(Clone, Copy)]
pub struct XCand {
    /// Decision score (rule plus correction), the decision's units.
    pub score: i64,
    /// Feasible after the mask and the budget arbitration.
    pub ok: bool,
    /// Favoured by the game's profile (a "go" candidate of one of its
    /// families: explore.rs `cand`).
    pub fav: bool,
}

/// What [`decide`] chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pick {
    /// The chosen candidate (index into the slice).
    pub k: usize,
    /// Drawn by exploration (else the greedy choice).
    pub ex: bool,
    /// ln of the chosen candidate's behaviour probability, milli-nats.
    pub lp: i32,
    /// Feasible candidates.
    pub n: u16,
    /// Behaviour probabilities of the first `LIST` candidates, `P_ONE`
    /// units (0 for infeasible ones).
    pub p: [i32; LIST],
    pub np: usize,
}

/// `65536 * 2^(-x/16)` for `x` ≥ 0 (sixteenths of a halving), linear
/// between the table's points... exact at them.
fn exp2_neg16(x: i64) -> i64 {
    let (whole, part) = (x / 16, x % 16);
    if whole >= 40 {
        return 0;
    }
    EXP2[part as usize] >> whole
}

/// `log2(x) * 65536` for `x` ≥ 1 (bit by bit).
fn log2_fx(x: u64) -> i64 {
    let e = 63 - i64::from(x.leading_zeros());
    // The mantissa in [1, 2) as 1.31 fixed.
    let mut m: u128 = u128::from(if e >= 31 { x >> (e - 31) } else { x << (31 - e) });
    let mut out = e << 16;
    for bit in (0..16).rev() {
        m = (m * m) >> 31;
        if m >= 1 << 32 {
            m >>= 1;
            out += 1 << bit;
        }
    }
    out
}

/// `ln(num/den) * 1000`, rounded (num ≤ den, both ≥ 1).
fn ln_milli(num: u64, den: u64) -> i32 {
    let d = log2_fx(num) - log2_fx(den);
    // ln 2 = 0.693147...
    let v = d * 693_147;
    let r = if v < 0 { (v - 32_768_000) / 65_536_000 } else { (v + 32_768_000) / 65_536_000 };
    r as i32
}

/// A decision among `c` (explore.rs module doc): `eps` permille, `tau`
/// the halving gap (≥ 1), `prof` the profile, `draw` the random stream.
/// `greedy` must be a feasible index; without one feasible candidate it is
/// returned as is.
pub fn decide(c: &[XCand], greedy: usize, tau: i64, eps: i64, mut draw: impl FnMut() -> u64) -> Pick {
    let mut pick = Pick { k: greedy, ex: false, lp: 0, n: 0, p: [0; LIST], np: c.len().min(LIST) };
    let n = c.iter().filter(|x| x.ok).count();
    pick.n = n as u16;
    if n == 0 || greedy >= c.len() || !c[greedy].ok {
        if greedy < pick.np {
            pick.p[greedy] = P_ONE as i32;
        }
        return pick;
    }
    // Weights in 1/65536, relative to the best feasible score.
    let tau = tau.max(1);
    let eff = |y: &XCand| y.score.saturating_add(if y.fav { PROFILE_HALVINGS * tau } else { 0 });
    let best = c.iter().filter(|y| y.ok).map(eff).max().unwrap_or(0);
    let mut w = [0i64; 64];
    let mut sum = 0i64;
    for (i, y) in c.iter().enumerate().take(w.len()) {
        if y.ok {
            let gap16 = (best - eff(y)).min(1 << 40) * 16 / tau;
            // At least 1: every feasible candidate keeps some probability.
            w[i] = exp2_neg16(gap16).max(1);
            sum += w[i];
        }
    }
    if eps > 0 && (draw() % 1000) < eps as u64 {
        let mut r = (draw() % sum as u64) as i64;
        for (i, &wi) in w.iter().enumerate().take(c.len()) {
            if r < wi {
                pick.k = i;
                break;
            }
            r -= wi;
        }
        pick.ex = true;
    }
    // π_b(k) = ((1000 - eps) * sum * [k = greedy] + eps * w_k) / (1000 * sum).
    let den = 1000 * sum;
    let num = |i: usize| (if i == greedy { (1000 - eps) * sum } else { 0 }) + eps * w[i];
    for i in 0..pick.np {
        pick.p[i] = (num(i) * P_ONE / den) as i32;
    }
    pick.lp = ln_milli(num(pick.k).max(1) as u64, den as u64);
    pick
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn logs() {
        assert_eq!(log2_fx(1), 0);
        assert_eq!(log2_fx(2), 65536);
        assert_eq!(log2_fx(1024), 10 * 65536);
        assert!((log2_fx(3) - 103_872).abs() <= 2);
        assert_eq!(ln_milli(1, 1), 0);
        assert_eq!(ln_milli(1, 2), -693);
        assert_eq!(ln_milli(15, 100), -1897);
        assert_eq!(exp2_neg16(0), 65536);
        assert_eq!(exp2_neg16(16), 32768);
        assert_eq!(exp2_neg16(33), 62757 >> 2);
    }

    #[test]
    fn policy() {
        let c = [
            XCand { score: 100, ok: true, fav: false },
            XCand { score: 50, ok: true, fav: false },
            XCand { score: 500, ok: false, fav: false },
            XCand { score: 100, ok: true, fav: true },
        ];
        // No exploration: the greedy choice, probability 1.
        let p = decide(&c, 1, 50, 0, || 0);
        assert_eq!((p.k, p.ex, p.lp, p.n), (1, false, 0, 3));
        assert_eq!(&p.p[..4], &[0, 100_000, 0, 0]);
        // eps 150, tau 50: weights 1/4, 1/8, -, 1 (the favoured one is two
        // halvings up, so it is the best); the first draw explores
        // (0 < 150), the second (40,000 < 65,536) picks the last one.
        let mut draws = [0u64, 40_000].into_iter();
        let p = decide(&c, 1, 50, 150, || draws.next().unwrap());
        assert_eq!((p.k, p.ex, p.n), (3, true, 3));
        let sum = 16_384 + 8_192 + 65_536;
        let pr = |w: i64, g: bool| ((if g { 850 * sum } else { 0 }) + 150 * w) * 100_000 / (1000 * sum);
        assert_eq!(&p.p[..4], &[pr(16_384, false) as i32, pr(8_192, true) as i32, 0, pr(65_536, false) as i32]);
        assert_eq!(p.lp, ln_milli((150 * 65_536) as u64, (1000 * sum) as u64));
        // Nothing feasible: the greedy index stands.
        let none = [XCand { score: 1, ok: false, fav: false }];
        assert_eq!(decide(&none, 0, 50, 1000, || 0).n, 0);
    }
}
