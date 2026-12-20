//! The air-strike lane (FASTTRACK T1, user 12-19): airfield jets
//! (Harrier `ORCA`, Black Eagle `BEAG`) fly around the anti-air fire,
//! strike the target whose gain beats the expected loss, and fly home the
//! cheapest way; a lone, unclustered flak track or IFV is a target of its
//! own (a Black Eagle's 200 breaks a flak track's 180, two Harriers do).
//!
//! - The anti-air map: every enemy unit and defense whose weapons hit
//!   aircraft, its anti-air reach and fire (damage x burst per rate of
//!   fire, the house's fire multiplier), by 8-cell tile (`air_logic`).
//! - One tree of cheapest ways from the airfield over that map, searched a
//!   few tiles a tactics pass (`air_logic::Field`), rebuilt every
//!   `FIELD_EVERY` frames into a work buffer while the last one serves.
//! - A strike (operations phase): the jets landed and loaded; the targets
//!   the tree ranks best (`LAUNCH_SIDES`) weighed from each of 8 sides
//!   (`air_logic::approach`: the way in by the tree, the attack run, the
//!   way home) on the live fire, a few a pass; the best (gain - loss) /
//!   distance flies, from its best side. A side whose way in and run meet
//!   no fire is a gap in the anti-air (`gap`, logged).
//! - In flight (user 12-19, new-ai inbox 21): each pass the threats on the
//!   strike's way left are checked; when they changed, the field was
//!   rebuilt, the target moved or a jet is chased, the strike is weighed
//!   again from its lead jet: every side, the way kept, straight, detours.
//!   It flies on (maybe another way or side) while that beats turning
//!   home now; else it turns home and weighs the nearest other targets,
//!   one a pass, and strikes the first that beats going home.
//! - Each jet (tactics phase): out by plain moves turn by turn, `Attack`
//!   at its side's approach point, then home by the lightest of the tree's
//!   way, straight and four detours on the live fire, mobile anti-air in
//!   reach of it weighed as chasers (their reach growing with their speed
//!   over the jet's as it flies: away from them is lighter), and at the
//!   airfield an `Enter` that lands it. Jets cannot take waypoint paths
//!   (RFC 6g), so each turn is its own move.
//! - No gain or loss thresholds: every candidate's numbers go to the log
//!   for the model (inbox 19).
//!
//! Lines (debug builds): `SC air field`, `SC air launch`, `SC air end`,
//! `SC air sides`/`SC air side` (a target's 8 sides: in/fire/out/gain/
//! loss/kinds), `SC air replan`, `SC air seek`, `SC air egress`, the
//! status line `SC air`, and with feature `airtrace` a `SC air pos` line
//! per pass of each strike (the jets' cells, for the smoke test).

use vera20k_sdk::prelude::*;
use vera20k_sdk::{Rules, get, name_of};

use super::air_logic::{self as al, AirMap, Bounds, Field, Heap, Threat};
use super::kinds::type_named;
use crate::exec::{COST_GET, COST_STEP, Exec, charge, has_room};
use crate::logic::{HIT_AIR, WEAPON_KEYS};
use crate::operations::{OP_AIR, Ops};
use crate::params::{parse_int, parse_pct};
use crate::perception::WorldView;
use crate::tactics::{M_ENGAGE, M_IDLE};
use crate::util::{F_ARMED, F_HARVESTER, Line, cx, cy, type_info};

const SEATS: usize = 4;
const MAX_JETS: usize = 24;
const MAX_STRIKES: usize = 4;
const MAX_TURNS: usize = 20;
/// Field rebuilt this often (frames); tiles searched per tactics pass.
/// Sooner (not before `FIELD_MIN`) when mobile anti-air moved: the Hard
/// smoke's flak tracks roamed 15-25 cells between two rebuilds and sat on
/// a target the field had them 15 cells from.
const FIELD_EVERY: i32 = 450;
const FIELD_MIN: i32 = 60;
const POPS: usize = 160;
/// Tiles a straight leg of a way may run; cells from a turn at which a
/// jet counts it reached (a jet flies ~2 cells a tactics pass; farther
/// out it cuts the corner into the fire the turn goes around); cells
/// from its target at which it is sent at it.
const LEG: usize = 6;
const TURN_NEAR: i64 = 3;
const STRIKE_NEAR: i64 = 10;
/// Frames a strike stays over its target; cells from it the jets fire
/// from (Harrier and Black Eagle `Maverick` `Range=6`).
const DWELL: i64 = 60;
const JET_RANGE: i32 = 6;
/// Cells past its target a jet's attack run carries it (it overflies the
/// target and turns): the dwell counts the fire that reaches that far.
/// The Hard smoke's jets swung 5-7 cells past a radar and a tank that
/// stood 2 and 0.2 cells outside flak cannon range, and were shot down
/// there.
const OVERSHOOT: i32 = 5;
/// Targets weighed side by side (8 sides of attack, the routes of each)
/// at a launch, picked by the tree's way; nearest targets weighed when a
/// strike cannot go on at its own (re-target).
const LAUNCH_SIDES: usize = 6;
/// Launch candidates weighed side by side per pass; frames before the
/// next scan when one found nothing that pays (sooner on a new field or
/// other jets ready).
const SCAN_PER_PASS: usize = 2;
const SCAN_IDLE: i32 = 150;
const RETARGETS: usize = 4;
/// A chaser's pace (its speed per mille of the jets') when the rules
/// give either no `Speed=`.
const PACE_UNKNOWN: i64 = 500;
/// Detours tried on a strike's way in, in flight (the near pair).
const IN_ARCS: usize = 2;
const ARC_SIDES: usize = 2;
/// Engine operations (`budget_left`) a target's sides need, from the
/// airfield and in flight (the most seen on the Hard smoke with 8-9
/// threats: ~50k, ~150k with chasers), a jet's way home, a target's log
/// lines, and what the rest of the frame keeps (measured on the Hard
/// smoke and T1-air-adapt.scn: ~470-490k left when the lane starts, the
/// order flush and the frame's end after it under 4k).
const OPS_SIDES: i32 = 60_000;
const OPS_SIDES_FLYING: i32 = 160_000;
const OPS_HOME_LEG: i32 = 40_000;
const OPS_LOG: i32 = 20_000;
// Leave headroom for the sortie pick, launch and end-of-frame work
// even when many candidates complete on the same planning pass.
const OPS_KEEP: i32 = 215_000;

/// Whether cell `(x, y)` is on the map (the engine ignores a move off it:
/// the jet circles where it is; T1-air.scn's west sides of the IFV).
fn on_map(x: i64, y: i64) -> bool {
    charge(COST_GET);
    x > 0 && y > 0 && get(Cell(cell((x, y))), Prop::LandType).is_ok()
}

/// Per tile: whether its middle is on the map (0 not known yet, 1 on, 2
/// off), learnt a few tiles a field build (each costs a host call).
static mut ON_MAP: [u8; al::NT] = [0; al::NT];
const ON_MAP_PROBES: usize = 48;

/// Closes `map`'s open tiles whose middle is off the map (probing up to
/// `ON_MAP_PROBES` not known yet; those stay open until known).
fn close_off_map(map: &mut AirMap) {
    // SAFETY: single-threaded; no reference outlives this call.
    let known = unsafe { &mut *(&raw mut ON_MAP) };
    let mut probes = 0;
    for t in 0..al::NT {
        if !map.open[t] {
            continue;
        }
        if known[t] == 0 && probes < ON_MAP_PROBES {
            let (x, y) = al::centre(t);
            known[t] = if on_map(x, y) { 1 } else { 2 };
            probes += 1;
        }
        if known[t] == 2 {
            map.open[t] = false;
        }
    }
    charge(COST_STEP * al::NT as i64);
}

/// Whether `ops` engine operations still fit this call.
fn spare(ops: i32) -> bool {
    vera20k_sdk::prelude::budget_left() > ops + OPS_KEEP
}
/// Tiles around a jet searched for one the field reached, when its own is
/// not (T1-air.scn: a jet past the edge of the field's box flew straight
/// for the airfield across a flak cannon block and was shot down).
const HOME_RINGS: i64 = 2;
/// Mobile anti-air alone: at most `ISO_MOST` others within `ISO_CELLS`,
/// and no other's reach on it.
const ISO_CELLS: i64 = 10;
const ISO_MOST: i32 = 1;
/// Cells past an anti-air weapon's range counted as its reach: none for
/// a defense (the smoke's losses matched the range itself), a few for a
/// unit, which closes in on passing jets (the smoke's IFV did).
const AA_MARGIN: i32 = 0;
const AA_UNIT_MARGIN: i32 = 3;
const BOUNDS_MARGIN: i64 = 6;
const OUT_TIMEOUT: i32 = 2400;
const ATTACK_TIMEOUT: i32 = 450;
const LAND_TIMEOUT: i32 = 900;
/// Worth of a lone mobile anti-air unit, per credit of its cost.
const ISO_WORTH: i64 = 3;
/// Share of the nominal anti-air fire (damage x burst per rate of fire)
/// counted on a passing jet, per cent.
const FIRE_PCT: i64 = 40;

const L_IDLE: u8 = 0;
const L_OUT: u8 = 1;
const L_ATTACK: u8 = 2;
const L_HOME: u8 = 3;
const L_LAND: u8 = 4;

// ------------------------------------------------------------- Types

static mut JET_TY: [i64; 2] = [0; 2];
static mut FIELD_TY: [i64; 2] = [0; 2];

/// Scenario start: the jet and airfield types.
pub fn resolve_types() {
    // SAFETY: scenario start, single-threaded.
    unsafe {
        JET_TY = [type_named("ORCA"), type_named("BEAG")];
        FIELD_TY = [type_named("GAAIRC"), type_named("AMRADR")];
    }
}

pub fn is_jet(ty: i64) -> bool {
    // SAFETY: written once at scenario start.
    ty != 0 && unsafe { JET_TY }.contains(&ty)
}

/// A-04. Never interrupt a landed jet on an airport apron.
pub fn repair(underway: bool, u: &crate::perception::OwnUnit, world: &WorldView, exec: &mut Exec, frame: i32) -> bool {
    if world.depot == 0 || !is_jet(u.ty) || u.hp >= 100 {
        return false;
    }
    let sortie = state(super::march::current()).is_some_and(|st| {
        charge(COST_STEP * st.n as i64);
        st.jets[..st.n].iter().any(|j| j.handle == u.handle && (j.strike != 0 || j.leg != L_IDLE))
    });
    if !crate::logic::jet_patient(u.hp, underway, u.mission == Mission::Attack as i8, sortie) {
        return false;
    }
    charge(2 * COST_GET);
    if get(House(world.me), Prop::Money).unwrap_or(0) <= 0
        || (get(Techno(u.handle), Prop::Layer).unwrap_or(0) < Layer::Air as i64
            && world.own_bld[..world.own_bld_len].iter().any(|b| is_airfield(b.ty) && crate::util::dist2(b.cell, u.cell) <= 9)) {
        return false;
    }
    if u.mission != Mission::Enter as i8 {
        exec.issue(u.handle, Command::Enter, world.depot, frame, false);
    }
    true
}

fn is_airfield(ty: i64) -> bool {
    // SAFETY: as `is_jet`.
    ty != 0 && unsafe { FIELD_TY }.contains(&ty)
}

/// What the lane needs of a type: its anti-air reach and fire, its
/// strength, and the most damage one of its weapons deals.
#[derive(Clone, Copy)]
struct AaInfo {
    ty: i64,
    reach: i32,
    rate: i32,
    strength: i32,
    dmg: i32,
    /// `Speed=` (0: none given).
    speed: i32,
}

const AA_EMPTY: AaInfo = AaInfo { ty: 0, reach: 0, rate: 0, strength: 0, dmg: 0, speed: 0 };
const AA_CACHE: usize = 256;
static mut AA: [AaInfo; AA_CACHE] = [AA_EMPTY; AA_CACHE];

fn aa_info(ty: i64) -> AaInfo {
    if ty == 0 {
        return AA_EMPTY;
    }
    // SAFETY: single-threaded; no reference outlives this call.
    let cache = unsafe { &mut *(&raw mut AA) };
    let mut at = (ty as u64 as usize).wrapping_mul(2654435761) % AA_CACHE;
    for _ in 0..AA_CACHE {
        if cache[at].ty == ty {
            return cache[at];
        }
        if cache[at].ty == 0 {
            charge(COST_GET * 13);
            cache[at] = read_aa(ty);
            return cache[at];
        }
        at = (at + 1) % AA_CACHE;
    }
    read_aa(ty)
}

