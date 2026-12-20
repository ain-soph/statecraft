//! ft/c-engage: target choice of the engagement lane (FASTTRACK §4e C).
//!
//! Per type, read once from the rules: `Strength=`, `Armor=`, the first
//! weapon's `Damage=`, `ROF=`, `Range=` and its warhead's `Verses=` (and
//! `MindControl=`), `Crusher=`, `CanBeOccupied=`. From them:
//! - C-03: focus fire without overkill: damage already on its way to a
//!   target (members attacking it) is reserved, a shot that finishes a
//!   target scores, a target already covered by more than its remaining
//!   health is left alone, a warhead that does (almost) nothing to the
//!   armor does not shoot it, a mind controller never takes a target
//!   another controller has, and a target at 0 health is already dead.

use vera20k_sdk::Rules;
use vera20k_sdk::prelude::*;

use crate::exec::{COST_STEP, Exec, charge};
use crate::operations::claim;
use crate::params::{parse_int, parse_pct};
use crate::perception::WorldView;
use crate::util::dist2;

const ARMORS: [&str; 11] = ["none", "flak", "plate", "light", "medium", "heavy", "wood", "steel", "concrete", "special_1", "special_2"];

#[derive(Clone, Copy)]
pub struct Stats {
    pub ty: i64,
    pub strength: i32,
    /// Index into `ARMORS` (0 when unknown).
    pub armor: u8,
    pub damage: i32,
    pub rof: i32,
    /// Tenths of a cell.
    pub range10: i32,
    /// Warhead `Verses=` per armor, percent.
    pub verses: [u8; 11],
    pub mind_control: bool,
    pub crusher: bool,
    pub occupiable: bool,
    /// Named types the lane treats specially (`T_*`).
    pub tag: u16,
}

pub const T_DISK: u16 = 1 << 0;
pub const T_ZEP: u16 = 1 << 1;
pub const T_AEGIS: u16 = 1 << 2;
pub const T_MGTK: u16 = 1 << 3;
pub const T_NAPSIS: u16 = 1 << 4;
pub const T_CLEG: u16 = 1 << 5;
pub const T_TANK_BUNKER: u16 = 1 << 6;
pub const T_IFV: u16 = 1 << 7;
pub const T_YARD: u16 = 1 << 8;
pub const T_V3: u16 = 1 << 9;
const TAGS: [(&str, u16); 12] = [
    ("V3", T_V3),
    ("DISK", T_DISK),
    ("ZEP", T_ZEP),
    ("AEGIS", T_AEGIS),
    ("MGTK", T_MGTK),
    ("NAPSIS", T_NAPSIS),
    ("CLEG", T_CLEG),
    ("NATBNK", T_TANK_BUNKER),
    ("FV", T_IFV),
    ("GACNST", T_YARD),
    ("NACNST", T_YARD),
    ("YACNST", T_YARD),
];

impl Stats {
    const EMPTY: Self = Self {
        ty: 0,
        strength: 0,
        armor: 0,
        damage: 0,
        rof: 0,
        range10: 0,
        verses: [100; 11],
        mind_control: false,
        crusher: false,
        occupiable: false,
        tag: 0,
    };
}

const CACHE: usize = 256;
static mut STATS: [Stats; CACHE] = [Stats::EMPTY; CACHE];

/// The cached combat facts of TechnoType `ty`.
pub fn stats(ty: i64) -> Stats {
    if ty == 0 {
        return Stats::EMPTY;
    }
    // SAFETY: single-threaded module; no reference outlives this call.
    let cache = unsafe { &mut *(&raw mut STATS) };
    let mut at = (ty as u64 as usize).wrapping_mul(2654435761) % CACHE;
    for _ in 0..CACHE {
        let slot = &mut cache[at];
        if slot.ty == ty {
            return *slot;
        }
        if slot.ty == 0 {
            crate::exec::charge(crate::exec::COST_GET * 10);
            *slot = read(ty);
            return *slot;
        }
        at = (at + 1) % CACHE;
    }
    read(ty)
}

fn first(text: &str) -> &str {
    text.split(';').next().unwrap_or("").trim()
}

fn yes(text: &str) -> bool {
    let t = first(text);
    t.eq_ignore_ascii_case("yes") || t.eq_ignore_ascii_case("true") || t == "1"
}

