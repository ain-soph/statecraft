//! Crew rules of the posts (bunker.rs), SDK-free so the host tests check
//! them (`tests/host`).
//!
//! With the cloning vats (retail `NACLON`, also accepts `YACLON`) every initiate
//! trained comes with a free clone, so a crew
//! costs half:
//! - no vats: no reactor gets a crew reserved, trained or sent;
//! - vats up: every standing reactor is filled to its full crew;
//! - vats lost: nothing new is reserved or sent; the crew already bound
//!   (inside or on its way) stays, still never taken;
//! - the Soviet battle bunker (`NABNKR`) keeps its rule: its full crew
//!   always.
//! Whether to build the vats for this is the model's choice: the reactor
//! crew's power and cost with and without the vats are its features
//! (`reactor_value`, logged as a D1 choice by bunker.rs).

// The play build logs no D1 choice: `reactor_value` and the feature
// scaling are for the log build only.
#![cfg_attr(feature = "play", allow(dead_code))]

/// Post kinds (bunker.rs `TANK`, `BATTLE`, `REACTOR`, `DOG`).
pub const BATTLE: u8 = 1;
pub const REACTOR: u8 = 2;

/// SDK `Mission::Construction` and `Mission::Selling` (bunker.rs checks
/// they match).
pub const MISSION_CONSTRUCTION: i64 = 18;
pub const MISSION_SELLING: i64 = 19;

/// Whether our cloning vats work: one of them (`missions`: each standing
/// vats building's `Mission`, `None` when the read failed) is neither
/// building up nor being sold. None standing (destroyed, captured) or no
/// read: closed.
pub fn vats_open(missions: &[Option<i64>]) -> bool {
    missions.iter().any(|m| matches!(m, Some(m) if *m != MISSION_CONSTRUCTION && *m != MISSION_SELLING))
}

/// Whether a training ask (type `ask_ty`, operation `ask_op`) stays: while
/// the vats are closed, the posts' initiate asks (`crew_ty` for `post_op`,
/// the reactor crews) are dropped, so a stale ask is not trained after the
/// vats fell; every other ask (another operation's initiates, the battle
/// bunker's conscripts) stays.
pub fn ask_stays(ask_ty: i64, ask_op: u8, crew_ty: i64, post_op: u8, cloning: bool) -> bool {
    cloning || crew_ty == 0 || ask_ty != crew_ty || ask_op != post_op
}

/// Whether a new post of `kind` takes over a crew waiting for one (its
/// own fell), and whether production rebuilds one for such a crew: a
/// reactor crew only while the vats work (without them nobody is sent into
/// a reactor; the crew waits where it stood, still bound).
pub fn takes_waiting_crew(kind: u8, cloning: bool) -> bool {
    kind != REACTOR || cloning
}

/// Most reactor posts `reactor_merge` looks at.
pub const MERGE_MOST: usize = 32;

/// When the vats work: crews waiting for a reactor (theirs fell) move
/// into standing reactors with open places, before any new initiate is
/// asked for (a reactor built while the vats were closed got a post of its
/// own; filling it fresh would recruit twice and rebuild once more).
/// What still waits is then packed into as few waiting posts as it needs,
/// `cap` each (2 + 3 left waiting are one crew of 5, so one
/// reactor is rebuilt, not two; the emptied post is dropped by
/// [`reactor_post_dead`]).
/// `posts`: each reactor post as (standing, crew bound). Writes moves
/// (from waiting post, to standing or waiting post, members) to `out` and
/// returns how many; index order, so the same state gives the same moves.
pub fn reactor_merge(posts: &[(bool, usize)], cap: usize, cloning: bool, out: &mut [(usize, usize, usize)]) -> usize {
    if !cloning {
        return 0;
    }
    let n = posts.len().min(MERGE_MOST);
    let mut open = [0usize; MERGE_MOST];
    for (k, &(standing, crew)) in posts[..n].iter().enumerate() {
        open[k] = if standing { cap.saturating_sub(crew) } else { 0 };
    }
    let mut m = 0;
    // Members still waiting in each waiting post.
    let mut left = [0usize; MERGE_MOST];
    for (from, &(standing, crew)) in posts[..n].iter().enumerate() {
        left[from] = if standing { 0 } else { crew };
        for to in 0..n {
            if left[from] == 0 || m == out.len() {
                break;
            }
            let k = left[from].min(open[to]);
            if k > 0 {
                out[m] = (from, to, k);
                m += 1;
                open[to] -= k;
                left[from] -= k;
            }
        }
    }
    // The rest: later waiting posts top up earlier ones to `cap`.
    for to in 0..n {
        if posts[to].0 || left[to] == 0 {
            continue;
        }
        let mut from = n;
        while from > to + 1 && left[to] < cap && m < out.len() {
            from -= 1;
            let k = left[from].min(cap - left[to]);
            if k > 0 {
                out[m] = (from, to, k);
                m += 1;
                left[from] -= k;
                left[to] += k;
            }
        }
    }
    m
}

