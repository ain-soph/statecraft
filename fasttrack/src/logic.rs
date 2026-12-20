//! SDK-free decision rules: compiled into the module and, through
//! `tests/host`, into host unit tests
//! (`cd tests/host && cargo test --target <host triple>`).
//! Nothing here calls the engine; the callers read the world and pass
//! plain numbers in.

// ------------------------------------------------------------ Squad modes

pub const M_IDLE: u8 = 0;
pub const M_GATHER: u8 = 1;
pub const M_ADVANCE: u8 = 2;
pub const M_ENGAGE: u8 = 3;
pub const M_RETREAT: u8 = 4;

/// Whether an operation's units are off limits to the allocation's
/// release and stealing: fighting or on the way (ADVANCE, ENGAGE), or a
/// launched main attack until it is home again. r2: a launched attack
/// still gathering lost 23 of its 27 units to one budget shift and fed the
/// other 4 to the enemy.
pub fn holds_units(mode: u8, launched: bool) -> bool {
    launched || matches!(mode, M_ADVANCE | M_ENGAGE)
}

/// Whether a main-attack unit that joined at `joined` goes with the squad
/// launched at `launch`: only those it had at the launch (r2, user 12-06:
/// reinforcements never trickle out one by one; later ones wait at the
/// rally point and are the core of the next wave). At home (`M_IDLE`)
/// nobody is out.
pub fn goes_out(mode: u8, joined: i32, launch: i32) -> bool {
    mode != M_IDLE && joined <= launch
}

/// The `k`-th waypoint (k >= 1) of a march from `a` to `b` in legs of
/// `leg` cells, and whether it is `b` itself (the squad regroups at each).
pub fn waypoint(a: (i64, i64), b: (i64, i64), leg: i64, k: i64) -> ((i64, i64), bool) {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let d = isqrt(dx * dx + dy * dy);
    let step = k.max(1) * leg.max(1);
    if step >= d {
        return (b, true);
    }
    ((a.0 + dx * step / d, a.1 + dy * step / d), false)
}

// --------------------------------------------------------- Emergency level

/// An emergency level and the frames it changed and turned calm (0: not
/// calm).
#[derive(Clone, Copy)]
pub struct LevelState {
    pub level: u8,
    pub since: i32,
    pub calm_since: i32,
}

/// One step of the emergency level (user rule 12-06): up at once to
/// `target`; down one level only after `dwell` frames in the level and
/// `calm_frames` of unbroken calm (the threat under the level's exit
/// threshold). A cooldown between changes, no cap on changes per game.
/// Returns whether the level changed.
pub fn step_level(s: &mut LevelState, target: u8, calm: bool, frame: i32, dwell: i32, calm_frames: i32) -> bool {
    if target > s.level {
        s.level = target;
        s.since = frame;
        s.calm_since = 0;
        return true;
    }
    if s.level == 0 {
        return false;
    }
    if !calm {
        s.calm_since = 0;
        return false;
    }
    if s.calm_since == 0 {
        s.calm_since = frame.max(1);
    }
    if frame - s.since >= dwell && frame - s.calm_since >= calm_frames {
        s.level -= 1;
        s.since = frame;
        return true;
    }
    false
}

/// the emergency thresholds, percent, in the order
/// threatened enter/exit, critical enter/exit, existential enter/exit
/// (Threatened >=40 / <20, Critical >=110 / <70, Existential >=120 / <80).
/// The parameter table's defaults (`params.rs`) are these.
pub const EMERGENCY_PCT: [i32; 6] = [40, 20, 110, 70, 120, 80];

/// the level the threat asks for and whether it is calm for
/// the current `level` (under that level's exit threshold). `ratio`:
/// threat over local defense; `total`: threat over everything we have;
/// `real`: the threat reaches the minimum that may raise a level; `th` as
/// `EMERGENCY_PCT`. Levels 0 normal, 1 threatened, 2 critical, 3
/// existential.
pub fn emergency_target(level: u8, ratio: i64, total: i64, real: bool, th: [i32; 6]) -> (u8, bool) {
    let t = |i: usize| i64::from(th[i]);
    let target = if !real {
        0
    } else if total >= t(4) {
        3
    } else if ratio >= t(2) {
        2
    } else if ratio >= t(0) {
        1
    } else {
        0
    };
    let calm = !real
        || match level {
            3 => total < t(5),
            2 => ratio < t(3),
            _ => ratio < t(1),
        };
    (target, calm)
}

// ------------------------------------------------------------- Seat hygiene

/// what a module does with its `SeatHouse` read.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SeatMode {
    /// Plays that one house (a bot seat).
    Bot(i64),
    /// No seat (0 or a failed read): plays no house at all.
    Idle,
    /// A mod's module (`mod_seats` builds only): scans for "mod AI" seats.
    ModScan,
}

/// a bot plays only the house `SeatHouse` names; a zero or
/// failed read idles it. The multi-seat scan is only for a build made as
/// a mod's module (`mod_seats`), never for a bot.
pub fn seat_mode(seat_house: i64, mod_seats: bool) -> SeatMode {
    if seat_house > 0 {
        SeatMode::Bot(seat_house)
    } else if mod_seats {
        SeatMode::ModScan
    } else {
        SeatMode::Idle
    }
}

/// our own fire multiplier, percent. A
/// bot seat is not a Brutal computer: it plays [Normal] (lobby bot seats
/// are Normal, the evaluation's `vera` seat has no difficulty bonus), so
/// it takes `normal_pct`; only a mod's module, which plays computer
/// houses, keeps the assumed computer multiplier.
pub fn own_fire_pct(bot: bool, normal_pct: i32, assumed_ai_pct: i32) -> i32 {
    if bot { normal_pct } else { assumed_ai_pct }
}

// ------------------------------------------------------------ Random seeds

/// the widest span a module may ask of the
/// host `random`: `random(0, i32::MAX)` returns 0x80000000
/// for every seed. Every bot draw stays within `0..=SEED_SPAN`.
pub const SEED_SPAN: i32 = 999_999_999;

/// a 64-bit stream seed from two draws `random(0, SEED_SPAN)`
/// (base 10^9: distinct pairs give distinct seeds) for the splitmix64
/// streams of exploration and banter.
pub fn seed64(hi: i32, lo: i32) -> u64 {
    let span = SEED_SPAN as u64 + 1;
    let hi = (hi.clamp(0, SEED_SPAN)) as u64;
    let lo = (lo.clamp(0, SEED_SPAN)) as u64;
    hi * span + lo
}

// ------------------------------------------------------- Per-type stats

pub const TYPE_ROWS: usize = 64;

/// One of our unit (or defense) types: how many we had (first sightings,
/// starting units included), lost (count, value) and killed (count, value
/// of the victims).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct TypeRow {
    pub ty: i64,
    pub built: i32,
    pub lost: i32,
    pub lost_value: i64,
    pub kills: i32,
    pub kill_value: i64,
}

#[derive(Clone, Copy)]
pub struct TypeStats {
    pub rows: [TypeRow; TYPE_ROWS],
    pub len: usize,
    /// Events for types past the table.
    pub other: i32,
}

impl TypeStats {
    pub const EMPTY: Self = Self {
        rows: [TypeRow {
            ty: 0,
            built: 0,
            lost: 0,
            lost_value: 0,
            kills: 0,
            kill_value: 0,
        }; TYPE_ROWS],
        len: 0,
        other: 0,
    };

    fn row(&mut self, ty: i64) -> Option<&mut TypeRow> {
        let at = match self.rows[..self.len].iter().position(|r| r.ty == ty) {
            Some(at) => at,
            None if self.len < TYPE_ROWS => {
                self.rows[self.len].ty = ty;
                self.len += 1;
                self.len - 1
            }
            None => {
                self.other += 1;
                return None;
            }
        };
        Some(&mut self.rows[at])
    }

    pub fn built(&mut self, ty: i64) {
        if let Some(r) = self.row(ty) {
            r.built += 1;
        }
    }

    pub fn lost(&mut self, ty: i64, value: i64) {
        if let Some(r) = self.row(ty) {
            r.lost += 1;
            r.lost_value += value;
        }
    }

    pub fn killed(&mut self, killer_ty: i64, value: i64) {
        if let Some(r) = self.row(killer_ty) {
            r.kills += 1;
            r.kill_value += value;
        }
    }
}

/// What we know of one side of a `Killed` record: the object's owner
/// house, type, and whether it was a building / armed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sighting {
    pub owner: i64,
    pub ty: i64,
    pub building: bool,
    pub armed: bool,
}

/// Who a `Killed` subject or killer was. The engine delivers the record
/// after the kill, when a dead object's `Owner` and `Type` no longer read
/// (r3 smoke: almost no losses counted); the live reading wins when the
/// object still reads, else the last perception sighting by handle.
pub fn identify(live: Option<Sighting>, last: Option<Sighting>) -> Option<Sighting> {
    live.filter(|s| s.owner != 0 && s.ty != 0).or(last)
}

/// One `Killed` record for seat `me`: a loss (the victim's cost) when the
/// victim was ours, buildings only when armed (a lost power plant is not a
/// unit type that did or did not pay off); a kill (the victim's cost) for
/// the killer's type when the killer was ours and the victim was not.
/// Returns false when the victim is unknown.
pub fn account_kill(t: &mut TypeStats, me: i64, victim: Option<Sighting>, killer: Option<Sighting>, victim_cost: i64) -> bool {
    let Some(v) = victim else {
        return false;
    };
    if v.owner == me {
        if !v.building || v.armed {
            t.lost(v.ty, victim_cost);
        }
    } else if let Some(k) = killer.filter(|k| k.owner == me && k.ty != 0) {
        t.killed(k.ty, victim_cost);
    }
    true
}

