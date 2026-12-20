//! SDK-free rules of the air-strike lane (FASTTRACK T1, host-tested in
//! `tests/host`): the anti-air fire grid, the tree of cheapest ways from
//! the airfield through that fire (a Dijkstra search paced over several
//! passes), the turns of a way, the gain and loss of a strike, and which
//! mobile anti-air stands alone.
//!
//! The idea follows VERA AI's `AirRoutes=` (vera20k
//! `vera_commander/army/sorties.rs`, `route.rs`): a way weighs the share
//! of a jet's health the fire on each tile takes against the distance, a
//! strike its gain (what it breaks) against its loss (what the fire on the
//! way out, over the target and home takes). vera20k is GPL-3: nothing is
//! copied from it; this is a separate, smaller implementation (one tree
//! from the airfield serves every target and every way home).
//!
//! Positions are cell coordinates `(x, y)`; fire is damage per 1000
//! frames; losses are per mille of a jet's health.

/// Cells per tile side, tiles per map side (320 cells).
pub const TILE: i64 = 8;
pub const TW: usize = 40;
pub const NT: usize = TW * TW;
/// A step's cost in tenths of a tile (straight, diagonal), and what a
/// jet's whole health lost on the way costs on top (a way up to
/// `DEATH / STRAIGHT` tiles longer is worth taking to keep it alive).
pub const STRAIGHT: i64 = 10;
pub const DIAGONAL: i64 = 14;
pub const DEATH: i64 = 400;
/// The frames a jet takes to cross a tile (cruising Harriers and Black
/// Eagles fly about 7.5 frames a cell, ft T1 smoke), and the health the
/// tree's losses are counted against (a Harrier's).
pub const TILE_FRAMES: i64 = 60;
pub const HP_REF: i64 = 150;
pub const MAX_THREATS: usize = 160;
pub const HEAP: usize = 8192;
pub const UNSEEN: i32 = i32::MAX;
pub const NO_TILE: u16 = u16::MAX;

/// An enemy that can fire at aircraft.
#[derive(Clone, Copy)]
pub struct Threat {
    pub x: i32,
    pub y: i32,
    /// Reach in cells (anti-air weapon range plus margin).
    pub reach: i32,
    /// Fire, per 1000 frames.
    pub rate: i32,
    pub handle: i64,
    /// A unit (moves), not a building.
    pub unit: bool,
}

const THREAT_EMPTY: Threat = Threat { x: 0, y: 0, reach: 0, rate: 0, handle: 0, unit: false };

/// The part of the map aircraft may fly over: the box of everything
/// known, in x, y and the two diagonals (maps are diamonds in cells).
#[derive(Clone, Copy)]
pub struct Bounds {
    pub lo: [i64; 4],
    pub hi: [i64; 4],
}

impl Bounds {
    pub const NONE: Self = Self { lo: [i64::MAX; 4], hi: [i64::MIN; 4] };

    fn keys(x: i64, y: i64) -> [i64; 4] {
        [x, y, x + y, x - y]
    }

    pub fn add(&mut self, x: i64, y: i64) {
        for (k, v) in Self::keys(x, y).into_iter().enumerate() {
            self.lo[k] = self.lo[k].min(v);
            self.hi[k] = self.hi[k].max(v);
        }
    }

    pub fn grow(&mut self, by: i64) {
        for k in 0..4 {
            if self.lo[k] <= self.hi[k] {
                self.lo[k] -= by;
                self.hi[k] += by;
            }
        }
    }

    #[cfg(test)]
    pub fn contains(&self, x: i64, y: i64) -> bool {
        Self::keys(x, y).into_iter().enumerate().all(|(k, v)| v >= self.lo[k] && v <= self.hi[k])
    }
}

pub fn tile_of(x: i64, y: i64) -> Option<usize> {
    if x < 0 || y < 0 {
        return None;
    }
    let (tx, ty) = (x / TILE, y / TILE);
    (tx < TW as i64 && ty < TW as i64).then(|| (ty * TW as i64 + tx) as usize)
}

pub fn txy(t: usize) -> (i64, i64) {
    ((t % TW) as i64, (t / TW) as i64)
}

/// The middle cell of tile `t`.
pub fn centre(t: usize) -> (i64, i64) {
    let (tx, ty) = txy(t);
    (tx * TILE + TILE / 2, ty * TILE + TILE / 2)
}

pub fn d2(a: (i64, i64), b: (i64, i64)) -> i64 {
    let (dx, dy) = (a.0 - b.0, a.1 - b.1);
    dx * dx + dy * dy
}

/// Per mille of `HP_REF` health a jet loses crossing a tile under `fire`.
pub fn lost_on(fire: i32) -> i64 {
    i64::from(fire) * TILE_FRAMES / HP_REF
}

/// The anti-air fire that reaches each tile, and the threats themselves.
#[derive(Clone, Copy)]
pub struct AirMap {
    handles: [u8; 256],
    pub fire: [i32; NT],
    pub open: [bool; NT],
    pub threats: [Threat; MAX_THREATS],
    pub(super) index: crate::shared_grid::MapIndex,
    pub n: usize,
}

impl AirMap {
    pub const EMPTY: Self = Self { handles: [0; 256], fire: [0; NT], open: [false; NT], threats: [THREAT_EMPTY; MAX_THREATS], index: crate::shared_grid::MapIndex::EMPTY, n: 0 };

    pub fn clear_fire(&mut self) {
        self.fire.fill(0);
        self.clear_threats();
    }

    /// The receiver owns its open tiles and its publication time.
    pub fn copy_fire(&mut self, source: &Self) {
        self.fire = source.fire;
        self.n = source.n;
        self.threats[..self.n].copy_from_slice(&source.threats[..self.n]);
        self.index = source.index;
        self.handles = source.handles;
    }

    /// Clears the map and opens the tiles whose middle `bounds` holds.
    pub fn reset(&mut self, bounds: &Bounds) {
        self.clear_fire();
        // Intersect x, x+y and x-y intervals once per row.
        self.open.fill(false);
        for row in 0..TW {
            let y = centre(row * TW).1;
            if y < bounds.lo[1] || y > bounds.hi[1] { continue; }
            let lo = bounds.lo[0].max(bounds.lo[2] - y).max(bounds.lo[3] + y);
            let hi = bounds.hi[0].min(bounds.hi[2] - y).min(bounds.hi[3] + y);
            let a = ((lo + TILE - 1 - TILE / 2).max(0) / TILE).min(TW as i64) as usize;
            let b = ((hi + TILE - TILE / 2).max(0) / TILE).min(TW as i64) as usize;
            if a < b { self.open[row * TW + a..row * TW + b].fill(true); }
        }
    }

    pub fn clear_threats(&mut self) {
        self.n = 0;
        self.handles.fill(0);
        self.index = crate::shared_grid::MapIndex::EMPTY;
    }

    pub fn threat_index(&self, handle: i64) -> Option<usize> {
        let mut slot = handle as usize & 255;
        while self.handles[slot] != 0 {
            let i = usize::from(self.handles[slot] - 1);
            if self.threats[i].handle == handle {
                return Some(i);
            }
            slot = (slot + 1) & 255;
        }
        None
    }

    /// Adds a threat; returns the tiles it covers.
    pub fn add(&mut self, t: Threat) -> i64 {
        if self.n < MAX_THREATS {
            const { assert!(MAX_THREATS < 256) };
            let mut slot = t.handle as usize & 255;
            while self.handles[slot] != 0 {
                slot = (slot + 1) & 255;
            }
            self.handles[slot] = (self.n + 1) as u8;
            self.index.add(self.n, t.x.into(), t.y.into(), t.reach.into());
            self.threats[self.n] = t;
            self.n += 1;
        }
        Self::paint_fire(&mut self.fire, &t, 1)
    }

    fn paint_fire(fire: &mut [i32; NT], t: &Threat, sign: i32) -> i64 {
        // A tile counts when its middle lies within reach (a jet crossing
        // a tile is in reach over about that share of it).
        let r = i64::from(t.reach);
        let (x, y) = (i64::from(t.x), i64::from(t.y));
        let (x0, x1) = ((x - r).max(0) / TILE, ((x + r).max(0) / TILE).min(TW as i64 - 1));
        let (y0, y1) = ((y - r).max(0) / TILE, ((y + r).max(0) / TILE).min(TW as i64 - 1));
        let mut touched = 0;
        for ty in y0..=y1 {
            for tx in x0..=x1 {
                let k = (ty * TW as i64 + tx) as usize;
                if d2(centre(k), (x, y)) <= r * r {
                    fire[k] = fire[k].saturating_add(t.rate.saturating_mul(sign));
                    touched += 1;
                }
            }
        }
        touched
    }

