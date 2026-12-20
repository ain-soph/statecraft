//! ft/y-aa (FASTTRACK §4e lane Y; user 12-19, inbox 9): anti-air.
//!
//! The user's doctrine (inbox 9, verbatim in the checkpoint): a few fixed
//! AA defenses (Allied Patriots, Soviet flak cannons, Yuri's Gattling
//! cannon) and mobile AA as the main force (Allied IFVs and Rocketeers,
//! Soviet Flak Tracks, Yuri's Gattling tanks); the more the enemy raids
//! from the air, the more mobile AA; when it is judged safe, the mobile AA
//! goes out ahead and intercepts on the way, it need not stay at home.
//!
//! One operation (`OP_AA`) owns the mobile AA:
//! - home (Y-01, Y-02): stations beside the key buildings (yard, war
//!   factory, barracks, battle lab) and those bombed lately, pushed 4-6
//!   cells toward where the air comes from; it fires at enemy aircraft in
//!   reach. Readiness by threat, not by sight (parked note §4, 36 mirror
//!   games): an enemy that can build Kirovs, its battle lab seen or past
//!   frame 15,000, means T = max(3, Kirovs remembered) Kirovs to kill
//!   before the first bomb: about 7.4 damage a frame for three (here: the
//!   air's health over `KILL_FRAMES`). The need grows with each raid.
//! - escort (Y-03): a share of mobile AA follows the main attack.
//! - interceptors (Y-04, Y-05): an enemy air group on its way to us (its
//!   `Target`, else its track extrapolated, not assumed straight) is met on
//!   its way when our group gets there first, within `INTERCEPT_MAX` of
//!   home, and nothing dangerous (enemy ground force or defenses) stands on
//!   the route or at the meeting point; otherwise the group stays home in
//!   the defense cover.
//! - ships (Y-06): Aegis cruisers and Sea Scorpions guard the naval yard;
//!   their fire counts only for threats within `SHIP_CELLS` of the ship or
//!   the yard.
//!
//! Production: the operation only adds demand (`production::ask`) for
//! the mobile AA it lacks; the E lane's spending governance (`econ_e`) is
//! untouched (mobile AA counts as army spending there). Fixed AA stays
//! with production's own rule, capped at a few (`fixed_cap`) and placed
//! toward the incoming air (`tower_anchor`).

use vera20k_sdk::prelude::*;
use vera20k_sdk::{Rules, get, name_of};

use super::{OP_AA, OP_ATTACK, Ops};
use crate::exec::{COST_GET, COST_STEP, Exec, charge};
use crate::logic::{HIT_AIR, WEAPON_KEYS};
use crate::params::{parse_int, parse_pct};
use crate::perception::{OwnUnit, WorldView};
use crate::production::{self, Prod};
use crate::util::{F_FACTORY, F_YARD, Line, cell_at, cx, cy, dist, dist2, toward, type_info};

const MAX_SEATS: usize = 8;
const MAX_M: usize = 48;
const MAX_GROUPS: usize = 6;
const MAX_STATIONS: usize = 8;
const MAX_BOMBED: usize = 6;
const MAX_BLD: usize = 96;

/// Readiness (parked note §4): from this frame, or the enemy's battle lab
/// seen, an enemy able to build Kirovs means at least `KIROV_MIN` of them.
const READY_FRAME: i32 = 15_000;
const KIROV_MIN: i64 = 3;
/// Air health to kill in this many frames: three Kirovs (6,000) need
/// 7.4 a frame (the analysis' threshold for whole waves shot down).
const KILL_FRAMES: i64 = 810;
/// Each raid within `RAID_MEMORY` frames raises the need by this share,
/// up to `RAID_MOST_PCT` (user: "空袭多，那就多造").
const RAID_STEP_PCT: i64 = 25;
const RAID_MOST_PCT: i64 = 200;
const RAID_MEMORY: i32 = 9000;
/// Fixed AA: a few (user: "少量"), one more for every two raids, up to the
/// D lane's class cap.
const FIXED_BASE: i64 = 2;
/// Stations: pushed this far toward the incoming air from the building.
const PUSH_CELLS: i64 = 5;
/// A member fires at aircraft within its reach plus this.
const ENGAGE_MARGIN: i64 = 4;
/// Escort: this share of the main attack's units (at least `ESCORT_MIN`)
/// while the enemy has air (Y-03).
const ESCORT_PCT: i64 = 25;
const ESCORT_MIN: i64 = 2;
/// Interception (Y-04): the meeting point at most this far from home, at
/// least `INTERCEPT_MIN` out (closer is the home station's job); our
/// group there this many frames before the enemy; danger is enemy ground
/// force or defense within `DANGER_CELLS` of the route over
/// `DANGER_PCT` of our group's value (at least `DANGER_FLOOR`).
const INTERCEPT_MAX: i64 = 40;
const INTERCEPT_MIN: i64 = 10;
const LEAD_FRAMES: i64 = 60;
/// (smoke Y-04-danger: 8 let the group meet the Kirovs 8.5 cells from 6 Rhinos and a Tesla coil; all 8 HTKs died.)
const DANGER_CELLS: i64 = 12;
const DANGER_PCT: i64 = 30;
const DANGER_FLOOR: i64 = 500;
const INTERCEPT_MAX_FRAMES: i32 = 2400;
/// Our interceptors' fire at least this share of what the group needs
/// (away from the fixed AA; smoke Y-04: 4 HTKs, 76%, lost three to the
/// Kirovs' bombs and killed none; the home AA with 160% shot all three).
const INTERCEPT_FIRE_PCT: i64 = 150;
/// Ships count for threats within this many cells (Y-06).
const SHIP_CELLS: i64 = 12;
const SHIPS_MOST: i64 = 4;

pub const R_HOME: u8 = 0;
pub const R_ESCORT: u8 = 1;
pub const R_ICPT: u8 = 2;
pub const R_SHIP: u8 = 3;
const ROLE_NAMES: [&str; 4] = ["home", "escort", "icpt", "ship"];

// ----------------------------------------------------------- unit types

const N_TY: usize = 8;
const TY_FV: usize = 0;
const TY_HTK: usize = 1;
const TY_JJ: usize = 2;
const TY_YTNK: usize = 3;
const TY_AEGIS: usize = 4;
const TY_HYD: usize = 5;
const TY_ZEP: usize = 6;
const TY_NAMES: [&str; N_TY] = ["FV", "HTK", "JUMPJET", "YTNK", "AEGIS", "HYD", "ZEP", "GGI"];
static mut TYS: [i64; N_TY] = [-1; N_TY];

fn ty(k: usize) -> i64 {
    // SAFETY: single-threaded module.
    unsafe {
        if TYS[k] < 0 {
            TYS[k] = TypeRef::techno_type(TY_NAMES[k]).map_or(0, |t| t.0);
        }
        TYS[k]
    }
}

fn kind_of(t: i64) -> Option<usize> {
    if t == 0 {
        return None;
    }
    (0..N_TY).find(|&k| ty(k) == t)
}

/// Mobile AA the operation keeps (not the escort-only ships or guards).
fn mobile_kind(k: usize) -> bool {
    matches!(k, TY_FV | TY_HTK | TY_JJ | TY_YTNK)
}

fn ship_kind(k: usize) -> bool {
    matches!(k, TY_AEGIS | TY_HYD)
}

// ------------------------------------------------- AA fire of a type

#[derive(Clone, Copy)]
struct Aa {
    ty: i64,
    /// Anti-air damage per 1000 frames (the best AA weapon, nominal).
    rate: i32,
    reach: i32,
    strength: i32,
}

const AA_EMPTY: Aa = Aa { ty: 0, rate: 0, reach: 0, strength: 0 };
const AA_CACHE: usize = 128;
static mut AA: [Aa; AA_CACHE] = [AA_EMPTY; AA_CACHE];

fn rule<'a>(section: &str, key: &str, out: &'a mut [u8; 48]) -> Option<&'a str> {
    let mut raw = [0u8; 48];
    let text = Rules::get(section, key, &mut raw).ok()?;
    let text = text.split(';').next().unwrap_or("").trim();
    if text.is_empty() || text.eq_ignore_ascii_case("none") {
        return None;
    }
    let len = text.len().min(out.len());
    out[..len].copy_from_slice(&text.as_bytes()[..len]);
    core::str::from_utf8(&out[..len]).ok()
}

fn read_aa(t: i64) -> Aa {
    let mut buf = [0u8; 32];
    let name = name_of(NameKind::TechnoType, TypeRef(t).id(), &mut buf).unwrap_or("");
    let mut a = Aa { ty: t, ..AA_EMPTY };
    let mut s = [0u8; 48];
    a.strength = rule(name, "Strength", &mut s).and_then(parse_int).unwrap_or(0).max(0);
    for key in WEAPON_KEYS {
        let mut w = [0u8; 48];
        let Some(weapon) = rule(name, key, &mut w) else { continue };
        let Some((rate, range)) = weapon_aa(weapon) else { continue };
        a.rate = a.rate.max(rate);
        a.reach = a.reach.max(range);
    }
    a
}

/// One weapon's anti-air fire per 1000 frames and reach (cells); `None`
/// when its projectile does not hit air.
fn weapon_aa(weapon: &str) -> Option<(i32, i32)> {
    let mut p = [0u8; 48];
    let projectile = rule(weapon, "Projectile", &mut p)?;
    let mut x = [0u8; 48];
    if !rule(projectile, "AA", &mut x).and_then(crate::logic::ini_bool).unwrap_or(false) {
        return None;
    }
    let mut v = [0u8; 48];
    let damage = rule(weapon, "Damage", &mut v).and_then(parse_int).unwrap_or(0).max(0);
    let mut r = [0u8; 48];
    let rof = rule(weapon, "ROF", &mut r).and_then(parse_int).unwrap_or(60).max(1);
    let mut b = [0u8; 48];
    let burst = rule(weapon, "Burst", &mut b).and_then(parse_int).unwrap_or(1).max(1);
    let mut g = [0u8; 48];
    let range = rule(weapon, "Range", &mut g).and_then(parse_pct).unwrap_or(600) / 100;
    Some((damage.saturating_mul(burst).saturating_mul(1000) / rof, range))
}

const SLOT_AA: usize = 32;
static mut SLOT_RATE: [(i64, u8, i32); SLOT_AA] = [(0, 0, 0); SLOT_AA];

