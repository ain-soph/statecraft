//! ft/d3-anticipate (FASTTRACK D lane, round 3; user 12-19: "守家来回拉扯
//! 为什么？全图视野……难道非要到对方已经到家门口了再准备回援吗？"):
//! read incoming attacks off the full map and set the guard up at the
//! entrance they will come through, beside the defenses there, before
//! they arrive.
//!
//! - The ground graph (`Field`): a window of `2 * HALF` cells around the
//!   base, one node per `STEP` x `STEP` block, a node passable when the
//!   block is in the base's `Zone_Crusher` zone (bridges and chokes are
//!   whatever the zones make them), surveyed a few hundred cells a think.
//!   A breadth-first pass from every building of ours (expansions too)
//!   gives each node its path distance to our nearest building, split
//!   over frames and redone when the buildings change.
//! - Tracks: each enemy ground cluster of perception (`world.clusters`) is
//!   matched to a track of the previous think. A track is *incoming* when
//!   its path distance to our buildings shrinks at `IN_RATE` or more two
//!   thinks running and it would reach the entrance within `HORIZON`
//!   frames; it stops being one when the closing rate falls under
//!   `OUT_RATE` three thinks running (it stopped, wanders, turns away) or
//!   it backs off `BACK_CELLS` from the closest it came. Clusters that
//!   wander in the middle, go elsewhere or guard their harvesters never
//!   become incoming (harvesters are not in the clusters at all).
//! - Entrance: the track's path down the distance field (bridges and
//!   chokes on the way are where the path goes) until the first cell
//!   inside our defenses' cover (`COVER_CELLS` of a ground defense, or
//!   next to a building); the stand is three cells behind the defense
//!   nearest that entrance, on the base side. When the guard cannot be
//!   there `ARRIVE_MARGIN` frames before the enemy, it stands instead by
//!   the defense next to the construction yard or factory at the end of
//!   that path, and does not go out.
//! - Fronts: the strongest incoming group (value, urgency, what it heads
//!   for) is front 0, the home guard's post; a second group with a stand
//!   `SPLIT_CELLS` away and at least `SPLIT_PCT` of front 0's score gets
//!   front 1, the second front operation (`OP_FRONT`), with the home
//!   guard's units split by the two scores. A front holds `HOLD_MIN`
//!   frames, is replaced only by a group `SWITCH_PCT` stronger, follows a
//!   reroute (entrance moved `REROUTE_CELLS`), and after its group is gone
//!   stays `LINGER` frames before the guard goes back to its default post.
//! - Counter window: an incoming track that reached our cover, lost half
//!   its peak value and is backing off is *repelled*: `Strategy.repel_*`
//!   is set and the E lane's strike (`strike.rs`) may open its counter
//!   window; this module does not chase.
//! - The strategy's threat (`Strategy::assess`) counts a cluster outside
//!   the base only while its track is incoming.

use super::{OP_FRONT, OP_HOME, Ops};
use crate::exec::{COST_GET, COST_STEP, charge};
use crate::perception::{MAX_CLUSTERS, WorldView};
use crate::strategy::Strategy;
use crate::tactics::M_IDLE;
use crate::util::{F_FACTORY, F_YARD, Line, cell_at, cx, cy, dist, dist2, toward};
use vera20k_sdk::get;
use vera20k_sdk::prelude::*;

// ------------------------------------------------------------- constants

/// Window half size and node size, cells.
const HALF: i64 = 64;
const STEP: i64 = 2;
const N: usize = (2 * HALF / STEP + 1) as usize;
const NODES: usize = N * N;
/// Nodes surveyed per think (two reads each), nodes popped per BFS call.
const SURVEY_PER_CALL: usize = 220;
const BFS_PER_CALL: usize = 1400;
/// Survey and BFS use at most this much of the engine's own count per
/// frame (operations: one per wasm instruction, 1,000,000 a call plus the
/// seat's) and stop when less than `KEEP_OPS` would be left.
/// ft/ops-bound: 60,000 a call (was 200,000: phase 12 took 243,000-267,000
/// operations whatever the map; a field now takes about three times the
/// thinks to build).
const FIELD_OPS: i32 = 60_000;
const KEEP_OPS: i32 = 250_000;
static mut FLOOR: i32 = KEEP_OPS;

fn spent() -> bool {
    // SAFETY: single-threaded module.
    vera20k_sdk::budget_left() < unsafe { FLOOR }
}
/// The survey is redone this often (bridges fall and get mended).
const RESURVEY: i32 = 4500;
/// The distance field is redone at most this often when the buildings
/// change.
const REFIELD: i32 = 300;

/// Our defenses' cover (as `home_defense::COVER_CELLS`).
const COVER_CELLS: i64 = 9;
/// Smallest ground value of a cluster worth a track.
const MIN_VALUE: i64 = 600;
/// Closing rates, tenths of a cell per 100 frames.
const IN_RATE: i64 = 25;
const OUT_RATE: i64 = 10;
/// Thinks in a row to turn incoming / to stop being incoming.
const IN_STREAK: u8 = 2;
const OUT_STREAK: u8 = 3;
/// Backing off this far from the closest it came ends incoming.
const BACK_CELLS: i64 = 6;
/// Incoming only when the entrance is this close in time.
const HORIZON: i64 = 2400;
/// The guard must be at the stand this long before the enemy.
const ARRIVE_MARGIN: i64 = 90;
/// Track matching: a cluster this far (plus its travel) from a track's
/// last cell is the same group.
const MATCH_CELLS: i64 = 10;
/// A track not seen this long is dropped.
const TRACK_TTL: i32 = 90;
/// Fronts: hold, switch, split, linger, reroute.
const HOLD_MIN: i32 = 300;
const SWITCH_PCT: i64 = 130;
const SPLIT_PCT: i64 = 25;
const SPLIT_CELLS: i64 = 12;
const LINGER: i32 = 240;
const REROUTE_CELLS: i64 = 8;
/// Ready: this share of a front's ground value within `READY_CELLS`.
const READY_PCT: i64 = 60;
const READY_CELLS: i64 = 8;
/// Repelled: at most this share of the peak left.
const REPEL_PCT: i64 = 50;
/// Log lines per seat (events), at most.
const LOG_MOST: i32 = 120;
/// Decision-log candidate lines: every this many frames, at most this many.
const CAND_EVERY: i32 = 150;
const CAND_MOST: i32 = 600;

const MAX_SEATS: usize = 8;
const MAX_TRK: usize = 16;
const MAX_PATH: usize = 160;

// ------------------------------------------------------------- the field

struct Field {
    /// Window origin (cell x, y of node 0, 0), its centre and zone.
    ox: i64,
    oy: i64,
    center: i64,
    zone: i32,
    pass: [u64; NODES.div_ceil(64)],
    survey_at: usize,
    surveyed: bool,
    survey_done: i32,
    /// Path distance in nodes plus one (0: not reached), live and in work.
    dist: [u16; NODES],
    work: [u16; NODES],
    queue: [u16; NODES],
    qh: usize,
    qt: usize,
    /// A BFS in work; the live field is valid; its buildings' key; when.
    busy: bool,
    ready: bool,
    key: i64,
    built_at: i32,
    builds: i32,
    /// ft/ops-fix: each node's next node down the live field (node + 1;
    /// 0: not worked out yet), valid for the live field of build `next_of`.
    /// `descend` reads the same neighbour as before, once per node and
    /// field instead of once per path (routes took ~30,000 operations each,
    /// 300,000 a think on Arabian Oasis).
    next: [u16; NODES],
    next_of: i32,
}

