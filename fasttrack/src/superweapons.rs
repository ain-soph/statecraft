//! ft/t3-sw (FASTTRACK T3, user 12-19): the bot plays the SuperWeapons
//! domain itself; native `AI_TryFireSW` no longer fires for its house.
//! Every superweapon it holds is aimed here (rules in `sw_logic.rs`):
//! nuke, lightning storm, psychic dominator and genetic mutator by blast
//! score; Iron Curtain on a 3x3 of tanks, a building or terror drones;
//! Chronosphere carrying the main force or drowning enemy armour;
//! paratroopers at once, at home unless an enemy target is open; a force
//! shield (no retail building grants one) where an enemy shot is aimed.
//!
//! Runs on think phase 10 (the full think, after the tactics pass at 9
//! moved our units) and 25 (a gather's check only). An Iron Curtain or
//! Chronosphere gather holds its units: `exec` gives them no other order
//! (`held`) until the shot or the gather's end.
//!
//! What the bot knows of an Iron Curtain is its own bookkeeping (no
//! property reads it): the frame and block of every curtain, ours and the
//! enemy's (`SuperWeaponLaunched`), and the force shields.

use vera20k_sdk::prelude::*;
use vera20k_sdk::{Rules, get, name_of};

use crate::econ::{B_AA_DEFENSE, B_AIRFIELD, B_BARRACKS, B_DEFENSE, B_LAB, B_NAVAL_YARD, B_POWER, B_REFINERY, B_SUPER, B_WARFACTORY, K_VEHICLE, R_TANK};
use crate::exec::{COST_FIND_PAGE, COST_FIND_ROW, COST_GET, COST_ORDER, COST_STEP, charge};
use crate::logic::{HIT_AIR, M_ADVANCE, M_ENGAGE, M_GATHER};
use crate::operations::{OP_ATTACK, OP_PUSH, Ops};
use crate::perception::{MAX_OWN, WorldView};
use crate::production::class;
use crate::sw_logic::*;
use crate::util::{F_HARVESTER, F_MCV, F_YARD, Line, cell_at, cx, cy, dist, dist2, on_map_cell, toward, type_info};

pub const KEY_LAUNCH: i32 = 51;

const K_NONE: u8 = 0;
const K_NUKE: u8 = 1;
/// Frames from the nuke's launch to its blast. Not one rules key: the
/// silo's door, the missile's climb (`NukeCarrier`/`NukeUp`) and the
/// payload's fall (`NukePayload`/`GiantNukeDown`). Measured in the engine:
/// cap1 N-nuke (XMP08T2) fired at bot frame 190, the blast's buildings
/// died at frame 611 (engine; bot frame 610): 420. J-11c saw 420-440, T3's
/// result line 450 at think granularity.
const NUKE_DELAY: i32 = 420;
const K_STORM: u8 = 2;
const K_CURTAIN: u8 = 3;
const K_CHRONO: u8 = 4;
const K_WARP: u8 = 5;
const K_PARA: u8 = 6;
const K_MUTATOR: u8 = 7;
const K_DOMINATOR: u8 = 8;
const K_SHIELD: u8 = 9;
const K_OTHER: u8 = 10;
const KINDS: usize = 11;
const KIND_NAMES: [&str; KINDS] = ["none", "nuke", "storm", "curtain", "chrono", "warp", "para", "mutator", "dominator", "shield", "other"];

const MAX_SEATS: usize = 8;
const SW_TYPES: usize = 64;

// ------------------------------------------------------------ Types

#[derive(Clone, Copy, Default)]
struct SwType {
    read: bool,
    kind: u8,
    blast: Blast,
    /// Frames from the launch to the blast (estimates: the storm's
    /// `LightningDeferment=`, the missile's flight).
    delay: i32,
    /// Psychic Dominator: units in this many cells change sides.
    capture: i64,
    /// Index into `FALL`.
    id: usize,
}

/// Per superweapon type: its blast's falloff table (`fall_table`).
static mut FALL: [[i32; FALL_N]; SW_TYPES] = [[0; FALL_N]; SW_TYPES];

fn fall_of(t: &SwType) -> &'static [i32; FALL_N] {
    // SAFETY: single-threaded module; written once in `sw_type`.
    unsafe { &(*(&raw const FALL))[t.id.min(SW_TYPES - 1)] }
}

static mut SW: [SwType; SW_TYPES] = [SwType { read: false, kind: 0, blast: Blast { damage: 0, spread: 0, at_max_pm: 0, hits: 0, scatter: 0, scatter_r: 0, verses: [0; ARMORS] }, delay: 0, capture: 0, id: 0 }; SW_TYPES];

fn ini<'b>(section: &str, key: &str, buf: &'b mut [u8]) -> &'b str {
    charge(COST_GET);
    match Rules::get(section, key, buf) {
        Ok(t) => t.split(';').next().unwrap_or("").trim(),
        Err(_) => "",
    }
}

fn ini_milli(section: &str, key: &str, default: i64) -> i64 {
    let mut b = [0u8; 64];
    parse_milli(ini(section, key, &mut b)).unwrap_or(default)
}

fn ini_int(section: &str, key: &str, default: i64) -> i64 {
    ini_milli(section, key, default * 1000) / 1000
}

/// A warhead's spread, falloff and verses into `b`.
fn read_warhead(name: &str, b: &mut Blast) {
    b.spread = ini_milli(name, "CellSpread", 0) * 256 / 1000;
    b.at_max_pm = ini_milli(name, "PercentAtMax", 1000);
    let mut buf = [0u8; 128];
    let v = ini(name, "Verses", &mut buf);
    b.verses = if v.is_empty() { [100; ARMORS] } else { parse_verses(v) };
}

fn sw_type(id: i32) -> SwType {
    let Ok(i) = usize::try_from(id) else { return SwType::default() };
    if i >= SW_TYPES {
        return SwType::default();
    }
    // SAFETY: single-threaded module; no reference is kept.
    let table = unsafe { &mut *(&raw mut SW) };
    if !table[i].read {
        table[i] = read_sw_type(id);
        table[i].read = true;
        table[i].id = i;
        // SAFETY: as above.
        fall_table(&table[i].blast, unsafe { &mut (*(&raw mut FALL))[i] });
        charge(COST_STEP * FALL_N as i64 * 20);
    }
    table[i]
}

fn read_sw_type(id: i32) -> SwType {
    let mut nb = [0u8; 48];
    let name = name_of(NameKind::SuperWeapon, id, &mut nb).unwrap_or("");
    let mut tb = [0u8; 48];
    let kind = match ini(name, "Type", &mut tb) {
        t if t.eq_ignore_ascii_case("MultiMissile") => K_NUKE,
        t if t.eq_ignore_ascii_case("LightningStorm") => K_STORM,
        t if t.eq_ignore_ascii_case("IronCurtain") => K_CURTAIN,
        t if t.eq_ignore_ascii_case("ChronoSphere") => K_CHRONO,
        t if t.eq_ignore_ascii_case("ChronoWarp") => K_WARP,
        t if t.eq_ignore_ascii_case("ParaDrop") || t.eq_ignore_ascii_case("AmerParaDrop") => K_PARA,
        t if t.eq_ignore_ascii_case("GeneticConverter") => K_MUTATOR,
        t if t.eq_ignore_ascii_case("PsychicDominator") => K_DOMINATOR,
        t if t.eq_ignore_ascii_case("ForceShield") => K_SHIELD,
        "" => K_NONE,
        _ => K_OTHER,
    };
    let mut s = SwType { kind, ..SwType::default() };
    let mut wb = [0u8; 48];
    match kind {
        K_NUKE => {
            // The falling missile's payload (retail NukePayload: 600, NUKE).
            s.blast.damage = ini_int("NukePayload", "Damage", 600);
            s.blast.hits = 1;
            let wh = ini("NukePayload", "Warhead", &mut wb);
            read_warhead(if wh.is_empty() { "NUKE" } else { wh }, &mut s.blast);
            s.delay = NUKE_DELAY;
        }
        K_STORM => {
            // The cloud over the target hits it every LightningHitDelay=
            // for LightningStormDuration=; random bolts land in a
            // LightningCellSpread= square every LightningScatterDelay=.
            let dmg = ini_int("General", "LightningDamage", 250);
            let wh = ini("General", "LightningWarhead", &mut wb);
            read_warhead(if wh.is_empty() { "IonWH" } else { wh }, &mut s.blast);
            let dur = ini_int("General", "LightningStormDuration", 180).max(1);
            let hit_every = ini_int("General", "LightningHitDelay", 10).max(1);
            let scatter_every = ini_int("General", "LightningScatterDelay", 5).max(1);
            let square = ini_int("General", "LightningCellSpread", 10).max(1);
            s.blast.damage = dmg;
            s.blast.hits = (dur / hit_every).max(1);
            let r = s.blast.spread.max(256);
            // Expected damage on a cell of the square: bolts x one bolt's
            // area (cells) / the square's area x the mean falloff.
            let area = 314 * r * r / (100 * 256 * 256);
            s.blast.scatter = (dur / scatter_every) * area * dmg * (1000 + s.blast.at_max_pm) / 2000 / (square * square);
            s.blast.scatter_r = square * 256 / 2;
            s.delay = ini_int("General", "LightningDeferment", 250) as i32 + 60;
        }
        K_DOMINATOR => {
            s.blast.damage = ini_int("General", "DominatorDamage", 1000);
            s.blast.hits = 1;
            let wh = ini("General", "DominatorWarhead", &mut wb);
            read_warhead(if wh.is_empty() { "DominatorWH" } else { wh }, &mut s.blast);
            s.capture = ini_int("General", "DominatorCaptureRange", 1);
            s.delay = 120;
        }
        K_MUTATOR => {
            // Infantry in the warhead's reach turn (Verses= picks which).
            s.blast.damage = 100_000;
            s.blast.hits = 1;
            let wh = ini("General", "MutateExplosionWarhead", &mut wb);
            read_warhead(if wh.is_empty() { "MutateExplosion" } else { wh }, &mut s.blast);
            if s.blast.spread == 0 {
                s.blast.spread = 256 * 3 / 2;
            }
            s.blast.at_max_pm = 1000;
            s.delay = 60;
        }
        _ => {}
    }
    Line::new()
        .text("SC sw type ")
        .text(name)
        .kv("id", i64::from(id))
        .text(" kind=")
        .text(KIND_NAMES[kind as usize])
        .kv("dmg", s.blast.damage)
        .kv("hits", s.blast.hits)
        .kv("spread", s.blast.spread)
        .kv("at_max", s.blast.at_max_pm)
        .kv("scatter", s.blast.scatter)
        .kv("delay", i64::from(s.delay))
        .log();
    s
}