    /// The fire of the threats whose reach plus `margin` cells covers
    /// `(x, y)` (exact distances), leaving out threat `skip`
    /// (`usize::MAX`: none).
    pub fn cover(&self, x: i64, y: i64, skip: usize, margin: i32) -> i64 {
        let mut sum = 0;
        for i in self.index.near(x, y, self.index.reach + i64::from(margin).abs()) {
            let t = &self.threats[i];
            let r = i64::from(t.reach + margin);
            if i != skip && d2((i64::from(t.x), i64::from(t.y)), (x, y)) <= r * r {
                sum += i64::from(t.rate);
            }
        }
        sum
    }

    /// Per mille lost on the straight line from `a` to `b` (tile by tile,
    /// the first left out).
    pub fn lost_straight(&self, a: (i64, i64), b: (i64, i64)) -> i64 {
        let (Some(ta), Some(tb)) = (tile_of(a.0, a.1), tile_of(b.0, b.1)) else { return 0 };
        let ((ax, ay), (bx, by)) = (txy(ta), txy(tb));
        let steps = (bx - ax).abs().max((by - ay).abs());
        let mut lost = 0;
        for s in 1..=steps {
            let (x, y) = (ax + (bx - ax) * s / steps, ay + (by - ay) * s / steps);
            lost += lost_on(self.fire[(y * TW as i64 + x) as usize]);
        }
        lost
    }
}

/// Whether mobile anti-air threat `me` stands alone: no other threat's
/// reach covers it, and at most `most` other mobile ones within `cells`.
pub fn isolated(map: &AirMap, me: usize, cells: i64, most: i32) -> bool {
    let t = map.threats[me];
    let at = (i64::from(t.x), i64::from(t.y));
    let mut near = 0;
    for i in map.index.near(at.0, at.1, map.index.reach.max(cells.abs())) {
        let o = &map.threats[i];
        if i == me {
            continue;
        }
        let d = d2(at, (i64::from(o.x), i64::from(o.y)));
        let r = i64::from(o.reach);
        if d <= r * r {
            return false;
        }
        if o.unit && d <= cells * cells {
            near += 1;
        }
    }
    near <= most
}

/// What a strike that deals `sortie` breaks of a target worth `worth`
/// with `hp` health: its share of the health; half again when it kills.
pub fn broken(worth: i64, sortie: i64, hp: i64) -> i64 {
    let taken = worth * (sortie * 100 / hp.max(1)).min(100) / 100;
    if sortie >= hp { taken * 3 / 2 } else { taken }
}


/// cap3 item 4 (T1's known issue: the target's owner repairs what a
/// strike does not break): a building's repair, as the owner pays it.
/// `rate_k`: health per 1000 frames; `frames`: until the next sortie
/// (there and back, rearm); `money`: the owner's; `cost_k`: credits per
/// 1000 health. Zero for units (they are not repaired in place).
#[derive(Clone, Copy, Default)]
pub struct Mend {
    pub rate_k: i64,
    pub frames: i64,
    pub money: i64,
    pub cost_k: i64,
}

/// No repair (units; empty candidates).
pub const MEND_NONE: Mend = Mend { rate_k: 0, frames: 0, money: 0, cost_k: 0 };

/// Health per 1000 frames from the rules' `RepairStep=` (health per tick)
/// and `RepairRate=` (minutes per tick, in thousandths; 900 frames a
/// minute).
pub fn mend_rate_k(step: i64, rate_milli_min: i64) -> i64 {
    if rate_milli_min <= 0 {
        return 0;
    }
    step.max(0) * 1_000_000 / (rate_milli_min * 900)
}

/// What the owner repairs back of `dealt` (of `hp`) before the next
/// sortie: its repair rate over `m.frames`, as far as its money pays, at
/// most what was dealt; nothing when the strike breaks it.
pub fn mended(dealt: i64, hp: i64, m: Mend) -> i64 {
    if dealt <= 0 || dealt >= hp {
        return 0;
    }
    let can = m.rate_k * m.frames.max(0) / 1000;
    let pays = if m.cost_k > 0 { m.money.max(0) * 1000 / m.cost_k } else { i64::MAX };
    can.min(pays).min(dealt).max(0)
}

/// A strike's (gain, loss): `out` and `back` per mille lost on the way
/// out and home, `over` over the target; only the share that gets there
/// deals its `sortie`; `value` is what the jets are worth. cap3 item 4
/// (was `weigh`): the gain counts what the sortie deals less what the
/// owner mends before the next one (`m`; `MEND_NONE` for units).
#[allow(clippy::too_many_arguments)]
pub fn weigh_mend(worth: i64, sortie: i64, hp: i64, value: i64, out: i64, back: i64, over: i64, m: Mend) -> (i64, i64) {
    let lost = (out + back + over).clamp(0, 1000);
    let arrive = 1000 - out.clamp(0, 1000);
    let dealt = sortie * arrive / 1000;
    let kept = dealt - mended(dealt, hp, m);
    (broken(worth, kept, hp), value * lost / 1000)
}

/// A rules number in thousandths (`.016` -> 16, `15%` -> 150, `8` ->
/// 8000); `None` when it is not one.
pub fn milli(text: &str) -> Option<i64> {
    let text = text.split(';').next().unwrap_or("").trim();
    let (mut whole, mut frac, mut digits, mut dot, mut any) = (0i64, 0i64, 0, false, false);
    for b in text.bytes() {
        match b {
            b'0'..=b'9' if !dot => {
                whole = whole.saturating_mul(10).saturating_add(i64::from(b - b'0'));
                any = true;
            }
            b'0'..=b'9' => {
                if digits < 3 {
                    frac = frac * 10 + i64::from(b - b'0');
                    digits += 1;
                }
                any = true;
            }
            b'.' if !dot => dot = true,
            b'%' => {
                while digits < 3 {
                    frac *= 10;
                    digits += 1;
                }
                return any.then_some((whole * 1000 + frac) / 100);
            }
            _ => break,
        }
    }
    while digits < 3 {
        frac *= 10;
        digits += 1;
    }
    any.then_some(whole.saturating_mul(1000) + frac)
}

/// A binary min-heap of (cost, tile).
pub struct Heap {
    pub items: [(i32, u16); HEAP],
    pub n: usize,
}

impl Heap {
    pub const EMPTY: Self = Self { items: [(0, 0); HEAP], n: 0 };

    pub fn push(&mut self, cost: i32, t: u16) -> bool {
        if self.n == HEAP {
            return false;
        }
        let mut i = self.n;
        self.n += 1;
        while i > 0 {
            let up = (i - 1) / 2;
            if self.items[up].0 <= cost {
                break;
            }
            self.items[i] = self.items[up];
            i = up;
        }
        self.items[i] = (cost, t);
        true
    }

    pub fn pop(&mut self) -> Option<(i32, u16)> {
        if self.n == 0 {
            return None;
        }
        let top = self.items[0];
        self.n -= 1;
        let last = self.items[self.n];
        let mut i = 0;
        loop {
            let mut c = 2 * i + 1;
            if c >= self.n {
                break;
            }
            if c + 1 < self.n && self.items[c + 1].0 < self.items[c].0 {
                c += 1;
            }
            if self.items[c].0 >= last.0 {
                break;
            }
            self.items[i] = self.items[c];
            i = c;
        }
        if self.n > 0 {
            self.items[i] = last;
        }
        Some(top)
    }
}

const STEPS: [(i64, i64); 8] = [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)];

/// The cheapest ways from the root tile (the airfield) to every tile:
/// cost so far, the tile it came from, and the per mille lost on the way.
/// The way from a tile home is its `came` chain; the way out to it, that
/// chain backwards (costs are the same both ways).
pub struct Field {
    pub dist: [i32; NT],
    pub came: [u16; NT],
    pub lost: [i32; NT],
    pub root: usize,
    pub done: bool,
    /// Tiles taken off the heap so far.
    pub pops: i32,
}

