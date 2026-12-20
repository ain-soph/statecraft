//! ft/cap2: one ownership rule for every layer that orders units.
//!
//! The roster (`Ops::roster`) says which operation owns each unit. Two
//! kinds of layer give orders to units they do not own, and both ask here:
//!
//! 1. An operation claiming a unit from another (crews, repair IFVs, car
//!    bombs, raids, snipers, mobile AA, bunker posts): `free(ops, op)`.
//!    A unit is free in the pool, the home guard, the reserve, or in an
//!    attack or harassment that is not out (not `engaged`). Every other
//!    operation keeps its units; explicit pre-emptions (the allocator's
//!    `steal_margin_pct`, a bunker's `any` ask) are written where they
//!    apply, on top of `free`.
//! 2. A pass over all own units that is no operation (the engagement
//!    lane's `squad::target` passes): `may(h, pass)` against a snapshot
//!    of the roster taken once per tactics pass (`note`).
//!    - `REFLEX` (C-06 anti-air fire and Kirov kiting, C-16 crush, C-09
//!      ungarrison, C-10 Mirage, C-11 Chrono): a short local action where
//!      the unit stands. Allowed on units of the general operations (pool,
//!      home, attack, harass, emergency, reserve, push, naval, D3's second
//!      front), never on a
//!      special operation's. On a unit whose operation is out (`BUSY`),
//!      C-06 fires only at aircraft already in weapon reach (no chase).
//!    - `RETASK` (C-17 clean-up: off to the nearest enemy object): only
//!      units no operation commands (`FREE`: the pool), and (explicit
//!      pre-emption) units of an attacking operation (attack, harass,
//!      push, naval) whose squad fights at its target (`M_ENGAGE`, class
//!      `FIGHT`): the clean-up is for the end of that fight. An owned idle
//!      unit (`IDLE`: home guard, reserve, an attack not out) is its
//!      operation's: the home guard's D3 leash pulled the units the
//!      clean-up sent out back to the post, and the clean-up sent them
//!      out again. A marching main attack (gather, advance), a retreat,
//!      the home guard in a fight, a crew walking to its IFV keep their
//!      orders (M-01 and K-01-crew dummy set pieces: with no armed enemy
//!      the clean-up ran from frame 0 and took them).
//!
//! Whatever the class, a unit on a repair trip (`Entry::repair_until`)
//! and a unit in Mission Enter (docking, boarding: what entered it is not
//! always its operation) are left alone by both passes: an order took a
//! docked ship off its shipyard mid-repair (cap1, K-03-ship).
//!
//! cap4 item 2 (a battle bunker's conscripts and a bio
//! reactor's initiates are decided with the building, never taken away,
//! topped up when short; a tank bunker's tank never leaves): units of
//! `OP_POST` are `POST`, bound to their post. Neither pass orders them,
//! `free` never lends them, and the allocator, the emergency force and
//! the repair trips skip them (`OP_POST` is launched; `Ops::repairs`).
//! The reservation ("预定"): a post asks production for its full crew
//! when it is decided, and `bunker::plan` is the first operation to claim
//! in the operations phase (after `squad::claim`, which takes only
//! snipers, artillery and jets), so a new crew type in the pool goes to
//! its post before another operation can take it.
//!
//! An operation this list does not name is special: a new operation's
//! units are left alone until its lane says otherwise (no more per-lane
//! exceptions in `squad::target`).

use super::{
    OP_ATTACK, OP_EMERGENCY, OP_FRONT, OP_HARASS, OP_HOME, OP_NAVAL, OP_POOL, OP_POST, OP_PUSH, OP_RESERVE, Ops,
};
use crate::exec::{COST_STEP, charge};
use crate::perception::MAX_OWN;

/// A unit not out on a job: the pool, home guard, reserve, or an attack or
/// harassment not launched. What an operation may claim from another.
pub fn free(ops: &Ops, e: &super::Entry) -> bool {
    e.can_take(OP_POOL, ops.now) && idle(ops, e.op)
}

fn idle(ops: &Ops, op: u8) -> bool {
    match op {
        OP_POOL | OP_HOME | OP_RESERVE => true,
        OP_ATTACK | OP_HARASS => !ops.ops[op as usize].engaged(),
        _ => false,
    }
}

/// The general operations: their units take the engagement lane's
/// reflexes. Every other operation (sniper, air, post, ivan, steal, crew,
/// mend, AA and any new one) is special.
pub fn general(op: u8) -> bool {
    matches!(op, OP_POOL | OP_HOME | OP_ATTACK | OP_HARASS | OP_EMERGENCY | OP_RESERVE | OP_PUSH | OP_NAVAL | OP_FRONT)
}

/// The operations that go out to fight at a target (`FIGHT` when there).
fn attacking(op: u8) -> bool {
    matches!(op, OP_ATTACK | OP_HARASS | OP_PUSH | OP_NAVAL)
}

