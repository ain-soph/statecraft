//! Layer 4, squad tactics: what a group of units owned by one operation
//! does to reach and fight at the goal its operation sets.
//!
//! - Gather at a stage short of the goal, then advance so everyone arrives
//!   together (a unit that would arrive `arrival_slack` frames before the
//!   slowest waits).
//! - Engage with a commitment period: no retreat for `commit_frames`
//!   unless routed; after it, retreat under `retreat_pct` and only engage
//!   again over `reengage_pct` (hysteresis).
//! - Focus fire: idle units take the weakest visible enemy near them
//!   (cloaked enemies need a detector and are left alone).
//! - Damaged units go to a service depot (or home) and rejoin repaired.
//!
//! Next (DESIGN.md): fighting retreat, sniper-in-IFV kiting, air routes
//! around anti-air, transport reuse, formation.

use vera20k_sdk::prelude::*;

use crate::exec::{COST_STEP, Exec, charge};
use crate::params::p;
use crate::perception::{OwnUnit, WorldView};
use crate::squad::march;
use crate::util::{Line, cell_at, cx, cy, dist, dist2, lanchester_pct, toward};

pub const MAX_MEMBERS: usize = 160;

pub use crate::logic::{M_ADVANCE, M_ENGAGE, M_GATHER, M_IDLE, M_RETREAT};
use crate::logic::{can_hit, regrouped, waypoint};

#[derive(Clone, Copy)]
pub struct Squad {
    pub mode: u8,
    pub mode_since: i32,
    /// Where the operation wants it (a cell), and the object it attacks.
    pub goal: i64,
    pub target: i64,
    /// Where it gathers before the goal, and where it falls back to.
    pub stage: i64,
    pub rally: i64,
    pub commit_until: i32,
    /// The last tactics pass: centroid of ground members, value, count,
    /// slowest `Speed=`, local Lanchester ratio.
    pub centroid: i64,
    pub value: i64,
    pub count: i32,
    pub slowest: i32,
    pub ratio: i64,
    pub engagements: i32,
    /// Fights given up on the odds, and trips home after a job was done or
    /// its threat or target went away (not counted as retreats).
    pub retreats: i32,
    pub returns: i32,
    /// The march out (GATHER): where it started, the waypoint it heads
    /// for and since when; ADVANCE: whether the hold outside the fight
    /// is over.
    pub origin: i64,
    pub wp: i32,
    pub wp_since: i32,
    pub regrouped: bool,
    /// ft/e-macro (home defense): the last frame an enemy cluster stood in
    /// the home zone, when this engagement began mustering, and whether
    /// the muster is over (`home_defense`).
    pub inside_at: i32,
    pub muster_since: i32,
    pub mustered: bool,
    /// ft/c-engage C-04: where the squad was last beaten back and when,
    /// and the fighting retreat's covering half (0/1).
    pub repulsed_at: i64,
    pub repulsed_frame: i32,
    pub cover_phase: i32,
    /// C-08: the building being sieged, its health when the window
    /// started and since when; `give_up`: a building whose health does
    /// not fall (repaired as fast as we shoot), for the operation to drop.
    pub siege: i64,
    pub siege_hp: i64,
    pub siege_since: i32,
    pub give_up: i64,
    /// M-02: the closest the centroid came to the goal (cells + 1; 0: not
    /// measured yet; zero so the seat tables stay out of the wasm data) and when;
    /// the frame the watchdog last pushed (0: not since progress).
    pub prog_best: i64,
    pub prog_at: i32,
    pub forced: i32,
    /// M-03: the frame a reinforcement wave went out (0: none out).
    pub wave: i32,
    /// M-04: the march's route to the stage (0 nodes: not searched yet).
    pub route: [i64; march::NODES],
    pub route_k: u8,
}

impl Squad {
    pub const EMPTY: Self = Self {
        mode: M_IDLE,
        mode_since: 0,
        goal: 0,
        target: 0,
        stage: 0,
        rally: 0,
        commit_until: 0,
        centroid: 0,
        value: 0,
        count: 0,
        slowest: 0,
        ratio: 0,
        engagements: 0,
        retreats: 0,
        returns: 0,
        origin: 0,
        wp: 0,
        wp_since: 0,
        regrouped: false,
        inside_at: 0,
        muster_since: 0,
        mustered: false,
        repulsed_at: 0,
        repulsed_frame: 0,
        cover_phase: 0,
        siege: 0,
        siege_hp: 0,
        siege_since: 0,
        give_up: 0,
        prog_best: 0,
        prog_at: 0,
        forced: 0,
        wave: 0,
        route: [0; march::NODES],
        route_k: 0,
    };

    pub fn set_mode(&mut self, mode: u8, frame: i32) {
        if self.mode != mode {
            self.mode = mode;
            self.mode_since = frame;
            if mode == M_ENGAGE {
                self.commit_until = frame + p().commit_frames;
                self.engagements += 1;
            }
            if mode == M_GATHER {
                self.origin = 0;
                self.wp = 1;
                self.wp_since = frame;
                self.route_k = 0;
            }
            if mode == M_ADVANCE {
                self.regrouped = false;
            }
            self.prog_best = 0;
            self.prog_at = frame;
            self.forced = 0;
        }
    }

    /// Gives the fight up on the odds (counted as a retreat).
    pub fn retreat(&mut self, frame: i32) {
        if self.mode != M_RETREAT {
            // C-04: remember where it was beaten back.
            self.repulsed_at = if self.centroid != 0 { self.centroid } else { self.goal };
            self.repulsed_frame = frame;
            self.cover_phase = 0;
            self.retreats += 1;
            self.set_mode(M_RETREAT, frame);
        }
    }

    /// Goes back after the job is done or its reason went away (`mode`:
    /// `M_RETREAT` to walk back as a group, `M_IDLE` to stand down).
    pub fn stand_down(&mut self, mode: u8, frame: i32) {
        if self.mode != mode {
            self.returns += 1;
            self.set_mode(mode, frame);
        }
    }

