//! Shared code of the W5 engine-behaviour probes (P0-TASKS W5; DESIGN 8.5
//! T12, T14). Not a bot itself.
//!
//! Host part (tested): cell geometry, the densest 3x3 block of a point set,
//! the T14 route's wait points, reading an ini word.
//!
//! wasm32 part (`sim`):
//! - [`sim::Kit`]: builds a base and units fast with the probe-only cheats
//!   (`AddMoney`, `IgnorePrerequisites`, `InstantProduction`; RFC 0001 6j
//!   lets a bot help its own house, and the cheat audit counts them). A bot
//!   cannot `CreateObject`, so everything a scenario needs is produced:
//!   the start MCV deploys, buildings are queued and placed on a
//!   `Placeable` cell, finished units are let out with `TakeProduct`.
//! - block snapshots (every object in a 3x3 cell block), superweapon
//!   charge reads (`find` scope 8), the refused-order line
//!   (`OrderRefused`, a global event).
//!
//! Probes only (package names `probe-*`), never in a release (AGENTS.md 4).
#![cfg_attr(not(test), no_std)]

/// A cell as (x, y).
pub type Xy = (i32, i32);

/// Squared distance in cells.
pub const fn dist2(a: Xy, b: Xy) -> i32 {
    let dx = a.0 - b.0;
    let dy = a.1 - b.1;
    dx * dx + dy * dy
}

/// Whether `p` lies in the 3x3 block around `center`.
pub const fn in_block(center: Xy, p: Xy) -> bool {
    let dx = p.0 - center.0;
    let dy = p.1 - center.1;
    dx >= -1 && dx <= 1 && dy >= -1 && dy <= 1
}

/// The point of `points` whose 3x3 block holds the most points (ties: the
/// earliest), and that count; `None` for no points.
pub fn densest_block(points: &[Xy]) -> Option<(Xy, usize)> {
    let mut best: Option<(Xy, usize)> = None;
    for &p in points {
        let n = points.iter().filter(|&&q| in_block(p, q)).count();
        if best.is_none_or(|(_, m)| n > m) {
            best = Some((p, n));
        }
    }
    best
}

/// The wait points of a straight route from `from` to `to`: every `step`
/// cells along the line, the last one `stop_short` cells before `to`
/// (clamped to at least one point); a last point less than `step / 2`
/// past the one before replaces it. Writes at most `out.len()` points and
/// returns how many.
pub fn route_points(from: Xy, to: Xy, step: i32, stop_short: i32, out: &mut [Xy]) -> usize {
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let len = isqrt(dx * dx + dy * dy);
    if len == 0 || out.is_empty() || step <= 0 {
        return 0;
    }
    let end = (len - stop_short).max(step.min(len));
    let mut n = 0;
    let mut d = step;
    loop {
        let at = d.min(end);
        if n == out.len() {
            break;
        }
        let short = at == end && n > 0 && at - (d - step) < step / 2;
        if short {
            n -= 1;
        }
        out[n] = (from.0 + dx * at / len, from.1 + dy * at / len);
        n += 1;
        if at == end {
            break;
        }
        d += step;
    }
    n
}

/// Integer square root (floor).
pub const fn isqrt(v: i32) -> i32 {
    if v <= 0 {
        return 0;
    }
    let mut x = v;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + v / x) / 2;
    }
    x
}

/// A rules value's first word: text before `;` or `,`, trimmed.
pub fn ini_word(raw: &str) -> &str {
    let end = raw.find([';', ',']).unwrap_or(raw.len());
    raw[..end].trim()
}

#[cfg(target_arch = "wasm32")]
pub mod sim;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks() {
        assert!(in_block((5, 5), (4, 6)));
        assert!(!in_block((5, 5), (7, 5)));
        let pts = [(0, 0), (10, 10), (11, 10), (10, 11), (20, 20)];
        assert_eq!(densest_block(&pts), Some(((10, 10), 3)));
        assert_eq!(densest_block(&[]), None);
    }

    #[test]
    fn routes() {
        let mut out = [(0, 0); 16];
        // 50 cells east, a point every 10, the last 15 short of the end.
        let n = route_points((0, 0), (50, 0), 10, 15, &mut out);
        // The last is 5 (= step / 2) past 30: kept.
        assert_eq!(&out[..n], &[(10, 0), (20, 0), (30, 0), (35, 0)]);
        // 58 long, stop 14 short: end 44, 4 past 40, so 44 replaces 40.
        let n = route_points((0, 0), (58, 0), 10, 14, &mut out);
        assert_eq!(&out[..n], &[(10, 0), (20, 0), (30, 0), (44, 0)]);
        // 61 long: end 47, 7 past 40, kept.
        let n = route_points((0, 0), (61, 0), 10, 14, &mut out);
        assert_eq!(&out[..n], &[(10, 0), (20, 0), (30, 0), (40, 0), (47, 0)]);
        // Shorter than one step: one point at the end minus nothing.
        let n = route_points((0, 0), (6, 0), 10, 15, &mut out);
        assert_eq!(&out[..n], &[(6, 0)]);
        // Diagonal.
        let n = route_points((0, 0), (30, 40), 20, 10, &mut out);
        assert_eq!(&out[..n], &[(12, 16), (24, 32)]);
        assert_eq!(route_points((3, 3), (3, 3), 10, 0, &mut out), 0);
        // Capped by the buffer.
        let mut two = [(0, 0); 2];
        assert_eq!(route_points((0, 0), (100, 0), 10, 0, &mut two), 2);
    }

    #[test]
    fn roots_and_words() {
        assert_eq!(isqrt(0), 0);
        assert_eq!(isqrt(1), 1);
        assert_eq!(isqrt(99), 9);
        assert_eq!(isqrt(100), 10);
        assert_eq!(dist2((1, 2), (4, 6)), 25);
        assert_eq!(ini_word(" crush ; comment"), "crush");
        assert_eq!(ini_word("own,enemy"), "own");
        assert_eq!(ini_word(""), "");
    }
}
