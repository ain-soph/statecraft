//! ft/i-special item 9 (FASTTRACK §4b, user 12-19): IFV raids. One to
//! three IFVs, each with a spy or an engineer inside, drive around the
//! defenses into the enemy base; next to the target the IFV unloads its
//! rider, which captures the building (engineer, `Capturable=`) or
//! infiltrates it (spy, `Spyable=`: a lab steals tech). Command 17
//! `CaptureBuilding` takes both (`can_capture_or_infiltrate_building`).
//!
//! Per IFV: board (25 `Enter`) -> drive (`Move` to the danger map's
//! detour waypoint, then to the drop point) -> unload (16) -> the rider
//! is out (`OnMap`, i.e. no longer carried) -> 17 at the target. An IFV
//! under `RETREAT_HP`% far from the drop point turns home with its rider.
//! The drop point is the cheapest of a ring around the target (2/4/6 cells
//! x 8 directions): the route's enemy fire x8 plus the fire at the point.
//!
//! The IFVs and their riders are `OP_STEAL`'s while out. ft/main
//! integration: riders (engineers, spies) do sit in the roster's pool, and
//! with ft/d-defense's home guard budget (from frame 0) the pool's riders
//! went to home defense, whose moves pulled a dropped engineer off its
//! capture (T9 smoke: 0 of 2 captures).

use vera20k_sdk::prelude::*;
use vera20k_sdk::{Rules, get, name_of};

use super::{OP_POOL, OP_STEAL, Ops};
use crate::exec::{COST_FIND_PAGE, COST_FIND_ROW, COST_GET, COST_ORDER, COST_STEP, Exec, charge};
use crate::perception::{OwnUnit, WorldView};
use crate::production::{self, Prod};
use crate::squad::kinds::type_named;
use crate::tactics::{M_ENGAGE, M_IDLE};
use crate::util::{F_YARD, Line, cell_at, cx, cy, dist, dist2, toward, type_info};

pub const KEY_SPIED: i32 = 62;

const MAX_RAIDS: usize = 3;
/// Riders and IFVs paired within this many cells of home.
const NEAR_HOME: i64 = 40;
const BOARD_MAX: i32 = 900;
const DRIVE_MAX: i32 = 3600;
const CAPTURE_MAX: i32 = 600;
const COOLDOWN: i32 = 2400;
const RETREAT_HP: i32 = 50;
const DETOUR: i64 = 14;
/// Riders the asks keep (spies first while a lab allows them), and the
/// earliest frame for them.
const WANT_RIDERS: i32 = 2;
const ASK_FROM: i32 = 3000;

const R_IDLE: u8 = 0;
const R_BOARD: u8 = 1;
const R_DRIVE: u8 = 2;
const R_UNLOAD: u8 = 3;
const R_CAPTURE: u8 = 4;
const R_DONE: u8 = 5;
const R_FAIL: u8 = 6;
const R_NAMES: [&str; 7] = ["idle", "board", "drive", "unload", "capture", "done", "fail"];

#[derive(Clone, Copy)]
struct Raid {
    step: u8,
    since: i32,
    ifv: i64,
    rider: i64,
    spy: bool,
    target: i64,
    target_cell: i64,
    target_owner: i64,
    drop: i64,
    drop_at: i32,
    /// The danger along the chosen route, and along the straight way.
    fire: i64,
    straight: i64,
    trigger: i64,
    ordered: i32,
    unloaded: i32,
}

const RAID_EMPTY: Raid = Raid {
    step: R_IDLE,
    since: 0,
    ifv: 0,
    rider: 0,
    spy: false,
    target: 0,
    target_cell: 0,
    target_owner: 0,
    drop: 0,
    drop_at: 0,
    fire: 0,
    straight: 0,
    trigger: 0,
    ordered: 0,
    unloaded: 0,
};

pub struct State {
    house: i64,
    raids: [Raid; MAX_RAIDS],
    n: usize,
    active: bool,
    next_team: i32,
    pub teams: i32,
    pub arrived: i32,
    pub captured: i32,
    pub spied: i32,
    pub lost_ifv: i32,
    pub lost_rider: i32,
    pub turned_back: i32,
    pub fails: i32,
}

