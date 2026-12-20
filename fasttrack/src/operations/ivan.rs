//! ft/i-special item 3 (FASTTRACK §3 T2, user 12-19): Crazy Ivan car bombs.
//!
//! A Crazy Ivan plants his time bomb on our own cheap carriers (an Attack
//! order at an own object; the engine keeps such a target for a house whose
//! Forces a module holds, `local/fasttrack` keeps-ally, RFC 0.6.8). The
//! `Fire` event of the Ivan dates the bomb: it goes off at
//! `fire frame + IvanTimedDelay + 1` (451; `sim/bomb.rs`: `Frame > end`).
//! Two ways to deliver it:
//!
//! - (a) run: bombed vehicles drive at the target and get there before the
//!   fuse. The team gathers and plants at a stage the vehicles can drive
//!   from in time (`RUN_FRAMES`), as safe as the danger map allows.
//! - (b) ride: an HTK (5 seats) takes up to five bombed infantry. In a
//!   transport the carrier is in limbo, where the fuse waits (`Frame > end`
//!   is only checked out of limbo), so the ride may take any time. Next to
//!   the target the HTK unloads them `UNLOAD_LEAD` frames before the first
//!   fuse ends (at once when it ended already), they walk at the target and
//!   the HTK drives off.
//!
//! The blast (`IvanWarhead`, `CellSpread=1.5`) hits our own units too: our
//! units within `CLEAR_CELLS` of a carrier whose fuse is about to end are
//! moved off.
//!
//! The team is one operation (`OP_IVAN`): Ivans, carriers and the HTK leave
//! the pool, home defense or an idle attack while it runs; the Ivans go back
//! to the pool once the bombs are on.

use vera20k_sdk::get;
use vera20k_sdk::prelude::*;

use super::{OP_IVAN, OP_POOL, Ops};
use crate::exec::{COST_GET, COST_STEP, Exec, charge};
use crate::perception::{OwnUnit, WorldView};
use crate::production::{self, Prod};
use crate::squad::kinds::type_named;
use crate::tactics::{M_ENGAGE, M_IDLE};
use crate::util::{F_YARD, Line, cell_at, cx, cy, dist, dist2, toward, type_info};

pub const KEY_FIRE: i32 = 61;

/// `IvanTimedDelay` + 1: the frame after the fire frame plus this one is
/// the first the bomb goes off on.
const FUSE: i32 = 451;
/// (a): plant only where the vehicles drive to the target within this many
/// frames (the fuse less a margin for the plant order and the path).
const RUN_FRAMES: i64 = 300;
/// (b): unload this long before the first fuse ends.
const UNLOAD_LEAD: i32 = 45;
/// Frames per passenger leaving the HTK (smoke: ~15).
const EXIT_FRAMES: i32 = 15;
/// Our units this close (cells) to a carrier about to go off move away, and
/// how far; "about to" is this many frames.
const CLEAR_CELLS: i64 = 3;
const CLEAR_STEP: i64 = 5;
const CLEAR_FRAMES: i32 = 75;
/// Units stay with the team this long at most in each step before it is
/// given up: gathering, planting, boarding, the ride.
const GATHER_MAX: i32 = 1500;
const PLANT_MAX: i32 = 900;
const RIDE_MAX: i32 = 3000;
/// Between teams.
const COOLDOWN: i32 = 600;
/// An Ivan's plant order is renewed after this long without a shot (its
/// `ROF=50` reload included), at most `PLANT_TRIES` times per carrier.
const PLANT_WAIT: i32 = 120;
const PLANT_TRIES: u8 = 3;
/// Carriers: vehicles up to this cost (a), infantry up to this cost (b).
const CHEAP_VEHICLE: i32 = 900;
const CHEAP_INFANTRY: i32 = 200;
const MAX_IVANS: usize = 3;
const MAX_CARS: usize = 5;
/// (a): vehicles per Ivan.
const CARS_PER_IVAN: usize = 2;
/// Production asks (every 900 frames): Ivans kept, riders and HTK for (b).
const WANT_IVANS: i32 = 2;

const T_IDLE: u8 = 0;
const T_GATHER: u8 = 1;
const T_PLANT: u8 = 2;
const T_RUN: u8 = 3;
const T_RIDE: u8 = 4;
const T_DROP: u8 = 5;
const T_NAMES: [&str; 6] = ["idle", "gather", "plant", "run", "ride", "drop"];

const MODE_RUN: u8 = 1;
const MODE_RIDE: u8 = 2;

