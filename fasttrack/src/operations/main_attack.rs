//! The main attack: picks an enemy building it can win at, waits until the
//! Lanchester estimate (with difficulty multipliers) says the squad wins
//! there, gathers short of it, arrives together, fights with commitment
//! and retreats with hysteresis. Once the building falls it takes the next
//! one nearby it can still win at (chewing through the base from the edge
//! in), else it stands down. A full army or the pressure clock launches
//! without the full margin, but never at hopeless odds.
//!
//! r2 (r1 lost every attack): r1 chose the target once - in practice the
//! enemy construction yard at frame ~400, behind every defense - and kept
//! it while it stood, which was forever; the full-army rule launched at
//! odds 1-3%; units joining after the launch walked alone from home and
//! pulled the squad's centroid back, so the advance never reached the goal
//! and never engaged; and no ground unit was ever ordered to attack a
//! building.

use super::{OP_ATTACK, OpState, Ops};
use crate::exec::{COST_GET, COST_STEP, Exec, charge};
use crate::params::p;
use crate::perception::{MAX_EN_BLD, WorldView};
use crate::strategy::Strategy;
use crate::tactics::{self, Fight, M_ADVANCE, M_ENGAGE, M_GATHER, M_IDLE, M_RETREAT, Rule, members_value_near, stage_for};
use crate::logic::{Launch, LaunchIn, Mobile, MobileIndex, launch};
use crate::util::{type_info, F_DEPOT, F_FACTORY, F_POWER, F_REFINERY, F_TECH, F_YARD, Line, cx, cy, dist, dist2, lanchester_pct, toward};
use vera20k_sdk::get;
use vera20k_sdk::prelude::*;

/// What a building is worth as a target: its cost, more for what keeps an
/// army or economy going.
fn target_worth(flags: u16, cost: i32) -> i64 {
    let mut w = i64::from(cost);
    if flags & (F_FACTORY | F_YARD) != 0 {
        w = w * 2;
    } else if flags & (F_REFINERY | F_POWER) != 0 {
        w = w * 3 / 2;
    } else if flags & (F_TECH | F_DEPOT) != 0 {
        w = w * 5 / 4;
    }
    w
}

/// Enemy strength on a coarse grid (`GB`-cell blocks), filled once per
/// target search: armed units (value and value x speed) and weighted
/// defenses per block, and the blocks with units as a list. Summing
/// blocks costs far less than a pass over every enemy object per building
/// (the budget counts every Wasm instruction).
const GB: i64 = 8;
const GW: usize = 40;
const MAX_MOBILE: usize = 256;
static mut GRID: [[i64; 3]; GW * GW] = [[0; 3]; GW * GW];
/// p0/sc-port W1c: the blocks the last fill wrote (the rest stay 0), so a
/// fill clears and lists only those (the whole grid cost 100k a search).
static mut GRID_SET: [u64; (GW * GW).div_ceil(64)] = [0; (GW * GW).div_ceil(64)];
static mut MOBILE: [Mobile; MAX_MOBILE] = [Mobile::EMPTY; MAX_MOBILE];
static mut MOBILE_LEN: usize = 0;
/// p0/sc-port W1c: the mobile blocks indexed for `strength_at`.
static mut MOBILE_INDEX: MobileIndex = MobileIndex::EMPTY;

fn grid() -> &'static mut [[i64; 3]; GW * GW] {
    // SAFETY: single-threaded scratch, filled and read within one search.
    unsafe { &mut *(&raw mut GRID) }
}

fn grid_set() -> &'static mut [u64; (GW * GW).div_ceil(64)] {
    // SAFETY: as `grid`.
    unsafe { &mut *(&raw mut GRID_SET) }
}

fn mobiles() -> &'static [Mobile] {
    // SAFETY: as `grid`.
    unsafe {
        let all: &[Mobile; MAX_MOBILE] = &*(&raw const MOBILE);
        &all[..MOBILE_LEN]
    }
}

fn mobile_index() -> &'static mut MobileIndex {
    // SAFETY: as `grid`.
    unsafe { &mut *(&raw mut MOBILE_INDEX) }
}

fn block(x: i64, y: i64) -> usize {
    let (bx, by) = ((x / GB).clamp(0, GW as i64 - 1), (y / GB).clamp(0, GW as i64 - 1));
    (by * GW as i64 + bx) as usize
}

fn fill_grid(world: &WorldView) {
    fill_grid_ahead(world);
    charge(COST_STEP * (GW * GW / 4 + world.en_len + world.en_bld_len) as i64);
}

/// W1c: `fill_grid` without its meter charge.
fn fill_grid_ahead(world: &WorldView) {
    let p = p();
    let g = grid();
    let set = grid_set();
    if let Some(shared) = crate::grid_build::get(world) {
        // Keep the prepared attack snapshot independent of the next publication.
        g.copy_from_slice(&shared.grid);
        *set = shared.grid_set;
    } else {
        fill_linear(world, g, set);
    }
    // SAFETY: as `grid`.
    let (list, len) = unsafe { (&mut *(&raw mut MOBILE), &mut *(&raw mut MOBILE_LEN)) };
    *len = 0;
    // The blocks with units, in block order (as the pass over the whole
    // grid listed them).
    for (w, &word) in set.iter().enumerate() {
        let mut bits = word;
        while bits != 0 {
            let k = w * 64 + bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let [v, _, vs] = g[k];
            if v > 0 && *len < MAX_MOBILE {
                list[*len] = Mobile {
                    x: (k % GW) as i64 * GB + GB / 2,
                    y: (k / GW) as i64 * GB + GB / 2,
                    value: v,
                    speed: vs / v,
                };
                *len += 1;
            }
        }
    }
    mobile_index().build(mobiles(), i64::from(p.attack_reserve_pct));
}