fn read(ty: i64) -> Stats {
    let mut buf = [0u8; 32];
    let name = vera20k_sdk::name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut buf).unwrap_or("");
    let mut s = Stats { ty, ..Stats::EMPTY };
    s.tag = TAGS.iter().filter(|t| t.0 == name).map(|t| t.1).fold(0, |a, b| a | b);
    let mut v = [0u8; 64];
    if let Ok(t) = Rules::get(name, "Strength", &mut v) {
        s.strength = parse_int(first(t)).unwrap_or(0);
    }
    let mut v = [0u8; 32];
    if let Ok(t) = Rules::get(name, "Armor", &mut v) {
        let t = first(t);
        s.armor = ARMORS.iter().position(|a| a.eq_ignore_ascii_case(t)).unwrap_or(0) as u8;
    }
    let mut v = [0u8; 16];
    s.crusher = Rules::get(name, "Crusher", &mut v).is_ok_and(yes);
    let mut v = [0u8; 16];
    s.occupiable = Rules::get(name, "CanBeOccupied", &mut v).is_ok_and(yes);
    for key in crate::logic::WEAPON_KEYS {
        let mut w = [0u8; 48];
        let Ok(text) = Rules::get(name, key, &mut w) else { continue };
        let text = first(text);
        if text.is_empty() || text.eq_ignore_ascii_case("none") {
            continue;
        }
        let mut wn = [0u8; 48];
        let len = text.len().min(wn.len());
        wn[..len].copy_from_slice(&text.as_bytes()[..len]);
        let weapon = core::str::from_utf8(&wn[..len]).unwrap_or("");
        let mut v = [0u8; 24];
        s.damage = Rules::get(weapon, "Damage", &mut v).ok().and_then(|t| parse_int(first(t))).unwrap_or(0);
        let mut v = [0u8; 24];
        s.rof = Rules::get(weapon, "ROF", &mut v).ok().and_then(|t| parse_int(first(t))).unwrap_or(0);
        let mut v = [0u8; 24];
        s.range10 = Rules::get(weapon, "Range", &mut v).ok().and_then(|t| parse_pct(first(t))).map_or(0, |h| h / 10);
        let mut h = [0u8; 48];
        if let Ok(wh) = Rules::get(weapon, "Warhead", &mut h) {
            let wh = first(wh);
            let mut whn = [0u8; 48];
            let len = wh.len().min(whn.len());
            whn[..len].copy_from_slice(&wh.as_bytes()[..len]);
            let wh = core::str::from_utf8(&whn[..len]).unwrap_or("");
            let mut v = [0u8; 16];
            s.mind_control = Rules::get(wh, "MindControl", &mut v).is_ok_and(yes);
            let mut v = [0u8; 128];
            if let Ok(t) = Rules::get(wh, "Verses", &mut v) {
                for (k, part) in first(t).split(',').enumerate().take(11) {
                    s.verses[k] = parse_int(part).unwrap_or(100).clamp(0, 255) as u8;
                }
            }
        }
        break;
    }
    s
}

/// Damage of one shot of `shooter` on `target` (its armor).
pub fn shot(shooter: &Stats, target: &Stats) -> i64 {
    shooter.shot_at(target.armor)
}

impl Stats {
    pub fn shot_at(&self, armor: u8) -> i64 {
        i64::from(self.damage.max(0)) * i64::from(self.verses[armor as usize]) / 100
    }
}

/// Health left (absolute) of a target of `ty` at `hp_pct`.
pub fn health(target: &Stats, hp_pct: i32) -> i64 {
    i64::from(target.strength.max(1)) * i64::from(hp_pct.max(0)) / 100
}

/// C-03 counters (the `SC target` status line).
pub struct Counters {
    pub picks: i64,
    pub finishing: i64,
    pub overkill_skipped: i64,
    pub overkill_forced: i64,
    pub armor_skipped: i64,
    pub dead_skipped: i64,
    pub mc_dupes_skipped: i64,
    /// C-04: fighting retreat (covering orders, half swaps), turnarounds
    /// (re-engaged from a retreat), launches held off a repulse.
    pub covers: i64,
    pub cover_swaps: i64,
    pub turnarounds: i64,
    pub repulse_holds: i64,
    /// C-05: low-health pullbacks, and pullbacks skipped to finish a
    /// target.
    pub pullbacks: i64,
    pub pull_kept: i64,
    /// C-06/C-07: anti-air orders, Kirov kites (steps away), saucer
    /// orders and the frame of the first one.
    pub aa_orders: i64,
    pub kites: i64,
    pub disk_orders: i64,
    pub disk_first: i64,
    /// C-07: of `aa_orders`, those to Aegis cruisers.
    pub aegis_orders: i64,
    /// C-08: siege windows judged, buildings given up (repairs kept up).
    pub siege_checks: i64,
    pub siege_given_up: i64,
    /// C-09: garrisoned buildings: attack orders from out of their reach
    /// / from inside it, short-range units kept out, first frame one
    /// turned red (its occupants come out).
    pub ug_out: i64,
    pub ug_in: i64,
    pub ug_kept_out: i64,
    pub ug_red_first: i64,
    /// C-10: Mirage tanks moved off a Psychic Sensor's circle / off
    /// enemy infantry, and their standing shots.
    pub mirage_sensor: i64,
    pub mirage_inf: i64,
    pub mirage_fire: i64,
    /// C-11: Chrono Legionnaire orders, their picks on tank bunkers
    /// (must stay 0), and Legionnaires kept out of IFVs.
    pub cleg_orders: i64,
    pub cleg_bunker: i64,
    pub cleg_ifv_dropped: i64,
    /// C-12: ForceAttackCell orders on a yard's cell, and the last cell.
    pub yard_force: i64,
    pub yard_cell: i64,
    /// C-13: V3 salvos (all fire together), launchers summed over them,
    /// hold passes, spread spots.
    pub v3_salvos: i64,
    pub v3_salvo_size: i64,
    pub v3_holds: i64,
    pub v3_spread: i64,
    /// C-16: crush orders (a tank driven onto infantry).
    pub crush_orders: i64,
    /// C-17: clean-up orders, and stall restarts.
    pub cleanup_orders: i64,
    pub stall_restarts: i64,
}

