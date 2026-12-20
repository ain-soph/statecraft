//! Structured log lines, format SC1 (p0/sc-port step 5; P0-TASKS W1 step 5,
//! T9; DESIGN 4.4, 8.5). Format and writer: `botlog.rs`, a verbatim copy
//! of the new repo's `crates/core/src/botlog.rs` at ff407bc
//! (`docs/log-format.md`, PROVENANCE.md).
//!
//! sc-port writes the `core` class only: `hi` (scenario start), `oo`/`oc`
//! (a sortie of an operation slot starts / its result), `eo`/`ec` (an
//! engagement: one slot's continuous contact window), `err` (refused
//! orders), `bud` (the module's own meter over the soft cap, near the
//! gate, or work deferred) and `gap` (lines the writer dropped to keep
//! its 31 lines a frame).
//!
//! An operation ("行动", log-format section 9) is one sortie of a slot:
//! from leaving its idle state to coming back to it. Slots and families:
//! home -> defend, attack -> main, harass, emerg, reserve, sniper, push,
//! naval; the pool is not an operation. Active means: squad mode not
//! `M_IDLE` (home, attack, harass, emerg, reserve); the sniper operation
//! launched with kiters (`M_ENGAGE`); the push lanes' own mode not
//! `P_IDLE` (their marches and retreats do not go through
//! `ops[o].squad`, so their retreats are read from the lane).
//!
//! Fighters (`elog_logic::fights`): live, armed, not support (support =
//! unarmed, harvester, MCV), value above 0. Only fighters are
//! participants, have weapon reach, and make a slot an operation: a spy
//! plane over the enemy base is none of these (review W1 M1; it is armed
//! by its rules, `Primary=SpyCameraWeapon`, but worth 0; and `hits` cannot
//! tell, unarmed types read `HIT_ANY`). Main attack: only the fighters out on the sortie (not the
//! late ones waiting at the rally point); harassment: the raiders.
//!
//! Contact, sampled after every tactics pass (`after_tactics`), while the
//! slot has a fighter: one of the fighters of the last sample (or of the
//! open engagement) was lost, or the slot killed (kills near its squad,
//! or the sniper's / artillery's own kill counters), since the last
//! sample; or an enemy object (unit, not cloaked; or building; not one
//! worth nothing) lies within weapon reach of a fighter, by its longest
//! `Range=` (`squad::kinds`, 5 cells when unknown) and what it can hit
//! (ground / air), on a grid of 2-cell blocks (`elog_logic::Grid`: nothing
//! in reach is missed; up to 2 cells more, square).
//!
//! The losses and kills since the last sample belong to the window they
//! made: a window that opens takes them (review W1 S1: the deaths that
//! open it count, `eo n`/`val` include the fighters just lost), one that
//! continues adds them, and a window that reopens after a gap leaves them
//! to the new one.
//!
//! Engagement windows: `botlog::ContactWindow` with the 90-frame gap. A
//! retreat closes the window (`end=retr`), the sortie's end too (`opend`,
//! or `wiped`), and so does a slot that stays out when its last fighters
//! die (`wiped`; home defense, emergency force and reserve wait for the
//! threat to go, review W1 S2). Participants: the slot's live units at the open, plus
//! those that join while it is open (`join`, `jval`); its `lo`/`lc` are the
//! losses of those units while open, `ko`/`kc` the slot's kills while
//! open. Hooks: `ops.sync` books losses and kills (`lost`, `killed`), the
//! refusal handler calls `refused` (at most `elog_logic::ERR_LINES` lines a
//! seat a frame, the rest counted in one `err code=refused at=log a=<n>` at
//! the start of the next frame: review W1 S3), the end of a frame
//! `end_frame`.
//!
//! FASTTRACK D6: the candidates and their numbers come from features.rs,
//! which the model scoring layer (model.rs) packs into its rows, so the
//! log's `cd`/`cx` fields are the model's inputs; `cd adj` is the model's
//! correction (a think's: of that think's row; a fight's: the one the
//! decision used, of the engagement's previous row) and `cd net` the
//! score decided on.
//!
//! FASTTRACK D1, the decision log (classes `decide` and `learn`; schema
//! `docs/log-format.md`, `cx` and `ft op=0`):
//! - `think` (end of the strategy think, `strategy.rs`): one `tk`; per
//!   operation family with units, a budget or a sortie out, one `cd` (rule
//!   score: the Lanchester odds, percent, of its force against the enemy
//!   value near its target (0 without a target, at most `features::ODDS_MAX`),
//!   less the main attack's launch need or 100;
//!   `ps` the win share `odds/(odds+100)`, `lo` the Lanchester own loss
//!   value, `dur` = eta; `sel=1`: running at this think) and one `cx`
//!   (force, budget, priority, eta, enemy defence and units near the
//!   target); then, at the first think of every `D1_FT_EVERY` frames
//!   (FASTTRACK section 6: the summary every 900 frames; a line costs about
//!   6,500 operations), `ft op=0` groups `go`, `ge`, `gs`. Operations that start
//!   after it (`oo`) name it in `th=` (within `D1_LINK` frames).
//! - `fight` (`tactics::fight`, after the odds): the commit/retreat rule as
//!   two candidates `hold`/`retr` (`net` = odds less the threshold, and its
//!   negative), with a `tk` and the operation's `pr`. Written at every
//!   retreat; at the first fight of an engagement and every
//!   `D1_FIGHT_EVERY` frames between, at most one such a seat a frame (a
//!   later pass writes the others).
//! - `oo` (an operation opens) gets its `pr` (rule: Lanchester at the
//!   target).
//! These lines are not charged to the self-meter (`emit_d1`): the log
//! build must decide what the play build decides (`has_room`).
//! Where they are written: the think's `tk` line at once; its `cd` (with
//! the model's correction, FASTTRACK D6), `cx` and summary
//! `D1_LATER_THINK` frames later; a fight's lines and an
//! opening's `pr` `D1_LATER_FIGHT` frame later (`d1_later`, written from
//! `begin_frame`; values as of the decision, `t` the frame written). The
//! think and tactics frames are the module's heaviest; the ones after them
//! are light (a D1 line costs about 6,500 operations: written on those
//! frames, the 60k-frame peaks rose 15-32%).
//! FASTTRACK L2: the production decisions and the economy summary
//! (`production/prod_log.rs`) go through the same queue; held-back lines
//! go out only on the seat's light phases (`D1_LIGHT`), at most
//! `D1_FLUSH_MOST` a frame.
use crate::botlog::{
    self, BudKind, Budget, ContactWindow, EngClose, EngEnd, EngOpen, ErrAt, ErrCode, Fault, Hex32, Hi, OpClose,
    OpOpen, OpRes, Step, Task, Who, Writer,
};
use crate::elog_logic::{self, ERR_LINES, EndIn, Exit, Grid, Kind, Members, Res, Unit};
use crate::exec::{COST_STEP, charge, meter};
use crate::logic::{HIT_AIR, HIT_GROUND};
use crate::operations::{OP_AIR, OP_ATTACK, OP_HARASS, OP_NAVAL, OP_PUSH, OP_SNIPER, OPS, Ops};
use crate::params::p;
use crate::perception::{OwnUnit, WorldView};
use crate::strategy::Strategy;
use crate::features::{self, FightEval, ThinkCands, fam, is_active, lane, lanchester_losses};
use crate::tactics::{Rule, Squad};
use crate::util::{cx, cy, dist};

const SEATS: usize = 8;
/// FASTTRACK D1: the decision lines too.
const CLASSES: u8 = botlog::class::ALL;
/// D1: frames between two logged fight decisions of one operation (a new
/// engagement and every retreat are logged at once).
const D1_FIGHT_EVERY: i32 = 150;
/// M2 S0: the halving gap of a fight's exploration, score points.
const FIGHT_TAU: i64 = 50;
/// D1: an operation that opens within this many frames of a think names
/// it (`oo th=`): the think (phase 3), the operations' plan (6), the
/// tactics pass that sees the sortie (9 or 24).
const D1_LINK: i32 = 45;
/// D1: the think's `cx` and `ft` lines are written this many frames later
/// (phase 5 of the 30-frame cycle: no step of the module runs there).
const D1_LATER_THINK: i32 = 2;
/// D1: a fight's lines and an opening's `pr`, this many frames later
/// (phases 10 and 25: after the tactics passes at 9 and 24).
const D1_LATER_FIGHT: i32 = 1;
/// D1: lines a seat can hold back (a think: 9 `cx` + 3 `ft`; a tactics
/// pass: a few fights of 6 and openings; L2: a production think's
/// decisions, up to ~60); when full, a line goes at once.
const D1_QUEUE: usize = 192;
/// L2: held-back lines written a frame at most (about 6,500 operations
/// each), and only on the seat's light phases of the 30-frame cycle
/// (`D1_LIGHT`: none of the module's heavy steps runs there; the D1 lines
/// were already due on 5, 10 and 25).
const D1_FLUSH_MOST: usize = 8;
const D1_LIGHT: [i32; 12] = [5, 7, 8, 10, 11, 13, 19, 20, 22, 23, 25, 26];
/// D1: frames between two think-level summaries (`ft op=0`).
const D1_FT_EVERY: i32 = 900;
const CGAP: u32 = botlog::CONTACT_GAP_FRAMES as u32;
/// `bud` thresholds (DESIGN 2.8): soft cap and the measured-peak gate; at
/// most one line of each kind per think cycle.
const SOFT: i64 = 220_000;
const NEAR: i64 = 350_000;
const BUD_EVERY: i32 = 30;