/// The enemy an attack on `cell` meets: defenses in the blocks whose
/// centre is within the target radius (plus half a block), and the mobile
/// army (`logic::mobile_at`): in full what is there or can get there
/// within `window` frames, `attack_reserve_pct` of the rest.
fn strength_at(cell: i64, window: i64, kspeed: i64) -> i64 {
    charge(COST_STEP * 3 * mobiles().len() as i64);
    strength_ahead(cell, window, kspeed)
}

/// W1c: `strength_at` without its meter charge (read ahead: the search
/// charges it when it takes the value).
fn strength_ahead(cell: i64, window: i64, kspeed: i64) -> i64 {
    let p = p();
    let g = grid();
    let r = i64::from(p.target_radius) + GB / 2;
    let (x, y) = (cx(cell), cy(cell));
    let mut defenses = 0;
    let (bx0, bx1) = (((x - r) / GB).max(0), ((x + r) / GB).min(GW as i64 - 1));
    let (by0, by1) = (((y - r) / GB).max(0), ((y + r) / GB).min(GW as i64 - 1));
    for by in by0..=by1 {
        for bx in bx0..=bx1 {
            // W1c: empty blocks first (adding 0 changes nothing).
            let v = g[(by * GW as i64 + bx) as usize][1];
            if v == 0 {
                continue;
            }
            let (dx, dy) = (bx * GB + GB / 2 - x, by * GB + GB / 2 - y);
            if dx * dx + dy * dy <= r * r {
                defenses += v;
            }
        }
    }
    // W1c: `mobile_at(m, ..)` through the index (the same sum).
    defenses + mobile_index().at(x, y, r, window, kspeed)
}



#[derive(Clone, Copy)]
struct Target {
    handle: i64,
    cell: i64,
    odds: i64,
}

const NO_TARGET: Target = Target {
    handle: 0,
    cell: 0,
    odds: 0,
};

/// Whether ground units from home reach the cells next to `cell` (one
/// engine read, charged when `charged`).
fn reachable(world: &WorldView, cell: i64, from: i64, charged: bool) -> bool {
    if world.home_zone < 0 {
        return true;
    }
    // Buildings stand on cells no unit enters: probe a neighbour.
    let probe = toward(cell, from, 3);
    if charged {
        charge(COST_GET);
    }
    get(Cell(probe), Prop::Zone_Crusher).unwrap_or(-1) as i32 == world.home_zone
}

/// Target candidates a search keeps (M2 S0: the top-K the rule, the log
/// and the model share).
pub const TOP_K: usize = 4;

/// One target candidate of [`target_cands`].
#[derive(Clone, Copy)]
struct TCand {
    handle: i64,
    cell: i64,
    odds: i64,
    /// The rule's key (higher first).
    key: i64,
    /// Our travel plus the defenders' reinforcement time, frames.
    window: i64,
    /// Enemy strength there within the window.
    strength: i64,
    /// `target_worth` of the building.
    worth: i64,
    /// Ground units reach it (probed: `Some`).
    ok: Option<bool>,
}

const TCAND0: TCand = TCand { handle: 0, cell: 0, odds: 0, key: i64::MIN, window: 0, strength: 0, worth: 0, ok: None };

/// The search's best `TOP_K` candidates, rule order (best first).
#[derive(Clone, Copy)]
struct Top {
    n: usize,
    c: [TCand; TOP_K],
}

