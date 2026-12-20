//! StateCraft AI (skeleton): a vera20k simulation module (`rules.wasm`,
//! RFC 0001 section 6i) that takes over domains of the computer seats the
//! launch marked "mod AI". This version takes the Forces domain only: it
//! writes `ControlDomains = Forces` on each such house, which releases
//! Production, Abilities and SuperWeapons back to the native AI (VERA AI
//! builds the base and the units; StateCraft commands the army).
//!
//! Five layers (DESIGN.md), each reading only the one below it:
//! 1. `perception` — the world view (full-map implementation first);
//! 2. `strategy` — one budget, emergency levels and requisition;
//! 3. `operations` — parallel operations that own units and bid for them;
//! 4. `tactics` — squads: gather, arrive together, commit, retreat;
//! 5. `exec` — batched, de-duplicated orders and the operation meter.
//! `params` holds every tunable number.
//!
//! Schedule: each seat thinks once every `think_frames` (30), its layers on
//! different frames of the cycle; seat `s` shifts by `4 * s` (p0/sc-port
//! W1c: a bot, the only seat of its module, by `4 * (house Index - 1)`):
//! phase 0 perception, 3 strategy, 6 operations, tactics every
//! `tactics_frames` (phases 9 and 24), status at phase 12, production 15
//! (its slow step 27),
//! per-type table 18, squad asks 21. A bot's split schedule (W1b/W1c,
//! `split_schedule`) spreads the heavy steps further: perception reads at
//! 0 and derives at 1 (with the banter), the danger map ahead at 2 and 4,
//! the main attack's target strengths ahead at 3 and 5, production's
//! best site at 14, idle harvesters and MCVs at 16 and 17, the expansion
//! check at 27-29, ore and MCV site pages on the light frames.
#![no_std]

/// p0/sc-port W1b: an op-profiling marker (feature `opsprof` only; nothing
/// otherwise). The probe engine prefixes the line with the operations the
/// call used so far.
macro_rules! prof {
    ($name:expr) => {
        #[cfg(feature = "opsprof")]
        vera20k_sdk::log(concat!("Q ", $name));
    };
}

#[cfg(all(feature = "sched_trace", not(feature = "play")))]
mod sched_trace;

// Keep both the budget query and its arguments out of normal builds.
macro_rules! sample {
    ($name:expr, $value:expr) => {
        #[cfg(all(feature = "sched_trace", not(feature = "play")))]
        crate::sched_trace::record($name, $value);
    };
}

macro_rules! measured {
    ($name:expr, $call:expr) => {{
        #[cfg(all(feature = "sched_trace", not(feature = "play")))]
        let before = vera20k_sdk::budget_left();
        let result = $call;
        sample!($name, before - vera20k_sdk::budget_left());
        result
    }};
}

// -1 is a rejected attempt. An ineligible call never reaches this macro.
macro_rules! gate {
    ($name:expr, $test:expr) => {{
        let ok = $test;
        if !ok {
            sample!($name, -1);
        }
        ok
    }};
}

mod banter;
mod lifecycle;
#[cfg(not(feature = "play"))]
mod earmark_log;
#[cfg(all(feature = "ownership_trace", not(feature = "play")))]
mod ownership_trace;
#[cfg(not(feature = "play"))]
mod loss_join;
const _: () = assert!(feat_logic::FAM_AT + botlog::Fam::VOCAB.words.len() <= feat_logic::LOCAL_LEN);
// ft/j-place: the base (yard evasion, layout).
mod base;
// p0/sc-port step 5: the SC1 log format, verbatim from the new repo's
// crates/core/src/botlog.rs at ff407bc (PROVENANCE.md); sc-port uses the
// writer and the core records only.
#[allow(dead_code)]
mod botlog;
mod econ;
mod econ_e;
#[cfg_attr(feature = "play", allow(dead_code))]
mod elog_logic;
#[cfg(not(feature = "play"))]
mod engage_log;
// ft/main F2: the play build writes no SC1 lines; same hooks, no work.
#[cfg(feature = "play")]
#[path = "engage_log_off.rs"]
mod engage_log;
mod breaker;
mod shared_grid;
mod grid_build;
mod commit;
mod exec;
// FASTTRACK D6: decision candidates and model features (shared by the
// decision log and the model), and the model scoring layer.
mod context;
#[allow(dead_code)] // M2 S0: the decision points call it as items 1, 3, 4 land.
mod explore;
mod feat_logic;
mod features;
mod logic;
mod model;
mod operations;
mod params;
mod perception;
mod spatial;
mod production;
mod squad;
mod strategy;
mod superweapons;
mod sw_logic;
mod strike;
mod tactics;
mod util;
mod xp_logic;

use vera20k_sdk::{get, name_of, set};
use vera20k_sdk::prelude::*;

use exec::{Exec, L_OPERATIONS, L_PERCEPTION, L_STRATEGY, L_TACTICS, LAYER_NAMES, LAYERS, enter, meter};
use operations::{OP_NAMES, OPS, Ops};
use params::p;
use perception::full_map::{FullMap, fire_pct};
use perception::{Sensor, WorldView};
use strategy::{DOCTRINE_NAMES, LEVEL_NAMES, Strategy};
use util::{F_MCV, Line, type_info};

/// `Domain` bits (appendix 8.3, enum 25).
const DOMAIN_ALL: i64 = 0b1111;
const DOMAIN_PRODUCTION: i64 = 1 << 0;
const DOMAIN_FORCES: i64 = 1 << 1;
const DOMAIN_SUPERWEAPONS: i64 = 1 << 3;

/// The domains this version plays: Forces, SuperWeapons (ft/t3-sw, user
/// 12-19: the bot aims every superweapon itself), and Production unless
/// `take_production=0` (r4).
fn taken() -> i64 {
    DOMAIN_FORCES | DOMAIN_SUPERWEAPONS | if p().take_production != 0 { DOMAIN_PRODUCTION } else { 0 }
}

const MAX_SEATS: usize = 8;
const ON_REFUSED: i32 = 1;
const ON_KILLED: i32 = 2;

struct Seat {
    house: i64,
    world: WorldView,
    ops: Ops,
    strat: Strategy,
    exec: Exec,
    prod: production::Prod,
    refused: i64,
    /// Refused orders by (command, reason, target type), and what their
    /// target was when the refusal came: gone (unreadable), dead, off the
    /// map (in limbo), alive on the map.
    refusals: logic::RefuseTable,
    rf_state: [i32; 4],
    deploy_nudges: i32,
    types_logged: bool,
    pending_flush: Option<i32>,
    attack_retry: Option<breaker::AttackRetry>,
    last_plan: i32,
    deadline: breaker::Deadline,
    bombers: squad::reflex::Watch,
    enter_gone_logs: i32,
}

impl Seat {
    const EMPTY: Self = Self {
        house: 0,
        world: WorldView::EMPTY,
        ops: Ops::EMPTY,
        strat: Strategy::EMPTY,
        exec: Exec::EMPTY,
        prod: production::Prod::EMPTY,
        refused: 0,
        refusals: logic::RefuseTable::EMPTY,
        rf_state: [0; 4],
        deploy_nudges: 0,
        types_logged: false,
        pending_flush: None,
        attack_retry: None,
        last_plan: 0,
        deadline: breaker::Deadline::EMPTY,
        bombers: squad::reflex::Watch::EMPTY,
        enter_gone_logs: 0,
    };
}

struct Seats {
    list: [Seat; MAX_SEATS],
    len: usize,
    refusal_logs: i32,
    /// p0/sc-port: this module is a bot (0.5.0 `SeatHouse` read non-zero):
    /// it plays that one house, claimed once at scenario start, and never
    /// scans for "mod AI" seats.
    bot: bool,
    /// p0/sc-port W1c: a bot's phase shift, `4 * (Index - 1) mod 30` from
    /// its house's `Index` (the house array index, the same in every
    /// module: seat 1 is house 1), so bots of one match do not think on the
    /// same frames. 0 for a mod's module (its seats shift by `4 * s`).
    shift: i32,
    /// no seat house (a bot whose `SeatHouse` read 0 or
    /// failed): plays nothing, `tick` returns at once.
    idle: bool,
}

