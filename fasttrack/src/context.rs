//! M2 S0: the seat's global context (`feat_logic::CTX_FEATURES`, 32 raw
//! values), one snapshot per strategy think. Every decision of the think
//! cycle (the think's own rows, the fights, the target choices, the
//! production) reads the latest snapshot, so the models' rows and the log
//! carry the same numbers: the log writes each snapshot once, as
//! `ft op=0 th=<id> g=xa..xd` (id: the think's `th`), and each decision's
//! `xp ctx=` names the snapshot it used.
//!
//! Taken in the log build, or in the play build while a model is bound
//! (`model::any_on`); otherwise nothing here runs. It reads only what the
//! think already holds (no new reads of the engine), charging the
//! self-meter only in the play build (the log build plays as the play
//! build without a model).

use crate::feat_logic::{CTX_LEN, TETA_NONE};
use crate::features::ThinkCands;
use crate::perception::WorldView;
use crate::strategy::Strategy;

const SEATS: usize = 8;

#[derive(Clone, Copy)]
pub struct Ctx {
    /// The values (raw).
    pub v: [i64; CTX_LEN],
    /// The snapshot's id (the think's `th` in the log build, else 0).
    pub id: u16,
    pub frame: i32,
    /// Side and country index, read once (-2: not yet).
    side: i64,
    ctry: i64,
}

static mut CTX: [Ctx; SEATS] = [Ctx { v: [0; CTX_LEN], id: 0, frame: 0, side: -2, ctry: -1 }; SEATS];

fn seat(s: usize) -> &'static mut Ctx {
    // SAFETY: single-threaded module.
    unsafe { &mut (*(&raw mut CTX))[s.min(SEATS - 1)] }
}

/// The latest snapshot of seat `s`.
pub fn get(s: usize) -> &'static Ctx {
    seat(s)
}

/// The strategy think of seat `s`: a new snapshot (`id` the think's log
/// id), logged by the caller.
pub fn think(s: usize, id: u16, strat: &Strategy, world: &WorldView, t: &ThinkCands, frame: i32) {
    // SAFETY: single-threaded; the seat's production state is read only
    // (the think holds the strategy, world and operations, not `prod`).
    let (money, income, pwr_out, pwr_drain) = unsafe {
        let all = &raw const crate::SEATS;
        let prod = &raw const (*all).list[s.min(SEATS - 1)].prod;
        crate::production::ctx_econ(&*prod)
    };
    let c = seat(s);
    if c.side == -2 {
        let (side, ctry) = crate::production::side_country(world.me);
        c.side = side;
        c.ctry = ctry;
    }
    let (mut armyn, mut air) = (0i64, 0i64);
    for u in world.own_units() {
        if !u.support {
            armyn += 1;
            if u.air {
                air += i64::from(u.value);
            }
        }
    }
    let en = &world.enemies[..world.enemies_len];
    let teta = if strat.threat_eta == i32::MAX { TETA_NONE } else { i64::from(strat.threat_eta) };
    c.v = [
        i64::from(frame),
        money,
        income,
        world.army_value,
        en.iter().map(|e| e.army_value).sum(),
        world.base_value,
        en.iter().map(|e| e.base_value).sum(),
        world.defense_value,
        t.e_def,
        armyn,
        t.e_armyn,
        i64::from(world.harv_now),
        t.e_harv,
        air,
        t.e_air,
        pwr_out - pwr_drain,
        i64::from(pwr_drain > pwr_out),
        i64::from(strat.level),
        strat.threat,
        teta,
        strat.reach,
        i64::from(strat.aggression),
        i64::from(strat.home_pct),
        i64::from(strat.attack_pct),
        i64::from(strat.inferior),
        c.side,
        c.side,
        c.side,
        c.ctry,
        world.enemies_len as i64,
        i64::from(crate::explore::profile(s)),
        i64::from(strat.doctrine),
    ];
    c.id = id;
    c.frame = frame;
    if cfg!(feature = "play") {
        crate::exec::charge(crate::exec::COST_STEP * (8 + world.own_units().len() as i64));
    }
}