const STATE_EMPTY: State = State {
    house: 0,
    raids: [RAID_EMPTY; MAX_RAIDS],
    n: 0,
    active: false,
    next_team: 0,
    teams: 0,
    arrived: 0,
    captured: 0,
    spied: 0,
    lost_ifv: 0,
    lost_rider: 0,
    turned_back: 0,
    fails: 0,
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

/// FV, SPY, then the engineers.
static mut TYPES: [i64; 5] = [0; 5];

fn types() -> &'static [i64; 5] {
    // SAFETY: written once at scenario start.
    unsafe { &*(&raw const TYPES) }
}

fn fv() -> i64 {
    types()[0]
}

fn is_spy(ty: i64) -> bool {
    ty != 0 && ty == types()[1]
}

/// Whether we have an engineer, on foot or riding (item 10 waits for one).
pub fn have_engineer(world: &WorldView) -> bool {
    let mut page = [NO_HANDLE; 1];
    for &ty in &types()[2..] {
        if ty == 0 {
            continue;
        }
        charge(COST_FIND_PAGE);
        if Find::objects().owned_by(House(world.me)).of_type(TypeRef(ty)).page(&mut page, 0).map_or(0, |r| r.0) > 0 {
            return true;
        }
    }
    false
}

/// Whether we have an IFV.
pub fn has_ifv(world: &WorldView) -> bool {
    fv() != 0 && world.own_units().iter().any(|u| u.ty == fv() && u.hp > 0)
}

fn is_rider(ty: i64) -> bool {
    ty != 0 && types()[1..].contains(&ty)
}

pub fn resolve_types() {
    // SAFETY: scenario start, single-threaded.
    unsafe {
        TYPES = [type_named("FV"), type_named("SPY"), type_named("ENGINEER"), type_named("SENGINEER"), type_named("YENGINEER")];
    }
}

/// `SpiedBy` on a raid's target (`subject`), `other` the spy.
pub fn on_spied(r: &EventRecord) {
    // SAFETY: single-threaded event delivery.
    let all = unsafe { &mut *(&raw mut ST) };
    for st in all.iter_mut() {
        for k in 0..st.n {
            let rd = &mut st.raids[k];
            if rd.target == r.subject && rd.step == R_CAPTURE {
                rd.step = R_DONE;
                rd.since = r.frame;
                st.spied += 1;
                Line::new()
                    .text("SC steal spied f=")
                    .num(i64::from(r.frame))
                    .kv("target", r.subject)
                    .kv("spy", r.other)
                    .log();
                return;
            }
        }
    }
}

// ------------------------------------------------------------- helpers

/// A building flag from the rules (`Capturable=`, `Spyable=`, ...),
/// cached per type and flag.
fn flag(ty: i64, key: &'static str) -> bool {
    static mut CACHE: [(i64, u8, bool); 64] = [(0, 0, false); 64];
    let k = match key {
        "Capturable" => 1,
        "Spyable" => 2,
        _ => 3,
    };
    // SAFETY: single-threaded module.
    let cache = unsafe { &mut *(&raw mut CACHE) };
    if let Some(e) = cache.iter().find(|e| e.0 == ty && e.1 == k) {
        return e.2;
    }
    let mut nb = [0u8; 32];
    let name = name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut nb).unwrap_or("");
    let mut vb = [0u8; 16];
    charge(COST_GET);
    let v = Rules::get(name, key, &mut vb).ok().and_then(|t| crate::logic::ini_bool(t.split(';').next().unwrap_or(""))).unwrap_or(false);
    if let Some(e) = cache.iter_mut().find(|e| e.0 == 0) {
        *e = (ty, k, v);
    }
    v
}

/// The ground (`Normal`) zone of `cell`: equal numbers reach each other.
fn zone(cell: i64) -> i64 {
    charge(COST_GET);
    get(Cell(cell), Prop::Zone_Normal).unwrap_or(-1)
}

fn unit(world: &WorldView, h: i64) -> Option<&OwnUnit> {
    world.own_units().iter().find(|u| u.handle == h && u.hp > 0)
}