/// What a blast needs of a TechnoType: strength, armor, and how it fares
/// in a Chronosphere (infantry die; vehicles that cannot float drown).
#[derive(Clone, Copy)]
struct Body {
    ty: i64,
    strength: i32,
    armor: u8,
    infantry: bool,
    drowns: bool,
    drone: bool,
    /// Buildings: the MP 5.7 weight class and the foundation (cells), kept
    /// here so the scoring reads one cache per object.
    weight: u8,
    fw: u8,
    fh: u8,
}

const BODY_EMPTY: Body = Body { ty: 0, strength: 0, armor: 0, infantry: false, drowns: false, drone: false, weight: 0, fw: 1, fh: 1 };

const BODIES: usize = 256;
static mut BODY: [Body; BODIES] = [BODY_EMPTY; BODIES];

fn body(ty: i64) -> Body {
    if ty == 0 {
        return BODY_EMPTY;
    }
    // SAFETY: single-threaded module; no reference is kept.
    let table = unsafe { &mut *(&raw mut BODY) };
    let mut at = (ty as u64 as usize).wrapping_mul(31) % BODIES;
    for _ in 0..BODIES {
        if table[at].ty == ty {
            return table[at];
        }
        if table[at].ty == 0 {
            table[at] = read_body(ty);
            return table[at];
        }
        at = (at + 1) % BODIES;
    }
    read_body(ty)
}

/// Whether `ty`'s body is cached (no read).
fn body_cached(ty: i64) -> bool {
    // SAFETY: single-threaded module; no reference is kept.
    let table = unsafe { &*(&raw const BODY) };
    let mut at = (ty as u64 as usize).wrapping_mul(31) % BODIES;
    for _ in 0..BODIES {
        if table[at].ty == ty {
            return true;
        }
        if table[at].ty == 0 {
            return false;
        }
        at = (at + 1) % BODIES;
    }
    false
}

/// Reads at most `most` not yet cached bodies of the objects in view, a
/// few each think, so the first scoring of a superweapon does not read
/// them all in one frame (T3 smoke: ~200,000 operations on three enemy
/// bases).
fn warm_bodies(world: &WorldView, most: usize) {
    let mut n = 0;
    let types = world.enemy_buildings().iter().map(|b| b.ty).chain(world.enemy_units().iter().map(|u| u.ty)).chain(world.own_units().iter().map(|u| u.ty));
    for ty in types {
        if ty != 0 && !body_cached(ty) {
            body(ty);
            n += 1;
            if n == most {
                return;
            }
        }
    }
}

fn read_body(ty: i64) -> Body {
    let mut nb = [0u8; 32];
    let name = name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut nb).unwrap_or("");
    charge(COST_GET * 2);
    let category = get(TypeRef(ty), Prop::Category).unwrap_or(-1);
    let strength = match get(TypeRef(ty), Prop::Strength) {
        Ok(v) if v > 0 => v,
        _ => ini_int(name, "Strength", 300),
    };
    let mut ab = [0u8; 32];
    let armor = armor_index(ini(name, "Armor", &mut ab)) as u8;
    let infantry = category == Category::Infantry as i64;
    let mut sb = [0u8; 32];
    let speed = ini(name, "SpeedType", &mut sb);
    let floats = ["Hover", "Amphibious", "Float", "FloatBeach", "Winged"].iter().any(|s| s.eq_ignore_ascii_case(speed));
    let mut vb = [0u8; 8];
    let naval = ini(name, "Naval", &mut vb).starts_with(['y', 'Y', 't', 'T', '1']);
    // A `Teleporter=` unit (the Chrono Miner) is not drowned by a warp
    // (T3 smoke: a CMIN warped to sea lived).
    let mut pb = [0u8; 8];
    let teleporter = ini(name, "Teleporter", &mut pb).starts_with(['y', 'Y', 't', 'T', '1']);
    let building = category == Category::Building as i64;
    let (fw, fh) = if building { foundation_read(name).unwrap_or_else(|| foundation_of(type_info(ty).has(F_YARD), class(ty).role)) } else { (1, 1) };
    Body {
        ty,
        strength: strength.clamp(1, 1_000_000) as i32,
        armor,
        infantry,
        drowns: category == Category::Vehicle as i64 && !floats && !naval && !teleporter,
        drone: name == "DRON",
        weight: if building { weight_class_of(ty) } else { W_OTHER },
        fw: fw as u8,
        fh: fh as u8,
    }
}

/// MP 5.7 weight class of a building type (cached in its `Body`).
fn weight_class(ty: i64) -> u8 {
    body(ty).weight
}

fn weight_class_of(ty: i64) -> u8 {
    if type_info(ty).has(F_YARD) {
        return W_YARD;
    }
    match class(ty).role {
        B_WARFACTORY | B_BARRACKS | B_AIRFIELD | B_NAVAL_YARD | B_LAB | B_SUPER => W_FACTORY,
        B_REFINERY => W_REFINERY,
        B_POWER => W_POWER,
        B_DEFENSE | B_AA_DEFENSE => W_DEFENSE,
        _ => W_OTHER,
    }
}

/// `Foundation=WxH` when the rules carry it (an art key; the class table
/// otherwise).
fn foundation_read(name: &str) -> Option<(i64, i64)> {
    let mut fb = [0u8; 16];
    let v = ini(name, "Foundation", &mut fb);
    let (w, h) = v.split_once(['x', 'X'])?;
    let (w, h) = (w.trim().parse::<i64>().ok()?, h.trim().parse::<i64>().ok()?);
    ((1..=8).contains(&w) && (1..=8).contains(&h)).then_some((w, h))
}

fn foundation_of(yard: bool, role: u8) -> (i64, i64) {
    if yard {
        return foundation(F_YARD_CELLS);
    }
    foundation(match role {
        B_WARFACTORY | B_NAVAL_YARD => F_WARFACTORY,
        B_REFINERY => F_REFINERY,
        B_BARRACKS => F_BARRACKS,
        B_LAB | B_SUPER | B_AIRFIELD => F_BIG,
        B_DEFENSE | B_AA_DEFENSE => F_DEFENSE,
        _ => F_OTHER,
    })
}

/// A blast of `t` at `c` on a building (`bd` its body) at snapshot point
/// `p`.
fn blast_on_building(t: &SwType, p: &Pt, c: i64, bd: &Body) -> i64 {
    let verse = i64::from(t.blast.verses[usize::from(bd.armor).min(ARMORS - 1)]);
    building_damage(fall_of(t), verse, i64::from(p.x) - cx(c), i64::from(p.y) - cy(c), i64::from(bd.fw), i64::from(bd.fh))
}

/// A blast of `t` at `d2` squared cells on armor `armor`.
fn blast_at(t: &SwType, d2: i64, armor: u8) -> i64 {
    fall_at(fall_of(t), d2, i64::from(t.blast.verses[usize::from(armor).min(ARMORS - 1)]))
}

// ------------------------------------------------------------- State

#[derive(Clone, Copy)]
struct Gather {
    kind: u8,
    sw: i64,
    center: i64,
    /// Chronosphere: where the block goes.
    dest: i64,
    since: i32,
    units: [i64; 9],
    n: usize,
}

const GATHER_EMPTY: Gather = Gather { kind: K_NONE, sw: 0, center: 0, dest: 0, since: 0, units: [0; 9], n: 0 };

/// A shield or curtain on the map: its cell, until when, reach (cells;
/// 1 = the 3x3 block).
#[derive(Clone, Copy)]
struct Cover {
    cell: i64,
    until: i32,
    reach: i64,
    ours: bool,
}

const COVER_EMPTY: Cover = Cover { cell: 0, until: 0, reach: 0, ours: false };
const COVERS: usize = 12;

struct SwSeat {
    me: i64,
    enemies: [i64; 8],
    enemies_len: usize,
    ready_since: [i32; KINDS],
    fired: [i32; KINDS],
    launched: [i32; KINDS],
    held_log: [i32; KINDS],
    gather: Gather,
    covers: [Cover; COVERS],
    /// Any enemy cover up (this think): `covered` is then worth asking.
    enemy_cover: bool,
    /// Our units under our last curtain, and until when.
    curtained: [i64; 12],
    curtained_n: usize,
    curtain_until: i32,
    /// An enemy shot aimed near our buildings (for a force shield).
    threat_cell: i64,
    threat_frame: i32,
    warp_ty: i64,
    gathers: i32,
    gathers_failed: i32,
    /// The last blast or warp, checked once it is over (the `result`
    /// line): what stood in reach before, the enemy units warped.
    check: Check,
    /// Per kind: no scoring before this frame (a held shot is scored
    /// again every `EVAL_GAP` frames, not every think).
    next_eval: [i32; KINDS],
}

#[derive(Clone, Copy)]
struct Check {
    kind: u8,
    cell: i64,
    fired: i32,
    /// Frames from the launch to the first loss seen in reach (0: none
    /// yet): the blast's real delay.
    impact: i32,
    /// Enemy buildings the score expected destroyed.
    predicted: i32,
    due: i32,
    reach: i64,
    bld_value: i64,
    bld_n: i32,
    unit_value: i64,
    warped: [i64; 9],
    warped_n: usize,
    /// Enemy buildings in reach at the launch (handle, type, distance in
    /// cells, health percent), for the result's list of the destroyed.
    blds: [(i64, i64, i16, i16, i32); 24],
    blds_n: usize,
    /// Their health percent at the think the blast was first seen (dead:
    /// 0), before the owner's repair brings it back.
    hit_hp: [i16; 24],
}