#[derive(Clone, Copy)]
struct Car {
    handle: i64,
    /// The frame its bomb goes off (0: no bomb yet).
    end: i32,
    /// The Ivan sent to plant on it, when, and how many tries.
    ivan: i64,
    asked: i32,
    tries: u8,
    /// Last known cell (the blast is where the carrier was).
    cell: i64,
    done: bool,
}

const CAR_EMPTY: Car = Car { handle: 0, end: 0, ivan: 0, asked: 0, tries: 0, cell: 0, done: false };

#[derive(Clone, Copy)]
struct Team {
    step: u8,
    mode: u8,
    since: i32,
    target: i64,
    target_cell: i64,
    target_hp0: i64,
    target_ty: i64,
    stage: i64,
    htk: i64,
    ivans: [i64; MAX_IVANS],
    /// The frame each Ivan last fired (reload).
    fired: [i32; MAX_IVANS],
    nivan: usize,
    cars: [Car; MAX_CARS],
    ncar: usize,
    unloaded_at: i32,
    /// The HTK has left the stage (no more waiting for riders).
    rolling: bool,
}

const TEAM_EMPTY: Team = Team {
    step: T_IDLE,
    mode: 0,
    since: 0,
    target: 0,
    target_cell: 0,
    target_hp0: 0,
    target_ty: 0,
    stage: 0,
    htk: 0,
    ivans: [0; MAX_IVANS],
    fired: [0; MAX_IVANS],
    nivan: 0,
    cars: [CAR_EMPTY; MAX_CARS],
    ncar: 0,
    unloaded_at: 0,
    rolling: false,
};

pub struct State {
    house: i64,
    t: Team,
    next_team: i32,
    // Stats (`SC ivan` lines).
    pub teams: i32,
    pub bombs: i32,
    pub blasts: i32,
    pub near: i32,
    pub wasted: i32,
    pub aborts: i32,
    pub cleared: i32,
    pub target_hits: i32,
}

const STATE_EMPTY: State = State {
    house: 0,
    t: TEAM_EMPTY,
    next_team: 0,
    teams: 0,
    bombs: 0,
    blasts: 0,
    near: 0,
    wasted: 0,
    aborts: 0,
    cleared: 0,
    target_hits: 0,
};

const SEATS: usize = 8;
static mut ST: [State; SEATS] = [STATE_EMPTY; SEATS];

/// The state of the seat playing `house` (taken on first use).
fn state(house: i64) -> &'static mut State {
    // SAFETY: single-threaded module; callers keep no reference across calls.
    let all = unsafe { &mut *(&raw mut ST) };
    let k = all.iter().position(|s| s.house == house).or_else(|| all.iter().position(|s| s.house == 0)).unwrap_or(0);
    all[k].house = house;
    &mut all[k]
}

static mut TYPES: [i64; 3] = [0; 3];
const TY_IVAN: usize = 0;
const TY_HTK: usize = 1;
const TY_E2: usize = 2;

fn ty(k: usize) -> i64 {
    // SAFETY: written once at scenario start.
    unsafe { TYPES[k] }
}

/// Scenario start: the types, and a `Fire` trigger on the Ivan.
pub fn resolve_types() {
    // SAFETY: scenario start, single-threaded.
    unsafe {
        TYPES = [type_named("IVAN"), type_named("HTK"), type_named("E2")];
    }
    if let Ok(t) = TypeRef::techno_type("IVAN") {
        let _ = Trigger::on(Event::FIRE).bind(t).enqueue(KEY_FIRE).done();
    }
}

/// `Fire` of an Ivan (`subject`) at `other`: a bomb on a carrier of ours
/// (the fuse starts now).
pub fn on_fire(r: &EventRecord) {
    // SAFETY: single-threaded event delivery.
    let all = unsafe { &mut *(&raw mut ST) };
    for st in all.iter_mut() {
        let t = &mut st.t;
        if t.step == T_IDLE {
            continue;
        }
        if let Some(i) = t.ivans[..t.nivan].iter().position(|&h| h == r.subject) {
            t.fired[i] = r.frame;
        }
        if let Some(c) = t.cars[..t.ncar].iter_mut().find(|c| c.handle == r.other && c.end == 0) {
            c.end = r.frame + FUSE;
            c.ivan = 0;
            st.bombs += 1;
            Line::new()
                .text("SC ivan bomb f=")
                .num(i64::from(r.frame))
                .kv("ivan", r.subject)
                .kv("car", r.other)
                .kv("end", i64::from(c.end))
                .log();
            return;
        }
    }
}

// ------------------------------------------------------------- helpers

fn unit(world: &WorldView, h: i64) -> Option<&OwnUnit> {
    world.own_units().iter().find(|u| u.handle == h && u.hp > 0)
}

