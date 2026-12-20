//! Production (r4): StateCraft claims the Production domain too
//! (`ControlDomains` = Production | Forces). The native AI then leaves
//! choosing products, the build queues, base building and placement,
//! factory starts, idle harvesters' return to the ore, the MCV's deploy
//! and the fire sale to the module (vera20k `sim::ext_modules::claims`,
//! RFC 0001 6i); VERA's commander stops for the seat. Still native:
//! building auto-repair, the low-credit sale, the harvest cycle itself,
//! Abilities and SuperWeapons.
//!
//! Each think (phase 15): read money, power and the six factories; let
//! finished units out (`TakeProduct`); place finished buildings at a
//! `Placeable` cell (`find`); decide what the base builds next and what
//! each factory takes (`econ`); production bids for money and the
//! granted items are queued. Every other think: idle harvesters back to
//! the ore, dying buildings sold, MCVs deployed (the opening one at once,
//! an expansion one at its field). Rules: `econ.rs` (host-tested).
//! `ask` lets an operation (the squad layer) request unit types.

use vera20k_sdk::prelude::*;
use vera20k_sdk::{Rules, get, get_many, name_of};

use crate::econ::{self, *};
use crate::exec::{COST_FIND_PAGE, COST_FIND_ROW, COST_GET, COST_ORDER, COST_STEP, Exec, charge};
use crate::logic::HIT_AIR;
use crate::params::p;
use crate::perception::WorldView;
use crate::strategy::{self, Strategy};
use crate::util::{F_HARVESTER, F_MCV, F_REFINERY, F_YARD, Line, cx, cy, dist2, toward, type_info};

// FASTTRACK L2: the production decisions and the economy summary of the
// decision log (log build only).
#[cfg(not(feature = "play"))]
mod prod_log;
#[cfg(not(feature = "play"))]
pub use prod_log::retry_econ;
// ft/cap2 item 3: spending priority (yard repair first).
pub mod spend;
// M2 S0 item 4: the decision's SDK-free part (host-tested).
mod prod_logic;
mod slot;
mod reserves;
pub mod ledger;
use prod_logic::{QCANDS, SAVE};

use crate::botlog::{Act, Fam};
use crate::model;

/// FASTTRACK L2: the decision log's production step (`prod_log`), on the
/// light phases after the think (`part` 0: the think's decisions; 1: the
/// economy summary). Nothing in the play build.
#[cfg(not(feature = "play"))]
pub fn log_step(prod: &mut Prod, world: &WorldView, strat: &Strategy, s: usize, frame: i32, part: u8) {
    prod_log::step(prod, world, strat, s, frame, part);
}

/// FASTTRACK L2: every frame, the money read for the mined income.
#[cfg(not(feature = "play"))]
pub fn log_frame(s: usize, me: House, frame: i32) {
    prod_log::log_frame(s, me, frame);
}

/// M2 S0 (`context.rs`): money, income per minute, power output and drain
/// as the production think last read them.
pub fn ctx_econ(prod: &Prod) -> (i64, i64, i64, i64) {
    (prod.money, prod.income.per_minute(), prod.power_out, prod.power_drain)
}

/// M2 S0 (`context.rs`): the side of house `me` (`Side=` of its country's
/// rules section: 0 Allied, 1 Soviet, 2 Yuri, 3 other; -1 unknown) and
/// its country index (-1 unknown).
pub fn side_country(me: i64) -> (i64, i64) {
    let c = get(House(me), Prop::Country).map_or(-1, |v| i64::from(TypeRef(v).id()));
    if c < 0 {
        return (-1, -1);
    }
    let mut nb = [0u8; 32];
    let Ok(name) = name_of(NameKind::Country, TypeRef(c).id(), &mut nb) else { return (-1, c) };
    let mut vb = [0u8; 16];
    let side = match Rules::get(name, "Side", &mut vb).map(|t| t.split(';').next().unwrap_or("").trim()) {
        Ok(t) if t.eq_ignore_ascii_case("GDI") => 0,
        Ok(t) if t.eq_ignore_ascii_case("Nod") => 1,
        Ok(t) if t.eq_ignore_ascii_case("ThirdSide") => 2,
        Ok(_) => 3,
        Err(_) => -1,
    };
    (side, c)
}

#[cfg(feature = "play")]
pub fn log_step(_prod: &mut Prod, _world: &WorldView, _strat: &Strategy, _s: usize, _frame: i32, _part: u8) {}

// ------------------------------------------------------ Type classes

#[derive(Clone, Copy)]
pub struct Class {
    pub ty: i64,
    pub role: u8,
    pub uroles: u8,
    pub kind: u8,
    pub cost: i32,
    pub power: i32,
    pub eff: i32,
    pub deployer: bool,
    pub mcv: bool,
    /// Not built by this module (walls, superweapons, spies...).
    pub skip: bool,
    /// r5: lands on an airfield pad (`AirportBound=`); the home guard type
    /// (Guardian GI, user 12-06: deployed at home, never attacks).
    pub docked: bool,
    pub guard: bool,
}

impl Class {
    const EMPTY: Self = Self { ty: 0, role: 0, uroles: 0, kind: 0, cost: 0, power: 0, eff: 0, deployer: false, mcv: false, skip: false, docked: false, guard: false };
}

const CLASSES: usize = 1024;
static mut CLASS: [Class; CLASSES] = [Class::EMPTY; CLASSES];

const ANTI_INF: &[&str] = &["HTK", "FV", "YTNK", "TTNK", "BFRT", "E1", "E2", "GGI", "INIT", "DESO", "DOG", "ADOG", "SNIPE", "SHK"];
const TANKS: &[&str] = &["MTNK", "HTNK", "APOC", "TTNK", "LTNK", "SREF", "TNKD", "BFRT", "YTNK", "MGTK"];
const LABS: &[&str] = &["GATECH", "NATECH", "YATECH"];

pub fn class(ty: i64) -> Class {
    if ty == 0 {
        return Class::EMPTY;
    }
    // SAFETY: single-threaded module; no reference is kept.
    let table = unsafe { &mut *(&raw mut CLASS) };
    let mut at = (ty as u64 as usize).wrapping_mul(31) % CLASSES;
    for _ in 0..CLASSES {
        if table[at].ty == ty {
            return table[at];
        }
        if table[at].ty == 0 {
            table[at] = read_class(ty);
            return table[at];
        }
        at = (at + 1) % CLASSES;
    }
    read_class(ty)
}

fn ini<'b>(section: &str, key: &str, buf: &'b mut [u8]) -> &'b str {
    charge(COST_GET);
    match Rules::get(section, key, buf) {
        Ok(t) => t.split(';').next().unwrap_or("").trim(),
        Err(_) => "",
    }
}

fn yes(section: &str, key: &str) -> bool {
    let mut b = [0u8; 16];
    crate::logic::ini_bool(ini(section, key, &mut b)).unwrap_or(false)
}

fn read_class(ty: i64) -> Class {
    let mut nb = [0u8; 32];
    let name = name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut nb).unwrap_or("");
    let info = type_info(ty);
    let category = get(TypeRef(ty), Prop::Category).unwrap_or(-1);
    let mut c = Class { ty, cost: info.cost, ..Class::EMPTY };
    c.power = get(TypeRef(ty), Prop::Power).unwrap_or(0).clamp(-10_000, 10_000) as i32;
    let armed = info.has(crate::util::F_ARMED);
    let aa = info.hits & HIT_AIR != 0;
    let ground = info.hits & crate::logic::HIT_GROUND != 0;
    let mut vb = [0u8; 32];
    if category == Category::Building as i64 {
        let mut b2 = [0u8; 32];
        c.kind = if ini(name, "BuildCat", &mut b2).eq_ignore_ascii_case("Combat") { K_DEFENSE } else { K_BUILDING };
        let naval = yes(name, "Naval");
        let wall = yes(name, "Wall") || yes(name, "Gate");
        let superweapon = !ini(name, "SuperWeapon", &mut vb).is_empty();
        let radar = yes(name, "Radar");
        let factory = ini(name, "Factory", &mut vb);
        if econ::building_skipped(wall) {
            c.skip = true;
            return c;
        }
        if naval && factory.is_empty() {
            c.skip = true;
            return c;
        }
        c.role = if naval {
            B_NAVAL_YARD
        } else if factory.eq_ignore_ascii_case("AircraftType") {
            B_AIRFIELD
        } else if radar {
            B_RADAR
        } else if yes(name, "Refinery") || yes(name, "ResourceDestination") {
            // ft/t3-sw: Yuri's refinery YAREFN has no `Refinery=` (it is
            // `ResourceDestination=`) and is armed, so it was classed a
            // defense: the Yuri seat built no refinery, hence no war
            // factory, for ~10,000 frames (T3 smoke).
            B_REFINERY
        } else if factory.eq_ignore_ascii_case("InfantryType") {
            B_BARRACKS
        } else if factory.eq_ignore_ascii_case("UnitType") {
            B_WARFACTORY
        } else if !factory.is_empty() {
            B_NONE
        } else if yes(name, "UnitRepair") {
            B_DEPOT
        } else if yes(name, "OrePurifier") {
            B_PURIFIER
        } else if yes(name, "FactoryPlant") {
            B_PLANT
        } else if LABS.contains(&name) {
            B_LAB
        } else if superweapon {
            // ft/t3-sw: built once each when affordable (`econ::super_wanted`).
            B_SUPER
        } else if armed && ground {
            B_DEFENSE
        } else if armed && aa {
            B_AA_DEFENSE
        } else if c.power > 0 {
            B_POWER
        } else {
            B_NONE
        };
        c.skip = c.role == B_NONE;
        return c;
    }
    let infantry = category == Category::Infantry as i64;
    c.kind = if infantry {
        K_INFANTRY
    } else if yes(name, "Naval") {
        K_NAVAL
    } else if category == Category::Vehicle as i64 {
        K_VEHICLE
    } else {
        K_AIRCRAFT
    };
    c.docked = c.kind == K_AIRCRAFT && yes(name, "AirportBound");
    c.guard = name == "GGI";
    if yes(name, "Engineer") || yes(name, "Agent") || yes(name, "Infiltrate") {
        c.skip = true;
        return c;
    }
    if info.has(F_HARVESTER) || yes(name, "Harvester") {
        c.uroles = R_HARVESTER;
        return c;
    }
    if info.has(F_MCV) {
        c.mcv = true;
        return c;
    }
    if !armed {
        c.skip = true;
        return c;
    }
    c.deployer = infantry && yes(name, "Deployer");
    c.uroles |= if aa { R_AA } else { 0 } | if infantry { R_INFANTRY } else { 0 };
    if ANTI_INF.contains(&name) {
        c.uroles |= R_ANTI_INF;
    }
    if TANKS.contains(&name) {
        c.uroles |= R_TANK;
    }
    c.eff = prior_eff(name, infantry);
    c
}

// ------------------------------------------------------- Ore (shared)

const OB: i64 = 4;
const GRID: usize = 64;
const BLOCKS: usize = GRID * GRID;

struct Ore {
    val: [i32; BLOCKS],
    stage: [i32; BLOCKS],
    scanning: bool,
    after: i64,
    next_scan: i32,
    /// p0/sc-port W1c: the frame the scan in progress started.
    started: i32,
    scans: i32,
    /// ft/ops-bound: the first row of the strip in progress.
    row: i64,
}

static mut ORE: Ore = Ore { val: [0; BLOCKS], stage: [0; BLOCKS], scanning: false, after: 0, next_scan: 0, started: 0, scans: 0, row: 0 };

fn ore() -> &'static mut Ore {
    // SAFETY: single-threaded module; no reference is kept across calls.
    unsafe { &mut *(&raw mut ORE) }
}

/// `find` pages `ore_step` reads a frame: 4 (r6), or 1 in the sc-port-1p
/// variant (feature `ore_one_page`; DESIGN 2.4: the keep-or-rewrite test of
/// this file runs with one page a frame).
#[cfg(feature = "ore_one_page")]
const ORE_PAGES: usize = 1;

/// ft/ops-bound: the scan reads the map in strips of `ORE_ROWS` rows of the
/// grid's 256 columns (`Find::within`), and stops for the frame once a
/// call used `ORE_OPS` of the engine's count (a page is at most ~12,000:
/// 4 x 256 cells at 8 operations, its 64 results). A whole-map page could
/// examine 16,384 cells: 4 of them took up to 231,000 operations in one
/// frame. The cells past the grid (x or y from 256),
/// which the block sums drop, are not read.
#[cfg(not(feature = "ore_one_page"))]
const ORE_ROWS: i64 = 4;
#[cfg(not(feature = "ore_one_page"))]
const ORE_OPS: i32 = 20_000;

/// One step of the whole-map ore scan (a few `find` pages a frame), every
/// `ore_scan_frames`; the finished scan replaces the published grid.
///
/// p0/sc-port W1c: `from_start` (the split schedule, where a scan pages only
/// on light frames and takes about twice the frames): the next scan is due
/// `ore_scan_frames` after this one started, so scans keep a fixed period
/// (W1b counted it from the end: the start drifted later every scan).
/// Otherwise from the end, as before.
pub fn ore_step(frame: i32, from_start: bool) {
    #[cfg(feature = "ore_one_page")]
    ore_audit::step(frame);
    let o = ore();
    if !o.scanning {
        if frame < o.next_scan {
            return;
        }
        o.scanning = true;
        o.started = frame;
        o.after = 0;
        o.row = 0;
        o.stage = [0; BLOCKS];
        #[cfg(feature = "ore_one_page")]
        ore_audit::scan_started(frame);
    }
    let mut cells = [0i64; 64];
    let mut vals = [0i64; 64];
    #[cfg(not(feature = "ore_one_page"))]
    let start = vera20k_sdk::budget_left();
    #[cfg(feature = "ore_one_page")]
    let pages = 0..ORE_PAGES;
    #[cfg(not(feature = "ore_one_page"))]
    let pages = core::iter::repeat(());
    for _ in pages {
        #[cfg(feature = "ore_one_page")]
        let mut find = Find::cells().where_prop(Prop::Ore, Op::Gt, 0);
        #[cfg(not(feature = "ore_one_page"))]
        let mut find = Find::cells().within(Cell::at(0, o.row as u16), (GRID as i64 * OB) as i32, ORE_ROWS as i32).where_prop(Prop::Ore, Op::Gt, 0);
        let Ok((n, next)) = find.page(&mut cells, o.after) else {
            o.scanning = false;
            o.next_scan = frame + 300;
            return;
        };
        charge(COST_FIND_PAGE + COST_FIND_ROW * n as i64);
        if n > 0 {
            let _ = get_many(&cells[..n], &[Prop::Ore.0], &mut vals[..n]);
            charge(COST_GET * n as i64 / 4);
            for k in 0..n {
                let c = Cell(cells[k]);
                let (bx, by) = (usize::from(c.x()) / OB as usize, usize::from(c.y()) / OB as usize);
                if bx < GRID && by < GRID {
                    o.stage[by * GRID + bx] += vals[k].clamp(0, 10_000) as i32;
                }
                #[cfg(feature = "ore_one_page")]
                ore_audit::add(c, vals[k]);
            }
        }
        #[cfg(not(feature = "ore_one_page"))]
        let next = if next != 0 {
            next
        } else {
            // This strip is done: the next one, from its first cell.
            o.row += ORE_ROWS;
            o.after = 0;
            if o.row < GRID as i64 * OB {
                if start - vera20k_sdk::budget_left() >= ORE_OPS {
                    return;
                }
                continue;
            }
            0
        };
        if next == 0 {
            o.val = o.stage;
            o.scanning = false;
            o.scans += 1;
            let period = p().ore_scan_frames.max(300);
            o.next_scan = if from_start { (o.started + period).max(frame + 1) } else { frame + period };
            #[cfg(feature = "ore_one_page")]
            ore_audit::scan_done(frame);
            return;
        }
        o.after = next;
        #[cfg(not(feature = "ore_one_page"))]
        if start - vera20k_sdk::budget_left() >= ORE_OPS {
            return;
        }
    }
}

/// sc-port-1p only (feature `ore_one_page`): the per-block ore summary T4
/// compares (DESIGN 8.5 T4, "scans agree block by block, 255/256
/// included"). `reference()` scans the whole map at once in
/// `on_scenario_start` (its 5,000,000-op budget), before any harvester
/// exists, into the same 64x64 grid of 4x4-cell blocks; every finished
/// incremental scan (one page a frame) is then compared with it block by
/// block over the next frames (512 blocks a frame, so the audit adds little
/// to any one frame) and logs one line:
///   SC ore ref  pages= cells= val= blocks= at255= at256= out= out_val= max= hash=
///   SC ore scan n= f= frames= cells= val= blocks= out= out_val= hash= diff= first=
/// `at255`/`at256`: ore cells whose larger coordinate is 255 (the grid's last
/// row/column) or 256 (the first one dropped); `out`/`out_val`: cells and
/// value outside the grid (dropped by both scans); `hash`: FNV-1a over the
/// 4,096 block values; `diff`: blocks that differ from the reference,
/// `first`: the first such block as bx,by:ref/scan (or -). On a map whose ore
/// has not changed since frame 0 (the first scan) `diff` must be 0.
///
/// p0/sc-port W1b: ore grows and spreads between the reference (scenario
/// start) and the frames the paged scan reads each cell (X4 F3: 5 of 6
/// first scans differed, every difference upward). So the reference also
/// keeps every ore cell's value, and the paged scan's grid is compared
/// with each cell it read counted at its reference value: `diff`, `hash`
/// and `first` are over that grid, which equals the reference exactly when
/// every reference cell was read once (none missed, none twice). What the
/// cells grew is reported apart, on one more line:
///   SC ore growth n= grew= grew_val= shrank= shrank_val= new= new_val= dup= missed= untracked= raw_hash= raw_diff=
/// (`grew`/`shrank`: reference cells read with more / less ore, and by how
/// much; `new`: cells with ore the reference did not have; `dup`: cells read
/// twice; `missed`: reference cells not read; `untracked`: cells past the
/// 512x512 cell table; `raw_*`: the published grid against the reference,
/// as `hash`/`diff` were before W1b).
#[cfg(feature = "ore_one_page")]
pub mod ore_audit {
    use super::{BLOCKS, GRID, OB, ore};
    use crate::util::Line;
    use vera20k_sdk::prelude::*;
    use vera20k_sdk::get_many;

    #[derive(Clone, Copy)]
    struct Tally {
        cells: i64,
        val: i64,
        at255: i64,
        at256: i64,
        out: i64,
        out_val: i64,
        max_x: i64,
        max_y: i64,
    }

    impl Tally {
        const ZERO: Self = Self { cells: 0, val: 0, at255: 0, at256: 0, out: 0, out_val: 0, max_x: 0, max_y: 0 };

        fn add(&mut self, c: Cell, v: i64) {
            let v = v.clamp(0, 10_000);
            let (x, y) = (i64::from(c.x()), i64::from(c.y()));
            self.cells += 1;
            self.val += v;
            self.max_x = self.max_x.max(x);
            self.max_y = self.max_y.max(y);
            match x.max(y) {
                255 => self.at255 += 1,
                256 => self.at256 += 1,
                _ => {}
            }
            if x / OB >= GRID as i64 || y / OB >= GRID as i64 {
                self.out += 1;
                self.out_val += v;
            }
        }
    }

    /// W1b: cells per side of the per-cell tables (Arctic Circle reaches 480).
    const CT: usize = 512;

    #[derive(Clone, Copy)]
    struct Growth {
        grew: i64,
        grew_val: i64,
        shrank: i64,
        shrank_val: i64,
        new: i64,
        new_val: i64,
        dup: i64,
        seen_ref: i64,
        untracked: i64,
    }

    impl Growth {
        const ZERO: Self = Self { grew: 0, grew_val: 0, shrank: 0, shrank_val: 0, new: 0, new_val: 0, dup: 0, seen_ref: 0, untracked: 0 };
    }

    struct Audit {
        reference: [i32; BLOCKS],
        /// W1b: each cell's reference ore (0: none), and the scan that last
        /// read it (`n + 1`, so 0 is never).
        ref_cell: [u16; CT * CT],
        seen: [u16; CT * CT],
        ref_cells: i64,
        /// W1b: the scan in progress (then the finished one) with each cell
        /// at its reference value, and its growth tally.
        corr: [i32; BLOCKS],
        growth: Growth,
        done_growth: Growth,
        raw_hash: u32,
        raw_diff: i64,
        /// The incremental scan in progress.
        scan: Tally,
        has_ref: bool,
        /// The finished scan's tally, its number, start and end frames.
        done: Tally,
        n: i32,
        started: i32,
        ended: i32,
        /// A finished scan is being compared; `at` is its next block.
        auditing: bool,
        at: usize,
        hash: u32,
        diff: i64,
        first: i64,
    }

    // All zero: the 16 KiB reference costs nothing in the wasm file.
    static mut AUDIT: Audit = Audit {
        reference: [0; BLOCKS],
        ref_cell: [0; CT * CT],
        seen: [0; CT * CT],
        ref_cells: 0,
        corr: [0; BLOCKS],
        growth: Growth::ZERO,
        done_growth: Growth::ZERO,
        raw_hash: 0,
        raw_diff: 0,
        scan: Tally::ZERO,
        has_ref: false,
        done: Tally::ZERO,
        n: 0,
        started: 0,
        ended: 0,
        auditing: false,
        at: 0,
        hash: 0,
        diff: 0,
        first: 0,
    };

    fn audit() -> &'static mut Audit {
        // SAFETY: single-threaded module; no reference is kept across calls.
        unsafe { &mut *(&raw mut AUDIT) }
    }

    const FNV_OFFSET: u32 = 0x811c_9dc5;
    const FNV_PRIME: u32 = 0x0100_0193;

    fn fnv(mut h: u32, v: i32) -> u32 {
        for b in v.to_le_bytes() {
            h = (h ^ u32::from(b)).wrapping_mul(FNV_PRIME);
        }
        h
    }

    /// The whole-map scan at scenario start (no page limit of its own:
    /// pages until the cursor ends, at most 100,000).
    pub fn reference() {
        let a = audit();
        let mut t = Tally::ZERO;
        let mut cells = [0i64; 64];
        let mut vals = [0i64; 64];
        let mut after = 0;
        let mut pages = 0;
        let mut failed = false;
        loop {
            let mut find = Find::cells().where_prop(Prop::Ore, Op::Gt, 0);
            let Ok((n, next)) = find.page(&mut cells, after) else {
                failed = true;
                break;
            };
            pages += 1;
            if n > 0 {
                let _ = get_many(&cells[..n], &[Prop::Ore.0], &mut vals[..n]);
                for k in 0..n {
                    let c = Cell(cells[k]);
                    let (bx, by) = (usize::from(c.x()) / OB as usize, usize::from(c.y()) / OB as usize);
                    if bx < GRID && by < GRID {
                        a.reference[by * GRID + bx] += vals[k].clamp(0, 10_000) as i32;
                    }
                    let (x, y) = (usize::from(c.x()), usize::from(c.y()));
                    if x < CT && y < CT {
                        a.ref_cell[y * CT + x] = vals[k].clamp(0, 10_000) as u16;
                        a.ref_cells += 1;
                    }
                    t.add(c, vals[k]);
                }
            }
            if next == 0 || pages >= 100_000 {
                break;
            }
            after = next;
        }
        a.has_ref = !failed;
        let mut h = FNV_OFFSET;
        let mut blocks = 0;
        for &v in a.reference.iter() {
            h = fnv(h, v);
            blocks += i64::from(v > 0);
        }
        Line::new()
            .text("SC ore ref")
            .kv("ok", i64::from(!failed))
            .kv("pages", pages)
            .kv("cells", t.cells)
            .kv("val", t.val)
            .kv("blocks", blocks)
            .kv("at255", t.at255)
            .kv("at256", t.at256)
            .kv("out", t.out)
            .kv("out_val", t.out_val)
            .text(" max=")
            .num(t.max_x)
            .text(",")
            .num(t.max_y)
            .kv("hash", i64::from(h))
            .log();
    }

    /// One ore cell of the incremental scan.
    pub fn add(c: Cell, v: i64) {
        let a = audit();
        a.scan.add(c, v);
        let (x, y) = (usize::from(c.x()), usize::from(c.y()));
        let v = v.clamp(0, 10_000);
        let g = &mut a.growth;
        if x >= CT || y >= CT {
            g.untracked += 1;
            return;
        }
        let i = y * CT + x;
        let mark = (a.n + 2) as u16;
        let first = a.seen[i] != mark;
        if !first {
            g.dup += 1;
        }
        a.seen[i] = mark;
        let r = i64::from(a.ref_cell[i]);
        if r == 0 {
            g.new += 1;
            g.new_val += v;
            return;
        }
        // Reference cells read (once each; a second read is `dup`).
        g.seen_ref += i64::from(first);
        if v > r {
            g.grew += 1;
            g.grew_val += v - r;
        } else if v < r {
            g.shrank += 1;
            g.shrank_val += r - v;
        }
        let (bx, by) = (x / OB as usize, y / OB as usize);
        if bx < GRID && by < GRID {
            a.corr[by * GRID + bx] += r as i32;
        }
    }

    pub fn scan_started(frame: i32) {
        let a = audit();
        a.scan = Tally::ZERO;
        a.started = frame;
        a.corr = [0; BLOCKS];
        a.growth = Growth::ZERO;
    }

    pub fn scan_done(frame: i32) {
        let a = audit();
        a.done = a.scan;
        a.done_growth = a.growth;
        a.raw_hash = FNV_OFFSET;
        a.raw_diff = 0;
        a.n += 1;
        a.ended = frame;
        a.auditing = true;
        a.at = 0;
        a.hash = FNV_OFFSET;
        a.diff = 0;
        a.first = -1;
    }

    /// Compares up to 512 blocks of the published grid with the reference;
    /// logs the line when all 4,096 are done.
    pub fn step(frame: i32) {
        let a = audit();
        if !a.auditing {
            return;
        }
        let o = ore();
        let end = (a.at + 512).min(BLOCKS);
        for b in a.at..end {
            let v = a.corr[b];
            a.hash = fnv(a.hash, v);
            if a.has_ref && v != a.reference[b] {
                if a.diff == 0 {
                    a.first = b as i64;
                }
                a.diff += 1;
            }
            let raw = o.val[b];
            a.raw_hash = fnv(a.raw_hash, raw);
            a.raw_diff += i64::from(a.has_ref && raw != a.reference[b]);
        }
        a.at = end;
        if a.at < BLOCKS {
            return;
        }
        a.auditing = false;
        let blocks = o.val.iter().filter(|&&v| v > 0).count() as i64;
        let t = a.done;
        let mut line = Line::new();
        line
            .text("SC ore scan")
            .kv("n", i64::from(a.n))
            .kv("f", i64::from(a.ended))
            .kv("frames", i64::from(a.ended - a.started + 1))
            .kv("cells", t.cells)
            .kv("val", t.val)
            .kv("blocks", blocks)
            .kv("out", t.out)
            .kv("out_val", t.out_val)
            .kv("hash", i64::from(a.hash))
            .kv("diff", if a.has_ref { a.diff } else { -1 });
        if a.first < 0 {
            line.text(" first=-");
        } else {
            let b = a.first as usize;
            line.text(" first=")
                .num((b % GRID) as i64)
                .text(",")
                .num((b / GRID) as i64)
                .text(":")
                .num(i64::from(a.reference[b]))
                .text("/")
                .num(i64::from(a.corr[b]));
        }
        line.kv("logged_f", i64::from(frame)).log();
        let g = a.done_growth;
        Line::new()
            .text("SC ore growth")
            .kv("n", i64::from(a.n))
            .kv("grew", g.grew)
            .kv("grew_val", g.grew_val)
            .kv("shrank", g.shrank)
            .kv("shrank_val", g.shrank_val)
            .kv("new", g.new)
            .kv("new_val", g.new_val)
            .kv("dup", g.dup)
            .kv("missed", if a.has_ref { a.ref_cells - g.seen_ref } else { -1 })
            .kv("untracked", g.untracked)
            .kv("raw_hash", i64::from(a.raw_hash))
            .kv("raw_diff", if a.has_ref { a.raw_diff } else { -1 })
            .log();
    }
}

fn block_center(b: usize) -> i64 {
    crate::util::cell_at((b % GRID) as i64 * OB + OB / 2, (b / GRID) as i64 * OB + OB / 2)
}

/// W1b: squared distance from a block's middle (`block_center`) to cell
/// `(x, y)`, without packing a cell (the same number: block middles are
/// 2..254, inside `cell_at`'s clamp).
fn block_d2(xx: i64, yy: i64, x: i64, y: i64) -> i64 {
    let (dx, dy) = (xx * OB + OB / 2 - x, yy * OB + OB / 2 - y);
    dx * dx + dy * dy
}

/// Ore value within `r` cells of `cell` (by blocks).
fn ore_within(cell: i64, r: i64) -> i64 {
    let o = ore();
    let (x, y) = (cx(cell), cy(cell));
    let rb = r / OB + 1;
    let (bx, by) = (x / OB, y / OB);
    let mut sum = 0;
    for yy in (by - rb).max(0)..=(by + rb).min(GRID as i64 - 1) {
        for xx in (bx - rb).max(0)..=(bx + rb).min(GRID as i64 - 1) {
            let b = (yy as usize) * GRID + xx as usize;
            let v = o.val[b];
            if v > 0 && block_d2(xx, yy, x, y) <= r * r {
                sum += i64::from(v);
            }
        }
    }
    charge(COST_STEP * (2 * rb + 1) * (2 * rb + 1));
    sum
}

// ------------------------------------------------------------ State

pub use prod_logic::Ask;


const CANDS: usize = 48;

// One frozen candidate list per construction queue. Retry scoring from
// the first unconsumed cell, never replay a factory write.
#[derive(Clone, Copy)]
struct Placement {
    ty: i64,
    at: i32,
    anchor: i64,
    cells: [i64; 256],
    more: bool,
    pages: usize,
    after: i64,
    len: usize,
    cursor: crate::commit::Cursor,
    lost_skips: i32,
    gap_skips: i64,
    top: [(i64, i64); 8],
    best: (i64, i64),
}

impl Placement {
    const EMPTY: Self = Self {
        ty: 0, at: 0, anchor: 0, cells: [0; 256], len: 0, more: false, pages: 0, after: 0,
        cursor: crate::commit::Cursor::EMPTY, lost_skips: 0, gap_skips: 0, top: [(i64::MAX, 0); 8], best: (i64::MAX, 0),
    };
}