/// `section`'s `key`, its first `;`-separated part, trimmed, into `out`.
fn rule<'a>(section: &str, key: &str, out: &'a mut [u8; 48]) -> Option<&'a str> {
    let mut raw = [0u8; 48];
    let text = Rules::get(section, key, &mut raw).ok()?;
    let text = text.split(';').next().unwrap_or("").trim();
    if text.is_empty() || text.eq_ignore_ascii_case("none") {
        return None;
    }
    let len = text.len().min(out.len());
    out[..len].copy_from_slice(&text.as_bytes()[..len]);
    core::str::from_utf8(&out[..len]).ok()
}

fn read_aa(ty: i64) -> AaInfo {
    let mut buf = [0u8; 32];
    let name = name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut buf).unwrap_or("");
    let mut info = AaInfo { ty, ..AA_EMPTY };
    let mut s = [0u8; 48];
    info.strength = rule(name, "Strength", &mut s).and_then(parse_int).unwrap_or(0).max(0);
    let mut sp = [0u8; 48];
    info.speed = rule(name, "Speed", &mut sp).and_then(parse_int).unwrap_or(0).max(0);
    for key in WEAPON_KEYS {
        let mut w = [0u8; 48];
        let Some(weapon) = rule(name, key, &mut w) else { continue };
        let mut v = [0u8; 48];
        let damage = rule(weapon, "Damage", &mut v).and_then(parse_int).unwrap_or(0).max(0);
        info.dmg = info.dmg.max(damage);
        let mut p = [0u8; 48];
        let Some(projectile) = rule(weapon, "Projectile", &mut p) else { continue };
        let mut a = [0u8; 48];
        let aa = rule(projectile, "AA", &mut a).and_then(crate::logic::ini_bool).unwrap_or(false);
        if !aa {
            continue;
        }
        let mut r = [0u8; 48];
        let rof = rule(weapon, "ROF", &mut r).and_then(parse_int).unwrap_or(60).max(1);
        let mut b = [0u8; 48];
        let burst = rule(weapon, "Burst", &mut b).and_then(parse_int).unwrap_or(1).max(1);
        let mut g = [0u8; 48];
        let range = rule(weapon, "Range", &mut g).and_then(parse_pct).unwrap_or(600) / 100;
        info.rate = info.rate.saturating_add(damage.saturating_mul(burst).saturating_mul(1000) / rof);
        info.reach = info.reach.max(range);
    }
    info
}

/// The fire at aircraft and reach of an enemy object of `ty`, if any.
fn anti_air(ty: i64) -> Option<AaInfo> {
    let t = type_info(ty);
    if !t.has(F_ARMED) || t.hits & HIT_AIR == 0 {
        return None;
    }
    let a = aa_info(ty);
    (a.rate > 0).then_some(a)
}

/// Enemy unit `e` as a threat, if it fires at aircraft.
fn unit_threat(world: &WorldView, e: &crate::perception::EnemyUnit) -> Option<Threat> {
    // cap3: its current weapon (an IFV with a GI aboard is no AA).
    if e.hits & HIT_AIR == 0 {
        return None;
    }
    let a = anti_air(e.ty)?;
    let fire = i64::from(world.enemies[e.owner as usize].fire_pct);
    Some(Threat {
        x: cx(e.cell) as i32,
        y: cy(e.cell) as i32,
        reach: a.reach + AA_UNIT_MARGIN,
        rate: (i64::from(a.rate) * fire / 100 * FIRE_PCT / 100) as i32,
        handle: e.handle,
        unit: true,
    })
}

/// Whether `map` no longer holds the mobile anti-air where it is: one
/// moved farther than its reach margin from where the map has it, or is
/// not in the map at all.
fn stale(map: &AirMap, world: &WorldView) -> bool {
    let mut aa = 0;
    let mut out = false;
    for e in world.enemy_units() {
        if !crate::commit::room(185_000) { return true; }
        let Some(t) = unit_threat(world, e) else { continue };
        aa += 1;
        let Some(m) = map.threat_index(t.handle).map(|i| &map.threats[i]).filter(|m| m.unit) else {
            if map.n < al::MAX_THREATS {
                out = true;
                break;
            }
            continue;
        };
        let m2 = i64::from(AA_UNIT_MARGIN) * i64::from(AA_UNIT_MARGIN);
        if al::d2((i64::from(m.x), i64::from(m.y)), (i64::from(t.x), i64::from(t.y))) > m2 {
            out = true;
            break;
        }
    }
    charge(COST_STEP * (world.en_len as i64 + aa * map.n as i64));
    out
}

// ------------------------------------------------------------- State

#[derive(Clone, Copy)]
struct Jet {
    handle: i64,
    leg: u8,
    /// Its strike's slot + 1 (0: none).
    strike: u8,
    turn: u8,
    since: i32,
    /// The kind of way home it flies (`al::K_*`; ties keep it), and a
    /// detour's turn.
    kout: u8,
    via: (i16, i16),
}

const JET_EMPTY: Jet = Jet { handle: 0, leg: L_IDLE, strike: 0, turn: 0, since: 0, kout: al::K_TREE, via: (0, 0) };

#[derive(Clone, Copy)]
struct Strike {
    on: bool,
    id: i32,
    target: i64,
    tty: i64,
    tcell: i64,
    building: bool,
    iso: bool,
    turns: [(i16, i16); MAX_TURNS],
    nt: u8,
    launched: i32,
    sent: i32,
    lost: i32,
    kills: i32,
    killed: bool,
    gain: i64,
    loss: i64,
    way: i64,
    straight: i64,
    /// Per mille of a Harrier's health the fire took over the flight
    /// (sum over its jets, sampled each pass), and the hottest tile flown.
    exp: i64,
    hot: i32,
    /// The side of attack (`al::DIRS`) and the kinds of the ways in and
    /// home of the last plan; the target's cell then; the frame, the
    /// field (`State::fields`) and the chasers it was made with; the per
    /// mille the way left to fly lost on the last pass (a re-plan when it
    /// grows).
    dir: u8,
    kin: u8,
    kout: u8,
    plan_tc: i64,
    planned: i32,
    plan_fields: i32,
    plan_chasers: usize,
    /// The threats that reach the way left (`touch_hash`), once known
    /// since the last plan.
    touch: u64,
    touched: bool,
    replans: i32,
    reroutes: i32,
    retargets: i32,
    /// Turned home: the nearby targets to weigh, one a pass.
    seek: [i64; RETARGETS],
    nseek: u8,
    seek_at: u8,
}

const STRIKE_EMPTY: Strike = Strike {
    on: false,
    id: 0,
    target: 0,
    tty: 0,
    tcell: 0,
    building: false,
    iso: false,
    turns: [(0, 0); MAX_TURNS],
    nt: 0,
    launched: 0,
    sent: 0,
    lost: 0,
    kills: 0,
    killed: false,
    gain: 0,
    loss: 0,
    way: 0,
    straight: 0,
    exp: 0,
    hot: 0,
    dir: 0,
    kin: 0,
    kout: 0,
    plan_tc: 0,
    planned: 0,
    plan_fields: 0,
    plan_chasers: 0,
    touch: 0,
    touched: false,
    replans: 0,
    reroutes: 0,
    retargets: 0,
    seek: [0; RETARGETS],
    nseek: 0,
    seek_at: 0,
};

pub struct State {
    jets: [Jet; MAX_JETS],
    n: usize,
    strikes: [Strike; MAX_STRIKES],
    next_id: i32,
    map: AirMap,
    field: Field,
    /// The fire as it is now (every anti-air where it stands), on the
    /// map's tiles: what flying strikes re-plan on.
    live: AirMap,
    /// The frame `live` was refreshed (zero at first: all-zero statics stay
    /// out of the module's data section).
    live_at: i32,
    /// The launch scan under way: its targets, their sides weighed so far,
    /// the field and the ready jets it is for.
    scan: [Cand; LAUNCH_SIDES],
    scan_ev: [Option<Eval>; LAUNCH_SIDES],
    scan_rows: [Rows; LAUNCH_SIDES],
    scan_n: usize,
    scan_at: usize,
    rough_next: Option<(i32, usize)>,
    scan_fields: i32,
    scan_jets: [i64; MAX_JETS],
    scan_nj: usize,
    scan_idle: i32,
    have: bool,
    built_at: i32,
    root_cell: i64,
    airfield: i64,
    // Counters (status line).
    launches: i32,
    sent: i32,
    lost: i32,
    kills: i32,
    kill_value: i64,
    iso: i32,
    aborts: i32,
    replans: i32,
    reroutes: i32,
    retargets: i32,
    landed: i32,
    fields: i32,
    exp: i64,
}

impl State {
    // All zero, so the seats' states stay out of the module's data section
    // (a field of -1 or `K_TREE` would put all of them there: +215 KB).
    const EMPTY: Self = Self {
        jets: [Jet { kout: 0, ..JET_EMPTY }; MAX_JETS],
        n: 0,
        strikes: [STRIKE_EMPTY; MAX_STRIKES],
        next_id: 0,
        map: AirMap::EMPTY,
        field: Field::EMPTY,
        live: AirMap::EMPTY,
        live_at: 0,
        scan: [Cand { rough: 0, ..CAND_EMPTY }; LAUNCH_SIDES],
        scan_ev: [None; LAUNCH_SIDES],
        scan_rows: [Rows { best: 0, ..ROWS_EMPTY }; LAUNCH_SIDES],
        scan_n: 0,
        scan_at: 0,
        rough_next: None,
        scan_fields: 0,
        scan_jets: [0; MAX_JETS],
        scan_nj: 0,
        scan_idle: 0,
        have: false,
        built_at: 0,
        root_cell: 0,
        airfield: 0,
        launches: 0,
        sent: 0,
        lost: 0,
        kills: 0,
        kill_value: 0,
        iso: 0,
        aborts: 0,
        replans: 0,
        reroutes: 0,
        retargets: 0,
        landed: 0,
        fields: 0,
        exp: 0,
    };

    /// Whether a strike is out (the lane holds its jets).
    pub fn active(&self) -> bool {
        self.strikes.iter().any(|s| s.on)
    }

    #[cfg_attr(feature = "play", allow(dead_code))]
    pub fn kills(&self) -> (i64, i64) {
        (self.kill_value, i64::from(self.kills))
    }
}

static mut STATES: [State; SEATS] = [const { State::EMPTY }; SEATS];

pub fn state(s: usize) -> Option<&'static mut State> {
    // SAFETY: single-threaded; callers do not keep it across calls.
    (s < SEATS).then(|| unsafe { &mut (*(&raw mut STATES))[s] })
}

/// The one field search under way (any seat), into buffers of its own.
struct Work {
    map: AirMap,
    field: Field,
    heap: Heap,
    /// Seat + 1 (0: idle).
    seat: usize,
    started: i32,
    root_cell: i64,
    airfield: i64,
}

static mut WORK: Work = Work {
    map: AirMap::EMPTY,
    field: Field::EMPTY,
    heap: Heap::EMPTY,
    seat: 0,
    started: 0,
    root_cell: 0,
    airfield: 0,
};

fn work() -> &'static mut Work {
    // SAFETY: single-threaded scratch.
    unsafe { &mut *(&raw mut WORK) }
}

static mut CHAIN: [u16; 256] = [0; 256];

/// The tree's ways weighed for one target's sides (`al::Memo`).
static mut MEMO: al::Memo = al::Memo::EMPTY;

fn memo() -> &'static mut al::Memo {
    // SAFETY: single-threaded scratch.
    unsafe { &mut *(&raw mut MEMO) }
}

fn chain_buf() -> &'static mut [u16; 256] {
    // SAFETY: single-threaded scratch.
    unsafe { &mut *(&raw mut CHAIN) }
}

fn xy(cell: i64) -> (i64, i64) {
    (cx(cell), cy(cell))
}

fn cell(p: (i64, i64)) -> i64 {
    crate::util::cell_at(p.0, p.1)
}

fn type_name(ty: i64, buf: &mut [u8; 32]) -> &str {
    name_of(NameKind::TechnoType, TypeRef(ty).id(), buf).unwrap_or("?")
}

// ------------------------------------------------------------- Hooks

/// Operations phase, before the allocation: every airfield jet joins the
/// lane, from what an operation may claim (`claim::free`: pool, home,
/// reserve, an attack or harassment not out). OP_AIR is special for
/// `claim` (the engagement lane's passes leave its jets alone; they also
/// skip every flier).
pub fn claim(s: usize, ops: &mut Ops, world: &WorldView, frame: i32) {
    if state(s).is_none() {
        return;
    }
    for k in 0..ops.len {
        let e = ops.roster[k];
        if crate::operations::claim::free(ops, &e) && is_jet(world.own[e.idx as usize].ty) {
            ops.roster[k].transfer(OP_AIR, world.frame, frame);
        }
    }
    charge(COST_STEP * 2 * ops.len as i64);
}