// Module memory is saved and hashed with the match, so these statics are
// part of the deterministic state. Every initial value is zero, so the
// arrays cost nothing in the wasm file.
static mut SEATS: Seats = Seats {
    list: [Seat::EMPTY; MAX_SEATS],
    len: 0,
    refusal_logs: 0,
    bot: false,
    shift: 0,
    idle: false,
};

/// FASTTRACK L2: seat `s`'s phase of the think cycle at `frame` (as `tick`
/// computes it), for the decision log's light frames.
#[cfg_attr(feature = "play", allow(dead_code))]
pub(crate) fn seat_phase(s: usize, frame: i32) -> i32 {
    (frame + 4 * s as i32 + seats().shift).rem_euclid(p().think_frames.max(6))
}

/// cap4: the seat index playing house `house` (0 when none).
pub(crate) fn seat_of_house(house: i64) -> usize {
    let ss = seats();
    ss.list[..ss.len].iter().position(|x| x.house == house).unwrap_or(0)
}

fn seats() -> &'static mut Seats {
    // SAFETY: single-threaded; one export call at a time, and no function
    // holds this reference across a call that takes it again.
    unsafe { &mut *(&raw mut SEATS) }
}

fn start() {
    perception::reset_index();
    operations::anticipate::reset_ground();
    grid_build::reset();
    squad::air::reset_fire_cache();
    let bot_house = seat_house();
    seats().bot = bot_house != 0;
    // a bot whose `SeatHouse` reads 0 or fails plays
    // no house: no seat scan, no triggers, an idle `tick`. Only a build
    // made as a mod's module (`mod_seats`) scans for "mod AI" seats.
    let mode = logic::seat_mode(bot_house, cfg!(feature = "mod_seats"));
    if mode == logic::SeatMode::Idle {
        seats().idle = true;
        #[cfg(not(feature = "play"))]
        Line::new().text("SC: no seat house, idle").log();
        return;
    }
    // p0/sc-port step 2 (port-plan 4.5): a bot plays the built-in defaults
    // (params::DEFAULTS, squad SQ_DEFAULTS). A bot does not travel with a
    // mod, so a `[StateCraft]` section is not its own; the reference arm
    // must not change with what the map or rules carry. A mod's module
    // still reads its overrides.
    let read_rules = bot_house == 0;
    // M2 S0: a bot reads only the model and exploration keys, from
    // `[StateCraftBot]` (params.rs `BOT_KEYS`).
    let changed = if read_rules { params::load() } else { params::load_bot() + params::load_scn() } + squad::load(read_rules);
    // ft/i-special: the special operations' types and event triggers.
    operations::ivan::resolve_types();
    operations::infiltrate::resolve_types();
    operations::mend::resolve_types();
    // ft/j-place J-11 r2: jets' shots at our yards.
    base::evade::install();
    let _ = Trigger::on(Event::ORDER_REFUSED).enqueue(ON_REFUSED).done();
    // Per-type kills and losses: starts unbound; perception binds every
    // type it sees (`util::watch_kills`).
    if let Ok(t) = Trigger::on(Event::KILLED).enqueue(ON_KILLED).done() {
        util::set_kill_trigger(t.0);
    }
    lifecycle::install();
    match mode {
        logic::SeatMode::Bot(house) => claim_bot_seat(house),
        _ => claim_seats(),
    }
    // sc-port-1p: the whole-map ore reference for the T4 audit.
    #[cfg(feature = "ore_one_page")]
    production::ore_audit::reference();
    banter::start();
    superweapons::start(bot_house);
    perception::disguise::start();
    // M2 S0: exploring seats seed their streams (after every other draw).
    for s in 0..seats().len {
        explore::start(s);
    }
    // Cold weapon parsing competes with the first yard forecast and AA
    // pass. Populate the existing immutable rules cache after setup.
    breaker::warm_air_rules(vera20k_sdk::budget_left, |name| {
        if let Ok(ty) = TypeRef::techno_type(name) {
            base::threat::arms(ty.0);
        }
    });
    breaker::warm_defenders(vera20k_sdk::budget_left, |name| {
        if let Ok(ty) = TypeRef::techno_type(name) {
            squad::target::stats(ty.0);
        }
    });
    Line::new()
        .text("SC: StateCraft AI (Forces + Production + SuperWeapons domains)")
        .kv("bot", i64::from(bot_house != 0))
        .kv("seats", seats().len as i64)
        .kv("param_overrides", changed)
        .kv("ai_fire_pct", i64::from(fire_pct(false)))
        .log();
}

/// The house this module plays as a bot seat (`SeatHouse`, RFC 0001 6j);
/// 0 for a mod's module, or when the engine does not know the property.
/// Looked up by name: the SDK's property table predates it.
fn seat_house() -> i64 {
    Prop::named("SeatHouse").and_then(|prop| get(Global, prop)).unwrap_or(0)
}

/// Bot seat (p0/sc-port, port-plan 4.5 step 1): play `raw` only. The bot
/// holds all four domains of its house from the start and may hand some
/// back only here, in `on_scenario_start` (DESIGN 2.7); keep `taken()`.
fn claim_bot_seat(raw: i64) {
    let g = seats();
    let house = House(raw);
    let wrote = set(house, Prop::ControlDomains, taken()).is_ok();
    let now = get(house, Prop::ControlDomains).unwrap_or(-1);
    let index = get(house, Prop::Index).unwrap_or(1).max(1);
    g.shift = (4 * (index - 1) % 30) as i32;
    add_seat(g, raw, now, wrote);
}

/// Records `raw` as the next seat (the claim already written) and logs it.
fn add_seat(g: &mut Seats, raw: i64, now: i64, wrote: bool) {
    let house = House(raw);
    let s = g.len;
    let seat = &mut g.list[s];
    seat.house = raw;
    seat.prod.reset_primary();
    seat.world.me = raw;
    seat.world.grid_seat = s + 1;
    // ft/k-crew K-04: the passenger events follow this house's riders.
    squad::crew_events::note_house(raw);
    // a bot's own house is not a Brutal computer.
    seat.world.my_fire_pct = logic::own_fire_pct(g.bot, fire_pct(true), fire_pct(false));
    seat.world.kspeed = i64::from(p().cells_per_kframe_per_speed);
    seat.world.home_zone = -1;
    seat.prod.on = now > 0 && now & DOMAIN_PRODUCTION != 0;
    seat.strat.doctrine = match p().doctrine {
        d @ 0..=3 => d as u8,
        _ => random(0, 3) as u8,
    };
    g.len += 1;
    // p0/sc-port step 5: the seat's `hi` line.
    engage_log::hello(s, raw, now, frame());
    let mut line = Line::new();
    line
        .text("SC: seat ")
        .num(s as i64)
        .text(" house ")
        .num(get(house, Prop::Index).unwrap_or(-1))
        .text(" doctrine ")
        .text(DOCTRINE_NAMES[seat.strat.doctrine as usize])
        .kv("claim_written", i64::from(wrote));
    #[cfg(not(feature = "play"))]
    let line = line.kv("my_fire_pct", i64::from(seat.world.my_fire_pct));
    line.kv("ControlDomains", now)
        .log();
}

/// The "mod AI" seats (all four domains held by this module): keep Forces,
/// give the rest back to the native AI. Not used by a bot (`SeatHouse`).
fn claim_seats() {
    let g = seats();
    let mut find = Find::houses().where_prop(Prop::IsHuman, Op::Eq, 0);
    let mut houses = [NO_HANDLE; 16];
    let mut after = 0;
    loop {
        let Ok((count, next)) = find.page(&mut houses, after) else {
            break;
        };
        for &raw in &houses[..count] {
            if g.len == MAX_SEATS || g.list[..g.len].iter().any(|s| s.house == raw) {
                continue;
            }
            let house = House(raw);
            if get(house, Prop::ControlDomains).unwrap_or(0) != DOMAIN_ALL {
                continue;
            }
            let wrote = set(house, Prop::ControlDomains, taken()).is_ok();
            let now = get(house, Prop::ControlDomains).unwrap_or(-1);
            add_seat(g, raw, now, wrote);
        }
        if next == 0 {
            break;
        }
        after = next;
    }
}