/// The target candidates for a squad worth `ours` at `from` (rule order:
/// among the buildings where the odds reach `need`, the best worth for
/// the distance first; then the best odds). `within` > 0: only buildings
/// that close to `from`. `slowest`: the squad's slowest `Speed=` (our
/// travel time to a target plus `reinforce_frames` is how long its
/// defenders have to come). Reachability is not probed here.
fn target_cands(world: &WorldView, from: i64, ours: i64, need: i64, within: i64, slowest: i32, skip: &crate::logic::TargetCooldown, frame: i32) -> Top {
    // W1c: the strengths read ahead (`prepare`) when they are this
    // search's: same perception pass, origin, squad speed and movement
    // model (then the grid they came from is this one too).
    let pre = ahead();
    let ahead = pre.done == pre.parts && pre.parts > 0 && pre.epoch == world.frame + 1 && pre.from == from && pre.slowest == slowest && pre.kspeed == world.kspeed;
    // Only the idle search has a producer. A chained attack searches
    // around its current position, independently of the home page.
    if within == 0 && crate::breaker::wait_for_page(crate::breaker::active(), ahead) {
        return Top { n: 0, c: [TCAND0; TOP_K] };
    }
    if ahead {
        // As `fill_grid` charges.
        charge(COST_STEP * (GW * GW / 4 + world.en_len + world.en_bld_len) as i64);
    } else {
        fill_grid(world);
    }
    prof!("m.grid");
    let reinforce = i64::from(p().reinforce_frames);
    let mut top = Top { n: 0, c: [TCAND0; TOP_K] };
    let n = world.en_bld_len;
    for (k, b) in world.enemy_buildings().iter().enumerate() {
        if !ahead && !crate::breaker::admit(50_000) {
            return Top { n: 0, c: [TCAND0; TOP_K] };
        }
        let d = dist(from, b.cell);
        if (within > 0 && d > within) || skip.blocked(b.handle, frame) {
            continue;
        }
        let window = world.travel_frames(d, slowest) + reinforce;
        let st = if ahead {
            // W1c: as `strength_at` charges.
            charge(COST_STEP * 3 * pre.mobiles);
            pre.strength[k]
        } else {
            strength_at(b.cell, window, world.kspeed)
        };
        let odds = lanchester_pct(ours, st);
        let worth = target_worth(b.flags, b.cost);
        let key = if odds >= need { 1_000_000_000 + worth * 100 / (100 + d) } else { odds * 1000 - d };
        let mut at = TOP_K;
        while at > 0 && key > top.c[at - 1].key {
            at -= 1;
        }
        if at < TOP_K {
            for j in (at + 1..TOP_K).rev() {
                top.c[j] = top.c[j - 1];
            }
            top.c[at] = TCand { handle: b.handle, cell: b.cell, odds, key, window, strength: st, worth, ok: None };
            top.n = (top.n + 1).min(TOP_K);
        }
    }
    charge(COST_STEP * 8 * n as i64);
    prof!("m.loop");
    top
}

/// The rule's pick of `top`: the first reachable candidate (probed in
/// order, charged, as far as needed).
fn first_reachable(top: &mut Top, world: &WorldView, from: i64) -> Option<usize> {
    for j in 0..top.n {
        let cell = top.c[j].cell;
        let ok = *top.c[j].ok.get_or_insert_with(|| reachable(world, cell, from, true));
        if ok {
            return Some(j);
        }
    }
    None
}

fn target_of(c: &TCand) -> Target {
    Target { handle: c.handle, cell: c.cell, odds: c.odds }
}

/// The target for a squad (the rule: `target_cands`, then the first
/// reachable one).
fn choose_target(world: &WorldView, from: i64, ours: i64, need: i64, within: i64, slowest: i32, skip: &crate::logic::TargetCooldown, frame: i32) -> Target {
    let mut top = target_cands(world, from, ours, need, within, slowest, skip, frame);
    match first_reachable(&mut top, world, from) {
        Some(j) => target_of(&top.c[j]),
        None => NO_TARGET,
    }
}

/// M2 S0: rule-score gap between two neighbouring target candidates (the
/// rule's order as a score), and the exploration's halving gap.
const TARGET_GAP: i64 = 50;
const TARGET_TAU: i64 = 50;