/// Build id of the `hi` line: `SC_PORT_BUILD` at compile time (the source
/// commit, from build-bots.sh), 0 without it.
const BUILD: u32 = match option_env!("SC_PORT_BUILD") {
    Some(s) => hex8(s),
    None => 0,
};

const fn hex8(s: &str) -> u32 {
    let b = s.as_bytes();
    let mut v = 0u32;
    let mut i = 0;
    while i < b.len() && i < 8 {
        let d = match b[i] {
            c @ b'0'..=b'9' => c - b'0',
            c @ b'a'..=b'f' => c - b'a' + 10,
            c @ b'A'..=b'F' => c - b'A' + 10,
            _ => return 0,
        };
        v = v << 4 | d as u32;
        i += 1;
    }
    v
}

/// One operation slot's sortie and its engagement window. All zero is idle.
#[derive(Clone, Copy)]
struct Slot {
    active: bool,
    id: u16,
    start: i32,
    last: i32,
    /// Running totals of the slot over the match (hooks / lane counters).
    l_val: i64,
    l_n: i64,
    k_val: i64,
    k_n: i64,
    /// At the sortie's start: losses, kills, recalls, targets fallen, push
    /// stalls, artillery lost and artillery count.
    s_l_val: i64,
    s_l_n: i64,
    s_k_val: i64,
    s_k_n: i64,
    s_recalls: i32,
    s_fell: i32,
    s_stall: i32,
    s_arty_lost: i32,
    s_arty: i32,
    /// At the last sample: kill totals (contact), retreat/return counters
    /// and live fighters (wipe-out).
    seen_k_n: i64,
    seen_k_val: i64,
    seen_retreats: i32,
    seen_returns: i32,
    n_prev: i32,
    /// Since the last sample: losses of the fighters of the last sample or
    /// of the open engagement (value, count, their `Who`), and of those of
    /// the last sample alone (`gone`, wipe-out).
    pend_lo: i64,
    pend_lc: i64,
    pend_who: Who,
    pend_gone: i64,
    /// The slot stayed out and its last fighters died (S2): the sortie ends
    /// `wiped` unless fighters join again.
    wiped_out: bool,
    exit: u8,
    contacted_before_retreat: bool,
    engs: u16,
    ctc: u32,
    /// The window.
    win: ContactWindow,
    eng: u16,
    eo_sent: bool,
    w_lo: i64,
    w_lc: i64,
    w_k_val: i64,
    w_k_n: i64,
    join: i64,
    jval: i64,
}

const SLOT_IDLE: Slot = Slot {
    active: false,
    id: 0,
    start: 0,
    last: 0,
    l_val: 0,
    l_n: 0,
    k_val: 0,
    k_n: 0,
    s_l_val: 0,
    s_l_n: 0,
    s_k_val: 0,
    s_k_n: 0,
    s_recalls: 0,
    s_fell: 0,
    s_stall: 0,
    s_arty_lost: 0,
    s_arty: 0,
    seen_k_n: 0,
    seen_k_val: 0,
    seen_retreats: 0,
    seen_returns: 0,
    n_prev: 0,
    pend_lo: 0,
    pend_lc: 0,
    pend_who: Who::new(),
    pend_gone: 0,
    wiped_out: false,
    exit: 0,
    contacted_before_retreat: false,
    engs: 0,
    ctc: 0,
    win: ContactWindow::new(),
    eng: 0,
    eo_sent: false,
    w_lo: 0,
    w_lc: 0,
    w_k_val: 0,
    w_k_n: 0,
    join: 0,
    jval: 0,
};

const EXIT_NONE: u8 = 0;
const EXIT_RETREAT: u8 = 1;
const EXIT_RETURN: u8 = 2;

struct SeatLog {
    next_op: u16,
    next_eng: u16,
    slots: [Slot; OPS],
    parts: [Members; OPS],
    /// The fighters of each active slot at its last sample (S1, S5).
    prev: [Members; OPS],
    /// Refused orders of `err_frame`, and those without a line of their own
    /// still to report (S3).
    err_frame: i32,
    err_n: u32,
    err_more: i64,
    bud_soft_at: i32,
    bud_near_at: i32,
    bud_defer_at: i32,
    deferred_seen: i64,
    defer_pending: i64,
    /// D1: the last decision id (thinks and fights), the last think's id
    /// and frame, and per slot the last logged fight (frame, and the
    /// squad's `mode_since` then).
    next_th: u16,
    think_th: u16,
    think_at: i32,
    /// D1: the frame from which the next think writes the summary.
    ft_next: i32,
    fight_at: [i32; OPS],
    fight_since: [i32; OPS],
    /// D1: the frame of the last fight logged that was not a retreat.
    fight_frame: i32,
    /// D1: lines held back (`d1_later`), in order, with their frames.
    later_n: u8,
    later_at: [i32; D1_QUEUE],
    later: [D1Rec; D1_QUEUE],
}

/// A D1 line held back. `repr(u8)`: `None` is tag 0, so `LOGS` stays all
/// zeros (bss); the niche layout gave `None` a non-zero tag in every queue
/// entry and put the whole table (8 seats x 71 KB) into the wasm data.
#[derive(Clone, Copy)]
#[repr(u8)]
pub(crate) enum D1Rec {
    None,
    Think(botlog::Think),
    Cand(botlog::Candidate),
    /// FASTTRACK D6: a think's `cd`, its slot and the think's frame (the
    /// model's correction is looked up when it is written).
    ThinkCand(botlog::Candidate, u8, i32),
    Force(botlog::CandForce),
    Pred(botlog::Prediction),
    Feat(botlog::Features),
    /// M2 S0: a decision's `xp`.
    Xp(botlog::Explore),
}

// Zero-initialised (bss): costs nothing in the wasm file. The writers are
// apart because their initial value is not zero.
static mut LOGS: [SeatLog; SEATS] = [const {
    SeatLog {
        next_op: 0,
        next_eng: 0,
        slots: [SLOT_IDLE; OPS],
        parts: [const { Members::EMPTY }; OPS],
        prev: [const { Members::EMPTY }; OPS],
        err_frame: 0,
        err_n: 0,
        err_more: 0,
        bud_soft_at: 0,
        bud_near_at: 0,
        bud_defer_at: 0,
        deferred_seen: 0,
        defer_pending: 0,
        next_th: 0,
        think_th: 0,
        think_at: 0,
        ft_next: 0,
        fight_at: [0; OPS],
        fight_since: [0; OPS],
        fight_frame: 0,
        later_n: 0,
        later_at: [0; D1_QUEUE],
        later: [D1Rec::None; D1_QUEUE],
    }
}; SEATS];
static mut WRITERS: [Writer; SEATS] = [Writer::new(CLASSES, botlog::DEFAULT_LINES_PER_FRAME); SEATS];
/// Enemy objects a ground / an air weapon can hit, and the participants'
/// ground / air reach (for `eo en=`, `ev=`): scratch, rebuilt per pass.
static mut GROUND: Grid = Grid::EMPTY;
static mut AIR: Grid = Grid::EMPTY;
static mut COVER: Grid = Grid::EMPTY;
static mut COVER_AIR: Grid = Grid::EMPTY;
/// The seat whose `ops.sync` runs (the loss and kill hooks).
static mut CURRENT: usize = 0;

fn seat_log(s: usize) -> &'static mut SeatLog {
    // SAFETY: single-threaded module; callers do not keep it across calls.
    unsafe { &mut (*(&raw mut LOGS))[s.min(SEATS - 1)] }
}

fn writer(s: usize) -> &'static mut Writer {
    // SAFETY: as `seat_log`.
    unsafe { &mut (*(&raw mut WRITERS))[s.min(SEATS - 1)] }
}

fn grids() -> (&'static mut Grid, &'static mut Grid, &'static mut Grid, &'static mut Grid) {
    // SAFETY: single-threaded scratch, used within one `after_tactics`.
    unsafe { (&mut *(&raw mut GROUND), &mut *(&raw mut AIR), &mut *(&raw mut COVER), &mut *(&raw mut COVER_AIR)) }
}

fn sink(line: &str) {
    vera20k_sdk::log(line);
}

fn emit<R: botlog::Record>(s: usize, frame: i32, rec: &R) -> bool {
    charge(i64::from(botlog::LINE_OPS_ESTIMATE));
    writer(s).emit(frame.max(0) as u32, rec, &mut sink) == botlog::Emit::Sent
}

