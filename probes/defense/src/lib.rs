//! `probe-defense.wasm`: fixed defences under bot orders (REPORT2 section 3,
//! the four "active focus fire" cases). One case and one arm per game, read
//! from `[StateCraft]` of the merged rules (a map copy, W5's
//! `make_probe_map.py`):
//!
//! - `DefCase=prism|aa|para|edge`, `DefArm=auto|order`;
//! - `DefDefender=<house index>` (default 1): the seat with that house index
//!   defends, every other bot seat attacks. Run the same file in both seats;
//! - `DefEnd=<frame>` (default 6000): the frame of the `summary` lines;
//! - `DefDropOff=<cells>` (default 3, `para`): the drop cell lies this far
//!   from the first AA tower toward the attacker;
//! - `DefLaunchEta=<frames>` (default 400, `aa`): the Harriers take off
//!   first; the paradrop is launched once their estimated arrival at the
//!   towers' 12-cell range is this many frames away (Harrier 32 leptons a
//!   frame plus 60 to take off; the plane, 37 a frame, spawned 330 to 480
//!   frames from that range in dev runs, its map edge varies), so both are
//!   in range together;
//! - `DefEdgeTower=GTGCAN|ATESLA` (default GTGCAN, `edge`): the defender's
//!   tower. GrandCannonWeapon's GrandCannonBall arcs (`Arcing=true`),
//!   PrismShot's InvisibleHigh does not; the probe reads both from the rules;
//! - `DefEdgeBand=a|b` (default `b`, `edge`): where the attacker's MCV
//!   deploys its yard (4x4) relative to the tower (GTGCAN 2x2, Range 15;
//!   ATESLA 1x1, Range 8). Distances are between foundation centres, the
//!   points `TechnoClass::InRange` measures (`in_range.rs`
//!   `object_get_coords`); on the non-arcing arm a building target adds
//!   `(width + height) * 64` = 512 leptons (`foundation_reach_leptons`,
//!   `0x006F7525`), the arcing arm adds nothing. Band `a`: centre 0.25 to
//!   1.75 cells beyond Range, nearest yard cell within Range; band `b`:
//!   centre beyond Range + 2 cells, nearest yard cell within Range (only on
//!   a diagonal; GTGCAN offset (13, 11) or (11, 13), never for ATESLA).
//!   Candidate sites need flat buildable land (Clear, Road, Rough) at the
//!   tower's height, no ore, no overlay, under the whole foundation.
//!
//! | Case | Defender (probe cheats) | Attacker | `order` arm |
//! | --- | --- | --- | --- |
//! | `prism` | 3 ATESLA, then 4 GAPOWR | 8 E2 (of the start units) Attack the main tower (the tower nearest the attacker's yard) from 13 cells; 1 HTNK follows from 15 cells once an E2 is within 8.5 cells of it (inside the prism's range) | `Attack`(3) main tower → HTNK whenever the tank is within 2,048 leptons (8 cells) of the main tower and the tower's `Target` is not the tank (at most every 15 frames) |
//! | `aa` | NAFLAK, NASAM, 2 GAPOWR | AMRADR, 2 ORCA; once the paradrop is ready the Harriers Attack the defender's yard, and AmericanParaDropSpecial is launched on the NAFLAK cell when their arrival estimate is `DefLaunchEta` frames | each AA tower `Attack`(3) the nearest ORCA within 12 cells (3,072 leptons, 3D: the engine's AA range check counts the height) when its `Target` is not an ORCA (at most every 10 frames) |
//! | `para` | NAFLAK, NASAM, 2 GAPOWR | AMRADR; AmericanParaDropSpecial `DefDropOff` cells from the NAFLAK | each AA tower `Attack`(3) a falling E1 (on the map, height above ground at least 216, just above the 208 of `HIGH_FLIGHT_THRESHOLD_LEPTONS`) within 12 cells (3D), the highest one no other tower is on, when its `Target` is not such a trooper (at most every 5 frames) |
//! | `edge` | `DefEdgeTower`, 2 GAPOWR (French) | no kit: the start MCV drives to a `DefEdgeBand` site and deploys there (the yard is the attacker's only building: the game ends when it dies, so the summary is emitted then) | `Attack`(3) the new yard; 300 frames later `ForceAttackCell`(21) on the yard's cell nearest the tower |
//!
//! The defender first sends its own start units (infantry and vehicles)
//! 14 cells behind its yard, away from the attack, so only the towers
//! fight. The defender binds `Fire` and `TargetChanged` to its tower types and
//! `TakeDamage` and `Killed` to the attacker's unit types (module-delivered
//! triggers, allowed for bots, RFC 0001 6j) and logs every record; it judges
//! nothing, the `summary` lines only count. Probe cheats as W5's kit
//! (`AddMoney`, `IgnorePrerequisites`, `InstantProduction`); superweapons
//! charge at their own pace (AmericanParaDropSpecial 4 minutes, about 3,600
//! frames). Pass criteria: `probes/README.md`.
//!
//! Line format: `DEF case=<case> arm=<arm> role=def|att ev=<event>
//! tick=<frame> key=value ...`.
#![cfg_attr(target_arch = "wasm32", no_std)]

pub use probe_kit::{Xy, dist2, isqrt};

/// Leptons per cell.
pub const CELL: i64 = 256;
/// Leptons per height level (`util/lepton.rs` `LEPTONS_PER_LEVEL`).
pub const LEVEL: i64 = 104;

/// The probe's scenario.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Case {
    None,
    Prism,
    Aa,
    Para,
    Edge,
}

impl Case {
    pub fn parse(s: &str) -> Self {
        match s {
            "prism" => Self::Prism,
            "aa" => Self::Aa,
            "para" => Self::Para,
            "edge" => Self::Edge,
            _ => Self::None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Prism => "prism",
            Self::Aa => "aa",
            Self::Para => "para",
            Self::Edge => "edge",
        }
    }
}

/// Control (`auto`: the towers pick their own targets) or experiment
/// (`order`: the bot orders them).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Arm {
    Auto,
    Order,
}

impl Arm {
    pub fn parse(s: &str) -> Self {
        if s == "order" {
            Self::Order
        } else {
            Self::Auto
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Order => "order",
        }
    }
}

/// Integer square root (floor) of a non-negative `i64`.
pub fn isqrt64(v: i64) -> i64 {
    if v <= 0 {
        return 0;
    }
    let mut x = v;
    let mut y = (x + 1) / 2;
    while y < x {
        x = y;
        y = (x + v / x) / 2;
    }
    x
}

/// Horizontal distance in leptons.
pub fn hdist(a: (i64, i64), b: (i64, i64)) -> i64 {
    let dx = a.0 - b.0;
    let dy = a.1 - b.1;
    isqrt64(dx * dx + dy * dy)
}

/// The centre of cell `c` in leptons.
pub const fn cell_center(c: Xy) -> (i64, i64) {
    (c.0 as i64 * CELL + CELL / 2, c.1 as i64 * CELL + CELL / 2)
}

/// The cell `d` cells from `from` toward `to` (`from` when they coincide).
pub fn along(from: Xy, to: Xy, d: i32) -> Xy {
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let len = isqrt(dx * dx + dy * dy);
    if len == 0 {
        return from;
    }
    (from.0 + dx * d / len, from.1 + dy * d / len)
}

/// A decimal integer (optional sign), `None` otherwise.
pub fn parse_int(s: &str) -> Option<i32> {
    let (neg, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };
    if digits.is_empty() || digits.len() > 9 {
        return None;
    }
    let mut v: i32 = 0;
    for b in digits.bytes() {
        if !b.is_ascii_digit() {
            return None;
        }
        v = v * 10 + i32::from(b - b'0');
    }
    Some(if neg { -v } else { v })
}

/// Index of the point of `pts` nearest `p` (ties: the first).
pub fn nearest(pts: &[(i64, i64)], p: (i64, i64)) -> Option<usize> {
    let mut best: Option<(i64, usize)> = None;
    for (i, &q) in pts.iter().enumerate() {
        let d = hdist(p, q);
        if best.is_none_or(|(b, _)| d < b) {
            best = Some((d, i));
        }
    }
    best.map(|(_, i)| i)
}

/// Edge geometry for an MCV cell `d` cells from the tower's origin cell
/// (the tower a `ts`x`ts` foundation, 2 for GTGCAN, 1 for ATESLA; the yard
/// a 4x4 one whose origin is the MCV cell minus (1, 1), `mcv_deploy.rs`
/// TryToDeploy), in quarter cells squared (16 times cells squared): the
/// distance between the foundation centres, the distance from the tower's
/// centre to the centre of the yard's nearest cell, and that cell's offset
/// from the yard's origin.
pub fn edge_geometry(d: Xy, ts: i32) -> (i32, i32, Xy) {
    // Centres in half cells: yard 2 * (d + 1), tower ts.
    let cx = 2 * (2 * d.0 + 2 - ts);
    let cy = 2 * (2 * d.1 + 2 - ts);
    let mut best = (i32::MAX, (0, 0));
    for j in 0..4 {
        for i in 0..4 {
            // Yard cell (i, j) centre: 2 * (d - 1 + i) + 1 half cells.
            let hx = 2 * (2 * d.0 - 1 + 2 * i - ts);
            let hy = 2 * (2 * d.1 - 1 + 2 * j - ts);
            let n = hx * hx + hy * hy;
            if n < best.0 {
                best = (n, (i, j));
            }
        }
    }
    (cx * cx + cy * cy, best.0, best.1)
}

/// The band of an MCV offset (`DefEdgeBand`) for a tower of size `ts` and
/// weapon Range `r` cells: `a` when the yard's centre lies beyond Range by
/// at least a quarter cell but inside Range + 1.75 cells (Range + 512
/// leptons is the yard's foundation bonus on the non-arcing arm); `b` when
/// the centre lies beyond Range + 2 cells; both need the nearest yard cell
/// within Range minus about an eighth of a cell.
pub fn edge_band(d: Xy, ts: i32, r: i32) -> Option<u8> {
    let (c16, n16, _) = edge_geometry(d, ts);
    if n16 > 16 * r * r - 2 * r {
        return None;
    }
    let lo = (4 * r + 1) * (4 * r + 1);
    let hi = (4 * r + 7) * (4 * r + 7);
    let b = (4 * r + 8) * (4 * r + 8) + 16;
    if c16 >= b {
        Some(b'b')
    } else if c16 > lo && c16 <= hi {
        Some(b'a')
    } else {
        None
    }
}

