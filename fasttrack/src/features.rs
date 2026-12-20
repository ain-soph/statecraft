//! FASTTRACK D6: the decision candidates and the model's input features,
//! one definition shared by the decision log (D1 `cd`/`cx`, engage_log.rs)
//! and the model scoring layer (model.rs). A candidate is a [`Row`]: the
//! `cx` fields (act, n, val, bud, pri, eta, def, en) plus the `cd` rule
//! fields (fam, the rule's net score, ps, lo). The log writes a row's
//! fields as they are; the model reads [`pack`] of the same row, so the
//! training samples (built from the log) and the inference requests carry
//! the same numbers. The Python twin is `eval/features.py` in the
//! statecraft repo: keep [`pack`], [`CAND_LEN`], [`CAND_FEATURES`] and its
//! `pack` in step (both test the same golden row).
//!
//! Decision points: the strategy think (one row per operation family in
//! play, [`think_cands`], [`think_row`]) and the fight rule (the `hold`
//! row, [`fight_eval`]; `retr` is its negative). Production decisions
//! (L2, ft/d1-log) will add their own rows and a model of their own.

use crate::botlog::{Act, Fam};
use crate::feat_logic::{self, Vals};
pub use crate::feat_logic::{CAND_LEN, CAND_VERSION, CTX_LEN, ODDS_MAX, lanchester_losses, win_pm};
use crate::operations::{
    OP_AIR, OP_ATTACK, OP_EMERGENCY, OP_HARASS, OP_HOME, OP_IVAN, OP_NAVAL, OP_POST, OP_PUSH, OP_RESERVE, OP_SNIPER,
    OP_STEAL, OPS, Ops,
};
use crate::params::p;
use crate::perception::WorldView;
use crate::squad::logic::P_IDLE;
use crate::strategy::Strategy;
use crate::tactics::{M_ENGAGE, M_IDLE, Rule, Squad};
use crate::util::{dist, dist2, lanchester_pct};

/// Tactic family of operation slot `o` (the `cd`/`oo` `fam` word).
pub fn fam(o: usize) -> Fam {
    match o as u8 {
        OP_HOME => Fam::Defend,
        OP_ATTACK => Fam::Main,
        OP_HARASS => Fam::Harass,
        OP_EMERGENCY => Fam::Emerg,
        OP_RESERVE => Fam::Reserve,
        OP_SNIPER => Fam::Sniper,
        OP_PUSH => Fam::Push,
        OP_AIR => Fam::Air,
        OP_POST => Fam::Bunker,
        OP_IVAN => Fam::Ivan,
        OP_STEAL => Fam::Steal,
        OP_NAVAL => Fam::Naval,
        crate::operations::OP_CREW => Fam::Crew,
        // ft/k-crew's repair IFVs: the schema (statecraft 5039b66) has no
        // `mend` word yet; logged as `crew` until it gets one.
        crate::operations::OP_MEND => Fam::Crew,
        // ft/d3-anticipate: the second front fights as the home guard.
        crate::operations::OP_FRONT => Fam::Defend,
        // ft/y-aa: the mobile anti-air (stations, escort, interception).
        crate::operations::OP_AA => Fam::Defend,
        // ft/j-place J-09: the escorted forward yard for Grand Cannons
        // (round 4 logged it as `siege`: the bot's vocabulary had no `site`
        // word before statecraft c35c5bc).
        crate::operations::OP_FWDBASE => Fam::Site,
        // No other slot runs an operation (OP_POOL holds the idle units).
        _ => Fam::Naval,
    }
}

pub fn lane(s: usize, o: usize) -> Option<&'static crate::squad::push::State> {
    let q = crate::squad::seat(s);
    match o as u8 {
        OP_PUSH => Some(&q.push),
        OP_NAVAL => Some(&q.naval),
        _ => None,
    }
}

pub fn is_active(s: usize, o: usize, ops: &Ops) -> bool {
    let op = &ops.ops[o];
    match o as u8 {
        OP_SNIPER => op.launched && op.squad.mode == M_ENGAGE,
        OP_PUSH | OP_NAVAL => lane(s, o).is_some_and(|l| l.mode != P_IDLE),
        OP_AIR => crate::squad::air::state(s).is_some_and(|a| a.active()),
        _ => op.squad.mode != M_IDLE,
    }
}

pub fn n16(v: i64) -> u16 {
    v.clamp(0, i64::from(u16::MAX)) as u16
}

pub fn u32c(v: i64) -> u32 {
    v.clamp(0, i64::from(u32::MAX)) as u32
}

