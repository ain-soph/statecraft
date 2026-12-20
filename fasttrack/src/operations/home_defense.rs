//! Home defense (and the strategy's emergency force, which fights the same
//! way with borrowed units): posts between the base and the nearest enemy,
//! answers threats in or coming to the home zone when the local odds
//! allow, and goes back to its post afterwards.
//!
//! r2: in r1 every engagement ended in a "retreat" because a threat that
//! left or died also set the retreat mode, and the fight's odds counted
//! only the squad, not the defenses and other units beside it. Now a
//! cleared threat stands the squad down (not a retreat), and the odds
//! count everything of ours at the fight with lower fall-back thresholds.

use super::{OP_EMERGENCY, OP_FRONT, OP_HOME, Ops, anticipate};
use crate::exec::Exec;
use crate::params::p;
use crate::perception::WorldView;
use crate::strategy::Strategy;
use crate::tactics::{self, Fight, M_ENGAGE, M_IDLE, M_RETREAT, Rule};
use crate::util::{dist, dist2, toward};
use vera20k_sdk::prelude::*;

/// ft/d-defense (user 12-19, inbox.md item 10): defenders meet the enemy
/// inside the cover of our ground defenses and do not chase out of it.
/// A cell is covered when it is in the base itself (`home_radius`) or within
/// `COVER_CELLS` of a ground defense; with no ground defense, the old reach
/// (home zone plus the fight radius).
const COVER_CELLS: i64 = 9;

fn ground_defense(b: &crate::perception::Building) -> bool {
    b.defense && b.hp > 0 && crate::util::type_info(b.ty).hits & crate::logic::HIT_GROUND != 0
}

fn covered(world: &WorldView, cell: i64) -> bool {
    let d = dist(cell, world.home);
    if d <= world.home_radius {
        return true;
    }
    let blds = &world.own_bld[..world.own_bld_len];
    crate::exec::charge(crate::exec::COST_STEP * blds.len() as i64 / 4);
    if !blds.iter().any(ground_defense) {
        return d <= world.home_radius + i64::from(p().fight_radius);
    }
    blds.iter().any(|b| ground_defense(b) && dist2(b.cell, cell) <= COVER_CELLS * COVER_CELLS)
}

/// Where an infantry defender stands (user 12-19: infantry into a bunker
/// first - `bunker.rs` claims conscripts from home - else behind a Tesla
/// coil): two cells behind the ground defense nearest `near`, on the home
/// side, spread by `n`. 0 when there is no ground defense within
/// `COVER_CELLS` of `near`.
fn behind_defense(world: &WorldView, near: i64, n: usize) -> i64 {
    let mut best = (i64::MAX, 0i64);
    for b in world.own_bld[..world.own_bld_len].iter().filter(|b| ground_defense(b)) {
        let d = dist2(b.cell, near);
        if d < best.0 {
            best = (d, b.cell);
        }
    }
    crate::exec::charge(crate::exec::COST_STEP * world.own_bld_len as i64 / 4);
    if best.1 == 0 || best.0 > COVER_CELLS * COVER_CELLS {
        return 0;
    }
    let back = toward(best.1, world.home, 2);
    let (x, y) = (crate::util::cx(back) + (n % 3) as i64 - 1, crate::util::cy(back) + ((n / 3) % 3) as i64 - 1);
    crate::util::cell_at(x, y)
}

