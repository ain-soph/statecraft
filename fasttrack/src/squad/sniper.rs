//! Sniper kiting (user notes 12-06): British snipers, in IFVs by default,
//! use their range (14 cells against infantry's 4-6) to kill enemy
//! infantry from spots no enemy fire reaches; fall back when chased; once
//! the chase stops, pick a new spot and resume. Full-map data: actual
//! enemy positions, velocities and weapon ranges (the danger map).
//!
//! The operation owns every sniper on foot and every IFV with a sniper
//! inside (the IFV fires the sniper's weapon). Snipers on foot board empty
//! IFVs nearby (VERA's carrier plan does this in its army code, which does
//! not run while StateCraft holds Forces). With no target spot for any
//! kiter for `sq_kite_abort` frames it gives the task up: the kiters go
//! home to the reserve, which re-checks the task every `sq_recheck`.

use vera20k_sdk::prelude::*;
use vera20k_sdk::get;

use super::kinds::{R_SNIPER, kind, type_named};
use super::logic::{self, K_COOL, K_FIRE, K_FLEE, K_SEEK, KiteIn};
use super::{cell, danger, seat, sp, xy};
use crate::exec::{COST_GET, COST_STEP, Exec, charge, has_room};
use crate::logic::HIT_GROUND;
use crate::operations::{OP_HOME, OP_POOL, OP_SNIPER, Ops};
use crate::perception::WorldView;
use crate::tactics::M_ENGAGE;
use crate::util::{Line, dist2};

pub const MAX_KITERS: usize = 24;
const MAX_CARRIERS: usize = 32;
pub const KEY_FIRE: i32 = 41;
/// ft/k-crew: what one `best_spot` over 8 targets really costs (smoke
/// K-01-cap: ~130k operations a kiter; charged 12k, eight kiters on one
/// pass stopped the bot).
const SPOT_COST: i64 = COST_STEP * 33_000;

static mut SNIPE_TY: i64 = 0;
static mut FV_TY: i64 = 0;

fn snipe_ty() -> i64 {
    // SAFETY: written once at scenario start.
    unsafe { SNIPE_TY }
}

fn fv_ty() -> i64 {
    // SAFETY: as `snipe_ty`.
    unsafe { FV_TY }
}

/// Resolves the sniper and IFV types and binds a `Fire` trigger to every
/// type whose shots the layer counts (snipers, IFVs, artillery).
pub fn resolve_types() {
    // SAFETY: scenario start, single-threaded.
    unsafe {
        SNIPE_TY = type_named("SNIPE");
        FV_TY = type_named("FV");
    }
    for name in ["SNIPE", "FV", "V3", "SREF", "DRED", "CARRIER"] {
        if let Ok(t) = TypeRef::techno_type(name) {
            let _ = Trigger::on(Event::FIRE).bind(t).enqueue(KEY_FIRE).done();
        }
    }
}

#[derive(Clone, Copy)]
pub struct Kiter {
    handle: i64,
    state: u8,
    calm_since: i32,
    /// The spot it heads for (0: none) and when it was chosen.
    spot: i64,
    spot_at: i32,
    /// The empty IFV a sniper on foot was sent to board, and since when.
    board: i64,
    board_since: i32,
}

const KITER_EMPTY: Kiter = Kiter {
    handle: 0,
    state: K_SEEK,
    calm_since: 0,
    spot: 0,
    spot_at: 0,
    board: 0,
    board_since: 0,
};

