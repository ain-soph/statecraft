//! ft/k-crew K-02 (DESIGN §6 row 36, FASTTRACK §4e): repair IFVs. An
//! engineer in an IFV turns its gun into `RepairBullet`; with bot seats
//! keeping their own targets (keeps-ally, local engine), an `Attack` on
//! our own damaged vehicle mends it.
//!
//! Up to `MAX_MEDICS` medics (one per `PER_MEDIC` damaged vehicles): an
//! engineer on foot near home boards the nearest empty idle IFV (or an
//! IFV that already has one is taken as it is). Both roster members belong
//! to `OP_MEND`. The handle reservation also covers support-only engineers
//! outside the roster while boarding.
//!
//! Each tactics pass a medic takes the most hurt vehicle within `REACH`
//! cells it can reach without driving over or next to an enemy vehicle
//! (H3: its repair shots would mend them): `Attack` when the straight way
//! is clear, else `Move` to a side waypoint whose two legs are clear. A
//! medic with no patient waits at home.
//!
//! K-03 (row 36, parked notes §3): the repair round trip. A unit under
//! `repair_pct` (40) goes, in this order, to a medic within `REACH` cells
//! (it moves to it; the medic takes it as a patient), to the service
//! depot (vehicles), shipyard or shoreline medic (ships) it can reach, while we have money
//! to pay, else to a Yuri grinder when the refund beats what is left of
//! it, else home. Each pass decides again from the unit as it is now
//! (`send` keeps no state of its own); mended units go to the home guard
//! (the skeleton's `repairs`).

use vera20k_sdk::prelude::*;
use vera20k_sdk::get;

use super::{OP_MEND, OP_POOL, Ops};
use crate::exec::{COST_FIND_PAGE, COST_FIND_ROW, COST_GET, COST_STEP, Exec, charge};
use crate::logic::{LAND_SPAN, MEND_PCT, SHORE_SPAN, ShoreVisit, Skips, YardFate, YardSeen, yard_fate, yard_head_pass, yard_head, yard_usable};
use crate::perception::{OwnUnit, WorldView};
use crate::squad::crew_events::{aboard, may_board};
use crate::squad::kinds::{kind, type_named};
use crate::tactics::{M_ENGAGE, M_IDLE};
use crate::util::{F_DEPOT, Line, cell_at, cx, cy, dist, dist2, type_info};

const MAX_MEDICS: usize = 2;
/// Damaged vehicles per medic wanted.
const PER_MEDIC: i32 = 3;

const DONE: i32 = 95;
/// Medics look this far for patients and engineers (cells).
pub const REACH: i64 = 40;
const BOARD_MAX: i32 = 900;
const DETOUR: i64 = 10;

const S_BOARD: u8 = 1;
const S_WORK: u8 = 2;

#[derive(Clone, Copy)]
struct Medic {
    ifv: i64,
    eng: i64,
    step: u8,
    since: i32,
    patient: i64,
    patient_hp: i32,
    shore: ShoreVisit,
}

const MEDIC_EMPTY: Medic = Medic { ifv: 0, eng: 0, step: 0, since: 0, patient: 0, patient_hp: 0, shore: ShoreVisit::EMPTY };

pub struct State {
    house: i64,
    medics: [Medic; MAX_MEDICS],
    n: usize,
    pub formed: i32,
    pub board_fail: i32,
    pub lost: i32,
    /// Health points (percent) our patients gained while a medic worked
    /// on them, patients finished, passes a medic stood in enemy reach,
    /// patients skipped for fire on the way.
    pub healed: i32,
    pub mended: i32,
    pub exposed: i32,
    pub skipped_fire: i32,
    pub orders: i32,
}

const STATE_EMPTY: State = State {
    house: 0,
    medics: [MEDIC_EMPTY; MAX_MEDICS],
    n: 0,
    formed: 0,
    board_fail: 0,
    lost: 0,
    healed: 0,
    mended: 0,
    exposed: 0,
    skipped_fire: 0,
    orders: 0,
};

const SEATS: usize = 8;
static mut ST: [State; SEATS] = [STATE_EMPTY; SEATS];

fn state(house: i64) -> &'static mut State {
    // SAFETY: single-threaded module; callers keep no reference across calls.
    let all = unsafe { &mut *(&raw mut ST) };
    let k = all.iter().position(|s| s.house == house).or_else(|| all.iter().position(|s| s.house == 0)).unwrap_or(0);
    all[k].house = house;
    &mut all[k]
}

/// FV, then the engineers.
static mut TYPES: [i64; 4] = [0; 4];

fn types() -> &'static [i64; 4] {
    // SAFETY: written once at scenario start.
    unsafe { &*(&raw const TYPES) }
}

pub fn resolve_types() {
    // SAFETY: scenario start, single-threaded.
    unsafe {
        TYPES = [type_named("FV"), type_named("ENGINEER"), type_named("SENGINEER"), type_named("YENGINEER")];
    }
}

fn fv() -> i64 {
    types()[0]
}

/// An engineer a medic holds (boarding or aboard): not a raid's rider.
pub fn reserved(house: i64, h: i64) -> bool {
    let st = state(house);
    st.medics[..st.n].iter().any(|m| m.eng == h)
}