pub fn plan(ops: &mut Ops, world: &WorldView, strat: &mut Strategy, frame: i32) {
    if world.home == 0 {
        return;
    }
    // The post: toward the nearest enemy base, inside the home zone.
    let mut nearest = (i64::MAX, 0i64);
    for e in &world.enemies[..world.enemies_len] {
        if e.base != 0 {
            let d = dist2(e.base, world.home);
            if d < nearest.0 {
                nearest = (d, e.base);
            }
        }
    }
    let default_post = if nearest.1 != 0 {
        toward(world.home, nearest.1, (world.home_radius / 2).max(4))
    } else {
        world.home
    };
    for o in [OP_HOME, OP_EMERGENCY, OP_FRONT] {
        // ft/d3-anticipate: the post is the front's stand by the entrance
        // an incoming attack comes through (front 1: the second front's
        // operation), else the default post.
        let stand = anticipate::stand(usize::from(o == OP_FRONT));
        if o == OP_FRONT && stand == 0 && ops.ops[o as usize].owned_units == 0 {
            continue;
        }
        let post = if stand != 0 { stand } else { default_post };
        let sq = &mut ops.ops[o as usize].squad;
        sq.rally = post;
        // ft/e-macro (weakness 4): the goal is the strongest enemy cluster
        // in the home zone (wider by `defend_margin` once engaged), and an
        // engagement stays on `defend_hold` frames after the zone cleared.
        // r6 took the strategy's single biggest threat, which flipped
        // between a cluster inside and one outside every think: watch-v0
        // B opened 27 emergency ops of 15 frames with 1-10 units each.
        // ft/d-defense: only clusters inside our ground defenses' cover
        // count (`covered`): the guard does not chase out of it.
        let engaged = sq.mode == M_ENGAGE;
        let (threat, _) = inside_threat(world, engaged, stand, o == OP_FRONT);
        if threat != 0 {
            sq.inside_at = frame;
        }
        let lingering = threat == 0 && engaged && sq.goal != post && frame - sq.inside_at < p().defend_hold;
        let inside = threat != 0;
        // r6: else escort a threatened harvester near home when the guard
        // outweighs the threat (home op only).
        let escort = o == OP_HOME
            && strat.escort_cell != 0
            && frame - strat.escort_frame <= 300
            && dist(strat.escort_cell, world.home) <= i64::from(p().escort_range)
            && ops.ops[o as usize].owned * 100 >= strat.escort_value * i64::from(p().escort_pct);
        let sq = &mut ops.ops[o as usize].squad;
        if inside {
            sq.goal = threat;
            if sq.mode == M_IDLE {
                sq.set_mode(M_ENGAGE, frame);
                sq.muster_since = frame;
                sq.mustered = false;
            }
        } else if lingering {
            // Keep the fight's goal a little longer (the cluster may be
            // turning back in).
        } else if escort && sq.mode != M_RETREAT {
            if sq.mode == M_IDLE {
                strat.escorts += 1;
                sq.set_mode(M_ENGAGE, frame);
                sq.muster_since = frame;
                sq.mustered = false;
            }
            sq.goal = strat.escort_cell;
        } else if sq.mode == M_ENGAGE {
            // The threat is gone (dead, or left): back to the post.
            sq.goal = post;
            sq.stand_down(M_IDLE, frame);
        }
    }
}

/// ft/e-macro: the strongest enemy cluster within the home zone plus the
/// fight radius (plus `defend_margin` when `engaged`): (cell, value).
/// ft/d-defense: and inside our ground defenses' cover (`covered`).
/// ft/d3-anticipate: or within the cover plus the fight radius of the
/// front's stand `near` (an expansion's entrance may be past the home
/// zone); `only_near`: those only (the second front).
fn inside_threat(world: &WorldView, engaged: bool, near: i64, only_near: bool) -> (i64, i64) {
    let p = p();
    // The home radius reaches the farthest own building (an expansion far
    // out made it ~50 cells on XMP03T4: the whole army marched 1,100
    // frames out and was lost): at most `defend_radius_most`.
    let r = world.home_radius.min(i64::from(p.defend_radius_most)) + i64::from(p.fight_radius) + if engaged { i64::from(p.defend_margin) } else { 0 };
    let mut best = (0i64, 0i64);
    for c in world.clusters() {
        let at_front = near != 0 && dist2(c.cell, near) <= (COVER_CELLS + i64::from(p.fight_radius)).pow(2);
        let in_zone = !only_near && dist2(c.cell, world.home) <= r * r;
        if c.value > best.1 && (in_zone || at_front) && covered(world, c.cell) {
            best = (c.cell, c.value);
        }
    }
    crate::exec::charge(crate::exec::COST_STEP * world.clusters_len as i64);
    best
}

// Only the single-seat split schedule can defer. Preserve membership
// across the intervening late tactics pass, which may reassign units.
const DEFENDERS: [u8; 3] = [OP_HOME, OP_EMERGENCY, OP_FRONT];
struct Deferred {
    key: crate::breaker::MusterKey,
    frame: i32,
    members: [u16; crate::tactics::MAX_MEMBERS],
    len: usize,
}

static mut PENDING: [Option<Deferred>; 3] = [const { None }; 3];

