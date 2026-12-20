//! Event detectors: derived once per think, right after perception, from
//! data the lower layers already hold (the full-map world view, the
//! roster's kill and loss books, the squad states, the emergency level),
//! the engine events of `events.rs`, plus a few `get`s (LowPower,
//! IsDefeated, our superweapons' ChargePercent). Each compares this think
//! with the last through small handle lists of the few objects banter
//! cares about (Kirovs, spies, harvesters, MCVs, superweapon structures,
//! valuable own units). The detectors use full-map knowledge (user
//! 2026-12-06: lines need not hide what the speaker's screen would not
//! show); `triggers.rs` names what each reads.

use vera20k_sdk::prelude::*;
use vera20k_sdk::{get, name_of};

use crate::exec::{COST_GET, COST_STEP, charge};
use crate::operations::{OP_ATTACK, OP_EMERGENCY, OP_HOME, OPS, Ops};
use crate::params::p;
use crate::perception::WorldView;
use crate::strategy::{CRITICAL, NORMAL, Strategy};
use crate::tactics::{M_ADVANCE, M_ENGAGE};
use crate::util::{F_HARVESTER, F_MCV, F_REFINERY, F_YARD, Line, dist2, type_info};

use super::events::{self, EV_FIRE, EV_KILLED, EV_SPIED, EV_SW, EV_XFER, Raw, SW_I_CURTAIN, SW_I_DOMINATOR, SW_I_MUTATOR, SW_I_NUKE, SW_I_STORM};
use super::kinds::{K_AA, K_APOC, K_KIROV, K_NUKE, K_SPY, K_SW_OTHER, K_TANYA, K_WEATHER, aa_tier, first_watch, kind, sw_slot};
use super::triggers::*;

const MARKS: usize = 48;

#[derive(Clone, Copy)]
struct Mark {
    handle: i64,
    cell: i64,
}

/// A handle list rebuilt each think (old copy kept to find who vanished).
#[derive(Clone, Copy)]
struct Marks {
    m: [Mark; MARKS],
    len: usize,
}

impl Marks {
    const EMPTY: Self = Self {
        m: [Mark { handle: 0, cell: 0 }; MARKS],
        len: 0,
    };

    fn has(&self, handle: i64) -> bool {
        self.m[..self.len].iter().any(|k| k.handle == handle)
    }

    fn add(&mut self, handle: i64, cell: i64) {
        if self.len < MARKS {
            self.m[self.len] = Mark { handle, cell };
            self.len += 1;
        }
    }

    fn list(&self) -> &[Mark] {
        &self.m[..self.len]
    }
}

/// Kirov bombing runs: (Kirov, frame of its latest bomb).
const RUNS: usize = 8;

#[derive(Clone, Copy)]
struct Runs {
    r: [(i64, i32); RUNS],
}

impl Runs {
    const EMPTY: Self = Self { r: [(0, 0); RUNS] };

    /// A bomb of `kirov` at `frame`: true when it starts a new run.
    fn bomb(&mut self, kirov: i64, frame: i32) -> bool {
        let gap = p().banter_bomb_run_gap;
        if let Some(e) = self.r.iter_mut().find(|e| e.0 == kirov) {
            let new = frame - e.1 > gap;
            e.1 = frame;
            return new;
        }
        // A free slot, else the stalest.
        let mut at = 0;
        for i in 0..RUNS {
            if self.r[i].0 == 0 || frame - self.r[i].1 > gap {
                at = i;
                break;
            }
            if self.r[i].1 < self.r[at].1 {
                at = i;
            }
        }
        self.r[at] = (kirov, frame);
        true
    }
}