/// cap3 (item 1): a unit's anti-air fire by its current weapon: none when
/// it hits no air now (an IFV with a GI aboard, a standing Guardian GI, a
/// passenger of a closed transport), its fixed slot's (an IFV's gunner
/// slot: the Flak Trooper's gun), else the type's best AA weapon.
fn unit_aa_rate(u: &OwnUnit) -> i64 {
    if u.hits & HIT_AIR == 0 {
        return 0;
    }
    if u.gun == 0 {
        return aa_rate(u.ty);
    }
    let slot = u.gun - 1;
    // SAFETY: single-threaded; no reference outlives this call.
    let cache = unsafe { &mut *(&raw mut SLOT_RATE) };
    if let Some(c) = cache.iter().find(|c| c.0 == u.ty && c.1 == slot) {
        return i64::from(c.2);
    }
    charge(COST_GET * 8);
    let mut buf = [0u8; 32];
    let name = name_of(NameKind::TechnoType, TypeRef(u.ty).id(), &mut buf).unwrap_or("");
    let mut w = [0u8; 48];
    let rate = crate::util::slot_weapon(name, usize::from(slot), &mut w).and_then(weapon_aa).map_or(0, |a| a.0);
    if let Some(c) = cache.iter_mut().find(|c| c.0 == 0) {
        *c = (u.ty, slot, rate);
    }
    i64::from(rate)
}

fn aa(t: i64) -> Aa {
    if t == 0 {
        return AA_EMPTY;
    }
    // SAFETY: single-threaded; no reference outlives this call.
    let cache = unsafe { &mut *(&raw mut AA) };
    let mut at = (t as u64 as usize).wrapping_mul(2654435761) % AA_CACHE;
    for _ in 0..AA_CACHE {
        if cache[at].ty == t {
            return cache[at];
        }
        if cache[at].ty == 0 {
            charge(COST_GET * 12);
            cache[at] = read_aa(t);
            return cache[at];
        }
        at = (at + 1) % AA_CACHE;
    }
    read_aa(t)
}

/// An object's anti-air fire, 0 when it has none.
fn aa_rate(t: i64) -> i64 {
    if type_info(t).hits & HIT_AIR == 0 {
        return 0;
    }
    i64::from(aa(t).rate)
}

// ---------------------------------------------------------------- state

#[derive(Clone, Copy)]
struct Member {
    h: i64,
    slot: u16,
    role: u8,
    since: i32,
    station: i64,
    /// Y-06 ships: the water cell by the naval yard `station` they keep
    /// (0: not looked for yet; -1: none on the ship's water).
    spot: i64,
}

const MEMBER_EMPTY: Member = Member { slot: 0, h: 0, role: R_HOME, since: 0, station: 0, spot: 0 };

/// An enemy air group (clustered each think), with its lead's track.
#[derive(Clone, Copy)]
pub struct Group {
    pub lead: i64,
    pub cell: i64,
    pub n: i32,
    pub kirovs: i32,
    /// Health to kill, and value.
    pub hp: i64,
    pub value: i64,
    /// Cells per 100 frames.
    pub vx: i64,
    pub vy: i64,
    /// Where it goes (its `Target`, else predicted), 0 unknown.
    pub target: i64,
    pub by_target: bool,
    /// Centroid, sixteenths of a cell (Y-05 tracks).
    pub x16: i64,
    pub y16: i64,
    /// Y-05: its way predicted from the track (cells), when it has one.
    pub way: [i64; 12],
    pub way_n: usize,
}

const GROUP_EMPTY: Group = Group { lead: 0, cell: 0, n: 0, kirovs: 0, hp: 0, value: 0, vx: 0, vy: 0, target: 0, by_target: false, x16: 0, y16: 0, way: [0; 12], way_n: 0 };

/// Y-05: a group's track (by its lead), one point every `TRACK_STEP`
/// frames, and the check of the last prediction.
const TRACK_STEP: i32 = 150;
const TRACK_PTS: usize = 4;
/// Predictions are checked this many steps ahead.
const CHECK_STEPS: usize = 2;

#[derive(Clone, Copy)]
struct Track {
    lead: i64,
    pts: [(i64, i64, i32); TRACK_PTS],
    n: usize,
    /// Predicted position (x16, y16) at frame, curved and straight.
    pred: (i64, i64, i64, i64, i32),
}

const TRACK_EMPTY: Track = Track { lead: 0, pts: [(0, 0, 0); TRACK_PTS], n: 0, pred: (0, 0, 0, 0, 0) };

#[derive(Clone, Copy)]
struct Bombed {
    cell: i64,
    frame: i32,
}

/// Contributions are interchangeable when the type, current weapon and
/// eligibility match. Re-evaluate membership and geometry every snapshot.
#[derive(Clone, Copy)]
struct Contribution {
    ty: i64,
    kind: Option<usize>,
    gun: u8,
    hits: u8,
    eligible: bool,
    rate: i64,
    off: i64,
}

const ZERO_AA: Contribution = Contribution { ty: 0, kind: None, gun: 0, hits: 0, eligible: false, rate: 0, off: 0 };

pub struct State {
    contributions: [Contribution; crate::perception::MAX_OWN],
    counted: usize,
    own_groups: crate::shared_grid::OwnGroups<{ crate::perception::MAX_OWN }>,
    held: [i64; MAX_M],
    aa_home: (i64, i64),
    pub house: i64,
    m: [Member; MAX_M],
    n: usize,
    groups: [Group; MAX_GROUPS],
    ng: usize,
    /// Threat.
    pub kirov_mem: i32,
    pub lab_seen: bool,
    pub kirov_side: bool,
    pub ready: bool,
    pub air_hp: i64,
    pub need: i64,
    pub have: i64,
    /// cap3: units by home whose type hits air but whose current weapon
    /// does not (an IFV with a GI aboard, a standing Guardian GI): count.
    pub aa_off: i64,
    pub have_fixed: i64,
    pub fixed_n: i64,
    /// The point the air comes from (cell), and when it was set.
    pub dir: i64,
    pub dir_frame: i32,
    raid_frames: [i32; 8],
    raid_in: bool,
    pub raids: i32,
    pub bombs: i32,
    bombed: [Bombed; MAX_BOMBED],
    bld: [(i64, i32); MAX_BLD],
    bld_n: usize,
    stations: [i64; MAX_STATIONS],
    ns: usize,
    /// Counters.
    pub claimed: i32,
    pub released: i32,
    pub asked: i32,
    pub attacks: i32,
    pub sidesteps: i32,
    pub escort_want: i64,
    pub logged: i32,
    /// Y-04: the interception under way, and its counters.
    pub icpt: Icpt,
    /// Y-06: our naval yard (cell), the AA ships' fire and the part of it
    /// counted toward the need.
    pub yard: i64,
    pub ship_rate: i64,
    pub ship_counted: i64,
    /// cap1: ship water spots looked for, and those with no water found.
    pub ship_spots: i64,
    pub ship_no_water: i64,
    ship_moves: i64,
    pub icpt_go: i32,
    pub icpt_danger: i32,
    pub icpt_late: i32,
    pub icpt_weak: i32,
    pub icpt_contacts: i32,
    pub icpt_aborts: i32,
    pub icpt_done: i32,
    pub held_fire: i32,
    weak_lead: i64,
    d1_amount_at: i32,
    d1_escort_at: i32,
    tracks: [Track; MAX_GROUPS],
    mid: [i64; 2],
    mid_since: i32,
    mid_phase: i32,
    pub leaps: i32,
    /// Y-05: prediction error sums (cells) and checks.
    pub err_curved: i64,
    pub err_straight: i64,
    pub err_n: i64,
    d1_last: ((i64, u8), i32),
    /// ft/ops-fix: the think frame `prepare` already assessed for (0: none).
    prepared: i32,
}

/// One interception: the group (its lead), the meeting point, when it
/// started, first contact (frame, cells from home).
#[derive(Clone, Copy)]
pub struct Icpt {
    pub lead: i64,
    pub point: i64,
    pub start: i32,
    pub contact: i32,
    pub contact_out: i64,
    pub n: i32,
}

const ICPT_NONE: Icpt = Icpt { lead: 0, point: 0, start: 0, contact: 0, contact_out: 0, n: 0 };

const BOMBED_EMPTY: Bombed = Bombed { cell: 0, frame: 0 };

impl State {
    const EMPTY: Self = Self {
        contributions: [ZERO_AA; crate::perception::MAX_OWN],
        counted: 0,
        own_groups: crate::shared_grid::OwnGroups::EMPTY,
        held: [0; MAX_M],
        aa_home: (0, 0),
        house: 0,
        m: [MEMBER_EMPTY; MAX_M],
        n: 0,
        groups: [GROUP_EMPTY; MAX_GROUPS],
        ng: 0,
        kirov_mem: 0,
        lab_seen: false,
        kirov_side: false,
        ready: false,
        air_hp: 0,
        need: 0,
        have: 0,
        aa_off: 0,
        have_fixed: 0,
        fixed_n: 0,
        dir: 0,
        dir_frame: 0,
        raid_frames: [0; 8],
        raid_in: false,
        raids: 0,
        bombs: 0,
        bombed: [BOMBED_EMPTY; MAX_BOMBED],
        bld: [(0, 0); MAX_BLD],
        bld_n: 0,
        stations: [0; MAX_STATIONS],
        ns: 0,
        claimed: 0,
        released: 0,
        asked: 0,
        attacks: 0,
        sidesteps: 0,
        escort_want: 0,
        logged: 0,
        icpt: ICPT_NONE,
        yard: 0,
        ship_rate: 0,
        ship_counted: 0,
        ship_spots: 0,
        ship_no_water: 0,
        ship_moves: 0,
        icpt_go: 0,
        icpt_danger: 0,
        icpt_late: 0,
        icpt_weak: 0,
        icpt_contacts: 0,
        icpt_aborts: 0,
        icpt_done: 0,
        held_fire: 0,
        weak_lead: 0,
        d1_amount_at: -D1_EVERY,
        d1_escort_at: -D1_EVERY,
        tracks: [TRACK_EMPTY; MAX_GROUPS],
        mid: [0, 0],
        mid_since: 0,
        mid_phase: 0,
        leaps: 0,
        err_curved: 0,
        err_straight: 0,
        err_n: 0,
        d1_last: ((0, 0), 0),
        prepared: 0,
    };

    fn recent_raids(&self, frame: i32) -> i64 {
        self.raid_frames.iter().filter(|&&f| f > 0 && frame - f < RAID_MEMORY).count() as i64
    }

}

static mut STATE: [State; MAX_SEATS] = [const { State::EMPTY }; MAX_SEATS];

