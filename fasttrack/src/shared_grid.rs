//! Incremental 8-cell buckets. Query masks restore snapshot order.
pub const SIDE: usize = 40;
pub const CELLS: usize = SIDE * SIDE;

fn axis(x: i64) -> usize {
    (x / 8).clamp(0, SIDE as i64 - 1) as usize
}

pub fn block(x: i64, y: i64) -> usize {
    SIDE * axis(y) + axis(x)
}

#[cfg(test)]
struct Reference<const N: usize> {
    head: [u16; CELLS + 1],
    idx: [u16; N],
}

#[cfg(test)]
impl<const N: usize> Reference<N> {
    pub const EMPTY: Self = Self {
        head: [0; CELLS + 1],
        idx: [0; N],
    };

    pub fn clear(&mut self) {
        self.head.fill(0);
    }

    pub fn count(&mut self, k: usize) {
        self.head[k] += 1;
    }

    /// Pages must cover 0..CELLS in order, including empty blocks.
    pub fn prefix(&mut self, start: usize, end: usize) {
        let mut sum = if start == 0 { 0 } else { self.head[start - 1] };
        // Four u16 lanes fit in a word. Counts and every partial sum are
        // bounded by the source capacity, so no addition crosses a lane.
        let mut chunks = self.head[start..end].chunks_exact_mut(4);
        for h in &mut chunks {
            let mut v = u64::from(h[0])
                | (u64::from(h[1]) << 16)
                | (u64::from(h[2]) << 32)
                | (u64::from(h[3]) << 48);
            v += v << 16;
            v += v << 32;
            v += u64::from(sum) * 0x0001_0001_0001_0001;
            sum = (v >> 48) as u16;
            h.copy_from_slice(&[v as u16, (v >> 16) as u16, (v >> 32) as u16, sum]);
        }
        for h in chunks.into_remainder() {
            sum += *h;
            *h = sum;
        }
        self.head[CELLS] = sum;
    }

    pub fn scatter(&mut self, k: usize, i: usize) {
        self.head[k] -= 1;
        self.idx[usize::from(self.head[k])] = i as u16;
    }

    /// Adjacent columns within one row occupy a contiguous slice.
    pub fn near(&self, x: i64, y: i64, radius: i64) -> Candidates {
        const { assert!(N <= 512) };
        let r = radius.saturating_abs();
        let left = axis(x.saturating_sub(r));
        let right = axis(x.saturating_add(r)) + 1;
        let mut result = Candidates {
            words: [0; 8],
            word: 0,
        };
        for row in axis(y.saturating_sub(r))..=axis(y.saturating_add(r)) {
            let lo = usize::from(self.head[row * SIDE + left]);
            let hi = usize::from(self.head[row * SIDE + right]);
            for &index in &self.idx[lo..hi] {
                let i = usize::from(index);
                result.words[i / 64] |= 1 << (i % 64);
            }
        }
        result
    }
}

// One-based links leave zero as the empty sentinel. The occupancy
// mask skips empty columns even for large, sparse neighbourhoods.
pub struct Buckets<const N: usize> {
    occupied: [u64; SIDE],
    head: [u16; CELLS],
    next: [u16; N],
    prev: [u16; N],
}

impl<const N: usize> Buckets<N> {
    pub const EMPTY: Self = Self {
        occupied: [0; SIDE],
        head: [0; CELLS],
        next: [0; N],
        prev: [0; N],
    };

    fn insert(&mut self, k: usize, i: usize) {
        let first = self.head[k];
        let id = i as u16 + 1;
        if first == 0 {
            self.occupied[k / SIDE] |= 1 << (k % SIDE);
        } else {
            self.prev[first as usize - 1] = id;
        }
        self.prev[i] = 0;
        self.next[i] = first;
        self.head[k] = id;
    }

    fn remove(&mut self, k: usize, i: usize) {
        let (prev, next) = (self.prev[i], self.next[i]);
        if prev == 0 {
            self.head[k] = next;
            if next == 0 {
                self.occupied[k / SIDE] &= !(1 << (k % SIDE));
            }
        } else {
            self.next[prev as usize - 1] = next;
        }
        if next != 0 {
            self.prev[next as usize - 1] = prev;
        }
    }

