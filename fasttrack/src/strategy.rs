//! Layer 2, strategy and economy: one budget for everything, and the
//! emergency privilege.
//!
//! Budget: the army's value is split into operation shares (home defense
//! between `home_min_pct` and `home_max_pct`, covering the largest recent
//! raid; harass by aggression and doctrine; the rest attacks). Aggression
//! follows the exchange ratio the attacking operations achieve, so a side
//! that trades well pushes harder and one that bleeds holds back, within
//! bounds that never reach turtling. The same split is the money
//! recommendation for Production (`money_attack_pct`), applied once that
//! domain is taken over.
//!
//! Emergency levels (hysteresis: up at once for a threat of at least
//! `emergency_min_threat`; down one level at a time after `emergency_dwell`
//! frames in the level and `emergency_calm` frames under the lower exit
//! threshold without a break; r1's 150-frame dwell alone flipped up to 93
//! times a match):
//! - Threatened: units near the threat (pool, home, idle others) are
//!   borrowed;
//! - Critical: raids pause and come home; the main attack comes back only
//!   when it can arrive in time and the home loss outweighs its gain;
//! - Existential: everything comes home, or, when the main army is close
//!   to an enemy base worth less than ours, trades bases.
//! Back to Normal, every borrowed unit returns to its operation.

use crate::exec::{COST_STEP, charge};
use crate::operations::{OP_ATTACK, OP_EMERGENCY, OP_HARASS, OP_HOME, OP_POOL, Ops};
use crate::params::p;
use crate::perception::WorldView;
use crate::logic::{LevelState, step_level};
use crate::tactics::{M_ENGAGE, M_IDLE};
use crate::util::{Line, dist, dist2};

pub const NORMAL: u8 = 0;
pub const THREATENED: u8 = 1;
pub const CRITICAL: u8 = 2;
pub const EXISTENTIAL: u8 = 3;
pub const LEVEL_NAMES: [&str; 4] = ["normal", "threatened", "critical", "existential"];

/// Doctrines: (home %, harass %, attack-ratio %, aggression offset).
/// Drawn per match unless `doctrine` fixes one; none of them stops
/// attacking (the pressure clock in the main attack holds for all).
pub const DOCTRINES: [(i32, i32, i32, i32); 4] = [
    (100, 100, 100, 0),  // balanced
    (80, 80, 80, 20),    // pressure: earlier, smaller attacks
    (100, 200, 110, 0),  // raider: more raids
    (120, 60, 125, -10), // methodical: bigger blows, still on the clock
];
pub const DOCTRINE_NAMES: [&str; 4] = ["balanced", "pressure", "raider", "methodical"];

pub struct Strategy {
    pub doctrine: u8,
    pub aggression: i32,
    pub level: u8,
    pub level_since: i32,
    /// Since when the level may step down (0: not calm; module statics
    /// start all-zero so they cost nothing in the wasm file).
    pub calm_since: i32,
    pub level_changes: i32,
    /// Weighted value of the enemy at or coming to the base, where, when.
    pub threat: i64,
    pub threat_cell: i64,
    pub threat_eta: i32,
    pub local_defense: i64,
    pub raid_peak: i64,
    /// Shares of the army value, percent.
    pub home_pct: i32,
    pub harass_pct: i32,
    pub attack_pct: i32,
    pub money_attack_pct: i32,
    /// r5: enemy value able to reach the base in time; overall inferior;
    /// harassment's record pays.
    pub reach: i64,
    pub inferior: bool,
    pub harass_pays: bool,
    pub trade: bool,
    pub level_ups: i32,
    pub recalls: i32,
    pub trades: i32,
    /// r6: a harvester outside the base under threat (production's
    /// harvester safety): the home guard escorts it when strong enough.
    pub escort_cell: i64,
    pub escort_value: i64,
    pub escort_frame: i32,
    pub escorts: i32,
    /// r6: main-attack launches the opening-cash policy held.
    pub early_held: i32,
    /// ft/e-macro: the posture (`strike.rs`): striking now, since when,
    /// the attack's launches then, HOLD until, the enemy army's recent
    /// peak, strikes and counter strikes so far.
    pub strike: bool,
    pub strike_since: i32,
    pub strike_launches: i32,
    pub strike_until: i32,
    pub en_peak: i64,
    pub strikes: i32,
    pub counters: i32,
    /// ft/e-macro (user 12-19, vs an opponent ahead in economy such as
    /// Brutal): defend and tech up first (`strike.rs`); since when; times.
    pub turtle: bool,
    pub turtle_since: i32,
    pub turtles: i32,
    /// ft/d3-anticipate: the last incoming attack that broke on our cover
    /// and backed off (`operations::anticipate`): when, where, how many;
    /// the strike's counter window (`strike.rs`) reads it.
    pub repel_frame: i32,
    pub repel_cell: i64,
    pub repels: i32,
}

