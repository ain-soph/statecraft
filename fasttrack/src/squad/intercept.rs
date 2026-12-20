//! Local S3 air buckets for one tactics pass. Each occupied cell has
//! one representative per class, independent of the number of aircraft.
use crate::shared_grid::{CELLS, block};

pub const DISK: usize = 0;
pub const ZEP: usize = 1;
pub const OTHER: usize = 2;

// Intersection of the weapon disk and a complete 8x8 tile. For
// common ranges this replaces up to eight square roots per query.
const fn disks<const N: usize>(r: i64) -> [u64; N] {
    let mut masks = [0; N];
    let side = 8 + 2 * r;
    let mut i = 0;
    while i < N {
        let x = i as i64 % side - r;
        let y = i as i64 / side - r;
        let mut row = 0;
        while row < 8 {
            let d = r * r - (y - row) * (y - row);
            if d >= 0 {
                let w = d.isqrt();
                let lo = if x - w < 0 { 0 } else { x - w };
                let hi = if x + w > 7 { 7 } else { x + w };
                if lo <= hi {
                    masks[i] |= ((2u64 << hi) - (1u64 << lo)) << (row * 8);
                }
            }
            row += 1;
        }
        i += 1;
    }
    masks
}

fn disk(r: i64) -> &'static [u64] {
    static CLOSE: [u64; 144] = disks(2);
    static SHORT: [u64; 400] = disks(6);
    static MOBILE: [u64; 676] = disks(9);
    static MEDIUM: [u64; 784] = disks(10);
    static LONG: [u64; 1024] = disks(12);
    static SHIP: [u64; 1600] = disks(16);
    match r {
        2 => &CLOSE,
        6 => &SHORT,
        9 => &MOBILE,
        10 => &MEDIUM,
        12 => &LONG,
        16 => &SHIP,
        _ => &[],
    }
}

#[derive(Clone, Copy)]
struct Tile {
    x: i64,
    y: i64,
    next: u16,
    rows: u64,
    index: [u16; 64],
}

pub struct Air<const N: usize> {
    heads: [[u16; CELLS]; 3],
    tiles: [Tile; N],
    used: usize,
    bounds: [(i64, i64, i64, i64); 3],
}

impl<const N: usize> Air<N> {
    pub const EMPTY: Self = Self {
        heads: [[0; CELLS]; 3],
        tiles: [Tile {
            x: 0,
            y: 0,
            next: 0,
            rows: 0,
            index: [0; 64],
        }; N],
        used: 0,
        bounds: [(i64::MAX, i64::MAX, -1, -1); 3],
    };

    // S3 clamps outlying cells to its edge. Fold instead and check the
    // original tile coordinates, so different map regions never alias.
    fn bucket(&self, k: usize, x: i64, y: i64) -> (usize, usize) {
        let side = crate::shared_grid::SIDE as i64 * 8;
        let b = block(x % side, y % side);
        let mut i = self.heads[k][b] as usize;
        while i != 0 {
            let t = &self.tiles[i - 1];
            if t.x == x && t.y == y {
                return (b, i);
            }
            i = t.next as usize;
        }
        (b, 0)
    }

    pub fn add(&mut self, k: usize, x: i64, y: i64, index: usize) {
        let (tx, ty) = (x & !7, y & !7);
        let (b, mut i) = self.bucket(k, tx, ty);
        if i == 0 {
            i = self.used + 1;
            self.used = i;
            let t = &mut self.tiles[i - 1];
            t.x = tx;
            t.y = ty;
            t.next = self.heads[k][b];
            self.heads[k][b] = i as u16;
            let (x0, y0, x1, y1) = self.bounds[k];
            self.bounds[k] = (tx.min(x0), ty.min(y0), tx.max(x1), ty.max(y1));
        }
        let t = &mut self.tiles[i - 1];
        let bit = ((y - ty) * 8 + x - tx) as usize;
        if t.rows & (1 << bit) == 0 {
            t.rows |= 1 << bit;
            t.index[bit] = index as u16;
        }
    }