impl Field {
    const EMPTY: Self = Self {
        ox: 0,
        oy: 0,
        center: 0,
        // Set with the window (`survey`); 0 keeps `STATES` all zero.
        zone: 0,
        pass: [0; NODES.div_ceil(64)],
        survey_at: 0,
        surveyed: false,
        survey_done: 0,
        dist: [0; NODES],
        work: [0; NODES],
        queue: [0; NODES],
        qh: 0,
        qt: 0,
        busy: false,
        ready: false,
        key: 0,
        built_at: 0,
        builds: 0,
        next: [0; NODES],
        next_of: 0,
    };

    fn passable(&self, n: usize) -> bool {
        self.pass[n / 64] & (1 << (n % 64)) != 0
    }

    fn node_of(&self, cell: i64) -> Option<usize> {
        let (i, j) = ((cx(cell) - self.ox + STEP / 2) / STEP, (cy(cell) - self.oy + STEP / 2) / STEP);
        if i < 0 || j < 0 || i >= N as i64 || j >= N as i64 {
            return None;
        }
        Some(j as usize * N + i as usize)
    }

    fn cell_of(&self, n: usize) -> i64 {
        cell_at(self.ox + (n % N) as i64 * STEP, self.oy + (n / N) as i64 * STEP)
    }

    /// One survey pass; true when the survey is complete. A new survey
    /// starts on a `start` call only (ft/ops-bound: the think's phase 12).
    fn survey(&mut self, world: &WorldView, frame: i32, start: bool) -> bool {
        if start && (self.center == 0 || (self.surveyed && frame - self.survey_done >= RESURVEY && !self.busy)) {
            if self.center == 0 {
                self.center = world.home;
                self.ox = cx(world.home) - HALF;
                self.oy = cy(world.home) - HALF;
            }
            self.zone = world.home_zone;
            self.survey_at = 0;
            self.surveyed = false;
        }
        if self.surveyed {
            return true;
        }
        let mut end = (self.survey_at + SURVEY_PER_CALL).min(NODES);
        for n in self.survey_at..end {
            // The engine's own count: stop well inside the frame's budget.
            if n % 16 == 0 && n > self.survey_at && spent() {
                end = n;
                break;
            }
            let (x, y) = (self.ox + (n % N) as i64 * STEP, self.oy + (n / N) as i64 * STEP);
            let mut ok = false;
            if x >= 1 && y >= 1 {
                for (dx, dy) in [(0, 0), (1, 1)] {
                    if get(Cell(cell_at(x + dx, y + dy)), Prop::Zone_Crusher).unwrap_or(-1) as i32 == self.zone {
                        ok = true;
                        break;
                    }
                }
            }
            if ok {
                self.pass[n / 64] |= 1 << (n % 64);
            } else {
                self.pass[n / 64] &= !(1 << (n % 64));
            }
        }
        charge(COST_GET * 2 * (end - self.survey_at) as i64);
        self.survey_at = end;
        if end >= NODES {
            self.surveyed = true;
            self.survey_done = frame;
            // A new survey: redo the field.
            self.key = 0;
        }
        self.surveyed
    }

    /// One BFS step: starts a pass when the buildings changed (at most
    /// every `REFIELD` frames; on a `start` call, or right after a new
    /// survey), else continues the one in work.
    fn bfs(&mut self, world: &WorldView, frame: i32, start: bool) {
        if !self.busy {
            if !start && self.key != 0 {
                return;
            }
            let mut key = 0i64;
            for b in &world.own_bld[..world.own_bld_len] {
                key = key.wrapping_mul(31).wrapping_add(b.cell);
            }
            if key == self.key || (self.ready && frame - self.built_at < REFIELD) {
                return;
            }
            self.key = key;
            self.work = [0; NODES];
            self.qh = 0;
            self.qt = 0;
            for b in &world.own_bld[..world.own_bld_len] {
                if b.hp <= 0 {
                    continue;
                }
                if let Some(n) = self.node_of(b.cell) {
                    if self.work[n] == 0 {
                        self.work[n] = 1;
                        self.queue[self.qt] = n as u16;
                        self.qt += 1;
                    }
                }
            }
            self.busy = self.qt > 0;
            charge(COST_STEP * (NODES / 8 + world.own_bld_len) as i64);
            return;
        }
        let mut popped = 0;
        while self.qh < self.qt && popped < BFS_PER_CALL {
            if popped % 32 == 31 && spent() {
                break;
            }
            let n = self.queue[self.qh] as usize;
            self.qh += 1;
            popped += 1;
            let d = self.work[n];
            let (i, j) = ((n % N) as i64, (n / N) as i64);
            for (di, dj) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)] {
                let (a, b) = (i + di, j + dj);
                if a < 0 || b < 0 || a >= N as i64 || b >= N as i64 {
                    continue;
                }
                let m = b as usize * N + a as usize;
                if self.work[m] != 0 || !self.passable(m) {
                    continue;
                }
                // No corner cutting: both sides of a diagonal step.
                if di != 0 && dj != 0 && !(self.passable(j as usize * N + a as usize) && self.passable(b as usize * N + i as usize)) {
                    continue;
                }
                self.work[m] = d + 1;
                self.queue[self.qt] = m as u16;
                self.qt += 1;
            }
        }
        charge(COST_STEP * 10 * popped as i64);
        if self.qh >= self.qt {
            self.dist = self.work;
            self.busy = false;
            self.ready = true;
            self.built_at = frame;
            self.builds += 1;
        }
    }

    /// Distance value of node `n` (0: unreached).
    fn d(&self, n: usize) -> u16 {
        self.dist[n]
    }

    /// The reached node nearest `cell` (within two nodes) and the extra
    /// cells to it.
    fn near_node(&self, cell: i64) -> Option<(usize, i64)> {
        let n = self.node_of(cell)?;
        if self.d(n) != 0 {
            return Some((n, 0));
        }
        let (i, j) = ((n % N) as i64, (n / N) as i64);
        let mut best: Option<(usize, i64)> = None;
        for r in 1..=2i64 {
            for dj in -r..=r {
                for di in -r..=r {
                    if di.abs() != r && dj.abs() != r {
                        continue;
                    }
                    let (a, b) = (i + di, j + dj);
                    if a < 0 || b < 0 || a >= N as i64 || b >= N as i64 {
                        continue;
                    }
                    let m = b as usize * N + a as usize;
                    if self.d(m) != 0 && best.is_none_or(|x| self.d(m) < self.d(x.0)) {
                        best = Some((m, r * STEP));
                    }
                }
            }
            if best.is_some() {
                break;
            }
        }
        best
    }

    /// Path distance of `cell` to our nearest building, cells, and the
    /// node the path starts at (`None` when no path is known).
    fn fd(&self, cell: i64) -> Option<(i64, usize)> {
        if !self.ready {
            return None;
        }
        if let Some((n, extra)) = self.near_node(cell) {
            return Some((i64::from(self.d(n) - 1) * STEP + extra, n));
        }
        // Outside the window: straight to the window's edge toward the
        // centre, then the field.
        let d = dist(cell, self.center);
        if d <= HALF - STEP {
            return None;
        }
        let entry = toward(self.center, cell, HALF - STEP);
        let (n, extra) = self.near_node(entry)?;
        Some((i64::from(self.d(n) - 1) * STEP + extra + dist(cell, entry), n))
    }

    /// The path down the field from node `n` (at most `MAX_PATH` nodes).
    fn descend(&mut self, n: usize, out: &mut [u16; MAX_PATH]) -> usize {
        if self.next_of != self.builds {
            self.next.fill(0);
            self.next_of = self.builds;
        }
        let mut at = n;
        let mut k = 0;
        while k < MAX_PATH {
            out[k] = at as u16;
            k += 1;
            let d = self.d(at);
            if d <= 1 {
                break;
            }
            let next = match self.next[at] {
                0 => {
                    let (i, j) = ((at % N) as i64, (at / N) as i64);
                    let mut best = (d, at);
                    for (di, dj) in [(1i64, 0i64), (-1, 0), (0, 1), (0, -1), (1, 1), (1, -1), (-1, 1), (-1, -1)] {
                        let (a, b) = (i + di, j + dj);
                        if a < 0 || b < 0 || a >= N as i64 || b >= N as i64 {
                            continue;
                        }
                        let m = b as usize * N + a as usize;
                        let dm = self.d(m);
                        if dm != 0 && dm < best.0 {
                            best = (dm, m);
                        }
                    }
                    self.next[at] = best.1 as u16 + 1;
                    best.1
                }
                m => usize::from(m) - 1,
            };
            if next == at {
                break;
            }
            at = next;
        }
        charge(COST_STEP * 10 * k as i64);
        k
    }
}

