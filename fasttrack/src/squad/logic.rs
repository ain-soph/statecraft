//! SDK-free rules of the squad-tactics layer (host-tested in
//! `tests/host`): the danger map, sniper kiting, the escorted artillery
//! push, and the "return and pool" fate of units whose task was given up.
//!
//! Positions are cell coordinates `(x, y)`; values are credits (cost x
//! health x fire multiplier, as in perception).

// ------------------------------------------------------------ Danger map

#[path = "fixed.rs"]
pub mod fixed;

/// Cells per block side and blocks per map side (320 cells).
pub const DB: i64 = 4;
pub const DW: usize = 80;

/// Enemy fire that can reach each block: `fixed` from defenses, `mobile`
/// from units (their weapon reach plus how far they move meanwhile), in
/// value / 16 (fits i32). Rebuilt from the full-map view each time it is
/// used (user 12-06: real positions and ranges, not what was seen).
pub struct Danger {
    pub fixed: [i32; DW * DW],
    pub mobile: [i32; DW * DW],
    /// The ground-hitting defenses themselves, `(x, y, reach, value)`: the
    /// push picks its line cell by cell against these (scenario 12-06: a
    /// block of the map stamps up to ~4 cells beyond a reach, so a Prism
    /// tank, range 10, never got a line within range of a Prism tower, 8).
    pub defs: [(i64, i64, i64, i64); MAX_DEFS],
    pub defs_n: usize,
    pub def_index: crate::shared_grid::MapIndex,
    /// p0/sc-port W1c: the most any block can hold: the sum of the values
    /// stamped since `clear` per map (fixed, mobile). While it stays within
    /// `i32`, adding cannot saturate, so a plain add is the saturating one.
    pub bound: [i64; 2],
}

pub const MAX_DEFS: usize = 128;

fn block_of(x: i64, y: i64) -> Option<usize> {
    if x < 0 || y < 0 {
        return None;
    }
    let (bx, by) = (x / DB, y / DB);
    (bx < DW as i64 && by < DW as i64).then(|| (by * DW as i64 + bx) as usize)
}

// Exact spans for common radii on interior blocks. Translation by a
// whole block preserves every nearest-point distance. Store the row
// offset from the centre block and length, then reuse it across stamps.
const RADII: usize = 16;
const ROWS: usize = 9;
#[derive(Clone, Copy)]
struct Shape {
    spans: [(i16, u8); ROWS],
    rows: u8,
    touched: u8,
}

const fn shapes() -> [Shape; RADII * 16] {
    let mut table = [Shape { spans: [(0, 0); ROWS], rows: 0, touched: 0 }; RADII * 16];
    let mut k = 0;
    while k < table.len() {
        let r = (k / 16 + 1) as i64;
        let x = (k % 4) as i64;
        let y = (k / 4 % 4) as i64;
        let mut by = -4;
        while by <= 4 {
            let dy = gap(y, by);
            let mut bx = -4;
            let mut len = 0;
            let mut start = 0;
            while bx <= 4 {
                let dx = gap(x, bx);
                if dx * dx + dy * dy <= r * r {
                    if len == 0 {
                        start = bx;
                    }
                    len += 1;
                }
                bx += 1;
            }
            if len > 0 {
                let shape = &mut table[k];
                shape.spans[shape.rows as usize] = ((by * DW as i64 + start) as i16, len);
                shape.rows += 1;
                shape.touched += len;
            }
            by += 1;
        }
        k += 1;
    }
    table
}

const fn gap(c: i64, b: i64) -> i64 {
    if b < 0 { c - (b * DB + DB - 1) } else if b > 0 { b * DB - c } else { 0 }
}

static SHAPES: [Shape; RADII * 16] = shapes();

pub fn weight(value: i64) -> i32 {
    (value / 16).clamp(1, i64::from(i32::MAX / 64)) as i32
}

impl Danger {
    pub const EMPTY: Self = Self {
        fixed: [0; DW * DW],
        mobile: [0; DW * DW],
        defs: [(0, 0, 0, 0); MAX_DEFS],
        defs_n: 0,
        def_index: crate::shared_grid::MapIndex::EMPTY,
        bound: [0; 2],
    };

    pub fn clear(&mut self) {
        self.fixed.fill(0);
        self.mobile.fill(0);
        self.defs_n = 0;
        self.def_index = crate::shared_grid::MapIndex::EMPTY;
        self.bound = [0; 2];
    }

    /// A defense at `(x, y)` reaching `reach` cells: stamped on the blocks
    /// and kept in the exact list.
    pub fn add_defense(&mut self, x: i64, y: i64, reach: i64, value: i64) -> i64 {
        if self.defs_n < MAX_DEFS {
            self.def_index.add(self.defs_n, x, y, reach);
            self.defs[self.defs_n] = (x, y, reach, value);
            self.defs_n += 1;
        }
        self.stamp(x, y, reach, value, true)
    }

    /// The value of the defenses whose reach plus `margin` covers `(x, y)`
    /// (exact distances).
    pub fn covered(&self, x: i64, y: i64, margin: i64) -> i64 {
        self.def_index.near(x, y, self.def_index.reach + margin.abs())
            .map(|i| &self.defs[i])
            .filter(|d| {
                let r = d.2 + margin;
                d2((x, y), (d.0, d.1)) <= r * r
            })
            .map(|d| d.3)
            .sum()
    }

    /// Adds `value` to every block whose nearest point lies within `reach`
    /// cells of `(x, y)`. Returns the blocks touched (for the meter).
    ///
    /// p0/sc-port W1c: per row, the blocks within reach are one run (the
    /// distance to a block's nearest point falls, then rises, along a
    /// row): the run's ends are found from the row's ends, and only they
    /// are measured. The same blocks get the same sums (`stamp_ref`, the
    /// old form; the tests hold them equal). While the values stamped
    /// since `clear` sum within `i32` (`bound`), no block can saturate and
    /// the add is a plain one. (6-house smoke: the stamp's own cost fell
    /// only ~10%; most of a stamp is its rows' set-up.)
    pub fn stamp(&mut self, x: i64, y: i64, reach: i64, value: i64, fixed: bool) -> i64 {
        self.stamp_weight(x, y, reach, weight(value), fixed)
    }