    /// Closest occupied cell, using the same floored distance as the
    /// mother lane. Each occupied row contributes at most two neighbors.
    pub fn nearest_floor(&self, k: usize, x: i64, y: i64, r: i64) -> Option<i64> {
        let (x0, y0, x1, y1) = self.bounds[k];
        let limit = (r + 1) * (r + 1);
        let mut best = limit;
        let mut ty = ((y - r) & !7).max(y0);
        while ty <= (y + r).min(y1) {
            let mut tx = ((x - r) & !7).max(x0);
            while tx <= (x + r).min(x1) {
                let (_, i) = self.bucket(k, tx, ty);
                if i != 0 {
                    let mut rows = self.tiles[i - 1].rows;
                    let cut = (1u64 << (x - tx).clamp(0, 8)) - 1;
                    while rows != 0 {
                        let shift = rows.trailing_zeros() & !7;
                        let bits = (rows >> shift) & 255;
                        rows &= !(255 << shift);
                        let dy = ty + i64::from(shift / 8) - y;
                        if dy * dy >= best { continue; }
                        let mut dx = r + 1;
                        if bits & cut != 0 {
                            dx = x - tx - i64::from(63 - (bits & cut).leading_zeros());
                        }
                        if bits & !cut != 0 {
                            dx = dx.min(tx + i64::from((bits & !cut).trailing_zeros()) - x);
                        }
                        best = best.min(dx * dx + dy * dy);
                    }
                }
                tx += 8;
            }
            ty += 8;
        }
        (best < limit).then(|| best.isqrt())
    }

    pub fn overhead(&self, x: i64, y: i64) -> Option<usize> {
        self.find(ZEP, x, y, 2)
    }

    /// A station needs a contact even when the engine handles firing.
    /// Class order matches the reflex pass. Each class uses a reachable
    /// representative, with no scan over aircraft sharing a cell.
    pub fn contact(&self, x: i64, y: i64, reach: i64) -> Option<(usize, usize)> {
        for k in [DISK, ZEP, OTHER] {
            if let Some(i) = self.find(k, x, y, reach) {
                return Some((k, i));
            }
        }
        None
    }

    /// Find an in-range representative. Inspect at most eight occupied
    /// rows per tile, even when the entire roster overlaps.
    pub fn find(&self, k: usize, x: i64, y: i64, r: i64) -> Option<usize> {
        let (x0, y0, x1, y1) = self.bounds[k];
        if x + r < x0 || y + r < y0 || x - r > x1 + 7 || y - r > y1 + 7 {
            return None;
        }
        let masks = disk(r);
        let left_tile = ((x - r) & !7).max(x0);
        let right_tile = (x + r).min(x1);
        let r2 = r * r;
        let mut ty = ((y - r) & !7).max(y0);
        while ty <= (y + r).min(y1) {
            let mut tx = left_tile;
            while tx <= right_tile {
                let (_, i) = self.bucket(k, tx, ty);
                if i != 0 {
                    let t = &self.tiles[i - 1];
                    let mut rows = t.rows;
                    if !masks.is_empty() {
                        let at = (y - ty + r) * (8 + 2 * r) + x - tx + r;
                        let hits = rows & masks[at as usize];
                        if hits != 0 {
                            return Some(t.index[hits.trailing_zeros() as usize] as usize);
                        }
                        tx += 8;
                        continue;
                    }
                    while rows != 0 {
                        let row = rows.trailing_zeros() & !7;
                        let dy = ty + i64::from(row / 8) - y;
                        let left = r2 - dy * dy;
                        if left >= 0 {
                            let w = left.isqrt();
                            let lo = (x - w - tx).clamp(0, 8);
                            let hi = (x + w - tx + 1).clamp(0, 8);
                            let hits = (rows >> row) & ((1u64 << hi) - (1u64 << lo));
                            if hits != 0 {
                                return Some(
                                    t.index[(row + hits.trailing_zeros()) as usize] as usize,
                                );
                            }
                        }
                        rows &= !(255u64 << row);
                    }
                }
                tx += 8;
            }
            ty += 8;
        }
        None
    }
}