pub fn state(s: usize) -> &'static mut State {
    // SAFETY: single-threaded module; no reference is kept across calls.
    unsafe { &mut (*(&raw mut STATE))[s.min(MAX_SEATS - 1)] }
}

fn by_house(house: i64) -> Option<&'static mut State> {
    (0..MAX_SEATS).map(state).find(|st| st.house == house && house != 0)
}

// --------------------------------------------------------------- threat

fn is_lab(t: i64) -> bool {
    production::class(t).role == crate::econ::B_LAB
}

/// Soviet side: Kirovs (ZEP) are its own type; seen through its buildings'
/// names (NA*).
fn soviet_building(t: i64) -> bool {
    let mut buf = [0u8; 32];
    name_of(NameKind::TechnoType, TypeRef(t).id(), &mut buf).is_ok_and(|n| n.starts_with("NA"))
}

/// Groups the enemy's armed aircraft (within 8 cells of a group's first).
fn group_air(st: &mut State, world: &WorldView) {
    st.ng = 0;
    let zep = ty(TY_ZEP);
    for e in world.enemy_units() {
        if !e.air || !e.armed || e.hp <= 0 {
            continue;
        }
        let a = aa(e.ty);
        let hp = i64::from(a.strength) * i64::from(e.hp) / 100;
        let g = st.groups[..st.ng].iter().position(|g| dist2(g.cell, e.cell) <= 8 * 8);
        let k = match g {
            Some(k) => k,
            None if st.ng < MAX_GROUPS => {
                st.groups[st.ng] = Group { lead: e.handle, cell: e.cell, ..GROUP_EMPTY };
                st.ng += 1;
                st.ng - 1
            }
            None => continue,
        };
        let g = &mut st.groups[k];
        g.n += 1;
        g.kirovs += i32::from(e.ty == zep && zep != 0);
        g.hp += hp;
        g.value += i64::from(e.value);
        g.vx += i64::from(e.vx);
        g.vy += i64::from(e.vy);
        g.x16 += cx(e.cell) * 16;
        g.y16 += cy(e.cell) * 16;
    }
    charge(COST_STEP * 3 * world.en_len as i64);
    for g in st.groups[..st.ng].iter_mut() {
        g.vx /= i64::from(g.n.max(1));
        g.vy /= i64::from(g.n.max(1));
        g.x16 /= i64::from(g.n.max(1));
        g.y16 /= i64::from(g.n.max(1));
        // Its target: the lead's `Target` when it is ours.
        charge(COST_GET * 3);
        let t = get(Techno(g.lead), Prop::Target).unwrap_or(0);
        if t != 0 && get(Techno(t), Prop::Owner).unwrap_or(-1) == world.me {
            g.target = get(Techno(t), Prop::Cell).unwrap_or(0);
            g.by_target = g.target != 0;
        }
    }
    // Y-05: tracks, their checks and the predicted ways.
    for gi in 0..st.ng {
        let g = st.groups[gi];
        let t = track_step(st, g, world.frame);
        let g = &mut st.groups[gi];
        if let Some(t) = t {
            g.way_n = extrapolate(&st.tracks[t], &mut g.way);
        }
        if g.target == 0 {
            // No readable target: the building nearest the predicted
            // way (within 5 cells), else ahead on the heading.
            g.target = way_target(world, g);
            if g.target == 0 {
                g.target = predict_target(world, g);
            }
        }
    }
}

/// Adds the group's centroid to its lead's track (every `TRACK_STEP`),
/// checks the prediction due; the track index.
fn track_step(st: &mut State, g: Group, frame: i32) -> Option<usize> {
    let i = match st.tracks.iter().position(|t| t.lead == g.lead) {
        Some(i) => i,
        None => {
            let i = st.tracks.iter().enumerate().min_by_key(|(_, t)| if t.n == 0 { -1 } else { t.pts[t.n - 1].2 }).map_or(0, |(i, _)| i);
            st.tracks[i] = Track { lead: g.lead, ..TRACK_EMPTY };
            i
        }
    };
    let t = &mut st.tracks[i];
    if t.pred.4 != 0 && frame >= t.pred.4 {
        let e = |x: i64, y: i64| ((x - g.x16) * (x - g.x16) + (y - g.y16) * (y - g.y16)).isqrt() / 16;
        st.err_curved += e(t.pred.0, t.pred.1);
        st.err_straight += e(t.pred.2, t.pred.3);
        st.err_n += 1;
        t.pred.4 = 0;
    }
    if t.n > 0 && frame - t.pts[t.n - 1].2 < TRACK_STEP {
        return (t.n >= 3).then_some(i);
    }
    if t.n == TRACK_PTS {
        t.pts.copy_within(1.., 0);
        t.n -= 1;
    }
    t.pts[t.n] = (g.x16, g.y16, frame);
    t.n += 1;
    if t.n >= 3 && t.pred.4 == 0 {
        // Check CHECK_STEPS steps ahead: curved and straight.
        let (cxp, cyp) = curve(t, CHECK_STEPS);
        let (a, b) = (t.pts[t.n - 1], t.pts[t.n - 2]);
        let k = CHECK_STEPS as i64;
        t.pred = (cxp, cyp, a.0 + (a.0 - b.0) * k, a.1 + (a.1 - b.1) * k, frame + TRACK_STEP * CHECK_STEPS as i32);
    }
    (t.n >= 3).then_some(i)
}

/// The track's position `steps` steps ahead (x16), turning each step as
/// much as it turned over the last one (not assuming a straight line).
fn curve(t: &Track, steps: usize) -> (i64, i64) {
    let (p0, p1, p2) = (t.pts[t.n - 3], t.pts[t.n - 2], t.pts[t.n - 1]);
    let (ax, ay) = (p1.0 - p0.0, p1.1 - p0.1);
    let (mut hx, mut hy) = (p2.0 - p1.0, p2.1 - p1.1);
    let la = (ax * ax + ay * ay).isqrt().max(1);
    let lh = (hx * hx + hy * hy).isqrt().max(1);
    // cos and sin of the turn, 1/1024.
    let c = (ax * hx + ay * hy) * 1024 / (la * lh);
    let s = (ax * hy - ay * hx) * 1024 / (la * lh);
    let (mut x, mut y) = (p2.0, p2.1);
    for _ in 0..steps {
        let (nx, ny) = ((hx * c - hy * s) / 1024, (hx * s + hy * c) / 1024);
        hx = nx;
        hy = ny;
        x += hx;
        y += hy;
    }
    (x, y)
}

/// The predicted way (cells), up to 12 steps.
fn extrapolate(t: &Track, way: &mut [i64; 12]) -> usize {
    let mut n = 0;
    for k in 1..=12 {
        let (x, y) = curve(t, k);
        way[n] = cell_at(x / 16, y / 16);
        n += 1;
    }
    n
}

/// The own building nearest the predicted way (within 5 cells), first
/// along it.
fn way_target(world: &WorldView, g: &Group) -> i64 {
    // ft/ops-bound: only the buildings within 5 cells of the way's box
    // (in their order) can be within 5 cells of one of its points: the
    // same building, without 12 passes over all of ours.
    let way = &g.way[..g.way_n];
    let Some(&w0) = way.first() else { return 0 };
    let (mut x0, mut y0, mut x1, mut y1) = (cx(w0), cy(w0), cx(w0), cy(w0));
    for &w in way {
        (x0, y0, x1, y1) = (x0.min(cx(w)), y0.min(cy(w)), x1.max(cx(w)), y1.max(cy(w)));
    }
    let mut near = [0u8; crate::perception::MAX_OWN_BLD];
    let mut n = 0;
    for (i, b) in world.own_bld[..world.own_bld_len].iter().enumerate() {
        let (x, y) = (cx(b.cell), cy(b.cell));
        if x >= x0 - 5 && x <= x1 + 5 && y >= y0 - 5 && y <= y1 + 5 {
            near[n] = i as u8;
            n += 1;
        }
    }
    for &w in way {
        if let Some(b) = near[..n].iter().map(|&i| &world.own_bld[usize::from(i)]).filter(|b| dist2(b.cell, w) <= 5 * 5).min_by_key(|b| dist2(b.cell, w)) {
            return b.cell;
        }
    }
    0
}

/// The own building the group heads for: the nearest within 30 degrees
/// of its heading (when it moves), else 0.
fn predict_target(world: &WorldView, g: &Group) -> i64 {
    let (vx, vy) = (g.vx, g.vy);
    let v2 = vx * vx + vy * vy;
    if v2 < 4 {
        return 0;
    }
    let mut best = (i64::MAX, 0i64);
    for b in &world.own_bld[..world.own_bld_len] {
        let (dx, dy) = (cx(b.cell) - cx(g.cell), cy(b.cell) - cy(g.cell));
        let dot = dx * vx + dy * vy;
        if dot <= 0 {
            continue;
        }
        let d2 = dx * dx + dy * dy;
        // cos^2 >= 0.75 (30 degrees).
        if dot * dot * 4 < d2 * v2 * 3 {
            continue;
        }
        if d2 < best.0 {
            best = (d2, b.cell);
        }
    }
    charge(COST_STEP * world.own_bld_len as i64);
    best.1
}

