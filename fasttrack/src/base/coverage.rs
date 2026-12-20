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
pub const fn toward_threat(dot: i64, len2: i64) -> bool {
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

// The two flight rings are always scored in this order, including ties.
pub const fn offset(i: usize) -> (i64, i64) {
    const C: [(i64, i64); 16] = [
        (100, 0), (92, 38), (71, 71), (38, 92), (0, 100), (-38, 92), (-71, 71), (-92, 38),
        (-100, 0), (-92, -38), (-71, -71), (-38, -92), (0, -100), (38, -92), (71, -71), (92, -38),
    ];
    let (x, y) = C[i % 16];
    let r = if i < 16 { 8 } else { 12 };
    (x * r / 100, y * r / 100)
}

// Radius 14 plus the outer ring's 12 cells. A bit denotes an exact
// integer disk hit. Runs can cross the boundary between the rings.
const SIDE: usize = 53;
const fn masks(radius: i64) -> [u32; SIDE * SIDE] {
    let mut table = [0; SIDE * SIDE];
    let mut j = 0;
    while j < table.len() {
        let mut i = 0;
        while i < 32 {
            let (x, y) = offset(i);
            let dx = j as i64 % 53 - 26 - x;
            let dy = j as i64 / 53 - 26 - y;
            if dx * dx + dy * dy <= radius * radius {
                table[j] |= 1 << i;
            }
            i += 1;
        }
        j += 1;
    }
    table
}

static GUN: [u32; SIDE * SIDE] = masks(10);
static ENEMY: [u32; SIDE * SIDE] = masks(8);
static BUILDING: [u32; SIDE * SIDE] = masks(14);

impl<const N: usize> Coverage<N> {
    /// Add each gun or threat to whole angular intervals. One prefix
    /// sum gives constant-time lookups for all 32 candidate destinations.
    pub fn rings(&self) -> [i64; 32] {
        let mut sums = [0; 32];
        if self.len == 0 { return sums; }
        let table = match self.radius {
            10 => &GUN,
            8 => &ENEMY,
            14 => &BUILDING,
            _ => return core::array::from_fn(|i| {
                let (x, y) = offset(i);
                self.at(self.origin.0 + x, self.origin.1 + y)
            }),
        };
        for &(x, y, v) in &self.points[..self.len] {
            let dx = (x - self.origin.0 + 26) as usize;
            let dy = (y - self.origin.1 + 26) as usize;
            if dx >= SIDE || dy >= SIDE { continue; }
            let mask = table[dy * SIDE + dx];
            let mut edges = mask ^ (mask << 1);
            while edges != 0 {
                let i = edges.trailing_zeros() as usize;
                sums[i] += if mask & (1 << i) != 0 { v } else { -v };
                edges &= edges - 1;
            }
        }
        for i in 1..32 { sums[i] += sums[i - 1]; }
        sums
    }
}

#[test]
fn rings_match_every_disk_boundary_and_overlap() {
    for r in [8, 10, 14] {
        for x in -27..=27 {
            for y in -27..=27 {
                let mut c = Coverage::<3>::new((100, 70), 12, r);
                c.add(100 + x, 70 + y, || 57);
                c.add(100 + x, 70 + y, || 42);
                c.add(100 - y, 70 + x, || 1);
                for (i, sum) in c.rings().into_iter().enumerate() {
                    let (dx, dy) = offset(i);
                    assert_eq!(sum, c.at(100 + dx, 70 + dy), "r={r} x={x} y={y} i={i}");
                }
            }
        }
    }
}

// Low nine bits hold squared distance (capped at 20 cells). Upper bits
// hold the segment and heading penalties in units of 2,000.
pub const fn geometry(dx: i64, dy: i64, x: i64, y: i64) -> u16 {
    let len = dx * dx + dy * dy;
    let dot = dx * x + dy * y;
    let t = if dot < 0 { 0 } else if dot > len { len } else { dot };
    let ex = x * len - dx * t;
    let ey = y * len - dy * t;
    let cross = ex * ex + ey * ey <= 16 * len * len;
    let toward = toward_threat(-dot, len * (x * x + y * y));
    let d = (x - dx) * (x - dx) + (y - dy) * (y - dy);
    let nearest = if d > 400 { 400 } else { d as u16 };
    nearest | ((10 * cross as u16 + 3 * toward as u16) << 9)
}

static CLOSE: [[u16; 32]; 625] = {
    let mut table = [[0; 32]; 625];
    let mut j = 0;
    while j < 625 {
        let mut i = 0;
        while i < 32 {
            let (dx, dy) = offset(i);
            table[j][i] = geometry(dx, dy, j as i64 % 25 - 12, j as i64 / 25 - 12);
            i += 1;
        }
        j += 1;
    }
    table
};

pub fn close(x: i64, y: i64) -> Option<&'static [u16; 32]> {
    if x.abs() > 12 || y.abs() > 12 { return None; }
    Some(&CLOSE[((y + 12) * 25 + x + 12) as usize])
}

pub fn turned(old: (i32, i32), new: (i32, i32)) -> bool {
    old != (0, 0) && new != (0, 0)
        && i64::from(old.0) * i64::from(new.0) + i64::from(old.1) * i64::from(new.1) <= 0
}

#[test]
fn flight_turn_requires_two_observed_headings() {
    assert!(!turned((0, 0), (1, 0)));
    assert!(!turned((1, 0), (0, 0)));
    assert!(!turned((1, 0), (1, 1)));
    assert!(turned((1, 0), (0, 1)));
    assert!(turned((1, 0), (-1, 0)));
}

#[test]
fn flight_geometry_matches_projection_and_integer_cosine() {
    for x in -16i64..=16 {
        for y in -16i64..=16 {
            for i in 0..32 {
                let (a, b) = offset(i);
                let dot = a*x + b*y;
                let len = a*a + b*b;
                let t = dot.clamp(0, len);
                let near = (x*len-a*t).pow(2) + (y*len-b*t).pow(2) <= 16*len*len;
                let toward = dot * 100 / (len * (x*x+y*y)).isqrt().max(1) > 30;
                let packed = close(x,y).map_or_else(|| geometry(a,b,x,y), |row| row[i]);
                assert_eq!(packed >> 9, 10 * near as u16 + 3 * toward as u16);
                assert_eq!(packed & 511, ((x-a).pow(2)+(y-b).pow(2)).min(400) as u16);
            }
        }
    }
}