    /// Fills centroid, value, count and slowest from `members` (indices
    /// into `world.own`).
    pub fn measure(&mut self, world: &WorldView, members: &[u16]) {
        let (mut sx, mut sy, mut n, mut value, mut slowest) = (0i64, 0i64, 0i64, 0i64, i32::MAX);
        for &i in members {
            let u = &world.own[i as usize];
            if u.hp <= 0 {
                continue;
            }
            value += i64::from(u.value);
            if u.air {
                continue;
            }
            sx += cx(u.cell);
            sy += cy(u.cell);
            n += 1;
            slowest = slowest.min(u.speed.max(1));
        }
        self.count = members.len() as i32;
        self.value = value;
        self.centroid = if n > 0 { cell_at(sx / n, sy / n) } else { 0 };
        self.slowest = if slowest == i32::MAX { 1 } else { slowest };
        charge(COST_STEP * members.len() as i64);
    }
}

/// Whether `u`'s weapons can hit a target in the air / on the ground
/// (counted in the meter when not).
pub fn hits(u: &OwnUnit, target_air: bool) -> bool {
    let ok = can_hit(u.hits, target_air);
    if !ok {
        crate::exec::meter().blocked_hit += 1;
    }
    ok
}

fn live(world: &WorldView, i: u16) -> Option<&OwnUnit> {
    let u = &world.own[i as usize];
    (u.hp > 0).then_some(u)
}

/// Moves the ground members to `cell` (attack-moving when `fight`).
pub fn move_all(world: &WorldView, members: &[u16], exec: &mut Exec, cell: i64, fight: bool, frame: i32) {
    let command = if fight { Command::AttackMove } else { Command::Move };
    for &i in members {
        let Some(u) = live(world, i) else { continue };
        if u.air {
            continue;
        }
        exec.issue(u.handle, command, cell, frame, false);
    }
}

/// Moves the live ground members outside `r` of `cell` there and says
/// whether `pct` of their value already stands within `r`.
fn regroup_at(world: &WorldView, members: &[u16], exec: &mut Exec, cell: i64, r: i64, pct: i64, frame: i32) -> bool {
    let mut buf = [(0i64, 0i64, 0i64); MAX_MEMBERS];
    let mut n = 0;
    for &i in members {
        let Some(u) = live(world, i) else { continue };
        if u.air || n == buf.len() || march::on_path(u.handle, frame) {
            continue;
        }
        buf[n] = (cx(u.cell), cy(u.cell), i64::from(u.value.max(1)));
        n += 1;
        if dist2(u.cell, cell) > r * r {
            exec.issue(u.handle, Command::Move, cell, frame, false);
        }
    }
    charge(COST_STEP * 3 * members.len() as i64);
    regrouped(&buf[..n], cx(cell), cy(cell), r, pct)
}

/// The march to the stage in legs of `leg_cells`: the squad regroups at
/// each waypoint (`gather_pct` of its value within `gather_radius`) or
/// moves on after `leg_timeout`; true once regrouped at the stage. The
/// group travels together instead of each unit walking at its own speed
/// (user 12-06).
pub fn gather(sq: &mut Squad, world: &WorldView, members: &[u16], exec: &mut Exec, frame: i32) -> bool {
    let p = p();
    if sq.origin == 0 {
        sq.origin = if sq.centroid != 0 { sq.centroid } else { sq.rally };
    }
    // M-04: the route first (a few passes; the squad waits where it is).
    if (sq.route_k == 0 || sq.route[sq.route_k as usize - 1] != sq.stage) && !route_for(sq, world, frame) {
        regroup_at(world, members, exec, sq.origin, i64::from(p.gather_radius), 0, frame);
        return false;
    }
    let (cell, last) = leg_point(sq, i64::from(sq.wp));
    // M-01: the kinds that move alone take one waypoint path to the stage.
    path_alone(sq, world, members, exec, frame);
    let prev = if sq.wp > 1 { leg_point(sq, i64::from(sq.wp) - 1).0 } else { sq.origin };
    let ok = leash_leg(world, members, exec, prev, cell, frame);
    // M-02: no progress for a while (waiting on units that do not come):
    // on to the next leg.
    let stalled = !ok && watchdog(sq, frame);
    if !ok && !stalled && frame - sq.wp_since < p.leg_timeout {
        return false;
    }
    if last {
        let (_, flown) = march::state(march_key(sq), frame);
        Line::new()
            .text("SC march line f=")
            .num(i64::from(frame))
            .kv("key", i64::from(march_key(sq)))
            .kv("frames", i64::from(frame - sq.mode_since))
            .kv("regrouped", i64::from(ok))
            .kv("path_at", i64::from(flown))
            .log();
        return true;
    }
    sq.wp += 1;
    sq.wp_since = frame;
    false
}

/// The `k`-th leg point (k >= 1) of the march to the stage: the route's
/// nodes (M-04), else straight legs; and whether it is the stage.
fn leg_point(sq: &Squad, k: i64) -> (i64, bool) {
    if sq.route_k > 0 {
        let i = (k.max(1) as usize).min(sq.route_k as usize) - 1;
        return (sq.route[i], i + 1 == sq.route_k as usize);
    }
    let (w, last) = waypoint((cx(sq.origin), cy(sq.origin)), (cx(sq.stage), cy(sq.stage)), i64::from(p().leg_cells), k);
    (cell_at(w.0, w.1), last)
}

/// M-04 (§6-13): steps the route search from the march's origin to the
/// stage over the ground fire map; true once the route is set.
fn route_for(sq: &mut Squad, world: &WorldView, frame: i32) -> bool {
    let s = march::current();
    let d = match crate::squad::danger_recent(s, frame, 450) {
        Some(d) => d,
        None => crate::squad::danger(world, s, frame),
    };
    let Some(r) = march::route(s, march_key(sq), d, sq.origin, sq.stage, world.home_zone, i64::from(p().leg_cells), frame) else {
        return false;
    };
    sq.route[..r.k].copy_from_slice(&r.nodes[..r.k]);
    sq.route_k = r.k as u8;
    sq.wp = 1;
    sq.wp_since = frame;
    let st = march::stats();
    st.routes += 1;
    if st.routes <= 16 {
        let mut line = Line::new();
        line
            .text("SC march route f=")
            .num(i64::from(frame))
            .kv("key", i64::from(march_key(sq)))
            .kv("nodes", r.k as i64)
            .kv("fire", r.fire)
            .kv("straight", r.straight)
            .kv("exp", i64::from(r.expansions))
            .kv("passes", i64::from(r.passes))
            .text(" via");
        for &c in &r.nodes[..r.k] {
            line.text(" ").cell(c);
        }
        line.log();
    }
    true
}