pub fn resume_place(prod: &mut Prod, world: &WorldView, me: House, frame: i32) {
    for offset in 0..2 {
        let k = (prod.place_turn + offset) % 2;
        let kind = k as u8;
        let job = &prod.placements[k];
        if job.ty != 0 && gate!("resume", crate::commit::room(250_000)) {
            prod.place_turn = 1 - k;
            let at = job.at;
            let ty = job.ty;
            let live = get(me, FACTORY_PROPS[k][0]).unwrap_or(0);
            let ready = get(me, FACTORY_PROPS[k][2]).unwrap_or(0);
            charge(COST_GET * 2);
            if !prod.heads[k].reserve && prod.hold[k] != ty && prod.fq[k][0] == ty && slot::still_ready(ty, live, ready, frame - at) {
                measured!("resume", place(prod, world, me, kind, at));
                if prod.placements[k].ty == 0 {
                    sample!("place_age", frame - at);
                }
            } else {
                sample!("resume", -2);
                sample!(if frame - at >= 15 { "expired" } else { "changed" }, frame - at);
                prod.placements[k].ty = 0;
            }
            break;
        }
    }
}

// Stages own their inputs. A budget denial leaves the stage in the seat;
// consuming it before running the body prevents replay of orders or RNG.
#[derive(Clone, Copy)]
struct Census {
    have: [i32; B_ROLES],
    yards: i32,
    defense_value: i64,
    aa_defense: i64,
    guards: i32,
    docked: i32,
    harvesters: i32,
    sink_frames: i32,
    mix: MixIn,
}

#[derive(Clone, Copy)]
enum Work {
    Mix(i32),
    Site(Census),
    Plan(Census, i64),
    Allocate(QIn, BaseIn, i64, i32, i32, i64),
}

#[derive(Clone, Copy, Default)]
struct Purchase {
    ask_id: u32,
    ty: i64,
    cost: i64,
    priority: i64,
    start: i64,
    head: i64,
}

pub struct Prod {
    work: Option<Work>,
    released: i32,
    generation: i32,
    place_turn: usize,
    placements: [Placement; 2],
    purchases: [Purchase; 6],
    purchase_frame: i32,
    purchase_next: crate::commit::Cursor,
    tech_count: i32,
    sale_next: Option<(i32, crate::commit::Cursor)>,
    pub on: bool,
    role_ty: [i64; B_ROLES],
    role_cost: [i32; B_ROLES],
    role_power: [i32; B_ROLES],
    blocked_until: [i32; B_ROLES],
    harv_ty: i64,
    mcv_ty: i64,
    cands: [UnitCand; CANDS],
    cands_len: usize,
    /// ft/i-special: buildable types this module never picks itself
    /// (`Class::skip`: spies, engineers) that an operation's ask may build.
    ask_only: [i64; 4],
    ask_only_len: usize,
    /// ft/i-special item 10: a finished building of this type waits in the
    /// building (0) or defense (1) factory instead of being placed (0: none).
    pub hold: [i64; 2],
    next_types: i32,
    warm_after: Option<i64>,
    retry_think: bool,
    /// Per factory kind: type, progress, ready, queued.
    fq: [[i64; 4]; KINDS],
    cancel_after: [i32; KINDS],
    heads: [slot::Head; KINDS],
    cheap: [i64; 2],
    ready_seen: [i64; KINDS],
    place_fails: [i32; 2],
    last_place: u8,
    /// ft/j-place J-01: the last placement (type, cell), cells refused
    /// (ring of 8, not tried again), the war factory slot kept (top left,
    /// 0 none) and when it was found, exit checks.
    last_place_at: (i64, i64),
    refused_at: [(i64, i64); 8],
    refused_n: usize,
    wf_slot: i64,
    wf_slot_frame: i32,
    pub j_skipped: i32,
    pub j_exit_blocked: i32,
    pub j_primary: i32,
    j_primary_set: i64,
    pub j_exit_sold: i32,
    j_next_exit: i32,
    /// J-02: (power reserve, largest plant, defense drain); sales held by
    /// H18; reactor sales; reactor sites and their key buildings near.
    pub j_power: (i64, i64, i64),
    pub j_sell_held: i32,
    pub j_reactor_sold: i32,
    /// J-05: the wall plan (posts, the next one, exits sold when the line
    /// stands), its wall type, the frame it was made (0: none yet).
    wall_posts: [i64; 128],
    wall_n: usize,
    wall_i: usize,
    wall_exits: [i64; 16],
    wall_ne: usize,
    wall_ty: i64,
    wall_frame: i32,
    wall_done_frame: i32,
    pub j_wall_posts: i32,
    pub j_wall_sold: i32,
    /// J-05: stand-in posts for planned ones the engine would not take.
    pub j_wall_subs: i32,
    /// J-05 r3: rounds of posts put into the line's open runs.
    wall_mends: i32,
    bank: Bank,
    busy_banked_since: i32,
    income: Income,
    pub spent: i64,
    spent_vehicles: i64,
    pub money: i64,
    power_out: i64,
    power_drain: i64,
    pub ledger: ledger::Ledger,
    expand_site: i64,
    expand_since: i32,
    mcv_handle: i64,
    /// The house's yard type (last seen standing), for `Placeable`.
    yard_ty: i64,
    /// What the MCV out is for, and what the queued one will be for.
    mcv_purpose: u8,
    next_mcv: u8,
    /// Where the MCV deploys (its own cell then), 0 none yet; deploy
    /// orders and moves toward it; sites that failed.
    mcv_site: i64,
    /// The field the queued expansion MCV is for.
    next_site: i64,
    mcv_site_tries: i32,
    mcv_moves: i32,
    mcv_anchor_here: bool,
    bad_sites: [i64; 4],
    bad_at: usize,
    /// Last frame enemies worth `RAID_YARD_VALUE` stood by a yard; a yard
    /// under 75%.
    raid_frame: i32,
    yard_hurt: bool,
    last_busy: i32,
    yards: i32,
    mcv_tries: i32,
    mcv_next: i32,
    next_expand_check: i32,
    expand_probe: i32,
    /// r5-fix (budget peak 41%: the expansion check cost ~280k ops in one
    /// think): the field a paying check found, probed for a deployable
    /// footprint over the next `EXPAND_PARTS` thinks.
    expand_field: i64,
    expand_parts: i32,
    pub harv_want: i32,
    pub harv_have: i32,
    pub want: u8,
    // r5: the bank's sink, static AA, naval reach, harvester safety, asks.
    sink_bank: Bank,
    pub sinking: bool,
    aa_short_since: i32,
    air_raid_frame: i32,
    pub naval_ok: bool,
    next_naval_check: i32,
    /// ft/ops-bound: `naval_reach` in steps ahead of its think.
    naval: NavalJob,
    ore_avoid: [i32; BLOCKS],
    next_harv_check: i32,
    harvest_scan: Option<slot::HarvestScan>,
    next_asks: i32,
    pub guards: i32,
    pub guards_want: i32,
    pub harv_fled: i32,
    pub harv_steered: i32,
    /// r5-fix: each harvester's last flight (flee cooldown) and each
    /// infantry's last deploy toggle (smoke: Guardian GIs toggled 2871
    /// times; `Deployed` reads 0 until the deploy animation ends).
    fled: Recent<32>,
    toggled: Recent<32>,
    /// r5-fix: the last asks pass (`SC asks`).
    ask_log: [i32; 8],
    pub air_useful: bool,
    // r6: output a harvester (early best, now), mean one-way trip, why an
    // expansion is due, the refineries' nearest ore, harvester threats
    // (escort, AA over the refineries), the lab for the purifier, surplus.
    rate_early: i64,
    rate_ema: i64,
    pub rate_now: i64,
    pub trip: i64,
    pub ore_near: i64,
    pub expand_why: u8,
    pub expands: i32,
    ref_ore: [i64; 16],
    ref_n: usize,
    pub harv_threat_cell: i64,
    pub harv_threat_value: i64,
    pub harv_threat_frame: i32,
    harv_air_frame: i32,
    aa_site: i64,
    lab_allied: bool,
    pub lab_pays: bool,
    pub surplus: bool,
    pub surplus_frames: i32,
    pub harv_moved: i32,
    pub remote_refused: i32,
    pub harv_air_flee: i32,
    /// Profiling (`prof_log`): the optional steps this think ran (bits).
    prof: u32,
    /// prof_log: harvester_threat calls, safe_ore calls, danger maps built, expansion checks.
    prof_n: [i32; 4],
    slow_prof: u32,
    /// r6-fix: a harvester's ore waits for the slow step's danger map.
    danger_wanted: bool,
    /// r6-fix: thinks an expansion MCV was due but the vehicle factory took something else.
    pub expand_lost_ask: i32,
    pub expand_sites: i32,
    /// r6-fix: the last check found a field that pays (its site may still
    /// be probed); the check is due in the slow step.
    expand_ok: bool,
    expand_check_due: bool,
    expand_field_probes: i32,
    /// Fields given up for want of a deploy site (ring of 4).
    expand_no_site: [i64; 4],
    expand_no_site_at: usize,
    /// p0/sc-port W1b: the expansion check in parts (`ExpParts`), and the
    /// think's work moved to the next free frames (`late_*`, run with the
    /// think's frame).
    exp: ExpParts,
    late_frame: i32,
    // (published view, first unchecked unit). A new think can replace
    // generation before it reaches allocate and resets this cursor.
    late_idle: Option<(i32, usize)>,
    late_mcv: bool,
    late_yards: i32,
    late_me: i64,
    /// W1b: `best_site` read ahead (the frame before the think), for the
    /// think at `pre_frame` (0: none). Statics start all zero (no wasm data).
    pre_frame: i32,
    pre_site: (i64, i64),
    /// W1b: the MCV's site scan, one `find` page a frame (`SiteScan`);
    /// `mcv_pending`: `deploy_mcvs` waits for it (re-entered each frame).
    site_scan: SiteScan,
    pub mcv_pending: bool,
    // Stats.
    pub started: [i32; B_ROLES],
    pub units_started: [i32; KINDS],
    pub harv_started: i32,
    pub mcv_started: i32,
    pub asked_started: i32,
    pub placed: i32,
    pub place_refused: i32,
    pub cancelled: i32,
    pub sold: i32,
    pub sold_value: i64,
    pub harvest_orders: i32,
    pub deploys: i32,
    pub gi_deploys: i32,
    pub mcv_sites: i32,
    pub mcv_fallbacks: i32,
    /// ft/cap2 item 2: DeployMcv refused late (the engine's Unload gave
    /// up: footprint blocked, or the MCV may not deploy now).
    pub mcv_refused: i32,
    mcv_refused_cell: i64,
    pub yards_lost: i32,
    pub yards_new: i32,
    pub most_war_factories: i32,
    pub factories: i32,
    /// ft/e-macro: army vs other spending, held bids (`econ_e`).
    pub e: crate::econ_e::EState,
    /// ft/d-defense: the bunker the bunker operation wants built (type,
    /// anchor, bid priority, until frame; `operations::bunker`), and which
    /// bunker types are buildable (0 tank bunker, 1 battle bunker), read
    /// with the other types.
    pub post_build: (i64, i64, i32, i32),
    purchase_factory: i64,
    pub post_factory: i64,
    post_primary: i64,
    pub post_ok: [bool; 2],
    /// Thinks a defense was held back by its class cap (item 20).
    pub towers_capped: i32,
    /// A reactor type to build for a waiting crew (bunker.rs; 0: none).
    pub reactor_wanted: i64,
}

impl Prod {
    pub fn reset_primary(&mut self) {
        self.j_primary_set = 0;
        self.j_next_exit = 0;
    }

    pub fn ensure_primary(&mut self, me: House, factory: i64) -> Option<bool> {
        prod_logic::ensure_primary(&mut self.j_primary_set, factory, || {
            order(me, &Order::new(Command::TogglePrimaryFactory, 0, 0, &[Techno(factory)]))
        })
    }

    /// The type at the head of factory queue `kind` (0: none).
    pub fn queued(&self, kind: u8) -> i64 {
        self.fq[kind as usize][0]
    }
}

const CAND_EMPTY: UnitCand = UnitCand { ty: 0, cost: 0, kind: 0, roles: 0, eff: 0 };

impl Prod {
    pub const EMPTY: Self = Self {
        on: false,
        role_ty: [0; B_ROLES],
        role_cost: [0; B_ROLES],
        role_power: [0; B_ROLES],
        blocked_until: [0; B_ROLES],
        harv_ty: 0,
        mcv_ty: 0,
        cands: [CAND_EMPTY; CANDS],
        cands_len: 0,
        ask_only: [0; 4],
        ask_only_len: 0,
        hold: [0; 2],
        next_types: 0,
        warm_after: Some(0),
        retry_think: false,
        fq: [[0; 4]; KINDS],
        cancel_after: [0; KINDS],
        heads: [slot::Head::EMPTY; KINDS],
        cheap: [0; 2],
        ready_seen: [0; KINDS],
        place_fails: [0; 2],
        work: None, released: 0, generation: 0, place_turn: 0,
        placements: [Placement::EMPTY; 2],
        purchases: [Purchase { ask_id: 0, ty: 0, cost: 0, priority: 0, start: 0, head: 0 }; 6],
        purchase_frame: 0,
        purchase_next: crate::commit::Cursor { next: 6 },
        tech_count: 0,
        sale_next: None,
        last_place: 0,
        last_place_at: (0, 0),
        refused_at: [(0, 0); 8],
        refused_n: 0,
        wf_slot: 0,
        wf_slot_frame: 0,
        j_skipped: 0,
        j_exit_blocked: 0,
        j_primary: 0,
        j_primary_set: 0,
        j_exit_sold: 0,
        j_next_exit: 0,
        j_power: (0, 0, 0),
        j_sell_held: 0,
        j_reactor_sold: 0,
        wall_posts: [0; 128],
        wall_n: 0,
        wall_i: 0,
        wall_exits: [0; 16],
        wall_ne: 0,
        wall_ty: 0,
        wall_frame: 0,
        wall_done_frame: 0,
        j_wall_posts: 0,
        j_wall_sold: 0,
        j_wall_subs: 0,
        wall_mends: 0,
        bank: Bank { since: 0, banked_frames: 0, last: 0 },
        busy_banked_since: 0,
        income: Income { samples: [(0, 0); 8], len: 0 },
        spent: 0,
        spent_vehicles: 0,
        money: 0,
        power_out: 0,
        power_drain: 0,
        ledger: ledger::Ledger::EMPTY,
        expand_site: 0,
        expand_since: 0,
        mcv_handle: 0,
        yard_ty: 0,
        mcv_purpose: 0,
        next_mcv: 0,
        mcv_site: 0,
        next_site: 0,
        mcv_site_tries: 0,
        mcv_moves: 0,
        mcv_anchor_here: false,
        bad_sites: [0; 4],
        bad_at: 0,
        raid_frame: 0,
        yard_hurt: false,
        last_busy: 0,
        yards: 0,
        mcv_tries: 0,
        mcv_next: 0,
        next_expand_check: 0,
        expand_probe: 0,
        expand_field: 0,
        expand_parts: 0,
        harv_want: 0,
        harv_have: 0,
        want: 0,
        sink_bank: Bank { since: 0, banked_frames: 0, last: 0 },
        sinking: false,
        aa_short_since: 0,
        air_raid_frame: 0,
        naval_ok: false,
        next_naval_check: 0,
        naval: NavalJob::EMPTY,
        ore_avoid: [0; BLOCKS],
        next_harv_check: 0,
        harvest_scan: None,
        next_asks: 0,
        guards: 0,
        guards_want: 0,
        harv_fled: 0,
        harv_steered: 0,
        fled: Recent::EMPTY,
        toggled: Recent::EMPTY,
        ask_log: [0; 8],
        air_useful: false,
        rate_early: 0,
        rate_ema: 0,
        rate_now: 0,
        trip: 0,
        ore_near: 0,
        expand_why: 0,
        expands: 0,
        ref_ore: [0; 16],
        ref_n: 0,
        harv_threat_cell: 0,
        harv_threat_value: 0,
        harv_threat_frame: 0,
        harv_air_frame: 0,
        aa_site: 0,
        lab_allied: false,
        lab_pays: false,
        surplus: false,
        surplus_frames: 0,
        harv_moved: 0,
        remote_refused: 0,
        harv_air_flee: 0,
        prof: 0,
        prof_n: [0; 4],
        slow_prof: 0,
        danger_wanted: false,
        expand_lost_ask: 0,
        expand_sites: 0,
        expand_ok: false,
        expand_check_due: false,
        expand_field_probes: 0,
        expand_no_site: [0; 4],
        expand_no_site_at: 0,
        exp: ExpParts::EMPTY,
        late_frame: 0,
        late_idle: None,
        late_mcv: false,
        late_yards: 0,
        late_me: 0,
        pre_frame: 0,
        pre_site: (0, 0),
        site_scan: SiteScan::EMPTY,
        mcv_pending: false,
        started: [0; B_ROLES],
        units_started: [0; KINDS],
        harv_started: 0,
        mcv_started: 0,
        asked_started: 0,
        placed: 0,
        place_refused: 0,
        cancelled: 0,
        sold: 0,
        sold_value: 0,
        harvest_orders: 0,
        deploys: 0,
        gi_deploys: 0,
        mcv_sites: 0,
        mcv_fallbacks: 0,
        mcv_refused: 0,
        mcv_refused_cell: 0,
        yards_lost: 0,
        yards_new: 0,
        most_war_factories: 0,
        factories: 0,
        e: crate::econ_e::EState::EMPTY,
        post_build: (0, 0, 0, 0),
        purchase_factory: 0,
        post_factory: 0,
        post_primary: 0,
        post_ok: [false; 2],
        towers_capped: 0,
        reactor_wanted: 0,
    };

    /// A placement the engine refused (`CannotPlace`): the next try looks
    /// farther out.
    pub fn place_refused_now(&mut self) {
        self.place_refused += 1;
        // ft/j-place J-01: that cell is not tried again for that type.
        if self.last_place_at.1 != 0 {
            self.refused_at[self.refused_n % 8] = self.last_place_at;
            self.refused_n += 1;
            Line::new().text("SC place refused ty=").num(self.last_place_at.0).text(" at ").cell(self.last_place_at.1).log();
        }
        let k = usize::from(self.last_place.min(1));
        self.place_fails[k] += 1;
    }
}

/// An operation asks for `count` more of type `ty` (e.g. the squad layer:
/// V3 / Prism for the escorted push, snipers and IFVs for kiting), at
/// `priority` against the army's own bid (30 + the strategy's attack
/// share); the ask holds for 900 frames unless renewed.
#[allow(dead_code)]
pub fn ask(prod: &mut Prod, ty: i64, count: i32, priority: i32, op: u8, frame: i32) {
    prod.ledger.refresh(op, 0, 1, ty, count, priority, frame);
}

/// Suppresses unsubmitted requests, keeping accepted assignments intact;
/// returns how many live ones went.
pub fn stop_training(prod: &mut Prod, keep: impl Fn(&Ask) -> bool) -> i32 {
    prod.ledger.stop_training(keep)
}

const FACTORY_PROPS: [[Prop; 4]; KINDS] = [
    [Prop::Factory_Building_Type, Prop::Factory_Building_Progress, Prop::Factory_Building_Ready, Prop::Factory_Building_Queued],
    [Prop::Factory_Defense_Type, Prop::Factory_Defense_Progress, Prop::Factory_Defense_Ready, Prop::Factory_Defense_Queued],
    [Prop::Factory_Infantry_Type, Prop::Factory_Infantry_Progress, Prop::Factory_Infantry_Ready, Prop::Factory_Infantry_Queued],
    [Prop::Factory_Vehicle_Type, Prop::Factory_Vehicle_Progress, Prop::Factory_Vehicle_Ready, Prop::Factory_Vehicle_Queued],
    [Prop::Factory_Naval_Type, Prop::Factory_Naval_Progress, Prop::Factory_Naval_Ready, Prop::Factory_Naval_Queued],
    [Prop::Factory_Aircraft_Type, Prop::Factory_Aircraft_Progress, Prop::Factory_Aircraft_Ready, Prop::Factory_Aircraft_Queued],
];

// ------------------------------------------------------------ Think

// Warm only the class cache. Membership is always queried again at think,
// since factories and prerequisites can change between slices.
pub fn warm_types(prod: &mut Prod, me: House, frame: i32) {
    let Some(after) = prod.warm_after else { return };
    if frame + 15 < prod.next_types || vera20k_sdk::budget_left() < 390_000 {
        return;
    }
    let mut page = [0i64; slot::WARM_ROWS];
    let mut find = Find::types(TypeRef::any(NameKind::TechnoType)).seen_by(me).where_prop(Prop::Buildable, Op::Eq, 1);
    if let Ok((n, next)) = find.page(&mut page, after) {
        charge(COST_FIND_PAGE + COST_FIND_ROW * n as i64);
        for &ty in &page[..n] {
            class(ty);
        }
        prod.warm_after = (next != 0).then_some(next);
    }
}

pub fn release_think(prod: &mut Prod) {
    prod.retry_think = true;
}

pub fn retry_think(prod: &Prod) -> bool {
    prod.retry_think
}

// Scratch space is proportional to the policy's candidate and role
// limits, independent of the number of Buildable pages.
struct Buildable {
    role_ty: [i64; B_ROLES],
    role_cost: [i32; B_ROLES],
    role_power: [i32; B_ROLES],
    harv_ty: i64,
    mcv_ty: i64,
    cands: [UnitCand; CANDS],
    cands_len: usize,
    ask_only: [i64; 4],
    ask_only_len: usize,
    cheap: [i64; 2],
    post_ok: [bool; 2],
}

/// The buildable types, per role the best (power: most power per credit;
/// defenses: the strongest, by cost; other roles: the cheapest), and the
/// unit candidates.
fn refresh_types(prod: &mut Prod, me: House, world: &WorldView, split: bool) -> bool {
    let start = vera20k_sdk::budget_left();
    let mut find = Find::types(TypeRef::any(NameKind::TechnoType)).seen_by(me).where_prop(Prop::Buildable, Op::Eq, 1);
    let draft = Buildable {
        role_ty: [0; B_ROLES],
        role_cost: [0; B_ROLES],
        role_power: [0; B_ROLES],
        harv_ty: 0,
        mcv_ty: 0,
        cands: [CAND_EMPTY; CANDS],
        cands_len: 0,
        ask_only: [0; 4],
        ask_only_len: 0,
        cheap: [0; 2],
        post_ok: [false; 2],
    };
    let Some(draft) = slot::collect_types(draft, |page, after| {
        if split && start - vera20k_sdk::budget_left() >= 90_000 {
            return None;
        }
        let (n, next) = find.page(page, after).ok()?;
        charge(COST_FIND_PAGE + COST_FIND_ROW * n as i64);
        Some((n, next))
    }, |draft, raw| {
        if split && start - vera20k_sdk::budget_left() >= 90_000 {
            return None;
        }
        let c = class(raw);
        if let Some(k) = crate::operations::bunker::post_kind(raw) {
            draft.post_ok[k] = true;
        }
        if c.skip || c.cost <= 0 {
            if c.skip && c.cost > 0 && draft.ask_only_len < 4 && ask_only(raw) {
                draft.ask_only[draft.ask_only_len] = raw;
                draft.ask_only_len += 1;
            }
            return Some(());
        }
        if c.uroles & R_HARVESTER != 0 {
            draft.harv_ty = raw;
            return Some(());
        }
        if c.mcv {
            draft.mcv_ty = raw;
            return Some(());
        }
        if c.kind == K_BUILDING || c.kind == K_DEFENSE {
            let r = c.role as usize;
            if r == 0 {
                return Some(());
            }
            // ft/t3-sw: a superweapon type we have (or build) already
            // is not wanted again.
            if c.role == B_SUPER && super_owned(prod, world, raw) {
                return Some(());
            }
            if matches!((c.kind, c.role), (K_BUILDING, B_POWER) | (K_DEFENSE, B_DEFENSE)) {
                let old = draft.cheap[c.kind as usize];
                if old == 0 || c.cost < class(old).cost {
                    draft.cheap[c.kind as usize] = raw;
                }
            }
            let old = draft.role_ty[r];
            let better = old == 0
                || match c.role {
                    B_POWER => i64::from(c.power) * 1000 / i64::from(c.cost) > i64::from(draft.role_power[r]) * 1000 / i64::from(draft.role_cost[r].max(1)),
                    B_DEFENSE | B_AA_DEFENSE => c.cost > draft.role_cost[r],
                    _ => c.cost < draft.role_cost[r],
                };
            if better {
                draft.role_ty[r] = raw;
                draft.role_cost[r] = c.cost;
                draft.role_power[r] = c.power;
            }
        } else if draft.cands_len < CANDS {
            // This match's own record of the type takes over the prior.
            let eff = match world.types.rows[..world.types.len].iter().find(|row| row.ty == raw) {
                Some(row) => blended_eff(c.eff, row.kill_value, row.lost_value, row.lost),
                None => c.eff,
            };
            draft.cands[draft.cands_len] = UnitCand { ty: raw, cost: c.cost, kind: c.kind, roles: c.uroles, eff };
            draft.cands_len += 1;
        }
        Some(())
    }) else { return false };
    prod.role_ty = draft.role_ty;
    prod.role_cost = draft.role_cost;
    prod.role_power = draft.role_power;
    prod.harv_ty = draft.harv_ty;
    prod.mcv_ty = draft.mcv_ty;
    prod.cands = draft.cands;
    prod.cands_len = draft.cands_len;
    prod.ask_only = draft.ask_only;
    prod.ask_only_len = draft.ask_only_len;
    prod.cheap = draft.cheap;
    prod.post_ok = draft.post_ok;
    // r6: the Allied lab unlocks the Ore Purifier.
    let mut buf = [0u8; 32];
    prod.lab_allied = prod.role_ty[B_LAB as usize] != 0 && type_name(prod.role_ty[B_LAB as usize], &mut buf) == "GATECH";
    true
}

/// ft/t3-sw: whether a building of type `ty` stands or is in the building
/// factory.
fn super_owned(prod: &Prod, world: &WorldView, ty: i64) -> bool {
    prod.fq[K_BUILDING as usize][0] == ty || world.own_bld[..world.own_bld_len].iter().any(|b| b.ty == ty)
}

fn select_vehicle_factory(me: House, peer: i64, target: i64) -> bool {
    let Some(pair) = prod_logic::primary_sequence(peer, target) else { return false };
    order(me, &Order::new(Command::TogglePrimaryFactory, 0, 0, &pair.map(Techno)))
}

fn read_factories(prod: &mut Prod, me: House, s: usize, frame: i32, world: &WorldView) {
    prod.ledger.expire(frame);
    for k in 0..KINDS {
        let mut valid = true;
        for j in 0..4 {
            let value = get(me, FACTORY_PROPS[k][j]);
            valid &= value.is_ok();
            prod.fq[k][j] = value.unwrap_or(0);
        }
        if valid && k >= K_INFANTRY as usize {
            let factory = if k == K_VEHICLE as usize && prod.j_primary_set != 0 {
                world.own_bld[..world.own_bld_len].iter().find(|b| b.handle == prod.j_primary_set).map_or(0, |b| b.handle)
            } else { 0 };
            spend::revalidate(s, k, prod.fq[k][0]);
            let paused = spend::paused(s, k, prod.fq[k][0])
                || k == K_VEHICLE as usize && crate::operations::forward_build::held(me.0, prod.fq[k][0]);
            prod.ledger.observe(k as u8, prod.fq[k], paused, factory, frame);
        }
    }
    charge(COST_GET * 24);
    if prod.post_primary != 0 && prod.queued(K_VEHICLE) == 0 {
        // Re-read the home producer in case a factory fell during the build.
        let home = crate::operations::bunker::factory_in_zone(world, world.home_zone);
        let island = prod.post_primary;
        if !world.own_bld[..world.own_bld_len].iter().any(|b| b.handle == island)
            || home.is_none_or(|h| h == island || select_vehicle_factory(me, island, h)) {
            prod.j_primary_set = if world.own_bld[..world.own_bld_len].iter().any(|b| b.handle == island) {
                home.unwrap_or(0)
            } else { 0 };
            prod.post_primary = 0;
        }
    }
}

fn order(me: House, o: &Order) -> bool {
    charge(COST_ORDER);
    crate::exec::meter().orders += 1;
    crate::commit::send(me, o).is_ok()
}

/// The nearest enemy base (its middle), or 0.
fn enemy_base(world: &WorldView) -> i64 {
    let mut best = (i64::MAX, 0);
    for e in &world.enemies[..world.enemies_len] {
        if e.base != 0 && world.home != 0 {
            let d = dist2(e.base, world.home);
            if d < best.0 {
                best = (d, e.base);
            }
        }
    }
    best.1
}

/// The best refinery site within reach of a yard: (unserved ore value,
/// anchor cell 3 cells from the ore toward the yard).
fn best_site(world: &WorldView) -> (i64, i64) {
    let o = ore();
    let blds = &world.own_bld[..world.own_bld_len];
    // W1b: the refineries' cells once, not per block (same test).
    let mut refs = [(0i64, 0i64); 64];
    let mut nr = 0;
    for r in blds.iter().filter(|r| class(r.ty).role == B_REFINERY) {
        if nr == refs.len() {
            break;
        }
        refs[nr] = (cx(r.cell), cy(r.cell));
        nr += 1;
    }
    let many = blds.iter().filter(|r| class(r.ty).role == B_REFINERY).count() > refs.len();
    let mut best = (0i64, 0i64);
    for y in blds.iter().filter(|b| type_info(b.ty).has(F_YARD)) {
        let (bx, by) = (cx(y.cell) / OB, cy(y.cell) / OB);
        for yy in (by - 5).max(0)..=(by + 5).min(GRID as i64 - 1) {
            for xx in (bx - 5).max(0)..=(bx + 5).min(GRID as i64 - 1) {
                let b = (yy as usize) * GRID + xx as usize;
                if o.val[b] <= 0 {
                    continue;
                }
                let c = block_center(b);
                let served = if many {
                    blds.iter().any(|r| class(r.ty).role == B_REFINERY && dist2(r.cell, c) <= 8 * 8)
                } else {
                    refs[..nr].iter().any(|&(rx, ry)| block_d2(xx, yy, rx, ry) <= 8 * 8)
                };
                if served {
                    continue;
                }
                let v = ore_within(c, 7);
                if v > best.0 {
                    best = (v, toward(c, y.cell, 3));
                }
            }
        }
    }
    best
}

/// ft/j-place J-01: the 5x3 slot (and exit lane) kept for the first war
/// factory while there is none: the `Placeable` war factory cell nearest
/// 5 cells from the yard, found again every 1500 frames. `None` for the
/// war factory itself or once one stands.
fn wf_slot(prod: &mut Prod, world: &WorldView, me: House, role: u8, frame: i32) -> Option<crate::base::layout::Rect> {
    let wf = prod.role_ty[B_WARFACTORY as usize];
    let have = world.own_bld[..world.own_bld_len].iter().any(|b| class(b.ty).role == B_WARFACTORY);
    if wf == 0 || have || world.home == 0 {
        prod.wf_slot = 0;
        return None;
    }
    if prod.wf_slot == 0 || frame - prod.wf_slot_frame > 1500 {
        prod.wf_slot_frame = frame;
        let mut find = Find::cells().near(Cell(world.home), 10 * 256).of_type(TypeRef(wf)).seen_by(me).where_prop(Prop::Placeable, Op::Eq, 1);
        let mut cells = [0i64; 64];
        charge(COST_FIND_PAGE);
        let mut best = (i64::MAX, 0i64);
        if let Ok((n, _)) = find.page(&mut cells, 0) {
            charge(COST_FIND_ROW * n as i64);
            for &raw in &cells[..n] {
                let sc = (dist2(raw, world.home) - 25).abs();
                if sc < best.0 {
                    best = (sc, raw);
                }
            }
        }
        prod.wf_slot = best.1;
        if best.1 != 0 {
            Line::new().text("SC place wf_slot f=").num(i64::from(frame)).text(" at ").cell(best.1).log();
        }
    }
    if prod.wf_slot == 0 || role == B_WARFACTORY {
        return None;
    }
    let (x, y) = (cx(prod.wf_slot), cy(prod.wf_slot));
    Some(crate::base::layout::Rect { x0: x, y0: y, x1: x + 7, y1: y + 3 })
}

