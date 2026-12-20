//! D lane items 5 and 3 (FASTTRACK §4a (3), inbox 12-19 sync item 5):
//! bunkers and the units bound to them (operation `OP_POST`).
//!
//! Tank bunker (Yuri `NATBNK`, user 12-19):
//! - Counted per ground area: an area is a `Zone_Crusher` zone (only
//!   completely separate land counts as another area); each area gets
//!   `area / 2000` bunkers, 1..`MOST_PER_ZONE` (draft constant,
//!   FASTTRACK §9b item 5).
//! - Filled with a Gatling tank; a Rhino or Prism tank only when we hold
//!   such a tank of another side (they are only fill types, never asked
//!   for); never a Lasher.
//! - Never empty: a bunker is only wanted while a spare filler stands at
//!   home; a bunker whose tank died takes the next filler from any
//!   operation but a launched attack, and asks production for a Gatling
//!   tank when there is none. Its tank is never taken out (attack,
//!   emergency, repair).
//!
//! Battle bunker (Soviet `NABNKR`, user 12-19 verbatim in inbox.md item
//! 5): built together with its full crew of conscripts (the crew's cost
//! counts in the decision, and the crew is asked for at once). The crew
//! belongs to that bunker: no attack, rescue or unload takes it. When the
//! bunker falls, the crew waits where it stood for a new one (asked again
//! at the same site); a short crew is topped up.
//!
//! Bio reactor (Yuri `YAPOWR`, user 12-19 verbatim in inbox.md item 6:
//! "尤里造反应炉应该和战斗堡垒类似，造的时候就预定上对应满员的尤里新兵"):
//! production builds it as a power plant; when one is in the building
//! queue its full crew of initiates (`MaxNumberOccupants`, 5) is asked for
//! at once, and every standing reactor gets its crew (+100 power each).
//! The crew belongs to that reactor like a battle bunker's; when the
//! reactor falls the crew waits where it stood, and the next reactor built
//! (anywhere: production places power plants) takes it over.
//! Standing reactors take idle initiates. Dedicated training requires
//! working cloning vats. Closing the vats leaves accepted orders intact.
//!
//! Anti-spy dog posts (FASTTRACK §4a (8), DESIGN §6 row 26 draft, user
//! 12-19: as drafted): against a side that can field spies, each key
//! building (yard, barracks, war factory, refinery, battle lab) gets one
//! dog standing `DOG_CELLS` beyond it, away from the base centre; once an
//! enemy spy has been seen, a second dog on the other side. The dogs are
//! bound like crews (never taken); a dead dog is asked for again; when the
//! building falls its dogs go back to the pool.
//!
//! The tank bunker's link is not cargo: `PassengerCount` reads 0 for it
//! (vera20k `ext_modules/props.rs`: cargo plus garrison occupants). Its
//! fill is read as the tank standing on the bunker, still; the battle
//! bunker's crew as its `PassengerCount`.

mod entry;
use entry::{Step, approach, stop_targets};
use vera20k_sdk::get;
use vera20k_sdk::prelude::*;
use vera20k_sdk::Rules;

use super::{OP_AA, OP_ATTACK, OP_EMERGENCY, OP_POST, Ops};
use crate::exec::{COST_GET, COST_STEP, Exec, charge};
use crate::perception::WorldView;
use crate::production::{self, Prod};
use crate::util::{Line, cell_at, cx, cy, dist, dist2, toward};

use super::post_logic;

pub const TANK: u8 = 0;
pub const BATTLE: u8 = post_logic::BATTLE;
pub const REACTOR: u8 = post_logic::REACTOR;
pub const DOG: u8 = 3;
const KINDS: usize = 4;
const KIND_NAMES: [&str; KINDS] = ["tank", "battle", "reactor", "dog"];
/// A dog stands this far beyond its building.
const DOG_CELLS: i64 = 3;
/// Dog posts from this frame (none before the first spy could come).
const DOG_FROM: i32 = 1800;
/// Key building types (a spy's targets) and our dog types.
const KEY_NAMES: [&str; 10] = ["GACNST", "NACNST", "GAPILE", "NAHAND", "GAWEAP", "NAWEAP", "GAREFN", "NAREFN", "GATECH", "NATECH"];
const ALLIED_NAMES: [&str; 2] = ["GACNST", "GAPILE"];


use entry::MOST_PER_ZONE;
/// Area survey: `Zone_Crusher` sampled every `SURVEY_STEP` cells over
/// +-`SURVEY_HALF` around each yard zone, `SURVEY_PER_PASS` samples a think.
const SURVEY_HALF: i64 = 64;
const SURVEY_STEP: i64 = 4;
const SURVEY_PER_PASS: i32 = 160;
pub const MAX_POSTS: usize = 20;
const MAX_CREW: usize = 6;

/// Enter orders to a unit not in yet, at most this often.
const ENTER_EVERY: i32 = 90;
/// A wanted bunker holds the defense queue this long.
const BUILD_WAIT: i32 = 2400;
/// Defense-queue bid of a wanted bunker; unit asks over the army's bid.
const BUILD_PRIORITY: i32 = 70;
const ASK_PRIORITY: i32 = 60;
const ASK_EVERY: i32 = 450;
/// No bunker before this frame; a rebuilt battle bunker within this many
/// cells of its old site takes the waiting crew.
const MIN_FRAME: i32 = 1800;
const SITE_CELLS: i64 = 8;
/// No rebuild while an armed enemy stands this close to the site.
const REBUILD_CLEAR: i64 = 10;
const LOG_MOST: i32 = 60;
#[cfg(not(feature = "play"))]
const RLOG_MOST: i32 = 120;
const CAND_LOG_MOST: i32 = 200;

// ------------------------------------------------------------- Types

struct Types {
    ready: bool,
    bunker: [i64; 2],
    /// Fill ranks: Gatling, then Rhino, then Prism tank.
    fill: [i64; 3],
    /// cap4: the Lasher (never a filler, logged as the excluded candidate).
    lasher: i64,
    conscript: i64,
    /// Battle bunker `MaxNumberOccupants=`.
    cap: usize,
    /// Tank bunker `Foundation=` (width, height).
    foot: (i64, i64),
    /// Bio reactor, its crew type and `MaxNumberOccupants=`.
    reactor: i64,
    initiate: i64,
    rcap: usize,
    /// the cloning vats (retail `NACLON`, "Yuri Cloning Vats";
    /// `YACLON` if a mod names it so), and an initiate's power inside a
    /// reactor (`ExtraPower=`, 100).
    cloning: [i64; 2],
    #[cfg(not(feature = "play"))]
    rpower: i64,
    key: [i64; 10],
    allied: [i64; 2],
    /// Dog of our barracks' side: Allied `ADOG`, Soviet `DOG`.
    dogs: [i64; 2],
    barracks: [i64; 2],
    spy: i64,
}

static mut TY: Types = Types { ready: false, bunker: [0; 2], fill: [0; 3], lasher: 0, conscript: 0, cap: 0, foot: (2, 2), reactor: 0, initiate: 0, rcap: 0, cloning: [0; 2], #[cfg(not(feature = "play"))] rpower: 100, key: [0; 10], allied: [0; 2], dogs: [0; 2], barracks: [0; 2], spy: 0 };

fn tys() -> &'static Types {
    // SAFETY: single-threaded module; written once.
    let t = unsafe { &mut *(&raw mut TY) };
    if !t.ready {
        t.ready = true;
        let id = |n: &str| TypeRef::techno_type(n).map_or(0, |t| t.0);
        t.bunker = [id("NATBNK"), id("NABNKR")];
        t.fill = [id("YTNK"), id("HTNK"), id("SREF")];
        t.lasher = id("LTNK");
        t.conscript = id("E2");
        let mut buf = [0u8; 16];
        let occupants = |name: &str, buf: &mut [u8; 16]| {
            Rules::get(name, "MaxNumberOccupants", buf)
                .ok()
                .and_then(|v| crate::params::parse_int(v.split(';').next().unwrap_or("")))
                .unwrap_or(5)
                .clamp(1, MAX_CREW as i32) as usize
        };
        t.cap = occupants("NABNKR", &mut buf);
        t.reactor = id("YAPOWR");
        t.initiate = id("INIT");
        t.rcap = occupants("YAPOWR", &mut buf);
        t.cloning = [id("NACLON"), id("YACLON")];
        // Only the D1 features (`reactor_cands`, log build) use it.
        #[cfg(not(feature = "play"))]
        {
            t.rpower = Rules::get("YAPOWR", "ExtraPower", &mut buf)
                .ok()
                .and_then(|v| crate::params::parse_int(v.split(';').next().unwrap_or("").trim()))
                .map_or(100, |v| i64::from(v.clamp(0, 1000)));
        }
        for (k, n) in KEY_NAMES.iter().enumerate() {
            t.key[k] = id(n);
        }
        t.allied = [id(ALLIED_NAMES[0]), id(ALLIED_NAMES[1])];
        t.dogs = [id("ADOG"), id("DOG")];
        t.barracks = [id("GAPILE"), id("NAHAND")];
        t.spy = id("SPY");
        if let Ok(v) = Rules::get("NATBNK", "Foundation", &mut buf) {
            let mut it = v.split(|c| c == 'x' || c == 'X');
            let w = it.next().and_then(|a| crate::params::parse_int(a.trim()));
            let h = it.next().and_then(|a| crate::params::parse_int(a.trim()));
            if let (Some(w), Some(h)) = (w, h) {
                t.foot = (i64::from(w.clamp(1, 4)), i64::from(h.clamp(1, 4)));
            }
        }
    }
    t
}