impl Strategy {
    pub const EMPTY: Self = Self {
        doctrine: 0,
        aggression: 0,
        level: NORMAL,
        level_since: 0,
        calm_since: 0,
        level_changes: 0,
        threat: 0,
        threat_cell: 0,
        threat_eta: 0,
        local_defense: 0,
        raid_peak: 0,
        home_pct: 0,
        harass_pct: 0,
        attack_pct: 0,
        money_attack_pct: 0,
        reach: 0,
        inferior: false,
        harass_pays: false,
        trade: false,
        level_ups: 0,
        recalls: 0,
        trades: 0,
        escort_cell: 0,
        escort_value: 0,
        escort_frame: 0,
        escorts: 0,
        early_held: 0,
        strike: false,
        strike_since: 0,
        strike_launches: 0,
        strike_until: 0,
        en_peak: 0,
        strikes: 0,
        counters: 0,
        turtle: false,
        turtle_since: 0,
        turtles: 0,
        repel_frame: 0,
        repel_cell: 0,
        repels: 0,
    };

    pub fn doctrine(&self) -> (i32, i32, i32, i32) {
        DOCTRINES[self.doctrine as usize % DOCTRINES.len()]
    }

    /// The think: threat, level, aggression, shares, budgets, and the
    /// emergency's borrowing.
    pub fn think(&mut self, world: &WorldView, ops: &mut Ops, frame: i32, seat: usize) {
        let p = p();
        self.assess(world, seat);
        let before = self.level;
        self.step_level(world, frame);
        if self.level != before {
            self.level_changes += 1;
            if self.level > before {
                self.level_ups += 1;
            }
            Line::new()
                .text("SC: seat ")
                .num(seat as i64)
                .text(" frame ")
                .num(i64::from(frame))
                .text(" emergency ")
                .text(LEVEL_NAMES[before as usize])
                .text(" -> ")
                .text(LEVEL_NAMES[self.level as usize])
                .kv("threat", self.threat)
                .kv("defense", self.local_defense)
                .kv("eta", i64::from(self.threat_eta))
                .log();
        }
        self.update_aggression(ops);
        // Shares (r5, user 12-06): the home guard is sized by the enemy
        // value that can reach the base in time (full-map truth, whatever
        // its heading; aircraft from farther), less half the static
        // defense; the rest goes to operations. Overall inferior (army and
        // economy behind): no frontal assault, the main attack holds.
        let (d_home, d_harass, _, _) = self.doctrine();
        let army = world.army_value.max(1);
        self.raid_peak = (self.raid_peak * 98 / 100).max(if self.threat_eta == 0 { self.threat } else { 0 });
        let mut reach = 0i64;
        // ft/y-aa Y-03 (user 12-06: no attack stopped for the enemy air):
        // aircraft count toward the home guard only for the part our AA
        // does not cover (the guard's tanks cannot shoot them).
        let air_pct = crate::operations::air_defense::uncovered_pct(seat);
        if world.home != 0 {
            for u in world.enemy_units() {
                // cap3 item 2: a spawned aircraft (Hornet, Dreadnought
                // missile) counts at its mother, from the launcher's reach.
                let Some((spawn, launcher)) = crate::operations::mother::reach_of(seat, u) else { continue };
                if (!u.armed && spawn == 0) || u.harvester {
                    continue;
                }
                let d = (crate::util::dist2(u.cell, world.home).isqrt() - launcher).max(0);
                let v = i64::from(u.value) * if u.air { air_pct } else { 100 } / 100 + spawn * air_pct / 100;
                reach += v * crate::logic::reach_weight_pct(d, i64::from(p.reach_near), i64::from(p.reach_far), u.air) / 100;
            }
            charge(COST_STEP * world.en_len as i64);
        }
        self.reach = reach.max(self.raid_peak);
        let home = crate::logic::home_share_pct(self.reach, world.defense_value, army, i64::from(p.raid_cover_pct), i64::from(p.home_min_pct), i64::from(p.home_max_pct)) as i32 * d_home / 100;
        let en_army = world.enemies[..world.enemies_len].iter().map(|e| e.army_value).max().unwrap_or(0);
        let en_base = world.enemies[..world.enemies_len].iter().map(|e| e.base_value).max().unwrap_or(0);
        self.inferior = crate::logic::inferior(world.army_value + world.defense_value / 2, en_army, world.base_value, en_base, i64::from(p.inferior_pct));
        let h = &ops.ops[OP_HARASS as usize];
        self.harass_pays = crate::logic::tactic_pays(h.kills, h.losses, h.launches, 3, 120, i64::from(p.tactic_need_pct));
        let harass = if frame >= p.harass_start && (self.harass_pays || self.level < THREATENED) {
            p.harass_pct * self.aggression / 100 * d_harass / 100
        } else {
            0
        };
        self.home_pct = home.clamp(0, 100);
        self.harass_pct = harass.clamp(0, 100 - self.home_pct);
        self.attack_pct = 100 - self.home_pct - self.harass_pct;
        if self.inferior {
            // The attack's share defends meanwhile.
            self.home_pct += self.attack_pct;
            self.attack_pct = 0;
        }
        // ft/e-macro: the army defends or attacks (`strike.rs`).
        crate::strike::posture(self, world, ops, frame, seat);
        self.money_attack_pct = (50 * self.aggression / 100).clamp(20, 80);
        let total = world.army_value;
        let share = |pct: i32| total * i64::from(pct) / 100;
        ops.ops[OP_HOME as usize].budget = share(self.home_pct);
        ops.ops[OP_HARASS as usize].budget = share(self.harass_pct);
        ops.ops[OP_ATTACK as usize].budget = share(self.attack_pct);
        ops.ops[OP_HOME as usize].priority = 100 + if self.level >= THREATENED { 100 } else { 0 };
        ops.ops[OP_ATTACK as usize].priority = 100 * self.aggression / 100;
        ops.ops[OP_HARASS as usize].priority = 120;
        // A raid that pays runs under pressure too (user 12-06).
        ops.ops[OP_HARASS as usize].paused = self.level >= CRITICAL && !self.harass_pays;
        ops.ops[OP_ATTACK as usize].paused = self.inferior && !self.strike;
        self.requisition(world, ops, frame, seat);
        // FASTTRACK D1/D6: the candidates, for the decision log (log build)
        // and the model (when bound).
        // M2 S0: the global context first (every decision of the cycle
        // reads it), its id the think's log id.
        if cfg!(not(feature = "play")) || crate::model::any_on() {
            let t = crate::features::think_cands(seat, self, world, ops);
            let th = crate::engage_log::think_id(seat);
            crate::context::think(seat, th, self, world, &t, frame);
            crate::model::think(seat, &t, ops, frame);
            crate::engage_log::think(seat, th, self, world, ops, &t, frame);
        }
    }

