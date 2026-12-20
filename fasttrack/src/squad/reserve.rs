//! Return and pool (user 12-06): what an operation does with its units
//! when it gives its task up, and where repaired units go.
//!
//! - Abort: units fit for home (most mobile units, snipers in IFVs, AA)
//!   go home into the reserve operation, remembering their origin; units
//!   unfit for home (a lone suicide unit, ships) keep their operation's
//!   rule (`logic::abort_all`). The sniper and push operations call this
//!   when they give up; the skeleton's main attack and harassment are
//!   observed from here (a retreat that ended at home counts as an abort)
//!   so their files stay as they are.
//! - Repair: a unit back from the depot joins the reserve instead of
//!   walking alone to the front (`logic::after_repair`).
//! - The reserve defends the base the way home defense does (it mirrors
//!   home defense's post and threat). Each think (`logic::reserve_pass`):
//!   under threat everyone stays; specialists (snipers, artillery) are a
//!   standing group that re-checks its own task every `sq_recheck` frames
//!   and relaunches when it is worth it; generic units are released to
//!   the pool after `sq_min_hold` frames, where the allocator's bids
//!   merge them into the next wave (the decision layer's pool).

use super::kinds::{R_ARTY, R_IFV, R_SNIPER, home_fit, kind};
use super::logic::{self, Fate, Slot};
use super::{seat, sp};
use crate::exec::{COST_STEP, Exec, charge};
use crate::operations::{Entry, OP_ATTACK, OP_EMERGENCY, OP_HARASS, OP_HOME, OP_POOL, OP_PUSH, OP_RESERVE, OP_SNIPER, OPS, Ops};
use crate::perception::{OwnUnit, WorldView};
use crate::strategy::{Strategy, THREATENED};
use crate::tactics::{M_ENGAGE, M_IDLE};

pub struct State {
    /// Units that entered the reserve on an abort, kept by their own rule
    /// instead, released to the pool, relaunched, back from repair.
    pub entered: i32,
    pub kept: i32,
    pub released: i32,
    pub relaunched: i32,
    pub repaired: i32,
    /// Aborts observed of the main attack and the harassment, and the
    /// retreat counts seen so far.
    pub aborts: [i32; 2],
    seen_retreats: [i32; 2],
    /// Per origin operation: the frame its task was last checked.
    last_check: [i32; OPS],
}

impl State {
    pub const EMPTY: Self = Self {
        entered: 0,
        kept: 0,
        released: 0,
        relaunched: 0,
        repaired: 0,
        aborts: [0; 2],
        seen_retreats: [0; 2],
        last_check: [0; OPS],
    };
}

impl Slot for Entry {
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
        if self.transfer(op, self.epoch, frame) { self.origin = origin; }
    }
}

/// The seat whose operations run now (the repair hook does not get one).
static mut CURRENT: usize = 0;

pub fn set_seat(s: usize) {
    // SAFETY: single-threaded module.
    unsafe { CURRENT = s };
}

fn unit_fit(world: &WorldView, u: &OwnUnit) -> bool {
    home_fit(u.ty, u.air, u.zone, world.home_zone)
}

/// Operation `op` gives its task up: fit units to the reserve. Returns
/// (to the reserve, kept by their own rule).
pub fn abort(s: usize, ops: &mut Ops, world: &WorldView, op: u8, frame: i32) -> (i32, i32) {
    let len = ops.len;
    let (moved, kept) = {
        let roster = &ops.roster;
        let fit = |k: usize| unit_fit(world, &world.own[roster[k].idx as usize]);
        // Borrow the fit flags first (the pass mutates the roster).
        let mut flags = [false; crate::perception::MAX_OWN];
        for (k, f) in flags[..len].iter_mut().enumerate() {
            *f = roster[k].can_take(OP_RESERVE, world.frame) && fit(k);
        }
        logic::abort_all(&mut ops.roster[..len], op, OP_RESERVE, |k| flags[k], frame)
    };
    charge(COST_STEP * 4 * len as i64);
    let r = &mut seat(s).res;
    r.entered += moved;
    r.kept += kept;
    (moved, kept)
}