#[test]
fn dense_bucket_keeps_late_discs_and_exact_reach() {
    let mut a = Air::<480>::EMPTY;
    for i in 0..478 {
        a.add(OTHER, 7, 8, i);
    }
    a.add(DISK, 10, 12, 478);
    a.add(DISK, 330, 332, 479);
    assert_eq!(a.used, 3);
    assert_eq!(a.find(OTHER, 7, 8, 0), Some(0));
    assert_eq!(a.find(DISK, 7, 8, 5), Some(478));
    assert_eq!(a.find(DISK, 7, 8, 4), None);
    assert_eq!(a.find(DISK, 330, 332, 0), Some(479));
    assert_eq!(a.find(ZEP, 7, 8, 8), None);
}

#[test]
fn disk_and_fallback_queries_match_scalar_reach() {
    let mut map = Air::<64>::EMPTY;
    for i in 0..64 {
        map.add(DISK, 80 + i as i64 % 8, 80 + i as i64 / 8, i);
    }
    for r in [2, 6, 7, 9, 10, 12, 16] {
        for y in 62i64..=105 {
            for x in 62i64..=105 {
                let expected = (0..64usize).find(|&i| {
                    let dx = 80 + i as i64 % 8 - x;
                    let dy = 80 + i as i64 / 8 - y;
                    dx * dx + dy * dy <= r * r
                });
                assert_eq!(map.find(DISK, x, y, r), expected);
            }
        }
    }
}

/// A live, in-range attack needs no new order unless a higher priority
/// threat has appeared. Close Kirov movement is handled before this step.
pub fn select(
    ship: bool,
    lock: Option<usize>,
    mut find: impl FnMut(usize) -> Option<usize>,
) -> Option<usize> {
    for kind in [DISK, ZEP, OTHER] {
        if lock == Some(kind) || (kind == OTHER && !ship) {
            return None;
        }
        if let Some(i) = find(kind) {
            return Some(i);
        }
    }
    None
}

#[test]
fn valid_attack_avoids_reselection_unless_priority_changes() {
    assert_eq!(select(true, Some(DISK), |_| panic!("retarget")), None);
    assert_eq!(
        select(false, Some(ZEP), |k| {
            assert_eq!(k, DISK);
            None
        }),
        None
    );
    assert_eq!(
        select(false, Some(ZEP), |k| (k == DISK).then_some(44)),
        Some(44)
    );
    assert_eq!(select(false, None, |k| (k == OTHER).then_some(3)), None);
    assert_eq!(select(true, None, |k| (k == OTHER).then_some(3)), Some(3));
}

#[test]
fn station_contact_keeps_ordinary_air_and_prioritizes_specials() {
    let mut air = Air::<4>::EMPTY;
    air.add(OTHER, 12, 10, 7);
    air.add(ZEP, 14, 10, 3);
    air.add(DISK, 16, 10, 5);
    assert_eq!(air.contact(10, 10, 1), None);
    assert_eq!(air.contact(10, 10, 2), Some((OTHER, 7)));
    assert_eq!(air.contact(10, 10, 4), Some((ZEP, 3)));
    assert_eq!(air.contact(10, 10, 6), Some((DISK, 5)));
}

#[test]
fn overhead_is_inclusive_and_ignores_other_aircraft() {
    let mut a = Air::<3>::EMPTY;
    a.add(OTHER, 7, 7, 1);
    a.add(ZEP, 9, 7, 2);
    assert_eq!(a.overhead(7, 7), Some(2));
    assert_eq!(a.overhead(7, 8), None);
}