/// ft/j-place J-01: a war factory whose exit (x+5..x+6, row y+1) a
/// building of ours stands on: make another war factory primary
/// (`TogglePrimaryFactory`, command 24), else sell the blocker when it is
/// not a yard, factory, refinery or superweapon. Every 300 frames.
pub fn exit_check(prod: &mut Prod, world: &WorldView, me: House, frame: i32) {
    if frame < prod.j_next_exit {
        return;
    }
    prod.j_next_exit = frame + 300;
    use crate::base::layout::{Rect, foundation};
    let blds = &world.own_bld[..world.own_bld_len];
    let wfs = blds.iter().filter(|b| class(b.ty).role == B_WARFACTORY);
    let mut blocked: [(i64, i64); 8] = [(0, 0); 8];
    let mut nb = 0;
    let mut free = 0i64;
    let mut primary_present = false;
    for w in wfs {
        primary_present |= w.handle == prod.j_primary_set;
        let (fw, fh) = foundation(w.ty);
        let exit = Rect { x0: cx(w.cell) + fw, y0: cy(w.cell) + 1, x1: cx(w.cell) + fw + 1, y1: cy(w.cell) + (fh / 2).max(1) };
        let blocker = blds.iter().find(|b| {
            let (bw, bh) = foundation(b.ty);
            b.handle != w.handle && Rect::of(cx(b.cell), cy(b.cell), bw, bh).hits(&exit)
        });
        match blocker {
            Some(b) if nb < 8 => {
                blocked[nb] = (w.handle, b.handle);
                nb += 1;
            }
            Some(_) => {}
            None => free = w.handle,
        }
    }
    charge(COST_STEP * 4 * (blds.len() as i64));
    // A full buffer may have omitted a live factory. A blocked exit
    // alone also does not clear the engine's primary flag.
    if !primary_present && blds.len() < world.own_bld.len() {
        prod.j_primary_set = 0;
    }
    let mut attempted = false;
    for &(wf, b) in &blocked[..nb] {
        prod.j_exit_blocked += 1;
        let Some(bb) = blds.iter().find(|x| x.handle == b) else { continue };
        let role = class(bb.ty).role;
        let keep = type_info(bb.ty).has(F_YARD) || matches!(role, B_WARFACTORY | B_BARRACKS | B_REFINERY | B_SUPER | B_NAVAL_YARD | B_AIRFIELD);
        let what = if free != 0 {
            if attempted || prod.post_primary != 0 { continue; }
            attempted = true;
            match prod.ensure_primary(me, free) {
                None => continue,
                Some(true) => {
                    prod.j_primary += 1;
                    "primary"
                }
                Some(false) => "refused",
            }
        } else if !keep {
            if order(me, &Order::sell(&[Techno(b)])) {
                prod.j_exit_sold += 1;
                "sell"
            } else { "refused" }
        } else {
            "stuck"
        };
        Line::new().text("SC place exit_blocked f=").num(i64::from(frame)).kv("wf", wf).kv("by", b).kv("by_role", i64::from(role)).text(" do=").text(what).log();
    }
}

/// J-05 r3: rounds of posts into the line's open runs (plain default).
const WALL_MENDS: i32 = 3;

/// ft/j-place J-05: makes the wall plan once (money and a war factory),
/// and sells the exits once every post is down and the fill has run.
fn wall_step(prod: &mut Prod, world: &WorldView, me: House, wfs: i32, frame: i32) {
    if prod.wall_frame == 0 {
        if frame < 3000 || wfs == 0 || prod.money < 5000 || prod.yard_ty == 0 {
            return;
        }
        prod.wall_frame = frame;
        prod.wall_ty = crate::base::layout::wall_type(prod.yard_ty);
        // Posts 5 apart: the fill scans GuardRange=5 cells from a new post
        // (6 apart left every gap open, J-05 smoke).
        let Some(plan) = crate::base::layout::wall_plan(world, 2, crate::base::layout::WALL_STEP) else { return };
        prod.wall_posts[..64].copy_from_slice(&plan.posts);
        prod.wall_n = plan.n;
        prod.wall_i = 0;
        prod.wall_exits = plan.exits;
        prod.wall_ne = plan.ne;
        let b = plan.bx;
        Line::new()
            .text("SC place wall_plan f=")
            .num(i64::from(frame))
            .kv("x0", b.x0)
            .kv("y0", b.y0)
            .kv("x1", b.x1)
            .kv("y1", b.y1)
            .kv("posts", plan.n as i64)
            .kv("exits", plan.ne as i64)
            .kv("post_cost", i64::from(type_info(prod.wall_ty).cost))
            .log();
        return;
    }
    if prod.wall_i >= prod.wall_n && prod.wall_ne > 0 {
        if prod.wall_done_frame == 0 {
            prod.wall_done_frame = frame;
            return;
        }
        if frame - prod.wall_done_frame < 90 {
            return;
        }
        // The box (the posts' bounds) read edge by edge.
        let posts = &prod.wall_posts[..prod.wall_n];
        let bx = crate::base::layout::Rect {
            x0: posts.iter().map(|&c| cx(c)).min().unwrap_or(0),
            y0: posts.iter().map(|&c| cy(c)).min().unwrap_or(0),
            x1: posts.iter().map(|&c| cx(c)).max().unwrap_or(0),
            y1: posts.iter().map(|&c| cy(c)).max().unwrap_or(0),
        };
        // The wall overlay as a placed post reads it (ore reads another).
        charge(COST_GET * posts.len() as i64);
        let wall_ov = posts.iter().map(|&c| get(Cell(c), Prop::Overlay).unwrap_or(0)).find(|&o| o > 0).unwrap_or(-1);
        let m = crate::base::layout::edge_map(bx, wall_ov, me, prod.wall_ty);
        let (walls, holes, total) = m.counts();
        // J-05 r3: the fill skips a whole stretch when one cell of it is
        // not clear to build at that moment (engine `scan_autofill_direction`;
        // smoke: 41 of 84 box cells open). Rounds of posts in
        // the open runs (`WALL_MENDS`), then the exits are sold.
        if holes > 0 && prod.wall_mends < WALL_MENDS {
            let mut add = [0i64; 32];
            let n = m.mend_cells(&prod.wall_exits[..prod.wall_ne], &mut add);
            let n = n.min(prod.wall_posts.len() - prod.wall_n);
            if n > 0 {
                prod.wall_posts[prod.wall_n..prod.wall_n + n].copy_from_slice(&add[..n]);
                prod.wall_n += n;
                prod.wall_mends += 1;
                prod.wall_done_frame = 0;
                m.log(Line::new().text("SC place wall_mend f=").num(i64::from(frame)).kv("round", i64::from(prod.wall_mends)).kv("add", n as i64).kv("wall_cells", walls).kv("holes", holes)).log();
                return;
            }
        }
        for &c in &prod.wall_exits[..prod.wall_ne] {
            if order(me, &Order::new(Command::SellWallAtCell, c, 0, &[])) {
                prod.j_wall_sold += 1;
            }
        }
        let mut line = Line::new();
        line
            .text("SC place wall_exits_sold f=")
            .num(i64::from(frame))
            .kv("n", prod.wall_ne as i64)
            .kv("wall_cells", walls)
            .kv("holes", holes)
            .kv("box_cells", total)
            .kv("posts", i64::from(prod.j_wall_posts))
            .kv("subs", i64::from(prod.j_wall_subs))
            .kv("mends", i64::from(prod.wall_mends));
        m.log(&mut line).log();
        prod.wall_ne = 0;
    }
}

/// Places a wall post at the plan's next cell it can. A planned post the
/// engine will not take gets stand-ins on the neighbouring cells
/// (`layout::post_subs`: one each side along the edge), placed next.
fn place_wall(prod: &mut Prod, me: House, ty: i64, frame: i32, k: usize) {
    // Consume the token before any submission. Only a yield re-arms it.
    prod.placements[k].ty = 0;
    let end = slot::wall_limit(prod.wall_i);
    let takes = |c: i64| {
        charge(COST_FIND_PAGE);
        let ok = Find::cells().within(Cell(c), 1, 1).of_type(TypeRef(ty)).seen_by(me).where_prop(Prop::Placeable, Op::Eq, 1).first();
        ok != 0 && ok != NO_HANDLE
    };
    // The box: the posts' bounds (its corners are planned posts, kept in
    // the list when blocked; stand-ins lie inside).
    let corners = &prod.wall_posts[..prod.wall_n];
    let bx = crate::base::layout::Rect {
        x0: corners.iter().map(|&c| cx(c)).min().unwrap_or(0),
        y0: corners.iter().map(|&c| cy(c)).min().unwrap_or(0),
        x1: corners.iter().map(|&c| cx(c)).max().unwrap_or(0),
        y1: corners.iter().map(|&c| cy(c)).max().unwrap_or(0),
    };
    while prod.wall_i < prod.wall_n {
        if prod.wall_i >= end || !crate::commit::room(65_000) {
            // wall_i already points to the first unchecked post.
            prod.placements[k].at = frame;
            prod.placements[k].ty = ty;
            sample!("wall_yield", prod.wall_i as i32);
            return;
        }
        let c = prod.wall_posts[prod.wall_i];
        prod.wall_i += 1;
        if !takes(c) {
            // Already walled (a mend post the fill reached): nothing to do.
            charge(COST_GET * 2);
            if get(Cell(c), Prop::Overlay).unwrap_or(0) > 0 && get(Cell(c), Prop::Ore).unwrap_or(0) == 0 {
                continue;
            }
            let Some(s) = crate::base::layout::post_subs(bx, c) else { continue };
            let mut got = [0i64; 2];
            let mut ng = 0;
            for side in s.sides {
                if let Some(&a) = side.iter().find(|&&a| a != 0 && takes(a)) {
                    got[ng] = a;
                    ng += 1;
                }
            }
            if ng == 0 && s.inward != 0 && takes(s.inward) {
                got[0] = s.inward;
                ng = 1;
            }
            let ng = ng.min(prod.wall_posts.len() - prod.wall_n);
            if ng > 0 {
                let at = prod.wall_i;
                prod.wall_posts.copy_within(at..prod.wall_n, at + ng);
                prod.wall_posts[at..at + ng].copy_from_slice(&got[..ng]);
                prod.wall_n += ng;
            }
            prod.j_wall_subs += ng as i32;
            let mut dbg = [c, 0, 0, 0, 0];
            dbg[1..3].copy_from_slice(&s.sides[0]);
            dbg[3..5].copy_from_slice(&s.sides[1]);
            crate::base::layout::cells_debug("wall_sub", &dbg);
            Line::new().text("SC place wall_sub f=").num(i64::from(frame)).text(" at ").cell(c).kv("subs", ng as i64).text(" a=").cell(got[0]).text(" b=").cell(got[1]).log();
            continue;
        }
        prod.last_place_at = (ty, c);
        if order(me, &Order::place_ready_building(TypeRef(ty), Cell(c))) {
            prod.placed += 1;
            prod.j_wall_posts += 1;
            Line::new().text("SC place wall_post f=").num(i64::from(frame)).text(" at ").cell(c).kv("i", prod.wall_i as i64).kv("of", prod.wall_n as i64).log();
        }
        return;
    }
    // No post left: give the wall back.
    let _ = order(me, &Order::cancel_production(TypeRef(ty)));
}

/// Schedule placement of the finished building of factory `kind` (0 building, 1 defense).
fn request_place(prod: &mut Prod, world: &WorldView, me: House, kind: u8, frame: i32) {
    if !crate::breaker::active() {
        place(prod, world, me, kind, frame);
        return;
    }
    let k = kind as usize;
    let ty = prod.fq[k][0];
    if prod.placements[k].ty != ty || frame - prod.placements[k].at >= 15 {
        if prod.placements[k].ty != 0 {
            sample!("place_reset", frame - prod.placements[k].at);
        }
        prod.placements[k] = Placement { ty, at: frame, ..Placement::EMPTY };
    }
}

fn place(prod: &mut Prod, world: &WorldView, me: House, kind: u8, frame: i32) {
    let ty = prod.fq[kind as usize][0];
    if ty == 0 {
        return;
    }
    let c = class(ty);
    let k = usize::from(kind);
    // Clear the request before any early exit. A suspended search owns
    // its anchor and cursor until it resumes or is invalidated.
    if prod.placements[k].anchor == 0 {
        prod.placements[k].ty = 0;
    }
    if ty == prod.wall_ty && prod.wall_ty != 0 {
        measured!("wall", place_wall(prod, me, ty, frame, k));
        return;
    }
    if prod.place_fails[k] > 8 {
        // No room found: take the money back and wait.
        if order(me, &Order::cancel_production(TypeRef(ty))) {
            prod.cancelled += 1;
        }
        prod.blocked_until[c.role as usize] = frame + 3000;
        prod.place_fails[k] = 0;
        return;
    }
    let base = enemy_base(world);
    let post = prod.post_build;
    // ft/j-place J-07: an unguarded reactor gets the next defense.
    let guard = if c.role == B_DEFENSE { crate::base::sites::reactor_guard(world, base, frame) } else { None };
    let anchor = match c.role {
        // ft/d-defense: a bunker where the bunker operation wants it.
        _ if ty == post.0 && post.1 != 0 => post.1,
        B_DEFENSE if guard.is_some() => guard.unwrap_or(0),
        B_REFINERY => {
            let (v, at) = best_site(world);
            if v > 0 { at } else { world.home }
        }
        B_DEFENSE if base != 0 => toward(world.home, base, (world.home_radius * 2 / 3).clamp(5, 10)),
        // r6: over the refinery whose harvesters aircraft chased.
        B_AA_DEFENSE if prod.aa_site != 0 && frame - prod.harv_air_frame < 3600 => prod.aa_site,
        // ft/y-aa Y-02: toward the incoming air, beside a key building.
        B_AA_DEFENSE if crate::operations::air_defense::tower_anchor(me.0) != 0 => crate::operations::air_defense::tower_anchor(me.0),
        B_AA_DEFENSE if base != 0 => toward(world.home, base, 3),
        // ft/j-place J-06: the naval yard by the water the shore step found.
        B_NAVAL_YARD if crate::base::shore::anchor(world.me) != 0 => crate::base::shore::anchor(world.me),
        // ft/t3-sw: superweapons on the far side of the base; ft/j-place
        // J-02: the nuclear reactor too (DESIGN §6-47: behind, 10 cells
        // from the key buildings).
        _ if (c.role == B_SUPER || crate::base::layout::is_tech(ty, c.role)) && base != 0 && world.home != 0 => {
            let (dx, dy) = (cx(world.home) - cx(base), cy(world.home) - cy(base));
            let d = (dx * dx + dy * dy).isqrt().max(1);
            crate::util::cell_at(cx(world.home) + dx * 4 / d, cy(world.home) + dy * 4 / d)
        }
        // J-07: round the base's planned centre (its key buildings).
        _ => crate::base::sites::center(world),
    };
    if anchor == 0 {
        return;
    }
    let radius = (8 + 3 * prod.place_fails[k]).min(26);
    // ft/j-place J-01: exits, docks and the war factory's slot kept clear.
    let slot = wf_slot(prod, world, me, c.role, frame);
    let keep = crate::base::layout::keep_of(world, slot);
    let relaxed = prod.place_fails[k] >= 4;
    let reactor = crate::base::layout::is_reactor(ty);
    let tech = crate::base::layout::is_tech(ty, c.role);
    // J-04: once an enemy superweapon is seen, key buildings keep more than
    // its blast apart (not when placement keeps failing).
    let sw_gap = if crate::base::layout::is_key(ty, c.role) && !relaxed { crate::base::layout::enemy_sw_reach(world) } else { 0 };
    let mut job = core::mem::replace(&mut prod.placements[k], Placement::EMPTY);
    if job.ty != ty || job.anchor == 0 {
        job = Placement { ty, at: frame, anchor, ..Placement::EMPTY };
        job.more = true;
    }
    if job.more {
        let radius = if reactor { radius.max(14) } else { radius };
        let mut find = Find::cells().near(Cell(job.anchor), radius * 256)
            .of_type(TypeRef(ty)).seen_by(me).where_prop(Prop::Placeable, Op::Eq, 1);
        let page_start = vera20k_sdk::budget_left();
        while job.pages < 4 {
            if crate::breaker::active() && page_start - vera20k_sdk::budget_left() >= 60_000 {
                prod.placements[k] = job;
                return;
            }
            if !gate!("page", crate::commit::room(235_000)) {
                prod.placements[k] = job;
                return;
            }
            let Ok((n, next)) = measured!("page", find.page(&mut job.cells[job.len..job.len + 64], job.after)) else { break };
            job.pages += 1;
            job.len += n;
            charge(COST_FIND_PAGE + COST_FIND_ROW * n as i64);
            if next == 0 { break; }
            job.after = next;
        }
        job.more = false;
    }
    let anchor = job.anchor;
    let spread = matches!(c.role, B_DEFENSE | B_AA_DEFENSE | B_REFINERY) || ty == post.0;
    let o = ore();
    let mut top = job.top;
    let mut best = job.best;
    while job.cursor.next < job.len {
        if !job.cursor.take(crate::commit::room(185_000)) {
            job.top = top;
            job.best = best;
            prod.placements[k] = job;
            return;
        }
        let raw = job.cells[job.cursor.next - 1];
        if !crate::base::layout::site_ok(&keep, ty, c.role, raw, c.role == B_WARFACTORY, relaxed) || prod.refused_at.iter().any(|&r| r == (ty, raw)) {
            prod.j_skipped += 1;
            continue;
        }
        // J-07: sites lost twice kept off, lost once rebuilt, factories
        // off where we keep losing; naval yards on the open sea.
        let Some(lost_cost) = crate::base::sites::site_cost(world.me, raw, ty, c.role) else {
            job.lost_skips += 1;
            continue;
        };
        if c.role == B_NAVAL_YARD && !crate::base::sites::open_sea_ok(world, raw, ty, frame) {
            continue;
        }
        // J-04: within the blast of another key building costs (the
        // build area keeps buildings near each other, J-04 smoke: a
        // hard 10-cell gap left no cell at all).
        let gap_cost = if sw_gap > 0 {
            let g = crate::base::layout::key_gap(&keep, ty, raw);
            if g <= sw_gap {
                job.gap_skips += 1;
            }
            (sw_gap + 1 - g).max(0) * 30
        } else {
            0
        };
        let d2 = dist2(raw, anchor);
        // Others keep about 4 cells from the yard (room to pass) and
        // off the ore.
        let mut score = if spread { d2 } else { (d2 - 16).abs() };
        if reactor {
            // Each key building within 10 cells weighs as 10 cells off.
            score = d2 + 100 * crate::base::layout::keys_near(world, raw, 10);
        }
        score += gap_cost + lost_cost;
        let (bx, by) = (cx(raw) / OB, cy(raw) / OB);
        if c.role != B_REFINERY && bx < GRID as i64 && by < GRID as i64 && o.val[(by as usize) * GRID + bx as usize] > 0 {
            score += 200;
        }
        if tech {
            // J-03: the 8 nearest go on to the danger check.
            let mut at = top.len();
            while at > 0 && score < top[at - 1].0 {
                at -= 1;
            }
            if at < top.len() {
                top.copy_within(at..7, at + 1);
                top[at] = (score, raw);
            }
        }
        if score < best.0 {
            best = (score, raw);
        }
    }
    if tech && !crate::commit::room(195_000) {
        job.top = top;
        job.best = best;
        prod.placements[k] = job;
        return;
    }
    if tech && best.1 != 0 {
        // ft/j-place J-03 (DESIGN §6-50): away from the approach and the
        // shore, behind our defenses; the features logged per candidate.
        let mut pick = (i64::MAX, 0i64, (0i64, 0i64, 0i64, false));
        for &(sc, raw) in top.iter().filter(|t| t.1 != 0) {
            let f = crate::base::layout::tech_penalty(world, raw, base);
            let total = sc + f.0;
            Line::new().text("SC place tech_cand f=").num(i64::from(frame)).kv("ty", ty).text(" at ").cell(raw).kv("base", sc).kv("toward", f.1).kv("water", f.2).kv("covered", i64::from(f.3)).kv("total", total).log();
            if total < pick.0 {
                pick = (total, raw, f);
            }
        }
        if pick.1 != 0 {
            best = (pick.0, pick.1);
            Line::new().text("SC place tech f=").num(i64::from(frame)).kv("ty", ty).text(" at ").cell(pick.1).kv("toward", pick.2.1).kv("water", pick.2.2).kv("covered", i64::from(pick.2.3)).log();
        }
    }
    if best.1 == 0 {
        prod.place_fails[k] += 1;
        return;
    }
    prod.last_place = kind;
    prod.last_place_at = (ty, best.1);
    crate::base::sites::note_pick(world.me, best.1, ty, c.role, job.lost_skips, frame);
    if sw_gap > 0 {
        Line::new().text("SC place spread f=").num(i64::from(frame)).kv("ty", ty).text(" at ").cell(best.1).kv("gap", crate::base::layout::key_gap(&keep, ty, best.1)).kv("reach", sw_gap).kv("within", job.gap_skips).log();
    }
    if reactor {
        Line::new().text("SC place reactor f=").num(i64::from(frame)).text(" at ").cell(best.1).kv("keys10", crate::base::layout::keys_near(world, best.1, 10)).kv("from_home", crate::util::dist(best.1, world.home)).log();
    }
    if order(me, &Order::place_ready_building(TypeRef(ty), Cell(best.1))) {
        prod.placed += 1;
    }
}

/// ft/d-defense item 20 (user 12-19 to VERA, `PQ/r1219/tower-cap`; for the
/// new AI by default, FASTTRACK §9b item 3): defense classes and their
/// small hard caps, VERA WIP 066a5c53eb's constants: anti-air
/// clamp(ceil(air threat / 1500), 1, 4); costly powered towers (cost
/// >= 1500, power drawn: Prism, Tesla, Psychic tower, Grand Cannon)
/// clamp(ceil(raid / 5000), 2, 3) (at least 2: the key Tesla coils, user
/// 12-19); the rest clamp(ceil(raid / 3000), 2, 4).
/// Walls, gates and bunkers are not defenses here (never capped).
const KEY_COILS: usize = 2;
static mut TESLA_TY: i64 = -1;

fn tesla_ty() -> i64 {
    // SAFETY: single-threaded module.
    unsafe {
        if TESLA_TY < 0 {
            TESLA_TY = TypeRef::techno_type("TESLA").map_or(0, |t| t.0);
        }
        TESLA_TY
    }
}

fn tower_class(ty: i64) -> u8 {
    let c = class(ty);
    if type_info(ty).hits & HIT_AIR != 0 {
        0
    } else if c.cost >= 1500 && c.power < 0 {
        1
    } else {
        2
    }
}

fn tower_capped(ty: i64, queued: i64, world: &WorldView, air: i64, raid: i64) -> bool {
    if ty == 0 {
        return false;
    }
    charge(COST_STEP * world.own_bld_len as i64);
    tower_full(ty, queued, world, air, raid)
}

/// `tower_capped` without the meter (M2 S0 item 4: the other defence
/// class's candidate; its types are classed already).
fn tower_full(ty: i64, queued: i64, world: &WorldView, air: i64, raid: i64) -> bool {
    if ty == 0 {
        return false;
    }
    let k = tower_class(ty);
    let ceil = |v: i64, per: i64| (v.max(0) + per - 1) / per;
    let cap = match k {
        0 => ceil(air, 1500).clamp(1, 4),
        // At least 2: room for the key Tesla coils (user 12-19).
        1 => ceil(raid, 5000).clamp(KEY_COILS as i64, 3),
        _ => ceil(raid, 3000).clamp(2, 4),
    };
    let is_def = |t: i64| matches!(class(t).role, B_DEFENSE | B_AA_DEFENSE) && tower_class(t) == k;
    let have = world.own_bld[..world.own_bld_len].iter().filter(|b| is_def(b.ty)).count() as i64 + i64::from(queued != 0 && is_def(queued));
    have >= cap
}

/// Item 20's status line: thinks a defense was held back by its cap.
pub fn towers_status(prod: &Prod, s: usize, frame: i32) {
    if prod.towers_capped > 0 {
        Line::new().text("SC towers f=").num(i64::from(frame)).kv("seat", s as i64).kv("capped", i64::from(prod.towers_capped)).log();
    }
}

/// `split` (p0/sc-port W1c, `lib.rs` `split_schedule`): the idle
/// harvesters and the MCVs wait for `think_late` (W1b); otherwise they run
/// here, the MCV's site scan whole, as before W1b.
#[allow(clippy::too_many_arguments)]
pub fn think(prod: &mut Prod, world: &WorldView, strat: &Strategy, exec: &mut Exec, me: House, s: usize, frame: i32, split: bool) {
    if prod.work.take().is_some() {
        sample!("expired_prod", frame - prod.released);
    }
    if prod.sale_next.is_some() || prod.purchase_next.next < 6 {
        sample!("backlog", -2);
        return;
    }
    #[cfg(all(feature = "sched_trace", not(feature = "play")))]
    let stage_left = vera20k_sdk::budget_left();
    let p = p();
    // W1b: the think's `exec` work moved to `think_late`.
    prod.prof = 0;
    prod.prof_n = [0; 4];
    let due = frame >= prod.next_types;
    let ready = !due || refresh_types(prod, me, world, split);
    if !slot::claim_think(&mut prod.retry_think, ready) {
        return;
    }
    if due {
        prod.prof |= 1 << 1;
        prod.next_types = frame + 150;
        prod.warm_after = Some(0);
    }
    prod.money = get(me, Prop::Money).unwrap_or(0);
    let sink_frames = prod.sink_bank.step(prod.money, i64::from(p.sink_credits), frame);
    prod.power_out = get(me, Prop::PowerOutput).unwrap_or(0);
    prod.power_drain = get(me, Prop::PowerDrain).unwrap_or(0);
    charge(COST_GET * 3);
    read_factories(prod, me, s, frame, world);
    for (h, f) in prod.heads.iter_mut().zip(&prod.fq) {
        h.observe(f[0]);
    }
    // ft/cap2 item 3: a yard repair the money will not pay holds the rest.
    spend::step(prod, me, s, frame);
    sample!("refresh", stage_left - vera20k_sdk::budget_left());
    #[cfg(all(feature = "sched_trace", not(feature = "play")))]
    let stage_left = vera20k_sdk::budget_left();
    prof!("pt.read");

    // Finished units out (when still waiting a think later), buildings placed.
    for k in [K_INFANTRY, K_VEHICLE, K_NAVAL, K_AIRCRAFT] {
        if slot::take_ready(&mut prod.ready_seen[k as usize], prod.fq[k as usize]) {
            let _ = order(me, &Order::take_product(i64::from(k)));
        }
    }
    for kind in [K_BUILDING, K_DEFENSE] {
        if prod.heads[kind as usize].reserve { continue; }
        if prod.fq[kind as usize][2] != 0 && prod.hold[kind as usize] != 0 && prod.fq[kind as usize][0] == prod.hold[kind as usize] {
            // ft/i-special: held for a forward placement.
            continue;
        }
        if prod.fq[kind as usize][2] != 0 {
            prod.prof |= 1 << 0;
            request_place(prod, world, me, kind, frame);
        } else if prod.fq[kind as usize][0] == 0 {
            prod.place_fails[kind as usize] = 0;
        }
    }

    prof!("pt.place");
    sample!("ready", stage_left - vera20k_sdk::budget_left());
    prod.released = frame;
    prod.generation = world.frame;
    prod.work = Some(Work::Mix(sink_frames));
    // The unsplit schedule still completes synchronously.
    while prod.work.is_some() {
        advance(prod, world, strat, exec, me, s, frame, split);
        if split { break; }
    }
}

pub fn late_pending(prod: &Prod) -> bool {
    prod.late_idle.is_some() || prod.late_mcv
}

#[cfg(not(feature = "play"))]
pub fn log_pending(prod: &Prod, s: usize) -> bool {
    prod.purchase_next.next == 6 && prod_log::pending(s)
}

pub fn pending(prod: &Prod) -> bool {
    prod.work.is_some()
}

pub fn advance(prod: &mut Prod, world: &WorldView, strat: &Strategy, exec: &mut Exec, me: House, s: usize, now: i32, split: bool) {
    let frame = prod.released;
    if !slot::current(prod.generation, world.frame, frame, now) {
        sample!("expired_prod", now - frame);
        prod.work = None;
        return;
    }
    let Some(work) = prod.work.as_ref() else { return };
    let ok = match work {
        Work::Mix(_) => gate!("mix", crate::breaker::admit(100_000)),
        Work::Site(_) => gate!("site", crate::breaker::admit(180_000)),
        Work::Plan(..) => gate!("base", crate::breaker::admit(210_000)),
        Work::Allocate(..) => gate!("queues", crate::commit::room(220_000)),
    };
    match slot::claim(&mut prod.work, ok) {
        Some(Work::Mix(sink)) => census(prod, world, frame, sink),
        Some(Work::Site(data)) => survey(prod, world, frame, split, data),
        Some(Work::Plan(data, site)) => plan(prod, world, strat, me, frame, data, site),
        Some(Work::Allocate(input, bi, income, yards, harvesters, raid)) => {
            allocate(prod, world, exec, me, s, now, split, input, bi, income, yards, harvesters, raid);
            sample!("prod_age", now - frame);
        }
        None => {}
    }
}

