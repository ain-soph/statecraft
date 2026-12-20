//! cap3 item 2: spawners ("mother ships") and what they launch.
//!
//! A carrier's Hornets, a Dreadnought's or Boomer's missiles, a V3's
//! rocket, a destroyer's Osprey are `Spawned=yes` aircraft of a type with
//! `Spawns=`: the mother makes new ones (`SpawnRegenRate=`), so shooting
//! them down does not end the threat; sinking the mother does (user
//! 12-19). This module
//!
//! 1. finds the enemy's mothers each think (`scan`, phase 3, before the
//!    strategy) and gives each spawned aircraft to the nearest mother of
//!    its owner that spawns its type: the threat estimates count it there
//!    (`reach_of`: the strategy's home threat skips the spawned aircraft
//!    and counts the mother with their value, from its launcher's reach);
//! 2. lists, per mother, the candidates to answer it (`tactics`): sink it
//!    with the navy, the submarines, the air force or the shore (defenses
//!    and land units whose weapons reach it), or intercept what it
//!    launched with anti-air. Every candidate goes to the log with its
//!    features (`SC mother` / `SC mother cand`), with the rule's pick
//!    (`sel=1`);
//! 3. acts on the pick: the chosen family's units in reach (+ a margin)
//!    that the claim rule lets the engagement reflexes order (general
//!    operations' units) and our defenses in reach attack the mother.
//!    The air family goes through the T1 strike (`worth`: the mother's
//!    threat is added to its worth as a target). Intercepting is C-06's
//!    (`squad::target::anti_air`), not repeated here.
//!
//! Defaults only (inbox 19): the pick is the family with the most value
//! already in reach, then value over distance; the margins are plain
//! numbers. Which answer is right is the model's to learn from the log.

use vera20k_sdk::prelude::*;
use vera20k_sdk::{Rules, name_of};

use super::Ops;
use super::claim;
use crate::exec::{COST_GET, COST_STEP, Exec, charge};
use crate::logic::{HIT_AIR, HIT_GROUND};
use crate::perception::WorldView;
use crate::util::{Line, cx, cy, dist, dist2, type_info};

const MAX_SEATS: usize = 8;
const MAX_M: usize = 8;
/// Cells past its weapon's reach a unit of the chosen family still goes
/// to attack the mother (default, not tuned).
const ENGAGE_MARGIN: i64 = 8;
/// Cells around a spawned aircraft our AA counts as able to intercept it.
const ICPT_CELLS: i64 = 10;
/// Candidate log period per mother, and line cap per seat.
const LOG_EVERY: i32 = 150;
const LOG_MOST: i32 = 600;

pub const FAM_NAVY: usize = 0;
pub const FAM_SUB: usize = 1;
pub const FAM_AIR: usize = 2;
pub const FAM_COAST: usize = 3;
pub const FAM_AA: usize = 4;
const FAMS: usize = 5;
const FAM_NAMES: [&str; FAMS] = ["navy", "sub", "air", "coast", "aa"];

// ------------------------------------------------------------ type facts

const T_SPAWNED: u8 = 1;
const T_NAVAL: u8 = 2;
const T_UNDER: u8 = 4;

#[derive(Clone, Copy)]
struct Facts {
    ty: i64,
    flags: u8,
    /// What it spawns (0: none) and how many it keeps.
    spawns: i64,
    number: i32,
}

const FACTS_EMPTY: Facts = Facts { ty: 0, flags: 0, spawns: 0, number: 0 };
const FACTS: usize = 128;
static mut FACT: [Facts; FACTS] = [FACTS_EMPTY; FACTS];

fn yes(name: &str, key: &str) -> bool {
    let mut v = [0u8; 16];
    Rules::get(name, key, &mut v).ok().and_then(|t| crate::logic::ini_bool(t.split(';').next().unwrap_or(""))) == Some(true)
}