impl Field {
    /// All zero, so the statics that hold it stay out of the module's data
    /// (`start` sets every tile before a search; nothing reads a field
    /// that never finished one).
    pub const EMPTY: Self = Self { dist: [0; NT], came: [0; NT], lost: [0; NT], root: 0, done: false, pops: 0 };

    /// Starts a search from `root`.
    pub fn start(&mut self, heap: &mut Heap, root: usize) {
        self.dist.fill(UNSEEN);
        self.came.fill(NO_TILE);
        self.lost.fill(0);
        self.root = root;
        self.done = false;
        self.pops = 0;
        heap.n = 0;
        self.dist[root] = 0;
        heap.push(0, root as u16);
    }

    /// Up to `budget` tiles of the search; returns the tiles taken.
    pub fn step(&mut self, map: &AirMap, heap: &mut Heap, budget: usize) -> usize {
        let mut n = 0;
        while n < budget {
            let Some((cost, t)) = heap.pop() else {
                self.done = true;
                break;
            };
            let t = usize::from(t);
            if cost > self.dist[t] {
                continue;
            }
            n += 1;
            self.pops += 1;
            let (x, y) = txy(t);
            for (dx, dy) in STEPS {
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= TW as i64 || ny >= TW as i64 {
                    continue;
                }
                let k = (ny * TW as i64 + nx) as usize;
                if !map.open[k] {
                    continue;
                }
                let step = if dx != 0 && dy != 0 { DIAGONAL } else { STRAIGHT };
                let lost = lost_on(map.fire[k]);
                let total = i64::from(cost) + step + lost * step / STRAIGHT * DEATH / 1000;
                let total = total.min(i64::from(UNSEEN - 1)) as i32;
                if total < self.dist[k] {
                    self.dist[k] = total;
                    self.came[k] = t as u16;
                    self.lost[k] = self.lost[t].saturating_add(lost.min(i64::from(i32::MAX)) as i32);
                    heap.push(total, k as u16);
                }
            }
        }
        if heap.n == 0 {
            self.done = true;
        }
        n
    }

    pub fn reached(&self, t: usize) -> bool {
        self.dist[t] != UNSEEN
    }

    /// The tiles from `t` toward the root along the tree, `t` first, at
    /// most `out.len()`; how many.
    pub fn chain(&self, t: usize, out: &mut [u16]) -> usize {
        if !self.reached(t) {
            return 0;
        }
        let mut n = 0;
        let mut at = t;
        while n < out.len() {
            out[n] = at as u16;
            n += 1;
            if at == self.root {
                break;
            }
            let c = self.came[at];
            if c == NO_TILE {
                break;
            }
            at = usize::from(c);
        }
        n
    }
}

/// From `chain[at]`, the farthest index at most `leg` on whose straight
/// line from `chain[at]` crosses only open tiles and loses no more than
/// the chain's own tiles up to it (string pulling). A jet flies the line
/// between two tile middles cell by cell, so the line's tiles are the
/// tiles of its cells.
pub fn pull(map: &AirMap, chain: &[u16], at: usize, leg: usize) -> usize {
    if at + 1 >= chain.len() {
        return at;
    }
    let mut best = at + 1;
    let mut along = lost_on(map.fire[usize::from(chain[at + 1])]);
    let a = centre(usize::from(chain[at]));
    for k in at + 2..chain.len().min(at + leg + 1) {
        along += lost_on(map.fire[usize::from(chain[k])]);
        let b = centre(usize::from(chain[k]));
        if let Some(lost) = line_lost(map, a, b)
            && lost <= along
        {
            best = k;
        }
    }
    best
}

/// Per mille lost on the straight line of cells from `a` to `b` (each
/// tile it enters counted once, the first left out); `None` when it
/// crosses a closed tile.
pub fn line_lost(map: &AirMap, a: (i64, i64), b: (i64, i64)) -> Option<i64> {
    let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).max(1);
    let mut last = tile_of(a.0, a.1)?;
    let mut lost = 0;
    for s in 1..=steps {
        let t = tile_of(a.0 + (b.0 - a.0) * s / steps, a.1 + (b.1 - a.1) * s / steps)?;
        if t == last {
            continue;
        }
        if !map.open[t] {
            return None;
        }
        lost += lost_on(map.fire[t]);
        last = t;
    }
    Some(lost)
}

/// The turns of the way out from the root to tile `t` (tile middles, the
/// last one `t`'s), at most `out.len()`; how many. `scratch` holds the
/// chain.
pub fn turns_out(field: &Field, map: &AirMap, t: usize, leg: usize, scratch: &mut [u16], out: &mut [(i64, i64)]) -> usize {
    let n = field.chain(t, scratch);
    if n == 0 || out.is_empty() {
        return 0;
    }
    let chain = &mut scratch[..n];
    chain.reverse();
    let mut m = 0;
    let mut at = 0;
    while at + 1 < chain.len() && m < out.len() {
        at = pull(map, chain, at, leg);
        out[m] = centre(usize::from(chain[at]));
        m += 1;
    }
    if m == 0 {
        out[0] = centre(t);
        m = 1;
    }
    m
}

/// `t` when the field reached it, else the reached tile within `rings`
/// tiles of it nearest home (the field's box is the one of everything
/// known when it was built: a jet that flew past its edge since is on a
/// tile the field never opened).
pub fn nearest_reached(field: &Field, t: usize, rings: i64) -> Option<usize> {
    if field.reached(t) {
        return Some(t);
    }
    let (x, y) = txy(t);
    let mut best: Option<usize> = None;
    for dy in -rings..=rings {
        for dx in -rings..=rings {
            let (nx, ny) = (x + dx, y + dy);
            if nx < 0 || ny < 0 || nx >= TW as i64 || ny >= TW as i64 {
                continue;
            }
            let k = (ny * TW as i64 + nx) as usize;
            if field.reached(k) && best.is_none_or(|b| field.dist[k] < field.dist[b]) {
                best = Some(k);
            }
        }
    }
    best
}

/// The next turn home for a jet on tile `t`: the middle of the farthest
/// tile of its chain a straight leg reaches (`None` when the field never
/// reached `t`), and whether that tile is the root.
pub fn next_home(field: &Field, map: &AirMap, t: usize, leg: usize, scratch: &mut [u16]) -> Option<((i64, i64), bool)> {
    let len = (leg + 1).min(scratch.len());
    let n = field.chain(t, &mut scratch[..len]);
    if n == 0 {
        return None;
    }
    let k = pull(map, &scratch[..n], 0, leg);
    let tile = usize::from(scratch[k]);
    Some((centre(tile), tile == field.root))
}

// ------------------------------------------------------------- Routes
//
// User 12-19 (new-ai inbox 21): strike where the anti-air leaves a gap,
// and in flight re-plan on the newest fire: around the anti-air, from
// another side, at another target, and home away from the chasers. The
// routes are a few candidates (straight, one-turn detours either side,
// the tree's way), each weighed step by step along the line against
// every threat's exact reach (the tile grid's middles miss a flak cannon
// whose range clips a line between them: the first smoke of this lost
// three jets so), and one per side of the target to attack from.

/// A mobile anti-air unit within reach of the jets now: it closes in as
/// they fly, so its reach grows by `pace` per mille of the cells they fly
/// (its speed over theirs).
#[derive(Clone, Copy)]
pub struct Chaser {
    pub x: i64,
    pub y: i64,
    pub reach: i64,
    pub rate: i64,
    pub pace: i64,
    pub handle: i64,
}

pub const MAX_CHASERS: usize = 8;
/// Cells between the points a line is weighed at for the chasers.
pub const SEG_STEP: i64 = TILE / 2;

/// The fire a route is weighed in: the threats where they are now, those
/// that chase the jets (their listed threats left out of `map`'s), and the
/// strike's target's own (`skip`, counted by the caller).
#[derive(Clone, Copy)]
pub struct Sky<'a> {
    pub map: &'a AirMap,
    pub chasers: &'a [Chaser],
    pub skip: usize,
}

impl Sky<'_> {
    fn listed(&self, i: usize) -> bool {
        i != self.skip && !self.chasers.iter().any(|c| c.handle == self.map.threats[i].handle)
    }
}

