//! FASTTRACK D6, M2 S0: the model scoring layer. The bot declares three
//! optional models in `vera.models` (feature `infer`; RFC 0003):
//! - `econ` (index 0): the seat's global context (`CTX_LEN` × i8) → 6 × i16
//!   economy predictions; run once per strategy think, logged (`ft op=0
//!   g=xe`), not used by a decision yet;
//! - `prod` (1): a production candidate row (`CAND_LEN` × i8) → 1 × i16;
//! - `action` (2): a tactics candidate row (`CAND_LEN` × i8) → 1 × i16.
//! A row's output times the package's output scale is a correction of the
//! row's rule score in the decision's own score units (full-range additive
//! residual; the action corrections clamp to `model_adj_max`).
//!
//! Two ways in: the think's and the fights' action rows are queued in
//! frame F and go in one `infer_submit` per seat at the frame's end,
//! taken at F+1 (`begin_frame`; D6); the target choices, air sorties and
//! production decisions score their rows at once (`run`, `infer_run`), so
//! the rows scored are the rows decided on.
//!
//! The decisions use `rule + correction` (`model_mode` 2, the default; 3
//! the correction alone; 1 logs it and decides by the rule; 0 turns the
//! layer off: no call, no charge). An unbound optional slot leaves its decisions
//! to the rule. Invalid bindings fail at launch.

use crate::feat_logic::{CAND_LEN, CTX_LEN};
use crate::features::{self, FightEval, Row, ThinkCands};
use crate::operations::{OP_ATTACK, OPS, Ops};
use crate::params::p;
use crate::tactics::{Rule, Squad};
use crate::util::Line;

const SEATS: usize = 8;
/// Rows of one request (the engine's `max_rows`).
pub const MAX_ROWS: usize = 64;
/// The models (`vera.models` order).
pub const ECON: usize = 0;
pub const PROD: usize = 1;
pub const ACTION: usize = 2;
const SLOTS: usize = 3;
const NAMES: [&str; SLOTS] = ["econ", "prod", "action"];
/// Input length and output length of each model.
const IN_LEN: [usize; SLOTS] = [CTX_LEN, CAND_LEN, CAND_LEN];
pub const ECON_OUT: usize = 6;
#[cfg_attr(not(feature = "infer"), allow(dead_code))]
const OUT_LEN: [usize; SLOTS] = [ECON_OUT, 1, 1];
/// A fight's correction serves the fights of the same engagement this many
/// frames after its row (two tactics passes).
const FIGHT_STALE: i32 = 30;
/// Frames between two `SC model` summary lines of a seat.
const STATS_EVERY: i32 = 900;

/// The loader checks required bindings and every bound interface before start.
#[cfg(feature = "infer")]
const fn entry(b: &mut [u8; MODELS_LEN], mut at: usize, name: &[u8], contract: u16, optional: bool, input: u32, outputs: &[(u8, u32)]) -> usize {
    const fn put(b: &mut [u8; MODELS_LEN], at: usize, bytes: &[u8]) -> usize {
        let mut j = 0;
        while j < bytes.len() {
            b[at + j] = bytes[j];
            j += 1;
        }
        at + j
    }
    at = put(b, at, &(name.len() as u16).to_le_bytes());
    at = put(b, at, name);
    at = put(b, at, &1u16.to_le_bytes());
    at = put(b, at, &contract.to_le_bytes());
    at = put(b, at, &[optional as u8, 8]);
    at = put(b, at, &input.to_le_bytes());
    at = put(b, at, &(outputs.len() as u16).to_le_bytes());
    let mut i = 0;
    while i < outputs.len() {
        at = put(b, at, &[outputs[i].0]);
        at = put(b, at, &outputs[i].1.to_le_bytes());
        i += 1;
    }
    at
}

#[cfg(feature = "infer")]
const MODELS_LEN: usize = 5 + 3 * 19 + 4 + 4 + 6 + if cfg!(feature = "entity") { 14 + 6 + 10 } else { 0 };