    /// Negative weights only undo a fixed stamp on an unsaturated map.
    pub fn stamp_weight(&mut self, x: i64, y: i64, reach: i64, v: i32, fixed: bool) -> i64 {
        let r = reach.max(1);
        let (bx0, bx1) = (((x - r) / DB).max(0), ((x + r) / DB).min(DW as i64 - 1));
        let (by0, by1) = (((y - r) / DB).max(0), ((y + r) / DB).min(DW as i64 - 1));
        let map = if fixed { &mut self.fixed } else { &mut self.mobile };
        let bound = &mut self.bound[usize::from(fixed)];
        *bound += i64::from(v);
        let plain = *bound <= i64::from(i32::MAX);
        if plain && r <= RADII as i64 && (16..304).contains(&x) && (16..304).contains(&y) {
            let shape = &SHAPES[((r - 1) * 16 + (y % DB) * DB + x % DB) as usize];
            let base = (y / DB * DW as i64 + x / DB) as i32;
            for &(offset, len) in &shape.spans[..usize::from(shape.rows)] {
                let start = (base + i32::from(offset)) as usize;
                for cell in &mut map[start..start + usize::from(len)] {
                    *cell += v;
                }
            }
            return i64::from(shape.touched);
        }
        let out = |bx: i64, rem: i64| {
            let dx = x.clamp(bx * DB, bx * DB + DB - 1) - x;
            dx * dx > rem
        };
        let mut n = 0;
        for by in by0..=by1 {
            let dy = y.clamp(by * DB, by * DB + DB - 1) - y;
            let rem = r * r - dy * dy;
            if rem < 0 {
                continue;
            }
            let (mut lo, mut hi) = (bx0, bx1);
            while lo <= hi && out(lo, rem) {
                lo += 1;
            }
            while hi >= lo && out(hi, rem) {
                hi -= 1;
            }
            if lo > hi {
                continue;
            }
            let row = (by * DW as i64) as usize;
            let run = &mut map[row + lo as usize..=row + hi as usize];
            if plain {
                for cell in run {
                    *cell += v;
                }
            } else {
                for cell in run {
                    *cell = cell.saturating_add(v);
                }
            }
            n += hi - lo + 1;
        }
        n
    }

    /// `stamp` as it was (each block measured).
    #[cfg(test)]
    pub fn stamp_ref(&mut self, x: i64, y: i64, reach: i64, value: i64, fixed: bool) -> i64 {
        let v = (value / 16).clamp(1, i64::from(i32::MAX / 64)) as i32;
        let r = reach.max(1);
        let (bx0, bx1) = (((x - r) / DB).max(0), ((x + r) / DB).min(DW as i64 - 1));
        let (by0, by1) = (((y - r) / DB).max(0), ((y + r) / DB).min(DW as i64 - 1));
        let mut n = 0;
        for by in by0..=by1 {
            for bx in bx0..=bx1 {
                // Nearest point of the block to (x, y).
                let nx = x.clamp(bx * DB, bx * DB + DB - 1);
                let ny = y.clamp(by * DB, by * DB + DB - 1);
                let (dx, dy) = (nx - x, ny - y);
                if dx * dx + dy * dy <= r * r {
                    let k = (by * DW as i64 + bx) as usize;
                    let cell = if fixed { &mut self.fixed[k] } else { &mut self.mobile[k] };
                    *cell = cell.saturating_add(v);
                    n += 1;
                }
            }
        }
        n
    }

    /// Fire reaching `(x, y)`, in value (fixed, mobile).
    pub fn at(&self, x: i64, y: i64) -> (i64, i64) {
        match block_of(x, y) {
            Some(k) => (i64::from(self.fixed[k]) * 16, i64::from(self.mobile[k]) * 16),
            None => (0, 0),
        }
    }

    pub fn total(&self, x: i64, y: i64) -> i64 {
        let (f, m) = self.at(x, y);
        f + m
    }

    /// Fire along the straight way from `a` to `b` (sampled every half
    /// block, `b` included, `a` not).
    pub fn along(&self, a: (i64, i64), b: (i64, i64)) -> i64 {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let d = isqrt(dx * dx + dy * dy);
        let steps = (d * 2 / DB).max(1);
        let mut sum = 0;
        for k in 1..=steps {
            sum += self.total(a.0 + dx * k / steps, a.1 + dy * k / steps);
        }
        sum
    }

    /// A patient outside fire waits for a clear leg. Under fire, take
    /// the least exposed escape available instead of waiting to die.
    pub fn repair_leg(&self, a: (i64, i64), b: (i64, i64)) -> Option<(i64, i64)> {
        let (way, fire) = self.route(a, b, 16);
        (fire == 0 || self.total(a.0, a.1) > 0).then_some(way)
    }

    /// The way from `a` to `b`: straight when clear, else through the
    /// clearer of two side waypoints (`detour` cells off the midpoint).
    /// Returns the first waypoint to go to and the fire met on the way.
    pub fn route(&self, a: (i64, i64), b: (i64, i64), detour: i64) -> ((i64, i64), i64) {
        let straight = self.along(a, b);
        if straight == 0 {
            return (b, 0);
        }
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let d = isqrt(dx * dx + dy * dy).max(1);
        let mid = ((a.0 + b.0) / 2, (a.1 + b.1) / 2);
        let mut best = (b, straight);
        for s in [1i64, -1] {
            let w = (mid.0 - dy * detour * s / d, mid.1 + dx * detour * s / d);
            if w.0 < 1 || w.1 < 1 {
                continue;
            }
            let fire = self.along(a, w) + self.along(w, b);
            if fire < best.1 {
                best = (w, fire);
            }
        }
        best
    }
}

/// p0/sc-port W1b: the floor square root by the same Newton steps, from
/// a power of two at or above the root instead of from `n` (any start at
/// or above it ends on the floor; ~5 steps here, ~20 from `n`).
pub fn isqrt(n: i64) -> i64 {
    if n <= 0 {
        return 0;
    }
    let bits = 64 - (n as u64).leading_zeros();
    let mut x = 1i64 << bits.div_ceil(2);
    let mut y = (x + n / x) / 2;
    while y < x {
        x = y;
        y = (x + n / x) / 2;
    }
    x
}

pub fn d2(a: (i64, i64), b: (i64, i64)) -> i64 {
    let (dx, dy) = (a.0 - b.0, a.1 - b.1);
    dx * dx + dy * dy
}

/// `from` moved `step` cells toward `to` (not past it).
pub fn step_toward(from: (i64, i64), to: (i64, i64), step: i64) -> (i64, i64) {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let d = isqrt(dx * dx + dy * dy).max(1);
    let s = step.min(d);
    (from.0 + dx * s / d, from.1 + dy * s / d)
}


// ---------------------------------------------------------- Rules keys