/// `isqrt(v) / 4` with two decimals: quarter cells squared to cells x 100.
pub fn q16_cells_x100(v: i32) -> i64 {
    isqrt64(i64::from(v) * 625)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        assert_eq!(Case::parse("para"), Case::Para);
        assert_eq!(Case::parse("x"), Case::None);
        assert_eq!(Case::Edge.name(), "edge");
        assert_eq!(Arm::parse("order"), Arm::Order);
        assert_eq!(Arm::parse(""), Arm::Auto);
        assert_eq!(parse_int("6000"), Some(6000));
        assert_eq!(parse_int("-3"), Some(-3));
        assert_eq!(parse_int("3x"), None);
        assert_eq!(parse_int(""), None);
    }

    #[test]
    fn geometry() {
        assert_eq!(isqrt64(0), 0);
        assert_eq!(isqrt64(2048 * 2048), 2048);
        assert_eq!(isqrt64(2048 * 2048 - 1), 2047);
        assert_eq!(hdist((0, 0), (3 * CELL, 4 * CELL)), 5 * CELL);
        assert_eq!(cell_center((2, 3)), (640, 896));
        assert_eq!(along((10, 10), (40, 50), 10), (16, 18));
        assert_eq!(along((10, 10), (10, 10), 5), (10, 10));
        assert_eq!(along((50, 50), (0, 50), 17), (33, 50));
        assert_eq!(nearest(&[(0, 0), (10, 0), (3, 0)], (4, 0)), Some(2));
        assert_eq!(nearest(&[], (4, 0)), None);
    }

    #[test]
    fn edge() {
        // GTGCAN (2x2, Range 15). (13, 11): centre 17.03 cells, nearest
        // yard cell (11.5, 9.5) = 14.92 cells, the yard's origin cell.
        assert_eq!(
            edge_geometry((13, 11), 2),
            (16 * 290, 4 * (23 * 23 + 19 * 19), (0, 0))
        );
        assert_eq!(q16_cells_x100(16 * 290), 1702);
        assert_eq!(edge_band((13, 11), 2, 15), Some(b'b'));
        assert_eq!(edge_band((-11, -13), 2, 15), Some(b'b'));
        // Mirrored: the nearest cell is the yard's far corner.
        assert_eq!(edge_geometry((-13, 11), 2).2, (3, 0));
        // On an axis the foundation bonus always covers the edge cell.
        assert_eq!(edge_band((17, 0), 2, 15), None);
        assert_eq!(edge_band((16, 0), 2, 15), Some(b'a'));
        assert_eq!(edge_band((15, 0), 2, 15), None);
        assert_eq!(edge_band((12, 12), 2, 15), None);
        assert_eq!(edge_band((11, 11), 2, 15), Some(b'a'));
        assert_eq!(edge_band((16, 6), 2, 15), None);
        assert_eq!(edge_band((-15, -4), 2, 15), Some(b'a'));
        // ATESLA (1x1, Range 8): yard centre (d + 0.5); band b never fits.
        // (8, 0): centre (8.5, 0.5) = 8.51 cells, nearest cell 7 cells.
        assert_eq!(edge_geometry((8, 0), 1), (34 * 34 + 2 * 2, 28 * 28, (0, 1)));
        // (9, 0): its nearest cell lies at exactly Range.
        assert_eq!(edge_band((9, 0), 1, 8), None);
        assert_eq!(edge_band((8, 0), 1, 8), Some(b'a'));
        assert_eq!(edge_band((7, 0), 1, 8), None);
        let mut b = 0;
        for dy in -12..=12 {
            for dx in -12..=12 {
                if edge_band((dx, dy), 1, 8) == Some(b'b') {
                    b += 1;
                }
            }
        }
        assert_eq!(b, 0);
    }
}

#[cfg(target_arch = "wasm32")]
mod bot {
    use probe_common::sim::{emit, house_index, outcome, seat, status_name};
    use probe_common::{Line, Slot};
    use probe_kit::sim::*;
    use vera20k_sdk::prelude::*;
    use vera20k_sdk::{EventRecord, NO_HANDLE, get, name_of};

    use super::{
        Arm, CELL, Case, LEVEL, Xy, along, cell_center, dist2, edge_band, edge_geometry, hdist,
        parse_int, q16_cells_x100,
    };

    vera20k_sdk::named_actions! {
        ON_REFUSED = "OnRefused" => 1,
        ON_FIRE = "OnFire" => 2,
        ON_TARGET = "OnTargetChanged" => 3,
        ON_DAMAGE = "OnDamage" => 4,
        ON_KILLED = "OnKilled" => 5,
    }

    const MAX_TOWERS: usize = 4;
    const MAX_TRACK: usize = 24;
    const MAX_GROUP: usize = 16;
    /// Weapon ranges used for the `order` arm (rulesmd: PrismShot 8,
    /// FlakWeapon and RedEye2 12), leptons.
    const PRISM_RANGE: i64 = 8 * CELL;
    const AA_RANGE: i64 = 12 * CELL;
    /// Lowest height above ground at which the `para` arm orders a trooper
    /// attacked: `HIGH_FLIGHT_THRESHOLD_LEPTONS` (208) plus a few frames
    /// of fall (3 leptons a frame).
    const PICK_AGL: i64 = 216;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Role {
        None,
        Def,
        Att,
    }

    #[derive(Clone, Copy)]
    struct Tower {
        obj: i64,
        x: i64,
        y: i64,
        first_target: i64,
        first_type: i64,
        first_frame: i32,
        last_order: i32,
        shots: u32,
        /// Shots (slot 0) by target class.
        at_tank: u32,
        at_inf: u32,
        at_orca: u32,
        at_plane: u32,
        at_trooper_air: u32,
        at_trooper_ground: u32,
        at_building: u32,
        at_cell: u32,
        /// Slot 1 (PrismSupport) shots, and those after the first order.
        support: u32,
        support_after: u32,
        /// Prism hits above PrismShot's 120 (only a supported beam does
        /// more against 100% armour; a hit is capped at the victim's
        /// health), and those after the first order.
        boosted: u32,
        boosted_after: u32,
        orders: u32,
        orders_ok: u32,
        took: u32,
        dmg_air: i64,
        dmg_ground: i64,
        hits_air: u32,
        kills_air: u32,
        kills_ground: u32,
    }

    const TOWER: Tower = Tower {
        obj: NO_HANDLE,
        x: 0,
        y: 0,
        first_target: NO_HANDLE,
        first_type: NO_HANDLE,
        first_frame: -1,
        last_order: -1000,
        shots: 0,
        at_tank: 0,
        at_inf: 0,
        at_orca: 0,
        at_plane: 0,
        at_trooper_air: 0,
        at_trooper_ground: 0,
        at_building: 0,
        at_cell: 0,
        support: 0,
        support_after: 0,
        boosted: 0,
        boosted_after: 0,
        orders: 0,
        orders_ok: 0,
        took: 0,
        dmg_air: 0,
        dmg_ground: 0,
        hits_air: 0,
        kills_air: 0,
        kills_ground: 0,
    };

    /// A followed enemy object (paratroopers, aircraft, the tank).
    #[derive(Clone, Copy)]
    struct Track {
        obj: i64,
        ty: i64,
        seen: i32,
        agl0: i64,
        max_agl: i64,
        last_agl: i64,
        last_hp: i64,
        landed: i32,
        dead: i32,
        dead_agl: i64,
        dmg_air: i64,
        dmg_ground: i64,
    }

    const TRACK: Track = Track {
        obj: NO_HANDLE,
        ty: NO_HANDLE,
        seen: -1,
        agl0: 0,
        max_agl: 0,
        last_agl: 0,
        last_hp: 0,
        landed: -1,
        dead: -1,
        dead_agl: 0,
        dmg_air: 0,
        dmg_ground: 0,
    };

    /// An order whose effect is read back the next frame.
    #[derive(Clone, Copy)]
    struct Check {
        tower: usize,
        target: i64,
        frame: i32,
    }

    struct Types {
        e1: i64,
        e2: i64,
        htnk: i64,
        orca: i64,
        plane: i64,
        yard: i64,
    }

    struct State {
        case: Case,
        arm: Arm,
        role: Role,
        kit: Kit,
        me: House,
        defender: i64,
        end_at: i32,
        drop_off: i32,
        launch_eta: i32,
        /// Edge band: `a` or `b`.
        band: u8,
        /// Edge tower (`DefEdgeTower`), its weapon, foundation size, Range
        /// in cells and whether its projectile arcs (1, 0, -1 unread).
        edge_tower: &'static str,
        edge_weapon: &'static str,
        edge_ts: i32,
        edge_r: i32,
        edge_arcing: i64,
        /// Edge candidates (offsets from the cannon cell), best first.
        cands: [Xy; 48],
        ncands: usize,
        /// Edge: damage to the yard before any order, after `Attack`, after
        /// `ForceAttackCell`; the frame of the cell order.
        bld_dmg: [i64; 3],
        bld_hits: [i64; 3],
        cell_order: i32,
        bld_dead: i32,
        center_reach: i64,
        t: Types,
        phase: u8,
        t0: i32,
        enemy_home: Xy,
        towers: [Tower; MAX_TOWERS],
        ntowers: usize,
        main: usize,
        track: [Track; MAX_TRACK],
        ntrack: usize,
        checks: [Check; 8],
        nchecks: usize,
        refused: u32,
        first_order: i32,
        summarized: bool,
        // prism
        tank: i64,
        tank_in_range: i32,
        tank_dead: i32,
        inf_dead: u32,
        inf_dead_before_tank: u32,
        // aa / para
        orca_in_range: i32,
        orca_dead: [i32; 4],
        norca_dead: usize,
        plane_seen: i32,
        plane_dead: i32,
        troopers: u32,
        killed_air: u32,
        killed_ground: u32,
        // edge
        bld: i64,
        near_cell: Xy,
        near_dist: i64,
        center_dist: i64,
        cells: u32,
        hp_before: i64,
        hp_mid: i64,
        // attacker
        a: [i64; MAX_GROUP],
        na: usize,
        b: [i64; MAX_GROUP],
        nb: usize,
        aim: i64,
        aim_cell: Xy,
        spot: Xy,
        spot2: Xy,
        /// Edge: the next candidate index.
        cand: i32,
        tries: i32,
    }

    static STATE: Slot<State> = Slot::new(State {
        case: Case::None,
        arm: Arm::Auto,
        role: Role::None,
        kit: Kit::new("DEF"),
        me: House(NO_HANDLE),
        defender: 1,
        end_at: 6000,
        drop_off: 3,
        launch_eta: 400,
        band: b'b',
        edge_tower: "GTGCAN",
        edge_weapon: "GrandCannonWeapon",
        edge_ts: 2,
        edge_r: 15,
        edge_arcing: -1,
        cands: [(0, 0); 48],
        ncands: 0,
        bld_dmg: [0; 3],
        bld_hits: [0; 3],
        cell_order: -1,
        bld_dead: -1,
        center_reach: 0,
        t: Types {
            e1: NO_HANDLE,
            e2: NO_HANDLE,
            htnk: NO_HANDLE,
            orca: NO_HANDLE,
            plane: NO_HANDLE,
            yard: NO_HANDLE,
        },
        phase: 0,
        t0: 0,
        enemy_home: (0, 0),
        towers: [TOWER; MAX_TOWERS],
        ntowers: 0,
        main: 0,
        track: [TRACK; MAX_TRACK],
        ntrack: 0,
        checks: [Check {
            tower: 0,
            target: NO_HANDLE,
            frame: 0,
        }; 8],
        nchecks: 0,
        refused: 0,
        first_order: -1,
        summarized: false,
        tank: NO_HANDLE,
        tank_in_range: -1,
        tank_dead: -1,
        inf_dead: 0,
        inf_dead_before_tank: 0,
        orca_in_range: -1,
        orca_dead: [-1; 4],
        norca_dead: 0,
        plane_seen: -1,
        plane_dead: -1,
        troopers: 0,
        killed_air: 0,
        killed_ground: 0,
        bld: NO_HANDLE,
        near_cell: (0, 0),
        near_dist: 0,
        center_dist: 0,
        cells: 0,
        hp_before: -1,
        hp_mid: -1,
        a: [NO_HANDLE; MAX_GROUP],
        na: 0,
        b: [NO_HANDLE; MAX_GROUP],
        nb: 0,
        aim: NO_HANDLE,
        aim_cell: (0, 0),
        spot: (0, 0),
        spot2: (0, 0),
        cand: 0,
        tries: 0,
    });

    // ------------------------------------------------------------ basics

    fn ev(s: &State, name: &str) -> Line {
        let mut line = Line::new();
        line.s("DEF")
            .kw("case", s.case.name())
            .kw("arm", s.arm.name());
        line.kw(
            "role",
            match s.role {
                Role::Def => "def",
                Role::Att => "att",
                Role::None => "none",
            },
        );
        line.kw("ev", name)
            .kv("tick", i64::from(vera20k_sdk::frame()));
        line
    }

    fn ini_int(key: &str, default: i32) -> i32 {
        let mut buf = [0u8; 64];
        match ini(key, &mut buf) {
            Ok(v) => parse_int(v).unwrap_or(default),
            Err(_) => default,
        }
    }

