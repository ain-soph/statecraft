//! Escorted long-range push (user notes: "escort long-range strike units
//! (V3, Dreadnought, carrier, Prism) in a steady push"): the escort holds
//! a screen ahead of the artillery line; the artillery fires from range at
//! defenses (first) and buildings; the line steps on only once nothing is
//! left in range, and only to where no defense reaches it (the danger
//! map); the escort intercepts anything that comes for the artillery; the
//! group retreats together when the local odds turn, and on coming home
//! gives its units to the reserve (return and pool), whose periodic check
//! relaunches the artillery.
//!
//! Ground artillery only for now (V3, Prism tank in the home zone):
//! Dreadnoughts and carriers need a water route and a naval escort (next).

use vera20k_sdk::prelude::*;
use vera20k_sdk::get;

use super::kinds::{R_ARTY, R_IFV, R_SNIPER, R_SUICIDE, kind};
use super::logic::{self, P_IDLE, P_MARCH, P_RETREAT, P_SIEGE, PushAct, PushIn};
use super::{cell, danger, seat, sp, xy};
use crate::exec::{COST_GET, COST_STEP, Exec, charge};
use crate::logic::HIT_GROUND;
use crate::operations::{OP_ATTACK, OP_HARASS, OP_HOME, OP_NAVAL, OP_POOL, OP_PUSH, OP_RESERVE, OP_SNIPER, Ops};
use crate::perception::{OwnUnit, WorldView};
use crate::tactics::{M_ENGAGE, M_IDLE};
use crate::util::{cx, cy, F_DEPOT, F_FACTORY, F_POWER, F_REFINERY, F_TECH, F_YARD, Line, dist2, lanchester_pct};

const MAX_ARTY: usize = 32;

static mut ROCKET_TY: [i64; 2] = [0; 2];

/// The spawned missiles of V3 launchers and Dreadnoughts (scenario start).
pub fn resolve_rockets() {
    // SAFETY: scenario start, single-threaded.
    unsafe {
        ROCKET_TY = [super::kinds::type_named("V3ROCKET"), super::kinds::type_named("DMISL")];
        PRISM_TY = super::kinds::type_named("SREF");
    }
}

/// Counts our rockets in flight not seen before (a shot each). Rockets
/// fly for well over a tactics interval, so each is seen at least once.
fn count_rockets(st: &mut State, me: i64) {
    // SAFETY: written once at scenario start.
    let tys = unsafe { ROCKET_TY };
    // V3 rockets for the ground lane, Dreadnought missiles for the fleet.
    for ty in [tys[usize::from(st.naval)]] {
        if ty == 0 {
            continue;
        }
        let mut page = [0i64; 64];
        let n = Find::objects()
            .owned_by(House(me))
            .of_type(TypeRef(ty))
            .page(&mut page, 0)
            .map_or(0, |r| r.0);
        charge(crate::exec::COST_FIND_PAGE + crate::exec::COST_FIND_ROW * n as i64);
        st.shots += logic::count_new(&mut st.rockets, &mut st.rockets_n, &page[..n]);
    }
}
const MAX_ESCORT: usize = 64;

pub struct State {
    /// The naval lane (Dreadnoughts, carriers and a naval escort in the
    /// fleet's water zone; `OP_NAVAL`), else the ground lane (`OP_PUSH`).
    pub naval: bool,
    /// Naval: the fleet's water zone and where it gathered (it retreats
    /// there).
    zone: i64,
    home_spot: i64,
    pub mode: u8,
    line: i64,
    /// When the line was last set (settling, `logic::settled`).
    line_at: i32,
    pub objective: i64,
    commit_until: i32,
    stall: i32,
    target: i64,
    intercepting: i64,
    arty: [i64; MAX_ARTY],
    pub arty_n: usize,
    escort: [i64; MAX_ESCORT],
    pub escort_n: i32,
    held_logged: i32,
    pub arty_seen: i32,
    pub launches: i32,
    pub steps: i32,
    pub fire_orders: i32,
    pub shots: i64,
    pub kills: i32,
    pub kill_value: i64,
    pub arty_lost: i32,
    pub escort_lost: i32,
    pub intercepts: i32,
    pub retreats: i32,
    pub stall_aborts: i32,
    pub aborts: i32,
    pub relaunches: i32,
    pub held: i32,
    /// Rockets (V3, Dreadnought) seen in flight: the shots of spawner
    /// weapons, which raise no `Fire` (gamemd's Fire_At hands the target
    /// to the spawn manager and returns before the shot).
    rockets: [i64; 64],
    rockets_n: usize,
    pub settles: i32,
    /// ft/c-engage C-13: since when ready V3s wait for the rest (0: no
    /// one waits).
    salvo_wait: i32,
}