/// Snapshot classes: the pool (nobody commands it); owned but idle (an
/// operation may claim it, `free`); an attacking operation fighting at its
/// target; a general operation otherwise busy (on its way, retreating,
/// the home guard in a fight); special.
pub const FREE: u8 = 0;
pub const IDLE: u8 = 1;
pub const FIGHT: u8 = 2;
pub const BUSY: u8 = 3;
pub const SPECIAL: u8 = 4;
/// On a repair trip (any operation).
pub const REPAIR: u8 = 5;
/// In Mission Enter (`may_unit`; not a roster class).
const ENTERING: u8 = 6;
/// cap4: bound to a bunker or reactor post (`OP_POST`; appended, the
/// classes above keep their log order).
pub const POST: u8 = 7;
const CLASSES: usize = 8;
const CLASS_NAMES: [&str; CLASSES] = ["free", "idle", "fight", "busy", "special", "repair", "entering", "post"];

/// cap4 item 2: a unit of operation `op` is bound to a post (a bunker's
/// tank or crew, a reactor's initiates, a dog post): nobody else orders,
/// lends or releases it.
pub fn bound(op: u8) -> bool {
    op == OP_POST
}

/// Non-operation passes.
pub const REFLEX: usize = 0;
pub const RETASK: usize = 1;
const PASSES: usize = 2;
pub const PASS_NAMES: [&str; PASSES] = ["reflex", "retask"];

/// The class of a unit of operation `op` now.
pub fn class(ops: &Ops, op: u8) -> u8 {
    if op == OP_POOL {
        FREE
    } else if bound(op) {
        POST
    } else if idle(ops, op) {
        IDLE
    } else if attacking(op) && ops.ops[op as usize].squad.mode == crate::logic::M_ENGAGE {
        FIGHT
    } else if general(op) {
        BUSY
    } else {
        SPECIAL
    }
}

struct Snap {
    /// (handle, class), sorted by handle.
    units: [(i64, u8); MAX_OWN],
    n: usize,
    /// Asks blocked and allowed per pass and class, this game.
    blocked: [[i64; CLASSES]; PASSES],
    allowed: [[i64; CLASSES]; PASSES],
}

static mut SNAP: Snap = Snap { units: [(0, 0); MAX_OWN], n: 0, blocked: [[0; CLASSES]; PASSES], allowed: [[0; CLASSES]; PASSES] };

fn snap() -> &'static mut Snap {
    // SAFETY: single-threaded module; no caller holds it across calls.
    unsafe { &mut *(&raw mut SNAP) }
}

/// Takes the roster's classes for this tactics pass (one seat at a time:
/// call it before the passes that ask `may`).
pub fn note(ops: &Ops) {
    let s = snap();
    s.n = 0;
    for e in ops.roster[..ops.len].iter().chain(ops.detached.entries()) {
        if s.n < s.units.len() {
            let c = if e.repair_until > ops.now && !bound(e.op) { REPAIR } else if e.plan_id != 0 && !bound(e.op) && e.loan_reason == 0 { SPECIAL } else { class(ops, e.op) };
            s.units[s.n] = (e.handle, c);
            s.n += 1;
        }
    }
    s.units[..s.n].sort_unstable_by_key(|u| u.0);
    charge(COST_STEP * 2 * ops.len as i64);
}

/// The snapshot class of `h` (a unit off the roster, such as the MCV or a
/// harvester, is free: the passes filter those by type themselves).
pub fn class_of(h: i64) -> u8 {
    let s = snap();
    match s.units[..s.n].binary_search_by_key(&h, |u| u.0) {
        Ok(k) => s.units[k].1,
        Err(_) => FREE,
    }
}

/// The own-unit and snapshot positions often agree. Support units and
/// stale snapshots can shift them, so a hint never substitutes for identity.
pub fn class_at(i: usize, h: i64) -> u8 {
    let s = snap();
    if i < s.n && s.units[i].0 == h { s.units[i].1 } else { class_of(h) }
}

/// Reuse a class read from this pass for the same unit.
pub fn reflex_allowed(class: u8, mission: i8) -> bool {
    let entering = mission == vera20k_sdk::prelude::Mission::Enter as i8;
    count(if entering { ENTERING } else { class }, REFLEX)
}

/// Whether non-operation pass `pass` may order unit `h` (counted).
pub fn may(h: i64, pass: usize) -> bool {
    count(class_of(h), pass)
}

/// `may` for a unit seen this pass: also never one in Mission Enter.
pub fn may_unit(u: &crate::perception::OwnUnit, pass: usize) -> bool {
    if u.mission == vera20k_sdk::prelude::Mission::Enter as i8 {
        return count(ENTERING, pass);
    }
    may(u.handle, pass)
}

fn count(c: u8, pass: usize) -> bool {
    let ok = match pass {
        REFLEX => c <= BUSY,
        _ => c == FREE || c == FIGHT,
    };
    let s = snap();
    if ok {
        s.allowed[pass][c as usize] += 1;
    } else {
        s.blocked[pass][c as usize] += 1;
    }
    ok
}

/// Status line (log builds): asks allowed/blocked per pass and class,
/// e.g. `retask=free:9/0,fight:3/0,busy:0/414,special:0/0`.
pub fn log(frame: i32) {
    if cfg!(feature = "play") {
        return;
    }
    let s = snap();
    let mut l = crate::util::Line::new();
    l.text("SC claim f=").num(i64::from(frame));
    for (p, name) in PASS_NAMES.iter().enumerate() {
        l.text(" ").text(name).text("=");
        for (c, cname) in CLASS_NAMES.iter().enumerate() {
            l.text(if c == 0 { "" } else { "," }).text(cname).text(":").num(s.allowed[p][c]).text("/").num(s.blocked[p][c]);
        }
    }
    l.log();
}