/// M-01: the march key of a squad (its march out starts at `origin`).
pub fn march_key(sq: &Squad) -> u32 {
    0x4D00_0000 | (((cx(sq.origin) as u32) & 0x3FF) << 10) | ((cy(sq.origin) as u32) & 0x3FF)
}

/// M-01 (DESIGN §5.1.1): members that move alone, not in the legs (fliers
/// that are not aircraft: rocketeers; aircraft cannot plan a path without
/// Phobos and the air lane flies them), take one Planning Mode path
/// through the legs left to the stage and wait there.
fn path_alone(sq: &Squad, world: &WorldView, members: &[u16], exec: &mut Exec, frame: i32) {
    let mut units = [0i64; 48];
    let mut n = 0;
    for &i in members {
        let Some(u) = live(world, i) else { continue };
        let alone = (u.air && u.category != Category::Aircraft as i8) || march::moves_alone(u.ty);
        if alone && n < units.len() {
            units[n] = u.handle;
            n += 1;
        }
    }
    charge(COST_STEP * members.len() as i64);
    if n == 0 {
        return;
    }
    let mut nodes = [0i64; march::NODES];
    let mut k = 0;
    let mut j = i64::from(sq.wp.max(1));
    while k < nodes.len() {
        let (w, last) = leg_point(sq, j);
        nodes[k] = w;
        k += 1;
        if last {
            break;
        }
        j += 1;
    }
    if !march::send(march_key(sq), &units[..n], &nodes[..k], 0, frame) {
        // Still on an older path: a move ends it, the path goes next pass.
        for &h in &units[..n] {
            exec.issue(h, Command::Move, nodes[0], frame, true);
        }
    }
}

/// M-05 (§5.1 step 2): how far (cells) a unit may run ahead of the
/// anchor, the lower quartile of the members' progress along the leg.
const LEASH_CELLS: i64 = 5;
/// The wait points move in steps this long (no new order every pass).
const LEASH_STEP: i64 = 3;

/// M-05: one leg from `a` to `b` on a leash. The anchor is the lower
/// quartile of the members' progress along the leg (the slow ones); a
/// member more than `LEASH_CELLS` ahead of it goes to a wait point that
/// far ahead of the anchor instead of to `b`, the rest to `b`. The leg is
/// done as before: `gather_pct` of the value within `gather_radius` of `b`.
fn leash_leg(world: &WorldView, members: &[u16], exec: &mut Exec, a: i64, b: i64, frame: i32) -> bool {
    let p = p();
    let (ax, ay) = (cx(a), cy(a));
    let (dx, dy) = (cx(b) - ax, cy(b) - ay);
    let len = (dx * dx + dy * dy).isqrt().max(1);
    let r = i64::from(p.gather_radius);
    // M-06: the squad's median speed sorts the fast screen out.
    let mut speeds = [0i32; MAX_MEMBERS];
    let mut ns = 0;
    for &i in members {
        if let Some(u) = live(world, i) {
            if !u.air && ns < speeds.len() {
                speeds[ns] = u.speed;
                ns += 1;
            }
        }
    }
    speeds[..ns].sort_unstable();
    let median = if ns > 0 { speeds[ns / 2] } else { 0 };
    // Progress of each ground member along a -> b, cells.
    let mut prog = [(0i64, 0u16); MAX_MEMBERS];
    let mut n = 0;
    let (mut total, mut near) = (0i64, 0i64);
    for (k, &i) in members.iter().enumerate() {
        if !crate::breaker::urgent(75_000) {
            return false;
        }
        let Some(u) = live(world, i) else { continue };
        if u.air || march::on_path(u.handle, frame) || n == prog.len() {
            continue;
        }
        let t = ((cx(u.cell) - ax) * dx + (cy(u.cell) - ay) * dy) / len;
        prog[n] = (t, k as u16);
        n += 1;
        total += i64::from(u.value.max(1));
        if dist2(u.cell, b) <= r * r {
            near += i64::from(u.value.max(1));
        }
    }
    charge(COST_STEP * 6 * members.len() as i64);
    if n == 0 {
        return true;
    }
    let mut ts = [0i64; MAX_MEMBERS];
    for k in 0..n {
        ts[k] = prog[k].0;
    }
    ts[..n].sort_unstable();
    let anchor = ts[n / 4];
    let allowed = (anchor + LEASH_CELLS).div_euclid(LEASH_STEP) * LEASH_STEP + LEASH_STEP;
    let wait = cell_at(ax + dx * allowed.clamp(0, len) / len, ay + dy * allowed.clamp(0, len) / len);
    let st = march::stats();
    let vanguard = ts[n - 1];
    let mut behind = [(0i64, 0i64); 4];
    for &(t, k) in &prog[..n] {
        let u = &world.own[members[k as usize] as usize];
        let ahead = t - anchor;
        st.max_ahead = st.max_ahead.max(ahead as i32);
        // M-06: each layer's own leg point and wait point along the leg.
        let l = march::layer(u.ty, u.hits, u.speed, u.category == Category::Vehicle as i8, median);
        behind[l].0 += vanguard - t;
        behind[l].1 += 1;
        let o = march::LAYER_OFFSET[l];
        let along = |c: i64| cell_at(ax + dx * c / len, ay + dy * c / len);
        let mine = along((len + o).max(0));
        let wait_l = along((allowed + o).clamp(0, len));
        if allowed < len - r && t > allowed + o {
            // Ahead of the leash: hold at the wait point.
            if dist2(u.cell, wait_l) > 4 {
                exec.issue(u.handle, Command::Move, wait_l, frame, false);
                st.leashed += 1;
            }
        } else if dist2(u.cell, mine) > r * r {
            exec.issue(u.handle, Command::Move, mine, frame, false);
        }
    }
    let _ = wait;
    charge(COST_STEP * 8 * n as i64);
    if frame % 300 < 15 && st.layer_logs < 24 {
        st.layer_logs += 1;
        let mut line = Line::new();
        line.text("SC march layers f=").num(i64::from(frame)).kv("anchor", anchor).kv("vanguard", vanguard).text(" behind(n)=");
        for (l, &(sum, cnt)) in behind.iter().enumerate() {
            line.text(["screen", "main", "rear", "trans"][l]).text(":").num(if cnt > 0 { sum / cnt } else { -1 }).text("(").num(cnt).text(") ");
        }
        line.log();
    }
    total == 0 || near * 100 >= total * i64::from(p.gather_pct)
}

