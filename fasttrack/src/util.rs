//! Cell maths, the per-type cache and the log line, shared by every layer.

use vera20k_sdk::prelude::*;
use vera20k_sdk::{get, name_of, Rules, Status};

// ------------------------------------------------------------- Cell maths

pub fn cx(cell: i64) -> i64 {
    i64::from(Cell(cell).x())
}

pub fn cy(cell: i64) -> i64 {
    i64::from(Cell(cell).y())
}

/// Whether `cell` is a map cell: objects off the map (a factory's product,
/// a passenger) read cell 0,0.
pub fn on_map_cell(cell: i64) -> bool {
    cell != 0 && (cx(cell) != 0 || cy(cell) != 0)
}

pub fn dist2(a: i64, b: i64) -> i64 {
    let (dx, dy) = (cx(a) - cx(b), cy(a) - cy(b));
    dx * dx + dy * dy
}

pub fn dist(a: i64, b: i64) -> i64 {
    dist2(a, b).isqrt()
}

pub fn cell_at(x: i64, y: i64) -> i64 {
    Cell::at(x.clamp(1, 1000) as u16, y.clamp(1, 1000) as u16).0
}

/// `from` moved `step` cells toward `to` (not past it).
pub fn toward(from: i64, to: i64, step: i64) -> i64 {
    let (dx, dy) = (cx(to) - cx(from), cy(to) - cy(from));
    let d = (dx * dx + dy * dy).isqrt().max(1);
    let step = step.min(d);
    cell_at(cx(from) + dx * step / d, cy(from) + dy * step / d)
}

/// Lanchester square-law ratio of two values, percent: ours^2 / theirs^2.
pub fn lanchester_pct(ours: i64, theirs: i64) -> i64 {
    if theirs <= 0 {
        return 100_000;
    }
    let (o, t) = (ours / 10, (theirs / 10).max(1));
    (o * o * 100 / (t * t)).min(100_000)
}

// ------------------------------------------------------------- Type cache

pub const F_HARVESTER: u16 = 1 << 0;
pub const F_MCV: u16 = 1 << 1;
pub const F_DEPOT: u16 = 1 << 2;
pub const F_YARD: u16 = 1 << 3;
pub const F_FACTORY: u16 = 1 << 4;
pub const F_REFINERY: u16 = 1 << 5;
pub const F_POWER: u16 = 1 << 6;
pub const F_TECH: u16 = 1 << 7;
/// r6: flies though not an aircraft (`ConsideredAircraft=yes`: the Kirov
/// ZEP, rocketeers, the Siege Chopper are vehicles or infantry); only
/// anti-air weapons hit it (r5: 322 refused attacks on Kirovs).
pub const F_FLIES: u16 = 1 << 8;
/// cap3: `Gunner=yes` (the IFV): the weapon is the slot its passenger's
/// `IFVMode=` picks (slot 0 empty), not the type's weapons.
pub const F_GUNNER: u16 = 1 << 9;
/// cap3: `OpenTopped=yes`: passengers fire their own weapons out of it.
pub const F_OPEN_TOP: u16 = 1 << 10;
/// cap3: `DeployFire=yes` and the deployed slot hits other than slot 0
/// (the Guardian GI: M60 standing, the AA/AT missile deployed): what the
/// object hits depends on `Deployed`.
pub const F_DEPLOY_HITS: u16 = 1 << 11;
/// The StateCraft kill trigger is bound to this type.
pub const F_WATCHED: u16 = 1 << 13;
/// `armed` was read (from an object: the type has no weapon property).
pub const F_ARMED_KNOWN: u16 = 1 << 14;
pub const F_ARMED: u16 = 1 << 15;

const NAMES_HARVESTER: &[&str] = &["HARV", "CMIN", "SMIN"];
const NAMES_MCV: &[&str] = &["AMCV", "SMCV", "PCV"];
const NAMES_DEPOT: &[&str] = &["GADEPT", "NADEPT", "CADEPT"];
const NAMES_YARD: &[&str] = &["GACNST", "NACNST", "YACNST"];
const NAMES_FACTORY: &[&str] = &[
    "GAWEAP", "NAWEAP", "YAWEAP", "GAPILE", "NAHAND", "YABRCK", "GAAIRC", "AMRADR", "GAYARD",
    "NAYARD", "YAYARD",
];
const NAMES_REFINERY: &[&str] = &["GAREFN", "NAREFN", "YAREFN"];
const NAMES_POWER: &[&str] = &["GAPOWR", "NAPOWR", "NANRCT", "YAPOWR"];
const NAMES_TECH: &[&str] = &["GATECH", "NATECH", "YATECH", "GACSPH", "NAIRON", "GAWEAT", "NAMISL", "YAGNTC", "YAPPET"];