/// ft/cap2: the one ownership rule (`operations::claim::free`).
fn claimable(ops: &Ops, e: &crate::operations::Entry) -> bool {
    crate::operations::claim::free(ops, e) || (e.op == OP_IVAN && e.can_take(OP_IVAN, ops.now))
}

fn set_op(ops: &mut Ops, h: i64, op: u8, frame: i32) {
    if let Some(e) = ops.roster[..ops.len].iter_mut().find(|e| e.handle == h) {
        if op == OP_POOL {
            e.finish(OP_IVAN, ops.now, frame);
        } else if e.op != op {
            e.transfer(op, ops.now, frame);
        }
    }
}

/// An enemy building worth hitting from `from`: its value (a yard x2;
/// factories and labs x1.5; refineries x1.3; power x1.2; defenses x0.8)
/// over the way there. `(handle, cell, type)`.
pub fn pick_target(world: &WorldView, from: i64, reach: i64) -> Option<(i64, i64, i64)> {
    use crate::econ::*;
    let mut best = (0i64, None);
    for b in world.enemy_buildings() {
        if b.hp <= 0 || b.cost < 300 {
            continue;
        }
        let d = dist(from, b.cell);
        if reach > 0 && d > reach {
            continue;
        }
        let pct = if type_info(b.ty).has(F_YARD) {
            200
        } else {
            match production::class(b.ty).role {
                B_WARFACTORY | B_BARRACKS | B_LAB | B_AIRFIELD | B_NAVAL_YARD => 150,
                B_REFINERY => 130,
                B_POWER => 120,
                B_DEFENSE | B_AA_DEFENSE => 80,
                _ => 100,
            }
        };
        // Value over the square of the way (a far yard is not worth the
        // trip a near barracks is).
        let score = i64::from(b.cost) * pct * 1000 / ((10 + d) * (10 + d));
        if score > best.0 {
            best = (score, Some((b.handle, b.cell, b.ty)));
        }
    }
    charge(COST_STEP * 6 * world.en_bld_len as i64);
    best.1
}

/// Cells a unit of `Speed=` `speed` drives in `frames` (with a 30% margin
/// for the path).
fn cells_in(world: &WorldView, frames: i64, speed: i32) -> i64 {
    world.kspeed * i64::from(speed.max(1)) * frames / 1000 * 7 / 10
}

// ---------------------------------------------------------------- asks

/// Production asks (lib.rs phase 21, every 900 frames with the squad
/// asks): Ivans to keep, and for the ride an HTK and riders.
pub fn asks(prod: &mut Prod, ops: &Ops, world: &WorldView, frame: i32) {
    if ty(TY_IVAN) == 0 || world.home == 0 || world.enemy_buildings().is_empty() {
        return;
    }
    let have = |t: i64| world.own_units().iter().filter(|u| u.ty == t).count() as i32 + ops.absent(world, OP_IVAN, |ty| ty == t);
    let n = (WANT_IVANS - have(ty(TY_IVAN))).max(0);
    if n > 0 {
        production::ask(prod, ty(TY_IVAN), n, 10, OP_IVAN, frame);
    }
    if have(ty(TY_IVAN)) > 0 {
        if have(ty(TY_HTK)) == 0 {
            prod.ledger.refresh(OP_IVAN, 0, 2, ty(TY_HTK), 1, 5, frame);
        }
        let riders = (5 - have(ty(TY_E2))).max(0);
        if riders > 0 {
            prod.ledger.refresh(OP_IVAN, 0, 3, ty(TY_E2), riders, 5, frame);
        }
    }
}

// ---------------------------------------------------------------- plan

/// Once per think (operations phase): start a team, check the running one.
pub fn plan(s: usize, ops: &mut Ops, world: &WorldView, frame: i32) {
    if ty(TY_IVAN) == 0 || world.home == 0 {
        return;
    }
    let st = state(world.me);
    if st.t.step == T_IDLE {
        if frame >= st.next_team {
            start(s, st, ops, world, frame);
        }
        return;
    }
    // Members still alive keep the operation; the dead are dropped.
    let t = &mut st.t;
    let mut k = 0;
    for i in 0..t.nivan {
        if unit(world, t.ivans[i]).is_some() {
            t.ivans[k] = t.ivans[i];
            t.fired[k] = t.fired[i];
            k += 1;
        }
    }
    t.nivan = k;
    for h in t.ivans[..t.nivan].iter().chain(core::iter::once(&t.htk)).chain(t.cars[..t.ncar].iter().map(|c| &c.handle)) {
        if *h != 0 {
            set_op(ops, *h, OP_IVAN, frame);
        }
    }
    let op = &mut ops.ops[OP_IVAN as usize];
    op.launched = true;
    op.squad.goal = t.target_cell;
}