    pub fn near(&self, x: i64, y: i64, radius: i64) -> Candidates {
        const { assert!(N <= 512 && SIDE < 64) };
        let r = radius.saturating_abs();
        let left = axis(x.saturating_sub(r));
        let right = axis(x.saturating_add(r)) + 1;
        let mask = (1u64 << right) - (1u64 << left);
        let mut result = Candidates {
            words: [0; 8],
            word: 0,
        };
        for row in axis(y.saturating_sub(r))..=axis(y.saturating_add(r)) {
            let mut cols = self.occupied[row] & mask;
            while cols != 0 {
                let mut id = self.head[row * SIDE + cols.trailing_zeros() as usize];
                cols &= cols - 1;
                while id != 0 {
                    let i = id as usize - 1;
                    result.words[i / 64] |= 1 << (i % 64);
                    id = self.next[i];
                }
            }
        }
        result
    }
}

// Restore source order across buckets before applying any local cap.
pub struct Candidates {
    words: [u64; 8],
    word: usize,
}

impl Iterator for Candidates {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        while self.word < self.words.len() {
            let bits = &mut self.words[self.word];
            if *bits != 0 {
                let index = 64 * self.word + bits.trailing_zeros() as usize;
                *bits &= *bits - 1;
                return Some(index);
            }
            self.word += 1;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn compare<const N: usize>(point: impl Fn(usize) -> (i64, i64)) {
        let mut buckets = Reference::<N>::EMPTY;
        let key = |i| {
            let (x, y) = point(i);
            block(x, y)
        };
        for n in [N, 0, N / 2, N] {
            buckets.clear();
            for i in 0..n {
                buckets.count(key(i));
            }
            for start in (0..CELLS).step_by(117) {
                buckets.prefix(start, (start + 117).min(CELLS));
            }
            for i in (0..n).rev() {
                buckets.scatter(key(i), i);
            }
            assert_eq!(usize::from(buckets.head[CELLS]), n);
            for (k, pair) in buckets.head.windows(2).enumerate() {
                let entries = &buckets.idx[pair[0] as usize..pair[1] as usize];
                assert!(entries.windows(2).all(|w| w[0] < w[1]));
                assert!(entries.iter().all(|&i| key(i as usize) == k));
            }
            for (x, y) in [(0, 0), (8, 8), (319, 320), (500, 500)] {
                for r in [0, 1, 7, 8, 9, 40, 1000] {
                    let d2 = |i| {
                        let (a, b) = point(i);
                        (a - x).pow(2) + (b - y).pow(2)
                    };
                    let inside = |&i: &usize| d2(i) <= r * r;
                    let exact = || buckets.near(x, y, r).filter(inside);
                    let linear = || (0..n).filter(inside);
                    assert!(exact().eq(linear()));
                    assert_eq!(
                        exact().min_by_key(|&i| d2(i)),
                        linear().min_by_key(|&i| d2(i))
                    );
                    for cap in [48, 64, 96, 128, 160] {
                        assert!(exact().take(cap).eq(linear().take(cap)));
                        assert!(
                            exact()
                                .filter(|&i| i < cap)
                                .eq((0..n.min(cap)).filter(inside))
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn ordered_candidates_match_linear() {
        assert_eq!(block(-1, -9), 0);
        assert_eq!(block(320, 500), CELLS - 1);
        compare::<480>(|i| ((i * 37 % 520) as i64, (i * 43 % 520) as i64));
        compare::<480>(|i| (if i % 2 == 0 { 9 } else { 7 }, 8));
        compare::<320>(|_| (500, 500));
    }
}

pub const ARMED: u8 = 4;
pub const AIR: u8 = 8;
pub const DEFENSE: u8 = 16;
pub const HARVESTER: u8 = 32;

// Low two bits are HIT_GROUND and HIT_AIR. Cell components are SDK u16.
pub struct Rows<const N: usize> {
    pub buckets: Buckets<N>,
    pub len: usize,
    pub x: [u16; N],
    pub y: [u16; N],
    pub flags: [u8; N],
    pub value: [i64; N],
    pub reach5: [i32; N],
    pub reach6: [i32; N],
    pub speed: [u8; N],
    pub threat_rank: [u16; N],
    pub threats: u16,
}

impl<const N: usize> Rows<N> {
    const EMPTY: Self = Self {
        buckets: Buckets::EMPTY,
        len: 0,
        x: [0; N],
        y: [0; N],
        flags: [0; N],
        value: [0; N],
        reach5: [0; N],
        reach6: [0; N],
        speed: [0; N],
        threat_rank: [0; N],
        threats: 0,
    };
    pub fn d2(&self, i: usize, x: i64, y: i64) -> i64 {
        (i64::from(self.x[i]) - x).pow(2) + (i64::from(self.y[i]) - y).pow(2)
    }
    pub fn key(&self, i: usize) -> usize {
        block(self.x[i].into(), self.y[i].into())
    }
    pub fn position(&mut self, i: usize, x: u16, y: u16) -> bool {
        if (self.x[i], self.y[i]) != (x, y) {
            if self.key(i) != block(x.into(), y.into()) {
                return false;
            }
            self.x[i] = x;
            self.y[i] = y;
        }
        true
    }

    pub fn record(
        &mut self,
        i: usize,
        x: u16,
        y: u16,
        flags: u8,
        value: i64,
        range10: i32,
        speed: u8,
        threat: bool,
    ) -> usize {
        self.len = self.len.max(i + 1);
        self.x[i] = x;
        self.y[i] = y;
        self.flags[i] = flags;
        self.value[i] = value;
        self.speed[i] = speed;
        let reach = (i64::from(range10) + 9) / 10;
        self.reach5[i] = if range10 > 0 { reach as i32 } else { 5 };
        self.reach6[i] = if range10 > 0 { reach as i32 } else { 6 };
        self.threats += u16::from(threat);
        self.threat_rank[i] = if threat { self.threats } else { 0 };
        let k = self.key(i);
        self.buckets.insert(k, i);
        k
    }
}

pub struct Buf {
    pub seat: usize,
    pub epoch: i32,
    pub en: Rows<480>,
    pub bld: Rows<320>,
    pub air_idx: [u16; 480],
    pub air_n: usize,
    pub def_nofire: [i64; 320],
    pub def_rank: [u16; 320],
    pub defs: u16,
    pub grid: [[i64; 3]; CELLS],
    contributors: [u16; CELLS],
    weighted: [i64; 320],
    pub grid_set: [u64; 25],
}
impl Buf {
    pub const EMPTY: Self = Self {
        seat: 0,
        epoch: 0,
        en: Rows::EMPTY,
        bld: Rows::EMPTY,
        air_idx: [0; 480],
        air_n: 0,
        def_nofire: [0; 320],
        def_rank: [0; 320],
        defs: 0,
        grid: [[0; 3]; CELLS],
        contributors: [0; CELLS],
        weighted: [0; 320],
        grid_set: [0; 25],
    };
    // Prefix counters follow the page cursor. Spatial state survives
    // interrupted passes, including rows already appended or removed.
    pub fn begin(&mut self) {
        self.seat = 0;
        self.air_n = 0;
        self.en.threats = 0;
        self.bld.threats = 0;
        self.defs = 0;
    }

    fn withdraw(&mut self, k: usize) {
        self.contributors[k] -= 1;
        if self.contributors[k] == 0 {
            self.grid_set[k / 64] &= !(1 << (k % 64));
        }
    }

    pub fn remove_unit(&mut self, i: usize) {
        let k = self.en.key(i);
        self.en.buckets.remove(k, i);
        if self.en.flags[i] & ARMED != 0 {
            self.grid[k][0] -= self.en.value[i];
            self.grid[k][2] -= self.en.value[i] * i64::from(self.en.speed[i].max(1));
            self.withdraw(k);
        }
    }

    pub fn remove_building(&mut self, i: usize) {
        let k = self.bld.key(i);
        self.bld.buckets.remove(k, i);
        if self.bld.flags[i] & DEFENSE != 0 {
            self.grid[k][1] -= self.weighted[i];
            self.withdraw(k);
        }
    }

    pub fn retain_unit(&mut self, i: usize) {
        let f = self.en.flags[i];
        if f & (ARMED | 1) == ARMED | 1 {
            self.en.threats += 1;
            if self.en.threat_rank[i] != self.en.threats {
                self.en.threat_rank[i] = self.en.threats;
            }
        }
        if f & AIR != 0 {
            if self.air_idx[self.air_n] != i as u16 {
                self.air_idx[self.air_n] = i as u16;
            }
            self.air_n += 1;
        }
    }

    pub fn retain_building(&mut self, i: usize) {
        if self.bld.flags[i] & DEFENSE != 0 {
            self.bld.threats += 1;
            self.bld.threat_rank[i] = self.bld.threats;
            if self.bld.flags[i] & 1 != 0 {
                self.defs += 1;
                self.def_rank[i] = self.defs;
            }
        }
    }

    pub fn unit(
        &mut self,
        i: usize,
        x: u16,
        y: u16,
        flags: u8,
        value: i64,
        range10: i32,
        speed: u8,
    ) {
        let k = self.en.record(
            i,
            x,
            y,
            flags,
            value,
            range10,
            speed,
            flags & (ARMED | 1) == ARMED | 1,
        );
        if flags & AIR != 0 {
            self.air_idx[self.air_n] = i as u16;
            self.air_n += 1;
        }
        if flags & ARMED != 0 {
            self.contributors[k] += 1;
            self.grid_set[k / 64] |= 1 << (k % 64);
            self.grid[k][0] += value;
            self.grid[k][2] += value * i64::from(speed.max(1));
        }
    }
    pub fn building(
        &mut self,
        i: usize,
        x: u16,
        y: u16,
        flags: u8,
        cost: i64,
        hp: i64,
        fire: i64,
        range10: i32,
        weight: i64,
    ) {
        let defense = flags & DEFENSE != 0;
        let base = cost * hp / 100;
        self.def_nofire[i] = base;
        let raw = base * fire / 100;
        let k = self.bld.record(i, x, y, flags, raw, range10, 0, defense);
        self.def_rank[i] = if defense && flags & 1 != 0 {
            self.defs += 1;
            self.defs
        } else {
            0
        };
        if defense {
            self.contributors[k] += 1;
            self.grid_set[k / 64] |= 1 << (k % 64);
            self.weighted[i] = raw * weight / 100;
            self.grid[k][1] += self.weighted[i];
        }
    }
    // None selects ground danger, which excludes aircraft and ignores fire.
    pub fn values(&self, x: i64, y: i64, r: i64, weight: Option<i64>) -> (i64, i64) {
        let mut units = 0;
        let mut defs = 0;
        for i in self.en.buckets.near(x, y, r) {
            let f = self.en.flags[i];
            if f & ARMED != 0 && (weight.is_some() || f & AIR == 0) && self.en.d2(i, x, y) <= r * r
            {
                units += self.en.value[i];
            }
        }
        for i in self.bld.buckets.near(x, y, r) {
            if self.bld.flags[i] & DEFENSE != 0 && self.bld.d2(i, x, y) <= r * r {
                defs += match weight {
                    Some(w) => self.bld.value[i] * w / 100,
                    None => self.def_nofire[i],
                };
            }
        }
        (units, defs)
    }
}

impl Buf {
    pub fn defense_near(&self, x: i64, y: i64, r: i64) -> bool {
        self.bld
            .buckets
            .near(x, y, r)
            .any(|i| self.bld.flags[i] & DEFENSE != 0 && self.bld.d2(i, x, y) <= r * r)
    }

    pub fn threats_at(&self, x: i64, y: i64, kspeed: i64, horizon: i64) -> (i64, bool) {
        let mut value = 0;
        let mut air = false;
        let u = &self.en;
        for i in u.buckets.near(x, y, 40) {
            if !(1..=96).contains(&u.threat_rank[i]) {
                continue;
            }
            let d = u.d2(i, x, y);
            if d <= 1600
                && crate::econ::arrival_frames(
                    d.isqrt(),
                    u.reach5[i].into(),
                    kspeed * i64::from(u.speed[i]),
                ) <= horizon
            {
                value += u.value[i];
                air |= u.flags[i] & AIR != 0;
            }
        }
        let b = &self.bld;
        for i in b.buckets.near(x, y, 9) {
            if (1..=64).contains(&b.threat_rank[i]) && b.d2(i, x, y) <= 81 {
                value += b.value[i]
            }
        }
        (value, air)
    }
}

#[test]
fn brutal_and_global_ranks_match_source_scans() {
    let mut b = Buf::EMPTY;
    let point = |i: usize| {
        if i >= 180 {
            (320, 319)
        } else {
            ((i * 17 % 350) as i64, (i * 53 % 350) as i64)
        }
    };
    for i in 0..480 {
        let (x, y) = point(i);
        let flags = if i % 4 == 0 {
            0
        } else {
            ARMED | 1 | if i % 5 == 0 { AIR } else { 0 }
        };
        b.unit(i, x as u16, y as u16, flags, i as i64 + 1, 0, 6);
        if i < 320 {
            b.building(
                i,
                x as u16,
                y as u16,
                if i % 3 == 0 { 0 } else { DEFENSE | 1 },
                301 + i as i64,
                73,
                127,
                0,
                155,
            );
        }
    }
    assert!(
        b.air_idx[..b.air_n]
            .iter()
            .copied()
            .eq((0..480u16).filter(|i| i % 4 != 0 && i % 5 == 0))
    );
    let base = |i: usize| (301 + i as i64) * 73 / 100;
    let raw = |i| base(i) * 127 / 100;
    let units = || (0..480usize).filter(|i| i % 4 != 0);
    let defs = || (0..320usize).filter(|i| i % 3 != 0);
    assert_eq!(
        b.grid.iter().map(|g| g[1]).sum::<i64>(),
        defs().map(|i| raw(i) * 155 / 100).sum::<i64>()
    );
    for (x, y) in [(320, 319), (17, 53), (0, 0), (351, 352)] {
        let d = |i| {
            let (a, b) = point(i);
            (a - x).pow(2) + (b - y).pow(2)
        };
        for r in [0, 9, 40, 500] {
            assert_eq!(b.defense_near(x, y, r), defs().any(|i| d(i) <= r * r));
            for weight in [None, Some(0), Some(93), Some(155)] {
                let v = units()
                    .filter(|&i| d(i) <= r * r && (weight.is_some() || i % 5 != 0))
                    .map(|i| i as i64 + 1)
                    .sum();
                let f = defs()
                    .filter(|&i| d(i) <= r * r)
                    .map(|i| weight.map_or(base(i), |w| raw(i) * w / 100))
                    .sum();
                assert_eq!(b.values(x, y, r, weight), (v, f));
            }
        }
        let mut v = 0;
        let mut air = false;
        for i in units().take(96) {
            if d(i) <= 1600 && crate::econ::arrival_frames(d(i).isqrt(), 5, 60) <= 300 {
                v += i as i64 + 1;
                air |= i % 5 == 0;
            }
        }
        v += defs()
            .take(64)
            .filter(|&i| d(i) <= 81)
            .map(raw)
            .sum::<i64>();
        assert_eq!(b.threats_at(x, y, 10, 300), (v, air));
    }
}

/// Each completed map owns its truncated list. Intersect row and column
/// masks in that list's rank space, even after the world has advanced.
#[derive(Clone, Copy)]
pub struct MapIndex {
    pub linear: bool,
    count: usize,
    cols: [[u64; 3]; SIDE],
    rows: [[u64; 3]; SIDE],
    pub reach: i64,
}
impl MapIndex {
    pub const EMPTY: Self = Self {
        linear: false,
        count: 0,
        cols: [[0; 3]; SIDE],
        rows: [[0; 3]; SIDE],
        reach: 0,
    };
    pub fn add(&mut self, i: usize, x: i64, y: i64, r: i64) {
        self.count = i + 1;
        if self.linear {
            return;
        }
        self.cols[axis(x)][i / 64] |= 1 << (i % 64);
        self.rows[axis(y)][i / 64] |= 1 << (i % 64);
        self.reach = self.reach.max(r.abs());
    }
    pub fn near(&self, x: i64, y: i64, r: i64) -> Candidates {
        let mut out = Candidates {
            words: [0; 8],
            word: 0,
        };
        if self.linear {
            out.words[..self.count / 64].fill(u64::MAX);
            out.words[self.count / 64] = (1u64 << (self.count % 64)) - 1;
            return out;
        }
        for k in 0..self.count.div_ceil(64) {
            let mut cols = 0;
            for col in &self.cols[axis(x - r)..=axis(x + r)] {
                cols |= col[k];
            }
            if cols != 0 {
                let mut rows = 0;
                for row in &self.rows[axis(y - r)..=axis(y + r)] {
                    rows |= row[k];
                }
                out.words[k] = cols & rows;
            }
        }
        out
    }
}

#[cfg(test)]
#[test]
fn focus_skips_and_retreat_ties_match_linear() {
    let mut b = Buckets::<480>::EMPTY;
    // Alternating equal-distance hits in different blocks, with both
    // square-only and distant misses interleaved in source order.
    let xy = |i: usize| match i % 7 {
        0 => (300, 1),
        1 => (20, 20),
        2 | 3 => (20, 16),
        _ => (12, 16),
    };
    for i in 0..480 {
        let (x, y) = xy(i);
        b.insert(block(x, y), i);
    }
    let trace = |indices: &mut dyn Iterator<Item = usize>| {
        let mut checked = Vec::new();
        let mut dead = Vec::new();
        let mut accepted = Vec::new();
        let mut nearest = (17, usize::MAX);
        for i in indices {
            if accepted.len() == 48 {
                break;
            }
            let (x, y) = xy(i);
            let d = (x - 16).pow(2) + (y - 16).pow(2);
            if i % 11 == 0 || d > 16 {
                continue;
            }
            if d < nearest.0 {
                nearest = (d, i);
            }
            checked.push(i);
            if i % 5 == 0 {
                continue;
            }
            if i % 3 == 0 {
                dead.push(i);
                continue;
            }
            accepted.push(i);
        }
        (checked, dead, accepted, nearest)
    };
    let expected = trace(&mut (0..480));
    assert_eq!(expected.2.len(), 48);
    assert_eq!(expected.3, (16, 2));
    assert!(!expected.1.is_empty());
    assert_eq!(trace(&mut b.near(16, 16, 4)), expected);
}

#[test]
fn interrupted_updates_match_rebuilt_buckets() {
    let mut b = Buf::EMPTY;
    let mut reference = Reference::<480>::EMPTY;
    let mut keys = [0; 480];
    for (frame, n) in [480, 270, 300, 300, 50, 0, 480].into_iter().enumerate() {
        b.begin();
        reference.clear();
        while b.en.len > n {
            b.en.len -= 1;
            b.remove_unit(b.en.len);
        }
        let mut expected = [[0i64; 3]; CELLS];
        let mut occupied = [0u64; 25];
        let mut threats = 0;
        let mut air = Vec::new();
        for i in 0..n {
            let x = if i % 3 == 0 {
                frame
            } else {
                (17 * i + 5 * frame) % 400
            };
            let y = if i % 3 == 0 { 1 } else { (7 * i) % 400 };
            let k = block(x as i64, y as i64);
            keys[i] = k;
            reference.count(k);
            let f = match (i + frame / 2) % 4 {
                0 => 0,
                1 => AIR,
                _ => ARMED | 1,
            };
            if f & AIR != 0 {
                air.push(i as u16);
            }
            if f & ARMED != 0 {
                threats += 1;
                expected[k][0] += i as i64;
                expected[k][2] += 3 * i as i64;
                occupied[k / 64] |= 1 << (k % 64);
            }
            if i < b.en.len && b.en.flags[i] == f && b.en.position(i, x as u16, y as u16) {
                b.retain_unit(i);
            } else {
                if i < b.en.len {
                    b.remove_unit(i);
                }
                b.unit(i, x as u16, y as u16, f, i as i64, 0, 3);
            }
            assert_eq!(
                b.en.threat_rank[i],
                if f & ARMED != 0 { threats } else { 0 }
            );
            if frame == 1 && i == 100 {
                break;
            }
        }
        if frame == 1 {
            continue;
        }
        assert_eq!(b.grid, expected);
        assert_eq!(b.grid_set, occupied);
        assert_eq!(&b.air_idx[..b.air_n], air);
        reference.prefix(0, CELLS);
        for i in (0..n).rev() {
            reference.scatter(keys[i], i);
        }
        for k in 0..CELLS {
            let (x, y) = ((k % SIDE * 8) as i64, (k / SIDE * 8) as i64);
            for r in [0, 9, 40] {
                assert!(b.en.buckets.near(x, y, r).eq(reference.near(x, y, r)));
            }
        }
    }
}