static mut COUNTERS: Counters = Counters {
    picks: 0,
    finishing: 0,
    overkill_skipped: 0,
    overkill_forced: 0,
    armor_skipped: 0,
    dead_skipped: 0,
    mc_dupes_skipped: 0,
    covers: 0,
    cover_swaps: 0,
    turnarounds: 0,
    repulse_holds: 0,
    pullbacks: 0,
    pull_kept: 0,
    aa_orders: 0,
    kites: 0,
    disk_orders: 0,
    disk_first: -1,
    aegis_orders: 0,
    siege_checks: 0,
    siege_given_up: 0,
    ug_out: 0,
    ug_in: 0,
    ug_kept_out: 0,
    ug_red_first: -1,
    mirage_sensor: 0,
    mirage_inf: 0,
    mirage_fire: 0,
    cleg_orders: 0,
    cleg_bunker: 0,
    cleg_ifv_dropped: 0,
    yard_force: 0,
    yard_cell: 0,
    v3_salvos: 0,
    v3_salvo_size: 0,
    v3_holds: 0,
    v3_spread: 0,
    crush_orders: 0,
    cleanup_orders: 0,
    stall_restarts: 0,
};

pub fn counters() -> &'static mut Counters {
    // SAFETY: single-threaded; no caller holds it across calls.
    unsafe { &mut *(&raw mut COUNTERS) }
}

/// One candidate of a focus-fire pass: what is already on its way to it.
#[derive(Clone, Copy)]
pub struct Cand {
    pub handle: i64,
    pub left: i64,
    pub pending: i64,
    pub armed: bool,
    pub controlled: bool,
}

/// Lower is better; `None`: do not shoot it. `eff`: this shooter's shot on
/// it. A shot that would only add to damage already covering it (more
/// than 125% of its health on the way) is the last resort (`over`).
pub fn key(c: &Cand, eff: i64, value: i64) -> Option<(i64, bool)> {
    if eff <= 0 {
        return None;
    }
    let over = c.pending * 100 >= c.left * 125;
    let need = (c.left - c.pending).max(0);
    let finishes = !over && c.pending + eff >= c.left;
    // Shots still needed after what is on the way, then armed first.
    // C-14 (ra#32): per role from the rules: the shots this shooter's
    // warhead needs on that armor, per 100 credits of the target, so an
    // anti-infantry gun takes infantry, an anti-armor one the tanks, and
    // the more valuable of two equal kills first.
    let shots = (need + eff - 1) / eff;
    let per_value = (shots * 100 / (value / 100).max(1)).min(999);
    let k = if over { 1_000_000 } else { 0 } + if c.armed { 0 } else { 100_000 } + if finishes { 0 } else { 1_000 } + per_value;
    Some((k, over))
}

/// C-14: a shooter's role from its warhead: 0 anti-infantry (`none`
/// armor at least twice `heavy`), 1 anti-armor, 2 anti-air only.
pub fn role(s: &Stats, hits_ground: bool) -> usize {
    if !hits_ground {
        2
    } else if i32::from(s.verses[0]) >= 2 * i32::from(s.verses[5]) {
        0
    } else {
        1
    }
}

/// C-14: picks per shooter role (anti-infantry, anti-armor, anti-air) and
/// target class (infantry, vehicle/ship, air).
static mut ROLE_PICKS: [[i64; 3]; 3] = [[0; 3]; 3];

pub fn note_role_pick(role: usize, target_class: usize) {
    // SAFETY: single-threaded.
    unsafe { (*(&raw mut ROLE_PICKS))[role.min(2)][target_class.min(2)] += 1 };
}

pub fn log(frame: i32) {
    if cfg!(feature = "play") {
        return;
    }
    let c = counters();
    crate::util::Line::new()
        .text("SC target f=")
        .num(i64::from(frame))
        .kv("picks", c.picks)
        .kv("finishing", c.finishing)
        .kv("overkill_skipped", c.overkill_skipped)
        .kv("overkill_forced", c.overkill_forced)
        .kv("armor_skipped", c.armor_skipped)
        .kv("dead_skipped", c.dead_skipped)
        .kv("mc_dupes_skipped", c.mc_dupes_skipped)
        .kv("covers", c.covers)
        .kv("cover_swaps", c.cover_swaps)
        .kv("turnarounds", c.turnarounds)
        .kv("repulse_holds", c.repulse_holds)
        .kv("pullbacks", c.pullbacks)
        .kv("pull_kept", c.pull_kept)
        .log();
    crate::util::Line::new()
        .text("SC target2 f=")
        .num(i64::from(frame))
        .kv("aa_orders", c.aa_orders)
        .kv("kites", c.kites)
        .kv("disk_orders", c.disk_orders)
        .kv("disk_first", c.disk_first)
        .kv("aegis_orders", c.aegis_orders)
        .kv("siege_checks", c.siege_checks)
        .kv("siege_given_up", c.siege_given_up)
        .kv("ug_out", c.ug_out)
        .kv("ug_in", c.ug_in)
        .kv("ug_kept_out", c.ug_kept_out)
        .kv("ug_red_first", c.ug_red_first)
        .log();
    crate::util::Line::new()
        .text("SC target3 f=")
        .num(i64::from(frame))
        .kv("mirage_sensor", c.mirage_sensor)
        .kv("mirage_inf", c.mirage_inf)
        .kv("mirage_fire", c.mirage_fire)
        .kv("cleg_orders", c.cleg_orders)
        .kv("cleg_bunker", c.cleg_bunker)
        .kv("cleg_ifv_dropped", c.cleg_ifv_dropped)
        .kv("yard_force", c.yard_force)
        .text(" yard_cell=")
        .cell(c.yard_cell)
        .kv("v3_salvos", c.v3_salvos)
        .kv("v3_salvo_size", c.v3_salvo_size)
        .kv("v3_holds", c.v3_holds)
        .kv("v3_spread", c.v3_spread)
        .log();
    // SAFETY: single-threaded.
    let r = unsafe { &*(&raw const ROLE_PICKS) };
    crate::util::Line::new()
        .text("SC roles f=")
        .num(i64::from(frame))
        .kv("ai_inf", r[0][0])
        .kv("ai_veh", r[0][1])
        .kv("ai_air", r[0][2])
        .kv("at_inf", r[1][0])
        .kv("at_veh", r[1][1])
        .kv("at_air", r[1][2])
        .kv("aa_only_air", r[2][2])
        .kv("crush", c.crush_orders)
        .kv("cleanup", c.cleanup_orders)
        .kv("stall_restarts", c.stall_restarts)
        .log();
}