pub const SEEN: usize = 1024;

/// Handles seen at least once (open addressing; a full table reports
/// nothing new).
#[derive(Clone, Copy)]
pub struct HandleSet {
    pub slots: [i64; SEEN],
    pub len: usize,
}

impl HandleSet {
    pub const EMPTY: Self = Self { slots: [0; SEEN], len: 0 };

    /// Adds `h` (non-zero); true when it was not there before.
    pub fn insert(&mut self, h: i64) -> bool {
        if h == 0 || self.len >= SEEN * 7 / 8 {
            return false;
        }
        let mut at = (h as u64 as usize).wrapping_mul(2654435761) % SEEN;
        loop {
            if self.slots[at] == h {
                return false;
            }
            if self.slots[at] == 0 {
                self.slots[at] = h;
                self.len += 1;
                return true;
            }
            at = (at + 1) % SEEN;
        }
    }
}

// ------------------------------------------------------ Attack estimate

/// Enemy mobile (armed, not building) value in one grid block, at the
/// block's position, with its value-weighted mean `Speed=`.
#[derive(Clone, Copy)]
pub struct Mobile {
    pub x: i64,
    pub y: i64,
    pub value: i64,
    pub speed: i64,
}

impl Mobile {
    pub const EMPTY: Self = Self {
        x: 0,
        y: 0,
        value: 0,
        speed: 0,
    };
}

/// Frames to cover `cells` at `speed`, with the measured movement rate
/// `kspeed` (cells per 1000 frames per point of speed).
pub fn travel_frames(cells: i64, speed: i64, kspeed: i64) -> i64 {
    let per_kframe = (kspeed * speed.max(1)).max(1);
    cells.max(0) * 1000 / per_kframe
}

/// p0/sc-port W1b: the floor square root by the same Newton steps, from
/// a power of two at or above the root instead of from `n` (any start at
/// or above it ends on the floor; ~5 steps here, ~20 from `n`).
fn isqrt(n: i64) -> i64 {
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

/// The enemy mobile value an attack on (`x`, `y`) meets: everything within
/// `radius` and everything that can get there within `window` frames in
/// full, the rest at `reserve_pct`. r2 counted only `radius` in full and
/// all the rest at 33%, while both native AIs send their whole army to a
/// building under attack: 34 of 42 "winnable" attacks retreated.
///
/// p0/sc-port W1b: the same sum without a square root per block: with
/// `pk` the block's cells per 1000 frames, `travel_frames(c) <= window`
/// is `c * 1000 < (window + 1) * pk`, so `c <= ((window + 1) * pk - 1) /
/// 1000`, and `isqrt(d2) - radius <= m` is `d2 < (m + radius + 1)^2`
/// (`mobile_at_ref` is the old form; the tests hold them equal).
pub fn mobile_at(blocks: &[Mobile], x: i64, y: i64, radius: i64, window: i64, kspeed: i64, reserve_pct: i64) -> i64 {
    if window < 0 || radius < 0 {
        return mobile_at_ref(blocks, x, y, radius, window, kspeed, reserve_pct);
    }
    let mut total = 0;
    for b in blocks {
        let (dx, dy) = (b.x - x, b.y - y);
        let d2 = dx * dx + dy * dy;
        if d2 <= radius * radius {
            total += b.value;
            continue;
        }
        let pk = (kspeed * b.speed.max(1)).max(1);
        let reach = ((window + 1) * pk - 1) / 1000 + radius + 1;
        total += if d2 < reach * reach { b.value } else { b.value * reserve_pct / 100 };
    }
    total
}

/// p0/sc-port W1c: `mobile_at` over a fixed set of blocks, asked for many
/// places (the main attack's target search asks once per enemy building;
/// 6-house smoke: 330k operations a frame). Blocks of one `Speed=` share
/// one reach, so the index groups them by speed: a group whose farthest
/// block is within reach adds its whole value, one whose nearest block is
/// out of reach adds its reserve shares (summed per block, so the rounding
/// is the same); only the blocks of the groups between are measured one
/// by one, against the group's reach. The sum is `mobile_at`'s exactly
/// (tests).
pub const MI_MAX: usize = 256;
const MI_SPEEDS: usize = 101;

#[derive(Clone, Copy)]
struct MiGroup {
    from: u16,
    to: u16,
    value: i64,
    reserve: i64,
    speed: i64,
    x0: i64,
    x1: i64,
    y0: i64,
    y1: i64,
}

const MI_GROUP_EMPTY: MiGroup = MiGroup { from: 0, to: 0, value: 0, reserve: 0, speed: 0, x0: 0, x1: 0, y0: 0, y1: 0 };

#[derive(Clone, Copy)]
struct MiBlock {
    x: i64,
    y: i64,
    value: i64,
    reserve: i64,
}

pub struct MobileIndex {
    blocks: [MiBlock; MI_MAX],
    len: usize,
    /// The blocks as given (the fallback reads them).
    given: [Mobile; MI_MAX],
    speeds: [MiGroup; MI_MAX],
    speeds_len: usize,
    all: MiGroup,
    min_speed: i64,
    reserve_pct: i64,
}

fn mi_grow(g: &mut MiGroup, first: bool, x: i64, y: i64, value: i64, reserve: i64) {
    if first {
        (g.x0, g.x1, g.y0, g.y1) = (x, x, y, y);
    }
    g.value += value;
    g.reserve += reserve;
    g.x0 = g.x0.min(x);
    g.x1 = g.x1.max(x);
    g.y0 = g.y0.min(y);
    g.y1 = g.y1.max(y);
}

/// Squared distances from (x, y) to the nearest and farthest corner of
/// `g`'s box.
fn mi_span(g: &MiGroup, x: i64, y: i64) -> (i64, i64) {
    let (nx, ny) = ((g.x0 - x).max(x - g.x1).max(0), (g.y0 - y).max(y - g.y1).max(0));
    let (fx, fy) = ((x - g.x0).max(g.x1 - x), (y - g.y0).max(g.y1 - y));
    (nx * nx + ny * ny, fx * fx + fy * fy)
}

impl MobileIndex {
    pub const EMPTY: Self = Self {
        blocks: [MiBlock { x: 0, y: 0, value: 0, reserve: 0 }; MI_MAX],
        len: 0,
        given: [Mobile::EMPTY; MI_MAX],
        speeds: [MI_GROUP_EMPTY; MI_MAX],
        speeds_len: 0,
        all: MI_GROUP_EMPTY,
        min_speed: 0,
        reserve_pct: 0,
    };

    /// The speed a block's reach is made of (`mobile_at`: at least 1).
    fn speed(b: &Mobile) -> usize {
        b.speed.clamp(1, MI_SPEEDS as i64 - 1) as usize
    }

    /// Indexes `blocks` (at most `MI_MAX`; the rest is ignored) for
    /// `reserve_pct`.
    pub fn build(&mut self, blocks: &[Mobile], reserve_pct: i64) {
        let n = blocks.len().min(MI_MAX);
        self.reserve_pct = reserve_pct;
        self.len = n;
        self.speeds_len = 0;
        self.all = MI_GROUP_EMPTY;
        self.given[..n].copy_from_slice(&blocks[..n]);
        // Speeds above the clamp would need their own reach: the index
        // then reads every block (`at`'s fallback).
        self.min_speed = 0;
        if n == 0 || blocks[..n].iter().any(|b| b.speed >= MI_SPEEDS as i64) {
            return;
        }
        // A counting sort by speed.
        let mut count = [0u16; MI_SPEEDS + 1];
        for b in &blocks[..n] {
            count[Self::speed(b) + 1] += 1;
        }
        for k in 0..MI_SPEEDS {
            count[k + 1] += count[k];
        }
        let mut at = count;
        for b in &blocks[..n] {
            let k = Self::speed(b);
            let reserve = b.value * reserve_pct / 100;
            self.blocks[at[k] as usize] = MiBlock { x: b.x, y: b.y, value: b.value, reserve };
            at[k] += 1;
        }
        for k in 1..MI_SPEEDS {
            let (from, to) = (count[k], count[k + 1]);
            if from == to {
                continue;
            }
            if self.min_speed == 0 {
                self.min_speed = k as i64;
            }
            let mut g = MiGroup { from, to, speed: k as i64, ..MI_GROUP_EMPTY };
            for (i, b) in self.blocks[from as usize..to as usize].iter().enumerate() {
                mi_grow(&mut g, i == 0, b.x, b.y, b.value, b.reserve);
                mi_grow(&mut self.all, self.speeds_len == 0 && i == 0, b.x, b.y, b.value, b.reserve);
            }
            self.speeds[self.speeds_len] = g;
            self.speeds_len += 1;
        }
    }

    /// `mobile_at(blocks, x, y, radius, window, kspeed, reserve_pct)` of the
    /// indexed blocks.
    pub fn at(&self, x: i64, y: i64, radius: i64, window: i64, kspeed: i64) -> i64 {
        if self.len == 0 {
            return 0;
        }
        if window < 0 || radius < 0 || kspeed <= 0 || self.min_speed == 0 {
            return mobile_at(&self.given[..self.len], x, y, radius, window, kspeed, self.reserve_pct);
        }
        // A block counts in full when d2 < reach^2 (`mobile_at`; reach is
        // above radius, so that covers d2 <= radius^2), reach growing with
        // the speed.
        let reach2 = |s: i64| {
            let r = ((window + 1) * (kspeed * s).max(1) - 1) / 1000 + radius + 1;
            r * r
        };
        if mi_span(&self.all, x, y).1 < reach2(self.min_speed) {
            return self.all.value;
        }
        let mut total = 0;
        for g in &self.speeds[..self.speeds_len] {
            let rr = reach2(g.speed);
            let (near, far) = mi_span(g, x, y);
            if far < rr {
                total += g.value;
            } else if near >= rr {
                total += g.reserve;
            } else {
                for b in &self.blocks[g.from as usize..g.to as usize] {
                    let (dx, dy) = (b.x - x, b.y - y);
                    total += if dx * dx + dy * dy < rr { b.value } else { b.reserve };
                }
            }
        }
        total
    }
}

/// `mobile_at` as it was (one square root per block).
pub fn mobile_at_ref(blocks: &[Mobile], x: i64, y: i64, radius: i64, window: i64, kspeed: i64, reserve_pct: i64) -> i64 {
    let mut total = 0;
    for b in blocks {
        let (dx, dy) = (b.x - x, b.y - y);
        let d2 = dx * dx + dy * dy;
        if d2 <= radius * radius {
            total += b.value;
            continue;
        }
        let eta = travel_frames(isqrt(d2) - radius, b.speed, kspeed);
        total += if eta <= window { b.value } else { b.value * reserve_pct / 100 };
    }
    total
}

/// What the launch rule decided.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Launch {
    /// Not ready and nothing to report.
    No,
    /// Full or the clock ran out, but the odds are too low.
    HeldOdds,
    /// The odds or the army size say go, but the army is too small next to
    /// the enemy's whole mobile army.
    HeldForce,
    Wins,
    Full,
    Clock,
}

