//! `conn.wasm` (P0-TASKS W3, DESIGN 8.5 T8, 8.3, 2.11): classifies the map
//! as land, water or island and logs one `CONN` line within 600 frames.
//!
//! - `on_scenario_start` (one-time budget): the seat, the map's name
//!   (`[Basic] Name` through `rules_get`; retail maps have none, so `?`,
//!   and the runner names the map) and `[Map] Size`, the largest cell
//!   coordinates, the start waypoints 0..7.
//! - `on_frame`, scan: [`BAND`] rows per frame, three cell `find`s: water
//!   cells (their `Zone.Water`, tallied per body), bridge deck overlays,
//!   ore cells. A band waits while `Zone.*` answers `Unsupported` (zones
//!   not built yet, R28) and is committed only when it read whole.
//! - `on_frame`, anchors: the five default zones and `LandType` of each
//!   start, `BANK_REACH` (6) bank candidates past each end of each bridge, and one
//!   cell per ore field ([`statecraft_core::conn::Anchors`], retried while
//!   zones are not ready).
//! - `on_frame`, report: `CONN_SPAWN` and `CONN_BRIDGE` lines, then
//!   `CONN map= class= land= max_x= max_y= bridges= ...` (fields in
//!   `report`). Then nothing.
//!
//! The bot never claims, orders or cheats; it keeps the engine's default
//! claim, so the seat's native AI is idle for the 600 frames.
#![cfg_attr(target_arch = "wasm32", no_std)]

/// Rows scanned per frame: three finds over at most `BAND` x 512 cells
/// stay near the 220,000 soft target (DESIGN 2.8).
pub const BAND: i32 = 8;

#[cfg(target_arch = "wasm32")]
mod bot {
    use probe_common::sim::{emit, seat, status_name};
    use probe_common::{Line, Slot};
    use statecraft_core::conn::{
        AnchorKind, Anchors, BANK_REACH, BRIDGE_ID_MAX, BRIDGE_ID_MIN, Bridge, CellRead, DeckCell,
        LAND_TYPE, LAND_WATER, OreField, OreGrid, READ, WATER_MIN, Xy, Z_AMPHIBIOUS, Z_NORMAL,
        Z_WATER, ZoneTally, classify, is_bridge_overlay, pick_bank,
    };
    use vera20k_sdk::prelude::*;
    use vera20k_sdk::{get, get_many};

    use super::BAND;

    /// Rows and columns probed for the largest coordinates.
    const COORD_LIMIT: i32 = 1024;
    const MAX_SPAWNS: usize = 8;
    const MAX_DECKS: usize = 4096;
    const MAX_BRIDGES: usize = 128;
    const MAX_FIELDS: usize = 128;
    const MAX_ANCHORS: usize = MAX_SPAWNS + MAX_BRIDGES * 4 * BANK_REACH as usize + MAX_FIELDS;
    /// Anchors read per frame: 300 x (50 + 6 x 10) = 33,000 operations.
    const ANCHORS_PER_FRAME: usize = 300;
    /// A band's cells: `BAND` rows of at most `COORD_LIMIT`.
    const BAND_CELLS: usize = (BAND * COORD_LIMIT) as usize;
    /// Report lines per frame (the engine keeps 256).
    const LINES_PER_FRAME: usize = 64;

    /// `get_many` properties of an anchor, in `statecraft_core::conn`
    /// order: the five zones, then `LandType`.
    const ANCHOR_PROPS: [i32; READ] = [
        Prop::Zone_Normal.0,
        Prop::Zone_Destroyer.0,
        Prop::Zone_Infantry.0,
        Prop::Zone_Amphibious.0,
        Prop::Zone_Water.0,
        Prop::LandType.0,
    ];

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Stage {
        Scan,
        Anchors,
        Report,
        Done,
    }

