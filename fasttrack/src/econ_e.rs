//! ft/e-macro (FASTTRACK lane E, weakness 2 of watch-v0): money into army.
//!
//! watch-v0 A (vs Brutal, XMP08T2): by frame 17k the bot had spent 37k,
//! about 7k of it on army units; defenses 7.5k, other buildings (depot,
//! naval yard, radar) ~3k, economy the rest. One war factory all game
//! (the second came only from money banked with the factory busy, which
//! never happened at that income), four Rhinos built in 58k frames.
//!
//! Rules (SDK-free, host-testable):
//! - `govern`: after the opening, a building that is neither economy nor
//!   production (power, refinery, war factory, barracks, the first radar)
//!   and every defense wait while their spending runs past
//!   `other_vs_army_pct` of what went into army units plus
//!   `other_allow` credits, unless the base is in danger (defenses) - the
//!   army's bids then get the money;
//! - `war_factories_target`: a second war factory once income can keep two
//!   busy (`wf2_income` a minute, from `wf2_frame`), a third at
//!   `wf3_income`.

use crate::econ::{B_BARRACKS, B_POWER, B_RADAR, B_REFINERY, B_WARFACTORY, K_BUILDING, K_DEFENSE};

#[derive(Clone, Copy)]
pub struct EState {
    /// Credits granted to army units (not harvesters or MCVs) and to
    /// "other" buildings and defenses (see `is_other`).
    pub spent_army: i64,
    pub spent_other: i64,
    /// Thinks a bid was held back by `govern`, and war factories added by
    /// `war_factories_target`.
    pub held: i32,
    pub wf_wanted: i32,
    /// Expansions started early (`expand_early`).
    pub early_expands: i32,
    /// Vehicle picks restricted to tanks (`tank_short`).
    pub tank_picks: i32,
    /// The strategy's TURTLE posture (`strike.rs`), copied each think.
    pub turtle: bool,
    pub labs_turtle: i32,
}

impl EState {
    pub const EMPTY: Self = Self { spent_army: 0, spent_other: 0, held: 0, wf_wanted: 0, early_expands: 0, tank_picks: 0, turtle: false, labs_turtle: 0 };
}

/// Whether a building of `role` counts as "other" (not economy or
/// production). The first radar is part of the opening (tech for the
/// army's units).
pub fn is_other(kind: u8, role: u8, have_radar: i32) -> bool {
    if kind == K_DEFENSE {
        return true;
    }
    kind == K_BUILDING && !matches!(role, B_POWER | B_REFINERY | B_WARFACTORY | B_BARRACKS) && !(role == B_RADAR && have_radar == 0)
}

/// Notes a granted bid.
pub fn note(e: &mut EState, kind: u8, role: u8, support: bool, have_radar: i32, cost: i64) {
    if kind == K_BUILDING || kind == K_DEFENSE {
        if is_other(kind, role, have_radar) {
            e.spent_other += cost;
        }
    } else if !support {
        e.spent_army += cost;
    }
}

/// Whether "other" spending is over its share of army spending now.
pub fn over(e: &EState, other_vs_army_pct: i64, other_allow: i64) -> bool {
    e.spent_other > e.spent_army * other_vs_army_pct / 100 + other_allow
}

/// Whether a bid of `kind`/`role` waits this think (`danger`: the base is
/// threatened: defenses go ahead).
pub fn held(e: &EState, kind: u8, role: u8, have_radar: i32, danger: bool, other_vs_army_pct: i64, other_allow: i64) -> bool {
    if !is_other(kind, role, have_radar) || !over(e, other_vs_army_pct, other_allow) {
        return false;
    }
    !(danger && kind == K_DEFENSE)
}

/// `expand_why` of an early expansion (`econ::expand_reason` uses 1-4).
pub const WHY_EARLY: u8 = 5;

/// An early expansion is due: one yard standing, within the window.
pub fn expand_early(frame: i32, yards: i32, from: i32, until: i32) -> bool {
    yards == 1 && frame >= from && frame < until
}

/// Tanks are short: under `share_pct` of the army's value, and our AA
/// covers at least half the enemy air that can reach the base.
pub fn tank_short(tanks: i64, army: i64, share_pct: i64, own_aa: i64, air_reach: i64) -> bool {
    tanks * 100 < army * share_pct && own_aa * 2 >= air_reach
}

/// A field at `c` is on our side: its distance from `home` at most
/// `pct` of its distance from the enemy base `enemy` ((x, y) cells).
pub fn our_side(home: (i64, i64), enemy: (i64, i64), c: (i64, i64), pct: i64) -> bool {
    let d2 = |a: (i64, i64), b: (i64, i64)| (a.0 - b.0) * (a.0 - b.0) + (a.1 - b.1) * (a.1 - b.1);
    d2(c, home) * 10000 <= d2(c, enemy) * pct * pct
}

/// War factories wanted for the income (credits a minute).
pub fn war_factories_target(income: i64, frame: i32, wf2_frame: i32, wf2_income: i64, wf3_income: i64, most: i32) -> i32 {
    let mut n = 1;
    if frame >= wf2_frame && income >= wf2_income {
        n += 1;
        if income >= wf3_income {
            n += 1;
        }
    }
    n.min(most.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::econ::{B_DEFENSE, B_DEPOT, K_VEHICLE};

    #[test]
    fn other_waits_for_the_army() {
        let mut e = EState::EMPTY;
        note(&mut e, K_DEFENSE, B_DEFENSE, false, 1, 3000);
        assert!(held(&e, K_BUILDING, B_DEPOT, 1, false, 35, 2000));
        assert!(!held(&e, K_DEFENSE, B_DEFENSE, 1, true, 35, 2000));
        assert!(!held(&e, K_BUILDING, B_REFINERY, 1, false, 35, 2000));
        assert!(!held(&e, K_BUILDING, B_RADAR, 0, false, 35, 2000));
        note(&mut e, K_VEHICLE, 0, false, 1, 4000);
        assert!(!held(&e, K_BUILDING, B_DEPOT, 1, false, 35, 2000));
        note(&mut e, K_VEHICLE, 0, true, 1, 40000);
        assert_eq!(e.spent_army, 4000);
    }

    #[test]
    fn factories_follow_income() {
        assert_eq!(war_factories_target(2000, 5000, 7000, 1700, 3200, 4), 1);
        assert_eq!(war_factories_target(2000, 8000, 7000, 1700, 3200, 4), 2);
        assert_eq!(war_factories_target(3500, 8000, 7000, 1700, 3200, 4), 3);
        assert_eq!(war_factories_target(3500, 8000, 7000, 1700, 3200, 2), 2);
    }
}