/// M2 S0 (item 3): the main attack's target at home, a decision over the
/// search's top `TOP_K` (`target_cands`). Without the log build and
/// without the action model, or below `attack_min_units` (no launch can
/// follow), it is the rule's pick as before. Otherwise every candidate is
/// probed (the extra probes charged in the play build only); the rule
/// score of the `r`-th reachable one is `-TARGET_GAP * r`; the action
/// model (when bound) corrects each row (`model::run`, clamped) and the
/// greedy choice is the best decision score (`model_mode` 2/3; the rule's
/// in mode 1); the log build explores and writes the decision (`tk`, a
/// `cd`/`cx` per candidate, reachable first, `xp`).
fn idle_target(world: &WorldView, op: &OpState, need: i64, frame: i32) -> Target {
    let sq = &op.squad;
    let from = world.home;
    let mut top = target_cands(world, from, op.owned, need, 0, sq.slowest, &op.cool, frame);
    let log = cfg!(not(feature = "play"));
    let count = i64::from(op.owned_units);
    if (!log && !crate::model::ready(crate::model::ACTION)) || count < i64::from(p().attack_min_units) {
        return match first_reachable(&mut top, world, from) {
            Some(j) => target_of(&top.c[j]),
            None => NO_TARGET,
        };
    }
    // Every candidate probed; reachable first, rule order within.
    let rule = first_reachable(&mut top, world, from);
    for j in 0..top.n {
        if top.c[j].ok.is_none() {
            top.c[j].ok = Some(reachable(world, top.c[j].cell, from, !log));
        }
    }
    let mut order = [0usize; TOP_K];
    let mut m = 0;
    for pass in [true, false] {
        for j in 0..top.n {
            if top.c[j].ok == Some(pass) {
                order[m] = j;
                m += 1;
            }
        }
    }
    let nok = (0..top.n).filter(|&j| top.c[j].ok == Some(true)).count();
    if nok == 0 {
        return NO_TARGET;
    }
    let s = crate::model::current();
    let fam = crate::botlog::Fam::Main;
    let mut rows = [crate::features::Row {
        fam,
        act: crate::botlog::Act::Go,
        n: 0,
        val: 0,
        bud: 0,
        pri: 0,
        eta: None,
        def: 0,
        en: 0,
        rule: 0,
        ps: 0,
        lo: 0,
    }; TOP_K];
    for (r, &j) in order[..m].iter().enumerate() {
        let c = &top.c[j];
        let (lo, _) = crate::feat_logic::lanchester_losses(op.owned, c.strength);
        rows[r] = crate::features::Row {
            n: crate::features::n16(count),
            val: crate::features::u32c(op.owned),
            bud: crate::features::u32c(op.budget),
            pri: op.priority,
            eta: Some(crate::features::n16(c.window)),
            def: crate::features::u32c(c.strength),
            en: crate::features::u32c(c.worth),
            rule: crate::features::i32c(-TARGET_GAP * r as i64),
            ps: crate::feat_logic::win_pm(c.odds),
            lo: crate::features::u32c(op.owned * i64::from(lo) / 1000),
            ..rows[r]
        };
    }
    // The action model's corrections (the rows are the ones logged).
    let mut adj = [0i64; TOP_K];
    let scored = crate::model::ready(crate::model::ACTION) && {
        let mut x = [[0i8; crate::feat_logic::CAND_LEN]; TOP_K];
        for r in 0..nok {
            crate::model::pack(s, &rows[r], &mut x[r]);
        }
        crate::model::run(crate::model::ACTION, s, &x[..nok], &mut adj[..nok])
    };
    let score = |r: usize| {
        let rule = -TARGET_GAP * r as i64;
        if scored { crate::model::score(rule, adj[r]) } else { rule }
    };
    // The rule's pick is the first reachable one (rank 0).
    debug_assert!(rule == Some(order[0]));
    let mut greedy = 0;
    if scored && crate::model::deciding() {
        for r in 1..nok {
            if score(r) > score(greedy) {
                greedy = r;
            }
        }
    }
    let mut xc = [crate::xp_logic::XCand { score: 0, ok: false, fav: false }; TOP_K];
    for r in 0..m {
        xc[r] = crate::explore::cand(s, score(r), r < nok, fam, true);
    }
    let pick = crate::explore::choose(s, &xc[..m], greedy, TARGET_TAU);
    let k = if pick.k < nok { pick.k } else { greedy };
    if log {
        use crate::engage_log::DCand;
        let mut cands = [DCand::NONE; TOP_K];
        for r in 0..m {
            let (row, c) = (&rows[r], &top.c[order[r]]);
            cands[r] = DCand {
                act: row.act,
                tgt: c.cell,
                net: if r < nok { score(r) } else { 0 },
                // The part of `net` that is the model's (clamped): `net - adj` is the row's rule.
                adj: (scored && r < nok).then_some(score(r) + TARGET_GAP * r as i64),
                ps: i64::from(crate::feat_logic::win_pm(c.odds)),
                lo: i64::from(row.lo),
                dur: c.window,
                ok: r < nok,
                n: count,
                val: op.owned,
                bud: op.budget,
                pri: i64::from(op.priority),
                eta: Some(c.window),
                def: c.strength,
                en: c.worth,
            };
        }
        crate::engage_log::decision(s, frame, fam, &cands[..m], k, Some(&pick));
    }
    target_of(&top.c[order[k]])
}

/// p0/sc-port W1c: the target search's enemy strengths, read ahead on the
/// light frames before the operations' think (phase 6; 6-house smoke: the
/// search alone took up to 540k operations there). `strength_at` depends
/// only on the perception pass (the grid, `kspeed`) and on the origin and
/// squad speed of the search (its window), which nothing changes between
/// the perception pass and the think but tactics (phases 9 and 24, after
/// it): the at-home search (origin `home`, the main attack idle) is read
/// ahead in `PARTS` parts, and the think takes them only when its search
/// has the same inputs (otherwise it reads them all itself, as before).
/// The meter is charged where the search runs, as before.
struct Ahead {
    epoch: i32,
    from: i64,
    slowest: i32,
    kspeed: i64,
    mobiles: i64,
    parts: u8,
    done: u8,
    strength: [i64; MAX_EN_BLD],
}

static mut AHEAD: Ahead = Ahead { epoch: 0, from: 0, slowest: 0, kspeed: 0, mobiles: 0, parts: 0, done: 0, strength: [0; MAX_EN_BLD] };

fn ahead() -> &'static mut Ahead {
    // SAFETY: single-threaded scratch (one bot seat: the split schedule).
    unsafe { &mut *(&raw mut AHEAD) }
}

/// W1c: part `part` of `parts` of the at-home target search's strengths for
/// this perception pass (`Ahead`); nothing when the main attack is not
/// idle at home. Phase 6 can allocate the first units after both pages.
pub fn prepare(ops: &Ops, world: &WorldView, part: u8, parts: u8) {
    let a = ahead();
    let op = &ops.ops[OP_ATTACK as usize];
    let sq = &op.squad;
    if part == 0 {
        a.parts = 0;
        if sq.mode != M_IDLE {
            return;
        }
        fill_grid_ahead(world);
        *a = Ahead { epoch: world.frame + 1, from: world.home, slowest: sq.slowest, kspeed: world.kspeed, mobiles: mobiles().len() as i64, parts, done: 0, ..*a };
    }
    if a.parts != parts || a.done != part || a.epoch != world.frame + 1 {
        return;
    }
    let reinforce = i64::from(p().reinforce_frames);
    let n = world.en_bld_len;
    let (k0, k1) = (n * usize::from(part) / usize::from(parts), n * usize::from(part + 1) / usize::from(parts));
    for k in k0..k1 {
        if !crate::breaker::admit(40_000) {
            return; // done never advances for an incomplete part
        }
        let b = &world.en_bld[k];
        let window = world.travel_frames(dist(a.from, b.cell), a.slowest) + reinforce;
        a.strength[k] = strength_ahead(b.cell, window, a.kspeed);
    }
    a.done = part + 1;
}