/// M-02 (H15, ra#16): frames without `PROGRESS_CELLS` of progress toward
/// the goal before the watchdog pushes.
pub const STALL_FRAMES: i32 = 450;
const PROGRESS_CELLS: i64 = 2;

/// M-02: the progress watchdog. True when the squad's centroid got no
/// `PROGRESS_CELLS` closer to the goal in `STALL_FRAMES` (the leash or a
/// regroup is waiting on units that do not come): the caller pushes on.
pub fn watchdog(sq: &mut Squad, frame: i32) -> bool {
    if sq.centroid == 0 || sq.goal == 0 {
        return false;
    }
    let d = dist(sq.centroid, sq.goal) + 1;
    if d + PROGRESS_CELLS <= sq.prog_best || sq.prog_best == 0 {
        if sq.forced != 0 && sq.prog_best != 0 {
            march::stats().recovered += 1;
            sq.forced = 0;
        }
        sq.prog_best = d;
        sq.prog_at = frame;
        return false;
    }
    if frame - sq.prog_at < STALL_FRAMES {
        return false;
    }
    let st = march::stats();
    st.stalls += 1;
    if st.stalls <= 16 {
        Line::new()
            .text("SC march stall f=")
            .num(i64::from(frame))
            .kv("mode", i64::from(sq.mode))
            .kv("wp", i64::from(sq.wp))
            .kv("d", d)
            .kv("best", sq.prog_best)
            .kv("since", i64::from(frame - sq.prog_at))
            .log();
    }
    sq.forced = frame;
    sq.prog_at = frame;
    true
}

/// M-03: a member this far behind the centroid (and farther from the goal
/// than it) is behind.
const STRAGGLE_CELLS: i64 = 16;
/// M-03 (§5.1 step 6): behind this long, a straggler.
const STRAGGLE_FRAMES: i32 = 600;
/// M-03 (ra#30): reserves worth this much go out to the squad as a wave.
const WAVE_VALUE: i64 = 3000;

/// M-03: members behind the squad for `STRAGGLE_FRAMES` on the march
/// (GATHER, ADVANCE) no longer hold it back: their handles go to `out`
/// and the caller hands them to the reinforcements.
pub fn stragglers(sq: &Squad, world: &WorldView, members: &[u16], frame: i32, out: &mut [i64]) -> usize {
    if sq.centroid == 0 || sq.goal == 0 || !matches!(sq.mode, M_GATHER | M_ADVANCE) {
        return 0;
    }
    let cd2 = dist2(sq.centroid, sq.goal);
    let mut n = 0;
    for &i in members {
        let Some(u) = live(world, i) else { continue };
        if u.air {
            continue;
        }
        let behind = dist2(u.cell, sq.centroid) > STRAGGLE_CELLS * STRAGGLE_CELLS && dist2(u.cell, sq.goal) > cd2;
        let since = march::behind_since(u.handle, behind, frame);
        if behind && frame - since >= STRAGGLE_FRAMES && n < out.len() {
            out[n] = u.handle;
            n += 1;
            march::behind_since(u.handle, false, frame);
            let st = march::stats();
            st.stragglers += 1;
            if st.stragglers <= 16 {
                Line::new()
                    .text("SC march straggler f=")
                    .num(i64::from(frame))
                    .kv("unit", u.handle)
                    .kv("behind", dist(u.cell, sq.centroid))
                    .kv("frames", i64::from(frame - since))
                    .log();
            }
        }
    }
    charge(COST_STEP * 3 * members.len() as i64);
    n
}

/// M-03 (ra#30): while the squad is out, the reserves (joined after the
/// launch, stragglers too) wait at home until worth `WAVE_VALUE`, then go
/// out as one wave to the squad; those that reach it go to `out` and the
/// caller makes them members.
pub fn reinforce(sq: &mut Squad, world: &WorldView, reserves: &[u16], exec: &mut Exec, frame: i32, out: &mut [i64]) -> usize {
    if !matches!(sq.mode, M_GATHER | M_ADVANCE | M_ENGAGE) {
        sq.wave = 0;
        return 0;
    }
    let at = if sq.mode == M_GATHER || sq.centroid == 0 { sq.stage } else { sq.centroid };
    if at == 0 {
        return 0;
    }
    let mut value = 0i64;
    let mut ground = 0;
    for &i in reserves {
        if let Some(u) = live(world, i) {
            if !u.air {
                value += i64::from(u.value);
                ground += 1;
            }
        }
    }
    if ground == 0 {
        sq.wave = 0;
        return 0;
    }
    if sq.wave == 0 {
        if value < WAVE_VALUE {
            return 0;
        }
        sq.wave = frame;
        let st = march::stats();
        st.waves += 1;
        if st.waves <= 16 {
            Line::new()
                .text("SC march wave f=")
                .num(i64::from(frame))
                .kv("units", ground)
                .kv("value", value)
                .kv("to_d", dist(world.home, at))
                .log();
        }
    }
    let r = i64::from(p().gather_radius) + 6;
    let mut n = 0;
    for &i in reserves {
        let Some(u) = live(world, i) else { continue };
        if u.air {
            continue;
        }
        if dist2(u.cell, at) <= r * r && n < out.len() {
            out[n] = u.handle;
            n += 1;
        } else {
            exec.issue(u.handle, Command::AttackMove, at, frame, false);
        }
    }
    march::stats().absorbed += n as i32;
    charge(COST_STEP * 3 * reserves.len() as i64);
    n
}