fn read_facts(ty: i64) -> Facts {
    let mut buf = [0u8; 32];
    let name = name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut buf).unwrap_or("");
    let mut f = Facts { ty, ..FACTS_EMPTY };
    if name.is_empty() {
        return f;
    }
    if yes(name, "Spawned") {
        f.flags |= T_SPAWNED;
    }
    if yes(name, "Naval") {
        f.flags |= T_NAVAL;
    }
    if yes(name, "Underwater") {
        f.flags |= T_UNDER;
    }
    let mut v = [0u8; 32];
    if let Ok(t) = Rules::get(name, "Spawns", &mut v) {
        let s = t.split(';').next().unwrap_or("").trim();
        if !s.is_empty() && !s.eq_ignore_ascii_case("none") {
            f.spawns = TypeRef::techno_type(s).map_or(0, |t| t.0);
        }
    }
    if f.spawns != 0 {
        let mut n = [0u8; 16];
        f.number = Rules::get(name, "SpawnsNumber", &mut n).ok().and_then(|t| t.split(';').next().unwrap_or("").trim().parse().ok()).unwrap_or(1);
    }
    f
}

fn facts(ty: i64) -> Facts {
    if ty == 0 {
        return FACTS_EMPTY;
    }
    // SAFETY: single-threaded; no reference outlives this call.
    let cache = unsafe { &mut *(&raw mut FACT) };
    let mut at = (ty as u64 as usize).wrapping_mul(2654435761) % FACTS;
    for _ in 0..FACTS {
        if cache[at].ty == ty {
            return cache[at];
        }
        if cache[at].ty == 0 {
            charge(COST_GET * 6);
            cache[at] = read_facts(ty);
            return cache[at];
        }
        at = (at + 1) % FACTS;
    }
    read_facts(ty)
}

// ----------------------------------------------------------------- state

#[derive(Clone, Copy)]
pub struct Mother {
    pub handle: i64,
    pub ty: i64,
    pub cell: i64,
    pub owner: u8,
    /// Its own value, and the value and count of its spawned aircraft in
    /// the air now.
    pub value: i64,
    pub sp_val: i64,
    pub sp_n: i32,
    pub sp_hp: i64,
    /// Launcher reach, cells.
    pub reach: i64,
    /// What the estimates count: its value and its spawned aircraft's.
    pub threat: i64,
    pub next_log: i32,
}

const MOTHER_EMPTY: Mother = Mother { handle: 0, ty: 0, cell: 0, owner: 0, value: 0, sp_val: 0, sp_n: 0, sp_hp: 0, reach: 0, threat: 0, next_log: 0 };

#[derive(Clone, Copy)]
struct Fam {
    n: i32,
    val: i64,
    dmin: i64,
    inr: i32,
    vinr: i64,
    /// Value the pick would order now (claimable, within reach plus
    /// `ENGAGE_MARGIN`; the air force's all of it: T1 decides).
    act: i64,
    spd: i32,
    /// cap4 item 6: ships and submarines beyond that, on the mother's
    /// water, that nothing else commands (`claim` RETASK): sent to hunt it.
    hunt: i64,
}

const FAM_EMPTY: Fam = Fam { n: 0, val: 0, dmin: 0, inr: 0, vinr: 0, act: 0, spd: 0, hunt: 0 };

pub struct State {
    m: [Mother; MAX_M],
    n: usize,
    /// Spawned aircraft given to a mother this think, and with none.
    pub given: i32,
    pub orphans: i32,
    /// Counters: candidate lines, picks per family, attack orders.
    pub lines: i32,
    pub picks: [i32; FAMS + 1],
    pub orders: i32,
    pub tower_orders: i32,
    /// cap4 item 6: hunt orders (ships sent from beyond reach).
    pub hunts: i32,
}

const STATE_EMPTY: State = State { m: [MOTHER_EMPTY; MAX_M], n: 0, given: 0, orphans: 0, lines: 0, picks: [0; FAMS + 1], orders: 0, tower_orders: 0, hunts: 0 };
static mut STATES: [State; MAX_SEATS] = [STATE_EMPTY; MAX_SEATS];

fn state(s: usize) -> &'static mut State {
    // SAFETY: single-threaded module; no reference is kept across calls.
    unsafe { &mut (*(&raw mut STATES))[s.min(MAX_SEATS - 1)] }
}

/// Launcher reach of `ty`, cells (its primary's range; 0 unknown).
fn reach(ty: i64) -> i64 {
    i64::from(crate::squad::target::stats(ty).range10.max(0) / 10)
}

// ------------------------------------------------------------------ scan

