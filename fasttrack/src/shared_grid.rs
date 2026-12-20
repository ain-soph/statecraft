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
const fn identity<const N: usize>() -> [u16; N] {
    let mut out = [0; N];
    let mut i = 0;
    while i < N {
        out[i] = i as u16;
        i += 1;
    }
    out
}

pub struct Buckets<const N: usize> {
    // Repeated dense queries share source masks. Singleton buckets
    // bypass the cache. A splice changes source indices across buckets.
    cached: [core::cell::Cell<u16>; 64],
    masks: [core::cell::Cell<[u64; 8]>; 64],
    occupied: [u64; SIDE],
    head: [u16; CELLS],
    next: [u16; N],
    prev: [u16; N],
    slot: [u16; N],
    source: [u16; N],
    leaders: [[u16; 10]; CELLS],
    tag: [u16; N],
    tag_next: [u16; N],
    tag_prev: [u16; N],
}

impl<const N: usize> Buckets<N> {
    pub const EMPTY: Self = Self {
        cached: [const { core::cell::Cell::new(0) }; 64],
        masks: [const { core::cell::Cell::new([0; 8]) }; 64],
        occupied: [0; SIDE],
        head: [0; CELLS],
        next: [0; N],
        prev: [0; N],
        slot: identity(),
        source: identity(),
        leaders: [[0; 10]; CELLS],
        tag: [0; N],
        tag_next: [0; N],
        tag_prev: [0; N],
    };