    struct State {
        stage: Stage,
        map: [u8; 48],
        map_len: usize,
        size: [u8; 48],
        size_len: usize,
        max_x: i32,
        max_y: i32,
        spawn: [Xy; MAX_SPAWNS],
        spawn_number: [u8; MAX_SPAWNS],
        spawns: usize,
        band_y: i32,
        finish_step: u8,
        /// Frames a band waited for zones.
        zone_wait: u32,
        decks: [DeckCell; MAX_DECKS],
        ndecks: usize,
        decks_dropped: u32,
        ore: OreGrid,
        water: ZoneTally<512>,
        bridges: [Bridge; MAX_BRIDGES],
        nbridges: usize,
        bridges_dropped: usize,
        fields: [OreField; MAX_FIELDS],
        nfields: usize,
        fields_dropped: usize,
        anchors: Anchors<MAX_ANCHORS>,
        /// Report progress: next spawn line, next bridge line.
        next_spawn: usize,
        next_bridge: usize,
        /// Per bridge: the `Zone.Normal` of its two banks, if both found.
        banks: [(i64, i64); MAX_BRIDGES],
        banked: [bool; MAX_BRIDGES],
    }

    const NO_DECK: DeckCell = DeckCell {
        at: Xy::new(0, 0),
        overlay: 0,
    };
    const NO_BRIDGE: Bridge = Bridge {
        min: Xy::new(0, 0),
        max: Xy::new(0, 0),
        cells: 0,
        high: false,
        overlay_min: 0,
        overlay_max: 0,
        high_overlay: 0,
    };
    const NO_FIELD: OreField = OreField {
        anchor: Xy::new(0, 0),
        cells: 0,
        bucket_cells: 0,
    };

    static STATE: Slot<State> = Slot::new(State {
        stage: Stage::Done,
        map: [0; 48],
        map_len: 0,
        size: [0; 48],
        size_len: 0,
        max_x: -1,
        max_y: -1,
        spawn: [Xy::new(0, 0); MAX_SPAWNS],
        spawn_number: [0; MAX_SPAWNS],
        spawns: 0,
        band_y: 0,
        finish_step: 0,
        zone_wait: 0,
        decks: [NO_DECK; MAX_DECKS],
        ndecks: 0,
        decks_dropped: 0,
        ore: OreGrid::new(),
        water: ZoneTally::new(),
        bridges: [NO_BRIDGE; MAX_BRIDGES],
        nbridges: 0,
        bridges_dropped: 0,
        fields: [NO_FIELD; MAX_FIELDS],
        nfields: 0,
        fields_dropped: 0,
        anchors: Anchors::new(),
        next_spawn: 0,
        next_bridge: 0,
        banks: [(0, 0); MAX_BRIDGES],
        banked: [false; MAX_BRIDGES],
    });

    /// Scratch for one band's finds and reads.
    struct Scratch {
        refs: [i64; BAND_CELLS],
        values: [i64; BAND_CELLS],
        parent: [u16; MAX_DECKS],
        slot: [u16; MAX_DECKS],
    }

    static SCRATCH: Slot<Scratch> = Slot::new(Scratch {
        refs: [0; BAND_CELLS],
        values: [0; BAND_CELLS],
        parent: [0; MAX_DECKS],
        slot: [0; MAX_DECKS],
    });

    fn xy(cell: i64) -> Xy {
        let cell = Cell(cell);
        Xy::new(i32::from(cell.x()), i32::from(cell.y()))
    }

    fn cell(at: Xy) -> Cell {
        Cell::at(at.x.clamp(0, 0xFFFF) as u16, at.y.clamp(0, 0xFFFF) as u16)
    }

    /// Whether a find over the `w` x `h` rectangle at (`x`, `y`) has any
    /// map cell.
    fn any_cell(x: i32, y: i32, w: i32, h: i32) -> bool {
        Find::cells().within(Cell::at(x as u16, y as u16), w, h).first() != NO_HANDLE
    }