/// ft/cap2: the one ownership rule (`operations::claim::free`).
fn claimable(ops: &Ops, e: &crate::operations::Entry) -> bool {
    crate::operations::claim::free(ops, e) || (e.op == OP_STEAL && e.can_take(OP_STEAL, ops.now))
}

fn set_op(ops: &mut Ops, h: i64, op: u8, frame: i32) {
    if op == OP_POOL && ops.detached.entries().iter().any(|e| e.handle == h && e.purpose == OP_STEAL && e.epoch <= frame) {
        ops.detached.take(h);
    }
    if let Some(e) = ops.roster[..ops.len].iter_mut().find(|e| e.handle == h) {
        if op == OP_POOL {
            e.finish(OP_STEAL, ops.now, frame);
        } else if e.op != op {
            e.transfer(op, ops.now, frame);
        }
    }
}

/// Enemy units that see through a spy (`DetectDisguise=`: dogs, ...)
/// within 6 cells of `cell`.
fn detectors_near(world: &WorldView, cell: i64) -> i64 {
    let mut n = 0;
    for e in world.enemy_units() {
        if dist2(e.cell, cell) <= 36 && flag(e.ty, "DetectDisguise") {
            n += 1;
        }
    }
    for b in world.enemy_buildings() {
        if dist2(b.cell, cell) <= 100 && flag(b.ty, "DetectDisguise") {
            n += 1;
        }
    }
    n
}

/// The building a rider (spy or engineer) from `from` goes for: its value
/// (spy: a lab x3 for its tech; engineer: a yard x2.5, a lab x2) over the
/// way and the fire there; a spy's also over the detectors near it.
fn pick_target(world: &WorldView, d: &crate::squad::logic::Danger, from: i64, spy: bool, taken: &[i64]) -> Option<(i64, i64, i64)> {
    use crate::econ::*;
    let mut best = (0i64, None);
    for b in world.enemy_buildings() {
        if b.hp <= 0 || taken.contains(&b.handle) {
            continue;
        }
        if !flag(b.ty, if spy { "Spyable" } else { "Capturable" }) {
            continue;
        }
        let role = production::class(b.ty).role;
        let pct: i64 = if spy {
            match role {
                B_LAB => 300,
                B_WARFACTORY => 150,
                B_REFINERY => 130,
                B_POWER => 120,
                _ => 100,
            }
        } else if type_info(b.ty).has(F_YARD) {
            250
        } else {
            match role {
                B_LAB => 200,
                B_WARFACTORY => 150,
                B_REFINERY => 130,
                _ => 100,
            }
        };
        let fire = d.total(cx(b.cell), cy(b.cell));
        let mut score = i64::from(b.cost.max(100)) * pct * 10 / (20 + dist(from, b.cell)) * 1000 / (1000 + fire / 10);
        if spy {
            score /= 1 + detectors_near(world, b.cell);
        }
        if score > best.0 {
            let owner = world.enemies[..world.enemies_len].get(usize::from(b.owner)).map_or(0, |e| e.handle);
            best = (score, Some((b.handle, b.cell, owner)));
        }
    }
    charge(COST_STEP * 10 * world.en_bld_len as i64);
    best.1
}

/// The drop point around `target` and the fire on the way there: the
/// cheapest of 2/4/6 cells x 8 directions by the fire on its last
/// `APPROACH` cells (x8; the long way there is much the same for all) +
/// fire at the point (+ a little per cell out, the rider walks it). A
/// full route per candidate overran the frame's budget (smoke T9-steal).
fn drop_point(d: &crate::squad::logic::Danger, from: i64, target: i64) -> (i64, i64) {
    const DIRS: [(i64, i64); 8] = [(1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)];
    const APPROACH: i64 = 12;
    let a = (cx(from), cy(from));
    let z = zone(from);
    let mut best = (i64::MAX, target);
    for r in [2i64, 4, 6] {
        for (dx, dy) in DIRS {
            let p = (cx(target) + dx * r, cy(target) + dy * r);
            if p.0 < 1 || p.1 < 1 {
                continue;
            }
            if zone(cell_at(p.0, p.1)) != z {
                continue;
            }
            let q = toward(cell_at(p.0, p.1), from, APPROACH);
            let fire = d.along((cx(q), cy(q)), p);
            let cost = fire * 8 + d.total(p.0, p.1) + r * 200;
            if cost < best.0 {
                best = (cost, cell_at(p.0, p.1));
            }
        }
    }
    let (_, fire) = d.route(a, (cx(best.1), cy(best.1)), DETOUR);
    charge(COST_STEP * 24 * 12 + COST_STEP * 3 * 30);
    (best.1, fire)
}