/// The lane's jets now (from the roster), their states kept; jets of a
/// strike that are gone count as lost.
fn sync(st: &mut State, ops: &Ops, world: &WorldView) {
    let mut next = [JET_EMPTY; MAX_JETS];
    let mut n = 0;
    for e in &ops.roster[..ops.len] {
        if e.op != OP_AIR || e.repair_until > world.frame || n == MAX_JETS {
            continue;
        }
        let old = st.jets[..st.n].iter().find(|j| j.handle == e.handle).copied();
        next[n] = old.unwrap_or(Jet { handle: e.handle, ..JET_EMPTY });
        n += 1;
    }
    for j in &st.jets[..st.n] {
        if j.strike == 0 || next[..n].iter().any(|k| k.handle == j.handle) {
            continue;
        }
        if !world.own_units().iter().any(|u| u.handle == j.handle) {
            st.lost += 1;
            let k = usize::from(j.strike - 1);
            st.strikes[k].lost += 1;
        }
    }
    charge(COST_STEP * (st.n * n + ops.len) as i64);
    st.jets = next;
    st.n = n;
    // A strike ends when none of its jets flies for it any more.
    for k in 0..MAX_STRIKES {
        if st.strikes[k].on && !st.jets[..st.n].iter().any(|j| usize::from(j.strike) == k + 1) {
            end_strike(st, k, world.frame);
        }
    }
}

fn end_strike(st: &mut State, k: usize, frame: i32) {
    let sk = st.strikes[k];
    st.strikes[k].on = false;
    st.exp += sk.exp;
    let mut buf = [0u8; 32];
    Line::new()
        .text("SC air end f=")
        .num(i64::from(frame))
        .kv("id", i64::from(sk.id))
        .text(" tgt=")
        .text(type_name(sk.tty, &mut buf))
        .kv("sent", i64::from(sk.sent))
        .kv("lost", i64::from(sk.lost))
        .kv("kills", i64::from(sk.kills))
        .kv("killed", i64::from(sk.killed))
        .kv("iso", i64::from(sk.iso))
        .kv("gain", sk.gain)
        .kv("loss", sk.loss)
        .kv("exp", sk.exp)
        .kv("hot", i64::from(sk.hot))
        .kv("way", sk.way)
        .kv("straight", sk.straight)
        .kv("replans", i64::from(sk.replans))
        .kv("reroutes", i64::from(sk.reroutes))
        .kv("retargets", i64::from(sk.retargets))
        .kv("dur", i64::from(frame - sk.launched))
        .log();
}

/// Operations phase, after the skeleton's plan: the jets, and a new strike
/// when jets are ready and a target pays.
pub fn plan(s: usize, ops: &mut Ops, world: &WorldView, frame: i32) {
    let Some(st) = state(s) else { return };
    #[cfg(feature = "airtrace")]
    log_losses(s, st, world);
    sync(st, ops, world);
    let op = &mut ops.ops[OP_AIR as usize];
    op.squad.mode = if st.active() { M_ENGAGE } else { M_IDLE };
    // The airfield (the first one: jets land at any).
    let field = world.own_bld[..world.own_bld_len].iter().find(|b| is_airfield(b.ty));
    st.airfield = field.map_or(0, |b| b.handle);
    if st.n == 0 || !st.have || st.airfield == 0 || !has_room(60_000) {
        return;
    }
    if st.strikes.iter().all(|k| k.on) {
        return;
    }
    // Ready: landed, loaded, not flying for a strike.
    let mut ready = [0usize; MAX_JETS];
    let mut nr = 0;
    for (i, j) in st.jets[..st.n].iter().enumerate() {
        if j.leg != L_IDLE {
            continue;
        }
        charge(COST_GET * 2);
        let t = Techno(j.handle);
        let loaded = get(t, Prop::Ammo).unwrap_or(0) > 0;
        let landed = get(t, Prop::Layer).unwrap_or(3) < Layer::Air as i64;
        if loaded && landed {
            ready[nr] = i;
            nr += 1;
        }
    }
    #[cfg(feature = "airtrace")]
    if frame % 150 < 15 {
        let mut line = Line::new();
        line.text("SC air ready f=").num(i64::from(frame)).kv("nr", nr as i64).text(" jets=");
        for j in &st.jets[..st.n] {
            let t = Techno(j.handle);
            line
                .num(i64::from(j.leg))
                .text("/L")
                .num(get(t, Prop::Layer).unwrap_or(-1))
                .text("/A")
                .num(get(t, Prop::Ammo).unwrap_or(-1))
                .text(";");
        }
        line.log();
    }
    // The mobile anti-air moved since the field was built: wait for the
    // new one (`field_step` starts it).
    if nr == 0 || stale(&st.map, world) {
        return;
    }
    refresh_live(st, world, frame);
    launch(s, st, &ready[..nr], world, frame);
}

/// A jet's (damage, health, worth, speed).
fn jet_stats(world: &WorldView, h: i64) -> (i64, i64, i64, i64) {
    let Some(u) = world.own_units().iter().find(|u| u.handle == h) else { return (0, 1, 0, 0) };
    let a = aa_info(u.ty);
    // Its health now (the smoke saw no repair at the airfield).
    let hp = (i64::from(a.strength) * i64::from(u.hp.clamp(1, 100)) / 100).max(1);
    (i64::from(a.dmg), hp, i64::from(type_info(u.ty).cost), i64::from(a.speed))
}

/// Jets weighed for a strike, strongest first, and the slowest's speed.
#[derive(Clone, Copy)]
struct Jets {
    n: usize,
    dmg: [i64; MAX_JETS],
    hp: [i64; MAX_JETS],
    worth: [i64; MAX_JETS],
    /// Indices into the caller's list, in that order.
    order: [usize; MAX_JETS],
    speed: i64,
}

fn jets_of(world: &WorldView, handles: &[i64]) -> Jets {
    let mut j = Jets { n: 0, dmg: [0; MAX_JETS], hp: [0; MAX_JETS], worth: [0; MAX_JETS], order: [0; MAX_JETS], speed: 0 };
    let n = handles.len().min(MAX_JETS);
    let mut raw = [(0i64, 0i64, 0i64, 0i64); MAX_JETS];
    for (k, &h) in handles[..n].iter().enumerate() {
        raw[k] = jet_stats(world, h);
        j.order[k] = k;
    }
    // Strongest first: a weak jet joins only when the strike needs it.
    j.order[..n].sort_unstable_by_key(|&k| -raw[k].1);
    for k in 0..n {
        let (d, h, w, s) = raw[j.order[k]];
        (j.dmg[k], j.hp[k], j.worth[k]) = (d, h, w);
        if s > 0 && (j.speed == 0 || s < j.speed) {
            j.speed = s;
        }
    }
    j.n = n;
    j
}

/// A target: what it is, where, its worth and health.
#[derive(Clone, Copy)]
struct Tgt {
    handle: i64,
    ty: i64,
    cell: i64,
    w: i64,
    thp: i64,
    building: bool,
    iso: bool,
    /// cap3 item 4: the owner's repair of it (buildings; zero for units),
    /// and whether its health rose since it was last seen (repairing).
    m: al::Mend,
    #[cfg_attr(feature = "play", allow(dead_code))]
    rep: bool,
}

/// cap3 item 4: the rules' building repair (health per 1000 frames, cost
/// per mille of the full cost for a full repair) and the jets' rearm
/// frames; read once.
static mut REPAIR: (bool, i64, i64, i64) = (false, 0, 0, 0);

fn repair_rules() -> (i64, i64, i64) {
    // SAFETY: single-threaded module.
    let r = unsafe { &mut *(&raw mut REPAIR) };
    if !r.0 {
        charge(COST_GET * 4);
        let num = |key: &str| {
            let mut b = [0u8; 48];
            rule("General", key, &mut b).and_then(al::milli)
        };
        let step = num("RepairStep").unwrap_or(8000) / 1000;
        r.1 = al::mend_rate_k(step, num("RepairRate").unwrap_or(16));
        r.2 = num("RepairPercent").unwrap_or(150);
        // One ammo point (Harriers, Black Eagles carry one): minutes.
        r.3 = num("ReloadRate").unwrap_or(300) * 900 / 1000;
        r.0 = true;
    }
    (r.1, r.2, r.3)
}

/// Frames a jet takes per cell (cruise, T1 smoke: about 7.5).
const MEND_CELL_FRAMES: i64 = 8;

/// cap3 item 4: enemy buildings' last health (percent) and frame, to see
/// which are being repaired.
const HP_SEEN: usize = 256;
static mut HP_LAST: [(i64, i32, i32, bool); HP_SEEN] = [(0, 0, 0, false); HP_SEEN];

fn repairing(handle: i64, hp: i32, frame: i32) -> bool {
    // SAFETY: single-threaded module; no reference outlives this call.
    let t = unsafe { &mut *(&raw mut HP_LAST) };
    let mut at = (handle as u64 as usize).wrapping_mul(2654435761) % HP_SEEN;
    for _ in 0..8 {
        let e = &mut t[at];
        if e.0 == handle {
            if frame - e.2 >= 30 && hp != e.1 {
                e.3 = hp > e.1;
                e.1 = hp;
                e.2 = frame;
            } else if frame - e.2 >= 300 {
                e.3 = false;
                e.2 = frame;
            }
            return e.3;
        }
        if e.0 == 0 {
            *e = (handle, hp, frame, false);
            return false;
        }
        at = (at + 1) % HP_SEEN;
    }
    false
}

/// Every target the lane weighs: enemy buildings (half their cost),
/// ground units (harvesters 3x), a lone mobile anti-air (`ISO_WORTH`x).
fn each_target(st: &State, world: &WorldView, f: impl FnMut(Tgt)) {
    let _ = target_page(st, world, 0, false, f);
}

pub fn planning(s: usize, world: &WorldView) -> bool {
    state(s).is_some_and(|st| st.rough_next.is_some_and(|(at, _)| at == world.frame))
}

// Cursor counts source rows, including targets rejected by the filter.
fn target_page(st: &State, world: &WorldView, start: usize, paged: bool, mut f: impl FnMut(Tgt)) -> Option<usize> {
    // cap3 item 4: what the owners can repair (money read once a call).
    let (rate_k, pct, rearm) = repair_rules();
    let mut money = [0i64; crate::perception::MAX_ENEMIES];
    for (k, e) in world.enemies[..world.enemies_len].iter().enumerate() {
        money[k] = get(House(e.handle), Prop::Money).unwrap_or(0);
    }
    charge(COST_GET * world.enemies_len as i64);
    for (i, b) in world.enemy_buildings().iter().enumerate().skip(start) {
        if paged && i % 8 == 0 && !spare(30_000) { return Some(i); }
        if b.cost <= 0 {
            continue;
        }
        let a = aa_info(b.ty);
        let thp = i64::from(a.strength.max(1)) * i64::from(b.hp.max(1)) / 100;
        let d = crate::util::dist(st.root_cell, b.cell);
        let m = al::Mend {
            rate_k,
            frames: 2 * d * MEND_CELL_FRAMES + rearm,
            money: money.get(b.owner as usize).copied().unwrap_or(0),
            cost_k: i64::from(b.cost) * pct / i64::from(a.strength.max(1)),
        };
        let rep = repairing(b.handle, b.hp, world.frame);
        f(Tgt { handle: b.handle, ty: b.ty, cell: b.cell, w: i64::from(b.cost) / 2, thp, building: true, iso: false, m, rep });
    }
    charge(COST_STEP * 40 * world.en_bld_len as i64);
    for (k, e) in world.enemy_units().iter().enumerate().skip(start.saturating_sub(world.en_bld_len)) {
        let i = world.en_bld_len + k;
        if paged && i % 8 == 0 && !spare(30_000) { return Some(i); }
        if e.air || e.cloaked || e.value <= 0 {
            continue;
        }
        let info = type_info(e.ty);
        let a = aa_info(e.ty);
        let thp = i64::from(a.strength.max(1)) * i64::from(e.hp.max(1)) / 100;
        let cost = i64::from(info.cost);
        let mut iso = false;
        let w = if e.hits & HIT_AIR != 0 && anti_air(e.ty).is_some() {
            // Mobile anti-air: a target only when it stands alone.
            let Some(k) = st.map.threat_index(e.handle) else { continue };
            if !al::isolated(&st.map, k, ISO_CELLS, ISO_MOST) {
                continue;
            }
            iso = true;
            cost * ISO_WORTH
        } else if info.has(F_HARVESTER) {
            cost * 3
        } else {
            // cap3 item 2: a mother (carrier, Dreadnought) is worth what it
            // has in the air too.
            cost + crate::operations::mother::worth(e.handle)
        };
        f(Tgt { handle: e.handle, ty: e.ty, cell: e.cell, w, thp, building: false, iso, m: al::MEND_NONE, rep: false });
    }
    charge(COST_STEP * 40 * world.en_len as i64);
    None
}