/// Before contact: hold `hold_margin` cells outside `fight_radius` of the
/// goal until `hold_pct` of the value is there (or `hold_timeout` since
/// the advance began); true once over.
pub fn hold(sq: &mut Squad, world: &WorldView, members: &[u16], exec: &mut Exec, frame: i32) -> bool {
    let p = p();
    if sq.regrouped {
        return true;
    }
    let from = if sq.stage != 0 { sq.stage } else { world.home };
    let cell = toward(sq.goal, from, i64::from(p.fight_radius + p.hold_margin));
    let ok = regroup_at(world, members, exec, cell, i64::from(p.gather_radius), i64::from(p.hold_pct), frame);
    if ok || frame - sq.mode_since >= p.hold_timeout || watchdog(sq, frame) {
        sq.regrouped = true;
    }
    sq.regrouped
}

/// Advancing on the goal so the members arrive together. True once the
/// squad is near the goal.
pub fn advance(sq: &mut Squad, world: &WorldView, members: &[u16], exec: &mut Exec, frame: i32) -> bool {
    // M-02: after a stall everyone goes, not only those as slow as the
    // slowest (a stuck unit held the rest).
    let forced = watchdog(sq, frame) || (sq.forced != 0 && frame - sq.forced < STALL_FRAMES);
    let slack = if forced { i64::MAX / 4 } else { i64::from(p().arrival_slack) };
    let mut slowest_eta = 0i64;
    for &i in members {
        let Some(u) = live(world, i) else { continue };
        if !u.air {
            slowest_eta = slowest_eta.max(world.travel_frames(dist(u.cell, sq.goal), u.speed));
        }
    }
    for &i in members {
        let Some(u) = live(world, i) else { continue };
        if u.air {
            continue;
        }
        let eta = world.travel_frames(dist(u.cell, sq.goal), u.speed);
        if eta + slack >= slowest_eta {
            exec.issue(u.handle, Command::AttackMove, sq.goal, frame, false);
        }
    }
    charge(COST_STEP * 2 * members.len() as i64);
    let near = i64::from(p().fight_radius) + 4;
    sq.centroid != 0 && dist2(sq.centroid, sq.goal) <= near * near
}

/// What an engaged squad should do next.
pub enum Fight {
    Hold,
    Retreat,
}

/// How one operation judges and fights its engagement.
pub struct Rule {
    /// Our value in the fight (the squad near its centroid, or for home
    /// defense everything of ours there, defenses included).
    pub ours: i64,
    pub retreat_pct: i64,
    pub rout_pct: i64,
    /// The building the squad came for (0: none): attacked once no armed
    /// enemy unit stands near, after the defenses around it.
    pub building: i64,
}

/// Value of the live `members` within `radius` of `cell`.
pub fn members_value_near(world: &WorldView, members: &[u16], cell: i64, radius: i64) -> i64 {
    let r2 = radius * radius;
    members
        .iter()
        .filter_map(|&i| live(world, i))
        .filter(|u| dist2(u.cell, cell) <= r2)
        .map(|u| i64::from(u.value))
        .sum()
}

/// The fight around the squad: focus fire on armed enemies, then the
/// defenses and the target building, air on the target, and the
/// commit/retreat decision with hysteresis.
pub fn fight(sq: &mut Squad, world: &WorldView, members: &[u16], exec: &mut Exec, frame: i32, rule: &Rule) -> Fight {
    let p = p();
    let at = if sq.centroid != 0 { sq.centroid } else { sq.goal };
    let (units, defenses) = world.enemy_value_near(at, i64::from(p.fight_radius), i64::from(p.defense_weight_pct));
    sq.ratio = lanchester_pct(rule.ours, units + defenses);
    let committed = frame < sq.commit_until;
    // FASTTRACK D6: the model's correction of the rule, when it has one.
    let (eval, adj, score) = crate::model::fight(sq, rule, units, defenses, committed, frame);
    let retreat = eval.forced.unwrap_or(if adj.is_some() { score < 0 } else { sq.ratio < rule.retreat_pct });
    // FASTTRACK D1; M2 S0: the log build explores at the logged points.
    let retreat = crate::engage_log::fight(sq, rule, units, defenses, &eval, adj, score, retreat, frame);
    if retreat {
        return Fight::Retreat;
    }
    let armed_near = if crate::breaker::urgent(30_000) {
        focus_fire(world, members, exec, at, frame, rule.building)
    } else {
        units > 0
    };
    // With no armed unit about: the nearest defense, else the target.
    let mut siege = 0;
    if !armed_near && rule.building != 0 {
        let reach = i64::from(p.fight_radius + 4);
        let mut best = (reach * reach + 1, 0i64);
        for b in world.enemy_buildings() {
            if b.defense {
                let d = dist2(b.cell, at);
                if d < best.0 {
                    best = (d, b.handle);
                }
            }
        }
        siege = if best.1 != 0 { best.1 } else { rule.building };
        charge(COST_STEP * world.en_bld_len as i64);
    }
    if siege != 0 {
        siege_watch(sq, world, members, siege, frame);
    } else {
        sq.siege = 0;
    }
    let yard_cell = world
        .enemy_buildings()
        .iter()
        .find(|b| siege != 0 && b.handle == siege && crate::squad::target::is(b.ty, crate::squad::target::T_YARD))
        .map_or(0, |b| b.cell);
    if yard_cell != 0 {
        crate::squad::target::counters().yard_cell = yard_cell;
    }
    for &i in members {
        if !crate::breaker::urgent(75_000) {
            return Fight::Hold;
        }
        let Some(u) = live(world, i) else { continue };
        if u.air {
            if sq.target != 0 && hits(u, false) {
                exec.issue(u.handle, Command::Attack, sq.target, frame, false);
            }
            continue;
        }
        // Idle ground units take the building, else press on to the goal.
        // (Not one focus fire just ordered: r1's later AttackMove here
        // replaced every focus order.)
        if yard_cell == 0 && u.mission == Mission::Attack as i8 { continue; }
        let idle = !u.moving
            && !exec.ordered_now(u.handle, frame)
            && !crate::squad::target::pulled(u.handle, frame)
            && (u.mission == Mission::Guard as i8 || u.mission == Mission::Sleep as i8 || u.mission == Mission::AreaGuard as i8);
        // M-01: a rocketeer hovers in Move once its path is done (never
        // idle): it joins the fight unless already attacking.
        let idle = idle
            || (march::moves_alone(u.ty) && u.mission != Mission::Attack as i8 && !exec.ordered_now(u.handle, frame) && !march::on_path(u.handle, frame) && !crate::squad::target::pulled(u.handle, frame));
        // C-12: with no armed enemy near, every member (not just the
        // idle ones: AttackMove had them on the yard already) takes it.
        if yard_cell != 0 && !exec.ordered_now(u.handle, frame) && !crate::squad::target::pulled(u.handle, frame) && hits(u, false) {
            // C-12: a construction yard: force-fire the cell its MCV
            // stands on when it packs up (its own cell, the top of its
            // footprint), so a yard that undeploys still takes the shots.
            let c = crate::squad::target::counters();
            c.yard_force += 1;
            if c.yard_force <= 3 {
                crate::util::Line::new()
                    .text("SC yard force f=")
                    .num(i64::from(frame))
                    .kv("unit", u.handle)
                    .kv("yard", siege)
                    .text(" cell=")
                    .cell(yard_cell)
                    .log();
            }
            exec.issue(u.handle, Command::ForceAttackCell, yard_cell, frame, false);
        } else if idle && siege != 0 && hits(u, false) {
            exec.issue(u.handle, Command::Attack, siege, frame, false);
        } else if idle {
            exec.issue(u.handle, Command::AttackMove, sq.goal, frame, false);
        }
    }
    Fight::Hold
}

