//! M lane (FASTTRACK §4e "M 行军"): the march itself.
//!
//! M-01 (item 21, DESIGN §5.1.1): how each kind moves. Slow ground units
//! march in legs and regroup at each (`tactics::gather`); units that move
//! alone (fliers that are not aircraft, such as rocketeers) take one
//! Planning Mode path (commands 28-30) to where the squad gathers. Other
//! lanes use the same wrapper (`send`, `send_loop`) for transports, loops
//! and patrols (D-12, H-03, B-04).
//!
//! Planning Mode belongs to the whole house:
//! - a `PlanWaypoint` on a cell that already holds one of the house's
//!   nodes joins that node, and an append from one member of a shared tail
//!   moves the whole group (engine `planning_tests::
//!   appending_from_a_shared_tail_moves_the_whole_group`, U17 #6358);
//! - one `PlanCommit` starts every waiting path of the house.
//!
//! So each path's nodes stay off the nodes of the seat's other live paths
//! (ra#15 "各编队错开节点"), and the paths planned in a pass go out after
//! the pass's other orders, with one commit for all of them.
//!
//! M-02/M-03 keep their per-unit memory here too (`behind`).

use vera20k_sdk::prelude::*;

use crate::exec::{COST_GET, COST_ORDER, COST_STEP, charge};
use crate::util::{Line, cell_at, cx, cy, dist2, on_map_cell};

pub const NODES: usize = 16;
const UNITS: usize = 48;
const PATHS: usize = 12;
const SEATS: usize = 8;
/// A path not done this long after it went out is forgotten (its cells
/// free again).
const PATH_LIFE: i32 = 4500;
/// A unit within this many cells of the last node has arrived.
const ARRIVE_R: i64 = 6;
/// Planning Mode commands (RFC 0001 appendix 8.3).
const PLAN_WAYPOINT: i64 = 28;
const PLAN_COMMIT: i64 = 30;

#[derive(Clone, Copy)]
struct Path {
    key: u32,
    units: [i64; UNITS],
    n: u8,
    nodes: [i64; NODES],
    k: u8,
    /// The command at the last node (0 Move, 4 AttackMove, ...); the
    /// nodes before it are moves.
    last_cmd: u8,
    looped: bool,
    planned: i32,
    progress: crate::commit::Cursor,
    ready: bool,
    sent: bool,
    /// First frame all live units stood at the last node (0: not yet).
    arrived: i32,
}

const PATH_EMPTY: Path = Path {
    key: 0,
    units: [0; UNITS],
    n: 0,
    nodes: [0; NODES],
    k: 0,
    last_cmd: 0,
    looped: false,
    planned: 0,
    progress: crate::commit::Cursor::EMPTY,
    ready: false,
    sent: false,
    arrived: 0,
};

/// Counters for the status line (`SC march`).
#[derive(Clone, Copy)]
pub struct Stats {
    pub paths: i32,
    pub loops: i32,
    pub waypoints: i32,
    pub issue_refused: i32,
    pub commits: i32,
    /// `OrderRefused` at execution: PlanWaypoint, PlanConnect, PlanCommit.
    pub exec_refused: [i32; 3],
    /// Their reasons (`RefuseReason`, 0-10; 11 = other).
    pub reasons: [i32; 12],
    pub arrived: i32,
    pub staggered: i32,
    pub cleared: i32,
    pub expired: i32,
    /// M-02: stalls the watchdog broke, and how many of those moved on
    /// within its next window.
    pub stalls: i32,
    pub recovered: i32,
    /// M-03: stragglers handed to the reinforcements, waves sent out,
    /// units absorbed into the squad out there.
    pub stragglers: i32,
    pub waves: i32,
    pub absorbed: i32,
    /// M-04: routes searched.
    pub routes: i32,
    /// M-05: leash orders, and the most a unit got ahead of the anchor.
    pub leashed: i32,
    pub max_ahead: i32,
    /// M-06: layer lines logged.
    pub layer_logs: i32,
}