/// A target weighed: the best side of attack, its gain and loss, the jets
/// it takes, and how many sides leave a gap (way in and attack run under
/// no fire: the anti-air's dead angles).
#[derive(Clone, Copy)]
struct Eval {
    gain: i64,
    loss: i64,
    n: usize,
    ap: al::Approach,
    gap: i64,
}

/// What the jets lose (credits) when the fire takes `lost` per mille of a
/// Harrier's health on each of them (split over `n` jets); a jet whose
/// health is under its share is lost whole.
fn jets_loss(j: &Jets, n: usize, lost: i64) -> i64 {
    jets_cost(j, n, lost.clamp(0, 1000))
}

/// As `jets_loss`, the per mille not capped at the jets' whole health: in
/// flight, where every choice may cost the jets, the one under less fire
/// is the better (capped, a deadly way home and a deadlier strike weigh
/// the same and any gain tips it to the strike).
fn jets_risk(j: &Jets, n: usize, lost: i64) -> i64 {
    jets_cost(j, n, lost.max(0))
}

fn jets_cost(j: &Jets, n: usize, lost: i64) -> i64 {
    let hps: i64 = j.hp[..n].iter().sum::<i64>().max(1);
    let value: i64 = j.worth[..n].iter().sum();
    let mut loss = value * lost / 1000;
    let share = lost * hps / 1000 / n.max(1) as i64;
    for k in 0..n {
        if share > 0 && j.hp[k] <= share {
            loss += (j.worth[k] - j.worth[k] * lost / 1000).max(0);
        }
    }
    loss
}

/// Target `tg` weighed from each side, from `from` (`None`: the airfield)
/// on the live fire with `chasers` (kept off its grid by the caller).
/// `all`: every jet flies (in flight), else as many as break it. With
/// `log` (a strike id, or 0 at a launch) every side's numbers are logged.
#[allow(clippy::too_many_arguments)]
fn evaluate(st: &mut State, j: &Jets, tg: &Tgt, from: Option<(i64, i64)>, chasers: &[al::Chaser], all: bool, prefer: (u8, u8, u8), keep: Option<al::Leg>, rows: &mut Rows) -> Option<Eval> {
    // Jets needed to break it (all of them for what one strike cannot).
    let (mut n, mut sortie) = (0, 0);
    while n < j.n && (all || sortie < tg.thp) {
        sortie += j.dmg[n];
        n += 1;
    }
    if n == 0 || sortie <= 0 || tg.w <= 0 {
        return None;
    }
    let hps: i64 = j.hp[..n].iter().sum::<i64>().max(1);
    let value: i64 = j.worth[..n].iter().sum();
    let at = xy(tg.cell);
    let ops0 = vera20k_sdk::prelude::budget_left();
    // A target that fires at aircraft: its own fire comes in by hand
    // (down to the jets' range on the way in, and home and over the
    // target only when it lives); the routes leave it out.
    let own = st.live.threats[..st.live.n].iter().position(|x| x.handle == tg.handle && !chasers.iter().any(|c| c.handle == x.handle));
    let (orate, oreach) = own.map_or((0, 0), |k| (st.live.threats[k].rate, st.live.threats[k].reach));
    let home = xy(st.root_cell);
    let sc = al::Scene {
        sky: al::Sky { map: &st.live, chasers, skip: own.unwrap_or(usize::MAX) },
        field: &st.field,
        home,
        near: STRIKE_NEAR,
        fire_from: i64::from(JET_RANGE),
        overshoot: i64::from(OVERSHOOT),
        arcs: if from.is_some() { IN_ARCS } else { 0 },
        fits: &on_map,
    };
    let share = |l: i64| l * al::HP_REF * n as i64 / hps;
    let memo = memo();
    memo.next();
    let out = al::out_leg(&sc, memo, at, from.map_or(al::span(home, at), |p| al::span(p, at)), prefer.2);
    // One side's numbers: way in (with the target's own fire down to the
    // jets' range), the run's fire and the way home (its own while it
    // lives), gain, loss.
    let side = |ap: &al::Approach| {
        let own_in = al::lost_on(orate) * i64::from((oreach - JET_RANGE).max(0)) / al::TILE;
        let inn = ap.inn.lost + own_in;
        let kill = sortie * (1000 - share(inn).min(1000)) / 1000 >= tg.thp;
        let lives = orate > 0 && !kill;
        let fire = ap.fire + if lives { i64::from(orate) } else { 0 };
        let out = ap.out.lost + if lives { al::lost_on(orate) * i64::from(oreach) / al::TILE } else { 0 };
        let over = fire * DWELL / hps;
        let (gain, _) = al::weigh_mend(tg.w, sortie, tg.thp, value, share(inn), share(out), over, tg.m);
        // In flight the loss is not capped (`jets_risk`).
        let lost = share(inn) + share(out) + over;
        let loss = if from.is_some() { jets_risk(j, n, lost) } else { jets_loss(j, n, lost) };
        (inn, fire, out, gain, loss)
    };
    let mut best: Option<Eval> = None;
    let mut net = [i64::MIN; 8];
    let mut aps: [Option<al::Approach>; 8] = [None; 8];
    for d in 0..al::DIRS.len() {
        let mine = d == usize::from(prefer.0);
        aps[d] = al::approach(&sc, memo, from, at, d, if mine { prefer.1 } else { al::K_DIRECT }, if mine { keep } else { None }, out);
        let Some(ap) = aps[d] else {
            rows.r[d] = (-1, -1, -1, -1, -1, 0, 0);
            continue;
        };
        let (inn, fire, out, gain, loss) = side(&ap);
        rows.r[d] = (inn, fire, out, gain, loss, ap.inn.kind, ap.out.kind);
        net[d] = gain - loss;
    }
    // In flight: the detours on the way in, for the best `ARC_SIDES` sides
    // only (each detour is two more lines to weigh).
    if from.is_some() {
        let sc2 = al::Scene { arcs: IN_ARCS, ..sc };
        let mut order = [0usize, 1, 2, 3, 4, 5, 6, 7];
        order.sort_unstable_by_key(|&d| core::cmp::Reverse(net[d]));
        for &d in order.iter().take(ARC_SIDES) {
            let Some(now) = aps[d] else { continue };
            let mine = d == usize::from(prefer.0);
            let Some(ap) = al::approach(&sc2, memo, from, at, d, if mine { prefer.1 } else { now.inn.kind }, if mine { keep } else { None }, out) else { continue };
            let (inn, fire, out, gain, loss) = side(&ap);
            if gain - loss > net[d] {
                rows.r[d] = (inn, fire, out, gain, loss, ap.inn.kind, ap.out.kind);
                net[d] = gain - loss;
                aps[d] = Some(ap);
            }
        }
    }
    let mut gap = 0;
    for d in 0..al::DIRS.len() {
        let Some(ap) = aps[d] else { continue };
        let r = rows.r[d];
        // A gap: no fire but the target's own on the way in and the run
        // (its own is met from every side).
        gap += i64::from(ap.inn.lost == 0 && ap.fire == 0);
        let mine = d == usize::from(prefer.0);
        if best.is_none_or(|b| net[d] > b.gain - b.loss || (net[d] == b.gain - b.loss && mine)) {
            best = Some(Eval { gain: r.3, loss: r.4, n, ap, gap: 0 });
        }
    }
    charge(COST_STEP * 8 * (st.live.n as i64 * 4 + if from.is_some() { 1200 } else { 300 }) * (1 + chasers.len() as i64));
    rows.n = n;
    rows.gap = gap;
    rows.mend = al::mended(sortie, tg.thp, tg.m);
    rows.ops = i64::from(ops0 - vera20k_sdk::prelude::budget_left());
    rows.best = best.map_or(-1, |b| i64::from(b.ap.dir));
    best.map(|b| Eval { gap, ..b })
}

/// Each side's numbers of one target weighed (for the log): way in, fire
/// over the attack run, way home (per mille), gain, loss, the kinds of
/// the ways in and home.
#[derive(Clone, Copy)]
struct Rows {
    r: [(i64, i64, i64, i64, i64, u8, u8); 8],
    n: usize,
    gap: i64,
    best: i64,
    /// Engine operations the weighing took.
    ops: i64,
    /// cap3 item 4: health the owner mends back of a full sortie before
    /// the next (`al::mended`).
    mend: i64,
}

const ROWS_EMPTY: Rows = Rows { r: [(0, 0, 0, 0, 0, 0, 0); 8], n: 0, gap: 0, best: -1, ops: 0, mend: 0 };

/// `SC air sides` (the target, its gap count, the best side) and two `SC
/// air side` lines of four sides each, `side:in/fire/out/gain/loss/kin/kout;`.
fn log_sides(id: i64, tg: &Tgt, rows: &Rows, chasers: usize, frame: i32) {
    #[cfg(not(feature = "play"))]
    {
        let mut buf = [0u8; 32];
        Line::new()
            .text("SC air sides f=")
            .num(i64::from(frame))
            .kv("id", id)
            .text(" tgt=")
            .text(type_name(tg.ty, &mut buf))
            .text(" at=")
            .cell(tg.cell)
            .kv("w", tg.w)
            .kv("n", rows.n as i64)
            .kv("chasers", chasers as i64)
            .kv("gap", rows.gap)
            .kv("best", rows.best)
            .kv("ops", rows.ops)
            // cap3 item 4: the owner's repair (rate per 1000 frames, the
            // frames to the next sortie, money, cost per 1000 health,
            // repairing now) and what it mends back of a full sortie.
            .kv("thp", tg.thp)
            .kv("mrate", tg.m.rate_k)
            .kv("mfr", tg.m.frames)
            .kv("money", tg.m.money)
            .kv("mcost", tg.m.cost_k)
            .kv("rep", i64::from(tg.rep))
            .kv("mend", rows.mend)
            .log();
        for half in 0..2 {
            let mut line = Line::new();
            line.text("SC air side f=").num(i64::from(frame)).kv("id", id).kv("h", half).text(" ");
            for (d, r) in rows.r.iter().enumerate().skip(half as usize * 4).take(4) {
                line.num(d as i64).text(":").num(r.0).text("/").num(r.1).text("/").num(r.2).text("/").num(r.3).text("/").num(r.4).text("/").num(i64::from(r.5)).text("/").num(i64::from(r.6)).text(";");
            }
            line.log();
        }
    }
    let _ = (id, tg, rows, chasers, frame);
}

/// The approach point of side `dir` of a target at `tc`.
fn approach_point(tc: i64, dir: u8) -> (i64, i64) {
    let (x, y) = xy(tc);
    let (dx, dy) = al::DIRS[usize::from(dir) % al::DIRS.len()];
    (x + dx * STRIKE_NEAR / 10, y + dy * STRIKE_NEAR / 10)
}

/// The turns of approach `ap`'s way in (its approach point last).
fn way_in(st: &State, ap: &al::Approach, out: &mut [(i64, i64); MAX_TURNS]) -> usize {
    let n = match ap.inn.kind {
        al::K_TREE => {
            let t = al::tile_of(ap.to.0, ap.to.1).unwrap_or(0);
            al::turns_out(&st.field, &st.live, t, LEG, chain_buf(), out).max(1)
        }
        al::K_DIRECT => 1,
        _ => {
            out[0] = ap.inn.via;
            2
        }
    };
    out[n - 1] = ap.to;
    n
}