fn tick() {
    if seats().idle {
        return;
    }
    let frame = frame();
    #[cfg(not(feature = "play"))]
    lifecycle::step(frame);
    prof!("t0");
    enter(L_PERCEPTION, frame);
    perception::disguise::tick(frame);
    model::begin_frame(seats().len, frame); // FASTTRACK D6: before the D1 lines
    engage_log::begin_frame(seats().len, frame);
    if cfg!(feature = "mod_seats") && !seats().bot && frame <= 300 && frame % 15 == 0 {
        claim_seats();
    }
    let think = p().think_frames.max(6);
    let tac = p().tactics_frames.max(3);
    // W1c: the W1b/W1c split schedule (steps spread over the 30-frame
    // cycle) holds for a bot on the default cycle (think 30, tactics 15)
    // only; a mod's module, or another cycle, runs each step whole on its
    // frame, as before W1b.
    let split = split_schedule();
    // W1b: a bot pages the ore scan only on its light frames (`ore_frame`).
    // An MCV's site scan takes those frames first (`mcv_frame`).
    let bot_phase = (frame + seats().shift).rem_euclid(think);
    breaker::begin(split, bot_phase);
    if split && seats().len == 1 {
        let seat = &mut seats().list[0];
        if seat.deadline.tick(frame) {
            Line::new().text("SC sense").kv("f", frame.into())
                .kv("max_gap", seat.deadline.worst.into()).kv("misses", seat.deadline.misses.into()).log();
        }
        if let Some(at) = seat.pending_flush {
            finish_orders(seat, 0, House(seat.house), at);
            // The old batch may have released its reserve. A new pass
            // due this frame still needs its own commit allowance.
            breaker::begin(split, bot_phase);
        }
    }
    let mcv_turn = split && mcv_frame(bot_phase) && seats().list[..seats().len].iter().any(|s| s.prod.mcv_pending);
    if seats().list[..seats().len].iter().any(|s| s.prod.on) && (!split || (ore_frame(bot_phase) && !mcv_turn)) {
        enter(L_OPERATIONS, frame);
        if crate::breaker::admit(50_000) {
            production::ore_step(frame, split);
        }
        prof!("ore");
    }
    for s in 0..seats().len {
        let seat = &mut seats().list[s];
        if get(House(seat.house), Prop::IsDefeated).unwrap_or(1) != 0 {
            if crate::breaker::admit(50_000) {
                banter::defeated(s, seat.house, frame);
            }
            if !seat.types_logged {
                seat.types_logged = true;
                if crate::breaker::admit(100_000) {
                    log_types(seat, s, frame);
                }
            }
            continue;
        }
        let phase = (frame + 4 * s as i32 + seats().shift).rem_euclid(think);
        if split {
            breaker::reserve_load(phase, seat.world.own_len + seat.world.en_len);
        }
        let me = House(seat.house);
        seat.exec.release_disguised(me, frame);
        // FASTTRACK L2: the decision log's mined income (log build only).
        #[cfg(not(feature = "play"))]
        if seat.prod.on {
            if crate::breaker::admit(50_000) {
                production::log_frame(s, me, frame);
            }
        }
        if seat.prod.on {
            // ft/j-place J-11 r2: the spot pack-up, frame by frame.
            base::evade::fast(s, me, frame);
        }
        model::set_seat(s);
        #[cfg(not(feature = "play"))]
        earmark_log::context(s, frame, seat.ops.now, seat.ops.ops[operations::OP_ATTACK as usize].squad.mode);
        if split && seat.prod.on {
            production::drain(&mut seat.prod, &seat.world, me, s, frame);
        }
        if split && (16..=23).contains(&phase) && seat.prod.on && seat.world.sensed {
            enter(L_OPERATIONS, frame);
            if production::retry_think(&seat.prod) {
                // Leave three more phases for Site, Plan and Allocate.
                if phase <= 20 && gate!("prod", crate::breaker::admit(180_000)) {
                    measured!("prod", production::think(&mut seat.prod, &seat.world, &seat.strat, &mut seat.exec, me, s, frame, true));
                }
            } else if production::pending(&seat.prod) {
                measured!("advance", production::advance(&mut seat.prod, &seat.world, &seat.strat, &mut seat.exec, me, s, frame, true));
            } else {
                production::resume_place(&mut seat.prod, &seat.world, me, frame);
            }
        }
        // Finish the phase-27 safety pass before the next roster read.
        if split && matches!(phase, 28 | 29) && seat.prod.on && seat.world.sensed {
            production::resume_harvest(&mut seat.prod, &seat.world, &mut seat.exec, frame, s);
        }
        if phase == 0 || (split && FullMap::pending()) {
            enter(L_PERCEPTION, frame);
            if split {
                if FullMap::sense_read(&mut seat.world, frame, false) {
                    seat.deadline.published = frame;
                    seat.bombers.publish(&seat.world);
                }
                prof!("p0.sense");
            } else {
                FullMap::sense(&mut seat.world, frame);
                engage_log::sensing(s);
                if crate::breaker::admit(150_000) {
                    seat.ops.sync(&seat.world, &mut seat.prod.ledger, s);
                }
                if crate::breaker::admit(100_000) {
                    banter::observe(s, seat.house, &seat.world, &seat.ops, &seat.strat, frame);
                }
            }
            nudge_deploy(seat, frame);
        }
        if split && seat.bombers.active() {
            measured!("kite", seat.bombers.step(&seat.world, &mut seat.exec, me, frame));
        }
        if split && seat.world.sensed && seat.deadline.published == frame - 1 {
            // W1c: the perception pass's kills and clusters, from phase 0's
            // reads, and the roster; then (W1b) the banter of the
            // perception frame (its lines only).
            enter(L_PERCEPTION, frame);
            let derived = crate::breaker::admit(200_000);
            if derived {
                FullMap::derive(&mut seat.world);
            }
            prof!("p1.derive");
            engage_log::sensing(s);
            if crate::breaker::admit(150_000) {
                seat.ops.sync(&seat.world, &mut seat.prod.ledger, s);
            }
            prof!("p1.sync");
            if crate::breaker::admit(100_000) {
                banter::observe(s, seat.house, &seat.world, &seat.ops, &seat.strat, frame - 1);
            }
            prof!("p1.banter");
            if derived { grid_build::run(&seat.world, s, true); }
        }
        if (phase == 2 || phase == 4) && split && seat.world.sensed {
            // W1b: this perception pass's danger map, ahead, in two parts.
            if crate::breaker::admit(300_000) {
                squad::prebuild(&seat.world, s, u8::from(phase == 4));
            }
            prof!("p2.danger");
            if phase == 2 {
                // ft/ops-fix: D3's incoming attacks for the strategy's think
                // on the next frame (as its frame): it reads this pass's
                // snapshot, its field and its tracks only. On phase 3 with
                // the strategy and the read-ahead it took up to 440,000
                // operations (fair smoke, Arabian Oasis, frame 25053).
                enter(L_STRATEGY, frame);
                if crate::breaker::admit(270_000) {
                    operations::anticipate::observe(s, &seat.world, &mut seat.strat, frame + 1);
                }
                prof!("p2.anticipate");
                grid_build::run(&seat.world, s, false);
            } else {
                // ft/ops-fix: the anti-air's assessment for phase 6's think.
                enter(L_OPERATIONS, frame);
                if crate::breaker::urgent(200_000) {
                    operations::air_defense::prepare(s, &seat.world, frame + 2);
                }
                prof!("p4.aa");
            }
        } else if phase == 3 && seat.world.sensed {
            enter(L_STRATEGY, frame);
            if !split {
                // ft/d3-anticipate: incoming attacks, before the threat.
                if crate::breaker::admit(200_000) {
                    operations::anticipate::observe(s, &seat.world, &mut seat.strat, frame);
                }
                prof!("p3.anticipate");
            }
            // cap3 item 2: the enemy's spawners and what they launched.
            if crate::breaker::admit(150_000) {
                operations::mother::scan(s, &seat.world, frame);
            }
            if crate::breaker::admit(200_000) {
                seat.strat.think(&seat.world, &mut seat.ops, frame, s);
            }
        } else if phase == 6 && seat.world.sensed {
            enter(L_OPERATIONS, frame);
            if crate::breaker::admit(100_000) {
                squad::claim(s, &mut seat.ops, &seat.world, frame);
            }
            prof!("p6.claim");
            // ft/d-defense items 5, 3: bunkers and the units bound to them.
            if gate!("bunker", crate::breaker::admit(150_000)) {
                measured!("bunker", operations::bunker::plan(s, &mut seat.ops, &seat.world, &mut seat.prod, &mut seat.exec, frame));
            } else if split {
                operations::bunker::defer_plan(s, seat.world.frame, frame);
            }
            prof!("p6.post");
            // ft/d-defense item 7: the home guard's size, tanks first.
            if crate::breaker::admit(100_000) {
                operations::home_defense::guard(s, &mut seat.ops, &seat.world, &seat.strat, frame);
                // cap4 item 4: the main battle tanks the home core lacks.
                operations::home_defense::core_ask(s, &mut seat.prod, frame);
            }
            // ft/d3-anticipate: the fronts, the second front's units, the
            // guard's budget for what is coming.
            operations::anticipate::set_seat(s);
            if crate::breaker::admit(150_000) {
                operations::anticipate::plan(s, &mut seat.ops, &seat.world, frame);
            }
            // ft/y-aa: the mobile anti-air takes its units.
            if crate::breaker::urgent(150_000) {
                operations::air_defense::plan(s, &mut seat.ops, &seat.world, frame);
            }
            // r6: production's threatened harvester, for the home guard.
            seat.strat.escort_cell = seat.prod.harv_threat_cell;
            seat.strat.escort_value = seat.prod.harv_threat_value;
            seat.strat.escort_frame = seat.prod.harv_threat_frame;
            let allocated = gate!("alloc", crate::breaker::admit(200_000));
            if allocated {
                measured!("alloc", seat.ops.allocate::<false>(&seat.world, frame));
            }
            prof!("p6.alloc");
            // ft/i-special: the special operations (car bombs, IFV raids)
            // take their units before the main attack launches with them.
            if crate::breaker::admit(150_000) {
                operations::ivan::plan(s, &mut seat.ops, &seat.world, frame);
            }
            if crate::breaker::admit(100_000) {
                operations::forward_build::plan(&mut seat.prod, &seat.world, frame);
            }
            // ft/j-place J-09: the escorted forward yard (Grand Cannons).
            if crate::breaker::admit(100_000) {
                operations::forward_base::plan(s, &mut seat.prod, &mut seat.ops, &seat.world, frame);
            }
            if crate::breaker::admit(100_000) {
                operations::infiltrate::plan(s, &mut seat.ops, &seat.world, frame);
            }
            let planned = measured!("plan", seat.ops.plan(&seat.world, &mut seat.strat, frame));
            // Preserve the opening defense and isolated denials. Only
            // intervene after a full pressure interval without a normal
            // planning pass. Retries do not clear sustained starvation.
            if planned { seat.last_plan = frame; }
            seat.attack_retry = (split && !planned && frame - seat.last_plan >= p().pressure_frames).then_some(breaker::AttackRetry {
                start: frame, view: seat.world.frame, allocated,
            });
            prof!("p6.plan");
            measured!("sqplan", squad::plan(s, &mut seat.ops, &seat.world, &seat.strat, frame));
            // ft/k-crew K-02: repair IFVs.
            if crate::breaker::admit(100_000) {
                operations::mend::plan(s, &mut seat.ops, &seat.world, frame);
            }
        } else if split && seat.world.sensed && breaker::dense()
            && (phase == 7 || (phase == 8 && squad::air::planning(s, &seat.world)))
        {
            // Keep the paged target scan off the allocation frame. Claims
            // and interception stay at phase 6, before this sortie plan.
            enter(L_OPERATIONS, frame);
            if squad::sp().sq_on != 0 && seat.world.home != 0 && breaker::admit(250_000) {
                squad::air::plan(s, &mut seat.ops, &seat.world, frame);
            }
        } else if phase == 14 && split && seat.prod.on && seat.world.sensed {
            // W1b: `best_site` for the next frame's think.
            enter(L_OPERATIONS, frame);
            if crate::breaker::admit(150_000) {
                production::pre_think(&mut seat.prod, &seat.world, frame + 1);
            }
        } else if phase == 15 && seat.prod.on && seat.world.sensed {
            enter(L_OPERATIONS, frame);
            production::release_think(&mut seat.prod);
            if gate!("prod", crate::breaker::admit(180_000)) {
                measured!("prod", production::think(&mut seat.prod, &seat.world, &seat.strat, &mut seat.exec, me, s, frame, split));
            }
        } else if (phase == 22 || (!split && phase == 19)) && seat.prod.on && seat.world.sensed {
            // FASTTRACK L2: the production decisions of the think at 15
            // (19) and the economy summary (22) for the decision log; the
            // play build does nothing.
            if crate::breaker::admit(100_000) {
                production::log_step(&mut seat.prod, &seat.world, &seat.strat, s, frame, u8::from(phase == 22));
            }
        } else if phase == 12 {
            // ft/ops-fix: the status lines before the field step. The step
            // stops at its own floor of what is left (`anticipate::FLOOR`)
            // and goes on next think; field first (up to 200,000 operations)
            // then the status (360,000-430,000 in the log build) went over
            // the frame's 500,000 (fair smoke, Arabian Oasis, frame 9912).
            // On the split schedule the operations' and modules' status
            // lines follow on phase 13 (`status_late`).
            if p().status_frames > 0 && frame % p().status_frames < think {
                if crate::breaker::admit(100_000) {
                    status(seat, s, frame);
                }
                if !split {
                    if crate::breaker::admit(100_000) {
                        status_late(seat, s, frame);
                    }
                }
            }
            if seat.world.sensed {
                // ft/d3-anticipate: the ground graph's survey and field.
                enter(L_PERCEPTION, frame);
                if crate::breaker::admit(150_000) {
                    operations::anticipate::field_step(s, &seat.world, frame, frame);
                }
                prof!("p12.field");
            }
        } else if phase == 13 && split {
            // ft/ops-fix: the second half of phase 12's status lines (their
            // frame is the status frame's).
            if p().status_frames > 0 && (frame - 1) % p().status_frames < think {
                if crate::breaker::admit(100_000) {
                    status_late(seat, s, frame - 1);
                }
            }
        } else if phase == 21 && seat.prod.on && seat.world.sensed {
            // r5-fix: the squad asks off the production think (smoke3 peak).
            enter(L_OPERATIONS, frame);
            if crate::breaker::admit(100_000) {
                production::asks_step(&mut seat.prod, &seat.world, frame);
            }
            if frame % 150 < think {
                // ft/y-aa: the mobile anti-air's asks.
                if crate::breaker::admit(100_000) {
                    operations::air_defense::asks(s, &mut seat.prod, &seat.world, frame);
                }
            }
            if frame % 900 < think {
                // ft/i-special: the special operations' asks.
                if crate::breaker::admit(100_000) {
                    operations::ivan::asks(&mut seat.prod, &seat.ops, &seat.world, frame);
                }
                if crate::breaker::admit(100_000) {
                    operations::infiltrate::asks(&mut seat.prod, &seat.ops, &seat.world, frame);
                }
            }
        } else if phase == 27 && seat.prod.on && seat.world.sensed {
            // r6-fix: the harvesters' threat check and the expansion check
            // off the production think (r6 smoke peak 44-53%).
            enter(L_OPERATIONS, frame);
            if crate::breaker::admit(200_000) {
                production::slow_step(&mut seat.prod, &seat.world, &mut seat.exec, frame, s);
            }
            // ft/j-place J-01: war factory exits kept open.
            if crate::breaker::admit(100_000) {
                production::exit_check(&mut seat.prod, &seat.world, me, frame);
            }
            // ft/j-place J-10: move the only yard to the next field.
            if crate::breaker::admit(150_000) {
                base::evade::move_step(s, me, &seat.world, production::relocate_wish(&seat.prod, &seat.world), frame);
            }
            // ft/j-place J-06: a naval yard out of reach: creep to the shore or move.
            if crate::breaker::admit(150_000) {
                base::shore::step(s, me, &mut seat.prod, &seat.world, frame);
            }
            // ft/j-place J-07: our buildings lost, by place.
            if crate::breaker::admit(100_000) {
                base::sites::watch(s, &seat.world, frame);
            }
            if !split {
                // W1c: the expansion check whole, on its frame.
                if crate::breaker::admit(150_000) {
                    production::expansion_parts(&mut seat.prod, &seat.world, s);
                }
                if crate::breaker::admit(150_000) {
                    production::expansion_parts(&mut seat.prod, &seat.world, s);
                }
            }
        } else if phase == 29 && split && (seat.world.own_len + seat.world.en_len > 175) {
            FullMap::sense_read(&mut seat.world, frame + 1, true);
        } else if (phase == 28 || phase == 29) && split && seat.prod.on && seat.world.sensed {
            // W1b: the expansion check's fields, 8 a frame.
            enter(L_OPERATIONS, frame);
            if crate::breaker::admit(150_000) {
                production::expansion_parts(&mut seat.prod, &seat.world, s);
            }
        } else if phase == 18 {
            // r5-fix: the per-type table off the status phase (both every
            // 1800 frames made that think 37% of the budget).
            // A defeated seat's last frame ends the match before it can
            // log, so log more often while the base is in danger.
            let every = if seat.strat.level >= strategy::CRITICAL { 300 } else { p().types_frames.max(think) };
            if frame % every < think {
                if crate::breaker::admit(100_000) {
                    log_types(seat, s, frame);
                }
            }
        }
        if split && matches!(phase, 11 | 13) && seat.world.sensed {
            enter(L_OPERATIONS, frame);
            operations::bunker::resume(s, &mut seat.ops, &seat.world, &mut seat.prod, &mut seat.exec, frame, phase);
        }
        // A large bunker pass can exclude both allocation and main planning
        // on every think. Retry after air planning, before tactics at 9.
        if split && matches!(phase, 7 | 8)
            && let Some(job) = seat.attack_retry.take()
            && job.current(frame, phase, seat.world.frame) && seat.world.sensed
        {
            enter(L_OPERATIONS, frame);
            if phase == 7 {
                if job.allocated || gate!("alloc", breaker::admit(200_000)) {
                    if !job.allocated {
                        measured!("alloc", seat.ops.allocate::<true>(&seat.world, frame));
                    }
                    seat.attack_retry = Some(breaker::AttackRetry { allocated: true, ..job });
                }
            } else if job.allocated && gate!("main", breaker::admit(200_000)) {
                measured!("main", operations::main_attack::plan(&mut seat.ops, &seat.world, &mut seat.strat, frame));
            }
        }
        if split && seat.world.sensed && (phase - 10).rem_euclid(tac) == 0 {
            // ft/ops-fix: the tactics pass's second half (the frame before
            // started it; same frame value), before the superweapons' think
            // that follows the pass.
            enter(L_TACTICS, frame);
            let large = seat.world.own_len + seat.world.en_len >= 162;
            breaker::monitor(large);
            tactics_late(seat, s, me, frame - 1);
        }

        if (phase == 10 || phase == 25) && seat.world.sensed {
            // ft/t3-sw: the superweapons' think (10, after the tactics pass
            // moved our units) and a gather's check (25).
            enter(L_OPERATIONS, frame);
            if gate!("sw", crate::breaker::admit(200_000)) {
                measured!("sw", superweapons::think(s, seat.house, &seat.world, &seat.ops, frame, phase == 10));
            }
            prof!("sw");
        }
        if split && seat.world.sensed && ahead_part(phase).is_some() {
            // W1c: the main attack's at-home target search, read ahead.
            let part = ahead_part(phase).unwrap_or(0);
            if crate::breaker::admit(300_000) {
                seat.ops.prepare_attack_part(&seat.world, part, AHEAD_PARTS);
            }
            prof!("ahead");
        }
        #[cfg(not(feature = "play"))]
        if split && seat.prod.on && (19..=29).contains(&phase)
            && production::log_pending(&seat.prod, s) && crate::breaker::admit(100_000) {
            production::log_step(&mut seat.prod, &seat.world, &seat.strat, s, frame, 0);
        }
        if split && seat.prod.on && seat.world.sensed && (19..=23).contains(&phase)
            && production::late_pending(&seat.prod) && !production::pending(&seat.prod) && crate::breaker::admit(200_000) {
            enter(L_OPERATIONS, frame);
            production::think_late(&mut seat.prod, &seat.world, &mut seat.exec, s, 1);
            if crate::breaker::admit(200_000) {
                production::think_late(&mut seat.prod, &seat.world, &mut seat.exec, s, 2);
            }
        }
        if split && seat.world.sensed && field_frame(phase) {
            // ft/ops-bound: D3's survey or field in work, continued (the
            // think's phase 12 starts them).
            enter(L_PERCEPTION, frame);
            if crate::breaker::admit(150_000) {
                operations::anticipate::field_step(s, &seat.world, frame, frame - (phase - 12));
            }
        }
        if split && seat.prod.on && seat.world.sensed && naval_frame(phase) {
            // ft/ops-bound: the naval check of the think at phase 15 (every
            // 3,000 frames), ahead in steps on light frames of its cycle.
            enter(L_OPERATIONS, frame);
            if crate::breaker::admit(100_000) {
                production::naval_pre(&mut seat.prod, &seat.world, frame + 15 - phase);
            }
        }
        if split && seat.prod.mcv_pending && seat.prod.on && seat.world.sensed && mcv_frame(phase) {
            // W1b: the MCV's site scan, one page a frame.
            enter(L_OPERATIONS, frame);
            if crate::breaker::admit(150_000) {
                production::mcv_step(&mut seat.prod, &seat.world, &mut seat.exec);
            }
        }
        #[cfg(not(feature = "play"))]
        if split && phase == 28 && seat.prod.on && seat.world.sensed {
            production::retry_econ(&mut seat.prod, &seat.world, s, frame);
        }
        if split && matches!(phase, 11..=13 | 26..=28) {
            operations::home_defense::resume(&mut seat.ops, &seat.world, frame);
        }
        prof!("phase");
        if seat.world.sensed && (phase - 9).rem_euclid(tac) == 0 {
            enter(L_TACTICS, frame);
            if crate::breaker::urgent(150_000) {
                FullMap::track_own(&mut seat.world, frame);
            }
            if crate::breaker::urgent(100_000) {
                seat.exec.note_carried(&seat.world);
            }
            squad::reserve::set_seat(s);
            squad::march::set_seat(s);
            operations::anticipate::set_seat(s);
            measured!("ops", seat.ops.tactics(&seat.world, &mut seat.strat, &mut seat.exec, frame));
            if crate::breaker::admit(100_000) {
                operations::anticipate::tactics(s, &seat.ops, &seat.world, frame);
            }
            measured!("squad", squad::tactics(s, &mut seat.ops, &seat.world, &mut seat.strat, &mut seat.exec, frame));
            prof!("tac1");
            if !split {
                tactics_late(seat, s, me, frame);
            }
        }
        if split && seat.prod.on && phase < 15 {
            production::warm_types(&mut seat.prod, me, frame);
        }
    }
    // ft/k-crew K-04: landed passengers get their task the frame they are out.
    #[cfg(all(feature = "sched_trace", not(feature = "play")))]
    let tail = vera20k_sdk::budget_left();
    squad::crew_events::frame(frame);
    model::end_frame(seats().len, frame); // FASTTRACK D6
    engage_log::end_frame(seats().len, frame);
    prof!("end");
    breaker::finish(frame);
    #[cfg(all(feature = "sched_trace", not(feature = "play")))]
    {
        let w = &seats().list[0].world;
        sched_trace::finish(frame, bot_phase, w.own_len, w.en_len, tail);
    }
}