// ------------------------------------------------------------ the tracks

#[derive(Clone, Copy)]
struct Trk {
    id: u16,
    owner: u8,
    cell: i64,
    value: i64,
    seen: i32,
    /// Path distance now, the least so far, closing rate (tenths of a cell
    /// per 100 frames, smoothed), and the streaks.
    fd: i64,
    fd_min: i64,
    rate: i64,
    rated: bool,
    s_in: u8,
    s_out: u8,
    incoming: bool,
    inc_at: i32,
    /// Reached our cover (and when); value peak since incoming.
    arrived: bool,
    arr_at: i32,
    peak: i64,
    repelled: bool,
    /// Entrance, the defense there, the stand by it, the key building at
    /// the path's end and the fallback stand by it; frames to the entrance.
    entrance: i64,
    defense: i64,
    stand: i64,
    key: i64,
    fallback: i64,
    eta: i64,
    /// Path distance of the entrance, cells.
    fd_e: i64,
    /// Matched a cluster this think (its cell is this think's).
    now: bool,
}

const TRK0: Trk = Trk {
    id: 0,
    owner: 0,
    cell: 0,
    value: 0,
    seen: 0,
    fd: 0,
    fd_min: 0,
    rate: 0,
    rated: false,
    s_in: 0,
    s_out: 0,
    incoming: false,
    inc_at: 0,
    arrived: false,
    arr_at: 0,
    peak: 0,
    repelled: false,
    entrance: 0,
    defense: 0,
    stand: 0,
    key: 0,
    fallback: 0,
    eta: 0,
    fd_e: 0,
    now: false,
};

#[derive(Clone, Copy)]
struct Front {
    /// Track id (0: no front), score, stand, entrance, fallback used.
    trk: u16,
    score: i64,
    stand: i64,
    entrance: i64,
    fallback: bool,
    since: i32,
    /// When its group went away (0: still there).
    gone_at: i32,
    ready_at: i32,
    en_eta: i64,
    army_eta: i64,
}

const FRONT0: Front = Front {
    trk: 0,
    score: 0,
    stand: 0,
    entrance: 0,
    fallback: false,
    since: 0,
    gone_at: 0,
    ready_at: 0,
    en_eta: 0,
    army_eta: 0,
};

struct State {
    ground_key: Option<(i64, i32)>,
    ground: [i64; MAX_CLUSTERS],
    field: Field,
    trk: [Trk; MAX_TRK],
    n: usize,
    next_id: u16,
    fronts: [Front; 2],
    logged: i32,
    dumped: usize,
    cand_key: i64,
    cand_at: i32,
    cands: i32,
    // Counters for the status line.
    incomings: i32,
    outs: i32,
    arrivals: i32,
    readies: i32,
    late: i32,
    fallbacks: i32,
    reroutes: i32,
    splits: i32,
    repels: i32,
}

impl State {
    const EMPTY: Self = Self {
        ground_key: None,
        ground: [0; MAX_CLUSTERS],
        field: Field::EMPTY,
        trk: [TRK0; MAX_TRK],
        n: 0,
        // 0 reads as 1 (`STATES` stays all zero: out of the data segment).
        next_id: 0,
        fronts: [FRONT0; 2],
        logged: 0,
        dumped: 0,
        cand_key: 0,
        cand_at: 0,
        cands: 0,
        incomings: 0,
        outs: 0,
        arrivals: 0,
        readies: 0,
        late: 0,
        fallbacks: 0,
        reroutes: 0,
        splits: 0,
        repels: 0,
    };

    fn log(&mut self, line: &Line) {
        if self.logged < LOG_MOST {
            self.logged += 1;
            line.log();
        }
    }
}

static mut STATES: [State; MAX_SEATS] = [const { State::EMPTY }; MAX_SEATS];
static mut CUR: usize = 0;
static mut PATH: [u16; MAX_PATH] = [0; MAX_PATH];

fn st(s: usize) -> &'static mut State {
    // SAFETY: single-threaded module; no reference is kept across calls.
    unsafe { &mut (*(&raw mut STATES))[s.min(MAX_SEATS - 1)] }
}

fn path_buf() -> &'static mut [u16; MAX_PATH] {
    // SAFETY: single-threaded scratch.
    unsafe { &mut *(&raw mut PATH) }
}

/// The seat the next `home_defense` calls are for (lib.rs, before the
/// operations phase and the tactics pass).
pub fn set_seat(s: usize) {
    // SAFETY: single-threaded module.
    unsafe { CUR = s };
}

fn cur() -> usize {
    // SAFETY: single-threaded module.
    unsafe { CUR }
}

// ----------------------------------------------------------- the survey