// ---------------------------------------------------------------- asks

/// Production asks (lib.rs phase 21, every 900 frames): riders (a spy
/// while one can be built, else an engineer) and an IFV for each.
pub fn asks(prod: &mut Prod, ops: &Ops, world: &WorldView, frame: i32) {
    if fv() == 0 || world.home == 0 || frame < ASK_FROM || world.enemy_buildings().is_empty() || !production::buildable(prod, fv()) {
        return;
    }
    let riders = world.own_units().iter().filter(|u| is_rider(u.ty)).count() as i32 + ops.absent(world, OP_STEAL, is_rider);
    let need = (WANT_RIDERS - riders).max(0);
    if need > 0 {
        let spy = types()[1];
        let ty = if production::buildable(prod, spy) {
            spy
        } else {
            types()[2..].iter().copied().find(|&t| production::buildable(prod, t)).unwrap_or(0)
        };
        if ty != 0 {
            production::ask(prod, ty, need, 5, OP_STEAL, frame);
        }
    }
    let ifvs = world.own_units().iter().filter(|u| u.ty == fv()).count() as i32;
    let more = (riders + need - ifvs).clamp(0, MAX_RAIDS as i32);
    if more > 0 {
        prod.ledger.refresh(OP_STEAL, 0, 2, fv(), more, 5, frame);
    }
}

// ---------------------------------------------------------------- plan

pub fn plan(s: usize, ops: &mut Ops, world: &WorldView, frame: i32) {
    if fv() == 0 || world.home == 0 {
        return;
    }
    let st = state(world.me);
    if !st.active {
        if frame >= st.next_team {
            start(s, st, ops, world, frame);
        }
        return;
    }
    for rd in &st.raids[..st.n] {
        if rd.step < R_DONE && rd.ifv != 0 {
            set_op(ops, rd.ifv, OP_STEAL, frame);
            set_op(ops, rd.rider, OP_STEAL, frame);
        }
    }
    let op = &mut ops.ops[OP_STEAL as usize];
    op.launched = true;
}

