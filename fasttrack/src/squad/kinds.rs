//! What the squad layer needs to know of a type, read once per match from
//! the rules: its role (sniper, IFV, long-range artillery, suicide unit)
//! and its weapon reach (the longest `Range=` of its Primary/Secondary,
//! and the Primary's `MinimumRange=`), for the danger map and the firing
//! spots. Its own cache, so `util`'s type cache stays as it is.

use vera20k_sdk::prelude::*;
use vera20k_sdk::{Rules, name_of};

use crate::params::parse_pct;

pub const R_SNIPER: u8 = 1 << 0;
pub const R_IFV: u8 = 1 << 1;
/// Long-range strike (user notes: V3, Dreadnought, carrier, Prism tank).
pub const R_ARTY: u8 = 1 << 2;
/// Blows itself up: not a home defender (it keeps its own rule).
pub const R_SUICIDE: u8 = 1 << 3;

const SNIPERS: &[&str] = &["SNIPE"];
const IFVS: &[&str] = &["FV"];
const ARTY: &[&str] = &["V3", "SREF", "DRED", "CARRIER"];
const SUICIDE: &[&str] = &["DTRUCK", "TERROR", "DEMOTRUCK"];

/// ft/k-crew (FASTTRACK item 6, user 12-19): what an infantry type is as
/// an IFV crew. The whitelist: engineers (repair), snipers, SEALs and
/// Tanya (anti-infantry), Tesla troopers (ground; the tech is ours once we
/// own one), spies (the IFV raids, which also carry engineers). Everyone
/// else stays out; GIs and Guardian GIs never board.
pub const CREW_NONE: u8 = 0;
pub const CREW_REPAIR: u8 = 1;
pub const CREW_SNIPER: u8 = 2;
pub const CREW_AI: u8 = 3;
pub const CREW_TESLA: u8 = 4;
pub const CREW_SPY: u8 = 5;
pub const CREW_NAMES: [&str; 6] = ["other", "repair", "sniper", "ai", "tesla", "spy"];
const CREWS: &[(&str, u8)] = &[
    ("ENGINEER", CREW_REPAIR),
    ("SENGINEER", CREW_REPAIR),
    ("YENGINEER", CREW_REPAIR),
    ("SNIPE", CREW_SNIPER),
    ("GHOST", CREW_AI),
    ("TANY", CREW_AI),
    ("SHK", CREW_TESLA),
    ("SPY", CREW_SPY),
];

#[derive(Clone, Copy)]
pub struct Kind {
    pub ty: i64,
    pub role: u8,
    /// Weapon reach and minimum range, tenths of a cell (0: unknown).
    pub range10: i32,
    pub min10: i32,
    /// `Naval=yes` (ships: the naval push lane).
    pub naval: bool,
    /// ft/k-crew: its IFV crew class (`CREW_*`).
    pub crew: u8,
}

impl Kind {
    const EMPTY: Self = Self { ty: 0, role: 0, range10: 0, min10: 0, naval: false, crew: CREW_NONE };

    pub fn is(&self, role: u8) -> bool {
        self.role & role != 0
    }

    /// Reach in whole cells (rounded up), `default` when unknown.
    pub fn reach(&self, default: i64) -> i64 {
        if self.range10 <= 0 { default } else { (i64::from(self.range10) + 9) / 10 }
    }

    pub fn min_range(&self) -> i64 {
        i64::from(self.min10) / 10
    }
}

const CACHE: usize = 256;
static mut KINDS: [Kind; CACHE] = [Kind::EMPTY; CACHE];

/// The cached facts of TechnoType `ty`.
pub fn kind(ty: i64) -> Kind {
    if ty == 0 {
        return Kind::EMPTY;
    }
    // SAFETY: single-threaded module; no reference outlives this call.
    let cache = unsafe { &mut *(&raw mut KINDS) };
    let mut at = (ty as u64 as usize).wrapping_mul(2654435761) % CACHE;
    for _ in 0..CACHE {
        let slot = &mut cache[at];
        if slot.ty == ty {
            return *slot;
        }
        if slot.ty == 0 {
            crate::exec::charge(crate::exec::COST_GET * 6);
            *slot = read(ty);
            return *slot;
        }
        at = (at + 1) % CACHE;
    }
    read(ty)
}