const STATS_EMPTY: Stats = Stats {
    paths: 0,
    loops: 0,
    waypoints: 0,
    issue_refused: 0,
    commits: 0,
    exec_refused: [0; 3],
    reasons: [0; 12],
    arrived: 0,
    staggered: 0,
    cleared: 0,
    expired: 0,
    stalls: 0,
    recovered: 0,
    stragglers: 0,
    waves: 0,
    absorbed: 0,
    routes: 0,
    leashed: 0,
    max_ahead: 0,
    layer_logs: 0,
};

/// M-03: since when a unit has been behind its squad (`behind`).
const BEHIND: usize = 64;

struct Seat {
    paths: [Path; PATHS],
    stats: Stats,
    behind: [(i64, i32); BEHIND],
}

const SEAT_EMPTY: Seat = Seat { paths: [PATH_EMPTY; PATHS], stats: STATS_EMPTY, behind: [(0, 0); BEHIND] };

static mut SEATS_STATE: [Seat; SEATS] = [SEAT_EMPTY; SEATS];
static mut CURRENT: usize = 0;

/// The seat whose tactics run now (set with `squad::reserve::set_seat`).
pub fn set_seat(s: usize) {
    // SAFETY: single-threaded module.
    unsafe { CURRENT = s.min(SEATS - 1) };
}

fn seat() -> &'static mut Seat {
    // SAFETY: single-threaded module.
    unsafe { &mut (*(&raw mut SEATS_STATE))[CURRENT] }
}

/// The seat set with `set_seat`.
pub fn current() -> usize {
    // SAFETY: single-threaded module.
    unsafe { CURRENT }
}

fn seat_of(s: usize) -> &'static mut Seat {
    // SAFETY: single-threaded module.
    unsafe { &mut (*(&raw mut SEATS_STATE))[s.min(SEATS - 1)] }
}

pub fn stats() -> &'static mut Stats {
    &mut seat().stats
}

fn live(p: &Path, now: i32) -> bool {
    p.key != 0 && p.arrived == 0 && now - p.planned < PATH_LIFE
}

/// Whether `handle` walks a live path of this seat (any other order to it
/// would end the path).
pub fn on_path(handle: i64, now: i32) -> bool {
    seat().paths.iter().any(|p| live(p, now) && p.units[..p.n as usize].contains(&handle))
}

/// Whether the path `key` is live, and the frame it arrived (0: not yet or
/// none).
pub fn state(key: u32, now: i32) -> (bool, i32) {
    match seat().paths.iter().find(|p| p.key == key) {
        Some(p) => (live(p, now), p.arrived),
        None => (false, 0),
    }
}

/// `cell`, or the nearest cell around it that no other live path of the
/// seat has a node on (`key`'s own nodes may repeat).
fn off_others(st: &mut Seat, key: u32, cell: i64, now: i32) -> i64 {
    const RING: [(i64, i64); 12] = [(1, 0), (0, 1), (-1, 0), (0, -1), (1, 1), (-1, 1), (1, -1), (-1, -1), (2, 0), (0, 2), (-2, 0), (0, -2)];
    let taken = |st: &Seat, c: i64| {
        st.paths.iter().any(|p| p.key != key && live(p, now) && p.nodes[..p.k as usize].contains(&c))
    };
    charge(COST_STEP * (PATHS * NODES) as i64);
    if !taken(st, cell) {
        return cell;
    }
    for (dx, dy) in RING {
        let c = cell_at(cx(cell) + dx, cy(cell) + dy);
        if !taken(st, c) {
            st.stats.staggered += 1;
            return c;
        }
    }
    cell
}

/// Plans a Planning Mode path for `units` through `nodes` (at most 16;
/// moves, then `last_cmd` at the last node), sent with the pass's other
/// paths by `flush`. A path already live under `key` for the same units
/// and last node is left alone. Returns false (and plans nothing) when
/// some unit still walks another path: the caller orders those units
/// something else this pass (which ends their path) and asks again.
pub fn send(key: u32, units: &[i64], nodes: &[i64], last_cmd: u8, now: i32) -> bool {
    plan(key, units, nodes, last_cmd, false, now)
}