#[cfg(feature = "infer")]
#[unsafe(link_section = "vera.models")]
#[used]
static MODELS: [u8; MODELS_LEN] = {
    let mut b = [0u8; MODELS_LEN];
    b[0] = 1;
    b[1] = SLOTS as u8 + cfg!(feature = "entity") as u8;
    let (mut at, mut i) = (5, 0);
    while i < SLOTS {
        at = entry(&mut b, at, NAMES[i].as_bytes(), 1, true, IN_LEN[i] as u32, &[(16, OUT_LEN[i] as u32)]);
        i += 1;
    }
    #[cfg(feature = "entity")]
    let at = entry(&mut b, at, b"entity", 2, false, entity::INPUT as u32, &entity::OUTPUTS);
    assert!(at == MODELS_LEN);
    b
};

/// What `infer_info` said about a model.
#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "infer"), allow(dead_code))]
enum Info {
    Unknown,
    /// Bound, of the declared interface: the output scale, 16.16 fixed.
    Ready(i64),
    /// Not bound (NotFound) or the imports are missing.
    Absent,
    /// Bound but not usable (another interface, a failed call).
    Broken(i32),
}

static mut INFO: [Info; SLOTS] = [Info::Unknown; SLOTS];

/// The seat whose steps run now (`set_seat`, from the frame's seat loop).
static mut CURRENT: usize = 0;

/// The seat loop of a frame starts seat `s`'s steps.
pub fn set_seat(s: usize) {
    // SAFETY: single-threaded module.
    unsafe { CURRENT = s };
}

/// What a queued action row is for.
#[derive(Clone, Copy)]
enum Meta {
    None,
    /// A think's row of slot `o`, its target cell.
    Think { o: u8, goal: i64 },
    /// A fight's `hold` row of slot `o`, the engagement's `mode_since`.
    Fight { o: u8, since: i32 },
}

#[derive(Clone, Copy)]
struct FightAdj {
    adj: i64,
    frame: i32,
    since: i32,
    valid: bool,
}

/// Counters of one seat (the `SC model` line).
#[derive(Clone, Copy)]
struct Stats {
    thinks: u32,
    fights: u32,
    rows: u32,
    submits: u32,
    submit_errs: u32,
    takes: u32,
    take_errs: u32,
    lost: u32,
    used_attack: u32,
    used_fight: u32,
    flips: u32,
    /// Immediate runs per model, their rows, their failures.
    runs: [u32; SLOTS],
    run_rows: [u32; SLOTS],
    run_errs: [u32; SLOTS],
    last_err: i32,
}

struct SeatModel {
    /// Action rows queued this frame.
    n: usize,
    meta: [Meta; MAX_ROWS],
    /// The request waiting for `infer_take`: ticket (0: none), frame, rows.
    ticket: i32,
    sub_frame: i32,
    sub_n: usize,
    sub_meta: [Meta; MAX_ROWS],
    /// The latest think's corrections, by slot, with its frame and targets.
    think_frame: i32,
    think_adj: [Option<i64>; OPS],
    think_goal: [i64; OPS],
    fight: [FightAdj; OPS],
    /// The latest econ outputs (raw i16) and the context id they are of.
    econ: [i16; ECON_OUT],
    econ_ctx: u16,
    stats: Stats,
    stats_at: i32,
}

// Zero-initialised (bss): the row buffers cost nothing in the wasm file.
static mut ROWS: [[[i8; CAND_LEN]; MAX_ROWS]; SEATS] = [[[0; CAND_LEN]; MAX_ROWS]; SEATS];

static mut MODEL_SEATS: [SeatModel; SEATS] = [const {
    SeatModel {
        n: 0,
        meta: [Meta::None; MAX_ROWS],
        ticket: 0,
        sub_frame: 0,
        sub_n: 0,
        sub_meta: [Meta::None; MAX_ROWS],
        think_frame: 0,
        think_adj: [None; OPS],
        think_goal: [0; OPS],
        fight: [FightAdj { adj: 0, frame: 0, since: 0, valid: false }; OPS],
        econ: [0; ECON_OUT],
        econ_ctx: 0,
        stats: Stats {
            thinks: 0,
            fights: 0,
            rows: 0,
            submits: 0,
            submit_errs: 0,
            takes: 0,
            take_errs: 0,
            lost: 0,
            used_attack: 0,
            used_fight: 0,
            flips: 0,
            runs: [0; SLOTS],
            run_rows: [0; SLOTS],
            run_errs: [0; SLOTS],
            last_err: 0,
        },
        stats_at: 0,
    }
}; SEATS];