    fn type_of(obj: i64) -> i64 {
        get(Techno(obj), Prop::Type).unwrap_or(NO_HANDLE)
    }

    fn pos(obj: i64) -> Option<(i64, i64, i64)> {
        let x = get(Techno(obj), Prop::X).ok()?;
        let y = get(Techno(obj), Prop::Y).ok()?;
        let z = get(Techno(obj), Prop::Z).unwrap_or(0);
        Some((x, y, z))
    }

    fn hp(obj: i64) -> i64 {
        get(Techno(obj), Prop::Health).unwrap_or(-1)
    }

    /// Height of the ground under lepton (x, y), leptons.
    fn ground_at(x: i64, y: i64) -> i64 {
        let c = cell(((x / CELL) as i32, (y / CELL) as i32));
        get(c, Prop::Height).unwrap_or(0) * LEVEL
    }

    /// Height above the ground under the object, leptons (`Z` minus the
    /// cell's `Height` times 104); 0 when unreadable.
    fn agl(obj: i64) -> i64 {
        match pos(obj) {
            Some((x, y, z)) => z - ground_at(x, y),
            None => 0,
        }
    }

    fn dist3_obj(a: i64, b: i64) -> i64 {
        match (pos(a), pos(b)) {
            (Some(p), Some(q)) => {
                let dz = p.2 - q.2;
                super::isqrt64((p.0 - q.0).pow(2) + (p.1 - q.1).pow(2) + dz * dz)
            }
            _ => -1,
        }
    }

    fn dist_obj(a: i64, b: i64) -> i64 {
        match (pos(a), pos(b)) {
            (Some(p), Some(q)) => hdist((p.0, p.1), (q.0, q.1)),
            _ => -1,
        }
    }

    /// Enemy objects of type `t` (health above 0), up to `out.len()`.
    fn enemies_of(me: House, t: i64, out: &mut [i64]) -> usize {
        if t == NO_HANDLE {
            return 0;
        }
        let mut find = Find::objects()
            .of_type(TypeRef(t))
            .seen_by(me)
            .where_prop(Prop::Relation, Op::Eq, 2)
            .where_prop(Prop::Health, Op::Gt, 0);
        find.page(out, 0).map_or(0, |(n, _)| n)
    }

    fn owned_by_me(s: &State, obj: i64) -> bool {
        get(Techno(obj), Prop::Owner).is_ok_and(|h| h == s.me.0)
    }

    fn tower_index(s: &State, obj: i64) -> Option<usize> {
        (0..s.ntowers).find(|&i| s.towers[i].obj == obj)
    }

    fn track_index(s: &State, obj: i64) -> Option<usize> {
        (0..s.ntrack).find(|&i| s.track[i].obj == obj)
    }

    /// Adds `obj` to the followed list (once); its index.
    fn follow(s: &mut State, obj: i64, now: i32) -> Option<usize> {
        if let Some(i) = track_index(s, obj) {
            return Some(i);
        }
        if s.ntrack >= MAX_TRACK {
            return None;
        }
        let a = agl(obj);
        let i = s.ntrack;
        s.track[i] = Track {
            obj,
            ty: type_of(obj),
            seen: now,
            agl0: a,
            max_agl: a,
            last_agl: a,
            last_hp: hp(obj),
            ..TRACK
        };
        s.ntrack += 1;
        let mut line = ev(s, "new");
        object_line(&mut line, obj);
        line.kv("agl", a).kv("z", pos(obj).map_or(-1, |p| p.2));
        line.kv("layer", get(Techno(obj), Prop::Layer).unwrap_or(-1));
        emit(&line);
        Some(i)
    }

    /// As [`follow`] without the `new` line.
    fn follow_quiet(s: &mut State, obj: i64, now: i32) -> Option<usize> {
        if let Some(i) = track_index(s, obj) {
            return Some(i);
        }
        if s.ntrack >= MAX_TRACK {
            return None;
        }
        let i = s.ntrack;
        s.track[i] = Track {
            obj,
            ty: type_of(obj),
            seen: now,
            last_hp: hp(obj),
            ..TRACK
        };
        s.ntrack += 1;
        Some(i)
    }

    fn type_word(t: i64, buf: &mut [u8; 32]) -> &str {
        type_name(t, buf)
    }

    /// Sends `o` and logs `ev=order`; `ok` or the failed status.
    fn send(s: &State, what: &str, units: &[i64], make: impl Fn(&[Techno]) -> Order) -> bool {
        let mut t = [Techno(NO_HANDLE); MAX_GROUP];
        let n = units.len().min(MAX_GROUP);
        for i in 0..n {
            t[i] = Techno(units[i]);
        }
        let o = make(&t[..n]);
        let r = s.me.order(&o);
        let mut line = ev(s, "order");
        line.kw("what", what)
            .kv("cmd", o.command as i32 as i64)
            .kv("units", n as i64);
        if n > 0 {
            line.kv("first", units[0]);
        }
        line.kv("target", o.target);
        line.kw("order", outcome(&r));
        emit(&line);
        r.is_ok()
    }

    /// A passable (track), unobstructed cell within `r` cells of `at`
    /// nearest it; with `block`, every cell within `block` of it must be
    /// such a cell too (one cell `find`, a local grid).
    fn passable_near(at: Xy, r: i32, block: i32) -> Option<Xy> {
        const R: i32 = 14;
        const W: i32 = 2 * R + 1;
        let r = r.min(R - block);
        let mut grid = [false; (W * W) as usize];
        let gi = |p: Xy| -> Option<usize> {
            let gx = p.0 - at.0 + R;
            let gy = p.1 - at.1 + R;
            (gx >= 0 && gy >= 0 && gx < W && gy < W).then_some((gy * W + gx) as usize)
        };
        let mut find = Find::cells()
            .near(cell(at), (r + block + 1) * 256)
            .where_prop(Prop::Passable_Track, Op::Eq, 1)
            .where_prop(Prop::Obstructed, Op::Eq, 0);
        let mut cells = [0i64; 64];
        let mut after = 0;
        for _ in 0..64 {
            let Ok((n, next)) = find.page(&mut cells, after) else {
                break;
            };
            for &c in &cells[..n] {
                if let Some(i) = gi(xy(c)) {
                    grid[i] = true;
                }
            }
            if next == 0 {
                break;
            }
            after = next;
        }
        let free = |p: Xy| gi(p).is_some_and(|i| grid[i]);
        let mut best: Option<(i32, Xy)> = None;
        for dy in -r..=r {
            for dx in -r..=r {
                let p = (at.0 + dx, at.1 + dy);
                let d = dx * dx + dy * dy;
                if d > r * r || best.is_some_and(|(b, _)| d >= b) || !free(p) {
                    continue;
                }
                let ok = (-block..=block)
                    .all(|by| (-block..=block).all(|bx| free((p.0 + bx, p.1 + by))));
                if ok {
                    best = Some((d, p));
                }
            }
        }
        best.map(|(_, p)| p)
    }

    /// Whether `weapon`'s projectile has `Arcing=` true (1), false (0), or
    /// unreadable (-1), from the merged rules.
    fn arcing(weapon: &str) -> i64 {
        let mut pb = [0u8; 64];
        let Ok(raw) = Rules::get(weapon, "Projectile", &mut pb) else {
            return -1;
        };
        let mut name = [0u8; 64];
        let w = probe_kit::ini_word(raw);
        let n = w.len().min(name.len());
        name[..n].copy_from_slice(&w.as_bytes()[..n]);
        let Ok(proj) = core::str::from_utf8(&name[..n]) else {
            return -1;
        };
        let mut ab = [0u8; 64];
        match Rules::get(proj, "Arcing", &mut ab) {
            Ok(v) => {
                let v = probe_kit::ini_word(v);
                i64::from(matches!(
                    v.as_bytes().first(),
                    Some(b'y' | b'Y' | b't' | b'T' | b'1')
                ))
            }
            Err(_) => 0,
        }
    }

    /// The yard foundation an MCV standing on `p` asks for: origin
    /// `p - (1, 1)`, 4x4 (`mcv_deploy.rs` TryToDeploy origin).
    /// Returns (ore cells, overlay cells, lowest height, highest height,
    /// cells whose LandType is not Clear (0), Road (1) or Rough (7), the
    /// three `Buildable=yes` land types of rulesmd, a bit mask of the
    /// LandTypes seen).
    fn foot(p: Xy) -> (i32, i32, i64, i64, i32, i64) {
        let (mut ore, mut ovl, mut lo, mut hi) = (0, 0, i64::MAX, i64::MIN);
        let (mut rough, mut lands) = (0, 0i64);
        for dy in -1..=2 {
            for dx in -1..=2 {
                let c = cell((p.0 + dx, p.1 + dy));
                if c.ore().unwrap_or(1) != 0 {
                    ore += 1;
                }
                if c.overlay().map_or(true, |t| t != TypeRef(NO_HANDLE)) {
                    ovl += 1;
                }
                let h = c.height().unwrap_or(-1);
                lo = lo.min(h);
                hi = hi.max(h);
                let land = c.land_type().unwrap_or(-1);
                if !(land == 0 || land == 1 || land == 7) {
                    rough += 1;
                }
                if (0..63).contains(&land) {
                    lands |= 1 << land;
                }
            }
        }
        (ore, ovl, lo, hi, rough, lands)
    }

    fn foot_kv(line: &mut Line, p: Xy) {
        let (ore, ovl, lo, hi, rough, lands) = foot(p);
        line.kv("foot_ore", i64::from(ore))
            .kv("foot_overlay", i64::from(ovl));
        line.kv("foot_hmin", lo).kv("foot_hmax", hi);
        line.kv("foot_not_clear", i64::from(rough))
            .kv("foot_lands", lands);
    }

    // ------------------------------------------------------------ start

    fn start() {
        let mut buf = [0u8; 64];
        let case = match ini("DefCase", &mut buf) {
            Ok(v) => Case::parse(v),
            Err(_) => Case::None,
        };
        let mut buf2 = [0u8; 64];
        let arm = match ini("DefArm", &mut buf2) {
            Ok(v) => Arm::parse(v),
            Err(_) => Arm::Auto,
        };
        let me = seat();
        STATE.with(|s| {
            s.case = case;
            s.arm = arm;
            s.defender = i64::from(ini_int("DefDefender", 1));
            s.end_at = ini_int("DefEnd", 6000);
            s.drop_off = ini_int("DefDropOff", 3);
            s.launch_eta = ini_int("DefLaunchEta", 400);
            let mut bb = [0u8; 64];
            s.band = match ini("DefEdgeBand", &mut bb) {
                Ok(v) if v.trim().eq_ignore_ascii_case("a") => b'a',
                _ => b'b',
            };
            let mut tb = [0u8; 64];
            if ini("DefEdgeTower", &mut tb).is_ok_and(|v| v.eq_ignore_ascii_case("ATESLA")) {
                s.edge_tower = "ATESLA";
                s.edge_weapon = "PrismShot";
                s.edge_ts = 1;
            }
            let range = get(
                TypeRef::weapon(s.edge_weapon).unwrap_or(TypeRef(NO_HANDLE)),
                Prop::Range,
            )
            .unwrap_or(15 * CELL);
            s.edge_r = (range / CELL) as i32;
            s.edge_arcing = arcing(s.edge_weapon);
            s.t = Types {
                e1: ty("E1").0,
                e2: ty("E2").0,
                htnk: ty("HTNK").0,
                orca: ty("ORCA").0,
                plane: ty("PDPLANE").0,
                yard: ty("GACNST").0,
            };
            let Ok(me) = me else {
                let mut line = ev(s, "start");
                line.kw("seat", status_name(me.err().unwrap_or(Status::NotFound)));
                emit(&line);
                return;
            };
            s.me = me;
            let index = house_index(me);
            s.role = if index == s.defender {
                Role::Def
            } else {
                Role::Att
            };
            let mut line = ev(s, "start");
            line.kv("index", index).kv("defender", s.defender);
            line.kv("end", i64::from(s.end_at));
            line.kv("country", get(me, Prop::Country).unwrap_or(-1));
            let r = refused_setup(ON_REFUSED);
            line.kw("refused_trigger", outcome(&r));
            emit(&line);
            if case == Case::None {
                let mut l = ev(s, "no_case");
                l.s(" need=[StateCraft]_DefCase=prism|aa|para|edge");
                emit(&l);
                s.role = Role::None;
                return;
            }
            plan(s);
            if s.role == Role::Def {
                triggers(s);
            }
            if uses_kit(s) {
                s.kit.start(me);
            }
        });
    }

