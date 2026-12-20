//! The squad-tactics layer (DESIGN §7 "分队战术", user notes 12-06): three
//! operations on top of the skeleton's, in their own module so the main
//! tree's operations stay as they are.
//!
//! - `reserve`: "return and pool" — units of an operation that gave its
//!   task up (odds, no safe route, target gone), and units back from
//!   repair, go home and defend; standing groups (snipers, artillery)
//!   re-check their task every `sq_recheck` frames and relaunch, generic
//!   units are released to the pool after `sq_min_hold` and the
//!   allocator merges them into a later wave.
//! - `sniper`: British snipers (in IFVs by default) kill infantry from
//!   outside enemy reach, fall back when chased, resume when the chase
//!   stops.
//! - `push`: long-range artillery (V3, Prism tank; ships later) behind an
//!   escort screen fires from range, steps on once what is in range has
//!   fallen, the escort intercepts, the group retreats when odds turn.
//!
//! All of it reads one cheap full-map danger map (`logic::Danger`): 4-cell
//! blocks x the real reach and value of every enemy unit and defense.
//! Production stays VERA's: these act on whatever snipers, IFVs and
//! artillery it builds.

pub mod air;
pub mod air_logic;
pub mod crew;
pub mod crew_events;
pub mod kinds;
pub mod logic;
pub mod march;
pub mod push;
pub mod reserve;
pub mod sniper;
// ft/c-engage: target choice (C-03 and on).
pub(crate) mod intercept;
pub(crate) mod reflex;
pub mod target;

use vera20k_sdk::prelude::*;
use vera20k_sdk::{Rules, get};

use crate::exec::{COST_STEP, charge};
use crate::logic::HIT_GROUND;
use crate::operations::Ops;
use crate::params::parse_int;
use crate::perception::WorldView;
use crate::strategy::Strategy;
use crate::util::{Line, cx, cy, type_info};
use logic::Danger;

// ------------------------------------------------------------- Params