// ------------------------------------------------------ C-05 pullbacks

/// C-05: a member under `PULL_PCT` health (and over the repair line,
/// which sends it to the depot instead) with an armed enemy in reach
/// steps `PULL_CELLS` back from it and stays out of the fight for
/// `PULL_FRAMES`, unless its own next shot finishes its target.
pub const PULL_PCT: i32 = 45;
pub const PULL_CELLS: i64 = 4;
pub const PULL_FRAMES: i32 = 90;
static mut PULLED: crate::logic::UnitDeadlines = crate::logic::UnitDeadlines::EMPTY;

/// Whether `h` is stepping back (C-05) at `frame`.
pub fn pulled(h: i64, frame: i32) -> bool {
    // SAFETY: single-threaded, no reference escapes the call.
    unsafe { (&*(&raw const PULLED)).active(h, frame) }
}

pub fn pull(h: i64, frame: i32) {
    // SAFETY: single-threaded, no reference escapes the call.
    unsafe { (&mut *(&raw mut PULLED)).set(h, frame + PULL_FRAMES); }
    counters().pullbacks += 1;
}

/// The cell `cells` away from `threat`, beyond `from`.
pub fn away(from: i64, threat: i64, cells: i64) -> i64 {
    use crate::util::{cell_at, cx, cy};
    let (dx, dy) = (cx(from) - cx(threat), cy(from) - cy(threat));
    let (dx, dy) = if dx == 0 && dy == 0 { (0, 1) } else { (dx, dy) };
    let n = (dx * dx + dy * dy).isqrt().max(1);
    cell_at(cx(from) + dx * cells / n, cy(from) + dy * cells / n)
}

// --------------------------------------------- C-06 / C-07 anti-air pass

/// Whether type `ty` carries tag `t` (cached per type).
pub fn is(ty: i64, t: u16) -> bool {
    stats(ty).tag & t != 0
}

/// A Kirov this close (cells) is overhead: its bombs fall on the unit.
const KIROV_CLOSE: i64 = 2;

/// The engagement lane's pass over every own unit after the operations'
/// tactics (`lib.rs`), once per tactics pass. Its orders go out after
/// theirs, so they win.
///
/// ft/cap2: who of them it may order is `operations::claim`'s rule (the
/// ft/main merge's per-operation list `note_special` is gone): reflexes
/// (C-06, C-09, C-10, C-11, C-16) on the general operations' units, the
/// C-17 clean-up on free units only.
pub fn tactics(world: &WorldView, exec: &mut Exec, frame: i32, ops: &crate::operations::Ops) {
    claim::note(ops);
    if gate!("anti_air", crate::breaker::urgent(100_000)) {
        measured!("anti_air", anti_air(world, exec, frame));
    }
    if gate!("ungarrison", crate::breaker::urgent(100_000)) {
        measured!("ungarrison", ungarrison(world, exec, frame));
    }
    let (has_mirage, has_chrono, has_vehicle) = crate::logic::ground_passes(
        world.own_units().iter().map(|u| (u.ty, !u.air && u.category == Category::Vehicle as i8)),
        TypeRef::techno_type("MGTK").ok().map(|t| t.0),
        TypeRef::techno_type("CLEG").ok().map(|t| t.0),
    );
    charge(2 * crate::exec::COST_GET + COST_STEP * world.own_len as i64);
    if has_mirage && gate!("mirage", crate::breaker::urgent(100_000)) {
        measured!("mirage", mirage(world, exec, frame));
    }
    if has_chrono && gate!("chrono", crate::breaker::urgent(100_000)) {
        measured!("chrono", chrono(world, exec, frame));
    }
    if has_vehicle && gate!("crush", crate::breaker::urgent(100_000)) {
        measured!("crush", crush(world, exec, frame));
    }
    if gate!("cleanup", crate::breaker::admit(100_000)) {
        measured!("cleanup", cleanup(world, exec, frame));
    }
}