/// A tank linked into a tank bunker stands on the bunker's own cells, still,
/// in Mission Guard. Smoke (d-tbunk-1, d-tbunk-refill-3): a tank whose
/// Enter failed (sent during build-up, or under fire) stood beside or even
/// on the bunker's cells in AreaGuard, unlinked, and had passed the old
/// +-1 cell read, so no new Enter was sent.
fn on_foundation(cell: i64, bunker: i64) -> bool {
    let (w, h) = tys().foot;
    let (dx, dy) = (cx(cell) - cx(bunker), cy(cell) - cy(bunker));
    (0..w).contains(&dx) && (0..h).contains(&dy)
}

/// Which bunker type `ty` is (production's buildable scan).
pub fn post_kind(ty: i64) -> Option<usize> {
    let t = tys();
    t.bunker.iter().position(|&b| b != 0 && b == ty)
}

/// Which post kind a building of type `ty` is (bunkers and the reactor).
fn kind_of(ty: i64) -> Option<u8> {
    let t = tys();
    if ty != 0 && ty == t.reactor && t.initiate != 0 {
        return Some(REACTOR);
    }
    post_kind(ty).map(|k| k as u8)
}

/// A post's crew type and full crew (tank bunkers: none).
fn crew_of(kind: u8) -> (i64, usize) {
    let t = tys();
    match kind {
        BATTLE => (t.conscript, t.cap),
        REACTOR => (t.initiate, t.rcap),
        // The dog type and count are per post (`Post::dog`, `want_dogs`).
        _ => (0, 0),
    }
}

/// `n` cells past `to` on the line from `from` (`toward` stops at `to`).
fn beyond(from: i64, to: i64, n: i64) -> i64 {
    let (dx, dy) = (cx(to) - cx(from), cy(to) - cy(from));
    let d = (dx * dx + dy * dy).isqrt().max(1);
    cell_at(cx(to) + dx * n / d, cy(to) + dy * n / d)
}

fn fill_rank(ty: i64) -> Option<usize> {
    tys().fill.iter().position(|&f| f != 0 && f == ty)
}

// ------------------------------------------------------------- State

#[derive(Clone, Copy)]
struct Post {
    // Survives swap removal and the move from proposed to actual cell.
    key: i64,
    next_ask: i32,
    last_missing: i32,
    #[cfg(not(feature = "play"))]
    logged_vacancies: i32,
    queued: bool,
    kind: u8,
    /// 0: none standing (a battle bunker's crew waits at `site`).
    bunker: i64,
    site: i64,
    zone: i32,
    crew: [i64; MAX_CREW],
    crew_n: usize,
    /// Last read: units inside (battle: `PassengerCount`; tank: on it).
    inside: i32,
    attempt: i32,
    last_enter: i32,
    filled_once: bool,
    /// The standing bunker's own cell, and whether its build-up is over.
    bunker_cell: i64,
    built: bool,
}

const POST_EMPTY: Post = Post { key: 0, next_ask: 0, last_missing: -1, #[cfg(not(feature = "play"))] logged_vacancies: -1, queued: false, kind: 0, bunker: 0, site: 0, zone: -1, crew: [0; MAX_CREW], crew_n: 0, inside: 0, attempt: 0, last_enter: 0, filled_once: false, bunker_cell: 0, built: false };

#[derive(Clone, Copy)]
enum Deferred {
    Plan,
    Bind(usize),
    Fill(usize),
    Decide,
}

pub struct State {
    deferred: Option<(i32, i32, Deferred)>,
    posts: [Post; MAX_POSTS],
    n: usize,
    /// The bunker wanted from production: kind (255 none), anchor, since.
    pending: u8,
    pending_at: i64,
    pending_since: i32,
    zones: [(i32, i32); MAX_AREAS],
    zones_n: usize,
    survey_at: i32,
    centres: [i64; MAX_AREAS],
    surveyed: bool,
    next_tank: i32,
    serial: i64,
    logged: i32,
    /// cap4: the seat (D1 log), next candidate frame, candidate lines.
    seat: usize,
    next_cand: i32,
    cand_logged: i32,
    /// our cloning vats stand (this think), and the next
    /// reactor candidate frame (D1 log).
    cloning: bool,
    #[cfg(not(feature = "play"))]
    next_rcand: i32,
    /// Reactor crew lines (`SC post rclaim`, `rask`), own budget (log
    /// builds only).
    #[cfg(not(feature = "play"))]
    rlogged: i32,
    // Stats.
    pub builds: [i32; KINDS],
    pub lost: [i32; KINDS],
    pub fills: i32,
    pub refills: i32,
    pub claims: i32,
    pub enters: i32,
    /// Frames a standing bunker had nobody inside, after its first fill.
    pub empty_frames: i32,
    pub asked: i32,
    /// Dog posts: our dog type (0: none), an enemy spy seen, spies possible.
    dog_ty: i64,
    spy_seen: bool,
    spies_possible: bool,
}

impl State {
    const EMPTY: Self = Self {
        deferred: None,
        posts: [POST_EMPTY; MAX_POSTS],
        n: 0,
        pending: 255,
        pending_at: 0,
        pending_since: 0,
        zones: [(0, 0); MAX_AREAS],
        zones_n: 0,
        survey_at: 0,
        centres: [0; MAX_AREAS],
        surveyed: false,
        next_tank: 0,
        serial: 0,
        logged: 0,
        seat: 0,
        next_cand: 0,
        cand_logged: 0,
        cloning: false,
        #[cfg(not(feature = "play"))]
        next_rcand: 0,
        #[cfg(not(feature = "play"))]
        rlogged: 0,
        builds: [0; KINDS],
        lost: [0; KINDS],
        fills: 0,
        refills: 0,
        claims: 0,
        enters: 0,
        empty_frames: 0,
        asked: 0,
        dog_ty: 0,
        spy_seen: false,
        spies_possible: false,
    };
}

const MAX_SEATS: usize = 8;
static mut STATE: [State; MAX_SEATS] = [const { State::EMPTY }; MAX_SEATS];

fn state(s: usize) -> &'static mut State {
    // SAFETY: single-threaded module; no reference is kept across calls.
    unsafe { &mut (*(&raw mut STATE))[s.min(MAX_SEATS - 1)] }
}

fn zone_at(cell: i64) -> i32 {
    charge(COST_GET);
    get(Cell(cell), Prop::Zone_Crusher).unwrap_or(-1) as i32
}

/// The zone around `cell` (a building's own cells may read none).
pub(super) fn zone_near(cell: i64) -> i32 {
    for (dx, dy) in [(0, 0), (2, 0), (-2, 0), (0, 2), (0, -2), (2, 2), (-2, -2)] {
        let z = zone_at(cell_at(cx(cell) + dx, cy(cell) + dy));
        if z >= 0 {
            return z;
        }
    }
    -1
}

impl State {
    // Restart when a new disconnected yard appears. Each zone counts
    // only its own samples, even where survey windows overlap.
    fn survey(&mut self, world: &WorldView) {
        let (list, n) = areas(world);
        if self.zones_n != n || (0..n).any(|i| (self.zones[i].0, self.centres[i]) != list[i]) {
            self.zones_n = n;
            self.survey_at = 0;
            self.surveyed = false;
            for (i, &(zone, centre)) in list[..n].iter().enumerate() {
                self.zones[i] = (zone, 0);
                self.centres[i] = centre;
            }
        }
        let w = 2 * SURVEY_HALF / SURVEY_STEP + 1;
        let total = n as i32 * (w * w) as i32;
        let end = (self.survey_at + SURVEY_PER_PASS).min(total);
        for i in self.survey_at..end {
            let i = i64::from(i);
            let k = (i / (w * w)) as usize;
            let (z, c) = list[k];
            let x = cx(c) - SURVEY_HALF + i % w * SURVEY_STEP;
            let y = cy(c) - SURVEY_HALF + i / w % w * SURVEY_STEP;
            if z >= 0 && x > 0 && y > 0 && zone_at(cell_at(x, y)) == z {
                self.zones[k].1 += 1;
            }
        }
        self.survey_at = end;
        self.surveyed = end == total;
    }

    fn area(&self, zone: i32) -> i64 {
        self.zones[..self.zones_n].iter().find(|r| r.0 == zone).map_or(0, |r| i64::from(r.1) * SURVEY_STEP * SURVEY_STEP)
    }

    fn quota(&self, zone: i32) -> i64 {
        entry::quota(self.area(zone))
    }

    fn crew_has(&self, h: i64) -> bool {
        self.posts[..self.n].iter().any(|p| p.crew[..p.crew_n].contains(&h))
    }

    fn log(&mut self, line: &Line) {
        if self.logged < LOG_MOST {
            self.logged += 1;
            line.log();
        }
    }