fn census(prod: &mut Prod, world: &WorldView, frame: i32, sink_frames: i32) {
    let p = p();
    #[cfg(all(feature = "sched_trace", not(feature = "play")))]
    let stage_left = vera20k_sdk::budget_left();
    // The base as it stands (with what the building factories hold).
    let mut have = [0i32; B_ROLES];
    let mut yards = 0;
    let mut defense_value = 0i64;
    let mut aa_defense = 0i64;
    for b in &world.own_bld[..world.own_bld_len] {
        let c = class(b.ty);
        have[c.role as usize] += 1;
        if type_info(b.ty).has(F_YARD) {
            yards += 1;
        }
        if c.role == B_DEFENSE || c.role == B_AA_DEFENSE {
            defense_value += i64::from(c.cost);
        }
        if c.role == B_AA_DEFENSE || (c.role == B_DEFENSE && type_info(b.ty).hits & HIT_AIR != 0) {
            aa_defense += i64::from(c.cost);
        }
    }
    for kind in [K_BUILDING, K_DEFENSE] {
        let ty = prod.fq[kind as usize][0];
        if ty != 0 && !prod.heads[kind as usize].reserve {
            have[class(ty).role as usize] += 1;
        }
    }
    prod.most_war_factories = prod.most_war_factories.max(have[B_WARFACTORY as usize]);
    if yards < prod.yards {
        prod.yards_lost += prod.yards - yards;
    } else if yards > prod.yards && frame > 900 {
        prod.yards_new += yards - prod.yards;
    }
    prod.yards = yards;
    prod.yard_hurt = false;
    for b in world.own_bld[..world.own_bld_len].iter().filter(|b| type_info(b.ty).has(F_YARD)) {
        prod.yard_ty = b.ty;
        prod.yard_hurt |= b.hp < 75;
        let (u, d) = world.enemy_value_near(b.cell, 10, 100);
        if u + d >= RAID_YARD_VALUE {
            prod.raid_frame = frame;
        }
    }
    prod.factories = have[B_WARFACTORY as usize] + have[B_BARRACKS as usize];

    // What the army stands against.
    let home_r = world.home_radius + 6;
    let mut mix = MixIn {
        aa_cover_pct: i64::from(p.aa_cover_pct),
        anti_inf_pct: i64::from(p.anti_inf_pct),
        inf_share_pct: i64::from(p.inf_share_pct),
        own_aa: aa_defense,
        ..MixIn::default()
    };
    for u in world.enemy_units() {
        if !u.armed {
            continue;
        }
        let v = i64::from(u.value);
        if u.air {
            mix.en_air += v;
            if world.home != 0 {
                // r6 Kirov defense: home AA at least the air that can reach.
                let d = dist2(u.cell, world.home).isqrt();
                mix.air_reach += v * crate::logic::reach_weight_pct(d, i64::from(p.reach_near), i64::from(p.reach_far), true) / 100;
            }
            if world.home != 0 && dist2(u.cell, world.home) <= home_r * home_r {
                prod.air_raid_frame = frame.max(1);
            }
        } else if u.category == Category::Infantry as i8 {
            mix.en_inf += v;
        } else {
            mix.en_veh += v;
        }
    }
    let mut harvesters = 0;
    let (mut guards, mut docked) = (0, 0);
    for u in world.own_units() {
        if type_info(u.ty).has(F_HARVESTER) {
            harvesters += 1;
        }
        let uc = class(u.ty);
        guards += i32::from(uc.guard);
        docked += i32::from(uc.docked);
        if u.support {
            continue;
        }
        let v = i64::from(u.value);
        mix.own_army += v;
        if u.category == Category::Infantry as i8 {
            mix.own_inf += v;
        }
        if u.hits & HIT_AIR != 0 {
            mix.own_aa += v;
        }
        let r = class(u.ty).uroles;
        if r & R_ANTI_INF != 0 {
            mix.own_anti_inf += v;
        } else if r & R_TANK != 0 {
            // Tanks crush and shoot infantry too, at half weight.
            mix.own_anti_inf += v / 2;
        }
    }

    prof!("pt.mix");
    sample!("mix", stage_left - vera20k_sdk::budget_left());
    prod.work = Some(Work::Site(Census {
        have, yards, defense_value, aa_defense, guards, docked, harvesters, sink_frames, mix,
    }));
}

fn survey(prod: &mut Prod, world: &WorldView, frame: i32, split: bool, mut data: Census) {
    let p = p();
    let Census { harvesters, guards, sink_frames, .. } = data;
    let mix = &mut data.mix;
    #[cfg(all(feature = "sched_trace", not(feature = "play")))]
    let stage_left = vera20k_sdk::budget_left();
    // Ore and harvesters.
    let refineries: [i64; 16] = {
        let mut r = [0i64; 16];
        let mut n = 0;
        for b in &world.own_bld[..world.own_bld_len] {
            if class(b.ty).role == B_REFINERY && n < 16 {
                r[n] = b.cell;
                n += 1;
            }
        }
        r
    };
    // r6 (econ audit #5): a mined-out refinery keeps its harvesters on far
    // ore only while no other refinery's own field has ore.
    let mut nears = [0i64; 16];
    let n_ref = refineries.iter().take_while(|&&c| c != 0).count();
    for i in 0..n_ref {
        nears[i] = ore_within(refineries[i], 12);
    }
    let fields = nears[..n_ref].iter().filter(|&&v| v > 500).count();
    let with_ore = (0..n_ref)
        .filter(|&i| {
            let near = nears[i];
            let elsewhere = fields > usize::from(near > 500);
            let far = if near > 500 || elsewhere { 0 } else { ore_within(refineries[i], i64::from(p.harv_far)) };
            econ::refinery_has_ore(near, far, i64::from(p.harv_far_ore), elsewhere)
        })
        .count() as i32;
    let ore_near: i64 = refineries.iter().filter(|&&c| c != 0).map(|&c| ore_within(c, 15)).sum();
    prod.ore_near = ore_near;
    if frame % 150 < p.think_frames.max(6) {
        prod.ref_n = 0;
        for i in 0..n_ref {
            if nears[i] > 500 && prod.ref_n < prod.ref_ore.len() {
                let b = nearest_ore(refineries[i], 12);
                if b != 0 {
                    prod.ref_ore[prod.ref_n] = b;
                    prod.ref_n += 1;
                }
            }
        }
        // Mean one-way trip of the harvesters at work (harvesting, still).
        let (mut sum, mut n) = (0i64, 0i64);
        for u in world.own_units().iter().filter(|u| type_info(u.ty).has(F_HARVESTER) && u.mission == 10 && !u.moving) {
            if let Some(d) = refineries[..n_ref].iter().map(|&r| dist2(r, u.cell)).min() {
                sum += d.isqrt();
                n += 1;
            }
        }
        prod.trip = if n > 0 { sum / n } else { 0 };
        charge(COST_STEP * (49 * n_ref as i64 + world.own_len as i64));
    }
    prod.sinking = econ::sinking(sink_frames, prod.money, p.bank_frames, i64::from(p.sink_credits));
    mix.sink = prod.sinking;
    // r6 opening-cash policy: surplus early money buys investments with
    // payback first (an expansion, a harvester for each rich field).
    prod.surplus = prod.sinking && frame < p.early_frames;
    if prod.surplus {
        prod.surplus_frames += p.think_frames.max(6);
    }
    let rich = if prod.surplus { nears[..n_ref].iter().filter(|&&v| v >= i64::from(p.rich_field)).count() as i32 } else { 0 };
    // (r5-fix: no extra harvester for the bank: banked money needs no more income.)
    prod.harv_want = harvesters_wanted(with_ore, p.harvesters_each, rich);
    prod.guards = guards;
    let has_guard = prod.cands[..prod.cands_len].iter().any(|c| class(c.ty).guard);
    prod.guards_want = econ::home_guards_wanted(world.base_value, mix.en_air, i64::from(p.guard_per_base), p.guards_most, has_guard);
    let naval_ready = prod.naval.think == frame && prod.naval.home == world.home && prod.naval.stage == 3;
    if frame >= prod.next_naval_check && (!split || naval_ready || prod.role_ty[B_NAVAL_YARD as usize] == 0) {
        prod.next_naval_check = frame + 3000;
        prod.prof |= 1 << 7;
        prod.naval_ok = prod.role_ty[B_NAVAL_YARD as usize] != 0 && naval_finish(&mut prod.naval, world, frame) != 0;
    }
    prod.harv_have = harvesters;
    prof!("pt.ore");
    let site_due = frame % 150 < p.think_frames.max(6) || prod.want == B_REFINERY;
    prod.prof |= u32::from(site_due) << 2;
    // W1b: read ahead on the frame before (`pre_think`) when it could be.
    let (site_value, _) = if !site_due {
        (0, 0)
    } else if prod.pre_frame == frame {
        prod.pre_site
    } else if split {
        (0, 0)
    } else {
        best_site(world)
    };
    prod.pre_frame = 0;
    prof!("pt.site");
    sample!("site", stage_left - vera20k_sdk::budget_left());
    prod.work = Some(Work::Plan(data, site_value));
}

fn plan(prod: &mut Prod, world: &WorldView, strat: &Strategy, me: House, frame: i32, data: Census, site_value: i64) {
    let Census { have, yards, defense_value, aa_defense, guards, docked, harvesters, sink_frames, mix } = data;
    let p = p();
    let ore_near = prod.ore_near;
    #[cfg(all(feature = "sched_trace", not(feature = "play")))]
    let stage_left = vera20k_sdk::budget_left();

    // Banked money while the war factories are busy (production-bound).
    let banked = prod.bank.step(prod.money, i64::from(p.bank_credits), frame);
    // (`Queued` does not count the one in production: r4 smoke never saw
    // the factory busy and built no second war factory with 13000 banked.)
    let busy = prod.fq[K_VEHICLE as usize][3] > 0 || prod.fq[K_VEHICLE as usize][0] != 0;
    // Busy with a gap of a think or two between units still counts (a tank
    // takes about as long as `bank_frames`: r4 smoke 3 never saw 600
    // continuous busy frames with 12000 banked).
    if busy {
        prod.last_busy = frame;
    }
    if banked > 0 && frame - prod.last_busy <= 90 {
        if prod.busy_banked_since == 0 {
            prod.busy_banked_since = frame.max(1);
        }
    } else {
        prod.busy_banked_since = 0;
    }
    if frame % 450 < p.think_frames.max(6) {
        prod.income.note(frame, prod.money + prod.spent);
    }
    let income = prod.income.per_minute();
    // r6: output a harvester; the early best of its smoothed value.
    prod.rate_now = econ::output_per_harvester(income, harvesters);
    if prod.rate_now > 0 && frame % 450 < p.think_frames.max(6) {
        prod.rate_ema = if prod.rate_ema == 0 { prod.rate_now } else { (3 * prod.rate_ema + prod.rate_now) / 4 };
        if frame >= p.expand_rate_from && frame <= p.expand_rate_until && harvesters >= 2 {
            prod.rate_early = prod.rate_early.max(prod.rate_ema);
        }
    }
    let power_short = prod.power_out - prod.power_drain < 100;
    let enemy_army: i64 = world.enemies[..world.enemies_len].iter().map(|e| e.army_value).max().unwrap_or(0);

    // The base's next building (defenses go through their own factory).
    let mut can = [false; B_ROLES];
    for r in 1..B_ROLES {
        can[r] = prod.role_ty[r] != 0 && frame >= prod.blocked_until[r];
    }
    let mut base_can = can;
    base_can[B_DEFENSE as usize] = false;
    base_can[B_AA_DEFENSE as usize] = false;
    let mut bi = BaseIn {
        frame,
        money: prod.money,
        have,
        can: base_can,
        power_out: prod.power_out,
        power_drain: prod.power_drain,
        next_drain: 0,
        best_site: site_value,
        banked_busy: if prod.busy_banked_since > 0 { frame - prod.busy_banked_since } else { 0 },
        defense_value,
        defense_want: 0,
        needs_aa_defense: false,
        purifier_pays: prod.role_ty[B_PURIFIER as usize] != 0
            && purifier_pays(income, i64::from(prod.role_cost[B_PURIFIER as usize]), power_short, ore_near),
        plant_pays: prod.role_ty[B_PLANT as usize] != 0
            && plant_pays(income, if prod.spent > 0 { prod.spent_vehicles * 100 / prod.spent } else { 0 }, i64::from(prod.role_cost[B_PLANT as usize]), power_short),
        sinking: sink_frames,
        inf_busy: prod.fq[K_INFANTRY as usize][0] != 0,
        eff: kind_eff(prod),
        naval_asked: prod.ledger.asks().iter().any(|a| a.count > 0 && a.until > frame && class(a.ty).kind == K_NAVAL),
        air_planned: docked + prod.ledger.asks().iter().filter(|a| a.until > frame && class(a.ty).docked).map(|a| a.count.max(0)).sum::<i32>(),
        air_docked: docked,
        lab_pays: false,
        super_cost: match prod.role_ty[B_SUPER as usize] {
            0 => 0,
            ty if super_owned(prod, world, ty) => 0,
            _ => i64::from(prod.role_cost[B_SUPER as usize]),
        },
    };
    prod.lab_pays = prod.lab_allied
        && have[B_PURIFIER as usize] == 0
        && econ::lab_purifier_pays(income, i64::from(prod.role_cost[B_LAB as usize]), purifier_cost(), power_short, ore_near, i64::from(p.lab_payback_min));
    bi.lab_pays = prod.lab_pays;
    prod.j_power = crate::base::layout::power_reserve(world, i64::from(p.power_reserve));
    let rules = BaseRules {
        sink_credits: i64::from(p.sink_credits),
        barracks_most: p.barracks_most,
        airfields_most: p.airfields_most,
        pads_each: 4,
        opening_order: p.opening_order,
        // ft/j-place J-02: lose the largest plant, a quarter of the
        // defenses' drain.
        power_reserve: prod.j_power.0,
        refinery_every: p.refinery_every,
        refineries_timed: p.refineries_timed,
        refineries_most: p.refineries_most,
        field_min_value: i64::from(p.field_min_value),
        war_factories_most: p.war_factories_most,
        bank_frames: p.bank_frames,
        lab_frame: p.lab_frame,
        lab_credits: i64::from(p.lab_credits),
        defense_frame: p.defense_frame,
    };
    let first = next_building(&bi, &rules);
    if first != B_NONE && first != B_POWER {
        bi.next_drain = -i64::from(prod.role_power[first as usize]).min(0);
    }
    prod.e.turtle = strat.turtle;
    // ft/e-macro: turtling, the lab and a few key defenses pass the
    // spending governor (inbox 10: tech up to the main units, 1-2 Tesla
    // coils).
    let e_turtle_def = strat.turtle && defense_value < i64::from(p.turtle_def_most);
    let mut want = next_building(&bi, &rules);
    // ft/e-macro (weakness 2): a building the spending governor holds
    // (`econ_e::held`) gives way to the next one the base wants (p1 smoke:
    // a held naval yard kept the building factory idle 4,000 frames, no
    // refinery came).
    if frame >= p.defense_frame {
        let radar = have[B_RADAR as usize] + have[B_AIRFIELD as usize];
        for _ in 0..4 {
            if want == B_NONE || (strat.turtle && want == B_LAB) || !crate::econ_e::held(&prod.e, K_BUILDING, want, radar, strat.level >= strategy::THREATENED, i64::from(p.other_vs_army_pct), i64::from(p.other_allow)) {
                break;
            }
            bi.can[want as usize] = false;
            want = next_building(&bi, &rules);
        }
    }
    // ft/e-macro (weakness 2): a second (third) war factory once the
    // income keeps it busy (r6 added one only for money banked with the
    // factory busy: one war factory all game in watch-v0).
    let wf_target = crate::econ_e::war_factories_target(income, frame, p.wf2_frame, i64::from(p.wf2_income), i64::from(p.wf3_income), p.war_factories_most);
    let want = if want != B_POWER && want != B_REFINERY && have[B_WARFACTORY as usize] >= 1 && have[B_WARFACTORY as usize] < wf_target && can[B_WARFACTORY as usize] {
        prod.e.wf_wanted += i32::from(want != B_WARFACTORY);
        B_WARFACTORY
    } else {
        want
    };
    // ft/e-macro (inbox 10): turtling, the battle lab right after the
    // radar (the main units: Apocalypse, Mirage), before more factories.
    let want = if strat.turtle
        && frame >= p.turtle_lab_frame
        && have[B_LAB as usize] == 0
        && can[B_LAB as usize]
        && have[B_RADAR as usize] + have[B_AIRFIELD as usize] > 0
        && want != B_POWER
        && want != B_REFINERY
    {
        prod.e.labs_turtle += i32::from(want != B_LAB);
        B_LAB
    } else {
        want
    };
    prod.want = want;
    // Defenses: AA when the enemy flies and AA falls short, else ground
    // defense up to a share of the enemy army.
    // r5: defenses pay (r4 per-type table: bunker 2.1, sentry gun 1.1-2.4)
    // and take banked money: twice the share and cap while sinking.
    let sink_mult = if prod.sinking { 2 } else { 1 };
    let def_want = defense_want(enemy_army, world.base_value, i64::from(p.defense_share_pct) * sink_mult, i64::from(p.defense_floor), i64::from(p.defense_cap_pct) * sink_mult);
    // Static AA only where it pays (user 12-06): mobile AA first.
    if mix.needs_aa() {
        if prod.aa_short_since == 0 {
            prod.aa_short_since = frame.max(1);
        }
    } else {
        prod.aa_short_since = 0;
    }
    // r6: aircraft that chased our harvesters count as a raid (AA over the
    // refinery, placed there).
    let air_raid = (prod.air_raid_frame > 0 && frame - prod.air_raid_frame < 1800) || (prod.harv_air_frame > 0 && frame - prod.harv_air_frame < 1800);
    let short = if prod.aa_short_since > 0 { frame - prod.aa_short_since } else { 0 };
    let static_aa = econ::static_aa_wanted(mix.en_air, air_raid, short, p.static_aa_frames, aa_defense, world.base_value, i64::from(p.static_aa_cap_pct));
    // ft/d-defense (user 12-19, inbox.md item 10): the first two Tesla
    // coils are key defenses: wanted from `defense_frame` whatever the
    // enemy army's size, also in the opening, toward the main enemy
    // (`place`: B_DEFENSE faces the nearest enemy base).
    let attacked = p.ready_slot != 0 && strat.threat > 0 && strat.threat_eta == 0;
    let emergency = attacked && defense_value == 0;
    let key_coil = frame >= p.defense_frame && can[B_DEFENSE as usize] && {
        let tesla = tesla_ty();
        tesla != 0
            && prod.role_ty[B_DEFENSE as usize] == tesla
            && world.own_bld[..world.own_bld_len].iter().filter(|b| b.ty == tesla).count() + usize::from(prod.fq[K_DEFENSE as usize][0] == tesla) < KEY_COILS
    };
    // ft/y-aa (inbox 9): fixed AA stays few; mobile AA is the main force.
    let aa_full = crate::operations::air_defense::fixed_full(me.0, frame);
    let static_aa = static_aa && !aa_full;
    let def_role = if static_aa && can[B_AA_DEFENSE as usize] {
        B_AA_DEFENSE
    } else if (frame >= p.defense_frame && defense_value < def_want || emergency || key_coil) && can[B_DEFENSE as usize] {
        B_DEFENSE
    } else {
        B_NONE
    };
    // ft/d-defense item 20: small hard caps per defense class.
    let raid_reach = strat.reach.max(strat.raid_peak);
    let def_capped = def_role != B_NONE && tower_capped(prod.role_ty[def_role as usize], prod.fq[K_DEFENSE as usize][0], world, mix.air_reach, raid_reach);
    // M2 S0 item 4: each class's cap for its candidate (the rule's class
    // as before, the other one unmetered).
    let tower_cap = [B_DEFENSE, B_AA_DEFENSE].map(|r| {
        if r == def_role { def_capped } else { tower_full(prod.role_ty[r as usize], prod.fq[K_DEFENSE as usize][0], world, mix.air_reach, raid_reach) }
    });
    let def_role = if def_capped {
        prod.towers_capped += 1;
        B_NONE
    } else {
        def_role
    };

    prof!("pt.base");
    sample!("base", stage_left - vera20k_sdk::budget_left());
    #[cfg(all(feature = "sched_trace", not(feature = "play")))]
    let stage_left = vera20k_sdk::budget_left();
    expansion_tick(prod, world, yards, frame);
    prof!("pt.exptick");

    // Bids: the rule's choice of each queue (its type and bid priority), as
    // before; M2 S0 item 4: `queues` lists each queue's candidates around
    // it and `prod_logic` decides (its module doc).
    let attack = strat.money_attack_pct;
    let threatened = strat.level >= strategy::THREATENED || attacked;
    let mut bids = [Bid::default(); 6];
    let mut what = [(0u8, 0i64); 6]; // (factory kind, type)
    let mut rq = RuleQ::EMPTY;
    let fq = prod.fq;
    let idle = |k: u8| fq[k as usize][3] == 0 && fq[k as usize][2] == 0 && fq[k as usize][0] == 0;
    // Queued includes the current object in the engine factory view.
    let free = |k: u8| fq[k as usize][3] == 0 && fq[k as usize][2] == 0;
    rq.open = [
        idle(K_BUILDING) && yards > 0,
        idle(K_DEFENSE) && yards > 0,
        free(K_VEHICLE) && have[B_WARFACTORY as usize] > 0,
        free(K_INFANTRY) && have[B_BARRACKS as usize] > 0,
        free(K_AIRCRAFT),
        free(K_NAVAL) && have[B_NAVAL_YARD as usize] > 0,
    ];
    // ft/j-place J-06: not while the shore creep has the factory (the
    // rule's building and every building role off; the reactor a crew
    // waits for stays, as in the rule).
    // Compute demand behind a reserve, but leave rq.open physical.
    let heads = prod.heads;
    let idle = |k: u8| idle(k) || heads[k as usize].reserve;
    let shore = crate::base::shore::wants_factory(world.me);
    if want != B_NONE && idle(K_BUILDING) && have[B_POWER as usize] + yards > 0 && yards > 0 && !shore {
        let cost = i64::from(prod.role_cost[want as usize]);
        let economy = matches!(want, B_POWER | B_REFINERY) || (matches!(want, B_BARRACKS | B_WARFACTORY) && have[want as usize] == 0);
        let priority = if economy {
            90
        } else if matches!(want, B_RADAR | B_DEPOT) || (want == B_AIRFIELD && have[B_RADAR as usize] + have[B_AIRFIELD as usize] == 0) {
            // r5-fix: the Allied Air Force Command as the opening radar.
            70
        } else if want == B_WARFACTORY {
            bid_priority(20, true, attack)
        } else {
            bid_priority(10, false, attack)
        };
        bids[0] = Bid { priority, cost, start: if economy { cost / 4 } else { cost / 2 }, granted: false };
        what[0] = (K_BUILDING, prod.role_ty[want as usize]);
        rq.kind[0] = PK_ROLE;
        rq.role[0] = want;
    }
    // ft/d-defense: a reactor crew waits for a new reactor (bunker.rs,
    // user 12-19: "反应炉被毁等重建再进"): one is built when nothing else
    // holds the building queue (as power; placed as power plants are).
    if prod.reactor_wanted != 0 && what[0].1 == 0 && idle(K_BUILDING) && yards > 0 {
        let cost = i64::from(type_info(prod.reactor_wanted).cost);
        bids[0] = Bid { priority: REACTOR_PRIORITY, cost, start: cost / 2, granted: false };
        what[0] = (K_BUILDING, prod.reactor_wanted);
        rq.kind[0] = PK_REACTOR;
    }
    // VERA `EconomyFirst=` / `OpeningInfantry=`: until the first war
    // factory stands, no defenses (unless threatened) and at most
    // `opening_infantry` infantry.
    let opening = have[B_WARFACTORY as usize] == 0 || prod.fq[K_BUILDING as usize][0] == prod.role_ty[B_WARFACTORY as usize] && have[B_WARFACTORY as usize] == 1;
    if def_role != B_NONE && idle(K_DEFENSE) && yards > 0 && (!opening || threatened || key_coil && def_role == B_DEFENSE) {
        let cost = i64::from(prod.role_cost[def_role as usize]);
        bids[1] = Bid { priority: if threatened { 85 } else { 50 }, cost, start: cost / 2, granted: false };
        what[1] = (K_DEFENSE, prod.role_ty[def_role as usize]);
        rq.kind[1] = PK_ROLE;
        rq.role[1] = def_role;
    }
    // ft/d-defense: the bunker operation's bunker takes the defense queue.
    let (post_ty, _, post_priority, post_until) = prod.post_build;
    if post_ty != 0 && post_until > frame && idle(K_DEFENSE) && yards > 0 {
        let cost = i64::from(type_info(post_ty).cost);
        bids[1] = Bid { priority: post_priority, cost, start: cost / 2, granted: false };
        what[1] = (K_DEFENSE, post_ty);
        rq.kind[1] = PK_POST;
    }
    // ft/j-place J-05: a wall round the base once money is plenty (plain
    // default: 5000 banked, a war factory standing, after frame 3000).
    wall_step(prod, world, me, have[B_WARFACTORY as usize], frame);
    if prod.wall_ty != 0 && prod.wall_i < prod.wall_n && what[1].1 == 0 && idle(K_DEFENSE) && prod.money >= 3000 {
        let cost = i64::from(type_info(prod.wall_ty).cost.max(1));
        bids[1] = Bid { priority: 20, cost, start: cost, granted: false };
        what[1] = (K_DEFENSE, prod.wall_ty);
        rq.kind[1] = PK_WALL;
    }
    let army_priority = bid_priority(30, true, attack) + if strat.level >= strategy::CRITICAL { 30 } else { 0 };
    let dice = random(0, 1 << 20) as u32;
    let mut expand_bid = false;
    if free(K_VEHICLE) && have[B_WARFACTORY as usize] > 0 {
        let mcv = mcv_choice(prod, world, yards, frame);
        let c = &prod.cands[..prod.cands_len];
        let asked = best_ask(prod, world, frame, K_VEHICLE);
        let asked = asked.filter(|a| a.priority >= 0);
        let econ_expand = matches!(mcv, Some((MCV_EXPAND, _))) && ((1..=3).contains(&prod.expand_why) || prod.expand_why == crate::econ_e::WHY_EARLY);
        let harv_short = harvesters < prod.harv_want && prod.harv_ty != 0;
        rq.mcv = mcv;
        rq.asked[2] = asked;
        rq.harv_short = harv_short;
        let pick = if asked.is_some_and(|a| a.op == crate::operations::OP_POST) && !matches!(mcv, Some((MCV_REBUILD, _))) {
            VehPick::Ask
        } else {
            econ::vehicle_pick(matches!(mcv, Some((MCV_REBUILD, _))), harv_short, asked.is_some(), mcv.is_some(), econ_expand, threatened)
        };
        // (r6-fix diagnostics: the r6 order put the asks first.)
        if econ_expand && pick != VehPick::Expansion {
            prod.expand_lost_ask += 1;
        }
        expand_bid = pick == VehPick::Expansion;
        let (ty, priority, kind) = match (pick, mcv, asked) {
            (VehPick::Rebuild, Some((_, pr)), _) => {
                prod.next_mcv = MCV_REBUILD;
                (prod.mcv_ty, pr, PK_MCV)
            }
            (VehPick::Harvester, _, _) => (prod.harv_ty, HARV_PRIORITY, PK_HARV),
            (VehPick::Expansion | VehPick::Mcv, Some((purpose, pr)), _) => {
                prod.next_mcv = purpose;
                prod.next_site = prod.expand_site;
                (prod.mcv_ty, pr, PK_MCV)
            }
            (VehPick::Ask, _, Some(a)) => (a.ty, army_priority + a.priority, PK_ASK),
            _ => {
                // ft/e-macro (weakness 2; user 12-19: main battle tanks at
                // home always): while tanks are under `tank_share_pct` of
                // the army, the war factory makes tanks, unless enemy air
                // that can reach the base outruns our AA (watch-v0 A: 4
                // Rhinos and 7 Flak Tracks in 58k frames).
                let tanks: i64 = world.own_units().iter().filter(|u| !u.support && class(u.ty).uroles & R_TANK != 0).map(|u| i64::from(u.value)).sum();
                let mut tc = [CAND_EMPTY; CANDS];
                let mut tn = 0;
                if crate::econ_e::tank_short(tanks, mix.own_army, i64::from(p.tank_share_pct), mix.own_aa, mix.air_reach) {
                    for x in c.iter().filter(|x| x.kind == K_VEHICLE && x.roles & R_TANK != 0 && x.eff > 0) {
                        tc[tn] = *x;
                        tn += 1;
                    }
                }
                if tn > 0 {
                    prod.e.tank_picks += 1;
                    match pick_unit(&tc[..tn], &mix, K_VEHICLE, i64::from(p.near_pct), dice) {
                        Some(i) => (tc[i].ty, army_priority, PK_CLASS),
                        None => (0, 0, PK_NONE),
                    }
                } else {
                    match pick_unit(c, &mix, K_VEHICLE, i64::from(p.near_pct), dice) {
                        Some(i) => (c[i].ty, army_priority, PK_CLASS),
                        None => (0, 0, PK_NONE),
                    }
                }
            }
        };
        if ty != 0 {
            let cost = i64::from(type_info(ty).cost);
            bids[2] = Bid { priority, cost, start: cost / 2, granted: false };
            what[2] = (K_VEHICLE, ty);
            rq.kind[2] = kind;
        }
    }
    rq.inf_capped = opening && !threatened && prod.units_started[K_INFANTRY as usize] >= p.opening_infantry;
    if rq.open[3] {
        let c = &prod.cands[..prod.cands_len];
        let asked = best_ask(prod, world, frame, K_INFANTRY);
        let guard_ty = c.iter().find(|u| class(u.ty).guard).map(|u| u.ty);
        rq.asked[3] = asked;
        rq.guards_short = guards < prod.guards_want;
        if !rq.inf_capped {
            let guard = guard_ty.filter(|_| guards < prod.guards_want);
            // r5-fix: guards bid under the army's tanks (smoke: army starved).
            let pick = match (guard, asked) {
                (Some(ty), _) => Some((ty, army_priority - 5, PK_CLASS)),
                (None, Some(a)) => Some((a.ty, army_priority + a.priority, PK_ASK)),
                (None, None) => pick_unit(c, &mix, K_INFANTRY, i64::from(p.near_pct), dice >> 4).map(|i| (c[i].ty, army_priority - 10, PK_CLASS)),
            };
            if let Some((ty, priority, kind)) = pick {
                let cost = i64::from(type_info(ty).cost);
                bids[3] = Bid { priority, cost, start: cost / 2, granted: false };
                what[3] = (K_INFANTRY, ty);
                rq.kind[3] = kind;
            }
        }
    }
    // r5: the aircraft and naval queues (each its own line).
    if free(K_AIRCRAFT) {
        let docks = have[B_AIRFIELD as usize] * 4;
        let mut fit = [CAND_EMPTY; CANDS];
        let mut n = 0;
        for c in prod.cands[..prod.cands_len].iter().filter(|c| c.kind == K_AIRCRAFT && (!class(c.ty).docked || docked < docks)) {
            fit[n] = *c;
            n += 1;
        }
        // r5-fix (user 12-06): aircraft only for an air plan (its asks).
        let asked = best_ask(prod, world, frame, K_AIRCRAFT).filter(|a| fit[..n].iter().any(|c| c.ty == a.ty));
        rq.asked[4] = asked;
        let pick = asked.map(|a| (a.ty, army_priority + a.priority));
        if let Some((ty, priority)) = pick {
            let cost = i64::from(type_info(ty).cost);
            bids[4] = Bid { priority, cost, start: cost / 2, granted: false };
            what[4] = (K_AIRCRAFT, ty);
            rq.kind[4] = PK_ASK;
        }
    }
    if free(K_NAVAL) && have[B_NAVAL_YARD as usize] > 0 {
        // r5-fix (user 12-06): ships only for a naval plan (its asks).
        let asked = best_ask(prod, world, frame, K_NAVAL);
        rq.asked[5] = asked;
        let pick = asked.map(|a| (a.ty, army_priority + a.priority));
        if let Some((ty, priority)) = pick {
            let cost = i64::from(type_info(ty).cost);
            bids[5] = Bid { priority, cost, start: cost / 2, granted: false };
            what[5] = (K_NAVAL, ty);
            rq.kind[5] = PK_ASK;
        }
    }
    // r6-fix: an economic expansion keeps its money from the army.
    if expand_bid {
        let army_top = bids[3..].iter().map(|b| b.priority).max().unwrap_or(0);
        bids[2].priority = econ::expansion_priority(army_top, EXPAND_BID_FLOOR);
    }
    prof!("pt.bids");
    sample!("bids", stage_left - vera20k_sdk::budget_left());
    #[cfg(all(feature = "sched_trace", not(feature = "play")))]
    let stage_left = vera20k_sdk::budget_left();
    // ft/e-macro (weakness 2): buildings other than economy and production,
    // and defenses (unless threatened), wait while their spending is past
    // its share of the army's: the army's bids get the money. M2 S0 item 4:
    // a held candidate is not feasible and keeps no money (`Gate::Held`);
    // the rule's held choices counted here as before.
    let gov = Gov {
        on: frame >= p.defense_frame,
        radar: have[B_RADAR as usize] + have[B_AIRFIELD as usize],
        threatened,
        turtle: strat.turtle,
        turtle_def: e_turtle_def,
        pct: i64::from(p.other_vs_army_pct),
        allow: i64::from(p.other_allow),
    };
    let mut pick_held = [false; 2];
    if gov.on {
        for (q, (b, &(kind, ty))) in bids.iter().zip(what.iter()).take(2).enumerate() {
            if ty != 0 && b.cost > 0 && gov.held(&prod.e, kind, class(ty).role) {
                pick_held[q] = true;
                prod.e.held += 1;
            }
        }
    }
    // M2 S0 item 4: the candidates (capability apart from the scores), the
    // rule's scores, the prod model's correction, then the queues decide
    // (save scores its target; explored in the log build).
    let model_on = model::ready(model::PROD);
    let rows = cfg!(not(feature = "play")) || model_on;
    let (tally, en_navy) = if rows { (own_tally(world), enemy_naval_def(world).0) } else { ([(0, 0); 11], 0) };
    sample!("gov", stage_left - vera20k_sdk::budget_left());
    let input = QIn {
        frame,
        have,
        can,
        wants: building_wants(&bi, &rules),
        attack,
        threatened,
        opening,
        key_coil,
        def_wanted: emergency || frame >= p.defense_frame && defense_value < def_want,
        static_aa,
        aa_full,
        tower_cap,
        bids,
        what,
        pick_held,
        shore,
        rq,
        gov,
        army_priority,
        mix,
        tally,
        en_navy,
        enemy_army,
    };
    prod.work = Some(Work::Allocate(input, bi, income, yards, harvesters, raid_reach));
}