#[derive(Clone, Copy)]
pub struct TypeInfo {
    pub ty: i64,
    pub cost: i32,
    pub speed: i32,
    pub flags: u16,
    /// What its weapons can hit (`logic::HIT_*`; 0 when unarmed, `HIT_ANY`
    /// when the rules cannot tell; `logic::type_hits`).
    pub hits: u8,
    /// cap3: what slot 0 hits, and the `DeployFireWeapon=` slot (the
    /// current weapon of a deploy-fire infantry standing and deployed).
    pub hits0: u8,
    pub hits_dep: u8,
    /// cap3: `IFVMode=` (the gunner slot it gives an IFV as passenger).
    pub ifv_mode: u8,
}

impl TypeInfo {
    const EMPTY: Self = Self {
        ty: 0,
        cost: 0,
        speed: 0,
        flags: 0,
        hits: 0,
        hits0: 0,
        hits_dep: 0,
        ifv_mode: 0,
    };

    pub fn has(&self, flag: u16) -> bool {
        self.flags & flag != 0
    }
}

const TYPE_CACHE: usize = 512;

struct TypeCache {
    slots: [TypeInfo; TYPE_CACHE],
}

static mut TYPES: TypeCache = TypeCache {
    slots: [TypeInfo::EMPTY; TYPE_CACHE],
};

fn types() -> &'static mut TypeCache {
    // SAFETY: single-threaded module; no caller keeps the reference across
    // another call to this accessor.
    unsafe { &mut *(&raw mut TYPES) }
}

/// The cached facts of TechnoType `ty` (read once per match).
pub fn type_info(ty: i64) -> TypeInfo {
    if ty == 0 {
        return TypeInfo::EMPTY;
    }
    let cache = types();
    let mut at = (ty as u64 as usize).wrapping_mul(31) % TYPE_CACHE;
    for _ in 0..TYPE_CACHE {
        let slot = &mut cache.slots[at];
        if slot.ty == ty {
            return *slot;
        }
        if slot.ty == 0 {
            *slot = read_type(ty);
            return *slot;
        }
        at = (at + 1) % TYPE_CACHE;
    }
    read_type(ty)
}

/// p0/sc-port W1c: perception's per-object type step in one cache probe:
/// `type_info(ty)`, then `note_armed(ty, weapon)` when armed is not known
/// yet, then (`watch`) `watch_kills(ty)`; returns the info after
/// `note_armed`, as the three calls in that order did.
#[inline(always)]
pub fn type_seen(ty: i64, weapon: bool, watch: bool) -> TypeInfo {
    // A primary-slot hit with both observations already recorded needs
    // neither the collision walk nor a new trigger binding.
    let at = (ty as usize).wrapping_mul(31) % TYPE_CACHE;
    let slot = &types().slots[at];
    let required = F_ARMED_KNOWN | if watch { F_WATCHED } else { 0 };
    if slot.ty == ty && slot.flags & required == required {
        return *slot;
    }
    observe_type(ty, weapon, watch)
}

fn observe_type(ty: i64, weapon: bool, watch: bool) -> TypeInfo {
    if ty == 0 {
        return TypeInfo::EMPTY;
    }
    let cache = types();
    let mut at = (ty as u64 as usize).wrapping_mul(31) % TYPE_CACHE;
    for _ in 0..TYPE_CACHE {
        let slot = &mut cache.slots[at];
        if slot.ty == 0 {
            *slot = read_type(ty);
        }
        if slot.ty == ty {
            if slot.flags & F_ARMED_KNOWN == 0 {
                slot.flags |= F_ARMED_KNOWN | if weapon { F_ARMED } else { 0 };
            }
            let info = *slot;
            if watch {
                watch_slot(slot, ty);
            }
            return info;
        }
        at = (at + 1) % TYPE_CACHE;
    }
    // A full cache: the three calls as they were.
    let mut info = type_info(ty);
    if !info.has(F_ARMED_KNOWN) {
        note_armed(ty, weapon);
        info = type_info(ty);
    }
    if watch {
        watch_kills(ty);
    }
    info
}

/// Records whether objects of `ty` carry a weapon (read from an object's
/// `PrimaryWeapon`: the type itself has no such property).
pub fn note_armed(ty: i64, armed: bool) {
    let cache = types();
    let mut at = (ty as u64 as usize).wrapping_mul(31) % TYPE_CACHE;
    for _ in 0..TYPE_CACHE {
        let slot = &mut cache.slots[at];
        if slot.ty == ty {
            slot.flags |= F_ARMED_KNOWN | if armed { F_ARMED } else { 0 };
            return;
        }
        if slot.ty == 0 {
            return;
        }
        at = (at + 1) % TYPE_CACHE;
    }
}