    /// a reactor crew line (each claim, ask and cancel); log
    /// builds only (call sites are `cfg`'d too, so the play build has
    /// neither the strings nor the count).
    #[cfg(not(feature = "play"))]
    fn rlog(&mut self, line: &Line) {
        if self.rlogged < RLOG_MOST {
            self.rlogged += 1;
            line.log();
        }
    }
}

/// Whether a unit of operation `op` may be taken for a bunker.
fn takeable(ops: &Ops, e: &super::Entry, any: bool) -> bool {
    if !e.can_take(OP_POST, ops.now) { return false; }
    let op = e.op;
    // ft/cap2: the shared rule (`claim::free`), plus this operation's
    // explicit pre-emption when any unit will do: the emergency force and
    // an attack gathering but not launched.
    crate::operations::claim::free(ops, e)
        || any && (op == OP_EMERGENCY || op == OP_ATTACK && !ops.ops[OP_ATTACK as usize].launched)
}

/// Operations phase, before the allocation (lib.rs): bunkers seen, units
/// bound and re-bound, fills, crews, production's wanted bunker and asks.
pub fn plan(s: usize, ops: &mut Ops, world: &WorldView, prod: &mut Prod, exec: &mut Exec, frame: i32) {
    if world.home == 0 {
        return;
    }
    let t = tys();
    if t.bunker == [0, 0] && t.reactor == 0 {
        return;
    }
    // Its units are not lent, stolen or released (`OpState::engaged`).
    ops.ops[OP_POST as usize].launched = true;
    let st = state(s);
    st.seat = s;
    st.survey(world);
    // the reactor crews follow our cloning vats, working ones
    // only (not building up, not being sold; a failed read: closed).
    const _: () = assert!(post_logic::MODE_ADVANCE == crate::logic::M_ADVANCE && post_logic::MODE_ENGAGE == crate::logic::M_ENGAGE && post_logic::MODE_RETREAT == crate::logic::M_RETREAT);
    const _: () = assert!(post_logic::MISSION_CONSTRUCTION == Mission::Construction as i64 && post_logic::MISSION_SELLING == Mission::Selling as i64);
    let mut missions = [None; 4];
    let mut nv = 0;
    for b in world.own_bld[..world.own_bld_len].iter().filter(|b| b.ty != 0 && t.cloning.contains(&b.ty)) {
        if nv < missions.len() {
            charge(COST_GET);
            missions[nv] = get(Techno(b.handle), Prop::Mission).ok();
            nv += 1;
        }
    }
    charge(COST_STEP * world.own_bld_len as i64 / 4);
    let cloning = post_logic::vats_open(&missions[..nv]);
    if cloning != st.cloning {
        st.cloning = cloning;
        #[cfg(not(feature = "play"))]
        st.log(Line::new().text("SC post cloning f=").num(i64::from(frame)).kv("on", i64::from(cloning)));
    }
    // Closed: the reactor crews' unconsumed initiate asks go (an ask lives
    // 900 frames; a stale one would still be trained).
    if !cloning && t.initiate != 0 {
        let dropped = production::stop_training(prod, |a| post_logic::ask_stays(a.ty, a.op, t.initiate, OP_POST, false));
        #[cfg(not(feature = "play"))]
        if dropped > 0 {
            st.rlog(Line::new().text("SC post rask f=").num(i64::from(frame)).text(" cancel").kv("asks", i64::from(dropped)));
        }
        #[cfg(feature = "play")]
        let _ = dropped;
    }
    sync_posts(st, world, frame);
    dog_posts(st, world, frame);
    let vats = missions[..nv].iter().filter(|m| post_logic::vats_open(core::slice::from_ref(*m))).count();
    st.deferred = None;
    if !crate::breaker::admit(110_000) {
        st.deferred = Some((frame, world.frame, Deferred::Bind(vats)));
        return;
    }
    bind(st, ops, world, prod, frame);
    if !crate::breaker::admit(100_000) {
        st.deferred = Some((frame, world.frame, Deferred::Fill(vats)));
        return;
    }
    fill_posts(st, ops, world, prod, frame, vats);
    if crate::breaker::admit(120_000) {
        decide(st, ops, world, prod, frame);
    } else {
        st.deferred = Some((frame, world.frame, Deferred::Decide));
    }
    publish(st, prod, exec);
}

fn bind(st: &mut State, ops: &mut Ops, world: &WorldView, prod: &Prod, frame: i32) {
    if st.pending == TANK && frame - st.pending_since > BUILD_WAIT {
        if let Some(i) = st.posts[..st.n].iter().position(|p| p.kind == TANK && p.bunker == 0) {
            st.n -= 1;
            st.posts[i] = st.posts[st.n];
        }
        st.pending = 255;
    }
    bind_crews(st, ops, world, prod, frame);
}

fn fill_posts(st: &mut State, ops: &mut Ops, world: &WorldView, prod: &mut Prod, frame: i32, vats: usize) {
    let t = tys();
    let queued = t.reactor != 0 && prod.queued(crate::econ::K_BUILDING) == t.reactor;
    for p in &mut st.posts[..st.n] { p.queued &= queued; }
    reconcile_reactors(st, frame, prod, vats);
    fill(st, ops, world, prod, frame, vats);
    #[cfg(not(feature = "play"))]
    reactor_cands(st, frame);
}

pub fn defer_plan(s: usize, view: i32, frame: i32) {
    state(s).deferred = Some((frame, view, Deferred::Plan));
}

// Resume only the unfinished suffix after tactics and before production.
// Recheck current membership in fill/decide, including launched attacks.
pub fn resume(s: usize, ops: &mut Ops, world: &WorldView, prod: &mut Prod, exec: &mut Exec, frame: i32, phase: i32) {
    let st = state(s);
    let Some(step) = post_logic::resume_step(&mut st.deferred, frame, phase, world.frame, ops.now) else { return };
    if matches!(step, Deferred::Plan) {
        if crate::breaker::admit(150_000) {
            plan(s, ops, world, prod, exec, frame);
        }
        return;
    }
    if let Deferred::Bind(vats) | Deferred::Fill(vats) = step {
        if !crate::breaker::admit(150_000) { return; }
        if matches!(step, Deferred::Bind(_)) {
            bind(st, ops, world, prod, frame);
            if !crate::breaker::admit(100_000) {
                st.deferred = Some((frame, world.frame, Deferred::Fill(vats)));
                return;
            }
        }
        fill_posts(st, ops, world, prod, frame, vats);
    }
    if crate::breaker::admit(120_000) {
        decide(st, ops, world, prod, frame);
    } else {
        st.deferred = Some((frame, world.frame, Deferred::Decide));
    }
    publish(st, prod, exec);
}

fn publish(st: &State, prod: &mut Prod, exec: &mut Exec) {
    let t = tys();
    sample!("post_bound", st.posts[..st.n].iter().map(|p| p.crew_n as i32).sum::<i32>());
    sample!("post_enters", st.enters);
    let rebuild = st.posts[..st.n].iter().any(|p| p.kind == REACTOR && p.bunker == 0 && p.crew_n > 0);
    exec.post_count = 0;
    prod.reactor_wanted = if rebuild { t.reactor } else { 0 }; // Waiting crews need a new reactor even without vats.
    for p in &st.posts[..st.n] {
        if p.kind == TANK && p.crew_n > 0 {
            exec.post_tanks[exec.post_count] = p.crew[0];
            exec.post_count += 1;
        }
    }

    prod.post_build = match st.pending {
        TANK if st.posts[..st.n].iter().any(|p| p.kind == TANK && p.bunker == 0 && p.crew_n == 0) => (0, 0, 0, 0),
        255 => (0, 0, 0, 0),
        k => (t.bunker[k as usize], st.pending_at, BUILD_PRIORITY, st.pending_since + BUILD_WAIT),
    };
}

/// Bunkers that fell, and new ones (a battle bunker near a waiting crew's
/// site takes that crew).
fn sync_posts(st: &mut State, world: &WorldView, frame: i32) {
    let blds = &world.own_bld[..world.own_bld_len];
    let mut k = 0;
    while k < st.n {
        let p = st.posts[k];
        if p.bunker != 0 && !blds.iter().any(|b| b.handle == p.bunker) {
            st.lost[p.kind as usize] += 1;
            st.log(Line::new().text("SC post lost f=").num(i64::from(frame)).text(" ").text(KIND_NAMES[p.kind as usize]).text(" at ").cell(p.site).kv("crew", p.crew_n as i64));
            if p.kind == TANK || p.kind == DOG {
                // The tank (the dogs) go back to the pool (`bind_crews`).
                st.posts[k] = st.posts[st.n - 1];
                st.n -= 1;
                continue;
            }
            st.posts[k].bunker = 0;
            st.posts[k].inside = 0;
        }
        k += 1;
    }
    for b in blds {
        let Some(kind) = kind_of(b.ty) else { continue };
        if st.posts[..st.n].iter().any(|p| p.bunker == b.handle) {
            continue;
        }
        // A new reactor takes the nearest waiting reactor crew, wherever
        // it stood; a battle bunker one within `SITE_CELLS` of its site.
        let zone = zone_near(b.cell);
        let at = st.posts[..st.n]
            .iter()
            .enumerate()
            .filter(|(_, p)| p.kind == kind && p.bunker == 0 && match kind { TANK => p.zone == zone, REACTOR => true, _ => dist2(p.site, b.cell) <= SITE_CELLS * SITE_CELLS })
            .min_by_key(|(_, p)| dist2(p.site, b.cell))
            .map(|(k, _)| k);
        let k = match at {
            Some(k) => k,
            None if st.n < MAX_POSTS => {
                st.posts[st.n] = Post { kind, site: b.cell, zone, ..POST_EMPTY };
                st.n += 1;
                st.n - 1
            }
            None => continue,
        };
        st.posts[k].bunker = b.handle;
        st.posts[k].queued = false;
        st.posts[k].zone = zone_near(b.cell);
        st.posts[k].site = b.cell;
        st.posts[k].last_enter = 0;
        st.posts[k].bunker_cell = b.cell;
        st.posts[k].built = false;
        if st.pending == kind && (kind != TANK || at.is_some()) {
            st.pending = 255;
        }
        let zone = st.posts[k].zone;
        st.log(Line::new().text("SC post up f=").num(i64::from(frame)).text(" ").text(KIND_NAMES[kind as usize]).text(" at ").cell(b.cell).kv("zone", i64::from(zone)).kv("crew", st.posts[k].crew_n as i64));
    }
}