    /// The `edge` attacker plays with its start MCV only.
    fn uses_kit(s: &State) -> bool {
        !(s.role == Role::Att && s.case == Case::Edge)
    }

    fn plan(s: &mut State) {
        let k = &mut s.kit;
        match (s.role, s.case) {
            (Role::Def, Case::Prism) => {
                for _ in 0..3 {
                    k.build("ATESLA");
                }
                for _ in 0..4 {
                    k.build("GAPOWR");
                }
            }
            (Role::Def, Case::Aa | Case::Para) => {
                k.build("NAFLAK");
                k.build("NASAM");
                k.build("GAPOWR");
                k.build("GAPOWR");
            }
            (Role::Def, Case::Edge) => {
                k.build(s.edge_tower);
                k.build("GAPOWR");
                k.build("GAPOWR");
            }
            (Role::Att, Case::Prism) => {
                k.build("NAPOWR");
                k.build("NAPOWR");
                k.build("NAHAND");
                k.build("NAWEAP");
                k.unit("E2", K_INFANTRY, 8);
                k.unit("HTNK", K_VEHICLE, 1);
            }
            (Role::Att, Case::Aa) => {
                k.build("GAPOWR");
                k.build("GAPOWR");
                k.build("AMRADR");
                k.unit("ORCA", K_AIRCRAFT, 2);
            }
            (Role::Att, Case::Para) => {
                k.build("GAPOWR");
                k.build("AMRADR");
            }
            _ => {}
        }
    }

    fn tower_types(s: &State) -> [&'static str; 2] {
        match s.case {
            Case::Prism => ["ATESLA", ""],
            Case::Aa | Case::Para => ["NAFLAK", "NASAM"],
            Case::Edge => [s.edge_tower, ""],
            Case::None => ["", ""],
        }
    }

    fn victim_types(case: Case) -> [&'static str; 3] {
        match case {
            Case::Prism => ["HTNK", "E2", ""],
            Case::Aa => ["ORCA", "PDPLANE", "E1"],
            Case::Para => ["E1", "PDPLANE", ""],
            Case::Edge => ["GACNST", "AMCV", ""],
            Case::None => ["", "", ""],
        }
    }

    fn triggers(s: &State) {
        let mut line = ev(s, "triggers");
        for (kind, key, name) in [
            (Event::FIRE, ON_FIRE, "fire"),
            (Event::TARGET_CHANGED, ON_TARGET, "target_changed"),
        ] {
            let mut t = Trigger::on(kind);
            for n in tower_types(s) {
                if !n.is_empty() {
                    t = t.bind(ty(n));
                }
            }
            let r = t.enqueue(key).done();
            line.kw(name, outcome(&r));
        }
        for (kind, key, name) in [
            (Event::TAKE_DAMAGE, ON_DAMAGE, "take_damage"),
            (Event::KILLED, ON_KILLED, "killed"),
        ] {
            let mut t = Trigger::on(kind);
            for n in victim_types(s.case) {
                if !n.is_empty() {
                    t = t.bind(ty(n));
                }
            }
            let r = t.enqueue(key).done();
            line.kw(name, outcome(&r));
        }
        emit(&line);
    }

    // ------------------------------------------------------------ frame

    fn tick() {
        let now = vera20k_sdk::frame();
        STATE.with(|s| {
            if s.role == Role::None || s.me.is_none() {
                return;
            }
            if uses_kit(s) {
                s.kit.step(now);
            }
            if s.role == Role::Def {
                read_checks(s, now);
                if now >= s.end_at && !s.summarized {
                    s.summarized = true;
                    summary(s);
                }
            }
            if uses_kit(s) && !s.kit.done() {
                return;
            }
            match s.role {
                Role::Def => {
                    if s.phase == 0 {
                        def_init(s, now);
                        return;
                    }
                    match s.case {
                        Case::Prism => def_prism(s, now),
                        Case::Aa => def_aa(s, now),
                        Case::Para => def_para(s, now),
                        Case::Edge => def_edge(s, now),
                        Case::None => {}
                    }
                }
                Role::Att => match s.case {
                    Case::Prism => att_prism(s, now),
                    Case::Aa | Case::Para => att_air(s, now),
                    Case::Edge => att_edge(s, now),
                    Case::None => {}
                },
                Role::None => {}
            }
        });
    }

    /// Orders whose effect is read three frames later (an order runs the
    /// next frame, the target is set the frame after): `ev=order_check`.
    fn read_checks(s: &mut State, now: i32) {
        let mut keep = 0;
        for i in 0..s.nchecks {
            let c = s.checks[i];
            if now - c.frame < 3 {
                s.checks[keep] = c;
                keep += 1;
                continue;
            }
            let tw = s.towers[c.tower].obj;
            let target = get(Techno(tw), Prop::Target).unwrap_or(-1);
            let took = target == c.target;
            if took {
                s.towers[c.tower].took += 1;
            }
            let mut line = ev(s, "order_check");
            line.kv("tower", c.tower as i64).kv("want", c.target);
            line.kv("target", target).kv("took", i64::from(took));
            line.kv("mission", get(Techno(tw), Prop::Mission).unwrap_or(-1));
            line.kv(
                "in_range",
                get(Techno(tw), Prop::TargetInRange).unwrap_or(-1),
            );
            line.kv(
                "can_fire",
                get(Techno(tw), Prop::CanFireAtTarget).unwrap_or(-1),
            );
            line.kv("dt", i64::from(now - c.frame));
            if c.target > 0 && c.target < (1 << 40) {
                line.kv("target_agl", agl(c.target));
                line.kv("target_hp", hp(c.target));
            }
            emit(&line);
        }
        s.nchecks = keep;
    }

    /// Orders tower `i` to attack `target` (an object handle or, with
    /// `force_cell`, a cell): `ev=order` and a read-back next frame.
    fn order_tower(s: &mut State, i: usize, target: i64, force_cell: bool, what: &str, now: i32) {
        let tw = s.towers[i].obj;
        let ok = send(s, what, &[tw], |u| {
            if force_cell {
                Order::new(Command::ForceAttackCell, target, 0, u)
            } else {
                Order::attack(u, Techno(target))
            }
        });
        let t = &mut s.towers[i];
        t.last_order = now;
        t.orders += 1;
        if ok {
            t.orders_ok += 1;
        }
        if s.first_order < 0 {
            s.first_order = now;
        }
        if s.nchecks < s.checks.len() {
            s.checks[s.nchecks] = Check {
                tower: i,
                target,
                frame: now,
            };
            s.nchecks += 1;
        }
        let mut line = ev(s, "order_ctx");
        line.kv("tower", i as i64).kv("target", target);
        if !force_cell {
            let mut nb = [0u8; 32];
            line.kw("ttype", obj_type_name(target, &mut nb));
            line.kv("dist", dist_obj(tw, target))
                .kv("dist3", dist3_obj(tw, target));
            line.kv("agl", agl(target)).kv("hp", hp(target));
            line.kv("layer", get(Techno(target), Prop::Layer).unwrap_or(-1));
        }
        line.kv("prev_target", get(Techno(tw), Prop::Target).unwrap_or(-1));
        emit(&line);
    }

    // ----------------------------------------------------------- defender

    fn def_init(s: &mut State, now: i32) {
        let me = s.me;
        let mut raw = [0i64; 8];
        s.ntowers = 0;
        for n in tower_types(s) {
            if n.is_empty() {
                continue;
            }
            let k = own_of_type(me, ty(n), &mut raw);
            for &o in &raw[..k] {
                if s.ntowers < MAX_TOWERS {
                    let (x, y, _) = pos(o).unwrap_or((0, 0, 0));
                    s.towers[s.ntowers] = Tower {
                        obj: o,
                        x,
                        y,
                        ..TOWER
                    };
                    s.ntowers += 1;
                }
            }
        }
        let enemy = first_house(me, 2);
        let mut eyard = if enemy.is_none() {
            NO_HANDLE
        } else {
            yard_of(enemy)
        };
        if eyard == NO_HANDLE && !enemy.is_none() {
            // The `edge` attacker keeps its MCV: its start position.
            let mut m = [0i64; 4];
            if own_mcvs(enemy, &mut m) > 0 {
                eyard = m[0];
            }
        }
        if s.ntowers == 0 || eyard == NO_HANDLE {
            if now % 300 == 0 {
                let mut line = ev(s, "wait_init");
                line.kv("towers", s.ntowers as i64).kv("enemy_yard", eyard);
                emit(&line);
            }
            return;
        }
        s.enemy_home = cell_of(eyard).unwrap_or((0, 0));
        let home = cell_center(s.enemy_home);
        let mut best = 0;
        for i in 1..s.ntowers {
            let a = &s.towers[i];
            let b = &s.towers[best];
            if hdist((a.x, a.y), home) < hdist((b.x, b.y), home) {
                best = i;
            }
        }
        s.main = best;
        for i in 0..s.ntowers {
            let t = s.towers[i];
            let mut line = ev(s, "tower");
            line.kv("i", i as i64).kv("main", i64::from(i == best));
            object_line(&mut line, t.obj);
            line.kv("lx", t.x).kv("ly", t.y);
            line.kv(
                "to_main",
                hdist((t.x, t.y), (s.towers[best].x, s.towers[best].y)),
            );
            line.kv("to_enemy_home", hdist((t.x, t.y), home));
            emit(&line);
        }
        disperse(s, eyard);
        let mut line = ev(s, "init");
        line.kv("towers", s.ntowers as i64).kv("main", best as i64);
        line.kv("enemy_x", s.enemy_home.0 as i64)
            .kv("enemy_y", s.enemy_home.1 as i64);
        emit(&line);
        s.phase = 1;
        s.t0 = now;
    }

    /// Sends the defender's own infantry and vehicles 14 cells behind its
    /// yard (away from the enemy yard): `ev=disperse`.
    fn disperse(s: &State, eyard: i64) {
        let home = s.kit.home;
        let away = cell_of(eyard).unwrap_or(home);
        let mut to = along(home, away, -14);
        to = passable_near(to, 8, 1)
            .or_else(|| passable_near(along(home, away, -8), 8, 0))
            .unwrap_or(home);
        let mut raw = [0i64; 64];
        let mut find = Find::objects()
            .owned_by(s.me)
            .where_prop(Prop::Category, Op::Lt, 2)
            .where_prop(Prop::Health, Op::Gt, 0);
        let n = find.page(&mut raw, 0).map_or(0, |(n, _)| n);
        let mut units = [0i64; MAX_GROUP];
        let mut k = 0;
        let mut sent = 0;
        for &o in &raw[..n] {
            if on_map(o) != 1 {
                continue;
            }
            units[k] = o;
            k += 1;
            if k == MAX_GROUP {
                let c = cell(to);
                send(s, "disperse", &units[..k], |u| Order::move_to(u, c));
                sent += k;
                k = 0;
            }
        }
        if k > 0 {
            let c = cell(to);
            send(s, "disperse", &units[..k], |u| Order::move_to(u, c));
            sent += k;
        }
        let mut line = ev(s, "disperse");
        line.kv("units", sent as i64)
            .kv("x", to.0 as i64)
            .kv("y", to.1 as i64);
        emit(&line);
    }