/// Readiness, need and the direction of the air (each think).
fn assess(st: &mut State, world: &WorldView, frame: i32) {
    st.house = world.me;
    if world.armed_air {
        group_air(st, world);
    } else {
        st.ng = 0;
        charge(COST_STEP * 3 * world.en_len as i64);
    }
    let zep = ty(TY_ZEP);
    let mut kirovs = 0;
    let mut air_hp = 0;
    for g in &st.groups[..st.ng] {
        kirovs += g.kirovs;
        air_hp += g.hp;
    }
    st.kirov_mem = st.kirov_mem.max(kirovs);
    // ft/ops-bound: both only ever turn true; once true their type reads
    // (a name read per building: as.enbld, ~410 operations a building)
    // are skipped.
    for b in world.enemy_buildings() {
        if st.lab_seen && st.kirov_side {
            break;
        }
        if !st.lab_seen {
            st.lab_seen = is_lab(b.ty) && soviet_building(b.ty);
        }
        if !st.kirov_side {
            st.kirov_side = soviet_building(b.ty);
        }
    }
    st.kirov_side |= kirovs > 0 && zep != 0;
    charge(COST_STEP * 2 * world.en_bld_len as i64);
    st.ready = st.kirov_side && (st.lab_seen || frame >= READY_FRAME || kirovs > 0);
    let kirov_hp = if st.ready { KIROV_MIN.max(i64::from(st.kirov_mem)) * i64::from(aa(zep).strength.max(2000)) } else { 0 };
    st.air_hp = air_hp;
    let raids = st.recent_raids(frame);
    let scale = (100 + raids * RAID_STEP_PCT).min(RAID_MOST_PCT);
    st.need = kirov_hp.max(air_hp) * 1000 / KILL_FRAMES * scale / 100;
    // Our AA: fixed defenses and mobile units (ships apart, Y-06).
    st.have_fixed = 0;
    st.fixed_n = 0;
    for b in &world.own_bld[..world.own_bld_len] {
        if b.defense && b.hp > 0 {
            let r = aa_rate(b.ty);
            if r > 0 {
                st.have_fixed += r * i64::from(b.hp) / 100;
                st.fixed_n += 1;
            }
        }
    }
    // Mobile AA at home: our members (wherever they stand: they come
    // back) and every other unit that hits air within the base.
    let r = world.home_radius + 8;
    // Our members but the escort, by handle (sorted): one search an own
    // unit instead of a pass over the members.
    let mut held = [0i64; MAX_M];
    let mut held_n = 0;
    for m in &st.m[..st.n] {
        if m.role != R_ESCORT {
            let mut j = held_n;
            while j > 0 && held[j - 1] > m.h {
                held[j] = held[j - 1];
                j -= 1;
            }
            held[j] = m.h;
            held_n += 1;
        }
    }
    // A base relocation or assignment change can alter eligibility
    // without a unit moving. Otherwise touch only changed contributions.
    let regroup = st.aa_home != (world.home, r) || st.held != held;
    if regroup {
        st.aa_home = (world.home, r);
        st.held = held;
    }
    let held = &held[..held_n];
    for i in 0..st.counted.max(world.own_len) {
        let row = world.own_units().get(i).map(|u| crate::shared_grid::OwnInput {
            handle: u.handle, ty: u.ty, cell: u.cell, gun: u.gun, hits: u.hits,
            live: u.hp > 0, support: u.support, air: u.air,
        });
        if !st.own_groups.changed(i, row) && !regroup {
            continue;
        }
        let old = st.contributions[i];
        let new = if i < world.own_len {
            let u = &world.own[i];
            let kind = if u.ty == old.ty { old.kind } else { kind_of(u.ty) };
            let ship = kind.is_some_and(ship_kind);
            let eligible = u.hp > 0 && (ship || (!u.support && (!u.air || kind == Some(TY_JJ))
                && (dist2(u.cell, world.home) <= r * r || held.binary_search(&u.handle).is_ok())));
            if old.ty == u.ty && old.gun == u.gun && old.hits == u.hits && old.eligible == eligible {
                continue;
            }
            Contribution {
                ty: u.ty, kind, gun: u.gun, hits: u.hits, eligible,
                rate: if eligible { unit_aa_rate(u) } else { 0 },
                off: i64::from(eligible && !ship && u.hits & HIT_AIR == 0 && type_info(u.ty).hits & HIT_AIR != 0),
            }
        } else {
            ZERO_AA
        };
        let (mobile, naval, off) = st.own_groups.replace(i,
            (old.kind.is_some_and(ship_kind), old.rate, old.off),
            (new.kind.is_some_and(ship_kind), new.rate, new.off));
        st.have += mobile;
        st.ship_rate += naval;
        st.aa_off += off;
        st.contributions[i] = new;
    }
    st.counted = world.own_len;
    charge(COST_STEP * 2 * (world.own_len + world.own_bld_len) as i64);
    // Y-06: ships' AA counts only for air groups whose target is within
    // `SHIP_CELLS` of the ship or of our naval yard.
    st.yard = world.own_bld[..world.own_bld_len].iter().find(|b| production::class(b.ty).role == crate::econ::B_NAVAL_YARD).map_or(0, |b| b.cell);
    let mut near_need = 0i64;
    for g in &st.groups[..st.ng] {
        if g.target == 0 {
            continue;
        }
        let by_yard = st.yard != 0 && dist2(g.target, st.yard) <= SHIP_CELLS * SHIP_CELLS;
        let by_ship = st.own_groups.ships().any(|i| dist2(world.own[i].cell, g.target) <= SHIP_CELLS * SHIP_CELLS);
        if by_yard || by_ship {
            near_need += g.hp * 1000 / KILL_FRAMES;
        }
    }
    st.ship_counted = st.ship_rate.min(near_need);
    // Where the air comes from: the group heading for us, else the
    // nearest enemy air, else the nearest enemy base.
    let home = world.home;
    let incoming = st.groups[..st.ng].iter().filter(|g| g.target != 0).min_by_key(|g| dist2(g.cell, home)).or_else(|| st.groups[..st.ng].iter().min_by_key(|g| dist2(g.cell, home)));
    if let Some(g) = incoming {
        if home != 0 && dist2(g.cell, home) > 6 * 6 {
            st.dir = g.cell;
            st.dir_frame = frame;
        }
    } else if st.dir == 0 || frame - st.dir_frame > 9000 {
        let base = world.enemies[..world.enemies_len].iter().filter(|e| e.base != 0).min_by_key(|e| dist2(e.base, home)).map_or(0, |e| e.base);
        if base != 0 {
            st.dir = base;
        }
    }
    // Raids: enemy aircraft inside the base (one per entry), and bombed
    // buildings (health down with enemy air within 4 cells).
    let in_base = home != 0 && st.groups[..st.ng].iter().any(|g| dist2(g.cell, home) <= (world.home_radius + 4) * (world.home_radius + 4));
    if in_base && !st.raid_in {
        st.raids += 1;
        let i = st.raid_frames.iter().enumerate().min_by_key(|(_, f)| **f).map_or(0, |(i, _)| i);
        st.raid_frames[i] = frame.max(1);
    }
    st.raid_in = in_base;
    let mut nb = 0;
    let mut next = [(0i64, 0i32); MAX_BLD];
    for b in &world.own_bld[..world.own_bld_len] {
        if nb == MAX_BLD {
            break;
        }
        let before = st.bld[..st.bld_n].iter().find(|x| x.0 == b.handle).map_or(b.hp, |x| x.1);
        if b.hp < before && st.groups[..st.ng].iter().any(|g| dist2(g.cell, b.cell) <= 5 * 5) {
            st.bombs += 1;
            if st.bombs <= 6 {
                // The home's AA fire when the air hit (Y-01: at least 4 a
                // frame before the first bomb shot whole waves down).
                Line::new()
                    .text("SC aa bombed f=")
                    .num(i64::from(frame))
                    .text(" cell=")
                    .cell(b.cell)
                    .kv("hp", i64::from(b.hp))
                    .kv("aa_rate", st.have + st.have_fixed)
                    .kv("need", st.need)
                    .kv("air_hp", st.air_hp)
                    .log();
            }
            let i = st.bombed.iter().enumerate().min_by_key(|(_, x)| x.frame).map_or(0, |(i, _)| i);
            if !st.bombed.iter().any(|x| x.cell == b.cell && frame - x.frame < 900) {
                st.bombed[i] = Bombed { cell: b.cell, frame };
            }
        }
        // Y-02: a new AA defense, against the air's direction (from home).
        if st.bld_n > 0 && b.defense && aa_rate(b.ty) > 0 && !st.bld[..st.bld_n].iter().any(|x| x.0 == b.handle) && st.dir != 0 {
            let (tx, ty_) = (cx(b.cell) - cx(home), cy(b.cell) - cy(home));
            let (ax, ay) = (cx(st.dir) - cx(home), cy(st.dir) - cy(home));
            let n = (tx * tx + ty_ * ty_).isqrt().max(1) * (ax * ax + ay * ay).isqrt().max(1);
            Line::new()
                .text("SC aa tower f=")
                .num(i64::from(frame))
                .text(" cell=")
                .cell(b.cell)
                .text(" dir=")
                .cell(st.dir)
                .kv("cos_pct", (tx * ax + ty_ * ay) * 100 / n)
                .kv("out", (tx * tx + ty_ * ty_).isqrt())
                .log();
        }
        next[nb] = (b.handle, b.hp);
        nb += 1;
    }
    st.bld = next;
    st.bld_n = nb;
    charge(COST_STEP * (world.own_bld_len * 4) as i64);
}

/// Stations of the home AA: bombed buildings first, then the yard, battle
/// lab, war factories and barracks; each pushed `PUSH_CELLS` toward the
/// air's direction.
fn stations(st: &mut State, world: &WorldView, frame: i32) {
    st.ns = 0;
    let dir = st.dir;
    let push = |c: i64| if dir != 0 { toward(c, dir, PUSH_CELLS) } else { c };
    for b in st.bombed {
        if b.cell != 0 && frame - b.frame < RAID_MEMORY && st.ns < MAX_STATIONS && world.own_bld[..world.own_bld_len].iter().any(|x| x.cell == b.cell) {
            st.stations[st.ns] = push(b.cell);
            st.ns += 1;
        }
    }
    for pass in 0..3 {
        for b in &world.own_bld[..world.own_bld_len] {
            if st.ns == MAX_STATIONS {
                break;
            }
            let t = type_info(b.ty);
            let hit = match pass {
                0 => t.has(F_YARD),
                1 => is_lab(b.ty),
                _ => t.has(F_FACTORY) && !t.has(F_YARD),
            };
            if hit && !st.stations[..st.ns].iter().any(|&s| dist2(s, push(b.cell)) <= 3 * 3) {
                st.stations[st.ns] = push(b.cell);
                st.ns += 1;
            }
        }
    }
    if st.ns == 0 && world.home != 0 {
        st.stations[0] = push(world.home);
        st.ns = 1;
    }
    charge(COST_STEP * 3 * world.own_bld_len as i64);
}

// ---------------------------------------------------------------- claim

/// ft/cap2: the one ownership rule (`operations::claim::free`).
fn claimable(ops: &Ops, e: &crate::operations::Entry) -> bool {
    crate::operations::claim::free(ops, e)
}

/// Whether own unit `u` is mobile AA this operation takes: the side's AA
/// types; an IFV only empty (crews, raids and snipers use the others).
fn takes(u: &OwnUnit, ships: bool) -> bool {
    let Some(k) = kind_of(u.ty) else { return false };
    if !(mobile_kind(k) || ships && ship_kind(k)) || u.hp <= 0 || u.carried {
        return false;
    }
    // cap3: by its current weapon (an IFV with infantry aboard fires the
    // passenger's gun: no AA; it was a PassengerCount read for IFVs only).
    if u.hits & HIT_AIR == 0 {
        return false;
    }
    true
}