/// D1 lines: not charged to the self-meter (module doc).
fn emit_d1<R: botlog::Record>(s: usize, frame: i32, rec: &R) -> bool {
    writer(s).emit(frame.max(0) as u32, rec, &mut sink) == botlog::Emit::Sent
}

fn n16(v: i64) -> u16 {
    v.clamp(0, i64::from(u16::MAX)) as u16
}

fn u32c(v: i64) -> u32 {
    v.clamp(0, i64::from(u32::MAX)) as u32
}

fn log_cell(cell: i64) -> Option<botlog::Cell> {
    (cell != 0).then(|| botlog::Cell { x: n16(cx(cell)), y: n16(cy(cell)) })
}

fn next_id(id: &mut u16) -> u16 {
    *id = id.wrapping_add(1).max(1);
    *id
}

// ------------------------------------------------------------------ hooks

/// Scenario start, after the claim: the `hi` line of seat `s`.
pub fn hello(s: usize, house: i64, domains: i64, frame: i32) {
    let w = writer(s);
    let hi = Hi {
        house: n16(house & 0xffff),
        mask: n16(domains),
        diag: u16::from(w.mask()),
        cgap: botlog::CONTACT_GAP_FRAMES,
        cap: w.cap(),
        build: Hex32(BUILD),
    };
    emit(s, frame, &hi);
}

/// First thing each frame: the writer's pending `gap` line.
pub fn begin_frame(seats: usize, frame: i32) {
    for s in 0..seats.min(SEATS) {
        writer(s).flush(frame.max(0) as u32, &mut sink);
        report_err_more(s, frame);
        d1_flush(s, frame);
    }
}

/// D1: writes `rec` at frame `at` (from `begin_frame`, on a light phase,
/// at most `D1_FLUSH_MOST` a frame), or now when the seat's queue is full.
pub(crate) fn d1_later(s: usize, now: i32, at: i32, rec: D1Rec) {
    let g = seat_log(s);
    let n = usize::from(g.later_n);
    if n == D1_QUEUE {
        d1_write(s, now, &rec);
        return;
    }
    g.later[n] = rec;
    g.later_at[n] = at;
    g.later_n += 1;
}

fn d1_write(s: usize, frame: i32, rec: &D1Rec) {
    match rec {
        D1Rec::None => {}
        D1Rec::Think(r) => {
            emit_d1(s, frame, r);
        }
        D1Rec::Cand(r) => {
            emit_d1(s, frame, r);
        }
        D1Rec::ThinkCand(r, o, at) => {
            let mut r = *r;
            if let Some((adj, score)) = crate::model::think_adj(s, usize::from(*o), *at, i64::from(r.net)) {
                r.adj = Some(features::i32c(adj));
                r.net = features::i32c(score);
            }
            emit_d1(s, frame, &r);
        }
        D1Rec::Force(r) => {
            emit_d1(s, frame, r);
        }
        D1Rec::Pred(r) => {
            emit_d1(s, frame, r);
        }
        D1Rec::Feat(r) => {
            emit_d1(s, frame, r);
        }
        D1Rec::Xp(r) => {
            emit_d1(s, frame, r);
        }
    }
}

/// L2: free places in seat `s`'s queue of held-back lines.
pub(crate) fn d1_room(s: usize) -> usize {
    D1_QUEUE - usize::from(seat_log(s).later_n)
}

/// L2: a new decision id of seat `s` (thinks, fights and production share
/// them).
pub(crate) fn new_th(s: usize) -> u16 {
    next_id(&mut seat_log(s).next_th)
}

/// L2: the id of seat `s`'s last strategy think, if any.
pub(crate) fn last_think(s: usize) -> Option<u16> {
    let g = seat_log(s);
    (g.think_at > 0).then_some(g.think_th)
}

/// D1: the held-back lines due by `frame`, in order, at most
/// `D1_FLUSH_MOST` and on a light phase only (L2); the rest stay.
fn d1_flush(s: usize, frame: i32) {
    let n = usize::from(seat_log(s).later_n);
    if n == 0 || !D1_LIGHT.contains(&crate::seat_phase(s, frame)) {
        return;
    }
    #[cfg(all(feature = "sched_trace", not(feature = "play")))]
    let before = vera20k_sdk::budget_left();
    let mut keep = 0;
    let mut sent = 0;
    for j in 0..n {
        let g = seat_log(s);
        let (at, rec) = (g.later_at[j], g.later[j]);
        if at <= frame && sent < D1_FLUSH_MOST {
            d1_write(s, frame, &rec);
            sent += 1;
        } else {
            let g = seat_log(s);
            g.later[keep] = rec;
            g.later_at[keep] = at;
            keep += 1;
        }
    }
    seat_log(s).later_n = keep as u8;
    sample!("d1", before - vera20k_sdk::budget_left());
}

/// The refused orders of an earlier frame that had no `err` line of their
/// own: one line with their count (S3).
fn report_err_more(s: usize, frame: i32) {
    let g = seat_log(s);
    if g.err_more == 0 || g.err_frame == frame {
        return;
    }
    let n = g.err_more;
    g.err_more = 0;
    let f = Fault { code: ErrCode::Refused, at: ErrAt::Log, a: Some(n.min(i64::from(i32::MAX)) as i32), b: None };
    emit(s, frame, &f);
}

/// Before seat `s`'s `ops.sync` (the loss and kill hooks name no seat).
pub fn sensing(s: usize) {
    // SAFETY: single-threaded module.
    unsafe { CURRENT = s };
}

/// `ops.sync` booked the loss of `handle` (value `value`) to slot `op`.
pub fn lost(seat: usize, op: u8, handle: i64, value: i32) {
    let o = usize::from(op);
    if o < OPS {
        let sortie = seat_log(seat).slots[o].id;
        crate::lifecycle::removed(crate::loss_join::Loss { h: handle, seat, op: o, sortie, value });
    }
}

pub(crate) fn confirmed_loss(loss: crate::loss_join::Loss) {
    let crate::loss_join::Loss { h: handle, seat, op: o, sortie, value } = loss;
    let g = seat_log(seat);
    let sl = &mut g.slots[o];
    if sl.id != sortie {
        // Never charge a replacement sortie for the previous one's loss.
        vera20k_sdk::log("SC life_error late_sortie");
        return;
    }
    sl.l_val += i64::from(value);
    sl.l_n += 1;
    // A fighter of the last sample, or a participant of the open window:
    // booked for the next sample, which hands it to its window (S1).
    let was = g.prev[o].contains(handle);
    if was || (sl.win.is_open() && g.parts[o].contains(handle)) {
        sl.pend_lo += i64::from(value);
        sl.pend_lc += 1;
        sl.pend_who = sl.pend_who.with(handle);
        if was {
            sl.pend_gone += 1;
        }
    }
}

/// `ops.sync` credited a kill worth `value` to slot `op`.
pub fn killed(op: usize, value: i64) {
    // SAFETY: single-threaded module.
    let g = seat_log(unsafe { CURRENT });
    if op < OPS {
        g.slots[op].k_val += value;
        g.slots[op].k_n += 1;
    }
}

/// An order of seat `s` was refused (`command`, `reason`).
pub fn refused(s: usize, command: i64, reason: i64, frame: i32) {
    report_err_more(s, frame);
    let g = seat_log(s);
    if g.err_frame != frame {
        g.err_frame = frame;
        g.err_n = 0;
    }
    g.err_n += 1;
    if g.err_n > ERR_LINES {
        g.err_more += 1;
        return;
    }
    let f = Fault {
        code: ErrCode::Refused,
        at: ErrAt::Order,
        a: Some(command.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32),
        b: Some(reason.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32),
    };
    emit(s, frame, &f);
}

/// End of a frame: budget lines from the module's own meter (one meter
/// for the module: written on seat 0).
pub fn end_frame(seats: usize, frame: i32) {
    if seats == 0 {
        return;
    }
    let used = crate::exec::frame_ops(frame);
    let deferred = meter().deferred;
    let g = seat_log(0);
    g.defer_pending += deferred - g.deferred_seen;
    g.deferred_seen = deferred;
    let due = |at: i32| at == 0 || frame - at >= BUD_EVERY;
    let kind = if used > NEAR && due(g.bud_near_at) {
        g.bud_near_at = frame;
        Some((BudKind::Near, NEAR))
    } else if used > SOFT && used <= NEAR && due(g.bud_soft_at) {
        g.bud_soft_at = frame;
        Some((BudKind::Soft, SOFT))
    } else {
        None
    };
    if let Some((kind, lim)) = kind {
        emit(0, frame, &Budget { kind, used: u32c(used), lim: u32c(lim), task: Task::Other, n: 0 });
    }
    if g.defer_pending > 0 && due(g.bud_defer_at) {
        let n = g.defer_pending;
        g.bud_defer_at = frame;
        g.defer_pending = 0;
        let lim = i64::from(p().soft_ops_cap);
        emit(0, frame, &Budget { kind: BudKind::Defer, used: u32c(used), lim: u32c(lim), task: Task::Other, n: n16(n) });
    }
}