/// K-03: a damaged unit's first choice. The working medic nearest `cell` within `REACH` cells, in ground zone
/// `zone` (reachable; K-03 smoke: one across water drew a patient that
/// could never get there).
pub fn medic_near(house: i64, world: &WorldView, cell: i64, zone: i32) -> Option<i64> {
    let st = state(house);
    let mut best = (REACH * REACH + 1, None);
    for m in &st.medics[..st.n] {
        if m.step != S_WORK {
            continue;
        }
        if let Some(u) = unit(world, m.ifv).filter(|u| u.zone == zone) {
            let d = dist2(u.cell, cell);
            if d < best.0 {
                best = (d, Some(m.ifv));
            }
        }
    }
    best.1
}

pub fn queued(world: &WorldView, u: &OwnUnit) -> bool {
    if kind(u.ty).naval {
        return in_yard(world.me, u.handle);
    }
    u.category == Category::Vehicle as i8 && medic_near(world.me, world, u.cell, u.zone)
        .and_then(|h| unit(world, h))
        .is_some_and(|m| m.handle != u.handle && dist2(m.cell, u.cell) <= 4)
}

fn unit(world: &WorldView, h: i64) -> Option<&OwnUnit> {
    world.own_units().iter().find(|u| u.handle == h && u.hp > 0)
}

/// ft/cap2: the one ownership rule (`operations::claim::free`).
fn idle_op(ops: &Ops, e: &crate::operations::Entry) -> bool {
    crate::operations::claim::free(ops, e)
}

fn set_op(ops: &mut Ops, h: i64, op: u8, frame: i32) {
    if let Some(e) = ops.roster[..ops.len].iter_mut().find(|e| e.handle == h) {
        if op == OP_POOL {
            e.finish(OP_MEND, ops.now, frame);
        } else if e.op != op {
            e.transfer(op, ops.now, frame);
        }
    }
}

/// A vehicle a medic can mend: ours, including ships, hurt.
fn patient(u: &OwnUnit, under: i32) -> bool {
    u.category == Category::Vehicle as i8 && !u.air && !u.carried && u.hp > 0 && u.hp < under
}

// ---------------------------------------------------------------- plan

pub fn plan(s: usize, ops: &mut Ops, world: &WorldView, frame: i32) {
    let fv = fv();
    if fv == 0 || world.home == 0 {
        return;
    }
    let st = state(world.me);
    // Medics gone: the IFV died, or lost its engineer.
    let mut k = 0;
    while k < st.n {
        let m = st.medics[k];
        let alive = unit(world, m.ifv).is_some();
        let lost = !alive || (m.step == S_WORK && aboard(m.ifv) == 0);
        if lost {
            st.lost += 1;
            Line::new().text("SC mend lost f=").num(i64::from(frame)).kv("ifv", m.ifv).kv("ifv_alive", i64::from(alive)).log();
            set_op(ops, m.ifv, OP_POOL, frame);
            set_op(ops, m.eng, OP_POOL, frame);
            st.medics[k] = st.medics[st.n - 1];
            st.n -= 1;
            continue;
        }
        set_op(ops, m.ifv, OP_MEND, frame);
        k += 1;
    }
    let damaged = world.own_units().iter().filter(|u| patient(u, MEND_PCT) && u.ty != fv).count() as i32;
    let want = ((damaged + PER_MEDIC - 1) / PER_MEDIC).min(MAX_MEDICS as i32) as usize;
    if st.n < want {
        form(s, st, ops, world, frame, want);
    }
    let op = &mut ops.ops[OP_MEND as usize];
    op.launched = st.n > 0;
    if st.n > 0 && op.squad.mode != M_ENGAGE {
        op.squad.set_mode(M_ENGAGE, frame);
    } else if st.n == 0 && op.squad.mode != M_IDLE {
        op.squad.stand_down(M_IDLE, frame);
    }
}

/// New medics: an IFV that already carries an engineer, else an engineer
/// on foot near home and the nearest empty idle IFV.
fn form(s: usize, st: &mut State, ops: &mut Ops, world: &WorldView, frame: i32, want: usize) {
    let fv = fv();
    let mut page = [NO_HANDLE; 16];
    for &ty in &types()[1..] {
        if ty == 0 || st.n >= want {
            continue;
        }
        let n = Find::objects().owned_by(House(world.me)).of_type(TypeRef(ty)).page(&mut page, 0).map_or(0, |r| r.0);
        charge(COST_FIND_PAGE + COST_FIND_ROW * n as i64);
        for &h in &page[..n] {
            if st.n >= want || ops.detached.entries().iter().any(|e| e.handle == h && e.purpose != OP_MEND) || st.medics[..st.n].iter().any(|m| m.eng == h) || !may_board(h) {
                continue;
            }
            let rider = ops.roster[..ops.len].iter().position(|e| e.handle == h);
            charge(COST_STEP * rider.map_or(ops.len, |i| i + 1) as i64);
            if rider.is_some_and(|i| !idle_op(ops, &ops.roster[i])) {
                continue;
            }
            charge(COST_GET * 3);
            let t = get(Techno(h), Prop::Transport).unwrap_or(0);
            if t != 0 {
                // Aboard an idle IFV already: a medic as it is.
                let ok = get(Techno(t), Prop::Type).unwrap_or(0) == fv
                    && ops.roster[..ops.len].iter().any(|e| e.handle == t && idle_op(ops, &e));
                if ok {
                    add(st, ops, t, h, rider, S_WORK, frame);
                }
                continue;
            }
            let Some(eu) = unit(world, h) else { continue };
            // Busy (walking into something, capturing): not ours to take.
            let mission = get(Techno(h), Prop::Mission).unwrap_or(-1);
            if mission == Mission::Enter as i64 || mission == Mission::Capture as i64 || dist2(eu.cell, world.home) > REACH * REACH {
                continue;
            }
            let mut best = (REACH * REACH + 1, 0i64);
            for e in &ops.roster[..ops.len] {
                let v = &world.own[e.idx as usize];
                if v.ty != fv || v.hp < 50 || !idle_op(ops, &e) || v.zone != eu.zone {
                    continue;
                }
                let d = dist2(v.cell, eu.cell);
                if d < best.0 {
                    best = (d, v.handle);
                }
            }
            charge(COST_STEP * 3 * ops.len as i64);
            // K-01: past 10 IFVs half stay empty.
            if best.1 == 0 || aboard(best.1) != 0 || !crate::squad::crew::may_board(s) {
                continue;
            }
            add(st, ops, best.1, h, rider, S_BOARD, frame);
        }
    }
}

