//! Crew rules of the posts (bunker.rs), SDK-free so the host tests check
//! them (`tests/host`).
//!
//! With the cloning vats (retail `NACLON`, also accepts `YACLON`) every initiate
//! trained comes with a free clone, so a crew
//! costs half. The vats decide only whether initiates are trained for the
//! reactors.
//! - no vats: no initiate is reserved or trained for a reactor
//!   ([`dedicated`], [`queued_reserve`]); idle initiates already on the
//!   field (free for the claim rule) are still sent into standing reactors
//!   with open places ([`crew_want`]);
//! - vats up: besides those, every standing reactor's open places are
//!   asked for (half trained: each comes with a clone);
//! - vats lost: no new ask, the unconsumed ones dropped ([`ask_stays`]);
//!   the crew already bound stays, and idle initiates still fill open
//!   places;
//! - a crew waiting for a reactor (theirs fell) is always taken over by
//!   the next reactor and merged ([`reactor_merge`]): it is units we have,
//!   nobody trained;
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

/// Squad modes (`logic::M_ADVANCE`, `M_ENGAGE`, `M_RETREAT`; bunker.rs
/// checks they match): out, in a fight, or falling back from one.
pub const MODE_ADVANCE: u8 = 2;
pub const MODE_ENGAGE: u8 = 3;
pub const MODE_RETREAT: u8 = 4;

/// Whether a reactor post may claim a unit: only an idle initiate.
/// Its operation lends it (`free`,
/// `claim::free`: pool, home guard, reserve, an attack not out) and that
/// operation's squad (`mode`) is not on its way, fighting or falling
/// back. `claim::free` lends the home guard even in a fight (the battle
/// bunker's rule, unchanged); a reactor does not pull initiates out of a
/// home defence that is fighting.
pub fn reactor_takes(free: bool, mode: u8) -> bool {
    free && !matches!(mode, MODE_ADVANCE | MODE_ENGAGE | MODE_RETREAT)
}

/// Most reactor posts `reactor_merge` looks at.
pub const MERGE_MOST: usize = 32;