/// About the distance from `a` to `b` in cells (octile: no square root,
/// which the engine meters dearly).
pub fn span(a: (i64, i64), b: (i64, i64)) -> i64 {
    let (dx, dy) = ((b.0 - a.0).abs(), (b.1 - a.1).abs());
    dx.max(dy) + dx.min(dy) * 41 / 100
}

/// A route's weight, as the tree weighs a way: its length (`STRAIGHT` a
/// tile) and `DEATH` per jet lost on it.
pub fn weight(lost: i64, cells: i64) -> i64 {
    cells * STRAIGHT / TILE + lost * DEATH / 1000
}

/// The integer square root of `n` by Newton's steps from `guess` (at or
/// above the root: a few steps, where `isqrt`'s bit by bit loop costs the
/// metered engine ~30).
pub fn sqrt_from(n: i64, guess: i64) -> i64 {
    if n <= 0 {
        return 0;
    }
    let mut x = guess.max(1);
    for _ in 0..16 {
        let y = (x + n / x) / 2;
        if y >= x {
            break;
        }
        x = y;
    }
    while x * x > n {
        x -= 1;
    }
    x
}

/// Per mille of `HP_REF` lost on the straight line from `a` to `b`, flown
/// after `along` cells: each threat's fire over the stretch of the line
/// within its reach (exact: the chord of its circle), each chaser's at
/// points every `SEG_STEP` cells with its reach grown by the cells flown,
/// for the frames a jet takes there (the tile grid's rate). Also the
/// line's cells.
pub fn seg_lost(sky: &Sky, a: (i64, i64), b: (i64, i64), along: i64) -> (i64, i64) {
    let (vx, vy) = (b.0 - a.0, b.1 - a.1);
    let vv = vx * vx + vy * vy;
    let (x0, x1, y0, y1) = (a.0.min(b.0), a.0.max(b.0), a.1.min(b.1), a.1.max(b.1));
    // The length only when some fire touches the line (a square root);
    // else the octile estimate.
    let mut len = 0;
    // Fire x cells. Each threat: its reach's box, then its distance off
    // the line's carrier (no division), then the chord.
    let mut acc = 0;
    for (i, t) in sky.map.threats[..sky.map.n].iter().enumerate() {
        let (r, x, y) = (i64::from(t.reach), i64::from(t.x), i64::from(t.y));
        if x < x0 - r || x > x1 + r || y < y0 - r || y > y1 + r || vv == 0 {
            continue;
        }
        let (wx, wy) = (x - a.0, y - a.1);
        let cross = wx * vy - wy * vx;
        if cross * cross > r * r * vv || !sky.listed(i) {
            continue;
        }
        if len == 0 {
            len = sqrt_from(vv, span(a, b)).max(1);
        }
        let dot = wx * vx + wy * vy;
        let t_at = dot / len;
        let h2 = cross * cross / vv;
        let w = sqrt_from(r * r - h2, r);
        let inside = ((t_at + w).min(len) - (t_at - w).max(0)).max(0);
        acc += i64::from(t.rate) * inside;
    }
    let mut lost = acc * TILE_FRAMES / (TILE * HP_REF);
    if !sky.chasers.is_empty() {
        if len == 0 {
            len = sqrt_from(vv, span(a, b));
        }
        let steps = ((b.0 - a.0).abs().max((b.1 - a.1).abs()) / SEG_STEP).max(1);
        let mut acc = 0;
        for s in 1..=steps {
            let p = (a.0 + vx * s / steps, a.1 + vy * s / steps);
            let flown = along + len * s / steps;
            for c in sky.chasers {
                let r = c.reach + c.pace * flown / 1000;
                if d2(p, (c.x, c.y)) <= r * r {
                    acc += c.rate;
                }
            }
        }
        lost += acc * TILE_FRAMES * len / (steps * TILE * HP_REF);
    }
    (lost, if len == 0 { span(a, b) } else { len })
}

/// A route of one leg: straight (`kind` `K_DIRECT`), one turn at `via`
/// (1..=4, `DETOURS`), the tree's way (`K_TREE`), or in flight the way
/// already flown (`K_KEEP`).
#[derive(Clone, Copy, Debug)]
pub struct Leg {
    pub kind: u8,
    pub via: (i64, i64),
    pub lost: i64,
    pub cells: i64,
}

pub const K_DIRECT: u8 = 0;
pub const K_TREE: u8 = 5;
pub const K_KEEP: u8 = 6;
/// The one-turn detours: side (1 left of the line, -1 right) and how far
/// off its middle the turn lies, in tenths of its length; the near ones
/// first (`best_leg` may try only those).
pub const DETOURS: [(i64, i64); 4] = [(1, 3), (-1, 3), (1, 6), (-1, 6)];

/// The turn of detour `k` (0..4) of the line from `a` to `b`; none for a
/// line shorter than a tile.
pub fn detour(a: (i64, i64), b: (i64, i64), k: usize) -> Option<(i64, i64)> {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    if dx.abs().max(dy.abs()) < TILE {
        return None;
    }
    let (side, f) = DETOURS[k];
    let mid = ((a.0 + b.0) / 2, (a.1 + b.1) / 2);
    Some((mid.0 - dy * side * f / 10, mid.1 + dx * side * f / 10))
}

/// The lightest of the straight line from `a` to `b` and its first `arcs`
/// one-turn detours whose turn lies on an open tile that `fits` (on the
/// map: the engine ignores a move off it, and the jet circles where it
/// is); ties to `prefer`. (`fits` is generic: a `dyn` call compiles to a
/// `call_indirect` the engine's Wasm check refuses.)
#[allow(clippy::too_many_arguments)]
pub fn best_leg<F: Fn(i64, i64) -> bool>(sky: &Sky, a: (i64, i64), b: (i64, i64), along: i64, arcs: usize, prefer: u8, fits: &F) -> Leg {
    let (l, c) = seg_lost(sky, a, b, along);
    let mut best = Leg { kind: K_DIRECT, via: b, lost: l, cells: c };
    let mut bw = weight(l, c) - i64::from(prefer == K_DIRECT);
    for k in 0..arcs.min(DETOURS.len()) {
        let Some(w) = detour(a, b, k) else { continue };
        if !tile_of(w.0, w.1).is_some_and(|t| sky.map.open[t]) || !fits(w.0, w.1) {
            continue;
        }
        let (l1, c1) = seg_lost(sky, a, w, along);
        let (l2, c2) = seg_lost(sky, w, b, along + c1);
        let kind = k as u8 + 1;
        let wt = weight(l1 + l2, c1 + c2) - i64::from(prefer == kind);
        if wt < bw {
            bw = wt;
            best = Leg { kind, via: w, lost: l1 + l2, cells: c1 + c2 };
        }
    }
    best
}

/// The tree's ways weighed so far in one sky without chasers (their loss
/// does not depend on when they are flown): per tile, the way from it to
/// the root. `next` starts another sky.
pub struct Memo {
    pub round: u16,
    pub stamp: [u16; NT],
    pub lost: [i32; NT],
    pub cells: [i32; NT],
}

impl Memo {
    pub const EMPTY: Self = Self { round: 0, stamp: [0; NT], lost: [0; NT], cells: [0; NT] };

    pub fn next(&mut self) {
        self.round = self.round.wrapping_add(1);
        if self.round == 0 {
            self.stamp.fill(0);
            self.round = 1;
        }
    }
}