/// Logs how a sortie went once the main attack is home again, and ends
/// it (its units may be released or taken again).
fn finish_sortie(op: &mut OpState, frame: i32) {
    if !op.launched || op.squad.mode != M_IDLE {
        return;
    }
    op.launched = false;
    let contact = op.kills != op.sortie_kills || op.losses != op.sortie_losses;
    if !contact {
        op.zero_contact += 1;
    }
    let p = p();
    let cooled = op.cool.after_sortie(op.sortie_target, contact, frame, p.attack_zero_streak, p.attack_cooldown);
    if cooled {
        op.cooled += 1;
    }
    Line::new()
        .text("SC: frame ")
        .num(i64::from(frame))
        .text(" attack result")
        .kv("n", i64::from(op.launches))
        .kv("odds", op.sortie_odds)
        .kv("units", i64::from(op.sortie_units))
        .kv("value", op.sortie_value)
        .kv("killed", op.kills - op.sortie_kills)
        .kv("lost", op.losses - op.sortie_losses)
        .kv("fell", i64::from(op.fell - op.sortie_fell))
        .kv("retreats", i64::from(op.squad.retreats - op.sortie_retreats))
        .kv("regroups", i64::from(op.regroups - op.sortie_regroups))
        .kv("contact", i64::from(contact))
        .kv("cooled", i64::from(cooled))
        .kv("frames", i64::from(frame - op.last_launch))
        .log();
}