/// As `send`, closing a loop back to the first node (at least 3 nodes;
/// the engine turns the loop's moves into attack moves when a unit can
/// attack-move, as a player's patrol).
#[allow(dead_code)]
pub fn send_loop(key: u32, units: &[i64], nodes: &[i64], now: i32) -> bool {
    plan(key, units, nodes, 0, nodes.len() >= 3, now)
}

/// Forgets the path `key` (its units keep walking until ordered).
#[allow(dead_code)]
pub fn forget(key: u32) {
    for p in seat().paths.iter_mut().filter(|p| p.key == key && (p.sent || p.progress.next == 0)) {
        *p = PATH_EMPTY;
    }
}

fn plan(key: u32, units: &[i64], nodes: &[i64], last_cmd: u8, looped: bool, now: i32) -> bool {
    let st = seat();
    if st.paths.iter().any(|p| !p.sent && p.progress.next != 0) { return false; }
    if units.is_empty() || nodes.is_empty() || key == 0 {
        return false;
    }
    charge(COST_STEP * (units.len() * PATHS) as i64);
    // Live or done: the same path again is nothing new.
    if let Some(p) = st.paths.iter().find(|p| p.key == key && (live(p, now) || p.arrived != 0)) {
        let same_end = p.k > 0 && dist2(p.nodes[p.k as usize - 1], nodes[nodes.len() - 1]) <= 4;
        if same_end && units.iter().all(|h| p.units[..p.n as usize].contains(h)) {
            return true;
        }
    }
    // Units still on a path (this key's old one or another's): it must
    // end first.
    let busy = st.paths.iter().any(|p| live(p, now) && units.iter().any(|h| p.units[..p.n as usize].contains(h)));
    if busy {
        for p in st.paths.iter_mut() {
            if live(p, now) && units.iter().any(|h| p.units[..p.n as usize].contains(h)) {
                *p = PATH_EMPTY;
            }
        }
        st.stats.cleared += 1;
        return false;
    }
    let slot = st
        .paths
        .iter()
        .position(|p| p.key == key)
        .or_else(|| st.paths.iter().position(|p| !live(p, now)))
        .unwrap_or_else(|| (0..PATHS).min_by_key(|&i| st.paths[i].planned).unwrap_or(0));
    let mut path = PATH_EMPTY;
    path.key = key;
    path.last_cmd = last_cmd;
    path.planned = now;
    for &h in units.iter().take(UNITS) {
        path.units[path.n as usize] = h;
        path.n += 1;
    }
    for &c in nodes.iter() {
        if path.k as usize == NODES || !on_map_cell(c) {
            continue;
        }
        let c = off_others(st, key, c, now);
        // A node on the previous one would join it (nothing to walk).
        if path.k > 0 && path.nodes[path.k as usize - 1] == c {
            continue;
        }
        path.nodes[path.k as usize] = c;
        path.k += 1;
    }
    path.looped = looped && path.k >= 3;
    if path.k == 0 {
        return false;
    }
    st.paths[slot] = path;
    true
}