/// Per-seat detector memory. All zero is the start state.
#[derive(Clone, Copy)]
pub struct Watch {
    primed: bool,
    opened: bool,
    fought: bool,
    had_yard: bool,
    low_power: bool,
    alarm: bool,
    pub defeated: bool,
    had_enemies: bool,
    won: bool,
    many_harv: bool,
    /// Enemy types over `banter_spam_count` last think: 1 Apocalypse, 2 Kirov.
    spam: u8,
    side_logged: bool,
    en_kirov: Marks,
    en_air: Marks,
    own_kirov: Marks,
    en_spy: Marks,
    own_spy: Marks,
    en_harv: Marks,
    own_harv: Marks,
    en_mcv: Marks,
    en_sw: Marks,
    own_valuable: Marks,
    /// Enemy spies that entered one of our buildings (`SpiedBy`): gone,
    /// not dead.
    infiltrated: [i64; 8],
    infiltrated_at: usize,
    own_runs: Runs,
    enemy_runs: Runs,
    /// `events.rs` cursor.
    cursor: u32,
    /// Raid on our base: active, already counted, last frame an enemy
    /// group was inside, our home losses and building count at its start.
    raid: bool,
    raid_counted: bool,
    raid_seen: i32,
    raid_losses: i64,
    bld_count: usize,
    /// Our superweapons' last ChargePercent, per `events::SW_NAMES`.
    sw_pct: [i8; 6],
    launches: i32,
    retreats: i32,
    sortie_kills: i64,
    sortie_losses: i64,
    /// Sortie lines already reported: 1 breakthrough, 2 routed, 4 entered.
    sortie_flags: u8,
    activity: i64,
    activity_frame: i32,
    /// Once-triggers waiting out a gate (see `mod.rs`).
    pub pending: u64,
    pub pending_cond: [u8; 64],
    pub pending_since: [i32; 64],
}

impl Watch {
    pub const EMPTY: Self = Self {
        primed: false,
        opened: false,
        fought: false,
        had_yard: false,
        low_power: false,
        alarm: false,
        defeated: false,
        had_enemies: false,
        won: false,
        many_harv: false,
        spam: 0,
        side_logged: false,
        en_kirov: Marks::EMPTY,
        en_air: Marks::EMPTY,
        own_kirov: Marks::EMPTY,
        en_spy: Marks::EMPTY,
        own_spy: Marks::EMPTY,
        en_harv: Marks::EMPTY,
        own_harv: Marks::EMPTY,
        en_mcv: Marks::EMPTY,
        en_sw: Marks::EMPTY,
        own_valuable: Marks::EMPTY,
        infiltrated: [0; 8],
        infiltrated_at: 0,
        own_runs: Runs::EMPTY,
        enemy_runs: Runs::EMPTY,
        cursor: 0,
        raid: false,
        raid_counted: false,
        raid_seen: 0,
        raid_losses: 0,
        bld_count: 0,
        sw_pct: [0; 6],
        launches: 0,
        retreats: 0,
        sortie_kills: 0,
        sortie_losses: 0,
        sortie_flags: 0,
        activity: 0,
        activity_frame: 0,
        pending: 0,
        pending_cond: [0; 64],
        pending_since: [0; 64],
    };
}

/// The events of one pass: (trigger, condition).
pub struct Events {
    pub list: [(u8, u8); 24],
    pub len: usize,
}

impl Events {
    pub const fn new() -> Self {
        Self { list: [(0, 0); 24], len: 0 }
    }

    pub fn push(&mut self, trig: u8, cond: u8) {
        if self.len < self.list.len() && !self.list[..self.len].iter().any(|e| e.0 == trig) {
            self.list[self.len] = (trig, cond);
            self.len += 1;
        }
    }
}

fn is_enemy(world: &WorldView, house: i64) -> bool {
    house != 0 && world.enemies[..world.enemies_len].iter().any(|e| e.handle == house)
}

/// Within `r` cells of one of our buildings.
fn near_our_buildings(world: &WorldView, cell: i64, r: i32) -> bool {
    let r2 = i64::from(r) * i64::from(r);
    world.own_bld[..world.own_bld_len].iter().any(|b| dist2(b.cell, cell) <= r2)
}