fn seat(s: usize) -> &'static mut SeatModel {
    // SAFETY: single-threaded module; callers hold no other reference into
    // the table across this call.
    unsafe { &mut (*(&raw mut MODEL_SEATS))[s] }
}

fn rows(s: usize) -> &'static mut [[i8; CAND_LEN]; MAX_ROWS] {
    // SAFETY: as `seat`.
    unsafe { &mut (*(&raw mut ROWS))[s] }
}

fn info(m: usize) -> Info {
    // SAFETY: single-threaded module.
    unsafe { INFO[m] }
}

/// Model `m`'s output scale, 16.16, once `infer_info` accepted it.
fn scale(m: usize) -> Option<i64> {
    match info(m) {
        Info::Ready(scale) => Some(scale),
        _ => None,
    }
}

/// Asks `infer_info` once: the package's interface must be the declared
/// one (`IN_LEN` i8 in, one `OUT_LEN` i16 output).
#[cfg(feature = "infer")]
fn probe(m: usize) -> Info {
    let mut rec = [0u8; 64];
    let mut len = 0i32;
    // SAFETY: the buffers outlive the call.
    let status = unsafe { vera20k_sdk::sys::infer_info(m as i32, rec.as_mut_ptr(), rec.len() as i32, &mut len) };
    match status {
        0 => {}
        2 => return Info::Absent,
        other => return Info::Broken(other),
    }
    let u16_at = |i: usize| u16::from_le_bytes([rec[i], rec[i + 1]]);
    let u32_at = |i: usize| u32::from_le_bytes([rec[i], rec[i + 1], rec[i + 2], rec[i + 3]]);
    // InferInfo: format, contract, in_bits, 0, outputs, in_len, in_scale,
    // work (u64), max_rows, 0; then per output bits, 0[3], len, scale.
    if len != 44 || rec[4] != 8 || u16_at(6) != 1 || u32_at(8) as usize != IN_LEN[m] || rec[32] != 16 || u32_at(36) as usize != OUT_LEN[m] {
        return Info::Broken(-1);
    }
    let out_scale = f32::from_bits(u32_at(40));
    if !out_scale.is_finite() || out_scale <= 0.0 {
        return Info::Broken(-2);
    }
    // The 16.16 scale: the one float step, the same on every machine.
    let fx = (f64::from(out_scale) * 65536.0 + 0.5) as i64;
    if fx <= 0 { Info::Broken(-3) } else { Info::Ready(fx) }
}

#[cfg(not(feature = "infer"))]
fn probe(_m: usize) -> Info {
    Info::Absent
}

/// Whether model `m` scores this frame: the layer on (`model_mode` > 0)
/// and the model bound and accepted (asked at the first call).
pub fn ready(m: usize) -> bool {
    if p().model_mode <= 0 {
        return false;
    }
    if info(m) == Info::Unknown {
        let got = probe(m);
        // SAFETY: single-threaded module.
        unsafe { INFO[m] = got };
        let (state, code) = match got {
            Info::Ready(fx) => ("ready", fx),
            Info::Absent => ("absent", 0),
            Info::Broken(code) => ("broken", i64::from(code)),
            Info::Unknown => ("unknown", 0),
        };
        Line::new()
            .text("SC model info ")
            .text(NAMES[m])
            .text(" ")
            .text(state)
            .kv("code", code)
            .kv("len", IN_LEN[m] as i64)
            .kv("version", i64::from(features::CAND_VERSION))
            .log();
    }
    scale(m).is_some()
}

/// The action model scores (the think's and fights' rows).
pub fn on() -> bool {
    ready(ACTION)
}