/// `chain_lost` remembered in `memo` (no chasers: else not remembered).
/// Straight runs of the chain are weighed as one line each; a run's first
/// tile is remembered.
pub fn chain_lost_memo(field: &Field, sky: &Sky, t: usize, along: i64, memo: &mut Memo) -> Option<(i64, i64)> {
    if !sky.chasers.is_empty() || !field.reached(t) {
        return chain_lost(field, sky, t, along);
    }
    // Down the chain to the root or a tile weighed already, then back up.
    let mut stack = [0u16; 256];
    let mut n = 0;
    let mut at = t;
    let (mut lost, mut cells) = loop {
        if at == field.root {
            break (0, 0);
        }
        if memo.stamp[at] == memo.round {
            break (i64::from(memo.lost[at]), i64::from(memo.cells[at]));
        }
        let c = field.came[at];
        if c == NO_TILE || n == stack.len() {
            return chain_lost(field, sky, t, along);
        }
        stack[n] = at as u16;
        n += 1;
        at = usize::from(c);
    };
    // Runs from the root's end: `end` is where the run being grown ends.
    let mut end = at;
    let mut k = n;
    while k > 0 {
        let first = usize::from(stack[k - 1]);
        let dir = step_of(first, usize::from(field.came[first]));
        let mut start = k - 1;
        while start > 0 && step_of(usize::from(stack[start - 1]), usize::from(stack[start])) == dir {
            start -= 1;
        }
        let from = usize::from(stack[start]);
        let (l, c) = seg_lost(sky, centre(from), centre(end), 0);
        lost += l;
        cells += c;
        memo.stamp[from] = memo.round;
        memo.lost[from] = lost.min(i64::from(i32::MAX)) as i32;
        memo.cells[from] = cells as i32;
        end = from;
        k = start;
    }
    Some((lost, cells))
}

fn step_of(a: usize, b: usize) -> (i64, i64) {
    let ((ax, ay), (bx, by)) = (txy(a), txy(b));
    (bx - ax, by - ay)
}

/// The tree's way between tile `t` and the root, weighed again (straight
/// runs of tile middles as one line each) in `sky`: per mille lost, cells.
pub fn chain_lost(field: &Field, sky: &Sky, t: usize, along: i64) -> Option<(i64, i64)> {
    if !field.reached(t) {
        return None;
    }
    let (mut at, mut lost, mut cells) = (t, 0, 0);
    let mut run_from = t;
    let mut dir = (0, 0);
    for _ in 0..NT {
        if at == field.root {
            if run_from != at {
                let (l, n) = seg_lost(sky, centre(run_from), centre(at), along + cells);
                lost += l;
                cells += n;
            }
            return Some((lost, cells));
        }
        let c = field.came[at];
        if c == NO_TILE {
            return None;
        }
        let c = usize::from(c);
        let d = step_of(at, c);
        if run_from != at && d != dir {
            let (l, n) = seg_lost(sky, centre(run_from), centre(at), along + cells);
            lost += l;
            cells += n;
            run_from = at;
        }
        dir = d;
        at = c;
    }
    None
}