/// Enemy anti-air (units or defenses) within `r` cells of `cell`.
fn enemy_aa_near(world: &WorldView, cell: i64, r: i32) -> bool {
    let r2 = i64::from(r) * i64::from(r);
    world.enemy_units().iter().any(|u| u.armed && kind(u.ty) & K_AA != 0 && dist2(u.cell, cell) <= r2)
        || world.enemy_buildings().iter().any(|b| b.defense && kind(b.ty) & K_AA != 0 && dist2(b.cell, cell) <= r2)
}

/// Binds the engine's `Killed` (and `SpiedBy`, `HouseTransferred`) to a
/// type the first time we meet it: buildings, harvesters, aircraft and
/// valuable units.
fn watch_type(ty: i64, building: bool, air: bool) {
    if first_watch(ty) {
        let info = type_info(ty);
        if building || air || info.has(F_HARVESTER) || info.cost >= p().banter_valuable_cost {
            events::bind_type(ty, building);
        }
    }
}

/// 1 when `house` plays a Soviet country, 0 another, -1 unknown. The
/// engine answers no house `Side`, so the country's name decides (the
/// Soviet countries of rules(md).ini).
fn soviet(house: i64) -> i64 {
    charge(COST_GET);
    let Ok(country) = get(House(house), Prop::Country) else { return -1 };
    let mut buf = [0u8; 32];
    match name_of(NameKind::Country, TypeRef(country).id(), &mut buf) {
        Ok(name) => i64::from(matches!(name, "Russians" | "Confederation" | "Africans" | "Arabs")),
        Err(_) => -1,
    }
}

fn log_check(what: &str, frame: i32, a: i64, b: i64) {
    if p().banter_log_events != 0 {
        Line::new()
            .text("SC banter check f=")
            .num(i64::from(frame))
            .text(" ")
            .text(what)
            .kv("a", a)
            .kv("b", b)
            .log();
    }
}