/// Any model scores (the global context is then taken in the play build).
pub fn any_on() -> bool {
    // Probe all three (each logs its state once).
    let (a, b, c) = (ready(ECON), ready(PROD), ready(ACTION));
    a || b || c
}

/// Whether the corrections change decisions (`model_mode` 2 or 3).
pub fn deciding() -> bool {
    p().model_mode >= 2
}

/// The decision score of an action row: the rule with the model's clamped
/// correction (`model_mode` 2), or the correction alone (3).
pub fn score(rule: i64, adj: i64) -> i64 {
    let max = i64::from(p().model_adj_max.max(0));
    if p().model_mode >= 3 { adj.clamp(-features::ODDS_MAX, features::ODDS_MAX) } else { rule + adj.clamp(-max, max) }
}

/// The decision score of a production row: the rule plus the whole
/// correction (2), or the correction alone (3); the rule below 2.
#[allow(dead_code)] // M2 S0 items 3/4 call it.
pub fn score_full(rule: i64, adj: i64) -> i64 {
    match p().model_mode {
        ..=1 => rule,
        2 => rule + adj,
        _ => adj,
    }
}

/// Seat `s`'s row of `row` with its latest context.
pub fn pack(s: usize, row: &Row, out: &mut [i8; CAND_LEN]) {
    features::pack(row, &crate::context::get(s).v, out);
}

fn queue(s: usize, row: &Row, meta: Meta) {
    let m = seat(s);
    if m.n == MAX_ROWS {
        return;
    }
    pack(s, row, &mut rows(s)[m.n]);
    m.meta[m.n] = meta;
    m.n += 1;
}

/// The strategy think of seat `s` (features `t`): queues a row per
/// candidate and drops the previous think's corrections. Runs the econ
/// model on the think's context.
pub fn think(s: usize, t: &ThinkCands, ops: &Ops, frame: i32) {
    if s >= SEATS {
        return;
    }
    econ(s);
    if !on() {
        return;
    }
    for j in 0..t.k {
        let row = features::think_row(t, j, ops);
        queue(s, &row, Meta::Think { o: t.c[j].o, goal: t.c[j].goal });
    }
    let m = seat(s);
    m.think_frame = frame;
    m.think_adj = [None; OPS];
    m.stats.thinks += 1;
    crate::exec::charge(crate::exec::COST_STEP * 40 * t.k as i64);
}

/// The econ model on seat `s`'s latest context (raw outputs kept and
/// logged by the caller through [`econ_out`]).
fn econ(s: usize) {
    if !ready(ECON) {
        return;
    }
    let mut x = [0i8; CAND_LEN];
    let c = crate::context::get(s);
    crate::feat_logic::pack_ctx(&c.v, &mut x[..CTX_LEN]);
    let mut out = [0i16; ECON_OUT];
    let m = seat(s);
    m.stats.runs[ECON] += 1;
    m.stats.run_rows[ECON] += 1;
    let status = run_raw(ECON, &x[..CTX_LEN], 1, &mut out);
    if status != 0 {
        m.stats.run_errs[ECON] += 1;
        m.stats.last_err = 3000 + status;
        return;
    }
    m.econ = out;
    m.econ_ctx = c.id;
    crate::exec::charge(crate::exec::COST_STEP * 8);
}

/// The econ model's latest outputs for seat `s` and the context id they
/// are of (`None` without the model).
#[cfg_attr(feature = "play", allow(dead_code))]
#[allow(dead_code)] // M2 S0 items 3/4 call it.
pub fn econ_out(s: usize) -> Option<([i16; ECON_OUT], u16)> {
    if s >= SEATS || scale(ECON).is_none() || p().model_mode <= 0 {
        return None;
    }
    let m = seat(s);
    Some((m.econ, m.econ_ctx))
}