/// StateCraft's own `Killed` trigger (per-type kill/loss stats; 0: none).
static mut KILL_TRIGGER: i64 = 0;

pub fn set_kill_trigger(t: i64) {
    // SAFETY: single-threaded module.
    unsafe { KILL_TRIGGER = t };
}

/// Binds the kill trigger to `ty` the first time it is seen (every
/// object of the type, any owner; the handler filters by owner).
pub fn watch_kills(ty: i64) {
    // SAFETY: single-threaded module.
    let t = unsafe { KILL_TRIGGER };
    if t == 0 || ty == 0 {
        return;
    }
    let cache = types();
    let mut at = (ty as u64 as usize).wrapping_mul(31) % TYPE_CACHE;
    for _ in 0..TYPE_CACHE {
        let slot = &mut cache.slots[at];
        if slot.ty == ty {
            watch_slot(slot, ty);
            return;
        }
        if slot.ty == 0 {
            return;
        }
        at = (at + 1) % TYPE_CACHE;
    }
}

/// `watch_kills` on `ty`'s cache slot.
fn watch_slot(slot: &mut TypeInfo, ty: i64) {
    // SAFETY: single-threaded module.
    let t = unsafe { KILL_TRIGGER };
    if t == 0 {
        return;
    }
    if slot.flags & F_WATCHED == 0 {
        slot.flags |= F_WATCHED;
        crate::exec::charge(crate::exec::COST_GET);
        let _ = TriggerRef(t).bind(TypeRef(ty));
    }
}

fn read_type(ty: i64) -> TypeInfo {
    let type_ref = TypeRef(ty);
    let cost = get(type_ref, Prop::Cost).unwrap_or(0).clamp(0, 100_000) as i32;
    let speed = get(type_ref, Prop::Speed).unwrap_or(0).clamp(0, 100) as i32;
    let mut buf = [0u8; 32];
    let name = name_of(NameKind::TechnoType, type_ref.id(), &mut buf).unwrap_or("");
    let mut flags = 0;
    for (list, flag) in [
        (NAMES_HARVESTER, F_HARVESTER),
        (NAMES_MCV, F_MCV),
        (NAMES_DEPOT, F_DEPOT),
        (NAMES_YARD, F_YARD),
        (NAMES_FACTORY, F_FACTORY),
        (NAMES_REFINERY, F_REFINERY),
        (NAMES_POWER, F_POWER),
        (NAMES_TECH, F_TECH),
    ] {
        if list.iter().any(|n| *n == name) {
            flags |= flag;
        }
    }
    // Armed = the type names a Primary or Secondary weapon in the rules
    // (objects' `PrimaryWeapon` reads 0: it is a modifiable override, not
    // the type's weapon; smoke 12-06). Only if the rules cannot be read is
    // it left to `note_armed`.
    let mut known = true;
    let mut armed = false;
    let mut hits = 0u8;
    // Also `Weapon1=`/`Weapon2=` (types with `WeaponCount=` and no
    // Primary: the Prism tank SREF, the Gattling cannon YAGGUN; ported
    // from squad-tactics 924e47a).
    for key in crate::logic::WEAPON_KEYS {
        let mut value = [0u8; 48];
        match Rules::get(name, key, &mut value) {
            Ok(text) => {
                let text = text.split(';').next().unwrap_or("").trim();
                if !text.is_empty() && !text.eq_ignore_ascii_case("none") {
                    armed = true;
                    hits |= weapon_hits(text);
                }
            }
            Err(Status::NotFound) => {}
            Err(_) => known = false,
        }
    }
    let flag = |key: &str| {
        let mut v = [0u8; 16];
        Rules::get(name, key, &mut v).ok().and_then(|t| crate::logic::ini_bool(t.split(';').next().unwrap_or("")))
    };
    if flag("ConsideredAircraft") == Some(true) {
        flags |= F_FLIES;
    }
    // cap3: the current weapon (item 1: an IFV with infantry aboard is no
    // AA; a Guardian GI hits air only deployed).
    let int = |key: &str| {
        let mut v = [0u8; 16];
        Rules::get(name, key, &mut v).ok().and_then(|t| t.split(';').next().unwrap_or("").trim().parse::<i64>().ok())
    };
    if flag("Gunner") == Some(true) {
        flags |= F_GUNNER;
    }
    if flag("OpenTopped") == Some(true) {
        flags |= F_OPEN_TOP;
    }
    let ifv_mode = int("IFVMode").unwrap_or(0).clamp(0, 30) as u8;
    let (mut hits0, mut hits_dep) = (0u8, 0u8);
    if armed {
        hits0 = name_slot_hits(name, 0);
        hits_dep = hits0;
        if flag("DeployFire") == Some(true) {
            let slot = int("DeployFireWeapon").unwrap_or(1).clamp(0, 30) as usize;
            hits_dep = name_slot_hits(name, slot);
            if hits_dep != hits0 {
                flags |= F_DEPLOY_HITS;
            }
        }
    }
    if armed {
        flags |= F_ARMED_KNOWN | F_ARMED;
    } else if known && !name.is_empty() {
        flags |= F_ARMED_KNOWN;
    }
    TypeInfo {
        ty,
        cost,
        speed,
        flags,
        // Unarmed by the rules: hits nothing (it was `HIT_ANY`, which let
        // the C lane's clean-up and anti-air passes send the MCV to attack).
        // Rules we could not read: never block an order.
        hits: crate::logic::type_hits(known && !name.is_empty(), armed, hits),
        hits0,
        hits_dep,
        ifv_mode,
    }
}