/// Members within `focus_radius` of enemies attack an armed one in reach
/// (unarmed ones after; not cloaked; one in the air only by a member that
/// hits air, r6 Kirov defense). A member already attacking is left alone
/// unless its target is `building`. ft/c-engage C-03: the choice avoids
/// overkill (`squad::target`): damage already on its way is reserved, a
/// finishing shot first, then the fewest shots still needed.
/// Returns whether an armed enemy unit is in reach.
pub fn focus_fire(world: &WorldView, members: &[u16], exec: &mut Exec, at: i64, frame: i32, building: i64) -> bool {
    use crate::squad::target::{Cand, counters, key, shot, stats};
    let p = p();
    let reach = i64::from(p.fight_radius + p.focus_radius);
    let mut classes = [0u64; 2];
    let mut armor = [0u8; 48];
    let mut cand = [0u16; 48];
    let mut cc = [Cand { handle: 0, left: 0, pending: 0, armed: false, controlled: false }; 48];
    let mut n = 0;
    let mut armed = false;
    for k in crate::grid_build::nearby(world, cx(at), cy(at), reach) {
        if n == cand.len() {
            break;
        }
        let e = &world.en[k];
        if !e.cloaked && dist2(e.cell, at) <= reach * reach && !exec.bad_target(e.handle, frame) {
            if e.hp <= 0 {
                counters().dead_skipped += 1;
                continue;
            }
            let es = stats(e.ty);
            classes[e.air as usize] |= 1u64 << n;
            armor[n] = es.armor;
            cand[n] = k as u16;
            cc[n] = Cand { handle: e.handle, left: crate::squad::target::health(&es, e.hp), pending: 0, armed: e.armed, controlled: false };
            n += 1;
            armed |= e.armed;
        }
    }
    charge(COST_STEP * world.en_len as i64);
    if n == 0 {
        return false;
    }
    // Damage already on its way: members attacking a candidate.
    for &i in members {
        if !crate::breaker::urgent(95_000) {
            return armed;
        }
        let Some(u) = live(world, i) else { continue };
        if u.mission != Mission::Attack as i8 {
            continue;
        }
        let t = exec.last_target(u.handle);
        if let Some(j) = cc[..n].iter().position(|c| c.handle == t) {
            let us = stats(u.ty);
            cc[j].pending += shot(&us, &stats(world.en[cand[j] as usize].ty)).max(1);
            cc[j].controlled |= us.mind_control;
        }
    }
    let f2 = i64::from(p.focus_radius * p.focus_radius);
    for &i in members {
        if !crate::breaker::urgent(95_000) {
            return armed;
        }
        let Some(u) = live(world, i) else { continue };
        if u.air || u.hits == 0 {
            continue;
        }
        if u.mission == Mission::Attack as i8 && (building == 0 || exec.last_target(u.handle) != building) {
            continue;
        }
        let mut mask = crate::logic::focus_mask(u.hits, classes[0], classes[1]);
        if mask == 0 || crate::squad::target::pulled(u.handle, frame) { continue; }
        let us = stats(u.ty);
        let mut best = (i64::MAX, usize::MAX, false, 0i64);
        let mut skipped_over = false;
        while mask != 0 {
            let j = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let e = &world.en[cand[j] as usize];
            if dist2(e.cell, u.cell) > f2 {
                continue;
            }
            let eff = if us.damage <= 0 {
                1
            } else if us.verses[armor[j] as usize] < 10 {
                counters().armor_skipped += 1;
                continue;
            } else {
                us.shot_at(armor[j]).max(1)
            };
            let k = if us.mind_control {
                // One controller per target; the most valuable first.
                if cc[j].controlled {
                    counters().mc_dupes_skipped += 1;
                    continue;
                }
                Some((1_000_000 - i64::from(e.value).min(999_999), false))
            } else {
                key(&cc[j], eff, i64::from(e.value))
            };
            let Some((k, over)) = k else { continue };
            skipped_over |= over;
            if k < best.0 {
                best = (k, j, over, eff);
            }
        }
        if best.1 != usize::MAX {
            let c = &mut cc[best.1];
            let c_ = counters();
            c_.picks += 1;
            if best.2 {
                c_.overkill_forced += 1;
            } else if skipped_over {
                c_.overkill_skipped += 1;
            }
            if !best.2 && c.pending + best.3 >= c.left {
                c_.finishing += 1;
            }
            c.pending += best.3;
            c.controlled |= us.mind_control;
            let e = &world.en[cand[best.1] as usize];
            let class = if e.air { 2 } else if e.category == Category::Infantry as i8 { 0 } else { 1 };
            crate::squad::target::note_role_pick(crate::squad::target::role(&us, crate::logic::can_hit(u.hits, false)), class);
            exec.issue(u.handle, Command::Attack, c.handle, frame, false);
        }
    }
    charge(COST_STEP * 3 * (n * members.len()) as i64);
    armed
}