/// The engine events since this seat's last think.
fn engine_events(w: &mut Watch, house: i64, world: &WorldView, frame: i32, ev: &mut Events) {
    let primed = w.primed;
    let mut killed_own_harv = [0i64; 8];
    let mut killed_n = 0;
    w.cursor = events::since(w.cursor, |e: &Raw| {
        if !primed {
            return;
        }
        match e.kind {
            EV_FIRE => {
                if e.sub_owner == house {
                    if w.own_runs.bomb(e.subject, e.frame) {
                        ev.push(T_KIROV_BOMBING, 0);
                    }
                } else if is_enemy(world, e.sub_owner)
                    && (e.oth_owner == house || near_our_buildings(world, e.cell, p().banter_bombed_radius))
                    && w.enemy_runs.bomb(e.subject, e.frame)
                {
                    ev.push(T_KIROV_BOMBED, 0);
                }
            }
            EV_KILLED => {
                let harv = type_info(e.sub_type).has(F_HARVESTER);
                let ours = e.sub_owner == house || (e.sub_owner == 0 && w.own_harv.has(e.subject));
                if ours {
                    // An enemy Tanya's kill among the watched types is a
                    // building (her C4).
                    if kind(e.oth_type) & K_TANYA != 0 && is_enemy(world, e.oth_owner) {
                        ev.push(T_TANYA, 0);
                    }
                    if harv || w.own_harv.has(e.subject) {
                        ev.push(T_OWN_HARV_LOST, 0);
                        if killed_n < killed_own_harv.len() {
                            killed_own_harv[killed_n] = e.subject;
                            killed_n += 1;
                        }
                    }
                    return;
                }
                if e.oth_owner != house {
                    return;
                }
                let enemy = is_enemy(world, e.sub_owner) || (e.sub_owner == 0 && (w.en_harv.has(e.subject)));
                if !enemy && e.sub_owner != 0 {
                    return;
                }
                if harv || w.en_harv.has(e.subject) {
                    ev.push(T_ENEMY_HARV_KILLED, 0);
                }
                if kind(e.sub_type) & K_KIROV != 0 || w.en_kirov.has(e.subject) {
                    ev.push(T_SHOT_DOWN, DOWN_KIROV);
                } else if w.en_air.has(e.subject) {
                    ev.push(T_SHOT_DOWN, DOWN_PLANE);
                }
                // Our aircraft (not a Kirov: its bombs have their lines).
                let air = world
                    .own_units()
                    .iter()
                    .any(|u| u.handle == e.other && u.air && kind(u.ty) & K_KIROV == 0);
                if air {
                    let cond = if enemy_aa_near(world, e.cell, p().banter_strike_aa_radius) {
                        HIT_AA_BYPASSED
                    } else {
                        HIT_NO_AA
                    };
                    ev.push(T_AIR_STRIKE_HIT, cond);
                }
            }
            EV_SPIED => {
                let our_spy = e.oth_owner == house || w.own_spy.has(e.other);
                if our_spy && is_enemy(world, e.sub_owner) && type_info(e.sub_type).has(F_REFINERY) {
                    ev.push(T_SPY_STOLE, 0);
                }
                if e.sub_owner == house {
                    w.infiltrated[w.infiltrated_at % 8] = e.other;
                    w.infiltrated_at += 1;
                }
            }
            EV_SW => {
                let is = |i: usize| e.id >= 0 && e.id == events::sw_index(i);
                if e.sub_owner == house {
                    if is(SW_I_STORM) {
                        ev.push(T_OWN_STORM, 0);
                    }
                } else if is_enemy(world, e.sub_owner) && is(SW_I_CURTAIN) {
                    ev.push(T_ENEMY_CURTAIN, 0);
                } else if is_enemy(world, e.sub_owner)
                    && (is(SW_I_NUKE) || is(SW_I_STORM) || is(SW_I_DOMINATOR) || is(SW_I_MUTATOR))
                    && near_our_buildings(world, e.cell, p().banter_sw_hit_radius)
                {
                    ev.push(T_HIT_BY_SW, 0);
                }
            }
            EV_XFER => {
                // An enemy building now ours, not by mind control.
                if e.sub_owner == house && e.id != 1 && is_enemy(world, e.oth_owner) {
                    ev.push(T_CAPTURED_BLD, 0);
                }
            }
            _ => {}
        }
    });
    let _ = frame;
    // Check: an own harvester gone from the list without a Killed event
    // (docked in a refinery, in a transport, or an event we missed).
    if primed && p().banter_log_events != 0 {
        for h in w.own_harv.list() {
            if !killed_own_harv[..killed_n].contains(&h.handle)
                && !world.own_units().iter().any(|u| u.handle == h.handle)
            {
                log_check("own_harv_gone_no_killed", frame, h.handle, h.cell);
            }
        }
    }
}