fn muster_key(sq: &crate::tactics::Squad, world: &WorldView) -> crate::breaker::MusterKey {
    crate::breaker::MusterKey { view: world.frame, since: sq.muster_since, goal: sq.goal }
}

fn defer(which: u8, sq: &crate::tactics::Squad, world: &WorldView, members: &[u16], frame: i32) {
    if sq.mustered || !crate::breaker::active() { return; }
    let Some(i) = DEFENDERS.iter().position(|&op| op == which) else { return };
    let mut job = Deferred {
        key: muster_key(sq, world), frame, members: [0; crate::tactics::MAX_MEMBERS], len: members.len(),
    };
    job.members[..job.len].copy_from_slice(members);
    // SAFETY: one split seat, no borrow across callbacks.
    unsafe { PENDING[i] = Some(job); }
}

/// Advance only the muster latch. Never replay orders or a stale destination.
pub fn resume(ops: &mut Ops, world: &WorldView, frame: i32) {
    for (i, which) in DEFENDERS.into_iter().enumerate() {
        // SAFETY: single threaded, take ownership before any host calls.
        let Some(job) = (unsafe { (&mut *(&raw mut PENDING))[i].take() }) else { continue };
        let sq = &mut ops.ops[which as usize].squad;
        if sq.mode != M_ENGAGE || sq.mustered || !job.key.current(muster_key(sq, world), frame - job.frame) {
            continue;
        }
        if !crate::breaker::admit(100_000) {
            if crate::breaker::MusterKey::retry(frame - job.frame) {
                // SAFETY: same single-seat slot, still in this invocation.
                unsafe { PENDING[i] = Some(job); }
            } else {
                // Drain the other expired slots on the final retry frame.
                continue;
            }
            return;
        }
        muster_point(sq, world, &job.members[..job.len], job.frame);
    }
}