/// ft/ops-fix: the second half of a tactics pass started at `frame`: the
/// engagement lane, the anti-air, defenses, special operations, the log,
/// then the orders (one flush, so later steps still win over earlier ones)
/// and the march paths. On the split schedule it runs the next frame
/// (phases 10 and 25): the whole pass took up to 470,000 operations in
/// the log build (fair smoke, Arabian Oasis, frame 28194: attack gathering
/// with its route, repairs, leash, home guard, engagement, anti-air, log).
fn tactics_late(seat: &mut Seat, s: usize, me: House, frame: i32) {
    squad::reserve::set_seat(s);
    squad::march::set_seat(s);
    operations::anticipate::set_seat(s);
    if seat.prod.on && gate!("evade", crate::breaker::urgent(115_000)) {
        measured!("evade", base::evade::step(s, me, &seat.world, &mut seat.exec, frame));
    }
    // ft/c-engage: the engagement lane's pass over all units.
    if gate!("target", crate::breaker::urgent(105_000)) {
        measured!("target", squad::target::tactics(&seat.world, &mut seat.exec, frame, &seat.ops));
    }
    // cap3 item 2: answer the enemy's spawners (sink / intercept).
    if gate!("mother", crate::breaker::admit(100_000)) {
        measured!("mother", operations::mother::tactics(s, &seat.ops, &seat.world, &mut seat.exec, frame));
    }
    // ft/y-aa: the mobile anti-air (stations, escort, interception).
    if gate!("aa", crate::breaker::urgent(90_000)) {
        measured!("aa", operations::air_defense::tactics(s, &seat.ops, &seat.world, &mut seat.exec, frame));
    }
    // ft/d-defense item 4: prism main tower, AA on falling troopers.
    if gate!("fire", crate::breaker::urgent(65_000)) {
        measured!("fire", operations::defense_fire::tactics(s, &seat.world, &mut seat.exec, frame));
    }
    if gate!("garrison", crate::breaker::admit(100_000)) {
        measured!("garrison", operations::bunker::tactics(s, &seat.world, &mut seat.exec, frame));
    }
    // ft/i-special: the special operations (after the others: their
    // orders win this pass).
    if gate!("ivan", crate::breaker::admit(100_000)) {
        measured!("ivan", operations::ivan::tactics(&mut seat.ops, &seat.world, &mut seat.exec, frame));
    }
    if gate!("spy", crate::breaker::admit(100_000)) {
        measured!("spy", operations::infiltrate::tactics(s, &mut seat.ops, &seat.world, &mut seat.exec, frame));
    }
    if gate!("forward", crate::breaker::admit(100_000)) {
        measured!("forward", operations::forward_build::tactics(&mut seat.prod, &mut seat.ops, &seat.world, frame));
    }
    if gate!("mend", crate::breaker::urgent(50_000)) {
        measured!("mend", operations::mend::tactics(s, &mut seat.ops, &seat.world, &mut seat.exec, frame));
    }
    // ft/j-place J-09: the forward yard's orders (escort, deploy, cannons).
    if gate!("escort", crate::breaker::admit(100_000)) {
        measured!("escort", operations::forward_base::tactics(s, &mut seat.prod, &mut seat.ops, &seat.world, &mut seat.exec, frame));
    }
    // p0/sc-port step 5: operation and engagement lines (SC1).
    if gate!("engage", crate::breaker::admit(150_000)) {
        measured!("engage", engage_log::after_tactics(s, &seat.ops, &seat.world, &seat.strat, frame));
    }
    if seat.prod.on {
        if gate!("deploy", crate::breaker::admit(100_000)) {
            measured!("deploy", production::deploy_infantry(&mut seat.prod, &seat.world, &mut seat.exec, frame));
        }
    }
    breaker::monitor(false);
    finish_orders(seat, s, me, frame);
}