fn start(s: usize, st: &mut State, ops: &mut Ops, world: &WorldView, frame: i32) {
    let mut t = TEAM_EMPTY;
    // Ivans on foot that may leave what they do.
    for e in &ops.roster[..ops.len] {
        let u = &world.own[e.idx as usize];
        if u.ty == ty(TY_IVAN) && !u.carried && u.hp > 50 && (claimable(ops, &e) || e.op == OP_IVAN) && t.nivan < MAX_IVANS {
            t.ivans[t.nivan] = u.handle;
            t.nivan += 1;
        }
    }
    if t.nivan == 0 {
        return;
    }
    let ivan_at = world.own_units().iter().find(|u| u.handle == t.ivans[0]).map_or(world.home, |u| u.cell);
    // (b) an empty HTK and cheap infantry near the Ivans; else (a) cheap
    // vehicles.
    let near = |c: i64| dist2(c, ivan_at) <= 30 * 30;
    let mut htk = 0;
    for e in &ops.roster[..ops.len] {
        let u = &world.own[e.idx as usize];
        if u.ty == ty(TY_HTK) && !u.carried && u.hp > 70 && claimable(ops, &e) && near(u.cell) {
            charge(COST_GET);
            if get(Techno(u.handle), Prop::PassengerCount).unwrap_or(1) == 0 {
                htk = u.handle;
                break;
            }
        }
    }
    let mut riders = [0i64; MAX_CARS];
    let mut nr = 0;
    if htk != 0 {
        for e in &ops.roster[..ops.len] {
            let u = &world.own[e.idx as usize];
            if nr < MAX_CARS
                && u.category == 0
                && !u.carried
                && u.ty != ty(TY_IVAN)
                && type_info(u.ty).cost <= CHEAP_INFANTRY
                && !production::class(u.ty).guard
                && claimable(ops, &e)
                && near(u.cell)
            {
                riders[nr] = u.handle;
                nr += 1;
            }
        }
    }
    let target;
    if htk != 0 && nr >= 2 {
        t.mode = MODE_RIDE;
        t.htk = htk;
        for &h in &riders[..nr] {
            t.cars[t.ncar] = Car { handle: h, ..CAR_EMPTY };
            t.ncar += 1;
        }
        target = pick_target(world, ivan_at, 0);
        // Planted where the HTK stands (it holds there).
        t.stage = world.own_units().iter().find(|u| u.handle == htk).map_or(ivan_at, |u| u.cell);
    } else {
        t.mode = MODE_RUN;
        let want = (t.nivan * CARS_PER_IVAN).min(MAX_CARS);
        // Cheapest first (then fastest).
        let mut cands = [(i32::MAX, 0i64, 0i32); 16];
        let mut nc = 0;
        for e in &ops.roster[..ops.len] {
            let u = &world.own[e.idx as usize];
            let cost = type_info(u.ty).cost;
            if u.category != 1 || u.air || u.carried || u.hp < 90 || cost > CHEAP_VEHICLE || !claimable(ops, &e) || !near(u.cell) || u.zone != world.home_zone {
                continue;
            }
            let key = cost * 100 - u.speed;
            let mut at = nc.min(16);
            while at > 0 && key < cands[at - 1].0 {
                at -= 1;
            }
            if at >= 16 {
                continue;
            }
            let end = (nc + 1).min(16);
            for j in (at + 1..end).rev() {
                cands[j] = cands[j - 1];
            }
            cands[at] = (key, u.handle, u.speed);
            nc = end;
        }
        if nc == 0 {
            st.next_team = frame + 30;
            return;
        }
        let mut slowest = i32::MAX;
        for &(_, h, sp) in &cands[..nc.min(want)] {
            t.cars[t.ncar] = Car { handle: h, ..CAR_EMPTY };
            t.ncar += 1;
            slowest = slowest.min(sp);
        }
        target = pick_target(world, ivan_at, 0);
        if let Some((_, cell, _)) = target {
            t.stage = run_stage(s, world, ivan_at, cell, cells_in(world, RUN_FRAMES, slowest));
        }
    }
    let Some((h, cell, tty)) = target else {
        st.next_team = frame + 30;
        return;
    };
    t.target = h;
    t.target_cell = cell;
    t.target_ty = tty;
    charge(COST_GET);
    t.target_hp0 = get(Techno(h), Prop::Health).unwrap_or(0);
    t.step = T_GATHER;
    t.since = frame;
    for &h in t.ivans[..t.nivan].iter().chain(core::iter::once(&t.htk)).chain(t.cars[..t.ncar].iter().map(|c| &c.handle)) {
        if h != 0 {
            set_op(ops, h, OP_IVAN, frame);
        }
    }
    let op = &mut ops.ops[OP_IVAN as usize];
    op.launched = true;
    op.launches += 1;
    op.last_launch = frame;
    op.squad.goal = cell;
    op.squad.set_mode(M_ENGAGE, frame);
    st.teams += 1;
    st.t = t;
    Line::new()
        .text("SC ivan team f=")
        .num(i64::from(frame))
        .text(if t.mode == MODE_RIDE { " mode=ride" } else { " mode=run" })
        .kv("ivans", t.nivan as i64)
        .kv("cars", t.ncar as i64)
        .kv("htk", t.htk)
        .kv("target", h)
        .text(" at ")
        .cell(cell)
        .text(" stage ")
        .cell(t.stage)
        .kv("dist", dist(t.stage, cell))
        .log();
}