pub fn tactics(ops: &mut Ops, world: &WorldView, _strat: &mut Strategy, exec: &mut Exec, frame: i32, which: u8) {
    let members = ops.members(which, frame);
    let sq = &mut ops.ops[which as usize].squad;
    sq.measure(world, members);
    if members.is_empty() || sq.rally == 0 {
        return;
    }
    match sq.mode {
        M_ENGAGE => {
            // Defenders hold the line near the buildings rather than chase:
            // the fight's retreat is a fall-back to the post, and the
            // defenses there count on our side.
            let p = p();
            let at = if sq.centroid != 0 { sq.centroid } else { sq.goal };
            let rule = Rule {
                // At least the squad itself (an air-only squad has no
                // ground centroid, and the fight is then measured at the
                // threat, where none of ours may stand yet).
                ours: world
                    .own_value_near(at, i64::from(p.fight_radius), i64::from(p.defense_weight_pct))
                    .max(sq.value),
                retreat_pct: i64::from(p.home_retreat_pct),
                rout_pct: i64::from(p.home_rout_pct),
                building: 0,
            };
            match tactics::fight(sq, world, members, exec, frame, &rule) {
                Fight::Retreat => {
                    tactics::log_retreat(if which == OP_HOME { "home" } else { "emerg" }, frame, sq, rule.ours);
                    sq.retreat(frame);
                }
                Fight::Hold => {
                    // All defenders here use the same goal and visible roster.
                    let mut nearest = [None; 4];
                    let Some(muster) = crate::breaker::muster_if_ready(
                        crate::breaker::admit(crate::breaker::muster_budget(sq.mustered)),
                        || muster_point(sq, world, members, frame),
                    ) else {
                        defer(which, sq, world, members, frame);
                        return;
                    };
                    for (n, &i) in members.iter().enumerate() {
                        if !crate::breaker::admit(75_000) {
                            return;
                        }
                        let u = &world.own[i as usize];
                        // ft/d3-anticipate: no chase out of the cover.
                        if leash(world, u, sq.rally, exec, frame) {
                            continue;
                        }
                        // ft/d-defense: infantry holds behind the defense
                        // nearest the threat.
                        let spot = if u.category == Category::Infantry as i8 { behind_defense(world, sq.goal, n) } else { 0 };
                        if spot != 0 && u.hp > 0 {
                            if dist2(u.cell, spot) > 4 && !u.moving && !exec.ordered_now(u.handle, frame) {
                                exec.issue(u.handle, Command::AttackMove, spot, frame, false);
                            }
                            continue;
                        }
                        if u.hp > 0 && !u.air && muster != 0 && dist2(u.cell, sq.goal) > front2(p) {
                            // ft/e-macro: away from the fight while the squad
                            // musters: gather short of it, then go in together.
                            if dist2(u.cell, muster) > i64::from(p.gather_radius * p.gather_radius) && !exec.ordered_now(u.handle, frame) {
                                exec.issue(u.handle, Command::Move, muster, frame, false);
                            }
                            continue;
                        }
                        // ft/c-engage C-05: not one stepping back.
                        if u.hp > 0 && !u.air && u.mission != Mission::Attack as i8 && !exec.ordered_now(u.handle, frame) && !crate::squad::target::pulled(u.handle, frame) {
                            exec.issue(u.handle, Command::AttackMove, sq.goal, frame, false);
                        }
                        if u.hp > 0 && u.air {
                            // Air defenders take the nearest armed enemy.
                            let k = (u.hits & crate::logic::HIT_ANY) as usize;
                            let best = *nearest[k].get_or_insert_with(|| {
                                let mut best = (i64::MAX, 0i64);
                                for e in world.enemy_units() {
                                    if e.armed && !e.cloaked && crate::logic::can_hit(u.hits, e.air) {
                                        let d = dist2(e.cell, sq.goal);
                                        if d < best.0 {
                                            best = (d, e.handle);
                                        }
                                    }
                                }
                                best
                            });
                            if best.1 != 0 && best.0 <= 100 {
                                exec.issue(u.handle, Command::Attack, best.1, frame, false);
                            }
                        }
                    }
                }
            }
        }
        M_RETREAT => {
            if tactics::retreat(sq, world, members, exec, frame) {
                sq.set_mode(M_IDLE, frame);
            } else if tactics::may_reengage(sq, world, sq.goal) && sq.goal != sq.rally {
                sq.set_mode(M_ENGAGE, frame);
            }
        }
        _ => {
            // At the post, spread a little so one shot does not hit all.
            let r = i64::from(p().gather_radius) + 2;
            for (n, &i) in members.iter().enumerate() {
                if !crate::breaker::admit(75_000) {
                    return;
                }
                let u = &world.own[i as usize];
                // ft/d3-anticipate: a unit still chasing a target that
                // turned away comes back (it is moving, so the post's
                // spread below would leave it be: watch d3-d smoke, the
                // guard followed the turned group into the enemy base).
                if leash(world, u, sq.rally, exec, frame) {
                    continue;
                }
                if u.hp <= 0 || u.air || u.moving {
                    continue;
                }
                if u.category == Category::Infantry as i8 {
                    let spot = behind_defense(world, sq.rally, n);
                    if spot != 0 {
                        if dist2(u.cell, spot) > 4 {
                            exec.issue(u.handle, Command::Move, spot, frame, false);
                        }
                        continue;
                    }
                }
                if dist2(u.cell, sq.rally) > r * r {
                    let spot = toward(sq.rally, world.home, (n % 4) as i64);
                    exec.issue(u.handle, Command::Move, spot, frame, false);
                }
            }
        }
    }
}

/// ft/d3-anticipate: a ground unit on an attack mission out of our cover
/// and more than `COVER_CELLS` from its post moves back to the post (the
/// engine's pursuit after an `AttackMove` follows a target anywhere).
fn leash(world: &WorldView, u: &crate::perception::OwnUnit, post: i64, exec: &mut Exec, frame: i32) -> bool {
    if u.hp <= 0 || u.air || u.mission != Mission::Attack as i8 || post == 0 || dist2(u.cell, post) <= COVER_CELLS * COVER_CELLS {
        return false;
    }
    if covered(world, u.cell) {
        return false;
    }
    if !exec.ordered_now(u.handle, frame) {
        exec.issue(u.handle, Command::Move, post, frame, false);
    }
    true
}

/// ft/e-macro: squared radius of "at the fight" around the goal.
fn front2(p: &crate::params::Params) -> i64 {
    let r = i64::from(p.fight_radius) + 4;
    r * r
}