impl State {
    pub const EMPTY: Self = Self {
        naval: false,
        zone: -1,
        home_spot: 0,
        mode: P_IDLE,
        line: 0,
        line_at: 0,
        objective: 0,
        commit_until: 0,
        stall: 0,
        target: 0,
        intercepting: 0,
        arty: [0; MAX_ARTY],
        arty_n: 0,
        escort: [0; MAX_ESCORT],
        escort_n: 0,
        held_logged: 0,
        arty_seen: 0,
        launches: 0,
        steps: 0,
        fire_orders: 0,
        shots: 0,
        kills: 0,
        kill_value: 0,
        arty_lost: 0,
        escort_lost: 0,
        intercepts: 0,
        salvo_wait: 0,
        retreats: 0,
        stall_aborts: 0,
        aborts: 0,
        relaunches: 0,
        held: 0,
        rockets: [0; 64],
        rockets_n: 0,
        settles: 0,
    };

    pub const NAVAL: Self = Self { naval: true, ..Self::EMPTY };

    pub fn has_arty(&self, h: i64) -> bool {
        h != 0 && self.arty[..self.arty_n].contains(&h)
    }
}

fn lane(s: usize, naval: bool) -> &'static mut State {
    if naval { &mut seat(s).naval } else { &mut seat(s).push }
}

const fn op_of(naval: bool) -> u8 {
    if naval { OP_NAVAL } else { OP_PUSH }
}

/// Ground artillery in the home zone (V3, Prism tank), or for the naval
/// lane Dreadnoughts and carriers.
fn is_arty(naval: bool, world: &WorldView, u: &OwnUnit) -> bool {
    let k = kind(u.ty);
    !u.air
        && k.is(R_ARTY)
        && k.naval == naval
        && (naval || world.home_zone < 0 || u.zone == world.home_zone)
        && (sp().sq_push_prism != 0 || u.ty != prism_ty())
}

static mut PRISM_TY: i64 = 0;

fn prism_ty() -> i64 {
    // SAFETY: written once at scenario start.
    unsafe { PRISM_TY }
}

/// The fleet's water zone at a cell (-2 on land: zone ids are also read
/// on cells a ship cannot enter).
pub fn water(c: i64) -> i64 {
    charge(2 * COST_GET);
    if get(Cell(c), Prop::Passable_Float).unwrap_or(0) == 0 {
        return -2;
    }
    get(Cell(c), Prop::Zone_Water).unwrap_or(-2)
}

/// May escort: armed ground units in the home zone that hit the ground,
/// not artillery, snipers, IFVs or suicide units.
fn escort_fit(naval: bool, world: &WorldView, u: &OwnUnit) -> bool {
    let k = kind(u.ty);
    if naval {
        return k.naval && !u.air && !u.support && u.value > 0 && !k.is(R_ARTY);
    }
    !k.naval
        && !u.air
        && !u.support
        && !crate::production::class(u.ty).guard
        && u.value > 0
        && !k.is(R_ARTY | R_SNIPER | R_IFV | R_SUICIDE)
        && u.hits & HIT_GROUND != 0
        && (world.home_zone < 0 || u.zone == world.home_zone)
}

fn attack_idle(ops: &Ops) -> bool {
    let a = &ops.ops[OP_ATTACK as usize];
    !a.engaged() && a.squad.mode == M_IDLE
}

/// Whether artillery in operation `op` may be taken (while the push is
/// home): the pool, home defense, the idle main attack and harassment.
fn arty_claimable(ops: &Ops, op: u8) -> bool {
    match op {
        OP_POOL | OP_HOME => true,
        OP_ATTACK | OP_HARASS => !ops.ops[op as usize].engaged(),
        _ => false,
    }
}