/// Dog posts at the key buildings (see module docs).
fn dog_posts(st: &mut State, world: &WorldView, frame: i32) {
    let t = tys();
    if frame < DOG_FROM {
        return;
    }
    if t.spy != 0 && !st.spy_seen && world.enemy_units().iter().any(|e| e.ty == t.spy) {
        st.spy_seen = true;
        st.log(Line::new().text("SC post spy f=").num(i64::from(frame)).text(" second dogs"));
    }
    if !st.spies_possible {
        st.spies_possible = st.spy_seen || world.en_bld[..world.en_bld_len].iter().any(|b| b.ty != 0 && t.allied.contains(&b.ty));
    }
    charge(COST_STEP * (world.en_len + world.en_bld_len + world.own_bld_len) as i64 / 4);
    if !st.spies_possible {
        return;
    }
    let blds = &world.own_bld[..world.own_bld_len];
    if st.dog_ty == 0 {
        st.dog_ty = (0..2).find(|&k| t.dogs[k] != 0 && blds.iter().any(|b| b.ty == t.barracks[k])).map_or(0, |k| t.dogs[k]);
        if st.dog_ty == 0 {
            return;
        }
    }
    let enemy = world.enemies[..world.enemies_len].iter().filter(|e| e.base != 0).min_by_key(|e| dist2(e.base, world.home)).map_or(0, |e| e.base);
    for b in blds {
        if b.ty == 0 || !t.key.contains(&b.ty) || st.posts[..st.n].iter().any(|p| p.kind == DOG && p.bunker == b.handle) {
            continue;
        }
        if st.n >= MAX_POSTS {
            break;
        }
        // Away from the base centre; the yard (at the centre) toward the
        // enemy.
        let from = if dist2(b.cell, world.home) <= 4 { if enemy != 0 { beyond(enemy, b.cell, 0) } else { b.cell } } else { world.home };
        let site = if dist2(b.cell, world.home) <= 4 && enemy != 0 { toward(b.cell, enemy, DOG_CELLS + 1) } else { beyond(from, b.cell, DOG_CELLS) };
        st.posts[st.n] = Post { kind: DOG, bunker: b.handle, bunker_cell: b.cell, site, zone: zone_near(b.cell), built: true, ..POST_EMPTY };
        st.n += 1;
        st.log(Line::new().text("SC post up f=").num(i64::from(frame)).text(" dog at ").cell(site).text(" for ").cell(b.cell));
    }
}

/// Dogs a dog post wants: 1, 2 once a spy was seen.
fn want_dogs(st: &State) -> usize {
    if st.spy_seen { 2 } else { 1 }
}

fn crew_lookup(st: &State, world: &WorldView) -> post_logic::Handles<512> {
    let mut units = post_logic::Handles::EMPTY;
    if st.posts[..st.n].iter().any(|p| p.crew_n > 0) {
        for (i, u) in world.own_units().iter().enumerate() { units.add(u.handle, i); }
    }
    units
}

/// Drop dead members and rebind survivors, including crew that returned
/// to the roster after a building fell.
fn bind_crews(st: &mut State, ops: &mut Ops, world: &WorldView, prod: &Prod, frame: i32) {
    if st.n == 0 {
        // A vanished post can still have members in the roster.
        for e in &mut ops.roster[..ops.len] {
            if e.op == OP_POST { e.rebind_post(false, world.frame, frame); }
        }
        charge(COST_STEP * (ops.len * 4) as i64);
        return;
    }
    let own = world.own_units();
    let lookup = crew_lookup(st, world);
    for p in st.posts[..st.n].iter_mut() {
        let mut j = 0;
        while j < p.crew_n {
            let h = p.crew[j];
            let seen = lookup.get(h).is_some_and(|i| own[i].hp > 0);
            // Inside a battle bunker it is off the map: ask the engine.
            let alive = seen || ops.detached.entries().iter().any(|e| e.handle == h && e.purpose == OP_POST)
                || (matches!(p.kind, BATTLE | REACTOR) && get(Techno(h), Prop::Health).is_ok_and(|hp| hp > 0));
            if !alive {
                if p.kind == TANK {
                    p.attempt = 0;
                    p.last_enter = 0;
                    p.inside = 0;
                }
                p.crew[j] = p.crew[p.crew_n - 1];
                p.crew_n -= 1;
                continue;
            }
            j += 1;
        }
        charge(COST_STEP * (p.crew_n * own.len()) as i64 / 8 + COST_GET * p.crew_n as i64);
    }
    // Adopt an existing link before looking for spares. Repair persists
    // after installation. Guard on the foundation alone is ambiguous.
    let mut sites = crate::shared_grid::MapIndex::EMPTY;
    let mut pending = 0u32;
    for (i, p) in st.posts[..st.n].iter().enumerate() {
        if p.kind != TANK || p.bunker == 0 || p.inside > 0 { continue; }
        charge(COST_GET);
        if get(Techno(p.bunker), Prop::Mission) != Ok(Mission::Repair as i64) { continue; }
        charge(COST_STEP * own.len() as i64);
        sites.add(i, cx(p.bunker_cell), cy(p.bunker_cell), 0);
        pending |= 1 << i;
    }
    if pending != 0 {
        let (w, h) = tys().foot;
        for u in own {
            if u.moving || u.mission != Mission::Guard as i8 || fill_rank(u.ty).is_none() { continue; }
            for i in sites.near(cx(u.cell), cy(u.cell), w.max(h)) {
                let p = &mut st.posts[i];
                if pending & (1 << i) == 0 || !on_foundation(u.cell, p.bunker_cell) { continue; }
                p.crew[0] = u.handle;
                p.crew_n = 1;
                p.attempt = 0;
                pending &= !(1 << i);
            }
            if pending == 0 { break; }
        }
    }
    let mut posts = post_logic::Handles::<256>::EMPTY;
    for (i, p) in st.posts[..st.n].iter().enumerate() {
        for &h in &p.crew[..p.crew_n] { posts.add(h, i); }
    }
    for k in 0..ops.len {
        let h = ops.roster[k].handle;
        let crew = posts.get(h).map(|i| &st.posts[i]);
        let e = &mut ops.roster[k];
        if let Some(p) = crew {
            if e.plan_id != 0 && e.purpose != OP_POST { continue; }
            if e.purpose == OP_POST && !prod.ledger.asks().iter().any(|a| a.plan_id == e.plan_id && a.site == p.key) {
                // A reactor merge ends the old assignment before adopting the new site.
                e.invalidate(frame);
            }
            if e.plan_id == 0 && let Some(a) = prod.ledger.asks().iter().find(|a|
                a.op == OP_POST && a.site == p.key && a.role == p.kind && a.ty == e.ty) {
                #[cfg(not(feature = "play"))]
                let from = e.op;
                e.publish_birth(OP_POST,a.plan_id,p.kind,world.frame,||true);
                #[cfg(not(feature = "play"))]
                if e.plan_id == a.plan_id {
                    // Enrollment in an existing crew is not another order completion.
                    e.seq = 0;
                    e.ask_id = a.id;
                    crate::earmark_log::crew_enrollment(e, from, p.key);
                }
            }
        }
        e.rebind_post(crew.is_some(), world.frame, frame);
    }
    charge(COST_STEP * (ops.len * 4) as i64);
}