    /// All matches of `find` into `out`; how many, or the failed status.
    fn find_all(mut find: Find, out: &mut [i64]) -> Result<usize, Status> {
        let mut n = 0;
        let mut after = 0;
        loop {
            let (got, next) = find.page(&mut out[n..], after)?;
            n += got;
            if next == 0 || n == out.len() {
                return Ok(n);
            }
            after = next;
        }
    }

    fn start() {
        STATE.with(|s| {
            let mut line = Line::new();
            line.s("CONN_START");
            match seat() {
                Ok(house) => line.kv("seat", house.0 & 0xFFFF),
                Err(status) => line.kw("seat", status_name(status)),
            };
            let mut buf = [0u8; 48];
            match Rules::get("Basic", "Name", &mut buf) {
                Ok(name) => {
                    let n = name.len().min(s.map.len());
                    s.map[..n].copy_from_slice(&name.as_bytes()[..n]);
                    s.map_len = n;
                }
                Err(status) => {
                    line.kw("map_name", status_name(status));
                }
            }
            let mut buf = [0u8; 48];
            if let Ok(size) = Rules::get("Map", "Size", &mut buf) {
                let n = size.len().min(s.size.len());
                s.size[..n].copy_from_slice(&size.as_bytes()[..n]);
                s.size_len = n;
            }
            // The largest coordinates: the last row and column with a cell.
            s.max_y = (0..COORD_LIMIT)
                .rev()
                .find(|&y| any_cell(0, y, COORD_LIMIT, 1))
                .unwrap_or(-1);
            s.max_x = (0..COORD_LIMIT)
                .rev()
                .find(|&x| any_cell(x, 0, 1, COORD_LIMIT))
                .unwrap_or(-1);
            for n in 0..MAX_SPAWNS as u32 {
                if let Ok(at) = get(Waypoint::number(n), Prop::Cell) {
                    s.spawn[s.spawns] = xy(at);
                    s.spawn_number[s.spawns] = n as u8;
                    s.spawns += 1;
                }
            }
            line.kv("max_x", s.max_x as i64).kv("max_y", s.max_y as i64);
            line.kv("spawns", s.spawns as i64);
            emit(&line);
            s.stage = Stage::Scan;
        });
    }

    fn tick() {
        STATE.with(|s| match s.stage {
            Stage::Scan => SCRATCH.with(|scratch| scan(s, scratch)),
            Stage::Anchors => read_anchors(s),
            Stage::Report => report(s),
            Stage::Done => {}
        });
    }

    /// One band of rows: water, bridges, ore.
    fn scan(s: &mut State, k: &mut Scratch) {
        if s.band_y > s.max_y {
            finish_scan(s, k);
            return;
        }
        let top = Cell::at(0, s.band_y as u16);
        let width = s.max_x + 1;
        // Water cells and their bodies; nothing is kept unless the whole
        // band read.
        let water = Find::cells()
            .within(top, width, BAND)
            .where_prop(Prop::LandType, Op::Eq, LAND_WATER);
        let Ok(n) = find_all(water, &mut k.refs) else {
            s.zone_wait += 1;
            return;
        };
        let props = [Prop::Zone_Water.0];
        let mut done = 0;
        while done < n {
            let chunk = (n - done).min(1024);
            if get_many(&k.refs[done..done + chunk], &props, &mut k.values[done..done + chunk])
                .is_err()
            {
                // Zones not built yet: this band again next frame.
                s.zone_wait += 1;
                return;
            }
            done += chunk;
        }
        for &zone in &k.values[..n] {
            s.water.add(zone);
        }
        // Bridge decks: overlays in the bridge ID range, filtered by ID.
        let decks = Find::cells()
            .within(top, width, BAND)
            .where_prop(Prop::Overlay, Op::Ge, TypeRef::new(NameKind::Overlay, BRIDGE_ID_MIN).0)
            .where_prop(Prop::Overlay, Op::Le, TypeRef::new(NameKind::Overlay, BRIDGE_ID_MAX).0);
        let n = find_all(decks, &mut k.refs).unwrap_or(0);
        let props = [Prop::Overlay.0];
        let mut done = 0;
        while done < n {
            let chunk = (n - done).min(1024);
            let _ = get_many(&k.refs[done..done + chunk], &props, &mut k.values[done..done + chunk]);
            done += chunk;
        }
        for i in 0..n {
            let id = TypeRef(k.values[i]).id();
            if !is_bridge_overlay(id) {
                continue;
            }
            if s.ndecks == MAX_DECKS {
                s.decks_dropped += 1;
                continue;
            }
            s.decks[s.ndecks] = DeckCell {
                at: xy(k.refs[i]),
                overlay: id,
            };
            s.ndecks += 1;
        }
        // Ore and gems.
        let ore = Find::cells()
            .within(top, width, BAND)
            .where_prop(Prop::Ore, Op::Gt, 0);
        let n = find_all(ore, &mut k.refs).unwrap_or(0);
        for &r in &k.refs[..n] {
            s.ore.add(xy(r));
        }
        s.band_y += BAND;
    }

