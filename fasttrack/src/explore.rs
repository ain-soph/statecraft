//! M2 S0 (`runs/m2/DECISION.md` vote 1): exploration and the behaviour
//! policy's propensities, log build only (the play build always takes the
//! greedy choice and draws nothing).
//!
//! A decision hands [`choose`] its candidates after the feasibility mask
//! and the budget arbitration (`ok`), their decision scores (rule plus the
//! model's correction, in the decision's own score units), the greedy
//! choice (what the rule, or rule plus model, picks) and a temperature
//! `tau` in score units. With probability ε (`explore_eps`, permille) the
//! choice is drawn from a softmax over the feasible candidates, weights
//! `2^(-(best - score)/tau')` (`tau' = tau * explore_tau_pct / 100`: base
//! 2, so `tau` is the score gap that halves a weight); otherwise it is the
//! greedy one. The behaviour probability of every candidate is
//! `(1-ε)·[greedy] + ε·softmax`, and of the chosen one its log
//! (`xp lp=`, milli-nats).
//!
//! Tactic profiles: an exploring game draws one at scenario start
//! (`explore_profile` -1; 0 neutral, 1..=6 fixed) from the SDK's random
//! stream; inside the exploration softmax the profile's families' "go"
//! candidates weigh `2^PROFILE_HALVINGS` times more. Greedy choices and
//! games without exploration are untouched.
//!
//! The random stream is the bot's own splitmix64 per seat, seeded from the
//! SDK's stream at scenario start only when the seat explores (so a game
//! with ε = 0 draws exactly what it drew before).

use crate::params::p;

use crate::botlog::Fam;
use crate::xp_logic::{Pick, XCand, decide};
pub use crate::xp_logic::PROFILES;

const SEATS: usize = 8;

#[derive(Clone, Copy)]
struct Seat {
    rng: u64,
    on: bool,
    profile: u8,
    picks: u32,
    explored: u32,
}

static mut SEAT: [Seat; SEATS] = [Seat { rng: 0, on: false, profile: 0, picks: 0, explored: 0 }; SEATS];

fn seat(s: usize) -> &'static mut Seat {
    // SAFETY: single-threaded module.
    unsafe { &mut (*(&raw mut SEAT))[s.min(SEATS - 1)] }
}

/// ε in permille (0 in the play build).
pub fn eps() -> i64 {
    if cfg!(feature = "play") { 0 } else { i64::from(p().explore_eps.clamp(0, 1000)) }
}

/// Seat `s` joins: seeds its stream and draws its profile when it explores.
pub fn start(s: usize) {
    let x = seat(s);
    x.on = eps() > 0;
    if !x.on {
        return;
    }
    // narrow draws; `random(0, i32::MAX)` is constant.
    let hi = vera20k_sdk::random(0, crate::logic::SEED_SPAN);
    let lo = vera20k_sdk::random(0, crate::logic::SEED_SPAN);
    x.rng = crate::logic::seed64(hi, lo);
    x.profile = match p().explore_profile {
        v @ 0..=PROFILES => v as u8,
        _ => vera20k_sdk::random(0, PROFILES) as u8,
    };
    crate::util::Line::new()
        .text("SC explore seat ")
        .num(s as i64)
        .kv("eps", eps())
        .kv("tau_pct", i64::from(p().explore_tau_pct))
        .kv("profile", i64::from(x.profile))
        .log();
}

/// Seat `s`'s profile (0 when it does not explore).
pub fn profile(s: usize) -> u8 {
    let x = seat(s);
    if x.on { x.profile } else { 0 }
}

/// (decisions, explored) of seat `s` so far.
pub fn counts(s: usize) -> (u32, u32) {
    let x = seat(s);
    (x.picks, x.explored)
}

fn next(x: &mut Seat) -> u64 {
    x.rng = x.rng.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = x.rng;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The families a profile favours.
pub fn favoured(profile: u8, fam: Fam) -> bool {
    use Fam::*;
    match profile {
        1 => matches!(fam, Air | Aakite | ProdAir),
        2 => matches!(fam, Super | Sw),
        3 => matches!(fam, Infil | Steal | Ivan | Sniper | Crew | Disguise),
        4 => matches!(fam, Harass | Push | Naval | Amphib | ProdNav),
        5 => matches!(fam, Defend | Bunker | Garrison | Guardrl | ProdDef),
        6 => matches!(fam, Main | Siege),
        _ => false,
    }
}

/// A candidate of seat `s`'s decision: decision score, feasible, family,
/// and whether it carries the family's action out (go, launch, build,
/// strike).
pub fn cand(s: usize, score: i64, ok: bool, fam: Fam, go: bool) -> XCand {
    let f = fam as i32;
    if go && f == p().scn_block {
        // Scenario A/B: the tactic is switched off.
        return XCand { score, ok: false, fav: false };
    }
    if go && ok && f == p().scn_force {
        return XCand { score: FORCED, ok, fav: false };
    }
    XCand { score, ok, fav: go && favoured(profile(s), fam) }
}

/// Scenario A/B (`params` `scn_force`): the score that marks a forced
/// candidate; `choose` takes it greedily and does not explore.
const FORCED: i64 = 1 << 50;

/// The decision of seat `s` among `c` (module doc). `greedy` must be a
/// feasible index; without one feasible candidate it is returned as is.
pub fn choose(s: usize, c: &[XCand], greedy: usize, tau: i64) -> Pick {
    let x = seat(s);
    let mut eps = if x.on { eps() } else { 0 };
    let tau = (tau * i64::from(p().explore_tau_pct.max(1)) / 100).max(1);
    // Scenario A/B (`scn_force`, `scn_block`; never set outside scenarios):
    // a forced candidate is the greedy choice and nothing is explored; a
    // blocked greedy choice gives way to the best feasible candidate.
    let mut greedy = greedy;
    if p().scn_force >= 0 || p().scn_block >= 0 {
        if let Some(k) = c.iter().position(|y| y.ok && y.score >= FORCED) {
            greedy = k;
            eps = 0;
        } else if greedy >= c.len() || !c[greedy].ok {
            if let Some((k, _)) = c.iter().enumerate().filter(|(_, y)| y.ok).max_by_key(|(_, y)| y.score) {
                greedy = k;
            }
        }
    }
    let pick = decide(c, greedy, tau, eps, || next(x));
    if pick.n > 0 {
        x.picks += 1;
        x.explored += u32::from(pick.ex);
    }
    pick
}