/// crews waiting for a reactor move into standing
/// reactors with open places (with or without the vats), before `fill`
/// claims or asks for anyone; reactor posts with no reactor and nobody waiting are dropped.
fn reconcile_reactors(st: &mut State, frame: i32, prod: &Prod, vats: usize) {
    let mut view = [(false, 0usize); MAX_POSTS];
    let mut at = [0usize; MAX_POSTS];
    let mut n = 0;
    for (k, p) in st.posts[..st.n].iter().enumerate() {
        if p.kind == REACTOR {
            let reserved = if p.bunker != 0 {
                prod.ledger.reserved(OP_POST, p.key, REACTOR, tys().initiate, frame, vats)
            } else { 0 };
            view[n] = (p.bunker != 0, p.crew_n + reserved);
            at[n] = k;
            n += 1;
        }
    }
    charge(COST_STEP * st.n as i64);
    if n == 0 {
        return;
    }
    let mut moves = [(0usize, 0usize, 0usize); 2 * MAX_POSTS];
    let m = post_logic::reactor_merge(&view[..n], tys().rcap, &mut moves);
    for &(from, to, k) in &moves[..m] {
        let (from, to) = (at[from], at[to]);
        for _ in 0..k {
            let src = &mut st.posts[from];
            if src.crew_n == 0 {
                break;
            }
            src.crew_n -= 1;
            let h = src.crew[src.crew_n];
            let dst = &mut st.posts[to];
            if dst.crew_n < MAX_CREW {
                dst.crew[dst.crew_n] = h;
                dst.crew_n += 1;
            }
        }
        st.posts[to].last_enter = 0;
        #[cfg(not(feature = "play"))]
        {
            let (site, into) = (st.posts[from].site, st.posts[to].site);
            st.rlog(Line::new().text("SC post rmerge f=").num(i64::from(frame)).text(" from ").cell(site).text(" to ").cell(into).kv("crew", k as i64));
        }
    }
    let mut k = st.n;
    while k > 0 {
        k -= 1;
        let p = st.posts[k];
        if p.kind == REACTOR && !p.queued && post_logic::reactor_post_dead(p.bunker != 0, p.crew_n) {
            st.posts[k] = st.posts[st.n - 1];
            st.n -= 1;
        }
    }
    let _ = frame;
}

/// Tank bunkers without a tank take one; battle crews are claimed up to
/// full. Production is asked for what is missing.
fn fill(st: &mut State, ops: &mut Ops, world: &WorldView, prod: &mut Prod, frame: i32, vats: usize) {
    let t = tys();
    let waiting = st.posts[..st.n].iter().any(|p| p.kind == REACTOR && p.bunker == 0);
    if t.reactor != 0 && prod.queued(crate::econ::K_BUILDING) == t.reactor && st.n < MAX_POSTS
        && post_logic::queued_reserve(t.rcap, st.cloning, waiting) > 0 {
        st.posts[st.n] = Post { kind: REACTOR, queued: true, site: world.home, ..POST_EMPTY };
        st.n += 1;
    }
    // Invalidate only vanished sites. The site's key survives placement.
    prod.ledger.retain(|a| a.op != OP_POST || a.site == 0 || st.posts[..st.n].iter().any(|p| p.key == a.site));
    for p in &mut st.posts[..st.n] {
        if p.key == 0 {
            st.serial += 1;
            p.key = st.serial;
        }
    }
    if st.n == 0 { return; }
    let mut spares = post_logic::Spares::EMPTY;
    let mut indexed = false;
    for i in 0..st.n {
        let p = st.posts[i];
        let (crew_ty, crew_n) = if p.kind == DOG { (st.dog_ty, want_dogs(st)) } else { crew_of(p.kind) };
        let (want, any) = match p.kind {
            TANK => (1usize, true),
            DOG => (crew_n, false),
            // idle initiates go into a standing reactor with or without
            // the vats; only the asks below follow the vats.
            _ => (post_logic::crew_want(p.kind, crew_n, p.crew_n, p.bunker != 0), false),
        };
        let mut have = p.crew_n;
        let reserved = if p.kind == REACTOR {
            prod.ledger.reserved(OP_POST, p.key, p.kind, crew_ty, frame, vats)
        } else { 0 };
        let need = want.saturating_sub(reserved + have);
        if need > 0 && !indexed {
            indexed = true;
            for (k, e) in ops.roster[..ops.len].iter().enumerate() {
                let u = &world.own[e.idx as usize];
                if u.handle != e.handle || u.hp < 50 || u.carried || e.repair_until > frame { continue; }
                // During this pass transfers only remove candidates. A tank
                // may also come from a gathering attack, emergency or AA.
                let crew = u.ty == t.conscript || u.ty == t.initiate || u.ty == st.dog_ty;
                let tank = t.fill.contains(&u.ty);
                if (crew || tank) && (takeable(ops, e, tank)
                    || tank && e.op == OP_AA && e.can_take(OP_POST, ops.now)) {
                    spares.add(k, cx(u.cell), cy(u.cell));
                }
            }
        }
        let mut picks = None;
        while have < want.saturating_sub(reserved) {
            // After accepting a spare, let later reactors in this zone
            // fill their partial batches before breaking another full one.
            if p.kind == REACTOR && vats > 0 && have > p.crew_n
                && post_logic::remainder(want, have, reserved, vats) == 0
                && st.posts[i + 1..st.n].iter().any(|q| {
                    if q.kind != REACTOR || q.bunker == 0 || q.zone != p.zone || q.crew_n >= crew_n {
                        return false;
                    }
                    let incoming = prod.ledger.reserved(OP_POST, q.key, REACTOR, crew_ty, frame, vats);
                    post_logic::remainder(crew_n, q.crew_n, incoming, vats) > 0
                })
            {
                break;
            }
            // Nearest takeable unit of the best rank in the bunker's area.
            let choices = picks.get_or_insert_with(|| spares.picks(cx(p.site), cy(p.site), need, |k, d| {
                let e = &ops.roster[k];
                // A nearby mobile AA tank is a last resort for an existing
                // vacancy. The AA planner drops members reassigned here.
                let aa = p.kind == TANK && p.bunker != 0 && e.op == OP_AA;
                if !(aa && e.can_take(OP_POST, ops.now) || takeable(ops, e, any)) {
                    return None;
                }
                // A reactor takes idle initiates only: not from a home
                // guard (or any lender) that is fighting.
                if p.kind == REACTOR && !post_logic::reactor_takes(true, ops.ops[e.op as usize].squad.mode) {
                    return None;
                }
                let u = &world.own[e.idx as usize];
                if p.zone >= 0 && u.zone >= 0 && u.zone != p.zone {
                    return None;
                }
                let rank = if p.kind == TANK {
                    match fill_rank(u.ty) {
                        Some(r) => r,
                        None => return None,
                    }
                } else if u.ty == crew_ty {
                    0
                } else {
                    return None;
                };
                if aa && (d > 12 * 12 || u.zone != p.zone || u.ty != t.fill[0]) {
                    return None;
                }
                Some((aa, rank))
            }));
            let best = choices[have - p.crew_n];
            charge(COST_STEP * ops.len as i64);
            if best.3 == usize::MAX {
                break;
            }
            let e = &mut ops.roster[best.3];
            if !e.transfer(OP_POST, world.frame, frame) { break; }
            let h = e.handle;
            let post = &mut st.posts[i];
            post.crew[post.crew_n] = h;
            post.crew_n += 1;
            have += 1;
            st.claims += 1;
            #[cfg(not(feature = "play"))]
            if p.kind == REACTOR {
                let cloning = i64::from(st.cloning);
                st.rlog(Line::new().text("SC post rclaim f=").num(i64::from(frame)).text(" at ").cell(p.site).kv("unit", h).kv("cloning", cloning));
            }
            if p.kind == TANK {
                if p.filled_once {
                    st.refills += 1;
                } else {
                    st.fills += 1;
                }
                let u = &world.own[ops.roster[best.3].idx as usize];
                // Let the engine finish undocking a new vehicle. An Enter
                // during the factory exit can strand it inside the building.
                if crate::tactics::near_factory(world, u.cell).is_some() {
                    st.posts[i].last_enter = frame;
                }
                let ty = u.ty;
                fill_cands(st.seat, ops, world, &p, any, ty, frame);
                let mut buf = [0u8; 32];
                let name = vera20k_sdk::name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut buf).unwrap_or("?");
                let mut line = Line::new();
                line.text("SC post fill f=").num(i64::from(frame)).text(" tank at ").cell(p.site).text(" ty=");
                line.text(name).kv("refill", i64::from(p.filled_once));
                st.log(&line);
            }
        }
        let ty = if p.kind == TANK { t.fill[0] } else { crew_ty };
        let target = if p.queued { crew_n } else { want };
        let missing = target.saturating_sub(have) as i32;
        let n = if p.kind == TANK && missing > 0 {
            i32::from(prod.queued(crate::econ::K_VEHICLE) != ty && local_factory(world, p.zone).is_some())
        } else if p.kind == REACTOR && vats > 0 {
            (missing + vats as i32) / (1 + vats as i32)
        } else { post_logic::dedicated(p.kind, missing, st.cloning) };
        let refresh = ty != 0 && (frame >= p.next_ask || n != p.last_missing);
        if refresh {
            prod.ledger.refresh(OP_POST, p.key, p.kind, ty, n, if p.kind == TANK { 150 } else { ASK_PRIORITY }, frame);
            st.asked += n;
            st.posts[i].next_ask = frame + ASK_EVERY;
            st.posts[i].last_missing = n;
        }
        #[cfg(not(feature = "play"))]
        if p.kind == REACTOR && (refresh || p.logged_vacancies != missing) {
            st.posts[i].logged_vacancies = missing;
            let mut line = Line::new();
            line.text("SC post rask f=").num(i64::from(frame)).text(" ask")
                .kv("site", p.key).kv("have", have as i64).kv("target", target as i64)
                .kv("missing", missing.into()).kv("train", n.into())
                .kv("cloning", st.cloning.into()).kv("refresh", refresh.into()).kv("reserved", reserved as i64);
            st.rlog(&line);
        }
    }
}