/// Sends the paths planned this pass (after the pass's other orders, so a
/// later move does not end them) and one `PlanCommit` for all of them.
pub fn flush(s: usize, me: House, now: i32) -> bool {
    let st = seat_of(s);
    let mut any = false;
    for p in st.paths.iter_mut() {
        if p.key == 0 || p.sent {
            continue;
        }

        any = true;
        if p.ready { continue; }
        let mut units = [Techno(0); UNITS];
        for (k, &h) in p.units[..p.n as usize].iter().enumerate() {
            units[k] = Techno(h);
        }
        let units = &units[..p.n as usize];
        for k in p.progress.next..p.k as usize {
            let cmd = if k + 1 == p.k as usize && !p.looped { i64::from(p.last_cmd) } else { 0 };
            let order = Order::new(Command::PlanWaypoint, p.nodes[k], cmd, units);
            charge(COST_ORDER + COST_STEP * units.len() as i64);
            if !p.progress.take(crate::commit::send(me, &order).is_ok()) {
                st.stats.issue_refused += 1;
                return false;
            }
            st.stats.waypoints += 1;
        }
        if p.looped {
            let order = Order::new(Command::PlanConnect, p.nodes[0], 0, units);
            charge(COST_ORDER);
            if crate::commit::send(me, &order).is_err() {
                st.stats.issue_refused += 1;
                return false;
            }
            st.stats.loops += 1;
        }
        p.ready = true;
        st.stats.paths += 1;
        if st.stats.paths <= 24 {
            let mut line = Line::new();
            line
                .text("SC march path f=")
                .num(i64::from(now))
                .kv("key", i64::from(p.key))
                .kv("units", i64::from(p.n))
                .kv("nodes", i64::from(p.k))
                .kv("cmd", i64::from(p.last_cmd))
                .kv("loop", i64::from(p.looped))
                .text(" via");
            for &c in &p.nodes[..p.k as usize] {
                line.text(" ").cell(c);
            }
            line.log();
        }
    }
    if any {
        charge(COST_ORDER);
        if crate::commit::send(me, &Order::new(Command::PlanCommit, 0, 0, &[])).is_err() {
            st.stats.issue_refused += 1;
            return false;
        }
        for p in &mut st.paths { if p.ready { p.sent = true; } }
        st.stats.commits += 1;
    }
    true
}

/// Marks the paths whose live units all stand at the last node (each
/// tactics pass) and forgets old ones.
pub fn track(now: i32) {
    if now % 600 < 15 {
        status(current(), now);
    }
    let st = seat();
    for p in st.paths.iter_mut() {
        if p.key == 0 || !p.sent || p.arrived != 0 {
            continue;
        }
        if now - p.planned >= PATH_LIFE {
            st.stats.expired += 1;
            *p = PATH_EMPTY;
            continue;
        }
        if p.looped {
            continue;
        }
        let end = p.nodes[p.k as usize - 1];
        let mut alive = 0;
        let mut there = 0;
        for &h in &p.units[..p.n as usize] {
            charge(COST_GET);
            let Ok(c) = vera20k_sdk::get(Techno(h), Prop::Cell) else { continue };
            if !on_map_cell(c) {
                continue;
            }
            alive += 1;
            if dist2(c, end) <= ARRIVE_R * ARRIVE_R {
                there += 1;
            }
        }
        if alive == 0 || there == alive {
            p.arrived = now.max(1);
            st.stats.arrived += 1;
            if st.stats.arrived <= 24 {
                Line::new()
                    .text("SC march arrive f=")
                    .num(i64::from(now))
                    .kv("key", i64::from(p.key))
                    .kv("units", alive)
                    .kv("frames", i64::from(now - p.planned))
                    .log();
            }
        }
    }
}

/// `OrderRefused` for a Planning Mode command (lib.rs `on_refused`).
pub fn on_refused(s: usize, command: i64, reason: i64) {
    let st = seat_of(s);
    let k = (command - PLAN_WAYPOINT).clamp(0, 2) as usize;
    st.stats.exec_refused[k] += 1;
    st.stats.reasons[reason.clamp(0, 11) as usize] += 1;
}

/// Whether `command` is one of the Planning Mode commands (28-30).
pub fn is_plan(command: i64) -> bool {
    (PLAN_WAYPOINT..=PLAN_COMMIT).contains(&command)
}

/// M-03: how long `handle` has been behind (`now` when it fell behind this
/// pass); `false` forgets it.
pub fn behind_since(handle: i64, behind: bool, now: i32) -> i32 {
    let st = seat();
    let at = st.behind.iter().position(|e| e.0 == handle);
    if !behind {
        if let Some(i) = at {
            st.behind[i] = (0, 0);
        }
        return now;
    }
    if let Some(i) = at {
        return st.behind[i].1;
    }
    if let Some(i) = st.behind.iter().position(|e| e.0 == 0) {
        st.behind[i] = (handle, now);
    }
    now
}