/// C-06/C-07: intervene for discs, Kirovs and Aegis. Other AA units
/// keep the engine's automatic fire against ordinary aircraft.
fn anti_air(world: &WorldView, exec: &mut Exec, frame: i32) {
    use crate::perception::MAX_EN;
    let grid = crate::grid_build::get(world);
    let mut fallback = [0u16; MAX_EN];
    let air = if let Some(g) = &grid {
        &g.air_idx[..g.air_n]
    } else {
        let mut n = 0;
        for (i, e) in world.enemy_units().iter().enumerate() {
            if e.air { fallback[n] = i as u16; n += 1; }
        }
        &fallback[..n]
    };
    if air.is_empty() { return; }
    // Bound scratch initialization by roster size, never truncate it.
    match air.len() {
        1..=32 => intercept_air::<32>(world, exec, frame, air),
        33..=128 => intercept_air::<128>(world, exec, frame, air),
        _ => intercept_air::<MAX_EN>(world, exec, frame, air),
    }
}

#[inline(never)]
fn intercept_air<const N: usize>(world: &WorldView, exec: &mut Exec, frame: i32, air: &[u16]) {
    use super::intercept::{Air, DISK, OTHER, ZEP};
    use crate::util::{cx, cy};

    let disk = TypeRef::techno_type("DISK").map_or(0, |t| t.0);
    let zep = TypeRef::techno_type("ZEP").map_or(0, |t| t.0);
    let aegis = TypeRef::techno_type("AEGIS").map_or(0, |t| t.0);
    charge(crate::exec::COST_GET * 3 + COST_STEP * (world.own_len + air.len()) as i64);
    let ships = world.own_units().iter().any(|u| u.ty == aegis && u.hp > 0);
    let special = air.iter().any(|&i| {
        let e = &world.en[i as usize];
        e.hp > 0 && (e.ty == disk || e.ty == zep)
    });
    if !special && !ships { return; }

    let mut map = Air::<N>::EMPTY;
    let mut live = [(0i64, 0usize); N];
    let mut n = 0;
    for &i in air {
        let e = &world.en[i as usize];
        if e.hp <= 0 || e.cell == 0 { continue; }
        let k = if e.ty == disk { DISK } else if e.ty == zep { ZEP } else if ships { OTHER } else { continue };
        map.add(k, cx(e.cell), cy(e.cell), i as usize);
        live[n] = (e.handle, i as usize);
        n += 1;
    }
    if n == 0 { return; }
    let live = &mut live[..n];
    if !live.is_sorted() { live.sort_unstable(); }
    let mut cached_range = (0, 0);
    for (i, u) in world.own_units().iter().enumerate() {
        if i % 8 == 0 && !crate::breaker::urgent(70_000) { return; }
        let ship = u.ty == aegis;
        if (!special && !ship) || u.hp <= 0 || u.carried || u.air || u.support
            || !crate::logic::can_hit(u.hits, true) {
            continue;
        }
        let (x, y) = (cx(u.cell), cy(u.cell));
        // A close bomber is a movement reflex even with a valid lock.
        if let Some(j) = map.find(ZEP, x, y, KIROV_CLOSE) {
            if !u.moving && claim::may_unit(u, claim::REFLEX) {
                counters().kites += 1;
                exec.issue(u.handle, Command::Move, away(u.cell, world.en[j].cell, PULL_CELLS), frame, false);
            }
            continue;
        }
        if u.ty != cached_range.0 {
            cached_range = (u.ty, i64::from(stats(u.ty).range10.max(60) / 10));
        }
        let range = cached_range.1;
        let class = claim::class_at(i, u.handle);
        let reach = range + if class == claim::BUSY { 0 } else { 4 };
        // Validate the engine's actual attack against the current visible
        // air roster. A staged order can replace it in the upcoming flush.
        let locked = if u.mission == Mission::Attack as i8 && !exec.ordered_now(u.handle, frame) {
            let props = [Prop::Mission.0, Prop::Target.0, Prop::TargetInRange.0];
            let mut row = [0i64; 3];
            charge(50 + 10 * props.len() as i64);
            let ok = vera20k_sdk::get_many(&[u.handle], &props, &mut row).is_ok();
            super::intercept::locked_air(live, ok && row[0] == Mission::Attack as i64, row[1], row[2])
                .map(|j| world.en[j].ty)
        } else { None };
        let lock = locked.map(|ty| if ty == disk { DISK } else if ty == zep { ZEP } else { OTHER });
        let Some(j) = super::intercept::select(ship, lock, |k| map.find(k, x, y, reach)) else { continue };
        let a = &world.en[j];
        if !claim::reflex_allowed(class, u.mission) { continue; }
        let c = counters();
        if a.ty == disk {
            c.disk_orders += 1;
            if c.disk_first < 0 { c.disk_first = i64::from(frame); }
        }
        c.aa_orders += 1;
        if ship { c.aegis_orders += 1; }
        exec.issue(u.handle, Command::Attack, a.handle, frame, false);
    }
}

// ------------------------------------------------- C-09 ungarrison

/// C-09: what a garrisoned building reaches (its occupants' rifles with
/// the occupied-building bonus), cells; and the red line (rules
/// `ConditionRed=25%`): there its occupants come out.
const GARRISON_REACH: i64 = 7;
const RED_PCT: i32 = 25;