/// Which threats reach the route through `pts` (a hash of their handles,
/// the chasers' too): a re-plan when it changes.
pub fn touch_hash(sky: &Sky, pts: &[(i64, i64)]) -> u64 {
    let mut h = 0u64;
    for (i, t) in sky.map.threats[..sky.map.n].iter().enumerate() {
        if !sky.listed(i) {
            continue;
        }
        let (c, r) = ((i64::from(t.x), i64::from(t.y)), i64::from(t.reach));
        if pts.windows(2).any(|w| seg_d2(c, w[0], w[1]) <= r * r) {
            h ^= (t.handle as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        }
    }
    for c in sky.chasers {
        h ^= (c.handle as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    }
    h
}

/// Squared distance from `p` to the segment from `a` to `b`.
pub fn seg_d2(p: (i64, i64), a: (i64, i64), b: (i64, i64)) -> i64 {
    let (vx, vy) = (b.0 - a.0, b.1 - a.1);
    let (wx, wy) = (p.0 - a.0, p.1 - a.1);
    let vv = vx * vx + vy * vy;
    let dot = wx * vx + wy * vy;
    if vv == 0 || dot <= 0 {
        return d2(p, a);
    }
    if dot >= vv {
        return d2(p, b);
    }
    (wx * wx + wy * wy) - dot * dot / vv
}

/// The fire that reaches the attack run from `a` to `b` (exact distances),
/// the chasers' with their reach grown by `along` cells.
pub fn pass_fire(sky: &Sky, a: (i64, i64), b: (i64, i64), along: i64) -> i64 {
    let mut sum = 0;
    let (x0, x1, y0, y1) = (a.0.min(b.0), a.0.max(b.0), a.1.min(b.1), a.1.max(b.1));
    for (i, t) in sky.map.threats[..sky.map.n].iter().enumerate() {
        let (r, x, y) = (i64::from(t.reach), i64::from(t.x), i64::from(t.y));
        if x < x0 - r || x > x1 + r || y < y0 - r || y > y1 + r {
            continue;
        }
        if sky.listed(i) && seg_d2((x, y), a, b) <= r * r {
            sum += i64::from(t.rate);
        }
    }
    for c in sky.chasers {
        let r = c.reach + c.pace * along / 1000;
        if seg_d2((c.x, c.y), a, b) <= r * r {
            sum += c.rate;
        }
    }
    sum
}

/// The sides a strike may attack from (cells, length about 10: the
/// approach point is the target plus this, scaled by the distance).
pub const DIRS: [(i64, i64); 8] = [(10, 0), (7, 7), (0, 10), (-7, 7), (-10, 0), (-7, -7), (0, -10), (7, -7)];

/// What a strike's routes are weighed on.
pub struct Scene<'a, F: Fn(i64, i64) -> bool> {
    pub sky: Sky<'a>,
    pub field: &'a Field,
    pub home: (i64, i64),
    /// Cells from the target at which jets are sent at it, from which they
    /// fire, and past it they carry.
    pub near: i64,
    pub fire_from: i64,
    pub overshoot: i64,
    /// Detours tried on the way in (in flight; from the airfield the
    /// tree's way is the detour). The way home is the tree's or straight
    /// here: each jet picks its own on the way (`home_leg`).
    pub arcs: usize,
    pub fits: &'a F,
}

/// One side of attack: the way in to its approach point (and on to where
/// the jets fire from), the fire over the attack run, the way home from
/// past the target.
#[derive(Clone, Copy, Debug)]
pub struct Approach {
    pub dir: u8,
    pub to: (i64, i64),
    pub inn: Leg,
    pub fire: i64,
    pub out: Leg,
}

fn scaled(tgt: (i64, i64), d: usize, by: i64, sign: i64) -> (i64, i64) {
    (tgt.0 + sign * DIRS[d].0 * by / 10, tgt.1 + sign * DIRS[d].1 * by / 10)
}

/// Side `d` of attack on `tgt`, from `from` (`None`: the airfield, by the
/// tree; straight where the tree did not reach); `prefer_in` wins ties
/// (the way flown); `keep`: in flight, the way in already flown to this
/// side's approach point, weighed against the new ones; `out` is the way
/// home from the target (`out_leg`, one for every side: the run carries
/// the jets only `overshoot` cells past). `None` when the side's approach
/// point is off the map.
#[allow(clippy::too_many_arguments)]
pub fn approach<F: Fn(i64, i64) -> bool>(sc: &Scene<F>, memo: &mut Memo, from: Option<(i64, i64)>, tgt: (i64, i64), d: usize, prefer_in: u8, keep: Option<Leg>, out: Leg) -> Option<Approach> {
    let to = scaled(tgt, d, sc.near, 1);
    if !(sc.fits)(to.0, to.1) {
        return None;
    }
    let fire_at = scaled(tgt, d, sc.fire_from, 1);
    let past = scaled(tgt, d, sc.overshoot, -1);
    let mut inn = match from {
        Some(p) => {
            let leg = best_leg(&sc.sky, p, to, 0, sc.arcs, prefer_in, sc.fits);
            match keep {
                Some(k) if weight(k.lost, k.cells) - i64::from(prefer_in == K_KEEP) < weight(leg.lost, leg.cells) => k,
                _ => leg,
            }
        }
        None => match tile_of(to.0, to.1).and_then(|t| chain_lost_memo(sc.field, &sc.sky, t, 0, memo)) {
            Some((l, c)) => Leg { kind: K_TREE, via: to, lost: l, cells: c },
            None => best_leg(&sc.sky, sc.home, to, 0, 0, prefer_in, sc.fits),
        },
    };
    let (l, c) = seg_lost(&sc.sky, to, fire_at, inn.cells);
    inn.lost += l;
    let fire = pass_fire(&sc.sky, fire_at, past, inn.cells + c);
    Some(Approach { dir: d as u8, to, inn, fire, out })
}

/// The way home from `p` (past the target) after `along` cells: the
/// tree's or straight; ties to `prefer`.
pub fn out_leg<F: Fn(i64, i64) -> bool>(sc: &Scene<F>, memo: &mut Memo, p: (i64, i64), along: i64, prefer: u8) -> Leg {
    let mut out = best_leg(&sc.sky, p, sc.home, along, 0, prefer, sc.fits);
    if let Some((l, c)) = tile_of(p.0, p.1).and_then(|t| chain_lost_memo(sc.field, &sc.sky, t, along, memo))
        && weight(l, c) - i64::from(prefer == K_TREE) < weight(out.lost, out.cells)
    {
        out = Leg { kind: K_TREE, via: sc.home, lost: l, cells: c };
    }
    out
}

/// The way home from `p` now: the tree's (from tile `tree_from`),
/// straight, or a detour, with the chasers; ties to `prefer`.
#[allow(clippy::too_many_arguments)]
pub fn home_leg<F: Fn(i64, i64) -> bool>(field: &Field, sky: &Sky, p: (i64, i64), home: (i64, i64), tree_from: Option<usize>, prefer: u8, fits: &F) -> Leg {
    let mut best = best_leg(sky, p, home, 0, DETOURS.len(), prefer, fits);
    if let Some((l, c)) = tree_from.and_then(|t| chain_lost(field, sky, t, 0))
        && weight(l, c) - i64::from(prefer == K_TREE) < weight(best.lost, best.cells)
    {
        best = Leg { kind: K_TREE, via: home, lost: l, cells: c };
    }
    best
}

#[cfg(test)]
mod tests {
    #[test]
    fn mend_takes_back_what_a_strike_cannot_break() {
        // Retail: RepairStep=8, RepairRate=.016 -> 555 health per 1000 frames.
        assert_eq!(milli(".016"), Some(16));
        assert_eq!(milli("15%"), Some(150));
        assert_eq!(milli("8"), Some(8000));
        let rate = mend_rate_k(8, 16);
        assert_eq!(rate, 555);
        let m = Mend { rate_k: rate, frames: 600, money: 10_000, cost_k: 200 };
        // 600 frames mend 333 of the 350 dealt to a 750-health plant.
        assert_eq!(mended(350, 750, m), 333);
        // A kill is not mended; no money, no repair.
        assert_eq!(mended(800, 750, m), 0);
        assert_eq!(mended(350, 750, Mend { money: 0, ..m }), 0);
        // The gain drops by the mended share; a unit (no Mend) as before.
        let (g0, _) = weigh_mend(1000, 350, 750, 2400, 0, 0, 0, MEND_NONE);
        let (g1, _) = weigh_mend(1000, 350, 750, 2400, 0, 0, 0, m);
        assert_eq!(g0, 460);
        assert_eq!(g1, 20);
        assert_eq!(weigh_mend(1000, 350, 750, 2400, 0, 0, 0, Mend::default()).0, 460);
    }

    use super::*;

    fn open_map() -> AirMap {
        let mut m = AirMap::EMPTY;
        let mut b = Bounds::NONE;
        b.add(0, 0);
        b.add(319, 319);
        b.add(0, 319);
        b.add(319, 0);
        m.reset(&b);
        m
    }

    fn solve(m: &AirMap, root: usize) -> Field {
        let mut f = Field::EMPTY;
        let mut h = Heap::EMPTY;
        f.start(&mut h, root);
        while !f.done {
            f.step(m, &mut h, 100);
        }
        f
    }

    #[test]
    fn heap_pops_in_order() {
        let mut h = Heap::EMPTY;
        for (i, c) in [5, 3, 9, 1, 7, 3].into_iter().enumerate() {
            h.push(c, i as u16);
        }
        let mut got = [0; 6];
        for g in &mut got {
            *g = h.pop().unwrap().0;
        }
        assert_eq!(got, [1, 3, 3, 5, 7, 9]);
        assert!(h.pop().is_none());
    }

    /// A dense anti-air block straight between the airfield and the
    /// target: the way out goes around it, the straight line would not.
    #[test]
    fn way_goes_around_dense_fire() {
        let mut m = open_map();
        for k in 0..6 {
            m.add(Threat { x: 160 + k, y: 160, reach: 12, rate: 1400, handle: k as i64 + 1, unit: true });
        }
        let home = (100, 160);
        let target = (220, 160);
        let root = tile_of(home.0, home.1).unwrap();
        let f = solve(&m, root);
        let t = tile_of(target.0, target.1).unwrap();
        assert!(f.reached(t));
        let straight = m.lost_straight(home, target);
        assert!(straight > 1000, "straight {straight}");
        assert!(i64::from(f.lost[t]) < straight / 4, "way {} straight {straight}", f.lost[t]);
        let mut scratch = [0u16; 200];
        let mut turns = [(0i64, 0i64); 24];
        let n = turns_out(&f, &m, t, 6, &mut scratch, &mut turns);
        assert!(n >= 2);
        // Some turn stands well off the straight line (y = 160).
        assert!(turns[..n].iter().any(|p| (p.1 - 160).abs() >= 16));
        // Home from the target ends at the root.
        let mut at = t;
        for _ in 0..40 {
            let (c, root_hit) = next_home(&f, &m, at, 6, &mut scratch).unwrap();
            at = tile_of(c.0, c.1).unwrap();
            if root_hit {
                break;
            }
        }
        assert_eq!(at, root);
    }

    #[test]
    fn pulled_leg_loses_no_more_than_the_chain() {
        // An L-shaped chain with one warm tile on it; the diagonal
        // shortcut crosses two tiles as warm (the smoke's way home that
        // cut through the edge of a flak block).
        let mut m = open_map();
        let tile = |x: usize, y: usize| ((20 + y) * TW + 20 + x) as u16;
        let chain = [tile(0, 0), tile(1, 0), tile(2, 0), tile(3, 0), tile(3, 1), tile(3, 2), tile(3, 3)];
        assert_eq!(pull(&m, &chain, 0, 6), 6, "no fire: one straight leg");
        for (x, y) in [(1, 0), (1, 1), (2, 2)] {
            m.fire[usize::from(tile(x, y))] = 500;
        }
        let k = pull(&m, &chain, 0, 6);
        assert!(k < 6, "the shortcut through two warm tiles is refused");
        let leg = line_lost(&m, centre(usize::from(chain[0])), centre(usize::from(chain[k]))).unwrap();
        let along: i64 = chain[1..=k].iter().map(|&t| lost_on(m.fire[usize::from(t)])).sum();
        assert!(leg <= along, "leg {leg} chain {along}");
        // A closed tile on the line refuses it too.
        let mut c = open_map();
        c.open[usize::from(tile(2, 1))] = false;
        assert_eq!(line_lost(&c, centre(usize::from(tile(0, 0))), centre(usize::from(tile(3, 2)))), None);
    }

    #[test]
    fn lone_flak_track_is_isolated_pair_is_not() {
        let mut m = open_map();
        m.add(Threat { x: 50, y: 50, reach: 12, rate: 1400, handle: 1, unit: true });
        m.add(Threat { x: 120, y: 50, reach: 12, rate: 1400, handle: 2, unit: true });
        m.add(Threat { x: 128, y: 50, reach: 8, rate: 1000, handle: 3, unit: true });
        assert!(isolated(&m, 0, 12, 1));
        assert!(!isolated(&m, 1, 12, 1));
        // Out of reach of each other but two more within the radius.
        let mut m2 = open_map();
        m2.add(Threat { x: 50, y: 50, reach: 4, rate: 1400, handle: 1, unit: true });
        m2.add(Threat { x: 56, y: 50, reach: 4, rate: 1400, handle: 2, unit: true });
        m2.add(Threat { x: 44, y: 50, reach: 4, rate: 1400, handle: 3, unit: true });
        assert!(!isolated(&m2, 0, 10, 1));
        assert!(isolated(&m2, 0, 10, 2));
        m2.add(Threat { x: 150, y: 50, reach: 100, rate: 1, handle: 257, unit: false });
        assert_eq!(m2.threat_index(257), Some(3));
        assert!(!isolated(&m2, 0, 10, 2));
        m2.clear_threats();
        assert_eq!(m2.threat_index(257), None);
    }

    #[test]
    fn cached_fire_replaces_both_indexes_and_keeps_local_bounds() {
        let mut source = open_map();
        source.add(Threat { x: 50, y: 50, reach: 4, rate: 1400, handle: 257, unit: true });
        let mut dest = AirMap::EMPTY;
        dest.add(Threat { x: 90, y: 90, reach: 5, rate: 800, handle: 1, unit: true });
        dest.copy_fire(&source);
        assert_eq!(dest.threat_index(1), None);
        assert_eq!(dest.threat_index(257), Some(0));
        assert_eq!(dest.cover(50, 50, usize::MAX, 0), 1400);
        assert_eq!(dest.cover(90, 90, usize::MAX, 0), 0);
        assert!(!dest.open.iter().any(|&v| v));
    }

    #[test]
    fn weigh_counts_way_and_kill() {
        // Two Harriers (300 damage) on a flak track (180): a kill.
        let (g, l) = weigh_mend(1500, 300, 180, 2400, 0, 0, 280, MEND_NONE);
        assert_eq!(g, 2250);
        assert_eq!(l, 672);
        // Lost on the way: less arrives, more is lost.
        let (g2, l2) = weigh_mend(1500, 300, 180, 2400, 500, 500, 280, MEND_NONE);
        assert!(g2 < g && l2 > l);
        assert_eq!(broken(1000, 50, 100), 500);
    }

    #[test]
    fn home_from_outside_the_field() {
        let mut m = open_map();
        let root = tile_of(20, 20).unwrap();
        // Close a column of tiles, as a box edge does.
        for ty in 0..TW {
            m.open[ty * TW + 10] = false;
        }
        let f = solve(&m, root);
        let out = tile_of(10 * TILE + 3, 40).unwrap();
        assert!(!f.reached(out));
        let near = nearest_reached(&f, out, 2).unwrap();
        assert!(f.reached(near));
        assert!(txy(near).0 < 10);
        assert_eq!(nearest_reached(&f, root, 2), Some(root));
        let mut far = Field::EMPTY;
        let mut h = Heap::EMPTY;
        far.start(&mut h, root);
        assert_eq!(nearest_reached(&far, tile_of(200, 200).unwrap(), 2), None);
    }

    /// A target 2 cells outside a flak cannon's reach: no fire on it
    /// exactly, the cannon's fire within the jets' overshoot margin.
    #[test]
    fn cover_margin_reaches_past_the_target() {
        let mut m = open_map();
        m.add(Threat { x: 52, y: 63, reach: 12, rate: 1000, handle: 1, unit: false });
        m.add(Threat { x: 100, y: 100, reach: 12, rate: 700, handle: 2, unit: true });
        let (x, y) = (39, 56);
        assert_eq!(m.cover(x, y, usize::MAX, 0), 0);
        assert_eq!(m.cover(x, y, usize::MAX, 5), 1000);
        assert_eq!(m.cover(x, y, 0, 5), 0);
    }

    #[test]
    fn bounds_close_diamond_corners() {
        let mut b = Bounds::NONE;
        for p in [(50, 10), (90, 50), (50, 90), (10, 50)] {
            b.add(p.0, p.1);
        }
        assert!(b.contains(50, 50));
        assert!(!b.contains(12, 12));
        b.grow(4);
        assert!(b.contains(30, 28));
    }

    fn any(_: i64, _: i64) -> bool {
        true
    }

    fn sky(m: &AirMap) -> Sky<'_> {
        Sky { map: m, chasers: &[], skip: usize::MAX }
    }

    fn scene<'a>(m: &'a AirMap, f: &'a Field, home: (i64, i64), fits: &'a fn(i64, i64) -> bool) -> Scene<'a, fn(i64, i64) -> bool> {
        Scene { sky: sky(m), field: f, home, near: 10, fire_from: 6, overshoot: 5, arcs: 4, fits }
    }

    /// A flak block across the straight line: a one-turn detour flies
    /// round it and loses far less.
    #[test]
    fn leg_detours_round_a_block() {
        let mut m = open_map();
        for k in 0..3 {
            m.add(Threat { x: 160, y: 158 + 2 * k, reach: 12, rate: 1000, handle: i64::from(k) + 1, unit: false });
        }
        let (a, b) = ((120, 160), (200, 160));
        let straight = best_leg(&sky(&m), a, b, 0, 0, K_DIRECT, &any);
        let best = best_leg(&sky(&m), a, b, 0, 4, K_DIRECT, &any);
        assert_eq!(straight.kind, K_DIRECT);
        assert_ne!(best.kind, K_DIRECT);
        assert!(best.lost * 4 < straight.lost, "detour {} straight {}", best.lost, straight.lost);
        // Mutant: with no arcs allowed the straight line is all there is.
        assert_eq!(best_leg(&sky(&m), a, b, 0, 0, 3, &any).kind, K_DIRECT);
    }

    /// A flak cannon 9 cells off a line whose tile middles all lie beyond
    /// its 12-cell reach: the tile grid has no fire on the line, the line
    /// weighed point by point does (Hard smoke: three jets lost so).
    #[test]
    fn line_feels_a_reach_the_tile_middles_miss() {
        let mut m = open_map();
        m.add(Threat { x: 51, y: 64, reach: 12, rate: 1000, handle: 1, unit: false });
        let (a, b) = ((36, 73), (68, 73));
        assert_eq!(line_lost(&m, a, b), Some(0));
        assert!(seg_lost(&sky(&m), a, b, 0).0 > 0);
        // Left out (the strike's own target): nothing.
        assert_eq!(seg_lost(&Sky { skip: 0, ..sky(&m) }, a, b, 0).0, 0);
    }

    /// A line straight through a threat's circle is in its fire for its
    /// diameter (24 cells at reach 12: 24 cells x 7.5 frames x 1000 per
    /// 1000 frames over 150 health = 1200 per mille); one ending at its
    /// middle for half that; square roots by Newton's steps.
    #[test]
    fn line_fire_is_the_chord() {
        let mut m = open_map();
        m.add(Threat { x: 100, y: 100, reach: 12, rate: 1000, handle: 1, unit: false });
        assert_eq!(seg_lost(&sky(&m), (60, 100), (140, 100), 0), (1200, 80));
        assert_eq!(seg_lost(&sky(&m), (60, 100), (100, 100), 0).0, 600);
        assert_eq!(seg_lost(&sky(&m), (60, 120), (140, 120), 0).0, 0);
        for n in [0, 1, 2, 15, 16, 17, 99, 100, 144, 6400, 12_345] {
            assert_eq!(sqrt_from(n, 200), n.isqrt(), "{n}");
        }
    }

    /// Anti-air on the target's east side only: the strike comes in from
    /// the west (the gap) and goes home west, losing nothing; from the
    /// east it would. A side whose approach point is off the map is none.
    #[test]
    fn approach_takes_the_side_with_the_gap() {
        let mut m = open_map();
        m.add(Threat { x: 220, y: 160, reach: 12, rate: 1000, handle: 1, unit: false });
        let home = (100, 160);
        let f = solve(&m, tile_of(home.0, home.1).unwrap());
        let anyf: fn(i64, i64) -> bool = any;
        let sc = scene(&m, &f, home, &anyf);
        let tgt = (200, 160);
        let mut memo = Memo::EMPTY;
        memo.next();
        let out = out_leg(&sc, &mut memo, tgt, 50, K_TREE);
        let all: [Approach; 8] = core::array::from_fn(|d| approach(&sc, &mut memo, Some((150, 160)), tgt, d, K_DIRECT, None, out).unwrap());
        let west = all[4];
        assert_eq!(west.to, (190, 160));
        assert_eq!(west.inn.lost + west.out.lost + west.fire, 0, "{west:?}");
        let east = all[0];
        assert!(east.inn.lost + east.fire > 0, "{east:?}");
        let edge: fn(i64, i64) -> bool = |x, _| x >= 195;
        let sc = scene(&m, &f, home, &edge);
        assert!(approach(&sc, &mut memo, Some((150, 160)), tgt, 4, K_DIRECT, None, out).is_none());
        assert!(approach(&sc, &mut memo, Some((150, 160)), tgt, 0, K_DIRECT, None, out).is_some());
    }

    #[test]
    fn preferring_the_winning_detour_does_not_change_any_side() {
        let mut m = open_map();
        m.add(Threat { x: 172, y: 160, reach: 10, rate: 1500, handle: 1, unit: false });
        let home = (100, 160);
        let f = solve(&m, tile_of(home.0, home.1).unwrap());
        let fits: fn(i64, i64) -> bool = any;
        let mut sc = scene(&m, &f, home, &fits);
        sc.arcs = 2;
        let mut memo = Memo::EMPTY;
        memo.next();
        let tgt = (200, 160);
        let out = out_leg(&sc, &mut memo, tgt, 50, K_TREE);
        let mut detours = 0;
        for d in 0..8 {
            let mut evaluate = |pref| approach(&sc, &mut memo, Some((140, 160)), tgt, d, pref, None, out).unwrap();
            let first = evaluate(K_DIRECT);
            let repeat = evaluate(first.inn.kind);
            detours += usize::from(first.inn.kind != K_DIRECT);
            assert_eq!((first.inn.kind, first.inn.lost, first.inn.cells, first.fire),
                       (repeat.inn.kind, repeat.inn.lost, repeat.inn.cells, repeat.fire));
        }
        assert!(detours > 0);
    }

    /// A chaser beside the straight way home (pace 600): the way that
    /// turns away from it loses less than the straight one; without the
    /// chase (pace 0) the straight one is clear.
    #[test]
    fn home_leg_runs_from_a_chaser() {
        let m = open_map();
        let home = (100, 160);
        let f = solve(&m, tile_of(home.0, home.1).unwrap());
        let p = (180, 160);
        let mut ch = [Chaser { x: 160, y: 172, reach: 10, rate: 700, pace: 600, handle: 9 }];
        let s = Sky { map: &m, chasers: &ch, skip: usize::MAX };
        let straight = seg_lost(&s, p, home, 0).0;
        let leg = home_leg(&f, &s, p, home, tile_of(p.0, p.1), K_DIRECT, &any);
        assert!(straight > 0);
        assert!(leg.lost < straight, "leg {leg:?} straight {straight}");
        assert!(leg.kind == 1 || leg.kind == 3, "{leg:?}");
        ch[0].pace = 0;
        assert_eq!(seg_lost(&Sky { map: &m, chasers: &ch, skip: usize::MAX }, p, home, 0).0, 0);
    }

    /// The tree's way weighed again: nothing on an empty map, its cells
    /// about the way's length; in fire once a threat sits on it.
    #[test]
    fn chain_lost_walks_the_tree() {
        let mut m = open_map();
        let home = (100, 160);
        let f = solve(&m, tile_of(home.0, home.1).unwrap());
        let t = tile_of(220, 160).unwrap();
        let (lost, cells) = chain_lost(&f, &sky(&m), t, 0).unwrap();
        assert_eq!(lost, 0);
        assert!((112..=128).contains(&cells), "{cells}");
        m.add(Threat { x: 160, y: 160, reach: 12, rate: 1000, handle: 1, unit: false });
        let hot = chain_lost(&f, &sky(&m), t, 0).unwrap();
        assert!(hot.0 > 0);
        // Remembered: the same from the memo, cold and warm, and for a
        // tile on the way (its suffix).
        let mut memo = Memo::EMPTY;
        memo.next();
        assert_eq!(chain_lost_memo(&f, &sky(&m), t, 0, &mut memo), Some(hot));
        assert_eq!(chain_lost_memo(&f, &sky(&m), t, 0, &mut memo), Some(hot));
        let mid = usize::from(f.came[usize::from(f.came[t])]);
        assert_eq!(chain_lost_memo(&f, &sky(&m), mid, 0, &mut memo), chain_lost(&f, &sky(&m), mid, 0));
    }
}