/// A reactor post with no reactor and nobody left waiting: dropped (its
/// slot back; it would recruit for no reactor once the vats work).
pub fn reactor_post_dead(standing: bool, crew: usize) -> bool {
    !standing && crew == 0
}

/// D1 feature scaling (`feat_logic::pack` reads `def` and `en` as
/// `lg(x / 8)`): a small count `n` is logged as `n * 8` (1, 2, 3 pack to
/// 1, 9, 13), a flag as [`FLAG`] (packs to 49; off packs to 0).
pub const FEAT_STEP: i64 = 8;
pub const FLAG: i64 = 64 * FEAT_STEP;
pub fn feat_count(n: i64) -> i64 {
    n.max(0) * FEAT_STEP
}
pub fn feat_flag(on: bool) -> i64 {
    if on { FLAG } else { 0 }
}

/// Crew a battle bunker or reactor post wants now: `cap` (its
/// `MaxNumberOccupants=`), except a reactor post that keeps the `have` it
/// holds and takes nobody new: without the cloning vats, or with no
/// reactor `standing` (its crew waits for a rebuild; topped up
/// only once a reactor stands for it).
pub fn crew_want(kind: u8, cap: usize, have: usize, cloning: bool, standing: bool) -> usize {
    if kind == REACTOR && (!cloning || !standing) { have.min(cap) } else { cap }
}

/// Initiates reserved for a reactor in the building queue (its full crew,
/// asked for at once): only with the cloning vats, and not while a crew
/// waits for a new reactor already.
pub fn queued_reserve(cap: usize, cloning: bool, crew_waiting: bool) -> usize {
    if cloning && !crew_waiting { cap } else { 0 }
}

/// Units to train for `missing` crew members of a post kind: with the
/// cloning vats an infantry unit comes with a free clone, so half of the
/// reactor crew (rounded up) is trained. A battle bunker's conscripts are
/// asked one for one (the vats clone them too, but that rule is unchanged).
pub fn trainings(kind: u8, missing: i32, cloning: bool) -> i32 {
    let m = missing.max(0);
    if kind == REACTOR && cloning { (m + 1) / 2 } else { m }
}

/// Power and cost of filling the standing reactors, with and without the
/// cloning vats (the model's features for building the vats).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReactorValue {
    /// Standing reactors and the crew places still open in them.
    pub reactors: i64,
    pub open: i64,
    /// Power the open places would add (`open * power_each`).
    pub power: i64,
    /// Initiates to train and their cost, with the vats and without.
    pub train_clone: i64,
    pub cost_clone: i64,
    pub train_plain: i64,
    pub cost_plain: i64,
    /// Cost per 100 power, with the vats and without (0 when no power).
    pub per100_clone: i64,
    pub per100_plain: i64,
}