pub fn plan(ops: &mut Ops, world: &WorldView, strat: &mut Strategy, frame: i32) {
    let p = p();
    finish_sortie(&mut ops.ops[OP_ATTACK as usize], frame);
    let (_, _, d_ratio, _) = strat.doctrine();
    let need = i64::from(p.attack_ratio_pct) * i64::from(d_ratio) / 100 * 100 / i64::from(strat.aggression.max(1));
    // ft/e-macro: a strike launches at `strike_need_pct` (`strike.rs`).
    let need = if strat.strike { i64::from(p.strike_need_pct) } else { need };
    let op = &mut ops.ops[OP_ATTACK as usize];
    // At home: look again every think (the base and the armies move).
    let idle = if op.squad.mode == M_IDLE && op.owned_units > 0 { idle_target(world, op, need, frame) } else { NO_TARGET };
    let sq = &mut op.squad;
    let standing = sq.target != 0 && world.enemy_buildings().iter().any(|b| b.handle == sq.target);
    let mut odds = 0;
    match sq.mode {
        M_IDLE => {
            // At home: look again every think (the base and the armies move).
            // M2 S0: a decision over the search's top-K (`idle_target`).
            let mut t = idle;
            // ft/c-engage C-04: not back where it was just beaten, unless
            // the odds there are now twice what a launch needs.
            if t.handle != 0 && tactics::repulsed(sq, t.cell, frame) && t.odds < 2 * need {
                crate::squad::target::counters().repulse_holds += 1;
                t = NO_TARGET;
            }
            sq.target = t.handle;
            sq.goal = t.cell;
            odds = t.odds;
        }
        M_GATHER | M_ADVANCE | M_ENGAGE if !standing => {
            // The target fell (or was never there): the next one nearby the
            // squad still wins, else home.
            if sq.target != 0 {
                op.fell += 1;
            }
            let from = if sq.centroid != 0 { sq.centroid } else { sq.goal };
            let chain = i64::from(p.chain_odds_pct);
            let t = choose_target(world, from, sq.value, chain, i64::from(p.chain_radius), sq.slowest, &op.cool, frame);
            if t.handle != 0 && t.odds >= chain {
                sq.target = t.handle;
                sq.goal = t.cell;
                if sq.mode == M_GATHER {
                    sq.stage = stage_for(sq.goal, world.home);
                }
                let near = i64::from(p.fight_radius) + 4;
                if sq.mode == M_ENGAGE && dist2(from, sq.goal) > near * near {
                    sq.set_mode(M_ADVANCE, frame);
                }
                op.chained += 1;
            } else {
                sq.target = 0;
                sq.stand_down(M_IDLE, frame);
            }
        }
        _ => {}
    }
    if world.home != 0 {
        let toward_goal = if sq.goal != 0 { sq.goal } else { world.home };
        sq.rally = toward(world.home, toward_goal, world.home_radius.min(12) + 4);
        rally_candidates(world, sq.rally, sq.stage, sq.goal, op.launched, frame);
    }
    // Expected gain: the enemy base value around the target.
    op.expected_gain = if sq.goal != 0 {
        let r2 = i64::from(p.target_radius * p.target_radius) * 4;
        world
            .enemy_buildings()
            .iter()
            .filter(|b| dist2(b.cell, sq.goal) <= r2)
            .map(|b| i64::from(b.cost))
            .sum()
    } else {
        0
    };
    if sq.mode != M_IDLE || sq.goal == 0 || op.owned_units == 0 {
        return;
    }
    // Launch: the squad wins at the target, or it is full or the clock ran
    // out and the odds are at least not hopeless; and never while it is
    // small next to the enemy's whole mobile army.
    let count = op.owned_units;
    let enemy_army: i64 = world.enemies[..world.enemies_len].iter().map(|e| e.army_value).sum();
    // FASTTRACK D6: the think's model correction of this target's odds.
    let odds_rule = odds;
    let odds = crate::model::attack_odds(sq.goal, odds, need, frame);
    let decision = launch(&LaunchIn {
        odds,
        need,
        count,
        min_units: p.attack_min_units,
        max_units: p.attack_max_units,
        full_min_pct: i64::from(p.attack_full_min_pct),
        clock_due: frame - op.last_launch >= p.pressure_frames,
        pressure_units: p.pressure_units,
        pressure_min_pct: i64::from(p.pressure_min_pct),
        ours: op.owned,
        enemy_army,
        min_force_pct: i64::from(if strat.strike { p.strike_min_force_pct } else { p.attack_min_force_pct }),
    });
    // r6 opening-cash policy: early, only clearly favourable attacks.
    let early = if strat.strike { decision } else { crate::logic::early_hold(decision, frame, odds, p.early_frames, i64::from(p.early_odds_pct)) };
    let held_early = early != decision;
    if held_early && frame - op.held_logged >= 900 {
        strat.early_held += 1;
    }
    let decision = early;
    // M2 S0 (DECISION vote 1): the launch as a decision of two candidates,
    // explored in the log build.
    let adj = (odds != odds_rule).then_some(odds - odds_rule);
    let (decision, explored) = launch_choice(decision, i64::from(count), odds, need, adj, (op.owned, op.budget, i64::from(op.priority)), sq.goal, enemy_army, frame);
    let why = match decision {
        Launch::No => return,
        Launch::HeldOdds | Launch::HeldForce => {
            if frame - op.held_logged >= 3000 {
                op.held_logged = frame;
                op.held += 1;
                if decision == Launch::HeldForce {
                    op.held_force += 1;
                }
                if op.held <= 6 {
                    Line::new()
                        .text("SC: frame ")
                        .num(i64::from(frame))
                        .text(" attack held")
                        .text(if decision == Launch::HeldForce { " (force)" } else if held_early { " (early)" } else { " (odds)" })
                        .kv("units", i64::from(count))
                        .kv("value", op.owned)
                        .kv("enemy_army", enemy_army)
                        .kv("odds", odds)
                        .kv("need", need)
                        .kv("home_pct", i64::from(strat.home_pct))
                        .kv("harass_pct", i64::from(strat.harass_pct))
                        .kv("attack_pct", i64::from(strat.attack_pct))
                        .kv("reach", strat.reach)
                        .kv("inferior", i64::from(strat.inferior))
                        .text(" goal ")
                        .cell(sq.goal)
                        .log();
                }
            }
            return;
        }
        _ if explored => " (explore)",
        Launch::Wins => " (wins)",
        Launch::Full => " (full)",
        Launch::Clock => " (clock)",
    };
    sq.stage = stage_for(sq.goal, world.home);
    sq.set_mode(M_GATHER, frame);
    op.last_launch = frame;
    op.launches += 1;
    op.launched = true;
    op.sortie_odds = odds;
    op.sortie_units = count;
    op.sortie_value = op.owned;
    op.sortie_kills = op.kills;
    op.sortie_losses = op.losses;
    op.sortie_retreats = sq.retreats;
    op.sortie_fell = op.fell;
    op.sortie_regroups = op.regroups;
    op.sortie_target = sq.target;
    Line::new()
        .text("SC: frame ")
        .num(i64::from(frame))
        .text(" attack ")
        .num(i64::from(op.launches))
        .text(why)
        .kv("units", i64::from(count))
        .kv("value", op.owned)
        .kv("enemy_army", enemy_army)
        .kv("odds", odds)
        .kv("need", need)
        .text(" goal ")
        .cell(sq.goal)
        .log();
}

/// M2 S0: the halving gap of the launch's exploration, odds points.
const LAUNCH_TAU: i64 = 50;