/// A light phase of the think (lib.rs): the survey, then the field.
/// ft/ops-bound: `at` is the frame of the think's phase 12, which may
/// start a survey or a field (`frame == at`); on the split schedule later
/// light phases of the same think continue the one in work (lib.rs
/// `field_frame`), so the 60,000-operation steps keep about the pace of
/// the 200,000 one call took. Frames stamped are `at`.
pub fn field_step(s: usize, world: &WorldView, frame: i32, at: i32) {
    if world.home == 0 || world.home_zone < 0 {
        return;
    }
    let start = frame == at;
    let left = vera20k_sdk::budget_left();
    // SAFETY: single-threaded module.
    unsafe { FLOOR = (left - FIELD_OPS).max(KEEP_OPS) };
    let f = &mut st(s).field;
    if f.survey(world, at, start) {
        f.bfs(world, at, start);
        if f.busy {
            // A second step the same frame keeps a full pass under ~3 thinks.
            f.bfs(world, at, start);
        }
        if start && f.builds >= 1 && f.ready && st(s).dumped < N {
            dump(s, world, frame);
        }
    }
}

/// Log build: the first field, one line per two node rows ('#' blocked,
/// '+' passable but cut off, 'B' a building, else the path distance in
/// tens of cells, 0-9 then 'a'-'z').
fn dump(s: usize, world: &WorldView, frame: i32) {
    if cfg!(feature = "play") {
        return;
    }
    let state = st(s);
    let f = &state.field;
    if state.dumped == 0 {
    Line::new()
        .text("SC d3 map f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("ox", f.ox)
        .kv("oy", f.oy)
        .kv("step", STEP)
        .kv("n", N as i64)
        .text(" home=")
        .cell(world.home)
        .log();
    }
    let mut row = [b' '; N];
    // A few rows a think (a long log line costs the frame's budget).
    let from = state.dumped;
    let to = (from + 8).min(N);
    state.dumped = to;
    for j in from..to {
        for i in 0..N {
            let n = j * N + i;
            let d = f.d(n);
            row[i] = if d == 1 {
                b'B'
            } else if d != 0 {
                let t = (i64::from(d - 1) * STEP / 10).min(35) as u8;
                if t < 10 { b'0' + t } else { b'a' + t - 10 }
            } else if f.passable(n) {
                b'+'
            } else {
                b'#'
            };
        }
        Line::new()
            .text("SC d3 map y=")
            .num(f.oy + j as i64 * STEP)
            .text(" ")
            .text(core::str::from_utf8(&row).unwrap_or("?"))
            .log();
    }
    charge(COST_STEP * ((to - from) * N) as i64);
}

fn ground_defense(b: &crate::perception::Building) -> bool {
    b.defense && b.hp > 0 && crate::util::type_info(b.ty).hits & crate::logic::HIT_GROUND != 0
}

/// ft/ops-bound: our buildings as `cover_at` and `key_stand` read them
/// (in order: cell, ground defense, live yard or factory), taken once per
/// observation instead of once per path node (each read looked the type
/// up), and `cover_at`'s answers per cell for the observation (the paths
/// of several tracks end in the same nodes). Routes took 15,000-22,000
/// operations each, 100,000-200,000 an observation on 8-player maps.
struct Ours {
    n: usize,
    cell: [i64; crate::perception::MAX_OWN_BLD],
    defense: [bool; crate::perception::MAX_OWN_BLD],
    key: [bool; crate::perception::MAX_OWN_BLD],
    // Lazily populate BFS nodes for this observation. Buildings can change
    // while the live distance field is still in use.
    cover: [i64; NODES], // -1 uncovered, 0 adjacent, positive defense cell
    key_def: [(i64, i64); NODES],
    valid: [[u64; NODES.div_ceil(64)]; 2],
}

static mut OURS: Ours = Ours {
    n: 0,
    cell: [0; crate::perception::MAX_OWN_BLD],
    defense: [false; crate::perception::MAX_OWN_BLD],
    key: [false; crate::perception::MAX_OWN_BLD],
    cover: [0; NODES],
    key_def: [(0, 0); NODES],
    valid: [[0; NODES.div_ceil(64)]; 2],
};

fn ours() -> &'static mut Ours {
    // SAFETY: single-threaded module; filled and read within one
    // observation, no reference kept across calls.
    unsafe { &mut *(&raw mut OURS) }
}

/// Fills `ours()` from this perception pass (and forgets the answers).
fn take_ours(world: &WorldView) {
    let o = ours();
    o.n = world.own_bld_len;
    for (i, b) in world.own_bld[..world.own_bld_len].iter().enumerate() {
        o.cell[i] = b.cell;
        o.defense[i] = ground_defense(b);
        o.key[i] = b.hp > 0 && b.flags & (F_YARD | F_FACTORY) != 0;
    }
    o.valid = [[0; NODES.div_ceil(64)]; 2];
}

/// Whether `cell` is in our cover: within `COVER_CELLS` of a ground
/// defense or next to a building of ours; and the defense nearest it.
fn cover_at(node: usize, cell: i64) -> (bool, i64) {
    let o = ours();
    let bit = 1u64 << (node % 64);
    if o.valid[0][node / 64] & bit != 0 {
        let value = o.cover[node];
        return (value >= 0, value.max(0));
    }
    let mut best = (i64::MAX, 0i64);
    let mut next_to = false;
    for i in 0..o.n {
        let d = dist2(o.cell[i], cell);
        if o.defense[i] && d < best.0 {
            best = (d, o.cell[i]);
        }
        if d <= 16 {
            next_to = true;
        }
    }
    let covered = best.0 <= COVER_CELLS * COVER_CELLS;
    let r = (covered || next_to, if covered { best.1 } else { 0 });
    o.cover[node] = if r.0 { r.1 } else { -1 };
    o.valid[0][node / 64] |= bit;
    r
}

/// The yard or factory nearest `cell` (else any building), and the
/// fallback stand by the ground defense next to it.
fn key_stand(world: &WorldView, node: usize, cell: i64, toward_cell: i64) -> (i64, i64) {
    let o = ours();
    charge(COST_STEP * 2 * world.own_bld_len as i64);
    let bit = 1u64 << (node % 64);
    if o.valid[1][node / 64] & bit == 0 {
        let mut key = (i64::MAX, 0i64);
        for i in 0..o.n {
            if o.key[i] {
                let d = dist2(o.cell[i], cell);
                if d < key.0 {
                    key = (d, o.cell[i]);
                }
            }
        }
        if key.1 == 0 {
            key.1 = world.home;
        }
        let mut def = (i64::MAX, 0i64);
        for i in 0..o.n {
            if o.defense[i] {
                let d = dist2(o.cell[i], key.1);
                if d < def.0 {
                    def = (d, o.cell[i]);
                }
            }
        }
        o.key_def[node] = (key.1, if def.0 <= COVER_CELLS * COVER_CELLS { def.1 } else { 0 });
        o.valid[1][node / 64] |= bit;
    }
    // The last leg depends on the entrance, even for a shared endpoint.
    let (key, defense) = o.key_def[node];
    let stand = if defense != 0 { toward(defense, key, 2) } else { toward(key, toward_cell, 3) };
    (key, stand)
}