/// cap4 item 1 (Gatling tanks; a Rhino or Prism tank only
/// when we hold one of another side; never a Lasher): a tank bunker's
/// fill as candidates, one per type (Gatling, Rhino, Prism, Lasher): n
/// takeable in the bunker's area, val its cost, bud all of that type we
/// have, def the distance (cells) of the nearest; the pick `sel`, the
/// Lasher rejected as excluded.
fn fill_cands(s: usize, ops: &Ops, world: &WorldView, p: &Post, any: bool, picked: i64, frame: i32) {
    if cfg!(feature = "play") {
        return;
    }
    use crate::botlog::{Act, Fam, Reject};
    let t = tys();
    let types = [t.fill[0], t.fill[1], t.fill[2], t.lasher];
    let mut c = [crate::engage_log::Choice::new(Fam::Bunker, Act::Tank); 4];
    let mut counts = [(0i64, 0i64, i64::MAX); 4];
    for e in &ops.roster[..ops.len] {
        let u = &world.own[e.idx as usize];
        if u.handle != e.handle || u.ty == 0 { continue; }
        for (i, &ty) in types.iter().enumerate() {
            if u.ty != ty { continue; }
            let (n, all, near) = &mut counts[i];
            *all += 1;
            if takeable(ops, e, any) && !u.carried && (p.zone < 0 || u.zone < 0 || u.zone == p.zone) {
                *n += 1;
                *near = (*near).min(dist(u.cell, p.site));
            }
        }
    }
    for (i, &ty) in types.iter().enumerate() {
        let (n, all, near) = counts[i];
        let x = &mut c[i];
        x.n = n;
        x.net = n;
        x.val = i64::from(crate::util::type_info(ty).cost);
        x.bud = all;
        x.def = if near == i64::MAX { -1 } else { near };
        x.sel = ty != 0 && ty == picked;
        x.rej = if i == 3 { Reject::Excl } else if n == 0 { Reject::Res } else { Reject::Low };
    }
    charge(COST_STEP * 4 * ops.len as i64);
    crate::engage_log::choice(s, frame, p.site, 0, &c);
}

/// Building the cloning vats for the reactor crews is the
/// model's choice: the standing reactors' open crew places as two
/// candidates, `go` with the vats and `hold` without: n the open places,
/// net the initiates to train, val the power they add, bud their cost,
/// pri the cost per 100 power, def the standing reactors (x8), en whether
/// our vats work (`post_logic::FLAG` or 0); `sel` is the case we are in. Kind (`dur`) `REACTOR`.
#[cfg(not(feature = "play"))]
fn reactor_cands(st: &mut State, frame: i32) {
    if frame < st.next_rcand {
        return;
    }
    let t = tys();
    let (mut reactors, mut crew) = (0i64, 0i64);
    for p in st.posts[..st.n].iter().filter(|p| p.kind == REACTOR && p.bunker != 0) {
        reactors += 1;
        crew += p.crew_n.max(p.inside.max(0) as usize) as i64;
    }
    if reactors == 0 {
        return;
    }
    st.next_rcand = frame + CAND_EVERY;
    use crate::botlog::{Act, Fam, Reject};
    let v = post_logic::reactor_value(reactors, crew, t.rcap as i64, i64::from(crate::util::type_info(t.initiate).cost), t.rpower);
    let mut c = [crate::engage_log::Choice::new(Fam::Bunker, Act::Go), crate::engage_log::Choice::new(Fam::Bunker, Act::Hold)];
    for (k, x) in c.iter_mut().enumerate() {
        let vats = k == 0;
        x.n = v.open;
        x.net = if vats { v.train_clone } else { v.train_plain };
        x.val = v.power;
        x.bud = if vats { v.cost_clone } else { v.cost_plain };
        x.pri = if vats { v.per100_clone } else { v.per100_plain };
        // Scaled for `feat_logic::pack` (`lg(x / 8)`): raw 1-3 and 0/1
        // all packed to 0.
        x.def = post_logic::feat_count(v.reactors);
        x.en = post_logic::feat_flag(st.cloning);
        x.sel = vats == st.cloning;
        x.rej = if vats { Reject::Res } else { Reject::Low };
    }
    charge(COST_STEP * st.n as i64);
    crate::engage_log::choice(st.seat, frame, 0, i64::from(REACTOR), &c);
    if st.cand_logged < CAND_LOG_MOST {
        st.cand_logged += 1;
        (Line::new().text("SC post rcand f=").num(i64::from(frame)).kv("reactors", v.reactors).kv("open", v.open).kv("power", v.power).kv("cost_clone", v.cost_clone).kv("cost_plain", v.cost_plain).kv("cloning", i64::from(st.cloning))).log();
    }
}

/// cap4 item 1: the ground areas we hold (the limit is per
/// position, "每片阵地根据面积允许有几个"; only completely separate land is
/// another area): the home area, then the area of every other yard of
/// ours, each with its centre (the yard).
const MAX_AREAS: usize = 4;

fn areas(world: &WorldView) -> ([(i32, i64); MAX_AREAS], usize) {
    let mut out = [(-1i32, 0i64); MAX_AREAS];
    out[0] = (world.home_zone, world.home);
    let mut n = 1;
    for b in &world.own_bld[..world.own_bld_len] {
        if n == MAX_AREAS {
            break;
        }
        if b.flags & crate::util::F_YARD == 0 || dist2(b.cell, world.home) <= 9 {
            continue;
        }
        let z = zone_near(b.cell);
        if z >= 0 && !out[..n].iter().any(|a| a.0 == z) {
            out[n] = (z, b.cell);
            n += 1;
        }
    }
    (out, n)
}

/// Candidate log period (cap4: the counts and fill types go to the D1 log
/// as candidates; the rule's pick is `sel`).
const CAND_EVERY: i32 = 900;