// ------------------------------------------------------------- operations

/// Kills of slot `o` so far (value, count): the sync's kills near the
/// squad, or the sniper's and artillery's own counters.
fn kills(s: usize, o: usize, sl: &Slot) -> (i64, i64) {
    match o as u8 {
        OP_SNIPER => {
            let k = &crate::squad::seat(s).kite;
            (k.kill_value, i64::from(k.kills))
        }
        OP_PUSH | OP_NAVAL => lane(s, o).map_or((0, 0), |l| (l.kill_value, i64::from(l.kills))),
        OP_AIR => crate::squad::air::state(s).map_or((0, 0), |a| a.kills()),
        _ => (sl.k_val, sl.k_n),
    }
}

/// Retreats (on the odds) and returns of slot `o` so far.
fn counters(s: usize, o: usize, ops: &Ops) -> (i32, i32) {
    let sq = &ops.ops[o].squad;
    match lane(s, o) {
        Some(l) => (l.retreats, sq.returns),
        None => (sq.retreats, sq.returns),
    }
}

/// The slot's units that fight (indices into `world.own`; static scratch
/// of `ops`, valid until the next member query).
fn fighters(o: usize, ops: &Ops, frame: i32) -> &'static [u16] {
    match o as u8 {
        OP_ATTACK => {
            let op = &ops.ops[o];
            let (all, early) = ops.members_by_join(OP_ATTACK, frame, op.last_launch, op.squad.mode);
            &all[..early]
        }
        OP_HARASS => {
            let m = ops.members(OP_HARASS, frame);
            &m[..m.len().min(p().harass_max_units.max(1) as usize)]
        }
        _ => ops.members(o as u8, frame),
    }
}

fn reach(ty: i64) -> i64 {
    crate::squad::kinds::kind(ty).reach(5)
}

/// One of our units as the pure rules see it.
fn seen(u: &OwnUnit, with_reach: bool) -> Unit {
    Unit {
        hp: u.hp,
        armed: u.armed,
        support: u.support,
        value: u.value,
        hits: u.hits,
        x: cx(u.cell),
        y: cy(u.cell),
        reach: if with_reach && u.armed && !u.support && u.value > 0 { reach(u.ty) } else { 0 },
    }
}

fn units<'a>(world: &'a WorldView, members: &'a [u16], with_reach: bool) -> impl Iterator<Item = Unit> + 'a {
    members.iter().map(move |&i| seen(&world.own[i as usize], with_reach))
}

/// Builds the enemy grids (once per pass, when a slot is active): objects
/// worth something only (not the spy plane).
fn build_grids(world: &WorldView) {
    let (g, a, _, _) = grids();
    g.clear();
    a.clear();
    for e in world.enemy_units() {
        if e.cloaked || !elog_logic::enemy_counts(i64::from(e.value)) {
            continue;
        }
        if e.air {
            a.mark(cx(e.cell), cy(e.cell));
        } else {
            g.mark(cx(e.cell), cy(e.cell));
        }
    }
    for b in world.enemy_buildings() {
        if elog_logic::enemy_counts(i64::from(b.cost)) {
            g.mark(cx(b.cell), cy(b.cell));
        }
    }
    charge(COST_STEP * 3 * (world.en_len + world.en_bld_len) as i64);
}

/// Whether a fighter of `members` has an enemy object in reach.
fn in_reach(world: &WorldView, members: &[u16]) -> bool {
    let (g, a, _, _) = grids();
    let (hit, n) = elog_logic::in_reach(units(world, members, true), g, a);
    charge(COST_STEP * 12 * n);
    hit
}

/// Fighters among `members`: count and value.
fn live(world: &WorldView, members: &[u16]) -> (i32, i64) {
    elog_logic::tally(units(world, members, false))
}

/// After every tactics pass of seat `s` (lib.rs `tick`): the operation and
/// engagement lines of its slots.
pub fn after_tactics(s: usize, ops: &Ops, world: &WorldView, strat: &Strategy, frame: i32) {
    let mut built = false;
    for o in 1..OPS {
        let active = is_active(s, o, ops);
        if !active && !seat_log(s).slots[o].active {
            continue;
        }
        let members = fighters(o, ops, frame);
        let (n_now, val_now) = live(world, members);
        if active && !seat_log(s).slots[o].active {
            // A slot with no fighters yet (home defense sets the emergency
            // force and the reserve going with the home squad; a slot with
            // only a spy plane) is not an operation until fighters join.
            if n_now == 0 {
                continue;
            }
            open_op(s, o, ops, world, strat, n_now, val_now, frame);
        }
        if active {
            // `members` is static scratch of `ops`: no member query since.
            sample(s, o, ops, world, members, n_now, frame, &mut built);
        } else {
            close_op(s, o, ops, strat, n_now, frame);
        }
        let sl = &mut seat_log(s).slots[o];
        sl.n_prev = n_now;
        sl.last = frame;
    }
}

fn open_op(s: usize, o: usize, ops: &Ops, world: &WorldView, strat: &Strategy, n: i32, val: i64, frame: i32) {
    let (kv, kn) = kills(s, o, &seat_log(s).slots[o]);
    let (retreats, returns) = counters(s, o, ops);
    let g = seat_log(s);
    let id = next_id(&mut g.next_op);
    g.prev[o].clear();
    let op = &ops.ops[o];
    let sq = &op.squad;
    let ln = lane(s, o);
    let old = g.slots[o];
    g.slots[o] = Slot {
        active: true,
        id,
        start: frame,
        last: frame - p().tactics_frames.max(3),
        s_l_val: old.l_val,
        s_l_n: old.l_n,
        s_k_val: kv,
        s_k_n: kn,
        s_recalls: strat.recalls,
        s_fell: op.fell,
        s_stall: ln.map_or(0, |l| l.stall_aborts),
        s_arty_lost: ln.map_or(0, |l| l.arty_lost),
        s_arty: ln.map_or(0, |l| l.arty_n as i32),
        seen_k_n: kn,
        seen_k_val: kv,
        seen_retreats: retreats,
        seen_returns: returns,
        n_prev: n,
        ..SLOT_IDLE
    }
    .with_totals(&old);
    let goal = match ln {
        Some(l) => l.objective,
        None if o as u8 == OP_SNIPER => 0,
        None => sq.goal,
    };
    // Frames to the goal for the squad operations that march to one.
    let eta = (ln.is_none() && goal != 0 && o as u8 != OP_SNIPER).then(|| {
        let from = if sq.centroid != 0 { sq.centroid } else { world.home };
        n16(world.travel_frames(dist(from, goal), sq.slowest.max(1)))
    });
    let g = seat_log(s);
    let th = (g.think_th != 0 && frame - g.think_at <= D1_LINK).then_some(g.think_th);
    emit(s, frame, &OpOpen { op: id, th, fam: fam(o), tgt: log_cell(goal), n: n16(i64::from(n)), val: u32c(val), eta });
    // D1: the rule's prediction at the target.
    let (units, defs) = if goal != 0 {
        world.enemy_value_near(goal, i64::from(p().fight_radius), i64::from(p().defense_weight_pct))
    } else {
        (0, 0)
    };
    d1_later(s, frame, frame + D1_LATER_FIGHT, D1Rec::Pred(rule_prediction(id, th, val, units + defs)));
}

impl Slot {
    /// `self` with the running totals of `old` (they span sorties).
    fn with_totals(mut self, old: &Slot) -> Self {
        self.l_val = old.l_val;
        self.l_n = old.l_n;
        self.k_val = old.k_val;
        self.k_n = old.k_n;
        self
    }

    /// The losses since the last sample go to the open window.
    fn fold_pending(&mut self) {
        self.w_lo += self.pend_lo;
        self.w_lc += self.pend_lc;
    }

    fn clear_pending(&mut self) {
        self.pend_lo = 0;
        self.pend_lc = 0;
        self.pend_who = Who::new();
        self.pend_gone = 0;
    }
}

