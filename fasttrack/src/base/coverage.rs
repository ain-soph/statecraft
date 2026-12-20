//! One destination search, one immutable roster. Drop points only when
//! their coverage cannot intersect the square containing all destinations.
pub struct Coverage<const N: usize> {
    points: [(i64, i64, i64); N],
    len: usize,
    origin: (i64, i64),
    span: i64,
    radius: i64,
}

impl<const N: usize> Coverage<N> {
    pub fn new(origin: (i64, i64), span: i64, radius: i64) -> Self {
        Self {
            points: [(0, 0, 0); N],
            len: 0,
            origin,
            span,
            radius,
        }
    }

    pub fn add(&mut self, x: i64, y: i64, value: impl FnOnce() -> i64) {
        let limit = self.span + self.radius;
        if (x - self.origin.0).abs() > limit || (y - self.origin.1).abs() > limit {
            return;
        }
        let v = value();
        if v != 0 {
            self.points[self.len] = (x, y, v);
            self.len += 1;
        }
    }

    pub fn at(&self, x: i64, y: i64) -> i64 {
        let mut sum = 0;
        for &(px, py, v) in &self.points[..self.len] {
            let (dx, dy) = (px - x, py - y);
            if dx * dx + dy * dy <= self.radius * self.radius {
                sum += v;
            }
        }
        sum
    }
}

#[test]
fn escape_keeps_boundary_and_stacked_guns_without_rescoring() {
    let points = [
        (78, 38, 2),
        (78, 38, 3),
        (122, 38, 7),
        (100, 60, 11),
        (123, 38, 13),
    ];
    let mut calls = 0;
    let mut map = Coverage::<5>::new((100, 38), 12, 10);
    for (x, y, v) in points {
        map.add(x, y, || {
            calls += 1;
            v
        });
    }
    for x in 88..=112 {
        for y in 26..=50 {
            let expected = points
                .iter()
                .filter(|&&(a, b, _)| (a - x) * (a - x) + (b - y) * (b - y) <= 100)
                .map(|p| p.2)
                .sum::<i64>();
            assert_eq!(map.at(x, y), expected);
        }
    }
    assert_eq!(calls, 4);
}

// The old test was dot * 100 / floor(sqrt(len2)) < -30, with division
// toward zero. For a negative dot this requires 31 whole percentage
// points. Compare squares to preserve that exact integer boundary.
pub fn toward_threat(dot: i64, len2: i64) -> bool {
    if dot >= 0 {
        return false;
    }
    let limit = -dot * 100 / 31;
    len2 < (limit + 1) * (limit + 1)
}

#[test]
fn heading_matches_integer_cosine_at_rounding_edges() {
    for dot in -500..=1 {
        let limit = (dot * -100i64 / 31).max(0);
        for n in [limit, limit + 1] {
            for len2 in [(n * n - 1).max(0), n * n, n * n + 1] {
                assert_eq!(
                    toward_threat(dot, len2),
                    dot * 100 / len2.isqrt().max(1) < -30
                );
            }
        }
    }
}

/// Keep the closest fliers in roster order at equal distances. Moving a
/// compact key avoids shifting all six parallel observation arrays.
pub fn nearest<const N: usize>(
    candidates: impl Iterator<Item = (usize, i64)>,
    mut visit: impl FnMut(usize, usize),
) -> usize {
    let mut keys = [u32::MAX; N];
    let mut len = 0;
    for (index, distance2) in candidates {
        // Caller bounds both the roster and squared range to 16 bits.
        let key = (distance2 as u32) << 16 | index as u32;
        if key >= keys[N - 1] {
            continue;
        }
        let at = keys[..len].partition_point(|&old| old < key);
        let end = len.min(N - 1);
        keys.copy_within(at..end, at + 1);
        keys[at] = key;
        len = (len + 1).min(N);
    }
    for (at, key) in keys[..len].iter().enumerate() {
        visit(at, (key & 0xffff) as usize);
    }
    len
}

#[test]
fn nearest_preserves_dense_ties_and_late_replacements() {
    for count in [0, 1, 23, 24, 25, 100, 480] {
        for step in [0, 1, 137] {
            let rows: Vec<_> = (0..count).map(|i| (i, ((480 - i) * step % 2305) as i64)).collect();
            let mut expected = rows.clone();
            expected.sort_by_key(|&(_, d)| d);
            let mut got = Vec::new();
            let n = nearest::<24>(rows.into_iter(), |at, i| {
                assert_eq!(at, got.len());
                got.push(i);
            });
            assert_eq!(n, count.min(24));
            assert_eq!(got, expected.iter().take(24).map(|p| p.0).collect::<Vec<_>>());
        }
    }
}
