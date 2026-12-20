//! Engine events banter listens to (RFC 0001 appendix 4.3 and stock 2):
//! `Fire` of Kirovs (bombing runs), `Killed` of buildings, harvesters,
//! aircraft and valuable units (harvester losses and kills, air strikes,
//! aircraft shot down, Tanya), `SpiedBy` on buildings (our spy in an enemy
//! refinery; an enemy spy entering ours is not a death),
//! `HouseTransferred` of buildings (an enemy building captured) and
//! `SuperWeaponLaunched` (our lightning storm, an enemy superweapon aimed
//! at us, an enemy iron curtain).
//!
//! Records arrive in `on_events` (the module phase); each is kept with the
//! owners and types read at once (the victim of a `Killed` may already be
//! gone) in a ring the seats read at their next think (`detect.rs`), each
//! from its own cursor. Object triggers bind by type: `Killed` takes each
//! building, harvester, aircraft or valuable unit type, `SpiedBy` and
//! `HouseTransferred` each building type, the first time perception meets
//! it (`detect::watch_type`), so no event is asked for the many cheap
//! units.

use vera20k_sdk::prelude::*;
use vera20k_sdk::{EventRecord, Trigger, TriggerRef, get};

use crate::params::p;
use crate::util::Line;

/// Dispatch keys (`lib.rs` `on_events!`); 1 is the order-refused one.
pub const KEY_FIRE: i32 = 11;
pub const KEY_KILLED: i32 = 12;
pub const KEY_SPIED: i32 = 13;
pub const KEY_SW: i32 = 14;
pub const KEY_XFER: i32 = 15;

pub const EV_FIRE: u8 = 1;
pub const EV_KILLED: u8 = 2;
pub const EV_SPIED: u8 = 3;
pub const EV_SW: u8 = 4;
pub const EV_XFER: u8 = 5;

/// One event as the seats read it. Owners are house handles (0 unknown).
#[derive(Clone, Copy)]
pub struct Raw {
    pub seq: u32,
    pub kind: u8,
    pub frame: i32,
    /// `Fire`: the Kirov; `Killed`: the victim; `SpiedBy`,
    /// `HouseTransferred`: the building; `SuperWeaponLaunched`: 0.
    pub subject: i64,
    /// The subject's owner (`SuperWeaponLaunched`: the launching house).
    pub sub_owner: i64,
    pub sub_type: i64,
    /// `Fire`: the target; `Killed`: the killer; `SpiedBy`: the spy;
    /// `HouseTransferred`: the old owner.
    pub other: i64,
    pub oth_owner: i64,
    /// `Killed`: the killer's type.
    pub oth_type: i64,
    /// A cell reference: the target cell, the death cell.
    pub cell: i64,
    /// `SuperWeaponLaunched`: the superweapon type index.
    pub id: i32,
}

impl Raw {
    const EMPTY: Self = Self {
        seq: 0,
        kind: 0,
        frame: 0,
        subject: 0,
        sub_owner: 0,
        sub_type: 0,
        other: 0,
        oth_owner: 0,
        oth_type: 0,
        cell: 0,
        id: -1,
    };
}

const RING: usize = 128;

/// Superweapon types banter names: nuke, lightning storm, then the others
/// in `kinds::NAMES_SW_OTHER` order (iron curtain, chronosphere, psychic
/// dominator, genetic mutator).
pub const SW_NAMES: [&str; 6] = [
    "NukeSpecial",
    "LightningStormSpecial",
    "IronCurtainSpecial",
    "ChronoSphereSpecial",
    "PsychicDominatorSpecial",
    "GeneticConverterSpecial",
];
pub const SW_I_NUKE: usize = 0;
pub const SW_I_STORM: usize = 1;
pub const SW_I_CURTAIN: usize = 2;
pub const SW_I_DOMINATOR: usize = 4;
pub const SW_I_MUTATOR: usize = 5;

struct State {
    ring: [Raw; RING],
    seq: u32,
    killed: TriggerRef,
    spied: TriggerRef,
    xfer: TriggerRef,
    /// Superweapon type index of each `SW_NAMES` entry, -1 if absent.
    sw: [i32; 6],
    installed: bool,
}

static mut STATE: State = State {
    ring: [Raw::EMPTY; RING],
    seq: 0,
    killed: TriggerRef(0),
    spied: TriggerRef(0),
    xfer: TriggerRef(0),
    sw: [-1; 6],
    installed: false,
};

fn state() -> &'static mut State {
    // SAFETY: single-threaded module; no caller keeps the reference across
    // another call to this accessor.
    unsafe { &mut *(&raw mut STATE) }
}

/// Scenario start: creates the four triggers.
pub fn install() {
    let st = state();
    for (i, name) in SW_NAMES.iter().enumerate() {
        st.sw[i] = TypeRef::super_weapon(name).map_or(-1, |t| t.id());
    }
    let zep = TypeRef::techno_type("ZEP");
    let refinery = TypeRef::techno_type("NAREFN");
    let mut ok = 0;
    if let Ok(zep) = zep {
        ok += Trigger::on(Event::FIRE).bind(zep).enqueue(KEY_FIRE).done().is_ok() as i64;
    }
    // Object triggers start bound to one type; `watch_type` adds the rest.
    if let Ok(r) = refinery {
        if let Ok(t) = Trigger::on(Event::KILLED).bind(r).enqueue(KEY_KILLED).done() {
            st.killed = t;
            ok += 1;
        }
        if let Ok(t) = Trigger::on(Event::SPIED_BY).bind(r).enqueue(KEY_SPIED).done() {
            st.spied = t;
            ok += 1;
        }
        if let Ok(t) = Trigger::on(Event::HOUSE_TRANSFERRED).bind(r).enqueue(KEY_XFER).done() {
            st.xfer = t;
            ok += 1;
        }
    }
    ok += Trigger::on(Event::SUPER_WEAPON_LAUNCHED).enqueue(KEY_SW).done().is_ok() as i64;
    st.installed = true;
    Line::new()
        .text("SC banter: event triggers")
        .kv("made", ok)
        .kv("nuke", i64::from(st.sw[SW_I_NUKE]))
        .kv("storm", i64::from(st.sw[SW_I_STORM]))
        .log();
}