/// (a): where to plant: on the way from `from` to `target`, `run` cells
/// short of it, then back toward `from` in 2-cell steps while that spot is
/// under enemy fire (danger map), but never more than `run` from it.
fn run_stage(s: usize, world: &WorldView, from: i64, target: i64, run: i64) -> i64 {
    let d = dist(from, target);
    if d <= run {
        return from;
    }
    let dg = crate::squad::danger(world, s, world.frame);
    let mut at = toward(target, from, run);
    {
        for back in 0..10 {
            if dg.total(cx(at), cy(at)) == 0 {
                break;
            }
            let farther = toward(target, from, (run - 2 * (back + 1)).max(run / 2));
            if farther == at {
                break;
            }
            at = farther;
        }
    }
    at
}

// ------------------------------------------------------------- tactics

/// Each tactics pass: the team's orders.
pub fn tactics(ops: &mut Ops, world: &WorldView, exec: &mut Exec, frame: i32) {
    if ty(TY_IVAN) == 0 {
        return;
    }
    let st = state(world.me);
    if st.t.step == T_IDLE {
        return;
    }
    let mut t = st.t;
    // Carriers' cells (the blast is where it was last).
    let htk_cell = unit(world, t.htk).map_or(0, |u| u.cell);
    for c in t.cars[..t.ncar].iter_mut() {
        if let Some(u) = unit(world, c.handle) {
            // A passenger reads no cell of its own: the HTK's.
            c.cell = if u.carried { htk_cell } else { u.cell };
        }
    }
    clear_blasts(st, &t, world, exec, frame);
    let elapsed = frame - t.since;
    let next = match t.step {
        T_GATHER => gather(&mut t, world, exec, frame, elapsed),
        T_PLANT => plant(st, &mut t, world, exec, frame, elapsed),
        T_RUN => run(&mut t, world, exec, frame),
        T_RIDE => ride(&mut t, world, exec, frame, elapsed),
        T_DROP => drop(&mut t, world, exec, frame),
        _ => T_IDLE,
    };
    if next != t.step {
        Line::new()
            .text("SC ivan step f=")
            .num(i64::from(frame))
            .text(" ")
            .text(T_NAMES[t.step as usize])
            .text("->")
            .text(T_NAMES[next as usize])
            .kv("bombed", t.cars[..t.ncar].iter().filter(|c| c.end != 0).count() as i64)
            .kv("cars", t.ncar as i64)
            .log();
        if t.step == T_PLANT {
            // The Ivans go back to the pool once the bombs are on.
            for &h in &t.ivans[..t.nivan] {
                set_op(ops, h, OP_POOL, frame);
                exec.issue(h, Command::Move, world.home, frame, true);
            }
            t.nivan = 0;
        }
        t.step = next;
        t.since = frame;
    }
    if t.step == T_IDLE || all_done(&t, world, frame) {
        finish(st, &t, ops, world, frame);
        return;
    }
    st.t = t;
}

/// Run: every bombed carrier blew up (or its fuse is long over). Drop:
/// every bombed rider is out and blew up, or the drop is over.
fn all_done(t: &Team, world: &WorldView, frame: i32) -> bool {
    let gone = |c: &Car| c.end == 0 || unit(world, c.handle).is_none_or(|u| !u.carried && frame > c.end + 60);
    match t.step {
        T_RUN => t.cars[..t.ncar].iter().all(|c| c.end == 0 || unit(world, c.handle).is_none() || frame > c.end + 60),
        T_DROP => t.cars[..t.ncar].iter().all(gone) || frame - t.since > 600,
        _ => false,
    }
}

