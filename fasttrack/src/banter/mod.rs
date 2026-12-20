//! Banter (趣味台词): seats say short lines about events of the match
//! (BANTER.md). The pools hold the lines the user settled (`lines.rs`);
//! a trigger with an empty pool stays silent (`banter_log_events=1` logs
//! each event and why it stayed silent).
//!
//! - `triggers.rs`: the trigger table (id, audience, once/repeat,
//!   condition tiers, escalation steps, what each detector reads);
//! - `detect.rs`: detectors run right after perception, from data the
//!   layers already have (full-map) and the engine events;
//! - `events.rs`: the engine events banter listens to (Kirov `Fire`,
//!   `Killed`, `SpiedBy`, `SuperWeaponLaunched`);
//! - `logic.rs`: pure logic (choice preferring unsaid lines, shared said
//!   record, stop or cycle when a pool is spent, global cooldown, match cap,
//!   lines per frame, escalation, deterministic random); unit-tested on the
//!   host by `src/banter/test` (`cargo test` there);
//! - `lines.rs`: Chinese and English pools;
//! - `kinds.rs`: Kirov/spy/superweapon types and the air-defense tier;
//! - `say.rs`: output (the upstream seat-speech call when it exists, the
//!   log until then).
//!
//! One instance plays all its seats, so the said record and the gates are
//! module-wide. Lines of other AIs (other modules, native AI) would join
//! the record through `Banter::heard` once the engine lets a module read
//! the chat; it cannot yet.

mod logic;
mod detect;
pub mod events;
mod kinds;
mod lines;
mod say;
mod triggers;

use vera20k_sdk::prelude::*;
use vera20k_sdk::{get, random};

use crate::operations::Ops;
use crate::params::p;
use crate::perception::WorldView;
use crate::strategy::Strategy;
use crate::util::Line;

use logic::{Banter, Config, Limit, MAX_SEATS, Outcome};
use detect::{Events, Watch};
use lines::POOLS;
use triggers::{T_DEFEAT, TRIGGERS};

struct State {
    banter: Banter,
    watch: [Watch; MAX_SEATS],
}

// Zero-initialized; saved with the match and hashed like every module
// static.
static mut STATE: State = State {
    banter: Banter::EMPTY,
    watch: [Watch::EMPTY; MAX_SEATS],
};

fn state() -> &'static mut State {
    // SAFETY: single-threaded; one export call at a time, and no function
    // holds this reference across a call that takes it again.
    unsafe { &mut *(&raw mut STATE) }
}

fn config() -> Config {
    let p = p();
    Config {
        enabled: p.banter != 0,
        lang: if p.banter_lang == 1 { 1 } else { 0 },
        cycle: p.banter_cycle != 0,
        cooldown: p.banter_cooldown,
        max_per_match: p.banter_max_per_match,
        per_frame: p.banter_per_frame,
        trigger_gap: p.banter_trigger_gap,
        start: p.banter_start,
    }
}

/// Scenario start: seeds the line choice from the engine's synchronized
/// random stream (only when banter is on, so the stream is untouched
/// otherwise).
pub fn start() {
    if p().banter == 0 {
        return;
    }
    // narrow draws; `random(0, i32::MAX)` is constant.
    let hi = random(0, crate::logic::SEED_SPAN);
    let lo = random(0, crate::logic::SEED_SPAN);
    state().banter.seed(crate::logic::seed64(hi, lo));
    events::install();
    let lang = config().lang;
    let filled = POOLS.iter().filter(|p| !p.lines(lang).is_empty()).count();
    Line::new()
        .text("SC banter: on")
        .kv("lang", i64::from(lang))
        .kv("triggers", TRIGGERS.len() as i64)
        .kv("pools", POOLS.len() as i64)
        .kv("filled", filled as i64)
        .log();
}

/// After perception of seat `seat` (phase 0): detect and speak.
pub fn observe(seat: usize, house: i64, world: &WorldView, ops: &Ops, strat: &Strategy, frame: i32) {
    if p().banter == 0 || seat >= MAX_SEATS {
        return;
    }
    let mut ev = Events::new();
    detect::run(&mut state().watch[seat], house, world, ops, strat, frame, &mut ev);
    submit(seat, house, &mut ev, frame);
}

/// Seat `seat`'s house is defeated (called every frame while it is).
pub fn defeated(seat: usize, house: i64, frame: i32) {
    if p().banter == 0 || seat >= MAX_SEATS || state().watch[seat].defeated {
        return;
    }
    // The caller treats a failed read as defeated; speak only on a real one.
    if get(House(house), Prop::IsDefeated).unwrap_or(0) == 0 {
        return;
    }
    state().watch[seat].defeated = true;
    let mut ev = Events::new();
    ev.push(T_DEFEAT, 0);
    submit(seat, house, &mut ev, frame);
}

/// Offers a seat's events to the shared gates, highest priority first.
/// A once-trigger held back only by timing (cooldown, the frame's line
/// already said, too early) stays pending and is offered again for
/// `banter_pending_frames`; a repeatable one is dropped.
fn submit(seat: usize, house: i64, ev: &mut Events, frame: i32) {
    let cfg = config();
    let st = state();
    let w = &mut st.watch[seat];
    for t in 0..TRIGGERS.len().min(64) {
        if w.pending & (1u64 << t) == 0 {
            continue;
        }
        if frame - w.pending_since[t] > p().banter_pending_frames {
            w.pending &= !(1u64 << t);
        } else {
            ev.push(t as u8, w.pending_cond[t]);
        }
    }
    let list = &mut ev.list[..ev.len];
    list.sort_unstable_by_key(|&(t, _)| ::core::cmp::Reverse(TRIGGERS[t as usize].priority));
    for &(trig, cond) in list.iter() {
        let t = trig as usize;
        let outcome = st.banter.event(&cfg, &TRIGGERS, POOLS, seat, trig, cond, frame);
        let w = &mut st.watch[seat];
        match outcome {
            Outcome::Said { text, audience, step } => {
                w.pending &= !(1u64 << t);
                say::say(frame, seat, house, audience, TRIGGERS[t].name, step, text);
            }
            Outcome::Cooldown | Outcome::FrameFull | Outcome::TooEarly if TRIGGERS[t].limit != Limit::Repeat => {
                if w.pending & (1u64 << t) == 0 {
                    w.pending |= 1u64 << t;
                    w.pending_cond[t] = cond;
                    w.pending_since[t] = frame;
                }
            }
            _ => w.pending &= !(1u64 << t),
        }
        if p().banter_log_events != 0 && !matches!(outcome, Outcome::Said { .. }) {
            Line::new()
                .text("SC banter event f=")
                .num(i64::from(frame))
                .kv("seat", seat as i64)
                .text(" ")
                .text(TRIGGERS[t].name)
                .kv("cond", i64::from(cond))
                .kv("n", i64::from(st.banter.seats[seat].count[t]))
                .text(" ")
                .text(outcome_name(outcome))
                .log();
        }
    }
}

fn outcome_name(o: Outcome) -> &'static str {
    match o {
        Outcome::Said { .. } => "said",
        Outcome::Off => "off",
        Outcome::UnknownTrigger => "unknown",
        Outcome::Once => "once",
        Outcome::TooEarly => "too_early",
        Outcome::FrameFull => "frame_full",
        Outcome::MatchCap => "match_cap",
        Outcome::Cooldown => "cooldown",
        Outcome::TriggerGap => "trigger_gap",
        Outcome::NoPool => "no_lines",
        Outcome::Exhausted => "exhausted",
    }
}