macro_rules! sq_params {
    ($( $(#[doc = $doc:literal])* $name:ident : $default:expr ),* $(,)?) => {
        #[derive(Clone, Copy)]
        pub struct SqParams { $( $(#[doc = $doc])* pub $name: i32, )* }
        const SQ_DEFAULTS: SqParams = SqParams { $( $name: $default, )* };
        const SQ_NAMES: &[&str] = &[ $( stringify!($name) ),* ];
        impl SqParams {
            fn slot(&mut self, index: usize) -> Option<&mut i32> {
                let mut at = 0usize;
                $( if at == index { return Some(&mut self.$name); } at += 1; )*
                let _ = at;
                None
            }
        }
    };
}

sq_params! {
    /// 0 turns the whole layer off (A/B runs).
    sq_on: 1,
    /// Test scenarios only (0: off): at `sq_seed_frame` each StateCraft
    /// seat gets a kit next to its home post, whatever its production
    /// would build: 1 four IFVs with a sniper each, 2 four V3s and six
    /// Apocalypse tanks, 3 three Prism tanks and six Grizzlies, 4 (on
    /// water near the base) two Dreadnoughts, a carrier, three destroyers
    /// and two Sea Scorpions. Seeded
    /// with the layer on or off alike (paired A/B).
    sq_seed: 0,
    sq_seed_frame: 6000,
    /// Standing groups re-check their task this often (frames).
    sq_recheck: 600,
    /// Reserve units stay home at least this long before release.
    sq_min_hold: 900,
    /// Extra reach of mobile enemies (cells they close meanwhile), and of
    /// aircraft.
    sq_move_margin: 2,
    sq_air_margin: 6,
    /// Kiting: a closing enemy within reach + this chases; calm frames
    /// after a chase before a new spot; flee distance; give the task up
    /// after this long with no spot for any kiter; detour offset.
    sq_chase_margin: 4,
    sq_kite_calm: 90,
    sq_flee_cells: 8,
    sq_kite_abort: 900,
    sq_detour: 14,
    /// Snipers on foot board empty IFVs within this many cells.
    sq_board_cells: 30,
    sq_board_frames: 900,
    /// Push: artillery needed, escort value per artillery value (percent:
    /// wanted, and needed to launch), launch odds against this share of
    /// the enemy army, step length, screen distance ahead of the line,
    /// interception radius, retreat/rout odds, commitment after launch
    /// and steps, stalls before giving up.
    sq_push_min_arty: 2,
    sq_push_escort_pct: 150,
    sq_push_escort_min_pct: 80,
    sq_push_army_pct: 40,
    sq_push_launch_pct: 100,
    sq_push_step: 8,
    sq_push_screen: 4,
    sq_push_intercept: 10,
    sq_push_retreat_pct: 60,
    sq_push_rout_pct: 25,
    sq_push_commit: 450,
    sq_push_stalls: 6,
    /// Prism tanks in the ground push (0: they stay with the skeleton's
    /// army). Off by default: scenario 12-06 (sq-p8, 6 pairs) measured
    /// the Prism push worse than none, 18 kills vs 35: range 10 barely
    /// outranges a Prism tower (8), so the group mostly waits at home.
    sq_push_prism: 0,
    /// The naval lane's escort needed to launch (percent of the fleet's
    /// artillery value).
    sq_naval_escort_min_pct: 30,
    /// The line counts as reached once the artillery stopped this long
    /// after it was set.
    sq_push_settle: 150,
}

static mut SQP: SqParams = SQ_DEFAULTS;

pub fn sp() -> &'static SqParams {
    // SAFETY: written only in `load` at scenario start.
    unsafe { &*(&raw const SQP) }
}

/// `[StateCraft] sq_*=` overrides (scenario start; skipped when
/// `read_rules` is false: a bot keeps the built-in defaults). Returns how
/// many.
pub fn load(read_rules: bool) -> i64 {
    // SAFETY: single-threaded, scenario start.
    let params = unsafe { &mut *(&raw mut SQP) };
    let mut n = 0;
    for (i, name) in SQ_NAMES.iter().enumerate().filter(|_| read_rules) {
        let mut buf = [0u8; 24];
        if let Ok(text) = Rules::get("StateCraft", name, &mut buf) {
            if let (Some(v), Some(slot)) = (parse_int(text), params.slot(i)) {
                *slot = v;
                n += 1;
            }
        }
    }
    sniper::resolve_types();
    push::resolve_rockets();
    air::resolve_types();
    crew::resolve_types();
    crew_events::install();
    for name in ["V3", "DRED", "CARRIER"] {
        if let Ok(t) = TypeRef::techno_type(name) {
            let _ = Trigger::on(Event::EXPERIENCE_GAINED).bind(t).enqueue(KEY_EXP).done();
        }
    }
    n
}

// ------------------------------------------------------- Per-seat state

pub const MAX_SEATS: usize = 8;

pub struct SeatSq {
    pub seeded: bool,
    pub kite: sniper::State,
    pub push: push::State,
    pub naval: push::State,
    pub res: reserve::State,
    /// ft/k-crew: IFV crews.
    pub crew: crew::State,
}

impl SeatSq {
    const EMPTY: Self = Self {
        seeded: false,
        kite: sniper::State::EMPTY,
        push: push::State::EMPTY,
        naval: push::State::NAVAL,
        res: reserve::State::EMPTY,
        crew: crew::State::EMPTY,
    };
}

static mut SQ: [SeatSq; MAX_SEATS] = [SeatSq::EMPTY; MAX_SEATS];

pub fn seat(s: usize) -> &'static mut SeatSq {
    // SAFETY: single-threaded; callers do not keep it across calls.
    unsafe { &mut (*(&raw mut SQ))[s.min(MAX_SEATS - 1)] }
}

// ------------------------------------------------------------ Danger map

static mut DANGER: Danger = Danger::EMPTY;
static mut DANGER_FRAME: i32 = -1;
static mut DANGER_SEAT: usize = usize::MAX;

/// p0/sc-port W1b: the danger map built ahead, on the seat's free frames
/// after its perception (`prebuild`), in parts. Every input of `danger()`
/// (enemy units, defenses, their houses' fire, kinds, params) comes from
/// the perception pass, which only phase 0 rewrites, so a map built from
/// the same pass is the map `danger()` would build at any later frame of
/// that cycle: `danger()` copies it in instead of building one (W1b op
/// peak: one build was up to ~300k operations).
struct Pre {
    map: Danger,
    /// The seat + 1 and `world.frame` + 1 (the perception pass) it was
    /// built from; 0 none (all-zero statics cost no wasm data).
    seat: usize,
    epoch: i32,
    /// Next enemy unit to stamp, once part 0 ran.
    next: usize,
    complete: bool,
    /// Blocks touched, for the meter charge `danger()` makes.
    touched: i64,
}

static mut PRE: Pre = Pre { map: Danger::EMPTY, seat: 0, epoch: 0, next: 0, complete: false, touched: 0 };

static mut GRID_FIXED: logic::fixed::FixedLayer = logic::fixed::FixedLayer::EMPTY;

pub(crate) fn reset_fixed() {
    // SAFETY: single-threaded scenario initialization.
    unsafe { (&mut *(&raw mut GRID_FIXED)).invalidate(); }
}

type Site = (i64, i64, i64, i64);
const SITES: usize = crate::perception::MAX_EN_BLD;

/// Only PRE uses this cache. Publish a new list after all deltas succeed.
/// A saturated sum cannot be undone, so rebuild it on the next pass.
struct Fixed {
    valid: bool,
    n: usize,
    old: [Site; SITES],
    count: [i64; SITES],
}

static mut FIXED: Fixed = Fixed { valid: false, n: 0, old: [(0, 0, 0, 0); SITES], count: [0; SITES] };

fn update_fixed(d: &mut Danger, world: &WorldView) -> Option<i64> {
    // SAFETY: only called inside the single-threaded prebuild step.
    let cache = unsafe { &mut *(&raw mut FIXED) };
    // The two writers share PRE.fixed. Switching sources invalidates
    // the other writer's baseline, even if this update later yields.
    let layer = unsafe { &mut *(&raw mut GRID_FIXED) };
    if let Some(g) = crate::grid_build::get(world) {
        cache.valid = false;
        return layer.update(d, &g, || crate::breaker::admit(40_000));
    }
    layer.invalidate();
    if !cache.valid || d.bound[1] > i64::from(i32::MAX) {
        cache.n = 0;
        d.fixed.fill(0);
        d.bound[1] = 0;
    }
    cache.valid = false;
    let mut heads = [0u16; 512];
    let mut next = [0u16; SITES];
    let hash = |site: Site| ((site.0 * 37 + site.1) & 511) as usize;
    for i in 0..cache.n {
        let slot = hash(cache.old[i]);
        next[i] = heads[slot];
        heads[slot] = (i + 1) as u16;
    }
    let mut sites = [(0, 0, 0, 0); SITES];
    let mut counts = [0i64; SITES];
    let mut used = [false; SITES];
    let mut n = 0;
    for b in world.enemy_buildings() {
        if !b.defense {
            continue;
        }
        if !crate::breaker::admit(40_000) {
            return None;
        }
        let ground = type_info(b.ty).hits & HIT_GROUND != 0;
        let Some(reach) = logic::ground_reach(true, ground, kinds::kind(b.ty).reach(6)) else { continue };
        let fire = i64::from(world.enemies[b.owner as usize].fire_pct);
        let value = i64::from(b.cost) * i64::from(b.hp) / 100 * fire / 100;
        let site = (cx(b.cell), cy(b.cell), reach, value);
        sites[n] = site;
        let mut link = heads[hash(site)];
        while link != 0 {
            let i = usize::from(link - 1);
            if !used[i] && cache.old[i] == site {
                used[i] = true;
                counts[n] = cache.count[i];
                break;
            }
            link = next[i];
        }
        n += 1;
    }
    // Subtract before adding to avoid transient saturation.
    for i in 0..cache.n {
        if !used[i] {
            if !crate::breaker::admit(40_000) {
                return None;
            }
            let (x, y, r, v) = cache.old[i];
            d.stamp_weight(x, y, r, -logic::weight(v), true);
        }
    }
    let mut touched = 0;
    for i in 0..n {
        if counts[i] == 0 {
            if !crate::breaker::admit(40_000) {
                return None;
            }
            let (x, y, r, v) = sites[i];
            counts[i] = d.stamp(x, y, r, v, true);
        }
        touched += counts[i];
    }
    d.defs_n = n.min(logic::MAX_DEFS);
    d.defs[..d.defs_n].copy_from_slice(&sites[..d.defs_n]);
    // Publish the same ordered sites for cached and newly stamped defenses.
    d.def_index = crate::shared_grid::MapIndex::EMPTY;
    d.def_index.linear = crate::grid_build::get(world).is_none();
    for (i, &(x, y, reach, _)) in sites[..d.defs_n].iter().enumerate() {
        d.def_index.add(i, x, y, reach);
    }
    cache.old[..n].copy_from_slice(&sites[..n]);
    cache.count[..n].copy_from_slice(&counts[..n]);
    cache.n = n;
    cache.valid = true;
    Some(touched)
}

/// Coalesce identical footprints only. Even within a block, different
/// offsets can change the first and last block reached on each row.
fn stamp_enemies(d: &mut Danger, world: &WorldView, from: usize, to: usize, last: bool) -> Option<i64> {
    let mut slots = [0u16; 512];
    let mut batch = [(0i64, 0i64, 0i32, 0i64); crate::perception::MAX_EN];
    let mut len = 0;
    let p = sp();
    let mut touched = 0;
    let grid = crate::grid_build::get(world);
    for (j, u) in world.enemy_units()[from..to].iter().enumerate() {
        if !crate::breaker::admit(40_000) {
            return None;
        }
        if !u.armed || u.hits & HIT_GROUND == 0 {
            continue;
        }
        let k = kinds::kind(u.ty);
        let margin = if u.air { p.sq_air_margin } else { p.sq_move_margin };
        let reach = grid.as_ref().map_or_else(|| k.reach(5), |g| i64::from(g.en.reach5[from + j])) + i64::from(margin);
        let slot = ((cx(u.cell) / logic::DB * 37 + cy(u.cell) / logic::DB) & 511) as usize;
        let weight = logic::weight(i64::from(u.value));
        if slots[slot] != 0 {
            let prev = &mut batch[usize::from(slots[slot] - 1)];
            if prev.0 == u.cell && prev.1 == reach {
                if let Some(sum) = prev.2.checked_add(weight) {
                    prev.2 = sum;
                    prev.3 += 1;
                    continue;
                }
            }
        }
        batch[len] = (u.cell, reach, weight, 1);
        len += 1;
        slots[slot] = len as u16;
    }
    for &(cell, reach, weight, count) in &batch[..len] {
        if !crate::breaker::admit(40_000) {
            return None;
        }
        touched += count * d.stamp_weight(cx(cell), cy(cell), reach, weight, false);
    }
    prof!("d.units");
    if !last {
        return Some(touched);
    }
    d.def_index.linear = grid.is_none();
    for (j, b) in world.enemy_buildings().iter().enumerate() {
        if !crate::breaker::admit(40_000) {
            return None;
        }
        if let Some(g) = &grid {
            kinds::kind(b.ty);
            if g.def_rank[j] != 0 {
                touched += d.add_defense(g.bld.x[j].into(), g.bld.y[j].into(), i64::from(g.bld.reach6[j]) + 1, g.bld.value[j]);
            }
            continue;
        }
        let ground = type_info(b.ty).hits & HIT_GROUND != 0;
        let Some(reach) = logic::ground_reach(b.defense, ground, kinds::kind(b.ty).reach(6)) else {
            continue;
        };
        let fire = i64::from(world.enemies[b.owner as usize].fire_pct);
        let value = i64::from(b.cost) * i64::from(b.hp) / 100 * fire / 100;
        touched += d.add_defense(cx(b.cell), cy(b.cell), reach, value);
    }
    Some(touched)
}

/// The meter charge of one build (unchanged from the build in one go).
fn danger_charge(world: &WorldView, touched: i64) -> i64 {
    COST_STEP * (logic::DW * logic::DW / 2) as i64 + COST_STEP * 2 * touched + COST_STEP * (world.en_len + world.en_bld_len) as i64
}

/// p0/sc-port W1b: one part of the ahead-of-time danger map of seat `s`
/// from this cycle's perception pass. Part 0 clears it and stamps the first
/// half of the enemy units; part 1 the rest and the defenses. Charges the
/// module meter nothing: it decides nothing (the meter charge goes where
/// the map is used, as before).
pub fn prebuild(world: &WorldView, s: usize, part: u8) {
    // SAFETY: single-threaded scratch.
    let pre = unsafe { &mut *(&raw mut PRE) };
    let n = world.en_len;
    if part == 0 {
        pre.map.mobile.fill(0);
        pre.map.bound[0] = 0;
        pre.seat = s + 1;
        pre.epoch = world.frame + 1;
        pre.complete = false;
        let Some(touched) = stamp_enemies(&mut pre.map, world, 0, n / 2, false) else {
            pre.seat = 0;
            return;
        };
        pre.touched = touched;
        pre.next = n / 2;
    } else if pre.seat == s + 1 && pre.epoch == world.frame + 1 && !pre.complete {
        let Some(touched) = stamp_enemies(&mut pre.map, world, pre.next.min(n), n, false)
            .and_then(|mobile| update_fixed(&mut pre.map, world).map(|fixed| mobile + fixed))
        else {
            pre.seat = 0;
            return;
        };
        pre.touched += touched;
        pre.complete = true;
    }
}

/// The danger map of seat `s` at `frame`, built at most once per seat and
/// frame: every armed enemy unit that can hit the ground (reach = weapon
/// range + what it closes meanwhile) and every defense. W1b: copied from
/// the map built ahead when that one is from the same perception pass.
pub fn danger(world: &WorldView, s: usize, frame: i32) -> &'static Danger {
    // SAFETY: single-threaded scratch, rebuilt per (seat, frame).
    let d = unsafe { &mut *(&raw mut DANGER) };
    let fresh = unsafe { DANGER_FRAME == frame && DANGER_SEAT == s };
    if fresh {
        return d;
    }
    let pre = unsafe { &*(&raw const PRE) };
    let ready = pre.complete && pre.seat == s + 1 && pre.epoch == world.frame + 1;
    if crate::breaker::wait_for_page(crate::breaker::active(), ready) {
        return d; // keep the timestamp of the last complete map
    }
    unsafe {
        DANGER_FRAME = frame;
        DANGER_SEAT = s;
    }
    if ready {
        d.fixed.copy_from_slice(&pre.map.fixed);
        d.mobile.copy_from_slice(&pre.map.mobile);
        d.defs = pre.map.defs;
        d.defs_n = pre.map.defs_n;
        d.def_index = pre.map.def_index;
        d.bound = pre.map.bound;
        charge(danger_charge(world, pre.touched));
        return d;
    }
    d.clear();
    let touched = stamp_enemies(d, world, 0, world.en_len, true).unwrap_or_default();
    charge(danger_charge(world, touched));
    d
}

/// Seat `s`'s danger map when one was built within `max_age` frames
/// (r6-fix: Production reuses the squad's or its own slow step's map
/// instead of building one more in its think, the budget peak).
pub fn danger_recent(s: usize, frame: i32, max_age: i32) -> Option<&'static Danger> {
    // SAFETY: single-threaded scratch.
    unsafe {
        let at = DANGER_FRAME;
        (DANGER_SEAT == s && at >= 0 && at <= frame && frame - at <= max_age).then(|| &*(&raw const DANGER))
    }
}

pub fn xy(cell: i64) -> (i64, i64) {
    (cx(cell), cy(cell))
}

pub fn cell(p: (i64, i64)) -> i64 {
    crate::util::cell_at(p.0, p.1)
}

// --------------------------------------------------------------- Hooks

/// Operations phase, after the skeleton's plan: the reserve's pass, then
/// the sniper and push operations' claims and launch/abort decisions.
pub fn plan(s: usize, ops: &mut Ops, world: &WorldView, strat: &Strategy, frame: i32) {
    if crate::breaker::admit(120_000) {
        seed(s, ops, world, frame);
    }
    if sp().sq_on == 0 || world.home == 0 {
        return;
    }
    prof!("p6.seed");
    if crate::breaker::admit(120_000) {
        reserve::observe_aborts(s, ops, world, frame);
    }
    if crate::breaker::admit(120_000) {
        crew::census(s, ops, world);
    }
    if crate::breaker::admit(120_000) {
        sniper::plan(s, ops, world, frame);
    }
    prof!("p6.sniper");
    if crate::breaker::admit(120_000) {
        crew::plan(s, ops, world, frame);
    }
    if crate::breaker::admit(120_000) {
        push::plan(s, false, ops, world, frame);
    }
    if crate::breaker::admit(120_000) {
        push::plan(s, true, ops, world, frame);
    }
    prof!("p6.push");
    if crate::breaker::admit(120_000) {
        reserve::plan(s, ops, world, strat, frame);
    }
    if !crate::breaker::dense() && crate::breaker::admit(180_000) {
        air::plan(s, ops, world, frame);
    }
}

/// Operations phase, before the allocation: specialists the layer owns
/// (artillery) leave the pool before the bids hand them to the main
/// attack.
pub fn claim(s: usize, ops: &mut Ops, world: &WorldView, frame: i32) {
    if sp().sq_on == 0 || world.home == 0 {
        return;
    }
    push::claim_arty(s, false, ops, world, frame);
    push::claim_arty(s, true, ops, world, frame);
    air::claim(s, ops, world, frame);
}

/// Tactics pass, after the skeleton's.
pub fn tactics(s: usize, ops: &mut Ops, world: &WorldView, strat: &mut Strategy, exec: &mut crate::exec::Exec, frame: i32) {
    if sp().sq_on == 0 || world.home == 0 {
        return;
    }
    if crate::breaker::admit(120_000) {
        reserve::tactics(ops, world, strat, exec, frame);
    }
    if crate::breaker::urgent(120_000) {
        sniper::tactics(s, ops, world, exec, frame);
    }
    if crate::breaker::admit(120_000) {
        crew::tactics(s, ops, world, exec, frame);
    }
    if crate::breaker::admit(120_000) {
        push::tactics(s, false, ops, world, exec, frame);
    }
    if crate::breaker::admit(120_000) {
        push::tactics(s, true, ops, world, exec, frame);
    }
    if crate::breaker::admit(180_000) {
        air::tactics(s, ops, world, exec, frame);
    }
}

/// The push lane (ground or naval) whose artillery `h` is.
fn arty_lane(q: &mut SeatSq, h: i64) -> Option<&mut push::State> {
    if q.push.has_arty(h) {
        Some(&mut q.push)
    } else if q.naval.has_arty(h) {
        Some(&mut q.naval)
    } else {
        None
    }
}

/// `Fire` of a watched type (snipers, IFVs, artillery): a shot for the
/// seat whose kiter or artillery fired.
pub fn on_fire(r: &EventRecord) {
    for s in 0..MAX_SEATS {
        let q = seat(s);
        if q.kite.has(r.subject) {
            q.kite.shots += 1;
            return;
        }
        if let Some(l) = arty_lane(q, r.subject) {
            l.shots += 1;
            return;
        }
    }
}

/// Kills of spawner artillery (V3, Dreadnought, carrier): the `Killed`
/// event names the rocket or hornet as the killer; the launcher's own
/// `ExperienceGained` (a missile pays its launcher, record_kill branch 3)
/// names the victim. Raised just before the victim's `Killed`, which adds
/// the value.
static mut SPAWN_KILLS: logic::SpawnKills = logic::SpawnKills::EMPTY;
pub const KEY_EXP: i32 = 42;

/// Every seat's spawner-artillery kills, layer on or off (the A/B
/// baseline: the skeleton's per-type table credits the rocket's type):
/// (house, kills, kill value).
static mut ARTY_KILLS: [(i64, i64, i64); MAX_SEATS] = [(0, 0, 0); MAX_SEATS];

static mut HOUSE_KILLS: logic::SpawnKills = logic::SpawnKills::EMPTY;

fn arty_rows() -> &'static mut [(i64, i64, i64); MAX_SEATS] {
    // SAFETY: single-threaded.
    unsafe { &mut *(&raw mut ARTY_KILLS) }
}