/// cap3: the weapon in slot `slot` of section `name`: `Weapon<slot+1>=`
/// (types with `WeaponCount=`), else `Primary=` (0) / `Secondary=` (1).
pub fn slot_weapon<'a>(name: &str, slot: usize, out: &'a mut [u8; 48]) -> Option<&'a str> {
    let mut key = [0u8; 12];
    key[..6].copy_from_slice(b"Weapon");
    let mut k = 6;
    let n = slot + 1;
    if n >= 10 {
        key[k] = b'0' + (n / 10) as u8;
        k += 1;
    }
    key[k] = b'0' + (n % 10) as u8;
    k += 1;
    let key = core::str::from_utf8(&key[..k]).unwrap_or("Weapon1");
    let clean = |t: &str| {
        let w = t.split(';').next().unwrap_or("").trim();
        !w.is_empty() && !w.eq_ignore_ascii_case("none")
    };
    let mut tmp = [0u8; 48];
    let use_key = match Rules::get(name, key, &mut tmp) {
        Ok(t) if clean(t) => key,
        _ => match slot {
            0 => "Primary",
            1 => "Secondary",
            _ => return None,
        },
    };
    let t = Rules::get(name, use_key, out).ok()?;
    let w = t.split(';').next().unwrap_or("").trim();
    if w.is_empty() || w.eq_ignore_ascii_case("none") { None } else { Some(w) }
}

/// cap3: what slot `slot` of section `name` hits (0: no weapon there).
fn name_slot_hits(name: &str, slot: usize) -> u8 {
    let mut w = [0u8; 48];
    match slot_weapon(name, slot, &mut w) {
        Some(weapon) => weapon_hits(weapon),
        None => 0,
    }
}

const SLOT_CACHE: usize = 64;
static mut SLOTS: [(i64, u8, u8); SLOT_CACHE] = [(0, 0, 0); SLOT_CACHE];

/// cap3: what type `ty`'s weapon slot `slot` hits (cached; the gunner
/// slot of an IFV).
pub fn slot_hits(ty: i64, slot: u8) -> u8 {
    // SAFETY: single-threaded module; no reference outlives this call.
    let cache = unsafe { &mut *(&raw mut SLOTS) };
    for c in cache.iter() {
        if c.0 == ty && c.1 == slot {
            return c.2;
        }
        if c.0 == 0 {
            break;
        }
    }
    crate::exec::charge(crate::exec::COST_GET * 3);
    let mut buf = [0u8; 32];
    let name = name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut buf).unwrap_or("");
    let h = if name.is_empty() { crate::logic::HIT_ANY } else { name_slot_hits(name, usize::from(slot)) };
    if let Some(c) = cache.iter_mut().find(|c| c.0 == 0) {
        *c = (ty, slot, h);
    }
    h
}