fn finish_orders(seat: &mut Seat, s: usize, me: House, frame: i32) {
    seat.pending_flush = Some(frame);
    if !measured!("flush", seat.exec.flush(me)) || !gate!("path", commit::room(145_000)) {
        sample!("pending", -2);
        return;
    }
    // ft/m-march: the waypoint paths after the other orders.
    squad::march::track(frame);
    if !measured!("path", squad::march::flush(s, me, frame)) {
        sample!("pending", -2);
        return;
    }
    seat.pending_flush = None;
    breaker::committed();
    prof!("tac");
}

/// p0/sc-port W1c: whether this module runs the split schedule: a bot (one
/// seat) on the 30-frame think and 15-frame tactics cycle the phases below
/// were laid out for. A bot plays the built-in parameters, so a bot always
/// does; a mod's module (several seats, its parameters from the rules)
/// runs every step whole on its frame, as before W1b.
fn split_schedule() -> bool {
    seats().bot && p().think_frames == 30 && p().tactics_frames == 15
}

/// W1c: the parts of the main attack's read-ahead target search
/// (`Ops::prepare_attack_part`) and the phases they run on (between the
/// perception pass and the operations' think at 6).
const AHEAD_PARTS: u8 = 2;

fn ahead_part(phase: i32) -> Option<u8> {
    match phase {
        3 => Some(0),
        5 => Some(1),
        _ => None,
    }
}