#[cfg(test)]
#[test]
fn row_intersections_match_tile_test() {
    let mut map = AirMap::EMPTY;
    for d in 0..40 {
        let mut b = Bounds::NONE;
        b.add(d, 200);
        b.add(270, 30 + d);
        b.grow(d);
        map.reset(&b);
        for t in 0..NT {
            let (x, y) = centre(t);
            assert_eq!(map.open[t], b.contains(x, y));
        }
    }
}

#[test]
fn cached_fire_keeps_history_open_tiles_and_global_cap() {
    let mut map = AirMap::EMPTY;
    let mut historical = AirMap::EMPTY;
    historical.open[17] = true;
    for i in 0..MAX_THREATS + 3 {
        let (x, y) = if i >= MAX_THREATS { (4, 4) } else { ((i * 13 % 371) as i32, (i * 51 % 350) as i32) };
        map.add(Threat { x, y, reach: 1 + (i % 15) as i32,
            rate: if i >= MAX_THREATS { i32::MAX } else { 71 + i as i32 },
            handle: i as i64 + 1, unit: i < 110 });
    }
    historical.copy_fire(&map);
    assert!(historical.open[17]);
    assert!(!map.open[17]);
    assert_eq!(historical.fire, map.fire);
    assert_eq!(historical.fire[0], i32::MAX);
    assert_eq!(historical.n, MAX_THREATS);
    map.clear_fire();
    assert_eq!(map.cover(4, 4, usize::MAX, 100), 0);
    for (i, t) in historical.threats.iter().enumerate() {
        let (x, y) = (i64::from(t.x), i64::from(t.y));
        let dist = |o: &Threat| d2((x, y), (o.x.into(), o.y.into()));
        let others = || historical.threats.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, o)| o);
        for margin in [-2, 0, 7] {
            let sum = others().filter(|o| dist(o) <= i64::from(o.reach + margin).pow(2)).map(|o| i64::from(o.rate)).sum();
            assert_eq!(historical.cover(x, y, i, margin), sum);
        }
        let alone = !others().any(|o| dist(o) <= i64::from(o.reach).pow(2))
            && others().filter(|o| o.unit && dist(o) <= 144).count() <= 1;
        assert_eq!(isolated(&historical, i, 12, 1), alone);
    }
}