    fn tower_line(s: &State, i: usize) {
        let t = &s.towers[i];
        let target = get(Techno(t.obj), Prop::Target).unwrap_or(-1);
        let mut nb = [0u8; 32];
        let mut line = ev(s, "tower_state");
        line.kv("i", i as i64).kv("hp", hp(t.obj));
        line.kv("target", target);
        if target > 0 && target < (1 << 40) {
            line.kw("ttype", obj_type_name(target, &mut nb));
            line.kv("tdist", dist_obj(t.obj, target));
        }
        line.kv("mission", get(Techno(t.obj), Prop::Mission).unwrap_or(-1));
        emit(&line);
    }

    fn def_prism(s: &mut State, now: i32) {
        let me = s.me;
        let main = s.towers[s.main];
        // Follow every enemy E2 and HTNK (types readable after death); the
        // tank is the HTNK nearest the main tower until one is in range.
        let mut raw = [0i64; 16];
        let n = enemies_of(me, s.t.htnk, &mut raw);
        let mut best: Option<(i64, i64)> = None;
        for &o in &raw[..n] {
            let d = dist_obj(main.obj, o);
            if d >= 0 && best.is_none_or(|(b, _)| d < b) {
                best = Some((d, o));
            }
            if now % 15 == 0 {
                let _ = follow_quiet(s, o, now);
            }
        }
        if s.tank_in_range < 0 {
            if let Some((_, o)) = best {
                s.tank = o;
            }
        }
        if now % 15 == 0 {
            let mut e2 = [0i64; 16];
            let k = enemies_of(me, s.t.e2, &mut e2);
            for &o in &e2[..k] {
                let _ = follow_quiet(s, o, now);
            }
        }
        let tank = s.tank;
        let tank_alive = tank != NO_HANDLE && alive(tank) && s.tank_dead < 0;
        let d = if tank_alive {
            dist_obj(main.obj, tank)
        } else {
            -1
        };
        if tank_alive && d >= 0 && d <= PRISM_RANGE && s.tank_in_range < 0 {
            s.tank_in_range = now;
            let mut line = ev(s, "tank_in_range");
            line.kv("dist", d).kv("hp", hp(tank));
            line.kv(
                "main_target",
                get(Techno(main.obj), Prop::Target).unwrap_or(-1),
            );
            line.kv("inf_dead", i64::from(s.inf_dead));
            emit(&line);
        }
        if s.arm == Arm::Order
            && tank_alive
            && d >= 0
            && d <= PRISM_RANGE
            && get(Techno(main.obj), Prop::Target).unwrap_or(0) != tank
            && now - main.last_order >= 15
        {
            let m = s.main;
            order_tower(s, m, tank, false, "prism_attack_tank", now);
        }
        if now % 15 == 0 {
            let mut e2 = [0i64; 16];
            let n = enemies_of(me, s.t.e2, &mut e2);
            let mut nearest = i64::MAX;
            for &o in &e2[..n] {
                nearest = nearest.min(dist_obj(main.obj, o));
            }
            let mut line = ev(s, "state");
            line.kv("tank_hp", if tank == NO_HANDLE { -1 } else { hp(tank) });
            line.kv("tank_dist", d).kv("e2", n as i64);
            line.kv("e2_nearest", if n == 0 { -1 } else { nearest });
            emit(&line);
            if s.tank_in_range >= 0 || n > 0 {
                for i in 0..s.ntowers {
                    tower_line(s, i);
                }
            }
        }
    }

    /// Follows enemy E1 that are on the map and above the ground: the
    /// paratroopers (start units and passengers still in the plane are
    /// skipped).
    fn follow_troopers(s: &mut State, now: i32) {
        let mut e1 = [0i64; 32];
        let ne = enemies_of(s.me, s.t.e1, &mut e1);
        for &o in &e1[..ne] {
            if track_index(s, o).is_none() && on_map(o) == 1 && agl(o) > 0 {
                s.troopers += 1;
                let _ = follow(s, o, now);
            }
        }
    }

    fn def_aa(s: &mut State, now: i32) {
        let me = s.me;
        let mut orcas = [0i64; 4];
        let no = enemies_of(me, s.t.orca, &mut orcas);
        let mut planes = [0i64; 4];
        let np = enemies_of(me, s.t.plane, &mut planes);
        for &o in orcas[..no].iter().chain(planes[..np].iter()) {
            let _ = follow(s, o, now);
        }
        if np > 0 && s.plane_seen < 0 {
            s.plane_seen = now;
        }
        follow_troopers(s, now);
        for i in 0..s.ntowers {
            let t = s.towers[i];
            // The nearest live ORCA within range.
            let mut best: Option<(i64, i64)> = None;
            for &o in &orcas[..no] {
                let d = dist3_obj(t.obj, o);
                if d >= 0 && d <= AA_RANGE && best.is_none_or(|(b, _)| d < b) {
                    best = Some((d, o));
                }
            }
            let Some((d, orca)) = best else { continue };
            if s.orca_in_range < 0 {
                s.orca_in_range = now;
                let mut line = ev(s, "orca_in_range");
                line.kv("tower", i as i64).kv("orca", orca).kv("dist", d);
                line.kv(
                    "tower_target",
                    get(Techno(t.obj), Prop::Target).unwrap_or(-1),
                );
                emit(&line);
            }
            if s.arm == Arm::Order && now - t.last_order >= 10 {
                let cur = get(Techno(t.obj), Prop::Target).unwrap_or(0);
                let cur_is_orca =
                    cur > 0 && cur < (1 << 40) && type_of(cur) == s.t.orca && alive(cur);
                if !cur_is_orca {
                    order_tower(s, i, orca, false, "aa_attack_orca", now);
                }
            }
        }
        if now % 10 == 0 && (no > 0 || np > 0) {
            for &o in orcas[..no].iter().chain(planes[..np].iter()) {
                let mut line = ev(s, "air");
                object_line(&mut line, o);
                line.kv("z", pos(o).map_or(-1, |p| p.2));
                for i in 0..s.ntowers {
                    line.kv("d", dist_obj(s.towers[i].obj, o));
                }
                emit(&line);
            }
            for i in 0..s.ntowers {
                tower_line(s, i);
            }
        }
    }

    fn def_para(s: &mut State, now: i32) {
        let me = s.me;
        let mut planes = [0i64; 4];
        let np = enemies_of(me, s.t.plane, &mut planes);
        for &o in &planes[..np] {
            let _ = follow(s, o, now);
        }
        if np > 0 && s.plane_seen < 0 {
            s.plane_seen = now;
        }
        follow_troopers(s, now);
        // Update the followed troopers.
        for k in 0..s.ntrack {
            let tr = s.track[k];
            if tr.ty != s.t.e1 || tr.dead >= 0 {
                continue;
            }
            if !alive(tr.obj) {
                // Killed records set `dead`; a missing record still ends it.
                s.track[k].dead = now;
                s.track[k].dead_agl = tr.last_agl;
                let mut line = ev(s, "trooper_gone");
                line.kv("obj", tr.obj).kv("last_agl", tr.last_agl);
                emit(&line);
                continue;
            }
            let a = agl(tr.obj);
            let h = hp(tr.obj);
            let t = &mut s.track[k];
            t.last_agl = a;
            t.last_hp = h;
            t.max_agl = t.max_agl.max(a);
            if t.landed < 0 && a <= 0 {
                t.landed = now;
                let mut line = ev(s, "trooper_land");
                line.kv("obj", tr.obj)
                    .kv("hp", h)
                    .kv("fall", i64::from(now - tr.seen));
                line.kv("dmg_air", tr.dmg_air);
                line.kv("layer", get(Techno(tr.obj), Prop::Layer).unwrap_or(-1));
                emit(&line);
            }
        }
        if s.arm == Arm::Order {
            // Each tower's current (or just ordered) target, so two towers
            // take two troopers when there are two.
            let mut on = [0i64; MAX_TOWERS];
            for i in 0..s.ntowers {
                on[i] = get(Techno(s.towers[i].obj), Prop::Target).unwrap_or(0);
            }
            for i in 0..s.ntowers {
                let t = s.towers[i];
                if now - t.last_order < 5 {
                    continue;
                }
                let cur = on[i];
                let cur_ok = track_index(s, cur).is_some_and(|k| {
                    s.track[k].ty == s.t.e1
                        && s.track[k].dead < 0
                        && s.track[k].last_agl >= PICK_AGL
                });
                if cur_ok {
                    continue;
                }
                let mut best: Option<(i64, i64)> = None;
                for k in 0..s.ntrack {
                    let tr = s.track[k];
                    if tr.ty != s.t.e1 || tr.dead >= 0 || tr.last_agl < PICK_AGL {
                        continue;
                    }
                    let d = dist3_obj(t.obj, tr.obj);
                    if d < 0 || d > AA_RANGE {
                        continue;
                    }
                    // Prefer a trooper no other tower is on, then height.
                    let taken = (0..s.ntowers).any(|j| j != i && on[j] == tr.obj);
                    let score = tr.last_agl - if taken { 100_000 } else { 0 };
                    if best.is_none_or(|(b, _)| score > b) {
                        best = Some((score, tr.obj));
                    }
                }
                if let Some((_, obj)) = best {
                    on[i] = obj;
                    order_tower(s, i, obj, false, "aa_attack_trooper", now);
                }
            }
        }
        if now % 15 == 0 && (np > 0 || s.troopers > 0) {
            let mut air = 0;
            let mut ground = 0;
            let mut dead = 0;
            let mut top = 0;
            for k in 0..s.ntrack {
                let tr = s.track[k];
                if tr.ty != s.t.e1 {
                    continue;
                }
                if tr.dead >= 0 {
                    dead += 1;
                } else if tr.last_agl > 0 {
                    air += 1;
                    top = top.max(tr.last_agl);
                } else {
                    ground += 1;
                }
            }
            let mut line = ev(s, "para_state");
            line.kv("planes", np as i64)
                .kv("troopers", i64::from(s.troopers));
            line.kv("air", air).kv("ground", ground).kv("dead", dead);
            line.kv("top_agl", top);
            emit(&line);
            if air > 0 || np > 0 {
                for i in 0..s.ntowers {
                    tower_line(s, i);
                }
                for k in 0..s.ntrack {
                    let tr = s.track[k];
                    if tr.ty == s.t.e1 && tr.dead < 0 && tr.last_agl > 0 {
                        let mut l = ev(s, "trooper");
                        l.kv("obj", tr.obj)
                            .kv("agl", tr.last_agl)
                            .kv("hp", tr.last_hp);
                        l.kv("z", pos(tr.obj).map_or(-1, |p| p.2));
                        l.kv("layer", get(Techno(tr.obj), Prop::Layer).unwrap_or(-1));
                        for i in 0..s.ntowers {
                            l.kv("d", dist_obj(s.towers[i].obj, tr.obj));
                        }
                        emit(&l);
                    }
                }
            }
        }
    }

    fn def_edge(s: &mut State, now: i32) {
        let me = s.me;
        let gc = s.towers[0];
        let dt = now - s.t0;
        match s.phase {
            1 => {
                // An enemy yard within 30 cells of the cannon.
                let Some(gcell) = cell_of(gc.obj) else { return };
                let mut find = Find::objects()
                    .near(cell(gcell), 30 * 256)
                    .of_type(TypeRef(s.t.yard))
                    .seen_by(me)
                    .where_prop(Prop::Relation, Op::Eq, 2)
                    .where_prop(Prop::Health, Op::Gt, 0);
                let mut out = [0i64; 4];
                let n = find.page(&mut out, 0).map_or(0, |(n, _)| n);
                if n == 0 {
                    if dt % 300 == 0 {
                        tower_line(s, 0);
                    }
                    return;
                }
                s.bld = out[0];
                s.phase = 2;
                s.t0 = now;
                let mut line = ev(s, "target_seen");
                object_line(&mut line, out[0]);
                emit(&line);
            }
            2 => {
                // Let construction finish before measuring.
                if dt < 60 {
                    return;
                }
                geometry(s);
                s.hp_before = hp(s.bld);
                s.phase = 3;
                s.t0 = now;
                if s.arm == Arm::Order {
                    let b = s.bld;
                    order_tower(s, 0, b, false, "gc_attack_building", now);
                }
            }
            3 => {
                if dt % 30 == 0 {
                    let mut line = ev(s, "edge_state");
                    line.kv("dt", i64::from(dt)).kv("bld_hp", hp(s.bld));
                    line.kv("shots", i64::from(gc.shots));
                    emit(&line);
                    tower_line(s, 0);
                }
                if dt == 300 {
                    s.hp_mid = hp(s.bld);
                    if s.arm == Arm::Order {
                        let c = cell(s.near_cell).0;
                        s.cell_order = now;
                        order_tower(s, 0, c, true, "gc_force_cell", now);
                    }
                }
            }
            _ => {}
        }
    }