pub struct LaunchIn {
    pub odds: i64,
    pub need: i64,
    pub count: i32,
    pub min_units: i32,
    pub max_units: i32,
    pub full_min_pct: i64,
    pub clock_due: bool,
    pub pressure_units: i32,
    pub pressure_min_pct: i64,
    /// Our value and the enemy's whole mobile army value.
    pub ours: i64,
    pub enemy_army: i64,
    pub min_force_pct: i64,
}

pub fn launch(i: &LaunchIn) -> Launch {
    let force_ok = i.enemy_army <= 0 || i.ours * 100 >= i.enemy_army * i.min_force_pct;
    let wins = i.odds >= i.need && i.count >= i.min_units;
    let full = i.count >= i.max_units;
    let clock = i.clock_due && i.count >= i.pressure_units;
    let full_go = full && i.odds >= i.full_min_pct;
    let clock_go = clock && i.odds >= i.pressure_min_pct;
    if wins || full_go || clock_go {
        if !force_ok {
            return Launch::HeldForce;
        }
        return if wins {
            Launch::Wins
        } else if full_go {
            Launch::Full
        } else {
            Launch::Clock
        };
    }
    if full || clock { Launch::HeldOdds } else { Launch::No }
}

/// r6 opening-cash policy (user 12-06: early money that buys an army
/// which trades badly and is gone by frame 25k is lost; oracle c20 vs
/// c20m): before `early_frames` an attack launches only on clearly
/// favourable odds (`early_odds_pct`); a full or clock launch, or a win
/// on thinner odds, is held and the army kept.
pub fn early_hold(l: Launch, frame: i32, odds: i64, early_frames: i32, early_odds_pct: i64) -> Launch {
    if frame >= early_frames {
        return l;
    }
    match l {
        Launch::Wins if odds >= early_odds_pct => l,
        Launch::Wins | Launch::Full | Launch::Clock => Launch::HeldOdds,
        other => other,
    }
}

// ---------------------------------------------------------------- Regroup

/// Whether at least `pct` of the ground value of `members` ((x, y, value))
/// stands within `r` cells of the hold point (`hx`, `hy`).
pub fn regrouped(members: &[(i64, i64, i64)], hx: i64, hy: i64, r: i64, pct: i64) -> bool {
    let (mut total, mut near) = (0i64, 0i64);
    for &(x, y, v) in members {
        total += v;
        let (dx, dy) = (x - hx, y - hy);
        if dx * dx + dy * dy <= r * r {
            near += v;
        }
    }
    total == 0 || near * 100 >= total * pct
}

// ---------------------------------------------------------------- Weapons

pub const HIT_GROUND: u8 = 1;
pub const HIT_AIR: u8 = 2;
/// Unknown (rules unreadable): never blocks an order.
pub const HIT_ANY: u8 = HIT_GROUND | HIT_AIR;

/// An ini boolean (`yes`/`true`/`1`, `no`/`false`/`0`; first letter).
pub fn ini_bool(text: &str) -> Option<bool> {
    match text.trim().as_bytes().first()?.to_ascii_lowercase() {
        b'y' | b't' | b'1' => Some(true),
        b'n' | b'f' | b'0' => Some(false),
        _ => None,
    }
}

/// What a projectile can hit from its `AA=` and `AG=` (absent: AA no, AG
/// yes, the rules defaults).
pub fn projectile_hits(aa: Option<bool>, ag: Option<bool>) -> u8 {
    let mut hits = 0;
    if aa.unwrap_or(false) {
        hits |= HIT_AIR;
    }
    if ag.unwrap_or(true) {
        hits |= HIT_GROUND;
    }
    hits
}

/// A type's `hits` from what its weapons can hit (`weapons`, 0 when none
/// was read): no weapon in readable rules hits nothing (0), so an MCV,
/// a chrono miner or an engineer is never taken for a fighter on the
/// ground or in the air; `HIT_ANY` only when the rules could not be read
/// (`!known`) or a weapon's projectile hits neither, so as not to block
/// an order on a guess.
pub fn type_hits(known: bool, armed: bool, weapons: u8) -> u8 {
    if known && !armed {
        0
    } else if weapons == 0 {
        HIT_ANY
    } else {
        weapons
    }
}

pub fn can_hit(hits: u8, target_air: bool) -> bool {
    hits & if target_air { HIT_AIR } else { HIT_GROUND } != 0
}

/// Bit positions are the original focus candidate order. Iterating low
/// bits first preserves the first winner on equal scores.
pub fn focus_mask(hits: u8, ground: u64, air: u64) -> u64 {
    let mut mask = 0;
    if can_hit(hits, false) { mask |= ground; }
    if can_hit(hits, true) { mask |= air; }
    mask
}

#[test]
fn focus_mask_preserves_all_capabilities_and_high_slots() {
    let air = 0xaaaa_aaaa_aaaa_u64;
    let ground = 0x5555_5555_5555_u64;
    for hits in 0..=HIT_ANY {
        let mut mask = focus_mask(hits, ground, air);
        for j in 0..48 {
            if can_hit(hits, j % 2 != 0) {
                assert_eq!(mask.trailing_zeros(), j);
                mask &= mask - 1;
            }
        }
        assert_eq!(mask, 0);
    }
}

// --------------------------------------------------------- Refused orders

pub const REFUSE_KEYS: usize = 24;

/// Refused orders counted by (command, reason, target type); keys past
/// the table's size go to `other`. Zero-initialised (module statics).
#[derive(Clone, Copy)]
pub struct RefuseTable {
    pub keys: [(u8, u8, i64, i32); REFUSE_KEYS],
    pub len: usize,
    pub other: i32,
}

impl RefuseTable {
    pub const EMPTY: Self = Self {
        keys: [(0, 0, 0, 0); REFUSE_KEYS],
        len: 0,
        other: 0,
    };

    pub fn add(&mut self, command: u8, reason: u8, ty: i64) {
        for k in &mut self.keys[..self.len] {
            if k.0 == command && k.1 == reason && k.2 == ty {
                k.3 += 1;
                return;
            }
        }
        if self.len < REFUSE_KEYS {
            self.keys[self.len] = (command, reason, ty, 1);
            self.len += 1;
        } else {
            self.other += 1;
        }
    }

    /// Indices of the `N` most frequent keys, most first (ties: older
    /// first); unused slots are `usize::MAX`.
    pub fn top<const N: usize>(&self) -> [usize; N] {
        let mut out = [usize::MAX; N];
        for i in 0..self.len {
            let c = self.keys[i].3;
            let mut at = N;
            while at > 0 && (out[at - 1] == usize::MAX || self.keys[out[at - 1]].3 < c) {
                at -= 1;
            }
            if at < N {
                for j in (at + 1..N).rev() {
                    out[j] = out[j - 1];
                }
                out[at] = i;
            }
        }
        out
    }
}

// ------------------------------------------------------------- Harvesters

pub const HARV_WATCH: usize = 32;

/// Own harvesters between two senses: one seen before and missing now is
/// lost unless it is still alive (docked in a refinery, in limbo).
#[derive(Clone, Copy)]
pub struct HarvWatch {
    pub handles: [i64; HARV_WATCH],
    pub len: usize,
    pub lost: i32,
}

impl HarvWatch {
    pub const EMPTY: Self = Self {
        handles: [0; HARV_WATCH],
        len: 0,
        lost: 0,
    };

    /// `now`: the harvesters on the map this sense; `alive(h)` asks the
    /// engine about one that is missing.
    pub fn update(&mut self, now: &[i64], mut alive: impl FnMut(i64) -> bool) {
        let mut next = [0i64; HARV_WATCH];
        let mut n = 0;
        for &h in now {
            if n < HARV_WATCH {
                next[n] = h;
                n += 1;
            }
        }
        for &h in &self.handles[..self.len] {
            if now.contains(&h) {
                continue;
            }
            if alive(h) {
                if n < HARV_WATCH {
                    next[n] = h;
                    n += 1;
                }
            } else {
                self.lost += 1;
            }
        }
        self.handles = next;
        self.len = n;
    }
}

// ------------------------------------------------ r4 bug fixes (attack, repair)