pub fn i32c(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// One candidate of a think: slot, target, force, eta, the enemy near the
/// target, running.
#[derive(Clone, Copy)]
pub struct Cand {
    pub o: u8,
    pub goal: i64,
    pub n: i32,
    pub val: i64,
    pub eta: Option<u16>,
    pub en: i64,
    pub def: i64,
    #[cfg_attr(feature = "play", allow(dead_code))]
    pub sel: bool,
}

pub const CAND0: Cand = Cand { o: 0, goal: 0, n: 0, val: 0, eta: None, en: 0, def: 0, sel: false };

/// A think's candidates with their rule scores, ranked, and the enemy
/// totals the summary (`ft op=0` `ge`) uses.
pub struct ThinkCands {
    pub k: usize,
    pub c: [Cand; OPS],
    /// Lanchester odds at the target (0 without one), at most `ODDS_MAX`.
    pub odds: [i64; OPS],
    /// The rule's net score: the odds less the main attack's launch need
    /// or 100.
    pub net: [i64; OPS],
    /// Candidate indices by net score, best first.
    pub order: [u8; OPS],
    /// Enemy armed non-harvester units, harvesters, air value, static
    /// defence cost.
    pub e_armyn: i64,
    pub e_harv: i64,
    pub e_air: i64,
    pub e_def: i64,
}

/// The candidates of seat `s`'s think: one per operation slot with units,
/// a budget or a sortie out (D1).
pub fn think_cands(s: usize, strat: &Strategy, world: &WorldView, ops: &Ops) -> ThinkCands {
    let p = p();
    let mut t = ThinkCands {
        k: 0,
        c: [CAND0; OPS],
        odds: [0; OPS],
        net: [0; OPS],
        order: [0; OPS],
        e_armyn: 0,
        e_harv: 0,
        e_air: 0,
        e_def: 0,
    };
    let c = &mut t.c;
    let mut k = 0;
    for o in 1..OPS {
        let op = &ops.ops[o];
        let running = is_active(s, o, ops) || op.launched;
        if op.owned_units == 0 && op.budget == 0 && !running {
            continue;
        }
        let sq = &op.squad;
        let goal = match lane(s, o) {
            Some(l) => l.objective,
            None if o as u8 == OP_SNIPER => 0,
            None => sq.goal,
        };
        let from = if sq.centroid != 0 { sq.centroid } else { world.home };
        let eta = (goal != 0 && from != 0).then(|| n16(world.travel_frames(dist(from, goal), sq.slowest.max(1))));
        c[k] = Cand { o: o as u8, goal, n: op.owned_units, val: op.owned, eta, sel: running, ..CAND0 };
        k += 1;
    }
    // One pass over the enemy: near each target (as `enemy_value_near`),
    // and the enemy totals.
    let r2 = i64::from(p.fight_radius) * i64::from(p.fight_radius);
    for u in world.enemy_units() {
        if u.harvester {
            t.e_harv += 1;
        }
        if !u.armed {
            continue;
        }
        if !u.harvester {
            t.e_armyn += 1;
        }
        if u.air {
            t.e_air += i64::from(u.value);
        }
        for x in &mut c[..k] {
            if x.goal != 0 && dist2(u.cell, x.goal) <= r2 {
                x.en += i64::from(u.value);
            }
        }
    }
    for b in world.enemy_buildings() {
        if !b.defense {
            continue;
        }
        t.e_def += i64::from(b.cost);
        let fire = i64::from(world.enemies[b.owner as usize].fire_pct);
        let w = i64::from(b.cost) * i64::from(b.hp) / 100 * fire / 100 * i64::from(p.defense_weight_pct) / 100;
        for x in &mut c[..k] {
            if x.goal != 0 && dist2(b.cell, x.goal) <= r2 {
                x.def += w;
            }
        }
    }
    // The main attack's launch need (main_attack::plan).
    let (_, _, d_ratio, _) = strat.doctrine();
    let need = i64::from(p.attack_ratio_pct) * i64::from(d_ratio) / 100 * 100 / i64::from(strat.aggression.max(1));
    for j in 0..k {
        let x = &c[j];
        // No target: nothing to win (0). Odds capped at ODDS_MAX.
        t.odds[j] = if x.goal == 0 { 0 } else { lanchester_pct(x.val, x.en + x.def).min(ODDS_MAX) };
        t.net[j] = t.odds[j] - if x.o == OP_ATTACK { need } else { 100 };
    }
    for (j, v) in t.order[..k].iter_mut().enumerate() {
        *v = j as u8;
    }
    let net = t.net;
    t.order[..k].sort_unstable_by_key(|&j| (core::cmp::Reverse(net[usize::from(j)]), j));
    t.k = k;
    t
}

/// A candidate as the log writes it and the model reads it: the `cx`
/// fields and the `cd` rule fields (`rule` is `cd net` less `cd adj`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub fam: Fam,
    pub act: Act,
    pub n: u16,
    pub val: u32,
    pub bud: u32,
    pub pri: i32,
    pub eta: Option<u16>,
    pub def: u32,
    pub en: u32,
    pub rule: i32,
    pub ps: u16,
    pub lo: u32,
}

