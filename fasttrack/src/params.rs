//! The one parameter table (MASTER-PLAN "StateCraft AI 架构": rules plus
//! parameters, tuned later by self-play). Every tunable number of every
//! layer lives here, with its default; a mod (or a self-play run) overrides
//! any of them with `[StateCraft] <name>=<int>` in its `rulesmd.ini`,
//! read once at scenario start.
//!
//! Units: frames (15 per game second at normal speed), cells, percent
//! (100 = 1.0), credits. "Value" is credits of `Cost` scaled by health and
//! by the owner's difficulty fire multiplier.

use vera20k_sdk::prelude::*;

macro_rules! params {
    ($( $(#[doc = $doc:literal])* $name:ident : $default:expr ),* $(,)?) => {
        #[derive(Clone, Copy)]
        pub struct Params { $( $(#[doc = $doc])* pub $name: i32, )* }

        pub const DEFAULTS: Params = Params { $( $name: $default, )* };

        /// `[StateCraft]` key names, in table order.
        pub const NAMES: &[&str] = &[ $( stringify!($name) ),* ];

        impl Params {
            fn slot(&mut self, index: usize) -> Option<&mut i32> {
                let mut at = 0usize;
                $(
                    if at == index {
                        return Some(&mut self.$name);
                    }
                    at += 1;
                )*
                let _ = at;
                None
            }
        }
    };
}

params! {
    // ---------------------------------------------------------- schedule
    /// Frames between two thinks of one seat (each layer runs once in it).
    think_frames: 30,
    /// Network clock override when GameSpeed only reports the local slider.
    mirage_fps: 0,
    /// Scenario control arm suppresses all explicit attacks against Mirages.
    mirage_attack: 1,
    /// Tactics run this often (twice per think by default).
    tactics_frames: 15,
    /// -1: draw the doctrine at scenario start; 0..3 fixes it
    /// (0 balanced, 1 pressure, 2 raider, 3 methodical).
    doctrine: -1,

    // -------------------------------------------------------- perception
    /// Difficulty fire multiplier of a computer enemy whose difficulty the
    /// API does not tell (percent; Brutal = 100 / [Easy] ROF .8 = 125).
    /// 0: read it from the rules' [Easy] ROF.
    assumed_ai_fire_pct: 0,
    /// Enemy units closer than this to each other form one cluster.
    cluster_radius: 7,
    /// A cluster this many frames or less from the base counts as coming.
    approach_horizon: 600,
    /// Margin added to the base's own radius for the home zone.
    home_margin: 8,
    /// Starting estimate of movement: cells per 1000 frames per point of
    /// `Speed=`, replaced by what own units are seen to do.
    cells_per_kframe_per_speed: 20,

    // ---------------------------------------------------------- strategy
    /// Home defense keeps at least this share of the army value.
    home_min_pct: 5,
    /// ... and never more than this outside an emergency (no turtling).
    home_max_pct: 60,
    /// Home guard also covers this percent of the largest recent raid.
    raid_cover_pct: 100,
    /// r5 (user 12-06): enemy units count toward the home guard's need in
    /// full within `reach_near` cells of the base, none past `reach_far`
    /// (aircraft twice as far).
    reach_near: 40,
    reach_far: 90,
    /// Overall inferior: army (+ half the defense) under this percent of
    /// the strongest enemy's and base value behind: the main attack holds.
    inferior_pct: 60,
    /// Harassment under pressure runs while its kill/loss value is at
    /// least this (percent).
    tactic_need_pct: 100,
    /// Harass share of the army value at aggression 100.
    harass_pct: 12,
    /// Aggression starts here (percent) and moves with the exchange ratio.
    aggression_base: 100,
    aggression_min: 60,
    aggression_max: 160,
    /// Weight of a new exchange-ratio sample in the aggression average.
    aggression_ema_pct: 20,
    /// Emergency: threat at home over local defense (percent) to enter
    /// each level, and to leave it (hysteresis).
    /// 40/20, 110/70, 120/80 (`logic::EMERGENCY_PCT`; exits were 60/70).
    threatened_enter_pct: crate::logic::EMERGENCY_PCT[0],
    threatened_exit_pct: crate::logic::EMERGENCY_PCT[1],
    critical_enter_pct: crate::logic::EMERGENCY_PCT[2],
    critical_exit_pct: crate::logic::EMERGENCY_PCT[3],
    /// Existential: threat over everything we have (army + defenses).
    existential_enter_pct: crate::logic::EMERGENCY_PCT[4],
    existential_exit_pct: crate::logic::EMERGENCY_PCT[5],
    /// Minimum frames in a level before it may step down (r1: 150 flipped
    /// up to 93 times a match).
    emergency_dwell: 450,
    /// ... and the threat must have stayed under the exit threshold this
    /// long without a break.
    emergency_calm: 300,
    /// A threat worth less than this (credits, with fire multiplier) does
    /// not raise the level: home defense answers it alone (r1: one scout
    /// against an empty base went straight to critical).
    emergency_min_threat: 1200,
    /// Threatened: units this close to the threat may be borrowed.
    borrow_radius: 18,
    /// Critical: an attacking squad comes back when it can be home within
    /// this many frames of the threat's arrival ...
    recall_slack: 150,
    /// ... and the home loss is at least this percent of what it expects
    /// to win where it is.
    recall_loss_vs_gain_pct: 80,
    /// Existential base trade: keep attacking when the enemy base remaining
    /// is at most this percent of our base value and the army is this close.
    trade_base_pct: 70,
    trade_eta: 450,

    // -------------------------------------------------------- operations
    /// A bid must beat the holder's by this percent to take an unengaged
    /// unit away from another operation.
    steal_margin_pct: 50,
    /// Units over an operation's budget are released past this slack.
    release_slack_pct: 25,
    /// Main attack: Lanchester square law, attack when
    /// (ours)^2 >= ratio% * (theirs)^2 ...
    attack_ratio_pct: 144,
    /// ... and with at least this many units ...
    attack_min_units: 6,
    /// ... or anyway at this many when the odds are at least
    /// `attack_full_min_pct` (r1 launched full armies at odds 1-3), or when
    /// `pressure_frames` passed since the last attack while the army is at
    /// least `pressure_units` and the odds at least `pressure_min_pct`.
    attack_max_units: 30,
    attack_full_min_pct: 80,
    pressure_frames: 3600,
    pressure_units: 8,
    pressure_min_pct: 70,
    /// Share of the enemy army away from the target counted as coming
    /// back to defend it.
    attack_reserve_pct: 33,
    /// ... except enemy units that can reach the target within our own
    /// travel time plus this many frames: those count in full (r3; both
    /// native AIs send their whole army to a building under attack).
    reinforce_frames: 450,
    /// No launch while our value is under this percent of the enemy's
    /// whole mobile army (r2 launched 7-10 units against twice that).
    attack_min_force_pct: 60,
    /// After a target falls, the squad takes the next one within this many
    /// cells when its odds there are at least `chain_odds_pct`; else it
    /// goes home.
    chain_radius: 30,
    chain_odds_pct: 100,
    /// An advance that has not met the enemy or reached the goal after
    /// this long engages where it is.
    advance_timeout: 1800,
    /// r4: an engaged attack with nobody at its centroid regroups (no
    /// retreat) at most this many times a sortie, then stands down; after
    /// `attack_zero_streak` sorties at one target with no kill and no loss
    /// the target waits `attack_cooldown` frames.
    attack_max_regroups: 2,
    attack_zero_streak: 2,
    attack_cooldown: 6000,
    /// Defenses count this percent of their cost in the estimate.
    defense_weight_pct: 150,
    /// Radius of the estimate around a target.
    target_radius: 12,
    /// Harass: squad size and minimum `Speed=`.
    harass_min_units: 2,
    harass_max_units: 6,
    harass_min_speed: 7,
    /// Harass targets with more than this percent of the squad's value
    /// near them (units and defenses) are skipped.
    harass_danger_pct: 60,
    /// After a harass retreat, wait this long before the next raid.
    harass_cooldown: 1800,
    /// Earliest frame for a harass raid.
    harass_start: 3000,

    // ----------------------------------------------------------- tactics
    /// Squads gather this many cells short of the target, toward home.
    stage_distance: 14,
    /// A squad has regrouped (at each waypoint and at the stage) when this
    /// percent of its value stands within `gather_radius` cells.
    gather_pct: 80,
    gather_radius: 6,
    /// The march to the stage goes in legs of this many cells; the squad
    /// regroups (`gather_pct` of its value within `gather_radius`) at each
    /// waypoint, or moves on after `leg_timeout` (user 12-06: the group
    /// travels together, never one by one).
    leg_cells: 12,
    leg_timeout: 600,
    /// Before contact the squad holds `hold_margin` cells outside
    /// `fight_radius` of the goal until `hold_pct` of its value is there,
    /// or `hold_timeout` passed.
    hold_margin: 3,
    hold_pct: 80,
    hold_timeout: 900,
    /// Synchronized arrival: a unit waits while it would arrive this many
    /// frames before the slowest.
    arrival_slack: 45,
    /// Once engaged, no retreat for this long unless the fight drops under
    /// `rout_pct`.
    commit_frames: 300,
    rout_pct: 25,
    /// Local Lanchester ratio (ours^2 / theirs^2, percent): retreat under
    /// `retreat_pct`, engage again only over `reengage_pct`.
    retreat_pct: 45,
    reengage_pct: 120,
    /// Home defense fights next to its own defenses and the rest of the
    /// army (all counted on our side): it falls back only under these.
    home_retreat_pct: 20,
    home_rout_pct: 10,
    /// Local fight radius.
    fight_radius: 9,
    /// Units under this health percent go home to repair, and rejoin at
    /// `repair_done_pct` or after `repair_timeout` frames.
    // ft/k-crew K-03: 40 (user rule, DESIGN row 36).
    repair_pct: 40,
    repair_done_pct: 85,
    repair_timeout: 1800,
    /// r4: a unit whose depot `Enter` was refused (it was gone or in limbo)
    /// goes home instead for this many frames.
    repair_refused_frames: 3000,
    /// Focus fire: idle units within this many cells of an enemy take the
    /// weakest one.
    focus_radius: 7,
    /// ft/e-macro (weakness 4, "添油"): a home/emergency engagement stays
    /// on this long after the last enemy cluster left the home zone; the
    /// zone is this many cells wider once engaged (hysteresis); members
    /// away from the fight muster short of it until `defend_muster_pct`
    /// of the squad is together (or the fight there is already won, or
    /// `defend_muster` frames passed).
    defend_hold: 240,
    defend_margin: 6,
    defend_muster: 180,
    defend_muster_pct: 60,
    /// ... and holds at its post when the whole squad would still lose at
    /// the fight (Lanchester under this).
    defend_hold_odds_pct: 60,
    defend_radius_most: 28,
    /// An Attack refused as ILLEGAL_TARGET on a live target: that target
    /// is not attacked again for this long.
    illegal_ban_frames: 450,

    // -------------------------------------------------------------- exec
    /// The same order to the same unit is not repeated within this many
    /// frames.
    reissue_frames: 90,
    /// Soft cap on the module's estimated operations per frame (the engine
    /// budget is 1,000,000 plus the seat budget); optional work waits.
    soft_ops_cap: 250000,
    /// Status line every this many frames (0: never).
    status_frames: 900,
    /// Per-type table (`SC types`/`SC extra`) every this many frames; every
    /// 300 at critical or worse (a defeat ends the match before a last log).
    types_frames: 1800,
    // ---- Production (r4, `production.rs` / `econ.rs`)
    /// 1: claim Production too (0: VERA builds, as r1-r3).
    take_production: 1,
    ore_scan_frames: 1800,
    /// Money at or over this counts as banked (`SC prod banked=`).
    bank_credits: 2000,
    power_reserve: 100,
    refinery_every: 6000,
    refineries_timed: 4,
    refineries_most: 6,
    field_min_value: 4000,
    war_factories_most: 4,
    /// r5 sinks (DESIGN 10.7: money banked >=2000 for over half the
    /// frames): money past `sink_credits` for `bank_frames` buys an
    /// airfield, a naval yard (water reaching an enemy base), war
    /// factories, a second barracks, refineries, aircraft, ships,
    /// infantry past its share, twice the defenses; one more harvester
    /// per refinery.
    sink_credits: 3000,
    barracks_most: 2,
    /// The tech-tree airfield plus one for an air plan past its pads.
    airfields_most: 2,
    /// Air plan: aircraft are useful while the enemy's AA is below this
    /// percent of the targets' value (enemy base).
    air_aa_weak_pct: 10,
    /// Guardian GIs at home: one per this much base value (+1 while the
    /// enemy flies), at most `guards_most`.
    guard_per_base: 6000,
    guards_most: 6,
    /// Static AA: after this long short of AA (mobile AA first), or after
    /// an air raid; at most this percent of the base value.
    static_aa_frames: 1800,
    static_aa_cap_pct: 12,
    /// Harvester safety: checked this often; flee from this much enemy
    /// value within 7 cells; avoid that ore this long.
    harv_check_frames: 120,
    /// (r5-fix: 400 -> 900 at full health, half that at none; a
    /// harvester that fled does not flee again for `harv_flee_cooldown`.)
    harv_flee_value: 900,
    harv_flee_cooldown: 900,
    harv_avoid_frames: 3600,
    /// An infantry deploy toggle is not repeated within this many frames
    /// (the deploy animation reads as undeployed).
    deploy_toggle_frames: 90,
    /// Profiling: `SC pf` per production think (which optional steps ran).
    prof_log: 0,
    /// Banked this long with the war factory busy: one more war factory.
    bank_frames: 600,
    /// Infantry before the first war factory stands (VERA OpeningInfantry).
    opening_infantry: 6,
    lab_frame: 15000,
    lab_credits: 3000,
    defense_frame: 3000,
    /// Ground defense to this share of the strongest enemy army, at least
    /// `defense_floor`, at most `defense_cap_pct` of the base.
    defense_share_pct: 30,
    defense_floor: 1500,
    defense_cap_pct: 60,
    harvesters_each: 2,
    /// r5-fix: a refinery whose own field (12 cells) is mined out still
    /// wants its harvesters while this much ore lies within `harv_far`
    /// cells (smoke3: harvesters lost there were never replaced).
    harv_far: 30,
    harv_far_ore: 2000,
    aa_cover_pct: 60,
    anti_inf_pct: 40,
    inf_share_pct: 15,
    near_pct: 90,
    sell_hp_pct: 25,
    expand_frame: 4500,
    expand_army: 4000,
    expand_payback: 9000,
    expand_timeout: 2400,
    /// VERA spare yard: from this frame (`SPARE_FRAME` with
    /// `ExpandPayback=`), or at once with one yard at risk.
    spare_frame: 27000,
    /// VERA `MostYards=` / `YardCredits=` (credits banked per yard).
    most_yards: 3,
    yard_credits: 4000,
    gi_deploy_range: 6,
    // ---- r6 (user 12-06; econ audit, oracle 4): expansion, harvester
    // protection, Kirov defense, opening cash.
    /// 1 = arm: the second refinery before the barracks.
    opening_order: 0,
    /// The early output a harvester is measured between these frames ...
    expand_rate_from: 3000,
    expand_rate_until: 10000,
    /// ... and an expansion is due once output falls under this percent
    /// of it, or the mean one-way trip passes `expand_trip` cells, or the
    /// ore by the refineries lasts under `expand_loads_left` loads a
    /// harvester.
    expand_drop_pct: 50,
    expand_trip: 24,
    expand_loads_left: 4,
    /// A field taken: at least this much ore within 10 cells, no refinery
    /// (ours or theirs) within 12, enemy fire there and on the way at
    /// most `expand_danger_most` (danger map value).
    expand_field_min: 10000,
    expand_danger_most: 2000,
    /// Harvesters flee enemies that can fire on them within this many
    /// frames (speed x distance - reach), not only those within 7 cells.
    harv_flee_eta: 240,
    /// Ore over this many cells from the nearest refinery is remote: taken
    /// only when the way there is safe (danger at most `harv_route_danger`)
    /// and left for a nearer field when one has ore.
    harv_remote: 24,
    harv_route_danger: 600,
    /// The home guard escorts a threatened harvester within this many
    /// cells of home when its value is at least `escort_pct` of the threat.
    escort_range: 45,
    escort_pct: 120,
    /// Lab + Ore Purifier pay back within this many minutes.
    lab_payback_min: 10,
    /// Opening-cash policy: before `early_frames`, attacks launch only at
    /// odds of at least `early_odds_pct`; surplus (sinking) money buys an
    /// expansion and a harvester for each refinery field of at least
    /// `rich_field` ore first.
    early_frames: 15000,
    early_odds_pct: 250,
    rich_field: 15000,
    // ---- ft/e-macro (watch-v0 weaknesses 2, 3; `econ_e.rs`)
    /// "Other" buildings and defenses wait while their spending is past
    /// this share of army spending plus `other_allow`.
    other_vs_army_pct: 35,
    other_allow: 2000,
    /// Second war factory from `wf2_frame` at `wf2_income` a minute, third
    /// at `wf3_income`.
    wf2_frame: 7000,
    wf2_income: 1700,
    wf3_income: 3200,
    /// An early expansion (one yard standing) is due in this window.
    expand_early_from: 6000,
    expand_early_until: 16000,
    /// ... and only with no raid on a yard for this long and the army at
    /// least this share of the strongest enemy army.
    expand_early_calm: 3000,
    expand_early_army_pct: 80,
    /// The war factory makes main battle tanks while they are under this
    /// share of the army.
    tank_share_pct: 50,
    /// Expansion fields only on our side (distance from home at most this
    /// share of the distance from the enemy base); each cell from home
    /// weighs like this much enemy fire in the field's score.
    expand_side_pct: 85,
    expand_dist_weight: 8,
    // ---- ft/e-macro: posture HOLD / STRIKE (`strike.rs`)
    strike_from: 9000,
    strike_ratio_pct: 100,
    counter_drop_pct: 30,
    counter_ratio_pct: 70,
    strike_need_pct: 15,
    strike_min_force_pct: 40,
    strike_home_pct: 20,
    strike_harass_pct: 10,
    strike_wait: 2400,
    strike_cooldown: 1500,
    // ---- ft/e-macro: TURTLE (inbox 10) vs an opponent ahead in economy
    /// 0: off (default). ft/e-macro smoke: the battle lab never became
    /// buildable for the bot (NATECH `Buildable` 0 in all 16 games, lab_ty=0),
    /// so the tech-up half cannot work yet; without it TURTLE was worse
    /// (XMP08T2 vs VERA AI dead at 29.7k instead of 43.9k, XMP14T2 vs Brutal
    /// dead at 39.6k instead of alive at 60k). Turn on once the lab builds.
    turtle: 0,
    turtle_from: 2000,
    turtle_until: 20000,
    turtle_base_pct: 130,
    turtle_army_pct: 150,
    turtle_min: 3000,
    turtle_most: 12000,
    turtle_exit_army_pct: 90,
    turtle_exit_trade_pct: 150,
    turtle_exit_kills: 5000,
    /// Turtling: the battle lab after the radar from this frame, and
    /// defenses up to this value past the spending governor.
    turtle_lab_frame: 6000,
    turtle_def_most: 4000,

    // ------------------------------------------------- banter (src/banter)
    /// Seats' fun lines (BANTER.md): 0 off (no detection either).
    banter: 1,
    /// 0 Chinese pools, 1 English pools.
    banter_lang: 0,
    /// 0: a trigger whose pool was all said stops; 1: it starts over.
    banter_cycle: 0,
    /// Global gates, all seats of the module: frames between two lines
    /// (900 = about one game minute), lines per match, lines per frame,
    /// and no line before `banter_start`.
    banter_cooldown: 900,
    banter_max_per_match: 30,
    banter_per_frame: 1,
    banter_start: 0,
    /// Frames between two lines of one repeatable trigger at one seat.
    banter_trigger_gap: 1800,
    /// A once-trigger held back by the cooldown waits this long at most.
    banter_pending_frames: 900,
    /// 1: log every detected event and why it stayed silent.
    banter_log_events: 0,
    /// Enemy Kirov tiers: our anti-air value at least this percent of the
    /// Kirovs' is enough; else with a construction yard and this much money
    /// we can build more; else we cannot.
    banter_aa_enough_pct: 150,
    banter_aa_fix_credits: 1000,
    /// Attack sortie: breakthrough at kills >= min and >= pct of losses;
    /// routed when it retreats with losses >= min and >= pct of kills.
    banter_breakthrough_min: 2000,
    banter_breakthrough_pct: 300,
    banter_rout_min: 3000,
    banter_rout_pct: 300,
    /// "In their base": an engaged attack squad this close to its centre.
    banter_base_reach: 10,
    /// Units of at least this cost count as valuable (our mind-controlled
    /// units; enemy units an air strike may name).
    banter_valuable_cost: 1500,
    /// A Kirov's bombs belong to one run until it drops none for this long.
    banter_bomb_run_gap: 450,
    /// An enemy Kirov bombing within this many cells of our buildings (or
    /// at an object of ours) bombs us.
    banter_bombed_radius: 4,
    /// Air strike tier: enemy anti-air within this many cells of the kill.
    banter_strike_aa_radius: 8,
    /// A raid on our base ends after this long without an enemy group
    /// inside our home radius.
    banter_raid_clear_frames: 900,
    /// An enemy superweapon aimed within this many cells of our buildings
    /// hits us.
    banter_sw_hit_radius: 8,
    /// Our superweapon is about to be ready at this ChargePercent.
    banter_sw_soon_pct: 90,
    /// An enemy house with at least this many harvesters has many.
    banter_many_harv: 8,
    /// An enemy house with at least this many live Apocalypse tanks (or
    /// Kirovs) keeps building them.
    banter_spam_count: 6,
    /// The opening line's frame, and the stalemate: no kills or losses of
    /// ours for this long (0: never).
    banter_opening_frame: 450,
    banter_stalemate_frames: 9000,
    // ------------------------------------------------- model (FASTTRACK D6)
    /// The model scoring layer (model.rs): 0 off, 1 log the corrections
    /// only, 2 decide on the rule plus the clamped correction, 3 on the
    /// correction alone. Without a bound model the rule decides.
    model_mode: 2,
    /// The correction's clamp, score points (Lanchester odds percent), for
    /// the action model's rows; the production model's correction is not
    /// clamped (M2 S0: full-range additive residual).
    model_adj_max: 300,
    // ------------------------------------------------ exploration (M2 S0)
    /// Log build only (explore.rs): the chance a decision draws its choice
    /// from the softmax of its scores, permille (0: no exploration; the
    /// play build never explores). Set 0 for games that must not explore.
    explore_eps: 150,
    /// The softmax temperatures, percent of each decision's own.
    explore_tau_pct: 100,
    /// The exploring game's tactic profile: -1 drawn at scenario start,
    /// 0 neutral, 1 air, 2 superweapons, 3 special (infiltration, steal,
    /// Ivan, sniper, crews), 4 raids (harass, push, naval), 5 defence,
    /// 6 main attack.
    explore_profile: -1,
    // ------------------------------------------------ scenario A/B (M2 scenarios)
    /// Scenario A/B only (`runs/m2/SCENARIOS.md`): the `Fam` index whose
    /// "go" candidates win every decision that goes through
    /// `explore::choose` (forced, not explored); -1 off.
    scn_force: -1,
    /// The `Fam` index whose "go" candidates are infeasible in every such
    /// decision (the tactic switched off); -1 off.
    scn_block: -1,
    /// Set to zero to keep linear spatial queries.
    shared_grid: 1,
    cash_cancel: 1,
    ready_slot: 1,
}

static mut PARAMS: Params = DEFAULTS;

pub fn p() -> &'static Params {
    // SAFETY: written only in `load` at scenario start; single-threaded.
    unsafe { &*(&raw const PARAMS) }
}

pub fn p_mut() -> &'static mut Params {
    // SAFETY: as `p`.
    unsafe { &mut *(&raw mut PARAMS) }
}

/// Reads `[StateCraft]` overrides from the rules. Returns how many keys it
/// changed.
pub fn load() -> i64 {
    let params = p_mut();
    let mut changed = 0;
    for (index, name) in NAMES.iter().enumerate() {
        let mut buf = [0u8; 24];
        let Ok(text) = Rules::get("StateCraft", name, &mut buf) else {
            continue;
        };
        if let Some(value) = parse_int(text) {
            if let Some(slot) = params.slot(index) {
                *slot = value;
                changed += 1;
            }
        }
    }
    changed
}

/// M2 S0: the keys a bot seat reads, from `[StateCraftBot]` only: the
/// model layer's mode and the exploration's settings, so a smoke or a
/// data-collection run can set them per game in a copy of the map. A bot
/// reads nothing else of the rules (lib.rs `start`); retail and ladder
/// maps have no such section.
pub const BOT_KEYS: [&str; 9] = ["shared_grid", "model_mode", "explore_eps", "explore_tau_pct", "explore_profile", "scn_force", "scn_block", "cash_cancel", "ready_slot"];

/// Reads `BOT_KEYS` from `[StateCraftBot]`. Returns how many it changed.
pub fn load_bot() -> i64 {
    let params = p_mut();
    let mut changed = 0;
    for key in BOT_KEYS {
        let Some(index) = NAMES.iter().position(|n| *n == key) else { continue };
        let mut buf = [0u8; 24];
        let Ok(text) = Rules::get("StateCraftBot", key, &mut buf) else {
            continue;
        };
        if let (Some(value), Some(slot)) = (parse_int(text), params.slot(index)) {
            *slot = value;
            changed += 1;
        }
    }
    changed
}

/// M2 scenarios: a bot seat also reads every parameter from
/// `[StateCraftScn]`, which only the scenario generator's map copies carry
/// (retail and ladder maps have no such section), so an A/B arm can switch
/// a tactic's parameters. Returns how many it changed.
pub fn load_scn() -> i64 {
    let params = p_mut();
    let mut changed = 0;
    for (index, name) in NAMES.iter().enumerate() {
        let mut buf = [0u8; 24];
        let Ok(text) = Rules::get("StateCraftScn", name, &mut buf) else {
            continue;
        };
        if let (Some(value), Some(slot)) = (parse_int(text), params.slot(index)) {
            *slot = value;
            changed += 1;
        }
    }
    changed
}

/// A decimal integer with an optional sign; `None` for anything else.
pub fn parse_int(text: &str) -> Option<i32> {
    let text = text.trim();
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value: i64 = 0;
    for b in digits.bytes() {
        if !b.is_ascii_digit() {
            break;
        }
        value = (value * 10 + i64::from(b - b'0')).min(i64::from(i32::MAX));
    }
    Some(if negative { -value as i32 } else { value as i32 })
}

/// A decimal fraction such as `.8` or `1.25` in percent (80, 125).
pub fn parse_pct(text: &str) -> Option<i32> {
    let text = text.trim();
    let mut whole: i64 = 0;
    let mut frac: i64 = 0;
    let mut frac_digits = 0;
    let mut seen_dot = false;
    let mut any = false;
    for b in text.bytes() {
        match b {
            b'0'..=b'9' if !seen_dot => {
                whole = whole * 10 + i64::from(b - b'0');
                any = true;
            }
            b'0'..=b'9' => {
                if frac_digits < 2 {
                    frac = frac * 10 + i64::from(b - b'0');
                    frac_digits += 1;
                }
                any = true;
            }
            b'.' if !seen_dot => seen_dot = true,
            _ => break,
        }
    }
    if !any {
        return None;
    }
    while frac_digits < 2 {
        frac *= 10;
        frac_digits += 1;
    }
    Some((whole * 100 + frac).min(100_000) as i32)
}