/// The row of `house` (taken on first use).
fn arty_row(house: i64) -> Option<usize> {
    let rows = arty_rows();
    let k = rows.iter().position(|r| r.0 == house).or_else(|| rows.iter().position(|r| r.0 == 0))?;
    rows[k].0 = house;
    Some(k)
}

/// Victim -> launcher of the rocket that is killing it (V3, Dreadnought,
/// carrier; `on_exp`), for the skeleton's per-type table (r5 merge: r4
/// credited the kills to the rocket's type).
static mut LAUNCHER: [(i64, i64); 16] = [(0, 0); 16];
static mut LAUNCHER_AT: usize = 0;

/// The launcher whose rocket killed `victim`, if `on_exp` saw it (once).
pub fn launcher_of(victim: i64) -> Option<i64> {
    if victim == 0 {
        return None;
    }
    // SAFETY: single-threaded event delivery.
    let ring = unsafe { &mut *(&raw mut LAUNCHER) };
    let e = ring.iter_mut().find(|e| e.0 == victim)?;
    e.0 = 0;
    Some(e.1)
}

pub fn on_exp(r: &EventRecord) {
    if r.other == 0 {
        return;
    }
    // SAFETY: single-threaded event delivery.
    unsafe {
        let at = LAUNCHER_AT;
        (*(&raw mut LAUNCHER))[at] = (r.other, r.subject);
        LAUNCHER_AT = (at + 1) % 16;
    }
    if let Some(k) = get(Techno(r.subject), Prop::Owner).ok().and_then(arty_row) {
        arty_rows()[k].1 += 1;
        // SAFETY: single-threaded event delivery.
        unsafe { (*(&raw mut HOUSE_KILLS)).note(r.other, k) };
    }
    for s in 0..MAX_SEATS {
        let q = seat(s);
        if let Some(l) = arty_lane(q, r.subject) {
            l.kills += 1;
            let lane = usize::from(l.naval);
            // SAFETY: single-threaded event delivery.
            unsafe { (*(&raw mut SPAWN_KILLS)).note(r.other, s * 2 + lane) };
            return;
        }
    }
}