const CHECK_EMPTY: Check = Check { kind: K_NONE, cell: 0, fired: 0, impact: 0, predicted: 0, due: 0, reach: 0, bld_value: 0, bld_n: 0, unit_value: 0, warped: [0; 9], warped_n: 0, blds: [(0, 0, 0, 0, 0); 24], blds_n: 0, hit_hp: [0; 24] };

/// Enemy buildings (value, count) and ground units (value) within `r`
/// cells of `c`.
fn enemy_in(world: &WorldView, c: i64, r: i64) -> (i64, i32, i64) {
    let r2 = r * r;
    let (mut bv, mut bn, mut uv) = (0i64, 0i32, 0i64);
    for b in world.enemy_buildings() {
        if dist2(b.cell, c) <= r2 {
            bv += i64::from(b.cost) * i64::from(b.hp) / 100;
            bn += 1;
        }
    }
    for u in world.enemy_units() {
        if !u.air && dist2(u.cell, c) <= r2 {
            uv += i64::from(type_info(u.ty).cost) * i64::from(u.hp) / 100;
        }
    }
    charge(COST_STEP * 4 * (world.en_bld_len + world.en_len) as i64);
    (bv, bn, uv)
}

/// Enemy buildings a shot at `c` is expected to destroy (the result line).
fn predicted_kills(st: &SwSeat, world: &WorldView, pts: &[Pt], c: i64, t: &SwType, frame: i32) -> i32 {
    if cfg!(feature = "play") || spent() {
        return 0;
    }
    let mut n = 0;
    for p in pts.iter().filter(|p| p.side == S_EN_BLD) {
        let bl = &world.en_bld[usize::from(p.i)];
        if covered(st, bl.cell, frame) {
            continue;
        }
        let bd = body(bl.ty);
        if blast_on_building(t, p, c, &bd) >= i64::from(bd.strength) * i64::from(bl.hp) / 100 {
            n += 1;
        }
    }
    n
}

fn check_result(s: usize, world: &WorldView, frame: i32) {
    let st = seat(s);
    let c = st.check;
    if c.kind == K_NONE {
        return;
    }
    let (bv, bn, uv) = enemy_in(world, c.cell, c.reach);
    if c.impact == 0 && (bv < c.bld_value || uv * 10 < c.unit_value * 9) {
        st.check.impact = frame - c.fired;
        for (i, &(h, ..)) in c.blds[..c.blds_n].iter().enumerate() {
            st.check.hit_hp[i] = world.enemy_buildings().iter().find(|b| b.handle == h).map_or(0, |b| b.hp as i16);
        }
    }
    if frame < c.due {
        return;
    }
    let impact = st.check.impact;
    let hit_hp = st.check.hit_hp;
    st.check = CHECK_EMPTY;
    let alive = c.warped[..c.warped_n].iter().filter(|&&h| world.enemy_units().iter().any(|u| u.handle == h)).count();
    Line::new()
        .text("SC sw result f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .text(" kind=")
        .text(KIND_NAMES[c.kind as usize])
        .text(" at ")
        .cell(c.cell)
        .kv("bld_before", c.bld_value)
        .kv("bld_after", bv)
        .kv("bld_n_before", i64::from(c.bld_n))
        .kv("bld_n_after", i64::from(bn))
        .kv("units_before", c.unit_value)
        .kv("units_after", uv)
        .kv("predicted_kills", i64::from(c.predicted))
        .kv("impact_frames", i64::from(impact))
        .kv("warped", c.warped_n as i64)
        .kv("warped_alive", alive as i64)
        .log();
    // The warped units now (type, cell, health).
    let mut line = Line::new().text("SC sw warped f=").num(i64::from(frame)).kv("seat", s as i64);
    let mut nb = [0u8; 32];
    for &h in &c.warped[..c.warped_n] {
        match world.enemy_units().iter().find(|u| u.handle == h) {
            Some(u) => {
                let name = name_of(NameKind::TechnoType, TypeRef(u.ty).id(), &mut nb).unwrap_or("?");
                line = line.text(" ").text(name).text("@").cell(u.cell).text(":").num(i64::from(u.hp));
            }
            None => line = line.text(" dead"),
        }
    }
    if c.warped_n > 0 {
        line.log();
    }
    // The destroyed buildings: type, distance, health before, strength,
    // armor (to check the blast model).
    let mut line = Line::new().text("SC sw destroyed f=").num(i64::from(frame)).kv("seat", s as i64);
    let mut any = false;
    // cap1: each building's estimated blast damage (`/est`) against the
    // health it lost by the think the blast was seen (`/lost`; a destroyed
    // one lost at least what it had: `X`).
    let blast = c.blds_n > 0 && matches!(c.kind, K_NUKE | K_STORM | K_DOMINATOR);
    for (i, &(h, ty, d, hp, pred)) in c.blds[..c.blds_n].iter().enumerate() {
        let now = world.enemy_buildings().iter().find(|b| b.handle == h).map(|b| b.hp);
        any |= now.is_none();
        let bd = body(ty);
        let name = name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut nb).unwrap_or("?");
        line = line.text(if now.is_none() { " X" } else { " " }).text(name).text(":").num(i64::from(now.unwrap_or(0))).text(":d").num(i64::from(d)).text("/hp").num(i64::from(hp)).text("/s").num(i64::from(bd.strength)).text("/a").num(i64::from(bd.armor));
        let lost = i64::from(bd.strength) * (i64::from(hp) - i64::from(hit_hp[i])) / 100;
        if blast {
            Line::new()
                .text("SC sw dmg f=")
                .num(i64::from(frame))
                .kv("seat", s as i64)
                .text(if hit_hp[i] == 0 { " X" } else { " " })
                .text(name)
                .kv("d", i64::from(d))
                .kv("foot", i64::from(bd.fw) * 10 + i64::from(bd.fh))
                .kv("armor", i64::from(bd.armor))
                .kv("hp", i64::from(bd.strength) * i64::from(hp) / 100)
                .kv("est", i64::from(pred))
                .kv("lost", lost)
                .kv("impact_frames", i64::from(impact))
                .log();
        }
    }
    if any {
        line.log();
    }

}

#[allow(clippy::too_many_arguments)]
fn arm_check(s: usize, world: &WorldView, kind: u8, t: Option<&SwType>, cell: i64, reach_cells: i64, fired: i32, due: i32, predicted: i32) {
    if cfg!(feature = "play") || spent() {
        return;
    }
    let (bv, bn, uv) = enemy_in(world, cell, reach_cells);
    let mut c = Check { kind, cell, fired, due, predicted, reach: reach_cells, bld_value: bv, bld_n: bn, unit_value: uv, ..CHECK_EMPTY };
    for b in world.enemy_buildings() {
        let d2 = dist2(b.cell, cell);
        if c.blds_n < c.blds.len() && d2 <= reach_cells * reach_cells {
            let p = Pt { x: cx(b.cell) as i16, y: cy(b.cell) as i16, side: S_EN_BLD, i: 0 };
            let pred = t.map_or(0, |t| blast_on_building(t, &p, cell, &body(b.ty)));
            c.blds[c.blds_n] = (b.handle, b.ty, d2.isqrt() as i16, b.hp as i16, pred.min(i64::from(i32::MAX)) as i32);
            c.blds_n += 1;
        }
    }
    if kind == K_CHRONO {
        for u in world.enemy_units() {
            if c.warped_n < 9 && !u.air && in_block(cx(u.cell) - cx(cell), cy(u.cell) - cy(cell)) {
                c.warped[c.warped_n] = u.handle;
                c.warped_n += 1;
            }
        }
    }
    seat(s).check = c;
}

const SEAT_EMPTY: SwSeat = SwSeat {
    me: 0,
    enemies: [0; 8],
    enemies_len: 0,
    ready_since: [0; KINDS],
    fired: [0; KINDS],
    launched: [0; KINDS],
    held_log: [0; KINDS],
    gather: GATHER_EMPTY,
    covers: [COVER_EMPTY; COVERS],
    enemy_cover: false,
    curtained: [0; 12],
    curtained_n: 0,
    curtain_until: 0,
    threat_cell: 0,
    threat_frame: -100_000,
    warp_ty: 0,
    gathers: 0,
    gathers_failed: 0,
    check: CHECK_EMPTY,
    next_eval: [0; KINDS],
};

static mut SEATS: [SwSeat; MAX_SEATS] = [SEAT_EMPTY; MAX_SEATS];

fn seat(s: usize) -> &'static mut SwSeat {
    // SAFETY: single-threaded; one think or event at a time.
    unsafe { &mut (*(&raw mut SEATS))[s.min(MAX_SEATS - 1)] }
}

/// Whether `handle` is held by a superweapon gather (no other order).
pub fn held(handle: i64, frame: i32) -> bool {
    // SAFETY: single-threaded read.
    let seats = unsafe { &*(&raw const SEATS) };
    seats.iter().any(|st| {
        st.gather.kind != K_NONE && frame - st.gather.since <= 600 && st.gather.units[..st.gather.n].contains(&handle)
    })
}

/// At scenario start: the launch trigger (every house's superweapons, for
/// the curtains and shields); `swtest` builds also give the house money
/// and instant production (headless smoke only).
pub fn start(house: i64) {
    let ok = Trigger::on(Event::SUPER_WEAPON_LAUNCHED).enqueue(KEY_LAUNCH).done().is_ok();
    test_cheats(house);
    Line::new().text("SC sw domain on").kv("trigger", i64::from(ok)).log();
}

#[cfg(feature = "swtest")]
fn test_cheats(house: i64) {
    if house == 0 {
        return;
    }
    // (Not IgnorePrerequisites: every type buildable at once made the
    // production think read them all in one frame, past the budget.) The
    // lab comes with the opening instead of at frame 15000.
    let me = House(house);
    let money = Action::add_money(me, 30_000).is_ok();
    let instant = vera20k_sdk::set(me, Prop::InstantProduction, 1).is_ok();
    let params = crate::params::p_mut();
    params.lab_frame = 0;
    params.lab_credits = 0;
    Line::new().text("SC sw test cheats").kv("money", i64::from(money)).kv("instant", i64::from(instant)).log();
}