/// Operations phase, before the allocation: threat, stations, members.
/// ft/ops-fix: the think's assessment and stations ahead, on a lighter
/// phase (lib.rs phase 4 on the split schedule), for the think at
/// `frame`: they read the perception pass's snapshot (and the air leads'
/// targets) only. On phase 6 they took 110,000-160,000 operations of a
/// think that went over the frame's 500,000 (fair smoke, Arabian Oasis).
pub fn prepare(s: usize, world: &WorldView, frame: i32) {
    let st = state(s);
    if world.home == 0 {
        return;
    }
    assess(st, world, frame);
    stations(st, world, frame);
    st.prepared = frame;
}

pub(super) fn attach_birth(s: usize, u: &OwnUnit, frame: i32) -> bool {
    let st = state(s);
    if st.m[..st.n].iter().any(|m| m.h == u.handle) { return true; }
    if st.n == MAX_M { return false; }
    let ship = kind_of(u.ty).is_some_and(ship_kind);
    let role = if ship { R_SHIP } else { R_HOME };
    st.m[st.n] = Member { slot: u16::MAX, h: u.handle, role, since: frame, station: if ship { st.yard } else { 0 }, spot: 0 };
    st.n += 1;
    st.claimed += 1;
    true
}

pub fn plan(s: usize, ops: &mut Ops, world: &WorldView, frame: i32) {
    let st = state(s);
    if world.home == 0 {
        return;
    }
    if crate::breaker::wait_for_page(crate::breaker::active(), st.prepared == frame) {
        return;
    }
    if st.prepared != frame {
        assess(st, world, frame);
        stations(st, world, frame);
    }
    // Ours are never lent to the emergency force or taken (they hold the
    // air: the strategy's borrow took the home HTKs out under the Kirovs).
    ops.ops[OP_AA as usize].launched = true;
    // Members still ours (dead or taken away: dropped).
    let mut slots = crate::squad::intercept::Slots::<{ crate::perception::MAX_OWN }>::EMPTY;
    let mut k = 0;
    while k < st.n {
        let h = st.m[k].h;
        let slot = slots.resolve(st.m[k].slot, h, ops.len, |i| ops.roster[i].handle);
        if let Some(i) = slot.filter(|&i| ops.roster[i].op == OP_AA) {
            st.m[k].slot = i as u16;
            k += 1;
        } else {
            st.m[k] = st.m[st.n - 1];
            st.n -= 1;
        }
    }
    // Retained and newly claimed members have validated roster slots.
    // Recheck the perception handle before reading the current weapon.
    let rate_of = |m: &Member, ops: &Ops| {
        let idx = ops.roster[m.slot as usize].idx as usize;
        world.own_units().get(idx).filter(|u| u.handle == m.h).map_or(0, unit_aa_rate)
    };
    // How many to keep: the whole need at home (fixed AA counted), plus
    // the escort; the rest goes back to the pool for the army.
    let attack = &ops.ops[OP_ATTACK as usize];
    let air_now = st.air_hp > 0 || st.ready;
    st.escort_want = if air_now && attack.owned_units >= 4 { (i64::from(attack.owned_units) * ESCORT_PCT / 100).max(ESCORT_MIN) } else { 0 };
    d1_escort(s, st, i64::from(attack.owned_units), frame);
    // Y-04: up to the interception's fire (150% of the need) is kept, so
    // the home group can go out and still be enough (user: "空袭多…提前
    // 出去拦截"); production asks only for the need itself.
    let home_rate = (st.need - st.have_fixed - st.ship_counted).max(0) * INTERCEPT_FIRE_PCT / 100;
    let mut rate = 0i64;
    let mut escorts = 0i64;
    for m in &st.m[..st.n] {
        if m.role == R_ESCORT {
            escorts += 1;
        } else if m.role != R_SHIP {
            rate += rate_of(m, ops);
        }
    }
    // Y-06: AA ships guard the naval yard while the enemy has air.
    let mut ships = st.m[..st.n].iter().filter(|m| m.role == R_SHIP).count() as i64;
    for i in 0..ops.len {
        let e = ops.roster[i];
        if e.op == OP_AA || !claimable(ops, &e) || e.repair_until > frame || st.n == MAX_M {
            continue;
        }
        let u = &world.own[e.idx as usize];
        if u.handle == e.handle && st.yard != 0 && air_now && ships < SHIPS_MOST && takes(u, true) && kind_of(u.ty).is_some_and(ship_kind) {
            if !ops.roster[i].transfer(OP_AA, world.frame, frame) { continue; }
            st.m[st.n] = Member { slot: i as u16, h: u.handle, role: R_SHIP, since: frame, station: st.yard, spot: 0 };
            st.n += 1;
            st.claimed += 1;
            ships += 1;
            continue;
        }
        if u.handle != e.handle || !takes(u, false) || u.zone != world.home_zone && !u.air {
            continue;
        }
        let role = if rate < home_rate {
            R_HOME
        } else if escorts < st.escort_want {
            R_ESCORT
        } else {
            continue;
        };
        if !ops.roster[i].transfer(OP_AA, world.frame, frame) { continue; }
        st.m[st.n] = Member { slot: i as u16, h: u.handle, role, since: frame, station: 0, spot: 0 };
        st.n += 1;
        st.claimed += 1;
        if role == R_HOME {
            rate += unit_aa_rate(u);
        } else {
            escorts += 1;
        }
    }
    // Escorts no longer wanted come home; home members over the need
    // (by more than one unit) go back to the pool.
    for m in st.m[..st.n].iter_mut() {
        if m.role == R_ESCORT && escorts > st.escort_want {
            m.role = R_HOME;
            m.since = frame;
            escorts -= 1;
        }
    }
    let mut k = st.n;
    while k > 0 {
        k -= 1;
        let m = st.m[k];
        if m.role != R_HOME {
            continue;
        }
        let r = rate_of(&m, ops);
        if rate - r < home_rate || rate <= 0 {
            break;
        }
        if let Some(i) = slots.resolve(m.slot, m.h, ops.len, |i| ops.roster[i].handle) {
            if !ops.roster[i].finish(OP_AA, world.frame, frame) { continue; }
        }
        rate -= r;
        st.m[k] = st.m[st.n - 1];
        st.n -= 1;
        st.released += 1;
    }
    charge(COST_STEP * 6 * ops.len as i64);
    // Home stations, round robin.
    let mut j = 0;
    for m in st.m[..st.n].iter_mut() {
        if m.role == R_HOME && st.ns > 0 {
            m.station = st.stations[j % st.ns];
            j += 1;
        }
    }
    intercept(s, st, world, frame);
    mid_update(st, world, frame);
}

// ---------------------------------------------------------- interception

/// Enemy ground force and defenses near `cell` (value), the air excluded.
fn ground_danger(world: &WorldView, cell: i64) -> i64 {
    if let Some(g) = crate::grid_build::get(world) {
        let (u, d) = g.values(cx(cell), cy(cell), DANGER_CELLS, None);
        charge(COST_STEP * (world.en_len + world.en_bld_len) as i64);
        return u + d;
    }
    let r2 = DANGER_CELLS * DANGER_CELLS;
    let mut v = 0;
    use crate::perception::MAX_EN;
    for i in world.nearby(cell, DANGER_CELLS) {
        if i < MAX_EN {
            let e = &world.en[i];
            if e.armed && !e.air && dist2(e.cell, cell) <= r2 {
                v += i64::from(e.value);
            }
        } else {
            let b = &world.en_bld[i - MAX_EN];
            if dist2(b.cell, cell) <= r2 {
                v += i64::from(b.cost) * i64::from(b.hp) / 100;
            }
        }
    }
    charge(COST_STEP * (world.en_len + world.en_bld_len) as i64);
    v
}

/// Danger on the way from `from` to `to` and there (5 points).
fn route_danger(world: &WorldView, from: i64, to: i64) -> i64 {
    let mut worst = 0;
    for k in 1..=5 {
        let c = cell_at(cx(from) + (cx(to) - cx(from)) * k / 5, cy(from) + (cy(to) - cy(from)) * k / 5);
        worst = worst.max(ground_danger(world, c));
    }
    worst
}

/// The members that may intercept: home members on the ground (or
/// Rocketeers): (count, centroid, value, fire, slowest speed).
fn home_group(st: &State, world: &WorldView) -> (i32, i64, i64, i64, i32) {
    let (mut n, mut x, mut y, mut v, mut rate, mut speed) = (0i64, 0i64, 0i64, 0i64, 0i64, i32::MAX);
    for m in st.m[..st.n].iter().filter(|m| m.role == R_HOME || m.role == R_ICPT) {
        let Some(u) = world.own_units().iter().find(|u| u.handle == m.h) else { continue };
        if u.hp <= 0 {
            continue;
        }
        n += 1;
        x += cx(u.cell);
        y += cy(u.cell);
        v += i64::from(u.value);
        rate += unit_aa_rate(u);
        speed = speed.min(type_info(u.ty).speed.max(1));
    }
    charge(COST_STEP * (st.n * world.own_len) as i64 / 4);
    if n == 0 {
        return (0, 0, 0, 0, 0);
    }
    (n as i32, cell_at(x / n, y / n), v, rate, speed)
}

