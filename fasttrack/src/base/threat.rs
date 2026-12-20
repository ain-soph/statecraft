//! ft/j-place: per-type weapon numbers the base needs (J lane): what a
//! bomber unloads on a building and how hard our anti-air hits it, read
//! once per type from the rules (`Primary=`/`Secondary=`, `Damage=`,
//! `Burst=`, `ROF=`, the warhead's `Verses=`, `Ammo=`, `Strength=`,
//! `Armor=`).

use vera20k_sdk::name_of;
use vera20k_sdk::prelude::*;

use crate::exec::{COST_GET, charge};
use crate::params::{parse_int, parse_pct};
use crate::sw_logic::{ARMORS, armor_index, parse_verses};

#[derive(Clone, Copy)]
pub struct Arms {
    pub ty: i64,
    pub strength: i32,
    pub armor: u8,
    /// `Speed=` of the type.
    pub speed: i32,
    /// The ground weapon: damage of one volley (Damage x Burst), its ROF,
    /// its warhead's Verses; `ammo` volleys (-1: unlimited, the Kirov).
    pub g_dmg: i32,
    pub g_rof: i32,
    pub g_verses: [i16; ARMORS],
    pub ammo: i32,
    /// The anti-air weapon: damage of one volley, ROF, Verses, reach (cells).
    pub a_dmg: i32,
    pub a_rof: i32,
    pub a_verses: [i16; ARMORS],
    pub a_reach: i32,
}

const ARMS_EMPTY: Arms = Arms {
    ty: 0,
    strength: 0,
    armor: 0,
    speed: 0,
    g_dmg: 0,
    g_rof: 60,
    g_verses: [100; ARMORS],
    ammo: -1,
    a_dmg: 0,
    a_rof: 60,
    a_verses: [100; ARMORS],
    a_reach: 0,
};

impl Arms {
    /// What one sortie (all its ammo) does to `armor`; unlimited ammo
    /// counts `unlimited` volleys.
    pub fn payload(&self, armor: u8, unlimited: i64) -> i64 {
        let volleys = if self.ammo > 0 { i64::from(self.ammo) } else { unlimited };
        self.volley(armor) * volleys
    }

    pub fn volley(&self, armor: u8) -> i64 {
        i64::from(self.g_dmg) * i64::from(self.g_verses[usize::from(armor).min(ARMORS - 1)]) / 100
    }

    /// Anti-air damage per 1000 frames against `armor`.
    pub fn aa_rate(&self, armor: u8) -> i64 {
        if self.a_dmg <= 0 {
            return 0;
        }
        i64::from(self.a_dmg) * i64::from(self.a_verses[usize::from(armor).min(ARMORS - 1)]) / 100 * 1000 / i64::from(self.a_rof.max(1))
    }
}

const CACHE: usize = 128;
static mut ARMS: [Arms; CACHE] = [ARMS_EMPTY; CACHE];

pub fn arms(ty: i64) -> Arms {
    if ty == 0 {
        return ARMS_EMPTY;
    }
    // SAFETY: single-threaded module; no reference is kept.
    let table = unsafe { &mut *(&raw mut ARMS) };
    let mut at = (ty as u64 as usize).wrapping_mul(31) % CACHE;
    for _ in 0..CACHE {
        if table[at].ty == ty {
            return table[at];
        }
        if table[at].ty == 0 {
            table[at] = read(ty);
            return table[at];
        }
        at = (at + 1) % CACHE;
    }
    read(ty)
}

fn rule<'a>(section: &str, key: &str, out: &'a mut [u8; 64]) -> Option<&'a str> {
    let mut raw = [0u8; 64];
    charge(COST_GET);
    let text = Rules::get(section, key, &mut raw).ok()?;
    let text = text.split(';').next().unwrap_or("").trim();
    if text.is_empty() || text.eq_ignore_ascii_case("none") {
        return None;
    }
    let len = text.len().min(out.len());
    out[..len].copy_from_slice(&text.as_bytes()[..len]);
    core::str::from_utf8(&out[..len]).ok()
}

fn int(section: &str, key: &str, default: i32) -> i32 {
    let mut b = [0u8; 64];
    rule(section, key, &mut b).and_then(parse_int).unwrap_or(default)
}

fn read(ty: i64) -> Arms {
    let mut nb = [0u8; 32];
    let name = name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut nb).unwrap_or("");
    let mut a = Arms { ty, ..ARMS_EMPTY };
    a.strength = int(name, "Strength", 300).max(1);
    a.speed = int(name, "Speed", 4).max(1);
    a.ammo = int(name, "Ammo", -1);
    let mut ab = [0u8; 64];
    a.armor = rule(name, "Armor", &mut ab).map_or(0, armor_index) as u8;
    for key in ["Primary", "Secondary", "ElitePrimary"] {
        let mut w = [0u8; 64];
        let Some(weapon) = rule(name, key, &mut w) else { continue };
        let damage = int(weapon, "Damage", 0).max(0);
        let burst = int(weapon, "Burst", 1).max(1);
        let rof = int(weapon, "ROF", 60).max(1);
        let mut wb = [0u8; 64];
        let verses = match rule(weapon, "Warhead", &mut wb) {
            Some(wh) => {
                let mut vb = [0u8; 64];
                rule(wh, "Verses", &mut vb).map_or([100; ARMORS], parse_verses)
            }
            None => [100; ARMORS],
        };
        let mut pb = [0u8; 64];
        let (aa, ag) = match rule(weapon, "Projectile", &mut pb) {
            Some(p) => {
                let mut x = [0u8; 64];
                let aa = rule(p, "AA", &mut x).and_then(crate::logic::ini_bool);
                let mut y = [0u8; 64];
                let ag = rule(p, "AG", &mut y).and_then(crate::logic::ini_bool);
                (aa.unwrap_or(false), ag.unwrap_or(true))
            }
            None => (false, true),
        };
        if aa && a.a_dmg == 0 {
            a.a_dmg = damage * burst;
            a.a_rof = rof;
            a.a_verses = verses;
            let mut rb = [0u8; 64];
            a.a_reach = rule(weapon, "Range", &mut rb).and_then(parse_pct).unwrap_or(600) / 100;
        }
        if ag && a.g_dmg == 0 && key != "ElitePrimary" {
            a.g_dmg = damage * burst;
            a.g_rof = rof;
            a.g_verses = verses;
        }
    }
    a
}

/// `Armor=` and `Strength=` of a building or unit type (0, 1 if unknown).
pub fn body(ty: i64) -> (u8, i32) {
    let a = arms(ty);
    (a.armor, a.strength)
}