/// The mobile anti-air within reach of `pts` now (chasing the jets; the
/// routes weigh them with their reach growing as the jets fly), but `skip`.
fn chase(st: &State, world: &WorldView, pts: &[(i64, i64)], skip: i64, speed: i64, out: &mut [al::Chaser; al::MAX_CHASERS]) -> usize {
    let mut n = 0;
    for i in 0..st.live.n {
        let t = st.live.threats[i];
        if !t.unit || t.handle == skip || n == al::MAX_CHASERS {
            continue;
        }
        let r = i64::from(t.reach);
        if !pts.iter().any(|&p| al::d2(p, (i64::from(t.x), i64::from(t.y))) <= r * r) {
            continue;
        }
        let us = world.enemy_units().iter().find(|e| e.handle == t.handle).map_or(0, |e| i64::from(aa_info(e.ty).speed));
        let pace = if us > 0 && speed > 0 { (us * 1000 / speed).min(1000) } else { PACE_UNKNOWN };
        out[n] = al::Chaser { x: i64::from(t.x), y: i64::from(t.y), reach: r, rate: i64::from(t.rate), pace, handle: t.handle };
        n += 1;
    }
    charge(COST_STEP * (st.live.n * pts.len()) as i64 + COST_STEP * 20 * n as i64 + COST_STEP * world.en_len as i64 * n as i64);
    n
}

/// The live fire, at most once a frame: every anti-air where it is now,
/// on the field's open tiles.
fn refresh_live(st: &mut State, world: &WorldView, frame: i32) {
    if st.live_at == frame || !st.have {
        return;
    }
    st.live.open = st.map.open;
    st.live.clear_fire();
    let touched = fill_threats(&mut st.live, world);
    st.live_at = frame;
    charge(COST_STEP * (al::NT as i64 * 2 + 2 * touched + 3 * (world.en_len + world.en_bld_len) as i64));
}

struct FireCache {
    seat: usize,
    epoch: i32,
    touched: i64,
    map: AirMap,
}

static mut FIRE_CACHE: FireCache = FireCache { seat: 0, epoch: 0, touched: 0, map: AirMap::EMPTY };

pub fn reset_fire_cache() {
    // SAFETY: scenario start, before the first query.
    unsafe { FIRE_CACHE.seat = 0; }
}

/// Every enemy anti-air of `world` (its tiles as they are);
/// the tiles covered.
fn fill_threats(map: &mut AirMap, world: &WorldView) -> i64 {
    let Some(g) = crate::grid_build::get(world) else {
        map.index.linear = true;
        return stamp_fire(map, world);
    };
    // SAFETY: single-threaded, stamp_fire does not re-enter the cache.
    let cache = unsafe { &mut *(&raw mut FIRE_CACHE) };
    if cache.seat == g.seat && cache.epoch == g.epoch {
        map.copy_fire(&cache.map);
    } else {
        cache.touched = stamp_fire(map, world);
        cache.map.copy_fire(map);
        cache.seat = g.seat;
        cache.epoch = g.epoch;
    }
    cache.touched
}

fn stamp_fire(map: &mut AirMap, world: &WorldView) -> i64 {
    let mut touched = 0;
    for e in world.enemy_units() {
        let Some(t) = unit_threat(world, e) else { continue };
        touched += map.add(t);
    }
    for b in world.enemy_buildings() {
        let Some(a) = anti_air(b.ty) else { continue };
        let fire = i64::from(world.enemies[b.owner as usize].fire_pct);
        touched += map.add(Threat {
            x: cx(b.cell) as i32,
            y: cy(b.cell) as i32,
            reach: a.reach + AA_MARGIN,
            rate: (i64::from(a.rate) * fire / 100 * FIRE_PCT / 100 * i64::from(b.hp.max(0)) / 100) as i32,
            handle: b.handle,
            unit: false,
        });
    }
    touched
}

/// A launch candidate: the target and the tree's rough net (the order in
/// which candidates get weighed side by side).
#[derive(Clone, Copy)]
struct Cand {
    rough: i64,
    tg: Tgt,
}

const CAND_EMPTY: Cand = Cand { rough: i64::MIN, tg: Tgt { handle: 0, ty: 0, cell: 0, w: 0, thp: 0, building: false, iso: false, m: al::MEND_NONE, rep: false } };

/// M2 S0 (ft/m2-s0 840b41b, ported onto T1b's launch): a sortie
/// candidate's numbers for the decision rows: its `net` (the rule's
/// order), target cell, jets sent and their value, gain, loss and the
/// target's worth.
#[derive(Clone, Copy)]
struct AirCand {
    net: i64,
    tcell: i64,
    n: usize,
    value: i64,
    gain: i64,
    loss: i64,
    worth: i64,
}

/// M2 S0: target candidates a sortie keeps (best `net` first), the
/// rule-score gap between neighbours (the rule's order as a score) and
/// the exploration's halving gap.
const AIR_K: usize = 4;
const AIR_GAP: i64 = 50;
const AIR_TAU: i64 = 50;

/// M2 S0 (item 3): seat `s`'s sortie target among the top `AIR_K` paying
/// candidates `top` (best `net` first: the rule's pick is the first): the
/// rule score of the `r`-th is `-AIR_GAP * r`, the action model (when
/// bound) corrects each row and the greedy choice is the best decision
/// score (`model_mode` 2/3); the log build explores and writes the
/// decision (`tk`, `cd`/`cx` per candidate, `xp`). Without the log build
/// and the model it is the rule's pick, with nothing more spent.
fn sortie_pick(s: usize, top: &[AirCand], frame: i32) -> usize {
    let m = top.len();
    let log = cfg!(not(feature = "play"));
    if m == 0 || (!log && !crate::model::ready(crate::model::ACTION)) {
        return 0;
    }
    let fam = crate::botlog::Fam::Air;
    let row = |r: usize| {
        let c = &top[r];
        crate::features::Row {
            fam,
            act: crate::botlog::Act::Go,
            n: crate::features::n16(c.n as i64),
            val: crate::features::u32c(c.value),
            bud: crate::features::u32c(c.gain),
            pri: crate::features::i32c(c.net),
            eta: None,
            def: crate::features::u32c(c.loss),
            en: crate::features::u32c(c.worth),
            rule: crate::features::i32c(-AIR_GAP * r as i64),
            ps: (c.gain.max(0) * 1000 / (c.gain.max(0) + c.loss.max(0)).max(1)) as u16,
            lo: crate::features::u32c(c.loss),
        }
    };
    let mut adj = [0i64; AIR_K];
    let scored = crate::model::ready(crate::model::ACTION) && {
        let mut x = [[0i8; crate::feat_logic::CAND_LEN]; AIR_K];
        for (r, xr) in x[..m].iter_mut().enumerate() {
            crate::model::pack(s, &row(r), xr);
        }
        crate::model::run(crate::model::ACTION, s, &x[..m], &mut adj[..m])
    };
    let score = |r: usize| {
        let rule = -AIR_GAP * r as i64;
        if scored { crate::model::score(rule, adj[r]) } else { rule }
    };
    let mut greedy = 0;
    if scored && crate::model::deciding() {
        for r in 1..m {
            if score(r) > score(greedy) {
                greedy = r;
            }
        }
    }
    let mut xc = [crate::xp_logic::XCand { score: 0, ok: false, fav: false }; AIR_K];
    for (r, x) in xc[..m].iter_mut().enumerate() {
        *x = crate::explore::cand(s, score(r), true, fam, true);
    }
    let pick = crate::explore::choose(s, &xc[..m], greedy, AIR_TAU);
    if log {
        use crate::engage_log::DCand;
        let mut cands = [DCand::NONE; AIR_K];
        for (r, d) in cands[..m].iter_mut().enumerate() {
            let (w, c) = (row(r), &top[r]);
            *d = DCand {
                act: w.act,
                tgt: c.tcell,
                net: score(r),
                // The part of `net` that is the model's (clamped): `net - adj` is the row's rule.
                adj: scored.then_some(score(r) + AIR_GAP * r as i64),
                ps: i64::from(w.ps),
                lo: c.loss,
                dur: 0,
                ok: true,
                n: c.n as i64,
                val: c.value,
                bud: c.gain,
                pri: c.net,
                eta: None,
                def: c.loss,
                en: c.worth,
            };
        }
        crate::engage_log::decision(s, frame, fam, &cands[..m], pick.k, Some(&pick));
    }
    pick.k.min(m - 1)
}

/// Picks the best paying target for `ready` and sends the jets it needs:
/// the `LAUNCH_SIDES` best by the tree's way are weighed from every side
/// (routes through the anti-air's gaps lose least), the best net per
/// distance flies.
fn launch(s: usize, st: &mut State, ready: &[usize], world: &WorldView, frame: i32) {
    let mut handles = [0i64; MAX_JETS];
    for (k, &i) in ready.iter().enumerate() {
        handles[k] = st.jets[i].handle;
    }
    let nr = ready.len();
    let j = jets_of(world, &handles[..nr]);
    let home = xy(st.root_cell);
    let same = st.scan_fields == st.fields && st.scan_nj == nr && st.scan_jets[..nr] == handles[..nr];
    if same && st.scan_n == 0 && frame < st.scan_idle {
        return;
    }
    if !same || st.scan_n == 0 {
        // A new scan: the rough pass (the tree's way out and back, the
        // fire around the target, `OVERSHOOT`) picks the targets to weigh.
        let start = st.rough_next.take().filter(|&(at, _)| same && at == world.frame).map_or(0, |(_, i)| i);
        let mut cands = if start == 0 { [CAND_EMPTY; LAUNCH_SIDES] } else { st.scan };
        let mut seen = 0;
        let next = target_page(st, world, start, crate::breaker::dense(), |tg| {
            seen += 1;
            if st.strikes.iter().any(|k| k.on && k.target == tg.handle) {
                return;
            }
            let at = xy(tg.cell);
            let Some(t) = al::tile_of(at.0, at.1) else { return };
            if !st.field.reached(t) {
                return;
            }
            let (mut n, mut sortie) = (0, 0);
            while n < j.n && sortie < tg.thp {
                sortie += j.dmg[n];
                n += 1;
            }
            if n == 0 || sortie <= 0 {
                return;
            }
            let hps: i64 = j.hp[..n].iter().sum::<i64>().max(1);
            let value: i64 = j.worth[..n].iter().sum();
            let lost = i64::from(st.field.lost[t]) * al::HP_REF * n as i64 / hps;
            let over = st.map.cover(at.0, at.1, usize::MAX, OVERSHOOT) * DWELL / hps;
            let (gain, loss) = al::weigh_mend(tg.w, sortie, tg.thp, value, lost, lost, over, tg.m);
            let rough = (gain - loss) * 100 / (60 + al::span(home, at));
            if let Some(m) = (0..LAUNCH_SIDES).min_by_key(|&m| cands[m].rough)
                && rough > cands[m].rough
            {
                cands[m] = Cand { rough, tg };
            }
        });
        charge(COST_STEP * st.map.n as i64 * seen);
        if let Some(i) = next {
            st.scan = cands;
            st.scan_n = 0;
            st.scan_fields = st.fields;
            st.scan_nj = nr;
            st.scan_jets[..nr].copy_from_slice(&handles[..nr]);
            st.rough_next = Some((world.frame, i));
            return;
        }
        cands.sort_unstable_by_key(|c| core::cmp::Reverse(c.rough));
        st.scan = cands;
        st.scan_n = cands.iter().filter(|c| c.rough > i64::MIN).count();
        st.scan_at = 0;
        st.scan_fields = st.fields;
        st.scan_nj = nr;
        st.scan_jets[..nr].copy_from_slice(&handles[..nr]);
        if st.scan_n == 0 {
            st.scan_idle = frame + SCAN_IDLE;
            return;
        }
    }
    // Side by side, a few targets a pass (the engine meters each
    // operation; a target's 8 sides cost ~30-50k).
    let mut did = 0;
    while st.scan_at < st.scan_n && did < SCAN_PER_PASS && spare(OPS_SIDES) {
        let m = st.scan_at;
        let tg = st.scan[m].tg;
        let mut rows = ROWS_EMPTY;
        st.scan_ev[m] = measured!("evaluate", evaluate(st, &j, &tg, None, &[], false, (0, al::K_TREE, al::K_TREE), None, &mut rows));
        st.scan_rows[m] = rows;
        st.scan_at += 1;
        did += 1;
    }
    if st.scan_at < st.scan_n {
        return;
    }
    // M2 S0: the best `AIR_K` by net, best first (ties: the first found
    // first); the rule's pick is the first.
    let mut top: [Option<(i64, Tgt, Eval)>; AIR_K] = [None; AIR_K];
    for m in 0..st.scan_n {
        let Some(e) = st.scan_ev[m] else { continue };
        let tg = st.scan[m].tg;
        if e.gain <= e.loss || st.strikes.iter().any(|k| k.on && k.target == tg.handle) {
            continue;
        }
        let net = (e.gain - e.loss) * 100 / (60 + al::span(home, xy(tg.cell)));
        let mut at = AIR_K;
        while at > 0 && top[at - 1].is_none_or(|b| net > b.0) {
            at -= 1;
        }
        if at < AIR_K {
            for q in (at + 1..AIR_K).rev() {
                top[q] = top[q - 1];
            }
            top[at] = Some((net, tg, e));
        }
    }
    // Every candidate's sides into the log (each scan's, at most one a
    // `SCAN_IDLE` while nothing pays).
    let launching = top[0].is_some() && st.strikes.iter().any(|s| !s.on);
    let id = if launching { i64::from(st.next_id + 1) } else { 0 };
    for m in 0..st.scan_n {
        if spare(OPS_LOG) {
            log_sides(id, &st.scan[m].tg, &st.scan_rows[m], 0, frame);
        }
    }
    st.scan_n = 0;
    st.scan_idle = frame + SCAN_IDLE;
    // M2 S0: the sortie's decision among the top candidates.
    let nt = top.iter().take_while(|x| x.is_some()).count();
    let best = if nt == 0 {
        None
    } else {
        let mut list = [AirCand { net: 0, tcell: 0, n: 0, value: 0, gain: 0, loss: 0, worth: 0 }; AIR_K];
        for (r, x) in top[..nt].iter().enumerate() {
            let Some((net, tg, e)) = *x else { continue };
            list[r] = AirCand { net, tcell: tg.cell, n: e.n, value: j.worth[..e.n].iter().sum(), gain: e.gain, loss: e.loss, worth: tg.w };
        }
        top[sortie_pick(s, &list[..nt], frame)]
    };
    // The target where it is now.
    let best = best.and_then(|(n, tg, e)| {
        let sk = Strike { target: tg.handle, building: tg.building, ..STRIKE_EMPTY };
        target_cell(&sk, world).map(|c| (n, Tgt { cell: c, ..tg }, e))
    });
    let Some((_, tg, e)) = best else { return };
    let Some(k) = st.strikes.iter().position(|s| !s.on) else { return };
    let at = xy(tg.cell);
    let mut turns = [(0i64, 0i64); MAX_TURNS];
    let nt = way_in(st, &e.ap, &mut turns);
    st.next_id += 1;
    let mut sk = Strike {
        on: true,
        id: st.next_id,
        target: tg.handle,
        tty: tg.ty,
        tcell: tg.cell,
        building: tg.building,
        iso: tg.iso,
        nt: nt as u8,
        launched: frame,
        sent: e.n as i32,
        gain: e.gain,
        loss: e.loss,
        way: e.ap.inn.lost,
        straight: st.map.lost_straight(home, at),
        dir: e.ap.dir,
        kin: e.ap.inn.kind,
        kout: e.ap.out.kind,
        plan_tc: tg.cell,
        planned: frame,
        plan_fields: st.fields,
        touched: false,
        ..STRIKE_EMPTY
    };
    for (i, p) in turns[..nt].iter().enumerate() {
        sk.turns[i] = (p.0 as i16, p.1 as i16);
    }
    st.strikes[k] = sk;
    for &o in &j.order[..e.n] {
        let i = ready[o];
        st.jets[i].leg = L_OUT;
        st.jets[i].strike = k as u8 + 1;
        st.jets[i].turn = 0;
        st.jets[i].since = frame;
        st.jets[i].kout = e.ap.out.kind;
    }
    st.launches += 1;
    st.sent += e.n as i32;
    st.iso += i32::from(tg.iso);
    let mut buf = [0u8; 32];
    let mut line = Line::new();
    line
        .text("SC air launch f=")
        .num(i64::from(frame))
        .kv("id", i64::from(sk.id))
        .text(" tgt=")
        .text(type_name(tg.ty, &mut buf))
        .text(" at=")
        .cell(tg.cell)
        .kv("n", e.n as i64)
        .kv("gain", e.gain)
        .kv("loss", e.loss)
        .kv("side", i64::from(e.ap.dir))
        .kv("gap", e.gap)
        .kv("in", e.ap.inn.lost)
        .kv("fire", e.ap.fire)
        .kv("out", e.ap.out.lost)
        .kv("kin", i64::from(e.ap.inn.kind))
        .kv("kout", i64::from(e.ap.out.kind))
        .kv("straight", sk.straight)
        .kv("iso", i64::from(tg.iso))
        .text(" turns=");
    for p in &turns[..nt] {
        line.num(p.0).text(",").num(p.1).text(";");
    }
    line.log();
}