/// Crews waiting for a reactor (theirs fell) move into standing reactors
/// with open places, before any idle initiate is claimed or any new one
/// asked for (a reactor that took another waiting crew, or none, has open
/// places; filling them fresh would recruit twice and rebuild once more).
/// With or without the vats: only units we have move.
/// What still waits is then packed into as few waiting posts as it needs,
/// `cap` each (2 + 3 left waiting are one crew of 5, so one
/// reactor is rebuilt, not two; the emptied post is dropped by
/// [`reactor_post_dead`]).
/// `posts`: each reactor post as (standing, crew bound). Writes moves
/// (from waiting post, to standing or waiting post, members) to `out` and
/// returns how many; index order, so the same state gives the same moves.
pub fn reactor_merge(posts: &[(bool, usize)], cap: usize, out: &mut [(usize, usize, usize)]) -> usize {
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
/// slot back; it would recruit for no reactor).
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

pub fn register(crew: &mut [i64], used: &mut usize, cap: usize, h: i64) -> bool {
    if *used >= cap.min(crew.len()) { return false; }
    crew[*used] = h;
    *used += 1;
    true
}

/// Idle units can fill a standing reactor even without working vats.
pub fn crew_want(kind: u8, cap: usize, have: usize, standing: bool) -> usize {
    if kind == REACTOR && !standing { have.min(cap) } else { cap }
}

/// A spare can save a whole training order at a different reactor when
/// this one has room for complete batches and the other has a remainder.
/// Count only places that are not promised to units still in transit.
pub fn remainder(cap: usize, crew: usize, reserved: usize, vats: usize) -> usize {
    cap.saturating_sub(crew).saturating_sub(reserved) % (1 + vats)
}

/// Keep the model's hypothetical plain cost independent of order permission.
pub fn dedicated(kind: u8, missing: i32, cloning: bool) -> i32 {
    if kind == REACTOR && !cloning { 0 } else { trainings(kind, missing, cloning) }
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

/// Crew planning starts at phase 6. Consume its continuation once, on
/// phase 11. A new denial there gets phase 13, before production.
pub fn resume_step<T>(job: &mut Option<(i32, i32, T)>, frame: i32, phase: i32, view: i32, roster: i32) -> Option<T> {
    let (start, epoch, step) = job.take()?;
    let delay = match phase { 11 => 5, 13 => 2, _ => return None };
    (frame == start + delay && view == epoch && roster == epoch).then_some(step)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    #[test]
    fn crew_resume_is_one_shot_and_requires_both_views() {
        let mut job = Some((36, 30, 2));
        assert_eq!(resume_step(&mut job, 41, 11, 30, 30), Some(2));
        assert_eq!(resume_step(&mut job, 41, 11, 30, 30), None);
        let mut retry = Some((41, 30, 3));
        assert_eq!(resume_step(&mut retry, 43, 13, 30, 30), Some(3));
        for (frame, view, roster) in [(40, 30, 30), (71, 30, 30), (41, 31, 30), (41, 30, 0), (41, 31, 31)] {
            let mut job = Some((36, 30, 2));
            assert_eq!(resume_step(&mut job, frame, 11, view, roster), None);
            assert!(job.is_none());
        }
    }

    const CAP: usize = 5;

    /// A small model of bunker.rs `fill` for the transitions: each post
    /// claims spare (idle, free) units up to `crew_want`, the rest is asked
    /// for (`dedicated`); a reactor in the building queue reserves its crew.
    /// Returns the training asks per kind (battle, reactor).
    fn think(posts: &mut [(u8, usize)], spare: &mut [usize; 3], cloning: bool, queued_reactor: bool) -> (i32, i32) {
        let mut missing = [0i32; 3];
        let waiting = false;
        missing[REACTOR as usize] += queued_reserve(CAP, cloning, waiting) as i32 * i32::from(queued_reactor);
        for (kind, have) in posts.iter_mut() {
            let want = crew_want(*kind, CAP, *have, true);
            while *have < want && spare[*kind as usize] > 0 {
                spare[*kind as usize] -= 1;
                *have += 1;
            }
            missing[*kind as usize] += (want - *have) as i32;
        }
        (dedicated(BATTLE, missing[1], cloning), dedicated(REACTOR, missing[2], cloning))
    }

    #[test]
    fn no_vats_idle_initiates_go_in_none_trained() {
        // Two reactors (one built before, one queued now), 4 idle
        // initiates standing by: all 4 go in, nothing is reserved or
        // trained for the 6 places still open.
        let mut posts = [(REACTOR, 0), (REACTOR, 0)];
        let mut spare = [0, 0, 4];
        let asks = think(&mut posts, &mut spare, false, true);
        assert_eq!(asks, (0, 0));
        assert_eq!(posts, [(REACTOR, 4), (REACTOR, 0)]);
        assert_eq!(spare[2], 0);
        assert_eq!(crew_want(REACTOR, CAP, 0, true), CAP, "open places are claimed");
        assert_eq!(dedicated(REACTOR, 6, false), 0, "and never asked for");
        assert_eq!(queued_reserve(CAP, false, false), 0);
        // More idle initiates later (trained for the army, now free): they
        // top up the rest, still nothing asked.
        spare[2] = 9;
        assert_eq!(think(&mut posts, &mut spare, false, false), (0, 0));
        assert_eq!(posts, [(REACTOR, 5), (REACTOR, 5)]);
        assert_eq!(spare[2], 3, "the 3 beyond the places stay free");
    }

    #[test]
    fn vats_fill_every_standing_reactor() {
        let mut posts = [(REACTOR, 0), (REACTOR, 0), (REACTOR, 0)];
        let mut spare = [0, 0, 0];
        // Vats up: 3 reactors x 5 = 15 places, 8 trained (+ 7 clones);
        // a queued fourth reserves 5 more: 20 places, 10 trained.
        assert_eq!(think(&mut posts.clone(), &mut spare.clone(), true, false), (0, 8));
        assert_eq!(think(&mut posts.clone(), &mut spare.clone(), true, true), (0, 10));
        // 4 idle ones go in first: 11 open, 6 trained.
        assert_eq!(think(&mut posts.clone(), &mut [0, 0, 4], true, false), (0, 6));
        // The trained initiates and their clones arrive: every reactor full.
        spare[2] = 15;
        let asks = think(&mut posts, &mut spare, true, false);
        assert_eq!(asks, (0, 0));
        assert!(posts.iter().all(|p| p.1 == CAP));
        assert_eq!(dedicated(REACTOR, 5, true), 3);
    }

    #[test]
    fn vats_lost_stops_training_idle_still_go_in() {
        // One reactor full, one with 2 of 5 when the vats fall, one empty.
        let mut posts: Vec<(u8, usize)> = std::vec![(REACTOR, 5), (REACTOR, 2), (REACTOR, 0)];
        let mut spare = [0, 0, 3];
        let asks = think(&mut posts, &mut spare, false, true);
        assert_eq!(asks, (0, 0), "no new reservation or training");
        assert_eq!(posts, std::vec![(REACTOR, 5), (REACTOR, 5), (REACTOR, 0)], "the crews stay, the 3 idle fill the open places");
        assert_eq!(spare[2], 0);
        // Vats rebuilt: the empty reactor is asked for again.
        let asks = think(&mut posts, &mut spare, true, false);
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
            assert_eq!(crew_want(BATTLE, CAP, 2, true), CAP);
            assert_eq!(crew_want(BATTLE, CAP, 2, false), CAP);
            assert_eq!(trainings(BATTLE, 7, cloning), 7);
            assert_eq!(dedicated(BATTLE, 7, cloning), 7);
        }
    }

    #[test]
    fn full_sequence() {
        // none -> vats up -> vats lost -> (battle bunker alongside throughout)
        let mut posts = [(REACTOR, 0), (REACTOR, 0), (BATTLE, 0)];
        let mut spare = [0, 5, 2];
        // No vats: the 2 idle initiates go in, none trained.
        assert_eq!(think(&mut posts, &mut spare, false, false), (0, 0));
        assert_eq!(posts, [(REACTOR, 2), (REACTOR, 0), (BATTLE, 5)]);
        spare[2] = 6;
        assert_eq!(think(&mut posts, &mut spare, true, false), (0, 1));
        assert_eq!(posts, [(REACTOR, 5), (REACTOR, 3), (BATTLE, 5)]);
        spare[2] = 1;
        assert_eq!(think(&mut posts, &mut spare, false, false), (0, 0));
        assert_eq!(posts, [(REACTOR, 5), (REACTOR, 4), (BATTLE, 5)]);
        assert_eq!(spare[2], 0);
    }

    const MODE_IDLE: u8 = 0;
    const MODE_GATHER: u8 = 1;

    #[test]
    fn reactor_takes_only_idle_initiates() {
        // Home guard idle (or the pool, reserve): taken.
        assert!(reactor_takes(true, MODE_IDLE));
        // An attack gathering, not out (`free`): taken.
        assert!(reactor_takes(true, MODE_GATHER));
        // Home guard fighting, on its way to a threat or falling back:
        // `claim::free` still lends it, the reactor does not take it.
        for mode in [MODE_ENGAGE, MODE_ADVANCE, MODE_RETREAT] {
            assert!(!reactor_takes(true, mode), "mode {mode}");
        }
        // Not free (another operation out, a special one): never.
        for mode in [MODE_IDLE, MODE_ENGAGE] {
            assert!(!reactor_takes(false, mode));
        }
    }

    #[test]
    fn fighting_home_initiates_stay_idle_ones_go_in() {
        // Two reactors (10 places), no vats; 3 initiates in a fighting
        // home guard, 2 in the pool, 2 in an idle reserve: the 4 idle ones
        // go in, the 3 fighting stay with the home guard, nothing is
        // asked for.
        let units = [(true, MODE_ENGAGE), (true, MODE_ENGAGE), (true, MODE_ENGAGE), (true, MODE_IDLE), (true, MODE_IDLE), (true, MODE_IDLE), (true, MODE_IDLE)];
        let mut spare = [0, 0, units.iter().filter(|u| reactor_takes(u.0, u.1)).count()];
        assert_eq!(spare[2], 4);
        let mut posts = [(REACTOR, 0), (REACTOR, 0)];
        assert_eq!(think(&mut posts, &mut spare, false, false), (0, 0));
        assert_eq!(posts, [(REACTOR, 4), (REACTOR, 0)]);
        // The fight over (home guard idle again): the 3 go in too.
        let mut spare = [0, 0, units[..3].iter().filter(|u| reactor_takes(u.0, MODE_IDLE)).count()];
        assert_eq!(think(&mut posts, &mut spare, false, false), (0, 0));
        assert_eq!(posts, [(REACTOR, 5), (REACTOR, 2)]);
    }

    #[test]
    fn idle_fill_respects_incoming_batches_and_late_clones() {
        assert_eq!(remainder(5, 1, 2, 1), 0);
        assert_eq!(remainder(5, 1, 1, 1), 1);
        assert_eq!(remainder(5, 0, 3, 2), 2);
        assert_eq!(remainder(5, 4, 3, 2), 0);
        assert_eq!(remainder(5, 2, 0, 0), 0);
    }

    #[test]
    fn odd_vacancy_does_not_authorize_a_second_crew_member() {
        let mut crew = [11, 12, 0, 0];
        let mut used = 2;
        assert_eq!(dedicated(REACTOR, 1, true), 1);
        assert!(register(&mut crew, &mut used, 3, 13));
        assert!(!register(&mut crew, &mut used, 3, 14));
        assert_eq!((crew, used), ([11, 12, 13, 0], 3));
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
    fn lost_vats_drop_pending_dedicated() {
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
        // Nothing new is asked either; the crews stay and the one idle
        // initiate still goes in.
        assert_eq!(think(&mut posts, &mut spare, false, true), (0, 0));
        assert_eq!(posts, [(REACTOR, 5), (REACTOR, 3)]);
        assert_eq!(spare[2], 0);
        // With the vats every ask stays.
        assert!(asks.iter().all(|a| ask_stays(a.0, a.1, INIT, POST, true)));
    }

    /// The bunker.rs reconcile on a model: reactor posts (standing, crew);
    /// moves applied, dead posts dropped (swap-remove, from the end).
    fn reconcile(posts: &mut Vec<(bool, usize)>) {
        let mut out = [(0, 0, 0); 16];
        let m = reactor_merge(posts, CAP, &mut out);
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

    /// Places a post list claims idle initiates for (`crew_want`).
    fn open_places(posts: &[(bool, usize)]) -> usize {
        posts.iter().map(|&(standing, have)| crew_want(REACTOR, CAP, have, standing) - have).sum()
    }

    /// Initiates a post list asks production for, no idle ones around
    /// (`dedicated` on the open places).
    fn recruits(posts: &[(bool, usize)], cloning: bool) -> i32 {
        posts.iter().map(|&(standing, have)| dedicated(REACTOR, (crew_want(REACTOR, CAP, have, standing) - have) as i32, cloning)).sum()
    }

    /// Reactors bunker.rs rebuilds for the waiting crews: `reactor_wanted`
    /// asks one while a crew waits; a reactor built takes one waiting post
    /// (`sync_posts`). Counts the rebuilds until nobody waits.
    fn rebuilds(posts: &mut Vec<(bool, usize)>) -> usize {
        let mut built = 0;
        while posts.iter().any(|p| !p.0 && p.1 > 0) {
            let k = posts.iter().position(|p| !p.0).unwrap();
            posts[k].0 = true;
            built += 1;
            reconcile(posts);
            assert!(built <= 20);
        }
        built
    }

    #[test]
    fn waiting_crew_moves_into_new_reactor_with_or_without_vats() {
        for cloning in [false, true] {
            // Reactor A full; A falls: its crew waits, nothing asked.
            let mut posts = std::vec![(true, 5)];
            posts[0].0 = false;
            reconcile(&mut posts);
            assert_eq!(posts, std::vec![(false, 5)]);
            assert_eq!(recruits(&posts, cloning), 0);
            // A reactor B stands with a post of its own (say two waiting
            // crews, B took the other): the waiting crew moves in, the old
            // post goes; nobody claimed, asked for or left waiting.
            posts.push((true, 0));
            reconcile(&mut posts);
            assert_eq!(posts, std::vec![(true, 5)], "cloning={cloning}");
            assert_eq!(open_places(&posts), 0);
            assert_eq!(recruits(&posts, cloning), 0);
        }
    }

    #[test]
    fn merge_splits_and_keeps_the_rest_waiting() {
        // Two waiting crews (5 and 3), one standing reactor with 2 in.
        let mut posts = std::vec![(false, 5), (true, 2), (false, 3)];
        reconcile(&mut posts);
        // 3 places filled from the first crew; the 2 + 3 still waiting
        // are one crew of 5, the emptied post dropped.
        assert_eq!(posts, std::vec![(false, 5), (true, 5)]);
    }

    #[test]
    fn partial_merge_rebuilds_once_recruits_none() {
        // Waiting crews of 5 and 3, a standing reactor with 2
        // in. After the merge the 2 + 3 left are one waiting crew: no
        // initiate is asked for (`fill`), one reactor is rebuilt
        // (`reactor_wanted`), and it ends full.
        let mut posts = std::vec![(false, 5), (true, 2), (false, 3)];
        reconcile(&mut posts);
        assert_eq!(posts.iter().filter(|p| !p.0).count(), 1);
        assert_eq!(posts.iter().map(|p| p.1).sum::<usize>(), 10);
        assert_eq!(open_places(&posts), 0);
        assert_eq!(recruits(&posts, true), 0, "no training asked");
        assert_eq!(rebuilds(&mut posts), 1);
        assert_eq!(posts, std::vec![(true, 5), (true, 5)]);
        assert_eq!(recruits(&posts, true), 0);
        // Other orders give the same: the waiting posts first or last.
        for start in [std::vec![(false, 3), (false, 5), (true, 2)], std::vec![(true, 2), (false, 3), (false, 5)]] {
            let mut posts = start;
            reconcile(&mut posts);
            assert_eq!(recruits(&posts, true), 0);
            assert_eq!(rebuilds(&mut posts), 1, "{posts:?}");
            assert_eq!(posts.iter().filter(|p| p.0).count(), 2);
            assert!(posts.iter().all(|p| p.1 == CAP));
        }
        // Remainders that are not a full crew: 7 waiting are 5 + 2 (two
        // rebuilds), and the 2 are topped up only once their reactor
        // stands: from production with the vats (3 places, 2 trained),
        // from idle initiates only without.
        let mut posts = std::vec![(false, 4), (false, 3)];
        reconcile(&mut posts);
        assert_eq!(posts, std::vec![(false, 5), (false, 2)]);
        assert_eq!(open_places(&posts), 0);
        assert_eq!(rebuilds(&mut posts), 2);
        assert_eq!(open_places(&posts), 3);
        assert_eq!(recruits(&posts, true), 2);
        assert_eq!(recruits(&posts, false), 0);
    }

    #[test]
    fn waiting_reactor_post_takes_nobody_until_built() {
        assert_eq!(crew_want(REACTOR, CAP, 2, false), 2);
        assert_eq!(crew_want(REACTOR, CAP, 7, false), CAP);
        assert_eq!(crew_want(REACTOR, CAP, 2, true), CAP);
    }

    #[test]
    fn dead_reactor_posts_are_freed() {
        // A waiting crew that died, over and over (reactors falling and
        // built again): no post piles up toward MAX_POSTS (20).
        let mut posts: Vec<(bool, usize)> = Vec::new();
        for _ in 0..50 {
            posts.push((true, 0));
            reconcile(&mut posts);
            let last = posts.len() - 1;
            posts[last].1 = 5;
            posts[last].0 = false; // the reactor falls
            posts[last].1 = 0; // its crew dies
            reconcile(&mut posts);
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

/// Snapshot-local lookup. Keep the first occurrence, like iter().find().
/// The caller supplies at most 320 units or 120 crew members.
pub struct Handles<const N: usize>([(i64, u16); N]);

impl<const N: usize> Handles<N> {
    pub const EMPTY: Self = Self([(0, 0); N]);

    fn slot(&self, h: i64) -> usize {
        let mut i = h as usize % N;
        while self.0[i].1 != 0 && self.0[i].0 != h {
            i = (i + 1) % N;
        }
        i
    }

    pub fn add(&mut self, h: i64, i: usize) {
        let k = self.slot(h);
        if self.0[k].1 == 0 {
            self.0[k] = (h, i as u16 + 1);
        }
    }

    pub fn get(&self, h: i64) -> Option<usize> {
        (self.0[self.slot(h)].1 as usize).checked_sub(1)
    }
}

// MapIndex has 192 ranks. Two pages cover MAX_OWN in roster order.
pub struct Spares {
    pages: [crate::shared_grid::MapIndex; 2],
    roster: [u16; 320],
    xy: [(i64, i64); 320],
    len: usize,
}

type Pick = (bool, usize, i64, usize);
const NONE: Pick = (true, usize::MAX, i64::MAX, usize::MAX);

impl Spares {
    pub const EMPTY: Self = Self {
        pages: [crate::shared_grid::MapIndex::EMPTY; 2],
        roster: [0; 320],
        xy: [(0, 0); 320],
        len: 0,
    };

    pub fn add(&mut self, k: usize, x: i64, y: i64) {
        self.pages[self.len / 192].add(self.len % 192, x, y, 0);
        self.roster[self.len] = k as u16;
        self.xy[self.len] = (x, y);
        self.len += 1;
    }

    /// Score each pair once. Only a full set of ordinary first-rank
    /// picks inside the circle can rule out every more distant spare.
    pub fn picks(&self, x: i64, y: i64, need: usize,
        mut score: impl FnMut(usize, i64) -> Option<(bool, usize)>,
    ) -> [Pick; 6] {
        // Start with half a bucket. The fallback below still covers
        // every rank and the full AA lending radius.
        const R: i64 = 4;
        let mut best = [NONE; 6];
        let mut seen = [0u64; 5];
        let mut consider = |i: usize, best: &mut [Pick; 6]| {
            let k = self.roster[i] as usize;
            let (ux, uy) = self.xy[i];
            let d = (ux - x) * (ux - x) + (uy - y) * (uy - y);
            let last = best[need - 1];
            if !last.0 && last.1 == 0 && d > last.2 { return; }
            if let Some((aa, rank)) = score(k, d) {
                let pick = (aa, rank, d, k);
                // Dense buckets mostly lose to the current last pick.
                let mut at = need - 1;
                if pick >= best[at] { return; }
                while at > 0 && pick < best[at - 1] {
                    best[at] = best[at - 1];
                    at -= 1;
                }
                best[at] = pick;
            }
        };
        for page in 0..self.len.div_ceil(192) {
            for j in self.pages[page].near(x, y, R) {
                let i = page * 192 + j;
                seen[i / 64] |= 1 << (i % 64);
                consider(i, &mut best);
            }
        }
        if best[need - 1] > (false, 0, R * R, usize::MAX) {
            for i in 0..self.len {
                if seen[i / 64] & (1 << (i % 64)) == 0 {
                    consider(i, &mut best);
                }
            }
        }
        best
    }
}

#[test]
fn grid_picks_match_full_sort_without_revisits() {
    let mut index = Spares::EMPTY;
    let mut handles = Handles::<512>::EMPTY;
    for k in 0..320 {
        handles.add((k % 300 * 512) as i64, k);
        index.add(k, (k * 7 % 320) as i64, (k % 16) as i64);
    }
    assert_eq!(handles.get(512), Some(1));
    assert_eq!(handles.get(320 * 512), None);
    for x in [0i64, 7, 8, 15, 16, 319] {
        for need in 1..=6 {
            for mode in 0..3 {
                let mut called = [false; 320];
                let score = |k: usize| {
                    let d = ((k * 7 % 320) as i64 - x).pow(2) + ((k % 16) as i64 - 8).pow(2);
                    let rank = usize::from(mode == 1 && k != 195);
                    (mode != 2 || k >= 317).then_some((k % 5 == 0, rank, d))
                };
                let got = index.picks(x, 8, need, |k, d| {
                    assert!(!called[k]);
                    called[k] = true;
                    score(k).map(|(a, r, expected)| { assert_eq!(d, expected); (a, r) })
                });
                let mut expected = [NONE; 320];
                for (k, v) in expected.iter_mut().enumerate() {
                    if let Some((a, r, d)) = score(k) { *v = (a, r, d, k); }
                }
                expected.sort_unstable();
                assert_eq!(got[..need], expected[..need]);
            }
        }
    }
}

#[test]
fn adjacent_bucket_beats_local_and_ties_keep_roster_order() {
    let mut index = Spares::EMPTY;
    for (k, x) in [8, 6, 3].into_iter().enumerate() { index.add(k, x, 7); }
    let picks = index.picks(7, 7, 2, |_, _| Some((false, 0)));
    assert_eq!((picks[0].3, picks[1].3), (0, 1));
}