/// Phase 3, before the strategy: the enemy's mothers and their spawned
/// aircraft.
pub fn scan(s: usize, world: &WorldView, _frame: i32) {
    let st = state(s);
    let mut next = [MOTHER_EMPTY; MAX_M];
    let mut n = 0;
    for e in world.enemy_units() {
        let f = facts(e.ty);
        if f.spawns == 0 || e.hp <= 0 || n == MAX_M {
            continue;
        }
        let old = st.m[..st.n].iter().find(|m| m.handle == e.handle).map_or(0, |m| m.next_log);
        next[n] = Mother { handle: e.handle, ty: e.ty, cell: e.cell, owner: e.owner, value: i64::from(e.value), reach: reach(e.ty), next_log: old, ..MOTHER_EMPTY };
        n += 1;
    }
    charge(COST_STEP * 2 * world.en_len as i64);
    st.given = 0;
    st.orphans = 0;
    for e in world.enemy_units() {
        if !e.air || facts(e.ty).flags & T_SPAWNED == 0 {
            continue;
        }
        // The nearest mother of its owner that spawns its type, else the
        // nearest of its owner.
        let pick = next[..n].iter().enumerate().filter(|(_, m)| m.owner == e.owner).min_by_key(|(_, m)| (i64::from(facts(m.ty).spawns != e.ty), dist2(m.cell, e.cell))).map(|(k, _)| k);
        match pick {
            Some(k) => {
                next[k].sp_n += 1;
                next[k].sp_val += i64::from(e.value);
                next[k].sp_hp += i64::from(e.hp);
                st.given += 1;
            }
            None => st.orphans += 1,
        }
    }
    charge(COST_STEP * (2 + n as i64) * world.en_len as i64);
    for m in next[..n].iter_mut() {
        m.threat = m.value + m.sp_val;
    }
    st.m = next;
    st.n = n;
}

/// For the strategy's home threat: `None` for a spawned aircraft given
/// to a mother (its value is the mother's); for a mother, `(extra value,
/// cells its launcher takes off the distance)`; otherwise `(0, 0)`.
pub fn reach_of(s: usize, e: &crate::perception::EnemyUnit) -> Option<(i64, i64)> {
    let st = state(s);
    if e.air && facts(e.ty).flags & T_SPAWNED != 0 && st.m[..st.n].iter().any(|m| m.owner == e.owner) {
        return None;
    }
    Some(st.m[..st.n].iter().find(|m| m.handle == e.handle).map_or((0, 0), |m| (m.sp_val, m.reach)))
}

/// T1's target worth bonus: the mother's spawned aircraft value (any
/// seat that sees it as a mother; 0 for anything else).
pub fn worth(handle: i64) -> i64 {
    // SAFETY: single-threaded module.
    let all = unsafe { &*(&raw const STATES) };
    for st in all.iter() {
        if let Some(m) = st.m[..st.n].iter().find(|m| m.handle == handle) {
            return m.sp_val;
        }
    }
    0
}

// --------------------------------------------------------------- tactics

/// The family of our unit `u` against a mother (`None`: not a candidate).
fn family(u: &crate::perception::OwnUnit) -> Option<usize> {
    if u.hp <= 0 || u.carried || u.support || u.hits & HIT_GROUND == 0 {
        return None;
    }
    let f = facts(u.ty);
    if f.flags & T_SPAWNED != 0 {
        return None;
    }
    if f.flags & T_NAVAL != 0 {
        return Some(if f.flags & T_UNDER != 0 { FAM_SUB } else { FAM_NAVY });
    }
    if u.air {
        return Some(FAM_AIR);
    }
    Some(FAM_COAST)
}

/// The interceptor family depends on the aircraft owner, not on the
/// individual launcher. Build it once per owner in a tactics pass.
fn interceptors(world: &WorldView, owner: u8) -> Fam {
    let mut ids = [0u16; crate::perception::MAX_EN];
    let mut n = 0;
    for (i, e) in world.enemy_units().iter().enumerate() {
        if e.air && e.owner == owner && facts(e.ty).flags & T_SPAWNED != 0 {
            ids[n] = i as u16;
            n += 1;
        }
    }
    // A small flight costs less to inspect directly than to initialize
    // the tile table. Only the bounded path scans individual aircraft.
    if n <= 8 {
        let mut points = [(0, 0); 8];
        for (p, &i) in points.iter_mut().zip(&ids[..n]) {
            let c = world.en[i as usize].cell;
            *p = (cx(c), cy(c));
        }
        return in_range(world, |x, y| {
            crate::squad::intercept::flight_distance(&points[..n], x, y, ICPT_CELLS)
        });
    }
    dense_interceptors(world, &ids[..n])
}