/// C-09 (item 18, appendix A §2): no warhead kills occupants directly.
/// Near an enemy-held building (`CanBeOccupied`), our units that outrange
/// it (Prism tank, V3, siege chopper...) shoot it down to red, where the
/// occupants come out; the short-range ones keep out of its reach
/// meanwhile. With no outranging unit near, nothing changes.
fn ungarrison(world: &WorldView, exec: &mut Exec, frame: i32) {
    let look = GARRISON_REACH + 8;
    for b in world.enemy_buildings() {
        let bs = stats(b.ty);
        if !bs.occupiable || b.hp <= 0 {
            continue;
        }
        if b.hp < RED_PCT {
            let c = counters();
            if c.ug_red_first < 0 {
                c.ug_red_first = i64::from(frame);
            }
            continue;
        }
        let long = |u: &crate::perception::OwnUnit| i64::from(stats(u.ty).range10) > GARRISON_REACH * 10 + 5;
        let near = |u: &crate::perception::OwnUnit| u.hp > 0 && !u.carried && !u.air && u.hits != 0 && dist2(u.cell, b.cell) <= look * look;
        if !world.own_units().iter().any(|u| near(u) && long(u)) {
            continue;
        }
        for u in world.own_units() {
            if !crate::breaker::urgent(70_000) {
                return;
            }
            // Combat units only (`support`: see the anti-air pass).
            if !near(u) || u.support || !claim::may_unit(u, claim::REFLEX) {
                continue;
            }
            let d2 = dist2(u.cell, b.cell);
            let c = counters();
            if long(u) {
                if d2 > GARRISON_REACH * GARRISON_REACH {
                    c.ug_out += 1;
                } else {
                    c.ug_in += 1;
                }
                exec.issue(u.handle, Command::Attack, b.handle, frame, false);
            } else if d2 <= (GARRISON_REACH + 1) * (GARRISON_REACH + 1) && !pulled(u.handle, frame) {
                c.ug_kept_out += 1;
                let d = d2.isqrt();
                exec.issue(u.handle, Command::Move, away(u.cell, b.cell, GARRISON_REACH + 3 - d), frame, false);
            }
        }
        charge(COST_STEP * 2 * world.own_len as i64);
    }
}

// ------------------------------------------- C-10 Prism + Mirage push

/// C-10: a Psychic Sensor (`NAPSIS`, `SensorsSight=15`) shows a Mirage
/// tank inside its circle; enemy infantry walking into one bumps it.
const SENSOR_CELLS: i64 = 15;
const INFANTRY_CELLS: i64 = 2;
/// C-10: a Mirage stepping out is left alone by the other layers this long
/// (the attack's AttackMove pulled it straight back in: 22-53 of 66
/// samples inside the sensor's circle in the first smoke).
const MIRAGE_HOLD: i32 = 150;

/// C-10 (item 17, appendix A §2): our Mirage tanks keep their disguise:
/// out of every enemy Psychic Sensor's 15 cells (step out past it), off
/// enemy infantry (step 3 cells away), and they fire standing: an enemy
/// in weapon reach gets an explicit Attack (no AttackMove chase). The
/// Prism tanks' stand-off fire is the push lane's (`squad/push.rs`).
fn mirage(world: &WorldView, exec: &mut Exec, frame: i32) {
    if !world.own_units().iter().any(|u| is(u.ty, T_MGTK)) { return; }
    // Reverse chains and explicit roster indices preserve the original tie order.
    use crate::util::{cx, cy};
    let bin = |v: i64| (v >> 4).clamp(0, 31) as usize;
    let mut first = [usize::MAX; 1024];
    let mut next = [0; crate::perception::MAX_EN];
    for (i, e) in world.enemy_units().iter().enumerate().rev() {
        if e.hp <= 0 { continue; }
        let k = bin(cx(e.cell)) + 32 * bin(cy(e.cell));
        next[i] = first[k];
        first[k] = i;
    }
    let mut buildings = [usize::MAX; 1024];
    let mut links = [0; crate::perception::MAX_EN_BLD];
    for (i, b) in world.enemy_buildings().iter().enumerate().rev() {
        if b.defense {
            let k = bin(cx(b.cell)) + 32 * bin(cy(b.cell));
            links[i] = buildings[k];
            buildings[k] = i;
        }
    }
    let mut sensors = [0; crate::perception::MAX_EN_BLD];
    let mut n = 0;
    for b in world.enemy_buildings().iter().filter(|b| is(b.ty, T_NAPSIS)) {
        sensors[n] = b.cell;
        n += 1;
    }
    let mut any = false;
    for (i, u) in world.own_units().iter().enumerate() {
        if i % 8 == 0 && !crate::breaker::urgent(70_000) {
            return;
        }
        if u.hp <= 0 || u.carried || !is(u.ty, T_MGTK) || !claim::may_unit(u, claim::REFLEX) {
            continue;
        }
        any = true;
        let c = counters();
        if let Some(&cell) = sensors[..n].iter().min_by_key(|&&cell| dist2(cell, u.cell)) {
            let d2 = dist2(cell, u.cell);
            if d2 <= SENSOR_CELLS * SENSOR_CELLS {
                c.mirage_sensor += 1;
                exec.issue(u.handle, Command::Move, away(u.cell, cell, SENSOR_CELLS + 2 - d2.isqrt()), frame, true);
                exec.hold(u.handle, frame + MIRAGE_HOLD);
                continue;
            }
            if d2 <= (SENSOR_CELLS + 3) * (SENSOR_CELLS + 3) {
                exec.hold(u.handle, frame + MIRAGE_HOLD);
            }
        }
        let r = i64::from(stats(u.ty).range10.max(50) / 10);
        let span = r.max(INFANTRY_CELLS);
        let (x, y) = (cx(u.cell), cy(u.cell));
        let mut defense = usize::MAX;
        let mut inf = usize::MAX;
        let mut best = (i32::MAX, usize::MAX);
        for by in bin(y - span)..=bin(y + span) {
            for bx in bin(x - span)..=bin(x + span) {
                let mut j = buildings[by * 32 + bx];
                while j < defense {
                    if dist2(world.en_bld[j].cell, u.cell) <= r * r { defense = j; break; }
                    j = links[j];
                }
                let mut k = first[by * 32 + bx];
                while k != usize::MAX {
                    let e = &world.en[k];
                    let d = dist2(e.cell, u.cell);
                    if e.category == Category::Infantry as i8 && d <= INFANTRY_CELLS * INFANTRY_CELLS {
                        inf = inf.min(k);
                    }
                    if !e.air && d <= r * r { best = best.min((e.hp, k)); }
                    k = next[k];
                }
            }
        }
        if let Some(e) = world.enemy_units().get(inf) {
            c.mirage_inf += 1;
            exec.issue(u.handle, Command::Move, away(u.cell, e.cell, 3), frame, true);
            exec.hold(u.handle, frame + MIRAGE_HOLD);
            continue;
        }
        if u.mission == Mission::Attack as i8 {
            continue;
        }
        let target = world.enemy_units().get(best.1).map(|e| e.handle)
            .or_else(|| world.enemy_buildings().get(defense).map(|b| b.handle));
        if let Some(t) = target {
            c.mirage_fire += 1;
            exec.issue(u.handle, Command::Attack, t, frame, false);
        }
    }
    if any {
        charge(COST_STEP * 3 * (world.en_len + world.en_bld_len) as i64);
    }
}