fn sample(s: usize, o: usize, ops: &Ops, world: &WorldView, members: &[u16], n_now: i32, frame: i32, built: &mut bool) {
    let (kv, kn) = kills(s, o, &seat_log(s).slots[o]);
    let (retreats, returns) = counters(s, o, ops);
    let g = seat_log(s);
    let sl = &mut g.slots[o];
    // Kills at the last sample: where a window that opens now starts.
    let (kv0, kn0) = (sl.seen_k_val, sl.seen_k_n);
    // Losses of fighters only (S5: not the late units at the rally point,
    // not the units away for repair), and kills.
    let changed = sl.pend_lc > 0 || kn != kn0 || kv != kv0;
    sl.seen_k_n = kn;
    sl.seen_k_val = kv;
    // No live fighter: no contact (the losses that emptied it end the
    // engagement, `wiped`).
    let contact = elog_logic::contact(n_now, changed, || {
        // A casualty or kill establishes contact without a spatial query.
        if !*built {
            build_grids(world);
            *built = true;
        }
        in_reach(world, members)
    });
    let sl = &mut seat_log(s).slots[o];
    let stride = (frame - sl.last).max(1) as u32;
    let step = sl.win.sample(frame.max(0) as u32, contact, stride, CGAP);
    let opened = matches!(step, Step::Opened | Step::Reopened(_));
    match step {
        // The losses and kills since the last sample opened it (S1).
        Step::Opened => open_eng(s, o, world, members, kv0, kn0, frame),
        Step::Reopened(c) => {
            // The old window's last contact is more than the gap ago: what
            // happened since the last sample is the new one's.
            close_eng(s, o, c, EngEnd::Gap, kv0, kn0, frame);
            open_eng(s, o, world, members, kv0, kn0, frame);
        }
        Step::Closed(c) => {
            sl.fold_pending();
            close_eng(s, o, c, EngEnd::Gap, kv, kn, frame);
        }
        // Quiet: no contact, but an open window stays open within the gap.
        Step::Continued | Step::Quiet => {
            if sl.win.is_open() {
                sl.fold_pending();
            }
        }
    }
    // open_eng already inserted exactly this sample's live fighters.
    // Only later samples can add joins.
    let g = seat_log(s);
    if !opened && g.slots[o].win.is_open() {
        let (mut join, mut jval) = (0, 0);
        for &i in members {
            let u = &world.own[i as usize];
            if elog_logic::fights(&seen(u, false)) && g.parts[o].insert(u.handle) {
                join += 1;
                jval += i64::from(u.value);
            }
        }
        charge(COST_STEP * 8 * members.len() as i64);
        g.slots[o].join += join;
        g.slots[o].jval += jval;
    }
    // A slot that stays out lost its last fighters (S2): the engagement
    // ends `wiped`, and so does the sortie unless fighters join again.
    let sl = &mut g.slots[o];
    if elog_logic::emptied(sl.n_prev, n_now, sl.pend_gone) {
        sl.wiped_out = true;
        if let Some(c) = sl.win.close() {
            close_eng(s, o, c, EngEnd::Wiped, kv, kn, frame);
        }
    } else if n_now > 0 {
        sl.wiped_out = false;
    }
    // A retreat (on the odds, or a push's) ends the engagement.
    let sl = &mut seat_log(s).slots[o];
    if retreats > sl.seen_retreats {
        sl.exit = EXIT_RETREAT;
        sl.contacted_before_retreat = sl.engs > 0;
        if let Some(c) = sl.win.close() {
            close_eng(s, o, c, EngEnd::Retr, kv, kn, frame);
        }
    }
    let sl = &mut seat_log(s).slots[o];
    if returns > sl.seen_returns && lane(s, o).is_none() {
        sl.exit = EXIT_RETURN;
    }
    sl.seen_retreats = retreats;
    sl.seen_returns = returns;
    sl.clear_pending();
    // The fighters of this sample, for the next one's losses.
    let g = seat_log(s);
    let prev = &mut g.prev[o];
    if opened {
        prev.snapshot(&g.parts[o]);
        return;
    }
    prev.clear();
    for &i in members {
        let u = &world.own[i as usize];
        if elog_logic::fights(&seen(u, false)) {
            prev.insert(u.handle);
        }
    }
    charge(COST_STEP * 8 * members.len() as i64);
}

/// Opens slot `o`'s engagement: participants = its live fighters, plus the
/// fighters lost since the last sample (S1; `kv0`/`kn0` the kills then).
fn open_eng(s: usize, o: usize, world: &WorldView, members: &[u16], kv0: i64, kn0: i64, frame: i32) {
    let g = seat_log(s);
    let id = next_id(&mut g.next_eng);
    let parts = &mut g.parts[o];
    parts.clear();
    let (_, _, cover, cover_air) = grids();
    cover.clear();
    cover_air.clear();
    let sl = &g.slots[o];
    let (mut n, mut val, mut who) = (sl.pend_lc, sl.pend_lo, sl.pend_who);
    let (mut sx, mut sy, mut gn) = (0i64, 0i64, 0i64);
    let mut last = None;
    for &i in members {
        let u = &world.own[i as usize];
        let mut v = seen(u, false);
        if !elog_logic::fights(&v) {
            continue;
        }
        v.reach = elog_logic::cached_reach(&mut last, u.ty, reach);
        parts.insert(u.handle);
        n += 1;
        val += i64::from(u.value);
        who = who.with(u.handle);
        if !u.air {
            sx += v.x;
            sy += v.y;
            gn += 1;
        }
        // What it can hit, ground or air (S7).
        if v.hits & HIT_GROUND != 0 {
            cover.mark_square(v.x, v.y, v.reach);
        }
        if v.hits & HIT_AIR != 0 {
            cover_air.mark_square(v.x, v.y, v.reach);
        }
    }
    let (mut en, mut ev) = (0i64, 0i64);
    for e in world.enemy_units() {
        let c = if e.air { &*cover_air } else { &*cover };
        if !e.cloaked && elog_logic::enemy_counts(i64::from(e.value)) && c.has(cx(e.cell), cy(e.cell)) {
            en += 1;
            ev += i64::from(e.value);
        }
    }
    for b in world.enemy_buildings() {
        if elog_logic::enemy_counts(i64::from(b.cost)) && cover.has(cx(b.cell), cy(b.cell)) {
            en += 1;
            ev += i64::from(b.cost);
        }
    }
    charge(COST_STEP * (16 * members.len() + 3 * (world.en_len + world.en_bld_len)) as i64);
    let at = if gn > 0 { Some(botlog::Cell { x: n16(sx / gn), y: n16(sy / gn) }) } else { None };
    let sl = &mut g.slots[o];
    sl.eng = id;
    sl.w_lo = sl.pend_lo;
    sl.w_lc = sl.pend_lc;
    sl.w_k_val = kv0;
    sl.w_k_n = kn0;
    sl.join = 0;
    sl.jval = 0;
    let rec = EngOpen { eng: id, op: sl.id, n: n16(n), val: u32c(val), en: n16(en), ev: u32c(ev), at, who: who.value() };
    let sent = emit(s, frame, &rec);
    let sl = &mut seat_log(s).slots[o];
    sl.eo_sent = sent;
    if sent {
        sl.engs = sl.engs.saturating_add(1);
    }
}

fn close_eng(s: usize, o: usize, c: botlog::Closed, end: EngEnd, kv: i64, kn: i64, frame: i32) {
    let sl = &mut seat_log(s).slots[o];
    sl.ctc = sl.ctc.saturating_add(c.ctc);
    if !sl.eo_sent {
        // Its `eo` was dropped (frame budget): no `ec` either, so the
        // parser sees neither and `oc eng=` stays consistent.
        return;
    }
    sl.eo_sent = false;
    let rec = EngClose {
        eng: sl.eng,
        op: sl.id,
        end,
        dur: c.dur,
        ctc: c.ctc,
        lo: u32c(sl.w_lo),
        ko: u32c(kv - sl.w_k_val),
        lc: n16(sl.w_lc),
        kc: n16(kn - sl.w_k_n),
        join: n16(sl.join),
        jval: u32c(sl.jval),
    };
    emit(s, frame, &rec);
}