/// p0/sc-port W1b: the think-cycle phases on which a bot pages the ore scan:
/// none of its heavy steps run there (perception 0, banter 1, danger map 2
/// and 4, operations 6, tactics 9 and 24, status 12, production 14-17,
/// slow step 27-29). A scan takes about twice the frames it took.
fn ore_frame(phase: i32) -> bool {
    matches!(phase, 3 | 5 | 7 | 8 | 11 | 13 | 18 | 19 | 20 | 21 | 22 | 23 | 26)
}

/// ft/ops-bound: the light phases after phase 12 on which D3's survey or
/// field in work goes on (before the next think's observation at 2).
fn field_frame(phase: i32) -> bool {
    matches!(phase, 16 | 20 | 23 | 26)
}

/// ft/ops-bound: the phases between the perception pass and the
/// production think (15) on which the think's naval check runs ahead.
fn naval_frame(phase: i32) -> bool {
    matches!(phase, 7 | 8 | 11 | 14)
}

/// p0/sc-port W1b: the phases on which an MCV's site scan reads its next
/// page (the ore frames but 18 and 21, which have steps of their own); the
/// ore scan waits on them meanwhile.
fn mcv_frame(phase: i32) -> bool {
    ore_frame(phase) && phase != 18 && phase != 21
}

/// Safety net while Production is VERA AI's (which deploys the MCV itself,
/// moving it first): an MCV still undeployed and standing still from frame
/// 900 with no building gets a deploy order every 300 frames, at most 3
/// (logged). At frame 450 it interrupted VERA's own move (smoke 12-06).
fn nudge_deploy(seat: &mut Seat, frame: i32) {
    if seat.prod.on {
        return;
    }
    if frame < 900 + 300 * seat.deploy_nudges || seat.world.own_bld_len > 0 || seat.deploy_nudges >= 3 {
        return;
    }
    let me = House(seat.house);
    for u in seat.world.own_units() {
        if type_info(u.ty).has(F_MCV) && !u.moving {
            let units = [Techno(u.handle)];
            let ok = crate::commit::send(me, &Order::deploy_mcv(&units)).is_ok();
            seat.deploy_nudges += 1;
            Line::new()
                .text("SC: frame ")
                .num(i64::from(frame))
                .text(" MCV still undeployed, deploy order")
                .kv("accepted", i64::from(ok))
                .log();
            break;
        }
    }
}

