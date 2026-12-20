//! Integer distance bands for the forward yard's candidate search.
pub const MARGIN_MIN: i64 = 2;
pub const MARGIN_MAX: i64 = 4;
pub const YARD_HALF: i64 = 2;

/// Extra cells beyond the preferred band. Reject if any defense is too
/// close or all are too far. floor(sqrt(d2)) < r iff d2 < r*r for r >= 0.
pub fn extra(defs: &[(i64, i64, i64)], x: i64, y: i64) -> Option<i64> {
    let mut best = 5;
    for &(cx, cy, reach) in defs {
        let dx = x - cx;
        let dy = y - cy;
        let d2 = dx * dx + dy * dy;
        let near = reach + YARD_HALF + MARGIN_MIN;
        if d2 < near * near {
            return None;
        }
        let base = reach + YARD_HALF + MARGIN_MAX;
        while best > 0 && d2 < (base + best) * (base + best) {
            best -= 1;
        }
    }
    (best <= 4).then_some(best)
}

#[test]
fn forward_range_matches_integer_distance() {
    for defs in [
        &[][..],
        &[(42, 65, 15)][..],
        &[(42, 65, 15), (50, 63, 0), (70, 66, 8)][..],
        &[(70, 66, 8), (50, 63, 0), (42, 65, 15)][..],
    ] {
        for x in 10i64..100 {
            for y in 30i64..100 {
                let margin = defs
                    .iter()
                    .map(|&(a, b, r)| ((a - x).pow(2) + (b - y).pow(2)).isqrt() - r)
                    .min()
                    .unwrap_or(99)
                    - YARD_HALF;
                let want = (MARGIN_MIN..=MARGIN_MAX + 4)
                    .contains(&margin)
                    .then_some((margin - MARGIN_MAX).max(0));
                assert_eq!(extra(defs, x, y), want, "{defs:?} at {x},{y}");
            }
        }
    }
}