fn close_op(s: usize, o: usize, ops: &Ops, strat: &Strategy, n_now: i32, frame: i32) {
    let (kv, kn) = kills(s, o, &seat_log(s).slots[o]);
    let (retreats, returns) = counters(s, o, ops);
    let ln = lane(s, o);
    let g = seat_log(s);
    let sl = &mut g.slots[o];
    // Retreat or return since the last sample (the sortie ended in between).
    if retreats > sl.seen_retreats {
        sl.exit = EXIT_RETREAT;
        sl.contacted_before_retreat = sl.engs > 0;
    } else if returns > sl.seen_returns && ln.is_none() {
        sl.exit = EXIT_RETURN;
    }
    // The fighters of the last sample all lost since, or the slot was
    // emptied earlier and no fighter joined again (S2).
    let wiped = sl.wiped_out || elog_logic::wiped(sl.n_prev, sl.pend_gone);
    if sl.win.is_open() {
        sl.fold_pending();
    }
    sl.clear_pending();
    g.prev[o].clear();
    let sl = &mut g.slots[o];
    if let Some(c) = sl.win.close() {
        close_eng(s, o, c, if wiped { EngEnd::Wiped } else { EngEnd::Opend }, kv, kn, frame);
    }
    let sl = &mut seat_log(s).slots[o];
    let op = &ops.ops[o];
    let (kind, exit, no_units, stalled) = match ln {
        Some(l) => (
            Kind::Push,
            if l.retreats > sl.seen_retreats || sl.exit == EXIT_RETREAT { Exit::Retreat } else { Exit::Return },
            sl.s_arty > 0 && l.arty_lost - sl.s_arty_lost >= sl.s_arty,
            l.stall_aborts > sl.s_stall,
        ),
        None => {
            let exit = match sl.exit {
                EXIT_NONE => Exit::None,
                EXIT_RETREAT => Exit::Retreat,
                _ => Exit::Return,
            };
            let kind = if o as u8 == OP_ATTACK { Kind::Attack } else { Kind::Task };
            (kind, exit, exit == Exit::None && n_now == 0, false)
        }
    };
    let fell = op.fell > sl.s_fell;
    let input = EndIn {
        kind,
        contacted: sl.engs > 0,
        contacted_before_retreat: sl.contacted_before_retreat,
        wiped,
        recalled: o as u8 == OP_ATTACK && strat.recalls > sl.s_recalls,
        exit,
        stalled,
        fell,
        no_units,
    };
    let (res, why) = elog_logic::op_result(&input);
    let res = match res {
        Res::Done => OpRes::Done,
        Res::Fail => OpRes::Fail,
        Res::Wiped => OpRes::Wiped,
        Res::Retr => OpRes::Retr,
        Res::Rway => OpRes::Rway,
        Res::Noc => OpRes::Noc,
        Res::Recall => OpRes::Recall,
    };
    let why = match why {
        elog_logic::Why::Goal => botlog::Why::Goal,
        elog_logic::Why::Timeout => botlog::Why::Timeout,
        elog_logic::Why::Ratio => botlog::Why::Ratio,
        elog_logic::Why::Urgent => botlog::Why::Urgent,
        elog_logic::Why::Tgone => botlog::Why::Tgone,
        elog_logic::Why::Nounits => botlog::Why::Nounits,
    };
    // The main attack's objective: a target building fell.
    let goal = (o as u8 == OP_ATTACK).then_some(botlog::Permille(if fell { 1000 } else { 0 }));
    let rec = OpClose {
        op: sl.id,
        res,
        dur: u32c(i64::from(frame - sl.start)),
        eng: sl.engs,
        ctc: sl.ctc,
        lo: u32c(sl.l_val - sl.s_l_val),
        ko: u32c(kv - sl.s_k_val),
        lc: n16(sl.l_n - sl.s_l_n),
        kc: n16(kn - sl.s_k_n),
        goal,
        why: Some(why),
    };
    sl.active = false;
    sl.seen_retreats = retreats;
    sl.seen_returns = returns;
    emit(s, frame, &rec);
}

// ------------------------------------------------- FASTTRACK D1 decisions

/// The rule's `pr` for a force worth `ours` against `theirs`.
fn rule_prediction(op: u16, th: Option<u16>, ours: i64, theirs: i64) -> botlog::Prediction {
    let (lo, ko) = lanchester_losses(ours, theirs);
    botlog::Prediction {
        op,
        th,
        src: botlog::PredSrc::Rule,
        pc: botlog::Permille(if theirs > 0 { 1000 } else { 0 }),
        lo: botlog::Permille(lo),
        ko: botlog::Permille(ko),
        dur: 0,
        blo: botlog::Permille(lo),
        bko: botlog::Permille(ko),
    }
}

/// The `cx` of candidate `k` of decision `th`: the fields of its row.
fn cand_force(th: u16, k: u16, row: &features::Row) -> botlog::CandForce {
    botlog::CandForce {
        th,
        k,
        act: row.act,
        n: row.n,
        val: row.val,
        bud: row.bud,
        pri: row.pri,
        eta: row.eta,
        def: row.def,
        en: row.en,
    }
}

/// End of seat `s`'s strategy think: `tk`, a `cd` + `cx` per operation
/// family in play (the candidates `t`, features.rs), and the `ft op=0`
/// summary (module doc). The `cd` lines are written with the `cx` lines,
/// `D1_LATER_THINK` frames later, so they carry the model's correction of
/// this think (model.rs, taken the frame after it).
pub fn think(s: usize, th: u16, strat: &Strategy, world: &WorldView, ops: &Ops, t: &ThinkCands, frame: i32) {
    let k = t.k;
    let c = &t.c;
    let net = &t.net;
    let order = &t.order;
    let (e_armyn, e_harv, e_air, e_def) = (t.e_armyn, t.e_harv, t.e_air, t.e_def);
    let g = seat_log(s);
    g.think_th = th;
    g.think_at = frame;
    let keep = c[..k].iter().filter(|x| x.sel).count();
    let summary = frame >= g.ft_next;
    if summary {
        g.ft_next = frame + D1_FT_EVERY;
    }
    let lines = 1 + 2 * k + 5 + if summary { 3 } else { 0 };
    emit_d1(s, frame, &botlog::Think {
        th,
        cand: k as u16,
        pre: k as u16,
        pick: 0,
        keep: keep as u16,
        cost: botlog::LINE_OPS_ESTIMATE * lines as u32,
    });
    for (rank, &j) in order[..k].iter().enumerate() {
        let j = usize::from(j);
        let x = c[j];
        let op = &ops.ops[usize::from(x.o)];
        let rej = if x.sel {
            None
        } else if op.paused {
            Some(botlog::Reject::Risk)
        } else if x.n == 0 {
            Some(botlog::Reject::Res)
        } else if x.goal == 0 {
            Some(botlog::Reject::Other)
        } else if net[j] < 0 {
            Some(botlog::Reject::Low)
        } else {
            Some(botlog::Reject::Timing)
        };
        let row = features::think_row(t, j, ops);
        let kk = (rank + 1) as u16;
        let cd = botlog::Candidate {
            th,
            k: kk,
            fam: row.fam,
            tgt: log_cell(x.goal),
            net: row.rule,
            adj: None,
            ps: botlog::Permille(row.ps),
            lo: row.lo,
            dur: x.eta.unwrap_or(0),
            sel: x.sel,
            rej,
        };
        // FASTTRACK D6: written with the cx, with the model's correction.
        d1_later(s, frame, frame + D1_LATER_THINK, D1Rec::ThinkCand(cd, x.o, frame));
        d1_later(s, frame, frame + D1_LATER_THINK, D1Rec::Force(cand_force(th, kk, &row)));
    }
    // M2 S0: the context snapshot of this think (`xa..xd`, context.rs)
    // and the econ model's outputs on it (`xe`).
    context_lines(s, th, frame);
    // The summary (PROBE-like; the enemy's cash is not read).
    if !summary {
        return;
    }
    let (mut armyn, mut air) = (0i64, 0i64);
    for u in world.own_units() {
        if !u.support {
            armyn += 1;
            if u.air {
                air += i64::from(u.value);
            }
        }
    }
    let en = &world.enemies[..world.enemies_len];
    let cash = vera20k_sdk::get(vera20k_sdk::prelude::House(world.me), vera20k_sdk::prelude::Prop::Money).unwrap_or(0);
    let groups: [(botlog::FeatGroup, [i64; 8]); 3] = [
        (
            botlog::FeatGroup::Go,
            [cash, world.army_value, armyn, world.defense_value, world.base_value, world.own_bld_len as i64, i64::from(world.harv_now), air],
        ),
        (
            botlog::FeatGroup::Ge,
            [
                world.enemies_len as i64,
                en.iter().map(|e| e.army_value).sum(),
                e_armyn,
                e_def,
                en.iter().map(|e| e.base_value).sum(),
                world.en_bld_len as i64,
                e_harv,
                e_air,
            ],
        ),
        (
            botlog::FeatGroup::Gs,
            [
                i64::from(strat.level),
                strat.threat,
                if strat.threat_eta == i32::MAX { -1 } else { i64::from(strat.threat_eta) },
                strat.reach,
                i64::from(strat.aggression),
                i64::from(strat.home_pct),
                i64::from(strat.attack_pct),
                i64::from(strat.inferior),
            ],
        ),
    ];
    for (g, v) in groups {
        let mut w = [0i32; 8];
        for (a, b) in w.iter_mut().zip(v) {
            *a = features::i32c(b);
        }
        if let Some(v) = botlog::List::new(&w) {
            d1_later(s, frame, frame + D1_LATER_THINK, D1Rec::Feat(botlog::Features { op: 0, th: Some(th), g, v }));
        }
    }
}

/// M2 S0: a new think id of seat `s` (the strategy think's `th`, which is
/// also its context snapshot's id).
pub fn think_id(s: usize) -> u16 {
    next_id(&mut seat_log(s).next_th)
}

/// M2 S0: seat `s`'s latest context snapshot as `ft op=0 th=<th> g=xa..xd`
/// (the 32 raw values, `CTX_FEATURES` order) and, when the econ model ran
/// on it, `g=xe`.
fn context_lines(s: usize, th: u16, frame: i32) {
    let c = crate::context::get(s);
    if c.id != th {
        return;
    }
    let due = frame + D1_LATER_THINK;
    let groups = [botlog::FeatGroup::Xa, botlog::FeatGroup::Xb, botlog::FeatGroup::Xc, botlog::FeatGroup::Xd];
    for (i, g) in groups.into_iter().enumerate() {
        let mut w = [0i32; 8];
        for (a, &b) in w.iter_mut().zip(&c.v[8 * i..8 * i + 8]) {
            *a = features::i32c(b);
        }
        if let Some(v) = botlog::List::new(&w) {
            d1_later(s, frame, due, D1Rec::Feat(botlog::Features { op: 0, th: Some(th), g, v }));
        }
    }
    if let Some((out, id)) = crate::model::econ_out(s)
        && id == th
    {
        let w: [i32; crate::model::ECON_OUT] = out.map(i32::from);
        if let Some(v) = botlog::List::new(&w) {
            d1_later(s, frame, due, D1Rec::Feat(botlog::Features { op: 0, th: Some(th), g: botlog::FeatGroup::Xe, v }));
        }
    }
}