    /// Bridges, ore fields, then the anchors to read: one step per frame.
    fn finish_scan(s: &mut State, k: &mut Scratch) {
        match s.finish_step {
            0 => {
                let (n, dropped) = statecraft_core::conn::group_bridges(
                    &s.decks[..s.ndecks],
                    &mut k.parent,
                    &mut k.slot,
                    &mut s.bridges,
                );
                (s.nbridges, s.bridges_dropped) = (n, dropped);
            }
            1 => {
                let (n, dropped) = s.ore.fields(&mut k.parent, &mut k.slot, &mut s.fields);
                (s.nfields, s.fields_dropped) = (n, dropped);
            }
            _ => {
                for i in 0..s.spawns {
                    s.anchors.push(s.spawn[i], AnchorKind::Spawn(s.spawn_number[i]));
                }
                for b in 0..s.nbridges {
                    let ends = s.bridges[b].bank_candidates();
                    for (end, candidates) in ends.iter().enumerate() {
                        for (kk, &at) in candidates.iter().enumerate() {
                            s.anchors.push(
                                at,
                                AnchorKind::Bank {
                                    bridge: b as u16,
                                    end: end as u8,
                                    k: kk as u8,
                                },
                            );
                        }
                    }
                }
                for f in 0..s.nfields {
                    s.anchors.push(s.fields[f].anchor, AnchorKind::Ore(f as u16));
                }
                s.stage = Stage::Anchors;
            }
        }
        s.finish_step += 1;
    }

    fn read_one(at: Xy) -> CellRead {
        if at.x < 0 || at.y < 0 {
            return CellRead::Missing;
        }
        let mut out = [0i64; READ];
        match get_many(&[cell(at).0], &ANCHOR_PROPS, &mut out) {
            Ok(_) => CellRead::Read(out),
            Err(Status::Unsupported) => CellRead::NotReady,
            Err(_) => CellRead::Missing,
        }
    }

    fn read_anchors(s: &mut State) {
        let a = &mut s.anchors;
        a.begin_frame();
        let mut batch = [0usize; ANCHORS_PER_FRAME];
        let n = a.batch(ANCHORS_PER_FRAME, &mut batch);
        for &i in &batch[..n] {
            if !a.apply(i, read_one(a.at[i])) {
                break;
            }
        }
        if a.pending() > 0 && a.exhausted() {
            a.give_up();
        }
        if a.pending() == 0 {
            s.stage = Stage::Report;
        }
    }

    /// The anchor index of bank candidate `k` of `end` of bridge `b`:
    /// anchors are spawns, then 4 x BANK_REACH per bridge.
    fn bank_anchor(s: &State, b: usize, end: usize, k: usize) -> usize {
        s.spawns + (b * 4 + end) * BANK_REACH as usize + k
    }