/// Y-04 (user 12-19, inbox 9): meet an air group on its way when our group
/// gets there first and nothing dangerous stands on the route; else the
/// home stations hold. Runs once per think.
fn intercept(s: usize, st: &mut State, world: &WorldView, frame: i32) {
    let home = world.home;
    if st.icpt.lead != 0 {
        follow_up(st, world, frame);
        return;
    }
    let (n, q, value, rate, speed) = home_group(st, world);
    if n == 0 {
        return;
    }
    for gi in 0..st.ng {
        let g = st.groups[gi];
        let v = (g.vx * g.vx + g.vy * g.vy).isqrt();
        if g.target == 0 || v == 0 || dist(g.cell, home) <= INTERCEPT_MIN + 4 {
            continue;
        }
        // Enough fire to matter on our own.
        let need = g.hp * 1000 / KILL_FRAMES;
        let margin = rate * 100 / need.max(1) - 100;
        if rate * 100 < need * INTERCEPT_FIRE_PCT {
            st.icpt_weak += 1;
            d1(s, st, world, frame, g, 0, false, Some(crate::botlog::Reject::Res), i64::from(n), value, 0, 0, 0, margin);
            if st.weak_lead != g.lead {
                st.weak_lead = g.lead;
                Line::new().text("SC aa icpt weak f=").num(i64::from(frame)).kv("lead", g.lead).kv("rate", rate).kv("need", need).log();
            }
            continue;
        }
        let path = path_points(st, g, world);
        let mut chosen = (0i64, 0i64, 0i64, 0i64);
        let mut blocked = false;
        let mut late = false;
        let mut skipped = 0;
        let mut worst = 0i64;
        let mut walked = 0i64;
        let mut prev = g.cell;
        for &x in &path[1..] {
            if x == 0 {
                break;
            }
            walked += dist(prev, x);
            prev = x;
            let out = dist(x, home);
            if out > INTERCEPT_MAX {
                continue;
            }
            if out < INTERCEPT_MIN {
                break;
            }
            // Frames: the group's (cells per 100 frames) against ours.
            let en_eta = walked * 100 / v.max(1);
            let our_eta = world.travel_frames(dist(q, x), speed) + LEAD_FRAMES;
            if our_eta > en_eta {
                late = true;
                continue;
            }
            if !crate::breaker::urgent(120_000) {
                return;
            }
            let danger = route_danger(world, q, x);
            worst = worst.max(danger);
            if danger > DANGER_FLOOR.max(value * DANGER_PCT / 100) {
                blocked = true;
                skipped += 1;
                continue;
            }
            chosen = (x, out, our_eta, en_eta);
            break;
        }
        if chosen.0 == 0 {
            let rej = if blocked {
                crate::botlog::Reject::Risk
            } else if late {
                crate::botlog::Reject::Timing
            } else {
                crate::botlog::Reject::Low
            };
            d1(s, st, world, frame, g, g.target, false, Some(rej), i64::from(n), value, 0, 0, worst, margin);
            if blocked {
                st.icpt_danger += 1;
            } else if late {
                st.icpt_late += 1;
            }
            if st.logged < 30 && (blocked || late) {
                st.logged += 1;
                Line::new()
                    .text("SC aa icpt stay f=")
                    .num(i64::from(frame))
                    .kv("lead", g.lead)
                    .kv("danger", i64::from(blocked))
                    .kv("late", i64::from(late))
                    .text(" from=")
                    .cell(g.cell)
                    .log();
            }
            continue;
        }
        // Go: the home members, a third stays when other air threatens.
        let others = st.groups[..st.ng].iter().any(|o| o.lead != g.lead && o.target != 0);
        let keep = if others { (n + 2) / 3 } else { 0 };
        let mut kept = 0;
        let mut sent = 0;
        for m in st.m[..st.n].iter_mut().filter(|m| m.role == R_HOME) {
            if kept < keep {
                kept += 1;
                continue;
            }
            m.role = R_ICPT;
            m.since = frame;
            sent += 1;
        }
        st.icpt = Icpt { lead: g.lead, point: chosen.0, start: frame, contact: 0, contact_out: 0, n: sent };
        d1(s, st, world, frame, g, chosen.0, true, None, i64::from(n), value, chosen.2, chosen.3, worst, margin);
        st.icpt_go += 1;
        Line::new()
            .text("SC aa icpt go f=")
            .num(i64::from(frame))
            .kv("lead", g.lead)
            .kv("n", i64::from(sent))
            .kv("kirovs", i64::from(g.kirovs))
            .kv("hp", g.hp)
            .text(" from=")
            .cell(g.cell)
            .text(" to=")
            .cell(g.target)
            .kv("by_target", i64::from(g.by_target))
            .text(" point=")
            .cell(chosen.0)
            .kv("out", chosen.1)
            .kv("our_eta", chosen.2)
            .kv("en_eta", chosen.3)
            .kv("skipped_danger", skipped)
            .log();
        return;
    }
}

/// The decision log (D1 `tk`/`cd`/`cx`, inbox 19: the model learns the
/// choice): once per group and outcome, again after 300 frames.
#[allow(clippy::too_many_arguments)]
fn d1(s: usize, st: &mut State, world: &WorldView, frame: i32, g: Group, point: i64, go: bool, rej: Option<crate::botlog::Reject>, n: i64, val: i64, our_eta: i64, en_eta: i64, danger: i64, margin: i64) {
    let key = (g.lead, rej.map_or(0u8, |r| r as u8 + 1) + u8::from(go) * 100);
    if st.d1_last.0 == key && frame - st.d1_last.1 < 300 {
        return;
    }
    st.d1_last = (key, frame);
    icpt_features(st, world, frame, g, if point != 0 { point } else { g.target }, go, val);
    crate::engage_log::aa_icpt(s, frame, point, go, rej, n, val, our_eta, en_eta, danger, g.value, margin);
}

/// The group's way to its target: its cell, then points along it (8).
fn path_points(st: &State, g: Group, world: &WorldView) -> [i64; 10] {
    let _ = (st, world);
    let mut p = [0i64; 10];
    p[0] = g.cell;
    if !g.by_target && g.way_n > 0 {
        // Y-05: along the predicted (curved) way up to the target.
        let mut n = 1;
        for &w in &g.way[..g.way_n] {
            if n == 9 {
                break;
            }
            p[n] = w;
            n += 1;
            if dist2(w, g.target) <= 5 * 5 {
                break;
            }
        }
        p[n.min(9)] = g.target;
        return p;
    }
    for k in 1..=8 {
        p[k as usize] = cell_at(cx(g.cell) + (cx(g.target) - cx(g.cell)) * k / 8, cy(g.cell) + (cy(g.target) - cy(g.cell)) * k / 8);
    }
    p
}

/// An interception under way: contact, the end (group gone, passed,
/// timeout) or the abort (danger at the interceptors).
fn follow_up(st: &mut State, world: &WorldView, frame: i32) {
    let home = world.home;
    let lead = st.icpt.lead;
    let group = st.groups[..st.ng].iter().find(|g| g.lead == lead || dist2(g.cell, st.icpt.point) <= 10 * 10).copied();
    let (n, q, value, _, _) = icpt_group(st, world);
    let why = if n == 0 {
        "lost"
    } else if group.is_none() {
        "gone"
    } else if frame - st.icpt.start > INTERCEPT_MAX_FRAMES {
        "timeout"
    } else if ground_danger(world, q) > DANGER_FLOOR.max(value * DANGER_PCT / 100) {
        "danger"
    } else if group.is_some_and(|g| dist(g.cell, home) + 6 < dist(q, home)) {
        "passed"
    } else {
        ""
    };
    if why.is_empty() {
        return;
    }
    if why == "danger" {
        st.icpt_aborts += 1;
    } else {
        st.icpt_done += 1;
    }
    Line::new()
        .text("SC aa icpt end f=")
        .num(i64::from(frame))
        .kv("lead", lead)
        .text(" why=")
        .text(why)
        .kv("dur", i64::from(frame - st.icpt.start))
        .kv("contact", i64::from(st.icpt.contact))
        .kv("contact_out", st.icpt.contact_out)
        .kv("left", i64::from(n))
        .kv("sent", i64::from(st.icpt.n))
        .kv("air_left", group.map_or(0, |g| i64::from(g.n)))
        .log();
    for m in st.m[..st.n].iter_mut().filter(|m| m.role == R_ICPT) {
        m.role = R_HOME;
        m.since = frame;
    }
    st.icpt = ICPT_NONE;
}

fn icpt_group(st: &State, world: &WorldView) -> (i32, i64, i64, i64, i32) {
    let (mut n, mut x, mut y, mut v) = (0i64, 0i64, 0i64, 0i64);
    for m in st.m[..st.n].iter().filter(|m| m.role == R_ICPT) {
        let Some(u) = world.own_units().iter().find(|u| u.handle == m.h) else { continue };
        n += 1;
        x += cx(u.cell);
        y += cy(u.cell);
        v += i64::from(u.value);
    }
    if n == 0 {
        return (0, 0, 0, 0, 0);
    }
    (n as i32, cell_at(x / n, y / n), v, 0, 0)
}


// -------------------------------------------------------------- tactics