// -------------------------------------------- C-11 Chrono Legionnaire

/// C-11 (H10): a Legionnaire erases its target in `Strength * 10 /
/// Damage` frames (the target frozen meanwhile); not worth past
/// `ERASE_MAX` frames.
const ERASE_MAX: i64 = 450;

/// C-11: each Chrono Legionnaire not already erasing takes the enemy in
/// reach (+3 cells) that erases soonest per credit: value / erase time,
/// never a tank bunker (its tank is not erased, H10), nothing that takes
/// more than `ERASE_MAX` frames. (Into IFVs: `exec` drops the Enter.)
fn chrono(world: &WorldView, exec: &mut Exec, frame: i32) {
    for (i, u) in world.own_units().iter().enumerate() {
        if i % 8 == 0 && !crate::breaker::urgent(70_000) {
            return;
        }
        if u.hp <= 0 || u.carried || !is(u.ty, T_CLEG) || !claim::may_unit(u, claim::REFLEX) {
            continue;
        }
        let us = stats(u.ty);
        if u.mission == Mission::Attack as i8 {
            let t = exec.last_target(u.handle);
            if t != 0 && world.enemy_buildings().iter().any(|b| b.handle == t && is(b.ty, T_TANK_BUNKER)) {
                counters().cleg_bunker += 1;
            } else {
                continue;
            }
        }
        let r = i64::from(us.range10.max(50) / 10) + 3;
        let dmg = i64::from(us.damage.max(1));
        let mut best = (0i64, 0i64);
        let mut consider = |h: i64, ty: i64, cell: i64, hp: i32, value: i64| {
            if dist2(cell, u.cell) > r * r || hp <= 0 || is(ty, T_TANK_BUNKER) {
                return;
            }
            let es = stats(ty);
            let erase = i64::from(es.strength.max(1)) * 10 / dmg;
            if erase > ERASE_MAX {
                return;
            }
            let score = value.max(1) * 1000 / erase.max(1);
            if score > best.0 {
                best = (score, h);
            }
        };
        for e in world.enemy_units() {
            if !e.air && !e.cloaked {
                consider(e.handle, e.ty, e.cell, e.hp, i64::from(e.value));
            }
        }
        for b in world.enemy_buildings() {
            consider(b.handle, b.ty, b.cell, b.hp, i64::from(b.cost));
        }
        if best.1 != 0 {
            counters().cleg_orders += 1;
            exec.issue(u.handle, Command::Attack, best.1, frame, false);
        }
    }
}

// ------------------------------------------------------ C-16 crush

/// C-16 (ra#46): a vehicle with `Crusher=yes` and enemy infantry within
/// `CRUSH_CELLS` drives onto it (a Move to its cell) when no armed enemy
/// vehicle is within `CRUSH_SAFE` cells (it would turn its back to it).
const CRUSH_CELLS: i64 = 2;
const CRUSH_SAFE: i64 = 5;