pub struct State {
    pub k: [Kiter; MAX_KITERS],
    pub n: usize,
    carriers: [i64; MAX_CARRIERS],
    ncar: usize,
    /// Snipers inside a transport: perception still lists them (a
    /// passenger reads its transport's cell), but they take no orders
    /// (smoke 12-06: 97 Enter orders refused as "actor gone").
    passengers: [i64; MAX_CARRIERS],
    npass: usize,
    /// Kiters per state at the last pass; attack orders, spots chosen and
    /// passes with no spot.
    pub states: [i32; 4],
    pub fire_orders: i32,
    pub spots: i32,
    pub no_spot: i32,
    /// The last frame a kiter had a target or a spot.
    last_spot: i32,
    pub snipers_seen: i32,
    pub boarded: i32,
    pub shots: i64,
    pub kills: i32,
    pub inf_kills: i32,
    pub kill_value: i64,
    pub lost: i32,
    /// Kiter-frames in enemy reach, and in all.
    pub exposed_frames: i32,
    pub kiter_frames: i32,
    pub flees: i32,
    pub aborts: i32,
    pub relaunches: i32,
}

impl State {
    pub const EMPTY: Self = Self {
        k: [KITER_EMPTY; MAX_KITERS],
        n: 0,
        carriers: [0; MAX_CARRIERS],
        ncar: 0,
        passengers: [0; MAX_CARRIERS],
        npass: 0,
        states: [0; 4],
        fire_orders: 0,
        spots: 0,
        no_spot: 0,
        last_spot: 0,
        snipers_seen: 0,
        boarded: 0,
        shots: 0,
        kills: 0,
        inf_kills: 0,
        kill_value: 0,
        lost: 0,
        exposed_frames: 0,
        kiter_frames: 0,
        flees: 0,
        aborts: 0,
        relaunches: 0,
    };

    /// A kiter of this seat (a sniper on foot or an IFV carrying one).
    pub fn has(&self, h: i64) -> bool {
        h != 0 && (self.k[..self.n].iter().any(|k| k.handle == h) || self.carriers[..self.ncar].contains(&h))
    }

    /// ft/k-crew: snipers sent to board an IFV (some may be in already).
    pub fn boarding(&self) -> impl Iterator<Item = i64> + '_ {
        self.k[..self.n].iter().filter(|k| k.board != 0).map(|k| k.handle)
    }

    fn carries(&self, h: i64) -> bool {
        self.carriers[..self.ncar].contains(&h)
    }
}

fn range() -> i64 {
    kind(snipe_ty()).reach(14)
}

/// ft/cap2: the one ownership rule (`operations::claim::free`).
fn claimable(ops: &Ops, op: u8) -> bool {
    crate::operations::claim::free(ops, op)
}

/// Enemy infantry the snipers can shoot: `(x, y, value, handle)`, the
/// nearest `N` to `from`.
fn targets<const N: usize>(world: &WorldView, from: (i64, i64)) -> ([(i64, i64, i64); N], [i64; N], usize) {
    let mut t = [(0i64, 0i64, 0i64); N];
    let mut h = [0i64; N];
    let mut dd = [i64::MAX; N];
    let mut n = 0;
    let grid = crate::grid_build::get(world);
    for (i, e) in world.enemy_units().iter().enumerate() {
        if e.category != 0 || e.cloaked || e.air {
            continue;
        }
        let p = grid.as_ref().map_or_else(|| xy(e.cell), |g| (i64::from(g.en.x[i]), i64::from(g.en.y[i])));
        let d = logic::d2(p, from);
        // Insertion into the nearest N.
        let mut at = n.min(N);
        while at > 0 && d < dd[at - 1] {
            at -= 1;
        }
        if at >= N {
            continue;
        }
        let end = (n + 1).min(N);
        for j in (at + 1..end).rev() {
            t[j] = t[j - 1];
            h[j] = h[j - 1];
            dd[j] = dd[j - 1];
        }
        t[at] = (p.0, p.1, i64::from(e.value.max(50)));
        h[at] = e.handle;
        dd[at] = d;
        n = end;
    }
    charge(COST_STEP * 3 * world.en_len as i64);
    (t, h, n)
}

/// The re-check of a standing sniper group in the reserve: some enemy
/// infantry has a firing spot reachable from home without crossing fire.
pub fn task_ok(s: usize, world: &WorldView, frame: i32) -> bool {
    if snipe_ty() == 0 || world.home == 0 {
        return false;
    }
    let d = danger(world, s, frame);
    let home = xy(world.home);
    let (t, _, n) = targets::<8>(world, home);
    charge(SPOT_COST);
    n > 0 && logic::best_spot(home, &t[..n], range(), d, i64::from(sp().sq_detour)).is_some()
}