/// Format a quartet of unopposed approaches. The four equal gains need
/// one conversion. Other rows use the full signed formatter in air.rs.
#[cfg(any(test, not(feature = "play")))]
pub fn clear_sides<'a>(
    rows: &[(i64, i64, i64, i64, i64, u8, u8); 8],
    half: usize,
    buf: &'a mut [u8; 136],
) -> Option<&'a str> {
    let start = half * 4;
    let gain = rows[start].3;
    if gain < 0 {
        return None;
    }
    let mut digits = [0u8; 19];
    let mut n = gain;
    let mut pos = digits.len();
    loop {
        pos -= 1;
        digits[pos] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 { break; }
    }
    let mut end = 0;
    for d in start..start + 4 {
        let (0, 0, 0, g, 0, kin, kout) = rows[d] else { return None };
        if g != gain || kin > 9 || kout > 9 { return None; }
        buf[end..end+8].copy_from_slice(b"0:0/0/0/");
        buf[end] += d as u8;
        end += 8;
        let len = digits.len() - pos;
        buf[end..end+len].copy_from_slice(&digits[pos..]);
        end += len;
        buf[end..end+7].copy_from_slice(b"/0/0/0;");
        buf[end+3] += kin;
        buf[end+5] += kout;
        end += 7;
    }
    core::str::from_utf8(&buf[..end]).ok()
}

#[test]
fn clear_sides_matches_full_log() {
    let mut buf = [0; 136];
    for gain in [0, 9, 10, 600, i64::MAX] {
        let mut rows = [(0, 0, 0, gain, 0, 0, 0); 8];
        for (d, r) in rows.iter_mut().enumerate() {
            r.5 = d as u8;
            r.6 = 9 - d as u8;
        }
        for half in 0..2 {
            let want: String = (4*half..4*half+4).map(|d| format!("{d}:0/0/0/{gain}/0/{d}/{};", 9-d)).collect();
            assert_eq!(clear_sides(&rows, half, &mut buf), Some(want.as_str()));
        }
    }
    for row in [(1,0,0,0,0,0,0),(0,1,0,0,0,0,0),(0,0,1,0,0,0,0),(0,0,0,1,0,0,0),
                (0,0,0,0,1,0,0),(0,0,0,0,0,10,0),(0,0,0,0,0,0,10)] {
        let mut rows = [(0,0,0,0,0,0,0); 8];
        rows[3] = row;
        assert!(clear_sides(&rows, 0, &mut buf).is_none());
    }
}