/// Scores `n` rows of seat `s` with model `m` (`PROD` or `ACTION`) at once:
/// the corrections (score units) in `adj`. `false` when the model does not
/// score (missing, off, failed): the rule decides.
#[allow(dead_code)] // M2 S0 items 3/4 call it.
pub fn run(m: usize, s: usize, x: &[[i8; CAND_LEN]], adj: &mut [i64]) -> bool {
    let n = x.len().min(MAX_ROWS).min(adj.len());
    if n == 0 || s >= SEATS || !ready(m) {
        return false;
    }
    let Some(fx) = scale(m) else { return false };
    let mut out = [0i16; MAX_ROWS];
    let st = &mut seat(s).stats;
    st.runs[m] += 1;
    st.run_rows[m] += n as u32;
    // SAFETY: `[[i8; CAND_LEN]]` is contiguous bytes.
    let bytes = unsafe { core::slice::from_raw_parts(x.as_ptr().cast::<i8>(), n * CAND_LEN) };
    let status = run_raw(m, bytes, n, &mut out[..n]);
    crate::exec::charge(crate::exec::COST_STEP * 4 * n as i64);
    if status != 0 {
        st.run_errs[m] += 1;
        st.last_err = 3000 + status;
        return false;
    }
    for i in 0..n {
        adj[i] = (i64::from(out[i]) * fx + (1 << 15)) >> 16;
    }
    true
}

/// The model's correction of slot `o`'s row of the think of frame `at`
/// with rule score `rule`, and the decision score; `None` until it came.
#[cfg_attr(feature = "play", allow(dead_code))]
pub fn think_adj(s: usize, o: usize, at: i32, rule: i64) -> Option<(i64, i64)> {
    if s >= SEATS || o >= OPS {
        return None;
    }
    let m = seat(s);
    if m.think_frame != at {
        return None;
    }
    m.think_adj[o].map(|adj| (adj, score(rule, adj)))
}

/// `main_attack::plan`: the odds it launches on. The think's correction
/// of the main attack applies when the plan's target is the one the think
/// scored, within the think cycle; else the odds stay.
pub fn attack_odds(goal: i64, odds: i64, need: i64, frame: i32) -> i64 {
    // SAFETY: single-threaded module.
    let s = unsafe { CURRENT };
    if s >= SEATS || !deciding() || scale(ACTION).is_none() {
        return odds;
    }
    let m = seat(s);
    let o = OP_ATTACK as usize;
    let fresh = frame - m.think_frame <= p().think_frames.max(6);
    match m.think_adj[o] {
        Some(adj) if fresh && goal != 0 && m.think_goal[o] == goal => {
            m.stats.used_attack += 1;
            // The score against 0 is the odds against the need.
            score(odds - need, adj) + need
        }
        _ => odds,
    }
}

/// The seat whose steps run now.
#[allow(dead_code)] // M2 S0 items 3/4 call it.
pub fn current() -> usize {
    // SAFETY: single-threaded module.
    unsafe { CURRENT }
}

/// `tactics::fight` after the odds: the rule (`eval`), queues the `hold`
/// row and gives the correction of the engagement's last row, if fresh,
/// and the decision score (retreat below 0).
pub fn fight(sq: &Squad, rule: &Rule, units: i64, defenses: i64, committed: bool, frame: i32) -> (FightEval, Option<i64>, i64) {
    // The play build without a model needs no slot (nothing logs the row).
    let located = if cfg!(not(feature = "play")) || on() { features::locate(sq) } else { None };
    let (s, o, budget, priority) = located.unwrap_or((SEATS, 0, 0, 0));
    let eval = features::fight_eval(sq, rule, units, defenses, committed, o, budget, priority);
    if s >= SEATS || !on() {
        return (eval, None, eval.margin);
    }
    queue(s, &eval.hold, Meta::Fight { o: o as u8, since: sq.mode_since });
    let m = seat(s);
    m.stats.fights += 1;
    let f = m.fight[o];
    if !f.valid || f.since != sq.mode_since || frame - f.frame > FIGHT_STALE {
        return (eval, None, eval.margin);
    }
    let decided = if deciding() { score(eval.margin, f.adj) } else { eval.margin };
    m.stats.used_fight += u32::from(deciding());
    m.stats.flips += u32::from((decided < 0) != (eval.margin < 0));
    (eval, Some(f.adj), decided)
}

