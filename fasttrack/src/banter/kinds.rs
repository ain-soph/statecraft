//! What banter needs to know of a TechnoType beyond `util::type_info`:
//! Kirov, spy, superweapon structures, and whether it can shoot at
//! aircraft (read from the rules once per type and match). Also the
//! provisional air-defense valuation for the enemy-Kirov tiers: the
//! strategy layer has no anti-air valuation yet; when it gets one, the
//! tier should read that instead (DESIGN.md "台词系统").

use vera20k_sdk::prelude::*;
use vera20k_sdk::{Rules, get, name_of};

use crate::params::p;
use crate::perception::WorldView;
use crate::util::{F_YARD, type_info};

use super::triggers::{AA_CAN_FIX, AA_CANNOT_FIX, AA_ENOUGH};

pub const K_KIROV: u16 = 1 << 0;
pub const K_SPY: u16 = 1 << 1;
pub const K_NUKE: u16 = 1 << 2;
pub const K_WEATHER: u16 = 1 << 3;
pub const K_SW_OTHER: u16 = 1 << 4;
pub const K_AA: u16 = 1 << 5;
/// `events::bind_type` was called for the type (`first_watch`).
const K_WATCHED: u16 = 1 << 6;
const K_READ: u16 = 1 << 7;
pub const K_TANYA: u16 = 1 << 8;
/// Apocalypse tank.
pub const K_APOC: u16 = 1 << 9;

/// In `events::SW_NAMES` order from its index 2.
const NAMES_SW_OTHER: &[&str] = &["NAIRON", "GACSPH", "YAPPET", "YAGNTC"];

const CACHE: usize = 256;

#[derive(Clone, Copy)]
struct Slot {
    ty: i64,
    kind: u16,
    /// `events::SW_NAMES` index of a superweapon structure, else -1.
    sw: i8,
}

static mut KINDS: [Slot; CACHE] = [Slot { ty: 0, kind: 0, sw: 0 }; CACHE];

fn slots() -> &'static mut [Slot; CACHE] {
    // SAFETY: single-threaded module; no caller keeps the reference across
    // another call to this accessor.
    unsafe { &mut *(&raw mut KINDS) }
}

/// The `K_*` bits of TechnoType `ty`.
pub fn kind(ty: i64) -> u16 {
    slot(ty).map_or(0, |s| s.kind)
}

/// The `events::SW_NAMES` index of superweapon structure type `ty`.
pub fn sw_slot(ty: i64) -> Option<usize> {
    slot(ty).and_then(|s| usize::try_from(s.sw).ok())
}

/// True the first time it is asked for `ty` (then `events::bind_type`).
pub fn first_watch(ty: i64) -> bool {
    match slot(ty) {
        Some(s) if s.kind & K_WATCHED == 0 => {
            s.kind |= K_WATCHED;
            true
        }
        _ => false,
    }
}

fn slot(ty: i64) -> Option<&'static mut Slot> {
    if ty == 0 {
        return None;
    }
    let cache = slots();
    let mut at = (ty as u64 as usize).wrapping_mul(31) % CACHE;
    for _ in 0..CACHE {
        if cache[at].ty == ty {
            return Some(&mut cache[at]);
        }
        if cache[at].ty == 0 {
            let (kind, sw) = read(ty);
            cache[at] = Slot { ty, kind, sw };
            return Some(&mut cache[at]);
        }
        at = (at + 1) % CACHE;
    }
    None
}

fn read(ty: i64) -> (u16, i8) {
    let mut buf = [0u8; 32];
    let name = name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut buf).unwrap_or("");
    let mut kind = K_READ;
    let mut sw = -1i8;
    match name {
        "ZEP" => kind |= K_KIROV,
        "SPY" => kind |= K_SPY,
        "TANY" => kind |= K_TANYA,
        "HTNK" => kind |= K_APOC,
        "NAMISL" => {
            kind |= K_NUKE;
            sw = 0;
        }
        "GAWEAT" => {
            kind |= K_WEATHER;
            sw = 1;
        }
        n => {
            if let Some(i) = NAMES_SW_OTHER.iter().position(|o| *o == n) {
                kind |= K_SW_OTHER;
                sw = 2 + i as i8;
            }
        }
    }
    // Anti-air: a Primary or Secondary weapon whose projectile has AA=yes.
    for key in ["Primary", "Secondary"] {
        let mut weapon = [0u8; 48];
        let Ok(w) = Rules::get(name, key, &mut weapon) else {
            continue;
        };
        let w = w.split(';').next().unwrap_or("").trim();
        if w.is_empty() || w.eq_ignore_ascii_case("none") {
            continue;
        }
        let mut proj = [0u8; 48];
        let Ok(pj) = Rules::get(w, "Projectile", &mut proj) else {
            continue;
        };
        let pj = pj.split(';').next().unwrap_or("").trim();
        let mut aa = [0u8; 16];
        if let Ok(v) = Rules::get(pj, "AA", &mut aa) {
            let v = v.trim().as_bytes();
            if matches!(v.first(), Some(b'y' | b'Y' | b't' | b'T' | b'1')) {
                kind |= K_AA;
            }
        }
    }
    (kind, sw)
}

/// Our air defense against `threat` (value of the enemy aircraft we know
/// of), as a Kirov tier. All inputs are our own: our anti-air units and
/// defenses, our money, whether we still have a construction yard.
pub fn aa_tier(world: &WorldView, house: i64, threat: i64) -> u8 {
    let mut aa = 0i64;
    for u in world.own_units() {
        if !u.support && kind(u.ty) & K_AA != 0 {
            aa += i64::from(u.value);
        }
    }
    for b in &world.own_bld[..world.own_bld_len] {
        if b.defense && kind(b.ty) & K_AA != 0 {
            aa += i64::from(b.cost) * i64::from(b.hp) / 100;
        }
    }
    if aa * 100 >= threat * i64::from(p().banter_aa_enough_pct) {
        return AA_ENOUGH;
    }
    let money = get(House(house), Prop::Money).unwrap_or(0);
    let yard = world.own_bld[..world.own_bld_len].iter().any(|b| type_info(b.ty).has(F_YARD));
    if yard && money >= i64::from(p().banter_aa_fix_credits) { AA_CAN_FIX } else { AA_CANNOT_FIX }
}
