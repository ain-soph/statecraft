//! `conn.wasm` (P0-TASKS W3, DESIGN 8.5 T8, 8.3, 2.11): classifies the map
//! as land, water or island and logs one `CONN` line within 600 frames.
//!
//! - `on_scenario_start` (one-time budget): the seat, the map's name
//!   (`[Basic] Name` through `rules_get`; retail maps have none, so `?`,
//!   and the runner names the map) and `[Map] Size`, the largest cell
//!   coordinates, the start waypoints 0..7.
//! - `on_frame`, scan: [`band_rows`] rows per frame, three cell `find`s:
//!   water cells (their `Zone.Water`, tallied per body), bridge deck
//!   overlays, ore cells (joined into fields as they come). A band is
//!   committed only when all three read whole; otherwise it is read again
//!   next frame (`Zone.*` answers `Unsupported` until zones are built,
//!   R28), at most `Retry::MAX_FRAMES` frames in all, then the bot logs
//!   `CONN ... class=unknown err=scan` and stops.
//! - `on_frame`, finish (one step per frame): group the bridge decks,
//!   merge collinear pieces, list the ore fields (a slice per frame), queue
//!   the anchors.
//! - `on_frame`, anchors: the five default zones, `LandType` and `Height`
//!   of each start, `BANK_REACH` (6) bank candidates past each end of each
//!   bridge, and one cell per ore field
//!   ([`statecraft_core::conn::Anchors`], retried while zones are not
//!   ready).
//! - `on_frame`, report: `CONN_SPAWN` and `CONN_BRIDGE` lines, then
//!   `CONN_DIAG` (retries, drops) and `CONN map= class= land= via= max_x=
//!   max_y= bridges= ...` (fields in `summary`). Then nothing.
//!
//! The bot never claims, orders or cheats; it keeps the engine's default
//! claim, so the seat's native AI is idle for the 600 frames.
#![cfg_attr(target_arch = "wasm32", no_std)]

/// Cells a scan band covers at most: three finds over them, plus the
/// water cells' `Zone.Water` reads, stay under the 220,000 soft target
/// (DESIGN 2.8). Finds cost 30 a cell, a water cell 20 more; the W3 fix
/// smoke at `bbc59d12b3` peaked at 168,021 (XTsunami, 10 rows of 193, mostly
/// water), so an all-water band of 2,000 cells stays near 175,000.
pub const BAND_TARGET_CELLS: i32 = 2000;
/// Most rows in one band.
pub const BAND_MAX_ROWS: i32 = 16;