/// Start of a frame: takes each seat's request of the frame before.
pub fn begin_frame(seats: usize, frame: i32) {
    let Some(fx) = scale(ACTION) else { return };
    for s in 0..seats.min(SEATS) {
        let m = seat(s);
        if m.ticket == 0 {
            continue;
        }
        let ticket = core::mem::replace(&mut m.ticket, 0);
        if m.sub_frame != frame - 1 {
            m.stats.lost += 1;
            continue;
        }
        let mut out = [0i16; MAX_ROWS];
        let n = m.sub_n;
        let status = take(ticket, &mut out[..n]);
        if status != 0 {
            m.stats.take_errs += 1;
            m.stats.last_err = 2000 + status;
            continue;
        }
        m.stats.takes += 1;
        for i in 0..n {
            // Points: output times the scale, rounded.
            let adj = (i64::from(out[i]) * fx + (1 << 15)) >> 16;
            match m.sub_meta[i] {
                Meta::Think { o, goal } => {
                    let o = usize::from(o);
                    m.think_adj[o] = Some(adj);
                    m.think_goal[o] = goal;
                }
                Meta::Fight { o, since } => {
                    m.fight[usize::from(o)] = FightAdj { adj, frame: m.sub_frame, since, valid: true };
                }
                Meta::None => {}
            }
        }
    }
}

/// End of a frame: submits each seat's queued action rows in one request.
pub fn end_frame(seats: usize, frame: i32) {
    if scale(ACTION).is_some() {
        for s in 0..seats.min(SEATS) {
            let m = seat(s);
            let n = core::mem::replace(&mut m.n, 0);
            if n == 0 {
                continue;
            }
            m.stats.rows += n as u32;
            let mut ticket = 0i32;
            let status = submit(&rows(s)[..n], &mut ticket);
            if status == 0 && ticket != 0 {
                m.stats.submits += 1;
                m.ticket = ticket;
                m.sub_frame = frame;
                m.sub_n = n;
                m.sub_meta[..n].copy_from_slice(&m.meta[..n]);
            } else {
                m.stats.submit_errs += 1;
                m.stats.last_err = 1000 + status;
            }
            crate::exec::charge(crate::exec::COST_STEP * 4 * n as i64);
        }
    }
    if p().model_mode <= 0 {
        return;
    }
    #[cfg(feature = "entity")]
    if seats > 0 {
        entity::step(frame);
    }
    for s in 0..seats.min(SEATS) {
        if frame - seat(s).stats_at >= STATS_EVERY {
            seat(s).stats_at = frame;
            log_stats(s, frame);
        }
    }
}

#[cfg(feature = "infer")]
fn submit(rows: &[[i8; CAND_LEN]], ticket: &mut i32) -> i32 {
    // SAFETY: `rows` is contiguous i8, alive through the call.
    unsafe { vera20k_sdk::sys::infer_submit(ACTION as i32, rows.len() as i32, rows.as_ptr().cast::<u8>(), (rows.len() * CAND_LEN) as i32, ticket) }
}

#[cfg(feature = "infer")]
fn take(ticket: i32, out: &mut [i16]) -> i32 {
    if ticket == 0 {
        return 0;
    }
    // SAFETY: `out` is alive and writable for its whole length.
    unsafe { vera20k_sdk::sys::infer_take(ticket, out.as_mut_ptr().cast::<u8>(), (out.len() * 2) as i32) }
}

/// `infer_run` of model `m` on `rows` rows of `x` (i8), outputs in `out`.
#[cfg(feature = "infer")]
fn run_raw(m: usize, x: &[i8], rows: usize, out: &mut [i16]) -> i32 {
    // SAFETY: the buffers are alive through the call; i16 output is
    // little-endian on wasm32.
    unsafe { vera20k_sdk::sys::infer_run(m as i32, rows as i32, x.as_ptr().cast::<u8>(), x.len() as i32, out.as_mut_ptr().cast::<u8>(), (out.len() * 2) as i32) }
}