#[inline(never)]
fn dense_interceptors(world: &WorldView, ids: &[u16]) -> Fam {
    use crate::squad::intercept::{Air, OTHER};
    let mut air = Air::<{ crate::perception::MAX_EN }>::EMPTY;
    for &i in ids {
        let cell = world.en[i as usize].cell;
        air.add(OTHER, cx(cell), cy(cell), i as usize);
    }
    in_range(world, |x, y| air.nearest_floor(OTHER, x, y, ICPT_CELLS))
}

fn in_range(world: &WorldView, nearest: impl Fn(i64, i64) -> Option<i64>) -> Fam {
    let mut f = Fam { dmin: i64::MAX, spd: i32::MAX, ..FAM_EMPTY };
    for u in world.own_units() {
        if u.hp <= 0 || u.carried || u.hits & HIT_AIR == 0 { continue; }
        if let Some(d) = nearest(cx(u.cell), cy(u.cell)) {
            f.n += 1;
            f.val += i64::from(u.value);
            f.dmin = f.dmin.min(d);
            if d <= reach(u.ty) {
                f.inr += 1;
                f.vinr += i64::from(u.value);
            }
        }
    }
    f
}

/// Tactics pass, after the engagement lane: candidates per mother, the
/// log, and the pick's attack orders.
pub fn tactics(s: usize, _ops: &Ops, world: &WorldView, exec: &mut Exec, frame: i32) {
    let st = state(s);
    if st.n == 0 {
        return;
    }
    let home = world.home;
    let mut by_owner = [None; crate::perception::MAX_ENEMIES];
    for k in 0..st.n {
        let m = st.m[k];
        // The mother's water body, read on first need (`hunter`).
        let mut mw = i64::MIN;
        let mut fam = [FAM_EMPTY; FAMS];
        for f in fam.iter_mut() {
            f.dmin = i64::MAX;
            f.spd = i32::MAX;
        }
        for u in world.own_units() {
            let Some(c) = family(u) else { continue };
            let d = dist(u.cell, m.cell);
            let r = reach(u.ty);
            // Land units count for the shore only within reach + margin.
            if c == FAM_COAST && d > r + ENGAGE_MARGIN {
                continue;
            }
            let f = &mut fam[c];
            f.n += 1;
            f.val += i64::from(u.value);
            f.dmin = f.dmin.min(d);
            f.spd = f.spd.min(u.speed.max(1));
            if d <= r {
                f.inr += 1;
                f.vinr += i64::from(u.value);
            }
            // counted as the orders below give them.
            if c == FAM_AIR {
                f.act += i64::from(u.value);
            } else {
                match order_role(u, c, d, r, m.cell, &mut mw) {
                    ROLE_ACT => f.act += i64::from(u.value),
                    ROLE_HUNT => f.hunt += i64::from(u.value),
                    _ => {}
                }
            }
        }
        // Our defenses that reach it (the shore).
        let mut towers = 0;
        for b in &world.own_bld[..world.own_bld_len] {
            if !b.defense || b.hp <= 0 || type_info(b.ty).hits & HIT_GROUND == 0 {
                continue;
            }
            let d = dist(b.cell, m.cell);
            if d <= reach(b.ty) {
                let f = &mut fam[FAM_COAST];
                f.n += 1;
                f.inr += 1;
                f.val += i64::from(b.cost) * i64::from(b.hp) / 100;
                f.vinr += i64::from(b.cost) * i64::from(b.hp) / 100;
                f.act += i64::from(b.cost) * i64::from(b.hp) / 100;
                f.dmin = f.dmin.min(d);
                towers += 1;
            }
        }
        // Intercepting what it launched: our units hitting air near its
        // spawned aircraft (C-06 fires them).
        if m.sp_n > 0 {
            fam[FAM_AA] = *by_owner[m.owner as usize].get_or_insert_with(|| interceptors(world, m.owner));
        }
        charge(COST_STEP * 4 * (world.own_len + world.own_bld_len) as i64 + COST_STEP * (world.own_len * world.en_len) as i64 / 8);
        // The rule's pick (defaults): of the families this module orders
        // (navy, submarines, shore), one it can send now, with the most
        // value in reach, then to send, then value over distance; else the
        // air force (T1 strikes on its own, the mother's worth raised by
        // `worth` whatever the pick); else intercept; else none.
        let key = |f: &Fam| (f.vinr, f.act, f.val * 100 / (f.dmin.min(1000) + 10));
        let mut pick = FAMS;
        // cap4 item 6 (the navy and the air force go for the
        // carriers and Dreadnoughts first): ships that can hunt it count.
        for c in [FAM_NAVY, FAM_SUB] {
            fam[c].act += fam[c].hunt;
        }
        for c in [FAM_NAVY, FAM_SUB, FAM_COAST] {
            if fam[c].act > 0 && (pick == FAMS || key(&fam[c]) > key(&fam[pick])) {
                pick = c;
            }
        }
        if pick == FAMS && fam[FAM_AIR].n > 0 {
            pick = FAM_AIR;
        }
        if pick == FAMS && fam[FAM_AA].n > 0 {
            pick = FAM_AA;
        }
        // Candidates and orders every `LOG_EVERY` frames per mother.
        if frame < m.next_log {
            continue;
        }
        st.m[k].next_log = frame + LOG_EVERY;
        if st.lines < LOG_MOST {
            st.picks[pick] += 1;
            log_mother(s, &m, home, world, towers, frame);
            for (c, f) in fam.iter().enumerate() {
                Line::new()
                    .text("SC mother cand f=")
                    .num(i64::from(frame))
                    .kv("seat", s as i64)
                    .kv("m", m.handle)
                    .text(" fam=")
                    .text(FAM_NAMES[c])
                    .kv("n", i64::from(f.n))
                    .kv("val", f.val)
                    .kv("dmin", if f.n > 0 { f.dmin } else { -1 })
                    .kv("inr", i64::from(f.inr))
                    .kv("vinr", f.vinr)
                    .kv("act", f.act)
                    .kv("spd", if f.n > 0 && f.spd < i32::MAX { i64::from(f.spd) } else { -1 })
                    .kv("hunt", f.hunt)
                    .kv("sel", i64::from(c == pick))
                    .log();
            }
            st.lines += 1 + FAMS as i32;
            d1_mother(s, &m, &fam, pick, frame);
        }
        // The pick's orders (the air force and intercepting are T1's and
        // C-06's).
        if !matches!(pick, FAM_NAVY | FAM_SUB | FAM_COAST) {
            continue;
        }
        for u in world.own_units() {
            if family(u) != Some(pick) {
                continue;
            }
            let d = dist(u.cell, m.cell);
            match order_role(u, pick, d, reach(u.ty), m.cell, &mut mw) {
                ROLE_ACT => {
                    exec.issue(u.handle, Command::Attack, m.handle, frame, false);
                    st.orders += 1;
                }
                ROLE_HUNT => {
                    // cap4 item 6: an uncommanded ship on its water hunts it.
                    exec.issue(u.handle, Command::Attack, m.handle, frame, false);
                    st.hunts += 1;
                }
                _ => {}
            }
        }
        if pick == FAM_COAST {
            for b in &world.own_bld[..world.own_bld_len] {
                if b.defense && b.hp > 0 && type_info(b.ty).hits & HIT_GROUND != 0 && dist(b.cell, m.cell) <= reach(b.ty) {
                    exec.issue(b.handle, Command::Attack, m.handle, frame, true);
                    st.tower_orders += 1;
                }
            }
        }
        charge(COST_STEP * 2 * (world.own_len + world.own_bld_len) as i64);
    }
}