/// The nearest enemy base (a building cluster centre) reachable by ground
/// from home: the objective.
fn objective(naval: bool, zone: i64, world: &WorldView, from: i64) -> i64 {
    let mut best = (i64::MAX, 0i64);
    for e in &world.enemies[..world.enemies_len] {
        if e.base == 0 {
            continue;
        }
        // Ships: a base with water of the fleet's zone in Dreadnought
        // range (25) of it.
        if naval && logic::approach(xy(e.base), 25, 8, xy(from), |c| water(cell(c)) == zone).is_none() {
            continue;
        }
        let d = dist2(e.base, from);
        if d < best.0 {
            best = (d, e.base);
        }
    }
    if !naval && best.1 != 0 && world.home_zone >= 0 {
        // Buildings stand on cells nobody enters: probe cells on the way
        // out of the base toward us (scenario 12-06: one probe 3 cells
        // from the yard's centre fell on another building).
        let reach = [3i64, 5, 7, 9, 12].iter().any(|&k| {
            let probe = crate::util::toward(best.1, from, k);
            charge(COST_GET);
            get(Cell(probe), Prop::Zone_Crusher).unwrap_or(-1) as i32 == world.home_zone
        });
        if !reach {
            return 0;
        }
    }
    best.1
}

/// The launch check: artillery (owned, plus the reserve's with
/// `with_reserve`) and the escort it could take reach `sq_push_min_arty`,
/// the escort ratio and the odds against a share of the enemy army.
/// Returns the objective and the escort's roster indices.
fn launch_check(naval: bool, ops: &Ops, world: &WorldView, with_reserve: bool, picks: &mut [usize; MAX_ESCORT]) -> (i64, usize, bool) {
    let p = sp();
    let op = op_of(naval);
    let (mut arty_n, mut arty_v) = (0i32, 0i64);
    let mut first = 0i64;
    for e in &ops.roster[..ops.len] {
        let u = &world.own[e.idx as usize];
        if (e.op == op || (with_reserve && e.op == OP_RESERVE && e.origin == op)) && is_arty(naval, world, u) {
            if first == 0 {
                first = u.cell;
            }
            arty_n += 1;
            arty_v += i64::from(u.value);
        }
    }
    if arty_n < p.sq_push_min_arty {
        return (0, 0, false);
    }
    let (zone, from) = if naval { (water(first), first) } else { (-1, world.home) };
    let goal = objective(naval, zone, world, from);
    if goal == 0 {
        return (0, 0, false);
    }
    // The escort: vehicles first, then infantry, up to the wanted value.
    let want = arty_v * i64::from(p.sq_push_escort_pct) / 100;
    let mut got = 0i64;
    let mut n = 0;
    let attack_ok = attack_idle(ops);
    for vehicles in [true, false] {
        for (k, e) in ops.roster[..ops.len].iter().enumerate() {
            if got >= want || n == MAX_ESCORT {
                break;
            }
            let u = &world.own[e.idx as usize];
            let source = e.op == OP_POOL
                || e.op == op
                || (e.op == OP_RESERVE && e.origin != OP_SNIPER && !(e.origin == OP_PUSH && is_arty(false, world, u)))
                || (e.op == OP_ATTACK && attack_ok);
            if !e.can_take(op, world.frame) || !source || (u.category == 0) == vehicles || !escort_fit(naval, world, u) || e.repair_until > ops.now {
                continue;
            }
            if naval && water(u.cell) != zone {
                continue;
            }
            picks[n] = k;
            n += 1;
            got += i64::from(u.value);
        }
    }
    charge(COST_STEP * 6 * ops.len as i64);
    let enemy_army: i64 = world.enemies[..world.enemies_len].iter().map(|e| e.army_value).sum();
    let odds = lanchester_pct(arty_v + got, enemy_army * i64::from(p.sq_push_army_pct) / 100);
    // Ships are tough and few: the fleet needs less escort (scenario
    // 12-06: 2 Dreadnoughts + a carrier never found 80% in destroyers).
    let min_pct = if naval { p.sq_naval_escort_min_pct } else { p.sq_push_escort_min_pct };
    let ok = got * 100 >= arty_v * i64::from(min_pct) && odds >= i64::from(p.sq_push_launch_pct);
    (goal, n, ok)
}

/// The reserve's periodic check of the standing artillery group.
pub fn task_ok(_s: usize, ops: &Ops, world: &WorldView, _frame: i32) -> bool {
    let mut picks = [0usize; MAX_ESCORT];
    launch_check(false, ops, world, true, &mut picks).2
}