    /// Threat at home and the defense there.
    fn assess(&mut self, world: &WorldView, seat: usize) {
        let horizon = i64::from(p().approach_horizon.max(1));
        self.threat = 0;
        self.threat_eta = i32::MAX;
        self.threat_cell = 0;
        let mut biggest = 0;
        for c in world.clusters() {
            let eta = i64::from(c.eta_home);
            if world.home == 0 || eta > horizon {
                continue;
            }
            // ft/d3-anticipate: outside the base, only an incoming group
            // (wandering in the middle or going elsewhere is no threat).
            if eta > 0 && !crate::operations::anticipate::counts(seat, c.cell) {
                continue;
            }
            // Arriving later weighs less (100% now, 50% at the horizon).
            let weighted = c.value * (100 - 50 * eta / horizon) / 100;
            self.threat += weighted;
            self.threat_eta = self.threat_eta.min(c.eta_home);
            if weighted > biggest {
                biggest = weighted;
                self.threat_cell = c.cell;
            }
        }
        self.local_defense = if world.home != 0 {
            world.own_value_near(world.home, world.home_radius, 100)
        } else {
            0
        };
        charge(COST_STEP * (world.clusters_len + world.own_len) as i64);
    }

    fn step_level(&mut self, world: &WorldView, frame: i32) {
        let p = p();
        let ratio = self.threat * 100 / self.local_defense.max(1);
        let all = (world.army_value + world.defense_value).max(1);
        let total_ratio = self.threat * 100 / all;
        let real = self.threat >= i64::from(p.emergency_min_threat);
        let target = if !real {
            NORMAL
        } else if total_ratio >= i64::from(p.existential_enter_pct) {
            EXISTENTIAL
        } else if ratio >= i64::from(p.critical_enter_pct) {
            CRITICAL
        } else if ratio >= i64::from(p.threatened_enter_pct) {
            THREATENED
        } else {
            NORMAL
        };
        let calm = !real
            || match self.level {
                EXISTENTIAL => total_ratio < i64::from(p.existential_exit_pct),
                CRITICAL => ratio < i64::from(p.critical_exit_pct),
                _ => ratio < i64::from(p.threatened_exit_pct),
            };
        // Up at once; down one level after a dwell and unbroken calm: a
        // cooldown between changes, no cap per game (`logic::step_level`).
        let mut st = LevelState {
            level: self.level,
            since: self.level_since,
            calm_since: self.calm_since,
        };
        step_level(&mut st, target, calm, frame, p.emergency_dwell, p.emergency_calm);
        self.level = st.level;
        self.level_since = st.since;
        self.calm_since = st.calm_since;
    }