pub fn plan(s: usize, ops: &mut Ops, world: &WorldView, frame: i32) {
    let snipe = snipe_ty();
    if snipe == 0 {
        return;
    }
    let me = House(world.me);
    let st = &mut seat(s).kite;
    // 1. Which IFVs carry a sniper: every sniper of ours, by its transport.
    st.ncar = 0;
    st.npass = 0;
    let mut page = [NO_HANDLE; 64];
    let n = Find::objects().owned_by(me).of_type(TypeRef(snipe)).page(&mut page, 0).map_or(0, |r| r.0);
    charge(crate::exec::COST_FIND_PAGE + crate::exec::COST_FIND_ROW * n as i64);
    st.snipers_seen = st.snipers_seen.max(n as i32);
    for &h in &page[..n] {
        charge(COST_GET);
        let t = get(Techno(h), Prop::Transport).unwrap_or(0);
        if t != 0 && st.ncar < MAX_CARRIERS {
            st.carriers[st.ncar] = t;
            st.ncar += 1;
            st.passengers[st.npass] = h;
            st.npass += 1;
        }
    }
    // 2. Losses: kiters gone that are not alive in a transport.
    for k in &st.k[..st.n] {
        if !world.own_units().iter().any(|u| u.handle == k.handle) {
            charge(COST_GET);
            let alive = get(Techno(k.handle), Prop::Health).map_or(false, |hp| hp > 0);
            if !alive {
                st.lost += 1;
            }
        }
    }
    // 3. Claim snipers on foot and IFVs carrying one; let go of IFVs that
    // carry none and wait for nobody.
    let boarding: [i64; MAX_KITERS] = core::array::from_fn(|i| if i < st.n { st.k[i].board } else { 0 });
    for k in 0..ops.len {
        let e = ops.roster[k];
        let u = &world.own[e.idx as usize];
        let inside = st.passengers[..st.npass].contains(&u.handle);
        let kiter = logic::is_kiter(u.ty == snipe, u.ty == fv_ty(), st.carries(u.handle), inside);
        if kiter && claimable(ops, e.op) {
            ops.roster[k].op = OP_SNIPER;
            ops.roster[k].joined = frame;
        } else if inside && claimable(ops, e.op) {
            // A sniper riding an IFV: held here so no operation orders it.
            ops.roster[k].op = OP_SNIPER;
            ops.roster[k].joined = frame;
        } else if e.op == OP_SNIPER && !kiter && !inside && !boarding.contains(&u.handle) {
            ops.roster[k].op = OP_POOL;
            ops.roster[k].joined = frame;
        }
    }
    // 4. The kiter list, keeping each one's state.
    let mut next = [KITER_EMPTY; MAX_KITERS];
    let mut m = 0;
    for e in &ops.roster[..ops.len] {
        let u = &world.own[e.idx as usize];
        let inside = st.passengers[..st.npass].contains(&u.handle);
        if e.op != OP_SNIPER || m == MAX_KITERS || !logic::is_kiter(u.ty == snipe, u.ty == fv_ty(), st.carries(u.handle), inside) {
            continue;
        }
        next[m] = st.k[..st.n].iter().find(|k| k.handle == u.handle).copied().unwrap_or(Kiter {
            handle: u.handle,
            calm_since: frame,
            ..KITER_EMPTY
        });
        m += 1;
    }
    let was = st.n;
    st.k = next;
    st.n = m;
    if was == 0 && m > 0 {
        st.last_spot = frame;
    }
    // 5. Boarding: a sniper on foot not in danger takes the nearest empty
    // IFV within reach (one IFV per sniper).
    let mut taken = [0i64; MAX_KITERS];
    for i in 0..st.n {
        let kh = st.k[i].handle;
        let Some(ku) = world.own_units().iter().find(|u| u.handle == kh) else { continue };
        if ku.ty != snipe || !super::crew_events::may_board(kh) {
            continue;
        }
        if st.k[i].board != 0 && frame - st.k[i].board_since < sp().sq_board_frames {
            taken[i] = st.k[i].board;
            continue;
        }
        st.k[i].board = 0;
        let r = i64::from(sp().sq_board_cells);
        let mut best = (r * r + 1, usize::MAX);
        for k in 0..ops.len {
            let e = ops.roster[k];
            let u = &world.own[e.idx as usize];
            if u.ty != fv_ty() || st.carries(u.handle) || taken.contains(&u.handle) || !(claimable(ops, e.op) || e.op == OP_SNIPER) {
                continue;
            }
            let dd = dist2(u.cell, ku.cell);
            if dd < best.0 {
                best = (dd, k);
            }
        }
        if best.1 != usize::MAX {
            let e = ops.roster[best.1];
            let fv = world.own[e.idx as usize].handle;
            charge(COST_GET);
            // ft/k-crew item 6: past 10 IFVs, half stay empty.
            if get(Techno(fv), Prop::PassengerCount).unwrap_or(1) == 0 && super::crew::may_board(s) {
                ops.roster[best.1].op = OP_SNIPER;
                ops.roster[best.1].joined = frame;
                st.k[i].board = fv;
                st.k[i].board_since = frame;
                st.boarded += 1;
                taken[i] = fv;
            }
        }
    }
    charge(COST_STEP * 4 * (ops.len * (st.n + 1)) as i64);
    // 6. Out while it has kiters; give the task up after a long spell
    // with no spot for anyone.
    let op = &mut ops.ops[OP_SNIPER as usize];
    op.launched = st.n > 0;
    if st.n > 0 && op.squad.mode != M_ENGAGE {
        op.squad.set_mode(M_ENGAGE, frame);
    }
    if st.n > 0 && frame - st.last_spot > sp().sq_kite_abort {
        st.aborts += 1;
        let n = st.n;
        st.n = 0;
        op.launched = false;
        op.squad.stand_down(crate::tactics::M_IDLE, frame);
        let (moved, kept) = super::reserve::abort(s, ops, world, OP_SNIPER, frame);
        if seat(s).kite.aborts <= 6 {
            Line::new()
                .text("SC: frame ")
                .num(i64::from(frame))
                .text(" sniper task given up (no safe spot)")
                .kv("kiters", n as i64)
                .kv("to_reserve", i64::from(moved))
                .kv("kept", i64::from(kept))
                .log();
        }
    }
}