fn give_up(s: usize, naval: bool, ops: &mut Ops, world: &WorldView, frame: i32, why: &str) {
    let st = lane(s, naval);
    st.aborts += 1;
    st.mode = P_IDLE;
    st.arty_n = 0;
    st.escort_n = 0;
    let n_ab = st.aborts;
    let op = &mut ops.ops[op_of(naval) as usize];
    op.launched = false;
    op.squad.stand_down(M_IDLE, frame);
    // Ships are not fit for home: they stay in the lane, idle, together.
    let (moved, kept) = super::reserve::abort(s, ops, world, op_of(naval), frame);
    if n_ab <= 8 {
        Line::new()
            .text("SC: frame ")
            .num(i64::from(frame))
            .text(if naval { " naval push ends: " } else { " push ends: " })
            .text(why)
            .kv("to_reserve", i64::from(moved))
            .kv("kept", i64::from(kept))
            .log();
    }
}

/// Artillery joins while the push is home. Also run before the
/// allocation (scenario 12-06: the bids gave new V3s to the main attack,
/// which launched them the same think).
pub fn claim_arty(s: usize, naval: bool, ops: &mut Ops, world: &WorldView, frame: i32) {
    if lane(s, naval).mode != P_IDLE {
        return;
    }
    for k in 0..ops.len {
        let e = ops.roster[k];
        if e.can_take(op_of(naval), world.frame) && arty_claimable(ops, e.op) && is_arty(naval, world, &world.own[e.idx as usize]) {
            ops.roster[k].transfer(op_of(naval), world.frame, frame);
        }
    }
    charge(COST_STEP * 2 * ops.len as i64);
}

pub fn plan(s: usize, naval: bool, ops: &mut Ops, world: &WorldView, frame: i32) {
    let op_id = op_of(naval);
    let p = sp();
    // Losses since the last think.
    {
        let st = lane(s, naval);
        let alive = |h: i64| world.own_units().iter().any(|u| u.handle == h);
        st.arty_lost += st.arty[..st.arty_n].iter().filter(|&&h| !alive(h)).count() as i32;
        st.escort_lost += st.escort[..st.escort_n.max(0) as usize].iter().filter(|&&h| !alive(h)).count() as i32;
        let seen = world.own_units().iter().filter(|u| is_arty(naval, world, u)).count() as i32;
        st.arty_seen = st.arty_seen.max(seen);
        charge(COST_STEP * ((st.arty_n + st.escort_n as usize + 1) * world.own_len) as i64);
    }
    let mode = lane(s, naval).mode;
    claim_arty(s, naval, ops, world, frame);
    // The member lists.
    {
        let st = lane(s, naval);
        st.arty_n = 0;
        st.escort_n = 0;
        for e in &ops.roster[..ops.len] {
            if e.op != op_id {
                continue;
            }
            let u = &world.own[e.idx as usize];
            if is_arty(naval, world, u) {
                if st.arty_n < MAX_ARTY {
                    st.arty[st.arty_n] = u.handle;
                    st.arty_n += 1;
                }
            } else if (st.escort_n as usize) < MAX_ESCORT {
                st.escort[st.escort_n as usize] = u.handle;
                st.escort_n += 1;
            }
        }
    }
    match mode {
        P_IDLE => {
            if lane(s, naval).arty_n == 0 {
                return;
            }
            let mut picks = [0usize; MAX_ESCORT];
            let (goal, n, ok) = launch_check(naval, ops, world, false, &mut picks);
            let st = lane(s, naval);
            if !ok {
                if frame - st.held_logged >= 3000 {
                    st.held_logged = frame;
                    st.held += 1;
                    if st.held <= 6 {
                        Line::new()
                            .text("SC: frame ")
                            .num(i64::from(frame))
                            .text(" push held")
                            .kv("arty", st.arty_n as i64)
                            .kv("escort_picks", n as i64)
                            .kv("objective", i64::from(goal != 0))
                            .log();
                    }
                }
                return;
            }
            for &k in &picks[..n] {
                if ops.roster[k].transfer(op_id, world.frame, frame) { ops.roster[k].origin = 0; }
            }
            st.mode = P_MARCH;
            st.objective = goal;
            st.line = match ops.ops[OP_HOME as usize].squad.rally {
                0 => world.home,
                r => r,
            };
            st.commit_until = frame + p.sq_push_commit;
            st.line_at = frame;
            st.stall = 0;
            st.target = 0;
            st.launches += 1;
            let (arty, launches) = (st.arty_n, st.launches);
            if naval {
                // The fleet gathers where its first gun is; it retreats there.
                let first = ops.roster[..ops.len].iter().find(|e| e.op == op_id && is_arty(true, world, &world.own[e.idx as usize]));
                st.home_spot = first.map_or(0, |e| world.own[e.idx as usize].cell);
                st.zone = water(st.home_spot);
                st.line = st.home_spot;
            }
            let op = &mut ops.ops[op_id as usize];
            op.launched = true;
            op.launches += 1;
            op.last_launch = frame;
            op.squad.set_mode(M_ENGAGE, frame);
            if launches <= 12 {
                Line::new()
                    .text("SC: frame ")
                    .num(i64::from(frame))
                    .text(if naval { " naval push launch" } else { " push launch" })
                    .kv("arty", arty as i64)
                    .kv("escort", n as i64)
                    .text(" objective ")
                    .cell(goal)
                    .log();
            }
        }
        _ => {
            let st = lane(s, naval);
            if st.arty_n == 0 {
                give_up(s, naval, ops, world, frame, "artillery lost");
                return;
            }
            // The objective gone: the next base, else done.
            let r2 = 12 * 12;
            if !world.enemy_buildings().iter().any(|b| dist2(b.cell, st.objective) <= r2) {
                let next = objective(naval, st.zone, world, st.line);
                if next == 0 {
                    give_up(s, naval, ops, world, frame, "objective gone");
                    return;
                }
                st.objective = next;
            }
        }
    }
}