/// The small-flight counterpart of the tile query.
pub fn flight_distance(points: &[(i64, i64)], x: i64, y: i64, r: i64) -> Option<i64> {
    let d2 = points.iter().map(|&(a, b)| {
        let (dx, dy) = (a - x, b - y);
        dx * dx + dy * dy
    }).min()?;
    (d2 < (r + 1) * (r + 1)).then(|| d2.isqrt())
}

#[test]
fn nearest_floor_matches_scalar_including_diagonal_fringe() {
    let mut a = Air::<480>::EMPTY;
    let points = [(7i64, 8i64), (9, 7), (9, 11), (15, 15), (327, 328)];
    for i in 0..480 {
        let (x, y) = points[i % points.len()];
        a.add(OTHER, x, y, i);
    }
    for x in 0i64..30 {
        for y in 0i64..30 {
            let d = points.iter().map(|&(u,v)| ((x-u).pow(2)+(y-v).pow(2)).isqrt()).min();
            let expected = d.filter(|&n| n <= 10);
            assert_eq!(a.nearest_floor(OTHER, x, y, 10), expected);
            assert_eq!(flight_distance(&points, x, y, 10), expected);
        }
    }
    assert_eq!(a.nearest_floor(OTHER, 337, 329, 10), Some(10));
    assert_eq!(a.nearest_floor(OTHER, 338, 328, 10), None);
}

/// A station keeps its roster slot across passes. After a death or
/// reorder, build one fallback index for all stale slots in this pass.
pub struct Slots<const N: usize> {
    keys: [(i64, u16); N],
    built: bool,
}

impl<const N: usize> Slots<N> {
    pub const EMPTY: Self = Self { keys: [(0, 0); N], built: false };

    pub fn resolve(&mut self, hint: u16, h: i64, len: usize, handle: impl Fn(usize) -> i64) -> Option<usize> {
        let i = hint as usize;
        if i < len && handle(i) == h {
            return Some(i);
        }
        let keys = &mut self.keys[..len];
        if !self.built {
            for (j, key) in keys.iter_mut().enumerate() {
                *key = (handle(j), j as u16);
            }
            if !keys.is_sorted() { keys.sort_unstable(); }
            self.built = true;
        }
        keys.binary_search_by_key(&h, |k| k.0).ok().map(|j| keys[j].1 as usize)
    }
}

#[test]
fn station_slots_validate_replacements_and_reuse_one_index() {
    let roster = [88, 42, 17, 88 + (1i64 << 32)];
    let mut slots = Slots::<4>::EMPTY;
    assert_eq!(slots.resolve(1, 42, 4, |i| roster[i]), Some(1));
    assert!(!slots.built);
    assert_eq!(slots.resolve(0, roster[3], 4, |i| roster[i]), Some(3));
    assert_eq!(slots.resolve(4, 17, 4, |_| panic!("rebuilt")), Some(2));
    assert_eq!(slots.resolve(2, 777, 4, |i| roster[i]), None);
    assert_eq!(Slots::<4>::EMPTY.resolve(0, 42, 0, |_| unreachable!()), None);
}

/// A historical mission or an estimated weapon radius alone cannot
/// establish that the defender is currently firing at a visible aircraft.
pub fn locked_air(live: &[(i64, usize)], attacking: bool, target: i64, in_range: i64) -> Option<usize> {
    if !attacking || target == 0 || in_range <= 0 { return None; }
    live.binary_search_by_key(&target, |a| a.0).ok().map(|j| live[j].1)
}

#[test]
fn air_lock_requires_live_mission_range_and_visible_handle() {
    let live = [(42, 5), (44, 3)];
    assert_eq!(locked_air(&live, true, 44, 1), Some(3));
    assert_eq!(locked_air(&live, true, 43, 1), None);
    assert_eq!(locked_air(&live, false, 42, 1), None);
    assert_eq!(locked_air(&live, true, 42, 0), None);
    assert_eq!(locked_air(&live, true, 42, -1), None);
}