fn add(st: &mut State, ops: &mut Ops, ifv: i64, eng: i64, rider: Option<usize>, step: u8, frame: i32) {
    if st.n >= MAX_MEDICS {
        return;
    }
    let Some(vehicle) = ops.roster[..ops.len].iter().position(|e| e.handle == ifv) else { return };
    if !super::bind_medic(&mut ops.roster[..ops.len], vehicle, rider, ops.now, frame) {
        return;
    }
    st.medics[st.n] = Medic { ifv, eng, step, since: frame, patient: 0, patient_hp: 0, shore: ShoreVisit::EMPTY };
    st.n += 1;
    st.formed += 1;
    Line::new()
        .text("SC mend form f=")
        .num(i64::from(frame))
        .kv("ifv", ifv)
        .kv("eng", eng)
        .kv("aboard", i64::from(step == S_WORK))
        .log();
}

// ------------------------------------------------------------- tactics

pub fn tactics(s: usize, ops: &mut Ops, world: &WorldView, exec: &mut Exec, frame: i32) {
    if fv() == 0 {
        return;
    }
    let st = state(world.me);
    if st.n == 0 {
        return;
    }
    let _ = s;
    let mut k = 0;
    while k < st.n {
        if !crate::breaker::urgent(130_000) { return; }
        let mut m = st.medics[k];
        let Some(v) = unit(world, m.ifv).copied() else {
            k += 1;
            continue;
        };
        // The skeleton's repair trip has it (the medic is hurt itself).
        if ops.roster[..ops.len].iter().any(|e| e.handle == m.ifv && e.repair_until > frame) {
            k += 1;
            continue;
        }
        if m.step == S_BOARD {
            if aboard(m.ifv) > 0 {
                m.step = S_WORK;
                m.since = frame;
                Line::new().text("SC mend aboard f=").num(i64::from(frame)).kv("ifv", m.ifv).kv("eng", m.eng).log();
            } else if frame - m.since > BOARD_MAX || unit(world, m.eng).is_none() {
                st.board_fail += 1;
                set_op(ops, m.ifv, OP_POOL, frame);
                set_op(ops, m.eng, OP_POOL, frame);
                st.medics[k] = st.medics[st.n - 1];
                st.n -= 1;
                continue;
            } else {
                if v.moving {
                    exec.issue(m.ifv, Command::Stop, 0, frame, false);
                }
                exec.issue(m.eng, Command::Enter, m.ifv, frame, false);
                st.medics[k] = m;
                k += 1;
                continue;
            }
        }
        work(st, &mut m, &v, k, world, exec, frame);
        st.medics[k] = m;
        k += 1;
    }
}

/// Whether the segment `a`-`b` passes within one cell of a foe.
fn crosses(foes: &[(i64, i64)], a: (i64, i64), b: (i64, i64)) -> bool {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = (dx * dx + dy * dy).max(1);
    foes.iter().any(|f| {
        // The nearest point of the segment, in 1/1000ths of its length.
        let t = (((f.0 - a.0) * dx + (f.1 - a.1) * dy) * 1000 / len2).clamp(0, 1000);
        let (px, py) = (a.0 * 1000 + dx * t, a.1 * 1000 + dy * t);
        let (ex, ey) = (f.0 * 1000 - px, f.1 * 1000 - py);
        ex * ex + ey * ey <= 2_250_000
    })
}

/// The first waypoint from `a` to `b` that keeps off enemy vehicles: `b`
/// itself when the straight way is clear, else a side point `DETOUR`
/// cells off the midpoint (either side) with both legs clear.
fn clear_way(foes: &[(i64, i64)], a: (i64, i64), b: (i64, i64)) -> Option<(i64, i64)> {
    charge(COST_STEP * 12 * foes.len() as i64);
    if !crosses(foes, a, b) {
        return Some(b);
    }
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let d = crate::squad::logic::isqrt(dx * dx + dy * dy).max(1);
    let mid = ((a.0 + b.0) / 2, (a.1 + b.1) / 2);
    for k in [1i64, -1, 2, -2] {
        let w = (mid.0 - dy * DETOUR * k / d, mid.1 + dx * DETOUR * k / d);
        if w.0 < 1 || w.1 < 1 {
            continue;
        }
        if !crosses(foes, a, w) && !crosses(foes, w, b) {
            return Some(w);
        }
    }
    None
}