/// Fills the track's entrance, defense, stand, key building and fallback
/// from its path; the path distance of the entrance (cells). `ours()`
/// holds this observation's buildings.
fn route(f: &mut Field, world: &WorldView, t: &mut Trk, start: usize) -> i64 {
    let path = path_buf();
    let k = f.descend(start, path);
    let mut at = k.saturating_sub(1);
    let mut checked = 0;
    for (i, &n) in path[..k].iter().enumerate() {
        // Our defenses are buildings (distance 0): no cover farther out.
        if i64::from(f.d(n as usize)) * STEP > COVER_CELLS + 2 * STEP {
            continue;
        }
        checked += 1;
        if cover_at(n as usize, f.cell_of(n as usize)).0 {
            at = i;
            break;
        }
    }
    charge(COST_STEP * (checked * world.own_bld_len) as i64);
    let e = f.cell_of(path[at] as usize);
    let (_, defense) = cover_at(path[at] as usize, e);
    // Three cells behind the defense, toward the path's next nodes.
    let deeper = f.cell_of(path[(at + 3).min(k - 1)] as usize);
    let end = f.cell_of(path[k - 1] as usize);
    t.entrance = e;
    t.defense = defense;
    t.stand = if defense != 0 { toward(defense, deeper, 3) } else { deeper };
    let (key, fallback) = key_stand(world, path[k - 1] as usize, end, e);
    t.key = key;
    t.fallback = fallback;
    i64::from(f.d(path[at] as usize).saturating_sub(1)) * STEP
}

// ------------------------------------------------------------ observing

pub fn reset_ground() {
    for seat in 0..MAX_SEATS {
        st(seat).ground_key = None;
    }
}

/// Cache the sums, the only consumer of the assignments. A unit at the
/// cluster cap can still be in range of a final centroid. The index in the
/// score keeps the earliest cluster on ties, even for coincident centroids.
fn ground_values(world: &WorldView) -> Option<[i64; MAX_CLUSTERS]> {
    let mut ground = [0; MAX_CLUSTERS];
    let r = i64::from(crate::params::p().cluster_radius) + 3;
    // Perception appends each house's units together. Its clusters are
    // contiguous too, so scan the compact centroid slice without an
    // indirect lookup for every distance. Use the owner's original range
    // even when a fresh read missed derive.
    //
    // Expand squared distance once per centroid. Scale by 32 so the low
    // bits encode its original index. Even u16::MAX coordinates fit i64.
    const { assert!(MAX_CLUSTERS < 32) };
    let mut centers = [(0, 0, 0); MAX_CLUSTERS];
    for (k, c) in world.clusters().iter().enumerate() {
        let (x, y) = (cx(c.cell), cy(c.cell));
        centers[k] = (64 * x, 64 * y, 32 * (x * x + y * y) + k as i64);
    }
    let mut from = 0;
    for (o, &end) in world.owner_end[..world.enemies_len].iter().enumerate() {
        let units = &world.en[from..end];
        from = end;
        let n = world.owner_n[o];
        if n == 0 {
            continue;
        }
        let start = world.of_owner[o];
        let group = &centers[start..start + n];
        for u in units {
            if !crate::commit::room(160_000) { return None; }
            if !u.armed || u.air {
                continue;
            }
            let (x, y) = (cx(u.cell), cy(u.cell));
            let score = |&(a, b, norm): &(i64, i64, i64)| norm - a * x - b * y;
            let mut best = i64::MAX;
            let mut chunks = group.chunks_exact(4);
            for four in &mut chunks {
                let left = score(&four[0]).min(score(&four[1]));
                let right = score(&four[2]).min(score(&four[3]));
                best = best.min(left.min(right));
            }
            // The tail is often the entire group. Keep its reduction
            // straight-line, including the index bits used to break ties.
            best = match chunks.remainder() {
                [a] => best.min(score(a)),
                [a, b] => best.min(score(a).min(score(b))),
                [a, b, c] => best.min(score(a).min(score(b)).min(score(c))),
                _ => best,
            };
            // Arithmetic shift recovers the signed term before adding |u|².
            if (best >> 5) + x * x + y * y <= r * r {
                ground[(best & 31) as usize] += i64::from(u.value);
            }
        }
    }
    Some(ground)
}