fn start(s: usize, st: &mut State, ops: &mut Ops, world: &WorldView, frame: i32) {
    let near = |c: i64| dist2(c, world.home) <= NEAR_HOME * NEAR_HOME;
    // Riders: on foot near home, or already in one of our IFVs.
    let mut riders = [(0i64, 0i64, false); 8];
    let mut nr = 0;
    let mut page = [NO_HANDLE; 32];
    for &ty in &types()[1..] {
        if ty == 0 {
            continue;
        }
        let n = Find::objects().owned_by(House(world.me)).of_type(TypeRef(ty)).page(&mut page, 0).map_or(0, |r| r.0);
        charge(COST_FIND_PAGE + COST_FIND_ROW * n as i64);
        for &h in &page[..n] {
            if nr == riders.len() {
                break;
            }
            // ft/k-crew K-02: a repair IFV's engineer is not a raider.
            if super::mend::reserved(world.me, h) || ops.detached.entries().iter().any(|e| e.handle == h && e.purpose != OP_STEAL) {
                continue;
            }
            charge(COST_GET * 2);
            let t = get(Techno(h), Prop::Transport).unwrap_or(0);
            if t != 0 {
                if get(Techno(t), Prop::Type).unwrap_or(0) == fv() {
                    riders[nr] = (h, t, is_spy(ty));
                    nr += 1;
                }
                continue;
            }
            if world.own_units().iter().any(|u| u.handle == h && u.hp > 0 && near(u.cell)) {
                riders[nr] = (h, 0, is_spy(ty));
                nr += 1;
            }
        }
    }
    if nr == 0 {
        st.next_team = frame + 30;
        return;
    }
    let d = crate::squad::danger(world, s, frame);
    let mut taken = [0i64; MAX_RAIDS];
    let mut used_ifv = [0i64; MAX_RAIDS];
    let mut n = 0;
    // Loaded IFVs first, then riders on foot with the nearest empty IFV.
    for pass in [true, false] {
        for &(h, carrier, spy) in &riders[..nr] {
            if n == MAX_RAIDS || (carrier != 0) != pass {
                continue;
            }
            let ifv = if carrier != 0 {
                let ok = ops.roster[..ops.len].iter().any(|e| e.handle == carrier && (claimable(ops, &e) || e.op == OP_STEAL));
                if !ok {
                    continue;
                }
                carrier
            } else {
                let Some(r) = unit(world, h) else { continue };
                let mut best = (i64::MAX, 0i64);
                for e in &ops.roster[..ops.len] {
                    let u = &world.own[e.idx as usize];
                    if u.ty != fv() || u.carried || u.hp < 70 || !claimable(ops, &e) || used_ifv.contains(&u.handle) || !near(u.cell) {
                        continue;
                    }
                    if riders[..nr].iter().any(|x| x.1 == u.handle) {
                        continue;
                    }
                    let dd = dist2(u.cell, r.cell);
                    if dd < best.0 {
                        best = (dd, u.handle);
                    }
                }
                if best.1 == 0 {
                    continue;
                }
                charge(COST_GET);
                if get(Techno(best.1), Prop::PassengerCount).unwrap_or(1) != 0 {
                    continue;
                }
                best.1
            };
            let from = unit(world, ifv).map_or(world.home, |u| u.cell);
            let Some((target, cell, owner)) = pick_target(world, d, from, spy, &taken[..n]) else { continue };
            let (drop, fire) = drop_point(d, from, cell);
            let straight = d.along((cx(from), cy(from)), (cx(cell), cy(cell)));
            st.raids[n] = Raid {
                step: if carrier != 0 { R_DRIVE } else { R_BOARD },
                since: frame,
                ifv,
                rider: h,
                spy,
                target,
                target_cell: cell,
                target_owner: owner,
                drop,
                drop_at: frame,
                fire,
                straight,
                ..RAID_EMPTY
            };
            taken[n] = target;
            used_ifv[n] = ifv;
            n += 1;
        }
    }
    if n == 0 {
        st.next_team = frame + 30;
        return;
    }
    st.n = n;
    st.active = true;
    st.teams += 1;
    let op = &mut ops.ops[OP_STEAL as usize];
    op.launched = true;
    op.launches += 1;
    op.last_launch = frame;
    op.squad.goal = st.raids[0].target_cell;
    op.squad.set_mode(M_ENGAGE, frame);
    for rd in &st.raids[..n] {
        // M2 S0: the raid's go, log only.
        if cfg!(not(feature = "play")) {
            crate::engage_log::go_hold(crate::model::current(), frame, crate::botlog::Fam::Steal, rd.target_cell, true, 0, 2, 0, rd.target);
        }
        set_op(ops, rd.ifv, OP_STEAL, frame);
        set_op(ops, rd.rider, OP_STEAL, frame);
        Line::new()
            .text("SC steal raid f=")
            .num(i64::from(frame))
            .text(if rd.spy { " rider=spy" } else { " rider=eng" })
            .kv("ifv", rd.ifv)
            .kv("loaded", i64::from(rd.step == R_DRIVE))
            .kv("target", rd.target)
            .text(" at ")
            .cell(rd.target_cell)
            .text(" drop ")
            .cell(rd.drop)
            .kv("fire", rd.fire)
            .kv("straight", rd.straight)
            .log();
    }
}

// ------------------------------------------------------------- tactics