fn outstanding(prod: &Prod) -> i64 {
    // What is in production still costs its remainder.
    let mut committed = 0i64;
    for k in [K_BUILDING, K_DEFENSE, K_INFANTRY, K_VEHICLE, K_NAVAL, K_AIRCRAFT] {
        let f = &prod.fq[k as usize];
        if f[0] != 0 && f[2] == 0 {
            committed += i64::from(type_info(f[0]).cost) * (100 - f[1].clamp(0, 100)) / 100;
        }
    }
    committed
}

fn allocate(prod: &mut Prod, world: &WorldView, exec: &mut Exec, me: House, s: usize, now: i32, split: bool,
    mut input: QIn, mut bi: BaseIn, income: i64, yards: i32, harvesters: i32, raid_reach: i64) {
    let frame = input.frame;
    let p = p();
    let model_on = model::ready(model::PROD);
    #[cfg(all(feature = "sched_trace", not(feature = "play")))]
    let stage_left = vera20k_sdk::budget_left();
    if split {
        prod.money = get(me, Prop::Money).unwrap_or(0);
        bi.money = prod.money;
        charge(COST_GET);
        read_factories(prod, me, s, now, world);
        for (q, kind) in QKIND.iter().enumerate() {
            let k = *kind as usize;
            prod.heads[k].observe(prod.fq[k][0]);
            input.rq.open[q] &= slot::available(q, prod.fq[k]);
        }
    }
    let QIn { have, mix, threatened, what, pick_held, rq, shore, enemy_army, .. } = input;
    #[cfg(feature = "play")]
    let _ = (bi, income, harvesters, enemy_army);
    let committed = outstanding(prod);
    let bud = prod.money - committed;
    let mut qs = queues(prod, &input);
    // ft/cap2 item 3: nothing new starts while the spending is held (a
    // yard repair the money will not pay): every candidate is held (it
    // saves, keeping nothing).
    if spend::holding(s) {
        for q in qs.iter_mut() {
            prod_logic::hold_all(q);
        }
    }
    for q in qs.iter_mut() {
        prod_logic::rule_scores(q);
    }
    if model_on {
        model_scores(&mut qs, s, bud.max(0));
    }
    sample!("queues", stage_left - vera20k_sdk::budget_left());
    #[cfg(all(feature = "sched_trace", not(feature = "play")))]
    let stage_left = vera20k_sdk::budget_left();
    let mut picks = [PICK0; 6];
    prod_logic::allocate(&mut qs, bud, |q, queue, ch| {
        let mut xc = [crate::xp_logic::XCand { score: 0, ok: false, fav: false }; QCANDS + 1];
        for (i, &k) in ch.list[..ch.len].iter().enumerate() {
            xc[i] = if k == SAVE {
                crate::explore::cand(s, ch.save, true, QFAM[q], false)
            } else {
                crate::explore::cand(s, queue.c[usize::from(k)].dec, i < ch.feasible, QFAM[q], true)
            };
        }
        let pick = crate::explore::choose(s, &xc[..ch.len], 0, prod_logic::TAU);
        picks[q] = pick;
        ch.list[pick.k.min(ch.len.max(1) - 1)]
    });
    // FASTTRACK L2: the decisions, for the decision log (before the
    // orders: the asks are as the think saw them).
    #[cfg(not(feature = "play"))]
    prod_log::snap(
        s,
        &prod_log::Think { bi: &bi, mix: &mix, qs: &qs, picks: &picks, harvesters, committed, income, enemy_army },
        now,
    );
    prod.purchase_frame = now;
    prod.tech_count = have[B_RADAR as usize] + have[B_AIRFIELD as usize];
    prod.purchases.fill(Purchase::default());
    prod.purchase_next = crate::commit::Cursor::EMPTY;
    let cancel = reserves::manage(prod, world, me, s, frame, &qs, bud, threatened, what, pick_held, rq.open, shore, mix.air_reach, raid_reach);
    for (q, queue) in qs.iter().enumerate() {
        if cancel == Some(q) { continue; }
        let Some(c) = queue.bought() else { continue };
        let (ty, cost) = (c.ty, c.cost);
        if ty == prod.mcv_ty
            && let Some((purpose, _)) = rq.mcv
        {
            // (The rule's MCV set these already; a model's choice sets them here.)
            prod.next_mcv = purpose;
            if purpose != MCV_REBUILD {
                prod.next_site = prod.expand_site;
            }
        }
        if QKIND[q] == K_VEHICLE {
            prod.purchase_factory = if let Some(a) = rq.asked[2].filter(|a| a.id == c.ask_id && a.ty == ty && a.op == crate::operations::OP_POST) {
                if a.site == 0 {
                    prod.post_factory
                } else {
                    let Some(factory) = crate::operations::bunker::post_factory(s, world, a.site) else { continue };
                    factory
                }
            } else { 0 };
        }
        prod.purchases[q] = Purchase { ask_id: c.ask_id, ty, cost, priority: c.dec, start: c.start, head: prod.fq[QKIND[q] as usize][0] };
    }
    drain(prod, world, me, s, now);

    prof!("pt.orders");
    // W1b: the idle harvesters' orders and the MCVs go on the next two
    // frames (`think_late`), with this frame as theirs; their orders wait
    // for the tactics' flush anyway. Selling stays here (an order at once).
    prod.late_frame = frame;
    prod.late_yards = yards;
    prod.late_me = me.0;
    prod.late_mcv = split;
    prod.late_idle = None;
    if frame % 60 < p.think_frames.max(6) {
        prod.prof |= 1 << 4;
        if split {
            prod.late_idle = Some((world.frame, 0));
        } else {
            harvest_idle(prod, world, exec, frame, s, 0);
        }
        prod.sale_next = Some((world.frame, crate::commit::Cursor::EMPTY));
        drain(prod, world, me, s, now);
    }
    if !split {
        // W1c: the MCVs now, the site scan's pages all on this frame (at
        // most 8 pages and the call that takes the result).
        deploy_mcvs(prod, world, exec, me, yards, frame);
        let mut calls = 0;
        while prod.mcv_pending && calls < 9 {
            deploy_mcvs(prod, world, exec, me, yards, frame);
            calls += 1;
        }
    }
    sample!("choose", stage_left - vera20k_sdk::budget_left());
    prof!("pt.idle");
    if p.prof_log != 0 {
        let harv = world.own_units().iter().filter(|u| type_info(u.ty).has(F_HARVESTER)).count() as i64;
        Line::new()
            .text("SC pf f=")
            .num(i64::from(frame))
            .kv("seat", s as i64)
            .kv("m", i64::from(prod.prof))
            .kv("harv", harv)
            .kv("own", world.own_len as i64)
            .kv("en", world.en_len as i64)
            .kv("enb", world.en_bld_len as i64)
            .kv("bld", world.own_bld_len as i64)
            .kv("thr", i64::from(prod.prof_n[0]))
            .kv("safe", i64::from(prod.prof_n[1]))
            .kv("dng", i64::from(prod.prof_n[2]))
            .kv("exp", i64::from(prod.prof_n[3]))
            .log();
    }
}

// ------------------------------- M2 S0 item 4: the production decision

/// A production decision's queue and candidate (`prod_logic`); a
/// candidate's `act` is the decision log's word.
type PQueue = prod_logic::Queue<Act>;
type PCand = prod_logic::QCand<Act>;

/// The six queues, in the think's bid order, and their families.
const QKIND: [u8; 6] = [K_BUILDING, K_DEFENSE, K_VEHICLE, K_INFANTRY, K_AIRCRAFT, K_NAVAL];
const QFAM: [Fam; 6] = [Fam::ProdBld, Fam::ProdDef, Fam::ProdVeh, Fam::ProdInf, Fam::ProdAir, Fam::ProdNav];
/// Building roles the base queue lists (defences have their own queue).
const BASE_ROLES: [(u8, Act); 12] = [
    (B_POWER, Act::Power),
    (B_REFINERY, Act::Refinery),
    (B_BARRACKS, Act::Barracks),
    (B_WARFACTORY, Act::Warfact),
    (B_RADAR, Act::Radar),
    (B_DEPOT, Act::Depot),
    (B_LAB, Act::Lab),
    (B_PURIFIER, Act::Purifier),
    (B_PLANT, Act::Plant),
    (B_AIRFIELD, Act::Airfield),
    (B_NAVAL_YARD, Act::Navyard),
    (B_SUPER, Act::Sw),
];
/// Unit classes (index into the own-unit tallies).
const UCLASS: [Act; 11] = [Act::Tank, Act::Antiinf, Act::Aa, Act::Inf, Act::Harv, Act::Mcv, Act::Guard, Act::Air, Act::Ship, Act::Unit, Act::Ask];
const REACTOR_PRIORITY: i32 = 60;
const HARV_PRIORITY: i32 = 95;
const PICK0: crate::xp_logic::Pick = crate::xp_logic::Pick { k: 0, ex: false, lp: 0, n: 0, p: [0; crate::xp_logic::LIST], np: 0 };

/// What the rule's choice of a queue is (`RuleQ::kind`): none, a building
/// role (`RuleQ::role`), the reactor a crew waits for, the bunker
/// operation's bunker, a harvester, an MCV, an operation's ask, a unit
/// type (by its class).
const PK_NONE: u8 = 0;
const PK_ROLE: u8 = 1;
const PK_REACTOR: u8 = 2;
const PK_POST: u8 = 3;
const PK_HARV: u8 = 4;
const PK_MCV: u8 = 5;
const PK_ASK: u8 = 6;
const PK_CLASS: u8 = 7;
/// ft/j-place J-05: a wall post (the queue's own candidate list has no
/// wall: `queues` adds the rule's choice).
const PK_WALL: u8 = 8;

/// The rule's choices of a think and what the candidates around them read.
#[derive(Clone, Copy)]
struct RuleQ {
    /// The queue can take an order.
    open: [bool; 6],
    kind: [u8; 6],
    role: [u8; 2],
    mcv: Option<(u8, i32)>,
    harv_short: bool,
    asked: [Option<Ask>; 6],
    guards_short: bool,
    /// The opening's infantry cap holds the barracks.
    inf_capped: bool,
}

impl RuleQ {
    const EMPTY: Self = Self {
        open: [false; 6],
        kind: [PK_NONE; 6],
        role: [B_NONE; 2],
        mcv: None,
        harv_short: false,
        asked: [None; 6],
        guards_short: false,
        inf_capped: false,
    };
}

/// The spending governor (`econ_e::held`) as the think applies it to the
/// building and defence queues.
#[derive(Clone, Copy)]
struct Gov {
    on: bool,
    radar: i32,
    threatened: bool,
    turtle: bool,
    turtle_def: bool,
    pct: i64,
    allow: i64,
}

impl Gov {
    fn held(&self, e: &crate::econ_e::EState, kind: u8, role: u8) -> bool {
        let pass = self.threatened || (kind == K_DEFENSE && self.turtle_def);
        self.on && !(self.turtle && role == B_LAB) && crate::econ_e::held(e, kind, role, self.radar, pass, self.pct, self.allow)
    }
}

/// What the queues' candidate lists read (the think's state).
#[derive(Clone, Copy)]
struct QIn {
    frame: i32,
    have: [i32; B_ROLES],
    can: [bool; B_ROLES],
    wants: [bool; B_ROLES],
    attack: i32,
    threatened: bool,
    opening: bool,
    key_coil: bool,
    def_wanted: bool,
    static_aa: bool,
    aa_full: bool,
    /// Defence classes at their caps: ground, AA.
    tower_cap: [bool; 2],
    bids: [Bid; 6],
    what: [(u8, i64); 6],
    /// The governor holds the rule's choice (building, defence).
    pick_held: [bool; 2],
    /// ft/j-place J-06: the shore creep has the building factory: no
    /// building role is capable (the reactor a crew waits for is).
    shore: bool,
    rq: RuleQ,
    gov: Gov,
    army_priority: i32,
    mix: MixIn,
    /// Own units by class (count, value); enemy naval value; zero without
    /// rows.
    tally: [(i32, i64); 11],
    en_navy: i64,
    enemy_army: i64,
}

/// The base queue's bid priority for role `r` (as the think's), and
/// whether it bids as economy (its start a quarter of its cost).
fn base_priority(r: u8, have: &[i32; B_ROLES], attack: i32) -> i32 {
    if base_economy(r, have) {
        90
    } else if matches!(r, B_RADAR | B_DEPOT) || (r == B_AIRFIELD && have[B_RADAR as usize] + have[B_AIRFIELD as usize] == 0) {
        70
    } else if r == B_WARFACTORY {
        bid_priority(20, true, attack)
    } else {
        bid_priority(10, false, attack)
    }
}

fn base_economy(r: u8, have: &[i32; B_ROLES]) -> bool {
    matches!(r, B_POWER | B_REFINERY) || (matches!(r, B_BARRACKS | B_WARFACTORY) && have[r as usize] == 0)
}

/// Candidate `c` as the rule's choice: its bid's priority, cost and start.
fn as_pick(c: &mut PCand, b: &Bid, held: bool) {
    c.pick = true;
    c.cap = true;
    c.nominal = i64::from(b.priority);
    c.cost = b.cost;
    c.start = b.start;
    c.held = held;
}

/// Every open queue's candidates (`prod_logic` module doc: capability,
/// cost, the rule's own value; the rule's choice marked).
fn queues(prod: &Prod, x: &QIn) -> [PQueue; 6] {
    let mut qs = [PQueue::new(Act::Save); 6];
    for (q, out) in qs.iter_mut().enumerate() {
        if !x.rq.open[q] {
            continue;
        }
        *out = match q {
            0 => base_queue(prod, x),
            1 => def_queue(prod, x),
            _ => unit_queue(prod, x, q),
        };
        // The rule's choice is always a candidate.
        if x.rq.kind[q] != PK_NONE && !out.cands().iter().any(|c| c.pick) {
            let mut c = PCand::new(x.what[q].1, Act::Other);
            if x.rq.kind[q] == PK_ASK {
                c.ask_id = x.rq.asked[q].map_or(0, |a| a.id);
            }
            as_pick(&mut c, &x.bids[q], x.pick_held.get(q).copied().unwrap_or(false));
            if let Some(i) = out.push(c) {
                out.c[i].pri = x.bids[q].priority;
            } else {
                out.c[QCANDS - 1] = c;
            }
        }
    }
    qs
}

fn base_queue(prod: &Prod, x: &QIn) -> PQueue {
    let mut q = PQueue::new(Act::Save);
    let have = &x.have;
    for (r, act) in BASE_ROLES {
        let ri = r as usize;
        if !x.can[ri] {
            continue;
        }
        let cost = i64::from(prod.role_cost[ri]);
        let pri = base_priority(r, have, x.attack);
        let mut c = PCand::new(prod.role_ty[ri], act);
        c.cap = !x.shore;
        c.nominal = if x.wants[ri] { i64::from(pri) } else { 0 };
        c.cost = cost;
        c.start = if base_economy(r, have) { cost / 4 } else { cost / 2 };
        c.held = x.gov.held(&prod.e, K_BUILDING, r);
        if x.rq.kind[0] == PK_ROLE && x.rq.role[0] == r {
            as_pick(&mut c, &x.bids[0], x.pick_held[0]);
        }
        c.pri = pri;
        c.n = have[ri];
        c.val = cost * i64::from(have[ri]);
        c.en = match r {
            B_DEPOT | B_WARFACTORY | B_BARRACKS => x.enemy_army,
            B_NAVAL_YARD => x.en_navy,
            B_AIRFIELD => x.mix.en_air,
            _ => 0,
        };
        q.push(c);
    }
    if prod.reactor_wanted != 0 {
        let mut c = PCand::new(prod.reactor_wanted, Act::Power);
        c.cap = true;
        c.nominal = i64::from(REACTOR_PRIORITY);
        c.cost = i64::from(type_info(prod.reactor_wanted).cost);
        c.start = c.cost / 2;
        c.held = x.gov.held(&prod.e, K_BUILDING, B_POWER);
        if x.rq.kind[0] == PK_REACTOR {
            as_pick(&mut c, &x.bids[0], x.pick_held[0]);
        }
        c.pri = REACTOR_PRIORITY;
        c.n = have[B_POWER as usize];
        c.val = c.cost * i64::from(c.n);
        q.push(c);
    }
    q
}

fn def_queue(prod: &Prod, x: &QIn) -> PQueue {
    let mut q = PQueue::new(Act::Save);
    // VERA `EconomyFirst=`: no defences in the opening unless threatened
    // (the key coils aside).
    let gate = !x.opening || x.threatened;
    let pri = if x.threatened { 85 } else { 50 };
    let roles = [(B_DEFENSE, Act::Defense, x.def_wanted || x.key_coil, x.enemy_army), (B_AA_DEFENSE, Act::Aadef, x.static_aa, x.mix.en_air)];
    for (i, (r, act, wanted, en)) in roles.into_iter().enumerate() {
        let ri = r as usize;
        if !x.can[ri] {
            continue;
        }
        let capped = x.tower_cap[i] || (r == B_AA_DEFENSE && x.aa_full);
        let cost = i64::from(prod.role_cost[ri]);
        let mut c = PCand::new(prod.role_ty[ri], act);
        c.cap = (gate || (r == B_DEFENSE && x.key_coil)) && !capped;
        c.capped = capped;
        c.nominal = if wanted { i64::from(pri) } else { 0 };
        c.cost = cost;
        c.start = cost / 2;
        c.held = x.gov.held(&prod.e, K_DEFENSE, r);
        if x.rq.kind[1] == PK_ROLE && x.rq.role[1] == r {
            as_pick(&mut c, &x.bids[1], x.pick_held[1]);
        }
        c.pri = pri;
        c.n = x.have[ri];
        c.val = cost * i64::from(c.n);
        c.en = en;
        q.push(c);
    }
    let (post_ty, _, post_priority, post_until) = prod.post_build;
    if post_ty != 0 && post_until > x.frame {
        let mut c = PCand::new(post_ty, Act::Defense);
        c.cap = true;
        c.nominal = i64::from(post_priority);
        c.cost = i64::from(type_info(post_ty).cost);
        c.start = c.cost / 2;
        c.held = x.gov.held(&prod.e, K_DEFENSE, class_peek(post_ty).role);
        if x.rq.kind[1] == PK_POST {
            as_pick(&mut c, &x.bids[1], x.pick_held[1]);
        }
        c.pri = post_priority;
        c.en = x.enemy_army;
        q.push(c);
    }
    q
}

/// A unit queue (war factory, barracks, aircraft, naval yard): the
/// harvester and the MCV (vehicles), an operation's ask, and each unit
/// class with its best type (the rule's type when its choice is of the
/// class). Capability: one MCV at a time and only with a purpose
/// (`mcv_choice`); the opening's infantry cap; aircraft and ships only for
/// a plan's asks (user 12-06).
fn unit_queue(prod: &Prod, x: &QIn, q: usize) -> PQueue {
    let kind = QKIND[q];
    let mut out = PQueue::new(Act::Save);
    let pk = x.rq.kind[q];
    let capped = kind == K_INFANTRY && x.rq.inf_capped;
    let classes_ok = !capped && matches!(kind, K_VEHICLE | K_INFANTRY);
    let army = match kind {
        K_INFANTRY => x.army_priority - 10,
        K_VEHICLE => x.army_priority,
        _ => 0,
    };
    let m = x.mix;
    let en_of = |a: Act| match a {
        Act::Aa | Act::Air => m.en_air,
        Act::Antiinf | Act::Inf => m.en_inf,
        Act::Tank | Act::Guard => m.en_veh,
        Act::Ship => x.en_navy,
        _ => 0,
    };
    let add = |out: &mut PQueue, ty: i64, act: Act, nominal: i64, pri: i32, cap: bool, pick: bool| {
        let (n, val) = x.tally[ui(act)];
        let mut c = PCand::new(ty, act);
        if matches!(act, Act::Ask) {
            c.ask_id = x.rq.asked[q].map_or(0, |a| a.id);
        }
        c.cap = cap;
        c.capped = capped;
        c.nominal = nominal;
        c.cost = i64::from(type_info(ty).cost);
        c.start = c.cost / 2;
        if pick {
            as_pick(&mut c, &x.bids[q], false);
        }
        c.pri = pri;
        c.n = n;
        c.val = val;
        c.en = en_of(act);
        out.push(c);
    };
    if kind == K_VEHICLE {
        if prod.harv_ty != 0 {
            let nominal = if x.rq.harv_short { HARV_PRIORITY } else { 0 };
            add(&mut out, prod.harv_ty, Act::Harv, i64::from(nominal), HARV_PRIORITY, true, pk == PK_HARV);
        }
        if prod.mcv_ty != 0 {
            let pri = x.rq.mcv.map_or(0, |m| m.1);
            add(&mut out, prod.mcv_ty, Act::Mcv, i64::from(pri), pri, x.rq.mcv.is_some(), pk == PK_MCV);
        }
    }
    if let Some(a) = x.rq.asked[q] {
        let pri = x.army_priority + a.priority;
        add(&mut out, a.ty, Act::Ask, i64::from(pri), pri, !capped, pk == PK_ASK);
    }
    // The classes: the rule's unit scores (`pick_unit`'s, without its dice).
    let cands = &prod.cands[..prod.cands_len];
    let mut mm = x.mix;
    mm.vehicle_anti_inf = cands.iter().any(|c| c.kind == K_VEHICLE && c.roles & R_ANTI_INF != 0);
    let bve = cands.iter().filter(|c| c.kind == K_VEHICLE && c.roles & R_HARVESTER == 0).map(|c| c.eff).max().unwrap_or(0);
    let act_of = |c: &UnitCand| {
        let cl = class_peek(c.ty);
        unit_act(c.kind, c.roles, cl.guard, cl.mcv)
    };
    let mut best = [(i64::MIN, 0i64); 11]; // per class: (score, type)
    let mut top = 0i64;
    let mut pick_class = None;
    for c in cands.iter().filter(|c| c.kind == kind) {
        let i = ui(act_of(c));
        let sc = unit_score(c, &mm, bve);
        top = top.max(sc);
        if sc > best[i].0 {
            best[i] = (sc, c.ty);
        }
        if pk == PK_CLASS && c.ty == x.what[q].1 {
            pick_class = Some(i);
        }
    }
    for (i, &act) in UCLASS.iter().enumerate() {
        if best[i].1 == 0 || matches!(act, Act::Harv | Act::Mcv | Act::Ask) {
            continue;
        }
        let pick = pick_class == Some(i);
        let (sc, ty) = if pick { (0, x.what[q].1) } else { best[i] };
        let pri = if act == Act::Guard { x.army_priority - 5 } else { army };
        let mut nominal = if top > 0 && army > 0 { i64::from(army) * sc / top } else { 0 };
        if act == Act::Guard && x.rq.guards_short {
            nominal = nominal.max(i64::from(x.army_priority - 5));
        }
        add(&mut out, ty, act, nominal, pri, classes_ok, pick);
    }
    out
}

/// Candidate `c` of queue `q` as a model row and as the log writes it
/// (`cd`, `cx`), with `bud` free money.
fn row(q: usize, c: &PCand, bud: i64) -> crate::features::Row {
    use crate::features::{i32c, n16, u32c};
    crate::features::Row {
        fam: QFAM[q],
        act: c.act,
        n: n16(i64::from(c.n)),
        val: u32c(c.val),
        bud: u32c(bud),
        pri: c.pri,
        eta: None,
        def: u32c(c.cost),
        en: u32c(c.en),
        rule: i32c(c.rule),
        ps: covered(bud, c.cost),
        lo: u32c(c.cost),
    }
}

/// How much of `cost` the free money covers, permille.
fn covered(bud: i64, cost: i64) -> u16 {
    if cost > 0 { (bud.max(0) * 1000 / cost).clamp(0, 1000) as u16 } else { 1000 }
}

/// The prod model's corrections of every capable candidate (one or two
/// `infer_run` calls); when it does not score, the rule's scores stand.
fn model_scores(qs: &mut [PQueue; 6], s: usize, bud: i64) {
    const ROWS: usize = 6 * QCANDS;
    let mut x = [[0i8; crate::feat_logic::CAND_LEN]; ROWS];
    let mut at = [(0u8, 0u8); ROWS];
    let mut n = 0;
    for (q, queue) in qs.iter().enumerate() {
        for (i, c) in queue.cands().iter().enumerate() {
            if c.cap && n < ROWS {
                model::pack(s, &row(q, c, bud), &mut x[n]);
                at[n] = (q as u8, i as u8);
                n += 1;
            }
        }
    }
    let mut adj = [0i64; ROWS];
    let mut done = 0;
    while done < n {
        let m = (n - done).min(model::MAX_ROWS);
        if !model::run(model::PROD, s, &x[done..done + m], &mut adj[done..done + m]) {
            return;
        }
        done += m;
    }
    for (j, &(q, i)) in at[..n].iter().enumerate() {
        let c = &mut qs[usize::from(q)].c[usize::from(i)];
        c.adj = Some(adj[j]);
        c.dec = model::score_full(c.rule, adj[j]);
    }
}

/// `class(ty)` when the production cache has it already, else empty (no
/// rules read: that would fill the cache ahead of the play build).
fn class_peek(ty: i64) -> Class {
    if ty == 0 {
        return Class::EMPTY;
    }
    // SAFETY: as `class`.
    let table = unsafe { &*(&raw const CLASS) };
    let mut at = (ty as u64 as usize).wrapping_mul(31) % CLASSES;
    for _ in 0..CLASSES {
        if table[at].ty == ty {
            return table[at];
        }
        if table[at].ty == 0 {
            return Class::EMPTY;
        }
        at = (at + 1) % CLASSES;
    }
    Class::EMPTY
}

/// The unit class (`act`) of a type.
fn unit_act(kind: u8, roles: u8, guard: bool, mcv: bool) -> Act {
    if roles & R_HARVESTER != 0 {
        Act::Harv
    } else if mcv {
        Act::Mcv
    } else if kind == K_AIRCRAFT {
        Act::Air
    } else if kind == K_NAVAL {
        Act::Ship
    } else if guard {
        Act::Guard
    } else if roles & R_AA != 0 {
        Act::Aa
    } else if roles & R_TANK != 0 {
        Act::Tank
    } else if roles & R_ANTI_INF != 0 {
        Act::Antiinf
    } else if roles & R_INFANTRY != 0 {
        Act::Inf
    } else {
        Act::Unit
    }
}

fn ui(a: Act) -> usize {
    UCLASS.iter().position(|&x| x == a).unwrap_or(UCLASS.len() - 1)
}

/// Own units by class: (count, value).
fn own_tally(world: &WorldView) -> [(i32, i64); 11] {
    let mut t = [(0i32, 0i64); 11];
    for u in world.own_units() {
        let info = type_info(u.ty);
        let c = class_peek(u.ty);
        let a = if info.has(F_HARVESTER) {
            Act::Harv
        } else if info.has(F_MCV) {
            Act::Mcv
        } else {
            unit_act(c.kind, c.uroles, c.guard, c.mcv)
        };
        let i = ui(a);
        t[i].0 += 1;
        t[i].1 += i64::from(u.value.max(0));
    }
    t
}

/// Naval types (`Naval=yes`) seen, read without charging (a small cache).
static mut NAVAL: [(i64, bool); 32] = [(0, false); 32];

fn is_naval(ty: i64) -> bool {
    // SAFETY: single-threaded scratch.
    let cache = unsafe { &mut *(&raw mut NAVAL) };
    if let Some(&(_, v)) = cache.iter().find(|e| e.0 == ty) {
        return v;
    }
    let mut nb = [0u8; 32];
    let name = name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut nb).unwrap_or("");
    let mut vb = [0u8; 16];
    let v = match Rules::get(name, "Naval", &mut vb) {
        Ok(t) => crate::logic::ini_bool(t.split(';').next().unwrap_or("").trim()).unwrap_or(false),
        Err(_) => false,
    };
    if let Some(e) = cache.iter_mut().find(|e| e.0 == 0) {
        *e = (ty, v);
    }
    v
}