/// One tactics pass (every 15 frames): stations, escort, fire.
pub fn tactics(s: usize, ops: &Ops, world: &WorldView, exec: &mut Exec, frame: i32) {
    let st = state(s);
    if st.n == 0 {
        return;
    }
    let attack = &ops.ops[OP_ATTACK as usize].squad;
    // Memoize by the current snapshot index, including unsafe cells.
    let mut safe = [None; crate::perception::MAX_EN];
    use crate::squad::intercept::{Air, DISK, ZEP, OTHER};
    let mut map = Air::<{ crate::perception::MAX_EN }>::EMPTY;
    let zep = ty(TY_ZEP);
    let disk = TypeRef::techno_type("DISK").map_or(0, |t| t.0);
    let mut add = |i: usize| {
        let e = &world.en[i];
        if !e.air || e.hp <= 0 || e.cell == 0 || e.handle == 0 { return; }
        let kind = if e.ty == zep { ZEP } else if e.ty == disk { DISK } else { OTHER };
        map.add(kind, cx(e.cell), cy(e.cell), i);
    };
    let grid = crate::grid_build::get(world);
    // The fallback counts buildings more conservatively than the grid.
    let no_ground = !world.enemy_units().iter().any(|e| e.armed && !e.air)
        && if grid.is_some() {
            !world.enemy_buildings().iter().any(|b| b.defense)
        } else {
            world.en_bld_len == 0
        };
    if let Some(g) = &grid {
        for &i in &g.air_idx[..g.air_n] { add(i as usize); }
    } else {
        for i in 0..world.en_len { add(i); }
    }
    let mut slots = crate::squad::intercept::Slots::<{ crate::perception::MAX_OWN }>::EMPTY;
    for k in 0..st.n {
        if !crate::breaker::urgent(75_000) {
            return;
        }
        let m = st.m[k];
        let Some(i) = slots.resolve(m.slot, m.h, ops.len, |i| ops.roster[i].handle) else { continue };
        st.m[k].slot = i as u16;
        let e = &ops.roster[i];
        if e.repair_until > frame {
            continue;
        }
        let u = &world.own[e.idx as usize];
        if u.handle != m.h || u.hp <= 0 {
            continue;
        }
        // A Kirov overhead bombs what stands under it: step aside 4 cells
        // (C-06's rule; ft/c-engage does it for every AA unit).
        let (x, y) = (cx(u.cell), cy(u.cell));
        if let Some(j) = map.find(ZEP, x, y, 2) {
            let z = &world.en[j];
            let (dx, dy) = (cx(u.cell) - cx(z.cell), cy(u.cell) - cy(z.cell));
            let (dx, dy) = if dx == 0 && dy == 0 { (1, 0) } else { (dx, dy) };
            let d = (dx * dx + dy * dy).isqrt().max(1);
            exec.issue(u.handle, Command::Move, crate::util::cell_at(cx(u.cell) + dx * 4 / d, cy(u.cell) + dy * 4 / d), frame, true);
            st.sidesteps += 1;
            continue;
        }
        let reach = i64::from(aa(u.ty).reach) + ENGAGE_MARGIN;
        // No chase into enemy ground fire (smoke Y-04-danger: the HTKs
        // followed the Kirovs into 6 Rhinos and a coil, all 8 lost): away
        // from the base an aircraft over danger is left alone.
        let target = map.contact(x, y, reach).filter(|&(_, i)| {
            let e = &world.en[i];
            let r = world.home_radius + 6;
            if no_ground || dist2(e.cell, world.home) <= r * r {
                return true;
            }
            let ok = *safe[i].get_or_insert_with(|| ground_danger(world, e.cell) <= DANGER_FLOOR);
            if !ok {
                st.held_fire += 1;
            }
            ok
        });
        if let Some((kind, i)) = target {
            let t = world.en[i].handle;
            if m.role == R_ICPT && st.icpt.contact == 0 {
                st.icpt.contact = frame;
                st.icpt.contact_out = dist(u.cell, world.home);
                st.icpt_contacts += 1;
                Line::new()
                    .text("SC aa icpt contact f=")
                    .num(i64::from(frame))
                    .text(" at=")
                    .cell(u.cell)
                    .kv("out", st.icpt.contact_out)
                    .log();
            }
            // Preserve the earlier reflex and let ordinary defenders
            // already firing or guarding in range use automatic targeting.
            if exec.ordered_now(u.handle, frame) { continue; }
            if kind == OTHER && u.ty != ty(TY_AEGIS) {
                let range = reach - ENGAGE_MARGIN;
                if u.mission == Mission::Attack as i8 {
                    charge(COST_GET);
                    if get(Techno(u.handle), Prop::TargetInRange).unwrap_or(0) > 0 { continue; }
                } else if u.mission == Mission::Guard as i8 && dist2(u.cell, world.en[i].cell) <= range * range {
                    continue;
                }
            }
            if exec.last_target(u.handle) != t { st.attacks += 1; }
            exec.issue(u.handle, Command::Attack, t, frame, false);
            continue;
        }
        let spot = match m.role {
            // Y-03: with the main force wherever it is (gathering too), a
            // step behind its centroid.
            R_ESCORT if attack.centroid != 0 => toward(attack.centroid, world.home, 2),
            R_ICPT => st.icpt.point,
            // Y-06: by the naval yard, on the water 7 cells off it toward
            // the ship; within reach it holds. cap1: the spot must be a
            // cell of the ship's own water (the engine drops a ship's Move
            // to land or to another water body: Y-06 aimed at land between
            // amazon's two rivers); none there: it holds.
            R_SHIP if st.yard != 0 && dist2(u.cell, st.yard) <= (SHIP_CELLS - 4) * (SHIP_CELLS - 4) => 0,
            R_SHIP if st.yard != 0 => {
                if m.spot == 0 || m.station != st.yard {
                    st.m[k].station = st.yard;
                    st.m[k].spot = water_spot(toward(st.yard, u.cell, 7), u.cell);
                    st.ship_spots += 1;
                    if st.m[k].spot < 0 {
                        st.ship_no_water += 1;
                    }
                }
                st.m[k].spot.max(0)
            }
            _ => m.station,
        };
        // Back to its spot unless already moving there (smoke Y-04-danger:
        // idle at the meeting point, the engine's area guard took them at
        // the Rhinos nearby and a home order never went out while they
        // "moved").
        if spot != 0 && dist2(u.cell, spot) > 3 * 3 && (!u.moving || u.mission != Mission::Move as i8 || m.role == R_ICPT) {
            exec.issue(u.handle, Command::Move, spot, frame, false);
            if m.role == R_SHIP && st.ship_moves < 12 {
                st.ship_moves += 1;
                Line::new().text("SC aa ship move f=").num(i64::from(frame)).kv("h", u.handle).text(" at=").cell(u.cell).text(" spot=").cell(spot).kv("mission", i64::from(u.mission)).log();
            }
        }
    }
    charge(COST_STEP * 4 * (st.n * world.en_len) as i64 / 8);
}

// ------------------------------------------------------------ production

/// cap1: the cell nearest `want` (within `WATER_SEARCH` cells) on the
/// water body of a ship at `ship`, not under a bridge; -1 when there is
/// none. The engine drops a ship's Move to land, to other water, and to a
/// bridge cell (the order lands on the deck: amazon.mmx's two bridges
/// over each river refused every Move into them).
fn water_spot(want: i64, ship: i64) -> i64 {
    const WATER_SEARCH: i64 = 8;
    let zone = crate::squad::push::water(ship);
    if zone < 0 {
        return -1;
    }
    let ok = |c: i64| {
        crate::squad::push::water(c) == zone && {
            charge(COST_GET);
            get(Cell(c), Prop::BridgeDeck).unwrap_or(0) == 0
        }
    };
    if ok(want) {
        return want;
    }
    let (wx, wy) = (cx(want), cy(want));
    for r in 1..=WATER_SEARCH {
        let mut best = (i64::MAX, -1);
        for dy in -r..=r {
            for dx in -r..=r {
                if dx.abs().max(dy.abs()) != r || wx + dx < 0 || wy + dy < 0 {
                    continue;
                }
                let c = crate::util::cell_at(wx + dx, wy + dy);
                let d2 = dx * dx + dy * dy;
                if d2 < best.0 && ok(c) {
                    best = (d2, c);
                }
            }
        }
        if best.1 > 0 {
            return best.1;
        }
    }
    -1
}

/// Production asks (lib.rs phase 21, every 150 frames): the mobile AA the
/// need lacks, by side (Allies: IFVs and Rocketeers, Soviets: Flak Tracks,
/// Yuri: Gattling tanks), and the escort's.
pub fn asks(s: usize, prod: &mut Prod, world: &WorldView, frame: i32) {
    let st = state(s);
    if world.home == 0 {
        return;
    }
    // Y-06: two AA ships for the naval yard while the enemy has air.
    if st.yard != 0 && (st.air_hp > 0 || st.ready) {
        let have_ships = world.own_units().iter().filter(|u| kind_of(u.ty).is_some_and(ship_kind)).count() as i32;
        if let Some(k) = [TY_AEGIS, TY_HYD].into_iter().find(|&k| production::buildable(prod, ty(k))) {
            if have_ships < 2 {
                prod.ledger.refresh(OP_AA, 0, 2, ty(k), 2 - have_ships, 15, frame);
                st.asked += 1;
            }
        }
    }
    let lack = (st.need - st.have_fixed - st.have - st.ship_counted).max(0);
    d1_amount(s, st, prod, world, frame, lack);
    let escort_have = st.m[..st.n].iter().filter(|m| m.role == R_ESCORT).count() as i64;
    let escort_lack = (st.escort_want - escort_have).max(0);
    if lack == 0 && escort_lack == 0 {
        return;
    }
    // Urgent when air heads for us or raided lately; then readiness.
    let raid = st.recent_raids(frame) > 0 || st.groups[..st.ng].iter().any(|g| g.target != 0);
    let priority = if raid {
        60
    } else if st.ready {
        25
    } else {
        15
    };
    let can = |k: usize| production::buildable(prod, ty(k));
    // Allied: Rocketeers take half when they can be built (user: many of
    // them are strong); the others one type.
    let mut picks = [(0usize, 0i64); 2];
    if can(TY_FV) && can(TY_JJ) {
        picks = [(TY_FV, 50), (TY_JJ, 50)];
    } else if let Some(k) = [TY_FV, TY_HTK, TY_YTNK, TY_JJ].into_iter().find(|&k| can(k)) {
        picks[0] = (k, 100);
    }
    for (k, pct) in picks {
        if pct == 0 {
            continue;
        }
        let r = aa_rate(ty(k)).max(1);
        let n = ((lack * pct / 100 + r - 1) / r + escort_lack * pct / 100).clamp(0, 8) as i32;
        if n > 0 {
            production::ask(prod, ty(k), n, priority, OP_AA, frame);
            st.asked += 1;
        }
    }
}

/// D1 (inbox 19: the amount is the model's): every `D1_EVERY` frames
/// while enemy air is around or ready, the AA amount candidates: none more,
/// the need, the interception's 150%, twice the need; n = units of the
/// first buildable type, val = their fire, bud = the lack, pri = asked
/// priority, def = fixed + mobile + counted ship fire, en = air HP; net =
/// coverage of the need, percent.
const D1_EVERY: i32 = 900;

fn d1_amount(s: usize, st: &mut State, prod: &Prod, world: &WorldView, frame: i32, lack: i64) {
    if !(st.air_hp > 0 || st.ready) || frame - st.d1_amount_at < D1_EVERY {
        return;
    }
    st.d1_amount_at = frame;
    let Some(k) = [TY_FV, TY_HTK, TY_YTNK, TY_JJ].into_iter().find(|&k| production::buildable(prod, ty(k))) else {
        return;
    };
    let r = aa_rate(ty(k)).max(1);
    let cover = st.have_fixed + st.have + st.ship_counted;
    let need = st.need.max(1);
    let raid = st.recent_raids(frame) > 0 || st.groups[..st.ng].iter().any(|g| g.target != 0);
    let pri = if raid { 60 } else if st.ready { 25 } else { 15 };
    let mut c = [crate::engage_log::AaCand { go: false, sel: false, net: 0, n: 0, val: 0, bud: lack, pri, def: cover, en: st.air_hp }; 6];
    for (i, pct) in [0i64, 100, INTERCEPT_FIRE_PCT, 200].into_iter().enumerate() {
        let want = (st.need * pct / 100 - cover).max(0);
        let n = (want + r - 1) / r;
        c[i].go = n > 0;
        c[i].n = n;
        c[i].val = n * r;
        c[i].net = (cover + n * r) * 100 / need;
    }
    // cap4 item 5 (vera20k AirCover: mobile AA built 1:1 to the enemy's
    // air value, 1:2 when money is short; Kirovs count as air): two more
    // candidates by value, not fire; en = the enemy's air value there.
    let air_val: i64 = st.groups[..st.ng].iter().map(|g| g.value).sum();
    let own_val: i64 = st.m[..st.n].iter().filter_map(|m| world.own_units().iter().find(|u| u.handle == m.h)).map(|u| i64::from(u.value)).sum();
    let cost = i64::from(type_info(ty(k)).cost).max(1);
    charge(COST_STEP * (st.n * world.own_len) as i64 / 8);
    for (i, div) in [(4usize, 1i64), (5, 2)] {
        let want = (air_val / div - own_val).max(0);
        let n = (want + cost - 1) / cost;
        c[i].go = n > 0;
        c[i].n = n;
        c[i].val = n * r;
        c[i].net = (cover + n * r) * 100 / need;
        c[i].en = air_val;
        c[i].bud = own_val;
    }
    // Chosen: the need (what `asks` asks for), else none.
    let pick = if lack > 0 { 1 } else { 0 };
    c[pick].sel = true;
    crate::engage_log::aa_choice(s, frame, crate::operations::OP_HOME, st.dir, i64::from(st.recent_raids(frame)), &c);
}