/// M2 S0: the `xp` line of decision `th` of seat `s` (fam `fam`), written
/// with the decision's other lines (`due`, after its `tk`). The decision's
/// candidates must be listed feasible first (`cd k` = index + 1), so the
/// pick's `k` is within 1..=n and `p` covers the first min(n, 8). Nothing
/// when no candidate was feasible.
pub(crate) fn xp(s: usize, frame: i32, due: i32, th: u16, fam: botlog::Fam, pick: &crate::xp_logic::Pick) {
    let n = usize::from(pick.n);
    if n == 0 || pick.k >= n {
        return;
    }
    let m = n.min(crate::xp_logic::LIST);
    let Some(p) = botlog::Probs::new(&pick.p[..m]) else { return };
    d1_later(s, frame, due, D1Rec::Xp(botlog::Explore {
        th,
        fam,
        k: (pick.k + 1) as u16,
        n: pick.n,
        ex: pick.ex,
        lp: pick.lp,
        ctx: crate::context::get(s).id,
        p,
    }));
}

/// M2 S0: the `xp` of a rule's choice `k` among `n` feasible candidates
/// (log only: no exploration, probability 1).
pub fn rule_pick(n: usize, k: usize) -> crate::xp_logic::Pick {
    let mut p = [0; crate::xp_logic::LIST];
    if k < p.len() {
        p[k] = 100_000;
    }
    crate::xp_logic::Pick { k, n: n as u16, ex: false, lp: 0, np: n.min(p.len()), p }
}

/// M2 S0: a log-only go/hold decision of seat `s` (family `fam`): the
/// rule went (`go`) or held; `tgt`, `net` (the rule's score of going, if
/// any), the force `n`/`val` and what it answers `en`.
#[allow(clippy::too_many_arguments)]
pub fn go_hold(s: usize, frame: i32, fam: botlog::Fam, tgt: i64, go: bool, net: i64, n: i64, val: i64, en: i64) {
    let f = DCand { tgt, n, val, en, ..DCand::NONE };
    let c = [DCand { act: botlog::Act::Go, net, ..f }, DCand { act: botlog::Act::Hold, net: 0, ..f }];
    let k = usize::from(!go);
    decision(s, frame, fam, &c, k, Some(&rule_pick(2, k)));
}

/// M2 S0: one candidate of a decision written by [`decision`]: its `cd`
/// (`tgt`, `net` the decision score, `adj` the model's part of it, `ps`,
/// `lo`, `dur`, feasible `ok`) and `cx` (`act` and the force fields).
#[derive(Clone, Copy)]
pub struct DCand {
    pub act: botlog::Act,
    pub tgt: i64,
    pub net: i64,
    pub adj: Option<i64>,
    pub ps: i64,
    pub lo: i64,
    pub dur: i64,
    pub ok: bool,
    pub n: i64,
    pub val: i64,
    pub bud: i64,
    pub pri: i64,
    pub eta: Option<i64>,
    pub def: i64,
    pub en: i64,
}

impl DCand {
    pub const NONE: DCand = DCand { act: botlog::Act::Other, tgt: 0, net: 0, adj: None, ps: 0, lo: 0, dur: 0, ok: true, n: 0, val: 0, bud: 0, pri: 0, eta: None, def: 0, en: 0 };
}

/// M2 S0: a decision of seat `s` (family `fam`) as a `tk`, a `cd` + `cx`
/// per candidate (`c`, feasible first) and, with `pick` (explore.rs), its
/// `xp`; `chosen` the index taken. Written `D1_LATER_FIGHT` frames later
/// through the held-back queue; skipped when the queue is short of room.
/// Returns the decision's th (0 when not written).
pub fn decision(s: usize, frame: i32, fam: botlog::Fam, c: &[DCand], chosen: usize, pick: Option<&crate::xp_logic::Pick>) -> u16 {
    let lines = 1 + 2 * c.len() + usize::from(pick.is_some());
    if c.is_empty() || d1_room(s) < lines + 16 {
        return 0;
    }
    let g = seat_log(s);
    let th = next_id(&mut g.next_th);
    let keep = g.slots.iter().filter(|x| x.active).count();
    let due = frame + D1_LATER_FIGHT;
    let pre = c.iter().filter(|x| x.ok).count();
    d1_later(s, frame, due, D1Rec::Think(botlog::Think {
        th,
        cand: c.len() as u16,
        pre: pre as u16,
        pick: if chosen < c.len() { (chosen + 1) as u16 } else { 0 },
        keep: keep as u16,
        cost: botlog::LINE_OPS_ESTIMATE * lines as u32,
    }));
    for (i, x) in c.iter().enumerate() {
        let k = (i + 1) as u16;
        let sel = i == chosen;
        d1_later(s, frame, due, D1Rec::Cand(botlog::Candidate {
            th,
            k,
            fam,
            tgt: log_cell(x.tgt),
            net: features::i32c(x.net),
            adj: x.adj.map(features::i32c),
            ps: botlog::Permille(x.ps.clamp(0, 1000) as u16),
            lo: u32c(x.lo),
            dur: n16(x.dur),
            sel,
            rej: if sel {
                None
            } else if !x.ok {
                Some(botlog::Reject::Res)
            } else {
                Some(botlog::Reject::Low)
            },
        }));
        d1_later(s, frame, due, D1Rec::Force(botlog::CandForce {
            th,
            k,
            act: x.act,
            n: n16(x.n),
            val: u32c(x.val),
            bud: u32c(x.bud),
            pri: features::i32c(x.pri),
            eta: x.eta.map(n16),
            def: u32c(x.def),
            en: u32c(x.en),
        }));
    }
    if let Some(pk) = pick {
        xp(s, frame, due, th, fam, pk);
    }
    th
}

/// `tactics::fight` after the odds (`sq.ratio`): the commit/retreat rule as
/// two candidates (module doc). `units`, `defenses`: the enemy around.
/// FASTTRACK D6: `eval` is the rule (features.rs) and `adj` the model's
/// correction the decision used (model.rs; `None`: the rule alone), whose
/// score `score` (retreat below 0) gave `rule_retreat`.
/// M2 S0: at the points it logs (a new engagement, every `D1_FIGHT_EVERY`
/// frames, every retreat) the choice is a decision between the rule's pick
/// (listed first) and the other one, `hold` scoring `score` and `retr`
/// `-score`, explored (explore.rs) with an `xp` line; returns the choice
/// (elsewhere the rule's).
#[allow(clippy::too_many_arguments)]
pub fn fight(sq: &Squad, rule: &Rule, units: i64, defenses: i64, eval: &FightEval, adj: Option<i64>, score: i64, rule_retreat: bool, frame: i32) -> bool {
    let Some((s, o, _, _)) = features::locate(sq) else { return rule_retreat };
    let g = seat_log(s);
    let new_fight = g.fight_since[o] != sq.mode_since || g.fight_at[o] == 0;
    let again = new_fight || frame - g.fight_at[o] >= D1_FIGHT_EVERY;
    let room = g.fight_frame != frame;
    if !(rule_retreat || (again && room)) {
        return rule_retreat;
    }
    // The rule's pick first (k = 1).
    let f = fam(o);
    let sc = |hold: bool| if hold { score } else { score.saturating_neg() };
    let c = [crate::explore::cand(s, sc(!rule_retreat), true, f, !rule_retreat), crate::explore::cand(s, sc(rule_retreat), eval.forced.is_none(), f, rule_retreat)];
    let pick = crate::explore::choose(s, &c, 0, FIGHT_TAU);
    let retreat = eval.forced.unwrap_or(rule_retreat != (pick.k == 1));
    let g = seat_log(s);
    if !retreat {
        g.fight_frame = frame;
    }
    g.fight_since[o] = sq.mode_since;
    g.fight_at[o] = frame;
    let th = next_id(&mut g.next_th);
    let keep = g.slots.iter().filter(|x| x.active).count();
    let op_id = g.slots[o].active.then_some(g.slots[o].id);
    let at = if sq.centroid != 0 { sq.centroid } else { sq.goal };
    let theirs = units + defenses;
    let hold_row = &eval.hold;
    let lines = 1 + 4 + 1 + usize::from(op_id.is_some());
    let due = frame + D1_LATER_FIGHT;
    d1_later(s, frame, due, D1Rec::Think(botlog::Think { th, cand: 2, pre: 2, pick: (pick.k + 1) as u16, keep: keep as u16, cost: botlog::LINE_OPS_ESTIMATE * lines as u32 }));
    // The rule's pick first.
    let both = if rule_retreat { [botlog::Act::Retr, botlog::Act::Hold] } else { [botlog::Act::Hold, botlog::Act::Retr] };
    for (rank, act) in both.into_iter().enumerate() {
        let hold = act == botlog::Act::Hold;
        let sel = hold != retreat;
        // `retr` is the negative of `hold` (its rule score, correction and
        // win share), with no loss.
        let sign = if hold { 1 } else { -1 };
        let row = features::Row {
            act,
            rule: sign * hold_row.rule,
            ps: if hold { hold_row.ps } else { 1000 - hold_row.ps },
            lo: if hold { hold_row.lo } else { 0 },
            ..*hold_row
        };
        d1_later(s, frame, due, D1Rec::Cand(botlog::Candidate {
            th,
            k: (rank + 1) as u16,
            fam: row.fam,
            tgt: log_cell(at),
            net: features::i32c(sign as i64 * score),
            adj: adj.map(|a| features::i32c(sign as i64 * a)),
            ps: botlog::Permille(row.ps),
            lo: row.lo,
            dur: 0,
            sel,
            rej: if sel {
                None
            } else if hold {
                Some(botlog::Reject::Risk)
            } else {
                Some(botlog::Reject::Hold)
            },
        }));
        d1_later(s, frame, due, D1Rec::Force(cand_force(th, (rank + 1) as u16, &row)));
    }
    xp(s, frame, due, th, f, &pick);
    if let Some(id) = op_id {
        d1_later(s, frame, due, D1Rec::Pred(rule_prediction(id, Some(th), rule.ours, theirs)));
    }
    retreat
}