/// An engaged attack with none of its live members near its centroid has
/// no fight to judge (r3 sc-vera/XMP08T2-s2: the squad strung out, `ours`
/// read 0, it "routed" and relaunched 12 frames later, 21 times): it
/// regroups instead, and that is no retreat.
pub fn engage_regroups(ours_near: i64, live_members: usize) -> bool {
    ours_near <= 0 && live_members > 0
}

/// Consecutive zero-contact sorties at one target: after `max_streak` the
/// target waits `cooldown` frames and the attack picks another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TargetCooldown {
    pub target: i64,
    pub streak: i32,
    pub until: i32,
}

impl TargetCooldown {
    pub const EMPTY: Self = Self { target: 0, streak: 0, until: 0 };

    /// Notes a finished sortie at `target`; `contact` = it killed or lost
    /// anything. True when the target goes on cooldown now.
    pub fn after_sortie(&mut self, target: i64, contact: bool, frame: i32, max_streak: i32, cooldown: i32) -> bool {
        if target != self.target {
            self.target = target;
            self.streak = 0;
        }
        if contact || target == 0 {
            self.streak = 0;
            return false;
        }
        self.streak += 1;
        if self.streak >= max_streak.max(1) {
            self.streak = 0;
            self.until = frame + cooldown;
            return true;
        }
        false
    }

    pub fn blocked(&self, target: i64, frame: i32) -> bool {
        target != 0 && target == self.target && frame < self.until
    }
}

/// Units whose `Enter` (to the repair depot) was refused because the unit
/// itself was gone or in limbo (`RefuseReason` 1): r3 re-sent it every 90
/// frames, 231-468 refusals a game. They are not sent to `Enter` again
/// for `window` frames.
pub const ENTER_REFUSED: usize = 32;

#[derive(Clone, Copy)]
pub struct EnterRefused {
    pub list: [(i64, i32); ENTER_REFUSED],
    pub next: usize,
}

impl EnterRefused {
    pub const EMPTY: Self = Self { list: [(0, 0); ENTER_REFUSED], next: 0 };

    pub fn add(&mut self, handle: i64, frame: i32) {
        if let Some(e) = self.list.iter_mut().find(|e| e.0 == handle) {
            e.1 = frame;
            return;
        }
        self.list[self.next] = (handle, frame);
        self.next = (self.next + 1) % ENTER_REFUSED;
    }

    pub fn refused(&self, handle: i64, frame: i32, window: i32) -> bool {
        handle != 0 && self.list.iter().any(|&(h, f)| h == handle && frame - f < window)
    }
}

/// Whether a damaged unit goes to the depot (`Enter`) or just home: only
/// vehicles (infantry and fliers are not mended there), with a depot,
/// and not refused lately.
pub fn repair_by_enter(category: i8, depot: bool, refused: bool) -> bool {
    depot && category == 1 && !refused
}

// ------------------------------------------ r4: weapons, passengers, repair

/// The keys that name a type's weapons: Primary/Secondary, and the
/// numbered list of types with `WeaponCount=` (the YR Prism tank `SREF`
/// has only `Weapon1=Comet`, the Gattling cannon only `Weapon1/2`).
/// Ported from squad-tactics 924e47a.
pub const WEAPON_KEYS: [&str; 4] = ["Primary", "Secondary", "Weapon1", "Weapon2"];

/// Whether a section (looked up by `get`) names a weapon.
#[allow(dead_code)]
pub fn section_armed<'a>(get: impl Fn(&str) -> Option<&'a str>) -> bool {
    WEAPON_KEYS.iter().any(|k| {
        get(k).is_some_and(|v| {
            let v = v.split(';').next().unwrap_or("").trim();
            !v.is_empty() && !v.eq_ignore_ascii_case("none")
        })
    })
}

/// `Command::UnloadPassengers` (appendix 8.3).
pub const CMD_UNLOAD: i32 = 16;

/// Own units riding in a transport this tactics pass: they take no order
/// but unloading (exec skips the rest).
pub const CARRIED: usize = 64;

#[derive(Clone, Copy)]
pub struct Carried {
    pub list: [i64; CARRIED],
    pub len: usize,
}

impl Carried {
    pub const EMPTY: Self = Self { list: [0; CARRIED], len: 0 };

    pub fn clear(&mut self) {
        self.len = 0;
    }

    pub fn add(&mut self, handle: i64) {
        if self.len < CARRIED {
            self.list[self.len] = handle;
            self.len += 1;
        }
    }

    /// Whether `command` for `handle` is held back.
    pub fn blocks(&self, handle: i64, command: i32) -> bool {
        command != CMD_UNLOAD && self.list[..self.len].contains(&handle)
    }
}

pub const MEND_PCT: i32 = 75;

/// A new patient must be wounded enough. Finish a trip already in progress.
pub fn jet_patient(hp: i32, underway: bool, attacking: bool, sortie: bool) -> bool {
    hp > 0 && hp < 100 && (underway || hp < MEND_PCT) && !attacking && !sortie
}

pub fn pull_candidate(hp: i32, repair: i32, pull: i32, can_repair: bool, committed: bool) -> bool {
    !committed && hp > 0 && hp < pull && (hp >= repair || !can_repair)
}

/// Patients a medic or a yard gave up on, each until its retry frame.
/// Several slots, so dropping a second stalled unit does not readmit
/// the first before its retry (a single slot was overwritten). A full
/// list replaces the entry that retries soonest.
#[derive(Clone, Copy)]
pub struct Skips {
    slots: [(i64, i32); SKIP_SLOTS],
}

pub const SKIP_SLOTS: usize = 4;
/// Frames a dropped patient stays skipped.
pub const SKIP_FRAMES: i32 = 900;

impl Skips {
    pub const EMPTY: Self = Self { slots: [(0, 0); SKIP_SLOTS] };

    pub fn add(&mut self, h: i64, frame: i32) {
        let retry = frame + SKIP_FRAMES;
        let k = self.slots.iter().position(|s| s.0 == h)
            .or_else(|| self.slots.iter().position(|s| s.0 == 0 || s.1 <= frame))
            .unwrap_or_else(|| (0..SKIP_SLOTS).min_by_key(|&i| (self.slots[i].1, i)).unwrap_or(0));
        self.slots[k] = (h, retry);
    }

    pub fn skipped(&self, h: i64, frame: i32) -> bool {
        h != 0 && self.slots.iter().any(|s| s.0 == h && frame < s.1)
    }
}

/// Shore (ship) patients have 600 frames, land patients 900 (the medic
/// drives up to `REACH` cells first), to show health progress; a
/// stalled one is skipped (`Skips`) while the medic takes another.
#[derive(Clone, Copy)]
pub struct ShoreVisit {
    deadline: i32,
    skips: Skips,
}

pub const SHORE_SPAN: i32 = 600;
pub const LAND_SPAN: i32 = 900;

impl ShoreVisit {
    pub const EMPTY: Self = Self { deadline: 0, skips: Skips::EMPTY };

    pub fn hold_until(frame: i32, cadence: i32) -> i32 {
        // Late tactics can run one frame after the main squad pass.
        frame + cadence.max(3) + 2
    }

    pub fn start(&mut self, frame: i32, span: i32) {
        self.deadline = frame + span;
    }

    pub fn expire(&mut self, patient: i64, frame: i32) -> bool {
        if frame < self.deadline {
            return false;
        }
        self.skips.add(patient, frame);
        true
    }

    pub fn skipped(&self, patient: i64, frame: i32) -> bool {
        self.skips.skipped(patient, frame)
    }

    pub fn accepts(&self, ship: i64, hp: i32, current: bool, frame: i32) -> bool {
        (current || hp < MEND_PCT) && !self.skipped(ship, frame)
    }
}

/// A yard repairs one ship at a time (`NumberOfDocks=1`).
/// The ship at the head of a yard's queue is the one with the Enter
/// order; the rest wait their turn. `order` is the queue, in the order
/// the ships joined; `entered[k]` whether ship k holds the Enter. The
/// head: the ship already entered, else the first that joined.
pub fn yard_head(order: &[(i64, bool)]) -> Option<i64> {
    order.iter().find(|s| s.1).or_else(|| order.first()).map(|s| s.0)
}

/// Frames the head ship has to gain health, from its Enter or its last
/// gain (a trip to the berth and the first paid step fit; a full repair
/// takes about 900 frames of steady gains).
pub const YARD_STALL: i32 = 900;
/// Frames before a head that lost its Enter gets it again.
pub const YARD_REISSUE: i32 = 150;

/// What a yard line does with one of its ships this pass, decided before
/// any order goes out (so a ship dropped this pass gets no Enter first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum YardFate {
    Keep,
    /// Gone (dead): out of the line, nothing to say.
    Gone,
    /// Its turn is over (mended and off the berth, or mended waiting).
    Done,
    /// The yard fell, is off or short of power; `stop`: cancel its Enter.
    Off { stop: bool },
    /// No money to pay the next step; `stop` as above.
    Broke { stop: bool },
    /// No health gained for `YARD_STALL` frames at the berth.
    Stall { stop: bool },
}

/// One ship of a yard line as seen this pass (`since`: frame of its last
/// health gain or its Enter, already updated for this pass's gain).
#[derive(Clone, Copy)]
pub struct YardSeen {
    pub alive: bool,
    pub entered: bool,
    pub docking: bool,
    pub yard_up: bool,
    pub money: i64,
    pub hp: i32,
    pub done_pct: i32,
    pub sent: i32,
    pub since: i32,
    pub frame: i32,
}