/// Called by `Ops::repairs` when a unit is repaired.
pub fn after_repair(e: &mut Entry, u: &OwnUnit, world: &WorldView, frame: i32) {
    if sp().sq_on == 0 || e.op == OP_POOL || e.op == OP_RESERVE {
        return;
    }
    if logic::after_repair(e.op, OP_HOME, OP_EMERGENCY, unit_fit(world, u)) == Fate::Reserve {
        let from = e.op;
        e.put(OP_RESERVE, from, frame);
        // SAFETY: single-threaded module.
        seat(unsafe { CURRENT }).res.repaired += 1;
    }
}

/// The skeleton's main attack and harassment: a retreat that ended with
/// the squad home (idle) gives their units to the reserve.
pub fn observe_aborts(s: usize, ops: &mut Ops, world: &WorldView, frame: i32) {
    for (i, op) in [(0usize, OP_ATTACK), (1, OP_HARASS)] {
        let sq = ops.ops[op as usize].squad;
        let r = &mut seat(s).res;
        if sq.retreats <= r.seen_retreats[i] {
            continue;
        }
        if sq.mode == M_IDLE {
            r.seen_retreats[i] = sq.retreats;
            r.aborts[i] += 1;
            abort(s, ops, world, op, frame);
        } else if sq.mode != crate::tactics::M_RETREAT {
            // It turned around and fights again: not given up.
            r.seen_retreats[i] = sq.retreats;
        }
    }
}

/// Whether unit `u` of the reserve belongs to the standing group of its
/// origin (a specialist that waits for its own task).
fn standing(u: &OwnUnit, origin: u8) -> bool {
    let k = kind(u.ty);
    match origin {
        OP_SNIPER => k.is(R_SNIPER) || k.is(R_IFV),
        OP_PUSH => k.is(R_ARTY),
        _ => false,
    }
}

pub fn plan(s: usize, ops: &mut Ops, world: &WorldView, strat: &Strategy, frame: i32) {
    let p = sp();
    // Mirror home defense: same post, same threat.
    let home = ops.ops[OP_HOME as usize].squad;
    let res = &mut ops.ops[OP_RESERVE as usize].squad;
    res.rally = home.rally;
    if home.mode == M_ENGAGE {
        res.goal = home.goal;
        if res.mode == M_IDLE {
            res.set_mode(M_ENGAGE, frame);
        }
    } else if res.mode == M_ENGAGE {
        res.goal = home.rally;
        res.stand_down(M_IDLE, frame);
    }
    // Which standing groups wait here, and whose check is due.
    let mut waiting = [false; OPS];
    for e in &ops.roster[..ops.len] {
        if e.op == OP_RESERVE {
            waiting[e.origin as usize] = true;
        }
    }
    let mut ok = [false; OPS];
    for origin in [OP_SNIPER, OP_PUSH] {
        let o = origin as usize;
        if !waiting[o] || !logic::check_due(seat(s).res.last_check[o], frame, p.sq_recheck) {
            continue;
        }
        seat(s).res.last_check[o] = frame;
        ok[o] = match origin {
            OP_SNIPER => super::sniper::task_ok(s, world, frame),
            _ => super::push::task_ok(s, ops, world, frame),
        };
    }
    let threatened = strat.level >= THREATENED;
    let len = ops.len;
    let mut stand = [false; crate::perception::MAX_OWN];
    for (k, e) in ops.roster[..len].iter().enumerate() {
        stand[k] = e.op == OP_RESERVE && standing(&world.own[e.idx as usize], e.origin);
    }
    let (relaunched, released) =
        logic::reserve_pass(&mut ops.roster[..len], OP_RESERVE, OP_POOL, frame, threatened, |k, _| stand[k], |o| ok[o as usize], p.sq_min_hold);
    charge(COST_STEP * 6 * len as i64);
    let r = &mut seat(s).res;
    r.relaunched += relaunched;
    r.released += released;
    if relaunched > 0 {
        if ok[OP_SNIPER as usize] {
            seat(s).kite.relaunches += 1;
        }
        if ok[OP_PUSH as usize] {
            seat(s).push.relaunches += 1;
        }
    }
}

/// The reserve fights like home defense (at its post, answering threats
/// in the home zone).
pub fn tactics(ops: &mut Ops, world: &WorldView, strat: &mut Strategy, exec: &mut Exec, frame: i32) {
    crate::operations::home_defense::tactics(ops, world, strat, exec, frame, OP_RESERVE);
}