/// ft/e-macro (weakness 4): where members away from the fight gather
/// before going in (0: no muster, everyone goes in). No muster when the
/// fight is at the base itself, or what stands at the fight already wins
/// there (Lanchester >= 100, defenses included). When the whole squad
/// would still lose there (under `defend_hold_odds_pct`), it holds at its
/// post by the base and its defenses until the enemy comes in (map D
/// smoke: an emergency squad of 43 units, 16.4k, marched 1,100 frames out
/// to a 22k Brutal army and was gone in 2,000 frames). Otherwise it
/// gathers short of the fight until `defend_muster_pct` of its ground
/// value is together or `defend_muster` frames passed, then goes in.
fn muster_point(sq: &mut crate::tactics::Squad, world: &WorldView, members: &[u16], frame: i32) -> i64 {
    let p = p();
    if sq.mustered || world.home == 0 {
        return 0;
    }
    let fr = i64::from(p.fight_radius) + 4;
    let d = dist(sq.goal, world.home);
    if d <= fr + 2 {
        return 0;
    }
    let ours = world.own_value_near(sq.goal, i64::from(p.fight_radius), i64::from(p.defense_weight_pct));
    let (eu, ed) = world.enemy_value_near(sq.goal, i64::from(p.fight_radius), i64::from(p.defense_weight_pct));
    if crate::util::lanchester_pct(ours, eu + ed) >= 100 {
        return 0;
    }
    // After the deadline only the hold odds matter. An upper bound on
    // ground strength can establish a hold without scanning the squad.
    if frame - sq.muster_since > p.defend_muster {
        let hold = |value: i64| sq.rally != 0
            && crate::util::lanchester_pct(value.max(ours), eu + ed) < i64::from(p.defend_hold_odds_pct);
        if hold(sq.value) { return sq.rally; }
        let mut ground = 0;
        for &i in members {
            let u = &world.own[i as usize];
            if u.hp > 0 && !u.air { ground += i64::from(u.value); }
        }
        crate::exec::charge(crate::exec::COST_STEP * members.len() as i64);
        if hold(ground) { return sq.rally; }
        sq.mustered = true;
        return 0;
    }
    let muster = toward(sq.goal, world.home, (fr + 2).min(d));
    let g2 = i64::from((p.gather_radius + 2) * (p.gather_radius + 2));
    let (mut total, mut together) = (0i64, 0i64);
    for &i in members {
        let u = &world.own[i as usize];
        if u.hp <= 0 || u.air {
            continue;
        }
        let v = i64::from(u.value);
        total += v;
        if dist2(u.cell, sq.goal) <= fr * fr || dist2(u.cell, muster) <= g2 {
            together += v;
        }
    }
    crate::exec::charge(crate::exec::COST_STEP * 2 * members.len() as i64);
    if crate::util::lanchester_pct(total.max(ours), eu + ed) < i64::from(p.defend_hold_odds_pct) && sq.rally != 0 {
        return sq.rally;
    }
    if total == 0 || together * 100 >= total * i64::from(p.defend_muster_pct) {
        sq.mustered = true;
        return 0;
    }
    muster
}

// ------------------------------------------------- ft/d-defense item 7

/// Home guard sizing (FASTTRACK §4a (1), user 12-19: "家里应该留不少防御部
/// 队，尤其是主战坦克，来防御光棱+幻影的推进"; DESIGN §6 rows 4-7 as
/// drafted): the guard is at least `GUARD_MIN` (from `GUARD_FROM`), at
/// least the threat that can reach home (`Strategy::reach`, which holds the
/// recent raid peak) less half the static defense, and that threat counts
/// `TECH_PCT` when the enemy fields Prism or Mirage tanks; at most
/// `GUARD_MOST_PCT` of the army. Main battle tanks fill it first: pool tanks
/// go to home defense before the bids.
const GUARD_MIN: i64 = 2000;
/// From the start (user 12-19, inbox.md item 7: home always keeps some
/// main battle tanks).
const GUARD_FROM: i32 = 0;
const TECH_PCT: i64 = 150;
const GUARD_MOST_PCT: i64 = 60;
/// cap4 item 4 (vera20k HomeTanks, its defaults, not tuned): the core
/// keeps at least this many main battle tanks, this many when the enemy
/// has ground units reaching `LONG_CELLS` or more; asked of production
/// every `CORE_ASK_EVERY` frames when short.
const CORE_MIN: i32 = 2;
const CORE_MIN_LONG: i32 = 3;
const LONG_CELLS: i64 = 8;
const CORE_ASK_EVERY: i32 = 450;
const CORE_ASK_PRIORITY: i32 = 55;