/// RepairBullet reaches 1.8 cells. Prefer the nearest water tile to
/// the IFV, then the shortest approach in the patient's water zone.
fn berth(ship: i64, medic: i64) -> Option<i64> {
    use crate::squad::push::water;
    let zone = water(ship);
    if !(0..65535).contains(&zone) {
        return None;
    }
    (-1..=1).flat_map(|x| (-1..=1).map(move |y| cell_at(cx(medic) + x, cy(medic) + y)))
        .filter(|&c| c != medic && water(c) == zone)
        .min_by_key(|&c| (dist2(c, medic), dist2(c, ship)))
}

#[allow(clippy::too_many_arguments)]
fn work(st: &mut State, m: &mut Medic, v: &OwnUnit, k: usize, world: &WorldView, exec: &mut Exec, frame: i32) {
    // The patient so far: credit what it gained; done when mended.
    if m.patient != 0 {
        match unit(world, m.patient) {
            Some(p) => {
                let ship = kind(p.ty).naval;
                // Progress resets the clock, ships and land patients alike
                // (a land patient could hold a medic forever).
                if p.hp > m.patient_hp {
                    m.shore.start(frame, if ship { SHORE_SPAN } else { LAND_SPAN });
                }
                st.healed += (p.hp - m.patient_hp).max(0);
                m.patient_hp = p.hp;
                if p.hp >= DONE.min(crate::params::p().repair_done_pct) {
                    st.mended += 1;
                    m.patient = 0;
                } else if m.shore.expire(p.handle, frame) {
                    if ship {
                        exec.hold(p.handle, frame);
                    }
                    Line::new().text("SC mend timeout f=").num(i64::from(frame)).kv("p", p.handle).log();
                    m.patient = 0;
                }
            }
            None => m.patient = 0,
        }
    }
    // Patients the other medics have.
    let others: [i64; MAX_MEDICS] = core::array::from_fn(|i| if i < st.n && i != k { st.medics[i].patient } else { 0 });
    let under = MEND_PCT.max(crate::params::p().repair_done_pct).min(DONE);
    let mut best: Option<(i64, i64, (i64, i64))> = None;
    let from = (cx(v.cell), cy(v.cell));
    // Enemy vehicles (H3), nearest 24 to the medic.
    let mut foes = [(0i64, 0i64); 24];
    let mut nf = 0;
    for e in world.enemy_units() {
        if e.category == Category::Vehicle as i8 && !e.air && nf < foes.len() && dist2(e.cell, v.cell) <= (REACH + 10) * (REACH + 10) {
            foes[nf] = (cx(e.cell), cy(e.cell));
            nf += 1;
        }
    }
    let foes = &foes[..nf];
    if foes.iter().any(|f| crate::squad::logic::d2(*f, from) <= 2) {
        st.exposed += 1;
    }
    for u in world.own_units() {
        if u.handle == m.ifv || !patient(u, under) || others.contains(&u.handle) || dist2(u.cell, v.cell) > REACH * REACH
            || m.shore.skipped(u.handle, frame) || in_yard(world.me, u.handle) {
            continue;
        }
        if kind(u.ty).naval && (!m.shore.accepts(u.handle, u.hp, m.patient == u.handle, frame)
            || berth(u.cell, v.cell).is_none() || crosses(foes, from, from)) {
            continue;
        }
        let to = (cx(u.cell), cy(u.cell));
        let Some(way) = clear_way(foes, from, to) else {
            st.skipped_fire += 1;
            continue;
        };
        // Most hurt first, then nearest; the current patient kept
        // ahead to finish a repair before taking another patient.
        let mut score = i64::from(u.hp) * 4 + dist(u.cell, v.cell);
        if u.handle == m.patient {
            score -= 240;
        }
        if best.is_none_or(|b| score < b.0) {
            best = Some((score, u.handle, way));
        }
    }
    charge(COST_STEP * 40 * world.own_len as i64);
    match best {
        Some((_, p, way)) => {
            let new_patient = p != m.patient;
            if new_patient {
                m.patient = p;
                m.shore.start(frame, if unit(world, p).is_some_and(|u| kind(u.ty).naval) { SHORE_SPAN } else { LAND_SPAN });
                m.patient_hp = unit(world, p).map_or(0, |u| u.hp);
                Line::new()
                    .text("SC mend patient f=")
                    .num(i64::from(frame))
                    .kv("ifv", m.ifv)
                    .kv("p", p)
                    .kv("hp", i64::from(m.patient_hp))
                    .kv("cells", unit(world, p).map_or(-1, |u| dist(u.cell, v.cell)))
                    .log();
            }
            let pc = unit(world, p).map_or(0, |u| u.cell);
            if unit(world, p).is_some_and(|u| kind(u.ty).naval) {
                if dist2(pc, v.cell) <= 2 {
                    st.orders += 1;
                    exec.issue(m.ifv, Command::Attack, p, frame, false);
                } else if let Some(c) = berth(pc, v.cell) {
                    if new_patient || !unit(world, p).is_some_and(|u| u.moving) {
                        exec.issue(p, Command::Move, c, frame, true);
                    }
                }
                exec.hold(p, ShoreVisit::hold_until(frame, crate::params::p().tactics_frames));
            } else if way == (cx(pc), cy(pc)) {
                st.orders += 1;
                exec.issue(m.ifv, Command::Attack, p, frame, false);
            } else {
                exec.issue(m.ifv, Command::Move, cell_at(way.0, way.1), frame, false);
            }
        }
        None => {
            m.patient = 0;
            if dist2(v.cell, world.home) > 64 {
                exec.issue(m.ifv, Command::Move, world.home, frame, false);
            }
        }
    }
}