/// what the answer orders a unit of (ship, submarine or
/// shore) family `c` at distance `d` with reach `r` to do: within reach
/// plus the margin, fire (REFLEX), else nothing; beyond it, a ship or
/// submarine that may hunt and stands still hunts. The count and the
/// orders both use it, so the budget is what is ordered.
const ROLE_NONE: u8 = 0;
const ROLE_ACT: u8 = 1;
const ROLE_HUNT: u8 = 2;

fn order_role(u: &crate::perception::OwnUnit, c: usize, d: i64, r: i64, at: i64, mw: &mut i64) -> u8 {
    if d <= r + ENGAGE_MARGIN {
        if claim::may_unit(u, claim::REFLEX) { ROLE_ACT } else { ROLE_NONE }
    } else if matches!(c, FAM_NAVY | FAM_SUB) && !u.moving && hunter(u, at, mw) {
        ROLE_HUNT
    } else {
        ROLE_NONE
    }
}

/// cap4 item 6: a ship or submarine nothing commands (claim RETASK: the
/// pool, or an attacking operation fighting at its target) on the same
/// water body as the mother at `at` (`mw` caches the mother's).
fn hunter(u: &crate::perception::OwnUnit, at: i64, mw: &mut i64) -> bool {
    if !claim::may_unit(u, claim::RETASK) {
        return false;
    }
    if *mw == i64::MIN {
        *mw = crate::squad::push::water(at);
    }
    *mw >= 0 && crate::squad::push::water(u.cell) == *mw
}