/// The next bunker, one at a time: a battle bunker whose crew waits for a
/// new one, else a new bunker where an area's quota allows (a tank bunker
/// only with a spare filler in that area; a battle bunker only with
/// money for it and its full crew).
fn decide(st: &mut State, ops: &mut Ops, world: &WorldView, prod: &mut Prod, frame: i32) {
    let t = tys();
    if st.pending != 255 {
        if frame - st.pending_since > BUILD_WAIT {
            st.pending = 255;
        } else {
            return;
        }
    }
    if frame < MIN_FRAME || !st.surveyed {
        return;
    }
    // Rebuild for a waiting crew, once no armed enemy stands near the site
    // (smoke d-bbunk-lost sweep: rebuilt under the attackers' guns, a
    // bunker fell again within 120-330 frames, three times a run).
    if prod.post_ok[BATTLE as usize] {
        let hot = |site: i64| crate::grid_build::nearby(world, cx(site), cy(site), REBUILD_CLEAR).map(|i| &world.en[i]).any(|e| e.armed && !e.air && dist2(e.cell, site) <= REBUILD_CLEAR * REBUILD_CLEAR);
        charge(COST_STEP * world.en_len as i64 / 4);
        if let Some(p) = st.posts[..st.n].iter().find(|p| p.kind == BATTLE && p.bunker == 0 && !hot(p.site)) {
            st.pending = BATTLE;
            st.pending_at = p.site;
            st.pending_since = frame;
            return;
        }
    }
    let enemy = world.enemies[..world.enemies_len].iter().filter(|e| e.base != 0).min_by_key(|e| dist2(e.base, world.home)).map_or(0, |e| e.base);
    let (list, n_areas) = areas(world);
    let log_cands = frame >= st.next_cand;
    if log_cands {
        st.next_cand = frame + CAND_EVERY;
    }
    for &(zone, centre) in &list[..n_areas] {
        if !crate::commit::room(90_000) { return; }
        let quota = st.quota(zone);
        let home_area = zone == world.home_zone;
        let count = |st: &State, kind: u8| st.posts[..st.n].iter().filter(|p| p.kind == kind && (p.zone == zone || home_area && p.zone < 0)).count() as i64;
        let (tanks, battles) = (count(st, TANK), count(st, BATTLE));
        let anchor_for = |kind: u8, k: i64| -> i64 {
            if enemy == 0 {
                return centre;
            }
            let front = toward(centre, enemy, (world.home_radius * 2 / 3).clamp(5, 10) - i64::from(kind) * 2);
            // Alternate sides across the front, 4 cells apart.
            let (dx, dy) = (cx(enemy) - cx(centre), cy(enemy) - cy(centre));
            let d = dist(enemy, centre).max(1);
            let side = 4 * ((k + 1) / 2) * if k % 2 == 0 { 1 } else { -1 };
            cell_at(cx(front) - dy * side / d, cy(front) + dx * side / d)
        };
        // Include gathering units but never a launched attack.
        let at = anchor_for(TANK, tanks);
        let mut spare = 0;
        let mut best = None;
        for (i, e) in ops.roster[..ops.len].iter().enumerate() {
            let u = &world.own[e.idx as usize];
            if u.handle != e.handle || u.zone != zone || u.hp < 50 || u.carried || e.repair_until > frame
                || !entry::spare(takeable(ops, &e, true), st.crew_has(u.handle)) {
                continue;
            }
            if let Some(rank) = fill_rank(u.ty) {
                spare += 1;
                let key = (rank, dist2(u.cell, at), i);
                best = Some(best.map_or(key, |old| key.min(old)));
            }
        }
        charge(COST_STEP * ops.len as i64);
        if log_cands && prod.post_ok[TANK as usize] {
            count_cands(st, world, TANK, zone, quota, tanks, spare, anchor_for(TANK, tanks), frame);
        }
        if prod.post_ok[TANK as usize] && zone >= 0 && tanks < quota && st.n < MAX_POSTS
            && !st.posts[..st.n].iter().any(|p| p.kind == TANK && p.inside == 0) {
            let factory = if best.is_none() { local_factory(world, zone) } else { None };
            let i = match entry::prepare(best.map(|(_, _, i)| i), factory) {
                entry::Plan::Reserve(i) => i,
                entry::Plan::Train(factory) => {
                    request_tank(st, prod, factory, frame, t.fill[0]);
                    continue;
                }
                entry::Plan::Wait => continue,
            };
            let ty = world.own[ops.roster[i].idx as usize].ty;
            let mut post = Post { kind: TANK, zone, site: at, crew_n: 1, ..POST_EMPTY };
            fill_cands(st.seat, ops, world, &post, true, ty, frame);
            let e = &mut ops.roster[i];
            if !e.transfer(OP_POST, world.frame, frame) { continue; }
            post.crew[0] = e.handle;
            st.posts[st.n] = post;
            st.n += 1;
            st.claims += 1;
            st.fills += 1;

            let mut buf = [0u8; 32];
            let name = vera20k_sdk::name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut buf).unwrap_or("?");
            st.log(Line::new().text("SC post reserve f=").num(i64::from(frame)).text(" ty=").text(name));
            let k = tanks;
            st.pending = TANK;
            st.pending_at = at;
            st.pending_since = frame;
            st.builds[TANK as usize] += 1;
            st.log(Line::new().text("SC post build f=").num(i64::from(frame)).text(" tank at ").cell(st.pending_at).kv("zone", i64::from(zone)).kv("area", st.area(zone)).kv("quota", quota).kv("have", k).kv("spare", spare));
            return;
        }
        if prod.post_ok[BATTLE as usize] && frame >= crate::params::p().defense_frame && st.n < MAX_POSTS {
            let crew_cost = i64::from(crate::util::type_info(t.conscript).cost) * t.cap as i64;
            let cost = i64::from(crate::util::type_info(t.bunker[BATTLE as usize]).cost) + crew_cost;
            if log_cands {
                let have_crew = ops.roster[..ops.len].iter().filter(|e| crate::operations::claim::free(ops, e) && world.own[e.idx as usize].handle == e.handle && world.own[e.idx as usize].ty == t.conscript).count() as i64;
                count_cands(st, world, BATTLE, zone, quota, battles, have_crew, anchor_for(BATTLE, battles), frame);
            }
            if battles < quota && prod.money >= cost {
                let k = battles;
                let at = anchor_for(BATTLE, k);
                // The site waits for its bunker; its crew is claimed and asked
                // for from now (`fill`).
                st.posts[st.n] = Post { kind: BATTLE, site: at, zone, ..POST_EMPTY };
                st.n += 1;
                st.pending = BATTLE;
                st.pending_at = at;
                st.pending_since = frame;
                st.builds[BATTLE as usize] += 1;
                st.log(Line::new().text("SC post build f=").num(i64::from(frame)).text(" battle at ").cell(at).kv("zone", i64::from(zone)).kv("area", st.area(zone)).kv("quota", quota).kv("have", k).kv("cost", cost));
                return;
            }
        }
    }
}

/// cap4 items 1, 2 (the numbers are the model's): an area's
/// bunker count as candidates 0..=`MOST_PER_ZONE` (go: one more than we
/// have; the rule's quota `sel`): n the count, val the area (cells), bud
/// the spare fillers (tank) or free conscripts (battle), pri the rule's
/// quota, def the bunkers there now, en the armed enemy ground value
/// within 30 cells of the anchor. Also a `SC post cand` text line.
#[allow(clippy::too_many_arguments)]
fn count_cands(st: &mut State, world: &WorldView, kind: u8, zone: i32, quota: i64, have: i64, spare: i64, anchor: i64, frame: i32) {
    if cfg!(feature = "play") {
        return;
    }
    use crate::botlog::{Act, Fam, Reject};
    let en: i64 = crate::grid_build::nearby(world, cx(anchor), cy(anchor), 30).map(|i| &world.en[i]).filter(|e| e.armed && !e.air && dist2(e.cell, anchor) <= 30 * 30).map(|e| i64::from(e.value)).sum();
    charge(COST_STEP * world.en_len as i64 / 4);
    let area = st.area(zone);
    let mut c = [crate::engage_log::Choice::new(Fam::Bunker, Act::Hold); MOST_PER_ZONE as usize + 1];
    for (q, x) in c.iter_mut().enumerate() {
        let q = q as i64;
        x.act = if q > have { Act::Go } else { Act::Hold };
        x.n = q;
        x.net = q - have;
        x.val = area;
        x.bud = spare;
        x.pri = quota;
        x.def = have;
        x.en = en;
        x.sel = q == quota;
        x.rej = if q < have { Reject::Low } else { Reject::Cap };
    }
    crate::engage_log::choice(st.seat, frame, anchor, i64::from(kind), &c);
    if st.cand_logged >= CAND_LOG_MOST {
        return;
    }
    st.cand_logged += 1;
    (Line::new().text("SC post cand f=").num(i64::from(frame)).text(" ").text(KIND_NAMES[kind as usize]).kv("zone", i64::from(zone)).kv("area", area).kv("quota", quota).kv("have", have).kv("spare", spare).kv("en", en).text(" at ").cell(anchor)).log();
}

/// Tactics: units into their bunker, a crew without one at its site; the
/// fill read back.
pub fn tactics(s: usize, world: &WorldView, exec: &mut Exec, frame: i32) {
    let st = state(s);
    if st.n == 0 { return; }
    let tac = crate::params::p().tactics_frames.max(3);
    let lookup = crew_lookup(st, world);
    let mut new_lines = [(0u8, 0i64, 0i32, 0i64); 4];
    let mut nl = 0;
    for p in st.posts[..st.n].iter_mut() {
        if p.kind == DOG {
            // Each dog to its spot (the second on the far side of the
            // building), where it guards; a dog away chasing comes back.
            let mut at = 0;
            for (j, &h) in p.crew[..p.crew_n].iter().enumerate() {
                let Some(u) = lookup.get(h).map(|i| &world.own[i]) else { continue };
                let spot = if j == 0 { p.site } else { beyond(p.site, p.bunker_cell, DOG_CELLS) };
                if dist2(u.cell, spot) <= 2 {
                    at += 1;
                } else if !u.moving && u.mission != Mission::Attack as i8 {
                    exec.issue_post(h, Command::Move, spot, frame, false);
                }
            }
            charge(COST_STEP * (p.crew_n * world.own_len) as i64 / 8);
            p.inside = at;
            continue;
        }
        let mut inside = 0;
        let mut ordered = false;
        for &h in &p.crew[..p.crew_n] {
            let Some(u) = lookup.get(h).map(|i| &world.own[i]) else { continue };
            if u.hp <= 0 || u.carried {
                continue;
            }
            if p.bunker == 0 {
                if !u.moving && dist2(u.cell, p.site) > if p.kind == TANK { 2 } else { 16 } {
                    exec.issue_post(h, Command::Move, p.site, frame, false);
                }
                continue;
            }
            // An Enter into a bunker still building up is dropped.
            if !p.built {
                charge(COST_GET);
                p.built = get(Techno(p.bunker), Prop::Mission).map_or(false, |m| m != Mission::Construction as i64);
                if !p.built {
                    continue;
                }
            }
            if p.kind == TANK {
                charge(COST_GET);
                let installing = get(Techno(p.bunker), Prop::Mission) == Ok(Mission::Repair as i64);
                let on = on_foundation(u.cell, p.bunker_cell);
                let guard = !u.moving && u.mission == Mission::Guard as i8;
                // Keep a confirmed link through firing and transient mission
                // changes. A pre-existing installation also needs a deadline.
                if installing && p.attempt == 0 { p.attempt = frame; }
                let age = if p.attempt == 0 { 0 } else { frame - p.attempt };
                match approach(on, guard || p.inside > 0, installing, dist2(u.cell, p.bunker_cell), age) {
                    Step::Inside => {
                        inside = 1;
                        p.attempt = 0;
                        continue;
                    }
                    Step::Wait => continue,
                    Step::Reset => {
                        for h in stop_targets(h, p.bunker) {
                            exec.issue_post(h, Command::Stop, 0, frame, true);
                        }
                        p.attempt = 0;
                        p.last_enter = frame;
                        continue;
                    }
                    Step::Leave => {
                        if !u.moving && frame - p.last_enter >= ENTER_EVERY {
                            let c = p.bunker_cell;
                            for (dx, dy) in [(-2, 0), (0, -2), (4, 0), (0, 4)] {
                                let dest = cell_at(cx(c) + dx, cy(c) + dy);
                                if zone_at(dest) == p.zone {
                                    exec.issue_post(h, Command::Move, dest, frame, true);
                                    p.last_enter = frame;
                                    break;
                                }
                            }
                        }
                        continue;
                    }
                    Step::Enter => {}
                }
            }
            // A reactor takes one initiate at a time: ask again sooner.
            if frame - p.last_enter >= if p.kind == REACTOR { ENTER_EVERY / 3 } else { ENTER_EVERY } {
                // Infantry occupies a battle bunker as a garrison (Mission
                // Capture, the player's occupy cursor); an Enter there is
                // never carried out (smoke d-bbunk-1: 43 Enters, nobody in).
                let cmd = if p.kind == BATTLE { Command::CaptureBuilding } else { Command::Enter };
                if p.kind == TANK && p.attempt == 0 { p.attempt = frame; }
                exec.issue_post(h, cmd, p.bunker, frame, true);
                ordered = true;
            }
        }
        charge(COST_STEP * (p.crew_n * world.own_len) as i64 / 8);
        if ordered {
            p.last_enter = frame;
            st.enters += 1;
        }
        if p.bunker != 0 {
            charge(COST_GET);
            let pc = get(Techno(p.bunker), Prop::PassengerCount).unwrap_or(0) as i32;
            if p.kind != TANK {
                inside = pc;
            }
            let full = p.kind != TANK && inside as usize >= crew_of(p.kind).1 && (p.inside as usize) < crew_of(p.kind).1;
            if (inside > 0 && p.inside == 0 || full) && nl < new_lines.len() {
                new_lines[nl] = (p.kind, p.site, inside, i64::from(pc));
                nl += 1;
            }
            if inside > 0 {
                p.filled_once = true;
            } else if p.kind == TANK || p.filled_once || p.crew_n > 0 {
                st.empty_frames += tac;
            }
            p.inside = inside;
        }
    }
    for &(kind, site, inside, pc) in &new_lines[..nl] {
        let mut line = Line::new();
        line.text("SC post in f=").num(i64::from(frame)).text(" ").text(KIND_NAMES[kind as usize]).text(" at ").cell(site).kv("inside", i64::from(inside)).kv("PassengerCount", pc);
        if kind == REACTOR {
            // The house's power output (each initiate inside: +100).
            charge(2 * COST_GET);
            line.kv("house_power", get(House(world.me), Prop::PowerOutput).unwrap_or(-1)).kv("drain", get(House(world.me), Prop::PowerDrain).unwrap_or(-1));
        }
        st.log(&line);
    }
}