/// The fleet's next firing spot: in range of the enemy building nearest
/// the line within 30 cells of the objective (else the objective), in the
/// fleet's water and outside the defenses (`logic::approach`).
fn next_spot(world: &WorldView, line: (i64, i64), objective: (i64, i64), reach: i64, minr: i64, ok: impl Fn((i64, i64)) -> bool) -> Option<(i64, i64)> {
    logic::approach(spot_target(world, line, objective), reach, minr, line, ok).filter(|&c| c != line)
}

/// The enemy building nearest the line within 30 cells of the objective
/// (else the objective): what a firing spot is chosen for.
fn spot_target(world: &WorldView, line: (i64, i64), objective: (i64, i64)) -> (i64, i64) {
    let mut best = (i64::MAX, objective);
    for b in world.enemy_buildings() {
        let bp = xy(b.cell);
        let dd = logic::d2(bp, line);
        if logic::d2(bp, objective) <= 30 * 30 && dd < best.0 {
            best = (dd, bp);
        }
    }
    charge(COST_STEP * world.en_bld_len as i64);
    best.1
}

pub fn tactics(s: usize, naval: bool, ops: &mut Ops, world: &WorldView, exec: &mut Exec, frame: i32) {
    let p = sp();
    let st = lane(s, naval);
    if st.arty_n == 0 {
        return;
    }
    let post = ops.ops[OP_HOME as usize].squad.rally;
    let members = ops.members(op_of(naval), frame);
    if st.mode == P_IDLE {
        // Waiting at home: at the post.
        for &i in members {
            let u = &world.own[i as usize];
            if !naval && u.hp > 0 && !u.air && !u.moving && post != 0 && dist2(u.cell, post) > 64 {
                exec.issue(u.handle, Command::Move, post, frame, false);
            }
        }
        return;
    }
    count_rockets(st, world.me);
    let d = danger(world, s, frame);
    // The artillery: positions, the group's reach (the shortest), the
    // longest minimum range, centroid.
    let mut apos = [(0i64, 0i64); MAX_ARTY];
    let mut an = 0;
    let (mut reach, mut minr) = (i64::MAX, 0i64);
    let (mut sx, mut sy) = (0i64, 0i64);
    let mut any_moving = false;
    for &i in members {
        let u = &world.own[i as usize];
        if u.hp <= 0 || !is_arty(naval, world, u) || an == MAX_ARTY {
            continue;
        }
        any_moving |= u.moving;
        let k = kind(u.ty);
        reach = reach.min(k.reach(8));
        minr = minr.max(k.min_range());
        apos[an] = xy(u.cell);
        sx += apos[an].0;
        sy += apos[an].1;
        an += 1;
    }
    if an == 0 {
        return;
    }
    let reach = reach.max(6);
    let centre = (sx / an as i64, sy / an as i64);
    let objective = xy(st.objective);
    // Reached, or stopped short of it (a cliff or a blocked cell kept the
    // group 11500 frames on "Hold" in scenario 12-06): the line is where
    // the guns stand.
    let near = logic::d2(centre, xy(st.line)) <= 16;
    let at_line = st.mode != P_RETREAT && logic::settled(near, any_moving, frame - st.line_at, p.sq_push_settle);
    if at_line && !near {
        st.line = cell(centre);
        st.line_at = frame;
        st.settles += 1;
    }
    let line = xy(st.line);
    let home_zone = world.home_zone;
    let fleet_zone = st.zone;
    // A line cell: passable for the group (the fleet's water) and outside
    // every defense's exact reach (range + 1, `squad::danger`).
    let ok = |c: (i64, i64)| {
        if d.covered(c.0, c.1, 0) != 0 {
            return false;
        }
        if naval {
            return water(cell(c)) == fleet_zone;
        }
        charge(COST_GET);
        home_zone < 0 || get(Cell(cell(c)), Prop::Zone_Crusher).unwrap_or(-1) as i32 == home_zone
    };
    // Targets in range of the line: (x, y, worth, defense).
    let mut tgt = [(0i64, 0i64, 0i64, false); 48];
    let mut th = [0i64; 48];
    let mut tn = 0;
    for b in world.enemy_buildings() {
        if tn == tgt.len() {
            break;
        }
        let bp = xy(b.cell);
        if logic::d2(bp, line) > (reach + 2) * (reach + 2) {
            continue;
        }
        let mut worth = i64::from(b.cost);
        if b.flags & (F_FACTORY | F_YARD) != 0 {
            worth *= 2;
        } else if b.flags & (F_REFINERY | F_POWER | F_TECH | F_DEPOT) != 0 {
            worth = worth * 3 / 2;
        }
        tgt[tn] = (bp.0, bp.1, worth, b.defense);
        th[tn] = b.handle;
        tn += 1;
    }
    charge(COST_STEP * 3 * world.en_bld_len as i64);
    // Odds around the guns: the group (members near the artillery, so a
    // lagging escort still counts; scenario 12-06 counted only those at
    // the line and retreated at ours=750) against enemy units near the
    // guns and the defenses that reach them.
    let group = (reach + 8) * (reach + 8);
    let ours: i64 = members
        .iter()
        .map(|&i| &world.own[i as usize])
        .filter(|u| u.hp > 0 && logic::d2(xy(u.cell), centre) <= group)
        .map(|u| i64::from(u.value))
        .sum();
    let (units, _) = world.enemy_value_near(cell(centre), reach + 4, 0);
    let fixed = d.covered(centre.0, centre.1, 2);
    let odds = lanchester_pct(ours.max(1), units + fixed);
    // Fire range: the reach. A gun out of range walks toward its target
    // and stops at its own range, outside a shorter-ranged defense.
    let fire_reach = reach;
    let inp = PushIn {
        targets_in_range: logic::pick_target(line, fire_reach, minr, &tgt[..tn]).map_or(0, |_| 1),
        at_line,
        odds,
        committed: frame < st.commit_until,
    };
    let act = logic::push_next(st.mode, &inp, i64::from(p.sq_push_retreat_pct), i64::from(p.sq_push_rout_pct));
    let mut arty_cmd: Option<(Command, i64)> = None;
    match act {
        PushAct::Fire => {
            let k = logic::pick_target(line, fire_reach, minr, &tgt[..tn]).unwrap_or(0);
            if th[k] != st.target {
                st.target = th[k];
                st.fire_orders += 1;
            }
            st.mode = P_SIEGE;
            arty_cmd = Some((Command::Attack, th[k]));
        }
        // Ground: straight steps; where the straight way is blocked (a
        // cliff: scenario 12-06 stalled at a cell of another zone), a
        // firing spot in range of the nearest target, the way to it left
        // to the pathfinder. Ships: always a firing spot.
        PushAct::Step => match if naval { next_spot(world, line, objective, reach, minr, &ok) } else { logic::ground_step(line, objective, i64::from(p.sq_push_step), spot_target(world, line, objective), reach, minr, &ok) } {
            Some(n) => {
                st.line = cell(n);
                st.line_at = frame;
                st.mode = P_MARCH;
                st.steps += 1;
                st.stall = 0;
                st.commit_until = frame + p.sq_push_commit / 2;
                arty_cmd = Some((Command::Move, st.line));
            }
            None => {
                st.stall += 1;
                arty_cmd = Some((Command::Move, st.line));
                if st.stall >= p.sq_push_stalls {
                    st.stall_aborts += 1;
                    st.mode = P_RETREAT;
                    st.retreats += 1;
                    if st.stall_aborts <= 6 {
                        // Why: the cell 4 ahead, its cover and passability.
                        let ahead = logic::step_toward(line, objective, 4);
                        charge(COST_GET);
                        let zone = get(Cell(cell(ahead)), Prop::Zone_Crusher).unwrap_or(-1);
                        Line::new()
                            .text("SC: frame ")
                            .num(i64::from(frame))
                            .text(" push stalled line ")
                            .cell(st.line)
                            .text(" objective ")
                            .cell(st.objective)
                            .kv("cover4", d.covered(ahead.0, ahead.1, 0))
                            .kv("zone4", zone)
                            .kv("home_zone", i64::from(world.home_zone))
                            .kv("defs", d.defs_n as i64)
                            .kv("reach", reach)
                            .kv("tgts", tn as i64)
                            .log();
                    }
                }
            }
        },
        PushAct::Hold => arty_cmd = Some((Command::Move, st.line)),
        PushAct::Retreat => {
            if st.mode != P_RETREAT {
                st.mode = P_RETREAT;
                st.retreats += 1;
                if st.retreats <= 8 {
                    Line::new()
                        .text("SC: frame ")
                        .num(i64::from(frame))
                        .text(" push retreat")
                        .kv("odds", odds)
                        .kv("ours", ours)
                        .kv("enemy", units)
                        .kv("fixed", fixed)
                        .kv("arty", an as i64)
                        .kv("members", members.len() as i64)
                        .kv("steps", i64::from(st.steps))
                        .kv("fires", i64::from(st.fire_orders))
                        .log();
                }
            }
        }
    }
    if st.mode == P_RETREAT {
        // Home together; there the units go to the reserve.
        let home = if naval { st.home_spot } else if post != 0 { post } else { world.home };
        for &i in members {
            let u = &world.own[i as usize];
            if u.hp > 0 && !u.air {
                exec.issue(u.handle, Command::Move, home, frame, false);
            }
        }
        let back = if naval { dist2(cell(centre), home) <= 64 } else { dist2(cell(centre), world.home) <= world.home_radius * world.home_radius };
        if back {
            give_up(s, naval, ops, world, frame, "retreated home");
        }
        return;
    }
    // Interception: the nearest armed enemy ground unit near the guns.
    let mut en = [(0i64, 0i64); 64];
    let mut eh = [0i64; 64];
    let mut ne = 0;
    let far = (reach + i64::from(p.sq_push_intercept)) * (reach + i64::from(p.sq_push_intercept));
    for i in crate::grid_build::nearby(world, centre.0, centre.1, reach + i64::from(p.sq_push_intercept)) {
        let e = &world.en[i];
        if ne == en.len() {
            break;
        }
        // Not under the enemy's defenses: the escort does not chase there.
        if e.armed && !e.air && !e.cloaked && logic::d2(xy(e.cell), centre) <= far && d.covered(cx(e.cell), cy(e.cell), 0) == 0 {
            en[ne] = xy(e.cell);
            eh[ne] = e.handle;
            ne += 1;
        }
    }
    let hunt = logic::intercept(&apos[..an], &en[..ne], i64::from(p.sq_push_intercept)).map(|k| eh[k]);
    if let Some(h) = hunt {
        if h != st.intercepting {
            st.intercepting = h;
            st.intercepts += 1;
        }
    } else {
        st.intercepting = 0;
    }
    // The screen stands ahead of the line, but outside the defenses.
    let mut screen = st.line;
    for k in (0..=i64::from(p.sq_push_screen)).rev() {
        let c = logic::step_toward(line, objective, k);
        if k == 0 || (d.covered(c.0, c.1, 1) == 0 && (!naval || water(cell(c)) == fleet_zone)) {
            screen = cell(c);
            break;
        }
    }
    charge(COST_STEP * 4 * (members.len() + world.en_len) as i64);
    // C-13: the V3s' salvo clock and their spread across the line of fire.
    let salvo = salvo_clock(st, world, members, naval, arty_cmd, frame);
    let mut v3_k = 0i64;
    for (n, &i) in members.iter().enumerate() {
        let u = &world.own[i as usize];
        if u.hp <= 0 {
            continue;
        }
        if is_arty(naval, world, u) {
            let v3 = crate::squad::target::is(u.ty, crate::squad::target::T_V3);
            if v3 && salvo == Salvo::Hold && u.mission != Mission::Attack as i8 {
                // Joins the next salvo, not on its own now.
                continue;
            }
            if v3 && salvo == Salvo::Fire {
                if let Some((c, t)) = arty_cmd {
                    exec.issue(u.handle, c, t, frame, true);
                }
                continue;
            }
            if let (true, Some((Command::Move, t))) = (v3, arty_cmd) {
                // Spread 2 cells apart across the line of fire.
                v3_k += 1;
                let side = if v3_k % 2 == 0 { 1 } else { -1 } * (v3_k / 2) * 2;
                let (dx, dy) = (cx(st.objective) - cx(t), cy(st.objective) - cy(t));
                let len = (dx * dx + dy * dy).isqrt().max(1);
                let spot = crate::util::cell_at(cx(t) - dy * side / len, cy(t) + dx * side / len);
                if side != 0 {
                    crate::squad::target::counters().v3_spread += 1;
                }
                exec.issue(u.handle, Command::Move, spot, frame, false);
                continue;
            }
            if let Some((c, t)) = arty_cmd {
                let can = !matches!(c, Command::Attack) || crate::tactics::hits(u, false);
                if can {
                    exec.issue(u.handle, c, t, frame, false);
                }
            }
            continue;
        }
        if let Some(h) = hunt {
            if crate::tactics::hits(u, false) {
                exec.issue(u.handle, Command::Attack, h, frame, false);
                continue;
            }
        }
        // Hold the screen, a little spread.
        if !u.moving && dist2(u.cell, screen) > 9 {
            let spot = logic::step_toward(xy(screen), line, (n % 3) as i64);
            exec.issue(u.handle, Command::Move, cell(spot), frame, false);
        }
    }
}