fn status(seat: &Seat, s: usize, frame: i32) {
    // ft/main F2: log lines only; the play build skips their host reads.
    if cfg!(feature = "play") {
        return;
    }
    // ft/j-place: the yard evasion's counters.
    base::evade::status(s, frame);
    base::sites::status(seat.house, s, frame);
    let w = &seat.world;
    let m = meter();
    let mut line = Line::new();
    line
        .text("SC status f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("units", seat.ops.len as i64)
        .kv("army", w.army_value)
        .kv("def", w.defense_value)
        .kv("base", w.base_value)
        .kv("en_units", w.en_len as i64)
        .kv("en_bld", w.en_bld_len as i64)
        .kv("clusters", w.clusters_len as i64)
        .text(" lvl=")
        .text(LEVEL_NAMES[seat.strat.level as usize])
        .kv("aggr", i64::from(seat.strat.aggression))
        .kv("shares", i64::from(seat.strat.home_pct * 10000 + seat.strat.harass_pct * 100 + seat.strat.attack_pct))
        .kv("reach", seat.strat.reach)
        .kv("inferior", i64::from(seat.strat.inferior))
        .kv("kspeed", w.kspeed);
    line.log();
    // r6: the operations on their own line (r5: the 240-byte line buffer
    // cut the status line after sniper).
    let mut line = Line::new();
    line.text("SC status2 f=").num(i64::from(frame)).kv("seat", s as i64);
    for o in 1..OPS {
        if OP_NAMES[o] == "-" {
            continue;
        }
        let op = &seat.ops.ops[o];
        line
            .text(" ")
            .text(OP_NAMES[o])
            .text("=")
            .num(i64::from(op.owned_units))
            .text("/")
            .num(op.owned)
            .text("/m")
            .num(i64::from(op.squad.mode));
    }
    line.log();
    let mut line = Line::new();
    line
        .text("SC stats f=")
        .num(i64::from(frame))
        .kv("seat", s as i64);
    for o in 1..OPS {
        if OP_NAMES[o] == "-" {
            continue;
        }
        let op = &seat.ops.ops[o];
        line
            .text(" ")
            .text(OP_NAMES[o])
            .text("=k")
            .num(op.kills)
            .text("/l")
            .num(op.losses)
            .text("/n")
            .num(i64::from(op.launches))
            .text("/e")
            .num(i64::from(op.squad.engagements))
            .text("/r")
            .num(i64::from(op.squad.retreats))
            .text("/t")
            .num(i64::from(op.squad.returns));
        if o == 4 {
            // r6: four operations a line (r5: cut at 240 bytes).
            line.log();
            line = Line::new();
            line.text("SC stats2 f=").num(i64::from(frame)).kv("seat", s as i64);
        }
    }
    line.log();
    let atk = &seat.ops.ops[operations::OP_ATTACK as usize];
    let mut line = Line::new();
    line
        .text("SC stats3 f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("chained", i64::from(atk.chained))
        .kv("held", i64::from(atk.held))
        .kv("lvl_changes", i64::from(seat.strat.level_changes))
        .kv("lvl_ups", i64::from(seat.strat.level_ups))
        .kv("recalls", i64::from(seat.strat.recalls))
        .kv("trades", i64::from(seat.strat.trades))
        .kv("refused", seat.refused)
        .kv("escorts", i64::from(seat.strat.escorts))
        .kv("early_held", i64::from(seat.strat.early_held));
    line.log();
    let mut line = Line::new();
    line
        .text("SC meter f=")
        .num(i64::from(frame))
        .kv("peak_est", m.peak)
        .kv("orders", m.orders)
        .kv("repeats_skipped", m.skipped_repeats)
        .kv("deferred", m.deferred)
        .kv("dropped_dead", m.dropped_dead)
        .kv("carried_skipped", m.carried_skipped);
    for l in 0..LAYERS {
        line.kv(LAYER_NAMES[l], m.per_layer[l]);
    }
    line.log();
    exec::log_guards(&seat.exec, frame);
    squad::target::log(frame);
    operations::claim::log(frame);
    prof!("p12.lines");
}

/// ft/ops-fix: the production's and the operations' status lines (the
/// status's second half, phase 13 on the split schedule: the whole status
/// on one frame took up to 430,000 operations in the log build).
fn status_late(seat: &Seat, s: usize, frame: i32) {
    if cfg!(feature = "play") {
        return;
    }
    if seat.prod.on {
        production::status(&seat.prod, s, frame);
        production::towers_status(&seat.prod, s, frame);
    }
    operations::ivan::status(seat.house, frame);
    squad::crew::status(s, frame);
    squad::crew_events::status(frame);
    operations::mend::status(seat.house, frame);
    operations::infiltrate::status(seat.house, frame);
    operations::defense_fire::status(s, frame);
    operations::air_defense::status(s, frame);
    operations::bunker::status(s, frame);
    operations::home_defense::guard_status(s, &seat.ops, frame);
    operations::anticipate::status(s, frame);
    perception::disguise::status(seat.house, s, frame);
    perception::full_map::weapon_status(&seat.world, s, frame);
    operations::mother::status(s, frame);
}

fn on_refused(r: &EventRecord) {
    let g = seats();
    let Some(s) = g.list[..g.len].iter().position(|s| s.house == r.house) else {
        return;
    };
    let seat = &mut g.list[s];
    seat.refused += 1;
    engage_log::refused(s, r.value, r.value2, frame());
    // ft/c-engage C-01: the retry cap and the illegal-target list.
    seat.exec.note_refused(r.subject, r.other, r.value, r.value2, r.frame as i32);
    if squad::march::is_plan(r.value) {
        squad::march::on_refused(s, r.value, r.value2);
    }
    let target = r.other;
    let (ty, state) = if target == 0 {
        (0, 3)
    } else {
        let ty = get(Techno(target), Prop::Type).unwrap_or(0);
        let state = match get(Techno(target), Prop::Health) {
            Err(_) => 0,
            Ok(hp) if hp <= 0 => 1,
            Ok(_) => match get(Techno(target), Prop::Cell) {
                Ok(c) if util::on_map_cell(c) => 3,
                _ => 2,
            },
        };
        (ty, state)
    };
    seat.rf_state[state] += 1;
    // ft/e-macro: an Attack refused as ILLEGAL_TARGET on a live target
    // (swimming, or out of every weapon's reach): not again for a while.
    if r.value == 3 && r.value2 == 3 && state == 3 {
        seat.exec.ban(target, r.frame as i32 + p().illegal_ban_frames);
    }
    // ft/j-place: a refused yard pack-up is not sent again.
    base::evade::on_refused(s, r.value, r.value2, r.frame as i32);
    // ft/cap2 item 2: a deploy the engine took and refused later (the
    // Unload mission gave up): another site, or away from the drone.
    if r.value == Command::DeployMcv as i64 && r.subject != 0 {
        base::evade::on_deploy_refused(s, r.subject, r.value2, r.frame as i32);
        operations::forward_base::on_deploy_refused(s, &seat.prod, r.subject, r.value2, r.frame as i32);
        production::mcv_refused(&mut seat.prod, &seat.world, r.subject, r.value2, r.frame as i32);
    }
    // PlaceReadyBuilding refused, CannotPlace: look farther out next time.
    if r.value == 12 && r.value2 == 7 {
        seat.prod.place_refused_now();
    }
    // r3: Enter (the repair depot) refused as Gone (the unit itself gone or
    // in limbo), re-sent every 90 frames. Not again for a while; the first
    // few are logged with what the unit was.
    if r.value == 25 && r.value2 == 1 {
        seat.ops.enter_refused.add(r.subject, r.frame as i32);
        if seat.enter_gone_logs < 6 {
            seat.enter_gone_logs += 1;
            let u = Techno(r.subject);
            let mut buf = [0u8; 32];
            let ty = get(u, Prop::Type).unwrap_or(0);
            Line::new()
                .text("SC: frame ")
                .num(i64::from(r.frame))
                .text(" enter refused (gone) unit ")
                .text(if ty == 0 { "?" } else { name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut buf).unwrap_or("?") })
                .kv("health", get(u, Prop::Health).unwrap_or(-1))
                .kv("cell", get(u, Prop::Cell).unwrap_or(-1))
                .kv("mission", get(u, Prop::Mission).unwrap_or(-1))
                .kv("transport", get(u, Prop::Transport).unwrap_or(-1))
                .log();
        }
    }
    seat.refusals.add(r.value.clamp(0, 255) as u8, r.value2.clamp(0, 255) as u8, ty);
    if g.refusal_logs < 12 {
        g.refusal_logs += 1;
        Line::new()
            .text("SC: frame ")
            .num(i64::from(r.frame))
            .text(" order refused")
            .kv("command", r.value)
            .kv("reason", r.value2)
            .kv("unit", r.subject)
            .kv("target", r.other)
            .log();
    }
}

vera20k_sdk::on_scenario_start!(start);
vera20k_sdk::on_frame!(tick);
/// A watched type's object died: a loss for the seat that owned it, a
/// kill (the victim's cost) for the killer's type when a seat's object
/// killed it. The record arrives after the kill, when a dead object's
/// `Owner`/`Type` no longer read: both sides fall back to the last
/// perception sighting (`logic::identify`).
fn on_killed(r: &EventRecord) {
    // A rocket's kill goes to its launcher (squad `on_exp`, r5 merge).
    let launcher = squad::launcher_of(r.subject);
    let (victim, killer) = (identify(r.subject), identify(launcher.unwrap_or(r.other)));
    let cost = victim.map_or(0, |v| i64::from(type_info(v.ty).cost));
    let g = seats();
    let mut known = true;
    for (s, seat) in g.list[..g.len].iter_mut().enumerate() {
        if victim.is_none_or(|v| v.owner == seat.house) {
            #[cfg(not(feature = "play"))]
            earmark_log::context(s, r.frame, seat.ops.now, seat.ops.ops[operations::OP_ATTACK as usize].squad.mode);
            seat.ops.killed_member(r.subject, s);
        }
        known &= logic::account_kill(&mut seat.world.types, seat.house, victim, killer, cost);
    }
    if !known {
        meter().kill_unknown += 1;
    }
    squad::on_kill(r.subject, r.other, cost, false);
    log_harvester_death(r.subject, killer.map_or(0, |k| k.ty));
}

/// r5 (coordinator 12-06): every own harvester death (first 40 per match):
/// where, how far from the nearest own refinery, the nearest enemy
/// defense and armed unit (cells), the killer's type.
fn log_harvester_death(victim: i64, killer_ty: i64) {
    static mut LOGGED: i32 = 0;
    let g = seats();
    for (s, seat) in g.list[..g.len].iter_mut().enumerate() {
        let w = &seat.world;
        let Some(u) = w.own_units().iter().find(|u| u.handle == victim) else { continue };
        if !type_info(u.ty).has(util::F_HARVESTER) {
            return;
        }
        // r5: that ore is avoided for a while.
        let cell = u.cell;
        production::avoid_ore(&mut seat.prod, cell, w.frame);
        let w = &seat.world;
        let u = w.own_units().iter().find(|u| u.handle == victim).copied().unwrap();
        let cells = |d2: i64| if d2 == i64::MAX { -1 } else { squad::logic::isqrt(d2) };
        let refinery = w.own_bld[..w.own_bld_len]
            .iter()
            .filter(|b| production::class(b.ty).role == econ::B_REFINERY)
            .map(|b| util::dist2(b.cell, u.cell))
            .min()
            .unwrap_or(i64::MAX);
        let defense = w.en_bld[..w.en_bld_len].iter().filter(|b| b.defense).map(|b| util::dist2(b.cell, u.cell)).min().unwrap_or(i64::MAX);
        let army = w.enemy_units().iter().filter(|e| e.armed).map(|e| util::dist2(e.cell, u.cell)).min().unwrap_or(i64::MAX);
        let mut nb = [0u8; 32];
        let killer = if killer_ty != 0 { vera20k_sdk::name_of(NameKind::TechnoType, TypeRef(killer_ty).id(), &mut nb).unwrap_or("?") } else { "?" };
        let mut line = Line::new();
        line
            .text("SC harv lost f=")
            .num(i64::from(seat.world.frame))
            .kv("seat", s as i64)
            .text(" at ")
            .cell(u.cell)
            .kv("refinery", cells(refinery))
            .kv("home", cells(if w.home != 0 { util::dist2(w.home, u.cell) } else { i64::MAX }))
            .kv("defense", cells(defense))
            .kv("army", cells(army))
            .text(" killer=")
            .text(killer);
        // SAFETY: single-threaded event delivery.
        if unsafe { LOGGED } < 40 {
            line.log();
            unsafe { LOGGED += 1 };
        }
        return;
    }
}

/// `h` as the engine still reads it, else as a seat last saw it.
fn identify(h: i64) -> Option<logic::Sighting> {
    if h == 0 {
        return None;
    }
    let live = match (get(Techno(h), Prop::Owner), get(Techno(h), Prop::Type)) {
        (Ok(owner), Ok(ty)) if owner != 0 && ty != 0 => {
            let building = get(Techno(h), Prop::Category).unwrap_or(-1) == Category::Building as i64;
            Some(logic::Sighting { owner, ty, building, armed: type_info(ty).has(util::F_ARMED) })
        }
        _ => None,
    };
    logic::identify(live, if live.is_some() { None } else { last_seen(h) })
}

/// The last perception pass's record of `h`, across the seats.
fn last_seen(h: i64) -> Option<logic::Sighting> {
    let g = seats();
    for seat in g.list[..g.len].iter() {
        let w = &seat.world;
        let me = seat.house;
        let sight = |owner, ty, building, armed| Some(logic::Sighting { owner, ty, building, armed });
        if let Some(u) = w.own_units().iter().find(|u| u.handle == h) {
            return sight(me, u.ty, false, u.armed);
        }
        if let Some(b) = w.own_bld[..w.own_bld_len].iter().find(|b| b.handle == h) {
            return sight(me, b.ty, true, b.defense);
        }
        let enemy = |i: u8| w.enemies[..w.enemies_len].get(usize::from(i)).map_or(-1, |e| e.handle);
        if let Some(u) = w.enemy_units().iter().find(|u| u.handle == h) {
            return sight(enemy(u.owner), u.ty, false, u.armed);
        }
        if let Some(b) = w.en_bld[..w.en_bld_len].iter().find(|b| b.handle == h) {
            return sight(enemy(b.owner), b.ty, true, b.defense);
        }
    }
    None
}

/// Per own type (`name:had/lost/lost_value/kills/kill_value`), eight to a
/// line, plus harvesters, refusals by target state and the top refusal
/// keys (`command/reason/target type:count`).
fn log_types(seat: &Seat, s: usize, frame: i32) {
    // ft/main F2: log lines only; the play build skips their host reads.
    if cfg!(feature = "play") {
        return;
    }
    squad::status(s, seat.house, frame);
    squad::march::status(s, frame);
    let t = &seat.world.types;
    let mut buf = [0u8; 32];
    for chunk in 0..t.len.div_ceil(8) {
        let mut line = Line::new();
        line.text("SC types f=").num(i64::from(frame)).kv("seat", s as i64);
        for row in &t.rows[chunk * 8..(chunk * 8 + 8).min(t.len)] {
            let name = name_of(NameKind::TechnoType, TypeRef(row.ty).id(), &mut buf).unwrap_or("?");
            line
                .text(" ")
                .text(name)
                .text(":")
                .num(i64::from(row.built))
                .text("/")
                .num(i64::from(row.lost))
                .text("/")
                .num(row.lost_value)
                .text("/")
                .num(i64::from(row.kills))
                .text("/")
                .num(row.kill_value);
        }
        line.log();
    }
    let rf = &seat.refusals;
    let mut line = Line::new();
    line
        .text("SC extra f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("harv", i64::from(seat.world.harv_now))
        .kv("harv_lost", i64::from(seat.world.harv.lost))
        .kv("types_other", i64::from(t.other))
        .kv("blocked_hit", meter().blocked_hit)
        .kv("kill_unknown", meter().kill_unknown)
        .kv("rf_gone", i64::from(seat.rf_state[0]))
        .kv("rf_dead", i64::from(seat.rf_state[1]))
        .kv("rf_limbo", i64::from(seat.rf_state[2]))
        .kv("rf_live", i64::from(seat.rf_state[3]))
        .kv("rf_other", i64::from(rf.other))
        .text(" rf=");
    for k in rf.top::<5>() {
        if k == usize::MAX {
            break;
        }
        let (c, why, ty, n) = rf.keys[k];
        let name = if ty == 0 { "-" } else { name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut buf).unwrap_or("?") };
        line.num(i64::from(c)).text("/").num(i64::from(why)).text("/").text(name).text(":").num(i64::from(n)).text(",");
    }
    line.log();
}

macro_rules! handlers {
    ($($key:path => $handler:path,)*) => {
        #[cfg(feature = "play")]
        vera20k_sdk::on_events!(lifecycle::BIRTH => lifecycle::birth, lifecycle::TRANSFER => lifecycle::transfer, $($key => $handler,)*);
        #[cfg(not(feature = "play"))]
        vera20k_sdk::on_events!(lifecycle::BIRTH => lifecycle::birth, lifecycle::KILLED => lifecycle::killed,
            lifecycle::BOARD => lifecycle::depart, lifecycle::TRANSFER => lifecycle::transfer,
            $($key => $handler,)*);
    };
}
handlers!(
    ON_REFUSED => on_refused,
    ON_KILLED => on_killed,
    squad::sniper::KEY_FIRE => squad::on_fire,
    operations::ivan::KEY_FIRE => operations::ivan::on_fire,
    operations::infiltrate::KEY_SPIED => operations::infiltrate::on_spied,
    squad::KEY_EXP => squad::on_exp,
    banter::events::KEY_FIRE => banter::events::on_fire,
    banter::events::KEY_KILLED => banter::events::on_killed,
    banter::events::KEY_SPIED => banter::events::on_spied,
    banter::events::KEY_SW => banter::events::on_sw,
    banter::events::KEY_XFER => banter::events::on_xfer,
    superweapons::KEY_LAUNCH => superweapons::on_launch,
    perception::disguise::KEY_FIRE => perception::disguise::on_fire,
    squad::crew_events::KEY_LANDED => squad::crew_events::on_landed,
    squad::crew_events::KEY_MC => squad::crew_events::on_mc,
    base::evade::KEY_AIRFIRE => base::evade::on_air_fire,
);