/// cap4 item 4: production is asked for the main battle tanks the home
/// core lacks (lib.rs, after `guard`): the war factory's cheapest tank-role
/// vehicle that is no Prism or Mirage tank.
pub fn core_ask(s: usize, prod: &mut crate::production::Prod, frame: i32) {
    let g = guard_state(s);
    if g.need == 0 || g.mbt_in >= g.core_min || frame < g.next_ask {
        return;
    }
    let ty = crate::production::main_tank(prod, &tech_types());
    if ty == 0 {
        return;
    }
    g.next_ask = frame + CORE_ASK_EVERY;
    crate::production::ask(prod, ty, g.core_min - g.mbt_in, CORE_ASK_PRIORITY, OP_HOME, frame);
    g.asked += g.core_min - g.mbt_in;
}

pub struct Guard {
    pub need: i64,
    pub tech: bool,
    pub tanks_in: i32,
    pub tank_value: i64,
    /// cap3 item 3: next frame of the candidate line.
    pub next_cand: i32,
    /// cap4 item 4: the core's floor in main battle tanks, ours at home
    /// (main battle tanks, Prism/Mirage), the enemy's ground value and its
    /// long-range ground units (reach >= `LONG_CELLS`), production asks.
    pub core_min: i32,
    pub mbt_in: i32,
    pub tech_in: i32,
    pub en_ground: i64,
    pub long_n: i32,
    pub next_ask: i32,
    pub asked: i32,
}

const MAX_SEATS: usize = 8;
static mut GUARD: [Guard; MAX_SEATS] = [const { Guard { need: 0, tech: false, tanks_in: 0, tank_value: 0, next_cand: 0, core_min: 0, mbt_in: 0, tech_in: 0, en_ground: 0, long_n: 0, next_ask: 0, asked: 0 } }; MAX_SEATS];

fn guard_state(s: usize) -> &'static mut Guard {
    // SAFETY: single-threaded module; no reference is kept across calls.
    unsafe { &mut (*(&raw mut GUARD))[s.min(MAX_SEATS - 1)] }
}

static mut TECH_TY: [i64; 2] = [-1, -1];

fn tech_types() -> [i64; 2] {
    // SAFETY: single-threaded module.
    unsafe {
        if TECH_TY[0] < 0 {
            TECH_TY = [
                TypeRef::techno_type("SREF").map_or(0, |t| t.0),
                TypeRef::techno_type("MGTK").map_or(0, |t| t.0),
            ];
        }
        TECH_TY
    }
}