/// D1: the escort share (candidates 0, the minimum, 25%, 50% of the
/// attack), when the attack has 4 or more and air is around; n = escorts,
/// val = their fire, bud = attack units, def = our home cover, en = air HP.
fn d1_escort(s: usize, st: &mut State, attack_units: i64, frame: i32) {
    if !(st.air_hp > 0 || st.ready) || attack_units < 4 || frame - st.d1_escort_at < D1_EVERY {
        return;
    }
    st.d1_escort_at = frame;
    let r = aa_rate(ty(TY_FV)).max(aa_rate(ty(TY_HTK))).max(1);
    let shares = [0, ESCORT_MIN, (attack_units * ESCORT_PCT / 100).max(ESCORT_MIN), attack_units / 2];
    let mut c = [crate::engage_log::AaCand { go: false, sel: false, net: 0, n: 0, val: 0, bud: attack_units, pri: 0, def: st.have_fixed + st.have, en: st.air_hp }; 4];
    for (i, n) in shares.into_iter().enumerate() {
        c[i].go = n > 0;
        c[i].n = n;
        c[i].val = n * r;
        c[i].net = n * r * 100 / st.need.max(1);
        c[i].sel = n == st.escort_want && !c[..i].iter().any(|x| x.sel);
    }
    crate::engage_log::aa_choice(s, frame, crate::operations::OP_ATTACK, st.dir, 0, &c);
}

/// The share of the enemy air our AA does not cover, percent (Y-03: the
/// strategy sizes the home guard by the rest).
pub fn uncovered_pct(s: usize) -> i64 {
    let st = state(s);
    if st.need <= 0 {
        return 100;
    }
    (100 - (st.have + st.have_fixed + st.ship_counted) * 100 / st.need).clamp(0, 100)
}

// ------------------------------------------------------------ mid layer

/// Y-05 mid layer: Guardian GIs (deployed, they hit air) stand between the
/// base and incoming air, in two halves that leapfrog: every
/// `LEAP_FRAMES` one half may pack up and move to its spot while the other
/// stays deployed. The line: `MID_CELLS` out toward the group (half A),
/// `MID_STEP` farther (half B), at most `MID_MAX` from home.
const LEAP_FRAMES: i32 = 300;
const MID_CELLS: i64 = 8;
const MID_STEP: i64 = 4;
const MID_MAX: i64 = 14;

fn mid_update(st: &mut State, world: &WorldView, frame: i32) {
    let home = world.home;
    let g = st.groups[..st.ng].iter().filter(|g| g.target != 0).min_by_key(|g| dist2(g.cell, home)).copied();
    match g {
        Some(g) if home != 0 && dist(g.cell, home) > MID_CELLS + 2 => {
            let out = (dist(g.cell, home) / 2).clamp(MID_CELLS, MID_MAX - MID_STEP);
            let a = toward(home, g.cell, out);
            if st.mid[0] == 0 || dist2(a, st.mid[0]) > 3 * 3 {
                st.mid = [a, toward(a, g.cell, MID_STEP)];
                st.mid_since = frame;
            }
        }
        _ if frame - st.mid_since > 1800 => st.mid = [0, 0],
        _ => {}
    }
    let phase = (frame / LEAP_FRAMES) & 1;
    if st.mid[0] != 0 && phase != st.mid_phase {
        st.leaps += 1;
    }
    st.mid_phase = phase;
}

/// For production's Guardian GI step (`deploy_infantry`): the `i`-th
/// guard's spot and whether it may pack up and move now; `None` when no
/// air is coming (production's own spot).
pub fn mid_spot(house: i64, i: i64) -> Option<(i64, bool)> {
    let st = by_house(house)?;
    if st.mid[0] == 0 {
        return None;
    }
    let half = (i & 1) as usize;
    Some((st.mid[half], half as i32 == st.mid_phase))
}

/// Fixed AA cap (production's AA defense, user: "少量"): a few, one more
/// per two recent raids.
pub fn fixed_full(house: i64, frame: i32) -> bool {
    by_house(house).is_some_and(|st| st.fixed_n >= FIXED_BASE + st.recent_raids(frame) / 2)
}

/// Where production places an AA defense (Y-02): beside the first
/// station's building, toward the air; 0 for production's own rule.
pub fn tower_anchor(house: i64) -> i64 {
    let Some(st) = by_house(house) else { return 0 };
    if st.ns == 0 || st.dir == 0 {
        return 0;
    }
    // Spread over the stations, the first (bombed, yard) first.
    st.stations[st.fixed_n.max(0) as usize % st.ns]
}

// --------------------------------------------------------------- status

pub fn status(s: usize, frame: i32) {
    let st = state(s);
    if st.house == 0 || st.need == 0 && st.n == 0 {
        return;
    }
    let mut roles = [0i64; 4];
    for m in &st.m[..st.n] {
        roles[m.role as usize] += 1;
    }
    let mut l = Line::new();
    l
        .text("SC aa f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("ready", i64::from(st.ready))
        .kv("kirov_mem", i64::from(st.kirov_mem))
        .kv("air_hp", st.air_hp)
        .kv("need", st.need)
        .kv("have", st.have)
        .kv("fixed", st.have_fixed)
        .kv("fixed_n", st.fixed_n)
        .kv("raids", i64::from(st.raids))
        .kv("bombs", i64::from(st.bombs));
    for (i, n) in roles.iter().enumerate() {
        l.kv(ROLE_NAMES[i], *n);
    }
    l.kv("escort_want", st.escort_want)
        .kv("claimed", i64::from(st.claimed))
        .kv("released", i64::from(st.released))
        .kv("asked", i64::from(st.asked))
        .kv("attacks", i64::from(st.attacks))
        .kv("sidesteps", i64::from(st.sidesteps))
        .kv("ship_rate", st.ship_rate)
        .kv("ship_counted", st.ship_counted)
        .log();
    // ft/main round 5: cap1's ship spots and cap3's aa_off on their own
    // line: appended to `SC aa` they went past the line's 240 bytes (the
    // line cut mid-word) and aa_off after `have` broke the line's fixed
    // field order (statecraft eval/botlog.py LANES aa_status).
    Line::new()
        .text("SC aa3 f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("aa_off", st.aa_off)
        .kv("ship_spots", st.ship_spots)
        .kv("ship_no_water", st.ship_no_water)
        .log();
    // The interception and track half (a line holds 240 bytes).
    Line::new()
        .text("SC aa2 f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("icpt_go", i64::from(st.icpt_go))
        .kv("icpt_contacts", i64::from(st.icpt_contacts))
        .kv("icpt_done", i64::from(st.icpt_done))
        .kv("icpt_aborts", i64::from(st.icpt_aborts))
        .kv("stay_danger", i64::from(st.icpt_danger))
        .kv("stay_late", i64::from(st.icpt_late))
        .kv("stay_weak", i64::from(st.icpt_weak))
        .kv("held_fire", i64::from(st.held_fire))
        .kv("leaps", i64::from(st.leaps))
        .text(" mid=")
        .cell(st.mid[0])
        .kv("err_n", st.err_n)
        .kv("err_curved", st.err_curved / st.err_n.max(1))
        .kv("err_straight", st.err_straight / st.err_n.max(1))
        .text(" dir=")
        .cell(st.dir)
        .log();
}

/// cap4 item 5 (vera20k AirCover: intercept slow air only when safe: no
/// enemy defense within 8 cells and the enemy ground force under half our
/// home AA): those inputs beside our own danger test, per interception
/// decision (`SC aa icpt feat`; the D1 think is `aa_icpt`). towers8 =
/// enemy defenses within `COVER_TOWER_CELLS` of the point, ground12 =
/// armed enemy ground value within `DANGER_CELLS`, home_aa = our home AA
/// members' value, speed = the group's cells per 100 frames, kirovs.
const COVER_TOWER_CELLS: i64 = 8;

fn icpt_features(st: &State, world: &WorldView, frame: i32, g: Group, point: i64, go: bool, home_aa: i64) {
    if cfg!(feature = "play") || point == 0 {
        return;
    }
    let towers = world.enemy_buildings().iter().filter(|b| b.defense && dist2(b.cell, point) <= COVER_TOWER_CELLS * COVER_TOWER_CELLS).count() as i64;
    let ground: i64 = world.enemy_units().iter().filter(|e| e.armed && !e.air && dist2(e.cell, point) <= DANGER_CELLS * DANGER_CELLS).map(|e| i64::from(e.value)).sum();
    charge(COST_STEP * (world.en_len + world.en_bld_len) as i64);
    let speed = (g.vx * g.vx + g.vy * g.vy).isqrt();
    let safe = towers == 0 && ground * 2 < home_aa;
    let _ = st;
    Line::new()
        .text("SC aa icpt feat f=")
        .num(i64::from(frame))
        .kv("lead", g.lead)
        .kv("go", i64::from(go))
        .text(" point=")
        .cell(point)
        .kv("towers8", towers)
        .kv("ground12", ground)
        .kv("home_aa", home_aa)
        .kv("speed", speed)
        .kv("kirovs", i64::from(g.kirovs))
        .kv("air_val", g.value)
        .kv("cover_safe", i64::from(safe))
        .log();
}

pub(super) fn forget(s: usize, h: i64) {
    let st = state(s);
    if let Some(i) = st.m[..st.n].iter().position(|m| m.h == h) {
        st.n -= 1;
        st.m[i] = st.m[st.n];
    }
}