/// M2 S0 (DECISION vote 1): the launch rule's verdict `rule` as a decision
/// between `go` (score: the odds, with the think's model correction `adj`
/// in them, against the need) and `hold` (0), once the squad is big enough
/// to launch at all (`attack_min_units`; below it there is no choice and
/// nothing is logged); `owned, budget, priority` the operation's. The greedy choice is the rule's; the log build
/// explores (explore.rs) and writes the decision (`tk`, `cd`/`cx` go and
/// hold, `xp`). Returns the launch to carry out and whether exploration
/// turned it over (a hold drawn over a launch comes back as `No`).
#[allow(clippy::too_many_arguments)]
fn launch_choice(rule: Launch, count: i64, odds: i64, need: i64, adj: Option<i64>, (owned, budget, priority): (i64, i64, i64), goal: i64, enemy_army: i64, frame: i32) -> (Launch, bool) {
    if count < i64::from(p().attack_min_units) {
        return (rule, false);
    }
    let s = crate::model::current();
    let go_rule = matches!(rule, Launch::Wins | Launch::Full | Launch::Clock);
    let fam = crate::botlog::Fam::Main;
    let c = [crate::explore::cand(s, odds - need, true, fam, true), crate::explore::cand(s, 0, true, fam, false)];
    let pick = crate::explore::choose(s, &c, if go_rule { 0 } else { 1 }, LAUNCH_TAU);
    if cfg!(not(feature = "play")) {
        use crate::engage_log::DCand;
        let force = DCand {
            tgt: goal,
            n: count,
            val: owned,
            bud: budget,
            pri: priority,
            en: enemy_army,
            ..DCand::NONE
        };
        let ps = i64::from(crate::feat_logic::win_pm(odds));
        let cands = [
            DCand { act: crate::botlog::Act::Go, net: odds - need, adj, ps, ..force },
            DCand { act: crate::botlog::Act::Hold, net: 0, ps: 1000 - ps, ..force },
        ];
        crate::engage_log::decision(s, frame, fam, &cands, pick.k, Some(&pick));
    }
    match (pick.k == 0, go_rule) {
        (true, false) => (Launch::Wins, true),
        (false, true) => (Launch::No, true),
        _ => (rule, false),
    }
}

pub fn tactics(ops: &mut Ops, world: &WorldView, _strat: &mut Strategy, exec: &mut Exec, frame: i32) {
    let p = p();
    let (mode, launch) = {
        let op = &ops.ops[OP_ATTACK as usize];
        (op.squad.mode, op.last_launch)
    };
    // Out on an attack, units that joined after the launch wait at the
    // rally point instead of walking to the enemy alone.
    let (all, early) = if mode == M_IDLE {
        let m = ops.members(OP_ATTACK, frame);
        (m, m.len())
    } else {
        ops.members_by_join(OP_ATTACK, frame, launch, mode)
    };
    let (members, reserves) = all.split_at(early);
    let op = &mut ops.ops[OP_ATTACK as usize];
    let sq = &mut op.squad;
    sq.measure(world, members);
    if sq.rally != 0 {
        let r = i64::from(p.gather_radius);
        let idle_ones = if mode == M_IDLE { members } else { reserves };
        for &i in idle_ones {
            let u = &world.own[i as usize];
            if u.hp > 0 && !u.air && dist2(u.cell, sq.rally) > r * r && !u.moving {
                exec.issue(u.handle, Command::Move, sq.rally, frame, false);
            }
        }
    }
    // ft/m-march M-03: stragglers go to the reinforcements; a wave of
    // reinforcements goes out to the squad and joins it there.
    let mut moved = [0i64; 48];
    let lag = tactics::stragglers(sq, world, members, frame, &mut moved);
    let joins = tactics::reinforce(sq, world, reserves, exec, frame, &mut moved[lag..]);
    if lag + joins > 0 {
        for e in ops.roster[..ops.len].iter_mut().filter(|e| e.op == OP_ATTACK) {
            if moved[..lag].contains(&e.handle) {
                e.joined = frame;
            } else if moved[lag..lag + joins].contains(&e.handle) {
                e.joined = launch;
            }
        }
    }
    let op = &mut ops.ops[OP_ATTACK as usize];
    let sq = &mut op.squad;
    if members.is_empty() {
        if sq.mode != M_IDLE {
            sq.set_mode(M_IDLE, frame);
        }
        finish_sortie(op, frame);
        return;
    }
    match sq.mode {
        M_IDLE => {}
        M_GATHER => {
            if tactics::gather(sq, world, members, exec, frame) {
                sq.set_mode(M_ADVANCE, frame);
            }
        }
        M_ADVANCE => {
            // Hold outside the fight until the squad is together, then
            // arrive together.
            let arrived = tactics::hold(sq, world, members, exec, frame) && tactics::advance(sq, world, members, exec, frame);
            // Contact on the way engages too (r1 only engaged at the goal).
            let contact = sq.centroid != 0 && {
                let (units, defenses) = world.enemy_value_near(sq.centroid, i64::from(p.fight_radius), i64::from(p.defense_weight_pct));
                units + defenses > 0
            };
            if arrived || contact || frame - sq.mode_since >= p.advance_timeout {
                sq.set_mode(M_ENGAGE, frame);
            }
        }
        M_ENGAGE => {
            let at = if sq.centroid != 0 { sq.centroid } else { sq.goal };
            let rule = Rule {
                ours: members_value_near(world, members, at, i64::from(p.fight_radius) + 4),
                retreat_pct: i64::from(p.retreat_pct),
                rout_pct: i64::from(p.rout_pct),
                building: sq.target,
            };
            let live = members.iter().filter(|&&i| world.own[i as usize].hp > 0).count();
            if crate::logic::engage_regroups(rule.ours, live) {
                // Nobody at the centroid: the squad strung out on the way
                // (r3's idle loop). Regroup, no retreat; past
                // `attack_max_regroups` a sortie, stand down.
                op.regroups += 1;
                if op.regroups - op.sortie_regroups > p.attack_max_regroups {
                    sq.stand_down(M_RETREAT, frame);
                } else {
                    sq.stage = stage_for(sq.goal, world.home);
                    sq.set_mode(M_GATHER, frame);
                }
                return;
            }
            if let Fight::Retreat = tactics::fight(sq, world, members, exec, frame, &rule) {
                tactics::log_retreat("attack", frame, sq, rule.ours);
                sq.retreat(frame);
            }
            // ft/c-engage C-08: a building repaired as fast as it is shot
            // goes on cooldown; the squad comes home.
            if sq.give_up != 0 {
                op.cool.target = sq.give_up;
                op.cool.until = frame + p.attack_cooldown;
                sq.give_up = 0;
                sq.siege = 0;
                sq.target = 0;
                sq.stand_down(M_RETREAT, frame);
            }
        }
        _ => {
            if tactics::retreat(sq, world, members, exec, frame) {
                sq.set_mode(M_IDLE, frame);
                finish_sortie(op, frame);
                return;
            } else if frame - sq.mode_since > 300 && sq.goal != 0 && tactics::may_reengage(sq, world, sq.goal) {
                // Hysteresis: only clearly better odds turn it around; it
                // marches out again as a group.
                sq.stage = stage_for(sq.goal, world.home);
                sq.set_mode(M_GATHER, frame);
            }
        }
    }
}