/// Logs a squad's first retreats with the numbers behind them.
pub fn log_retreat(op: &str, frame: i32, sq: &Squad, ours: i64) {
    if sq.retreats < 8 {
        crate::util::Line::new()
            .text("SC: frame ")
            .num(i64::from(frame))
            .text(" ")
            .text(op)
            .text(" retreat")
            .kv("ratio", sq.ratio)
            .kv("ours", ours)
            .kv("squad", sq.value)
            .kv("units", i64::from(sq.count))
            .kv("in_fight", i64::from(frame - sq.mode_since))
            .kv("committed", i64::from(frame < sq.commit_until))
            .log();
    }
}

/// Falls back to the rally point. ft/c-engage C-04: with armed enemies
/// still near (and not routed), a fighting retreat: the members take
/// turns, half of them covering (firing at the nearest armed enemy in
/// reach) while the other half falls back, swapping every
/// `COVER_FRAMES`.
pub fn retreat(sq: &mut Squad, world: &WorldView, members: &[u16], exec: &mut Exec, frame: i32) -> bool {
    let r = i64::from(p().gather_radius) + 2;
    let home = sq.centroid == 0 || dist2(sq.centroid, sq.rally) <= r * r;
    let near = i64::from(p().fight_radius);
    let pressed = !home
        && sq.ratio >= i64::from(p().rout_pct)
        && crate::grid_build::nearby(world, cx(sq.centroid), cy(sq.centroid), near).map(|i| &world.en[i]).any(|e| e.armed && !e.cloaked && dist2(e.cell, sq.centroid) <= near * near);
    if !pressed {
        move_all(world, members, exec, sq.rally, false, frame);
        return home;
    }
    let phase = ((frame - sq.mode_since) / COVER_FRAMES) % 2;
    if phase != sq.cover_phase {
        sq.cover_phase = phase;
        crate::squad::target::counters().cover_swaps += 1;
    }
    let f2 = i64::from(p().focus_radius * p().focus_radius);
    for (n, &i) in members.iter().enumerate() {
        if !crate::breaker::urgent(75_000) {
            return false;
        }
        let Some(u) = live(world, i) else { continue };
        if !u.air && (n as i32 % 2) == phase && u.hits != 0 {
            let mut best = (f2 + 1, 0i64);
            for j in crate::grid_build::nearby(world, cx(u.cell), cy(u.cell), i64::from(p().focus_radius)) {
                let e = &world.en[j];
                let d = dist2(e.cell, u.cell);
                if e.armed && !e.cloaked && d < best.0 && can_hit(u.hits, e.air) {
                    best = (d, e.handle);
                }
            }
            if best.1 != 0 {
                crate::squad::target::counters().covers += 1;
                exec.issue(u.handle, Command::Attack, best.1, frame, false);
                continue;
            }
        }
        exec.issue(u.handle, Command::Move, sq.rally, frame, false);
    }
    charge(COST_STEP * (members.len() * world.en_len) as i64);
    false
}

/// C-04: frames a covering half holds before the halves swap.
const COVER_FRAMES: i32 = 90;
/// C-04: how long a beaten-back squad keeps away from that place (unless
/// its odds there are `REPULSE_ODDS_PCT` over the usual re-engage bar),
/// and how near counts as that place.
pub const REPULSE_FRAMES: i32 = 2400;
const REPULSE_ODDS_PCT: i64 = 80;
const REPULSE_CELLS: i64 = 12;

/// C-04: whether `cell` is where `sq` was beaten back lately.
pub fn repulsed(sq: &Squad, cell: i64, frame: i32) -> bool {
    sq.repulsed_at != 0 && frame - sq.repulsed_frame < REPULSE_FRAMES && dist2(sq.repulsed_at, cell) <= REPULSE_CELLS * REPULSE_CELLS
}

/// Whether the engagement can start again: hysteresis over `retreat_pct`.
pub fn may_reengage(sq: &Squad, world: &WorldView, at: i64) -> bool {
    let ratio = world.local_ratio(at, i64::from(p().target_radius), sq.value, i64::from(p().defense_weight_pct));
    // C-04: and where it was just beaten back (on the way or at the
    // goal), only on clearly better odds there.
    let mut ok = ratio >= i64::from(p().reengage_pct);
    if ok && sq.repulsed_at != 0 && world.frame - sq.repulsed_frame < REPULSE_FRAMES {
        let there = world.local_ratio(sq.repulsed_at, i64::from(p().target_radius), sq.value, i64::from(p().defense_weight_pct));
        ok = there >= i64::from(p().reengage_pct) + REPULSE_ODDS_PCT;
    }
    if ok {
        crate::squad::target::counters().turnarounds += 1;
    }
    ok
}