/// The strategy phase, before the strategy's think: tracks matched to this
/// think's clusters, incoming or not, arrivals and repels.
pub fn observe(s: usize, world: &WorldView, strat: &mut Strategy, frame: i32) {
    let state = st(s);
    if !state.field.ready || world.home == 0 {
        return;
    }
    let key = (world.me, world.frame);
    if state.ground_key != Some(key) {
        let Some(values) = ground_values(world) else { return };
        state.ground = values;
        state.ground_key = Some(key);
    }
    charge(COST_STEP * (world.en_len * world.clusters_len.max(1)) as i64);
    for t in &mut state.trk[..state.n] {
        t.now = false;
    }
    take_ours(world);
    for (k, c) in world.clusters().iter().enumerate() {
        if !crate::commit::room(110_000) { break; }
        if state.ground[k] < MIN_VALUE {
            continue;
        }
        // Same group: the nearest unmatched track of that owner.
        let mut best = (i64::MAX, usize::MAX);
        for (i, t) in state.trk[..state.n].iter().enumerate() {
            if t.now || t.owner != c.owner {
                continue;
            }
            let reach = MATCH_CELLS + i64::from(frame - t.seen) * 15 / 100;
            let d = dist2(t.cell, c.cell);
            if d <= reach * reach && d < best.0 {
                best = (d, i);
            }
        }
        let Some((fd, start)) = state.field.fd(c.cell) else {
            continue;
        };
        let i = if best.1 != usize::MAX {
            best.1
        } else if state.n < MAX_TRK {
            let id = state.next_id.max(1);
            state.trk[state.n] = Trk { id, owner: c.owner, cell: c.cell, seen: frame, fd, fd_min: fd, ..TRK0 };
            state.next_id = id.wrapping_add(1).max(1);
            state.n += 1;
            // Seed the rate from the cluster's heading: where it is in 100 frames.
            let ahead = cell_at(cx(c.cell) + i64::from(c.vx), cy(c.cell) + i64::from(c.vy));
            if let Some((fa, _)) = state.field.fd(ahead) {
                state.trk[state.n - 1].rate = (fd - fa) * 10;
                state.trk[state.n - 1].rated = true;
            }
            state.n - 1
        } else {
            continue;
        };
        let dt = i64::from(frame - state.trk[i].seen).max(1);
        let t = &mut state.trk[i];
        if t.seen != frame {
            let now_rate = (t.fd - fd) * 1000 / dt;
            t.rate = if t.rated { (t.rate + now_rate) / 2 } else { now_rate };
            t.rated = true;
        }
        t.now = true;
        t.cell = c.cell;
        t.value = state.ground[k];
        t.seen = frame;
        t.fd = fd;
        t.fd_min = t.fd_min.min(fd);
        // The route only for a group closing in (or already incoming).
        if t.incoming || t.rate >= IN_RATE / 2 || t.entrance == 0 {
            t.fd_e = route(&mut state.field, world, t, start);
        }
        let left = (fd - t.fd_e).max(0);
        t.eta = if t.rate > 0 { left * 1000 / t.rate } else { i64::MAX };
        let id = t.id;
        // Incoming or not (hysteresis both ways).
        if !t.incoming {
            let coming = t.rate >= IN_RATE && t.eta <= HORIZON;
            t.s_in = if coming { t.s_in.saturating_add(1) } else { 0 };
            if t.s_in >= IN_STREAK || (left == 0 && !t.arrived && t.rate >= IN_RATE) {
                t.incoming = true;
                t.inc_at = frame;
                // Backing off counts from here (a reroute after an earlier
                // approach is not a retreat).
                t.fd_min = t.fd;
                t.s_out = 0;
                t.peak = t.value;
                t.repelled = false;
                let t = *t;
                state.incomings += 1;
                state.log(
                    Line::new()
                        .text("SC d3 in f=")
                        .num(i64::from(frame))
                        .kv("seat", s as i64)
                        .kv("trk", i64::from(id))
                        .kv("own", i64::from(t.owner))
                        .kv("val", t.value)
                        .kv("fd", t.fd)
                        .kv("rate", t.rate)
                        .kv("eta", t.eta)
                        .text(" at=")
                        .cell(t.cell)
                        .text(" entr=")
                        .cell(t.entrance)
                        .text(" def=")
                        .cell(t.defense)
                        .text(" stand=")
                        .cell(t.stand)
                        .text(" key=")
                        .cell(t.key),
                );
            }
        } else {
            t.peak = t.peak.max(t.value);
            let slow = t.rate < OUT_RATE;
            t.s_out = if slow { t.s_out.saturating_add(1) } else { 0 };
            let back = t.fd >= t.fd_min + BACK_CELLS;
            if !t.arrived && left == 0 {
                t.arrived = true;
                t.arr_at = frame;
                state.arrivals += 1;
                let t = *t;
                state.log(
                    Line::new()
                        .text("SC d3 arrive f=")
                        .num(i64::from(frame))
                        .kv("seat", s as i64)
                        .kv("trk", i64::from(id))
                        .kv("val", t.value)
                        .kv("since_in", i64::from(frame - t.inc_at))
                        .text(" at=")
                        .cell(t.cell),
                );
            }
            let t = &mut state.trk[i];
            // Repelled: reached our cover, lost half, backing off.
            if t.arrived && !t.repelled && t.value * 100 <= t.peak * REPEL_PCT && (t.rate < 0 || back) {
                t.repelled = true;
                strat.repel_frame = frame;
                strat.repel_cell = t.cell;
                strat.repels += 1;
                state.repels += 1;
                let t = *t;
                state.log(
                    Line::new()
                        .text("SC d3 repel f=")
                        .num(i64::from(frame))
                        .kv("seat", s as i64)
                        .kv("trk", i64::from(id))
                        .kv("peak", t.peak)
                        .kv("now", t.value)
                        .kv("rate", t.rate)
                        .text(" at=")
                        .cell(t.cell),
                );
            }
            let t = &mut state.trk[i];
            if (t.s_out >= OUT_STREAK && !t.arrived) || back || t.repelled {
                t.incoming = false;
                t.s_in = 0;
                state.outs += 1;
                let t = *t;
                state.log(
                    Line::new()
                        .text("SC d3 out f=")
                        .num(i64::from(frame))
                        .kv("seat", s as i64)
                        .kv("trk", i64::from(id))
                        .kv("why", if t.repelled { 2 } else if back { 1 } else { 0 })
                        .kv("val", t.value)
                        .kv("rate", t.rate)
                        .kv("fd", t.fd)
                        .text(" at=")
                        .cell(t.cell),
                );
            }
        }
    }
    // Drop the tracks not seen for a while.
    let mut w = 0;
    for i in 0..state.n {
        let t = state.trk[i];
        if frame - t.seen > TRACK_TTL {
            if t.incoming {
                state.log(
                    Line::new()
                        .text("SC d3 gone f=")
                        .num(i64::from(frame))
                        .kv("seat", s as i64)
                        .kv("trk", i64::from(t.id))
                        .kv("arrived", i64::from(t.arrived))
                        .kv("peak", t.peak)
                        .kv("last", t.value),
                );
            }
            continue;
        }
        state.trk[w] = t;
        w += 1;
    }
    state.n = w;
    charge(COST_STEP * 8 * (state.n * world.clusters_len.max(1)) as i64);
}

/// Strategy: whether a cluster outside the base counts as a threat now:
/// its track is incoming (true too before the field is ready, and for a
/// cluster with no track, as before ft/d3).
pub fn counts(s: usize, cell: i64) -> bool {
    let state = st(s);
    if !state.field.ready {
        return true;
    }
    match state.trk[..state.n].iter().find(|t| t.now && t.cell == cell) {
        Some(t) => t.incoming,
        // No track: an air group (the anti-air's), a ground group under
        // `MIN_VALUE`, or one off the field: counted as before.
        None => true,
    }
}

// -------------------------------------------------------------- the plan