/// What weapon `weapon` can hit: its `Projectile=`'s `AA=` and `AG=`
/// (`HIT_ANY` when the rules cannot tell).
fn weapon_hits(weapon: &str) -> u8 {
    let mut buf = [0u8; 48];
    let Ok(projectile) = Rules::get(weapon, "Projectile", &mut buf) else {
        return crate::logic::HIT_ANY;
    };
    let projectile = projectile.split(';').next().unwrap_or("").trim();
    let mut name = [0u8; 48];
    let len = projectile.len().min(name.len());
    name[..len].copy_from_slice(&projectile.as_bytes()[..len]);
    let projectile = core::str::from_utf8(&name[..len]).unwrap_or("");
    let flag = |key: &str| {
        let mut v = [0u8; 16];
        match Rules::get(projectile, key, &mut v) {
            Ok(text) => crate::logic::ini_bool(text.split(';').next().unwrap_or("")),
            Err(_) => None,
        }
    };
    let aa = flag("AA");
    let ag = flag("AG");
    crate::logic::projectile_hits(aa, ag)
}

// -------------------------------------------------------------------- Log

/// A log line without `core::fmt` (which the engine's load checks refuse).
/// ft/ops-bound: the builder writes in place (`&mut self`): moving the
/// 240-byte line through every call (`self` by value) took 8,245
/// operations for an 11-field line, in place 4,187 (with
/// the digits pushed as bytes and no character-boundary search unless the
/// text is cut).
pub struct ChatLine {
    buf: [u8; 240],
    len: usize,
}

impl ChatLine {
    pub fn new() -> Self {
        Self {
            buf: [0; 240],
            len: 0,
        }
    }

    pub fn text(&mut self, text: &str) -> &mut Self {
        let room = self.buf.len() - self.len;
        let mut end = text.len();
        if end > room {
            end = room;
            while !text.is_char_boundary(end) {
                end -= 1;
            }
        }
        self.push(&text.as_bytes()[..end])
    }

    /// Bytes that fit (`text` cuts at a character boundary; digits are
    /// ASCII).
    fn push(&mut self, bytes: &[u8]) -> &mut Self {
        let at = self.len;
        let n = bytes.len().min(self.buf.len() - at);
        self.buf[at..at + n].copy_from_slice(&bytes[..n]);
        self.len = at + n;
        self
    }

    #[cfg(not(feature = "play"))]
    pub fn num(&mut self, value: i64) -> &mut Self {
        let mut digits = [0u8; 20];
        let mut at = digits.len();
        let mut rest = value.unsigned_abs();
        loop {
            at -= 1;
            digits[at] = b'0' + (rest % 10) as u8;
            rest /= 10;
            if rest == 0 {
                break;
            }
        }
        if value < 0 {
            self.push(b"-");
        }
        self.push(&digits[at..])
    }

    /// `key=value`, with a leading space.
    #[cfg(not(feature = "play"))]
    pub fn kv(&mut self, key: &str, value: i64) -> &mut Self {
        self.text(" ").text(key).text("=").num(value)
    }

    #[cfg(not(feature = "play"))]
    pub fn cell(&mut self, cell: i64) -> &mut Self {
        self.num(cx(cell)).text(",").num(cy(cell))
    }

    #[cfg(not(feature = "play"))]
    /// A debug, status or probe line: to the module log, except in the
    /// play build (feature `play`, ft/main F2), which logs the banter only.
    pub fn log(&self) {
        self.say();
    }

    /// A line every build logs (the banter, `banter::say`).
    pub fn say(&self) {
        if let Ok(text) = core::str::from_utf8(&self.buf[..self.len]) {
            log(text);
        }
    }
}

#[cfg(not(feature = "play"))]
pub type Line = ChatLine;

// Keep debug literals out of the play module even when builders escape
// into a separate function. Banter always uses ChatLine.
#[cfg(feature = "play")]
pub struct Line;

#[cfg(feature = "play")]
impl Line {
    pub fn new() -> Self { Self }
    pub fn text(&mut self, _: &str) -> &mut Self { self }
    pub fn num(&mut self, _: i64) -> &mut Self { self }
    pub fn kv(&mut self, _: &str, _: i64) -> &mut Self { self }
    pub fn cell(&mut self, _: i64) -> &mut Self { self }
    pub fn log(&self) {}
}

/// One owner-indexed page per house. Never issue a map-wide object scan.
/// None means the caller cannot establish that an area is clear.
pub fn nearby(mut query: impl FnMut() -> Find, out: &mut [i64]) -> Option<usize> {
    let mut houses = [0i64; 16];
    let (n, next) = Find::houses().page(&mut houses, 0).ok()?;
    if next != 0 { return None; }
    let mut used = 0;
    for &house in &houses[..n] {
        if !crate::commit::room(60_000) { return None; }
        let (count, more) = query().owned_by(House(house)).page(&mut out[used..], 0).ok()?;
        used += count;
        if used == out.len() { break; }
        if more != 0 { return None; }
    }
    out[..used].sort_unstable();
    Some(used)
}