    /// The `Zone.Normal` of the first ground candidate past `end`.
    fn bank_zone(s: &State, b: usize, end: usize) -> Option<(usize, i64)> {
        let mut lands = [None; BANK_REACH as usize];
        for (k, land) in lands.iter_mut().enumerate() {
            *land = s.anchors.value(bank_anchor(s, b, end, k), LAND_TYPE);
        }
        let k = pick_bank(&lands)?;
        let i = bank_anchor(s, b, end, k);
        Some((i, s.anchors.value(i, Z_NORMAL)?))
    }

    fn report(s: &mut State) {
        let mut lines = 0;
        while s.next_spawn < s.spawns && lines < LINES_PER_FRAME {
            let i = s.next_spawn;
            let mut line = Line::new();
            line.s("CONN_SPAWN").kv("wp", s.spawn_number[i] as i64);
            line.kv("x", s.spawn[i].x as i64).kv("y", s.spawn[i].y as i64);
            match s.anchors.state[i] {
                statecraft_core::conn::AnchorState::Read(v) => {
                    line.kv("normal", v[Z_NORMAL]).kv("destroyer", v[1]).kv("infantry", v[2]);
                    line.kv("amph", v[Z_AMPHIBIOUS]).kv("water", v[Z_WATER]).kv("land", v[LAND_TYPE]);
                }
                _ => {
                    line.kw("read", "missing");
                }
            }
            emit(&line);
            s.next_spawn += 1;
            lines += 1;
        }
        while s.next_bridge < s.nbridges && lines < LINES_PER_FRAME {
            let b = s.next_bridge;
            let bridge = s.bridges[b];
            // The ends along the bridge's axis; the other pair only when the
            // axis is not known (a square low bridge) and those are not
            // both ground.
            let (first, second) = if bridge.along_x() { ((0, 1), (2, 3)) } else { ((2, 3), (0, 1)) };
            let mut axis = if bridge.along_x() { "x" } else { "y" };
            let mut pair = (bank_zone(s, b, first.0), bank_zone(s, b, first.1));
            if (pair.0.is_none() || pair.1.is_none()) && !bridge.axis_known() {
                let other = (bank_zone(s, b, second.0), bank_zone(s, b, second.1));
                if other.0.is_some() && other.1.is_some() {
                    pair = other;
                    axis = if bridge.along_x() { "y" } else { "x" };
                }
            }
            let mut line = Line::new();
            line.s("CONN_BRIDGE").kv("i", b as i64);
            line.kv("x0", bridge.min.x as i64).kv("y0", bridge.min.y as i64);
            line.kv("x1", bridge.max.x as i64).kv("y1", bridge.max.y as i64);
            line.kv("cells", bridge.cells as i64).kv("high", bridge.high as i64).kw("axis", axis);
            line.kv("ov_min", bridge.overlay_min as i64).kv("ov_max", bridge.overlay_max as i64);
            // The middle of the box: a deck cell reads the zone below it.
            let mid = Xy::new((bridge.min.x + bridge.max.x) / 2, (bridge.min.y + bridge.max.y) / 2);
            match read_one(mid) {
                CellRead::Read(v) => {
                    line.kv("mid_normal", v[Z_NORMAL]).kv("mid_land", v[LAND_TYPE]);
                }
                _ => {
                    line.kw("mid", "missing");
                }
            }
            match pair {
                (Some((ia, za)), Some((ib, zb))) => {
                    s.banks[b] = (za, zb);
                    s.banked[b] = true;
                    let (a, bb) = (s.anchors.at[ia], s.anchors.at[ib]);
                    line.kv("ax", a.x as i64).kv("ay", a.y as i64).kv("zone_a", za);
                    line.kv("bx", bb.x as i64).kv("by", bb.y as i64).kv("zone_b", zb);
                    line.kv("split", (za != zb) as i64);
                }
                _ => {
                    line.kw("banks", "not_found");
                }
            }
            emit(&line);
            s.next_bridge += 1;
            lines += 1;
        }
        if s.next_spawn < s.spawns || s.next_bridge < s.nbridges || lines == LINES_PER_FRAME {
            return;
        }
        summary(s);
        s.stage = Stage::Done;
    }