pub fn yard_fate(s: &YardSeen) -> YardFate {
    let stop = s.entered && s.docking;
    if !s.alive {
        YardFate::Gone
    } else if !s.yard_up {
        YardFate::Off { stop }
    } else if s.money <= 0 {
        YardFate::Broke { stop }
    } else if s.entered {
        if !s.docking && s.frame - s.sent >= YARD_REISSUE && s.hp >= s.done_pct {
            YardFate::Done
        } else if s.frame - s.since >= YARD_STALL {
            YardFate::Stall { stop: s.docking }
        } else {
            YardFate::Keep
        }
    } else if s.hp >= s.done_pct {
        YardFate::Done
    } else {
        YardFate::Keep
    }
}

/// Whether the head of a line gets an Enter now: not while it is on its
/// way in or docked, else the first time or after `YARD_REISSUE` frames.
pub fn yard_enter(entered: bool, sent: i32, docking: bool, frame: i32) -> bool {
    !docking && (!entered || frame - sent >= YARD_REISSUE)
}

/// One pass for the head: the line is cleared first, then only a kept
/// head may get its Enter.
pub fn yard_head_pass(s: &YardSeen) -> (YardFate, bool) {
    let fate = yard_fate(s);
    (fate, fate == YardFate::Keep && yard_enter(s.entered, s.sent, s.docking, s.frame))
}

/// Whether a yard may service ships: standing, powered on (the
/// building's online latch, which the engine's dock admission tests) and
/// the house not short of power.
pub fn yard_usable(hp: i32, online: bool, low_power: bool) -> bool {
    hp > 0 && online && !low_power
}

/// Where a unit stands in its repair trip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepairStep {
    /// Not on a repair trip.
    None,
    /// On its way or being mended.
    Away,
    Repaired,
    TimedOut,
}

pub fn repair_step(until: i32, hp: i32, frame: i32, done_pct: i32) -> RepairStep {
    if until == 0 {
        RepairStep::None
    } else if hp >= done_pct {
        RepairStep::Repaired
    } else if frame >= until {
        RepairStep::TimedOut
    } else {
        RepairStep::Away
    }
}

/// User rule (r4): a unit back from repair, mended or timed out, returns
/// home into the pool, not straight to the operation it left; units of
/// the home operations (`keep`) stay where they are.
pub fn op_after_repair(op: u8, keep: &[u8], pool: u8) -> u8 {
    if keep.contains(&op) { op } else { pool }
}

// ------------------------------------------ r5: force shares (user 12-06)

/// How much of an enemy unit `dist` cells from our base counts as able to
/// reach it in time: all within `near`, none past `far`, linear between;
/// aircraft count from twice as far (they fly straight and fast).
pub fn reach_weight_pct(dist: i64, near: i64, far: i64, air: bool) -> i64 {
    let (near, far) = if air { (near * 2, far * 2) } else { (near, far) };
    if dist <= near {
        100
    } else if dist >= far || far <= near {
        0
    } else {
        100 * (far - dist) / (far - near)
    }
}

/// The home guard's share of the army (percent), sized by the threat
/// (user 12-06): the enemy value that can reach the base in time times
/// `cover_pct`, less half the static defense, over the army; between
/// `min_pct` and `max_pct`. A small enemy means a small guard.
pub fn home_share_pct(reach_value: i64, defense_value: i64, army: i64, cover_pct: i64, min_pct: i64, max_pct: i64) -> i64 {
    let need = (reach_value * cover_pct / 100 - defense_value / 2).max(0);
    (need * 100 / army.max(1)).clamp(min_pct, max_pct.max(min_pct))
}

/// Overall inferior (user 12-06): the army below `pct` of the strongest
/// enemy's and the economy (base value) behind it too. Then no frontal
/// assault or siege: the main attack holds until the balance turns.
pub fn inferior(own_army: i64, enemy_army: i64, own_base: i64, enemy_base: i64, pct: i64) -> bool {
    own_army * 100 < enemy_army * pct && own_base < enemy_base
}

/// A tactic with a favourable expected exchange runs even under heavy
/// pressure (user 12-06): its record (kill value / loss value over its
/// sorties), with `prior_pct` until it has `min_sorties`, against
/// `need_pct`.
pub fn tactic_pays(kill_value: i64, loss_value: i64, sorties: i32, min_sorties: i32, prior_pct: i64, need_pct: i64) -> bool {
    let ratio = if sorties < min_sorties { prior_pct } else { kill_value * 100 / loss_value.max(1) };
    ratio >= need_pct
}