// ------------------------------------------------------- cap3 item 3

/// The candidate line's period (per house).
const RALLY_EVERY: i32 = 600;
/// Rally candidates, permille of the way from home to the enemy base.
const RALLY_PM: [i64; 4] = [100, 250, 400, 550];
static mut RALLY_NEXT: [(i64, i32); 8] = [(0, 0); 8];

/// cap3 item 3 (user 12-19: the rally point's distance from our base as
/// a share of the distance to the enemy base, with a few candidates):
/// the rule's rally (`cur_pm`) and stage (`stage_pm`) in permille of the
/// home - enemy base distance, and at `RALLY_PM` of the way toward the
/// goal (else the nearest enemy base) the enemy value (units and
/// defenses) and ours within the fight radius. Log only: the rule's
/// rally is unchanged; the model picks later (inbox 19).
fn rally_candidates(world: &WorldView, rally: i64, stage: i64, goal: i64, launched: bool, frame: i32) {
    if cfg!(feature = "play") {
        return;
    }
    // SAFETY: single-threaded module; no reference outlives this call.
    let next = unsafe { &mut *(&raw mut RALLY_NEXT) };
    let k = next.iter().position(|n| n.0 == world.me).or_else(|| next.iter().position(|n| n.0 == 0)).unwrap_or(0);
    if next[k].0 == world.me && frame < next[k].1 {
        return;
    }
    next[k] = (world.me, frame + RALLY_EVERY);
    let span = world.base_span();
    let toward_cell = if goal != 0 {
        goal
    } else {
        world.enemies[..world.enemies_len].iter().filter(|e| e.base != 0).min_by_key(|e| dist2(e.base, world.home)).map_or(0, |e| e.base)
    };
    if span <= 0 || toward_cell == 0 {
        return;
    }
    let p = p();
    let r = i64::from(p.fight_radius);
    let w = i64::from(p.defense_weight_pct);
    let at = |cell: i64| {
        let (eu, ed) = world.enemy_value_near(cell, r, w);
        (eu + ed, world.own_value_near(cell, r, w))
    };
    let (e_cur, o_cur) = at(rally);
    let mut line = Line::new();
    line
        .text("SC rally cand f=")
        .num(i64::from(frame))
        .kv("me", world.me)
        .kv("span", span)
        .kv("launched", i64::from(launched))
        .kv("cur_pm", world.span_pm(rally, span))
        .kv("stage_pm", world.span_pm(stage, span))
        .kv("e_cur", e_cur)
        .kv("o_cur", o_cur);
    for pm in RALLY_PM {
        let cell = toward(world.home, toward_cell, span * pm / 1000);
        let (e, o) = at(cell);
        line.kv("e", pm).text(":").num(e).text("/").num(o);
    }
    crate::exec::charge(crate::exec::COST_STEP * 5 * (world.en_len + world.own_len) as i64);
    line.log();
}

fn fill_linear(world: &WorldView, g: &mut [[i64; 3]; GW * GW], set: &mut [u64; (GW * GW).div_ceil(64)]) {
    let p = p();
    // W1c: clear only what the last fill wrote (all else is 0 already).
    for (w, bits) in set.iter_mut().enumerate() {
        while *bits != 0 {
            g[w * 64 + bits.trailing_zeros() as usize] = [0; 3];
            *bits &= *bits - 1;
        }
    }
    for u in world.enemy_units() {
        if u.armed {
            let v = i64::from(u.value);
            let k = block(cx(u.cell), cy(u.cell));
            set[k / 64] |= 1 << (k % 64);
            let b = &mut g[k];
            b[0] += v;
            b[2] += v * i64::from(type_info(u.ty).speed.max(1));
        }
    }
    for b in world.enemy_buildings() {
        if b.defense {
            let fire = i64::from(world.enemies[b.owner as usize].fire_pct);
            let k = block(cx(b.cell), cy(b.cell));
            set[k / 64] |= 1 << (k % 64);
            g[k][1] += i64::from(b.cost) * i64::from(b.hp) / 100 * fire / 100 * i64::from(p.defense_weight_pct) / 100;
        }
    }
}