/// cap4 item 2: whether building `h` is a post with its crew (bound or
/// inside): it is not sold.
pub fn manned(s: usize, h: i64) -> bool {
    let st = state(s);
    st.posts[..st.n].iter().any(|p| p.bunker == h && p.kind != DOG && (p.inside > 0 || p.crew_n > 0))
}

/// The status line (every status cycle).
pub fn status(s: usize, frame: i32) {
    let st = state(s);
    if st.n == 0 && st.builds == [0; KINDS] {
        return;
    }
    let (mut tank, mut tank_in, mut bat, mut crew, mut bat_in) = (0, 0, 0, 0, 0);
    let (mut rea, mut rcrew, mut rea_in) = (0, 0, 0);
    let (mut dog_posts, mut dogs, mut dogs_at) = (0, 0, 0);
    // Crew still to come (reserved, asked for, not bound yet;
    // a reactor's only while the vats work: without them nothing is asked).
    let mut short = 0i64;
    for p in &st.posts[..st.n] {
        if p.kind == BATTLE || p.kind == REACTOR && st.cloning {
            let want = post_logic::crew_want(p.kind, crew_of(p.kind).1, p.crew_n, p.bunker != 0);
            short += (want as i64 - p.crew_n as i64).max(0);
        }
        match p.kind {
            TANK => {
                tank += i64::from(p.bunker != 0);
                tank_in += i64::from(p.inside > 0);
            }
            BATTLE => {
                bat += i64::from(p.bunker != 0);
                crew += p.crew_n as i64;
                bat_in += i64::from(p.inside);
            }
            DOG => {
                dog_posts += 1;
                dogs += p.crew_n as i64;
                dogs_at += i64::from(p.inside);
            }
            _ => {
                rea += i64::from(p.bunker != 0);
                rcrew += p.crew_n as i64;
                rea_in += i64::from(p.inside);
            }
        }
    }
    Line::new()
        .text("SC post f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("tank", tank)
        .kv("tank_in", tank_in)
        .kv("bat", bat)
        .kv("crew", crew)
        .kv("bat_in", bat_in)
        .kv("rea", rea)
        .kv("rcrew", rcrew)
        .kv("rea_in", rea_in)
        .kv("dog_posts", dog_posts)
        .kv("dogs", dogs)
        .kv("dogs_at", dogs_at)
        .kv("spy_seen", i64::from(st.spy_seen))
        .kv("built_t", i64::from(st.builds[0]))
        .kv("built_b", i64::from(st.builds[1]))
        .kv("lost_t", i64::from(st.lost[0]))
        .kv("lost_b", i64::from(st.lost[1]))
        .kv("lost_r", i64::from(st.lost[2]))
        .kv("fills", i64::from(st.fills))
        .kv("refills", i64::from(st.refills))
        .kv("claims", i64::from(st.claims))
        .kv("enters", i64::from(st.enters))
        .kv("empty_fr", i64::from(st.empty_frames))
        .kv("asked", i64::from(st.asked))
        .kv("zones", st.zones_n as i64)
        .log();
    // cap4 item 2 (the status line is at its 240 bytes): the reserved crew
    // still to come, and the posts' units the claim rule kept from others.
    Line::new().text("SC post crew f=").num(i64::from(frame)).kv("seat", s as i64).kv("short", short).kv("cloning", i64::from(st.cloning)).log();
}

// A new vehicle cannot drive across the gap between positions.
// Zero selects the normal home queue. A disconnected yard needs a
// specific local producer, or must wait for a captured vehicle.
fn local_factory(world: &WorldView, zone: i32) -> Option<i64> {
    factory_in_zone(world, zone).map(|h| if zone == world.home_zone { 0 } else { h })
}

pub(crate) fn factory_in_zone(world: &WorldView, zone: i32) -> Option<i64> {
    if zone < 0 { return None; }
    charge(COST_STEP * world.own_bld_len as i64);
    world.own_bld[..world.own_bld_len].iter()
        .find(|b| production::class(b.ty).role == crate::econ::B_WARFACTORY && zone_near(b.cell) == zone)
        .map(|b| b.handle)
}

pub(crate) fn post_factory(s: usize, world: &WorldView, site: i64) -> Option<i64> {
    let st = state(s);
    let post = st.posts[..st.n].iter().find(|p| p.key == site && p.kind == TANK)?;
    local_factory(world, post.zone)
}

fn request_tank(st: &mut State, prod: &mut Prod, factory: i64, frame: i32, ty: i64) {
    if frame >= st.next_tank && ty != 0 && prod.queued(crate::econ::K_VEHICLE) != ty {
        prod.post_factory = factory;
        production::ask(prod, ty, 1, 150, OP_POST, frame);
        st.next_tank = frame + ASK_EVERY;
        st.asked += 1;
    }
}

pub(super) fn is_vat(ty: i64) -> bool {
    ty != 0 && tys().cloning.contains(&ty)
}

pub(super) enum PostRefusal {
    Missing,
    Zone,
    OtherCrew,
    Type,
    Full,
}

/// Register before the next bind_crews pass, including a waiting crew.
pub(super) fn attach_birth(
    s: usize, h: i64, ty: i64, site: i64, role: u8, zone: i32,
) -> Result<(), PostRefusal> {
    let st = state(s);
    let i = st.posts[..st.n].iter().position(|p| p.key == site && p.kind == role)
        .ok_or(PostRefusal::Missing)?;
    let p = &st.posts[i];
    if zone >= 0 && p.zone >= 0 && zone != p.zone {
        return Err(PostRefusal::Zone);
    }
    if st.crew_has(h) {
        return p.crew[..p.crew_n].contains(&h).then_some(()).ok_or(PostRefusal::OtherCrew);
    }
    let cap = match p.kind {
        TANK if p.bunker != 0 && fill_rank(ty).is_some() => 1,
        DOG if ty == st.dog_ty => want_dogs(st),
        BATTLE | REACTOR if crew_of(p.kind).0 == ty => crew_of(p.kind).1,
        _ => return Err(PostRefusal::Type),
    };
    let p = &mut st.posts[i];
    post_logic::register(&mut p.crew, &mut p.crew_n, cap, h)
        .then_some(()).ok_or(PostRefusal::Full)
}

pub(super) fn forget(s: usize, h: i64) {
    let st = state(s);
    for p in &mut st.posts[..st.n] {
        if let Some(i) = p.crew[..p.crew_n].iter().position(|&v| v == h) {
            p.crew_n -= 1;
            p.crew[i] = p.crew[p.crew_n];
        }
    }
}