/// ft/y-aa Y-04 (inbox 19: thresholds go to the model): one interception
/// decision as a think with two candidates, go and stay. The pick is the
/// rule's; the inputs beside it (`cx`): interceptors `n`/`val`, our eta
/// (`eta`), the enemy ground danger on the route (`def`), the air group's
/// value (`en`); `cd.net` the fire margin (percent of the group's need),
/// `cd.dur` the group's eta to the meeting point.
#[allow(clippy::too_many_arguments)]
pub fn aa_icpt(s: usize, frame: i32, point: i64, go: bool, rej: Option<botlog::Reject>, n: i64, val: i64, our_eta: i64, en_eta: i64, danger: i64, air_value: i64, fire_margin: i64) {
    let g = seat_log(s);
    let th = next_id(&mut g.next_th);
    let keep = g.slots.iter().filter(|x| x.active).count();
    let due = frame + D1_LATER_FIGHT;
    d1_later(s, frame, due, D1Rec::Think(botlog::Think { th, cand: 2, pre: 2, pick: 1, keep: keep as u16, cost: botlog::LINE_OPS_ESTIMATE * 5 }));
    let both = if go { [botlog::Act::Go, botlog::Act::Hold] } else { [botlog::Act::Hold, botlog::Act::Go] };
    for (rank, act) in both.into_iter().enumerate() {
        let is_go = act == botlog::Act::Go;
        let sel = is_go == go;
        d1_later(s, frame, due, D1Rec::Cand(botlog::Candidate {
            th,
            k: (rank + 1) as u16,
            fam: fam(crate::operations::OP_HOME as usize),
            tgt: log_cell(point),
            net: features::i32c(if is_go { fire_margin } else { -fire_margin }),
            adj: None,
            ps: botlog::Permille(500),
            lo: 0,
            dur: n16(en_eta),
            sel,
            rej: if sel {
                None
            } else if is_go {
                Some(rej.unwrap_or(botlog::Reject::Other))
            } else {
                Some(botlog::Reject::Low)
            },
        }));
        d1_later(s, frame, due, D1Rec::Force(botlog::CandForce {
            th,
            k: (rank + 1) as u16,
            act,
            n: n16(n),
            val: u32c(val),
            bud: 0,
            pri: 0,
            eta: if is_go { Some(n16(our_eta)) } else { None },
            def: u32c(danger),
            en: u32c(air_value),
        }));
    }
    // M2 S0: the rule's pick (listed first), log only.
    xp(s, frame, due, th, fam(crate::operations::OP_HOME as usize), &rule_pick(2, 0));
}

/// ft/y-aa: one AA choice (an amount of AA, an escort share) for the D1
/// log: the candidates in order, the chosen one `sel`.
#[derive(Clone, Copy)]
pub struct AaCand {
    pub go: bool,
    pub sel: bool,
    /// Coverage of the need with this choice, percent (cd.net).
    pub net: i64,
    pub n: i64,
    pub val: i64,
    pub bud: i64,
    pub pri: i64,
    pub def: i64,
    pub en: i64,
}

pub fn aa_choice(s: usize, frame: i32, op: u8, tgt: i64, dur: i64, cands: &[AaCand]) {
    let g = seat_log(s);
    let th = next_id(&mut g.next_th);
    let keep = g.slots.iter().filter(|x| x.active).count();
    let due = frame + D1_LATER_FIGHT;
    let pick = cands.iter().position(|c| c.sel).map_or(0, |k| k + 1);
    d1_later(s, frame, due, D1Rec::Think(botlog::Think { th, cand: cands.len() as u16, pre: cands.len() as u16, pick: pick as u16, keep: keep as u16, cost: botlog::LINE_OPS_ESTIMATE * (1 + 2 * cands.len() as u32) }));
    for (i, c) in cands.iter().enumerate() {
        let k = (i + 1) as u16;
        d1_later(s, frame, due, D1Rec::Cand(botlog::Candidate {
            th,
            k,
            fam: fam(usize::from(op)),
            tgt: log_cell(tgt),
            net: features::i32c(c.net),
            adj: None,
            ps: botlog::Permille(500),
            lo: 0,
            dur: n16(dur),
            sel: c.sel,
            rej: if c.sel { None } else { Some(botlog::Reject::Other) },
        }));
        d1_later(s, frame, due, D1Rec::Force(botlog::CandForce {
            th,
            k,
            act: if c.go { botlog::Act::Go } else { botlog::Act::Hold },
            n: n16(c.n),
            val: u32c(c.val),
            bud: u32c(c.bud),
            pri: features::i32c(c.pri),
            eta: None,
            def: u32c(c.def),
            en: u32c(c.en),
        }));
    }
    // M2 S0: the rule's pick, log only (every candidate is feasible).
    if pick > 0 {
        xp(s, frame, due, th, fam(usize::from(op)), &rule_pick(cands.len(), pick - 1));
    }
}

/// ft/cap4: one candidate of a rule's choice for the D1 log, any family
/// and act (`choice`). `net` the rule's score or the feature that
/// ranks it, the `cx` fields the model's inputs beside it.
#[derive(Clone, Copy)]
pub struct Choice {
    pub fam: botlog::Fam,
    pub act: botlog::Act,
    pub sel: bool,
    pub rej: botlog::Reject,
    pub net: i64,
    pub n: i64,
    pub val: i64,
    pub bud: i64,
    pub pri: i64,
    /// Frames to act (`-` when < 0).
    pub eta: i64,
    pub def: i64,
    pub en: i64,
}

impl Choice {
    pub const fn new(fam: botlog::Fam, act: botlog::Act) -> Self {
        Self { fam, act, sel: false, rej: botlog::Reject::Other, net: 0, n: 0, val: 0, bud: 0, pri: 0, eta: -1, def: 0, en: 0 }
    }
}

/// ft/cap4 (the rule picks, the model learns): one decision
/// as a think with its candidates in order, the picked one `sel`.
pub fn choice(s: usize, frame: i32, tgt: i64, dur: i64, cands: &[Choice]) {
    let g = seat_log(s);
    let th = next_id(&mut g.next_th);
    let keep = g.slots.iter().filter(|x| x.active).count();
    let due = frame + D1_LATER_FIGHT;
    let pick = cands.iter().position(|c| c.sel).map_or(0, |k| k + 1);
    d1_later(s, frame, due, D1Rec::Think(botlog::Think { th, cand: cands.len() as u16, pre: cands.len() as u16, pick: pick as u16, keep: keep as u16, cost: botlog::LINE_OPS_ESTIMATE * (1 + 2 * cands.len() as u32) }));
    for (i, c) in cands.iter().enumerate() {
        let k = (i + 1) as u16;
        d1_later(s, frame, due, D1Rec::Cand(botlog::Candidate {
            th,
            k,
            fam: c.fam,
            tgt: log_cell(tgt),
            net: features::i32c(c.net),
            adj: None,
            ps: botlog::Permille(500),
            lo: 0,
            dur: n16(dur),
            sel: c.sel,
            rej: if c.sel { None } else { Some(c.rej) },
        }));
        d1_later(s, frame, due, D1Rec::Force(botlog::CandForce {
            th,
            k,
            act: c.act,
            n: n16(c.n),
            val: u32c(c.val),
            bud: u32c(c.bud),
            pri: features::i32c(c.pri),
            eta: if c.eta >= 0 { Some(n16(c.eta)) } else { None },
            def: u32c(c.def),
            en: u32c(c.en),
        }));
    }
}