fn gather(t: &mut Team, world: &WorldView, exec: &mut Exec, frame: i32, elapsed: i32) -> u8 {
    if elapsed > GATHER_MAX || t.nivan == 0 || t.ncar == 0 {
        return T_IDLE;
    }
    let mut ready = true;
    for &h in &t.ivans[..t.nivan] {
        if let Some(u) = unit(world, h) {
            if dist2(u.cell, t.stage) > 4 * 4 {
                ready = false;
                exec.issue(h, Command::Move, t.stage, frame, false);
            }
        }
    }
    if t.mode == MODE_RIDE {
        // The HTK waits at the stage; riders come to it.
        if let Some(u) = unit(world, t.htk) {
            // Not before it stands (a moving transport takes no one in).
            if dist2(u.cell, t.stage) > 6 * 6 || u.moving {
                hold_htk(t, world, exec, frame);
                ready = false;
            }
        }
    }
    for c in &t.cars[..t.ncar] {
        if let Some(u) = unit(world, c.handle) {
            if dist2(u.cell, t.stage) > 4 * 4 {
                ready = false;
                exec.issue(c.handle, Command::Move, t.stage, frame, false);
            }
        }
    }
    if ready { T_PLANT } else { T_GATHER }
}

fn plant(st: &mut State, t: &mut Team, world: &WorldView, exec: &mut Exec, frame: i32, elapsed: i32) -> u8 {
    let after = if t.mode == MODE_RIDE { T_RIDE } else { T_RUN };
    let bombed = t.cars[..t.ncar].iter().filter(|c| c.end != 0).count();
    if elapsed > PLANT_MAX || t.nivan == 0 {
        return if bombed > 0 { after } else { T_IDLE };
    }
    // Bombed carriers go at once: (a) drive at the target, (b) board.
    for c in t.cars[..t.ncar].iter() {
        if c.end == 0 || unit(world, c.handle).is_none() {
            continue;
        }
        if t.mode == MODE_RUN {
            exec.issue(c.handle, Command::Move, t.target_cell, frame, false);
        } else {
            board(st, t, c, world, exec, frame);
        }
    }
    // Unbombed carriers (and the HTK) stand still for the Ivans.
    for c in t.cars[..t.ncar].iter() {
        if c.end == 0 && unit(world, c.handle).is_some_and(|u| u.moving && !u.carried) {
            exec.issue(c.handle, Command::Stop, 0, frame, false);
        }
    }
    hold_htk(t, world, exec, frame);
    // Free Ivans (reloaded, no plant pending) take the nearest unbombed
    // carrier.
    for i in 0..t.nivan {
        let ih = t.ivans[i];
        let Some(iu) = unit(world, ih) else { continue };
        if frame - t.fired[i] < 55 && t.fired[i] != 0 {
            continue;
        }
        if let Some(c) = t.cars[..t.ncar].iter_mut().find(|c| c.ivan == ih && c.end == 0) {
            if frame - c.asked < PLANT_WAIT {
                exec.issue(ih, Command::Attack, c.handle, frame, false);
                continue;
            }
            // No shot in time: try again (or give the carrier up).
            c.ivan = 0;
            if c.tries >= PLANT_TRIES {
                c.done = true;
            }
        }
        let mut best = (i64::MAX, usize::MAX);
        for (k, c) in t.cars[..t.ncar].iter().enumerate() {
            if c.end != 0 || c.ivan != 0 || c.done {
                continue;
            }
            let Some(u) = unit(world, c.handle) else { continue };
            if u.carried {
                continue;
            }
            let d = dist2(u.cell, iu.cell);
            if d < best.0 {
                best = (d, k);
            }
        }
        if best.1 != usize::MAX {
            let c = &mut t.cars[best.1];
            c.ivan = ih;
            c.asked = frame;
            c.tries += 1;
            exec.issue(ih, Command::Attack, c.handle, frame, true);
        }
    }
    charge(COST_STEP * 8 * (t.nivan * t.ncar) as i64);
    let open = t.cars[..t.ncar].iter().filter(|c| c.end == 0 && !c.done && unit(world, c.handle).is_some()).count();
    if open == 0 {
        if bombed > 0 { after } else { T_IDLE }
    } else {
        T_PLANT
    }
}