/// One list for the whole crate (`crate::logic`, r4 port of 924e47a; the
/// merge kept that copy).
#[allow(unused_imports)]
pub use crate::logic::{WEAPON_KEYS, section_armed};

// ---------------------------------------------------- Return and pool

/// What happens to a unit whose operation gave its task up (odds too
/// low, no safe route, target gone) or that comes back repaired.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fate {
    /// Home, as a defender in the reserve (released to the decision layer
    /// later).
    Reserve,
    /// Keeps its own operation's rule (a lone suicide unit, a ship).
    Keep,
}

/// User 12-06: units fit for home defense (snipers in IFVs, AA, most
/// mobile units) go home and join the reserve; units unfit for home (a
/// lone suicide unit) keep their own rule.
pub fn abort_fate(home_fit: bool) -> Fate {
    if home_fit { Fate::Reserve } else { Fate::Keep }
}

/// Where a repaired unit goes (user 12-06): not back alone to the front.
/// Home defenders stay home defenders; every other unit joins the reserve
/// at home (and the decision layer merges it into a later wave). `home`
/// is the home-defense operation, `emergency` the strategy's borrowed
/// force (which keeps its loans).
pub fn after_repair(op: u8, home: u8, emergency: u8, home_fit: bool) -> Fate {
    if op == home || op == emergency || !home_fit {
        Fate::Keep
    } else {
        Fate::Reserve
    }
}

/// What the reserve does with one of its units this think.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReserveAct {
    /// Stays home, defending.
    Stay,
    /// Back to its own operation, which launches again (a standing group
    /// re-checked every `recheck` frames).
    Relaunch,
    /// To the pool: the decision layer (the allocator's bids) merges it
    /// into a future wave.
    Release,
}

pub struct ReserveIn {
    /// The unit belongs to a standing group (a specialist: sniper,
    /// artillery) that re-checks its own task; else it is generic.
    pub standing: bool,
    /// Frames since it joined the reserve, and since its group's task
    /// was last checked.
    pub held: i32,
    pub since_check: i32,
    /// The group's own task is worth doing again (checked when due).
    pub task_ok: bool,
    /// The base is under threat (it defends instead).
    pub threatened: bool,
}

pub fn reserve_next(i: &ReserveIn, recheck: i32, min_hold: i32) -> ReserveAct {
    if i.threatened || i.held < min_hold {
        return ReserveAct::Stay;
    }
    if i.standing {
        if i.since_check >= recheck && i.task_ok {
            ReserveAct::Relaunch
        } else {
            ReserveAct::Stay
        }
    } else {
        ReserveAct::Release
    }
}

/// Whether a standing group's task is due a check: every `recheck` frames.
pub fn check_due(last_check: i32, frame: i32, recheck: i32) -> bool {
    frame - last_check >= recheck
}

// ------------------------------------------------------------- Kiting

pub const K_SEEK: u8 = 0;
pub const K_FIRE: u8 = 1;
pub const K_FLEE: u8 = 2;
pub const K_COOL: u8 = 3;

/// What one kiter sees this pass.
pub struct KiteIn {
    /// Enemy fire reaches its cell.
    pub exposed: bool,
    /// An enemy that can hit it is closing in (or already in reach).
    pub chased: bool,
    /// An enemy infantry unit is in its range.
    pub target_in_range: bool,
}

/// The kiter's next state (user 12-06: fire from range, fall back when
/// chased, and once the chase stops pick a new spot and resume).
/// `calm_since`: the frame the kiter last stopped being chased or exposed.
pub fn kite_next(state: u8, i: &KiteIn, frame: i32, calm_since: i32, calm_frames: i32) -> u8 {
    if i.chased || i.exposed {
        return K_FLEE;
    }
    match state {
        K_FLEE => K_COOL,
        K_COOL if frame - calm_since >= calm_frames => K_SEEK,
        K_COOL => K_COOL,
        _ if i.target_in_range => K_FIRE,
        _ => K_SEEK,
    }
}

/// Whether an enemy at `e` with velocity `v` (cells per 100 frames) and
/// weapon `reach` chases a kiter at `k`: already in reach (plus one), or
/// within `reach + margin` and closing.
pub fn chased(k: (i64, i64), e: (i64, i64), v: (i64, i64), reach: i64, margin: i64) -> bool {
    let dd = d2(k, e);
    if dd <= (reach + 1) * (reach + 1) {
        return true;
    }
    let r = reach + margin;
    if dd > r * r {
        return false;
    }
    // Closing: velocity points at the kiter.
    let (dx, dy) = (k.0 - e.0, k.1 - e.1);
    v.0 * dx + v.1 * dy > 0
}

/// Where a fleeing kiter goes: `dist` cells away from the threat, bent
/// toward home, the least exposed of three headings.
pub fn flee_spot(k: (i64, i64), threat: (i64, i64), home: (i64, i64), dist: i64, danger: &Danger) -> (i64, i64) {
    let away = (k.0 - threat.0, k.1 - threat.1);
    let a = isqrt(away.0 * away.0 + away.1 * away.1).max(1);
    let to_home = (home.0 - k.0, home.1 - k.1);
    let h = isqrt(to_home.0 * to_home.0 + to_home.1 * to_home.1).max(1);
    let mut best = (i64::MAX, k);
    for (wa, wh) in [(2i64, 1i64), (1, 0), (1, 1)] {
        let dx = away.0 * wa * 100 / a + to_home.0 * wh * 100 / h;
        let dy = away.1 * wa * 100 / a + to_home.1 * wh * 100 / h;
        let n = isqrt(dx * dx + dy * dy).max(1);
        let s = ((k.0 + dx * dist / n).max(1), (k.1 + dy * dist / n).max(1));
        let fire = danger.total(s.0, s.1) + danger.along(k, s) / 4;
        if fire < best.0 {
            best = (fire, s);
        }
    }
    best.1
}