#[cfg(not(feature = "infer"))]
fn submit(_rows: &[[i8; CAND_LEN]], _ticket: &mut i32) -> i32 {
    4
}

#[cfg(not(feature = "infer"))]
fn take(_ticket: i32, _out: &mut [i16]) -> i32 {
    4
}

#[cfg(not(feature = "infer"))]
fn run_raw(_m: usize, _x: &[i8], _rows: usize, _out: &mut [i16]) -> i32 {
    4
}

fn log_stats(s: usize, frame: i32) {
    if cfg!(feature = "play") || !any_on() {
        return;
    }
    let st = seat(s).stats;
    Line::new()
        .text("SC model seat ")
        .num(s as i64)
        .text(" frame ")
        .num(i64::from(frame))
        .kv("mode", i64::from(p().model_mode))
        .kv("thinks", i64::from(st.thinks))
        .kv("fights", i64::from(st.fights))
        .kv("rows", i64::from(st.rows))
        .kv("submits", i64::from(st.submits))
        .kv("submit_errs", i64::from(st.submit_errs))
        .kv("takes", i64::from(st.takes))
        .kv("take_errs", i64::from(st.take_errs))
        .kv("lost", i64::from(st.lost))
        .kv("used_attack", i64::from(st.used_attack))
        .kv("used_fight", i64::from(st.used_fight))
        .kv("flips", i64::from(st.flips))
        .log();
    Line::new()
        .text("SC model runs seat ")
        .num(s as i64)
        .kv("econ", i64::from(st.runs[ECON]))
        .kv("econ_errs", i64::from(st.run_errs[ECON]))
        .kv("prod", i64::from(st.runs[PROD]))
        .kv("prod_rows", i64::from(st.run_rows[PROD]))
        .kv("prod_errs", i64::from(st.run_errs[PROD]))
        .kv("action", i64::from(st.runs[ACTION]))
        .kv("action_rows", i64::from(st.run_rows[ACTION]))
        .kv("action_errs", i64::from(st.run_errs[ACTION]))
        .kv("last_err", i64::from(st.last_err))
        .log();
}

/// One synthetic probe per match for the four-token EntityEncoder.
/// The regular decision models and their tickets stay independent.
#[cfg(feature = "entity")]
mod entity {
    use super::{Line, SLOTS};
    use vera20k_sdk::sys;

    pub const INPUT: usize = 260;
    pub const OUTPUTS: [(u8, u32); 2] = [(8, 256), (16, 16)];
    const DELAY: i32 = 2;
    static mut REQUEST: Option<(i32, i32)> = None;

    pub fn step(frame: i32) {
        // SAFETY: one frame callback at a time, buffers live across each call.
        let pending = unsafe { REQUEST };
        if let Some((ticket, due)) = pending {
            if frame != due || ticket == 0 {
                return;
            }
            let mut out = [0u8; 256 + 16 * 2];
            let status = unsafe { sys::infer_take(ticket, out.as_mut_ptr(), out.len() as i32) };
            Line::new().text("SC entity take").kv("frame", frame.into()).kv("status", status.into()).log();
            if status == 0 && !cfg!(feature = "play") {
                for (i, chunk) in out.chunks(32).enumerate() {
                    let mut line = Line::new();
                    line.text("SC entity bytes ").num(i as i64);
                    for &byte in chunk {
                        line.text(" ").num(byte.into());
                    }
                    line.log();
                }
            }
            return;
        }
        let mut row = [0u8; INPUT];
        for (i, v) in row[..256].iter_mut().enumerate() {
            *v = ((i % 31) as i8 - 15) as u8;
        }
        row[256..].copy_from_slice(&[1, 1, 0, 1]);
        let mut ticket = 0;
        let status = unsafe { sys::infer_submit_at(SLOTS as i32, 1, row.as_ptr(), INPUT as i32, DELAY, &mut ticket) };
        Line::new().text("SC entity submit").kv("frame", frame.into()).kv("status", status.into()).log();
        unsafe { REQUEST = Some((if status == 0 { ticket } else { 0 }, frame + DELAY)) };
    }
}