fn crush(world: &WorldView, exec: &mut Exec, frame: i32) {
    // Preserve the first 24 eligible vehicles and handle order. Only
    // check covering vehicles when there is actually infantry in reach.
    use crate::util::{cx, cy};
    let bin = |v: i64| (v >> 3).clamp(0, 63) as usize;
    let mut first = [usize::MAX; 4096];
    let mut next = [0; crate::perception::MAX_EN];
    let mut any = false;
    for (i, e) in world.enemy_units().iter().enumerate() {
        if e.category == Category::Infantry as i8 && e.hp > 0 {
            let k = bin(cx(e.cell)) + 64 * bin(cy(e.cell));
            next[i] = first[k];
            first[k] = i;
            any = true;
        }
    }
    if !any { return; }
    let mut left = 24;
    for (i, u) in world.own_units().iter().enumerate() {
        if i % 8 == 0 && !crate::breaker::urgent(70_000) {
            return;
        }
        // Combat vehicles only: the MCV and harvesters crush too (`support`:
        // see the anti-air pass).
        if u.hp <= 0 || u.carried || u.air || u.category != Category::Vehicle as i8 || u.support || !stats(u.ty).crusher || !claim::may_unit(u, claim::REFLEX) {
            continue;
        }
        if left == 0 {
            break;
        }
        left -= 1;
        let mut best = (CRUSH_CELLS * CRUSH_CELLS + 1, usize::MAX);
        let (x, y) = (cx(u.cell), cy(u.cell));
        for by in bin(y - CRUSH_CELLS)..=bin(y + CRUSH_CELLS) {
            for bx in bin(x - CRUSH_CELLS)..=bin(x + CRUSH_CELLS) {
                let mut k = first[by * 64 + bx];
                while k != usize::MAX {
                    best = best.min((dist2(world.en[k].cell, u.cell), k));
                    k = next[k];
                }
            }
        }
        if best.0 > CRUSH_CELLS * CRUSH_CELLS { continue; }
        let cell = world.en[best.1].cell;
        if cell != 0 && !world.enemy_units().iter().any(|e| {
            e.category == Category::Vehicle as i8 && e.armed && dist2(e.cell, u.cell) <= CRUSH_SAFE * CRUSH_SAFE
        }) {
            counters().crush_orders += 1;
            exec.issue(u.handle, Command::Move, cell, frame, false);
        }
    }
    charge(COST_STEP * ((24 - left) * world.en_len) as i64);
}

// --------------------------------------------- C-17 end-game clean-up

/// C-17 (ra#29): the enemy has (almost) no armed unit left and at most
/// `CLEANUP_LEFT` objects: every idle armed ground unit of ours hunts the
/// nearest of them (at most 3 on each). Stall timer: no enemy loss for
/// `STALL_FRAMES` while cleaning up re-sends every hunt order (forced).
const CLEANUP_LEFT: usize = 8;
const STALL_FRAMES: i32 = 900;
static mut LAST_KILL: i32 = 0;

fn cleanup(world: &WorldView, exec: &mut Exec, frame: i32) {
    // "Nothing left that fights": the armed enemy (a building's
    // survivors, an engineer's pistol) under a tenth of our army.
    let enemy: i64 = world.enemy_units().iter().filter(|e| e.armed && e.hp > 0).map(|e| i64::from(e.value)).sum();
    let armed = enemy * 10 > world.army_value.max(1);
    let left = world.en_len + world.en_bld_len;
    // SAFETY: single-threaded.
    let last = unsafe { &mut *(&raw mut LAST_KILL) };
    if world.killed_len > 0 || *last == 0 {
        *last = frame;
    }
    if armed || left == 0 || left > CLEANUP_LEFT {
        return;
    }
    let stall = frame - *last >= STALL_FRAMES;
    // Re-sent orders go out forced; a unit's next order only replaces
    // its hunt when it is idle again.
    if stall {
        counters().stall_restarts += 1;
        *last = frame;
    }
    let mut objs = [(0i64, 0i64, 0u8); CLEANUP_LEFT];
    let mut n = 0;
    for e in world.enemy_units() {
        if e.hp > 0 && n < objs.len() && !e.air {
            objs[n] = (e.handle, e.cell, 0);
            n += 1;
        }
    }
    for b in world.enemy_buildings() {
        if b.hp > 0 && n < objs.len() {
            objs[n] = (b.handle, b.cell, 0);
            n += 1;
        }
    }
    for u in world.own_units() {
        // Units on an attack already stay on it (splitting the whole army
        // over three far buildings took 3368 frames, the attack chain
        // 2465): the idle ones hunt, the stall timer re-sends all.
        // Combat units only (`support`: see the anti-air pass).
        // Free units only (`claim::RETASK`): a marching attack, a crew on
        // its way to its IFV keep their orders (M-01, K-01-crew).
        if u.hp <= 0 || u.carried || u.air || u.hits == 0 || u.support || (!stall && (u.mission == Mission::Attack as i8 || u.moving)) || !claim::may_unit(u, claim::RETASK) {
            continue;
        }
        let best = objs[..n].iter().enumerate().filter(|(_, o)| o.2 < 3).min_by_key(|(_, o)| dist2(o.1, u.cell)).map(|(k, _)| k);
        if let Some(k) = best {
            objs[k].2 += 1;
            counters().cleanup_orders += 1;
            exec.issue(u.handle, Command::Attack, objs[k].0, frame, stall);
        }
    }
}