/// The best firing spot for a kiter at `k` with weapon `range` against
/// `targets` (`(x, y, value)`, enemy infantry): a spot `range - 1` cells
/// from a target in one of eight directions, not reached by enemy fire,
/// reachable without crossing fire (straight or by one detour), worth
/// the value of targets in range for the distance. Returns the spot and
/// the first waypoint toward it.
pub fn best_spot(k: (i64, i64), targets: &[(i64, i64, i64)], range: i64, danger: &Danger, detour: i64) -> Option<((i64, i64), (i64, i64))> {
    const DIRS: [(i64, i64); 8] = [(100, 0), (71, 71), (0, 100), (-71, 71), (-100, 0), (-71, -71), (0, -100), (71, -71)];
    let stand = (range - 1).max(2);
    let mut best: Option<(i64, (i64, i64), (i64, i64))> = None;
    for t in targets.iter().take(8) {
        for (dx, dy) in DIRS {
            let s = (t.0 + dx * stand / 100, t.1 + dy * stand / 100);
            if s.0 < 1 || s.1 < 1 || danger.total(s.0, s.1) > 0 {
                continue;
            }
            let (way, fire) = danger.route(k, s, detour);
            if fire > 0 {
                continue;
            }
            let worth: i64 = targets.iter().filter(|o| d2((o.0, o.1), s) <= range * range).map(|o| o.2).sum();
            let travel = isqrt(d2(k, s));
            let score = worth * 100 / (100 + travel);
            if best.is_none_or(|b| score > b.0) {
                best = Some((score, s, way));
            }
        }
    }
    best.map(|b| (b.1, b.2))
}


/// Which of our units kite: a sniper on foot, or an IFV with a sniper
/// aboard. A sniper riding an IFV is not one (smoke 12-06: perception
/// still lists passengers at their transport's cell, and every order to
/// one came back refused, actor gone).
pub fn is_kiter(sniper: bool, ifv: bool, carries_sniper: bool, inside_transport: bool) -> bool {
    (sniper && !inside_transport) || (ifv && carries_sniper)
}

/// The reach a defense stamps on the danger map, `None` for a site that
/// cannot hit the ground (Patriot, flak: they do not stop a ground push).
pub fn ground_reach(defense: bool, hits_ground: bool, range_reach: i64) -> Option<i64> {
    (defense && hits_ground).then_some(range_reach + 1)
}

/// Kills by spawner artillery (V3, Dreadnought, carrier): `Killed` names
/// the rocket; the launcher's `ExperienceGained`, raised just before,
/// names the victim (`note`); `Killed` then finds the seat (`take`).
pub struct SpawnKills {
    ring: [(i64, usize); 16],
    at: usize,
}

impl SpawnKills {
    pub const EMPTY: Self = Self { ring: [(0, 0); 16], at: 0 };

    pub fn note(&mut self, victim: i64, seat: usize) {
        self.ring[self.at] = (victim, seat);
        self.at = (self.at + 1) % self.ring.len();
    }

    pub fn take(&mut self, victim: i64) -> Option<usize> {
        if victim == 0 {
            return None;
        }
        let e = self.ring.iter_mut().find(|e| e.0 == victim)?;
        e.0 = 0;
        Some(e.1)
    }
}

/// Shots of spawner artillery: rockets seen now that were not seen at the
/// last look (`prev`, replaced by `now`). A rocket still in flight, or
/// one that lingers, counts once however many there are (a ring of the
/// last 16 new handles recounted >16 lingering Dreadnought missiles: 332
/// "shots" for 2 kills, scenario 12-06).
pub fn count_new(prev: &mut [i64], prev_n: &mut usize, now: &[i64]) -> i64 {
    let fresh = now.iter().filter(|h| !prev[..*prev_n].contains(h)).count() as i64;
    let n = now.len().min(prev.len());
    prev[..n].copy_from_slice(&now[..n]);
    *prev_n = n;
    fresh
}

// ------------------------------------------------- Escorted artillery

pub const P_IDLE: u8 = 0;
/// Moving the line to the next step.
pub const P_MARCH: u8 = 1;
/// Holding the line and firing at what is in range.
pub const P_SIEGE: u8 = 2;
pub const P_RETREAT: u8 = 3;

pub struct PushIn {
    /// Enemy buildings within the artillery's range of the line.
    pub targets_in_range: i32,
    /// The artillery stands at the line.
    pub at_line: bool,
    /// Local Lanchester odds at the line (percent).
    pub odds: i64,
    /// Inside the commitment period after the launch or the last step.
    pub committed: bool,
}

/// What the push does next (user 12-06): hold and fire while targets are
/// in range; step forward only once they are cleared; retreat as a group
/// when the odds turn (under `rout` at once, under `retreat` after the
/// commitment period).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PushAct {
    Hold,
    Fire,
    /// Move the line one step on.
    Step,
    Retreat,
}

pub fn push_next(state: u8, i: &PushIn, retreat: i64, rout: i64) -> PushAct {
    if state == P_IDLE {
        return PushAct::Hold;
    }
    if state == P_RETREAT {
        return PushAct::Retreat;
    }
    if i.odds < rout || (!i.committed && i.odds < retreat) {
        return PushAct::Retreat;
    }
    if i.targets_in_range > 0 {
        return PushAct::Fire;
    }
    if state == P_MARCH && !i.at_line {
        return PushAct::Hold;
    }
    PushAct::Step
}

/// The next line: up to `step` cells on from `line` toward `objective`,
/// the farthest cell that `ok` accepts (passable, outside every defense's
/// exact reach), straight on or up to 4 cells to either side, and closer
/// to the objective than `line`. `None` when no forward cell is safe (the
/// push has stalled).
pub fn next_line(line: (i64, i64), objective: (i64, i64), step: i64, ok: impl Fn((i64, i64)) -> bool) -> Option<(i64, i64)> {
    let here = d2(line, objective);
    let (dx, dy) = (objective.0 - line.0, objective.1 - line.1);
    let d = isqrt(dx * dx + dy * dy).max(1);
    for s in (1..=step).rev() {
        let c = step_toward(line, objective, s);
        if c == line {
            continue;
        }
        for side in [0i64, 2, -2, 4, -4] {
            let p = (c.0 - dy * side / d, c.1 + dx * side / d);
            if p != line && d2(p, objective) < here && ok(p) {
                return Some(p);
            }
        }
    }
    None
}

/// The line is reached: the artillery's centre is within 4 cells of it,
/// or the artillery stopped (none moving) at least `settle` frames after
/// the line was set (it cannot get closer: cliffs, a blocked cell).
pub fn settled(near: bool, any_moving: bool, since_set: i32, settle: i32) -> bool {
    near || (!any_moving && since_set >= settle)
}