/// Binds `Killed` (and `SpiedBy`, `HouseTransferred` for a building) to
/// type `ty`; the caller calls it once per type (`kinds::first_watch`).
pub fn bind_type(ty: i64, building: bool) {
    let st = state();
    if !st.installed {
        return;
    }
    if st.killed.0 != 0 {
        let _ = st.killed.bind(TypeRef(ty));
    }
    if building && st.spied.0 != 0 {
        let _ = st.spied.bind(TypeRef(ty));
    }
    if building && st.xfer.0 != 0 {
        let _ = st.xfer.bind(TypeRef(ty));
    }
}

/// The superweapon type index of `SW_NAMES[i]` (-1 absent).
pub fn sw_index(i: usize) -> i32 {
    state().sw.get(i).copied().unwrap_or(-1)
}

fn owner(handle: i64) -> i64 {
    if handle == 0 { 0 } else { get(Techno(handle), Prop::Owner).unwrap_or(0) }
}

fn ty(handle: i64) -> i64 {
    if handle == 0 { 0 } else { get(Techno(handle), Prop::Type).unwrap_or(0) }
}

fn push(mut raw: Raw) {
    let st = state();
    st.seq = st.seq.wrapping_add(1).max(1);
    raw.seq = st.seq;
    st.ring[st.seq as usize % RING] = raw;
}

/// The events after cursor `after`, oldest first; returns the new cursor.
/// A seat that fell more than the ring behind loses the oldest.
pub fn since(after: u32, mut f: impl FnMut(&Raw)) -> u32 {
    let st = state();
    let newest = st.seq;
    let behind = newest.wrapping_sub(after);
    let from = if behind as usize > RING { newest.wrapping_sub(RING as u32) } else { after };
    let mut s = from;
    while s != newest {
        s = s.wrapping_add(1);
        let raw = &st.ring[s as usize % RING];
        if raw.seq == s {
            f(raw);
        }
    }
    newest
}

/// The cursor now (a seat starts here).
pub fn cursor() -> u32 {
    state().seq
}

fn cell_of(x: i32, y: i32) -> i64 {
    crate::util::cell_at(i64::from(x) / 256, i64::from(y) / 256)
}

pub fn on_fire(r: &EventRecord) {
    push(Raw {
        kind: EV_FIRE,
        frame: r.frame,
        subject: r.subject,
        sub_owner: owner(r.subject),
        other: r.other,
        oth_owner: owner(r.other),
        cell: r.cell,
        ..Raw::EMPTY
    });
}

pub fn on_killed(r: &EventRecord) {
    let raw = Raw {
        kind: EV_KILLED,
        frame: r.frame,
        subject: r.subject,
        sub_owner: owner(r.subject),
        sub_type: ty(r.subject),
        other: r.other,
        oth_owner: owner(r.other),
        oth_type: ty(r.other),
        cell: cell_of(r.x, r.y),
        ..Raw::EMPTY
    };
    push(raw);
}

pub fn on_spied(r: &EventRecord) {
    let raw = Raw {
        kind: EV_SPIED,
        frame: r.frame,
        subject: r.subject,
        sub_owner: owner(r.subject),
        sub_type: ty(r.subject),
        other: r.other,
        oth_owner: owner(r.other),
        cell: r.cell,
        ..Raw::EMPTY
    };
    if p().banter_log_events != 0 {
        Line::new()
            .text("SC banter raw SpiedBy f=")
            .num(i64::from(r.frame))
            .kv("bld", raw.subject)
            .kv("bld_owner", raw.sub_owner)
            .kv("spy", raw.other)
            .kv("spy_owner", raw.oth_owner)
            .kv("rec_house", r.house)
            .log();
    }
    push(raw);
}

pub fn on_sw(r: &EventRecord) {
    // ft/c-engage C-01 guardrail 5: own launches, for selling.
    crate::exec::note_launch(r.house, r.frame as i32);
    let raw = Raw {
        kind: EV_SW,
        frame: r.frame,
        sub_owner: r.house,
        cell: r.cell,
        id: r.id,
        ..Raw::EMPTY
    };
    if p().banter_log_events != 0 {
        Line::new()
            .text("SC banter raw SuperWeaponLaunched f=")
            .num(i64::from(r.frame))
            .kv("house", r.house)
            .kv("type", i64::from(r.id))
            .kv("cell", r.cell)
            .log();
    }
    push(raw);
}

pub fn on_xfer(r: &EventRecord) {
    let raw = Raw {
        kind: EV_XFER,
        frame: r.frame,
        subject: r.subject,
        sub_owner: owner(r.subject),
        sub_type: ty(r.subject),
        other: r.house,
        oth_owner: r.house,
        id: r.value as i32,
        ..Raw::EMPTY
    };
    if p().banter_log_events != 0 {
        Line::new()
            .text("SC banter raw HouseTransferred f=")
            .num(i64::from(r.frame))
            .kv("bld", raw.subject)
            .kv("new_owner", raw.sub_owner)
            .kv("old_owner", r.house)
            .kv("mind", r.value)
            .log();
    }
    push(raw);
}