    /// Aggression follows the attack and harass exchange ratio.
    fn update_aggression(&mut self, ops: &mut Ops) {
        let p = p();
        let (d_off, base) = (self.doctrine().3, p.aggression_base);
        if self.aggression == 0 {
            self.aggression = base + d_off;
        }
        let mut kills = 0;
        let mut losses = 0;
        for o in [OP_ATTACK, OP_HARASS] {
            let op = &mut ops.ops[o as usize];
            kills += op.kills_now;
            losses += op.losses_now;
        }
        for op in ops.ops.iter_mut() {
            op.kills_now = 0;
            op.losses_now = 0;
        }
        if kills + losses < 500 {
            return;
        }
        let sample = (kills * 100 / losses.max(1)).clamp(25, 400) as i32;
        let target = (base + d_off) * sample / 100;
        let w = p.aggression_ema_pct.clamp(0, 100);
        self.aggression = (self.aggression * (100 - w) + target * w) / 100;
        self.aggression = self.aggression.clamp(p.aggression_min, p.aggression_max);
    }

    /// The emergency privilege: borrow units by level; return them after.
    fn requisition(&mut self, world: &WorldView, ops: &mut Ops, frame: i32, seat: usize) {
        let p = p();
        if self.level == NORMAL {
            self.trade = false;
            let back = ops.return_loans();
            if back > 0 {
                Line::new()
                    .text("SC: seat ")
                    .num(seat as i64)
                    .text(" frame ")
                    .num(i64::from(frame))
                    .text(" emergency over, ")
                    .num(i64::from(back))
                    .text(" units return")
                    .log();
            }
            return;
        }
        let at = if self.threat_cell != 0 { self.threat_cell } else { world.home };
        let near = i64::from(p.borrow_radius);
        // Threatened and up: home defense, pool and idle units near the threat.
        for k in 0..ops.len {
            let e = ops.roster[k];
            let u = &world.own[e.idx as usize];
            // ft/d3-anticipate: not the second front's units either.
            if e.op == OP_EMERGENCY || e.op == crate::operations::OP_FRONT || e.repair_until > frame || crate::production::class(u.ty).guard {
                continue;
            }
            // Not the main attack once launched (r1 took a gathering attack
            // apart on every alarm): only its units waiting at the rally.
            let op_idle = e.op == OP_POOL
                || e.op == OP_HOME
                || (e.op != OP_ATTACK && !ops.ops[e.op as usize].engaged())
                || (e.op == OP_ATTACK && ops.ops[OP_ATTACK as usize].squad.mode == M_IDLE);
            let close = dist2(u.cell, at) <= near * near || dist2(u.cell, world.home) <= world.home_radius * world.home_radius;
            if op_idle && close {
                ops.borrow(k);
            }
        }
        if self.level == THREATENED {
            return;
        }
        // Critical: raids come home.
        for k in 0..ops.len {
            if ops.roster[k].op == OP_HARASS {
                ops.borrow(k);
            }
        }
        // The main attack: back when in time and worth it, or trade.
        let attack = &ops.ops[OP_ATTACK as usize];
        if attack.owned_units == 0 {
            return;
        }
        let sq = attack.squad;
        let eta_home = if sq.centroid != 0 && world.home != 0 {
            world.travel_frames(dist(sq.centroid, world.home), sq.slowest)
        } else {
            0
        };
        let threat_eta = if self.threat_eta == i32::MAX { 0 } else { i64::from(self.threat_eta) };
        let in_time = eta_home <= threat_eta + i64::from(p.recall_slack);
        let home_loss = world.base_value * (self.threat * 100 / self.local_defense.max(1)).min(100) / 100;
        let worth = home_loss * 100 >= attack.expected_gain * i64::from(p.recall_loss_vs_gain_pct);
        let mut recall = in_time && worth;
        if self.level == EXISTENTIAL {
            let enemy_base = attack.expected_gain;
            let close = sq.mode == M_ENGAGE
                || (sq.goal != 0 && world.travel_frames(dist(sq.centroid, sq.goal), sq.slowest) <= i64::from(p.trade_eta));
            let cheaper = enemy_base * 100 <= world.base_value * i64::from(p.trade_base_pct);
            if close && cheaper && !in_time {
                if !self.trade {
                    self.trade = true;
                    self.trades += 1;
                    Line::new()
                        .text("SC: seat ")
                        .num(seat as i64)
                        .text(" frame ")
                        .num(i64::from(frame))
                        .text(" base trade: the army keeps attacking")
                        .kv("eta_home", eta_home)
                        .kv("gain", enemy_base)
                        .log();
                }
                recall = false;
            } else {
                recall = true;
            }
        }
        if recall {
            let mut n = 0;
            for k in 0..ops.len {
                if ops.roster[k].op == OP_ATTACK {
                    ops.borrow(k);
                    n += 1;
                }
            }
            if n > 0 {
                self.recalls += 1;
                Line::new()
                    .text("SC: seat ")
                    .num(seat as i64)
                    .text(" frame ")
                    .num(i64::from(frame))
                    .text(" recall main attack")
                    .kv("units", n)
                    .kv("eta_home", eta_home)
                    .kv("threat_eta", threat_eta)
                    .kv("home_loss", home_loss)
                    .kv("gain", ops.ops[OP_ATTACK as usize].expected_gain)
                    .log();
            }
        }
    }
}