const JJ: usize = 64;
static mut TYPE_BITS: [(i64, u8); JJ] = [(0, 0); JJ];
const B_JUMPJET: u8 = 1;
const B_TRANSPORT: u8 = 2;

/// Rules bits of type `ty` the march reads (cached): `JumpJet=yes`, and
/// `Passengers=` > 0 (a transport).
fn type_bits(ty: i64) -> u8 {
    // SAFETY: single-threaded module.
    let cache = unsafe { &mut *(&raw mut TYPE_BITS) };
    let start = (ty as u64 as usize).wrapping_mul(2654435761) % JJ;
    for k in 0..4 {
        let at = (start + k) % JJ;
        if cache[at].0 == ty {
            return cache[at].1;
        }
    }
    let mut name = [0u8; 32];
    charge(COST_GET * 3);
    let mut bits = 0;
    if let Ok(n) = vera20k_sdk::name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut name) {
        let mut v = [0u8; 16];
        if vera20k_sdk::Rules::get(n, "JumpJet", &mut v).ok().and_then(|t| crate::logic::ini_bool(t.split(';').next().unwrap_or(""))) == Some(true) {
            bits |= B_JUMPJET;
        }
        let mut v = [0u8; 16];
        if vera20k_sdk::Rules::get(n, "Passengers", &mut v).ok().and_then(|t| t.split(';').next().unwrap_or("").trim().parse::<i32>().ok()).unwrap_or(0) > 0 {
            bits |= B_TRANSPORT;
        }
    }
    let at = (0..4).map(|k| (start + k) % JJ).find(|&at| cache[at].0 == 0).unwrap_or(start);
    cache[at] = (ty, bits);
    bits
}

/// M-01: whether type `ty` moves alone on a path: `JumpJet=yes` (rocketeers;
/// retail does not mark them `ConsideredAircraft`, so perception counts
/// them as ground units).
pub fn moves_alone(ty: i64) -> bool {
    type_bits(ty) & B_JUMPJET != 0
}

/// M-06 (§5.1 step 3) layers: the screen in front, the main line, the
/// long-range and anti-air units behind, transports last.
pub const L_SCREEN: usize = 0;
pub const L_MAIN: usize = 1;
pub const L_REAR: usize = 2;
pub const L_TRANSPORT: usize = 3;
/// Cells each layer stands ahead of (+) or behind (-) the leg point.
pub const LAYER_OFFSET: [i64; 4] = [3, 0, -3, -5];

/// M-06: the layer of a unit of type `ty` (`hits`, `speed`, `vehicle`)
/// in a squad whose median `Speed=` is `median`.
pub fn layer(ty: i64, hits: u8, speed: i32, vehicle: bool, median: i32) -> usize {
    let k = super::kinds::kind(ty);
    // Anti-air first: the flak track carries 5 but marches as anti-air.
    if k.is(super::kinds::R_ARTY) || hits == crate::logic::HIT_AIR {
        L_REAR
    } else if type_bits(ty) & B_TRANSPORT != 0 && !k.is(super::kinds::R_IFV) {
        L_TRANSPORT
    } else if vehicle && speed * 10 >= median * 13 {
        L_SCREEN
    } else {
        L_MAIN
    }
}