pub fn status(house: i64, frame: i32) {
    trips_status(house, frame);
    if cfg!(feature = "play") || fv() == 0 {
        return;
    }
    let st = state(house);
    if st.formed == 0 {
        return;
    }
    Line::new()
        .text("SC mend f=")
        .num(i64::from(frame))
        .kv("medics", st.n as i64)
        .kv("formed", i64::from(st.formed))
        .kv("board_fail", i64::from(st.board_fail))
        .kv("lost", i64::from(st.lost))
        .kv("healed", i64::from(st.healed))
        .kv("mended", i64::from(st.mended))
        .kv("orders", i64::from(st.orders))
        .kv("exposed", i64::from(st.exposed))
        .kv("skipped_fire", i64::from(st.skipped_fire))
        .log();
}

// ------------------------------------------------- K-03: the round trip


const GRINDERS: &[&str] = &["YAGRND"];

#[derive(Clone, Copy, Default)]
pub struct Trips {
    pub medic: i32,
    pub depot: i32,
    pub yard: i32,
    /// cap1: ships left on their Enter (on the way in or docked).
    pub yard_kept: i32,
    /// Passes a ship waited its turn in a yard line;
    /// ships taken off a yard that lost power (or fell); ships dropped
    /// for no progress at the berth.
    pub yard_wait: i32,
    pub yard_dropped: i32,
    pub yard_stalled: i32,
    pub grind: i32,
    pub home: i32,
    pub broke: i32,
    pub unreachable: i32,
    /// Back from a trip, mended (home guard or reserve) / timed out.
    pub back_mended: i32,
    pub back_timeout: i32,
}

static mut TRIPS: [(i64, Trips); SEATS] = [(0, Trips { medic: 0, depot: 0, yard: 0, yard_kept: 0, yard_wait: 0, yard_dropped: 0, yard_stalled: 0, grind: 0, home: 0, broke: 0, unreachable: 0, back_mended: 0, back_timeout: 0 }); SEATS];

fn trips(house: i64) -> &'static mut Trips {
    // SAFETY: single-threaded module; callers keep no reference across calls.
    let all = unsafe { &mut *(&raw mut TRIPS) };
    let k = all.iter().position(|t| t.0 == house).or_else(|| all.iter().position(|t| t.0 == 0)).unwrap_or(0);
    all[k].0 = house;
    &mut all[k].1
}

fn named(ty: i64, names: &[&str]) -> bool {
    let mut buf = [0u8; 32];
    let name = vera20k_sdk::name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut buf).unwrap_or("");
    names.contains(&name)
}

/// Whether a ground unit in zone `zone` can drive up to building `b`
/// (a cell 2 out from its cell in one of 8 directions shares the zone).
fn reachable(b: i64, zone: i32) -> bool {
    // No zone known for the unit (an edge cell): do not rule it out.
    if !(0..65535).contains(&zone) {
        return true;
    }
    const DIRS: [(i64, i64); 8] = [(2, 0), (2, 2), (0, 2), (-2, 2), (-2, 0), (-2, -2), (0, -2), (2, -2)];
    for (dx, dy) in DIRS {
        let c = cell_at(cx(b) + dx, cy(b) + dy);
        charge(COST_GET);
        if get(Cell(c), Prop::Zone_Crusher).is_ok_and(|z| z == i64::from(zone)) {
            return true;
        }
    }
    false
}

/// `RefundPercent=` of the rules, percent (50 in YR).
fn refund_pct() -> i64 {
    static mut PCT: i64 = -1;
    // SAFETY: single-threaded module.
    unsafe {
        if PCT < 0 {
            let mut b = [0u8; 16];
            PCT = vera20k_sdk::Rules::get("General", "RefundPercent", &mut b)
                .ok()
                .and_then(|t| {
                    let t = t.split(';').next().unwrap_or("").trim();
                    // "50%" or ".5"
                    if t.contains('%') { crate::params::parse_int(t) } else { crate::params::parse_pct(t) }
                })
                .map_or(50, i64::from);
        }
        PCT
    }
}

/// Route both legs against the same mobile and static fire map.
fn detour(world: &WorldView, u: &OwnUnit, goal: i64, exec: &mut Exec, frame: i32) -> bool {
    use crate::squad::{danger, danger_recent, march};
    let s = march::current();
    let d = danger_recent(s, frame, 90).unwrap_or_else(|| danger(world, s, frame));
    let to = (cx(goal), cy(goal));
    charge(COST_STEP * (dist(u.cell, goal) + 32) * 5);
    let Some(way) = d.repair_leg((cx(u.cell), cy(u.cell)), to) else {
        if u.moving {
            exec.issue(u.handle, Command::Stop, 0, frame, false);
        }
        return true;
    };
    if way == to {
        return false;
    }
    let c = cell_at(way.0, way.1);
    charge(COST_GET);
    if get(Cell(c), Prop::Zone_Crusher).ok() == Some(i64::from(u.zone)) {
        exec.issue(u.handle, Command::Move, c, frame, false);
    }
    true
}

