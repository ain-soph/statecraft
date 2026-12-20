//! ft/k-crew item 6 (FASTTRACK §4a, user 12-19): who may ride an IFV.
//!
//! An IFV is either empty (pure anti-air) or carries one of the whitelist
//! (`kinds::CREW_*`): an engineer (repair), a sniper, a SEAL or Tanya
//! (anti-infantry), a Tesla trooper (ground), a spy (raids). Every other
//! rider is unloaded; GIs and Guardian GIs never board. With more than
//! `MANY` IFVs a new rider (repairers too) boards only where that leaves
//! more than half of them empty; riders already in stay (aligned with
//! vera20k feature/vera-ai-ifv-crew f34df70786, `crew_plan::may_crew`).
//! Raids (spies, engineers: `infiltrate`) do not go through this.
//!
//! Boarding: snipers board in `sniper.rs` (asking `may_board` here); idle
//! SEALs, Tanya and Tesla troopers at home (pool, home guard, reserve; not
//! one an operation holds) take the nearest empty idle IFV; a SEAL or
//! Tanya with a C4 target (an enemy building within 9 cells, `CanC4=`)
//! stays out.
//! Both stay `OP_CREW`'s until the IFV's `PassengerCount` says it is in
//! (or the walk times out). The IFV stands still meanwhile (a moving
//! transport refuses its passenger, item 3 smoke).

use vera20k_sdk::prelude::*;
use vera20k_sdk::get;

use super::kinds::{CREW_AI, CREW_NAMES, CREW_NONE, CREW_TESLA, crew_class, type_named};
use super::{seat, sp};
use crate::exec::{COST_GET, COST_STEP, Exec, charge};
use crate::operations::{OP_CREW, OP_POOL, Ops};
use crate::perception::WorldView;
use crate::util::{Line, dist2};

/// More IFVs than this: at least half stay empty (user 12-19).
const MANY: usize = 10;
const MAX_BOARD: usize = 8;
const MAX_FV: usize = 64;

#[derive(Clone, Copy)]
struct Board {
    rider: i64,
    ifv: i64,
    since: i32,
}

const BOARD_EMPTY: Board = Board { rider: 0, ifv: 0, since: 0 };

pub struct State {
    boards: [Board; MAX_BOARD],
    nb: usize,
    /// This pass's census: IFVs, crewed IFVs, and riders by class.
    pub fv: i32,
    pub crewed: i32,
    pub by_class: [i32; 6],
    /// The crewed IFVs (not boarding candidates).
    carriers: [i64; MAX_FV],
    /// Boardings started this pass (snipers' included), against the cap.
    pending: i32,
    /// IFVs to unload at the next tactics pass: a rider off the whitelist,
    /// (riders already in stay when over the cap).
    evict: [i64; 16],
    ne: usize,
    pub evicted: i32,
    pub boarded: i32,
    /// SEALs and Tanya kept out for a C4 target near.
    pub c4_kept: i32,
    pub board_fail: i32,
    pub refused_cap: i32,
    logged: i32,
}

impl State {
    pub const EMPTY: Self = Self {
        boards: [BOARD_EMPTY; MAX_BOARD],
        nb: 0,
        fv: 0,
        crewed: 0,
        by_class: [0; 6],
        carriers: [0; MAX_FV],
        pending: 0,
        evict: [0; 16],
        ne: 0,
        evicted: 0,
        boarded: 0,
        c4_kept: 0,
        board_fail: 0,
        refused_cap: 0,
        logged: 0,
    };
}

static mut FV_TY: i64 = 0;

fn fv_ty() -> i64 {
    // SAFETY: written once at scenario start.
    unsafe { FV_TY }
}

pub fn resolve_types() {
    // SAFETY: scenario start, single-threaded.
    unsafe {
        FV_TY = type_named("FV");
    }
}

/// How many of `n` IFVs may carry a crew: all up to `MANY`, past that
/// fewer than half (more than half stay empty).
pub fn cap(n: usize) -> usize {
    if n > MANY { (n - 1) / 2 } else { n }
}

/// Whether one more IFV may take a rider now (and books it).
pub fn may_board(s: usize) -> bool {
    let st = &mut seat(s).crew;
    if st.fv <= 0 || (st.crewed + st.pending) as usize >= cap(st.fv as usize) {
        st.refused_cap += 1;
        return false;
    }
    st.pending += 1;
    true
}

/// An enemy building a SEAL or Tanya at `cell` could plant C4 on: within
/// 9 cells, `CanC4=` not off (vera20k `tactics::c4_target`).
fn c4_target_near(world: &WorldView, cell: i64) -> bool {
    world.enemy_buildings().iter().any(|b| b.hp > 0 && dist2(b.cell, cell) <= 81 && can_c4(b.ty))
}