/// Operations phase, before the allocation (lib.rs): the guard's budget
/// and its main battle tanks.
pub fn guard(s: usize, ops: &mut Ops, world: &WorldView, strat: &Strategy, frame: i32) {
    let g = guard_state(s);
    if world.home == 0 || frame < GUARD_FROM {
        g.need = 0;
        return;
    }
    let tech = tech_types();
    g.tech = world.enemy_units().iter().any(|e| e.ty != 0 && tech.contains(&e.ty));
    // cap4 item 4 (vera20k HomeTanks): the
    // enemy's armed ground value and its long-range ground units; the core
    // floor is `CORE_MIN` main battle tanks, `CORE_MIN_LONG` against those.
    let (mut en_ground, mut long_n) = (0i64, 0i32);
    for e in world.enemy_units() {
        if !e.armed || e.air || e.harvester {
            continue;
        }
        en_ground += i64::from(e.value);
        if i64::from(crate::squad::target::stats(e.ty).range10) >= LONG_CELLS * 10 {
            long_n += 1;
        }
    }
    g.en_ground = en_ground;
    g.long_n = long_n;
    g.core_min = if long_n > 0 { CORE_MIN_LONG } else { CORE_MIN };
    crate::exec::charge(crate::exec::COST_STEP * 3 * world.en_len as i64);
    let threat = strat.reach * if g.tech { TECH_PCT } else { 100 } / 100;
    let need = (threat - world.defense_value / 2).max(GUARD_MIN).min(world.army_value * GUARD_MOST_PCT / 100);
    g.need = need;
    let home = &mut ops.ops[OP_HOME as usize];
    if home.budget < need {
        home.budget = need;
    }
    // Main battle tanks from the pool first.
    ops.tally();
    let mut owned = ops.ops[OP_HOME as usize].owned;
    // Main battle tanks first, then Mirage / Prism tanks (user 12-19: some
    // of the home tanks may be those).
    let (mut n, mut v) = (0, 0i64);
    let mut kinds = [0i32; 2];
    for pass in 0..2 {
        for k in 0..ops.len {
            let e = ops.roster[k];
            let u = &world.own[e.idx as usize];
            let tank = u.handle == e.handle && !u.air && crate::production::class(u.ty).uroles & crate::econ::R_TANK != 0;
            if !tank || (u.ty != 0 && tech.contains(&u.ty)) != (pass == 1) {
                continue;
            }
            if e.op == OP_HOME {
                n += 1;
                v += i64::from(u.value);
                kinds[pass] += 1;
                continue;
            }
            // cap4 item 4 (vera20k HomeTanks): Prism and Mirage tanks at
            // most half of the home tanks.
            if pass == 1 && kinds[1] >= kinds[0] {
                continue;
            }
            if owned < need && e.op == super::OP_POOL && e.repair_until <= frame && u.zone == world.home_zone {
                ops.roster[k].transfer(OP_HOME, world.frame, frame);
                owned += i64::from(e.value);
                n += 1;
                v += i64::from(u.value);
                kinds[pass] += 1;
            }
        }
    }
    g.mbt_in = kinds[0];
    g.tech_in = kinds[1];
    // cap4 item 4 (vera20k HomeTanks: the core stays; when the attack goes
    // out, the tanks nearest home stay): the home's main battle tanks
    // nearest home, up to the floor, are kept from the allocation.
    let mut core = [(i64::MAX, 0i64); 4];
    for e in &ops.roster[..ops.len] {
        let u = &world.own[e.idx as usize];
        if e.op != OP_HOME || u.handle != e.handle || u.air || u.ty == 0 || tech.contains(&u.ty) || crate::production::class(u.ty).uroles & crate::econ::R_TANK == 0 {
            continue;
        }
        let d = crate::util::dist2(u.cell, world.home);
        if let Some(k) = (0..core.len()).max_by_key(|&k| core[k].0) {
            if d < core[k].0 {
                core[k] = (d, u.handle);
            }
        }
    }
    let floor = (g.core_min as usize).min(core.len());
    core.sort_unstable_by_key(|c| c.0);
    ops.core_n = 0;
    for c in core.iter().take(floor) {
        if c.1 != 0 {
            ops.core[ops.core_n] = c.1;
            ops.core_n += 1;
        }
    }
    crate::exec::charge(crate::exec::COST_STEP * 4 * ops.len as i64);
    g.tanks_in = n;
    g.tank_value = v;
    if frame >= g.next_cand {
        g.next_cand = frame + CAND_EVERY;
        tank_candidates(s, ops, world, n, need, frame);
    }
}

/// cap3 item 3: the candidate line's period, and the shares of the way
/// from home to the enemy base that make the tiers of "coming close".
const CAND_EVERY: i32 = 300;
const TIERS_PM: [i64; 3] = [250, 500, 750];