// ----------------------------------------------- ft/c-engage C-13 salvo

#[derive(PartialEq, Eq)]
enum Salvo {
    /// Not firing V3s now, or no clock: orders as they were.
    Free,
    /// Some are reloading: the ready ones hold (Stop) for them.
    Hold,
    /// All ready (or the window ran out): everyone fires.
    Fire,
}

/// C-13 (§6-9/10, ra#31): AA downs most V3 rockets one at a time; a salvo
/// of all launchers at once saturates it. The engine's `WeaponReady`
/// reads 1 for a V3 all the time (its rocket is a spawn; first smoke: 215
/// "salvos", 0 holds), so the clock is time: all launchers get the
/// Attack together (forced), then a launcher not firing waits for the
/// next salvo, one reload (`ROF=`, + 30) later.
fn salvo_clock(st: &mut State, world: &WorldView, members: &[u16], naval: bool, cmd: Option<(Command, i64)>, frame: i32) -> Salvo {
    use crate::squad::target::{T_V3, counters, is, stats};
    if naval || !matches!(cmd, Some((Command::Attack, _))) {
        st.salvo_wait = 0;
        return Salvo::Free;
    }
    let (mut n, mut rof) = (0i64, 0i32);
    for &i in members {
        let u = &world.own[i as usize];
        if u.hp > 0 && is(u.ty, T_V3) {
            n += 1;
            rof = rof.max(stats(u.ty).rof);
        }
    }
    if n < 2 {
        return Salvo::Free;
    }
    let c = counters();
    if st.salvo_wait == 0 || frame >= st.salvo_wait {
        st.salvo_wait = frame + if rof > 0 { rof } else { 300 } + 30;
        c.v3_salvos += 1;
        c.v3_salvo_size += n;
        return Salvo::Fire;
    }
    c.v3_holds += 1;
    Salvo::Hold
}