/// Tactics pass: the field search, each strike re-planned on the live
/// fire when it changed, and each jet flying for a strike.
pub fn tactics(s: usize, ops: &Ops, world: &WorldView, exec: &mut Exec, frame: i32) {
    let Some(st) = state(s) else { return };
    measured!("airfield", field_step(s, st, world, frame));
    if !crate::commit::room(180_000) { return; }
    if !st.active() {
        return;
    }
    refresh_live(st, world, frame);
    let members = ops.members(OP_AIR, frame);
    for k in 0..MAX_STRIKES {
        if !crate::commit::room(195_000) { return; }
        if st.strikes[k].on && st.have {
            steer(st, k, world, frame);
        }
    }
    for k in 0..st.n {
        let j = st.jets[k];
        if j.leg == L_IDLE || j.strike == 0 {
            continue;
        }
        let Some(&i) = members.iter().find(|&&i| world.own[i as usize].handle == j.handle) else { continue };
        let u = world.own[i as usize];
        charge(COST_GET * 2 + COST_STEP * 20);
        let t = Techno(u.handle);
        let airborne = get(t, Prop::Layer).unwrap_or(3) >= Layer::Air as i64;
        let sk_at = usize::from(j.strike - 1);
        let p = xy(u.cell);
        if airborne && let Some(tile) = al::tile_of(p.0, p.1) {
            let f = st.map.fire[tile];
            let sk = &mut st.strikes[sk_at];
            sk.exp += i64::from(f) * 15 / al::HP_REF;
            sk.hot = sk.hot.max(f);
        }
        if !crate::commit::room(70_000) { return; }
        let leg = fly(st, k, &u, airborne, world, exec, frame);
        if leg != j.leg {
            st.jets[k].leg = leg;
            st.jets[k].since = frame;
        }
        if leg == L_IDLE {
            st.jets[k].strike = 0;
            st.landed += 1;
        }
    }
    #[cfg(feature = "airtrace")]
    trace(st, members, world, frame);
}

/// Strike `k` on the live fire: when the way it has left to fly got
/// hotter, the field was rebuilt, its target moved or a new chaser came
/// in, it is weighed again from where its lead jet is now: from every
/// side, by every route. It flies on (maybe another way or side) while
/// that beats turning home now. Else its jets turn home, and on the
/// passes after (one target a pass: the engine meters each operation) the
/// nearest other targets are weighed from where they are: the first that
/// beats going home is struck instead.
fn steer(st: &mut State, k: usize, world: &WorldView, frame: i32) {
    let sk = st.strikes[k];
    let seeking = sk.seek_at < sk.nseek;
    let mut lead: Option<(i64, i64)> = None;
    let mut lead_turn = usize::MAX;
    let mut pts = [(0i64, 0i64); MAX_JETS];
    let mut np = 0;
    let mut loaded = [0i64; MAX_JETS];
    let mut nl = 0;
    for jt in st.jets[..st.n].iter().filter(|j| usize::from(j.strike) == k + 1) {
        let Some(u) = world.own_units().iter().find(|u| u.handle == jt.handle) else { continue };
        pts[np] = xy(u.cell);
        np += 1;
        let flying = jt.leg == L_OUT || jt.leg == L_ATTACK || seeking && jt.leg == L_HOME;
        if !flying {
            continue;
        }
        charge(COST_GET);
        if get(Techno(jt.handle), Prop::Ammo).unwrap_or(0) <= 0 {
            continue;
        }
        loaded[nl] = jt.handle;
        nl += 1;
        // The lead: the first jet still on its way in, else any.
        if lead.is_none() || jt.leg == L_OUT && lead_turn == usize::MAX {
            lead = Some(xy(u.cell));
            lead_turn = if jt.leg == L_OUT { usize::from(jt.turn) } else { usize::MAX };
        }
    }
    charge(COST_STEP * 4 * (st.n * world.own_len) as i64);
    let Some(lead) = lead else { return };
    let j = jets_of(world, &loaded[..nl]);
    let id = i64::from(sk.id);
    if seeking {
        seek(st, k, &j, lead, &pts[..np], &loaded[..nl], world, frame);
        return;
    }
    let Some(tc) = target_cell(&sk, world) else { return };
    let mut ch = [al::Chaser { x: 0, y: 0, reach: 0, rate: 0, pace: 0, handle: 0 }; al::MAX_CHASERS];
    let nc = chase(st, world, &pts[..np], sk.target, j.speed, &mut ch);
    let chasers = &ch[..nc];
    // The routes leave out the target's own fire (`evaluate` adds it).
    let own = st.live.threats[..st.live.n].iter().position(|x| x.handle == sk.target);
    let sky = al::Sky { map: &st.live, chasers, skip: own.unwrap_or(usize::MAX) };
    // The way left: the turns still ahead, the approach point, the run.
    let a = approach_point(tc, sk.dir);
    let mut left = 0;
    let mut from = lead;
    let mut along = 0;
    let last = usize::from(sk.nt).max(1) - 1;
    for t in lead_turn.min(last)..last {
        let to = (i64::from(sk.turns[t].0), i64::from(sk.turns[t].1));
        let (l, c) = al::seg_lost(&sky, from, to, along);
        (left, along, from) = (left + l, along + c, to);
    }
    let (l, c) = al::seg_lost(&sky, from, a, along);
    left += l;
    along += c;
    let (keep_lost, keep_cells) = (left, along);
    let tcxy = xy(tc);
    let (dx, dy) = al::DIRS[usize::from(sk.dir) % 8];
    let past = (tcxy.0 - dx * i64::from(OVERSHOOT) / 10, tcxy.1 - dy * i64::from(OVERSHOOT) / 10);
    left += al::pass_fire(&sky, a, past, along) * DWELL / al::HP_REF;
    // The threats on the way left (its turns, the approach point, the run).
    let mut way = [(0i64, 0i64); MAX_TURNS + 3];
    let mut nw = 0;
    way[nw] = lead;
    nw += 1;
    for t in lead_turn.min(last)..last {
        way[nw] = (i64::from(sk.turns[t].0), i64::from(sk.turns[t].1));
        nw += 1;
    }
    way[nw] = a;
    way[nw + 1] = past;
    nw += 2;
    let touch = al::touch_hash(&sky, &way[..nw]);
    charge(COST_STEP * 3 * (along + 40) * (1 + nc as i64) + COST_STEP * 12 * (nw * st.live.n) as i64);
    let why = if st.fields != sk.plan_fields {
        1
    } else if sk.touched && touch != sk.touch {
        2
    } else if al::d2(xy(tc), xy(sk.plan_tc)) > TURN_NEAR * TURN_NEAR {
        3
    } else if nc > sk.plan_chasers {
        4
    } else {
        0
    };
    st.strikes[k].tcell = tc;
    if why == 0 || !spare(OPS_SIDES_FLYING + OPS_HOME_LEG) {
        // Nothing new, or no operations left this pass (the trigger
        // stands: weighed next pass).
        if why == 0 {
            st.strikes[k].touch = touch;
            st.strikes[k].touched = true;
        }
        return;
    }
    st.replans += 1;
    st.strikes[k].replans += 1;
    let tg = Tgt { handle: sk.target, ty: sk.tty, cell: tc, w: 0, thp: 0, building: sk.building, iso: sk.iso, m: al::MEND_NONE, rep: false };
    let tg = target_now(st, world, &tg).unwrap_or(tg);
    let mut rows = ROWS_EMPTY;
    let keep = al::Leg { kind: al::K_KEEP, via: a, lost: keep_lost, cells: keep_cells };
    let cont = measured!("evaluate", evaluate(st, &j, &tg, Some(lead), chasers, true, (sk.dir, al::K_KEEP, sk.kout), Some(keep), &mut rows));
    log_sides(id, &tg, &rows, nc, frame);
    // Turning home now: the way home from the lead, chasers and all.
    let tree_from = al::tile_of(lead.0, lead.1).and_then(|t| al::nearest_reached(&st.field, t, HOME_RINGS));
    let hl = al::home_leg(&st.field, &al::Sky { map: &st.live, chasers, skip: usize::MAX }, lead, xy(st.root_cell), tree_from, sk.kout, &on_map);
    let home_loss = jets_risk(&j, j.n, hl.lost * al::HP_REF * j.n as i64 / j.hp[..j.n].iter().sum::<i64>().max(1));
    let go = cont.filter(|e| e.gain - e.loss > -home_loss);
    // The nearest other targets, weighed on the passes after if this one
    // no longer pays.
    let mut near = [(i64::MAX, 0i64); RETARGETS];
    if go.is_none() {
        each_target(st, world, |t| {
            if t.handle == sk.target || st.strikes.iter().any(|x| x.on && x.target == t.handle) {
                return;
            }
            let d = al::d2(lead, xy(t.cell));
            if let Some(m) = (0..RETARGETS).max_by_key(|&m| near[m].0)
                && d < near[m].0
            {
                near[m] = (d, t.handle);
            }
        });
        near.sort_unstable_by_key(|x| x.0);
    }
    let nseek = near.iter().filter(|x| x.0 != i64::MAX).count();
    let mut buf = [0u8; 32];
    Line::new()
        .text("SC air replan f=")
        .num(i64::from(frame))
        .kv("id", id)
        .kv("why", why)
        .text(" lead=")
        .num(lead.0)
        .text(",")
        .num(lead.1)
        .text(" tgt=")
        .text(type_name(sk.tty, &mut buf))
        .text(" at=")
        .cell(tc)
        .kv("left", left)
        .kv("chasers", nc as i64)
        .kv("gain", cont.map_or(-1, |e| e.gain))
        .kv("loss", cont.map_or(-1, |e| e.loss))
        .kv("gap", cont.map_or(-1, |e| e.gap))
        .kv("side", cont.map_or(-1, |e| i64::from(e.ap.dir)))
        .kv("home", home_loss)
        .kv("hkind", i64::from(hl.kind))
        .text(if go.is_some() { " act=go" } else if nseek > 0 { " act=seek" } else { " act=home" })
        .log();
    let sk = &mut st.strikes[k];
    sk.planned = frame;
    sk.plan_fields = st.fields;
    sk.plan_chasers = nc;
    sk.plan_tc = tc;
    sk.touched = false;
    let Some(e) = go else {
        // Home; the nearby targets get weighed while the jets turn.
        st.aborts += 1;
        sk.nseek = nseek as u8;
        sk.seek_at = 0;
        for (m, x) in near.iter().take(nseek).enumerate() {
            sk.seek[m] = x.1;
        }
        for jt in st.jets[..st.n].iter_mut().filter(|j| usize::from(j.strike) == k + 1) {
            if jt.leg == L_OUT || jt.leg == L_ATTACK {
                jt.leg = L_HOME;
                jt.since = frame;
                jt.kout = hl.kind;
            }
        }
        return;
    };
    // The way it flies kept, or a new one (another side or route).
    let moved = e.ap.inn.kind != al::K_KEEP;
    sk.dir = e.ap.dir;
    sk.kout = e.ap.out.kind;
    if moved {
        sk.kin = e.ap.inn.kind;
    }
    if moved {
        sk.reroutes += 1;
        st.reroutes += 1;
        set_way_in(st, k, &e.ap, &[], frame);
    }
}