/// cap3 item 3 (user 12-19: how many main battle tanks stay home goes by
/// the size of what is coming, "near" as a share of the distance between
/// the bases): the candidates for the guard's tank count, one per tier -
/// the approaching (closing on home) enemy ground value within `TIERS_PM`
/// of the way, in our main battle tanks' mean value - and none, all, and
/// the rule's (`tanks_in`, sel). Log only: the rule's sizing is
/// unchanged; the model picks later (inbox 19).
fn tank_candidates(s: usize, ops: &Ops, world: &WorldView, tanks_in: i32, need: i64, frame: i32) {
    if cfg!(feature = "play") {
        return;
    }
    let span = world.base_span();
    let (hx, hy) = (crate::util::cx(world.home), crate::util::cy(world.home));
    let mut near = [0i64; 3];
    let mut near_n = [0i64; 3];
    let mut inside = [0i64; 3];
    for e in world.enemy_units() {
        if !e.armed || e.air || e.harvester {
            continue;
        }
        let pm = world.span_pm(e.cell, span);
        if pm < 0 {
            continue;
        }
        let (dx, dy) = (hx - crate::util::cx(e.cell), hy - crate::util::cy(e.cell));
        let closing = i64::from(e.vx) * dx + i64::from(e.vy) * dy > 0;
        for (k, t) in TIERS_PM.iter().enumerate() {
            if pm <= *t {
                inside[k] += i64::from(e.value);
                if closing {
                    near[k] += i64::from(e.value);
                    near_n[k] += 1;
                }
            }
        }
    }
    // Our main battle tanks (any operation): count and mean value.
    let (mut tn, mut tv) = (0i64, 0i64);
    for k in 0..ops.len {
        let e = ops.roster[k];
        let u = &world.own[e.idx as usize];
        if u.handle == e.handle && !u.air && crate::production::class(u.ty).uroles & crate::econ::R_TANK != 0 {
            tn += 1;
            tv += i64::from(u.value);
        }
    }
    crate::exec::charge(crate::exec::COST_STEP * 3 * (world.en_len + ops.len) as i64);
    let mean = if tn > 0 { (tv / tn).max(1) } else { 0 };
    let tanks = |v: i64| if mean > 0 { ((v + mean - 1) / mean).min(tn) } else { 0 };
    // cap4 item 4: the same tiers as D1 candidates (fam guard), with the
    // vera20k HomeTanks core (half the enemy's ground value, at least the
    // floor, at most half the army) beside them; the rule's count `sel`.
    {
        use crate::botlog::{Act, Fam, Reject};
        let g = guard_state(s);
        let core = i64::from(g.core_min);
        let half = tanks(g.en_ground / 2).max(core).min(core.max(tn / 2));
        let ks = [0, tanks(near[0]), tanks(near[1]), tanks(near[2]), half, tn, i64::from(tanks_in)];
        let mut c = [crate::engage_log::Choice::new(Fam::Guard, Act::Hold); 7];
        let mut picked = false;
        for (i, x) in c.iter_mut().enumerate() {
            x.n = ks[i];
            x.net = ks[i] - i64::from(tanks_in);
            x.val = ks[i] * mean;
            x.bud = g.en_ground;
            x.pri = i64::from(g.long_n);
            x.def = world.defense_value;
            x.en = [inside[1], near[0], near[1], near[2], g.en_ground, inside[2], near[1]][i];
            x.act = if ks[i] > 0 { Act::Hold } else { Act::Go };
            // The rule's pick: the last candidate (its own count); an
            // earlier one with the same count takes it.
            x.sel = !picked && ks[i] == i64::from(tanks_in);
            picked |= x.sel;
            x.rej = if ks[i] < i64::from(tanks_in) { Reject::Risk } else { Reject::Res };
        }
        crate::engage_log::choice(s, frame, world.home, span, &c);
    }
    crate::util::Line::new()
        .text("SC guard cand f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("span", span)
        .kv("a25", near[0])
        .kv("a50", near[1])
        .kv("a75", near[2])
        .kv("n25", near_n[0])
        .kv("n50", near_n[1])
        .kv("n75", near_n[2])
        .kv("in50", inside[1])
        .kv("tank_v", mean)
        .kv("tanks", tn)
        .kv("k0", 0)
        .kv("k25", tanks(near[0]))
        .kv("k50", tanks(near[1]))
        .kv("k75", tanks(near[2]))
        .kv("kall", tn)
        .kv("rule", i64::from(tanks_in))
        .kv("need", need)
        .kv("en_ground", guard_state(s).en_ground)
        .kv("long", i64::from(guard_state(s).long_n))
        .kv("core", i64::from(guard_state(s).core_min))
        .log();
}

/// The guard's status line.
pub fn guard_status(s: usize, ops: &Ops, frame: i32) {
    let g = guard_state(s);
    if g.need == 0 {
        return;
    }
    let home = &ops.ops[OP_HOME as usize];
    crate::util::Line::new()
        .text("SC guard f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("need", g.need)
        .kv("tech", i64::from(g.tech))
        .kv("home", home.owned)
        .kv("budget", home.budget)
        .kv("tanks", i64::from(g.tanks_in))
        .kv("tank_pct", if home.owned > 0 { g.tank_value * 100 / home.owned } else { 0 })
        .kv("mbt", i64::from(g.mbt_in))
        .kv("pm", i64::from(g.tech_in))
        .kv("core", i64::from(g.core_min))
        .kv("kept", ops.core_n as i64)
        .kv("long", i64::from(g.long_n))
        .kv("asked", i64::from(g.asked))
        .log();
}