/// A firing spot for ships (Dreadnoughts, carriers): a cell that `ok`
/// accepts (the fleet's water zone, outside every defense's reach) within
/// `reach - 2` of `target` and beyond `min_range + 1`, as far from it as
/// possible and, among those, nearest to `from`. Probes 16 directions at
/// rings 2 cells apart. `None` when the target has no such water.
pub fn approach(target: (i64, i64), reach: i64, min_range: i64, from: (i64, i64), ok: impl Fn((i64, i64)) -> bool) -> Option<(i64, i64)> {
    // Unit vectors x 100 for 16 directions.
    const DIRS: [(i64, i64); 16] = [
        (100, 0), (92, 38), (71, 71), (38, 92), (0, 100), (-38, 92), (-71, 71), (-92, 38),
        (-100, 0), (-92, -38), (-71, -71), (-38, -92), (0, -100), (38, -92), (71, -71), (92, -38),
    ];
    let mut r = reach - 2;
    while r > min_range + 1 && r > 0 {
        let mut best: Option<(i64, (i64, i64))> = None;
        for (dx, dy) in DIRS {
            let c = (target.0 + dx * r / 100, target.1 + dy * r / 100);
            if c.0 < 1 || c.1 < 1 {
                continue;
            }
            let dd = d2(c, from);
            if best.is_none_or(|b| dd < b.0) && ok(c) {
                best = Some((dd, c));
            }
        }
        if let Some(b) = best {
            return Some(b.1);
        }
        r -= 2;
    }
    None
}

/// The ground push's next line: a straight step (`next_line`), else
/// (the straight way blocked: a cliff, another zone) a firing spot at the
/// group's `reach` from `target` (`approach`), the way left to the
/// pathfinder. `None` when neither exists.
pub fn ground_step(line: (i64, i64), objective: (i64, i64), step: i64, target: (i64, i64), reach: i64, min_range: i64, ok: impl Fn((i64, i64)) -> bool) -> Option<(i64, i64)> {
    next_line(line, objective, step, &ok).or_else(|| approach(target, reach + 2, min_range, line, &ok).filter(|&c| c != line))
}

/// Of `targets` (`(x, y, worth, is_defense)`), the one the artillery at
/// `line` with `range` (and `min_range`) fires at: defenses first, then
/// the highest worth; `None` when nothing is in range.
pub fn pick_target(line: (i64, i64), range: i64, min_range: i64, targets: &[(i64, i64, i64, bool)]) -> Option<usize> {
    let mut best: Option<(i64, usize)> = None;
    for (k, t) in targets.iter().enumerate() {
        let dd = d2(line, (t.0, t.1));
        if dd > range * range || dd < min_range * min_range {
            continue;
        }
        let key = if t.3 { 1_000_000_000 } else { 0 } + t.2;
        if best.is_none_or(|b| key > b.0) {
            best = Some((key, k));
        }
    }
    best.map(|b| b.1)
}

/// The escort's interception: of armed enemy ground units `enemies`
/// (`(x, y)`), the one closest to any artillery piece (`arty`) within
/// `radius`.
pub fn intercept(arty: &[(i64, i64)], enemies: &[(i64, i64)], radius: i64) -> Option<usize> {
    let mut best: Option<(i64, usize)> = None;
    for (k, e) in enemies.iter().enumerate() {
        for a in arty {
            let dd = d2(*a, *e);
            if dd <= radius * radius && best.is_none_or(|b| dd < b.0) {
                best = Some((dd, k));
            }
        }
    }
    best.map(|b| b.1)
}


// ------------------------------------------- The roster-level passes

/// One roster entry as the return-and-pool passes see it (implemented by
/// `operations::Entry`; tests use their own).
pub trait Slot {
    fn op(&self) -> u8;
    fn origin(&self) -> u8;
    fn joined(&self) -> i32;
    /// Moves it to `op`, remembering `origin`, from `frame`.
    fn put(&mut self, op: u8, origin: u8, frame: i32);
}

/// An operation gives its task up: its units fit for home go to the
/// `reserve` (remembering where they came from); the rest keep their
/// operation's rule. Returns (to the reserve, kept).
pub fn abort_all<S: Slot>(slots: &mut [S], op: u8, reserve: u8, fit: impl Fn(usize) -> bool, frame: i32) -> (i32, i32) {
    let (mut moved, mut kept) = (0, 0);
    for (k, s) in slots.iter_mut().enumerate() {
        if s.op() != op {
            continue;
        }
        match abort_fate(fit(k)) {
            Fate::Reserve => {
                s.put(reserve, op, frame);
                moved += 1;
            }
            Fate::Keep => kept += 1,
        }
    }
    (moved, kept)
}

/// The reserve's pass: each unit stays, goes back to its standing group
/// (whose task check, when due, says go), or is released to the `pool`.
/// `standing(k, origin)`: unit k belongs to a standing group;
/// `task_ok(origin)`: that group's task is due and worth it now.
/// Returns (relaunched, released).
pub fn reserve_pass<S: Slot>(
    slots: &mut [S],
    reserve: u8,
    pool: u8,
    frame: i32,
    threatened: bool,
    standing: impl Fn(usize, u8) -> bool,
    task_ok: impl Fn(u8) -> bool,
    min_hold: i32,
) -> (i32, i32) {
    let (mut relaunched, mut released) = (0, 0);
    for (k, s) in slots.iter_mut().enumerate() {
        if s.op() != reserve {
            continue;
        }
        let origin = s.origin();
        let i = ReserveIn {
            standing: standing(k, origin),
            held: frame - s.joined(),
            // The caller only says ok when the check was due.
            since_check: i32::MAX,
            task_ok: task_ok(origin),
            threatened,
        };
        match reserve_next(&i, 0, min_hold) {
            ReserveAct::Stay => {}
            ReserveAct::Relaunch => {
                s.put(origin, 0, frame);
                relaunched += 1;
            }
            ReserveAct::Release => {
                s.put(pool, 0, frame);
                released += 1;
            }
        }
    }
    (relaunched, released)
}