/// cap4 item 6: the answer to a mother as a D1 think, one
/// candidate per family (navy and submarines `naval`, air `air`, shore and
/// AA `defend`): n units, val their value, bud the value it would order
/// now (hunters included), pri units in reach, def the nearest's distance,
/// en the mother's threat (itself and what it launched), net the value in
/// reach; the rule's pick `sel`.
fn d1_mother(s: usize, m: &Mother, fam: &[Fam; FAMS], pick: usize, frame: i32) {
    if cfg!(feature = "play") {
        return;
    }
    use crate::botlog::{Act, Fam as F, Reject};
    let fams = [F::Naval, F::Naval, F::Air, F::Defend, F::Defend];
    let mut c = [crate::engage_log::Choice::new(F::Naval, Act::Hold); FAMS];
    for (i, f) in fam.iter().enumerate() {
        let x = &mut c[i];
        x.fam = fams[i];
        x.act = if f.act > 0 { Act::Go } else { Act::Hold };
        x.n = i64::from(f.n);
        x.val = f.val;
        x.bud = f.act;
        x.pri = i64::from(f.inr);
        x.def = if f.n > 0 { f.dmin } else { -1 };
        x.en = m.threat;
        x.net = f.vinr;
        x.sel = i == pick;
        x.rej = if f.n == 0 { Reject::Res } else { Reject::Low };
    }
    crate::engage_log::choice(s, frame, m.cell, 0, &c);
}

fn log_mother(s: usize, m: &Mother, home: i64, world: &WorldView, towers: i32, frame: i32) {
    let mut buf = [0u8; 32];
    let name = name_of(NameKind::TechnoType, TypeRef(m.ty).id(), &mut buf).unwrap_or("?");
    // Where it stands between the bases (permille of home - enemy base).
    let base = world.enemies.get(m.owner as usize).map_or(0, |e| e.base);
    let span = if home != 0 && base != 0 { dist(home, base).max(1) } else { 0 };
    let f = facts(m.ty);
    Line::new()
        .text("SC mother f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("m", m.handle)
        .text(" ty=")
        .text(name)
        .text(" at=")
        .num(cx(m.cell))
        .text(",")
        .num(cy(m.cell))
        .kv("own", m.value)
        .kv("sp_n", i64::from(m.sp_n))
        .kv("sp_val", m.sp_val)
        .kv("sp_hp", m.sp_hp)
        .kv("sp_max", i64::from(f.number))
        .kv("reach", m.reach)
        .kv("threat", m.threat)
        .kv("uw", i64::from(f.flags & T_UNDER != 0))
        .kv("home_d", if home != 0 { dist(home, m.cell) } else { -1 })
        .kv("home_pm", if span > 0 { dist(home, m.cell) * 1000 / span } else { -1 })
        .kv("towers", i64::from(towers))
        .log();
}

/// Status line (log builds).
pub fn status(s: usize, frame: i32) {
    let st = state(s);
    if st.lines == 0 && st.n == 0 {
        return;
    }
    let mut l = Line::new();
    l
        .text("SC mother st f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("mothers", st.n as i64)
        .kv("given", i64::from(st.given))
        .kv("orphans", i64::from(st.orphans))
        .kv("orders", i64::from(st.orders))
        .kv("towers", i64::from(st.tower_orders))
        .kv("hunts", i64::from(st.hunts));
    for (c, name) in FAM_NAMES.iter().enumerate() {
        l.kv(name, i64::from(st.picks[c]));
    }
    l.kv("none", i64::from(st.picks[FAMS])).log();
}