pub fn home(world: &WorldView, u: &OwnUnit, exec: &mut Exec, frame: i32) {
    if world.home != 0 && dist2(u.cell, world.home) > 25 && !detour(world, u, world.home, exec, frame) {
        exec.issue(u.handle, Command::Move, world.home, frame, false);
    }
}

/// The repair trip of damaged unit `u` this pass (replaces the skeleton's
/// `send_to_repair`; `refused`: its depot `Enter` came back refused
/// lately).
pub fn send(world: &WorldView, u: &OwnUnit, exec: &mut Exec, frame: i32, refused: bool) {
    let t = trips(world.me);
    // Ships: a running, powered yard of ours (`Enter`, one at a time);
    // with none, the shoreline medic (`work`, including unarmed
    // transports) has them.
    if kind(u.ty).naval {
        yard_trip(world, u, exec, frame, t);
        return;
    }
    // 1. A medic near (vehicles on land).
    if u.category == Category::Vehicle as i8 {
        if let Some(m) = medic_near(world.me, world, u.cell, u.zone) {
            if let Some(mu) = unit(world, m).filter(|mu| mu.handle != u.handle) {
                t.medic += 1;
                if dist2(mu.cell, u.cell) > 4 && !detour(world, u, mu.cell, exec, frame) {
                    // Next to it, not onto its cell (an order onto an
                    // occupied cell went nowhere, K-03 smoke).
                    exec.issue(u.handle, Command::Move, crate::util::toward(mu.cell, u.cell, 2), frame, false);
                }
                return;
            }
        }
    }
    charge(COST_GET);
    let money = get(House(world.me), Prop::Money).unwrap_or(0);
    // 2. Depot (vehicles) we can reach and pay for.
    if u.category == Category::Vehicle as i8 && !refused {
        if money <= 0 {
            t.broke += 1;
        } else {
            let site = world.own_bld[..world.own_bld_len]
                .iter()
                .filter(|b| b.hp > 0 && type_info(b.ty).has(F_DEPOT))
                .min_by_key(|b| dist2(b.cell, u.cell));
            if let Some(b) = site {
                if reachable(b.cell, u.zone) {
                    if u.mission == Mission::Enter as i8 || detour(world, u, b.cell, exec, frame) {
                        return;
                    }
                    if b.handle == world.depot {
                        // The skeleton's trip (verified r4).
                        t.depot += 1;
                        crate::tactics::send_to_repair(world, u, exec, frame, refused);
                    } else {
                        t.depot += 1;
                        exec.issue(u.handle, Command::Enter, b.handle, frame, false);
                    }
                    return;
                }
                t.unreachable += 1;
            }
        }
    }
    // 3. The grinder, when the refund beats what is left of it.
    if i64::from(u.hp) < refund_pct() {
        let g = world.own_bld[..world.own_bld_len].iter().filter(|b| b.hp > 0 && named(b.ty, GRINDERS)).min_by_key(|b| dist2(b.cell, u.cell));
        if let Some(b) = g {
            if reachable(b.cell, u.zone) {
                if detour(world, u, b.cell, exec, frame) {
                    return;
                }
                t.grind += 1;
                exec.issue(u.handle, Command::Enter, b.handle, frame, false);
                return;
            }
        }
    }
    // 4. Home.
    t.home += 1;
    home(world, u, exec, frame);
}

// ------------------------------------------- Shipyards

/// Yards that repair ships (`UnitRepair=yes`, `Naval=yes`,
/// `NumberOfDocks=1`). Only `Enter` gets a ship serviced: a ship parked
/// beside the yard is not repaired.
const SHIPYARDS: &[&str] = &["GAYARD", "NAYARD", "YAYARD"];
/// Ships per yard: the one at the berth and those waiting their turn.
const YARD_LINE: usize = 3;
const YARD_SLOTS: usize = 8;
/// The berth: `DockingOffset0` of a 4x4 yard, (+3,+1) from its cell.
const BERTH: (i64, i64) = (3, 1);
/// Waiting ships stay this far from the berth (cells), out of the way.
const WAIT_CELLS: i64 = 5;

#[derive(Clone, Copy)]
struct YardSlot {
    ship: i64,
    yard: i64,
    /// Holds the Enter (the head of its yard's line).
    entered: bool,
    /// Last Enter sent; last health gain (or the Enter) and the health then.
    sent: i32,
    since: i32,
    hp: i32,
}

const SLOT_EMPTY: YardSlot = YardSlot { ship: 0, yard: 0, entered: false, sent: 0, since: 0, hp: 0 };

struct Yards {
    house: i64,
    /// In join order (removal keeps the order: a line stays fair).
    slots: [YardSlot; YARD_SLOTS],
    n: usize,
    skips: Skips,
}

static mut YARDS: [Yards; SEATS] = [const { Yards { house: 0, slots: [SLOT_EMPTY; YARD_SLOTS], n: 0, skips: Skips::EMPTY } }; SEATS];

fn yards(house: i64) -> &'static mut Yards {
    // SAFETY: single-threaded module; callers keep no reference across calls.
    let all = unsafe { &mut *(&raw mut YARDS) };
    let k = all.iter().position(|y| y.house == house).or_else(|| all.iter().position(|y| y.house == 0)).unwrap_or(0);
    all[k].house = house;
    &mut all[k]
}

impl Yards {
    fn find(&self, ship: i64) -> Option<usize> {
        self.slots[..self.n].iter().position(|s| s.ship == ship)
    }