fn read(ty: i64) -> Kind {
    let mut buf = [0u8; 32];
    let name = name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut buf).unwrap_or("");
    let mut role = 0;
    for (list, r) in [(SNIPERS, R_SNIPER), (IFVS, R_IFV), (ARTY, R_ARTY), (SUICIDE, R_SUICIDE)] {
        if list.iter().any(|n| *n == name) {
            role |= r;
        }
    }
    let mut range10 = 0;
    let mut min10 = 0;
    for (k, key) in super::logic::WEAPON_KEYS.iter().enumerate() {
        let mut w = [0u8; 48];
        let Ok(text) = Rules::get(name, key, &mut w) else { continue };
        let text = text.split(';').next().unwrap_or("").trim();
        if text.is_empty() || text.eq_ignore_ascii_case("none") {
            continue;
        }
        let mut weapon = [0u8; 48];
        let len = text.len().min(weapon.len());
        weapon[..len].copy_from_slice(&text.as_bytes()[..len]);
        let weapon = core::str::from_utf8(&weapon[..len]).unwrap_or("");
        let mut v = [0u8; 24];
        if let Ok(r) = Rules::get(weapon, "Range", &mut v) {
            // Hundredths of a cell; negative ranges (special) stay unknown.
            if let Some(h) = parse_pct(r.split(';').next().unwrap_or("")) {
                range10 = range10.max(h / 10);
            }
        }
        if k == 0 || (k == 2 && min10 == 0) {
            let mut v = [0u8; 24];
            if let Ok(r) = Rules::get(weapon, "MinimumRange", &mut v) {
                min10 = parse_pct(r.split(';').next().unwrap_or("")).unwrap_or(0) / 10;
            }
        }
    }
    let mut v = [0u8; 16];
    let naval = Rules::get(name, "Naval", &mut v).is_ok_and(|t| {
        let t = t.split(';').next().unwrap_or("").trim();
        t.eq_ignore_ascii_case("yes") || t.eq_ignore_ascii_case("true") || t == "1"
    });
    let crew = CREWS.iter().find(|c| c.0 == name).map_or(CREW_NONE, |c| c.1);
    Kind { ty, role, range10, min10, naval, crew }
}

/// ft/k-crew: the IFV crew class of `ty` (`CREW_NONE`: not allowed in).
pub fn crew_class(ty: i64) -> u8 {
    kind(ty).crew
}

/// Whether a unit of `ty` standing in `zone` (home zone `home_zone`; air
/// units go anywhere) can defend the base: everything but suicide units
/// and ships (user 12-06: snipers in IFVs, AA and most mobile units go
/// home; a lone suicide unit keeps its own rule).
pub fn home_fit(ty: i64, air: bool, zone: i32, home_zone: i32) -> bool {
    !kind(ty).is(R_SUICIDE) && (air || home_zone < 0 || zone == home_zone)
}

/// The TechnoType reference of `name` (0: none in these rules).
pub fn type_named(name: &str) -> i64 {
    TypeRef::techno_type(name).map_or(0, |t| t.0)
}

/// Read-ahead must not consume the first charged kind() miss. Keep a
/// separate range-only cache, ending the page after a rules lookup.
pub fn preview_range(ty: i64) -> (i32, bool) {
    static mut RANGES: [(i64, i32); CACHE] = [(0, 0); CACHE];
    if ty == 0 { return (0, false); }
    // SAFETY: single-threaded, no callback during a lookup.
    let slot = unsafe { &mut RANGES[(ty as usize).wrapping_mul(31) % CACHE] };
    if slot.0 == ty { return (slot.1, false); }
    let cache = unsafe { &*(&raw const KINDS) };
    let at = (ty as usize).wrapping_mul(2654435761) % CACHE;
    if cache[at].ty == ty {
        *slot = (ty, cache[at].range10);
        return (slot.1, false);
    }
    *slot = (ty, read(ty).range10);
    (slot.1, true)
}