#[cfg(not(feature = "swtest"))]
fn test_cheats(_house: i64) {}

// ------------------------------------------------------------ Events

pub fn on_launch(r: &EventRecord) {
    let t = sw_type(r.id);
    for s in 0..MAX_SEATS {
        let st = seat(s);
        if st.me == 0 {
            continue;
        }
        let cell = r.cell;
        if r.house == st.me {
            st.launched[t.kind as usize] += 1;
            Line::new()
                .text("SC sw launched f=")
                .num(i64::from(r.frame))
                .kv("seat", s as i64)
                .text(" kind=")
                .text(KIND_NAMES[t.kind as usize])
                .text(" at ")
                .cell(cell)
                .log();
            continue;
        }
        if !st.enemies[..st.enemies_len].contains(&r.house) {
            continue;
        }
        match t.kind {
            K_SHIELD => {
                let until = r.frame + ini_int("General", "ForceShieldDuration", 500) as i32;
                let reach = ini_int("General", "ForceShieldRadius", 4);
                add_cover(st, Cover { cell, until, reach, ours: false });
            }
            K_CURTAIN => {
                let until = r.frame + ini_int("General", "IronCurtainDuration", 750) as i32;
                add_cover(st, Cover { cell, until, reach: 1, ours: false });
            }
            K_NUKE | K_STORM | K_DOMINATOR => {
                st.threat_cell = cell;
                st.threat_frame = r.frame;
                // ft/j-place: a yard in reach packs up and drives off.
                crate::base::evade::sw_launch(s, r.id, cell, r.frame);
            }
            _ => {}
        }
        Line::new()
            .text("SC sw enemy f=")
            .num(i64::from(r.frame))
            .kv("seat", s as i64)
            .text(" kind=")
            .text(KIND_NAMES[t.kind as usize])
            .text(" at ")
            .cell(cell)
            .log();
    }
}

/// ft/j-place: an enemy superweapon `id`'s damage on an object of type
/// `ty` whose cell (a building's top-left foundation cell) is `dx`,`dy`
/// cells from the blast's, the frames from launch to the blast, how long
/// its blasts go on (the storm) and how long the ground stays bad after
/// (the nuke's radiation, `RadLevel=` frames) (0 damage: not a blast).
///
/// The blast is the warhead's own (`Verses=` on the body's armor,
/// `CellSpread=`/`PercentAtMax=` falloff); a building takes it once per
/// foundation cell, as the scoring counts it. cap1: J-11c saw 626 off a
/// yard where one cell's 48 (NUKE on concrete 8%) was read; the 16 cells
/// of the 4x4 yard give ~600.
pub fn enemy_blast(id: i32, ty: i64, dx: i64, dy: i64) -> (i64, i32, i32, i32) {
    let t = sw_type(id);
    if !matches!(t.kind, K_NUKE | K_STORM | K_DOMINATOR) {
        return (0, 0, 0, 0);
    }
    let bd = body(ty);
    let verse = i64::from(t.blast.verses[usize::from(bd.armor).min(crate::sw_logic::ARMORS - 1)]);
    let dmg = building_damage(fall_of(&t), verse, dx, dy, i64::from(bd.fw), i64::from(bd.fh));
    let lasts = if t.kind == K_STORM { ini_int("General", "LightningStormDuration", 180) as i32 } else { 0 };
    let linger = if t.kind == K_NUKE { ini_int("NukePayload", "RadLevel", 500) as i32 } else { 0 };
    (dmg, t.delay, lasts, linger)
}

/// ft/j-place: the blast's reach in cells (spread, storm scatter).
pub fn blast_reach(id: i32) -> i64 {
    let t = sw_type(id);
    (t.blast.spread.max(t.blast.scatter_r) + 255) / 256
}

fn add_cover(st: &mut SwSeat, c: Cover) {
    let slot = st.covers.iter().position(|v| v.cell == 0).unwrap_or_else(|| {
        let mut oldest = 0;
        for (i, v) in st.covers.iter().enumerate() {
            if v.until < st.covers[oldest].until {
                oldest = i;
            }
        }
        oldest
    });
    st.covers[slot] = c;
}

/// Whether an enemy shield or curtain covers `cell` now.
fn covered(st: &SwSeat, cell: i64, frame: i32) -> bool {
    if !st.enemy_cover {
        return false;
    }
    st.covers.iter().any(|c| {
        c.cell != 0 && !c.ours && c.until > frame && {
            let (dx, dy) = (cx(cell) - cx(c.cell), cy(cell) - cy(c.cell));
            if c.reach <= 1 { in_block(dx, dy) } else { dx * dx + dy * dy <= c.reach * c.reach }
        }
    })
}

// ------------------------------------------------------------- Think

/// The main force: the main attack or the push, whichever is bigger and
/// out (gathering, advancing, engaged), with its goal and arrival.
#[derive(Clone, Copy)]
struct Main {
    op: u8,
    goal: i64,
    centroid: i64,
    eta: i64,
    mode: u8,
    rally: i64,
}

/// Read from the members (the push lane keeps no squad centroid or goal:
/// its goal is the push's objective).
fn main_force(s: usize, world: &WorldView, ops: &Ops, frame: i32) -> Option<Main> {
    let mut best: Option<(i64, Main)> = None;
    for op in [OP_ATTACK, OP_PUSH] {
        let sq = &ops.ops[op as usize].squad;
        let goal = if op == OP_PUSH { crate::squad::seat(s).push.objective } else { sq.goal };
        if !matches!(sq.mode, M_GATHER | M_ADVANCE | M_ENGAGE) || goal == 0 {
            continue;
        }
        let (mut sx, mut sy, mut n, mut value, mut slowest) = (0i64, 0i64, 0i64, 0i64, i32::MAX);
        for &i in ops.members(op, frame) {
            let u = &world.own[usize::from(i)];
            if u.air || u.carried || !on_map_cell(u.cell) {
                continue;
            }
            sx += cx(u.cell);
            sy += cy(u.cell);
            n += 1;
            value += i64::from(u.value);
            slowest = slowest.min(u.speed.max(1));
        }
        charge(COST_STEP * 4 * MAX_OWN as i64);
        if n == 0 {
            continue;
        }
        let centroid = cell_at(sx / n, sy / n);
        let eta = world.travel_frames(dist(centroid, goal), slowest);
        let m = Main { op, goal, centroid, eta, mode: sq.mode, rally: sq.rally };
        if best.is_none_or(|b| value > b.0) {
            best = Some((value, m));
        }
    }
    best.map(|b| b.1)
}

/// The think (`full`, phase 10) or a gather's check only (phase 25).
/// The most a superweapon think may use of the frame's operations (the
/// engine's real count, `budget_left`): scoring stops early past it. T3
/// smoke: the first nuke scoring on a big base (16 aim points, the
/// foundation cells) stopped the bot on the budget.
const THINK_OPS: i32 = 120_000;

/// Frames between two scorings of a held superweapon. T3 smoke: scoring a
/// held Chronosphere or mutator took 120,000-200,000 operations a think.
const EVAL_GAP: i32 = 150;

/// Operations left below which this think stops scoring (set per think).
static mut FLOOR: i32 = 0;

/// Operations-left stamps of this think's stages (debug: the `ops` line).
static mut STAMPS: [(u8, i32); 12] = [(0, 0); 12];
static mut NSTAMP: usize = 0;

fn stamp(tag: u8) {
    // SAFETY: single-threaded module.
    unsafe {
        if NSTAMP < 12 {
            STAMPS[NSTAMP] = (tag, vera20k_sdk::budget_left());
            NSTAMP += 1;
        }
    }
}

/// Past this think's share of the frame budget.
fn spent() -> bool {
    // SAFETY: single-threaded module.
    vera20k_sdk::budget_left() < unsafe { FLOOR }
}

pub fn think(s: usize, me: i64, world: &WorldView, ops: &Ops, frame: i32, full: bool) {
    let left = vera20k_sdk::budget_left();
    // SAFETY: single-threaded module.
    unsafe {
        FLOOR = (left - THINK_OPS).max(150_000);
        NSTAMP = 0;
    }
    think_in(s, me, world, ops, frame, full);
    let used = left - vera20k_sdk::budget_left();
    if used > THINK_OPS / 2 && !cfg!(feature = "play") {
        let mut line = Line::new().text("SC sw ops f=").num(i64::from(frame)).kv("seat", s as i64).kv("used", i64::from(used)).text(" stages=");
        let mut last = left;
        // SAFETY: single-threaded module.
        let (stamps, n) = unsafe { (*(&raw const STAMPS), NSTAMP) };
        for &(tag, at) in &stamps[..n] {
            line = if usize::from(tag) < KINDS { line.text(KIND_NAMES[usize::from(tag)]) } else { line.text("s").num(i64::from(tag)) };
            line = line.text(":").num(i64::from(last - at)).text(",");
            last = at;
        }
        line.log();
    }
}