/// The HTK holds the stage while riders board (a moving transport takes
/// no one in).
fn hold_htk(t: &Team, world: &WorldView, exec: &mut Exec, frame: i32) {
    // A transport on a Move mission refuses passengers (unit_docking):
    // it only drives back when it drifted far, else stops.
    let Some(u) = unit(world, t.htk) else { return };
    if dist2(u.cell, t.stage) > 6 * 6 {
        exec.issue(t.htk, Command::Move, t.stage, frame, false);
    } else {
        if u.moving {
            exec.issue(t.htk, Command::Stop, 0, frame, true);
        }
    }
}

/// (b): a bombed rider boards the HTK; one that cannot make it in time
/// walks off toward the target (away from the team).
fn board(st: &mut State, t: &Team, c: &Car, world: &WorldView, exec: &mut Exec, frame: i32) {
    let Some(u) = unit(world, c.handle) else { return };
    if u.carried {
        return;
    }
    if c.end - frame > 90 && unit(world, t.htk).is_some() {
        exec.issue(c.handle, Command::Enter, t.htk, frame, false);
    } else {
        let off = toward(u.cell, t.target_cell, CLEAR_STEP + 2);
        if exec.last_target(c.handle) != off {
            st.wasted += 1;
        }
        exec.issue(c.handle, Command::Move, off, frame, false);
    }
}

fn run(t: &mut Team, world: &WorldView, exec: &mut Exec, frame: i32) -> u8 {
    for c in t.cars[..t.ncar].iter() {
        if c.end != 0 && frame <= c.end && unit(world, c.handle).is_some() {
            exec.issue(c.handle, Command::Move, t.target_cell, frame, false);
        }
    }
    T_RUN
}

fn ride(t: &mut Team, world: &WorldView, exec: &mut Exec, frame: i32, elapsed: i32) -> u8 {
    let Some(h) = unit(world, t.htk) else { return T_IDLE };
    // Riders still outside: board while their fuse allows.
    let mut outside = 0;
    for c in t.cars[..t.ncar].iter() {
        if c.end == 0 {
            continue;
        }
        if let Some(u) = unit(world, c.handle) {
            if !u.carried {
                outside += 1;
                if c.end - frame > 90 && elapsed < 300 {
                    exec.issue(c.handle, Command::Enter, t.htk, frame, false);
                } else {
                    exec.issue(c.handle, Command::Move, toward(u.cell, t.target_cell, CLEAR_STEP + 2), frame, false);
                }
            }
        }
    }
    let inside = t.cars[..t.ncar].iter().filter(|c| c.end != 0 && unit(world, c.handle).is_some_and(|u| u.carried)).count();
    if inside == 0 && (outside == 0 || elapsed > 300) {
        return T_IDLE;
    }
    let first = t.cars[..t.ncar].iter().filter(|c| c.end != 0 && unit(world, c.handle).is_some_and(|u| u.carried)).map(|c| c.end).min().unwrap_or(frame);
    let trip = world.travel_frames(dist(t.stage, t.target_cell), h.speed) as i32;
    // Riders still outside are waited for while the ride is still in time
    // for the first fuse.
    if !t.rolling && outside > 0 && elapsed < 300 && (inside == 0 || frame + trip + UNLOAD_LEAD < first) {
        hold_htk(t, world, exec, frame);
        return T_RIDE;
    }
    if elapsed > RIDE_MAX {
        return T_IDLE;
    }
    t.rolling = true;
    // The HTK drives into the target (it stops against it): the blasts
    // reach one cell (IvanWH CellSpread 1.5) from where the riders stand.
    let d2 = dist2(h.cell, t.target_cell);
    if d2 <= 2 * 2 || (d2 <= 3 * 3 && !h.moving) {
        // Out early enough to walk the last cells into the target: the
        // blast reaches one cell, an exit cell is two from it.
        let walk = world.travel_frames(2, 4) as i32;
        if frame >= first - UNLOAD_LEAD - walk - EXIT_FRAMES * inside as i32 {
            exec.issue(t.htk, Command::UnloadPassengers, 0, frame, true);
            t.unloaded_at = frame;
            return T_DROP;
        }
        // Early: wait here.
        return T_RIDE;
    }
    exec.issue(t.htk, Command::Move, t.target_cell, frame, false);
    T_RIDE
}

fn drop(t: &mut Team, world: &WorldView, exec: &mut Exec, frame: i32) -> u8 {
    let mut inside = 0;
    for c in t.cars[..t.ncar].iter() {
        let Some(u) = unit(world, c.handle) else { continue };
        if u.carried {
            inside += 1;
        } else if c.end != 0 {
            exec.issue(c.handle, Command::Move, t.target_cell, frame, false);
        }
    }
    if let Some(h) = unit(world, t.htk) {
        if inside > 0 && frame - t.unloaded_at < 60 {
            exec.issue(t.htk, Command::UnloadPassengers, 0, frame, false);
        } else {
            exec.issue(t.htk, Command::Move, toward(h.cell, world.home, 8), frame, false);
        }
    }
    T_DROP
}