    fn summary(s: &State) {
        let mut land = [0i64; MAX_SPAWNS];
        let mut amph = [0i64; MAX_SPAWNS];
        let mut read = 0;
        for i in 0..s.spawns {
            if let (Some(l), Some(a)) = (
                s.anchors.value(i, Z_NORMAL),
                s.anchors.value(i, Z_AMPHIBIOUS),
            ) {
                land[read] = l;
                amph[read] = a;
                read += 1;
            }
        }
        let mut banks = [(0i64, 0i64); MAX_BRIDGES];
        let mut nb = 0;
        let mut split = 0;
        let mut high = 0;
        for b in 0..s.nbridges {
            high += s.bridges[b].high as i64;
            if s.banked[b] {
                banks[nb] = s.banks[b];
                split += (s.banks[b].0 != s.banks[b].1) as i64;
                nb += 1;
            }
        }
        let (water_zone, water_max) = s.water.largest().unwrap_or((-1, 0));
        let verdict = classify(&land[..read], &amph[..read], &banks[..nb], water_max);
        // Ore fields whose anchor shares no start's Zone.Normal.
        let mut ore_off = 0;
        let mut ore_read = 0;
        let first_ore = s.spawns + s.nbridges * 4 * BANK_REACH as usize;
        for f in 0..s.nfields {
            if let Some(z) = s.anchors.value(first_ore + f, Z_NORMAL) {
                ore_read += 1;
                ore_off += (!land[..read].contains(&z)) as i64;
            }
        }
        let mut line = Line::new();
        line.s("CONN");
        let map = core::str::from_utf8(&s.map[..s.map_len]).unwrap_or("?");
        line.kw("map", if s.map_len == 0 { "?" } else { map });
        let size = core::str::from_utf8(&s.size[..s.size_len]).unwrap_or("?");
        line.kw("size", if s.size_len == 0 { "?" } else { size });
        match verdict {
            Some(v) => {
                line.kw("class", v.class.name()).kw("land", v.land.name());
                line.kv("max_x", s.max_x as i64).kv("max_y", s.max_y as i64);
                line.kv("bridges", s.nbridges as i64).kv("hi", high);
                line.kv("banked", nb as i64).kv("split", split);
                line.kv("spawns", s.spawns as i64).kv("spawns_read", read as i64);
                line.kv("groups", v.groups as i64).kv("bridged", v.bridged_groups as i64);
                line.kv("amph_groups", v.amph_groups as i64);
            }
            None => {
                line.kw("class", "unknown").kw("land", "unknown");
                line.kv("max_x", s.max_x as i64).kv("max_y", s.max_y as i64);
                line.kv("bridges", s.nbridges as i64).kv("hi", high);
                line.kv("spawns", s.spawns as i64).kv("spawns_read", read as i64);
            }
        }
        line.kv("water_cells", s.water.cells as i64).kv("water_bodies", s.water.bodies() as i64);
        line.kv("water_max", water_max as i64).kv("water_zone", water_zone);
        line.kv("water_big", s.water.at_least(WATER_MIN) as i64);
        line.kv("ore_cells", s.ore.cells as i64).kv("ore_fields", s.nfields as i64);
        line.kv("ore_read", ore_read).kv("ore_off_spawn_zone", ore_off);
        line.kv("zone_wait", s.zone_wait as i64);
        line.kv("anchor_retry", s.anchors.retry_frames as i64);
        let dropped = s.decks_dropped as i64
            + s.bridges_dropped as i64
            + s.fields_dropped as i64
            + s.anchors.dropped as i64
            + s.water.overflow as i64
            + s.ore.outside as i64;
        line.kv("dropped", dropped);
        line.kv("frame", vera20k_sdk::frame() as i64);
        emit(&line);
    }

    vera20k_sdk::on_scenario_start!(start);
    vera20k_sdk::on_frame!(tick);
}