    fn insert(&mut self, k: usize, i: usize) {
        self.cached[k % 64].set(0);
        let i = self.slot[i] as usize;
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

    // Target tags are mutually exclusive type names. Each list uses
    // stable nodes, so a source splice never changes its representative.
    fn link_tag(&mut self, k: usize, slot: usize, tag: u16) {
        if tag == 0 {
            return;
        }
        let head = &mut self.leaders[k][tag.trailing_zeros() as usize];
        self.tag[slot] = tag;
        self.tag_prev[slot] = 0;
        self.tag_next[slot] = *head;
        if *head != 0 {
            self.tag_prev[*head as usize - 1] = slot as u16 + 1;
        }
        *head = slot as u16 + 1;
    }

    pub fn representative(&self, k: usize, tag: u16) -> Option<usize> {
        if !tag.is_power_of_two() || tag >= 1024 {
            return None;
        }
        let id = self.leaders.get(k)?[tag.trailing_zeros() as usize];
        (id != 0).then(|| self.source[id as usize - 1] as usize)
    }

    fn remove(&mut self, k: usize, i: usize) {
        self.cached[k % 64].set(0);
        let i = self.slot[i] as usize;
        if self.tag[i] != 0 {
            let (prev, next) = (self.tag_prev[i], self.tag_next[i]);
            if prev == 0 {
                self.leaders[k][self.tag[i].trailing_zeros() as usize] = next;
            } else {
                self.tag_next[prev as usize - 1] = next;
            }
            if next != 0 {
                self.tag_prev[next as usize - 1] = prev;
            }
            self.tag[i] = 0;
        }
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
                let k = row * SIDE + cols.trailing_zeros() as usize;
                cols &= cols - 1;
                let mut id = self.head[k];
                let first = id as usize - 1;
                if self.next[first] == 0 {
                    let src = self.source[first] as usize;
                    result.words[src / 64] |= 1 << (src % 64);
                    continue;
                }
                let slot = k % 64;
                if self.cached[slot].get() != k as u16 + 1 {
                    let mut mask = [0u64; 8];
                    while id != 0 {
                        let i = id as usize - 1;
                        let src = self.source[i] as usize;
                        mask[src / 64] |= 1 << (src % 64);
                        id = self.next[i];
                    }
                    self.masks[slot].set(mask);
                    self.cached[slot].set(k as u16 + 1);
                }
                let mask = self.masks[slot].get();
                for j in 0..N.div_ceil(64) {
                    result.words[j] |= mask[j];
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
    // Prefix counts for threat and aircraft (buildings: ground defense).
    // Only [0, ranked) is valid, including after an interrupted pass.
    prefix: [(u16, u16); N],
    pub(crate) ranked: usize,
    keys: [u16; N],
}

#[derive(Default, Clone, Copy)]
pub struct NearCursor {
    block: usize,
    next: u16,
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
        prefix: [(0, 0); N],
        ranked: 0,
        keys: [0; N],
    };
    pub(crate) fn classify(&mut self, i: usize, tag: u16) {
        self.buckets
            .link_tag(self.key(i), self.buckets.slot[i] as usize, tag);
    }

    /// Stop before reading a candidate beyond cap. Continue in row-major
    /// bucket order next time. Return a short page at the end of a sweep.
    pub fn near_capped(
        &self,
        x: i64,
        y: i64,
        radius: i64,
        cap: usize,
        cursor: &mut NearCursor,
    ) -> Candidates {
        let mut out = Candidates {
            words: [0; 8],
            word: 0,
        };
        if cap == 0 {
            return out;
        }
        let r = radius.saturating_abs();
        let left = axis(x.saturating_sub(r));
        let right = axis(x.saturating_add(r));
        let top = axis(y.saturating_sub(r));
        let bottom = axis(y.saturating_add(r));
        let mask = (2u64 << right) - (1u64 << left);
        let b = &self.buckets;
        let mut seen = 0;
        for _ in 0..2 {
            let start = cursor.block;
            for row in top.max(start / SIDE)..=bottom {
                let mut cols = b.occupied[row] & mask;
                if row == start / SIDE {
                    cols &= u64::MAX << (start % SIDE);
                }
                while cols != 0 {
                    let k = row * SIDE + cols.trailing_zeros() as usize;
                    cols &= cols - 1;
                    let mut id = b.head[k];
                    if k == start && cursor.next != 0 && cursor.next as usize <= N {
                        let slot = cursor.next as usize - 1;
                        let i = b.source[slot] as usize;
                        if i < self.len && b.slot[i] as usize == slot && self.key(i) == k {
                            id = cursor.next;
                        }
                    }
                    while id != 0 {
                        let slot = id as usize - 1;
                        let i = b.source[slot] as usize;
                        out.words[i / 64] |= 1 << (i % 64);
                        id = b.next[slot];
                        seen += 1;
                        if seen == cap {
                            cursor.block = k + usize::from(id == 0);
                            cursor.next = id;
                            return out;
                        }
                    }
                }
            }
            *cursor = NearCursor::default();
            if seen != 0 || start == 0 {
                break;
            }
        }
        out
    }

    pub fn d2(&self, i: usize, x: i64, y: i64) -> i64 {
        (i64::from(self.x[i]) - x).pow(2) + (i64::from(self.y[i]) - y).pow(2)
    }
    pub fn key(&self, i: usize) -> usize {
        self.keys[i] as usize
    }

    // Keep bucket nodes stable across a contiguous source shift. The
    // inverse map is repaired with ranks before publication, never used
    // for writes, so preemption midway through the suffix is harmless.
    fn shift(&mut self, at: usize, insert: bool) {
        self.buckets.cached = [const { core::cell::Cell::new(0) }; 64];
        let end = self.len;
        let (from, to, spare) = if insert {
            (at, at + 1, end)
        } else {
            (at + 1, at, at)
        };
        let slot = self.buckets.slot[spare];
        self.buckets.slot.copy_within(from..end, to);
        self.buckets.slot[if insert { at } else { end - 1 }] = slot;
        self.x.copy_within(from..end, to);
        self.y.copy_within(from..end, to);
        self.keys.copy_within(from..end, to);
        self.flags.copy_within(from..end, to);
        self.speed.copy_within(from..end, to);
        self.value.copy_within(from..end, to);
        self.reach5.copy_within(from..end, to);
        self.reach6.copy_within(from..end, to);
        self.ranked = self.ranked.min(at);
        self.len = if insert { end + 1 } else { end - 1 };
    }

    fn counts(&self, end: usize) -> (u16, u16) {
        if end == 0 {
            (0, 0)
        } else {
            self.prefix[end - 1]
        }
    }

    // Return the old and new bucket only when the links actually moved.
    fn relocate(&mut self, i: usize, x: u16, y: u16) -> Option<(usize, usize)> {
        if (self.x[i], self.y[i]) == (x, y) {
            return None;
        }
        self.x[i] = x;
        self.y[i] = y;
        let old = self.key(i);
        let new = block(x.into(), y.into());
        if old == new {
            return None;
        }
        let slot = self.buckets.slot[i] as usize;
        let tag = self.buckets.tag[slot];
        self.buckets.remove(old, i);
        self.buckets.insert(new, i);
        self.buckets.link_tag(new, slot, tag);
        self.keys[i] = new as u16;
        Some((old, new))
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
        let k = block(x.into(), y.into());
        self.keys[i] = k as u16;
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
    pub(crate) def_slots: [u16; 320],
    // Only the fixed danger layer consumes this journal. It spans skipped
    // prebuilds and is acknowledged after a complete publication.
    pub(crate) fixed_dirty: core::cell::Cell<[u64; 5]>,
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
        def_slots: [0; 320],
        fixed_dirty: core::cell::Cell::new([0; 5]),
        grid: [[0; 3]; CELLS],
        contributors: [0; CELLS],
        weighted: [0; 320],
        grid_set: [0; 25],
    };
    pub fn begin(&mut self) {
        self.seat = 0;
    }

    pub fn finish(&mut self) {
        debug_assert_eq!(self.en.ranked, self.en.len);
        debug_assert_eq!(self.bld.ranked, self.bld.len);
        let (threats, air) = self.en.counts(self.en.len);
        self.en.threats = threats;
        self.air_n = air as usize;
        (self.bld.threats, self.defs) = self.bld.counts(self.bld.len);
    }

    fn contribute(&mut self, k: usize) {
        self.contributors[k] += 1;
        self.grid_set[k / 64] |= 1 << (k % 64);
    }

    fn withdraw(&mut self, k: usize) {
        self.contributors[k] -= 1;
        if self.contributors[k] == 0 {
            self.grid_set[k / 64] &= !(1 << (k % 64));
        }
    }

    pub fn remove_unit(&mut self, i: usize) {
        self.en.ranked = self.en.ranked.min(self.en.len);
        let k = self.en.key(i);
        self.en.buckets.remove(k, i);
        if self.en.flags[i] & ARMED != 0 {
            self.grid[k][0] -= self.en.value[i];
            self.grid[k][2] -= self.en.value[i] * i64::from(self.en.speed[i].max(1));
            self.withdraw(k);
        }
    }

    fn note_fixed(&mut self, i: usize) {
        if self.bld.flags[i] & (DEFENSE | 1) == DEFENSE | 1 {
            let slot = self.bld.buckets.slot[i] as usize;
            self.fixed_dirty.get_mut()[slot / 64] |= 1 << (slot % 64);
        }
    }

    pub(crate) fn fixed_site(&self, slot: usize) -> Option<(i64, i64, i64, i64)> {
        let i = self.bld.buckets.source[slot] as usize;
        if i >= self.bld.len || self.bld.buckets.slot[i] as usize != slot || self.def_rank[i] == 0 {
            return None;
        }
        Some((
            self.bld.x[i].into(),
            self.bld.y[i].into(),
            i64::from(self.bld.reach6[i]) + 1,
            self.bld.value[i],
        ))
    }

    pub fn remove_building(&mut self, i: usize) {
        self.note_fixed(i);
        self.bld.ranked = self.bld.ranked.min(self.bld.len);
        let k = self.bld.key(i);
        self.bld.buckets.remove(k, i);
        if self.bld.flags[i] & DEFENSE != 0 {
            self.grid[k][1] -= self.weighted[i];
            self.withdraw(k);
        }
    }

    // Insertions must fill the open row before yielding to the scheduler.
    pub fn shift_unit(&mut self, i: usize, insert: bool) {
        if !insert {
            self.remove_unit(i);
        }
        self.en.shift(i, insert);
    }

    pub fn shift_building(&mut self, i: usize, insert: bool) {
        if !insert {
            self.remove_building(i);
        }
        let (from, to) = if insert { (i, i + 1) } else { (i + 1, i) };
        self.weighted.copy_within(from..self.bld.len, to);
        self.def_nofire.copy_within(from..self.bld.len, to);
        self.bld.shift(i, insert);
    }

    pub fn move_unit(&mut self, i: usize, x: u16, y: u16) {
        if let Some((old, new)) = self.en.relocate(i, x, y) {
            if self.en.flags[i] & ARMED != 0 {
                let value = self.en.value[i];
                let speed = value * i64::from(self.en.speed[i].max(1));
                self.withdraw(old);
                self.contribute(new);
                self.grid[old][0] -= value;
                self.grid[old][2] -= speed;
                self.grid[new][0] += value;
                self.grid[new][2] += speed;
            }
        }
        if i >= self.en.ranked {
            self.rank_unit(i);
        }
    }

    pub fn move_building(&mut self, i: usize, x: u16, y: u16) {
        if (self.bld.x[i], self.bld.y[i]) != (x, y) {
            self.note_fixed(i);
        }
        if let Some((old, new)) = self.bld.relocate(i, x, y) {
            if self.bld.flags[i] & DEFENSE != 0 {
                self.withdraw(old);
                self.contribute(new);
                self.grid[old][1] -= self.weighted[i];
                self.grid[new][1] += self.weighted[i];
            }
        }
        if i >= self.bld.ranked {
            self.rank_building(i);
        }
    }

    fn rank_unit(&mut self, i: usize) {
        self.en.buckets.source[self.en.buckets.slot[i] as usize] = i as u16;
        let (mut threats, mut air) = self.en.counts(i);
        let flags = self.en.flags[i];
        self.en.threat_rank[i] = if flags & (ARMED | 1) == ARMED | 1 {
            threats += 1;
            threats
        } else {
            0
        };
        if flags & AIR != 0 {
            self.air_idx[air as usize] = i as u16;
            air += 1;
        }
        self.en.prefix[i] = (threats, air);
        self.en.ranked = i + 1;
    }

    fn rank_building(&mut self, i: usize) {
        self.bld.buckets.source[self.bld.buckets.slot[i] as usize] = i as u16;
        let (mut threats, mut defs) = self.bld.counts(i);
        let flags = self.bld.flags[i];
        self.bld.threat_rank[i] = if flags & DEFENSE != 0 {
            threats += 1;
            threats
        } else {
            0
        };
        self.def_rank[i] = if flags & (DEFENSE | 1) == DEFENSE | 1 {
            self.def_slots[defs as usize] = self.bld.buckets.slot[i];
            defs += 1;
            defs
        } else {
            0
        };
        self.bld.prefix[i] = (threats, defs);
        self.bld.ranked = i + 1;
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
        let changed = (self.en.flags[i] ^ flags) & (ARMED | 1 | AIR) != 0;
        let k = self.en.record(i, x, y, flags, value, range10, speed);
        if changed || i >= self.en.ranked {
            self.rank_unit(i);
        }
        if flags & ARMED != 0 {
            self.contribute(k);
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
        let changed = (self.bld.flags[i] ^ flags) & (DEFENSE | 1) != 0;
        let k = self.bld.record(i, x, y, flags, raw, range10, 0);
        if changed || i >= self.bld.ranked {
            self.rank_building(i);
        }
        if defense {
            self.note_fixed(i);
            self.contribute(k);
            self.weighted[i] = raw * weight / 100;
            self.grid[k][1] += self.weighted[i];
        }
    }
    // None selects ground danger, which excludes aircraft and ignores fire.
    pub fn values(&self, x: i64, y: i64, r: i64, weight: Option<i64>) -> (i64, i64) {
        let mut units = 0;
        let mut defs = 0;
        let candidates = self.en.buckets.near(x, y, r);
        if weight == Some(0) {
            // Deployment checks include aircraft and ignore every building.
            // Consume each source word locally for repeated dense queries.
            let r2 = r * r;
            for (word, mut bits) in candidates.words.into_iter().enumerate() {
                while bits != 0 {
                    let i = word * 64 + bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    if self.en.flags[i] & ARMED != 0 && self.en.d2(i, x, y) <= r2 {
                        units += self.en.value[i];
                    }
                }
            }
            return (units, 0);
        }
        for i in candidates {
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
    b.finish();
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
            if i < b.en.len && b.en.flags[i] == f {
                b.move_unit(i, x as u16, y as u16);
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
        b.finish();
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

#[test]
fn building_events_match_rebuild() {
    let mut b = Buf::EMPTY;
    let mut reference = Reference::<320>::EMPTY;
    let mut keys = [0; 320];
    for (frame, n) in [320, 320, 320, 240, 0, 65].into_iter().enumerate() {
        b.begin();
        reference.clear();
        while b.bld.len > n {
            b.bld.len -= 1;
            b.remove_building(b.bld.len);
        }
        let mut expected = [[0i64; 3]; CELLS];
        let mut occupied = [0u64; 25];
        let (mut threats, mut defs) = (0, 0);
        for i in 0..n {
            let x = (i * 11 + frame * 7) % 340;
            let y = (i * 9) % 320;
            let k = block(x as i64, y as i64);
            keys[i] = k;
            reference.count(k);
            let captured = frame >= 2 && i % 7 == 0;
            let flags = if captured || i % 3 == 0 {
                DEFENSE | 1
            } else if i % 3 == 1 {
                DEFENSE
            } else {
                0
            };
            let fire = if captured { 137 } else { 100 };
            let cost = i as i64 * 31;
            let base = cost * 73 / 100;
            let raw = base * fire / 100;
            if i >= b.bld.len {
                b.building(i, x as u16, y as u16, flags, cost, 73, fire, 51, 155);
            } else if frame == 2 && captured {
                b.remove_building(i);
                b.building(i, x as u16, y as u16, flags, cost, 73, fire, 51, 155);
            } else {
                b.move_building(i, x as u16, y as u16);
            }
            if flags & DEFENSE != 0 {
                occupied[k / 64] |= 1 << (k % 64);
                expected[k][1] += raw * 155 / 100;
                threats += 1;
            }
            defs += u16::from(flags & 1 != 0);
            assert_eq!(b.bld.value[i], raw, "owner fire at {i}");
            assert_eq!(b.def_nofire[i], base);
            assert_eq!(
                b.bld.threat_rank[i],
                if flags & DEFENSE != 0 { threats } else { 0 }
            );
            assert_eq!(b.def_rank[i], if flags & 1 != 0 { defs } else { 0 });
            assert_eq!(b.bld.d2(i, x as i64, y as i64), 0);
        }
        b.finish();
        assert_eq!((b.bld.threats, b.defs), (threats, defs));
        assert_eq!(b.grid, expected);
        assert_eq!(b.grid_set, occupied);
        reference.prefix(0, CELLS);
        for i in (0..n).rev() {
            reference.scatter(keys[i], i);
        }
        for k in 0..CELLS {
            let (x, y) = ((k % SIDE * 8) as i64, (k / SIDE * 8) as i64);
            assert!(b.bld.buckets.near(x, y, 0).eq(reference.near(x, y, 0)));
        }
    }
}

#[test]
fn source_splices_keep_surviving_nodes_and_order() {
    let mut b = Buf::EMPTY;
    let mut ids: Vec<usize> = (0..320).collect();
    let add = |b: &mut Buf, i: usize, id: usize| {
        let (x, y) = ((id % 300) as u16, (id % 23) as u16);
        let air = if id % 2 == 0 { AIR } else { 0 };
        b.unit(i, x, y, ARMED | 1 | air, id as i64, 17, 3);
        b.building(i, x, y, DEFENSE | 1, id as i64, 100, 100, 27, 150);
    };
    for (i, &id) in ids.iter().enumerate() {
        add(&mut b, i, id);
    }
    b.finish();
    for (step, at) in [0, 150, 30, 0, 318, 1].into_iter().enumerate() {
        b.begin();
        let insert = step % 2 == 1;
        b.shift_unit(at, insert);
        b.shift_building(at, insert);
        if insert {
            ids.insert(at, 400 + step);
            add(&mut b, at, ids[at]);
        } else {
            ids.remove(at);
        }
        // Preempt after a partial suffix, then restart from the first row.
        for i in at..(at + 3).min(ids.len()) {
            b.move_unit(i, b.en.x[i], b.en.y[i]);
            b.move_building(i, b.bld.x[i], b.bld.y[i]);
        }
        b.begin();
        let mut expected = [[0i64; 3]; CELLS];
        for (i, &id) in ids.iter().enumerate() {
            let (x, y) = ((id % 300) as u16, (id % 23) as u16);
            b.move_unit(i, x, y);
            b.move_building(i, x, y);
            if id < 320 {
                assert_eq!(b.en.buckets.slot[i] as usize, id);
                assert_eq!(b.bld.buckets.slot[i] as usize, id);
            }
            assert_eq!(b.en.value[i], id as i64);
            assert_eq!(b.def_nofire[i], id as i64);
            assert_eq!(b.def_rank[i] as usize, i + 1);
            let v = &mut expected[block(x.into(), y.into())];
            v[0] += id as i64;
            v[1] += id as i64 * 150 / 100;
            v[2] += id as i64 * 3;
        }
        b.finish();
        assert_eq!(b.grid, expected);
        assert!(
            b.air_idx[..b.air_n]
                .iter()
                .map(|&i| i as usize)
                .eq((0..ids.len()).filter(|&i| ids[i] % 2 == 0))
        );
        for k in 0..CELLS {
            let (x, y) = ((k % SIDE * 8) as i64, (k / SIDE * 8) as i64);
            let expected = (0..ids.len()).filter(|&i| b.en.key(i) == k);
            assert!(b.en.buckets.near(x, y, 0).eq(expected.clone()));
            assert!(b.bld.buckets.near(x, y, 0).eq(expected));
        }
    }
}

#[test]
fn capped_dense_rotation_and_tag_successors() {
    let mut b = Buf::EMPTY;
    for i in 0..480 {
        b.unit(i, if i < 470 { 7 } else { 12 }, 4, ARMED, 1, 2, 3);
        b.en.classify(i, 1 << (i % 10));
    }
    b.finish();
    let mut cursor = NearCursor::default();
    let mut seen = [false; 480];
    assert_eq!(b.en.near_capped(8, 4, 8, 0, &mut cursor).count(), 0);
    for page in 0..37 {
        let mut n = 0;
        for i in b.en.near_capped(8, 4, 8, 13, &mut cursor) {
            assert!(!seen[i]);
            seen[i] = true;
            n += 1;
        }
        assert_eq!(n, if page == 36 { 12 } else { 13 });
    }
    assert!(seen.into_iter().all(|v| v));
    assert_eq!(b.en.near_capped(8, 4, 8, 1, &mut cursor).next(), Some(469));
    for tag in 0..10 {
        assert_eq!(b.en.buckets.representative(0, 1 << tag), Some(460 + tag));
    }
    b.move_unit(469, 12, 4);
    assert_eq!(b.en.buckets.representative(0, 512), Some(459));
    assert_eq!(b.en.buckets.representative(1, 512), Some(469));
    b.shift_unit(468, false);
    for i in 468..b.en.len {
        b.move_unit(i, 12, 4);
    }
    b.finish();
    assert_eq!(b.en.buckets.representative(0, 256), Some(458));
    assert_eq!(b.en.buckets.representative(1, 512), Some(468));
    assert_eq!(b.en.near_capped(0, 0, 0, 1, &mut cursor).next(), Some(467));
    assert_eq!(b.en.buckets.representative(0, 3), None);
}

// Own positions can be refreshed after the enemy grid is published.
// A dirty suffix also covers rows appended or retired since consumption.
#[derive(Clone, Copy, Default)]
pub(crate) struct Changes(pub [u64; 8]);

impl Changes {
    pub fn mark(&mut self, i: usize) {
        self.0[i / 64] |= 1 << (i % 64);
    }

    pub fn merge(&mut self, other: Self) {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            *a |= b;
        }
    }

    pub fn next(&self, mut i: usize, limit: usize) -> usize {
        if i >= limit {
            return i;
        }
        while i < limit {
            let bits = self.0[i / 64] >> (i % 64);
            if bits != 0 {
                return limit.min(i + bits.trailing_zeros() as usize);
            }
            i = (i / 64 + 1) * 64;
        }
        limit
    }
}

pub(crate) struct OwnGroups<const N: usize> {
    ships: [u64; 5],
}

impl<const N: usize> OwnGroups<N> {
    pub const EMPTY: Self = Self { ships: [0; 5] };

    // Return deltas for mobile fire, ship fire and disabled weapons.
    pub fn replace(
        &mut self,
        i: usize,
        old: (bool, i64, i64),
        new: (bool, i64, i64),
    ) -> (i64, i64, i64) {
        let ship = new.0;
        const { assert!(N <= 320) };
        let word = &mut self.ships[i / 64];
        let bit = 1u64 << (i % 64);
        if ship {
            *word |= bit;
        } else {
            *word &= !bit;
        }
        let naval = if ship { new.1 } else { 0 } - if old.0 { old.1 } else { 0 };
        (new.1 - old.1 - naval, naval, new.2 - old.2)
    }

    pub fn ships(&self) -> Candidates {
        let mut words = [0; 8];
        words[..5].copy_from_slice(&self.ships);
        Candidates { words, word: 0 }
    }
}

// A bridge repair need not generate an event. Validate each queried
// block once per frame and zone. Keep the successful sample across frames
// only as a hint. A miss must still try every remaining sample.
pub(crate) struct Passage<const N: usize> {
    witness: [u8; N],
    // Bit 2 means sampled and bit 3 means passable. Separate from the
    // search frontier so a new frame can invalidate all reads at once.
    status: [u8; N],
    epoch: (i32, i32),
}

impl<const N: usize> Passage<N> {
    pub const EMPTY: Self = Self {
        witness: [0; N],
        status: [0; N],
        epoch: (0, 0),
    };

    pub fn begin(&mut self, frame: i32, zone: i32) {
        if self.epoch != (frame, zone) {
            self.status.fill(0);
            self.epoch = (frame, zone);
        }
    }

    #[inline(always)]
    pub fn check(&mut self, b: usize, mut matches: impl FnMut(i64, i64) -> bool) -> bool {
        if self.status[b] == 0 {
            let mut pass = self.epoch.1 < 0;
            if !pass {
                let first = self.witness[b];
                if first != 0 {
                    pass = matches(i64::from(first & 1) * 3, i64::from((first >> 1) & 1) * 3);
                }
                if !pass {
                    pass = matches(2, 2);
                    self.witness[b] = 0;
                    if !pass {
                        for k in 4u8..8 {
                            if k != first
                                && matches(i64::from(k & 1) * 3, i64::from((k >> 1) & 1) * 3)
                            {
                                self.witness[b] = k;
                                pass = true;
                                break;
                            }
                        }
                    }
                }
            }
            self.status[b] = if pass { 12 } else { 4 };
        }
        self.status[b] & 8 != 0
    }
}

#[test]
fn own_groups_match_full_scan() {
    let mut groups = OwnGroups::<320>::EMPTY;
    let mut old = [(false, 0, 0); 320];
    let mut total = (0, 0, 0);
    for (frame, n) in [320, 320, 320, 64, 0, 200].into_iter().enumerate() {
        let mut full = (0, 0, 0);
        let mut ships = Vec::new();
        let mut events = 0;
        let mut dirty = Changes::default();
        if frame != 1 {
            for i in 0..320 {
                dirty.mark(i);
            }
        }
        let mut next = dirty.next(0, 320);
        for i in 0..320 {
            let ship = (i + usize::from(frame >= 2)) % 7 == 0;
            let on = i % 3 != 0 || frame == 2;
            let rate = if i < n && on { i as i64 + 1 } else { 0 };
            let off = i64::from(i < n && !ship && !on);
            if ship && i < n {
                ships.push(i);
                full.1 += rate;
            } else {
                full.0 += rate;
            }
            full.2 += off;
            if i == next {
                next = dirty.next(i + 1, 320);
                events += 1;
                let new = (ship && i < n, rate, off);
                let delta = groups.replace(i, old[i], new);
                total.0 += delta.0;
                total.1 += delta.1;
                total.2 += delta.2;
                old[i] = new;
            }
        }
        if frame == 1 {
            assert_eq!(events, 0);
        }
        assert_eq!(total, full);
        assert!(groups.ships().eq(ships));
    }
}

#[test]
fn passage_matches_live_samples() {
    let mut cache = Passage::<6400>::EMPTY;
    for (frame, zone, open) in [(1, 2, 0), (2, 2, 16), (3, 2, 0), (3, 3, 2), (4, 3, 1)] {
        for b in [0, 1, 63, 64, 6399] {
            let points = [(2, 2), (0, 0), (3, 0), (0, 3), (3, 3)];
            let mask = if b == 1 { 0 } else { open };
            let expected = (0..5).any(|i| mask & (1 << i) != 0);
            cache.begin(frame, zone);
            let actual = cache.check(b, |x, y| {
                let i = points.iter().position(|&p| p == (x, y)).unwrap();
                mask & (1 << i) != 0
            });
            assert_eq!(actual, expected, "passage frame {frame} zone {zone}");
            assert_eq!(cache.check(b, |_, _| panic!("duplicate sample")), expected);
        }
    }
    cache.begin(5, -1);
    assert!(cache.check(0, |_, _| panic!("unknown zone")));
}

#[test]
fn changes_skip_clean_runs_and_resume_at_unranked_suffix() {
    let mut changes = Changes::default();
    let mut later = Changes::default();
    for i in [0, 63, 64, 319, 479] {
        changes.mark(i);
    }
    later.mark(256);
    changes.merge(later);
    for start in 0..=480 {
        for limit in [0, 1, 63, 64, 255, 320, 480] {
            let expected = (start..limit)
                .find(|i| [0, 63, 64, 256, 319, 479].contains(i))
                .unwrap_or(start.max(limit));
            assert_eq!(changes.next(start, limit), expected);
        }
    }
}

#[test]
fn zero_weight_matches_armed_scan_across_source_words() {
    let mut g = Buf::EMPTY;
    g.building(0, 8, 8, DEFENSE | 1, 500, 100, 120, 80, 150);
    for i in 0..480 {
        let flags = [ARMED, AIR | ARMED, AIR, 0][i % 4];
        g.unit(i, (i % 20) as u16, (i / 20) as u16, flags, i as i64, 50, 4);
    }
    g.finish();
    for (x, y, r) in [(8, 8, 0), (1, 0, 6), (17, 19, 10), (8, 8, 40)] {
        let sum = (0..480)
            .filter(|&i| i % 4 < 2 && g.en.d2(i, x, y) <= r * r)
            .map(|i| i as i64)
            .sum();
        assert_eq!(g.values(x, y, r, Some(0)), (sum, 0));
    }
}