fn think_in(s: usize, me: i64, world: &WorldView, ops: &Ops, frame: i32, full: bool) {
    let st = seat(s);
    st.enemy_cover = st.covers.iter().any(|c| c.cell != 0 && !c.ours && c.until > frame);
    st.me = me;
    st.enemies_len = world.enemies_len.min(8);
    for i in 0..st.enemies_len {
        st.enemies[i] = world.enemies[i].handle;
    }
    if st.curtained_n > 0 && frame >= st.curtain_until {
        let alive = st.curtained[..st.curtained_n].iter().filter(|&&h| world.own_units().iter().any(|u| u.handle == h)).count();
        Line::new()
            .text("SC sw curtain over f=")
            .num(i64::from(frame))
            .kv("seat", s as i64)
            .kv("units", st.curtained_n as i64)
            .kv("alive", alive as i64)
            .log();
        st.curtained_n = 0;
    }
    if full {
        check_result(s, world, frame);
    }
    if st.gather.kind != K_NONE {
        gather_step(s, me, world, frame);
        return;
    }
    if !full {
        return;
    }
    if !crate::exec::has_room(120_000) {
        // A heavy frame already: next think.
        return;
    }
    // Our superweapons (granted ones only), ready or not.
    let mut page = [0i64; 32];
    let Ok((n, _)) = Find::super_weapons().owned_by(House(me)).page(&mut page, 0) else { return };
    charge(COST_FIND_PAGE + COST_FIND_ROW * n as i64);
    let mut ready = [0i64; KINDS];
    for &h in &page[..n] {
        charge(COST_GET * 2);
        let Ok(ty) = get(Techno(h), Prop::Type) else { continue };
        let t = sw_type(TypeRef(ty).id());
        if t.kind == K_WARP {
            st.warp_ty = ty;
        }
        if get(Techno(h), Prop::Ready).unwrap_or(0) != 0 {
            ready[t.kind as usize] = ty;
        }
    }
    for k in 0..KINDS {
        if ready[k] == 0 {
            st.ready_since[k] = 0;
        } else if st.ready_since[k] == 0 {
            st.ready_since[k] = frame;
        }
    }
    status(s, st, &ready, frame);
    warm_bodies(world, 3);
    if ready.iter().all(|&t| t == 0) {
        return;
    }
    stamp(K_NONE);
    let main = main_force(s, world, ops, frame);
    stamp(K_OTHER);
    let left = vera20k_sdk::budget_left();
    // At most one shot a think: the kinds in this order.
    for k in [K_PARA, K_SHIELD, K_CURTAIN, K_CHRONO, K_NUKE, K_STORM, K_DOMINATOR, K_MUTATOR] {
        let ty = ready[k as usize];
        if ty == 0 {
            continue;
        }
        // One heavy scoring a think; a held shot again after EVAL_GAP,
        // a blast every think while the main force closes in (its
        // pre-attack window), the cheap shield and curtain every think.
        if spent() || left - vera20k_sdk::budget_left() > THINK_OPS / 2 {
            break;
        }
        let closing = matches!(k, K_NUKE | K_STORM | K_DOMINATOR | K_MUTATOR)
            && main.is_some_and(|m| m.mode != M_ENGAGE && m.eta <= i64::from(sw_type(TypeRef(ty).id()).delay) + 1200);
        if frame < st.next_eval[k as usize] && !closing && !matches!(k, K_SHIELD | K_CURTAIN) {
            continue;
        }
        let ready_for = frame - st.ready_since[k as usize];
        let fired = match k {
            K_PARA => para_step(s, me, world, ops, main, ty, frame),
            K_SHIELD => shield_step(s, me, world, ty, frame),
            K_CURTAIN => curtain_step(s, me, world, ops, main, ty, frame),
            K_CHRONO => chrono_step(s, me, world, ops, main, ty, ready_for, frame),
            _ => blast_step(s, me, world, main, k, ty, ready_for, frame),
        };
        stamp(k);
        // M2 S0: the step's go/hold, log only.
        if cfg!(not(feature = "play")) {
            crate::engage_log::go_hold(s, frame, crate::botlog::Fam::Sw, 0, fired, 0, i64::from(k), ready_for.into(), 0);
        }
        if fired || st.gather.kind != K_NONE {
            return;
        }
        st.next_eval[k as usize] = frame + EVAL_GAP;
    }
}

fn status(s: usize, st: &SwSeat, ready: &[i64; KINDS], frame: i32) {
    if cfg!(feature = "play") || frame % 1800 >= 30 {
        return;
    }
    let mut line = Line::new().text("SC sw st f=").num(i64::from(frame)).kv("seat", s as i64).text(" ready=");
    for k in 1..KINDS {
        if ready[k] != 0 {
            line = line.text(KIND_NAMES[k]).text(",");
        }
    }
    line = line.text(" fired=");
    for k in 1..KINDS {
        if st.fired[k] > 0 {
            line = line.text(KIND_NAMES[k]).text(":").num(i64::from(st.fired[k])).text("/").num(i64::from(st.launched[k])).text(",");
        }
    }
    line.kv("gathers", i64::from(st.gathers)).kv("gather_fail", i64::from(st.gathers_failed)).log();
}