/// Strike `k`'s way in from where its jets are now: the detour's turn (if
/// any), then the approach point. Its jets on the way in (and `also`)
/// fly it from its first turn.
fn set_way_in(st: &mut State, k: usize, ap: &al::Approach, also: &[i64], frame: i32) {
    let sk = &mut st.strikes[k];
    let mut nt = 1;
    if ap.inn.kind != al::K_DIRECT && ap.inn.kind != al::K_TREE {
        sk.turns[0] = (ap.inn.via.0 as i16, ap.inn.via.1 as i16);
        nt = 2;
    }
    sk.turns[nt - 1] = (ap.to.0 as i16, ap.to.1 as i16);
    sk.nt = nt as u8;
    for jt in st.jets[..st.n].iter_mut().filter(|j| usize::from(j.strike) == k + 1) {
        if jt.leg == L_OUT || also.contains(&jt.handle) {
            jt.leg = L_OUT;
            jt.turn = 0;
            jt.since = frame;
            jt.kout = ap.out.kind;
        }
    }
}

/// A strike turned home weighs the next of its nearby targets (one a
/// pass) from where its lead is; the first that beats going home is
/// struck by its loaded jets.
#[allow(clippy::too_many_arguments)]
fn seek(st: &mut State, k: usize, j: &Jets, lead: (i64, i64), pts: &[(i64, i64)], loaded: &[i64], world: &WorldView, frame: i32) {
    if !spare(OPS_SIDES_FLYING + OPS_HOME_LEG) {
        return;
    }
    let sk = st.strikes[k];
    let handle = sk.seek[usize::from(sk.seek_at)];
    st.strikes[k].seek_at += 1;
    let mut found: Option<Tgt> = None;
    each_target(st, world, |t| {
        if t.handle == handle {
            found = Some(t);
        }
    });
    let Some(t) = found else { return };
    if st.strikes.iter().any(|x| x.on && x.target == t.handle) {
        return;
    }
    let mut ch = [al::Chaser { x: 0, y: 0, reach: 0, rate: 0, pace: 0, handle: 0 }; al::MAX_CHASERS];
    let nc = chase(st, world, pts, t.handle, j.speed, &mut ch);
    let mut rows = ROWS_EMPTY;
    let ev = measured!("evaluate", evaluate(st, j, &t, Some(lead), &ch[..nc], true, (0, al::K_DIRECT, al::K_TREE), None, &mut rows));
    let tree_from = al::tile_of(lead.0, lead.1).and_then(|t| al::nearest_reached(&st.field, t, HOME_RINGS));
    let hl = al::home_leg(&st.field, &al::Sky { map: &st.live, chasers: &ch[..nc], skip: usize::MAX }, lead, xy(st.root_cell), tree_from, al::K_TREE, &on_map);
    let id = i64::from(sk.id);
    log_sides(id, &t, &rows, nc, frame);
    let home_loss = jets_risk(j, j.n, hl.lost * al::HP_REF * j.n as i64 / j.hp[..j.n].iter().sum::<i64>().max(1));
    let go = ev.filter(|e| e.gain - e.loss > -home_loss);
    let mut buf = [0u8; 32];
    Line::new()
        .text("SC air seek f=")
        .num(i64::from(frame))
        .kv("id", id)
        .kv("try", i64::from(sk.seek_at))
        .text(" tgt=")
        .text(type_name(t.ty, &mut buf))
        .text(" at=")
        .cell(t.cell)
        .kv("gain", ev.map_or(-1, |e| e.gain))
        .kv("loss", ev.map_or(-1, |e| e.loss))
        .kv("gap", ev.map_or(-1, |e| e.gap))
        .kv("home", home_loss)
        .text(if go.is_some() { " act=retarget" } else { " act=next" })
        .log();
    let Some(e) = go else { return };
    let sk = &mut st.strikes[k];
    sk.target = t.handle;
    sk.tty = t.ty;
    sk.tcell = t.cell;
    sk.plan_tc = t.cell;
    sk.building = t.building;
    sk.iso = t.iso;
    sk.killed = false;
    sk.gain = e.gain;
    sk.loss = e.loss;
    sk.dir = e.ap.dir;
    sk.kin = e.ap.inn.kind;
    sk.kout = e.ap.out.kind;
    sk.planned = frame;
    sk.plan_fields = st.fields;
    sk.plan_chasers = nc;
    sk.touched = false;
    sk.nseek = 0;
    sk.seek_at = 0;
    sk.retargets += 1;
    st.retargets += 1;
    set_way_in(st, k, &e.ap, loaded, frame);
}

/// `tg` as it is now (worth, health), if still a target.
fn target_now(st: &State, world: &WorldView, tg: &Tgt) -> Option<Tgt> {
    let mut got = None;
    each_target(st, world, |t| {
        if t.handle == tg.handle {
            got = Some(t);
        }
    });
    got
}

/// Where the strike's target is now (it moves), if it is still there.
fn target_cell(sk: &Strike, world: &WorldView) -> Option<i64> {
    charge(COST_STEP * (world.en_len + world.en_bld_len) as i64 / 4);
    if sk.building {
        world.enemy_buildings().iter().find(|b| b.handle == sk.target).map(|b| b.cell)
    } else {
        world.enemy_units().iter().find(|e| e.handle == sk.target).map(|e| e.cell)
    }
}

/// One jet's step; returns its leg now.
fn fly(st: &mut State, k: usize, u: &crate::perception::OwnUnit, airborne: bool, world: &WorldView, exec: &mut Exec, frame: i32) -> u8 {
    let j = st.jets[k];
    let sk_at = usize::from(j.strike - 1);
    let p = xy(u.cell);
    match j.leg {
        L_OUT => {
            let sk = st.strikes[sk_at];
            let Some(tc) = target_cell(&sk, world) else {
                return L_HOME;
            };
            st.strikes[sk_at].tcell = tc;
            if frame - sk.launched > OUT_TIMEOUT {
                st.aborts += 1;
                return L_HOME;
            }
            let mut turn = usize::from(j.turn);
            let last = usize::from(sk.nt).max(1) - 1;
            while turn < last {
                let (tx, ty) = sk.turns[turn];
                if al::d2(p, (i64::from(tx), i64::from(ty))) > TURN_NEAR * TURN_NEAR {
                    break;
                }
                turn += 1;
            }
            st.jets[k].turn = turn as u8;
            // The last turn is the approach point of the strike's side,
            // where the target is now; there (or within reach of the
            // target on the way to it) the jet is sent at the target.
            let a = approach_point(tc, sk.dir);
            if turn == last && (al::d2(p, a) <= TURN_NEAR * TURN_NEAR || al::d2(p, xy(tc)) <= STRIKE_NEAR * STRIKE_NEAR) {
                exec.issue(u.handle, Command::Attack, sk.target, frame, true);
                return L_ATTACK;
            }
            let to = if turn == last { a } else { (i64::from(sk.turns[turn].0), i64::from(sk.turns[turn].1)) };
            exec.issue(u.handle, Command::Move, cell(to), frame, false);
            L_OUT
        }
        L_ATTACK => {
            let sk = st.strikes[sk_at];
            charge(COST_GET);
            let fired = get(Techno(u.handle), Prop::Ammo).unwrap_or(0) <= 0;
            if target_cell(&sk, world).is_none() || fired || frame - j.since > ATTACK_TIMEOUT {
                return L_HOME;
            }
            if u.mission != Mission::Attack as i8 && frame - j.since >= 30 {
                exec.issue(u.handle, Command::Attack, sk.target, frame, false);
            }
            L_ATTACK
        }
        L_HOME => {
            if !airborne {
                return L_IDLE;
            }
            let root = xy(st.root_cell);
            // Off the field's box (it flew past its edge since the
            // field was built): home by the nearest reached tile, not
            // straight to the airfield across whatever fire lies between.
            let tree_from = al::tile_of(p.0, p.1).and_then(|t| al::nearest_reached(&st.field, t, HOME_RINGS));
            // The way home on the live fire, away from what chases it:
            // the tree's, straight, or a detour (ties keep the last).
            // Weighed every other pass (a jet's five ways cost ~15k engine
            // operations), each pass while something chases it or at a
            // detour's turn.
            let mut kind = j.kout;
            let mut via = (i64::from(j.via.0), i64::from(j.via.1));
            if st.live_at == frame && spare(OPS_HOME_LEG) {
                let mut ch = [al::Chaser { x: 0, y: 0, reach: 0, rate: 0, pace: 0, handle: 0 }; al::MAX_CHASERS];
                let speed = jet_stats(world, u.handle).3;
                let nc = chase(st, world, &[p], 0, speed, &mut ch);
                let at_turn = kind != al::K_TREE && kind != al::K_DIRECT && al::d2(p, via) <= TURN_NEAR * TURN_NEAR;
                if nc > 0 || at_turn || (frame / 15 + k as i32) % 2 == 0 {
                    let leg = al::home_leg(&st.field, &al::Sky { map: &st.live, chasers: &ch[..nc], skip: usize::MAX }, p, root, tree_from, j.kout, &on_map);
                    charge(COST_STEP * 6 * (al::span(p, root) + 40) * (1 + nc as i64));
                    if leg.kind != j.kout || nc > 0 {
                        Line::new()
                            .text("SC air egress f=")
                            .num(i64::from(frame))
                            .kv("jet", u.handle)
                            .text(" at=")
                            .num(p.0)
                            .text(",")
                            .num(p.1)
                            .kv("kind", i64::from(leg.kind))
                            .kv("was", i64::from(j.kout))
                            .kv("lost", leg.lost)
                            .kv("cells", leg.cells)
                            .kv("chasers", nc as i64)
                            .kv("pace", if nc > 0 { ch[0].pace } else { -1 })
                            .log();
                    }
                    (kind, via) = (leg.kind, leg.via);
                    st.jets[k].kout = kind;
                    st.jets[k].via = (via.0 as i16, via.1 as i16);
                }
            }
            let near_home = al::d2(p, root) <= 2 * al::TILE * 2 * al::TILE;
            let next = match kind {
                al::K_TREE => tree_from.and_then(|t| al::next_home(&st.field, &st.map, t, LEG, chain_buf())),
                al::K_DIRECT => Some((root, true)),
                _ => Some((via, false)),
            };
            match next {
                Some((c, _)) if !near_home => {
                    exec.issue(u.handle, Command::Move, cell(c), frame, false);
                    L_HOME
                }
                _ => {
                    // The airfield: it lands there.
                    if st.airfield != 0 {
                        exec.issue(u.handle, Command::Enter, st.airfield, frame, true);
                    }
                    L_LAND
                }
            }
        }
        L_LAND => {
            if !airborne || frame - j.since > LAND_TIMEOUT {
                L_IDLE
            } else {
                L_LAND
            }
        }
        _ => L_IDLE,
    }
}