pub fn run(w: &mut Watch, house: i64, world: &WorldView, ops: &Ops, strat: &Strategy, frame: i32, ev: &mut Events) {
    if !w.primed {
        w.cursor = events::cursor();
    }
    let primed = w.primed;
    if !w.side_logged && p().banter_log_events != 0 {
        w.side_logged = true;
        log_check("side", frame, house, soviet(house));
    }
    charge(COST_STEP * 2 * (world.own_len + world.en_len + world.en_bld_len + world.own_bld_len) as i64);

    // Opening (the clock).
    if !w.opened && frame >= p().banter_opening_frame {
        w.opened = true;
        ev.push(T_OPENING, 0);
    }

    // Our own fight results.
    let mut activity = 0;
    for o in 1..OPS {
        activity += ops.ops[o].kills + ops.ops[o].losses;
    }
    if activity > 0 && !w.fought {
        w.fought = true;
        ev.push(T_FIRST_CONTACT, 0);
    }
    if activity != w.activity {
        w.activity = activity;
        w.activity_frame = frame;
    } else if frame - w.activity_frame >= p().banter_stalemate_frames && p().banter_stalemate_frames > 0 {
        w.activity_frame = frame;
        ev.push(T_STALEMATE, 0);
    }

    // Engine events (with last think's handle lists).
    engine_events(w, house, world, frame, ev);

    // Enemy units: Kirovs, spies, harvesters, MCVs.
    let mut kirovs = Marks::EMPTY;
    let mut new_kirov = false;
    let mut threat = 0i64;
    let mut spies = Marks::EMPTY;
    let mut harvs = Marks::EMPTY;
    let mut mcvs = Marks::EMPTY;
    let mut air = Marks::EMPTY;
    let mut harv_per_owner = [0u16; 32];
    let mut apoc_per_owner = [0u16; 32];
    let mut kirov_per_owner = [0u16; 32];
    for u in world.enemy_units() {
        watch_type(u.ty, false, u.air);
        let k = kind(u.ty);
        if u.air {
            air.add(u.handle, u.cell);
        }
        if k & K_APOC != 0 {
            apoc_per_owner[usize::from(u.owner) % 32] += 1;
        }
        if k & K_KIROV != 0 {
            kirov_per_owner[usize::from(u.owner) % 32] += 1;
            kirovs.add(u.handle, u.cell);
            threat += i64::from(u.value);
            new_kirov |= primed && !w.en_kirov.has(u.handle);
        }
        if u.harvester {
            harvs.add(u.handle, u.cell);
            harv_per_owner[usize::from(u.owner) % 32] += 1;
        } else if k & K_SPY != 0 {
            spies.add(u.handle, u.cell);
        } else if type_info(u.ty).has(F_MCV) {
            mcvs.add(u.handle, u.cell);
        }
    }
    if new_kirov {
        ev.push(T_ENEMY_KIROV, aa_tier(world, house, threat));
    }
    // An enemy spy gone inside our home radius, not into our buildings:
    // dead.
    if primed && world.home != 0 {
        let home_r2 = world.home_radius * world.home_radius;
        for s in w.en_spy.list() {
            if !spies.has(s.handle) && dist2(s.cell, world.home) <= home_r2 {
                if w.infiltrated.contains(&s.handle) {
                    log_check("enemy_spy_infiltrated", frame, s.handle, s.cell);
                } else {
                    ev.push(T_ENEMY_SPY_DIED, 0);
                }
            }
        }
    }
    // An enemy keeps building one type (only Apocalypse and Kirov have
    // lines): crossing banter_spam_count.
    let n = p().banter_spam_count;
    let spam = u8::from(apoc_per_owner.iter().any(|&c| i32::from(c) >= n))
        | u8::from(kirov_per_owner.iter().any(|&c| i32::from(c) >= n)) << 1;
    if primed && spam & 1 != 0 && w.spam & 1 == 0 {
        ev.push(T_ENEMY_UNIT_SPAM, SPAM_APOC);
    } else if primed && spam & 2 != 0 && w.spam & 2 == 0 {
        ev.push(T_ENEMY_UNIT_SPAM, SPAM_KIROV);
    }
    w.spam = spam;
    if primed && !w.many_harv && harv_per_owner.iter().any(|&n| i32::from(n) >= p().banter_many_harv) {
        w.many_harv = true;
        ev.push(T_ENEMY_MANY_HARV, 0);
    }

    // Our own Kirovs, harvesters, spies, MCVs and valuable units.
    let mut own_kirov = Marks::EMPTY;
    let mut own_harv = Marks::EMPTY;
    let mut own_spy = Marks::EMPTY;
    let mut valuable = Marks::EMPTY;
    for u in world.own_units() {
        watch_type(u.ty, false, u.air);
        let info = type_info(u.ty);
        let k = kind(u.ty);
        if k & K_KIROV != 0 {
            own_kirov.add(u.handle, u.cell);
            if primed && !w.own_kirov.has(u.handle) {
                ev.push(T_OWN_KIROV, 0);
            }
        }
        if k & K_SPY != 0 {
            own_spy.add(u.handle, u.cell);
        }
        if info.has(F_MCV) && primed && w.en_mcv.has(u.handle) {
            // Same handle, now ours: captured or mind-controlled.
            log_check("enemy_mcv_now_ours", frame, u.handle, u.cell);
            ev.push(T_CAPTURED_ENEMY, 0);
        }
        if info.has(F_HARVESTER) {
            own_harv.add(u.handle, u.cell);
        } else if !u.support && info.cost >= p().banter_valuable_cost {
            valuable.add(u.handle, u.cell);
        }
    }
    if primed {
        // A valuable unit of ours gone from our list and now in an enemy's
        // (same object, owner changed: mind control). Counts as a raid.
        for v in w.own_valuable.list() {
            if !valuable.has(v.handle) && world.enemy_units().iter().any(|e| e.handle == v.handle) {
                log_check("own_valuable_now_enemy", frame, v.handle, v.cell);
                ev.push(T_MIND_CONTROLLED, 0);
                ev.push(T_BASE_RAIDED, 0);
            }
        }
    }
    w.en_kirov = kirovs;
    w.en_air = air;
    w.en_spy = spies;
    w.en_harv = harvs;
    w.en_mcv = mcvs;
    w.own_kirov = own_kirov;
    w.own_harv = own_harv;
    w.own_spy = own_spy;
    w.own_valuable = valuable;

    // The attack sortie: its own kills and losses since launch.
    let atk = &ops.ops[OP_ATTACK as usize];
    if atk.launches != w.launches {
        w.launches = atk.launches;
        w.sortie_kills = atk.kills;
        w.sortie_losses = atk.losses;
        w.sortie_flags = 0;
    }
    let (k, l) = (atk.kills - w.sortie_kills, atk.losses - w.sortie_losses);
    let mode = atk.squad.mode;
    if w.sortie_flags & 1 == 0
        && (mode == M_ENGAGE || mode == M_ADVANCE)
        && k >= i64::from(p().banter_breakthrough_min)
        && k * 100 >= l * i64::from(p().banter_breakthrough_pct)
    {
        w.sortie_flags |= 1;
        ev.push(T_BREAKTHROUGH, 0);
    }
    if atk.squad.retreats != w.retreats {
        w.retreats = atk.squad.retreats;
        if w.sortie_flags & 2 == 0
            && l >= i64::from(p().banter_rout_min)
            && l * 100 >= k * i64::from(p().banter_rout_pct)
        {
            w.sortie_flags |= 2;
            ev.push(T_ROUTED, 0);
        }
    }
    if w.sortie_flags & 4 == 0 && mode == M_ENGAGE && atk.squad.centroid != 0 {
        let reach = i64::from(p().banter_base_reach);
        if world.enemies[..world.enemies_len].iter().any(|e| e.base != 0 && dist2(e.base, atk.squad.centroid) <= reach * reach) {
            w.sortie_flags |= 4;
            ev.push(T_ENTERED_BASE, 0);
        }
    }

    // Our base: a raid (enemies inside and a loss there), a heavy attack
    // (critical), held.
    let inside = world.clusters().iter().any(|c| c.eta_home == 0);
    let home_losses = ops.ops[OP_HOME as usize].losses + ops.ops[OP_EMERGENCY as usize].losses;
    if inside {
        if !w.raid {
            w.raid = true;
            w.raid_counted = false;
            w.raid_losses = home_losses;
            w.bld_count = world.own_bld_len;
        }
        w.raid_seen = frame;
    } else if w.raid && frame - w.raid_seen > p().banter_raid_clear_frames {
        w.raid = false;
    }
    if w.raid && !w.raid_counted && primed && (home_losses > w.raid_losses || world.own_bld_len < w.bld_count) {
        w.raid_counted = true;
        ev.push(T_BASE_RAIDED, 0);
    }
    if w.raid {
        // Buildings placed during the raid do not hide a loss.
        w.bld_count = w.bld_count.max(world.own_bld_len);
    }
    if !w.alarm && strat.level >= CRITICAL && inside {
        w.alarm = true;
        ev.push(T_BASE_ATTACKED, 0);
    } else if w.alarm && strat.level == NORMAL {
        w.alarm = false;
        if world.own_bld_len > 0 {
            ev.push(T_WAVE_HELD, 0);
        }
    }

    // Our buildings: types to watch, construction yards, superweapons.
    let mut yard = false;
    let mut sw_seen = [false; 6];
    for b in &world.own_bld[..world.own_bld_len] {
        watch_type(b.ty, true, false);
        yard |= type_info(b.ty).has(F_YARD);
        if let Some(i) = sw_slot(b.ty) {
            sw_seen[i] = true;
        }
    }
    // (An MCV of ours on the move is a yard packed up, not lost.)
    if w.had_yard && !yard && !world.own_units().iter().any(|u| type_info(u.ty).has(F_MCV)) {
        ev.push(T_LOST_LAST_YARD, 0);
    }
    w.had_yard = yard;
    // Our superweapon about to be ready: its ChargePercent crossing
    // banter_sw_soon_pct (handle: bit 46 | house index << 16 | type).
    for i in 0..6 {
        if !sw_seen[i] {
            w.sw_pct[i] = 0;
            continue;
        }
        let ty = events::sw_index(i);
        if ty < 0 {
            continue;
        }
        charge(COST_GET);
        let handle = (1i64 << 46) | ((house & 0xffff) << 16) | i64::from(ty);
        let Ok(pct) = get(Techno(handle), Prop::ChargePercent) else {
            continue;
        };
        let pct = pct.clamp(0, 100) as i8;
        let soon = p().banter_sw_soon_pct as i8;
        if primed && w.sw_pct[i] < soon && pct >= soon {
            log_check("own_sw_soon", frame, i as i64, i64::from(pct));
            let cond = match i {
                SW_I_NUKE => SW_NUKE,
                SW_I_STORM => SW_WEATHER,
                _ => SW_OTHER,
            };
            ev.push(T_OWN_SW_READY, cond);
        }
        w.sw_pct[i] = pct;
    }

    // Our power.
    charge(COST_GET);
    let low = get(House(house), Prop::LowPower).unwrap_or(0) != 0;
    if low && !w.low_power && primed {
        charge(COST_GET);
        ev.push(T_LOW_POWER, if soviet(house) == 1 { POWER_SOVIET } else { POWER_ANY });
    }
    w.low_power = low;

    // Enemy superweapon structures.
    let mut sw = Marks::EMPTY;
    for b in world.enemy_buildings() {
        watch_type(b.ty, true, false);
        let k = kind(b.ty);
        if k & (K_NUKE | K_WEATHER | K_SW_OTHER) == 0 {
            continue;
        }
        sw.add(b.handle, b.cell);
        if primed && !w.en_sw.has(b.handle) {
            let trig = if k & K_NUKE != 0 {
                T_ENEMY_NUKE
            } else if k & K_WEATHER != 0 {
                T_ENEMY_WEATHER
            } else {
                T_ENEMY_SW_OTHER
            };
            ev.push(trig, 0);
        }
    }
    w.en_sw = sw;

    // Victory: every enemy house we knew of is defeated.
    if world.enemies_len > 0 {
        w.had_enemies = true;
    }
    if w.had_enemies && !w.won {
        charge(COST_GET * world.enemies_len as i64);
        let all_down = world.enemies[..world.enemies_len]
            .iter()
            .all(|e| get(House(e.handle), Prop::IsDefeated).unwrap_or(0) != 0);
        if all_down {
            w.won = true;
            ev.push(T_VICTORY, 0);
        }
    }

    w.primed = true;
}