/// Operations phase, after the guard's size and before the allocation:
/// the fronts, the second front's units and the guard's budget.
pub fn plan(s: usize, ops: &mut Ops, world: &WorldView, frame: i32) {
    let state = st(s);
    if !state.field.ready || world.home == 0 {
        return;
    }
    // Groups: incoming tracks with stands near each other count as one.
    let mut groups = [(0u16, 0i64, 0i64); MAX_TRK]; // (lead track, score, stand)
    let mut g = 0;
    let mut incoming_value = 0i64;
    for t in state.trk[..state.n].iter().filter(|t| t.incoming && t.now) {
        incoming_value += t.value;
        // Value, sooner more, what it heads for: the key building's worth.
        let urgency = 100 - (50 * t.eta.min(HORIZON) / HORIZON);
        let base = world.own_bld[..world.own_bld_len].iter().filter(|b| dist2(b.cell, t.key) <= 144).map(|b| i64::from(b.cost)).sum::<i64>();
        let score = t.value * urgency / 100 * (100 + (base / 200).min(100)) / 100;
        match groups[..g].iter().position(|x| dist2(x.2, t.stand) <= SPLIT_CELLS * SPLIT_CELLS) {
            Some(k) => {
                groups[k].1 += score;
            }
            None if g < MAX_TRK => {
                groups[g] = (t.id, score, t.stand);
                g += 1;
            }
            None => {}
        }
    }
    groups[..g].sort_unstable_by(|a, b| b.1.cmp(&a.1));
    charge(COST_STEP * 4 * (state.n * world.own_bld_len) as i64);
    for k in 0..2 {
        let cur = state.fronts[k];
        // This front's group now (by its lead track, else by its stand).
        let mine = groups[..g].iter().position(|x| (cur.trk != 0 && x.0 == cur.trk) || (cur.stand != 0 && dist2(x.2, cur.stand) <= SPLIT_CELLS * SPLIT_CELLS));
        let other = if k == 1 { state.fronts[0] } else { FRONT0 };
        // The candidate for this front: the best group not front 0's.
        // Front 0 does not take front 1's group (that would swap the
        // fronts and move both halves for nothing).
        let other = if k == 0 { state.fronts[1] } else { other };
        let cand = groups[..g].iter().position(|x| {
            other.trk == 0 || (x.0 != other.trk && dist2(x.2, other.stand) > SPLIT_CELLS * SPLIT_CELLS)
        });
        let cand = cand.filter(|&c| k == 0 || groups[c].1 * 100 >= state.fronts[0].score.max(1) * SPLIT_PCT);
        let take = match (mine, cand) {
            (Some(m), Some(c)) if c != m => {
                frame - cur.since >= HOLD_MIN && groups[c].1 * 100 >= groups[m].1 * SWITCH_PCT
            }
            (None, Some(_)) => cur.trk == 0 || cur.gone_at != 0 && frame - cur.gone_at >= 0,
            _ => false,
        };
        if take {
            let c = cand.unwrap_or(0);
            let lead = groups[c].0;
            set_front(state, ops, world, k, lead, groups[c].1, frame, s);
            continue;
        }
        let f0 = state.fronts[0];
        let f = &mut state.fronts[k];
        if f.trk == 0 {
            continue;
        }
        // Front 1 on front 0's group (front 0 took it over): one front.
        if k == 1 && f0.trk != 0 && (f0.trk == f.trk || dist2(f0.stand, f.stand) <= SPLIT_CELLS * SPLIT_CELLS) {
            *f = FRONT0;
            continue;
        }
        if let Some(m) = mine {
            f.gone_at = 0;
            f.score = groups[m].1;
            // Reroute: the lead track's entrance moved.
            let lead = groups[m].0;
            if let Some(t) = state.trk[..state.n].iter().find(|t| t.id == lead) {
                if dist2(t.entrance, f.entrance) > REROUTE_CELLS * REROUTE_CELLS {
                    state.reroutes += 1;
                    set_front(state, ops, world, k, lead, groups[m].1, frame, s);
                    continue;
                }
            }
        } else if f.gone_at == 0 {
            f.gone_at = frame;
        } else if frame - f.gone_at >= LINGER {
            let (trk, stand) = (f.trk, f.stand);
            *f = FRONT0;
            state.log(
                Line::new()
                    .text("SC d3 clear f=")
                    .num(i64::from(frame))
                    .kv("seat", s as i64)
                    .kv("front", k as i64)
                    .kv("trk", i64::from(trk))
                    .text(" stand=")
                    .cell(stand),
            );
        }
    }
    candidates(state, ops, world, frame, s);
    // Front 1's units: split off the home guard by the two scores, back
    // when it is cleared.
    let f1 = state.fronts[1];
    if f1.trk == 0 {
        for e in ops.roster[..ops.len].iter_mut() {
            if e.op == OP_FRONT {
                e.transfer(OP_HOME, world.frame, frame);
            }
        }
    } else if ops.ops[OP_HOME as usize].squad.mode == M_IDLE {
        ops.tally();
        let total = ops.ops[OP_HOME as usize].owned + ops.ops[OP_FRONT as usize].owned;
        let want = total * f1.score / (f1.score + state.fronts[0].score).max(1);
        let mut have = ops.ops[OP_FRONT as usize].owned;
        // Nearest to the stand first: a few passes over the roster.
        for _ in 0..3 {
            if have >= want {
                break;
            }
            let mut best = (i64::MAX, usize::MAX);
            for (k, e) in ops.roster[..ops.len].iter().enumerate() {
                let u = &world.own[e.idx as usize];
                if !e.can_take(OP_FRONT, world.frame) || e.op != OP_HOME || u.handle != e.handle || u.air || u.hp <= 0 {
                    continue;
                }
                let d = dist2(u.cell, f1.stand);
                if d < best.0 {
                    best = (d, k);
                }
            }
            if best.1 == usize::MAX {
                break;
            }
            if !ops.roster[best.1].transfer(OP_FRONT, world.frame, frame) { break; }
            have += i64::from(ops.roster[best.1].value);
        }
        charge(COST_STEP * 3 * ops.len as i64);
    }
    // The guard's budget: what is coming, at most 80% of the army; the
    // second front's units count in it.
    ops.tally();
    if incoming_value > 0 {
        let need = (incoming_value * 120 / 100).min(world.army_value * 80 / 100);
        let home = &mut ops.ops[OP_HOME as usize];
        home.budget = home.budget.max(need);
    }
    let front = ops.ops[OP_FRONT as usize].owned;
    let home = &mut ops.ops[OP_HOME as usize];
    home.budget = (home.budget - front).max(0);
}

/// Decision log (user 12-20, inbox 19: the rule picks with plain
/// defaults; the model chooses later): every incoming track as a
/// candidate with its features - value, path distance, closing rate, ETA
/// to the entrance, entrance, stand, fallback stand, the guard's ETA to
/// the stand, score - and which front took it. On a front change, else
/// every `CAND_EVERY` frames while anything is incoming.
fn candidates(state: &mut State, ops: &Ops, world: &WorldView, frame: i32, s: usize) {
    if cfg!(feature = "play") {
        return;
    }
    let key = i64::from(state.fronts[0].trk) * 65_536 + i64::from(state.fronts[1].trk) + state.fronts[0].stand + state.fronts[1].stand;
    if key == state.cand_key && frame - state.cand_at < CAND_EVERY {
        return;
    }
    let any = state.trk[..state.n].iter().any(|t| t.incoming && t.now);
    if !any && key == state.cand_key {
        return;
    }
    state.cand_key = key;
    state.cand_at = frame;
    let home_sq = &ops.ops[OP_HOME as usize].squad;
    let from = if home_sq.centroid != 0 { home_sq.centroid } else { world.home };
    let slowest = body_speed(ops, world, OP_HOME);
    let span = world.base_span();
    // M2 S0: the incoming tracks as one decision (`cd`/`cx` per track; the
    // home guard's front, `fronts[0]`, is the pick), log only.
    let mut dc = [crate::engage_log::DCand::NONE; crate::xp_logic::LIST];
    let (mut nd, mut chosen) = (0usize, usize::MAX);
    for i in 0..state.n {
        let t = state.trk[i];
        if !(t.incoming && t.now) || state.cands >= CAND_MOST {
            continue;
        }
        state.cands += 1;
        let sel = state.fronts.iter().position(|f| f.trk == t.id).map_or(-1, |k| k as i64);
        if nd < dc.len() {
            if sel == 0 {
                chosen = nd;
            }
            let army_eta = world.travel_frames(dist(from, t.stand) * 12 / 10, slowest);
            dc[nd] = crate::engage_log::DCand {
                act: crate::botlog::Act::Go,
                tgt: t.stand,
                dur: army_eta,
                n: i64::from(t.arrived),
                val: ops.ops[OP_HOME as usize].owned,
                pri: t.rate,
                eta: Some(t.eta.min(65_535)),
                def: t.fd,
                en: t.value,
                ..crate::engage_log::DCand::NONE
            };
            nd += 1;
        }
        Line::new()
            .text("SC d3 cand f=")
            .num(i64::from(frame))
            .kv("seat", s as i64)
            .kv("trk", i64::from(t.id))
            .kv("own", i64::from(t.owner))
            .kv("val", t.value)
            .kv("fd", t.fd)
            .kv("rate", t.rate)
            .kv("eta", t.eta.min(99_999))
            .kv("army_eta", world.travel_frames(dist(from, t.stand) * 12 / 10, slowest))
            .kv("arr", i64::from(t.arrived))
            .kv("sel", sel)
            .text(" entr=")
            .cell(t.entrance)
            .text(" stand=")
            .cell(t.stand)
            .text(" fb=")
            .cell(t.fallback)
            // cap3 item 3: where it is and where we stand, in permille of
            // the way from home to the enemy base (after the fixed fields
            // eval/botlog.py LANES d3_cand reads in order).
            .kv("pm", world.span_pm(t.cell, span))
            .kv("stand_pm", world.span_pm(t.stand, span))
            .log();
    }
    if nd > 0 {
        let pick = (chosen < nd).then(|| crate::engage_log::rule_pick(nd, chosen));
        crate::engage_log::decision(s, frame, crate::botlog::Fam::Front, &dc[..nd], chosen, pick.as_ref());
    }
}