    fn remove(&mut self, k: usize) {
        self.slots.copy_within(k + 1..self.n, k);
        self.n -= 1;
        self.slots[self.n] = SLOT_EMPTY;
    }

    fn line(&self, yard: i64) -> usize {
        self.slots[..self.n].iter().filter(|s| s.yard == yard).count()
    }

    fn head(&self, yard: i64) -> Option<i64> {
        let mut order = [(0i64, false); YARD_SLOTS];
        let mut n = 0;
        for s in self.slots[..self.n].iter().filter(|s| s.yard == yard) {
            order[n] = (s.ship, s.entered);
            n += 1;
        }
        yard_head(&order[..n])
    }
}

/// A ship of ours in a yard line (waiting or at the berth): the medic
/// leaves it alone.
pub fn in_yard(house: i64, ship: i64) -> bool {
    yards(house).find(ship).is_some()
}

fn berth_of(yard_cell: i64) -> i64 {
    cell_at(cx(yard_cell) + BERTH.0, cy(yard_cell) + BERTH.1)
}

/// Whether our yard `b` services ships now.
fn yard_up(b: &crate::perception::Building, low_power: bool) -> bool {
    if b.hp <= 0 || !named(b.ty, SHIPYARDS) {
        return false;
    }
    charge(COST_GET);
    let online = get(Techno(b.handle), Prop::Online).unwrap_or(0) != 0;
    yard_usable(b.hp, online, low_power)
}

fn low_power(house: i64) -> bool {
    charge(COST_GET);
    get(House(house), Prop::LowPower).unwrap_or(0) != 0
}

/// The nearest yard of ours that services ships now and whose berth
/// lies in ship `u`'s water: (handle, cell).
fn yard_for(world: &WorldView, u: &OwnUnit) -> Option<(i64, i64)> {
    use crate::squad::push::water;
    let zone = water(u.cell);
    if !(0..65535).contains(&zone) {
        return None;
    }
    let low = low_power(world.me);
    world.own_bld[..world.own_bld_len]
        .iter()
        .filter(|b| yard_up(b, low) && water(berth_of(b.cell)) == zone)
        .min_by_key(|b| (dist2(b.cell, u.cell), b.handle))
        .map(|b| (b.handle, b.cell))
}

/// A ship of ours at a yard's berth now (holds the Enter and is on it).
pub fn at_berth(house: i64, u: &OwnUnit) -> bool {
    let y = yards(house);
    y.find(u.handle).is_some_and(|k| y.slots[k].entered) && u.mission == Mission::Enter as i8
}

/// Whether a damaged unit should leave its squad for a repair trip: a
/// ship only when a yard can take it (else the shoreline medic finds it
/// where it is, as before).
pub fn wants_trip(world: &WorldView, u: &OwnUnit) -> bool {
    if !kind(u.ty).naval {
        return true;
    }
    let y = yards(world.me);
    if y.find(u.handle).is_some() {
        return true;
    }
    if y.skips.skipped(u.handle, world.frame) {
        return false;
    }
    charge(COST_GET);
    get(House(world.me), Prop::Money).unwrap_or(0) > 0 && yard_for(world, u).is_some()
}

/// A unit back from its trip (`Repaired`/`TimedOut`): out of the yard
/// line unless it sits at the berth (the yard finishes it, `yard_tick`
/// drops it when it leaves).
pub fn yard_leave(house: i64, u: &OwnUnit) {
    let y = yards(house);
    if let Some(k) = y.find(u.handle) {
        if !(y.slots[k].entered && u.mission == Mission::Enter as i8) {
            y.remove(k);
        }
    }
}

/// Every tactics pass, before any repair order (`Ops::repairs`): drop
/// ships gone, done, stalled, out of money, or whose yard fell or lost
/// power (cancelling their Enter so they do not sit at a dead berth).
/// `yard_trip` then only orders the line that is left.
pub fn yard_tick(world: &WorldView, exec: &mut Exec, frame: i32) {
    let y = yards(world.me);
    if y.n == 0 {
        return;
    }
    let t = trips(world.me);
    let low = low_power(world.me);
    charge(COST_GET);
    let money = get(House(world.me), Prop::Money).unwrap_or(0);
    let done = crate::params::p().repair_done_pct;
    let mut k = 0;
    while k < y.n {
        let s = y.slots[k];
        let u = unit(world, s.ship).copied();
        let (hp, docking) = u.map_or((0, false), |u| (u.hp, u.mission == Mission::Enter as i8));
        if s.entered && hp > s.hp {
            y.slots[k].hp = hp;
            y.slots[k].since = frame;
        }
        let seen = YardSeen {
            alive: u.is_some(),
            entered: s.entered,
            docking,
            yard_up: world.own_bld[..world.own_bld_len].iter().find(|b| b.handle == s.yard).is_some_and(|b| yard_up(b, low)),
            money,
            hp,
            done_pct: done,
            sent: s.sent,
            since: y.slots[k].since,
            frame,
        };
        let fate = yard_fate(&seen);
        let stop = match fate {
            YardFate::Keep => {
                k += 1;
                continue;
            }
            YardFate::Gone | YardFate::Done => false,
            YardFate::Off { stop } => {
                t.yard_dropped += 1;
                #[cfg(not(feature = "play"))]
                Line::new().text("SC mend yard off f=").num(i64::from(frame)).kv("ship", s.ship).kv("yard", s.yard).log();
                stop
            }
            YardFate::Broke { stop } => {
                t.broke += 1;
                stop
            }
            YardFate::Stall { stop } => {
                t.yard_stalled += 1;
                y.skips.add(s.ship, frame);
                #[cfg(not(feature = "play"))]
                Line::new().text("SC mend yard stall f=").num(i64::from(frame)).kv("ship", s.ship).kv("hp", i64::from(hp)).log();
                stop
            }
        };
        if stop {
            exec.issue(s.ship, Command::Stop, 0, frame, true);
        }
        y.remove(k);
    }
    charge(COST_STEP * 20 * y.n as i64);
}