/// H17 applies even before a squad has selected a focus target.
pub fn step_back(world: &WorldView, u: &OwnUnit, exec: &mut Exec, frame: i32, left: &mut usize, committed: bool) -> bool {
    use crate::squad::target::{self, health, shot, stats};
    use vera20k_sdk::get;
    if u.air || !u.armed || u.carried || u.category != Category::Vehicle as i8 || u.hp >= target::PULL_PCT {
        return false;
    }
    let repair = p().repair_pct;
    let can_repair = u.hp < repair && (world.depot != 0
        || crate::operations::mend::medic_near(world.me, world, u.cell, u.zone).is_some());
    if !crate::logic::pull_candidate(u.hp, repair, target::PULL_PCT, can_repair, committed) {
        return false;
    }
    if target::pulled(u.handle, frame) {
        return true;
    }
    let n = world.en_len.min(32).min(*left);
    if n == 0 {
        return false;
    }
    *left -= n;
    charge(COST_STEP * 6 * n as i64 + crate::exec::COST_GET * 2);
    let mine = get(Techno(u.handle), Prop::Target).unwrap_or(0);
    let firing = mine != 0 && get(Techno(u.handle), Prop::TargetInRange).unwrap_or(0) != 0;
    let mut nearest = None;
    let mut range = 65;
    // If the current target is outside the bounded sample, preserve the shot.
    let mut keep = firing;
    // Rotate handle-ordered pages so a large enemy roster cannot hide
    // the same nearby threat on every tactics pass.
    let pages = world.en_len.div_ceil(32);
    let start = (frame / p().tactics_frames.max(3)) as usize % pages * 32;
    for e in &world.enemy_units()[start..(start + n).min(world.en_len)] {
        if firing && e.handle == mine {
            keep = health(&stats(e.ty), e.hp) <= shot(&stats(u.ty), &stats(e.ty));
        }
        if e.armed && e.hp > 0 && !e.cloaked {
            let d = dist2(e.cell, u.cell);
            if d < range {
                range = d;
                nearest = Some(e);
            }
        }
    }
    let Some(t) = nearest else { return false };
    if keep {
        target::counters().pull_kept += 1;
        exec.hold(u.handle, frame + 15);
        return true;
    }
    let away = target::away(u.cell, t.cell, target::PULL_CELLS);
    let (dx, dy) = (cx(away) - cx(u.cell), cy(away) - cy(u.cell));
    let Some(goal) = [0, 1, -1].into_iter().map(|k| cell_at(cx(away) - k * dy, cy(away) + k * dx))
        .find(|&c| {
            charge(crate::exec::COST_GET);
            get(Cell(c), Prop::Zone_Crusher).ok() == Some(i64::from(u.zone))
        }) else { return false };
    target::pull(u.handle, frame);
    exec.issue(u.handle, Command::Move, goal, frame, true);
    exec.hold(u.handle, frame + target::PULL_FRAMES);
    true
}

/// A unit that should go and repair: under `repair_pct`, on the ground.
pub fn needs_repair(u: &OwnUnit) -> bool {
    !u.air && u.hp > 0 && u.hp < p().repair_pct
}

/// Sends `u` to the depot (`Enter`: vehicles not refused lately,
/// `logic::repair_by_enter`), else home.
pub fn send_to_repair(world: &WorldView, u: &OwnUnit, exec: &mut Exec, frame: i32, refused: bool) {
    // ft/c-engage C-01 guardrail 2: a vehicle still in a war factory's
    // footprint or exit (3 cells of its cell) first drives clear of it:
    // an `Enter` there blocked the factory.
    if world.depot != 0 && u.category == Category::Vehicle as i8 {
        if let Some(f) = near_factory(world, u.cell) {
            crate::exec::meter().guard_hits[crate::exec::G_FACTORY_EXIT] += 1;
            let (dx, dy) = (cx(u.cell) - cx(f), cy(u.cell) - cy(f));
            let (dx, dy) = if dx == 0 && dy == 0 { (0, 1) } else { (dx, dy) };
            let n = dx.abs().max(dy.abs()).max(1);
            exec.issue(u.handle, Command::Move, cell_at(cx(f) + dx * 5 / n, cy(f) + dy * 5 / n), frame, false);
            return;
        }
    }
    if crate::logic::repair_by_enter(u.category, world.depot != 0, refused) {
        exec.issue(u.handle, Command::Enter, world.depot, frame, false);
    } else if world.home != 0 {
        exec.issue(u.handle, Command::Move, world.home, frame, false);
    }
}

/// The stage for a goal: `stage_distance` short of it toward `from`.
pub fn stage_for(goal: i64, from: i64) -> i64 {
    toward(goal, from, i64::from(p().stage_distance))
}

/// C-01 guardrail 2: the own vehicle factory whose footprint or exit
/// (3 cells of its cell) `cell` is in.
pub(crate) fn near_factory(world: &WorldView, cell: i64) -> Option<i64> {
    world.own_bld[..world.own_bld_len]
        .iter()
        .find(|b| crate::production::class(b.ty).role == crate::econ::B_WARFACTORY && dist2(b.cell, cell) <= 9)
        .map(|b| b.cell)
}

/// C-08: frames of a siege window, and the share of our estimated
/// damage the building must lose in it to be worth going on (below:
/// its repairs keep up, give it up).
const SIEGE_WINDOW: i32 = 450;
const SIEGE_MIN_NET_PCT: i64 = 10;

/// C-08: watches the sieged building's health. Over each window, our
/// estimated damage (members within weapon reach: shot / ROF) against
/// what it lost: the difference is its repair rate; a net loss under
/// `SIEGE_MIN_NET_PCT` of our damage gives it up (`sq.give_up`).
fn siege_watch(sq: &mut Squad, world: &WorldView, members: &[u16], siege: i64, frame: i32) {
    use crate::squad::target::{health, shot, stats};
    let Some(b) = world.enemy_buildings().iter().find(|b| b.handle == siege) else { return };
    let bs = stats(b.ty);
    let hp = health(&bs, b.hp);
    if sq.siege != siege {
        sq.siege = siege;
        sq.siege_hp = hp;
        sq.siege_since = frame;
        return;
    }
    let dt = frame - sq.siege_since;
    if dt < SIEGE_WINDOW {
        return;
    }
    // Our damage per window from members in reach (+1 cell).
    let mut ours = 0i64;
    for &i in members {
        let Some(u) = live(world, i) else { continue };
        let us = stats(u.ty);
        let r = i64::from(us.range10 / 10 + 1);
        if us.rof > 0 && dist2(u.cell, b.cell) <= (r + 1) * (r + 1) {
            ours += shot(&us, &bs) * i64::from(dt) / i64::from(us.rof);
        }
    }
    let lost = sq.siege_hp - hp;
    let c = crate::squad::target::counters();
    c.siege_checks += 1;
    let give_up = ours > 0 && lost * 100 < ours * SIEGE_MIN_NET_PCT;
    if give_up {
        c.siege_given_up += 1;
        sq.give_up = siege;
    }
    if c.siege_checks <= 20 {
        crate::util::Line::new()
            .text("SC siege f=")
            .num(i64::from(frame))
            .kv("bld", siege)
            .kv("hp", hp)
            .kv("ours", ours)
            .kv("lost", lost)
            .kv("repair", (ours - lost).max(0))
            .kv("give_up", i64::from(give_up))
            .log();
    }
    sq.siege_hp = hp;
    sq.siege_since = frame;
}
