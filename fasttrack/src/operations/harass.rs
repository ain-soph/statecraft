//! Harvester raids: a few fast vehicles hit enemy harvesters that stand
//! away from the enemy's army and defenses, leave when the local odds turn,
//! and wait `harass_cooldown` before the next raid.
//! Next (DESIGN.md): oil derricks, lone buildings, expansions, air and
//! infiltration raids.
//!
//! r2: in r1 nearly every raid ended as a "retreat": a killed (or docked)
//! harvester with no other one near also set the retreat mode, and the
//! odds counted the whole operation (the units waiting at home too).
//! Now only the raiders count, the odds are judged once they are at the
//! target (on the way only a rout turns them), and a finished raid comes
//! home as a return, not a retreat.

use super::{OP_HARASS, Ops};
use crate::exec::{COST_STEP, Exec, charge};
use crate::params::p;
use crate::perception::WorldView;
use crate::strategy::Strategy;
use crate::tactics::{self, M_ENGAGE, M_IDLE, M_RETREAT};
use crate::util::{Line, dist2};
use vera20k_sdk::prelude::*;

/// The best harvester to raid for a squad worth `value` at `from`.
fn choose(world: &WorldView, from: i64, value: i64) -> (i64, i64) {
    let p = p();
    let mut best = (i64::MAX, 0i64, 0i64);
    for e in world.enemy_units() {
        if !e.harvester || e.cloaked {
            continue;
        }
        let (units, defenses) = world.enemy_value_near(e.cell, 8, i64::from(p.defense_weight_pct));
        if (units + defenses) * 100 > value * i64::from(p.harass_danger_pct) {
            continue;
        }
        let d = dist2(from, e.cell);
        if d < best.0 {
            best = (d, e.handle, e.cell);
        }
    }
    charge(COST_STEP * world.en_len as i64 * 4);
    (best.1, best.2)
}

pub fn plan(ops: &mut Ops, world: &WorldView, _strat: &mut Strategy, frame: i32) {
    let p = p();
    let op = &mut ops.ops[OP_HARASS as usize];
    let sq = &mut op.squad;
    sq.rally = world.home;
    let alive = sq.target != 0 && world.enemy_units().iter().any(|e| e.handle == sq.target);
    if sq.mode == M_ENGAGE && !alive {
        // Next harvester nearby, else home.
        let (h, c) = choose(world, sq.centroid, sq.value);
        if h != 0 && dist2(c, sq.centroid) <= 30 * 30 {
            sq.target = h;
            sq.goal = c;
        } else {
            sq.target = 0;
            sq.stand_down(M_RETREAT, frame);
        }
        return;
    }
    if sq.mode != M_IDLE
        || op.paused
        || frame < op.cooldown_until
        || op.owned_units < p.harass_min_units
        || world.home == 0
    {
        return;
    }
    // The raiders' value (the squad measures only them; before the first
    // pass, the operation's).
    let value = if sq.value > 0 { sq.value } else { op.owned };
    let (h, c) = choose(world, world.home, value);
    if h == 0 {
        return;
    }
    sq.target = h;
    sq.goal = c;
    sq.set_mode(M_ENGAGE, frame);
    op.launches += 1;
    if op.launches <= 8 {
        Line::new()
            .text("SC: frame ")
            .num(i64::from(frame))
            .text(" raid ")
            .num(i64::from(op.launches))
            .kv("units", i64::from(op.owned_units))
            .text(" harvester at ")
            .cell(c)
            .log();
    }
}

pub fn tactics(ops: &mut Ops, world: &WorldView, _strat: &mut Strategy, exec: &mut Exec, frame: i32) {
    let p = p();
    let members = ops.members(OP_HARASS, frame);
    let op = &mut ops.ops[OP_HARASS as usize];
    let sq = &mut op.squad;
    // Only the first `harass_max_units` raid; the rest wait at home.
    let raiders = &members[..members.len().min(p.harass_max_units.max(1) as usize)];
    sq.measure(world, raiders);
    if members.is_empty() {
        return;
    }
    match sq.mode {
        M_ENGAGE => {
            let at = if sq.centroid != 0 { sq.centroid } else { sq.goal };
            let ratio = world.local_ratio(at, i64::from(p.fight_radius), sq.value, i64::from(p.defense_weight_pct));
            sq.ratio = ratio;
            let near = i64::from(p.fight_radius) + 4;
            let arrived = sq.goal != 0 && dist2(at, sq.goal) <= near * near;
            let limit = if arrived { p.retreat_pct } else { p.rout_pct };
            if ratio < i64::from(limit) {
                tactics::log_retreat("harass", frame, sq, sq.value);
                sq.retreat(frame);
                op.cooldown_until = frame + p.harass_cooldown;
                return;
            }
            // Follow the harvester.
            if let Some(e) = world.enemy_units().iter().find(|e| e.handle == sq.target) {
                sq.goal = e.cell;
            }
            for &i in raiders {
                let u = &world.own[i as usize];
                if u.hp > 0 && crate::tactics::hits(u, false) {
                    exec.issue(u.handle, Command::Attack, sq.target, frame, false);
                }
            }
        }
        M_RETREAT => {
            if tactics::retreat(sq, world, members, exec, frame) {
                sq.set_mode(M_IDLE, frame);
            }
        }
        _ => {}
    }
}