/// A kill (from the skeleton's `Killed` handler): credited to the kiter
/// or artillery piece that made it, or to the launcher of the rocket
/// that made it (`on_exp`).
pub fn on_kill(victim: i64, killer: i64, victim_value: i64, victim_infantry: bool) {
    if air::on_kill(victim, killer, victim_value) || killer == 0 {
        return;
    }
    for s in 0..MAX_SEATS {
        let q = seat(s);
        if q.kite.has(killer) {
            q.kite.kills += 1;
            q.kite.kill_value += victim_value;
            if victim_infantry {
                q.kite.inf_kills += 1;
            }
            return;
        }
        if let Some(l) = arty_lane(q, killer) {
            l.kills += 1;
            l.kill_value += victim_value;
            return;
        }
    }
    // SAFETY: single-threaded event delivery.
    if let Some(k) = unsafe { (*(&raw mut HOUSE_KILLS)).take(victim) } {
        arty_rows()[k].2 += victim_value;
    }
    // SAFETY: as above.
    if let Some(s) = unsafe { (*(&raw mut SPAWN_KILLS)).take(victim) } {
        let q = seat(s / 2);
        let l = if s % 2 == 1 { &mut q.naval } else { &mut q.push };
        l.kill_value += victim_value;
    }
}

/// The status line of the layer (every status cycle and at the end).
pub fn status(s: usize, house: i64, frame: i32) {
    if let Some(&(_, n, v)) = arty_rows().iter().find(|r| r.0 == house) {
        // Layer on or off alike (the A/B baseline).
        Line::new().text("SC arty f=").num(i64::from(frame)).kv("seat", s as i64).kv("kills", n).kv("kv", v).log();
    }
    if sp().sq_on == 0 {
        return;
    }
    air::status(s, frame);
    let q = seat(s);
    let (k, r) = (&q.kite, &q.res);
    Line::new()
        .text("SC squad f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("rs_in", i64::from(r.entered))
        .kv("rs_rel", i64::from(r.released))
        .kv("rs_relaunch", i64::from(r.relaunched))
        .kv("rs_kept", i64::from(r.kept))
        .kv("rep_rs", i64::from(r.repaired))
        .kv("ab_atk", i64::from(r.aborts[0]))
        .kv("ab_har", i64::from(r.aborts[1]))
        .kv("sn_seen", i64::from(k.snipers_seen))
        .kv("sn_units", i64::from(k.n as i32))
        .kv("sn_board", i64::from(k.boarded))
        .kv("sn_shots", k.shots)
        .kv("sn_kills", i64::from(k.kills))
        .kv("sn_inf", i64::from(k.inf_kills))
        .kv("sn_kv", k.kill_value)
        .kv("sn_lost", i64::from(k.lost))
        .kv("sn_exp", i64::from(k.exposed_frames))
        .kv("sn_fr", i64::from(k.kiter_frames))
        .kv("sn_flee", i64::from(k.flees))
        .kv("sn_fo", i64::from(k.fire_orders))
        .kv("sn_spots", i64::from(k.spots))
        .kv("sn_nospot", i64::from(k.no_spot))
        .kv("sn_st", i64::from(k.states[0] * 1000 + k.states[1] * 100 + k.states[2] * 10 + k.states[3]))
        .kv("sn_ab", i64::from(k.aborts))
        .kv("sn_rl", i64::from(k.relaunches))
        .log();
    for pu in [&q.push, &q.naval] {
    if pu.naval && pu.arty_seen == 0 {
        continue;
    }
    Line::new()
        .text(if pu.naval { "SC naval f=" } else { "SC push f=" })
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("ar_seen", i64::from(pu.arty_seen))
        .kv("ar_units", i64::from(pu.arty_n as i32))
        .kv("es_units", i64::from(pu.escort_n))
        .kv("mode", i64::from(pu.mode))
        .kv("launch", i64::from(pu.launches))
        .kv("steps", i64::from(pu.steps))
        .kv("fires", i64::from(pu.fire_orders))
        .kv("shots", pu.shots)
        .kv("kills", i64::from(pu.kills))
        .kv("kv", pu.kill_value)
        .kv("ar_lost", i64::from(pu.arty_lost))
        .kv("es_lost", i64::from(pu.escort_lost))
        .kv("icpt", i64::from(pu.intercepts))
        .kv("retreat", i64::from(pu.retreats))
        .kv("stall", i64::from(pu.stall_aborts))
        .kv("ab", i64::from(pu.aborts))
        .kv("rl", i64::from(pu.relaunches))
        .kv("held", i64::from(pu.held))
        .kv("settle", i64::from(pu.settles))
        .log();
    }
}

// ------------------------------------------------------- Test scenarios

/// The `sq_seed` kit (test scenarios only, see the parameter).
fn seed(s: usize, ops: &Ops, world: &WorldView, frame: i32) {
    let p = sp();
    let q = seat(s);
    if p.sq_seed == 0 || q.seeded || frame < p.sq_seed_frame || world.home == 0 {
        return;
    }
    q.seeded = true;
    let me = House(world.me);
    let post = match ops.ops[crate::operations::OP_HOME as usize].squad.rally {
        0 => world.home,
        r => r,
    };
    let kit: &[(&str, i32)] = match p.sq_seed {
        1 => &[("FV", 4)],
        2 => &[("V3", 4), ("HTNK", 6)],
        4 => &[("DRED", 2), ("CARRIER", 1), ("DEST", 3), ("HYD", 2)],
        _ => &[("SREF", 3), ("MTNK", 6)],
    };
    let (px, py) = xy(post);
    let mut at = 0i64;
    let mut made = 0;
    let mut riders = 0;
    for &(name, n) in kit {
        let Ok(ty) = TypeRef::techno_type(name) else { continue };
        for _ in 0..n {
            // A spiral of cells around the post until one takes it.
            // Ships: a wider, coarser spiral (water near the base).
            let (side, gap) = if p.sq_seed == 4 { (21i64, 3i64) } else { (11, 2) };
            while at < side * side {
                let (dx, dy) = ((at % side) - side / 2, (at / side) - side / 2);
                at += 1;
                let c = Cell(crate::util::cell_at(px + dx * gap, py + dy * gap));
                if p.sq_seed == 4 && push::water(c.0) < 0 {
                    continue;
                }
                if let Ok(t) = Action::create_object(c, ty, me) {
                    made += 1;
                    if p.sq_seed == 1 {
                        if let Ok(sn) = TypeRef::techno_type("SNIPE") {
                            // Created on a cell next to it, then aboard.
                            let c2 = Cell(crate::util::cell_at(px + dx * 2 + 1, py + dy * 2));
                            if let Ok(r) = Action::create_object(c2, sn, me) {
                                if Action::add_passenger(t, r).is_ok() {
                                    riders += 1;
                                }
                            }
                        }
                    }
                    break;
                }
            }
        }
    }
    Line::new()
        .text("SC: frame ")
        .num(i64::from(frame))
        .text(" test kit")
        .kv("seat", s as i64)
        .kv("kit", i64::from(p.sq_seed))
        .kv("made", made)
        .kv("riders", riders)
        .text(" at ")
        .cell(post)
        .log();
}