    /// The yard's geometry against the tower, from both Locations (a
    /// building's Location is its origin cell's centre): foundation centres
    /// (GTGCAN 2x2 or ATESLA 1x1, yard 4x4), the yard cell nearest the
    /// tower's centre, Range, and the reach for the yard as a target: Range
    /// + (4 + 4) * 64 on the non-arcing arm (`in_range.rs`
    /// `foundation_reach_leptons`), Range alone on the arcing arm.
    fn geometry(s: &mut State) {
        let gc = s.towers[0];
        let b = s.bld;
        let g = cell_of(gc.obj).unwrap_or((0, 0));
        let o = cell_of(b).unwrap_or((0, 0));
        // The MCV cell is the origin plus (1, 1).
        let d = (o.0 + 1 - g.0, o.1 + 1 - g.1);
        let ts = s.edge_ts;
        let (c16, n16, near) = edge_geometry(d, ts);
        s.near_cell = (o.0 + near.0, o.1 + near.1);
        let half = i64::from(ts) * CELL / 2;
        let gcc = (g.0 as i64 * CELL + half, g.1 as i64 * CELL + half);
        let yc = (o.0 as i64 * CELL + 2 * CELL, o.1 as i64 * CELL + 2 * CELL);
        s.center_dist = hdist(gcc, yc);
        s.near_dist = hdist(gcc, cell_center(s.near_cell));
        s.cells = 16;
        let range = get(
            TypeRef::weapon(s.edge_weapon).unwrap_or(TypeRef(NO_HANDLE)),
            Prop::Range,
        )
        .unwrap_or(-1);
        s.center_reach = if s.edge_arcing == 1 {
            range
        } else {
            range + (4 + 4) * 64
        };
        let mut line = ev(s, "geom");
        line.kw("tower", s.edge_tower).kw("weapon", s.edge_weapon);
        line.kv("arcing", s.edge_arcing);
        line.kv("bld", b)
            .kv("origin_x", o.0 as i64)
            .kv("origin_y", o.1 as i64);
        line.kv("gc_x", g.0 as i64).kv("gc_y", g.1 as i64);
        line.kv("dx", d.0 as i64).kv("dy", d.1 as i64);
        line.kw(
            "band",
            match edge_band(d, ts, s.edge_r) {
                Some(b'a') => "a",
                Some(b'b') => "b",
                _ => "none",
            },
        );
        line.kv("center_dist", s.center_dist);
        line.kv("center_cells_x100", q16_cells_x100(c16));
        line.kv("near_x", s.near_cell.0 as i64)
            .kv("near_y", s.near_cell.1 as i64);
        line.kv("near_dist", s.near_dist);
        line.kv("near_cells_x100", q16_cells_x100(n16));
        line.kv("range", range).kv("center_reach", s.center_reach);
        line.kv("gc_height", cell(g).height().unwrap_or(-1));
        line.kv("yard_height", cell(o).height().unwrap_or(-1));
        line.kv("near_height", cell(s.near_cell).height().unwrap_or(-1));
        emit(&line);
    }

    // ----------------------------------------------------------- attacker

    /// The enemy towers of the case's first type: `(count, the one nearest
    /// home)`.
    fn enemy_tower(s: &State, name: &str) -> (usize, i64) {
        let mut raw = [0i64; 8];
        let n = enemies_of(s.me, ty(name).0, &mut raw);
        let home = cell_center(s.kit.home);
        let mut best: Option<(i64, i64)> = None;
        for &o in &raw[..n] {
            if let Some((x, y, _)) = pos(o) {
                let d = hdist((x, y), home);
                if best.is_none_or(|(b, _)| d < b) {
                    best = Some((d, o));
                }
            }
        }
        (n, best.map_or(NO_HANDLE, |(_, o)| o))
    }

    fn att_prism(s: &mut State, now: i32) {
        let dt = now - s.t0;
        match s.phase {
            0 => {
                let (n, main) = enemy_tower(s, "ATESLA");
                if n < 3 && dt < 900 {
                    if s.t0 == 0 {
                        s.t0 = now;
                    }
                    return;
                }
                if main == NO_HANDLE {
                    return;
                }
                s.aim = main;
                s.aim_cell = cell_of(main).unwrap_or((0, 0));
                let home = s.kit.home;
                let si = along(s.aim_cell, home, 13);
                let st = along(s.aim_cell, home, 15);
                s.spot = passable_near(si, 5, 1).unwrap_or(si);
                s.spot2 = passable_near(st, 5, 0).unwrap_or(st);
                s.na = own_of_type(s.me, ty("E2"), &mut s.a).min(8);
                s.nb = own_of_type(s.me, ty("HTNK"), &mut s.b).min(1);
                let mut line = ev(s, "stage");
                line.kv("towers", n as i64).kv("main", main);
                line.kv("main_x", s.aim_cell.0 as i64)
                    .kv("main_y", s.aim_cell.1 as i64);
                line.kv("inf_x", s.spot.0 as i64)
                    .kv("inf_y", s.spot.1 as i64);
                line.kv("tank_x", s.spot2.0 as i64)
                    .kv("tank_y", s.spot2.1 as i64);
                line.kv("e2", s.na as i64).kv("htnk", s.nb as i64);
                emit(&line);
                let (a, na, b, nb) = (s.a, s.na, s.b, s.nb);
                let (si, st) = (cell(s.spot), cell(s.spot2));
                send(s, "inf_stage", &a[..na], |u| Order::move_to(u, si));
                send(s, "tank_stage", &b[..nb], |u| Order::move_to(u, st));
                s.phase = 1;
                s.t0 = now;
            }
            1 => {
                let mut gathered = true;
                for i in 0..s.na {
                    if cell_of(s.a[i]).is_some_and(|c| dist2(c, s.spot) > 16) {
                        gathered = false;
                    }
                }
                for i in 0..s.nb {
                    if cell_of(s.b[i]).is_some_and(|c| dist2(c, s.spot2) > 16) {
                        gathered = false;
                    }
                }
                if dt % 150 == 0 {
                    let mut line = ev(s, "gather");
                    line.kv("dt", i64::from(dt))
                        .kv("gathered", i64::from(gathered));
                    emit(&line);
                }
                if (gathered && dt >= 60) || dt >= 2400 {
                    let (a, na, aim) = (s.a, s.na, s.aim);
                    send(s, "inf_attack_tower", &a[..na], |u| {
                        Order::attack(u, Techno(aim))
                    });
                    s.phase = 2;
                    s.t0 = now;
                }
            }
            2 => {
                let mut nearest = i64::MAX;
                for i in 0..s.na {
                    if alive(s.a[i]) {
                        nearest = nearest.min(dist_obj(s.aim, s.a[i]));
                    }
                }
                // The meat shield first: the tank leaves once an E2 is inside
                // the prism's 8-cell range.
                if nearest <= 8 * CELL + CELL / 2 || dt >= 600 {
                    let (b, nb, aim) = (s.b, s.nb, s.aim);
                    send(s, "tank_attack_tower", &b[..nb], |u| {
                        Order::attack(u, Techno(aim))
                    });
                    let mut line = ev(s, "tank_go");
                    line.kv("inf_nearest", nearest);
                    emit(&line);
                    s.phase = 3;
                    s.t0 = now;
                }
            }
            3 => {
                if dt % 30 == 0 && dt <= 1800 {
                    let mut e2 = 0;
                    for i in 0..s.na {
                        if alive(s.a[i]) {
                            e2 += 1;
                        }
                    }
                    let mut line = ev(s, "att_state");
                    line.kv("e2", e2);
                    for i in 0..s.nb {
                        line.kv("tank_hp", hp(s.b[i]));
                        line.kv("tank_dist", dist_obj(s.aim, s.b[i]));
                    }
                    line.kv("tower_hp", hp(s.aim));
                    emit(&line);
                }
            }
            _ => {}
        }
    }

    fn sw_ready(s: &State, name: &str, now: i32) -> bool {
        let (granted, ready, pct) = sw_state(s.me, sw_type(name));
        if now % 900 == 0 {
            let mut line = ev(s, "charge");
            line.kw("sw", name)
                .kv("granted", i64::from(granted))
                .kv("ready", ready);
            line.kv("pct", pct);
            emit(&line);
        }
        granted && ready == 1
    }

    /// `aa` and `para`: wait for the paradrop; `para` launches it at once,
    /// `aa` first sends the Harriers at the defender's yard and launches it
    /// when the nearest is `DefLaunchAt` cells from the NAFLAK.
    fn att_air(s: &mut State, now: i32) {
        const SW: &str = "AmericanParaDropSpecial";
        let dt = now - s.t0;
        let aa_c = cell_center(s.aim_cell);
        match s.phase {
            0 => {
                let (n, aa) = enemy_tower(s, "NAFLAK");
                if n == 0 {
                    return;
                }
                s.aim = aa;
                s.aim_cell = cell_of(aa).unwrap_or((0, 0));
                let home = s.kit.home;
                s.spot = if s.case == Case::Para {
                    along(s.aim_cell, home, s.drop_off)
                } else {
                    s.aim_cell
                };
                s.na = own_of_type(s.me, ty("ORCA"), &mut s.a);
                let mut line = ev(s, "air_plan");
                line.kv("aa", aa);
                line.kv("aa_x", s.aim_cell.0 as i64)
                    .kv("aa_y", s.aim_cell.1 as i64);
                line.kv("drop_x", s.spot.0 as i64)
                    .kv("drop_y", s.spot.1 as i64);
                line.kv(
                    "drop_dist",
                    hdist(cell_center(s.aim_cell), cell_center(s.spot)),
                );
                line.kv("orcas", s.na as i64)
                    .kv("launch_eta", i64::from(s.launch_eta));
                emit(&line);
                s.phase = 1;
                s.t0 = now;
            }
            1 => {
                if !sw_ready(s, SW, now) {
                    return;
                }
                if s.case == Case::Para {
                    launch(s, SW);
                    s.phase = 3;
                } else {
                    let enemy = first_house(s.me, 2);
                    let yard = yard_of(enemy);
                    let (a, na) = (s.a, s.na);
                    let mut line = ev(s, "orca_go");
                    line.kv("yard", yard);
                    emit(&line);
                    send(s, "orca_attack_yard", &a[..na], |u| {
                        Order::attack(u, Techno(yard))
                    });
                    s.phase = 2;
                }
                s.t0 = now;
            }
            2 => {
                // The Harriers' arrival estimate at the towers' range.
                let mut od = i64::MAX;
                let mut grounded = false;
                for i in 0..s.na {
                    if let Some((x, y, _)) = pos(s.a[i]) {
                        od = od.min(hdist((x, y), aa_c));
                        grounded |= agl(s.a[i]) < 200;
                    }
                }
                let orca_eta = (od - 12 * CELL).max(0) / 32 + if grounded { 60 } else { 0 };
                if dt % 15 == 0 {
                    let mut line = ev(s, "eta");
                    line.kv("dt", i64::from(dt))
                        .kv("orca_dist", od)
                        .kv("orca_eta", orca_eta);
                    emit(&line);
                }
                if orca_eta <= i64::from(s.launch_eta) || dt >= 600 {
                    let mut line = ev(s, "launch_ctx");
                    line.kv("orca_dist", od).kv("orca_eta", orca_eta);
                    emit(&line);
                    launch(s, SW);
                    s.phase = 3;
                    s.t0 = now;
                }
            }
            3 => {
                let mut planes = [0i64; 4];
                let np = own_of_type(s.me, ty("PDPLANE"), &mut planes);
                if dt % 15 == 0 && dt <= 1200 {
                    let mut line = ev(s, "plane");
                    line.kv("dt", i64::from(dt)).kv("planes", np as i64);
                    for &p in &planes[..np] {
                        if let Some((x, y, _)) = pos(p) {
                            line.kv("dist", hdist((x, y), aa_c));
                        }
                        line.kv("hp", hp(p));
                    }
                    for i in 0..s.na {
                        if let Some((x, y, _)) = pos(s.a[i]) {
                            line.kv("orca_dist", hdist((x, y), aa_c));
                        }
                    }
                    line.kv("e1", own_of_type(s.me, ty("E1"), &mut [0i64; 32]) as i64);
                    emit(&line);
                }
            }
            _ => {}
        }
    }