#[cfg(test)]
mod tests {
    /// W1b: `mobile_at` (no square roots) equals the old form.
    #[test]
    fn mobile_at_matches_ref() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rnd = |m: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % m) as i64
        };
        for _ in 0..200_000 {
            let n = rnd(6) as usize;
            let mut blocks = [Mobile::EMPTY; 6];
            for b in blocks.iter_mut().take(n) {
                *b = Mobile { x: rnd(330), y: rnd(330), value: rnd(5000), speed: rnd(20) };
            }
            let (x, y, r) = (rnd(330), rnd(330), rnd(30));
            let window = rnd(4000) - 2;
            let (kspeed, res) = (rnd(400), rnd(101));
            assert_eq!(
                mobile_at(&blocks[..n], x, y, r, window, kspeed, res),
                mobile_at_ref(&blocks[..n], x, y, r, window, kspeed, res)
            );
        }
    }

    /// W1c: `MobileIndex::at` equals `mobile_at` over the same blocks.
    #[test]
    fn mobile_index_matches_mobile_at() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut rnd = |m: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % m) as i64
        };
        let mut index = MobileIndex::EMPTY;
        for round in 0..3_000 {
            let n = rnd(if round % 10 == 0 { 300 } else { 160 }) as usize;
            let mut blocks = [Mobile::EMPTY; 300];
            let spread = [40, 120, 330, 600][round % 4] as u64;
            for b in blocks.iter_mut().take(n) {
                *b = Mobile { x: rnd(spread) - 8, y: rnd(spread) - 8, value: 1 + rnd(5000), speed: rnd(20) };
            }
            let res = rnd(101);
            index.build(&blocks[..n], res);
            let kept = n.min(MI_MAX);
            for _ in 0..60 {
                let (x, y, r) = (rnd(spread + 20) - 10, rnd(spread + 20) - 10, rnd(30) - 1);
                let window = [rnd(4000) - 2, rnd(300), 450 + rnd(20_000)][rnd(3) as usize];
                let kspeed = [rnd(400) - 1, 5 + rnd(76)][rnd(2) as usize];
                assert_eq!(index.at(x, y, r, window, kspeed), mobile_at(&blocks[..kept], x, y, r, window, kspeed, res));
            }
        }
    }

    use super::*;

    #[test]
    fn launched_attack_keeps_its_units_until_home() {
        // r2 bug: a launched attack in GATHER was released and stolen from.
        assert!(holds_units(M_GATHER, true));
        assert!(holds_units(M_RETREAT, true));
        assert!(holds_units(M_IDLE, true));
        // Unlaunched: only fighting or advancing squads hold.
        assert!(!holds_units(M_IDLE, false));
        assert!(!holds_units(M_GATHER, false));
        assert!(!holds_units(M_RETREAT, false));
        assert!(holds_units(M_ADVANCE, false));
        assert!(holds_units(M_ENGAGE, false));
    }

    #[test]
    fn a_unit_joining_after_launch_is_not_sent_out_alone() {
        let launch = 1000;
        // The squad it had at the launch goes, through every phase out.
        for mode in [M_GATHER, M_ADVANCE, M_ENGAGE, M_RETREAT] {
            assert!(goes_out(mode, 400, launch));
            assert!(goes_out(mode, launch, launch)); // joined in the launch's own pass
            // A reinforcement arriving after the launch stays at the rally.
            assert!(!goes_out(mode, launch + 30, launch));
        }
        // At home nobody is out; after the next launch the waiting
        // reinforcement is part of the new wave.
        assert!(!goes_out(M_IDLE, launch + 30, launch));
        assert!(goes_out(M_GATHER, launch + 30, launch + 900));
    }

    #[test]
    fn waypoints_split_the_march_into_legs() {
        let (a, b) = ((0, 0), (30, 40)); // 50 cells
        assert_eq!(waypoint(a, b, 12, 1), ((7, 9), false));
        assert_eq!(waypoint(a, b, 12, 4), ((28, 38), false));
        assert_eq!(waypoint(a, b, 12, 5), ((30, 40), true));
        assert_eq!(waypoint(a, b, 12, 9), ((30, 40), true));
        // Already there.
        assert_eq!(waypoint(b, b, 12, 1), (b, true));
    }

    #[test]
    fn emergency_steps_up_at_once_and_down_after_dwell_and_calm() {
        let mut s = LevelState { level: 0, since: 0, calm_since: 0 };
        assert!(step_level(&mut s, 2, false, 100, 450, 300));
        assert_eq!(s.level, 2);
        // Calm from 200, but the dwell (450 from 100) is not over yet.
        assert!(!step_level(&mut s, 0, true, 200, 450, 300));
        assert!(!step_level(&mut s, 0, true, 500, 450, 300));
        // A break in the calm restarts it.
        assert!(!step_level(&mut s, 1, false, 520, 450, 300));
        assert!(!step_level(&mut s, 0, true, 540, 450, 300));
        assert!(!step_level(&mut s, 0, true, 830, 450, 300));
        assert!(step_level(&mut s, 0, true, 840, 450, 300));
        assert_eq!(s.level, 1);
        // One level at a time: the next step down waits a new dwell.
        assert!(!step_level(&mut s, 0, true, 1200, 450, 300));
        assert!(step_level(&mut s, 0, true, 1290, 450, 300));
        assert_eq!(s.level, 0);
        // Up again at once, even right after a step down.
        assert!(step_level(&mut s, 3, false, 1291, 450, 300));
        assert_eq!(s.level, 3);
    }

    #[test]
    fn emergency_changes_are_not_capped_per_game() {
        // 100 real waves, each long enough for the cooldown: every wave
        // goes up and comes back down.
        let mut s = LevelState { level: 0, since: 0, calm_since: 0 };
        let mut changes = 0;
        let mut f = 0;
        for _ in 0..100 {
            changes += step_level(&mut s, 1, false, f, 450, 300) as i32;
            f += 1000;
            changes += step_level(&mut s, 0, true, f, 450, 300) as i32;
            f += 400;
            changes += step_level(&mut s, 0, true, f, 450, 300) as i32;
            f += 100;
        }
        assert_eq!(changes, 200);
    }

    #[test]
    fn type_stats_and_seen_handles() {
        let mut t = TypeStats::EMPTY;
        let mut seen = HandleSet::EMPTY;
        for h in [11, 12, 13, 12] {
            if seen.insert(h) {
                t.built(7);
            }
        }
        t.lost(7, 700);
        t.killed(7, 300);
        t.killed(7, 1200);
        t.killed(9, 50);
        assert_eq!(t.rows[0], TypeRow { ty: 7, built: 3, lost: 1, lost_value: 700, kills: 2, kill_value: 1500 });
        assert_eq!(t.rows[1].ty, 9);
        assert!(!seen.insert(0));
        for ty in 100..100 + TYPE_ROWS as i64 {
            t.built(ty);
        }
        assert_eq!(t.len, TYPE_ROWS);
        assert_eq!(t.other, 2);
    }

    #[test]
    fn mobile_enemies_that_arrive_in_time_count_in_full() {
        // kspeed 20, speed 5: 100 cells per 1000 frames, 10 frames a cell.
        let near = Mobile { x: 105, y: 100, value: 1000, speed: 5 };
        let coming = Mobile { x: 150, y: 100, value: 2000, speed: 5 }; // 38 cells out of r=12 -> 380 frames
        let far = Mobile { x: 300, y: 100, value: 3000, speed: 5 }; // 188 cells -> 1880 frames
        let blocks = [near, coming, far];
        assert_eq!(mobile_at(&blocks, 100, 100, 12, 600, 20, 33), 1000 + 2000 + 3000 * 33 / 100);
        // A shorter window leaves the second at the reserve share.
        assert_eq!(mobile_at(&blocks, 100, 100, 12, 300, 20, 33), 1000 + 2000 * 33 / 100 + 3000 * 33 / 100);
        // A long window: the whole army.
        assert_eq!(mobile_at(&blocks, 100, 100, 12, 5000, 20, 33), 6000);
        assert_eq!(mobile_at(&[], 1, 1, 12, 600, 20, 33), 0);
    }

    #[test]
    fn travel_and_sqrt() {
        assert_eq!(travel_frames(100, 5, 20), 1000);
        assert_eq!(travel_frames(-3, 5, 20), 0);
        assert_eq!(isqrt(0), 0);
        assert_eq!(isqrt(99), 9);
        assert_eq!(isqrt(100), 10);
        assert_eq!(isqrt(38 * 38 + 1), 38);
    }

    fn base() -> LaunchIn {
        LaunchIn {
            odds: 200,
            need: 144,
            count: 10,
            min_units: 6,
            max_units: 30,
            full_min_pct: 80,
            clock_due: false,
            pressure_units: 8,
            pressure_min_pct: 70,
            ours: 6000,
            enemy_army: 8000,
            min_force_pct: 60,
        }
    }

    #[test]
    fn launch_needs_odds_and_force() {
        assert_eq!(launch(&base()), Launch::Wins);
        // r2's sc-vera opener: 8 units at odds 295 against an army twice the size.
        let small = LaunchIn { ours: 5125, enemy_army: 10000, ..base() };
        assert_eq!(launch(&small), Launch::HeldForce);
        // Exactly the minimum force ratio goes.
        let edge = LaunchIn { ours: 4800, enemy_army: 8000, ..base() };
        assert_eq!(launch(&edge), Launch::Wins);
        // No enemy army known: the force rule does not block.
        let none = LaunchIn { enemy_army: 0, ..base() };
        assert_eq!(launch(&none), Launch::Wins);
        // Too few units, no clock: nothing.
        let few = LaunchIn { count: 5, ..base() };
        assert_eq!(launch(&few), Launch::No);
    }

    #[test]
    fn full_and_clock_need_their_floors() {
        let full_low = LaunchIn { odds: 50, count: 30, ..base() };
        assert_eq!(launch(&full_low), Launch::HeldOdds);
        let full_ok = LaunchIn { odds: 90, count: 30, ..base() };
        assert_eq!(launch(&full_ok), Launch::Full);
        let clock_ok = LaunchIn { odds: 75, clock_due: true, ..base() };
        assert_eq!(launch(&clock_ok), Launch::Clock);
        let clock_low = LaunchIn { odds: 60, clock_due: true, ..base() };
        assert_eq!(launch(&clock_low), Launch::HeldOdds);
        let clock_weak = LaunchIn { odds: 75, clock_due: true, ours: 1000, ..base() };
        assert_eq!(launch(&clock_weak), Launch::HeldForce);
    }

    #[test]
    fn regroup_counts_value_not_heads() {
        // Two cheap units at the hold point, one expensive tank far away.
        let m = [(10, 10, 300), (11, 10, 300), (40, 10, 2400)];
        assert!(!regrouped(&m, 10, 10, 6, 80));
        let m2 = [(10, 10, 300), (11, 10, 300), (14, 12, 2400)];
        assert!(regrouped(&m2, 10, 10, 6, 80));
        // 80% exactly is enough.
        let m3 = [(10, 10, 800), (40, 40, 200)];
        assert!(regrouped(&m3, 10, 10, 6, 80));
        assert!(regrouped(&[], 0, 0, 6, 80));
    }

    #[test]
    fn weapons() {
        assert_eq!(ini_bool(" yes"), Some(true));
        assert_eq!(ini_bool("True"), Some(true));
        assert_eq!(ini_bool("no ;comment"), Some(false));
        assert_eq!(ini_bool(""), None);
        // Defaults: ground only.
        assert_eq!(projectile_hits(None, None), HIT_GROUND);
        // AA-only projectile (e.g. a flak AA weapon with AG=no).
        let aa_only = projectile_hits(Some(true), Some(false));
        assert!(can_hit(aa_only, true));
        assert!(!can_hit(aa_only, false));
        let both = projectile_hits(Some(true), None);
        assert!(can_hit(both, true) && can_hit(both, false));
        assert!(!can_hit(HIT_GROUND, true));
        assert!(can_hit(HIT_ANY, true));
        assert!(!can_hit(0, false));
        // Unarmed by the rules (MCV): hits nothing, on the ground or in the
        // air. Rules unreadable: anything.
        assert_eq!(type_hits(true, false, 0), 0);
        assert!(!can_hit(type_hits(true, false, 0), false));
        assert!(!can_hit(type_hits(true, false, 0), true));
        assert_eq!(type_hits(false, false, 0), HIT_ANY);
        assert_eq!(type_hits(true, true, HIT_GROUND), HIT_GROUND);
        assert_eq!(type_hits(true, true, 0), HIT_ANY);
    }

    #[test]
    fn refusals_by_key() {
        let mut t = RefuseTable::EMPTY;
        for _ in 0..3 {
            t.add(3, 3, 77);
        }
        t.add(4, 1, 0);
        for _ in 0..5 {
            t.add(3, 1, 12);
        }
        let top = t.top::<2>();
        assert_eq!(t.keys[top[0]], (3, 1, 12, 5));
        assert_eq!(t.keys[top[1]], (3, 3, 77, 3));
        let all = t.top::<4>();
        assert_eq!(all[2], 1);
        assert_eq!(all[3], usize::MAX);
        for k in 0..REFUSE_KEYS as i64 + 2 {
            t.add(0, 0, 1000 + k);
        }
        assert_eq!(t.len, REFUSE_KEYS);
        assert_eq!(t.other, 5);
    }

    #[test]
    fn harvesters_lost_only_when_dead() {
        let mut w = HarvWatch::EMPTY;
        w.update(&[1, 2, 3], |_| unreachable!());
        assert_eq!((w.len, w.lost), (3, 0));
        // 2 docked (alive, off the map), 3 destroyed.
        w.update(&[1], |h| h == 2);
        assert_eq!(w.lost, 1);
        assert_eq!(&w.handles[..w.len], &[1, 2]);
        // 2 back on the map, a new one built.
        w.update(&[1, 2, 4], |_| false);
        assert_eq!(w.lost, 1);
        assert_eq!(w.len, 3);
        // All gone.
        w.update(&[], |_| false);
        assert_eq!(w.lost, 4);
        assert_eq!(w.len, 0);
    }

    #[test]
    fn dead_victims_resolve_from_their_last_sighting() {
        // r3 smoke bug: the victim of a delivered `Killed` record no longer
        // reads, so own losses and kill values came out (almost) zero.
        let tank = Sighting { owner: 5, ty: 7, building: false, armed: true };
        let theirs = Sighting { owner: 9, ty: 8, building: false, armed: true };
        let plant = Sighting { owner: 5, ty: 3, building: true, armed: false };
        let pillbox = Sighting { owner: 5, ty: 4, building: true, armed: true };
        assert_eq!(identify(None, Some(tank)), Some(tank));
        let blank = Sighting { owner: 0, ty: 0, building: false, armed: false };
        assert_eq!(identify(Some(blank), Some(tank)), Some(tank));
        assert_eq!(identify(Some(theirs), Some(tank)), Some(theirs));
        let mut t = TypeStats::EMPTY;
        // Our tank died (gone), killed by them: a loss.
        assert!(account_kill(&mut t, 5, identify(None, Some(tank)), Some(theirs), 900));
        // Our tank killed theirs (gone): a kill worth their cost.
        assert!(account_kill(&mut t, 5, identify(None, Some(theirs)), identify(Some(tank), None), 700));
        // A lost power plant is not counted, a lost pillbox is.
        assert!(account_kill(&mut t, 5, Some(plant), Some(theirs), 800));
        assert!(account_kill(&mut t, 5, Some(pillbox), Some(theirs), 500));
        // Unknown victim: nothing, reported.
        assert!(!account_kill(&mut t, 5, identify(None, None), Some(tank), 100));
        assert_eq!(t.rows[0], TypeRow { ty: 7, built: 0, lost: 1, lost_value: 900, kills: 1, kill_value: 700 });
        assert_eq!(t.rows[1], TypeRow { ty: 4, built: 0, lost: 1, lost_value: 500, kills: 0, kill_value: 0 });
        assert_eq!(t.len, 2);
    }

    #[test]
    fn a_squad_with_nobody_at_its_centroid_regroups_and_does_not_rout() {
        assert!(engage_regroups(0, 5));
        assert!(!engage_regroups(1200, 5));
        assert!(!engage_regroups(0, 0), "no members: the attack is over, not regrouping");
    }

    #[test]
    fn zero_contact_sorties_cool_the_target_down() {
        let mut c = TargetCooldown::EMPTY;
        assert!(!c.after_sortie(77, false, 1000, 2, 6000));
        assert!(!c.blocked(77, 1100));
        assert!(c.after_sortie(77, false, 3000, 2, 6000));
        assert!(c.blocked(77, 3001) && c.blocked(77, 8999) && !c.blocked(77, 9000));
        assert!(!c.blocked(78, 3001), "other targets stay open");
        // Contact resets the streak; another target starts its own.
        let mut c = TargetCooldown::EMPTY;
        assert!(!c.after_sortie(5, false, 0, 2, 6000));
        assert!(!c.after_sortie(5, true, 100, 2, 6000));
        assert!(!c.after_sortie(5, false, 200, 2, 6000));
        assert!(!c.after_sortie(6, false, 300, 2, 6000));
        assert!(!c.blocked(5, 400) && !c.blocked(6, 400));
    }

    #[test]
    fn a_refused_enter_is_not_sent_again() {
        let mut r = EnterRefused::EMPTY;
        r.add(42, 1000);
        assert!(r.refused(42, 1500, 3000));
        assert!(!r.refused(42, 4000, 3000));
        assert!(!r.refused(43, 1500, 3000));
        for h in 100..140 {
            r.add(h, 2000);
        }
        assert!(!r.refused(42, 2100, 3000), "ring overwritten");
        assert!(repair_by_enter(1, true, false));
        assert!(!repair_by_enter(1, true, true), "refused: home instead");
        assert!(!repair_by_enter(0, true, false), "infantry: home");
        assert!(!repair_by_enter(1, false, false));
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
    fn passengers_take_no_orders_but_unload() {
        let mut c = Carried::EMPTY;
        c.add(9);
        assert!(c.blocks(9, 4), "AttackMove");
        assert!(c.blocks(9, 0), "Move");
        assert!(!c.blocks(9, CMD_UNLOAD));
        assert!(!c.blocks(10, 4));
        c.clear();
        assert!(!c.blocks(9, 4));
    }

    #[test]
    fn jet_repair_preserves_strikes_and_finishes_existing_trips() {
        assert!(jet_patient(50, false, false, false));
        assert!(!jet_patient(75, false, false, false));
        assert!(jet_patient(96, true, false, false));
        assert!(!jet_patient(100, true, false, false));
        assert!(!jet_patient(30, false, true, false));
        assert!(!jet_patient(30, false, false, true));
    }

    #[test]
    fn local_pull_respects_repair_and_commitment() {
        assert!(pull_candidate(44, 40, 45, true, false));
        assert!(!pull_candidate(45, 40, 45, false, false));
        assert!(!pull_candidate(39, 40, 45, true, false));
        assert!(pull_candidate(32, 40, 45, false, false));
        assert!(!pull_candidate(44, 40, 45, false, true));
    }

    #[test]
    fn stranded_ship_releases_medic_until_retry() {
        let mut v = ShoreVisit::EMPTY;
        assert!(ShoreVisit::hold_until(30, 45) > 76);
        v.start(30, SHORE_SPAN);
        assert!(!v.expire(7, 629));
        assert!(v.expire(7, 630));
        assert!(!v.accepts(7, 30, false, 1529));
        assert!(v.accepts(8, 30, false, 631));
        assert!(!v.accepts(8, 75, false, 631));
        assert!(v.accepts(8, 80, true, 631));
        assert!(v.accepts(7, 30, false, 1530));
    }

    #[test]
    fn land_patient_expires_after_its_span() {
        let mut v = ShoreVisit::EMPTY;
        v.start(100, LAND_SPAN);
        assert!(!v.expire(5, 999));
        assert!(v.expire(5, 1000));
        assert!(v.skipped(5, 1899));
        assert!(!v.skipped(5, 1900));
    }

    #[test]
    fn skips_keep_several_patients() {
        let mut s = Skips::EMPTY;
        s.add(1, 0);
        s.add(2, 10);
        // A second drop does not readmit the first (old single slot did).
        assert!(s.skipped(1, 20) && s.skipped(2, 20));
        s.add(3, 20);
        s.add(4, 30);
        // Full: the entry that retries soonest (1) makes room.
        s.add(5, 40);
        assert!(!s.skipped(1, 41) && s.skipped(2, 41) && s.skipped(5, 41));
        // The same patient again refreshes its slot.
        s.add(2, 50);
        assert!(s.skipped(2, 50 + SKIP_FRAMES - 1) && !s.skipped(2, 50 + SKIP_FRAMES));
        // Expired slots are reused before live ones.
        s.add(6, 1000);
        assert!(s.skipped(6, 1001) && !s.skipped(2, 1001));
        assert!(!s.skipped(0, 0));
    }

    fn seen() -> YardSeen {
        YardSeen { alive: true, entered: true, docking: false, yard_up: true, money: 500, hp: 40,
            done_pct: 85, sent: 100, since: 100, frame: 100 + YARD_REISSUE }
    }

    #[test]
    fn queued_ship_gets_no_enter_once_money_runs_out() {
        // With money the head that lost its Enter gets it again.
        assert_eq!(yard_head_pass(&seen()), (YardFate::Keep, true));
        // Broke after it joined: out of the line, no Enter; a docked one
        // is stopped.
        let broke = YardSeen { money: 0, ..seen() };
        assert_eq!(yard_head_pass(&broke), (YardFate::Broke { stop: false }, false));
        let docked = YardSeen { money: 0, docking: true, ..seen() };
        assert_eq!(yard_head_pass(&docked), (YardFate::Broke { stop: true }, false));
        // A waiting ship (never entered) is let go too, nothing to stop.
        let waiting = YardSeen { money: 0, entered: false, ..seen() };
        assert_eq!(yard_head_pass(&waiting), (YardFate::Broke { stop: false }, false));
    }

    #[test]
    fn stalled_head_is_cleared_before_any_enter() {
        // Due for a fresh Enter and stalled in the same pass: cleared, no Enter.
        let stalled = YardSeen { since: 100, frame: 100 + YARD_STALL, sent: 100, ..seen() };
        assert!(yard_enter(true, stalled.sent, false, stalled.frame));
        assert_eq!(yard_head_pass(&stalled), (YardFate::Stall { stop: false }, false));
        // Power gone in the same pass: off, no Enter.
        let off = YardSeen { yard_up: false, ..seen() };
        assert_eq!(yard_head_pass(&off), (YardFate::Off { stop: false }, false));
        // Docked and gaining: kept, no Enter (a fresh one took it off).
        let docked = YardSeen { docking: true, ..seen() };
        assert_eq!(yard_head_pass(&docked), (YardFate::Keep, false));
        // Mended and off the berth: done.
        let mended = YardSeen { hp: 100, ..seen() };
        assert_eq!(yard_head_pass(&mended).0, YardFate::Done);
        assert_eq!(yard_head_pass(&YardSeen { alive: false, ..seen() }), (YardFate::Gone, false));
    }

    #[test]
    fn yard_queue_head_and_power() {
        assert_eq!(yard_head(&[]), None);
        assert_eq!(yard_head(&[(4, false), (9, false)]), Some(4));
        assert_eq!(yard_head(&[(4, false), (9, true)]), Some(9));
        assert!(yard_usable(100, true, false));
        assert!(!yard_usable(100, false, false));
        assert!(!yard_usable(100, true, true));
        assert!(!yard_usable(0, true, false));
    }

    #[test]
    fn back_from_repair_into_the_pool() {
        assert_eq!(repair_step(0, 20, 100, 85), RepairStep::None);
        assert_eq!(repair_step(2000, 50, 100, 85), RepairStep::Away);
        assert_eq!(repair_step(2000, 90, 100, 85), RepairStep::Repaired);
        assert_eq!(repair_step(2000, 50, 2000, 85), RepairStep::TimedOut);
        // attack (2) and harass (3) units return to the pool (0); home (1)
        // and emergency (4) keep theirs.
        assert_eq!(op_after_repair(2, &[1, 4], 0), 0);
        assert_eq!(op_after_repair(3, &[1, 4], 0), 0);
        assert_eq!(op_after_repair(1, &[1, 4], 0), 1);
    }

    #[test]
    fn home_guard_sized_by_threat() {
        // Enemy close and far: the far one barely counts.
        assert_eq!(reach_weight_pct(20, 40, 80, false), 100);
        assert_eq!(reach_weight_pct(60, 40, 80, false), 50);
        assert_eq!(reach_weight_pct(90, 40, 80, false), 0);
        assert_eq!(reach_weight_pct(80, 40, 80, true), 100, "aircraft reach from twice as far");
        // A small enemy means a small guard; a big one a big guard.
        let small = home_share_pct(1000, 0, 20000, 100, 5, 60);
        let big = home_share_pct(15000, 0, 20000, 100, 5, 60);
        assert_eq!(small, 5);
        assert_eq!(big, 60);
        assert!(home_share_pct(4000, 0, 20000, 100, 5, 60) > small);
        // Defenses carry part of it.
        assert!(home_share_pct(4000, 4000, 20000, 100, 5, 60) < home_share_pct(4000, 0, 20000, 100, 5, 60));
    }

    #[test]
    fn inferior_holds_the_frontal_assault() {
        assert!(inferior(5000, 15000, 20000, 40000, 70), "army and economy behind");
        assert!(!inferior(5000, 15000, 50000, 40000, 70), "economy ahead: not inferior");
        assert!(!inferior(12000, 15000, 20000, 40000, 70), "army close enough");
    }

    #[test]
    fn positive_exchange_tactics_run_under_pressure() {
        assert!(tactic_pays(0, 0, 0, 3, 120, 100), "prior until it has a record");
        assert!(tactic_pays(3000, 1000, 5, 3, 120, 100));
        assert!(!tactic_pays(1000, 3000, 5, 3, 120, 100));
    }

    #[test]
    fn early_attacks_only_on_clear_odds() {
        assert_eq!(early_hold(Launch::Wins, 9000, 260, 15000, 250), Launch::Wins);
        assert_eq!(early_hold(Launch::Wins, 9000, 200, 15000, 250), Launch::HeldOdds, "wins, but not clearly");
        assert_eq!(early_hold(Launch::Full, 9000, 900, 15000, 250), Launch::HeldOdds, "full army: kept");
        assert_eq!(early_hold(Launch::Clock, 9000, 900, 15000, 250), Launch::HeldOdds, "clock: kept");
        assert_eq!(early_hold(Launch::HeldForce, 9000, 900, 15000, 250), Launch::HeldForce);
        assert_eq!(early_hold(Launch::No, 9000, 900, 15000, 250), Launch::No);
        assert_eq!(early_hold(Launch::Full, 15000, 100, 15000, 250), Launch::Full, "after the early phase");
        assert_eq!(early_hold(Launch::Clock, 20000, 80, 15000, 250), Launch::Clock);
    }
}