/// Enemy unit value that is naval, and enemy static defence value.
fn enemy_naval_def(world: &WorldView) -> (i64, i64) {
    let mut navy = 0i64;
    for u in world.enemy_units() {
        if u.air || u.category == Category::Infantry as i8 || u.harvester {
            continue;
        }
        if is_naval(u.ty) {
            navy += i64::from(u.value.max(0));
        }
    }
    let def = world.enemy_buildings().iter().filter(|b| b.defense).map(|b| i64::from(b.cost)).sum();
    (navy, def)
}

/// p0/sc-port W1b: the frame before the think (phase 14): `best_site` for
/// the think at `frame + 1` when it will need it. Its inputs (own
/// buildings from the perception pass, the ore grid) do not change between
/// the two frames: no perception, tactics or ore step runs on the think's
/// frame before it.
pub fn pre_think(prod: &mut Prod, world: &WorldView, next: i32) {
    let site_due = next % 150 < p().think_frames.max(6) || prod.want == B_REFINERY;
    if site_due {
        prod.pre_site = best_site(world);
        prod.pre_frame = next;
        prof!("pre.site");
    }
}

/// p0/sc-port W1b: the think's last steps on the next frames, with the
/// think's frame: part 1 the idle harvesters' orders, part 2 the MCVs. Both only issue through `exec` (sent at the next
/// tactics flush, as before) and read the perception pass the think read.
pub fn think_late(prod: &mut Prod, world: &WorldView, exec: &mut Exec, s: usize, part: u8) {
    // 0: no think yet (a think is never on frame 0).
    let frame = prod.late_frame;
    if frame <= 0 {
        return;
    }
    if part == 1 {
        if let Some((view, start)) = prod.late_idle.take() && view == world.frame {
            harvest_idle(prod, world, exec, frame, s, start);
            prof!("pt.hidle");
        }
    } else if prod.late_mcv {
        prod.late_mcv = false;
        let (me, yards) = (House(prod.late_me), prod.late_yards);
        deploy_mcvs(prod, world, exec, me, yards, frame);
        prof!("pt.mcv");
    }
}

/// W1b: an MCV waiting for its site scan: `deploy_mcvs` again with the
/// think's frame (everything before the scan in it repeats to the same
/// state), one page a frame. Called on the light frames after phase 17.
pub fn mcv_step(prod: &mut Prod, world: &WorldView, exec: &mut Exec) {
    if !prod.mcv_pending || prod.late_frame <= 0 {
        return;
    }
    let (me, yards, frame) = (House(prod.late_me), prod.late_yards, prod.late_frame);
    deploy_mcvs(prod, world, exec, me, yards, frame);
    prof!("pt.mcv2");
}

/// The best cost-effectiveness of a unit each factory kind offers now
/// (harvesters, MCVs and Guardian GIs aside: they are not the army).
fn kind_eff(prod: &Prod) -> [i32; KINDS] {
    let mut e = [0i32; KINDS];
    for c in &prod.cands[..prod.cands_len] {
        if c.roles & R_HARVESTER != 0 || class(c.ty).guard {
            continue;
        }
        let k = c.kind as usize;
        e[k] = e[k].max(c.eff);
    }
    e
}

fn best_ask(prod: &Prod, world: &WorldView, frame: i32, kind: u8) -> Option<Ask> {
    let _ = world;
    prod.ledger.asks()
        .iter()
        .filter(|a| a.count > 0 && a.until > frame && class(a.ty).kind == kind && (prod.cands[..prod.cands_len].iter().any(|c| c.ty == a.ty) || prod.ask_only[..prod.ask_only_len].contains(&a.ty)))
        .max_by_key(|a| a.priority)
        .copied()
}

/// VERA `ExpandPayback=` (ported), r6 (econ audit #2, oracle 4.4): from
/// `expand_frame`, one MCV at a time for a remote field once an
/// expansion is due (`econ::expand_reason`: output a harvester halved,
/// long trips, the home ore running out, or surplus early money), the
/// field unclaimed (no refinery within 12 cells) with at least
/// `expand_field_min` ore, the safest by the full-map danger map (at the
/// field and on the way from home), and the MCV and refinery paying
/// back within `expand_payback` frames. No army minimum (r5: 1.1/0.4
/// expansions a match): the danger map is the safety check.
///
/// r6-fix: the check runs in the slow step (`slow_step`, its own frame:
/// with the danger map it cost 300k operations, the think's peak); the
/// think only marks it due every 450 frames and probes footprints. A
/// field's deploy site is kept from check to check (r6 smoke: the site
/// was dropped at every check and the next probe looked elsewhere, so an
/// expansion was due with a site for a few thinks in 450 frames).
fn expansion_tick(prod: &mut Prod, world: &WorldView, yards: i32, frame: i32) {
    let p = p();
    if prod.mcv_ty == 0 || yards == 0 || yards >= p.most_yards || frame < p.expand_frame || world.home == 0 {
        prod.expand_ok = false;
        return;
    }
    if frame >= prod.next_expand_check {
        prod.next_expand_check = frame + 450;
        prod.expand_check_due = true;
    }
    if prod.expand_parts > 0 && prod.expand_ok {
        expand_probe_part(prod, world);
    }
}

/// Whether an expansion MCV is wanted now: the last check found a field
/// that pays and its deploy site is known.
fn expansion_pays(prod: &Prod) -> bool {
    prod.expand_ok && prod.expand_site != 0 && !is_bad(prod, prod.expand_site)
}

/// p0/sc-port W1b: the expansion check's state between its parts. Part 0
/// (slow step, phase 27): the reason, the 16 richest free blocks, the
/// danger map; part 1 (next frame): the first 8 of those fields; part 2
/// (the frame after): the other 8 and the decision. Nothing reads the
/// check's results before the next think (phase 15), and the parts read the
/// same perception pass, the same danger map and the same ore grid (no ore
/// step on these frames), so the decision is the one the check in one
/// frame made (W1b op peak: up to ~500k in one frame).
#[derive(Clone, Copy)]
struct ExpParts {
    /// 0 idle; 1 or 2: the part due next.
    next: u8,
    /// The slow step's frame (the check's frame for every part).
    frame: i32,
    why: u8,
    top: [(i32, usize); 16],
    best: (i64, i64, i64),
    n_top: i64,
    n_small: i64,
    n_danger: i64,
    least_danger: i64,
    most_field: i64,
}

impl ExpParts {
    const EMPTY: Self = Self {
        next: 0,
        frame: 0,
        why: 0,
        top: [(0, 0); 16],
        best: (0, 0, 0),
        n_top: 0,
        n_small: 0,
        n_danger: 0,
        least_danger: 0,
        most_field: 0,
    };
}

fn expansion_check(prod: &mut Prod, world: &WorldView, frame: i32, s: usize) {
    let p = p();
    prod.prof |= 1 << 3;
    let why = econ::expand_reason(
        prod.rate_ema,
        prod.rate_early,
        i64::from(p.expand_drop_pct),
        prod.trip,
        i64::from(p.expand_trip),
        prod.ore_near,
        prod.harv_have,
        i64::from(p.expand_loads_left),
        prod.surplus,
    );
    // ft/e-macro (weakness 3; user 12-19: early money goes into expanding
    // the base and economy): a second yard on a free field from
    // `expand_early_from`, before the home ore runs low (watch-v0 A: the
    // expansion was due at 12.9k, the MCV came at 16.0k, home ore was gone
    // at 15.3k).
    // Not while the base is being raided or the army is behind (p1 smoke
    // vs VERA AI: an early MCV under constant raids cost the defense).
    let en_army = world.enemies[..world.enemies_len].iter().map(|e| e.army_value).max().unwrap_or(0);
    let calm = !prod.e.turtle && (prod.raid_frame == 0 || frame - prod.raid_frame > p.expand_early_calm) && world.army_value * 100 >= en_army * i64::from(p.expand_early_army_pct);
    let why = if why == 0 && calm && crate::econ_e::expand_early(frame, prod.yards, p.expand_early_from, p.expand_early_until) { crate::econ_e::WHY_EARLY } else { why };
    prod.expand_why = why;
    if why == 0 {
        prod.expand_ok = false;
        return;
    }
    prod.prof_n[3] += 1;
    let o = ore();
    let blds = &world.own_bld[..world.own_bld_len];
    // Fields by any refinery (ours or theirs), near our yards, and fields
    // without a deploy site masked before the 16 richest blocks are
    // picked (r6-fix: the richest blocks are home fields).
    let mut taken = [false; BLOCKS];
    let mut marks = 0i64;
    for (i, r) in blds.iter().chain(world.enemy_buildings()).enumerate() {
        let ty = type_info(r.ty);
        if ty.has(F_REFINERY) {
            marks += mark_blocks(&mut taken, r.cell, 12, false);
        } else if ty.has(F_YARD) && i < blds.len() {
            marks += mark_blocks(&mut taken, r.cell, 25, true);
        }
    }
    for &f in prod.expand_no_site.iter().filter(|&&f| f != 0) {
        marks += mark_blocks(&mut taken, f, 8, false);
    }
    let mut top = [(0i32, usize::MAX); 16];
    for b in 0..BLOCKS {
        let v = o.val[b];
        if v < 300 || v <= top[15].0 || taken[b] {
            continue;
        }
        let mut at = 15;
        while at > 0 && v > top[at - 1].0 {
            top[at] = top[at - 1];
            at -= 1;
        }
        top[at] = (v, b);
    }
    charge(COST_STEP * (BLOCKS as i64 + 2 * marks + (world.own_bld_len + world.en_bld_len) as i64));
    prof!("pe.top");
    let built = crate::squad::danger_recent(s, frame, 30).is_none();
    prod.prof_n[2] += i32::from(built);
    let _ = crate::squad::danger(world, s, frame);
    prof!("pe.danger");
    prod.exp = ExpParts { next: 1, frame, why, top, best: (i64::MIN, 0, 0), least_danger: i64::MAX, ..ExpParts::EMPTY };
}