/// The status line (`SC march`), with the log lines only.
pub fn status(s: usize, frame: i32) {
    if cfg!(feature = "play") {
        return;
    }
    let st = &seat_of(s).stats;
    if st.paths == 0 && st.stalls == 0 && st.stragglers == 0 && st.waves == 0 && st.routes == 0 {
        return;
    }
    let mut line = Line::new();
    line
        .text("SC march f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("paths", i64::from(st.paths))
        .kv("loops", i64::from(st.loops))
        .kv("wps", i64::from(st.waypoints))
        .kv("issue_rf", i64::from(st.issue_refused))
        .kv("commits", i64::from(st.commits))
        .kv("rf_wp", i64::from(st.exec_refused[0]))
        .kv("rf_conn", i64::from(st.exec_refused[1]))
        .kv("rf_commit", i64::from(st.exec_refused[2]))
        .kv("arrived", i64::from(st.arrived))
        .kv("stagger", i64::from(st.staggered))
        .kv("cleared", i64::from(st.cleared))
        .kv("expired", i64::from(st.expired))
        .kv("stalls", i64::from(st.stalls))
        .kv("recovered", i64::from(st.recovered))
        .kv("stragglers", i64::from(st.stragglers))
        .kv("waves", i64::from(st.waves))
        .kv("absorbed", i64::from(st.absorbed))
        .kv("routes", i64::from(st.routes))
        .kv("leashed", i64::from(st.leashed))
        .kv("max_ahead", i64::from(st.max_ahead))
        .text(" why=");
    for (k, &n) in st.reasons.iter().enumerate() {
        if n > 0 {
            line.num(k as i64).text(":").num(i64::from(n)).text(",");
        }
    }
    line.log();
}

// ------------------------------------------------------------------ M-04

/// M-04 (§6-13): the ground route of a march, an A* over the danger map's
/// blocks (`logic::DB` cells; the squad lane's ground fire map, until the
/// air lane's shared Field lands): a block costs its length plus the
/// enemy fire reaching it; a block none of whose sample cells is in the
/// home zone is closed (water, cliffs). Searched over several tactics
/// passes (`ROUTE_STEPS` expansions each), one search at a time.
use super::logic::{DB, DW, Danger};

const NB: usize = DW * DW;
const HEAP: usize = 8192;
/// Expansions per call (~60 operations each, a zone read on first sight).
const ROUTE_STEPS: usize = 700;
/// ft/ops-fix: a call also stops expanding (and goes on next tactics pass)
/// past `ROUTE_OPS` operations of its own or when fewer than
/// `ROUTE_KEEP_OPS` are left in the frame (the engine's count,
/// `budget_left`; the rest of the tactics pass needs about that much).
/// Fair smoke, Arabian Oasis: 34 expansions took 124,000 operations (the
/// zone reads of each new block, the danger reads of 8 neighbours each) on
/// top of a ~350,000 tactics pass, which went over the frame's 500,000 at
/// frame 28179.
const ROUTE_OPS: i32 = 60_000;
const ROUTE_KEEP_OPS: i32 = 300_000;
/// Fire (value) worth one block of detour.
const FIRE_PER_BLOCK: i64 = 400;
/// Blocks this close to the end carry no fire cost (the squad goes there
/// anyway; for a defense target that fire is the target's).
const END_FREE: i64 = 2;

struct Search {
    seat: usize,
    key: u32,
    from: usize,
    to: usize,
    zone: i32,
    active: bool,
    done: bool,
    found: bool,
    last: i32,
    started: i32,
    expansions: i32,
    passes: i32,
    g: [i32; NB],
    parent: [u16; NB],
    /// Bit 0 seen (g valid), 1 closed, 2 zone read, 3 passable.
    flags: [u8; NB],
    heap: [(i32, u16); HEAP],
    heap_n: usize,
}

static mut SEARCH: Search = Search {
    seat: 0,
    key: 0,
    from: 0,
    to: 0,
    zone: 0,
    active: false,
    done: false,
    found: false,
    last: 0,
    started: 0,
    expansions: 0,
    passes: 0,
    g: [0; NB],
    parent: [0; NB],
    flags: [0; NB],
    heap: [(0, 0); HEAP],
    heap_n: 0,
};

fn block(x: i64, y: i64) -> usize {
    let bx = (x / DB).clamp(0, DW as i64 - 1) as usize;
    let by = (y / DB).clamp(0, DW as i64 - 1) as usize;
    by * DW + bx
}

fn block_xy(b: usize) -> (i64, i64) {
    ((b % DW) as i64 * DB + DB / 2, (b / DW) as i64 * DB + DB / 2)
}

fn heap_push(s: &mut Search, f: i32, b: u16) {
    if s.heap_n == HEAP {
        return;
    }
    let mut i = s.heap_n;
    s.heap[i] = (f, b);
    s.heap_n += 1;
    while i > 0 {
        let up = (i - 1) / 2;
        if s.heap[up].0 <= s.heap[i].0 {
            break;
        }
        s.heap.swap(up, i);
        i = up;
    }
}

fn heap_pop(s: &mut Search) -> Option<(i32, u16)> {
    if s.heap_n == 0 {
        return None;
    }
    let top = s.heap[0];
    s.heap_n -= 1;
    s.heap[0] = s.heap[s.heap_n];
    let mut i = 0;
    loop {
        let (l, r) = (2 * i + 1, 2 * i + 2);
        let mut m = i;
        if l < s.heap_n && s.heap[l].0 < s.heap[m].0 {
            m = l;
        }
        if r < s.heap_n && s.heap[r].0 < s.heap[m].0 {
            m = r;
        }
        if m == i {
            break;
        }
        s.heap.swap(m, i);
        i = m;
    }
    Some(top)
}

// Repairs have no event. Remember which sample passed per seat, but
// validate it in each new search. A changed zone can invalidate a block
// far from the bridge. Each byte stores the pass bit (8, as in flags)
// and a witness (0 centre, 4..7 corner). Never trust a stale negative.
static mut SAMPLES: [[u8; NB]; SEATS] = [[0; NB]; SEATS];

#[inline(always)]
fn passable(s: &mut Search, b: usize) -> bool {
    if s.flags[b] & 4 == 0 {
        let (x, y) = ((b % DW) as i64 * DB, (b / DW) as i64 * DB);
        // SAFETY: one search at a time, no references escape.
        let sample = unsafe { &mut (*(&raw mut SAMPLES))[s.seat.min(SEATS - 1)][b] };
        let matches = |dx, dy| {
            charge(COST_GET);
            vera20k_sdk::get(Cell(cell_at(x + dx, y + dy)), Prop::Zone_Crusher).unwrap_or(-1) as i32 == s.zone
        };
        let mut pass = s.zone < 0;
        if !pass {
            let first = *sample & 7;
            if first != 0 {
                pass = matches(i64::from(first & 1) * 3, i64::from((first >> 1) & 1) * 3);
            }
            if !pass {
                pass = matches(2, 2);
                *sample = if pass { 8 } else { 0 };
                if !pass {
                    for k in 4u8..8 {
                        if k != first && matches(i64::from(k & 1) * 3, i64::from((k >> 1) & 1) * 3) {
                            *sample = 8 | k;
                            pass = true;
                            break;
                        }
                    }
                }
            }
        }
        s.flags[b] |= if pass { 12 } else { 4 };
    }
    s.flags[b] & 8 != 0
}

fn octile(a: usize, b: usize) -> i32 {
    let (ax, ay) = ((a % DW) as i32, (a / DW) as i32);
    let (bx, by) = ((b % DW) as i32, (b / DW) as i32);
    let (dx, dy) = ((ax - bx).abs(), (ay - by).abs());
    10 * dx.max(dy) + 4 * dx.min(dy)
}

/// The route result: up to `NODES` cells from `from` (excluded) to `to`
/// (included), one every `leg` cells or so, and the fire met along it and
/// along the straight way.
pub struct Route {
    pub nodes: [i64; NODES],
    pub k: usize,
    pub fire: i64,
    pub straight: i64,
    pub expansions: i32,
    pub passes: i32,
}

/// Steps the route search of `key` from `from` to `to` in `zone` (starting
/// it if needed). `None` while it runs; then the route (straight when no
/// way was found).
pub fn route(s: usize, key: u32, d: &Danger, from: i64, to: i64, zone: i32, leg: i64, now: i32) -> Option<Route> {
    // SAFETY: single-threaded module; one search at a time.
    let st = unsafe { &mut *(&raw mut SEARCH) };
    let (fb, tb) = (block(cx(from), cy(from)), block(cx(to), cy(to)));
    let mine = st.seat == s && st.key == key && st.from == fb && st.to == tb;
    if !mine {
        if st.active && !st.done && now - st.last < 300 {
            return None;
        }
        st.seat = s;
        st.key = key;
        st.from = fb;
        st.to = tb;
        st.zone = zone;
        st.active = true;
        st.done = false;
        st.found = false;
        st.started = now;
        st.expansions = 0;
        st.passes = 0;
        st.flags.fill(0);
        st.heap_n = 0;
        st.g[fb] = 0;
        st.flags[fb] = 1 | 4 | 8;
        heap_push(st, octile(fb, tb), fb as u16);
        charge(COST_STEP * (NB / 16) as i64);
    }
    st.last = now;
    if !st.done {
        st.passes += 1;
        let mut steps = 0;
        let left = vera20k_sdk::budget_left();
        while steps < ROUTE_STEPS {
            if steps > 0 && steps % 4 == 0 {
                let now = vera20k_sdk::budget_left();
                if left - now > ROUTE_OPS || now < ROUTE_KEEP_OPS {
                    break;
                }
            }
            let Some((_, b)) = heap_pop(st) else {
                st.done = true;
                break;
            };
            let b = b as usize;
            if st.flags[b] & 2 != 0 {
                continue;
            }
            st.flags[b] |= 2;
            steps += 1;
            if b == tb {
                st.done = true;
                st.found = true;
                break;
            }
            let (bx, by) = ((b % DW) as i64, (b / DW) as i64);
            for (dx, dy) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)] {
                let (nx, ny) = (bx + dx, by + dy);
                if nx < 0 || ny < 0 || nx >= DW as i64 || ny >= DW as i64 {
                    continue;
                }
                let n = (ny * DW as i64 + nx) as usize;
                if st.flags[n] & 2 != 0 || (n != tb && !passable(st, n)) {
                    continue;
                }
                let (cxn, cyn) = block_xy(n);
                let near_end = octile(n, tb) <= 10 * END_FREE as i32;
                let fire = if near_end { 0 } else { d.total(cxn, cyn) };
                let step = if dx != 0 && dy != 0 { 14 } else { 10 };
                let g = st.g[b] + step + (fire * 10 / FIRE_PER_BLOCK).min(400) as i32;
                if st.flags[n] & 1 == 0 || g < st.g[n] {
                    st.g[n] = g;
                    st.parent[n] = b as u16;
                    st.flags[n] |= 1;
                    heap_push(st, g + octile(n, tb), n as u16);
                }
            }
            charge(COST_STEP * 40);
        }
        st.expansions += steps as i32;
        if !st.done {
            return None;
        }
    }
    // Walk back, then keep a node every `leg` cells (more apart when the
    // way is longer than NODES legs).
    let mut chain = [0u16; 512];
    let mut n = 0;
    if st.found {
        let mut b = tb;
        while b != fb && n < chain.len() {
            chain[n] = b as u16;
            n += 1;
            b = st.parent[b] as usize;
        }
    }
    let mut r = Route { nodes: [0; NODES], k: 0, fire: 0, straight: 0, expansions: st.expansions, passes: st.passes };
    r.straight = d.along((cx(from), cy(from)), (cx(to), cy(to)));
    if n == 0 || n == chain.len() {
        r.nodes[0] = to;
        r.k = 1;
        r.fire = r.straight;
        return Some(r);
    }
    let blocks_per = ((leg / DB).max(1) as usize).max(n.div_ceil(NODES - 1));
    let mut prev = (cx(from), cy(from));
    let mut since = 0;
    for i in (0..n).rev() {
        since += 1;
        let b = chain[i] as usize;
        if i == 0 {
            break;
        }
        if since >= blocks_per && r.k < NODES - 1 {
            let (x, y) = block_xy(b);
            r.nodes[r.k] = cell_at(x, y);
            r.k += 1;
            r.fire += d.along(prev, (x, y));
            prev = (x, y);
            since = 0;
        }
    }
    r.nodes[r.k] = to;
    r.k += 1;
    r.fire += d.along(prev, (cx(to), cy(to)));
    charge(COST_STEP * 4 * n as i64);
    Some(r)
}