#[cfg(test)]
mod hyg_tests {
    use super::*;

    /// the exit thresholds are 20/70/80, with the
    /// corresponding hysteresis edges.
    #[test]
    fn emergency_thresholds_match_design() {
        assert_eq!(EMERGENCY_PCT, [40, 20, 110, 70, 120, 80]);
        let th = EMERGENCY_PCT;
        // Enter edges.
        assert_eq!(emergency_target(0, 39, 0, true, th).0, 0);
        assert_eq!(emergency_target(0, 40, 0, true, th).0, 1);
        assert_eq!(emergency_target(0, 110, 0, true, th).0, 2);
        assert_eq!(emergency_target(0, 0, 120, true, th).0, 3);
        // Exit edges: critical calm under 70, existential under 80.
        assert!(!emergency_target(2, 70, 0, true, th).1);
        assert!(emergency_target(2, 69, 0, true, th).1);
        assert!(!emergency_target(3, 0, 80, true, th).1);
        assert!(emergency_target(3, 0, 79, true, th).1);
        assert!(!emergency_target(1, 20, 0, true, th).1);
        assert!(emergency_target(1, 19, 0, true, th).1);
        // A threat under the minimum: normal and calm.
        assert_eq!(emergency_target(2, 500, 500, false, th), (0, true));
    }