/// W1b: the expansion check's next part (`ExpParts`), on the frames after
/// the slow step; a no-op when none is due.
pub fn expansion_parts(prod: &mut Prod, world: &WorldView, s: usize) {
    let part = prod.exp.next;
    if part == 0 {
        return;
    }
    let p = p();
    let frame = prod.exp.frame;
    // The map part 0 built (or adopted) at `frame`; rebuilt from the same
    // perception pass if another seat's took the buffer meanwhile.
    let d = crate::squad::danger(world, s, frame);
    let home = crate::squad::xy(world.home);
    let field_min = i64::from(p.expand_field_min);
    let e = &mut prod.exp;
    let range = if part == 1 { 0..8 } else { 8..16 };
    for &(_, b) in e.top[range].iter().filter(|t| t.1 != usize::MAX) {
        e.n_top += 1;
        let c = block_center(b);
        let field = ore_within(c, 10);
        e.most_field = e.most_field.max(field);
        if field < field_min {
            e.n_small += 1;
            continue;
        }
        // ft/e-macro (weakness 3): only fields on our side of the map,
        // nearer ones first (p1 smoke: the early expansion went for a field
        // by the enemy base; both MCVs died on the way).
        let eb = enemy_base(world);
        let side = eb == 0 || world.home == 0 || crate::econ_e::our_side((cx(world.home), cy(world.home)), (cx(eb), cy(eb)), (cx(c), cy(c)), i64::from(p.expand_side_pct));
        if !side || !crate::base::layout::expansion_site_ok(world, c, eb) {
            e.n_danger += 1;
            continue;
        }
        let xy = crate::squad::xy(c);
        let danger = d.total(xy.0, xy.1) + d.along(home, xy) / 4 + crate::util::dist(c, world.home) * i64::from(p.expand_dist_weight);
        e.least_danger = e.least_danger.min(danger);
        if let Some(score) = econ::expand_field_score(field, field_min, danger, i64::from(p.expand_danger_most)) {
            if score > e.best.0 {
                e.best = (score, c, field);
            }
        } else {
            e.n_danger += 1;
        }
    }
    if part == 1 {
        e.next = 2;
        prof!("pe.fields1");
        return;
    }
    e.next = 0;
    let (why, best, n_top, n_small, n_danger, least_danger, most_field) = (e.why, e.best, e.n_top, e.n_small, e.n_danger, e.least_danger, e.most_field);
    charge(COST_STEP * 16 * 30);
    prof!("pe.fields");
    let cost = i64::from(type_info(prod.mcv_ty).cost) + i64::from(prod.role_cost[B_REFINERY as usize]);
    let pays = best.1 != 0 && expand_pays(best.2, cost, prod.trip.max(8), 6, i64::from(prod.harv_have.min(2)), i64::from(p.expand_payback));
    prod.expand_ok = pays;
    if pays {
        let moved2 = (prod.expand_field != 0).then(|| dist2(prod.expand_field, best.1));
        match econ::expand_site_step(moved2, prod.expand_site != 0 && !is_bad(prod, prod.expand_site), prod.expand_field_probes, EXPAND_FIELD_PROBES) {
            SiteStep::Keep => {}
            SiteStep::NewField => {
                prod.expand_field = best.1;
                prod.expand_site = 0;
                prod.expand_probe = 0;
                prod.expand_field_probes = 0;
                prod.expand_parts = EXPAND_PARTS;
            }
            SiteStep::Probe => {
                prod.expand_site = 0;
                prod.expand_parts = EXPAND_PARTS;
            }
            SiteStep::GiveUp => {
                // No deploy site by this field after every probe: the next
                // check takes another.
                prod.expand_no_site[prod.expand_no_site_at % 4] = prod.expand_field;
                prod.expand_no_site_at += 1;
                prod.expand_field = 0;
                prod.expand_site = 0;
                prod.expand_parts = 0;
                prod.expand_ok = false;
                prod.next_expand_check = frame + 30;
            }
        }
    }
    Line::new()
        .text("SC expand f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("why", i64::from(why))
        .kv("top", n_top)
        .kv("small", n_small)
        .kv("danger", n_danger)
        .kv("most_field", most_field)
        .kv("least_danger", if least_danger == i64::MAX { -1 } else { least_danger })
        .kv("best_field", best.2)
        .kv("pays", i64::from(pays))
        .kv("site", i64::from(prod.expand_site != 0))
        .kv("money", prod.money)
        .kv("lost", i64::from(prod.expand_lost_ask))
        .kv("sites", i64::from(prod.expand_sites))
        .kv("nosite", prod.expand_no_site_at as i64)
        .log();
}

/// Marks the blocks whose middle lies within `reach` cells of `cell`
/// (strictly within when `strict`: the r6 yard test was `< 25`); returns
/// the blocks looked at.
fn mark_blocks(taken: &mut [bool; BLOCKS], cell: i64, reach: i64, strict: bool) -> i64 {
    let rb = reach / OB + 1;
    let (bx, by) = (cx(cell) / OB, cy(cell) / OB);
    let mut n = 0;
    let (x, y) = (cx(cell), cy(cell));
    for yy in (by - rb).max(0)..=(by + rb).min(GRID as i64 - 1) {
        for xx in (bx - rb).max(0)..=(bx + rb).min(GRID as i64 - 1) {
            let b = (yy as usize) * GRID + xx as usize;
            let d = block_d2(xx, yy, x, y);
            if d < reach * reach || (!strict && d == reach * reach) {
                taken[b] = true;
            }
            n += 1;
        }
    }
    n
}

const EXPAND_PARTS: i32 = 3;
/// A danger map this many frames old still serves Production (the squad
/// builds one in its own phases; units move about a cell in 30 frames).
const DANGER_REUSE: i32 = 60;
/// Probe rounds (12 footprints each, 6 cover both distances) by one field
/// before it is given up.
const EXPAND_FIELD_PROBES: i32 = 6;
/// An economic expansion bids at least this (over power and refineries, 90).
const EXPAND_BID_FLOOR: i32 = 91;

/// VERA `expansion_ore_site`: only a field with a deployable cell beside
/// it (r4-mcv1: the site 5 cells in was ore, refused 17 times). Off the
/// ore, on the home side. 12 footprints a check (each reads 84 cell
/// values; 48 at once cost the frame up to 64% in r4-mcv4), 4 a think
/// (r5-fix), the next check going on where this one stopped, 8 then 13
/// cells from the field.
fn expand_probe_part(prod: &mut Prod, world: &WorldView) {
    let probe = prod.expand_probe;
    let part = EXPAND_PARTS - prod.expand_parts;
    prod.expand_parts -= 1;
    let step = if probe % 2 == 0 { 8 } else { 13 };
    let at = footprint_site(prod, toward(prod.expand_field, world.home, step), 6, 4, (probe / 2) * 12 + part * 4);
    if at != 0 {
        prod.expand_site = at;
        prod.expand_parts = 0;
        prod.expand_sites += 1;
    } else if prod.expand_parts == 0 {
        prod.expand_field_probes += 1;
    }
    if prod.expand_parts == 0 {
        prod.expand_probe = (probe + 1) % 6;
    }
}

/// ft/j-place J-10 (the economic move gate): the only yard should move
/// to the expansion field (its MCV cell) when the home ore is running out
/// (an expansion reason 1-3, under a load per harvester left by the
/// refineries), a field that pays has a deploy site at least 15 cells
/// off, and a new MCV is out of reach (money under its cost, none out or
/// queued). `(yard handle, site)`.
pub fn relocate_wish(prod: &Prod, world: &WorldView) -> Option<(i64, i64)> {
    if cfg!(feature = "jtest") && prod.yards == 1 && world.frame >= 300 && !world.own_units().iter().any(|u| type_info(u.ty).has(F_MCV)) {
        // The move itself (pack, drive, deploy), to a clear site 12 cells
        // up-left of the yard.
        let yard = world.own_bld[..world.own_bld_len].iter().find(|b| type_info(b.ty).has(F_YARD))?;
        let site = footprint_site(prod, crate::util::cell_at(cx(yard.cell) - 12, cy(yard.cell) - 12), 8, 24, 0);
        return (site != 0).then_some((yard.handle, site));
    }
    if prod.yards != 1 || prod.mcv_ty == 0 || !expansion_pays(prod) || !(1..=3).contains(&prod.expand_why) {
        return None;
    }
    if prod.money >= i64::from(type_info(prod.mcv_ty).cost) || prod.fq[K_VEHICLE as usize][0] == prod.mcv_ty {
        return None;
    }
    if prod.ore_near >= i64::from(prod.harv_have.max(1)) * 1000 {
        return None;
    }
    if world.own_units().iter().any(|u| type_info(u.ty).has(F_MCV)) {
        return None;
    }
    let yard = world.own_bld[..world.own_bld_len].iter().find(|b| type_info(b.ty).has(F_YARD))?;
    (crate::util::dist(yard.cell, prod.expand_site) >= 15).then_some((yard.handle, prod.expand_site))
}

/// A single yard counts as at risk this long after a raid on it.
const RAID_YARD_FRAMES: i32 = 4500;
const RAID_YARD_VALUE: i64 = 1500;

/// The MCV the vehicle factory should take, and its bid (`econ::mcv_want`).
fn mcv_choice(prod: &mut Prod, world: &WorldView, yards: i32, frame: i32) -> Option<(u8, i32)> {
    let p = p();
    let out = world.own_units().iter().any(|u| type_info(u.ty).has(F_MCV)) || (prod.mcv_ty != 0 && prod.fq[K_VEHICLE as usize][0] == prod.mcv_ty);
    if out || prod.mcv_ty == 0 {
        return None;
    }
    let expand = expansion_pays(prod);
    let at_risk = prod.yard_hurt || (prod.raid_frame > 0 && frame - prod.raid_frame <= RAID_YARD_FRAMES);
    let spare = econ::wants_spare_yard(frame, yards, p.most_yards, prod.money, i64::from(p.yard_credits), at_risk, p.spare_frame);
    // r6: an expansion the economy needs (not just surplus) bids as
    // economy, under harvesters.
    match econ::mcv_want(yards, out, prod.mcv_ty != 0, expand, spare) {
        Some((MCV_EXPAND, _)) if (1..=3).contains(&prod.expand_why) => Some((MCV_EXPAND, 88)),
        w => w,
    }
}

/// r6-fix: Production's slow step, on its own frame of the think cycle
/// (phase 27): the harvesters' threat check every `harv_check_frames`,
/// else a due expansion check (each builds or reuses the danger map; in
/// the think they took its peak to 44-53% of the budget). One a step:
/// the expansion check waits a step for the harvesters.
pub fn slow_step(prod: &mut Prod, world: &WorldView, exec: &mut Exec, frame: i32, s: usize) {
    let p = p();
    prod.slow_prof = 0;
    prod.prof_n = [0; 4];
    if frame >= prod.next_harv_check {
        prod.next_harv_check = frame + p.harv_check_frames.max(60);
        prod.slow_prof |= 1 << 5;
        prod.harvest_scan = None;
        let scan = slot::HarvestScan { generation: world.frame, next: 0, steered: 0 };
        harvester_safety(prod, world, exec, frame, s, scan);
        prof!("ps.harv");
    } else if prod.expand_check_due {
        prod.expand_check_due = false;
        prod.slow_prof |= 1 << 3;
        expansion_check(prod, world, frame, s);
        prof!("ps.exp");
    } else if prod.danger_wanted && crate::squad::danger_recent(s, frame, DANGER_REUSE).is_none() {
        prod.slow_prof |= 1 << 2;
        prod.prof_n[2] += 1;
        let _ = crate::squad::danger(world, s, frame);
        prod.danger_wanted = false;
        prof!("ps.dng");
    }
    if p.prof_log != 0 && prod.slow_prof != 0 {
        Line::new()
            .text("SC pf2 f=")
            .num(i64::from(frame))
            .kv("seat", s as i64)
            .kv("m", i64::from(prod.slow_prof))
            .kv("thr", i64::from(prod.prof_n[0]))
            .kv("safe", i64::from(prod.prof_n[1]))
            .kv("dng", i64::from(prod.prof_n[2]))
            .kv("exp", i64::from(prod.prof_n[3]))
            .kv("en", world.en_len as i64)
            .log();
    }
}

fn harvest_idle(prod: &mut Prod, world: &WorldView, exec: &mut Exec, frame: i32, s: usize, start: usize) {
    let mut fields = None;
    // Resume at the first unsearched truck. Each safe_ore search
    // scans nearby blocks and the refinery fields before returning.
    for (i, u) in world.own_units().iter().enumerate().skip(start) {
        if !type_info(u.ty).has(F_HARVESTER) || u.moving || u.carried || u.hp <= 0 {
            continue;
        }
        // Sleep, Guard, AreaGuard, Stop: idle (Harvest is 10).
        if !matches!(u.mission, 0 | 5 | 11 | 13) {
            continue;
        }
        if !crate::breaker::admit(145_000) {
            prod.late_idle = Some((world.frame, i));
            return;
        }
        let at = safe_ore(prod, world, u.cell, frame, s, false, fields.get_or_insert_with(|| OreFields::new(world)));
        if at != 0 {
            exec.issue(u.handle, Command::Harvest, at, frame, false);
            prod.harvest_orders += 1;
        }
    }
}

/// P0 continuation. Freeze selected types and costs before sending any.
/// No yield between a host result and its accounting.
pub fn drain(prod: &mut Prod, world: &WorldView, me: House, s: usize, frame: i32) {
    let live = slot::current(prod.generation, world.frame, prod.released, frame);
    while prod.purchase_next.next < 6 {
        let Some(q) = slot::claim_queue(&mut prod.purchase_next, live, || crate::commit::room(25_000)) else {
            if !live { sample!("expired_buy", frame - prod.released); }
            return;
        };
        let Purchase { ask_id, ty, cost, priority, start, head } = prod.purchases[q];
        if ty == 0 { continue; }
        let kind = QKIND[q];
        if frame != prod.purchase_frame {
            // Recheck only the selected type and its queue. Re-running
            // read_factories here could toggle the primary a second time.
            let props = FACTORY_PROPS[kind as usize].map(|p| p.0);
            let mut queue = [0; 4];
            charge(COST_GET * 2 + crate::exec::COST_ROW_PROP * 4);
            if get_many(&[me.0], &props, &mut queue).is_err() { continue; }
            let Ok(cash) = get(me, Prop::Money) else { continue };
            let buildable = Find::types(TypeRef(ty)).seen_by(me).where_prop(Prop::Buildable, Op::Eq, 1).first() == ty;
            charge(COST_FIND_PAGE + COST_FIND_ROW);
            if !slot::can_resume(q, head, start, cash, queue, buildable) || spend::holding(s) { continue; }
            if kind == K_VEHICLE && prod.purchase_factory != 0 {
                let factory = Techno(prod.purchase_factory);
                charge(COST_GET * 2);
                if get(factory, Prop::Owner) != Ok(me.0) || get(factory, Prop::Health).unwrap_or(0) <= 0 { continue; }
            }
        }
        if kind >= K_INFANTRY && !prod.ledger.reserve(ask_id, ty, frame) { continue; }
        if kind == K_VEHICLE && prod.purchase_factory != 0 && prod.post_primary == 0
            && let Some(home) = crate::operations::bunker::factory_in_zone(world, world.home_zone)
            && select_vehicle_factory(me, home, prod.purchase_factory) {
            prod.post_primary = prod.purchase_factory;
            prod.j_primary_set = prod.post_primary;
        }
        let submitted = order(me, &Order::queue_production(TypeRef(ty)));
        #[cfg(not(feature = "play"))]
        prod_log::submitted(s, q, submitted);
        if submitted {
            if prod.fq[kind as usize][0] == 0 {
                prod.heads[kind as usize] = slot::Head { ty, priority, reserve: false };
            }
            prod.spent += cost;
            crate::econ_e::note(&mut prod.e, kind, class(ty).role, ty == prod.harv_ty || ty == prod.mcv_ty, prod.tech_count, cost);
            match kind {
                K_BUILDING | K_DEFENSE => prod.started[class(ty).role as usize] += 1,
                _ => {
                    prod.ledger.commit(me.0, kind, ty, ask_id, frame);
                    prod.units_started[kind as usize] += 1;
                    if kind == K_VEHICLE {
                        prod.spent_vehicles += cost;
                    }
                    if ty == prod.harv_ty {
                        prod.harv_started += 1;
                    } else if ty == prod.mcv_ty {
                        prod.mcv_started += 1;
                        prod.expands += i32::from(prod.next_mcv == MCV_EXPAND);
                        prod.e.early_expands += i32::from(prod.next_mcv == MCV_EXPAND && prod.expand_why == crate::econ_e::WHY_EARLY);
                    } else if ask_id != 0 {
                        prod.asked_started += 1;
                    }
                }
            }
        }
    }

    if prod.sale_next.is_some() && crate::commit::room(130_000) {
        sell_dying(prod, world, me, s);
    }
}

fn sell_dying(prod: &mut Prod, world: &WorldView, me: House, s: usize) {
    use crate::base::layout as lay;
    let hp_pct = p().sell_hp_pct;
    let blds = &world.own_bld[..world.own_bld_len];
    // ft/j-place J-02 (H18): no yard, no sale (the money cannot be spent);
    // no plant sold while defenses draw power; never the last factory of
    // a kind; never a tank bunker.
    let yards = blds.iter().filter(|b| type_info(b.ty).has(F_YARD)).count();
    let def_power = blds.iter().any(|b| b.defense && lay::power_of(b.ty) < 0);
    let Some((version, cursor)) = prod.sale_next.as_mut() else { return };
    if *version != world.frame {
        *version = world.frame;
        *cursor = crate::commit::Cursor::EMPTY;
    }
    while cursor.next < blds.len() {
        if !cursor.take(crate::commit::room(150_000)) { return; }
        let b = &blds[cursor.next - 1];
        if b.hp <= 0 {
            continue;
        }
        // The reactor (explodes): sold under 25% with enemies on it, or
        // with an enemy engineer 4 cells off.
        if lay::is_reactor(b.ty) {
            let (u, d) = world.enemy_value_near(b.cell, 6, 100);
            let eng = crate::grid_build::nearby(world, cx(b.cell), cy(b.cell), 4)
                .map(|i| &world.en[i])
                .any(|e| dist2(e.cell, b.cell) <= 4 * 4 && lay::is_engineer(e.ty));
            if (b.hp < 25 && u + d > 0) || eng {
                if order(me, &Order::sell(&[Techno(b.handle)])) {
                    prod.sold += 1;
                    prod.j_reactor_sold += 1;
                    Line::new().text("SC place reactor_sold hp=").num(i64::from(b.hp)).kv("engineer", i64::from(eng)).text(" at ").cell(b.cell).log();
                }
            }
            continue;
        }
        if b.hp > hp_pct {
            continue;
        }
        // ft/c-engage C-01 guardrail 5: not a silo while its missile flies.
        if !crate::exec::sell_ok(world.me, b.ty, world.frame) {
            continue;
        }
        let (u, d) = world.enemy_value_near(b.cell, 6, 100);
        let own = world.own_value_near(b.cell, 6, 100);
        let yard = type_info(b.ty).has(F_YARD);
        let role = class(b.ty).role;
        let last_factory = matches!(role, B_BARRACKS | B_WARFACTORY | B_AIRFIELD | B_NAVAL_YARD) && blds.iter().filter(|x| class(x.ty).role == role).count() <= 1;
        // cap4 item 2 (vera20k battle-bunker-crew: selling a manned post
        // let its crew out): never a battle bunker or reactor with a crew.
        let held = yards == 0 || (def_power && lay::power_of(b.ty) > 0) || last_factory || lay::is_tank_bunker(b.ty) || crate::operations::bunker::manned(s, b.handle);
        if held {
            if econ::sell_dying(b.hp, i64::from(b.cost), u + d, own, yard, hp_pct) {
                prod.j_sell_held += 1;
            }
            continue;
        }
        if econ::sell_dying(b.hp, i64::from(b.cost), u + d, own, yard, hp_pct) {
            let one = [Techno(b.handle)];
            if order(me, &Order::sell(&one)) {
                prod.sold += 1;
                prod.sold_value += i64::from(b.cost) * i64::from(b.hp) / 200;
            }
        }
    }
    prod.sale_next = None;
}

/// MCVs (r4 fix; r4-mcv1: an expansion MCV stood on its ore field and was
/// refused 17 times, and with no yard left none was ever built again).
/// The opening MCV deploys where it stands. Any other drives to a site
/// first and deploys on it: a spare yard or a new yard (the last one fell)
/// at a cell `Placeable` answers for the yard type (any standing building
/// lends its build area), an expansion beside its field on clear, flat,
/// ore-free land (`econ::yard_footprint_ok`). A site refused twice, or not
/// reached in 12 moves, is marked bad and the next one taken; with no site
/// it falls back to deploying where it stands and moving 4 cells between
/// tries.
fn deploy_mcvs(prod: &mut Prod, world: &WorldView, exec: &mut Exec, me: House, yards: i32, frame: i32) {
    prod.mcv_pending = false;
    // ft/j-place: an MCV packed up to dodge is `base::evade`'s.
    // ft/j-place J-09: and the forward yard's MCV `forward_base`'s.
    let Some(&u) = world.own_units().iter().find(|u| type_info(u.ty).has(F_MCV) && !u.carried && u.hp > 0 && !crate::base::evade::holds(u.handle) && !crate::operations::forward_base::holds(u.handle)) else {
        prod.site_scan = SiteScan::EMPTY;
        return;
    };
    prod.prof |= 1 << 8;
    if u.handle != prod.mcv_handle {
        prod.mcv_handle = u.handle;
        prod.mcv_tries = 0;
        prod.mcv_next = 0;
        prod.mcv_site = 0;
        prod.mcv_site_tries = 0;
        prod.mcv_moves = 0;
        prod.mcv_anchor_here = false;
        prod.bad_sites = [0; 4];
        prod.expand_since = frame;
        prod.mcv_purpose = if world.own_bld_len == 0 && frame < 900 { MCV_OPENING } else { prod.next_mcv };
        if prod.mcv_purpose == MCV_EXPAND {
            prod.expand_site = prod.next_site;
        }
        mcv_log(prod, &u, "new", prod.mcv_site, yards, frame);
    }
    // The last yard fell on the way: a new one at home, unless the field
    // is nearer.
    if yards == 0
        && (prod.mcv_purpose == MCV_SPARE
            || (prod.mcv_purpose == MCV_EXPAND && (prod.expand_site == 0 || dist2(u.cell, prod.expand_site) > dist2(u.cell, world.home))))
    {
        prod.mcv_purpose = MCV_REBUILD;
        prod.mcv_site = 0;
        prod.mcv_moves = 0;
        mcv_log(prod, &u, "rebuild", 0, yards, frame);
    }
    // SAFETY: single-threaded module.
    let seen = unsafe { &mut *(&raw mut MCV_SEEN) };
    if frame - *seen >= 600 {
        *seen = frame;
        mcv_log(prod, &u, "seen", prod.mcv_site, yards, frame);
    }
    if frame < prod.mcv_next {
        return;
    }
    if prod.mcv_purpose == MCV_OPENING {
        if prod.mcv_tries == 0 {
            exec.issue(u.handle, Command::DeployMcv, 0, frame, true);
            prod.deploys += 1;
            prod.mcv_tries = 1;
            prod.mcv_next = frame + 150;
            return;
        }
        // Not where it stands: look around it.
        prod.mcv_purpose = MCV_REBUILD;
        prod.mcv_anchor_here = true;
    }
    if prod.mcv_purpose == MCV_EXPAND && !prod.mcv_anchor_here && frame - prod.expand_since > p().expand_timeout {
        // Too long on the way: deploy near where it is.
        prod.mcv_anchor_here = true;
        prod.mcv_site = 0;
        prod.mcv_moves = 0;
    }
    prof!("pm.pre");
    if prod.mcv_site == 0 {
        let Some(site) = mcv_site(prod, world, me, &u) else {
            // W1b: the scan goes on next frame (`mcv_step`).
            prod.mcv_pending = true;
            return;
        };
        prod.mcv_site = site;
        prof!("pm.site");
        prod.mcv_site_tries = 0;
        prod.mcv_moves = 0;
        if prod.mcv_site != 0 {
            prod.mcv_sites += 1;
            mcv_log(prod, &u, "site", prod.mcv_site, yards, frame);
        } else {
            // No site found: deploy here, or move 4 cells and try again.
            const WAYS: [(i64, i64); 8] = [(4, 0), (0, 4), (-4, 0), (0, -4), (3, 3), (-3, 3), (-3, -3), (3, -3)];
            if u.moving {
                return;
            }
            prod.mcv_fallbacks += 1;
            // ft/cap2 item 2: no deploy where it stands when that cell was
            // refused or does not read flat (J-11f: 54,83 is a slope).
            let here_ok = !is_bad(prod, u.cell) && footprint_ok_at(u.cell);
            if prod.mcv_tries % 2 == 0 || !here_ok {
                if prod.mcv_tries % 2 != 0 {
                    prod.mcv_tries += 1;
                }
                let (dx, dy) = WAYS[(prod.mcv_tries as usize / 2) % 8];
                exec.issue(u.handle, Command::Move, crate::util::cell_at(cx(u.cell) + dx, cy(u.cell) + dy), frame, true);
            } else {
                exec.issue(u.handle, Command::DeployMcv, 0, frame, true);
                prod.deploys += 1;
            }
            prod.mcv_tries += 1;
            prod.mcv_next = frame + 150;
            mcv_log(prod, &u, "fallback", 0, yards, frame);
            return;
        }
    }
    let site = prod.mcv_site;
    let d2 = dist2(u.cell, site);
    if d2 == 0 || (d2 <= 2 && !u.moving && prod.mcv_moves >= 3) {
        exec.issue(u.handle, Command::DeployMcv, 0, frame, true);
        prod.deploys += 1;
        prod.mcv_site_tries += 1;
        prod.mcv_next = frame + 150;
        if prod.mcv_site_tries > 2 {
            mark_bad(prod, site);
            // ft/j-place: what the refused foundation reads (74,58 probe).
            crate::base::layout::foot_debug(site);
        }
        mcv_log(prod, &u, "deploy", site, yards, frame);
        return;
    }
    if u.moving {
        prod.mcv_next = frame + 30;
        return;
    }
    if prod.mcv_moves >= 12 {
        mark_bad(prod, site);
        mcv_log(prod, &u, "unreached", site, yards, frame);
        return;
    }
    exec.issue(u.handle, Command::Move, site, frame, true);
    prod.mcv_moves += 1;
    prod.mcv_next = frame + 60;
}

/// ft/cap2 item 2: the engine refused `mcv`'s DeployMcv after taking it
/// (`reason` 7: the foundation is blocked - a slope, a unit that will not
/// leave; 0: it may not deploy now - a Terror Drone inside it). The cell
/// goes on the bad list and a new site is chosen at once.
pub fn mcv_refused(prod: &mut Prod, world: &WorldView, mcv: i64, reason: i64, frame: i32) {
    // ft/j-place J-09: the forward yard's MCV is `forward_base`'s.
    if mcv != prod.mcv_handle || crate::operations::forward_base::holds(mcv) {
        return;
    }
    let Some(&u) = world.own_units().iter().find(|u| u.handle == mcv) else { return };
    prod.mcv_refused += 1;
    prod.mcv_refused_cell = u.cell;
    let site = prod.mcv_site;
    mark_bad(prod, u.cell);
    if site != 0 && dist2(site, u.cell) > 4 {
        prod.mcv_site = site;
    }
    prod.mcv_anchor_here = true;
    prod.mcv_next = frame;
    prod.mcv_pending = true;
    mcv_log(prod, &u, if reason == 7 { "refused_blocked" } else { "refused" }, prod.mcv_site, prod.yards, frame);
}

fn mark_bad(prod: &mut Prod, site: i64) {
    prod.bad_sites[prod.bad_at % 4] = site;
    prod.bad_at += 1;
    prod.mcv_site = 0;
    prod.mcv_site_tries = 0;
    prod.mcv_moves = 0;
}

fn is_bad(prod: &Prod, cell: i64) -> bool {
    prod.bad_sites.iter().any(|&b| b != 0 && dist2(b, cell) <= 4)
}

/// Where the MCV `u` deploys (its cell then), by its purpose, or 0; `None`
/// while its `Placeable` scan is still going (W1b: one page a frame).
fn mcv_site(prod: &mut Prod, world: &WorldView, me: House, u: &crate::perception::OwnUnit) -> Option<i64> {
    // Near the base `Placeable` is exact; footprints read clear there can
    // still hold the army standing by the yard (r4-mcv3: 12 base sites
    // refused in a row).
    // W1b: one scan scores both ways (the two scans read the same cells,
    // same query); it was two scans of up to ~250k operations a page.
    let spare = prod.yards > 0;
    let in_base = |prod: &mut Prod| {
        let (at, nearest) = placeable_step(prod, world, me, world.home, 18, u.cell, spare)?;
        Some(if at != 0 { at } else { nearest })
    };
    Some(match prod.mcv_purpose {
        MCV_SPARE => in_base(prod)?,
        MCV_EXPAND if !prod.mcv_anchor_here && prod.expand_site != 0 => {
            if !is_bad(prod, prod.expand_site) { prod.expand_site } else { footprint_site(prod, prod.expand_site, 8, 16, 0) }
        }
        MCV_EXPAND => {
            let at = in_base(prod)?;
            if at != 0 { at } else { footprint_site(prod, u.cell, 10, 16, 0) }
        }
        MCV_REBUILD if !prod.mcv_anchor_here => {
            let (at, _) = placeable_step(prod, world, me, world.home, 14, u.cell, false)?;
            let at = if at != 0 { at } else { footprint_site(prod, if world.home != 0 { world.home } else { u.cell }, 10, 16, 0) };
            // ft/cap2 item 2: nothing by home: around the MCV itself.
            if at != 0 { at } else { footprint_site(prod, u.cell, 10, 16, 0) }
        }
        // ft/cap2 item 2: after a refusal look farther (the 16 nearest
        // footprints of 54,83 were all slopes).
        _ if prod.mcv_refused_cell != 0 => footprint_site(prod, u.cell, 14, 48, 0),
        _ => footprint_site(prod, u.cell, 10, 16, 0),
    })
}

/// p0/sc-port W1b: the MCV's `Placeable` scan (the best yard site within
/// `radius` of `anchor` - the MCV's cell: the foundation's top left +
/// (1, 1) - a spare by `econ::spare_site_score`, else the nearest to
/// `from`; one scan gives both) across frames: its query key,
/// the cursor, pages read, the bests so far; `ready`: done, its result
/// waits for the next call (so the footprint fallback after it gets a
/// frame of its own).
#[derive(Clone, Copy)]
struct SiteScan {
    active: bool,
    ready: bool,
    /// W1c: (anchor, radius, spare, yard type), without the MCV's cell: a
    /// moving MCV's new cell (read at each tactics pass) restarted the
    /// scan from its first page (W1b review, suggestion 6).
    key: (i64, i64, bool, i64),
    /// W1c: the MCV's cell when the scan started: "nearest" is measured
    /// from there on every page.
    from: i64,
    after: i64,
    pages: i32,
    best: (i64, i64),
    nearest: (i64, i64),
}

impl SiteScan {
    const EMPTY: Self = Self { active: false, ready: false, key: (0, 0, false, 0), from: 0, after: 0, pages: 0, best: (0, 0), nearest: (0, 0) };
}

/// W1b: `placeable_sites` one page a call: `None` until the scan (up to 8
/// pages, as before) is done, then its `(spare-or-nearest, nearest)` on
/// the call after. Each page of this query costs up to about half the
/// frame budget (the engine's page limit), so two pages never share a
/// frame. The pages read the map on successive frames, not all on one.
fn placeable_step(prod: &mut Prod, world: &WorldView, me: House, anchor: i64, radius: i64, from: i64, spare: bool) -> Option<(i64, i64)> {
    if prod.yard_ty == 0 || anchor == 0 {
        return Some((0, 0));
    }
    let key = (anchor, radius, spare, prod.yard_ty);
    let ss = prod.site_scan;
    if ss.active && ss.key == key && ss.ready {
        prod.site_scan = SiteScan::EMPTY;
        return Some((ss.best.1, ss.nearest.1));
    }
    let mut ss = if ss.active && ss.key == key {
        ss
    } else {
        SiteScan { active: true, key, from, best: (i64::MAX, 0), nearest: (i64::MAX, 0), ..SiteScan::EMPTY }
    };
    let next = placeable_page(prod, world, me, anchor, radius, ss.from, spare, &mut ss);
    ss.pages += 1;
    if next == 0 || ss.pages >= 8 {
        ss.ready = true;
    } else {
        ss.after = next;
    }
    prod.site_scan = ss;
    None
}

/// One page of the `Placeable` scan into `ss`; the next position (0: done
/// or failed).
#[allow(clippy::too_many_arguments)]
fn placeable_page(prod: &Prod, world: &WorldView, me: House, anchor: i64, radius: i64, from: i64, spare: bool, ss: &mut SiteScan) -> i64 {
    let mut find = Find::cells()
        .near(Cell(anchor), (radius.clamp(0, 32) * 256) as i32)
        .of_type(TypeRef(prod.yard_ty))
        .seen_by(me)
        .where_prop(Prop::Placeable, Op::Eq, 1);
    let blds = &world.own_bld[..world.own_bld_len];
    let base = enemy_base(world);
    let (ex, ey) = if base != 0 { (cx(base) - cx(anchor), cy(base) - cy(anchor)) } else { (0, 0) };
    let o = ore();
    // W1b: the yards' cells once a page (was a pass over every own
    // building, with its type lookup, per cell); the same minimum.
    let mut yard_cells = [0i64; 16];
    let mut n_yards = 0;
    let mut many = false;
    if spare {
        for y in blds.iter().filter(|y| type_info(y.ty).has(F_YARD)) {
            if n_yards < yard_cells.len() {
                yard_cells[n_yards] = y.cell;
                n_yards += 1;
            } else {
                many = true;
            }
        }
    }
    let mut cells = [0i64; 64];
    let Ok((n, next)) = find.page(&mut cells, ss.after) else { return 0 };
    prof!("pm.page");
    charge(COST_FIND_PAGE + COST_FIND_ROW * n as i64);
    for &raw in &cells[..n] {
        let at = crate::util::cell_at(cx(raw) + 1, cy(raw) + 1);
        if is_bad(prod, at) {
            continue;
        }
        let near = dist2(at, from);
        if near < ss.nearest.0 {
            ss.nearest = (near, at);
        }
        let score = if spare {
            let nearest = if many {
                blds.iter().filter(|y| type_info(y.ty).has(F_YARD)).map(|y| dist2(y.cell, at)).min()
            } else {
                yard_cells[..n_yards].iter().map(|&c| dist2(c, at)).min()
            }
            .unwrap_or(i64::MAX / 4)
            .isqrt();
            let (bx, by) = (cx(at) / OB, cy(at) / OB);
            let ore_near = bx < GRID as i64 && by < GRID as i64 && o.val[(by as usize) * GRID + bx as usize] > 0;
            match econ::spare_site_score(cx(at) - cx(anchor), cy(at) - cy(anchor), ex, ey, nearest, ore_near, 10, radius) {
                Some(s) => s,
                None => continue,
            }
        } else {
            near
        };
        if score < ss.best.0 {
            ss.best = (score, at);
        }
    }
    charge(COST_STEP * 8 * n as i64);
    next
}

/// The nearest cell to `anchor` (rings 2 cells apart, out to `radius`, at
/// most `most` looked at) where a yard's footprint reads clear, flat and
/// ore-free (`econ::yard_footprint_ok`), or 0.
/// ft/j-place J-06: a yard deploy site near `anchor` (`footprint_site`).
pub fn footprint_site_pub(prod: &Prod, anchor: i64, radius: i64, most: i32) -> i64 {
    footprint_site(prod, anchor, radius, most, 0)
}

/// ft/j-place J-09: the same, the first `skip` sites passed over (a long
/// search spread over thinks).
pub fn footprint_site_from(prod: &Prod, anchor: i64, radius: i64, most: i32, skip: i32) -> i64 {
    footprint_site(prod, anchor, radius, most, skip)
}

/// ft/j-place J-09: the MCV type we build (0: none).
pub fn mcv_type(prod: &Prod) -> i64 {
    prod.mcv_ty
}

/// ft/j-place J-06: a naval ask is open (production wants a naval yard).
pub fn naval_wanted(prod: &Prod, frame: i32) -> bool {
    prod.ledger.asks().iter().any(|a| a.count > 0 && a.until > frame && class(a.ty).kind == K_NAVAL)
}

fn footprint_site(prod: &Prod, anchor: i64, radius: i64, most: i32, skip: i32) -> i64 {
    prof!("pm.foot0");
    if anchor == 0 {
        return 0;
    }
    let (ax, ay) = (cx(anchor), cy(anchor));
    let mut looked = 0;
    let mut skipped = 0;
    let mut r = 0;
    while r <= radius {
        let mut dy = -r;
        while dy <= r {
            let mut dx = -r;
            while dx <= r {
                if dx.abs().max(dy.abs()) == r {
                    let at = crate::util::cell_at(ax + dx, ay + dy);
                    if !is_bad(prod, at) {
                        if skipped < skip {
                            skipped += 1;
                            dx += 2;
                            continue;
                        }
                        if looked >= most {
                            return 0;
                        }
                        looked += 1;
                        if footprint_ok_at(at) {
                            return at;
                        }
                    }
                }
                dx += 2;
            }
            dy += 2;
        }
        r += 2;
    }
    0
}

fn footprint_ok_at(at: i64) -> bool {
    let (x, y) = (cx(at) - 2, cy(at) - 2);
    if x < 1 || y < 1 {
        return false;
    }
    let props = [Prop::LandType.0, Prop::Ore.0, Prop::Obstructed.0, Prop::Height.0, Prop::Zone_Crusher.0];
    econ::yard_site(
        |dx, dy| crate::util::cell_at(x + dx, y + dy),
        |cells, out| {
            charge(50 + 10 * out.len() as i64);
            get_many(cells, &props, out).is_ok()
        },
        |cells, out| {
            charge(50 + 10 * out.len() as i64);
            get_many(cells, &[Prop::Height.0], out).is_ok()
        },
    )
}

/// The first `MCV_LOG_MOST` MCV decisions of a match: where it stands and
/// what it is doing (r4: an MCV never deployed for 9000 frames).
const MCV_LOG_MOST: i32 = 40;
static mut MCV_LOGS: i32 = 0;
static mut MCV_SEEN: i32 = 0;

fn mcv_log(prod: &Prod, u: &crate::perception::OwnUnit, what: &str, site: i64, yards: i32, frame: i32) {
    // SAFETY: single-threaded module.
    let n = unsafe { &mut *(&raw mut MCV_LOGS) };
    if *n >= MCV_LOG_MOST {
        return;
    }
    *n += 1;
    Line::new()
        .text("SC mcv f=")
        .num(i64::from(frame))
        .text(" ")
        .text(what)
        .kv("handle", u.handle)
        .kv("x", cx(u.cell))
        .kv("y", cy(u.cell))
        .kv("moving", i64::from(u.moving))
        .kv("mission", i64::from(u.mission))
        .kv("hp", i64::from(u.hp))
        .kv("tries", i64::from(prod.mcv_tries))
        .kv("site_x", cx(site))
        .kv("site_y", cy(site))
        .kv("yards", i64::from(yards))
        .kv("money", prod.money)
        .text(" for=")
        .text(MCV_NAMES[usize::from(prod.mcv_purpose.min(3))])
        .kv("bad", prod.bad_at as i64)
        .log();
}

// ------------------------------------------------- r5: harvester safety

/// Only the geometry is shared by idle trucks in this pass. Avoidance,
/// route danger and score still depend on the individual search.
struct OreFields {
    refs: [i64; 16],
    nr: usize,
    grid: Option<core::cell::Ref<'static, crate::shared_grid::Buf>>,
    cache: [Option<(i64, bool, i64, i64)>; 32],
}

impl OreFields {
    fn new(world: &WorldView) -> Self {
        let mut fields = Self {
            refs: [0; 16], nr: 0, grid: crate::grid_build::get(world), cache: [None; 32],
        };
        for b in &world.own_bld[..world.own_bld_len] {
            if class(b.ty).role == B_REFINERY {
                fields.refs[fields.nr] = b.cell;
                fields.nr += 1;
                if fields.nr == fields.refs.len() { break; }
            }
        }
        fields
    }

    fn field(&mut self, world: &WorldView, cell: i64, block: usize) -> (bool, i64, i64) {
        let slot = &mut self.cache[block % 32];
        if let Some((key, defended, trip, from)) = *slot && key == cell {
            return (defended, trip, from);
        }
        let defended = if let Some(grid) = &self.grid {
            grid.defense_near(cx(cell), cy(cell), 9)
        } else {
            world.enemy_buildings().iter().any(|e| e.defense && dist2(e.cell, cell) <= 81)
        };
        if defended {
            *slot = Some((cell, true, 0, 0));
            return (true, 0, 0);
        }
        let (d, from) = self.refs[..self.nr].iter()
            .map(|&r| (dist2(r, cell), r)).min().unwrap_or((0, 0));
        let trip = d.isqrt();
        *slot = Some((cell, defended, trip, from));
        (defended, trip, from)
    }
}

/// Ore to send a harvester to: the nearest block of 200+ within 40 cells
/// that is not avoided (a harvester was lost or chased there lately) and
/// not under an enemy defense (squad danger map; r4 losses 3.9 -> 8.2).
/// `may_build`: the danger map may be built here (the slow step); in the
/// think only a recent one is used (r6-fix: building it there was the
/// budget peak), and a harvester whose best ore needs one waits a think
/// for the slow step to build it.
fn safe_ore(prod: &mut Prod, world: &WorldView, from: i64, frame: i32, s: usize, may_build: bool, fields: &mut OreFields) -> i64 {
    let p = p();
    prod.prof_n[1] += 1;
    let o = ore();
    let (fx, fy) = (cx(from), cy(from));
    let (bx, by) = (fx / OB, fy / OB);
    let rb = 40 / OB + 1;
    let mut cands = [(i64::MAX, 0usize); 8];
    for yy in (by - rb).max(0)..=(by + rb).min(GRID as i64 - 1) {
        for xx in (bx - rb).max(0)..=(bx + rb).min(GRID as i64 - 1) {
            let b = (yy as usize) * GRID + xx as usize;
            if o.val[b] < 200 || frame < prod.ore_avoid[b] {
                continue;
            }
            // W1c: `dist2(block_center(b), from)` without packing a cell.
            let dd = block_d2(xx, yy, fx, fy);
            if dd > 40 * 40 {
                continue;
            }
            // Keep the 8 nearest.
            let mut at = cands.len();
            while at > 0 && dd < cands[at - 1].0 {
                at -= 1;
            }
            if at < cands.len() {
                for j in (at + 1..cands.len()).rev() {
                    cands[j] = cands[j - 1];
                }
                cands[at] = (dd, b);
            }
        }
    }
    charge(COST_STEP * (2 * rb + 1) * (2 * rb + 1));
    prof!("o.scan");
    // r6: also each refinery's own field (an expansion's included), and
    // the shortest trip wins: a refinery's field over ore far from every
    // refinery; remote ore (over `harv_remote` cells from a refinery) only
    // with a safe way there (danger map).
    let mut list = [0i64; 24];
    let mut n = 0;
    for &(dd, b) in &cands {
        if dd != i64::MAX {
            list[n] = block_center(b);
            n += 1;
        }
    }
    for &c in &prod.ref_ore[..prod.ref_n] {
        list[n] = c;
        n += 1;
    }
    let mut best = (i64::MAX, 0i64);
    let mut danger: Option<&crate::squad::logic::Danger> = None;
    for &c in &list[..n] {
        let b = ((cy(c) / OB) as usize).min(GRID - 1) * GRID + ((cx(c) / OB) as usize).min(GRID - 1);
        let (defended, trip, from_ref) = fields.field(world, c, b);
        charge(COST_STEP * (world.en_bld_len + fields.nr) as i64);
        if !econ::ore_block_ok(defended, prod.ore_avoid[b], frame) {
            continue;
        }
        let score = 2 * trip + dist2(c, from).isqrt();
        if score >= best.0 {
            continue;
        }
        if trip > i64::from(p.harv_remote) && from_ref != 0 {
            if danger.is_none() {
                danger = crate::squad::danger_recent(s, frame, DANGER_REUSE);
                if danger.is_none() {
                    if !may_build {
                        prod.danger_wanted = true;
                        return 0;
                    }
                    prod.prof_n[2] += 1;
                    danger = Some(crate::squad::danger(world, s, frame));
                }
            }
            let Some(d) = danger else { continue };
            let (a, z) = (crate::squad::xy(from_ref), crate::squad::xy(c));
            if d.total(z.0, z.1) + d.along(a, z) / 4 > i64::from(p.harv_route_danger) {
                prod.remote_refused += 1;
                continue;
            }
        }
        best = (score, c);
    }
    prof!("o.cands");
    best.1
}

/// p0/sc-port W1c: the enemy defenses' cells, for "a defense within `r`
/// cells" (`any(|e| e.defense && dist2(e.cell, c) <= r * r)` over the
/// enemy buildings, the same answer).
struct EnemyDefs {
    grid: Option<core::cell::Ref<'static, crate::shared_grid::Buf>>,
    xy: [(i64, i64); crate::perception::MAX_EN_BLD],
    n: usize,
}

impl EnemyDefs {
    fn of(world: &WorldView) -> Self {
        let mut d = Self { grid: crate::grid_build::get(world), xy: [(0, 0); crate::perception::MAX_EN_BLD], n: 0 };
        if d.grid.is_some() { return d; }
        for e in world.enemy_buildings() {
            if e.defense {
                d.xy[d.n] = (cx(e.cell), cy(e.cell));
                d.n += 1;
            }
        }
        d
    }

    fn near(&self, c: i64, r: i64) -> bool {
        let (x, y) = (cx(c), cy(c));
        if let Some(g) = &self.grid { return g.defense_near(x, y, r); }
        self.xy[..self.n].iter().any(|&(ex, ey)| (ex - x) * (ex - x) + (ey - y) * (ey - y) <= r * r)
    }
}

/// The ore block with ore nearest to `cell` within `r` cells (its
/// middle), or 0.
fn nearest_ore(cell: i64, r: i64) -> i64 {
    let o = ore();
    let rb = r / OB + 1;
    let (x, y) = (cx(cell), cy(cell));
    let (bx, by) = (x / OB, y / OB);
    let mut best = (i64::MAX, 0i64);
    for yy in (by - rb).max(0)..=(by + rb).min(GRID as i64 - 1) {
        for xx in (bx - rb).max(0)..=(bx + rb).min(GRID as i64 - 1) {
            let b = (yy as usize) * GRID + xx as usize;
            if o.val[b] < 200 {
                continue;
            }
            let d = block_d2(xx, yy, x, y);
            if d <= r * r && d < best.0 {
                best = (d, block_center(b));
            }
        }
    }
    charge(COST_STEP * (2 * rb + 1) * (2 * rb + 1));
    best.1
}

/// The Allied Ore Purifier's cost (rules; 2500 when unreadable).
fn purifier_cost() -> i64 {
    let mut buf = [0u8; 16];
    crate::params::parse_int(ini("GAOREP", "Cost", &mut buf)).filter(|&c| c > 0).map_or(2500, i64::from)
}

/// Ore near `cell` is avoided for `harv_avoid_frames` (a harvester was
/// lost or chased there).
pub fn avoid_ore(prod: &mut Prod, cell: i64, frame: i32) {
    let (bx, by) = (cx(cell) / OB, cy(cell) / OB);
    for yy in (by - 2).max(0)..=(by + 2).min(GRID as i64 - 1) {
        for xx in (bx - 2).max(0)..=(bx + 2).min(GRID as i64 - 1) {
            prod.ore_avoid[(yy as usize) * GRID + xx as usize] = frame + p().harv_avoid_frames;
        }
    }
}

/// The enemy that can threaten a harvester, read once a check (r6-fix:
/// each harvester's check walked every enemy with its type, weapon and
/// speed lookups, ~22k operations a harvester): armed ground-hitting
/// units (x, y, reach, cells a kiloframe, value, air) and defenses
/// (x, y, value).
struct Threats {
    grid: Option<core::cell::Ref<'static, crate::shared_grid::Buf>>,
    kspeed: i64,
    units: [(i64, i64, i64, i64, i64, bool); 96],
    n: usize,
    defs: [(i64, i64, i64); 64],
    nd: usize,
}

impl Threats {
    fn read(world: &WorldView) -> Self {
        let mut t = Threats { grid: crate::grid_build::get(world), kspeed: world.kspeed, units: [(0, 0, 0, 0, 0, false); 96], n: 0, defs: [(0, 0, 0); 64], nd: 0 };
        if let Some(g) = &t.grid {
            t.n = usize::from(g.en.threats.min(96));
            t.nd = usize::from(g.bld.threats.min(64));
            // Preserve first-use kind cache charges on this layer.
            for (i, e) in world.enemy_units().iter().enumerate() {
                let rank = g.en.threat_rank[i];
                if rank > 96 { break; }
                if rank != 0 { crate::squad::kinds::kind(e.ty); }
            }
            charge(COST_STEP * 3 * (world.en_len + world.en_bld_len) as i64);
            return t;
        }
        for e in world.enemy_units() {
            if t.n >= t.units.len() {
                break;
            }
            let ti = type_info(e.ty);
            // cap3: what its current weapon hits.
            if !e.armed || e.hits & crate::logic::HIT_GROUND == 0 {
                continue;
            }
            let reach = crate::squad::kinds::kind(e.ty).reach(5);
            t.units[t.n] = (cx(e.cell), cy(e.cell), reach, world.kspeed * i64::from(ti.speed), i64::from(e.value), e.air);
            t.n += 1;
        }
        for b in world.enemy_buildings() {
            if t.nd >= t.defs.len() {
                break;
            }
            if b.defense {
                let fire = i64::from(world.enemies[b.owner as usize].fire_pct);
                t.defs[t.nd] = (cx(b.cell), cy(b.cell), i64::from(b.cost) * i64::from(b.hp) / 100 * fire / 100);
                t.nd += 1;
            }
        }
        charge(COST_STEP * 3 * (world.en_len + world.en_bld_len) as i64);
        t
    }

    /// Enemy value that can fire on a harvester at `cell` within
    /// `harv_flee_eta` frames (r6: by arrival time, speed x distance less
    /// weapon reach; r5 counted only enemies within 7 cells, and robot
    /// tanks and Grizzlies caught harvesters before they fled), plus enemy
    /// defenses within 9 cells; and whether aircraft are among them.
    fn at(&self, cell: i64) -> (i64, bool) {
        let horizon = i64::from(p().harv_flee_eta);
        let (x, y) = (cx(cell), cy(cell));
        let (mut value, mut air) = (0i64, false);
        if let Some(g) = &self.grid {
            charge(COST_STEP * (self.n + self.nd) as i64);
            return g.threats_at(x, y, self.kspeed, horizon);
        }
        for &(ex, ey, reach, per_kframe, v, a) in &self.units[..self.n] {
            let d2 = (ex - x) * (ex - x) + (ey - y) * (ey - y);
            if d2 > 40 * 40 {
                continue;
            }
            if econ::arrival_frames(d2.isqrt(), reach, per_kframe) <= horizon {
                value += v;
                air |= a;
            }
        }
        for &(dx, dy, v) in &self.defs[..self.nd] {
            if (dx - x) * (dx - x) + (dy - y) * (dy - y) <= 9 * 9 {
                value += v;
            }
        }
        charge(COST_STEP * (self.n + self.nd) as i64);
        (value, air)
    }
}

pub fn resume_harvest(prod: &mut Prod, world: &WorldView, exec: &mut Exec, frame: i32, s: usize) {
    if let Some(scan) = slot::HarvestScan::resume(&mut prod.harvest_scan, world.frame, || crate::breaker::admit(200_000)) {
        harvester_safety(prod, world, exec, frame, s, scan);
    }
}

/// Harvesters under threat outside the base go back to the nearest
/// refinery and their ore is avoided (r6: the home guard is asked to
/// escort, and aircraft among the threat put AA over that refinery); one
/// working avoided, defended, or remote ore while a refinery's own field
/// has ore is sent to safe ore.
fn harvester_safety(prod: &mut Prod, world: &WorldView, exec: &mut Exec, frame: i32, s: usize, scan: slot::HarvestScan) {
    let p = p();
    let base_r = world.home_radius + 2;
    let mut steered = scan.steered;
    let mut refs = [0i64; 16];
    let mut nr = 0;
    for b in &world.own_bld[..world.own_bld_len] {
        if class(b.ty).role == B_REFINERY && nr < refs.len() {
            refs[nr] = b.cell;
            nr += 1;
        }
    }
    let mut threats: Option<Threats> = None;
    let mut defs: Option<EnemyDefs> = None;
    for (i, u) in world.own_units().iter().enumerate().skip(scan.next) {
        if !type_info(u.ty).has(F_HARVESTER) || u.carried || u.hp <= 0 {
            continue;
        }
        // Threat and guard searches scale with both armies. Stop before
        // touching cooldowns or issuing orders for this harvester.
        if !crate::breaker::admit(100_000) {
            prod.harvest_scan = Some(slot::HarvestScan { next: i, steered, ..scan });
            break;
        }
        let in_base = world.home != 0 && dist2(u.cell, world.home) <= base_r * base_r;
        let since = prod.fled.since(u.handle, frame);
        let (threat, air) = if in_base || since < p.harv_flee_cooldown {
            (0, false)
        } else {
            prod.prof_n[0] += 1;
            threats.get_or_insert_with(|| Threats::read(world)).at(u.cell)
        };
        let guard = if threat > 0 { world.own_value_near(u.cell, 7, 100) } else { 0 };
        if econ::harvester_flees(threat, guard, in_base, i64::from(p.harv_flee_value), u.hp, since, p.harv_flee_cooldown) {
            prod.fled.mark(u.handle, frame);
            avoid_ore(prod, u.cell, frame);
            let to = refs[..nr].iter().copied().min_by_key(|&r| dist2(r, u.cell)).unwrap_or(world.home);
            if to != 0 {
                exec.issue(u.handle, Command::Move, to, frame, true);
                prod.harv_fled += 1;
            }
            if threat - guard > prod.harv_threat_value || frame - prod.harv_threat_frame > 120 {
                prod.harv_threat_cell = u.cell;
                prod.harv_threat_value = threat - guard;
                prod.harv_threat_frame = frame;
            }
            if air {
                prod.harv_air_frame = frame;
                prod.aa_site = to;
                prod.harv_air_flee += 1;
            }
            continue;
        }
        // Harvesting (10) where it should not: elsewhere.
        if u.mission == 10 && !u.moving && steered < 4 {
            let (bx, by) = ((cx(u.cell) / OB) as usize, (cy(u.cell) / OB) as usize);
            let avoided = bx < GRID && by < GRID && frame < prod.ore_avoid[by * GRID + bx];
            let defended = defs.get_or_insert_with(|| EnemyDefs::of(world)).near(u.cell, 9);
            let trip = refs[..nr].iter().map(|&r| dist2(r, u.cell)).min().unwrap_or(0).isqrt();
            let remote = trip > i64::from(p.harv_remote) && prod.ref_n > 0;
            if (avoided || defended || remote) && crate::breaker::admit(145_000) {
                let at = safe_ore(prod, world, u.cell, frame, s, true, &mut OreFields::new(world));
                if at != 0 && dist2(at, u.cell) > 6 * 6 {
                    exec.issue(u.handle, Command::Harvest, at, frame, true);
                    prod.harv_steered += 1;
                    prod.harv_moved += i32::from(remote && !avoided && !defended);
                    steered += 1;
                }
            }
        }
    }
    charge(COST_STEP * 4 * world.own_len as i64);
}

// ---------------------------------------------- r5: naval reach, asks

/// ft/ops-bound: `naval_reach` as a job of single probes, so the think's
/// check (every 3,000 frames: up to 255,000 operations in one frame on an
/// 8-player map) can run ahead on light frames of the
/// same cycle (`naval_pre`) and the think finishes what is left. Same
/// probes in the same order, the same result: the zone probes around home,
/// then each enemy base's rings as `squad::logic::approach` (a ring's cell
/// is probed only when nearer `from` than the ring's best so far).
#[derive(Clone, Copy)]
pub struct NavalJob {
    /// The think frame it is for (0: none), and the snapshot's home.
    think: i32,
    home: i64,
    /// 1: zone probes, 2: enemy bases, 3: done.
    stage: u8,
    /// Zone probe: ring index and direction.
    zr: usize,
    zk: usize,
    zone: i64,
    /// Enemy, ring radius, direction, the ring's best distance so far
    /// (`found`: there is one).
    e: usize,
    r: i64,
    d: usize,
    found: bool,
    best: i64,
    result: i64,
}

impl NavalJob {
    /// All zero: `Prod` (in the seats' static) stays out of the wasm data
    /// segment.
    const EMPTY: Self = Self { think: 0, home: 0, stage: 0, zr: 0, zk: 0, zone: 0, e: 0, r: 0, d: 0, found: false, best: 0, result: 0 };
}

/// `squad::logic::approach`'s directions (unit vectors x 100).
const NAVAL_DIRS: [(i64, i64); 16] = [
    (100, 0), (92, 38), (71, 71), (38, 92), (0, 100), (-38, 92), (-71, 71), (-92, 38),
    (-100, 0), (-92, -38), (-71, -71), (-38, -92), (0, -100), (38, -92), (71, -71), (92, -38),
];
/// `naval_reach`'s `approach(base, 25, 8, ...)`: rings from 23 down while
/// above 9.
const NAVAL_R0: i64 = 23;
const NAVAL_RMIN: i64 = 9;
/// Operations of one ahead step (the engine's count, this call's own).
const NAVAL_OPS: i32 = 40_000;

/// One probe; false when the job is done.
fn naval_probe(j: &mut NavalJob, world: &WorldView) -> bool {
    use crate::squad::{cell, push::water, xy};
    match j.stage {
        1 => {
            let r = [6i64, 10, 14][j.zr];
            let a = j.zk as f64 * core::f64::consts::PI / 8.0;
            let (dx, dy) = ((r as f64 * libm_cos(a)) as i64, (r as f64 * libm_sin(a)) as i64);
            let z = water(crate::util::cell_at(cx(j.home) + dx, cy(j.home) + dy));
            if z >= 0 {
                j.zone = z;
                j.stage = 2;
                j.e = 0;
                j.r = NAVAL_R0;
                j.d = 0;
                j.found = false;
                return true;
            }
            j.zk += 1;
            if j.zk == 16 {
                j.zk = 0;
                j.zr += 1;
                if j.zr == 3 {
                    j.stage = 3;
                    j.result = 0;
                    return false;
                }
            }
            true
        }
        2 => {
            while j.e < world.enemies_len && world.enemies[j.e].base == 0 {
                j.e += 1;
            }
            if j.e >= world.enemies_len {
                j.stage = 3;
                j.result = 0;
                return false;
            }
            let base = world.enemies[j.e].base;
            let (t, from) = (xy(base), xy(j.home));
            let (dx, dy) = NAVAL_DIRS[j.d];
            let c = (t.0 + dx * j.r / 100, t.1 + dy * j.r / 100);
            if c.0 >= 1 && c.1 >= 1 {
                let dd = (c.0 - from.0) * (c.0 - from.0) + (c.1 - from.1) * (c.1 - from.1);
                if (!j.found || dd < j.best) && water(cell(c)) == j.zone {
                    j.found = true;
                    j.best = dd;
                }
            }
            j.d += 1;
            if j.d == 16 {
                j.d = 0;
                if j.found {
                    j.stage = 3;
                    j.result = base;
                    return false;
                }
                j.r -= 2;
                if !(j.r > NAVAL_RMIN && j.r > 0) {
                    j.e += 1;
                    j.r = NAVAL_R0;
                }
            }
            true
        }
        _ => false,
    }
}

fn naval_start(j: &mut NavalJob, world: &WorldView, think: i32) {
    *j = NavalJob { think, home: world.home, stage: if world.home == 0 { 3 } else { 1 }, ..NavalJob::EMPTY };
}

/// lib.rs, light phases before the think at `think` (split schedule): a
/// step of the naval check that think will make (`NAVAL_OPS` at most).
pub fn naval_pre(prod: &mut Prod, world: &WorldView, think: i32) {
    if think < prod.next_naval_check || prod.role_ty[B_NAVAL_YARD as usize] == 0 {
        return;
    }
    let j = &mut prod.naval;
    if j.think != think || j.home != world.home {
        naval_start(j, world, think);
    }
    let start = vera20k_sdk::budget_left();
    while j.stage != 3 && start - vera20k_sdk::budget_left() < NAVAL_OPS {
        naval_probe(j, world);
    }
}

/// The think's naval check: the job ahead when it is this think's (same
/// snapshot). Only the unsplit module may run the full search here.
fn naval_finish(j: &mut NavalJob, world: &WorldView, frame: i32) -> i64 {
    if j.think != frame || j.home != world.home {
        naval_start(j, world, frame);
    }
    while j.stage != 3 && naval_probe(j, world) {}
    j.think = 0;
    j.result
}

fn libm_cos(a: f64) -> f64 {
    libm_sin(a + core::f64::consts::FRAC_PI_2)
}

/// sin by a short series (no std in wasm): good to 1e-3 on [-pi, 2pi].
fn libm_sin(a: f64) -> f64 {
    let mut x = a % (2.0 * core::f64::consts::PI);
    if x > core::f64::consts::PI {
        x -= 2.0 * core::f64::consts::PI;
    }
    let x2 = x * x;
    x * (1.0 - x2 / 6.0 * (1.0 - x2 / 20.0 * (1.0 - x2 / 42.0 * (1.0 - x2 / 72.0))))
}

/// ft/i-special: the skipped types an ask may build (the IFV raids'
/// spies and engineers, FASTTRACK item 9).
fn ask_only(ty: i64) -> bool {
    let mut b = [0u8; 32];
    matches!(type_name(ty, &mut b), "SPY" | "ENGINEER" | "SENGINEER" | "YENGINEER")
}

/// ft/i-special: the buildable type of building role `role` (0: none).
pub fn role_type(prod: &Prod, role: u8) -> i64 {
    prod.role_ty.get(usize::from(role)).copied().unwrap_or(0)
}

/// ft/i-special: the best buildable unit of factory kind `kind` with any
/// of `roles` (by the prior efficiency), 0 none.
pub fn best_unit(prod: &Prod, kind: u8, roles: u8) -> i64 {
    prod.cands[..prod.cands_len].iter().filter(|c| c.kind == kind && c.roles & roles != 0).max_by_key(|c| c.eff).map_or(0, |c| c.ty)
}

/// cap4 item 4: the cheapest buildable tank-role vehicle not in `skip`
/// (the home core's main battle tank), 0 when none.
pub fn main_tank(prod: &Prod, skip: &[i64]) -> i64 {
    prod.cands[..prod.cands_len]
        .iter()
        .filter(|c| c.kind == K_VEHICLE && c.roles & R_TANK != 0 && !skip.contains(&c.ty))
        .min_by_key(|c| c.cost)
        .map_or(0, |c| c.ty)
}

/// ft/i-special: whether an ask for `ty` can be built now.
pub fn buildable(prod: &Prod, ty: i64) -> bool {
    ty != 0 && (prod.cands[..prod.cands_len].iter().any(|c| c.ty == ty) || prod.ask_only[..prod.ask_only_len].contains(&ty))
}

/// The type's name (rules section).
fn type_name(ty: i64, buf: &mut [u8; 32]) -> &str {
    name_of(NameKind::TechnoType, TypeRef(ty).id(), buf).unwrap_or("")
}

/// A ship type our naval yard builds (its `Prerequisite=` names the yard;
/// ships are not buildable before the yard stands, so the plan asks by
/// the rules).
fn ship_ours(prod: &Prod, ty: i64) -> bool {
    let yard = prod.role_ty[B_NAVAL_YARD as usize];
    if ty == 0 || yard == 0 {
        return false;
    }
    if prod.cands[..prod.cands_len].iter().any(|c| c.ty == ty) {
        return true;
    }
    let (mut nb, mut yb) = ([0u8; 32], [0u8; 32]);
    let name = type_name(ty, &mut nb);
    let yard_name = type_name(yard, &mut yb);
    let mut pb = [0u8; 96];
    let pre = ini(name, "Prerequisite", &mut pb);
    !yard_name.is_empty() && pre.split(',').any(|x| x.trim().eq_ignore_ascii_case(yard_name))
}

const SHIPS: [&str; 8] = ["DEST", "AEGIS", "DLPH", "CARRIER", "SUB", "HYD", "SQD", "DRED"];

/// The operations' asks (user 12-06: sized by opportunity, no fixed
/// minimums; they compete with the army's own bid, `econ::ask_bonus`):
/// snipers and IFVs by the enemy infantry within 40 cells of home; push
/// artillery (V3 unless the target's AA would eat the salvo, Prism
/// tanks) by the defenses at the nearest enemy base; an air plan while
/// the enemy's AA is weak against its base; naval plans (r5-fix, user
/// 12-06): strike ships against a base reachable from water, and ships
/// by role against enemy ships, subs, squids and aircraft over water, or
/// to screen our strike ships. Logs `SC asks`.
/// The squad asks every 900 frames, on their own think phase (r5 smoke3:
/// on the production think they made its frame 38.8% of the budget).
pub fn asks_step(prod: &mut Prod, world: &WorldView, frame: i32) {
    if frame >= prod.next_asks {
        prod.next_asks = frame + 900;
        squad_asks(prod, world, frame);
    }
}

fn squad_asks(prod: &mut Prod, world: &WorldView, frame: i32) {
    use crate::operations::{OP_NAVAL, OP_PUSH, OP_SNIPER};
    use crate::squad::kinds::type_named;
    if world.home == 0 {
        return;
    }
    let p = p();
    let have = |ty: i64| world.own_units().iter().filter(|u| u.ty == ty).count() as i32;
    let can = |prod: &Prod, ty: i64| ty != 0 && prod.cands[..prod.cands_len].iter().any(|c| c.ty == ty);
    let mut log = [0i32; 8];
    // Snipers + IFVs to carry them.
    let (snipe, fv) = (type_named("SNIPE"), type_named("FV"));
    if can(prod, snipe) {
        let inf: i64 = world.enemy_units().iter().filter(|e| e.category == 0 && !e.air && dist2(e.cell, world.home) <= 40 * 40).map(|e| i64::from(e.value)).sum();
        let n = econ::ask_count(inf, 1500, have(snipe), 2, 6);
        let pr = econ::ask_bonus(inf, 400, 20);
        log[0] = n;
        if n > 0 {
            ask(prod, snipe, n, pr, OP_SNIPER, frame);
            if can(prod, fv) {
                let m = (have(snipe) + n - have(fv)).max(0);
                if m > 0 {
                    prod.ledger.refresh(OP_SNIPER, 0, 2, fv, m, pr, frame);
                }
            }
        }
    }
    // Push artillery by the defenses at the nearest enemy base.
    let base = enemy_base(world);
    if base != 0 {
        let (mut targets, mut aa, mut value) = (0, 0, 0i64);
        for b in world.enemy_buildings().iter().filter(|b| dist2(b.cell, base) <= 14 * 14) {
            if b.defense {
                targets += 1;
                value += i64::from(b.cost);
            }
            if type_info(b.ty).hits & HIT_AIR != 0 {
                aa += 1;
            }
        }
        aa += world.enemy_units().iter().filter(|e| e.armed && e.hits & HIT_AIR != 0 && dist2(e.cell, base) <= 14 * 14).count() as i32;
        log[1] = targets;
        log[2] = aa;
        let pr = econ::ask_bonus(value, 500, 20);
        let v3 = type_named("V3");
        if can(prod, v3) {
            let n = (econ::v3_wanted(targets.min(6), aa, 1, 8) - have(v3)).max(0);
            log[3] = n;
            if n > 0 {
                ask(prod, v3, n, pr, OP_PUSH, frame);
            }
        }
        // Prism tanks: beams, nothing to intercept.
        let prism = type_named("SREF");
        if can(prod, prism) {
            let n = (econ::v3_wanted(targets.min(6), 0, 0, 8) - have(prism)).max(0);
            log[3] += n;
            if n > 0 {
                ask(prod, prism, n, pr, OP_PUSH, frame);
            }
        }
    }
    // Air plan: aircraft while the enemy's AA is weak against its base.
    let targets = world.enemies[..world.enemies_len].iter().map(|e| e.base_value).max().unwrap_or(0);
    let mut en_aa = 0i64;
    for e in world.enemy_units() {
        if e.armed && e.hits & HIT_AIR != 0 {
            en_aa += i64::from(e.value);
        }
    }
    for b in world.enemy_buildings() {
        if b.defense && type_info(b.ty).hits & HIT_AIR != 0 {
            en_aa += i64::from(b.cost) * i64::from(b.hp) / 100;
        }
    }
    prod.air_useful = econ::air_useful(en_aa, targets, i64::from(p.air_aa_weak_pct));
    if prod.air_useful {
        let best = prod.cands[..prod.cands_len].iter().filter(|c| c.kind == K_AIRCRAFT && c.eff >= SINK_MIN_EFF).max_by_key(|c| c.eff).map(|c| c.ty);
        if let Some(ty) = best {
            let n = econ::ask_count(targets, 3000, have(ty), 2, 8);
            log[4] = n;
            if n > 0 {
                ask(prod, ty, n, econ::ask_bonus(targets, 3000, 10), crate::operations::OP_AIR, frame);
            }
        }
    }
    // Naval plans.
    if prod.role_ty[B_NAVAL_YARD as usize] != 0 {
        let mut need = NavalNeed::default();
        for e in world.enemy_units() {
            if !e.armed || dist2(e.cell, world.home) > 40 * 40 {
                continue;
            }
            if class(e.ty).kind == K_NAVAL {
                let mut nb = [0u8; 32];
                let name = type_name(e.ty, &mut nb);
                if name == "SQD" {
                    need.squids += i64::from(e.value);
                } else if yes(name, "Underwater") {
                    need.subs += i64::from(e.value);
                } else {
                    need.ships += i64::from(e.value);
                }
            } else if e.air && (need.ships + need.subs + need.squids > 0 || prod.units_started[K_NAVAL as usize] > 0) && crate::squad::push::water(e.cell) >= 0 {
                need.air += i64::from(e.value);
            }
        }
        let mut tys = [0i64; SHIPS.len()];
        let mut roles = [0u8; SHIPS.len()];
        let mut n_ty = 0;
        for name in SHIPS {
            let ty = type_named(name);
            if ship_ours(prod, ty) {
                tys[n_ty] = ty;
                roles[n_ty] = naval_roles(name);
                n_ty += 1;
            }
        }
        // Attack: strike ships against a base reachable from water.
        let strike_value = if prod.naval_ok { targets } else { 0 };
        let mut fleet = 0i64;
        if strike_value > 0 {
            let sn = pick_naval(&roles[..n_ty], &NavalNeed { strike: strike_value, ..NavalNeed::default() });
            if let Some(i) = sn {
                let n = econ::naval_attack_count(true, strike_value, have(tys[i]));
                log[5] = n;
                fleet = i64::from(have(tys[i]) + n) * i64::from(type_info(tys[i]).cost);
                if n > 0 {
                    ask(prod, tys[i], n, econ::ask_bonus(strike_value, 1000, 20), OP_NAVAL, frame);
                }
            }
        }
        // Defense / sea control / the strike fleet's screen.
        need.escort = fleet;
        let total = need.ships + need.subs + need.squids + need.air + need.escort;
        if let Some(i) = pick_naval(&roles[..n_ty], &need) {
            let n = econ::naval_defense_count(total, have(tys[i]));
            log[6] = n;
            if n > 0 {
                ask(prod, tys[i], n, econ::ask_bonus(total, 500, 20), OP_NAVAL, frame);
            }
        }
    }
    log[7] = (en_aa / 100) as i32;
    prod.ask_log = log;
    Line::new()
        .text("SC asks f=")
        .num(i64::from(frame))
        .kv("snipe", i64::from(log[0]))
        .kv("def_tgts", i64::from(log[1]))
        .kv("def_aa", i64::from(log[2]))
        .kv("arty", i64::from(log[3]))
        .kv("air", i64::from(log[4]))
        .kv("air_ok", i64::from(prod.air_useful))
        .kv("en_aa", en_aa)
        .kv("targets", targets)
        .kv("nv_strike", i64::from(log[5]))
        .kv("nv_def", i64::from(log[6]))
        .kv("naval_ok", i64::from(prod.naval_ok))
        .log();
}


/// GIs (and other deployers) at home deploy while enemies are near and
/// get up once they are gone (r3: GIs never deployed; Abilities stay
/// native, so the module orders it).
pub fn deploy_infantry(prod: &mut Prod, world: &WorldView, exec: &mut Exec, frame: i32) {
    let p = p();
    if world.home == 0 {
        return;
    }
    let reach = (world.home_radius + 4) * (world.home_radius + 4);
    let near = i64::from(p.gi_deploy_range);
    // Guardian GIs (user 12-06): deployed at the core; with time before a
    // threat arrives (eta 150..900 frames), moved toward it and deployed
    // again, never past the base's edge.
    let threat = world
        .clusters()
        .iter()
        .filter(|c| c.eta_home >= 150 && c.eta_home <= 900)
        .max_by_key(|c| c.value)
        .map_or(0, |c| c.cell);
    let base = enemy_base(world);
    let mut asked = 0;
    let mut guard_i = 0i64;
    for u in world.own_units() {
        if asked >= 24 || u.carried || u.hp <= 0 || u.category != Category::Infantry as i8 {
            continue;
        }
        let c = class(u.ty);
        if !c.deployer || dist2(u.cell, world.home) > reach && !c.guard {
            continue;
        }
        if c.guard {
            let toward_cell = if threat != 0 { threat } else if base != 0 { base } else { world.home };
            let r = if threat != 0 { (world.home_radius - 1).clamp(2, 6) } else { 2 };
            let mut spot = toward(world.home, toward_cell, r);
            // ft/y-aa Y-05: air coming: the anti-air mid layer's spot, its
            // half moving only on its turn (leapfrog).
            let mid = crate::operations::air_defense::mid_spot(world.me, guard_i);
            if let Some((m, _)) = mid {
                spot = m;
            }
            // Spread them: alternate cells across the line.
            spot = crate::util::cell_at(cx(spot) + (guard_i % 3 - 1) * 2, cy(spot) + (guard_i / 3 % 3 - 1) * 2);
            guard_i += 1;
            let may_move = mid.is_none_or(|(_, turn)| turn);
            if u.moving || prod.toggled.since(u.handle, frame) < p.deploy_toggle_frames {
                continue;
            }
            asked += 1;
            charge(COST_GET);
            let deployed = get(Techno(u.handle), Prop::Deployed).unwrap_or(0) != 0;
            // Up and moving only when its spot moved well away (r5-fix:
            // hysteresis, the threat's side changes from think to think).
            let far = dist2(u.cell, spot) > if deployed { 6 * 6 } else { 3 * 3 };
            let (close, _) = world.enemy_value_near(u.cell, 8, 0);
            if far && close == 0 && (may_move || !deployed) {
                if deployed {
                    exec.issue(u.handle, Command::ToggleInfantryDeploy, 0, frame, false);
                    prod.toggled.mark(u.handle, frame);
                } else {
                    exec.issue(u.handle, Command::Move, spot, frame, false);
                }
            } else if !deployed {
                exec.issue(u.handle, Command::ToggleInfantryDeploy, 0, frame, false);
                prod.toggled.mark(u.handle, frame);
                prod.gi_deploys += 1;
            }
            continue;
        }
        if u.moving || prod.toggled.since(u.handle, frame) < p.deploy_toggle_frames {
            continue;
        }
        asked += 1;
        charge(COST_GET);
        let deployed = get(Techno(u.handle), Prop::Deployed).unwrap_or(0) != 0;
        let (threat, _) = world.enemy_value_near(u.cell, near, 0);
        let (around, _) = world.enemy_value_near(u.cell, near + 4, 0);
        if (!deployed && threat > 0) || (deployed && around == 0) {
            exec.issue(u.handle, Command::ToggleInfantryDeploy, 0, frame, false);
            prod.toggled.mark(u.handle, frame);
            if !deployed {
                prod.gi_deploys += 1;
            }
        }
    }
}

pub fn status(prod: &Prod, s: usize, frame: i32) {
    spend::status(s, frame);
    // ft/j-place: the placement lane's counters.
    Line::new()
        .text("SC place st f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("skip", i64::from(prod.j_skipped))
        .kv("refused", i64::from(prod.place_refused))
        .kv("exit_blocked", i64::from(prod.j_exit_blocked))
        .kv("primary", i64::from(prod.j_primary))
        .kv("exit_sold", i64::from(prod.j_exit_sold))
        .kv("reserve", prod.j_power.0)
        .kv("plant", prod.j_power.1)
        .kv("def_drain", prod.j_power.2)
        .kv("sell_held", i64::from(prod.j_sell_held))
        .kv("reactor_sold", i64::from(prod.j_reactor_sold))
        .kv("wall_posts", i64::from(prod.j_wall_posts))
        .kv("wall_sold", i64::from(prod.j_wall_sold))
        .kv("wall_subs", i64::from(prod.j_wall_subs))
        .log();
    let h = &prod.have_line();
    let o = ore();
    let ore_total: i64 = o.val.iter().map(|&v| i64::from(v)).sum();
    Line::new()
        .text("SC prod f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("money", prod.money)
        .kv("power", prod.power_out)
        .kv("drain", prod.power_drain)
        .kv("harv", i64::from(prod.harv_have))
        .kv("harv_want", i64::from(prod.harv_want))
        .text(" want=")
        .text(B_NAMES[prod.want as usize])
        .kv("factories", i64::from(prod.factories))
        .kv("wf_most", i64::from(prod.most_war_factories))
        .kv("banked", prod.bank.banked_frames)
        .kv("spent", prod.spent)
        .kv("income", prod.income.per_minute())
        .kv("ore", ore_total)
        .kv("yards", i64::from(prod.yards))
        .kv("vq", prod.fq[K_VEHICLE as usize][3] * 10 + i64::from(prod.fq[K_VEHICLE as usize][0] != 0))
        .kv("busy_banked", i64::from(if prod.busy_banked_since > 0 { frame - prod.busy_banked_since } else { 0 }))
        .log();
    Line::new()
        .text("SC prod2 f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("inf", i64::from(prod.units_started[K_INFANTRY as usize]))
        .kv("veh", i64::from(prod.units_started[K_VEHICLE as usize]))
        .kv("harv_built", i64::from(prod.harv_started))
        .kv("mcv", i64::from(prod.mcv_started))
        .kv("asked", i64::from(prod.asked_started))
        .text(" b=")
        .text(h)
        .kv("placed", i64::from(prod.placed))
        .kv("place_rf", i64::from(prod.place_refused))

        .kv("cancel", i64::from(prod.cancelled))
        .kv("sold", i64::from(prod.sold))
        .kv("harvest", i64::from(prod.harvest_orders))
        .kv("deploys", i64::from(prod.deploys))
        .kv("mcv_sites", i64::from(prod.mcv_sites))
        .kv("mcv_fb", i64::from(prod.mcv_fallbacks))
        .kv("mcv_refused", i64::from(prod.mcv_refused))
        .kv("yards_lost", i64::from(prod.yards_lost))
        .kv("yards_new", i64::from(prod.yards_new))
        .kv("gi", i64::from(prod.gi_deploys))
        .kv("scans", i64::from(o.scans))
        .log();
    Line::new()
        .text("SC prod3 f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("air", i64::from(prod.units_started[K_AIRCRAFT as usize]))
        .kv("naval", i64::from(prod.units_started[K_NAVAL as usize]))
        .kv("sink_fr", prod.sink_bank.banked_frames)
        .kv("sinking", i64::from(prod.sinking))
        .kv("guards", i64::from(prod.guards))
        .kv("guards_want", i64::from(prod.guards_want))
        .kv("harv_fled", i64::from(prod.harv_fled))
        .kv("harv_steer", i64::from(prod.harv_steered))
        .kv("naval_ok", i64::from(prod.naval_ok))
        .kv("aa_built", i64::from(prod.started[B_AA_DEFENSE as usize]))
        .kv("def_built", i64::from(prod.started[B_DEFENSE as usize]))
        .kv("money", prod.money)
        .log();
    Line::new()
        .text("SC prod4 f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("rate_early", prod.rate_early)
        .kv("rate", prod.rate_ema)
        .kv("trip", prod.trip)
        .kv("ore_near", prod.ore_near)
        .kv("why", i64::from(prod.expand_why))
        .kv("expands", i64::from(prod.expands))
        .kv("ref_fields", prod.ref_n as i64)
        .kv("moved", i64::from(prod.harv_moved))
        .kv("remote_rf", i64::from(prod.remote_refused))
        .kv("air_flee", i64::from(prod.harv_air_flee))
        .kv("lab_pays", i64::from(prod.lab_pays))
        .kv("surplus", i64::from(prod.surplus))
        .kv("surplus_fr", i64::from(prod.surplus_frames))
        .kv("lab", i64::from(prod.started[B_LAB as usize]))
        .kv("pur", i64::from(prod.started[B_PURIFIER as usize]))
        .log();    // ft/e-macro: army vs other spending (`econ_e`).
    Line::new()
        .text("SC econ_e f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("army_sp", prod.e.spent_army)
        .kv("other_sp", prod.e.spent_other)
        .kv("held", i64::from(prod.e.held))
        .kv("wf_wanted", i64::from(prod.e.wf_wanted))
        .kv("exp_early", i64::from(prod.e.early_expands))
        .kv("tank_picks", i64::from(prod.e.tank_picks))
        .kv("turtle", i64::from(prod.e.turtle))
        .kv("labs_turtle", i64::from(prod.e.labs_turtle))
        .kv("lab_ty", prod.role_ty[B_LAB as usize])
        .kv("lab_block", i64::from(prod.blocked_until[B_LAB as usize]))
        .log();
}

impl Prod {
    /// Buildings started per role, as digits separated by '/'.
    fn have_line(&self) -> HaveLine {
        let mut l = HaveLine { buf: [0; 64], len: 0 };
        for r in 1..B_ROLES {
            let mut n = self.started[r].clamp(0, 99) as u8;
            if n >= 10 {
                l.push(b'0' + n / 10);
                n %= 10;
            }
            l.push(b'0' + n);
            if r + 1 < B_ROLES {
                l.push(b'/');
            }
        }
        l
    }
}

struct HaveLine {
    buf: [u8; 64],
    len: usize,
}

impl HaveLine {
    fn push(&mut self, c: u8) {
        if self.len < self.buf.len() {
            self.buf[self.len] = c;
            self.len += 1;
        }
    }
}

impl core::ops::Deref for HaveLine {
    type Target = str;
    fn deref(&self) -> &str {
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}