#[cfg(test)]
mod tests {
    /// W1c: the run-per-row `stamp` touches the same blocks with the same
    /// sums as the block-by-block one.
    #[test]
    fn stamp_matches_ref() {
        let mut seed = 0x1234_5678_9abc_def1u64;
        let mut rnd = |m: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % m) as i64
        };
        let mut a = Danger::EMPTY;
        let mut b = Danger::EMPTY;
        let mut saturated = false;
        for round in 0..4000 {
            // Every other run of 500 has huge values: blocks saturate.
            if round % 500 == 0 {
                a.clear();
                b.clear();
            }
            let huge = (round / 500) % 2 == 1 && rnd(3) == 0;
            let (x, y) = if huge { (100 + rnd(6), 100 + rnd(6)) } else { (rnd(360) - 20, rnd(360) - 20) };
            let reach = rnd(40) - 2;
            let value = if huge { i64::from(i32::MAX) * 100 } else { rnd(200_000) - 10 };
            let fixed = rnd(2) == 0;
            assert_eq!(a.stamp(x, y, reach, value, fixed), b.stamp_ref(x, y, reach, value, fixed));
            assert!(a.fixed == b.fixed && a.mobile == b.mobile);
            saturated |= a.fixed.contains(&i32::MAX) || a.mobile.contains(&i32::MAX);
        }
        assert!(saturated);
    }

    /// W1b: the fast `isqrt` is the floor square root (the Newton loop it
    /// replaced) at and around every square up to 2^20 and on a sweep.
    #[test]
    fn isqrt_is_floor_sqrt() {
        fn newton(n: i64) -> i64 {
            if n <= 0 {
                return 0;
            }
            let (mut x, mut y) = (n, (n + 1) / 2);
            while y < x {
                x = y;
                y = (x + n / x) / 2;
            }
            x
        }
        for k in 0..(1i64 << 20) {
            for n in [k * k - 1, k * k, k * k + 1] {
                assert_eq!(isqrt(n), newton(n), "n={n}");
            }
        }
        let mut n = 1i64;
        while n < (1i64 << 51) {
            for m in [n - 1, n, n + 1, n * 3 / 2] {
                assert_eq!(isqrt(m), newton(m), "m={m}");
            }
            n = n * 5 / 4 + 1;
        }
    }

    use super::*;

    fn danger() -> &'static mut Danger {
        // Large: on the heap of the test thread.
        Box::leak(Box::new(Danger::EMPTY))
    }

    #[test]
    fn repair_avoids_fire_in_both_directions() {
        let d = danger();
        let (a, b) = ((20, 40), (60, 40));
        assert_eq!(d.repair_leg(a, b), Some(b));
        d.stamp(40, 40, 6, 1600, false);
        for (from, to) in [(a, b), (b, a)] {
            let w = d.repair_leg(from, to).unwrap();
            assert_ne!(w, to);
            assert_eq!(d.along(from, w) + d.along(w, to), 0);
        }
        d.stamp(60, 40, 4, 1600, true);
        assert_eq!(d.repair_leg(a, b), None);
        assert!(d.repair_leg(b, a).is_some());
    }

    #[test]
    fn combined_fire_rounds_each_unit_and_fixed_removal_is_exact() {
        let (a, b) = (danger(), danger());
        for x in [1, 40, 43, 318] {
            let mut sum = 0;
            for value in [0, 15, 17, 31, 33, i64::MAX] {
                a.stamp(x, 40, 7, value, false);
                sum += weight(value);
            }
            b.stamp_weight(x, 40, 7, sum, false);
            b.stamp(x, 40, 8, 1599, true);
            b.stamp_weight(x, 40, 8, -weight(1599), true);
            assert_eq!(a.mobile, b.mobile);
            assert_eq!(a.fixed, b.fixed);
            assert_eq!(a.bound, b.bound);
        }
    }

    #[test]
    fn danger_map_stamps_reach_and_routes_around() {
        let d = danger();
        // A defense at (40, 40) reaching 6 cells.
        d.stamp(40, 40, 6, 1600, true);
        assert!(d.at(40, 40).0 > 0);
        assert!(d.at(44, 40).0 > 0);
        assert_eq!(d.at(52, 40), (0, 0));
        assert_eq!(d.at(40, 60), (0, 0));
        // Straight through the defense is exposed; a detour is clear.
        let (a, b) = ((20, 40), (60, 40));
        assert!(d.along(a, b) > 0);
        let (way, fire) = d.route(a, b, 16);
        assert_eq!(fire, 0);
        assert_ne!(way, b);
        // An open way goes straight.
        assert_eq!(d.route((20, 70), (60, 70), 16), ((60, 70), 0));
    }


    #[derive(Clone, Copy, Debug)]
    struct T {
        op: u8,
        origin: u8,
        joined: i32,
    }

    impl Slot for T {
        fn op(&self) -> u8 {
            self.op
        }
        fn origin(&self) -> u8 {
            self.origin
        }
        fn joined(&self) -> i32 {
            self.joined
        }
        fn put(&mut self, op: u8, origin: u8, frame: i32) {
            self.op = op;
            self.origin = origin;
            self.joined = frame;
        }
    }

    /// Scenario: a push (op 7) of two artillery pieces, an escort tank and
    /// a lone suicide truck gives up; the fit units go home to the reserve
    /// (5); the escort is released to the pool (0) after the minimum hold;
    /// the artillery waits while its task is not worth it and goes back to
    /// the push when the periodic check says go. A repaired attack unit
    /// joins the reserve instead of walking back to the front.
    #[test]
    fn abort_return_pool_relaunch() {
        const POOL: u8 = 0;
        const HOME: u8 = 1;
        const ATTACK: u8 = 2;
        const EMERG: u8 = 4;
        const RES: u8 = 5;
        const PUSH: u8 = 7;
        let unit = |op| T { op, origin: 0, joined: 0 };
        // 0, 1 artillery; 2 escort; 3 demolition truck; 4 home defender.
        let mut r = [unit(PUSH), unit(PUSH), unit(PUSH), unit(PUSH), unit(HOME)];
        let fit = |k: usize| k != 3;
        assert_eq!(abort_all(&mut r, PUSH, RES, fit, 1000), (3, 1));
        assert!(r[..3].iter().all(|t| t.op == RES && t.origin == PUSH && t.joined == 1000));
        assert_eq!(r[3].op, PUSH);
        assert_eq!(r[4].op, HOME);
        let standing = |k: usize, origin: u8| origin == PUSH && k < 2;
        // Right away: everything holds (minimum hold).
        assert_eq!(reserve_pass(&mut r, RES, POOL, 1100, false, standing, |_| true, 600), (0, 0));
        // Under threat: everything defends.
        assert_eq!(reserve_pass(&mut r, RES, POOL, 2000, true, standing, |_| true, 600), (0, 0));
        // Task not worth it: the escort goes to the pool, artillery waits.
        assert_eq!(reserve_pass(&mut r, RES, POOL, 2000, false, standing, |_| false, 600), (0, 1));
        assert_eq!(r[2].op, POOL);
        assert_eq!(r[0].op, RES);
        // The periodic check says go: the artillery relaunches.
        assert_eq!(reserve_pass(&mut r, RES, POOL, 2600, false, standing, |o| o == PUSH, 600), (2, 0));
        assert!(r[..2].iter().all(|t| t.op == PUSH));
        // A repaired attack tank joins the reserve.
        let mut tank = unit(ATTACK);
        if after_repair(tank.op, HOME, EMERG, true) == Fate::Reserve {
            let from = tank.op;
            tank.put(RES, from, 3000);
        }
        assert_eq!((tank.op, tank.origin), (RES, ATTACK));
    }

    #[test]
    fn numbered_weapons_count_as_armed() {
        let sref = |k: &str| (k == "Weapon1").then_some("Comet");
        let yaggun = |k: &str| match k {
            "Weapon1" => Some("AGGattling"),
            "Weapon2" => Some("AAGattCann"),
            _ => None,
        };
        let e1 = |k: &str| (k == "Primary").then_some("M60 ; rifle");
        let engineer = |k: &str| (k == "Primary").then_some("none");
        assert!(section_armed(sref));
        assert!(section_armed(yaggun));
        assert!(section_armed(e1));
        assert!(!section_armed(engineer));
        assert!(!section_armed(|_| None));
    }

    #[test]
    fn riding_snipers_are_not_kiters() {
        assert!(is_kiter(true, false, false, false));
        assert!(!is_kiter(true, false, false, true));
        assert!(is_kiter(false, true, true, false));
        assert!(!is_kiter(false, true, false, false));
    }

    #[test]
    fn abort_returns_fit_units_and_keeps_the_rest() {
        assert_eq!(abort_fate(true), Fate::Reserve);
        assert_eq!(abort_fate(false), Fate::Keep);
    }

    #[test]
    fn repaired_units_join_the_reserve_not_the_front() {
        let (home, attack, emerg, push) = (1, 2, 4, 7);
        assert_eq!(after_repair(attack, home, emerg, true), Fate::Reserve);
        assert_eq!(after_repair(push, home, emerg, true), Fate::Reserve);
        assert_eq!(after_repair(home, home, emerg, true), Fate::Keep);
        assert_eq!(after_repair(emerg, home, emerg, true), Fate::Keep);
        assert_eq!(after_repair(attack, home, emerg, false), Fate::Keep);
    }

    #[test]
    fn reserve_holds_then_relaunches_or_releases() {
        let base = ReserveIn {
            standing: true,
            held: 1000,
            since_check: 600,
            task_ok: true,
            threatened: false,
        };
        assert_eq!(reserve_next(&base, 600, 300), ReserveAct::Relaunch);
        // Not yet due, or the task not worth it: stays (standing group).
        assert_eq!(reserve_next(&ReserveIn { since_check: 100, ..base }, 600, 300), ReserveAct::Stay);
        assert_eq!(reserve_next(&ReserveIn { task_ok: false, ..base }, 600, 300), ReserveAct::Stay);
        // Under threat it defends.
        assert_eq!(reserve_next(&ReserveIn { threatened: true, ..base }, 600, 300), ReserveAct::Stay);
        // Generic units go to the pool after the minimum hold.
        assert_eq!(reserve_next(&ReserveIn { standing: false, ..base }, 600, 300), ReserveAct::Release);
        assert_eq!(reserve_next(&ReserveIn { standing: false, held: 100, ..base }, 600, 300), ReserveAct::Stay);
        assert!(check_due(0, 600, 600));
        assert!(!check_due(100, 600, 600));
    }

    #[test]
    fn kiter_fires_flees_when_chased_and_resumes_after_calm() {
        let calm = KiteIn { exposed: false, chased: false, target_in_range: false };
        let target = KiteIn { target_in_range: true, ..calm };
        let chase = KiteIn { chased: true, ..target };
        assert_eq!(kite_next(K_SEEK, &calm, 0, 0, 90), K_SEEK);
        assert_eq!(kite_next(K_SEEK, &target, 0, 0, 90), K_FIRE);
        // Chased while firing: fall back.
        assert_eq!(kite_next(K_FIRE, &chase, 10, 0, 90), K_FLEE);
        // Chase stops: cool down first, then seek a new spot.
        assert_eq!(kite_next(K_FLEE, &calm, 20, 20, 90), K_COOL);
        assert_eq!(kite_next(K_COOL, &target, 50, 20, 90), K_COOL);
        assert_eq!(kite_next(K_COOL, &calm, 110, 20, 90), K_SEEK);
        // Exposed (in a defense's reach) is like being chased.
        assert_eq!(kite_next(K_SEEK, &KiteIn { exposed: true, ..calm }, 0, 0, 90), K_FLEE);
    }

    #[test]
    fn chase_needs_reach_or_closing() {
        let k = (50, 50);
        // In reach: chased whatever it does.
        assert!(chased(k, (54, 50), (0, 0), 4, 4));
        // Near and closing.
        assert!(chased(k, (57, 50), (-5, 0), 4, 4));
        // Near but going away.
        assert!(!chased(k, (57, 50), (5, 0), 4, 4));
        // Far.
        assert!(!chased(k, (70, 50), (-5, 0), 4, 4));
    }

    #[test]
    fn sniper_spot_outranges_infantry_and_avoids_defenses() {
        let d = danger();
        // Enemy infantry at (60, 50) reaching 4 (+2 margin).
        d.stamp(60, 50, 6, 200, false);
        // A pillbox west of it covers the near side.
        d.stamp(52, 50, 7, 500, true);
        let k = (30, 50);
        let (spot, _way) = best_spot(k, &[(60, 50, 200)], 14, d, 16).expect("a spot");
        assert_eq!(d.total(spot.0, spot.1), 0);
        assert!(d2(spot, (60, 50)) <= 14 * 14);
        assert!(d2(spot, (60, 50)) > 6 * 6);
        // Kiters flee away from the threat.
        let f = flee_spot((50, 50), (56, 50), (10, 50), 8, d);
        assert!(f.0 < 50);
    }

    #[test]
    fn push_holds_until_cleared_steps_then_retreats_on_odds() {
        let i = PushIn { targets_in_range: 2, at_line: true, odds: 300, committed: false };
        assert_eq!(push_next(P_SIEGE, &i, 60, 30), PushAct::Fire);
        assert_eq!(push_next(P_MARCH, &i, 60, 30), PushAct::Fire);
        // Cleared: step on.
        let clear = PushIn { targets_in_range: 0, ..i };
        assert_eq!(push_next(P_SIEGE, &clear, 60, 30), PushAct::Step);
        // Marching and not at the line yet: keep going there.
        assert_eq!(push_next(P_MARCH, &PushIn { at_line: false, ..clear }, 60, 30), PushAct::Hold);
        // Odds turn: retreat; the commitment only holds above the rout line.
        assert_eq!(push_next(P_SIEGE, &PushIn { odds: 50, ..i }, 60, 30), PushAct::Retreat);
        assert_eq!(push_next(P_SIEGE, &PushIn { odds: 50, committed: true, ..i }, 60, 30), PushAct::Fire);
        assert_eq!(push_next(P_SIEGE, &PushIn { odds: 20, committed: true, ..i }, 60, 30), PushAct::Retreat);
    }

    #[test]
    fn next_line_stops_outside_defense_reach() {
        let d = danger();
        d.add_defense(60, 20, 8, 1000);
        let ok = |c: (i64, i64)| d.covered(c.0, c.1, 1) == 0;
        // From (20, 20) toward (60, 20) in steps of 12.
        let a = next_line((20, 20), (60, 20), 12, ok).unwrap();
        assert_eq!(a, (32, 20));
        let b = next_line(a, (60, 20), 12, ok).unwrap();
        assert_eq!(d.covered(b.0, b.1, 1), 0);
        assert!(b.0 < 52);
        // Right at the edge no forward cell is safe: stalled.
        assert_eq!(next_line((51, 20), (60, 20), 4, ok), None);
    }

    #[test]
    fn line_reaches_a_prism_tower_with_a_prism_tank() {
        // Tower range 8, stamped with reach 9 (as `squad::danger`); tank
        // range 10. A 4-cell block of the map is stamped when its nearest
        // point is in reach, so the blocks alone keep the line 11 cells
        // off; the exact list leaves the ring the tank fires from.
        let d = danger();
        d.add_defense(58, 22, 9, 1000);
        let ok = |c: (i64, i64)| d.covered(c.0, c.1, 0) == 0;
        let mut line = (30, 20);
        while let Some(n) = next_line(line, (58, 22), 8, ok) {
            line = n;
        }
        let t = [(58, 22, 1000, true)];
        assert_eq!(pick_target(line, 10, 0, &t), Some(0), "line {line:?}");
        // A defense straight ahead: the line goes round it.
        let d2_ = danger();
        d2_.add_defense(40, 20, 5, 1000);
        let ok2 = |c: (i64, i64)| d2_.covered(c.0, c.1, 1) == 0;
        let n = next_line((32, 20), (48, 20), 8, ok2).unwrap();
        assert_ne!(n.1, 20);
        // Settling: near the line, or stopped long enough.
        assert!(settled(true, true, 0, 150));
        assert!(!settled(false, false, 100, 150));
        assert!(settled(false, false, 150, 150));
        assert!(!settled(false, true, 900, 150));
    }

    #[test]
    fn spawner_kills_and_ground_reach() {
        let mut k = SpawnKills::EMPTY;
        k.note(77, 2);
        k.note(78, 1);
        assert_eq!(k.take(78), Some(1));
        assert_eq!(k.take(78), None);
        assert_eq!(k.take(77), Some(2));
        assert_eq!(k.take(0), None);
        // An anti-air site stamps nothing; a ground defense range + 1.
        assert_eq!(ground_reach(true, false, 12), None);
        assert_eq!(ground_reach(true, true, 8), Some(9));
        assert_eq!(ground_reach(false, true, 8), None);
    }

    #[test]
    fn ships_find_water_in_range_outside_defenses() {
        // Water: x >= 70. A target on the shore at (62, 40), a defense
        // reaching 9 at (66, 40). Dreadnought reach 25, minimum 8.
        let d = danger();
        d.add_defense(66, 40, 9, 1000);
        let ok = |c: (i64, i64)| c.0 >= 70 && d.covered(c.0, c.1, 0) == 0;
        let a = approach((62, 40), 25, 8, (90, 60), ok).unwrap();
        assert!(a.0 >= 70 && d.covered(a.0, a.1, 0) == 0);
        assert!(d2(a, (62, 40)) <= 23 * 23 && d2(a, (62, 40)) > 9 * 9);
        // No water within reach: none.
        assert_eq!(approach((10, 40), 25, 8, (90, 60), ok), None);
    }

    #[test]
    fn blocked_straight_way_falls_back_to_a_firing_spot() {
        // A cliff: cells with 30 <= x <= 40 and y < 60 are another zone.
        // The target (50, 30) is reachable round the cliff's end.
        let ok = |c: (i64, i64)| !(c.0 >= 30 && c.0 <= 40 && c.1 < 60);
        assert_eq!(next_line((29, 30), (50, 30), 8, ok), None);
        let spot = ground_step((29, 30), (50, 30), 8, (50, 30), 10, 0, ok).unwrap();
        assert!(ok(spot) && d2(spot, (50, 30)) <= 100);
    }

    #[test]
    fn lingering_rockets_count_once() {
        let mut prev = [0i64; 64];
        let mut n = 0;
        let many: Vec<i64> = (1..=40).collect();
        assert_eq!(count_new(&mut prev, &mut n, &many), 40);
        assert_eq!(count_new(&mut prev, &mut n, &many), 0);
        assert_eq!(count_new(&mut prev, &mut n, &[39, 40, 41]), 1);
        assert_eq!(count_new(&mut prev, &mut n, &[]), 0);
        assert_eq!(count_new(&mut prev, &mut n, &[41]), 1);
    }

    #[test]
    fn artillery_takes_defenses_first_in_range_and_escort_intercepts() {
        let t = [(40, 10, 3000, false), (45, 12, 500, true), (80, 10, 9000, true)];
        assert_eq!(pick_target((30, 10), 18, 5, &t), Some(1));
        assert_eq!(pick_target((30, 10), 18, 5, &t[..1]), Some(0));
        // Inside the minimum range: not a target.
        assert_eq!(pick_target((38, 10), 18, 5, &t[..1]), None);
        assert_eq!(intercept(&[(10, 10)], &[(30, 30), (14, 12)], 8), Some(1));
        assert_eq!(intercept(&[(10, 10)], &[(30, 30)], 8), None);
    }
}

#[test]
fn indexed_cover_matches_first_128_and_stamps_beyond_cap() {
    let mut d = Danger::EMPTY;
    for i in 0..MAX_DEFS {
        d.add_defense((i * 53 % 377) as i64, (i * 11 % 365) as i64, 3 + i as i64 % 11, 31 + i as i64);
    }
    let before = d.fixed[0];
    d.add_defense(1, 1, 4, 31);
    d.add_defense(1, 1, 4, 31);
    assert_eq!(d.fixed[0], before + 2);
    for &(x, y, _, _) in &d.defs {
        for margin in [-1, 0, 2] {
            let expected = d.defs.iter().filter(|t| d2((x, y), (t.0, t.1)) <= (t.2 + margin).pow(2)).map(|t| t.3).sum();
            assert_eq!(d.covered(x, y, margin), expected);
        }
    }
    d.clear();
    assert_eq!(d.covered(1, 1, 20), 0);
}