/// Candidate `j` of a think.
pub fn think_row(t: &ThinkCands, j: usize, ops: &Ops) -> Row {
    let x = &t.c[j];
    let op = &ops.ops[usize::from(x.o)];
    let (lo, _) = lanchester_losses(x.val, x.en + x.def);
    Row {
        fam: fam(usize::from(x.o)),
        act: Act::Go,
        n: n16(i64::from(x.n)),
        val: u32c(x.val),
        bud: u32c(op.budget),
        pri: op.priority,
        eta: x.eta,
        def: u32c(x.def),
        en: u32c(x.en),
        rule: i32c(t.net[j]),
        ps: win_pm(t.odds[j]),
        lo: u32c(x.val * i64::from(lo) / 1000),
    }
}

/// The fight rule of one squad (`tactics::fight`): its margin (the odds,
/// at most `ODDS_MAX`, less the commit/retreat threshold; retreat below 0)
/// and the `hold` candidate.
#[derive(Clone, Copy)]
pub struct FightEval {
    pub forced: Option<bool>,
    pub margin: i64,
    pub hold: Row,
}

/// Slot `o`'s squad `sq` against `units` and `defenses` around it.
#[allow(clippy::too_many_arguments)]
pub fn fight_eval(sq: &Squad, rule: &Rule, units: i64, defenses: i64, committed: bool, o: usize, budget: i64, priority: i32) -> FightEval {
    let thr = if committed { rule.rout_pct } else { rule.rout_pct.max(rule.retreat_pct) };
    let margin = sq.ratio.min(ODDS_MAX) - thr;
    let (lo, _) = lanchester_losses(rule.ours, units + defenses);
    FightEval {
        margin,
        forced: crate::breaker::forced_retreat(sq.ratio, rule.rout_pct, committed),
        hold: Row {
            fam: fam(o),
            act: Act::Hold,
            n: n16(i64::from(sq.count)),
            val: u32c(rule.ours),
            bud: u32c(budget),
            pri: priority,
            eta: None,
            def: u32c(defenses),
            en: u32c(units),
            rule: i32c(margin),
            ps: win_pm(sq.ratio),
            lo: u32c(rule.ours * i64::from(lo) / 1000),
        },
    }
}

/// The seat and slot whose squad `sq` is, and the slot's budget and
/// priority (addresses only: the caller holds `sq`).
pub fn locate(sq: *const Squad) -> Option<(usize, usize, i64, i32)> {
    // SAFETY: single-threaded; raw places only, no reference into the
    // seats is made while the caller's `&mut Squad` lives, and the reads
    // are of other fields than the squad.
    unsafe {
        let all = &raw const crate::SEATS;
        for s in 0..(*all).len.min((*all).list.len()) {
            for o in 1..OPS {
                if core::ptr::eq(sq, &raw const (*all).list[s].ops.ops[o].squad) {
                    let op = &raw const (*all).list[s].ops.ops[o];
                    return Some((s, o, (*op).budget, (*op).priority));
                }
            }
        }
    }
    None
}

impl Row {
    /// The row's numbers, as `feat_logic::pack` reads them.
    pub fn vals(&self) -> Vals {
        Vals {
            fam: self.fam as u8,
            act: self.act as u8,
            n: self.n,
            val: self.val,
            bud: self.bud,
            pri: self.pri,
            eta: self.eta,
            def: self.def,
            en: self.en,
            rule: self.rule,
            ps: self.ps,
            lo: self.lo,
        }
    }
}

/// `row` with the global context `ctx` as a model's input (feat_logic.rs
/// `pack`).
pub fn pack(row: &Row, ctx: &[i64; CTX_LEN], out: &mut [i8; CAND_LEN]) {
    feat_logic::pack(&row.vals(), ctx, out);
}