    fn launch(s: &State, name: &str) {
        let r =
            s.me.order(&Order::launch_super_weapon(sw_type(name), cell(s.spot)));
        let mut line = ev(s, "launch");
        line.kw("sw", name)
            .kv("x", s.spot.0 as i64)
            .kv("y", s.spot.1 as i64);
        line.kw("order", outcome(&r));
        emit(&line);
    }

    fn att_edge(s: &mut State, now: i32) {
        let dt = now - s.t0;
        match s.phase {
            0 => {
                let (n, gc) = enemy_tower(s, s.edge_tower);
                if n == 0 || cell_of(gc).is_none() {
                    return;
                }
                // Let the cannon finish building (its cell reads late).
                if s.t0 == 0 {
                    s.t0 = now;
                    return;
                }
                if dt < 60 {
                    return;
                }
                s.na = own_mcvs(s.me, &mut s.a);
                if s.na == 0 {
                    return;
                }
                s.kit.home = cell_of(s.a[0]).unwrap_or((0, 0));
                s.aim = gc;
                s.aim_cell = cell_of(gc).unwrap_or((0, 0));
                s.tries = 0;
                edge_candidates(s);
                s.cand = 0;
                edge_move(s, now);
            }
            1 => {
                let m = s.a[0];
                let at = cell_of(m);
                let still = get(Techno(m), Prop::Moving).unwrap_or(1) == 0;
                let there = at == Some(s.spot) && still;
                // Stuck: still on the cell it had when ordered, or stopped
                // elsewhere.
                let stuck = (dt >= 300 && at == Some(s.spot2)) || (dt >= 150 && still && !there);
                if dt % 150 == 0 {
                    let mut line = ev(s, "mcv");
                    object_line(&mut line, m);
                    line.kv("dt", i64::from(dt)).kv("there", i64::from(there));
                    emit(&line);
                }
                if there {
                    send(s, "mcv_deploy", &[m], |u| Order::deploy_mcv(u));
                    s.phase = 2;
                    s.t0 = now;
                } else if stuck || dt >= 3000 {
                    retry_edge(s, now, if stuck { "stuck" } else { "slow" });
                }
            }
            2 => {
                let mut yards = [0i64; 4];
                let n = own_of_type(s.me, TypeRef(s.t.yard), &mut yards);
                if n >= 1 {
                    let mut line = ev(s, "deployed");
                    line.kv("dt", i64::from(dt)).kv("tries", i64::from(s.tries));
                    for &y in &yards[..n] {
                        line.kv("yard", y);
                        line.kv("to_gc", dist_obj(s.aim, y));
                    }
                    emit(&line);
                    s.phase = 4;
                } else if dt >= 150 {
                    retry_edge(s, now, "no_yard");
                }
            }
            5 => edge_search(s, now),
            _ => {}
        }
    }

    fn retry_edge(s: &mut State, now: i32, why: &str) {
        let mut line = ev(s, "mcv_retry");
        line.kw("why", why).kv("try", i64::from(s.tries));
        if let Some(at) = cell_of(s.a[0]) {
            line.kv("at_x", at.0 as i64).kv("at_y", at.1 as i64);
            foot_kv(&mut line, at);
        }
        emit(&line);
        if s.tries >= 8 {
            let line = ev(s, "deploy_failed");
            emit(&line);
            s.phase = 4;
            return;
        }
        s.tries += 1;
        edge_move(s, now);
    }

    /// The band's MCV offsets from the cannon cell on the attacker's side,
    /// closest to the cannon-home direction first (at most 48).
    fn edge_candidates(s: &mut State) {
        let h = (s.kit.home.0 - s.aim_cell.0, s.kit.home.1 - s.aim_cell.1);
        let hl = i64::from(probe_kit::isqrt(h.0 * h.0 + h.1 * h.1).max(1));
        let mut scored = [(i64::MIN, (0, 0)); 48];
        let mut n = 0usize;
        for dy in -18..=18i32 {
            for dx in -18..=18i32 {
                // Cheap filters first: the annulus of both bands, the side.
                let c2 = dx * dx + dy * dy;
                let r = s.edge_r;
                if c2 < (r - 1) * (r - 1) || c2 > (r + 3) * (r + 3) {
                    continue;
                }
                let dot = i64::from(dx * h.0 + dy * h.1);
                if dot <= 0 || edge_band((dx, dy), s.edge_ts, r) != Some(s.band) {
                    continue;
                }
                let dl = i64::from(probe_kit::isqrt(dx * dx + dy * dy).max(1));
                let score = dot * 1000 / (dl * hl);
                // Insertion into the best-first list.
                let mut k = n.min(scored.len());
                if k == scored.len() && score <= scored[k - 1].0 {
                    continue;
                }
                if k == scored.len() {
                    k -= 1;
                }
                while k > 0 && scored[k - 1].0 < score {
                    scored[k] = scored[k - 1];
                    k -= 1;
                }
                scored[k] = (score, (dx, dy));
                n = (n + 1).min(scored.len());
            }
        }
        s.ncands = n;
        for i in 0..n {
            s.cands[i] = scored[i].1;
        }
        let mut line = ev(s, "edge_cands");
        line.kw("band", if s.band == b'a' { "a" } else { "b" });
        line.kv("n", n as i64)
            .kv("home_x", s.kit.home.0 as i64)
            .kv("home_y", s.kit.home.1 as i64);
        line.kv("gc_height", cell(s.aim_cell).height().unwrap_or(-1));
        emit(&line);
    }

    /// Phase 5 searches the next candidates for a yard site.
    fn edge_move(s: &mut State, now: i32) {
        s.phase = 5;
        s.t0 = now;
    }

    /// Phase 5: tests up to three candidates a frame (the foundation reads
    /// are costly) and moves the MCV to the first whose foundation is
    /// buildable flat land at the cannon's height without ore or overlay.
    fn edge_search(s: &mut State, now: i32) {
        let gh = cell(s.aim_cell).height().unwrap_or(-1);
        let mut spot = None;
        for _ in 0..3 {
            if s.cand as usize >= s.ncands {
                let line = ev(s, "deploy_failed");
                emit(&line);
                s.phase = 4;
                return;
            }
            let d = s.cands[s.cand as usize];
            s.cand += 1;
            let p = (s.aim_cell.0 + d.0, s.aim_cell.1 + d.1);
            let (ore, ovl, lo, hi, rough, _) = foot(p);
            let pass = passable_near(p, 0, 2) == Some(p);
            let mut line = ev(s, "edge_cand");
            line.kv("dx", d.0 as i64)
                .kv("dy", d.1 as i64)
                .kv("pass", i64::from(pass));
            foot_kv(&mut line, p);
            emit(&line);
            if ore == 0 && ovl == 0 && lo == hi && lo == gh && rough == 0 && pass {
                spot = Some(p);
                break;
            }
        }
        let Some(spot) = spot else { return };
        s.spot = spot;
        let m = s.a[0];
        s.spot2 = cell_of(m).unwrap_or((-1, -1));
        let d = (spot.0 - s.aim_cell.0, spot.1 - s.aim_cell.1);
        let (c16, n16, _) = edge_geometry(d, s.edge_ts);
        let mut line = ev(s, "mcv_spot");
        line.kv("try", i64::from(s.tries))
            .kv("cand", i64::from(s.cand));
        line.kv("gc_x", s.aim_cell.0 as i64)
            .kv("gc_y", s.aim_cell.1 as i64);
        line.kv("x", spot.0 as i64).kv("y", spot.1 as i64);
        line.kv("dx", d.0 as i64).kv("dy", d.1 as i64);
        line.kv("centre_cells_x100", q16_cells_x100(c16));
        line.kv("near_cells_x100", q16_cells_x100(n16));
        line.kv("gc_height", gh);
        foot_kv(&mut line, spot);
        emit(&line);
        let c = cell(spot);
        send(s, "mcv_move", &[m], |u| Order::move_to(u, c));
        s.phase = 1;
        s.t0 = now;
    }

    // ------------------------------------------------------------ events

    fn on_refused(rec: &EventRecord) {
        STATE.with(|s| {
            if !s.me.is_none() && rec.house == s.me.0 {
                s.refused += 1;
                refused_line("DEF", rec, s.me);
            }
        });
    }

    fn on_fire(rec: &EventRecord) {
        STATE.with(|s| {
            if s.role != Role::Def {
                return;
            }
            let shooter = rec.subject;
            let Some(i) = tower_index(s, shooter) else {
                return;
            };
            let target = rec.other;
            let slot = rec.value;
            let tt = if target != NO_HANDLE {
                type_of(target)
            } else {
                NO_HANDLE
            };
            let a = if target != NO_HANDLE { agl(target) } else { 0 };
            let ordered = s.first_order >= 0;
            let t = s.towers[i];
            let mut kind = "other";
            {
                let tw = &mut s.towers[i];
                tw.shots += 1;
                if slot == 1 && s.case == Case::Prism {
                    tw.support += 1;
                    if ordered {
                        tw.support_after += 1;
                    }
                    kind = "support";
                } else if target == NO_HANDLE {
                    tw.at_cell += 1;
                    kind = "cell";
                } else if tt == s.t.htnk {
                    tw.at_tank += 1;
                    kind = "tank";
                } else if tt == s.t.e2 {
                    tw.at_inf += 1;
                    kind = "inf";
                } else if tt == s.t.orca {
                    tw.at_orca += 1;
                    kind = "orca";
                } else if tt == s.t.plane {
                    tw.at_plane += 1;
                    kind = "plane";
                } else if tt == s.t.e1 {
                    if a > 0 {
                        tw.at_trooper_air += 1;
                        kind = "trooper_air";
                    } else {
                        tw.at_trooper_ground += 1;
                        kind = "trooper_ground";
                    }
                } else if get(Techno(target), Prop::Category).unwrap_or(-1) == 3 {
                    tw.at_building += 1;
                    kind = "building";
                }
            }
            let mut nb = [0u8; 32];
            let mut wb = [0u8; 32];
            let mut line = ev(s, "fire");
            line.kv("tower", i as i64)
                .kv("main", i64::from(i == s.main));
            line.kv("slot", slot);
            line.kw(
                "weapon",
                name_of(NameKind::Weapon, rec.id, &mut wb).unwrap_or("?"),
            );
            line.kw("kind", kind);
            line.kv("target", target);
            line.kw("ttype", type_word(tt, &mut nb));
            if target != NO_HANDLE {
                line.kv("tagl", a).kv("thp", hp(target));
                line.kv("dist", dist_obj(t.obj, target));
            }
            if rec.cell != NO_HANDLE {
                let c = xy(rec.cell);
                line.kv("cx", c.0 as i64).kv("cy", c.1 as i64);
            }
            line.kv("proj", rec.projectile);
            emit(&line);
        });
    }