fn can_c4(ty: i64) -> bool {
    static mut CACHE: [(i64, bool); 64] = [(0, false); 64];
    // SAFETY: single-threaded module.
    let cache = unsafe { &mut *(&raw mut CACHE) };
    if let Some(e) = cache.iter().find(|e| e.0 == ty) {
        return e.1;
    }
    let mut nb = [0u8; 32];
    let name = vera20k_sdk::name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut nb).unwrap_or("");
    let mut vb = [0u8; 16];
    charge(COST_GET);
    let v = vera20k_sdk::Rules::get(name, "CanC4", &mut vb)
        .ok()
        .and_then(|t| crate::logic::ini_bool(t.split(';').next().unwrap_or("")))
        .unwrap_or(true);
    if let Some(e) = cache.iter_mut().find(|e| e.0 == 0) {
        *e = (ty, v);
    }
    v
}

fn carrier(s: usize, h: i64) -> bool {
    let st = &seat(s).crew;
    st.carriers[..st.crewed.max(0) as usize].contains(&h)
}

fn set_op(ops: &mut Ops, h: i64, op: u8, frame: i32) {
    if let Some(e) = ops.roster[..ops.len].iter_mut().find(|e| e.handle == h) {
        if op == OP_POOL {
            e.finish(OP_CREW, ops.now, frame);
        } else if e.op != op {
            e.transfer(op, ops.now, frame);
        }
    }
}

/// ft/cap2: the one ownership rule (`operations::claim::free`).
fn idle_op(ops: &Ops, e: &crate::operations::Entry) -> bool {
    crate::operations::claim::free(ops, e)
}

/// Operations phase, before the snipers board: the census, and the IFVs
/// to unload (off the whitelist).
pub fn census(s: usize, _ops: &Ops, world: &WorldView) {
    let fv = fv_ty();
    let st = &mut seat(s).crew;
    st.fv = 0;
    st.crewed = 0;
    st.by_class = [0; 6];
    st.pending = st.nb as i32;
    // Snipers still walking to theirs.
    for h in seat(s).kite.boarding() {
        if world.own_units().iter().any(|u| u.handle == h && !u.carried) {
            seat(s).crew.pending += 1;
        }
    }
    let st = &mut seat(s).crew;
    st.ne = 0;
    if fv == 0 {
        return;
    }
    // The crewed IFVs: every carried unit of ours, by its transport.
    let mut crewed = [(0i64, 0u8); MAX_FV];
    let mut nc = 0;
    for u in world.own_units() {
        if u.ty == fv && u.hp > 0 {
            st.fv += 1;
        }
        if !u.carried || nc == MAX_FV {
            continue;
        }
        charge(COST_GET * 2);
        let t = get(Techno(u.handle), Prop::Transport).unwrap_or(0);
        if t == 0 || get(Techno(t), Prop::Type).unwrap_or(0) != fv {
            continue;
        }
        let class = crew_class(u.ty);
        crewed[nc] = (t, class);
        st.carriers[nc] = t;
        nc += 1;
        st.by_class[class as usize] += 1;
        if class == CREW_NONE && st.ne < st.evict.len() {
            st.evict[st.ne] = t;
            st.ne += 1;
        }
    }
    st.crewed = nc as i32;
    charge(COST_STEP * 4 * world.own_len as i64);
}

/// Operations phase, after the snipers: idle SEALs, Tanya and Tesla
/// troopers take empty idle IFVs; finished boardings let both go.
pub fn plan(s: usize, ops: &mut Ops, world: &WorldView, frame: i32) {
    let fv = fv_ty();
    if fv == 0 {
        return;
    }
    let board_cells = i64::from(sp().sq_board_cells);
    // Riders and IFVs already walking to each other.
    let mut busy = [0i64; 2 * MAX_BOARD];
    {
        let st = &seat(s).crew;
        for (i, b) in st.boards[..st.nb].iter().enumerate() {
            busy[2 * i] = b.rider;
            busy[2 * i + 1] = b.ifv;
        }
    }
    for k in 0..ops.len {
        if seat(s).crew.nb == MAX_BOARD {
            break;
        }
        let e = ops.roster[k];
        let u = world.own[e.idx as usize];
        let class = crew_class(u.ty);
        if !(class == CREW_AI || class == CREW_TESLA) || u.carried || u.hp <= 0 || !idle_op(ops, &e) || busy.contains(&u.handle) {
            continue;
        }
        // K-04: a unit we mind-control does not board; a SEAL or Tanya
        // with a C4 target near keeps it.
        if !super::crew_events::may_board(u.handle) || (class == CREW_AI && { if c4_target_near(world, u.cell) { seat(s).crew.c4_kept += 1; true } else { false } }) {
            continue;
        }
        let mut best = (board_cells * board_cells + 1, usize::MAX);
        for j in 0..ops.len {
            let f = ops.roster[j];
            let v = &world.own[f.idx as usize];
            if v.ty != fv || v.hp < 50 || !idle_op(ops, &f) || busy.contains(&v.handle) || v.zone != u.zone || carrier(s, v.handle) {
                continue;
            }
            let dd = dist2(v.cell, u.cell);
            if dd < best.0 {
                best = (dd, j);
            }
        }
        charge(COST_STEP * 3 * ops.len as i64);
        if best.1 == usize::MAX {
            continue;
        }
        let ifv = world.own[ops.roster[best.1].idx as usize].handle;
        if super::crew_events::aboard(ifv) != 0 {
            continue;
        }
        if !may_board(s) {
            break;
        }
        let st = &mut seat(s).crew;
        st.boards[st.nb] = Board { rider: u.handle, ifv, since: frame };
        // M2 S0: the boarding's go, log only.
        if cfg!(not(feature = "play")) {
            crate::engage_log::go_hold(s, frame, crate::botlog::Fam::Crew, u.cell, true, 0, 1, i64::from(u.value), ifv);
        }
        busy[2 * st.nb] = u.handle;
        busy[2 * st.nb + 1] = ifv;
        st.nb += 1;
        set_op(ops, u.handle, OP_CREW, frame);
        set_op(ops, ifv, OP_CREW, frame);
    }
    ops.ops[OP_CREW as usize].launched = seat(s).crew.nb > 0;
}