pub fn tactics(s: usize, ops: &mut Ops, world: &WorldView, exec: &mut Exec, frame: i32) {
    if fv() == 0 {
        return;
    }
    let st = state(world.me);
    if !st.active {
        return;
    }
    let d = crate::squad::danger(world, s, frame);
    let me = House(world.me);
    for k in 0..st.n {
        let mut rd = st.raids[k];
        let before = rd.step;
        step(st, &mut rd, d, world, exec, me, frame);
        if rd.step != before {
            Line::new()
                .text("SC steal step f=")
                .num(i64::from(frame))
                .kv("ifv", rd.ifv)
                .text(" ")
                .text(R_NAMES[before as usize])
                .text("->")
                .text(R_NAMES[rd.step as usize])
                .kv("target", rd.target)
                .log();
            rd.since = frame;
            if rd.step >= R_DONE {
                if rd.trigger != 0 {
                    let _ = TriggerRef(rd.trigger).remove();
                    rd.trigger = 0;
                }
                // The IFV goes home, back to the pool.
                if unit(world, rd.ifv).is_some() {
                    exec.issue(rd.ifv, Command::Move, world.home, frame, true);
                }
                set_op(ops, rd.ifv, OP_POOL, frame);
                set_op(ops, rd.rider, OP_POOL, frame);
                if rd.step == R_FAIL {
                    st.fails += 1;
                }
            }
        }
        st.raids[k] = rd;
    }
    if st.raids[..st.n].iter().all(|r| r.step >= R_DONE) {
        st.active = false;
        st.n = 0;
        st.next_team = frame + COOLDOWN;
        let op = &mut ops.ops[OP_STEAL as usize];
        op.launched = false;
        op.squad.stand_down(M_IDLE, frame);
        status(world.me, frame);
    }
}