#[cfg(feature = "airtrace")]
fn trace(st: &State, members: &[u16], world: &WorldView, frame: i32) {
    for sk in st.strikes.iter().filter(|s| s.on) {
        let k = st.strikes.iter().position(|x| x.id == sk.id).unwrap_or(0);
        let mut line = Line::new();
        line.text("SC air pos f=").num(i64::from(frame)).kv("id", i64::from(sk.id)).text(" jets=");
        for j in st.jets[..st.n].iter().filter(|j| usize::from(j.strike) == k + 1) {
            if let Some(&i) = members.iter().find(|&&i| world.own[i as usize].handle == j.handle) {
                let c = world.own[i as usize].cell;
                let f = al::tile_of(cx(c), cy(c)).map_or(0, |t| st.map.fire[t]);
                let hp = world.own[i as usize].hp;
                line.num(i64::from(j.leg)).text("@").cell(c).text("/").num(i64::from(f)).text("/h").num(i64::from(hp)).text(";");
            }
        }
        line.log();
    }
}

// ------------------------------------------------------------- Field

/// The field search: a few tiles a pass; a new search when the seat's
/// field is old and no other seat's search runs.
fn field_step(s: usize, st: &mut State, world: &WorldView, frame: i32) {
    let w = work();
    if w.seat == s + 1 {
        if !has_room(POPS as i64 * 400) {
            return;
        }
        let mut n = 0;
        while n < POPS && !w.field.done && crate::commit::room(90_000) {
            n += w.field.step(&w.map, &mut w.heap, (POPS - n).min(8));
        }
        charge(COST_STEP * 80 * n as i64);
        if w.field.done {
            // SAFETY-free copies of the finished buffers.
            st.map.copy_fire(&w.map);
            st.map.open = w.map.open;
            st.field.dist = w.field.dist;
            st.field.came = w.field.came;
            st.field.lost = w.field.lost;
            st.field.root = w.field.root;
            st.field.done = true;
            st.field.pops = w.field.pops;
            st.have = true;
            st.built_at = w.started;
            st.root_cell = w.root_cell;
            st.fields += 1;
            w.seat = 0;
            #[cfg(feature = "airtrace")]
            // SAFETY: single-threaded trace scratch.
            unsafe {
                let ws = &*(&raw const loss_trace::WSNAP);
                let sn = &mut (*(&raw mut loss_trace::SNAPS))[s];
                sn.handles = ws.handles;
                sn.n = ws.n;
                sn.frame = ws.frame;
            }
            charge(COST_STEP * al::NT as i64 * 3);
            Line::new()
                .text("SC air field f=")
                .num(i64::from(frame))
                .kv("seat", s as i64)
                .text(" root=")
                .cell(st.root_cell)
                .kv("pops", i64::from(st.field.pops))
                .kv("threats", st.map.n as i64)
                .kv("took", i64::from(frame - w.started))
                .log();
            #[cfg(feature = "airtrace")]
            {
                for x in &st.map.threats[..st.map.n] {
                    Line::new()
                        .text("SC air threat f=")
                        .num(i64::from(frame))
                        .kv("built", i64::from(st.built_at))
                        .kv("h", x.handle)
                        .kv("x", i64::from(x.x))
                        .kv("y", i64::from(x.y))
                        .kv("r", i64::from(x.reach))
                        .kv("f", i64::from(x.rate))
                        .kv("unit", i64::from(x.unit))
                        .log();
                }
            }
        }
        return;
    }
    if w.seat != 0 || st.n == 0 {
        return;
    }
    if st.have && frame - st.built_at < FIELD_EVERY && (frame - st.built_at < FIELD_MIN || !stale(&st.map, world)) {
        return;
    }
    let Some(field) = world.own_bld[..world.own_bld_len].iter().find(|b| is_airfield(b.ty)) else { return };
    if !has_room(80_000) || !crate::commit::room(185_000) {
        return;
    }
    // The map: bounds of everything known, then every anti-air threat.
    let mut bounds = Bounds::NONE;
    for c in world.own_units().iter().map(|u| u.cell).chain(world.own_bld[..world.own_bld_len].iter().map(|b| b.cell)) {
        if crate::util::on_map_cell(c) {
            bounds.add(cx(c), cy(c));
        }
    }
    for c in world.enemy_units().iter().map(|e| e.cell).chain(world.enemy_buildings().iter().map(|b| b.cell)) {
        if crate::util::on_map_cell(c) {
            bounds.add(cx(c), cy(c));
        }
    }
    bounds.grow(BOUNDS_MARGIN);
    w.map.reset(&bounds);
    close_off_map(&mut w.map);
    if !crate::commit::room(175_000) { return; }
    let touched = fill_threats(&mut w.map, world);
    #[cfg(feature = "airtrace")]
    snap_rebuild(s, world, frame);
    let root = xy(field.cell);
    let Some(rt) = al::tile_of(root.0, root.1) else { return };
    w.map.open[rt] = true;
    w.field.start(&mut w.heap, rt);
    w.seat = s + 1;
    w.started = frame;
    w.root_cell = field.cell;
    w.airfield = field.handle;
    charge(COST_STEP * (al::NT as i64 * 6 + 2 * touched + 3 * (world.en_len + world.en_bld_len + world.own_len) as i64));
}

// ------------------------------------------------------------- Events

/// A kill: credited when the killer is one of a seat's strike jets.
pub fn on_kill(victim: i64, killer: i64, value: i64) -> bool {
    #[cfg(feature = "airtrace")]
    note_loss(victim, killer);
    for s in 0..SEATS {
        let Some(st) = state(s) else { continue };
        for k in 0..MAX_STRIKES {
            if st.strikes[k].on && st.strikes[k].target == victim {
                st.strikes[k].killed = true;
            }
        }
        let Some(j) = st.jets[..st.n].iter().find(|j| j.handle == killer && killer != 0) else { continue };
        st.kills += 1;
        st.kill_value += value;
        if j.strike != 0 {
            st.strikes[usize::from(j.strike - 1)].kills += 1;
        }
        return true;
    }
    false
}

/// The status line.
pub fn status(s: usize, frame: i32) {
    let Some(st) = state(s) else { return };
    if st.n == 0 && st.launches == 0 {
        return;
    }
    Line::new()
        .text("SC air f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("jets", st.n as i64)
        .kv("fields", i64::from(st.fields))
        .kv("launch", i64::from(st.launches))
        .kv("sent", i64::from(st.sent))
        .kv("lost", i64::from(st.lost))
        .kv("kills", i64::from(st.kills))
        .kv("kv", st.kill_value)
        .kv("iso", i64::from(st.iso))
        .kv("abort", i64::from(st.aborts))
        .kv("replan", i64::from(st.replans))
        .kv("reroute", i64::from(st.reroutes))
        .kv("retarget", i64::from(st.retargets))
        .kv("landed", i64::from(st.landed))
        .kv("exp", st.exp)
        .log();
}

// ------------------------------------------------------------- Loss trace

/// airtrace: what each lost jet's killer was to the lane: its type, where,
/// whether perception lists it now, whether it was listed when the seat's
/// field was last rebuilt, whether that map counts it, and what
/// `anti_air` and the type facts say of it.
#[cfg(feature = "airtrace")]
mod loss_trace {
    pub const SNAP: usize = 1024;
    pub struct Snap {
        pub handles: [i64; SNAP],
        pub n: usize,
        pub frame: i32,
    }
    /// The field search under way's snapshot, and each seat's installed one.
    pub static mut WSNAP: Snap = Snap { handles: [0; SNAP], n: 0, frame: 0 };
    pub static mut SNAPS: [Snap; super::SEATS] = [const { Snap { handles: [0; SNAP], n: 0, frame: 0 } }; super::SEATS];
    pub static mut PENDING: [(i64, i64, i32); 16] = [(0, 0, 0); 16];
    pub static mut NP: usize = 0;
}

#[cfg(feature = "airtrace")]
fn snap_rebuild(_s: usize, world: &WorldView, frame: i32) {
    // SAFETY: single-threaded trace scratch.
    let sn = unsafe { &mut *(&raw mut loss_trace::WSNAP) };
    sn.n = 0;
    sn.frame = frame;
    for h in world.enemy_units().iter().map(|e| e.handle).chain(world.enemy_buildings().iter().map(|b| b.handle)) {
        if sn.n < loss_trace::SNAP {
            sn.handles[sn.n] = h;
            sn.n += 1;
        }
    }
}

#[cfg(feature = "airtrace")]
fn note_loss(victim: i64, killer: i64) {
    let ours = (0..SEATS).any(|s| state(s).is_some_and(|st| st.jets[..st.n].iter().any(|j| j.handle == victim)));
    if !ours {
        return;
    }
    // SAFETY: single-threaded trace scratch.
    unsafe {
        if loss_trace::NP < 16 {
            loss_trace::PENDING[loss_trace::NP] = (victim, killer, 0);
            loss_trace::NP += 1;
        }
    }
}

#[cfg(feature = "airtrace")]
fn log_losses(s: usize, st: &State, world: &WorldView) {
    // SAFETY: single-threaded trace scratch.
    let (pending, np, sn) = unsafe { (&mut *(&raw mut loss_trace::PENDING), &mut *(&raw mut loss_trace::NP), &(*(&raw const loss_trace::SNAPS))[s]) };
    let mut keep = 0;
    for i in 0..*np {
        let (victim, killer, _) = pending[i];
        if !st.jets[..st.n].iter().any(|j| j.handle == victim) {
            pending[keep] = pending[i];
            keep += 1;
            continue;
        }
        let t = Techno(killer);
        let ty = get(t, Prop::Type).unwrap_or(0);
        let kcell = get(t, Prop::Cell).unwrap_or(0);
        let unit = world.enemy_units().iter().find(|e| e.handle == killer);
        let bld = world.enemy_buildings().iter().find(|b| b.handle == killer);
        let ty = if ty != 0 { ty } else { unit.map(|e| e.ty).or(bld.map(|b| b.ty)).unwrap_or(0) };
        let threat = st.map.threats[..st.map.n].iter().find(|x| x.handle == killer);
        let info = type_info(ty);
        let a = aa_info(ty);
        let mut buf = [0u8; 32];
        Line::new()
            .text("SC air loss f=")
            .num(i64::from(world.frame))
            .kv("seat", s as i64)
            .kv("jet", victim)
            .kv("killer", killer)
            .text(" kty=")
            .text(if ty == 0 { "?" } else { type_name(ty, &mut buf) })
            .text(" kat=")
            .cell(kcell)
            .log();
        Line::new()
            .text("SC air loss2 jet=")
            .num(victim)
            .kv("en_now", i64::from(unit.is_some()))
            .kv("bld_now", i64::from(bld.is_some()))
            .kv("in_snap", i64::from(sn.handles[..sn.n].contains(&killer)))
            .kv("snap_f", i64::from(sn.frame))
            .kv("snap_n", sn.n as i64)
            .kv("built_at", i64::from(st.built_at))
            .kv("in_map", i64::from(threat.is_some()))
            .kv("map_reach", threat.map_or(-1, |x| i64::from(x.reach)))
            .kv("map_rate", threat.map_or(-1, |x| i64::from(x.rate)))
            .kv("anti_air", i64::from(anti_air(ty).is_some()))
            .kv("armed", i64::from(info.has(F_ARMED)))
            .kv("hits", i64::from(info.hits))
            .kv("reach", i64::from(a.reach))
            .kv("rate", i64::from(a.rate))
            .kv("en_len", world.en_len as i64)
            .kv("en_bld_len", world.en_bld_len as i64)
            .log();
    }
    *np = keep;
}