/// Our other units near a carrier about to go off move away from it.
fn clear_blasts(st: &mut State, t: &Team, world: &WorldView, exec: &mut Exec, frame: i32) {
    for c in &t.cars[..t.ncar] {
        if c.end == 0 || c.end - frame > CLEAR_FRAMES || frame > c.end || c.cell == 0 {
            continue;
        }
        if unit(world, c.handle).is_some_and(|u| u.carried) {
            continue;
        }
        for u in world.own_units() {
            if u.carried || u.air || u.handle == c.handle || t.cars[..t.ncar].iter().any(|o| o.handle == u.handle && o.end != 0) {
                continue;
            }
            if dist2(u.cell, c.cell) <= CLEAR_CELLS * CLEAR_CELLS {
                let away = away_from(u.cell, c.cell, CLEAR_STEP);
                if exec.last_target(u.handle) != away {
                    st.cleared += 1;
                }
                exec.issue(u.handle, Command::Move, away, frame, false);
            }
        }
        charge(COST_STEP * 3 * world.own_len as i64);
    }
}

/// `from` moved `step` cells away from `from_what`.
fn away_from(from: i64, from_what: i64, step: i64) -> i64 {
    let (dx, dy) = (cx(from) - cx(from_what), cy(from) - cy(from_what));
    let (dx, dy) = if dx == 0 && dy == 0 { (1, 0) } else { (dx, dy) };
    let d = (dx * dx + dy * dy).isqrt().max(1);
    cell_at(cx(from) + dx * step / d, cy(from) + dy * step / d)
}

/// The team is over: results, members back to the pool.
fn finish(st: &mut State, t: &Team, ops: &mut Ops, world: &WorldView, frame: i32) {
    charge(COST_GET);
    let hp = get(Techno(t.target), Prop::Health).unwrap_or(0);
    let bombed = t.cars[..t.ncar].iter().filter(|c| c.end != 0).count() as i64;
    let mut near = 0;
    let mut nearest = i64::MAX;
    for c in &t.cars[..t.ncar] {
        if c.end != 0 && frame > c.end {
            st.blasts += 1;
            let d = dist(c.cell, t.target_cell);
            nearest = nearest.min(d);
            if d <= 3 {
                near += 1;
            }
        }
    }
    st.near += near;
    if hp < t.target_hp0 {
        st.target_hits += 1;
    }
    if bombed == 0 || t.step < T_RUN {
        st.aborts += 1;
    }
    Line::new()
        .text("SC ivan done f=")
        .num(i64::from(frame))
        .text(if t.mode == MODE_RIDE { " mode=ride" } else { " mode=run" })
        .text(" step=")
        .text(T_NAMES[t.step as usize])
        .kv("bombed", bombed)
        .kv("near", i64::from(near))
        .kv("nearest", if nearest == i64::MAX { -1 } else { nearest })
        .kv("target", t.target)
        .kv("hp0", t.target_hp0)
        .kv("hp", hp)
        .log();
    for &h in t.ivans[..t.nivan].iter().chain(core::iter::once(&t.htk)).chain(t.cars[..t.ncar].iter().map(|c| &c.handle)) {
        if h != 0 {
            set_op(ops, h, OP_POOL, frame);
        }
    }
    let op = &mut ops.ops[OP_IVAN as usize];
    op.launched = false;
    op.squad.stand_down(M_IDLE, frame);
    st.t = TEAM_EMPTY;
    st.next_team = frame + COOLDOWN;
    let _ = world;
}

/// `SC ivan` status line (log builds).
pub fn status(house: i64, frame: i32) {
    if cfg!(feature = "play") || ty(TY_IVAN) == 0 {
        return;
    }
    let st = state(house);
    Line::new()
        .text("SC ivan f=")
        .num(i64::from(frame))
        .text(" step=")
        .text(T_NAMES[(st.t.step as usize).min(5)])
        .kv("teams", i64::from(st.teams))
        .kv("bombs", i64::from(st.bombs))
        .kv("blasts", i64::from(st.blasts))
        .kv("near", i64::from(st.near))
        .kv("hits", i64::from(st.target_hits))
        .kv("wasted", i64::from(st.wasted))
        .kv("cleared", i64::from(st.cleared))
        .kv("aborts", i64::from(st.aborts))
        .log();
}