/// Ship `u`'s repair trip: join the line of the nearest working yard
/// (while we have money to pay);
/// the head gets one `Enter` (sent again only if it lost it), the rest
/// wait a few cells off the berth. No yard (or its line full): nothing
/// here, the shoreline medic has it.
fn yard_trip(world: &WorldView, u: &OwnUnit, exec: &mut Exec, frame: i32, t: &mut Trips) {
    let y = yards(world.me);
    let k = match y.find(u.handle) {
        Some(k) => k,
        None => {
            if y.skips.skipped(u.handle, frame) || y.n == YARD_SLOTS {
                return;
            }
            // Each paid step costs (8 HP for at least $1): no money, no trip.
            charge(COST_GET);
            if get(House(world.me), Prop::Money).unwrap_or(0) <= 0 {
                t.broke += 1;
                return;
            }
            let Some((b, _)) = yard_for(world, u) else { return };
            if y.line(b) >= YARD_LINE {
                return;
            }
            y.slots[y.n] = YardSlot { ship: u.handle, yard: b, entered: false, sent: 0, since: frame, hp: u.hp };
            y.n += 1;
            #[cfg(not(feature = "play"))]
            Line::new().text("SC mend yard join f=").num(i64::from(frame)).kv("ship", u.handle).kv("yard", b).kv("hp", i64::from(u.hp)).log();
            y.n - 1
        }
    };
    let s = y.slots[k];
    let Some(yb) = world.own_bld[..world.own_bld_len].iter().find(|b| b.handle == s.yard) else { return };
    let berth = berth_of(yb.cell);
    if y.head(s.yard) == Some(u.handle) {
        t.yard += 1;
        if u.mission == Mission::Enter as i8 {
            // a fresh Enter took a docked ship off the berth.
            t.yard_kept += 1;
            y.slots[k].entered = true;
            return;
        }
        // Checked again right before the order (money, power, stall):
        // `yard_tick` cleared the line this pass, this is the last gate.
        charge(COST_GET);
        let seen = YardSeen {
            alive: true,
            entered: s.entered,
            docking: false,
            yard_up: yard_up(yb, low_power(world.me)),
            money: get(House(world.me), Prop::Money).unwrap_or(0),
            hp: u.hp,
            done_pct: crate::params::p().repair_done_pct,
            sent: s.sent,
            since: s.since,
            frame,
        };
        if yard_head_pass(&seen).1 {
            if !s.entered {
                y.slots[k].since = frame;
                y.slots[k].hp = u.hp;
            }
            y.slots[k].entered = true;
            y.slots[k].sent = frame;
            exec.issue(u.handle, Command::Enter, s.yard, frame, true);
        }
        return;
    }
    // Waiting: a few cells off the berth, on its side, in the same water.
    t.yard_wait += 1;
    if u.moving || dist2(u.cell, berth) <= (WAIT_CELLS + 2) * (WAIT_CELLS + 2) {
        return;
    }
    use crate::squad::push::water;
    let zone = water(u.cell);
    let spot = crate::util::toward(berth, u.cell, WAIT_CELLS);
    let (dx, dy) = (cx(spot) - cx(berth), cy(spot) - cy(berth));
    let goal = [0i64, 1, -1, 2, -2]
        .into_iter()
        .map(|r| cell_at(cx(berth) + dx - r * dy / 2, cy(berth) + dy + r * dx / 2))
        .find(|&c| water(c) == zone);
    if let Some(c) = goal {
        exec.issue(u.handle, Command::Move, c, frame, false);
    }
}

pub fn trips_status(house: i64, frame: i32) {
    if cfg!(feature = "play") {
        return;
    }
    let t = *trips(house);
    if t.medic + t.depot + t.yard + t.grind + t.home == 0 {
        return;
    }
    Line::new()
        .text("SC mend trips f=")
        .num(i64::from(frame))
        .kv("medic", i64::from(t.medic))
        .kv("depot", i64::from(t.depot))
        .kv("yard", i64::from(t.yard))
        .kv("yard_kept", i64::from(t.yard_kept))
        .kv("yard_wait", i64::from(t.yard_wait))
        .kv("yard_dropped", i64::from(t.yard_dropped))
        .kv("yard_stalled", i64::from(t.yard_stalled))
        .kv("grind", i64::from(t.grind))
        .kv("home", i64::from(t.home))
        .kv("broke", i64::from(t.broke))
        .kv("unreachable", i64::from(t.unreachable))
        .kv("back_mended", i64::from(t.back_mended))
        .kv("back_timeout", i64::from(t.back_timeout))
        .log();
}

/// A unit back from its trip (`mended`: at `repair_done_pct`).
pub fn back(house: i64, mended: bool) {
    let t = trips(house);
    if mended {
        t.back_mended += 1;
    } else {
        t.back_timeout += 1;
    }
}