/// Tactics pass: the unloads, and the boardings' orders.
pub fn tactics(s: usize, ops: &mut Ops, world: &WorldView, exec: &mut Exec, frame: i32) {
    let st = &mut seat(s).crew;
    for &t in &st.evict[..st.ne] {
        exec.issue(t, Command::UnloadPassengers, 0, frame, false);
        st.evicted += 1;
    }
    if st.ne > 0 && st.logged < 12 {
        st.logged += 1;
        Line::new()
            .text("SC crew unload f=")
            .num(i64::from(frame))
            .kv("off_list", st.ne as i64)
            .kv("fv", i64::from(st.fv))
            .kv("crewed", i64::from(st.crewed))
            .log();
    }
    st.ne = 0;
    let board_frames = sp().sq_board_frames;
    let mut k = 0;
    while k < st.nb {
        let b = st.boards[k];
        let rider = world.own_units().iter().find(|u| u.handle == b.rider && u.hp > 0).copied();
        let ifv = world.own_units().iter().find(|u| u.handle == b.ifv && u.hp > 0).copied();
        // In: the IFV's passenger count says so (K-04: not the rider's
        // own flags).
        let inside = ifv.is_some() && super::crew_events::aboard(b.ifv) > 0;
        // A SEAL or Tanya on its way whose C4 target shows up keeps it.
        let c4 = !inside && rider.is_some_and(|r| crew_class(r.ty) == CREW_AI && c4_target_near(world, r.cell));
        if c4 {
            st.c4_kept += 1;
            if let Some(r) = rider {
                exec.issue(r.handle, Command::Stop, 0, frame, false);
            }
        }
        let failed = c4 || rider.is_none() || ifv.is_none() || frame - b.since > board_frames;
        if inside || failed {
            if inside {
                st.boarded += 1;
            } else {
                st.board_fail += 1;
            }
            Line::new()
                .text("SC crew board f=")
                .num(i64::from(frame))
                .kv("rider", b.rider)
                .kv("ifv", b.ifv)
                .kv("ok", i64::from(inside))
                .kv("frames", i64::from(frame - b.since))
                .log();
            for h in [b.rider, b.ifv] {
                if let Some(e) = ops.roster[..ops.len].iter_mut().find(|e| e.handle == h && e.op == OP_CREW) {
                    e.transfer(OP_POOL, world.frame, frame);
                }
            }
            st.boards[k] = st.boards[st.nb - 1];
            st.nb -= 1;
            continue;
        }
        if let (Some(r), Some(v)) = (rider, ifv) {
            if v.moving {
                exec.issue(v.handle, Command::Stop, 0, frame, false);
            }
            exec.issue(r.handle, Command::Enter, v.handle, frame, false);
        }
        k += 1;
    }
    ops.ops[OP_CREW as usize].launched = st.nb > 0;
}

pub fn status(s: usize, frame: i32) {
    if cfg!(feature = "play") || fv_ty() == 0 {
        return;
    }
    let st = &seat(s).crew;
    if st.fv == 0 && st.evicted == 0 {
        return;
    }
    let mut line = Line::new();
    line
        .text("SC crew f=")
        .num(i64::from(frame))
        .kv("fv", i64::from(st.fv))
        .kv("crewed", i64::from(st.crewed))
        .kv("empty", i64::from(st.fv - st.crewed))
        .kv("cap", cap(st.fv.max(0) as usize) as i64);
    for (c, name) in CREW_NAMES.iter().enumerate() {
        line.kv(name, i64::from(st.by_class[c]));
    }
    line.kv("evicted", i64::from(st.evicted))
        .kv("boarded", i64::from(st.boarded))
        .kv("c4_kept", i64::from(st.c4_kept))
        .kv("board_fail", i64::from(st.board_fail))
        .kv("refused_cap", i64::from(st.refused_cap))
        .log();
}