/// `reactors` standing reactors of `cap` places each holding `crew`
/// members (bound or inside) in all; an initiate costs `cost` and adds
/// `power_each` power inside.
pub fn reactor_value(reactors: i64, crew: i64, cap: i64, cost: i64, power_each: i64) -> ReactorValue {
    let reactors = reactors.max(0);
    let open = (reactors * cap.max(0) - crew.max(0)).max(0);
    let power = open * power_each.max(0);
    let train_plain = i64::from(trainings(REACTOR, open as i32, false));
    let train_clone = i64::from(trainings(REACTOR, open as i32, true));
    let per100 = |c: i64| if power > 0 { c * 100 / power } else { 0 };
    let (cost_clone, cost_plain) = (train_clone * cost.max(0), train_plain * cost.max(0));
    ReactorValue { reactors, open, power, train_clone, cost_clone, train_plain, cost_plain, per100_clone: per100(cost_clone), per100_plain: per100(cost_plain) }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    const CAP: usize = 5;

    /// A small model of bunker.rs `fill` for the transitions: each post
    /// takes spare units up to `crew_want`, the rest is asked for
    /// (`trainings`); a reactor in the building queue reserves its crew.
    /// Returns the training asks per kind (battle, reactor).
    fn think(posts: &mut [(u8, usize)], spare: &mut [usize; 3], cloning: bool, queued_reactor: bool) -> (i32, i32) {
        let mut missing = [0i32; 3];
        let waiting = false;
        missing[REACTOR as usize] += queued_reserve(CAP, cloning, waiting) as i32 * i32::from(queued_reactor);
        for (kind, have) in posts.iter_mut() {
            let want = crew_want(*kind, CAP, *have, cloning, true);
            while *have < want && spare[*kind as usize] > 0 {
                spare[*kind as usize] -= 1;
                *have += 1;
            }
            missing[*kind as usize] += (want - *have) as i32;
        }
        (trainings(BATTLE, missing[1], cloning), trainings(REACTOR, missing[2], cloning))
    }

    #[test]
    fn no_vats_no_reactor_crew() {
        // Two reactors (one built before, one queued now), free initiates
        // standing by: nobody is reserved, trained or sent.
        let mut posts = [(REACTOR, 0), (REACTOR, 0)];
        let mut spare = [0, 0, 4];
        let asks = think(&mut posts, &mut spare, false, true);
        assert_eq!(asks, (0, 0));
        assert_eq!(posts, [(REACTOR, 0), (REACTOR, 0)]);
        assert_eq!(spare[2], 4);
        assert_eq!(crew_want(REACTOR, CAP, 0, false, true), 0);
        assert_eq!(queued_reserve(CAP, false, false), 0);
    }

    #[test]
    fn vats_fill_every_standing_reactor() {
        let mut posts = [(REACTOR, 0), (REACTOR, 0), (REACTOR, 0)];
        let mut spare = [0, 0, 0];
        // Vats up: 3 reactors x 5 = 15 places, 8 trained (+ 7 clones);
        // a queued fourth reserves 5 more: 20 places, 10 trained.
        assert_eq!(think(&mut posts.clone(), &mut spare.clone(), true, false), (0, 8));
        assert_eq!(think(&mut posts.clone(), &mut spare.clone(), true, true), (0, 10));
        // The trained initiates and their clones arrive: every reactor full.
        spare[2] = 15;
        let asks = think(&mut posts, &mut spare, true, false);
        assert_eq!(asks, (0, 0));
        assert!(posts.iter().all(|p| p.1 == CAP));
    }

    #[test]
    fn vats_lost_keeps_crew_sends_no_more() {
        // One reactor full, one with 2 of 5 when the vats fall.
        let mut posts: Vec<(u8, usize)> = std::vec![(REACTOR, 5), (REACTOR, 2), (REACTOR, 0)];
        let mut spare = [0, 0, 3];
        let asks = think(&mut posts, &mut spare, false, true);
        assert_eq!(asks, (0, 0), "no new reservation or training");
        assert_eq!(posts, std::vec![(REACTOR, 5), (REACTOR, 2), (REACTOR, 0)], "the crews stay, nobody new is sent");
        assert_eq!(spare[2], 3);
        // Vats rebuilt: back to topping up.
        let asks = think(&mut posts, &mut spare, true, false);
        assert_eq!(posts, std::vec![(REACTOR, 5), (REACTOR, 5), (REACTOR, 0)]);
        assert_eq!(asks, (0, 3), "5 places open, 3 trained with the vats");
    }

    #[test]
    fn battle_bunker_unchanged() {
        for cloning in [false, true] {
            let mut posts = [(BATTLE, 0), (BATTLE, 3)];
            let mut spare = [0, 1, 0];
            let asks = think(&mut posts, &mut spare, cloning, false);
            assert_eq!(asks, (6, 0), "conscripts asked one for one, cloning={cloning}");
            assert_eq!(posts, [(BATTLE, 1), (BATTLE, 3)]);
            assert_eq!(crew_want(BATTLE, CAP, 2, cloning, true), CAP);
            assert_eq!(crew_want(BATTLE, CAP, 2, cloning, false), CAP);
            assert_eq!(trainings(BATTLE, 7, cloning), 7);
        }
    }

    #[test]
    fn full_sequence() {
        // none -> vats up -> vats lost -> (battle bunker alongside throughout)
        let mut posts = [(REACTOR, 0), (REACTOR, 0), (BATTLE, 0)];
        let mut spare = [0, 5, 0];
        assert_eq!(think(&mut posts, &mut spare, false, false), (0, 0));
        assert_eq!(posts, [(REACTOR, 0), (REACTOR, 0), (BATTLE, 5)]);
        spare[2] = 6;
        assert_eq!(think(&mut posts, &mut spare, true, false), (0, 2));
        assert_eq!(posts, [(REACTOR, 5), (REACTOR, 1), (BATTLE, 5)]);
        spare[2] = 2;
        assert_eq!(think(&mut posts, &mut spare, false, false), (0, 0));
        assert_eq!(posts, [(REACTOR, 5), (REACTOR, 1), (BATTLE, 5)]);
        assert_eq!(spare[2], 2);
    }

    #[test]
    fn trainings_round_up() {
        assert_eq!(trainings(REACTOR, 5, true), 3);
        assert_eq!(trainings(REACTOR, 4, true), 2);
        assert_eq!(trainings(REACTOR, 1, true), 1);
        assert_eq!(trainings(REACTOR, 0, true), 0);
        assert_eq!(trainings(REACTOR, -3, true), 0);
        assert_eq!(trainings(REACTOR, 5, false), 5);
    }

    const VATS_GUARD: i64 = 5;

    #[test]
    fn vats_gate_follows_the_building() {
        // None built yet.
        assert!(!vats_open(&[]));
        // Building up (placed, still in Construction): closed.
        assert!(!vats_open(&[Some(MISSION_CONSTRUCTION)]));
        // Built (Guard): open.
        assert!(vats_open(&[Some(VATS_GUARD)]));
        // Being sold: closed.
        assert!(!vats_open(&[Some(MISSION_SELLING)]));
        // Destroyed or captured: gone from our buildings, closed.
        assert!(!vats_open(&[]));
        // A read that failed: closed.
        assert!(!vats_open(&[None]));
        // A second vats working while another builds up or is sold: open.
        assert!(vats_open(&[Some(MISSION_CONSTRUCTION), Some(VATS_GUARD)]));
        assert!(vats_open(&[Some(MISSION_SELLING), None, Some(VATS_GUARD)]));
    }

    #[test]
    fn lost_vats_drop_pending_crew_asks() {
        const INIT: i64 = 77;
        const E2: i64 = 78;
        const POST: u8 = 10;
        const ARMY: u8 = 0;
        // Pending asks when the vats fall: the reactor crew's initiates
        // (unconsumed, still within their 900 frames), the army's
        // initiates, the battle bunker's conscripts.
        let asks = [(INIT, POST, 3), (INIT, ARMY, 2), (E2, POST, 5)];
        let mut posts = [(REACTOR, 5), (REACTOR, 2)];
        let mut spare = [0, 0, 1];
        let kept: Vec<_> = asks.iter().filter(|a| ask_stays(a.0, a.1, INIT, POST, false)).copied().collect();
        assert_eq!(kept, std::vec![(INIT, ARMY, 2), (E2, POST, 5)]);
        // Nothing new is asked either, and the crews stay.
        assert_eq!(think(&mut posts, &mut spare, false, true), (0, 0));
        assert_eq!(posts, [(REACTOR, 5), (REACTOR, 2)]);
        // With the vats every ask stays.
        assert!(asks.iter().all(|a| ask_stays(a.0, a.1, INIT, POST, true)));
    }

    #[test]
    fn waiting_reactor_crew_waits_without_vats() {
        assert!(!takes_waiting_crew(REACTOR, false));
        assert!(takes_waiting_crew(REACTOR, true));
        assert!(takes_waiting_crew(BATTLE, false));
        assert!(takes_waiting_crew(BATTLE, true));
    }

    /// The bunker.rs reconcile on a model: reactor posts (standing, crew);
    /// moves applied, dead posts dropped (swap-remove, from the end).
    fn reconcile(posts: &mut Vec<(bool, usize)>, cloning: bool) {
        let mut out = [(0, 0, 0); 16];
        let m = reactor_merge(posts, CAP, cloning, &mut out);
        for &(from, to, k) in &out[..m] {
            posts[from].1 -= k;
            posts[to].1 += k;
        }
        for k in (0..posts.len()).rev() {
            if reactor_post_dead(posts[k].0, posts[k].1) {
                posts.swap_remove(k);
            }
        }
    }

    /// Recruits a post list asks for (`think` on the standing and waiting
    /// reactor posts, no spare units).
    fn recruits(posts: &[(bool, usize)], cloning: bool) -> usize {
        posts.iter().map(|&(standing, have)| crew_want(REACTOR, CAP, have, cloning, standing) - have).sum()
    }

    /// Reactors bunker.rs rebuilds for the waiting crews: `reactor_wanted`
    /// asks one while a crew waits; a reactor built takes one waiting post
    /// (`sync_posts`). Counts the rebuilds until nobody waits.
    fn rebuilds(posts: &mut Vec<(bool, usize)>, cloning: bool) -> usize {
        let mut built = 0;
        while takes_waiting_crew(REACTOR, cloning) && posts.iter().any(|p| !p.0 && p.1 > 0) {
            let k = posts.iter().position(|p| !p.0).unwrap();
            posts[k].0 = true;
            built += 1;
            reconcile(posts, cloning);
            assert!(built <= 20);
        }
        built
    }

    #[test]
    fn vats_back_merge_waiting_crew_into_new_reactor() {
        // 1. Vats up, reactor A full.
        let mut posts = std::vec![(true, 5)];
        reconcile(&mut posts, true);
        assert_eq!(posts, std::vec![(true, 5)]);
        // 2. Vats fall, then A falls: its crew waits (no rebuild: closed).
        posts[0].0 = false;
        reconcile(&mut posts, false);
        assert_eq!(posts, std::vec![(false, 5)]);
        assert!(!takes_waiting_crew(REACTOR, false));
        assert_eq!(recruits(&posts, false), 0);
        // 3. A reactor B is built while closed: a post of its own, empty.
        posts.push((true, 0));
        reconcile(&mut posts, false);
        assert_eq!(posts, std::vec![(false, 5), (true, 0)]);
        assert_eq!(recruits(&posts, false), 0);
        // 4. Vats back: the waiting crew moves into B, the old post goes;
        // nothing is recruited and nobody is left waiting (no rebuild).
        reconcile(&mut posts, true);
        assert_eq!(posts, std::vec![(true, 5)]);
        assert_eq!(recruits(&posts, true), 0);
        assert!(!posts.iter().any(|p| !p.0 && p.1 > 0));
    }

    #[test]
    fn merge_splits_and_keeps_the_rest_waiting() {
        // Two waiting crews (5 and 3), one standing reactor with 2 in.
        let mut posts = std::vec![(false, 5), (true, 2), (false, 3)];
        reconcile(&mut posts, true);
        // 3 places filled from the first crew; the 2 + 3 still waiting
        // are one crew of 5, the emptied post dropped.
        assert_eq!(posts, std::vec![(false, 5), (true, 5)]);
        // Closed: nothing moves.
        let mut closed = std::vec![(false, 5), (true, 0)];
        reconcile(&mut closed, false);
        assert_eq!(closed, std::vec![(false, 5), (true, 0)]);
    }

    #[test]
    fn partial_merge_rebuilds_once_recruits_none() {
        // Waiting crews of 5 and 3, a standing reactor with 2
        // in. After the merge the 2 + 3 left are one waiting crew: no
        // initiate is asked for (`fill`), one reactor is rebuilt
        // (`reactor_wanted`), and it ends full.
        let mut posts = std::vec![(false, 5), (true, 2), (false, 3)];
        reconcile(&mut posts, true);
        assert_eq!(posts.iter().filter(|p| !p.0).count(), 1);
        assert_eq!(posts.iter().map(|p| p.1).sum::<usize>(), 10);
        assert_eq!(recruits(&posts, true), 0);
        let rel = posts.iter().map(|&(s, have)| trainings(REACTOR, (crew_want(REACTOR, CAP, have, true, s) - have) as i32, true)).sum::<i32>();
        assert_eq!(rel, 0, "no training asked");
        assert_eq!(rebuilds(&mut posts, true), 1);
        assert_eq!(posts, std::vec![(true, 5), (true, 5)]);
        assert_eq!(recruits(&posts, true), 0);
        // Other orders give the same: the waiting posts first or last.
        for start in [std::vec![(false, 3), (false, 5), (true, 2)], std::vec![(true, 2), (false, 3), (false, 5)]] {
            let mut posts = start;
            reconcile(&mut posts, true);
            assert_eq!(recruits(&posts, true), 0);
            assert_eq!(rebuilds(&mut posts, true), 1, "{posts:?}");
            assert_eq!(posts.iter().filter(|p| p.0).count(), 2);
            assert!(posts.iter().all(|p| p.1 == CAP));
        }
        // Remainders that are not a full crew: 7 waiting are 5 + 2 (two
        // rebuilds), and the 2 are topped up only once their reactor
        // stands.
        let mut posts = std::vec![(false, 4), (false, 3)];
        reconcile(&mut posts, true);
        assert_eq!(posts, std::vec![(false, 5), (false, 2)]);
        assert_eq!(recruits(&posts, true), 0);
        assert_eq!(rebuilds(&mut posts, true), 2);
        assert_eq!(recruits(&posts, true), 3);
        // Closed: nothing moves, packs or is asked for.
        let mut posts = std::vec![(false, 2), (false, 3)];
        reconcile(&mut posts, false);
        assert_eq!(posts, std::vec![(false, 2), (false, 3)]);
        assert_eq!(rebuilds(&mut posts, false), 0);
        assert_eq!(recruits(&posts, false), 0);
    }

    #[test]
    fn waiting_reactor_post_takes_nobody_until_built() {
        assert_eq!(crew_want(REACTOR, CAP, 2, true, false), 2);
        assert_eq!(crew_want(REACTOR, CAP, 2, true, true), CAP);
        assert_eq!(crew_want(REACTOR, CAP, 2, false, true), 2);
    }

    #[test]
    fn dead_reactor_posts_are_freed() {
        // A waiting crew that died, over and over (reactors falling and
        // built again): no post piles up toward MAX_POSTS (20).
        let mut posts: Vec<(bool, usize)> = Vec::new();
        for _ in 0..50 {
            posts.push((true, 0));
            reconcile(&mut posts, true);
            let last = posts.len() - 1;
            posts[last].1 = 5;
            posts[last].0 = false; // the reactor falls
            posts[last].1 = 0; // its crew dies
            reconcile(&mut posts, true);
        }
        assert!(posts.is_empty(), "{posts:?}");
        // And an empty waiting post asks for nobody (it is gone).
        assert!(reactor_post_dead(false, 0));
        assert!(!reactor_post_dead(false, 1));
        assert!(!reactor_post_dead(true, 0));
    }

    #[test]
    fn packed_features_tell_the_values_apart() {
        use crate::feat_logic::{Vals, pack, CAND_LEN};
        let row = |def: i64, en: i64| {
            let v = Vals { fam: 0, act: 0, n: 5, val: 500, bud: 600, pri: 120, eta: None, def: def as u32, en: en as u32, rule: 0, ps: 500, lo: 0 };
            let mut out = [0i8; CAND_LEN];
            pack(&v, &[0; crate::feat_logic::CTX_LEN], &mut out);
            (out[6], out[7])
        };
        let (_, en_off) = row(feat_count(1), feat_flag(false));
        let (_, en_on) = row(feat_count(1), feat_flag(true));
        assert_eq!(en_off, 0);
        assert!(en_on > 0, "en=1 packs to {en_on}");
        let defs: Vec<i8> = (0..=4).map(|n| row(feat_count(n), 0).0).collect();
        assert_eq!(defs[0], 0);
        for w in defs.windows(2) {
            assert!(w[0] < w[1], "def packs distinct and rising: {defs:?}");
        }
        // The raw counts (the old log) packed to 0: the bug fixed.
        assert_eq!(row(3, 1), (0, 0));
    }

    #[test]
    fn value_features() {
        // 2 reactors, 3 members in: 7 open, +700 power; INIT 200.
        let v = reactor_value(2, 3, 5, 200, 100);
        assert_eq!(v, ReactorValue { reactors: 2, open: 7, power: 700, train_clone: 4, cost_clone: 800, train_plain: 7, cost_plain: 1400, per100_clone: 114, per100_plain: 200 });
        // One full reactor: nothing open.
        let v = reactor_value(1, 5, 5, 200, 100);
        assert_eq!((v.open, v.power, v.cost_clone, v.per100_clone), (0, 0, 0, 0));
        // No reactor.
        assert_eq!(reactor_value(0, 0, 5, 200, 100).open, 0);
        // A full reactor of 5: 3 trained with the vats, 5 without.
        let v = reactor_value(1, 0, 5, 200, 100);
        assert_eq!((v.train_clone, v.cost_clone, v.train_plain, v.cost_plain), (3, 600, 5, 1000));
    }
}