#[allow(clippy::too_many_arguments)]
fn launch(s: usize, me: i64, kind: u8, ty: i64, cell: i64, score: i64, why: &str, frame: i32) -> bool {
    charge(COST_ORDER);
    crate::exec::meter().orders += 1;
    let ok = House(me).order(&Order::launch_super_weapon(TypeRef(ty), Cell(cell))).is_ok();
    let st = seat(s);
    if ok {
        st.fired[kind as usize] += 1;
    }
    Line::new()
        .text("SC sw fire f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .text(" kind=")
        .text(KIND_NAMES[kind as usize])
        .text(" why=")
        .text(why)
        .text(" at ")
        .cell(cell)
        .kv("score", score)
        .kv("ok", i64::from(ok))
        .log();
    ok
}

fn log_hold(s: usize, kind: u8, why: &str, score: i64, at: i64, frame: i32) {
    let st = seat(s);
    if frame - st.held_log[kind as usize] < 900 && st.held_log[kind as usize] != 0 {
        return;
    }
    st.held_log[kind as usize] = frame;
    Line::new()
        .text("SC sw hold f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .text(" kind=")
        .text(KIND_NAMES[kind as usize])
        .text(" why=")
        .text(why)
        .kv("best", score)
        .text(" at ")
        .cell(at)
        .log();
}

// ------------------------------------------------- Blast weapons

/// One object of the snapshot: its cell, which list (`S_*`) and index.
#[derive(Clone, Copy)]
struct Pt {
    x: i16,
    y: i16,
    side: u8,
    i: u16,
}

const S_EN_BLD: u8 = 0;
const S_EN_UNIT: u8 = 1;
const S_OWN_UNIT: u8 = 2;
const S_OWN_BLD: u8 = 3;
const PTS: usize = crate::perception::MAX_EN_BLD + crate::perception::MAX_EN + MAX_OWN + crate::perception::MAX_OWN_BLD;

struct Snap {
    pts: [Pt; PTS],
    n: usize,
}

static mut SNAP: Snap = Snap { pts: [Pt { x: 0, y: 0, side: 0, i: 0 }; PTS], n: 0 };


/// Every ground object of the view as small cells (one pass, so each aim
/// point after it compares two small integers per object).
fn snapshot(world: &WorldView) -> &'static [Pt] {
    // SAFETY: single-threaded scratch; filled and read within one think.
    let snap = unsafe { &mut *(&raw mut SNAP) };
    snap.n = 0;
    let mut push = |cell: i64, side: u8, i: usize| {
        if snap.n < PTS && on_map_cell(cell) {
            snap.pts[snap.n] = Pt { x: cx(cell) as i16, y: cy(cell) as i16, side, i: i as u16 };
            snap.n += 1;
        }
    };
    for (i, b) in world.enemy_buildings().iter().enumerate() {
        push(b.cell, S_EN_BLD, i);
    }
    for (i, u) in world.enemy_units().iter().enumerate() {
        if !u.air {
            push(u.cell, S_EN_UNIT, i);
        }
    }
    for (i, u) in world.own_units().iter().enumerate() {
        if !u.air && !u.carried {
            push(u.cell, S_OWN_UNIT, i);
        }
    }
    for (i, b) in world.own_bld[..world.own_bld_len].iter().enumerate() {
        push(b.cell, S_OWN_BLD, i);
    }
    charge(COST_STEP * 6 * snap.n as i64);
    &snap.pts[..snap.n]
}

/// Credits a shot at `c` destroys (enemy buildings by MP 5.7 weight,
/// enemy units; `pre`: defenses double, units in full), less ours.
#[allow(clippy::too_many_arguments)]
fn blast_score(st: &SwSeat, world: &WorldView, pts: &[Pt], c: i64, t: &SwType, pre: bool, frame: i32) -> i64 {
    let b = &t.blast;
    let r = reach(b) / 256 + 1;
    let (x, y) = (cx(c), cy(c));
    let mut score = 0i64;
    let mut near = 0i64;
    let unit_pct = if pre || t.kind == K_MUTATOR { 100 } else { 50 };
    for p in pts {
        let (dx, dy) = (i64::from(p.x) - x, i64::from(p.y) - y);
        let back = if p.side == S_EN_BLD || p.side == S_OWN_BLD { 5 } else { 0 };
        if dx > r || dx < -r - back || dy > r || dy < -r - back {
            continue;
        }
        near += 1;
        let d2 = dx * dx + dy * dy;
        let i = usize::from(p.i);
        match p.side {
            S_EN_BLD => {
                let bl = &world.en_bld[i];
                if covered(st, bl.cell, frame) {
                    continue;
                }
                let bd = body(bl.ty);
                let health = i64::from(bd.strength) * i64::from(bl.hp) / 100;
                let value = i64::from(bl.cost) * building_weight_pct(bd.weight, pre) / 100;
                score += kill_credit(value, health, blast_on_building(t, p, c, &bd));
            }
            S_EN_UNIT => {
                let u = &world.en[i];
                if covered(st, u.cell, frame) {
                    continue;
                }
                let bd = body(u.ty);
                let value = i64::from(type_info(u.ty).cost) * i64::from(u.hp) / 100;
                let mut credit = kill_credit(value, i64::from(bd.strength) * i64::from(u.hp) / 100, blast_at(t, d2, bd.armor));
                if t.kind == K_MUTATOR {
                    // The mutated come over to us as Brutes.
                    credit *= 2;
                }
                if t.capture > 0 && d2 <= t.capture * t.capture {
                    credit += value;
                }
                score += credit * unit_pct / 100;
            }
            // Our own infantry under the mutator turn into our own Brutes.
            S_OWN_UNIT if t.kind != K_MUTATOR => {
                let u = &world.own[i];
                let bd = body(u.ty);
                let value = i64::from(type_info(u.ty).cost) * i64::from(u.hp) / 100;
                score -= kill_credit(value, i64::from(bd.strength) * i64::from(u.hp) / 100, blast_at(t, d2, bd.armor));
            }
            S_OWN_BLD if t.kind != K_MUTATOR => {
                let bl = &world.own_bld[i];
                let bd = body(bl.ty);
                let health = i64::from(bd.strength) * i64::from(bl.hp) / 100;
                score -= kill_credit(i64::from(bl.cost) * building_weight_pct(bd.weight, false) / 100, health, blast_on_building(t, p, c, &bd));
            }
            _ => {}
        }
    }
    charge(COST_STEP * (2 * pts.len() as i64 + 20 * near));
    score
}

/// Allied objects a shot at `c` would reach (their cost): a penalty read
/// for the chosen cell only.
fn ally_cost_near(me: i64, c: i64, reach_leptons: i64) -> i64 {
    let mut find = Find::objects()
        .near(Cell(c), reach_leptons.clamp(256, 12 * 256) as i32)
        .seen_by(House(me))
        .where_prop(Prop::Relation, Op::Eq, Relation::Ally as i64);
    let mut page = [0i64; 32];
    let Ok((n, _)) = find.page(&mut page, 0) else { return 0 };
    charge(COST_FIND_PAGE + (COST_FIND_ROW + COST_GET) * n as i64);
    page[..n].iter().map(|&h| i64::from(type_info(get(Techno(h), Prop::Type).unwrap_or(0)).cost)).sum()
}

/// The 6 most valuable enemy buildings (weighted) and the 2 biggest enemy
/// groups, as aim points.
fn economy_targets(st: &SwSeat, world: &WorldView, frame: i32, out: &mut [i64; 12]) -> usize {
    let mut top = [(0i64, 0i64); 6];
    for bl in world.enemy_buildings() {
        let v = i64::from(bl.cost) * building_weight_pct(weight_class(bl.ty), false);
        if v > top[5].0 && !covered(st, bl.cell, frame) {
            let mut i = 5;
            while i > 0 && top[i - 1].0 < v {
                top[i] = top[i - 1];
                i -= 1;
            }
            top[i] = (v, bl.cell);
        }
    }
    let mut n = 0;
    for &(v, c) in &top {
        if v > 0 {
            out[n] = c;
            n += 1;
        }
    }
    let mut clusters = [(0i64, 0i64); 2];
    for cl in world.clusters() {
        if cl.value > clusters[1].0 {
            clusters[1] = (cl.value, cl.cell);
            clusters.sort_unstable_by_key(|c| core::cmp::Reverse(c.0));
        }
    }
    for &(v, c) in &clusters {
        if v > 0 && n < out.len() {
            out[n] = c;
            n += 1;
        }
    }
    n
}

/// Aim points ahead of the main force: its goal, the enemy defenses and
/// groups within 12 cells of it.
fn attack_targets(world: &WorldView, goal: i64, out: &mut [i64; 12]) -> usize {
    out[0] = goal;
    let mut n = 1;
    for bl in world.enemy_buildings() {
        if n < 7 && bl.defense && dist2(bl.cell, goal) <= 144 {
            out[n] = bl.cell;
            n += 1;
        }
    }
    for cl in world.clusters() {
        if n < 9 && dist2(cl.cell, goal) <= 144 {
            out[n] = cl.cell;
            n += 1;
        }
    }
    n
}

fn best_of(st: &SwSeat, world: &WorldView, pts: &[Pt], t: &SwType, cands: &[i64], pre: bool, frame: i32) -> (i64, i64) {
    let mut best = (i64::MIN, 0);
    for &c in cands {
        if spent() {
            break;
        }
        let v = blast_score(st, world, pts, c, t, pre, frame);
        if v > best.0 {
            best = (v, c);
        }
    }
    best
}

#[allow(clippy::too_many_arguments)]
fn blast_step(s: usize, me: i64, world: &WorldView, main: Option<Main>, kind: u8, ty: i64, ready_for: i32, frame: i32) -> bool {
    let t = sw_type(TypeRef(ty).id());
    let st = seat(s);
    stamp(19);
    let pts = snapshot(world);
    stamp(20);
    let mut cands = [0i64; 12];
    let min_score = if kind == K_MUTATOR { 1500 } else { MIN_SCORE };
    // Before an attack: clear the garrison and defenses 90-180 frames
    // before the main force arrives.
    if let Some(m) = main.filter(|m| m.mode != M_ENGAGE && m.eta <= i64::from(t.delay) + 1200) {
        match landing_window(m.eta, i64::from(t.delay), 90, 180) {
            // Kept for the attack, but no longer than a held shot.
            Window::Early if ready_for < HOLD_MOST => {
                log_hold(s, kind, "attack_soon", m.eta, m.goal, frame);
                return false;
            }
            Window::Early => {}
            w => {
                let n = attack_targets(world, m.goal, &mut cands);
                let (v, c) = best_of(st, world, pts, &t, &cands[..n], true, frame);
                let v = v - ally_cost_near(me, c, reach(&t.blast));
                if v >= min_score / 2 {
                    let ok = launch(s, me, kind, ty, c, v, if w == Window::Now { "pre_attack" } else { "pre_attack_late" }, frame);
                    if ok {
                        let kills = predicted_kills(st, world, pts, c, &t, frame);
                        arm_check(s, world, kind, Some(&t), c, reach(&t.blast) / 256, frame, frame + t.delay + 720, kills);
                    }
                    return ok;
                }
            }
        }
    }
    let n = economy_targets(st, world, frame, &mut cands);
    stamp(21);
    if n == 0 {
        return false;
    }
    let (v, c) = best_of(st, world, pts, &t, &cands[..n], false, frame);
    stamp(22);
    if !fire_or_hold(v, min_score, ready_for, HOLD_MOST) {
        log_hold(s, kind, "score", v, c, frame);
        return false;
    }
    let v = v - ally_cost_near(me, c, reach(&t.blast));
    if !fire_or_hold(v, min_score, ready_for, HOLD_MOST) {
        log_hold(s, kind, "allies", v, c, frame);
        return false;
    }
    let ok = launch(s, me, kind, ty, c, v, if v >= min_score { "economy" } else { "held_out" }, frame);
    if ok {
        let kills = predicted_kills(st, world, pts, c, &t, frame);
        arm_check(s, world, kind, Some(&t), c, reach(&t.blast) / 256, frame, frame + t.delay + 720, kills);
    }
    ok
}

// --------------------------------------------------- Iron Curtain

#[allow(clippy::too_many_arguments)]
fn curtain_step(s: usize, me: i64, world: &WorldView, ops: &Ops, main: Option<Main>, ty: i64, frame: i32) -> bool {
    // 1. Save a yard, factory, lab or superweapon under attack.
    for bl in &world.own_bld[..world.own_bld_len] {
        if bl.hp >= 50 || !matches!(weight_class(bl.ty), W_YARD | W_FACTORY) {
            continue;
        }
        let (units, _) = world.enemy_value_near(bl.cell, 6, 0);
        if units >= 1500 && !own_infantry_in_block(world, bl.cell) {
            return fire_curtain(s, me, world, ty, bl.cell, units, "save_building", frame);
        }
    }
    // 2. Black spider: terror drones among enemy tanks and infantry.
    let mut pts = [(0i64, 0i64, 0i64); 48];
    let mut n = 0;
    for u in world.own_units() {
        if n < pts.len() && !u.carried && body(u.ty).drone {
            pts[n] = (cx(u.cell), cy(u.cell), 1);
            n += 1;
        }
    }
    if let Some((i, _, count)) = best_block(&pts[..n]).filter(|b| b.2 >= 3) {
        let c = cell_at(pts[i].0, pts[i].1);
        let (units, _) = world.enemy_value_near(c, 5, 0);
        if units >= 3000 {
            return fire_curtain(s, me, world, ty, c, units * 100 + i64::from(count), "black_spider", frame);
        }
    }
    // 3. Nine tanks: when the main force fights or is about to.
    let Some(m) = main else { return false };
    if m.mode != M_ENGAGE && m.eta > 300 {
        return false;
    }
    let members = ops.members(m.op, frame);
    let mut tanks = [(0i64, 0usize); 64];
    let mut heavy = [(0i64, 0usize); 64];
    let (mut nt, mut nh) = (0, 0);
    for &i in members {
        let u = &world.own[usize::from(i)];
        if u.air || u.carried || !u.armed || i64::from(u.hp) < 40 {
            continue;
        }
        let c = class(u.ty);
        let d = dist2(u.cell, m.goal);
        if c.uroles & R_TANK != 0 && c.kind == K_VEHICLE {
            if nt < tanks.len() {
                tanks[nt] = (d, usize::from(i));
                nt += 1;
            }
        } else if c.kind == K_VEHICLE && c.cost >= 700 && !type_info(u.ty).has(F_HARVESTER) && !type_info(u.ty).has(F_MCV) && nh < heavy.len() {
            heavy[nh] = (d, usize::from(i));
            nh += 1;
        }
    }
    if nt + nh < 7 {
        return false;
    }
    tanks[..nt].sort_unstable();
    heavy[..nh].sort_unstable();
    let mut pick = [0usize; 9];
    let mut k = 0;
    for &(_, i) in tanks[..nt].iter().chain(heavy[..nh].iter()) {
        if k == 9 {
            break;
        }
        pick[k] = i;
        k += 1;
    }
    start_gather(s, me, world, K_CURTAIN, ty, &pick[..k], 0, m.goal, frame);
    false
}

fn own_infantry_in_block(world: &WorldView, c: i64) -> bool {
    world.own_units().iter().any(|u| !u.air && !u.carried && body(u.ty).infantry && in_block(cx(u.cell) - cx(c), cy(u.cell) - cy(c)))
}

#[allow(clippy::too_many_arguments)]
fn fire_curtain(s: usize, me: i64, world: &WorldView, ty: i64, c: i64, score: i64, why: &str, frame: i32) -> bool {
    if !launch(s, me, K_CURTAIN, ty, c, score, why, frame) {
        return false;
    }
    let st = seat(s);
    let until = frame + ini_int("General", "IronCurtainDuration", 750) as i32;
    add_cover(st, Cover { cell: c, until, reach: 1, ours: true });
    st.curtained_n = 0;
    for u in world.own_units() {
        if st.curtained_n < st.curtained.len() && !u.air && in_block(cx(u.cell) - cx(c), cy(u.cell) - cy(c)) {
            st.curtained[st.curtained_n] = u.handle;
            st.curtained_n += 1;
        }
    }
    st.curtain_until = until;
    true
}

// ------------------------------------------------------- Gathers

/// Gathers `pick` (indices into `world.own`) into one 3x3 block, each to
/// its own cell, and holds them. The block is where most of them already
/// stand (one cell toward `toward_cell`, the front, when that keeps them),
/// moved to the neighbour with the most open cells when cells are blocked.
#[allow(clippy::too_many_arguments)]
fn start_gather(s: usize, me: i64, world: &WorldView, kind: u8, ty: i64, pick: &[usize], dest: i64, toward_cell: i64, frame: i32) {
    let st = seat(s);
    let mut pts = [(0i64, 0i64, 1i64); 9];
    for (k, &i) in pick.iter().enumerate().take(9) {
        pts[k] = (cx(world.own[i].cell), cy(world.own[i].cell), 1);
    }
    let n = pick.len().min(9);
    let Some((b, _, _)) = best_block(&pts[..n]) else { return };
    let mut center = cell_at(pts[b].0, pts[b].1);
    if toward_cell != 0 {
        let ahead = toward(center, toward_cell, 1);
        let keep = |c: i64| pts[..n].iter().filter(|p| in_block(p.0 - cx(c), p.1 - cy(c))).count();
        if keep(ahead) >= keep(center) {
            center = ahead;
        }
    }
    // Open cells: the centre or a neighbour, whichever has most.
    let mut best = (0, center);
    for &(ox, oy) in &BLOCK {
        let c = cell_at(cx(center) + ox, cy(center) + oy);
        let open = BLOCK.iter().filter(|&&(bx, by)| open_cell(cell_at(cx(c) + bx, cy(c) + by))).count();
        if open > best.0 {
            best = (open, c);
        }
        if open == 9 && ox == 0 && oy == 0 {
            break;
        }
    }
    let center = best.1;
    let mut g = Gather { kind, sw: ty, center, dest, since: frame, ..GATHER_EMPTY };
    for &i in &pick[..n] {
        g.units[g.n] = world.own[i].handle;
        g.n += 1;
    }
    st.gather = g;
    st.gathers += 1;
    let sent = send_to_block(me, world, &st.gather);
    Line::new()
        .text("SC sw gather f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .text(" kind=")
        .text(KIND_NAMES[kind as usize])
        .text(" at ")
        .cell(center)
        .kv("units", g.n as i64)
        .kv("open", best.0 as i64)
        .kv("sent", sent)
        .log();
}

fn open_cell(c: i64) -> bool {
    charge(COST_GET);
    on_map_cell(c) && Cell(c).passable(SpeedType::Track).unwrap_or(false)
}

/// Orders every gathered unit not yet in the block to a free open cell of
/// it (the nearest); returns how many it sent.
fn send_to_block(me: i64, world: &WorldView, g: &Gather) -> i64 {
    let mut taken = [false; 9];
    let mut out = [(0i64, 0i64); 9];
    let mut nout = 0;
    for &h in &g.units[..g.n] {
        let Some(u) = world.own_units().iter().find(|u| u.handle == h) else { continue };
        let (dx, dy) = (cx(u.cell) - cx(g.center), cy(u.cell) - cy(g.center));
        if in_block(dx, dy) {
            if let Some(k) = BLOCK.iter().position(|&o| o == (dx, dy)) {
                taken[k] = true;
            }
        } else {
            out[nout] = (h, u.cell);
            nout += 1;
        }
    }
    charge(COST_STEP * 9 * world.own_len as i64);
    for k in 0..9 {
        let (ox, oy) = BLOCK[k];
        if !open_cell(cell_at(cx(g.center) + ox, cy(g.center) + oy)) {
            taken[k] = true;
        }
    }
    let mut sent = 0;
    for &(h, at) in &out[..nout] {
        let mut best = (i64::MAX, 9);
        for k in 0..9 {
            if !taken[k] {
                let c = cell_at(cx(g.center) + BLOCK[k].0, cy(g.center) + BLOCK[k].1);
                let d = dist2(at, c);
                if d < best.0 {
                    best = (d, k);
                }
            }
        }
        if best.1 == 9 {
            break;
        }
        taken[best.1] = true;
        let cell = cell_at(cx(g.center) + BLOCK[best.1].0, cy(g.center) + BLOCK[best.1].1);
        charge(COST_ORDER);
        crate::exec::meter().orders += 1;
        if House(me).order(&Order::new(Command::Move, cell, 0, &[Techno(h)])).is_ok() {
            sent += 1;
        }
    }
    sent
}

fn gather_step(s: usize, me: i64, world: &WorldView, frame: i32) {
    let st = seat(s);
    let g = st.gather;
    let mut in_place = 0;
    let mut alive = 0;
    let mut far = 0i64;
    for &h in &g.units[..g.n] {
        if let Some(u) = world.own_units().iter().find(|u| u.handle == h) {
            alive += 1;
            if in_block(cx(u.cell) - cx(g.center), cy(u.cell) - cy(g.center)) {
                in_place += 1;
            } else {
                far = far.max(dist(u.cell, g.center));
            }
        }
    }
    charge(COST_STEP * 9 * world.own_len.min(MAX_OWN) as i64);
    let since = frame - g.since;
    let done = match g.kind {
        K_CURTAIN => gather_done(in_place, 9, since, 150, 7),
        // The Chronosphere: everyone, or two thirds after 150 frames.
        _ => gather_done(in_place, alive.max(1), since, 150, (alive * 2 / 3).max(3)),
    };
    if done {
        st.gather = GATHER_EMPTY;
        if g.kind == K_CURTAIN {
            fire_curtain(s, me, world, g.sw, g.center, i64::from(in_place), "tanks", frame);
        } else {
            chrono_fire(s, me, g.sw, g.center, g.dest, i64::from(in_place), "carry", frame);
        }
        return;
    }
    if since > 450 || alive < 3 {
        st.gather = GATHER_EMPTY;
        st.gathers_failed += 1;
        Line::new()
            .text("SC sw gather failed f=")
            .num(i64::from(frame))
            .kv("seat", s as i64)
            .text(" kind=")
            .text(KIND_NAMES[g.kind as usize])
            .kv("in_place", i64::from(in_place))
            .kv("alive", i64::from(alive))
            .kv("farthest", far)
            .log();
        return;
    }
    if since > 0 && since % 60 < 15 {
        // Pushed aside or blocked on the way: the rest to the free cells.
        send_to_block(me, world, &g);
    }
}

// --------------------------------------------------- Chronosphere

#[allow(clippy::too_many_arguments)]
fn chrono_step(s: usize, me: i64, world: &WorldView, ops: &Ops, main: Option<Main>, ty: i64, ready_for: i32, frame: i32) -> bool {
    let st = seat(s);
    // Drown or kill: the enemy block worth most (infantry die in any warp,
    // vehicles that cannot float drown at sea), no unit of ours in it. Two
    // searches: infantry only (any landing kills them), and infantry with
    // armour, which counts only when there is sea to drop it in (T3 scn:
    // a tank block beat the infantry block on a land map, then scored 0).
    // (At most 48 points each.)
    let mut inf = [(0i64, 0i64, 0i64); 48];
    let mut all = [(0i64, 0i64, 0i64); 48];
    let (mut ni, mut na) = (0, 0);
    for u in world.enemy_units() {
        if u.air || na == all.len() {
            continue;
        }
        let v = i64::from(type_info(u.ty).cost) * i64::from(u.hp) / 100;
        if v < 150 {
            continue;
        }
        let bd = body(u.ty);
        if (bd.infantry || bd.drowns) && !covered(st, u.cell, frame) {
            all[na] = (cx(u.cell), cy(u.cell), v);
            na += 1;
            if bd.infantry && ni < inf.len() {
                inf[ni] = (cx(u.cell), cy(u.cell), v);
                ni += 1;
            }
        }
    }
    charge(COST_STEP * (4 * world.en_len as i64 + 40 * (ni + na) as i64));
    stamp(30);
    let mut sink = (0i64, 0i64, 0i64);
    if let Some((i, v, _)) = best_block(&inf[..ni]) {
        let src = cell_at(inf[i].0, inf[i].1);
        if !own_or_ally_near(me, src, 1) {
            sink = (v, src, far_land(world, src));
        }
    }
    stamp(31);
    if let Some((i, v, _)) = best_block(&all[..na]).filter(|b| b.1 > sink.0) {
        let src = cell_at(all[i].0, all[i].1);
        if !own_or_ally_near(me, src, 1) {
            stamp(32);
            let water = water_block_near(me, src);
            stamp(33);
            if water != 0 {
                sink = (v, src, water);
            }
        }
    }
    stamp(34);
    // Carry: the main force on its way and still far out.
    let mut carry = (0i64, 0i32, 0i64);
    let mut pick = [0usize; 9];
    let mut k = 0;
    if let Some(m) = main.filter(|m| matches!(m.mode, M_GATHER | M_ADVANCE) && m.eta >= 450) {
        let members = ops.members(m.op, frame);
        let mut veh = [(0i64, 0usize); 64];
        let mut nv = 0;
        for &i in members {
            let u = &world.own[usize::from(i)];
            let c = class(u.ty);
            if u.air || u.carried || !u.armed || c.kind != K_VEHICLE || nv == veh.len() {
                continue;
            }
            veh[nv] = (-i64::from(u.value), usize::from(i));
            nv += 1;
        }
        veh[..nv].sort_unstable();
        let mut value = 0;
        for &(v, i) in veh[..nv].iter().take(9) {
            pick[k] = i;
            k += 1;
            value -= v;
        }
        if k >= 4 {
            let (land, crush, threat) = landing(me, world, snapshot(world), m.goal, m.centroid);
            if land != 0 && threat < value * 2 {
                carry = (value + crush - threat / 2, k as i32, land);
            }
        }
    }
    match chrono_pick(sink.0, carry.0, carry.1, ready_for) {
        Some(CHRONO_SINK) => {
            arm_check(s, world, K_CHRONO, None, sink.1, 1, frame, frame + 300, 0);
            chrono_fire(s, me, ty, sink.1, sink.2, sink.0, "sink", frame)
        }
        Some(_) => {
            start_gather(s, me, world, K_CHRONO, ty, &pick[..k], carry.2, carry.2, frame);
            false
        }
        None => {
            log_hold(s, K_CHRONO, "nothing", sink.0.max(carry.0), sink.1, frame);
            false
        }
    }
}

/// The Chronosphere's two clicks: the block at `src`, then the warp to
/// `dest` (retail ChronoWarpSpecial, the PostClick pair).
#[allow(clippy::too_many_arguments)]
fn chrono_fire(s: usize, me: i64, ty: i64, src: i64, dest: i64, score: i64, why: &str, frame: i32) -> bool {
    if src == 0 || dest == 0 {
        return false;
    }
    if !launch(s, me, K_CHRONO, ty, src, score, why, frame) {
        return false;
    }
    let st = seat(s);
    let warp = if st.warp_ty != 0 { st.warp_ty } else { TypeRef::super_weapon("ChronoWarpSpecial").map_or(0, |t| t.0) };
    if warp == 0 {
        return false;
    }
    launch(s, me, K_WARP, warp, dest, score, why, frame)
}

/// Whether one of our or our allies' objects stands within `r` cells.
fn own_or_ally_near(me: i64, c: i64, r: i64) -> bool {
    let mut find = Find::objects()
        .near(Cell(c), (r * 256 + 128) as i32)
        .seen_by(House(me))
        .where_prop(Prop::Relation, Op::Le, Relation::Ally as i64)
        .where_prop(Prop::Category, Op::Ne, Category::Building as i64);
    let mut page = [0i64; 4];
    charge(COST_FIND_PAGE);
    matches!(find.page(&mut page, 0), Ok((n, _)) if n > 0)
}

fn is_water(c: i64) -> bool {
    charge(COST_GET * 2);
    Cell(c).passable(SpeedType::Float).unwrap_or(false) && !Cell(c).passable(SpeedType::Track).unwrap_or(true)
}

/// The centre of an all-water 3x3 within 16 cells of `src` with no ship
/// of ours or our allies on it, or 0.
fn water_block_near(me: i64, src: i64) -> i64 {
    let mut find = Find::cells()
        .near(Cell(src), 16 * 256)
        .where_prop(SpeedType::Float.passable(), Op::Eq, 1)
        .where_prop(SpeedType::Track.passable(), Op::Eq, 0);
    let mut page = [0i64; 64];
    let Ok((n, _)) = find.page(&mut page, 0) else { return 0 };
    charge(COST_FIND_PAGE + COST_FIND_ROW * n as i64);
    // Nearest first, a few tries.
    let mut cells = page;
    cells[..n].sort_unstable_by_key(|&c| dist2(c, src));
    for &c in cells[..n].iter().take(6) {
        if BLOCK[1..].iter().all(|&(ox, oy)| is_water(cell_at(cx(c) + ox, cy(c) + oy))) && !own_or_ally_near(me, c, 1) {
            return c;
        }
    }
    0
}

/// Somewhere for warped enemy infantry (they die on the way): 8 cells
/// from `src`, away from our base.
fn far_land(world: &WorldView, src: i64) -> i64 {
    if world.home == 0 {
        return src;
    }
    let (dx, dy) = (cx(src) - cx(world.home), cy(src) - cy(world.home));
    let d = (dx * dx + dy * dy).isqrt().max(1);
    cell_at(cx(src) + dx * 8 / d, cy(src) + dy * 8 / d)
}

/// Where the carried block lands near `goal`: around it at 5 cells on
/// open ground with nothing of ours or our allies there; (cell, enemy
/// value crushed there, enemy threat within 6 cells).
fn landing(me: i64, world: &WorldView, pts: &[Pt], goal: i64, from: i64) -> (i64, i64, i64) {
    let mut best = (i64::MIN, 0i64, 0i64, 0i64);
    const RING: [(i64, i64); 8] = [(5, 0), (4, 4), (0, 5), (-4, 4), (-5, 0), (-4, -4), (0, -5), (4, -4)];
    for &(ox, oy) in &RING {
        let c = cell_at(cx(goal) + ox, cy(goal) + oy);
        if !on_map_cell(c) {
            continue;
        }
        charge(COST_GET);
        if !Cell(c).passable(SpeedType::Track).unwrap_or(false) {
            continue;
        }
        let (mut crush, mut threat) = (0i64, 0i64);
        for p in pts {
            let (dx, dy) = (i64::from(p.x) - cx(c), i64::from(p.y) - cy(c));
            if dx.abs() > 6 || dy.abs() > 6 || dx * dx + dy * dy > 36 {
                continue;
            }
            match p.side {
                S_EN_UNIT => {
                    let u = &world.en[usize::from(p.i)];
                    if in_block(dx, dy) {
                        crush += i64::from(type_info(u.ty).cost) * i64::from(u.hp) / 100;
                    }
                    if u.armed {
                        threat += i64::from(u.value);
                    }
                }
                S_EN_BLD => {
                    let b = &world.en_bld[usize::from(p.i)];
                    if b.defense {
                        threat += i64::from(b.cost) * i64::from(b.hp) / 100;
                    }
                }
                _ => {}
            }
        }
        charge(COST_STEP * 2 * pts.len() as i64);
        // Nearer our side is safer to land: a small tie-break.
        let score = crush - threat - dist(c, from);
        if score > best.0 && !own_or_ally_near(me, c, 1) {
            best = (score, c, crush, threat);
        }
    }
    (best.1, best.2, best.3)
}

// ---------------------------------------------------- Paratroopers

fn para_step(s: usize, me: i64, world: &WorldView, ops: &Ops, main: Option<Main>, ty: i64, frame: i32) -> bool {
    // A raid on our base: the biggest enemy group in it.
    let mut raid = (0i64, 0i64);
    for cl in world.clusters() {
        let home = world.home != 0 && dist2(cl.cell, world.home) <= (world.home_radius + 4) * (world.home_radius + 4);
        if (cl.eta_home == 0 || home) && cl.value > raid.0 {
            raid = (cl.value, cl.cell);
        }
    }
    // An open enemy target: refineries, power, harvesters (the 6 worth
    // most) with no anti-air in 8 cells and little guard in 6; or behind
    // the line the main force fights.
    let mut cands = [(0i64, 0i64); 7];
    let mut keep = |value: i64, c: i64| {
        if value > cands[5].0 {
            cands[5] = (value, c);
            cands[..6].sort_unstable_by_key(|c| core::cmp::Reverse(c.0));
        }
    };
    for bl in world.enemy_buildings() {
        if matches!(weight_class(bl.ty), W_REFINERY | W_POWER) {
            keep(i64::from(bl.cost) * building_weight_pct(weight_class(bl.ty), false) / 100, bl.cell);
        }
    }
    for u in world.enemy_units() {
        if u.harvester {
            keep(i64::from(type_info(u.ty).cost) * 2, u.cell);
        }
    }
    if let Some(m) = main.filter(|m| m.mode == M_ENGAGE) {
        let (dx, dy) = (cx(m.goal) - cx(m.centroid), cy(m.goal) - cy(m.centroid));
        let d = (dx * dx + dy * dy).isqrt().max(1);
        cands[6] = (2000, cell_at(cx(m.goal) + dx * 4 / d, cy(m.goal) + dy * 4 / d));
    }
    charge(COST_STEP * 4 * (world.en_bld_len + world.en_len) as i64);
    // The enemy anti-air, once.
    let mut aa = [0i64; 64];
    let mut na = 0;
    for bl in world.enemy_buildings() {
        if na < aa.len() && bl.defense && type_info(bl.ty).hits & HIT_AIR != 0 {
            aa[na] = bl.cell;
            na += 1;
        }
    }
    for u in world.enemy_units() {
        if na < aa.len() && u.armed && !u.harvester && u.hits & HIT_AIR != 0 {
            aa[na] = u.cell;
            na += 1;
        }
    }
    let mut enemy = (0i64, 0i64, 0i64, 0i64);
    for &(value, c) in &cands {
        if value <= enemy.0 || c == 0 {
            continue;
        }
        let anti = aa[..na].iter().filter(|&&a| dist2(a, c) <= 64).count() as i64;
        if anti > 0 {
            continue;
        }
        let (guard, _) = world.enemy_value_near(c, 6, 0);
        charge(COST_STEP * 4 * world.en_len as i64);
        if guard <= 400 {
            enemy = (value, c, anti, guard);
        }
    }
    let pick = paradrop_pick(raid.0, enemy.0, enemy.2, enemy.3);
    let (cell, why) = match pick {
        DROP_RAID => (toward(world.home, raid.1, dist(world.home, raid.1) / 2), "raid"),
        DROP_ENEMY => (enemy.1, "enemy"),
        _ => {
            let rally = main.map_or(0, |m| m.rally);
            let rally = if rally != 0 { rally } else { ops.ops[OP_ATTACK as usize].squad.rally };
            (if rally != 0 { rally } else { world.home }, "home")
        }
    };
    if cell == 0 {
        return false;
    }
    launch(s, me, K_PARA, ty, cell, raid.0.max(enemy.0), why, frame)
}

// ---------------------------------------------------- Force shield

fn shield_step(s: usize, me: i64, world: &WorldView, ty: i64, frame: i32) -> bool {
    let st = seat(s);
    if frame - st.threat_frame <= 120 && st.threat_cell != 0 {
        let c = st.threat_cell;
        st.threat_cell = 0;
        return launch(s, me, K_SHIELD, ty, c, 0, "incoming", frame);
    }
    for bl in &world.own_bld[..world.own_bld_len] {
        if bl.hp < 60 && matches!(weight_class(bl.ty), W_YARD | W_FACTORY) {
            let (units, _) = world.enemy_value_near(bl.cell, 6, 0);
            if units >= 2000 {
                return launch(s, me, K_SHIELD, ty, bl.cell, units, "save_building", frame);
            }
        }
    }
    false
}