fn step(st: &mut State, rd: &mut Raid, d: &crate::squad::logic::Danger, world: &WorldView, exec: &mut Exec, me: House, frame: i32) {
    let elapsed = frame - rd.since;
    let ifv = unit(world, rd.ifv).copied();
    let rider = unit(world, rd.rider).copied();
    // The target already ours (another raid, or the engineer did it).
    charge(COST_GET);
    let owner = get(Techno(rd.target), Prop::Owner).unwrap_or(0);
    let target_alive = get(Techno(rd.target), Prop::Health).is_ok_and(|hp| hp > 0);
    if owner == world.me && rd.step < R_DONE {
        if rd.step == R_CAPTURE {
            st.captured += 1;
            super::forward_build::captured(world.me, rd.target, rd.target_cell, frame);
            Line::new().text("SC steal captured f=").num(i64::from(frame)).kv("target", rd.target).kv("from", rd.target_owner).log();
        }
        rd.step = R_DONE;
        return;
    }
    if !target_alive && rd.step < R_DONE {
        rd.step = R_FAIL;
        return;
    }
    match rd.step {
        R_BOARD => {
            let (Some(_), Some(r)) = (ifv, rider) else {
                rd.step = R_FAIL;
                return;
            };
            if r.carried {
                rd.step = R_DRIVE;
                return;
            }
            if elapsed > BOARD_MAX {
                rd.step = R_FAIL;
                return;
            }
            exec.issue(rd.rider, Command::Enter, rd.ifv, frame, false);
        }
        R_DRIVE => {
            let Some(v) = ifv else {
                st.lost_ifv += 1;
                rd.step = R_FAIL;
                return;
            };
            if !rider.is_some_and(|r| r.carried) {
                // The rider got out (or died) on the way.
                rd.step = if rider.is_some() { R_UNLOAD } else { R_FAIL };
                if rider.is_none() {
                    st.lost_rider += 1;
                }
                return;
            }
            // Item 10: the raid waits at home (its units claimed) while
            // the forward buildings are made ready.
            if !super::forward_build::may_go(world.me, frame) {
                rd.since = frame;
                if v.moving {
                    exec.issue(rd.ifv, Command::Stop, 0, frame, false);
                }
                return;
            }
            let to_drop = dist(v.cell, rd.drop);
            if v.hp < RETREAT_HP && to_drop > 8 {
                st.turned_back += 1;
                rd.step = R_FAIL;
                return;
            }
            if elapsed > DRIVE_MAX {
                rd.step = R_FAIL;
                return;
            }
            if to_drop <= 2 || dist(v.cell, rd.target_cell) <= 3 {
                st.arrived += 1;
                exec.issue(rd.ifv, Command::UnloadPassengers, 0, frame, true);
                rd.unloaded = frame;
                rd.step = R_UNLOAD;
                return;
            }
            // A new drop point now and then (the defenses moved).
            if frame - rd.drop_at > 300 {
                let (p, fire) = drop_point(d, v.cell, rd.target_cell);
                rd.drop = p;
                rd.fire = fire;
                rd.drop_at = frame;
            }
            let (way, _) = d.route((cx(v.cell), cy(v.cell)), (cx(rd.drop), cy(rd.drop)), DETOUR);
            // A side waypoint can be off the map or across water: then
            // straight to the drop (an unreachable Move leaves it idle).
            let way = cell_at(way.0, way.1);
            let way = if way == rd.drop || zone(way) == zone(v.cell) { way } else { rd.drop };
            exec.issue(rd.ifv, Command::Move, way, frame, false);
        }
        R_UNLOAD => {
            let Some(r) = rider else {
                st.lost_rider += 1;
                rd.step = R_FAIL;
                return;
            };
            if r.carried {
                if elapsed > 150 || ifv.is_none() {
                    rd.step = R_FAIL;
                } else if frame - rd.unloaded >= 30 {
                    exec.issue(rd.ifv, Command::UnloadPassengers, 0, frame, true);
                    rd.unloaded = frame;
                }
                return;
            }
            // Out and on the map: 17 at the target (its arrival captures or
            // infiltrates); the IFV pulls back a little.
            charge(COST_GET);
            let on_map = get(Techno(rd.rider), Prop::OnMap).unwrap_or(1);
            if on_map == 0 {
                return;
            }
            capture(rd, me, frame);
            if rd.spy {
                if let Ok(t) = Trigger::on(Event::SPIED_BY).bind(Techno(rd.target)).enqueue(KEY_SPIED).done() {
                    rd.trigger = t.0;
                }
            }
            if let Some(v) = ifv {
                exec.issue(rd.ifv, Command::Move, toward(v.cell, world.home, 4), frame, false);
            }
            rd.step = R_CAPTURE;
        }
        R_CAPTURE => {
            if rider.is_none() {
                // A spy's infiltration ends with the event first (R_DONE);
                // gone without it: dead (or the event is not raised).
                st.lost_rider += 1;
                rd.step = R_FAIL;
                return;
            }
            if elapsed > CAPTURE_MAX {
                rd.step = R_FAIL;
                return;
            }
            if frame - rd.ordered >= 90 && rider.is_some_and(|r| !r.moving) {
                capture(rd, me, frame);
            }
        }
        _ => {}
    }
}

fn capture(rd: &mut Raid, me: House, frame: i32) {
    charge(COST_ORDER);
    crate::exec::meter().orders += 1;
    let units = [Techno(rd.rider)];
    let ok = crate::commit::send(me, &Order::capture_building(&units, Techno(rd.target))).is_ok();
    rd.ordered = frame;
    Line::new()
        .text("SC steal order17 f=")
        .num(i64::from(frame))
        .kv("rider", rd.rider)
        .kv("target", rd.target)
        .kv("ok", i64::from(ok))
        .log();
}

pub fn status(house: i64, frame: i32) {
    if cfg!(feature = "play") || fv() == 0 {
        return;
    }
    let st = state(house);
    if st.teams == 0 {
        return;
    }
    Line::new()
        .text("SC steal f=")
        .num(i64::from(frame))
        .kv("active", i64::from(st.active))
        .kv("teams", i64::from(st.teams))
        .kv("arrived", i64::from(st.arrived))
        .kv("captured", i64::from(st.captured))
        .kv("spied", i64::from(st.spied))
        .kv("lost_ifv", i64::from(st.lost_ifv))
        .kv("lost_rider", i64::from(st.lost_rider))
        .kv("back", i64::from(st.turned_back))
        .kv("fails", i64::from(st.fails))
        .log();
}