    fn on_target(rec: &EventRecord) {
        STATE.with(|s| {
            if s.role != Role::Def {
                return;
            }
            let now = vera20k_sdk::frame();
            let Some(i) = tower_index(s, rec.subject) else {
                return;
            };
            let target = rec.other;
            let tt = if target != NO_HANDLE {
                type_of(target)
            } else {
                NO_HANDLE
            };
            if s.towers[i].first_target == NO_HANDLE && target != NO_HANDLE {
                let t = &mut s.towers[i];
                t.first_target = target;
                t.first_type = tt;
                t.first_frame = now;
            }
            let mut nb = [0u8; 32];
            let mut line = ev(s, "tchg");
            line.kv("tower", i as i64)
                .kv("main", i64::from(i == s.main));
            line.kv("target", target)
                .kw("ttype", type_word(tt, &mut nb));
            if target != NO_HANDLE {
                line.kv("tagl", agl(target)).kv("thp", hp(target));
                line.kv("dist", dist_obj(rec.subject, target));
            }
            if rec.cell != NO_HANDLE {
                let c = xy(rec.cell);
                line.kv("cx", c.0 as i64).kv("cy", c.1 as i64);
            }
            line.kv("ordered", i64::from(s.first_order >= 0));
            emit(&line);
        });
    }

    fn on_damage(rec: &EventRecord) {
        STATE.with(|s| {
            if s.role != Role::Def || owned_by_me(s, rec.subject) {
                return;
            }
            let victim = rec.subject;
            let src = rec.other;
            let a = i64::from(rec.z) - ground_at(i64::from(rec.x), i64::from(rec.y));
            let ti = tower_index(s, src);
            if let Some(k) = track_index(s, victim) {
                if a > 0 {
                    s.track[k].dmg_air += rec.value;
                } else {
                    s.track[k].dmg_ground += rec.value;
                }
            }
            if s.case == Case::Edge && victim == s.bld && victim != NO_HANDLE {
                let k = if s.cell_order >= 0 {
                    2
                } else if s.first_order >= 0 {
                    1
                } else {
                    0
                };
                s.bld_dmg[k] += rec.value;
                s.bld_hits[k] += 1;
            }
            let boosted = s.case == Case::Prism && ti.is_some() && rec.value > 120;
            if boosted && let Some(i) = ti {
                s.towers[i].boosted += 1;
                if s.first_order >= 0 {
                    s.towers[i].boosted_after += 1;
                }
            }
            if let Some(i) = ti {
                if a > 0 {
                    s.towers[i].dmg_air += rec.value;
                    s.towers[i].hits_air += 1;
                } else {
                    s.towers[i].dmg_ground += rec.value;
                }
            }
            let mut nb = [0u8; 32];
            let mut wb = [0u8; 32];
            let mut line = ev(s, "dmg");
            line.kv("victim", victim)
                .kw("vtype", obj_type_name(victim, &mut nb));
            line.kv("src", src)
                .kv("src_tower", ti.map_or(-1, |i| i as i64));
            line.kv("dmg", rec.value);
            line.kw(
                "warhead",
                name_of(NameKind::Warhead, rec.id, &mut wb).unwrap_or("?"),
            );
            line.kv("z", i64::from(rec.z))
                .kv("agl", a)
                .kv("hp", hp(victim));
            if boosted {
                line.kv("boosted", 1);
            }
            emit(&line);
        });
    }

    fn on_killed(rec: &EventRecord) {
        STATE.with(|s| {
            if s.role != Role::Def {
                return;
            }
            let now = vera20k_sdk::frame();
            let victim = rec.subject;
            if owned_by_me(s, victim) {
                return;
            }
            let killer = rec.other;
            let a = i64::from(rec.z) - ground_at(i64::from(rec.x), i64::from(rec.y));
            let ti = tower_index(s, killer);
            let k = track_index(s, victim);
            let vt = match type_of(victim) {
                NO_HANDLE => k.map_or(NO_HANDLE, |k| s.track[k].ty),
                t => t,
            };
            let ty_e1 = s.t.e1;
            if let Some(k) = k {
                s.track[k].dead = now;
                s.track[k].dead_agl = a;
            }
            if vt == ty_e1 {
                if a > 0 {
                    s.killed_air += 1;
                } else {
                    s.killed_ground += 1;
                }
                if let Some(i) = ti {
                    if a > 0 {
                        s.towers[i].kills_air += 1;
                    } else {
                        s.towers[i].kills_ground += 1;
                    }
                }
            }
            if s.case == Case::Edge && victim == s.bld && s.bld_dead < 0 {
                s.bld_dead = now;
            }
            if victim == s.tank && s.tank_dead < 0 {
                s.tank_dead = now;
                s.inf_dead_before_tank = s.inf_dead;
            } else if vt == s.t.e2 {
                s.inf_dead += 1;
            } else if vt == s.t.orca && s.norca_dead < s.orca_dead.len() {
                s.orca_dead[s.norca_dead] = now;
                s.norca_dead += 1;
            } else if vt == s.t.plane && s.plane_dead < 0 {
                s.plane_dead = now;
            }
            let mut nb = [0u8; 32];
            let mut wb = [0u8; 32];
            let mut line = ev(s, "killed");
            line.kv("victim", victim)
                .kw("vtype", type_word(vt, &mut nb));
            line.kv("killer", killer)
                .kv("killer_tower", ti.map_or(-1, |i| i as i64));
            line.kw(
                "warhead",
                name_of(NameKind::Warhead, rec.id, &mut wb).unwrap_or("?"),
            );
            line.kv("agl", a);
            emit(&line);
            // The attacker's only building: the game ends with it.
            if s.case == Case::Edge && victim == s.bld && !s.summarized {
                s.summarized = true;
                summary(s);
            }
        });
    }

    // ----------------------------------------------------------- summary

    fn summary(s: &State) {
        for i in 0..s.ntowers {
            let t = s.towers[i];
            let mut nb = [0u8; 32];
            let mut line = ev(s, "summary_tower");
            line.kv("i", i as i64).kv("main", i64::from(i == s.main));
            line.kv("hp", hp(t.obj));
            line.kw("first_ttype", type_word(t.first_type, &mut nb));
            line.kv("first_frame", i64::from(t.first_frame));
            line.kv("shots", i64::from(t.shots));
            line.kv("at_tank", i64::from(t.at_tank))
                .kv("at_inf", i64::from(t.at_inf));
            line.kv("at_orca", i64::from(t.at_orca))
                .kv("at_plane", i64::from(t.at_plane));
            line.kv("at_trooper_air", i64::from(t.at_trooper_air));
            line.kv("at_trooper_ground", i64::from(t.at_trooper_ground));
            line.kv("at_building", i64::from(t.at_building))
                .kv("at_cell", i64::from(t.at_cell));
            line.kv("support", i64::from(t.support))
                .kv("support_after", i64::from(t.support_after));
            line.kv("boosted", i64::from(t.boosted))
                .kv("boosted_after", i64::from(t.boosted_after));
            line.kv("orders", i64::from(t.orders))
                .kv("orders_ok", i64::from(t.orders_ok));
            line.kv("took", i64::from(t.took));
            line.kv("dmg_air", t.dmg_air)
                .kv("hits_air", i64::from(t.hits_air));
            line.kv("dmg_ground", t.dmg_ground);
            line.kv("kills_air", i64::from(t.kills_air))
                .kv("kills_ground", i64::from(t.kills_ground));
            emit(&line);
        }
        let mut line = ev(s, "summary");
        line.kv("towers", s.ntowers as i64)
            .kv("refused", i64::from(s.refused));
        line.kv("first_order", i64::from(s.first_order));
        match s.case {
            Case::Prism => {
                line.kv("tank_in_range", i64::from(s.tank_in_range));
                line.kv("tank_dead", i64::from(s.tank_dead));
                line.kv(
                    "tank_dead_after_in_range",
                    if s.tank_dead >= 0 && s.tank_in_range >= 0 {
                        i64::from(s.tank_dead - s.tank_in_range)
                    } else {
                        -1
                    },
                );
                line.kv("inf_dead", i64::from(s.inf_dead));
                line.kv("inf_dead_before_tank", i64::from(s.inf_dead_before_tank));
            }
            Case::Aa => {
                line.kv("plane_seen", i64::from(s.plane_seen));
                line.kv("plane_dead", i64::from(s.plane_dead));
                line.kv("orca_in_range", i64::from(s.orca_in_range));
                for k in 0..s.norca_dead {
                    line.kv("orca_dead", i64::from(s.orca_dead[k]));
                }
                line.kv("troopers", i64::from(s.troopers));
            }
            Case::Para => {
                line.kv("plane_seen", i64::from(s.plane_seen));
                line.kv("plane_dead", i64::from(s.plane_dead));
                line.kv("troopers", i64::from(s.troopers));
                line.kv("killed_air", i64::from(s.killed_air));
                line.kv("killed_ground", i64::from(s.killed_ground));
                let mut max_agl = 0;
                let mut landed = 0;
                let mut dmg_air = 0;
                for k in 0..s.ntrack {
                    let tr = s.track[k];
                    if tr.ty != s.t.e1 {
                        continue;
                    }
                    max_agl = max_agl.max(tr.max_agl);
                    if tr.landed >= 0 {
                        landed += 1;
                    }
                    dmg_air += tr.dmg_air;
                }
                line.kv("landed", landed)
                    .kv("max_agl", max_agl)
                    .kv("dmg_air", dmg_air);
            }
            Case::Edge => {
                line.kw("band", if s.band == b'a' { "a" } else { "b" });
                line.kw("tower", s.edge_tower).kv("arcing", s.edge_arcing);
                line.kv("bld", s.bld).kv("center_dist", s.center_dist);
                line.kv("near_dist", s.near_dist)
                    .kv("center_reach", s.center_reach);
                line.kv("hp_before", s.hp_before).kv("hp_mid", s.hp_mid);
                line.kv(
                    "hp_end",
                    if s.bld == NO_HANDLE || s.bld_dead >= 0 {
                        0
                    } else {
                        hp(s.bld)
                    },
                );
                line.kv("dmg_no_order", s.bld_dmg[0])
                    .kv("hits_no_order", s.bld_hits[0]);
                line.kv("dmg_after_attack", s.bld_dmg[1])
                    .kv("hits_after_attack", s.bld_hits[1]);
                line.kv("dmg_after_cell", s.bld_dmg[2])
                    .kv("hits_after_cell", s.bld_hits[2]);
                line.kv("cell_order", i64::from(s.cell_order))
                    .kv("bld_dead", i64::from(s.bld_dead));
            }
            Case::None => {}
        }
        emit(&line);
        for k in 0..s.ntrack {
            let tr = s.track[k];
            let mut nb = [0u8; 32];
            let mut l = ev(s, "summary_track");
            l.kv("obj", tr.obj).kw("type", type_word(tr.ty, &mut nb));
            l.kv("seen", i64::from(tr.seen))
                .kv("agl0", tr.agl0)
                .kv("max_agl", tr.max_agl);
            l.kv("landed", i64::from(tr.landed))
                .kv("dead", i64::from(tr.dead));
            l.kv("dead_agl", tr.dead_agl);
            l.kv("dmg_air", tr.dmg_air).kv("dmg_ground", tr.dmg_ground);
            emit(&l);
        }
    }

    vera20k_sdk::on_scenario_start!(start);
    vera20k_sdk::on_frame!(tick);
    vera20k_sdk::on_events!(
        ON_REFUSED => on_refused,
        ON_FIRE => on_fire,
        ON_TARGET => on_target,
        ON_DAMAGE => on_damage,
        ON_KILLED => on_killed,
    );
}