/// Rows per scan band on a map whose largest x is `max_x`: as many as fit
/// in [`BAND_TARGET_CELLS`], 1 to [`BAND_MAX_ROWS`].
pub fn band_rows(max_x: i32) -> i32 {
    (BAND_TARGET_CELLS / (max_x + 1).max(1)).clamp(1, BAND_MAX_ROWS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bands_shrink_on_wide_maps() {
        assert_eq!(band_rows(119), 16);
        assert_eq!(band_rows(192), 10);
        assert_eq!(band_rows(299), 6);
        assert_eq!(band_rows(399), 5);
        assert_eq!(band_rows(1023), 1);
        assert_eq!(band_rows(5000), 1);
        assert_eq!(band_rows(-1), 16);
        for max_x in [0, 119, 192, 299, 399, 799, 1023] {
            assert!(band_rows(max_x) * (max_x + 1) <= BAND_TARGET_CELLS.max(max_x + 1));
        }
    }
}

#[cfg(target_arch = "wasm32")]
mod bot {
    use probe_common::sim::{emit, seat, status_name};
    use probe_common::{Line, Slot};
    use statecraft_core::conn::{
        AnchorKind, AnchorState, Anchors, BANK_REACH, BRIDGE_ID_MAX, BRIDGE_ID_MIN, Banks,
        Bridge, CellRead, DeckCell, DeckGroups, HEIGHT, LAND_TYPE, LAND_WATER, OreField, OreGrid, READ, Retry,
        Start, WATER_MIN, Xy, Z_AMPHIBIOUS, Z_DESTROYER, Z_INFANTRY, Z_NORMAL, Z_WATER, ZoneTally,
        classify, is_bridge_overlay, is_zone, merge_bridges, pick_bank,
    };
    use vera20k_sdk::prelude::*;
    use vera20k_sdk::{get, get_many};

    use super::band_rows;

    /// Rows and columns probed for the largest coordinates.
    const COORD_LIMIT: i32 = 1024;
    const MAX_SPAWNS: usize = 8;
    const MAX_DECKS: usize = 4096;
    const MAX_BRIDGES: usize = 128;
    const MAX_FIELDS: usize = 128;
    const MAX_ANCHORS: usize = MAX_SPAWNS + MAX_BRIDGES * 4 * BANK_REACH as usize + MAX_FIELDS;
    /// Anchors read per frame: 300 x (50 + 7 x 10) = 36,000 operations.
    const ANCHORS_PER_FRAME: usize = 300;
    /// Deck cells listed per frame (about 60-90 operations each).
    const DECKS_PER_FRAME: usize = 1024;
    /// Ore buckets listed per frame (about 60-90 operations each).
    const ORE_BUCKETS_PER_FRAME: usize = 1024;
    /// A band's cells: `band_rows` keeps rows x width at most
    /// `BAND_TARGET_CELLS` (2,000), or one row of at most `COORD_LIMIT`.
    const BAND_CELLS: usize = 4096;
    /// Report lines per frame (the engine keeps 256).
    /// Formatting costs about 10,000 operations a line (XMP04T8 at
    /// `bbc59d12b3`: 14 lines in one frame came to 173,000).
    const LINES_PER_FRAME: usize = 8;

    /// `get_many` properties of an anchor, in `statecraft_core::conn`
    /// order: the five zones, then `LandType` and `Height`.
    const ANCHOR_PROPS: [i32; READ] = [
        Prop::Zone_Normal.0,
        Prop::Zone_Destroyer.0,
        Prop::Zone_Infantry.0,
        Prop::Zone_Amphibious.0,
        Prop::Zone_Water.0,
        Prop::LandType.0,
        Prop::Height.0,
    ];

    /// `Done` first: the state starts all zero, so it sits in the
    /// module's zeroed memory rather than its data section (file size).
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Stage {
        Done,
        Scan,
        Anchors,
        Report,
    }

    struct State {
        stage: Stage,
        map: [u8; 48],
        map_len: usize,
        size: [u8; 48],
        size_len: usize,
        max_x: i32,
        max_y: i32,
        rows: i32,
        spawn: [Xy; MAX_SPAWNS],
        spawn_number: [u8; MAX_SPAWNS],
        spawns: usize,
        band_y: i32,
        finish_step: u8,
        /// Frames a band waited (zones not ready) or failed.
        scan: Retry,
        /// The last failed scan read's status.
        scan_status: Option<&'static str>,
        decks: DeckGroups<MAX_DECKS>,
        ore: OreGrid,
        water: ZoneTally<512>,
        bridges: [Bridge; MAX_BRIDGES],
        nbridges: usize,
        /// Deck groups before [`merge_bridges`].
        pieces: usize,
        bridges_dropped: usize,
        fields: [OreField; MAX_FIELDS],
        nfields: usize,
        fields_dropped: usize,
        anchors: Anchors<MAX_ANCHORS>,
        /// Report progress: next spawn line, next bridge line.
        next_spawn: usize,
        next_bridge: usize,
        /// Per bridge: its two banks' zones, if both found.
        banks: [Banks; MAX_BRIDGES],
        banked: [bool; MAX_BRIDGES],
    }

    const NO_BRIDGE: Bridge = Bridge {
        min: Xy::new(0, 0),
        max: Xy::new(0, 0),
        cells: 0,
        high: false,
        overlay_min: 0,
        overlay_max: 0,
        high_overlay: 0,
        parts: 0,
    };
    const NO_FIELD: OreField = OreField {
        anchor: Xy::new(0, 0),
        cells: 0,
        bucket_cells: 0,
    };
    const NO_BANKS: Banks = Banks {
        normal: [0, 0],
        destroyer: [0, 0],
    };

    static STATE: Slot<State> = Slot::new(State {
        stage: Stage::Done,
        map: [0; 48],
        map_len: 0,
        size: [0; 48],
        size_len: 0,
        // Set by `start` before any use.
        max_x: 0,
        max_y: 0,
        rows: 0,
        spawn: [Xy::new(0, 0); MAX_SPAWNS],
        spawn_number: [0; MAX_SPAWNS],
        spawns: 0,
        band_y: 0,
        finish_step: 0,
        scan: Retry::new(),
        scan_status: None,
        decks: DeckGroups::new(),
        ore: OreGrid::new(),
        water: ZoneTally::new(),
        bridges: [NO_BRIDGE; MAX_BRIDGES],
        nbridges: 0,
        pieces: 0,
        bridges_dropped: 0,
        fields: [NO_FIELD; MAX_FIELDS],
        nfields: 0,
        fields_dropped: 0,
        anchors: Anchors::new(),
        next_spawn: 0,
        next_bridge: 0,
        banks: [NO_BANKS; MAX_BRIDGES],
        banked: [false; MAX_BRIDGES],
    });

    /// Scratch for one band's finds and reads: kept apart until the whole
    /// band has read.
    struct Scratch {
        water: [i64; BAND_CELLS],
        water_zone: [i64; BAND_CELLS],
        deck: [i64; BAND_CELLS],
        deck_overlay: [i64; BAND_CELLS],
        ore: [i64; BAND_CELLS],
    }

    static SCRATCH: Slot<Scratch> = Slot::new(Scratch {
        water: [0; BAND_CELLS],
        water_zone: [0; BAND_CELLS],
        deck: [0; BAND_CELLS],
        deck_overlay: [0; BAND_CELLS],
        ore: [0; BAND_CELLS],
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

    /// `props` of `refs` into `out`, in chunks of 1,024.
    fn read_all(refs: &[i64], props: &[i32], out: &mut [i64]) -> Result<(), Status> {
        let mut done = 0;
        while done < refs.len() {
            let chunk = (refs.len() - done).min(1024);
            get_many(&refs[done..done + chunk], props, &mut out[done..done + chunk])?;
            done += chunk;
        }
        Ok(())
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
            s.rows = band_rows(s.max_x);
            for n in 0..MAX_SPAWNS as u32 {
                if let Ok(at) = get(Waypoint::number(n), Prop::Cell) {
                    s.spawn[s.spawns] = xy(at);
                    s.spawn_number[s.spawns] = n as u8;
                    s.spawns += 1;
                }
            }
            line.kv("max_x", s.max_x as i64).kv("max_y", s.max_y as i64);
            line.kv("rows", s.rows as i64).kv("spawns", s.spawns as i64);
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

    /// The three reads of one band, into scratch; nothing is kept yet.
    /// How many water, deck and ore cells, or the first failure.
    fn read_band(s: &State, k: &mut Scratch) -> Result<(usize, usize, usize), Status> {
        let top = Cell::at(0, s.band_y as u16);
        let width = s.max_x + 1;
        // Water cells and their bodies.
        let water = Find::cells()
            .within(top, width, s.rows)
            .where_prop(Prop::LandType, Op::Eq, LAND_WATER);
        let nw = find_all(water, &mut k.water)?;
        read_all(&k.water[..nw], &[Prop::Zone_Water.0], &mut k.water_zone)?;
        // Bridge decks: overlays in the bridge ID range, filtered by ID.
        let decks = Find::cells()
            .within(top, width, s.rows)
            .where_prop(Prop::Overlay, Op::Ge, TypeRef::new(NameKind::Overlay, BRIDGE_ID_MIN).0)
            .where_prop(Prop::Overlay, Op::Le, TypeRef::new(NameKind::Overlay, BRIDGE_ID_MAX).0);
        let nd = find_all(decks, &mut k.deck)?;
        read_all(&k.deck[..nd], &[Prop::Overlay.0], &mut k.deck_overlay)?;
        // Ore and gems.
        let ore = Find::cells()
            .within(top, width, s.rows)
            .where_prop(Prop::Ore, Op::Gt, 0);
        let no = find_all(ore, &mut k.ore)?;
        Ok((nw, nd, no))
    }

    /// One band of rows: water, bridges, ore.
    fn scan(s: &mut State, k: &mut Scratch) {
        if s.band_y > s.max_y {
            finish_scan(s);
            return;
        }
        let (nw, nd, no) = match read_band(s, k) {
            Ok(counts) => counts,
            Err(status) => {
                // Zones not built yet (Unsupported) or a failed read: this
                // band again next frame, up to the cap.
                s.scan_status = Some(status_name(status));
                if !s.scan.fail(status == Status::Unsupported) {
                    scan_failed(s);
                    s.stage = Stage::Done;
                }
                return;
            }
        };
        for &zone in &k.water_zone[..nw] {
            s.water.add(zone);
        }
        for i in 0..nd {
            let id = TypeRef(k.deck_overlay[i]).id();
            if !is_bridge_overlay(id) {
                continue;
            }
            s.decks.push(DeckCell {
                at: xy(k.deck[i]),
                overlay: id,
            });
        }
        for &r in &k.ore[..no] {
            s.ore.add(xy(r));
        }
        s.band_y += s.rows;
    }

    /// Bridges, their merge, ore fields (a slice per frame), then the
    /// anchors to read: one step per frame.
    fn finish_scan(s: &mut State) {
        match s.finish_step {
            0 => match s.decks.bridges(&mut s.bridges, DECKS_PER_FRAME) {
                Some((n, dropped)) => (s.pieces, s.bridges_dropped) = (n, dropped),
                // More deck cells: this step again next frame.
                None => return,
            },
            1 => {
                s.nbridges = merge_bridges(&mut s.bridges[..s.pieces]);
            }
            2 => match s.ore.fields(&mut s.fields, ORE_BUCKETS_PER_FRAME) {
                Some((n, dropped)) => (s.nfields, s.fields_dropped) = (n, dropped),
                // More buckets: this step again next frame.
                None => return,
            },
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

    /// The bank past `end` of bridge `b` ([`pick_bank`]): its anchor.
    fn bank(s: &State, b: usize, end: usize) -> Option<usize> {
        let mut cells = [None; BANK_REACH as usize];
        for (k, c) in cells.iter_mut().enumerate() {
            *c = s.anchors.bank_cell(bank_anchor(s, b, end, k));
        }
        let k = pick_bank(&cells, s.bridges[b].high)?;
        Some(bank_anchor(s, b, end, k))
    }

    /// ` <p>x= <p>y= zone_<p>= land_<p>= h_<p>=` of bank anchor `i`.
    fn bank_fields(line: &mut Line, s: &State, i: usize, p: &str) {
        let at = s.anchors.at[i];
        let v = |slot| s.anchors.value(i, slot).unwrap_or(-1);
        line.s(" ").s(p).s("x=").i(at.x as i64);
        line.s(" ").s(p).s("y=").i(at.y as i64);
        line.s(" zone_").s(p).s("=").i(v(Z_NORMAL));
        line.s(" land_").s(p).s("=").i(v(LAND_TYPE));
        line.s(" h_").s(p).s("=").i(v(HEIGHT));
    }

    fn report(s: &mut State) {
        let mut lines = 0;
        while s.next_spawn < s.spawns && lines < LINES_PER_FRAME {
            let i = s.next_spawn;
            let mut line = Line::new();
            line.s("CONN_SPAWN").kv("wp", s.spawn_number[i] as i64);
            line.kv("x", s.spawn[i].x as i64).kv("y", s.spawn[i].y as i64);
            match s.anchors.state[i] {
                AnchorState::Read(v) => {
                    line.kv("normal", v[Z_NORMAL]).kv("destroyer", v[Z_DESTROYER]);
                    line.kv("infantry", v[Z_INFANTRY]).kv("amph", v[Z_AMPHIBIOUS]);
                    line.kv("water", v[Z_WATER]).kv("land", v[LAND_TYPE]).kv("h", v[HEIGHT]);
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
            // both found.
            let (first, second) = if bridge.along_x() { ((0, 1), (2, 3)) } else { ((2, 3), (0, 1)) };
            let mut axis = if bridge.along_x() { "x" } else { "y" };
            let mut pair = (bank(s, b, first.0), bank(s, b, first.1));
            if (pair.0.is_none() || pair.1.is_none()) && !bridge.axis_known() {
                let other = (bank(s, b, second.0), bank(s, b, second.1));
                if other.0.is_some() && other.1.is_some() {
                    pair = other;
                    axis = if bridge.along_x() { "y" } else { "x" };
                }
            }
            let mut line = Line::new();
            line.s("CONN_BRIDGE").kv("i", b as i64);
            line.kv("x0", bridge.min.x as i64).kv("y0", bridge.min.y as i64);
            line.kv("x1", bridge.max.x as i64).kv("y1", bridge.max.y as i64);
            line.kv("cells", bridge.cells as i64).kv("parts", bridge.parts as i64);
            line.kv("high", bridge.high as i64).kw("axis", axis);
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
                (Some(ia), Some(ib)) => {
                    let z = |i, slot| s.anchors.value(i, slot).unwrap_or(-1);
                    s.banks[b] = Banks {
                        normal: [z(ia, Z_NORMAL), z(ib, Z_NORMAL)],
                        destroyer: [z(ia, Z_DESTROYER), z(ib, Z_DESTROYER)],
                    };
                    s.banked[b] = true;
                    bank_fields(&mut line, s, ia, "a");
                    bank_fields(&mut line, s, ib, "b");
                    line.kv("split", (s.banks[b].normal[0] != s.banks[b].normal[1]) as i64);
                }
                _ => {
                    line.kw("banks", "not_found");
                }
            }
            emit(&line);
            s.next_bridge += 1;
            lines += 1;
        }
        // The two summary lines get a frame of their own.
        if s.next_spawn < s.spawns || s.next_bridge < s.nbridges || lines > 0 {
            return;
        }
        summary(s);
        s.stage = Stage::Done;
    }

    /// ` map= size=` of the summary lines.
    fn map_fields(line: &mut Line, s: &State) {
        let map = core::str::from_utf8(&s.map[..s.map_len]).unwrap_or("?");
        line.kw("map", if s.map_len == 0 { "?" } else { map });
        let size = core::str::from_utf8(&s.size[..s.size_len]).unwrap_or("?");
        line.kw("size", if s.size_len == 0 { "?" } else { size });
    }

    /// The scan gave up: one `CONN` line with `err=scan`.
    fn scan_failed(s: &State) {
        let mut line = Line::new();
        line.s("CONN");
        map_fields(&mut line, s);
        line.kw("class", "unknown").kw("land", "unknown").kw("err", "scan");
        line.kw("status", s.scan_status.unwrap_or("-"));
        line.kv("scan_wait", s.scan.frames as i64).kv("scan_err", s.scan.errors as i64);
        line.kv("band_y", s.band_y as i64);
        line.kv("max_x", s.max_x as i64).kv("max_y", s.max_y as i64);
        line.kv("spawns", s.spawns as i64);
        line.kv("frame", vera20k_sdk::frame() as i64);
        emit(&line);
    }

    fn summary(s: &State) {
        let mut starts = [Start::default(); MAX_SPAWNS];
        let mut read = 0;
        for i in 0..s.spawns {
            let z = |slot| s.anchors.value(i, slot).unwrap_or(-1);
            starts[i] = Start {
                normal: z(Z_NORMAL),
                destroyer: z(Z_DESTROYER),
                amph: z(Z_AMPHIBIOUS),
            };
            read += is_zone(starts[i].normal) as i64;
        }
        let starts = &starts[..s.spawns];
        let mut banks = [NO_BANKS; MAX_BRIDGES];
        let mut nb = 0;
        let (mut high, mut split_hi, mut split_lo) = (0, 0, 0);
        for b in 0..s.nbridges {
            let hi = s.bridges[b].high;
            high += hi as i64;
            if s.banked[b] {
                banks[nb] = s.banks[b];
                let split = (s.banks[b].normal[0] != s.banks[b].normal[1]) as i64;
                if hi {
                    split_hi += split;
                } else {
                    split_lo += split;
                }
                nb += 1;
            }
        }
        let (water_zone, water_max) = s.water.largest().unwrap_or((-1, 0));
        let verdict = classify(starts, &banks[..nb], water_max);
        // Ore fields whose anchor shares no start's Zone.Normal.
        let mut ore_off = 0;
        let mut ore_read = 0;
        let first_ore = s.spawns + s.nbridges * 4 * BANK_REACH as usize;
        for f in 0..s.nfields {
            match s.anchors.value(first_ore + f, Z_NORMAL) {
                Some(z) if is_zone(z) => {
                    ore_read += 1;
                    ore_off += (!starts.iter().any(|st| st.normal == z)) as i64;
                }
                _ => {}
            }
        }
        // Counts behind the verdict, which the T8 batch does not need.
        let mut line = Line::new();
        line.s("CONN_DIAG");
        line.kv("rows", s.rows as i64);
        line.kv("scan_wait", s.scan.frames as i64).kv("scan_err", s.scan.errors as i64);
        line.kv("anchor_retry", s.anchors.retry_frames as i64);
        line.kv("pieces", s.pieces as i64).kv("decks", s.decks.len() as i64);
        line.kv("decks_unordered", s.decks.unordered as i64);
        line.kv("water_cells", s.water.cells as i64).kv("water_bodies", s.water.bodies() as i64);
        line.kv("water_zone", water_zone).kv("water_unzoned", s.water.unzoned as i64);
        line.kv("ore_buckets", s.ore.buckets() as i64).kv("ore_read", ore_read);
        line.kv("drop_decks", s.decks.dropped as i64);
        line.kv("drop_bridges", s.bridges_dropped as i64);
        line.kv("drop_fields", s.fields_dropped as i64);
        line.kv("drop_anchors", s.anchors.dropped as i64);
        line.kv("drop_water", s.water.overflow as i64);
        line.kv("ore_outside", s.ore.outside as i64);
        emit(&line);

        let mut line = Line::new();
        line.s("CONN");
        map_fields(&mut line, s);
        match verdict {
            Ok(v) => {
                line.kw("class", v.class.name()).kw("land", v.land.name()).kw("via", v.via.name());
            }
            Err(why) => {
                line.kw("class", "unknown").kw("land", "unknown").kw("err", why.name());
            }
        }
        line.kv("max_x", s.max_x as i64).kv("max_y", s.max_y as i64);
        line.kv("bridges", s.nbridges as i64).kv("hi", high);
        line.kv("banked", nb as i64).kv("split", split_hi + split_lo);
        line.kv("split_hi", split_hi).kv("split_lo", split_lo);
        line.kv("spawns", s.spawns as i64).kv("spawns_read", read);
        if let Ok(v) = verdict {
            line.kv("groups", v.groups as i64).kv("bridged", v.bridged_groups as i64);
            line.kv("wall", v.wall_groups as i64).kv("amph_groups", v.amph_groups as i64);
            if v.amph_warn {
                line.kw("warn", "amph_split");
            }
        }
        line.kv("water_max", water_max as i64).kv("water_big", s.water.at_least(WATER_MIN) as i64);
        line.kv("ore_cells", s.ore.cells as i64).kv("ore_fields", s.nfields as i64);
        line.kv("ore_off_spawn_zone", ore_off);
        let dropped = s.decks.dropped as i64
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