pub fn tactics(s: usize, ops: &mut Ops, world: &WorldView, exec: &mut Exec, frame: i32) {
    let snipe = snipe_ty();
    if snipe == 0 || seat(s).kite.n == 0 {
        return;
    }
    let p = sp();
    let d = danger(world, s, frame);
    let r = range();
    let home = xy(if ops.ops[OP_HOME as usize].squad.rally != 0 { ops.ops[OP_HOME as usize].squad.rally } else { world.home });
    let tac = crate::params::p().tactics_frames.max(3);
    let st = &mut seat(s).kite;
    st.states = [0; 4];
    let me_k = st.n;
    for i in 0..me_k {
        if !crate::breaker::urgent(105_000) { return; }
        let kh = st.k[i].handle;
        let Some(u) = world.own_units().iter().find(|u| u.handle == kh && u.hp > 0) else { continue };
        let kp = xy(u.cell);
        // Boarding: walk into the IFV (unless in danger: flee first).
        let exposed = d.total(kp.0, kp.1) > 0;
        // The nearest enemy that chases (velocity, real reach).
        let mut threat: Option<((i64, i64), i64)> = None;
        let mut chased = false;
        let grid = crate::grid_build::get(world);
        for (j, e) in world.enemy_units().iter().enumerate() {
            if !e.armed || e.hits & HIT_GROUND == 0 {
                continue;
            }
            let ep = xy(e.cell);
            let k = kind(e.ty);
            let reach = grid.as_ref().map_or_else(|| k.reach(5), |g| i64::from(g.en.reach5[j])) + if e.air { i64::from(p.sq_air_margin) } else { 0 };
            let dd = logic::d2(kp, ep);
            if dd > (reach + i64::from(p.sq_chase_margin) + 2).pow(2) {
                continue;
            }
            if logic::chased(kp, ep, (i64::from(e.vx), i64::from(e.vy)), reach, i64::from(p.sq_chase_margin)) {
                chased = true;
            }
            if threat.is_none_or(|t| dd < t.1) {
                threat = Some((ep, dd));
            }
        }
        charge(COST_STEP * 4 * world.en_len as i64);
        // A target in range: armed infantry first, then the weakest.
        let mut target = (i64::MAX, 0i64);
        if !chased && !exposed {
            for j in crate::grid_build::nearby(world, kp.0, kp.1, r) {
                let e = &world.en[j];
                if e.category != 0 || e.cloaked || e.air {
                    continue;
                }
                if dist2(e.cell, u.cell) <= r * r {
                    let key = if e.armed { 0 } else { 1000 } + i64::from(e.hp);
                    if key < target.0 {
                        target = (key, e.handle);
                    }
                }
            }
        }
        let k = &mut st.k[i];
        if chased || exposed {
            k.calm_since = frame;
        }
        let before = k.state;
        k.state = logic::kite_next(k.state, &KiteIn { exposed, chased, target_in_range: target.1 != 0 }, frame, k.calm_since, p.sq_kite_calm);
        st.kiter_frames += tac;
        if exposed {
            st.exposed_frames += tac;
        }
        if k.state == K_FLEE && before != K_FLEE {
            st.flees += 1;
        }
        st.states[k.state as usize & 3] += 1;
        match k.state {
            K_FLEE => {
                let from = threat.map_or(home, |t| t.0);
                let to = logic::flee_spot(kp, from, home, i64::from(p.sq_flee_cells), d);
                exec.issue(u.handle, Command::Move, cell(to), frame, false);
                k.spot = 0;
            }
            K_COOL => {}
            K_FIRE => {
                if exec.last_target(u.handle) != target.1 {
                    st.fire_orders += 1;
                }
                exec.issue(u.handle, Command::Attack, target.1, frame, false);
                k.spot = 0;
                st.last_spot = frame;
            }
            _ => {
                if k.board != 0 && u.ty == snipe {
                    exec.issue(u.handle, Command::Enter, k.board, frame, false);
                    st.last_spot = frame;
                    continue;
                }
                // A new spot when it has none, the old one turned unsafe,
                // or it is stale; only with room in the frame.
                let stale = k.spot == 0 || frame - k.spot_at > 300 || {
                    let sp = xy(k.spot);
                    d.total(sp.0, sp.1) > 0
                };
                if stale && has_room(SPOT_COST) {
                    let (t, _, n) = targets::<8>(world, kp);
                    charge(SPOT_COST);
                    match logic::best_spot(kp, &t[..n], r, d, i64::from(p.sq_detour)) {
                        Some((spot, way)) => {
                            st.spots += 1;
                            k.spot = cell(spot);
                            k.spot_at = frame;
                            exec.issue(u.handle, Command::Move, cell(way), frame, false);
                        }
                        None => {
                            st.no_spot += 1;
                            k.spot = 0;
                            // Nothing to do safely: wait at home.
                            if logic::d2(kp, home) > 36 {
                                exec.issue(u.handle, Command::Move, cell(home), frame, false);
                            }
                        }
                    }
                } else if k.spot != 0 {
                    let sp = xy(k.spot);
                    let (way, _) = d.route(kp, sp, i64::from(p.sq_detour));
                    exec.issue(u.handle, Command::Move, cell(way), frame, false);
                }
                if k.spot != 0 {
                    st.last_spot = frame;
                }
            }
        }
        let _ = K_SEEK;
    }
    let _ = R_SNIPER;
}