/// Front `k` on track `lead`: its stand (the entrance's, or the fallback
/// by the yard or factory when the guard is late).
#[allow(clippy::too_many_arguments)]
fn set_front(state: &mut State, ops: &Ops, world: &WorldView, k: usize, lead: u16, score: i64, frame: i32, s: usize) {
    let Some(t) = state.trk[..state.n].iter().find(|t| t.id == lead).copied() else {
        return;
    };
    let op = if k == 0 { OP_HOME } else { OP_FRONT };
    let sq = &ops.ops[op as usize].squad;
    let home_sq = &ops.ops[OP_HOME as usize].squad;
    let from = if sq.centroid != 0 { sq.centroid } else if home_sq.centroid != 0 { home_sq.centroid } else { world.home };
    let speed = body_speed(ops, world, op);
    // Roads bend: a fifth more than the straight line.
    let army_eta = world.travel_frames(dist(from, t.stand) * 12 / 10, speed);
    let late = !t.arrived && army_eta + ARRIVE_MARGIN > t.eta;
    let fallback = late || t.arrived && dist(from, t.stand) > COVER_CELLS * 2;
    let stand = if fallback { t.fallback } else { t.stand };
    state.fronts[k] = Front {
        trk: lead,
        score,
        stand,
        entrance: t.entrance,
        fallback,
        since: frame,
        gone_at: 0,
        ready_at: 0,
        en_eta: t.eta.min(99_999),
        army_eta,
    };
    if fallback {
        state.fallbacks += 1;
    }
    if k == 1 {
        state.splits += 1;
    }
    state.log(
        Line::new()
            .text("SC d3 post f=")
            .num(i64::from(frame))
            .kv("seat", s as i64)
            .kv("front", k as i64)
            .kv("trk", i64::from(lead))
            .kv("score", score)
            .kv("fallback", i64::from(fallback))
            .kv("army_eta", army_eta)
            .kv("en_eta", t.eta.min(99_999))
            .text(" stand=")
            .cell(stand)
            .text(" entr=")
            .cell(t.entrance)
            .text(" def=")
            .cell(t.defense)
            .text(" from=")
            .cell(from),
    );
}

/// The speed of the body of operation `op` (of home defense when it has
/// no ground units): value-weighted mean of its ground units' `Speed=`
/// (the squad's slowest member, a lone infantryman or engineer, made a
/// 20-cell walk look like 1,900 frames in the two-front smoke).
fn body_speed(ops: &Ops, world: &WorldView, op: u8) -> i32 {
    for o in [op, OP_HOME] {
        let (mut v, mut vs) = (0i64, 0i64);
        for e in ops.roster[..ops.len].iter().filter(|e| e.op == o) {
            let u = &world.own[e.idx as usize];
            if u.handle != e.handle || u.air || u.hp <= 0 || u.speed <= 0 {
                continue;
            }
            v += i64::from(u.value);
            vs += i64::from(u.value) * i64::from(u.speed);
        }
        charge(COST_STEP * ops.len as i64);
        if v > 0 {
            return (vs / v) as i32;
        }
    }
    4
}

/// home_defense: front `k`'s stand (0: none, the default post).
pub fn stand(k: usize) -> i64 {
    let f = st(cur()).fronts[k.min(1)];
    if f.trk != 0 { f.stand } else { 0 }
}

/// Tactics pass: a front's units ready at their stand (logged once).
pub fn tactics(s: usize, ops: &Ops, world: &WorldView, frame: i32) {
    let state = st(s);
    for k in 0..2 {
        let f = state.fronts[k];
        if f.trk == 0 || f.ready_at != 0 {
            continue;
        }
        let op = if k == 0 { OP_HOME } else { OP_FRONT };
        let (mut total, mut there) = (0i64, 0i64);
        for e in ops.roster[..ops.len].iter().filter(|e| e.op == op) {
            let u = &world.own[e.idx as usize];
            if u.handle != e.handle || u.air || u.hp <= 0 {
                continue;
            }
            total += i64::from(u.value);
            if dist2(u.cell, f.stand) <= READY_CELLS * READY_CELLS {
                there += i64::from(u.value);
            }
        }
        charge(COST_STEP * 2 * ops.len as i64);
        if total > 0 && there * 100 >= total * READY_PCT {
            state.fronts[k].ready_at = frame;
            state.readies += 1;
            // The enemy's time left to the entrance now.
            let left = state.trk[..state.n].iter().find(|t| t.id == f.trk).map_or(-1, |t| if t.arrived { 0 } else { t.eta.min(99_999) });
            if left == 0 {
                state.late += 1;
            }
            state.log(
                Line::new()
                    .text("SC d3 ready f=")
                    .num(i64::from(frame))
                    .kv("seat", s as i64)
                    .kv("front", k as i64)
                    .kv("trk", i64::from(f.trk))
                    .kv("took", i64::from(frame - f.since))
                    .kv("fallback", i64::from(f.fallback))
                    .kv("army_eta", f.army_eta)
                    .kv("en_eta", f.en_eta)
                    .kv("en_left", left)
                    .kv("val", there)
                    .text(" stand=")
                    .cell(f.stand),
            );
        }
    }
}

/// The status line.
pub fn status(s: usize, frame: i32) {
    let state = st(s);
    let f = &state.field;
    let inc = state.trk[..state.n].iter().filter(|t| t.incoming).count() as i64;
    Line::new()
        .text("SC d3 f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("field", if f.ready { 100 } else { (f.survey_at * 100 / NODES) as i64 })
        .kv("builds", i64::from(f.builds))
        .kv("trk", state.n as i64)
        .kv("inc", inc)
        .kv("ins", i64::from(state.incomings))
        .kv("outs", i64::from(state.outs))
        .kv("arr", i64::from(state.arrivals))
        .kv("ready", i64::from(state.readies))
        .kv("late", i64::from(state.late))
        .kv("fallb", i64::from(state.fallbacks))
        .kv("rer", i64::from(state.reroutes))
        .kv("split", i64::from(state.splits))
        .kv("repel", i64::from(state.repels))
        .text(" f0=")
        .cell(state.fronts[0].stand)
        .text(" f1=")
        .cell(state.fronts[1].stand)
        .log();
}