    /// a bot plays its one seat; 0 or a failed read idles it; only a
    /// mod's module scans.
    #[test]
    fn seat_mode_never_scans_in_a_bot() {
        assert_eq!(seat_mode(7, false), SeatMode::Bot(7));
        assert_eq!(seat_mode(0, false), SeatMode::Idle);
        assert_eq!(seat_mode(-1, false), SeatMode::Idle);
        assert_eq!(seat_mode(7, true), SeatMode::Bot(7));
        assert_eq!(seat_mode(0, true), SeatMode::ModScan);
    }

    /// a bot's own multiplier is [Normal]'s, not the assumed Brutal.
    #[test]
    fn own_fire_pct_bot_is_normal() {
        assert_eq!(own_fire_pct(true, 100, 125), 100);
        assert_eq!(own_fire_pct(false, 100, 125), 125);
    }

    /// two narrow draws give distinct seeds (no constant
    /// 0x80000000 pair), and the span is the narrow one.
    #[test]
    fn seed64_is_injective_on_narrow_draws() {
        assert!(SEED_SPAN < i32::MAX);
        assert_eq!(seed64(0, 0), 0);
        assert_eq!(seed64(0, SEED_SPAN), SEED_SPAN as u64);
        assert_eq!(seed64(1, 0), SEED_SPAN as u64 + 1);
        assert_ne!(seed64(3, 5), seed64(5, 3));
        assert_eq!(seed64(SEED_SPAN, SEED_SPAN), 1_000_000_000u64 * 1_000_000_000 - 1);
        // Out-of-span draws clamp (never wrap into another pair's seed).
        assert_eq!(seed64(i32::MAX, -4), seed64(SEED_SPAN, 0));
    }
}

/// Each bit denotes one ring slot. A bucket may contain collisions, so
/// callers still compare the complete key before using an entry.
pub struct UnitSlots([u64; 64]);

impl UnitSlots {
    pub const EMPTY: Self = Self([0; 64]);

    pub fn replace(&mut self, slot: usize, old: i64, new: i64) {
        let bit = 1u64 << slot;
        self.0[old as usize & 63] &= !bit;
        self.0[new as usize & 63] |= bit;
    }

    pub fn candidates(&self, unit: i64) -> impl Iterator<Item = usize> {
        let mut bits = self.0[unit as usize & 63];
        core::iter::from_fn(move || {
            if bits == 0 { return None; }
            let slot = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            Some(slot)
        })
    }
}

/// C-05 and C-10 keep independent histories with the same FIFO policy.
/// Refreshing a deadline in place does not move the eviction cursor.
pub struct UnitDeadlines {
    entries: [(i64, i32); 32],
    next: usize,
    slots: UnitSlots,
}

impl UnitDeadlines {
    pub const EMPTY: Self = Self {
        entries: [(0, 0); 32],
        next: 0,
        slots: UnitSlots::EMPTY,
    };

    pub fn set(&mut self, unit: i64, until: i32) {
        for i in self.slots.candidates(unit) {
            if self.entries[i].0 == unit {
                self.entries[i].1 = until;
                return;
            }
        }
        self.slots.replace(self.next, self.entries[self.next].0, unit);
        self.entries[self.next] = (unit, until);
        self.next = (self.next + 1) % self.entries.len();
    }

    pub fn active(&self, unit: i64, frame: i32) -> bool {
        self.slots.candidates(unit).any(|i| {
            let (handle, until) = self.entries[i];
            handle == unit && frame < until
        })
    }
}

#[test]
fn deadlines_keep_collisions_refresh_and_fifo_expiry() {
    let mut d = UnitDeadlines::EMPTY;
    for i in 0..32 { d.set(1 + i * 64, 100); }
    assert!(!d.active(2049, 10));
    d.set(1, 20);
    assert!(d.active(1, 19));
    assert!(!d.active(1, 20));
    d.set(2, 40);
    assert!(!d.active(1, 19));
    assert!(d.active(2, 39));
    assert!(d.active(65, 99));
    assert!(d.active(1985, 99));
    assert!(!d.active(65, 100));
}

/// An earlier queued command can replace the engine's current lock.
/// A failed read or an out-of-range target cannot establish a lock.
pub fn keep_attack(staged: bool, attacking: bool, current: i64, target: i64, in_range: i64) -> bool {
    !staged && attacking && current != 0 && current == target && in_range > 0
}

#[test]
fn attack_lock_allows_changes_and_restoring_after_a_staged_order() {
    assert!(keep_attack(false, true, 7, 7, 1));
    assert!(!keep_attack(true, true, 7, 7, 1));
    assert!(!keep_attack(false, true, 7, 8, 1));
    assert!(!keep_attack(false, true, 7, 7, 0));
    assert!(!keep_attack(false, false, 7, 7, 1));
    assert!(!keep_attack(false, true, 0, 0, 1));
}

/// Cheap negative filter for the three ground tactics passes. Unknown
/// type references leave the corresponding full check enabled.
pub fn ground_passes(
    units: impl Iterator<Item = (i64, bool)>,
    mirage: Option<i64>,
    chrono: Option<i64>,
) -> (bool, bool, bool) {
    let mut m = mirage.is_none();
    let mut c = chrono.is_none();
    let mut vehicles = false;
    for (ty, ground_vehicle) in units {
        m |= Some(ty) == mirage;
        c |= Some(ty) == chrono;
        vehicles |= ground_vehicle;
        if m && c && vehicles { break; }
    }
    (m, c, vehicles)
}

#[test]
fn ground_passes_preserve_specialists_and_unknown_types() {
    let scan = |rows: &[(i64, bool)]| ground_passes(rows.iter().copied(), Some(1), Some(2));
    assert_eq!(scan(&[(3, false); 100]), (false, false, false));
    assert_eq!(scan(&[(1, true)]), (true, false, true));
    assert_eq!(scan(&[(2, false)]), (false, true, false));
    assert_eq!(scan(&[(3, true)]), (false, false, true));
    assert_eq!(ground_passes(core::iter::empty(), None, None), (true, true, false));
}
