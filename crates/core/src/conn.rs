//! Map connectivity from engine zones: the anchor reads of the
//! connectivity service (DESIGN 2.11) and the map classes of the T8
//! connectivity bot (P0-TASKS W3, DESIGN 8.3).
//!
//! The bot reads cells; this module decides what to read and what it
//! means:
//! - [`is_bridge_overlay`]: which overlay IDs are bridge decks;
//! - [`DeckGroups`]: bridge deck cells into bridges, [`merge_bridges`]:
//!   collinear fragments of one bridge into one, and
//!   [`Bridge::bank_candidates`]: the cells just past each end, where the
//!   service reads a bank's zone (a deck cell reads the zone below it,
//!   DESIGN 2.11), [`pick_bank`]: which of them is the bank;
//! - [`OreGrid`]: ore cells into fields, one anchor cell per field, joined
//!   as the scan adds them and listed a slice per frame;
//! - [`ZoneTally`]: water cells per `Zone.Water` body;
//! - [`Anchors`]: anchor cells and their zone reads, retried while the
//!   engine answers that zones are not built yet (`Zone.*` is
//!   `Unsupported` before the first frame's zones, R28); [`Retry`]: the
//!   same cap for the scan;
//! - [`classify`]: land, water or island.
//!
//! Zone labels 0, 1 and `0xFFFF` are not zones ([`is_zone`]): the engine
//! gives every cell a movement class cannot enter label 1, numbers the
//! connected parts from 2 and leaves node 0 at the invalid label
//! (vera20k `bbc59d12b3:src/map/zone_build.rs:407-445`
//! `rebuild_zone_ids_for_passability`). Two cells with label 1 are not
//! connected.
//!
//! Everything is fixed capacity (no allocator), integers only.

/// The movement zones read at every anchor by default (DESIGN 2.11): one
/// per class of the table there.
pub const ZONES: [&str; 5] = [
    "Zone.Normal",
    "Zone.Destroyer",
    "Zone.Infantry",
    "Zone.Amphibious",
    "Zone.Water",
];
/// Positions in an anchor's read: the five [`ZONES`], then `LandType` and
/// `Height`.
pub const Z_NORMAL: usize = 0;
pub const Z_DESTROYER: usize = 1;
pub const Z_INFANTRY: usize = 2;
pub const Z_AMPHIBIOUS: usize = 3;
pub const Z_WATER: usize = 4;
pub const LAND_TYPE: usize = 5;
pub const HEIGHT: usize = 6;
/// Values one anchor read gives: the five zones, `LandType` and `Height`.
pub const READ: usize = 7;

/// `LandType` values (RFC appendix 8.3 enum 12; vera20k
/// `rules/terrain_rules.rs`).
pub const LAND_WATER: i64 = 2;
pub const LAND_ROCK: i64 = 3;
pub const LAND_WALL: i64 = 4;

/// Whether a cell of `LandType` `land` is ground a land unit can stand on
/// (not water, rock or wall).
pub fn is_ground(land: i64) -> bool {
    !matches!(land, LAND_WATER | LAND_ROCK | LAND_WALL)
}

/// The label a movement zone gives every cell its class cannot enter.
pub const ZONE_BLOCKED: i64 = 1;
/// The engine's invalid zone label (node 0).
pub const ZONE_INVALID: i64 = 0xFFFF;

/// Whether `zone` (a `Zone.*` read) names a connected part: 2 or more and
/// not the invalid label. 1 is "cannot enter" and 0 is unset; neither
/// links two cells.
pub fn is_zone(zone: i64) -> bool {
    zone >= 2 && zone != ZONE_INVALID && zone != i64::from(u32::MAX)
}

/// Whether overlay ID `id` is a bridge deck. The engine knows bridges by
/// their fixed position in `[OverlayTypes]`, not by an INI flag (vera20k
/// `bbc59d12b3:src/rules/overlay_types.rs` `is_bridge_overlay_index`).
pub fn is_bridge_overlay(id: i32) -> bool {
    matches!(id, 24 | 25 | 237 | 238 | 74..=101 | 122..=125 | 205..=236)
}

/// Whether bridge overlay `id` is a high bridge (BRIDGE1/2, BRIDGEB1/2).
pub fn is_high_bridge(id: i32) -> bool {
    matches!(id, 24 | 25 | 237 | 238)
}

/// The overlay ID range one cell `find` asks for before
/// [`is_bridge_overlay`] filters: every bridge ID lies in it.
pub const BRIDGE_ID_MIN: i32 = 24;
pub const BRIDGE_ID_MAX: i32 = 238;

/// A cell position.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Xy {
    pub x: i32,
    pub y: i32,
}

impl Xy {
    pub const fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

/// One bridge deck cell as the scan found it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct DeckCell {
    pub at: Xy,
    pub overlay: i32,
}

/// One bridge: a connected group of deck cells (8-neighbour), or several
/// such groups that [`merge_bridges`] joined.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Bridge {
    pub min: Xy,
    pub max: Xy,
    pub cells: u32,
    pub high: bool,
    /// The smallest and largest overlay ID among its cells.
    pub overlay_min: i32,
    pub overlay_max: i32,
    /// The first high-bridge overlay ID among its cells, 0 for none.
    pub high_overlay: i32,
    /// Deck groups merged into it (1: one group).
    pub parts: u16,
}

/// How far past a bridge end the bank candidates reach. A high bridge's
/// deck can end over a ramp or cliff cell, so its bank may lie a few cells
/// further (XMP04T8 at `bbc59d12b3`: three cells were not enough). Also
/// the largest gap [`merge_bridges`] closes.
pub const BANK_REACH: i32 = 6;

impl Bridge {
    /// Whether the bridge runs along x. A high bridge says so by its
    /// overlay: BRIDGE1/BRIDGEB1 (24/237) run along x, BRIDGE2/BRIDGEB2
    /// (25/238) along y (vera20k `map/resolved_terrain.rs`
    /// `BridgeDirection`; XMP14T2's four high bridges at `bbc59d12b3`
    /// agree). A low bridge's overlay names a crosswise axis
    /// (`bridge_state/ordinary.rs`), so its box decides: x when its x
    /// extent is at least its y extent.
    pub fn along_x(&self) -> bool {
        if self.high {
            return matches!(self.high_overlay, 24 | 237);
        }
        self.max.x - self.min.x >= self.max.y - self.min.y
    }

    /// Whether [`Bridge::along_x`] is certain: a high bridge, or a low one
    /// whose box is longer one way. Otherwise the bot may try the other
    /// axis's ends.
    pub fn axis_known(&self) -> bool {
        self.high || self.max.x - self.min.x != self.max.y - self.min.y
    }

    /// Whether the bridge may run along x (`along_x`) or y: its known
    /// axis, or either when the axis is not known.
    fn may_run(&self, along_x: bool) -> bool {
        !self.axis_known() || self.along_x() == along_x
    }

    /// Bank candidates: for each of the four ends (low x, high x, low y,
    /// high y), the [`BANK_REACH`] cells beyond it through the middle of
    /// the bridge, nearest first. The bot takes, per end, the candidate
    /// [`pick_bank`] names and the ends of the axis [`Bridge::along_x`]
    /// names; the other two ends are kept for one-cell bridges whose axis
    /// the box does not show.
    pub fn bank_candidates(&self) -> [[Xy; BANK_REACH as usize]; 4] {
        let mid = Xy::new((self.min.x + self.max.x) / 2, (self.min.y + self.max.y) / 2);
        let mut out = [[Xy::default(); BANK_REACH as usize]; 4];
        for k in 0..BANK_REACH {
            let d = k + 1;
            out[0][k as usize] = Xy::new(self.min.x - d, mid.y);
            out[1][k as usize] = Xy::new(self.max.x + d, mid.y);
            out[2][k as usize] = Xy::new(mid.x, self.min.y - d);
            out[3][k as usize] = Xy::new(mid.x, self.max.y + d);
        }
        out
    }
}

/// What a bank candidate read gave: its `LandType`, `Zone.Normal` and
/// `Height`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct BankCell {
    pub land: i64,
    pub normal: i64,
    pub height: i64,
}

impl BankCell {
    /// Ground in a real `Zone.Normal` part ([`is_ground`], [`is_zone`]).
    pub fn usable(&self) -> bool {
        is_ground(self.land) && is_zone(self.normal)
    }
}

/// Which of one end's candidates (`None`: not read, off the map) is the
/// bank: its position in `cells`.
/// - Only a [`BankCell::usable`] cell: ground whose `Zone.Normal` is a
///   real part. A cell with label 1 (no land unit enters it) is passed
///   over, so the next candidate is tried.
/// - A low bridge: the nearest such cell.
/// - A high bridge (`high`): the nearest such cell on the highest
///   `Height` among them, the cliff top level with the deck, not the road
///   or beach under the bridge.
pub fn pick_bank(cells: &[Option<BankCell>], high: bool) -> Option<usize> {
    let usable = |c: &Option<BankCell>| c.filter(BankCell::usable);
    if !high {
        return cells.iter().position(|c| usable(c).is_some());
    }
    let top = cells.iter().filter_map(usable).map(|c| c.height).max()?;
    cells.iter().position(|c| usable(c).is_some_and(|c| c.height == top))
}

/// Bridge deck cells grouped into bridges (8-neighbour) as the scan adds
/// them, then listed a slice per call, like [`OreGrid`].
///
/// [`DeckGroups::push`] takes cells in scan order (y, then x; the engine's
/// cell `find` returns them so, and the scan goes down the map) and joins
/// each with its left neighbour and the up to three cells above it, found
/// with a pointer that only moves forward in the row above: a few
/// operations per cell, however many decks share a row. A cell out of
/// that order is counted in [`DeckGroups::unordered`] (and still joined
/// as far as the order allows).
pub struct DeckGroups<const N: usize> {
    pub cells: [DeckCell; N],
    parent: [u16; N],
    slot: [u16; N],
    len: usize,
    /// The current row's first cell; the row above's cells
    /// (`above..above_end`, empty when that row has none); the pointer into
    /// it.
    row: usize,
    above: usize,
    above_end: usize,
    next_above: usize,
    /// [`DeckGroups::bridges`] progress.
    listed: usize,
    made: usize,
    out_dropped: usize,
    /// Cells that did not fit.
    pub dropped: u32,
    /// Cells that came out of scan order.
    pub unordered: u32,
}

impl<const N: usize> Default for DeckGroups<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> DeckGroups<N> {
    pub const fn new() -> Self {
        Self {
            cells: [DeckCell { at: Xy::new(0, 0), overlay: 0 }; N],
            parent: [0; N],
            slot: [0; N],
            len: 0,
            row: 0,
            above: 0,
            above_end: 0,
            next_above: 0,
            listed: 0,
            made: 0,
            out_dropped: 0,
            dropped: 0,
            unordered: 0,
        }
    }

    /// Deck cells kept.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Adds the next deck cell in scan order.
    pub fn push(&mut self, cell: DeckCell) {
        if self.len == N || self.len >= u16::MAX as usize {
            self.dropped += 1;
            return;
        }
        let i = self.len;
        let at = cell.at;
        self.cells[i] = cell;
        self.parent[i] = i as u16;
        self.len += 1;
        if i == 0 {
            return;
        }
        let last = self.cells[i - 1].at;
        if (at.y, at.x) <= (last.y, last.x) {
            self.unordered += 1;
        }
        if at.y != last.y {
            // A new row: the row just ended is the one above if adjacent.
            if at.y == last.y + 1 {
                (self.above, self.above_end) = (self.row, i);
            } else {
                (self.above, self.above_end) = (i, i);
            }
            self.row = i;
            self.next_above = self.above;
        } else if at.x == last.x + 1 {
            union(&mut self.parent, i, i - 1);
        }
        // The row above: cells at x-1 ..= x+1.
        while self.next_above < self.above_end && self.cells[self.next_above].at.x < at.x - 1 {
            self.next_above += 1;
        }
        let mut q = self.next_above;
        while q < self.above_end && self.cells[q].at.x <= at.x + 1 {
            union(&mut self.parent, i, q);
            q += 1;
        }
    }

    /// Lists the bridges into `out`, at most `max` cells per call, in the
    /// scan order of their first cell. Call after the last
    /// [`DeckGroups::push`] until it returns `Some((bridges, dropped))`:
    /// how many `out` holds, and how many did not fit.
    pub fn bridges(&mut self, out: &mut [Bridge], max: usize) -> Option<(usize, usize)> {
        let end = self.len.min(self.listed.saturating_add(max));
        for i in self.listed..end {
            let root = find(&mut self.parent, i);
            let c = self.cells[i];
            if root == i {
                // A root is its bridge's first cell (`union` keeps the
                // smaller index), so it comes before the rest of its cells.
                if self.made == out.len() {
                    self.out_dropped += 1;
                    self.slot[i] = u16::MAX;
                    continue;
                }
                self.slot[i] = self.made as u16;
                out[self.made] = Bridge {
                    min: c.at,
                    max: c.at,
                    cells: 0,
                    high: false,
                    overlay_min: c.overlay,
                    overlay_max: c.overlay,
                    high_overlay: 0,
                    parts: 1,
                };
                self.made += 1;
            }
            let s = self.slot[root];
            if s == u16::MAX {
                continue;
            }
            let bridge = &mut out[s as usize];
            bridge.min = Xy::new(bridge.min.x.min(c.at.x), bridge.min.y.min(c.at.y));
            bridge.max = Xy::new(bridge.max.x.max(c.at.x), bridge.max.y.max(c.at.y));
            bridge.cells += 1;
            if is_high_bridge(c.overlay) && !bridge.high {
                bridge.high = true;
                bridge.high_overlay = c.overlay;
            }
            bridge.overlay_min = bridge.overlay_min.min(c.overlay);
            bridge.overlay_max = bridge.overlay_max.max(c.overlay);
        }
        self.listed = end;
        (end == self.len).then_some((self.made, self.out_dropped))
    }
}

/// Whether `a` and `b` are pieces of one bridge: the same kind (high or
/// low), on one line along an axis both may run along (their boxes overlap
/// across it), and at most [`BANK_REACH`] cells apart along it.
fn mergeable(a: &Bridge, b: &Bridge) -> bool {
    if a.high != b.high {
        return false;
    }
    let overlap = |a0: i32, a1: i32, b0: i32, b1: i32| a0 <= b1 && b0 <= a1;
    for along_x in [true, false] {
        if !(a.may_run(along_x) && b.may_run(along_x)) {
            continue;
        }
        let (across, gap) = if along_x {
            (
                overlap(a.min.y, a.max.y, b.min.y, b.max.y),
                a.min.x.max(b.min.x) - a.max.x.min(b.max.x) - 1,
            )
        } else {
            (
                overlap(a.min.x, a.max.x, b.min.x, b.max.x),
                a.min.y.max(b.min.y) - a.max.y.min(b.max.y) - 1,
            )
        };
        if across && gap <= BANK_REACH {
            return true;
        }
    }
    false
}

/// Merges the pieces of one bridge (see [`mergeable`]) that
/// [`DeckGroups`] split: a high bridge carries its deck overlay on a
/// few cells only, and a low bridge's end block can sit a row past its
/// deck (XMP04T8 at `bbc59d12b3`). `bridges` must be in
/// [`DeckGroups::bridges`]' order (smallest y of each first); merged bridges
/// keep it, and the first piece's place. Returns how many are left.
pub fn merge_bridges(bridges: &mut [Bridge]) -> usize {
    let mut n = bridges.len();
    let mut i = 0;
    while i < n {
        let mut j = i + 1;
        while j < n {
            // Sorted by min.y: nothing past here is within reach of i.
            if bridges[j].min.y > bridges[i].max.y + BANK_REACH + 1 {
                break;
            }
            if !mergeable(&bridges[i], &bridges[j]) {
                j += 1;
                continue;
            }
            let b = bridges[j];
            let a = &mut bridges[i];
            a.min = Xy::new(a.min.x.min(b.min.x), a.min.y.min(b.min.y));
            a.max = Xy::new(a.max.x.max(b.max.x), a.max.y.max(b.max.y));
            a.cells += b.cells;
            a.overlay_min = a.overlay_min.min(b.overlay_min);
            a.overlay_max = a.overlay_max.max(b.overlay_max);
            a.parts = a.parts.saturating_add(b.parts);
            bridges.copy_within(j + 1..n, j);
            n -= 1;
            // i grew: look again from its next neighbour.
            j = i + 1;
        }
        i += 1;
    }
    n
}

fn find(parent: &mut [u16], mut i: usize) -> usize {
    while parent[i] as usize != i {
        let up = parent[parent[i] as usize];
        parent[i] = up;
        i = up as usize;
    }
    i
}

/// Joins the sets of `a` and `b`, keeping the smaller index as the root
/// (so a root is the first cell of its bridge in scan order).
fn union(parent: &mut [u16], a: usize, b: usize) {
    let (ra, rb) = (find(parent, a), find(parent, b));
    if ra != rb {
        let (lo, hi) = if ra < rb { (ra, rb) } else { (rb, ra) };
        parent[hi] = lo as u16;
    }
}

/// Ore cells bucketed [`OreGrid::BUCKET`] by [`OreGrid::BUCKET`] cells;
/// touching buckets (8-neighbour) form one field.
///
/// The cost is spread over the scan: [`OreGrid::add`] joins a bucket with
/// its occupied neighbours the first time it is occupied, and
/// [`OreGrid::fields`] lists the fields at most a given number of buckets
/// per call. The grid has an empty border bucket on each side, so a
/// neighbour is never off the grid.
pub struct OreGrid {
    /// Ore cells per bucket (bordered: [`OreGrid::W`] per row).
    counts: [u16; Self::CELLS],
    /// The first ore cell seen in each bucket.
    first: [u32; Self::CELLS],
    /// Each bucket's position in `occupied`.
    index: [u16; Self::CELLS],
    /// Occupied buckets in first-seen order.
    occupied: [u16; Self::INNER],
    /// Union-find over `occupied` positions: the smaller position is the
    /// root.
    parent: [u16; Self::INNER],
    /// Per occupied root: its field in the output.
    slot: [u16; Self::INNER],
    used: usize,
    /// [`OreGrid::fields`] progress: buckets listed, fields made, fields
    /// that did not fit.
    listed: usize,
    made: usize,
    dropped: usize,
    /// Ore cells outside the grid (coordinates of 512 or more).
    pub outside: u32,
    pub cells: u32,
}

/// One ore field: its anchor (the first ore cell of its fullest bucket)
/// and size in ore cells.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct OreField {
    pub anchor: Xy,
    pub cells: u32,
    /// Ore cells in the anchor's bucket.
    pub bucket_cells: u16,
}

impl Default for OreGrid {
    fn default() -> Self {
        Self::new()
    }
}

impl OreGrid {
    pub const BUCKET: i32 = 4;
    /// Buckets per side: cells 0..512.
    pub const SIDE: usize = 128;
    /// Buckets per bordered row.
    const W: usize = Self::SIDE + 2;
    const CELLS: usize = Self::W * Self::W;
    const INNER: usize = Self::SIDE * Self::SIDE;
    /// The eight neighbours' offsets in the bordered grid.
    const NEIGHBOURS: [isize; 8] = {
        let w = Self::W as isize;
        [-w - 1, -w, -w + 1, -1, 1, w - 1, w, w + 1]
    };

    pub const fn new() -> Self {
        Self {
            counts: [0; Self::CELLS],
            first: [0; Self::CELLS],
            index: [0; Self::CELLS],
            occupied: [0; Self::INNER],
            parent: [0; Self::INNER],
            slot: [0; Self::INNER],
            used: 0,
            listed: 0,
            made: 0,
            dropped: 0,
            outside: 0,
            cells: 0,
        }
    }

    /// Adds one ore cell. A bucket's first cell joins it with every
    /// occupied neighbour, so each touching pair is joined once, when its
    /// second bucket fills, in any order the cells come.
    pub fn add(&mut self, at: Xy) {
        self.cells += 1;
        let (bx, by) = (at.x / Self::BUCKET, at.y / Self::BUCKET);
        if at.x < 0 || at.y < 0 || bx as usize >= Self::SIDE || by as usize >= Self::SIDE {
            self.outside += 1;
            return;
        }
        let b = (by as usize + 1) * Self::W + bx as usize + 1;
        if self.counts[b] == 0 {
            let i = self.used;
            self.first[b] = (at.x as u32) << 16 | at.y as u32;
            self.occupied[i] = b as u16;
            self.index[b] = i as u16;
            self.parent[i] = i as u16;
            self.used += 1;
            for off in Self::NEIGHBOURS {
                let nb = b.wrapping_add_signed(off);
                if self.counts[nb] != 0 {
                    union(&mut self.parent, i, self.index[nb] as usize);
                }
            }
        }
        self.counts[b] = self.counts[b].saturating_add(1);
    }

    /// Occupied buckets.
    pub fn buckets(&self) -> usize {
        self.used
    }

    /// Lists the fields into `out`, at most `max` buckets per call, in the
    /// order their first bucket was seen. Call after the last
    /// [`OreGrid::add`] until it returns `Some((fields, dropped))`: how
    /// many fields `out` holds, and how many did not fit.
    pub fn fields(&mut self, out: &mut [OreField], max: usize) -> Option<(usize, usize)> {
        let end = self.used.min(self.listed.saturating_add(max));
        for i in self.listed..end {
            let root = find(&mut self.parent, i);
            if root == i {
                // The root is the field's first bucket (smaller position).
                if self.made == out.len() {
                    self.dropped += 1;
                    self.slot[i] = u16::MAX;
                    continue;
                }
                self.slot[i] = self.made as u16;
                out[self.made] = OreField::default();
                self.made += 1;
            }
            let s = self.slot[root];
            if s == u16::MAX {
                continue;
            }
            let b = self.occupied[i] as usize;
            let field = &mut out[s as usize];
            let first = self.first[b];
            // The anchor: the first cell of the fullest bucket (the earlier
            // bucket on a tie).
            if field.cells == 0 || self.counts[b] > field.bucket_cells {
                field.anchor = Xy::new((first >> 16) as i32, (first & 0xFFFF) as i32);
                field.bucket_cells = self.counts[b];
            }
            field.cells += u32::from(self.counts[b]);
        }
        self.listed = end;
        (end == self.used).then_some((self.made, self.dropped))
    }
}

/// Cells per zone ID, for water bodies (`Zone.Water` of water cells).
/// Labels that are not zones ([`is_zone`]) are counted apart.
pub struct ZoneTally<const N: usize> {
    zones: [i64; N],
    counts: [u32; N],
    used: usize,
    /// The last zone's position: neighbouring cells are mostly in one body.
    last: usize,
    /// Cells whose zone did not fit in the table.
    pub overflow: u32,
    /// Cells whose label is not a zone (0, 1, `0xFFFF`).
    pub unzoned: u32,
    pub cells: u32,
}

impl<const N: usize> Default for ZoneTally<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> ZoneTally<N> {
    pub const fn new() -> Self {
        Self {
            zones: [0; N],
            counts: [0; N],
            used: 0,
            last: 0,
            overflow: 0,
            unzoned: 0,
            cells: 0,
        }
    }

    pub fn add(&mut self, zone: i64) {
        self.cells += 1;
        if !is_zone(zone) {
            self.unzoned += 1;
            return;
        }
        if self.last < self.used && self.zones[self.last] == zone {
            self.counts[self.last] += 1;
        } else if let Some(i) = self.zones[..self.used].iter().position(|&z| z == zone) {
            self.counts[i] += 1;
            self.last = i;
        } else if self.used < N {
            self.zones[self.used] = zone;
            self.counts[self.used] = 1;
            self.last = self.used;
            self.used += 1;
        } else {
            self.overflow += 1;
        }
    }

    /// Distinct zones seen (overflowed ones not counted).
    pub fn bodies(&self) -> usize {
        self.used
    }

    /// The largest body's zone and cell count (the first seen on a tie).
    pub fn largest(&self) -> Option<(i64, u32)> {
        (0..self.used)
            .max_by_key(|&i| (self.counts[i], core::cmp::Reverse(i)))
            .map(|i| (self.zones[i], self.counts[i]))
    }

    /// Bodies of at least `min` cells.
    pub fn at_least(&self, min: u32) -> usize {
        self.counts[..self.used].iter().filter(|&&c| c >= min).count()
    }
}

/// A capped count of frames on which a read had to wait (zones not built
/// yet) or failed. [`Anchors`] and the bot's scan use the same cap.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Retry {
    /// Frames that waited.
    pub frames: u32,
    /// Of them, frames whose failure was not "not ready".
    pub errors: u32,
}

impl Retry {
    pub const MAX_FRAMES: u32 = 120;

    pub const fn new() -> Self {
        Self { frames: 0, errors: 0 }
    }

    /// Counts one failed frame (`not_ready`: the engine said zones are not
    /// built yet). Returns false once [`Retry::MAX_FRAMES`] are used up:
    /// stop and report.
    pub fn fail(&mut self, not_ready: bool) -> bool {
        self.frames += 1;
        self.errors += u32::from(!not_ready);
        self.frames < Self::MAX_FRAMES
    }
}

/// What a cell read gave.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CellRead {
    /// The five [`ZONES`], `LandType` and `Height`.
    Read([i64; READ]),
    /// The engine has not built zones yet (`Unsupported`): read again on a
    /// later frame.
    NotReady,
    /// Not a map cell (`NotFound`) or another failure: no value.
    Missing,
}

/// The state of one anchor.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AnchorState {
    Pending,
    Read([i64; READ]),
    Missing,
}

/// What an anchor stands for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AnchorKind {
    /// Start waypoint `n`.
    Spawn(u8),
    /// Bank candidate `k` (0 nearest) of end `end` (see
    /// [`Bridge::bank_candidates`]) of bridge `bridge`.
    Bank { bridge: u16, end: u8, k: u8 },
    /// Ore field `field`'s anchor cell.
    Ore(u16),
}

/// Anchor cells and their reads. The bot asks [`Anchors::batch`] for the
/// next pending anchors, reads each and reports with [`Anchors::apply`];
/// a [`CellRead::NotReady`] leaves the anchor pending and counts one retry
/// frame. After [`Anchors::MAX_RETRY_FRAMES`] such frames the remaining
/// anchors become missing ([`Anchors::give_up`]).
pub struct Anchors<const N: usize> {
    pub at: [Xy; N],
    pub kind: [AnchorKind; N],
    pub state: [AnchorState; N],
    pub len: usize,
    /// Anchors that did not fit.
    pub dropped: u32,
    /// Frames on which a read answered that zones were not ready.
    pub retry_frames: u32,
    retried_this_frame: bool,
}

impl<const N: usize> Default for Anchors<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Anchors<N> {
    pub const MAX_RETRY_FRAMES: u32 = Retry::MAX_FRAMES;

    pub const fn new() -> Self {
        Self {
            at: [Xy::new(0, 0); N],
            kind: [AnchorKind::Spawn(0); N],
            state: [AnchorState::Pending; N],
            len: 0,
            dropped: 0,
            retry_frames: 0,
            retried_this_frame: false,
        }
    }

    pub fn push(&mut self, at: Xy, kind: AnchorKind) -> Option<usize> {
        if self.len == N {
            self.dropped += 1;
            return None;
        }
        self.at[self.len] = at;
        self.kind[self.len] = kind;
        self.state[self.len] = AnchorState::Pending;
        self.len += 1;
        Some(self.len - 1)
    }

    /// Starts a frame's reads.
    pub fn begin_frame(&mut self) {
        self.retried_this_frame = false;
    }

    /// Up to `max` pending anchors, as indices into `out`; how many.
    pub fn batch(&self, max: usize, out: &mut [usize]) -> usize {
        let mut n = 0;
        for i in 0..self.len {
            if n == max.min(out.len()) {
                break;
            }
            if self.state[i] == AnchorState::Pending {
                out[n] = i;
                n += 1;
            }
        }
        n
    }

    /// Records anchor `i`'s read. Returns false when zones are not ready,
    /// so the bot stops reading for this frame.
    pub fn apply(&mut self, i: usize, read: CellRead) -> bool {
        match read {
            CellRead::Read(values) => {
                self.state[i] = AnchorState::Read(values);
                true
            }
            CellRead::Missing => {
                self.state[i] = AnchorState::Missing;
                true
            }
            CellRead::NotReady => {
                if !self.retried_this_frame {
                    self.retried_this_frame = true;
                    self.retry_frames += 1;
                }
                false
            }
        }
    }

    pub fn pending(&self) -> usize {
        self.state[..self.len]
            .iter()
            .filter(|s| **s == AnchorState::Pending)
            .count()
    }

    /// Whether the retries are used up.
    pub fn exhausted(&self) -> bool {
        self.retry_frames >= Self::MAX_RETRY_FRAMES
    }

    /// Marks every pending anchor missing.
    pub fn give_up(&mut self) {
        for s in self.state[..self.len].iter_mut() {
            if *s == AnchorState::Pending {
                *s = AnchorState::Missing;
            }
        }
    }

    /// Anchor `i`'s value at `slot` ([`Z_NORMAL`] .. [`HEIGHT`]).
    pub fn value(&self, i: usize, slot: usize) -> Option<i64> {
        match self.state[i] {
            AnchorState::Read(values) => Some(values[slot]),
            _ => None,
        }
    }

    /// Anchor `i` as a bank candidate.
    pub fn bank_cell(&self, i: usize) -> Option<BankCell> {
        match self.state[i] {
            AnchorState::Read(v) => Some(BankCell {
                land: v[LAND_TYPE],
                normal: v[Z_NORMAL],
                height: v[HEIGHT],
            }),
            _ => None,
        }
    }
}

/// Map classes (DESIGN 8.3).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    /// Every start reaches every other by land, and no water body of
    /// [`WATER_MIN`] cells or more.
    Land,
    /// Every start reaches every other by land (possibly only with a
    /// condition, `land=cond`), and a water body of [`WATER_MIN`] cells or
    /// more.
    Water,
    /// Some start cannot reach another by land, not even over a bridge or
    /// through a wall.
    Island,
}

impl Class {
    pub fn name(self) -> &'static str {
        match self {
            Self::Land => "land",
            Self::Water => "water",
            Self::Island => "island",
        }
    }
}

/// Land links between the starts.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LandLink {
    /// All starts share one `Zone.Normal`.
    Yes,
    /// They share one only on a condition ([`Via`]).
    Cond,
    /// Not even then.
    No,
}

impl LandLink {
    pub fn name(self) -> &'static str {
        match self {
            Self::Yes => "yes",
            Self::Cond => "cond",
            Self::No => "no",
        }
    }
}

/// The condition of a [`LandLink::Cond`] link.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Via {
    /// No condition ([`LandLink::Yes`] or [`LandLink::No`]).
    None,
    /// Bridges whose two banks lie in different `Zone.Normal` parts. That
    /// is a broken bridge, or a low bridge, whose deck the zones do not
    /// link at `bbc59d12b3` (XMP04T8: all four intact low bridges split;
    /// T16).
    Bridge,
    /// `Zone.Destroyer`: a unit that breaks walls and similar obstacles
    /// gets through where `Zone.Normal` does not (DESIGN D-7).
    Wall,
    /// Both: bridges joined over `Zone.Destroyer`.
    BridgeWall,
}

impl Via {
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "-",
            Self::Bridge => "bridge",
            Self::Wall => "wall",
            Self::BridgeWall => "bridge+wall",
        }
    }
}

/// The smallest water body that makes a map a water map. DESIGN 8.3 names
/// no size; set between the two calibration maps of the W3 smoke at
/// `bbc59d12b3`: XMP14T2's largest body is 288 cells and the VERA sea
/// survey found no water route to the enemy there; XMP08T2's is 670
/// cells and VERA built a naval yard in about a third of its games
/// (`~/workspace/ai-vera-air/checkpoint-sea.md:38-39`).
/// The bot prints the largest body, so the T8 batch can be re-cut at
/// another size without rerunning.
pub const WATER_MIN: u32 = 512;

/// One start's zones as read (anything not read: a label that is not a
/// zone, e.g. -1).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Start {
    pub normal: i64,
    pub destroyer: i64,
    pub amph: i64,
}

/// One bridge's two banks: their `Zone.Normal` and `Zone.Destroyer`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Banks {
    pub normal: [i64; 2],
    pub destroyer: [i64; 2],
}

/// The verdict and the numbers behind it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Verdict {
    pub class: Class,
    pub land: LandLink,
    pub via: Via,
    /// Distinct `Zone.Normal` among the starts.
    pub groups: usize,
    /// The same with bridges counted as links.
    pub bridged_groups: usize,
    /// Distinct `Zone.Destroyer` among the starts, bridges counted.
    pub wall_groups: usize,
    /// Distinct `Zone.Amphibious` among the starts.
    pub amph_groups: usize,
    /// An island map whose starts are not all in one `Zone.Amphibious`
    /// either: not even a hover unit links them; check the map.
    pub amph_warn: bool,
}

/// Why [`classify`] gives no verdict.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unknown {
    /// Fewer than two starts.
    TooFewStarts,
    /// A start's `Zone.Normal` was not read or is not a zone
    /// ([`is_zone`]).
    StartUnread,
    /// More distinct zones than [`MAX_ZONES`].
    TooManyZones,
}

impl Unknown {
    pub fn name(self) -> &'static str {
        match self {
            Self::TooFewStarts => "too_few_starts",
            Self::StartUnread => "start_unread",
            Self::TooManyZones => "too_many_zones",
        }
    }
}

/// Most distinct zones [`classify`] handles (starts plus two per bridge).
pub const MAX_ZONES: usize = 256;
/// Most starts [`classify`] looks at.
pub const MAX_STARTS: usize = 16;

/// Zones joined by links: union-find over zone labels.
struct Links {
    zones: [i64; MAX_ZONES],
    parent: [u16; MAX_ZONES],
    used: usize,
}

impl Links {
    fn new() -> Self {
        Self {
            zones: [0; MAX_ZONES],
            parent: [0; MAX_ZONES],
            used: 0,
        }
    }

    fn slot(&mut self, zone: i64) -> Option<usize> {
        if let Some(i) = self.zones[..self.used].iter().position(|&z| z == zone) {
            return Some(i);
        }
        if self.used == MAX_ZONES {
            return None;
        }
        self.zones[self.used] = zone;
        self.parent[self.used] = self.used as u16;
        self.used += 1;
        Some(self.used - 1)
    }

    /// Distinct parts among `starts` once each pair in `links` whose ends
    /// are both zones ([`is_zone`]) joins its two zones. A start whose
    /// label is not a zone is a part of its own.
    fn groups(
        &mut self,
        starts: impl Iterator<Item = i64>,
        links: impl Iterator<Item = [i64; 2]>,
    ) -> Result<usize, Unknown> {
        self.used = 0;
        let mut slots = [usize::MAX; MAX_STARTS];
        let mut n = 0;
        for (k, zone) in starts.take(MAX_STARTS).enumerate() {
            if is_zone(zone) {
                slots[k] = self.slot(zone).ok_or(Unknown::TooManyZones)?;
            }
            n = k + 1;
        }
        for [a, b] in links {
            if a == b || !is_zone(a) || !is_zone(b) {
                continue;
            }
            let (sa, sb) = (
                self.slot(a).ok_or(Unknown::TooManyZones)?,
                self.slot(b).ok_or(Unknown::TooManyZones)?,
            );
            union(&mut self.parent, sa, sb);
        }
        let mut roots = [usize::MAX; MAX_STARTS];
        for k in 0..n {
            if slots[k] != usize::MAX {
                roots[k] = find(&mut self.parent, slots[k]);
            }
        }
        // Each non-zone start counts as its own part.
        let unzoned = roots[..n].iter().filter(|&&r| r == usize::MAX).count();
        Ok(distinct(roots[..n].iter().copied().filter(|&r| r != usize::MAX)) + unzoned)
    }
}

/// Classifies a map from its starts' zones and each bridge's banks
/// ([`Banks`]) and its largest water body in cells.
///
/// - `land=yes`: one `Zone.Normal` part;
/// - `land=cond`: one part once bridges join their banks' parts
///   ([`Via::Bridge`]), or in `Zone.Destroyer` ([`Via::Wall`]; with the
///   bridges, [`Via::BridgeWall`]);
/// - `land=no` otherwise, class island.
///
/// A bank pair with a label that is not a zone (1: cannot be entered) is
/// left out: label 1 is shared by every blocked cell and links nothing.
pub fn classify(starts: &[Start], banks: &[Banks], water_max: u32) -> Result<Verdict, Unknown> {
    if starts.len() < 2 {
        return Err(Unknown::TooFewStarts);
    }
    let starts = &starts[..starts.len().min(MAX_STARTS)];
    if !starts.iter().all(|s| is_zone(s.normal)) {
        return Err(Unknown::StartUnread);
    }
    let mut links = Links::new();
    let normal = || starts.iter().map(|s| s.normal);
    let destroyer = || starts.iter().map(|s| s.destroyer);
    let groups = links.groups(normal(), core::iter::empty())?;
    let bridged_groups = links.groups(normal(), banks.iter().map(|b| b.normal))?;
    let wall_only = links.groups(destroyer(), core::iter::empty())?;
    let wall_groups = links.groups(destroyer(), banks.iter().map(|b| b.destroyer))?;
    let amph_groups = links.groups(starts.iter().map(|s| s.amph), core::iter::empty())?;
    let (land, via) = if groups == 1 {
        (LandLink::Yes, Via::None)
    } else if bridged_groups == 1 {
        (LandLink::Cond, Via::Bridge)
    } else if wall_only == 1 {
        (LandLink::Cond, Via::Wall)
    } else if wall_groups == 1 {
        (LandLink::Cond, Via::BridgeWall)
    } else {
        (LandLink::No, Via::None)
    };
    let class = match land {
        LandLink::No => Class::Island,
        _ if water_max >= WATER_MIN => Class::Water,
        _ => Class::Land,
    };
    Ok(Verdict {
        class,
        land,
        via,
        groups,
        bridged_groups,
        wall_groups,
        amph_groups,
        amph_warn: class == Class::Island && amph_groups > 1,
    })
}

fn distinct(values: impl Iterator<Item = usize> + Clone) -> usize {
    let mut n = 0;
    for (i, v) in values.clone().enumerate() {
        if !values.clone().take(i).any(|w| w == v) {
            n += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn deck(x: i32, y: i32, overlay: i32) -> DeckCell {
        DeckCell {
            at: Xy::new(x, y),
            overlay,
        }
    }

    fn start(normal: i64) -> Start {
        Start {
            normal,
            destroyer: normal,
            amph: 2,
        }
    }

    fn starts(normals: &[i64]) -> Vec<Start> {
        normals.iter().map(|&z| start(z)).collect()
    }

    /// Banks whose `Zone.Destroyer` equals their `Zone.Normal`.
    fn banks(pairs: &[(i64, i64)]) -> Vec<Banks> {
        pairs
            .iter()
            .map(|&(a, b)| Banks {
                normal: [a, b],
                destroyer: [a, b],
            })
            .collect()
    }

    /// Groups `cells` (scan order) through [`DeckGroups`], listing two
    /// cells per call.
    fn group(cells: &[DeckCell], out: &mut [Bridge]) -> (usize, usize) {
        let mut g: Box<DeckGroups<512>> = Box::new(DeckGroups::new());
        for &c in cells {
            g.push(c);
        }
        assert_eq!(g.unordered, 0);
        loop {
            if let Some(done) = g.bridges(out, 2) {
                return done;
            }
        }
    }

    fn cell(land: i64, normal: i64, height: i64) -> Option<BankCell> {
        Some(BankCell { land, normal, height })
    }

    #[test]
    fn bridge_ids() {
        for id in [24, 25, 237, 238, 74, 101, 122, 125, 205, 232, 233, 236] {
            assert!(is_bridge_overlay(id), "{id}");
        }
        for id in [0, 23, 26, 73, 102, 121, 126, 204, 239] {
            assert!(!is_bridge_overlay(id), "{id}");
        }
        assert!(is_high_bridge(24) && is_high_bridge(238) && !is_high_bridge(74));
        assert!((BRIDGE_ID_MIN..=BRIDGE_ID_MAX).contains(&24));
        assert!((BRIDGE_ID_MIN..=BRIDGE_ID_MAX).contains(&238));
    }

    #[test]
    fn zone_labels() {
        for z in [2, 3, 19, 0xFFFE] {
            assert!(is_zone(z), "{z}");
        }
        for z in [-1, 0, 1, 0xFFFF, u32::MAX as i64] {
            assert!(!is_zone(z), "{z}");
        }
    }

    #[test]
    fn decks_group_into_bridges() {
        // A 3-wide high bridge along x (rows 10..12, x 5..9) and a low
        // bridge along y at x=30; scan order is y, then x.
        let mut cells = Vec::new();
        for y in 0..40 {
            for x in 0..40 {
                if (10..=12).contains(&y) && (5..=9).contains(&x) {
                    cells.push(deck(x, y, 24));
                }
                if x == 30 && (20..=25).contains(&y) {
                    cells.push(deck(x, y, 80));
                }
            }
        }
        let mut out = [Bridge::default(); 4];
        let (n, dropped) = group(&cells, &mut out);
        assert_eq!((n, dropped), (2, 0));
        assert_eq!(out[0].min, Xy::new(5, 10));
        assert_eq!(out[0].max, Xy::new(9, 12));
        assert_eq!((out[0].cells, out[0].parts), (15, 1));
        assert_eq!((out[0].overlay_min, out[0].overlay_max, out[1].overlay_min), (24, 24, 80));
        assert!(out[0].high && out[0].along_x());
        assert_eq!(out[1].min, Xy::new(30, 20));
        assert_eq!(out[1].max, Xy::new(30, 25));
        assert!(!out[1].high && !out[1].along_x());
        let banks = out[0].bank_candidates();
        assert_eq!(banks[0][..3], [Xy::new(4, 11), Xy::new(3, 11), Xy::new(2, 11)]);
        assert_eq!(banks[0][5], Xy::new(-1, 11));
        assert_eq!(banks[1][0], Xy::new(10, 11));
        let banks = out[1].bank_candidates();
        assert_eq!(banks[2][0], Xy::new(30, 19));
        assert_eq!(banks[3][2], Xy::new(30, 28));
        assert!(out[0].axis_known() && out[1].axis_known());
        // Two separate bridges stay two.
        assert_eq!(merge_bridges(&mut out[..2]), 2);
    }

    #[test]
    fn decks_join_only_their_8_neighbours() {
        // Row 0: x 0..2 and 10; row 1: x 3 (diagonal to 2), 7 and 11
        // (diagonal to 10); row 3: x 3 (a gap row: not joined to row 1).
        let cells = [
            deck(0, 0, 80),
            deck(1, 0, 80),
            deck(2, 0, 80),
            deck(10, 0, 80),
            deck(3, 1, 80),
            deck(7, 1, 80),
            deck(11, 1, 80),
            deck(3, 3, 80),
        ];
        let mut out = [Bridge::default(); 8];
        let (n, _) = group(&cells, &mut out);
        let sizes: Vec<_> = out[..n].iter().map(|b| (b.min.x, b.min.y, b.cells)).collect();
        assert_eq!(sizes, [(0, 0, 4), (10, 0, 2), (7, 1, 1), (3, 3, 1)]);
        // Out of scan order is counted.
        let mut g: DeckGroups<4> = DeckGroups::new();
        g.push(deck(5, 5, 80));
        g.push(deck(4, 5, 80));
        assert_eq!(g.unordered, 1);
        // Full: dropped.
        g.push(deck(6, 5, 80));
        g.push(deck(7, 5, 80));
        g.push(deck(8, 5, 80));
        assert_eq!((g.len(), g.dropped), (4, 1));
    }

    #[test]
    fn a_high_bridge_takes_its_axis_from_its_overlay() {
        // BRIDGE2 (25) runs along y even where only a short row of its
        // cells carries the overlay.
        let cells = [deck(10, 5, 25), deck(11, 5, 25), deck(12, 5, 25)];
        let mut out = [Bridge::default(); 1];
        group(&cells, &mut out);
        assert!(out[0].high && !out[0].along_x() && out[0].axis_known());
        assert_eq!(out[0].high_overlay, 25);
        // A one-cell low bridge has no known axis.
        let cells = [deck(3, 3, 90)];
        group(&cells, &mut out);
        assert!(!out[0].high && !out[0].axis_known());
    }

    #[test]
    fn a_diagonal_deck_is_one_bridge_and_overflow_is_counted() {
        let cells = [deck(1, 1, 80), deck(2, 2, 80), deck(3, 3, 80), deck(9, 9, 80)];
        let mut out = [Bridge::default(); 1];
        assert_eq!(group(&cells, &mut out), (1, 1));
        assert_eq!(out[0].cells, 3);
    }

    /// The deck cells of XMP04T8's fragments at `bbc59d12b3` (smoke
    /// `runs/p0/w3/conn-XMP04T8.txt`, bridges i=1..4 and i=7..10), in scan
    /// order.
    fn xmp04t8_fragments() -> Vec<DeckCell> {
        let mut cells = Vec::new();
        for y in 172..=186 {
            for x in 160..=240 {
                let low_deck = (198..=200).contains(&x) && (172..=184).contains(&y);
                if low_deck {
                    cells.push(deck(x, y, 101));
                }
                if (x, y) == (200, 186) {
                    cells.push(deck(x, y, 98));
                }
            }
        }
        for x in [163, 164, 165, 166, 167, 176, 177, 178] {
            cells.push(deck(x, 192, 24));
        }
        for x in [132, 133, 138] {
            cells.push(deck(x, 246, 24));
        }
        for x in [111, 112, 119] {
            cells.push(deck(x, 247, 24));
        }
        cells
    }

    #[test]
    fn collinear_fragments_merge_into_one_bridge() {
        let cells = xmp04t8_fragments();
        let mut out = [Bridge::default(); 16];
        let (n, _) = group(&cells, &mut out);
        // As the W3 smoke grouped them: 8 pieces.
        assert_eq!(n, 8);
        let n = merge_bridges(&mut out[..n]);
        let boxes: Vec<_> = out[..n]
            .iter()
            .map(|b| (b.min.x, b.min.y, b.max.x, b.max.y, b.high, b.parts))
            .collect();
        assert_eq!(
            boxes,
            [
                // Low deck plus its end block one row past it.
                (198, 172, 200, 186, false, 2),
                // 8 cells apart: more than BANK_REACH, two bridges.
                (163, 192, 167, 192, true, 1),
                (176, 192, 178, 192, true, 1),
                (132, 246, 138, 246, true, 2),
                // 6 apart: one.
                (111, 247, 119, 247, true, 2),
            ]
        );
        assert_eq!(out[0].cells, 40);
        assert!(!out[0].along_x() && out[3].along_x());
    }

    #[test]
    fn fragments_of_different_kinds_or_lines_stay_apart() {
        let low = |x0, y0, x1, y1| Bridge {
            min: Xy::new(x0, y0),
            max: Xy::new(x1, y1),
            cells: 1,
            overlay_min: 80,
            overlay_max: 80,
            parts: 1,
            ..Bridge::default()
        };
        let high = |x0, y, x1| Bridge {
            high: true,
            high_overlay: 24,
            ..low(x0, y, x1, y)
        };
        // Side by side (parallel along y): not on one line.
        let mut v = [low(10, 10, 12, 20), low(14, 10, 16, 20)];
        assert_eq!(merge_bridges(&mut v), 2);
        // A high and a low piece in line.
        let mut v = [high(10, 5, 12), low(14, 5, 16, 5)];
        assert_eq!(merge_bridges(&mut v), 2);
        // In line along x, but the second runs along y.
        let mut v = [high(10, 5, 12), low(14, 5, 14, 9)];
        assert_eq!(merge_bridges(&mut v), 2);
        // Exactly BANK_REACH apart merges, one more does not.
        let mut v = [high(10, 5, 12), high(13 + BANK_REACH, 5, 20)];
        assert_eq!(merge_bridges(&mut v), 1);
        let mut v = [high(10, 5, 12), high(14 + BANK_REACH, 5, 20)];
        assert_eq!(merge_bridges(&mut v), 2);
        // A chain: the merged first piece reaches the third.
        let mut v = [high(10, 5, 12), high(16, 5, 16), high(22, 5, 23)];
        assert_eq!(merge_bridges(&mut v), 1);
        assert_eq!((v[0].min.x, v[0].max.x, v[0].parts), (10, 23, 3));
    }

    #[test]
    fn bank_is_the_first_usable_candidate() {
        let g = 0; // clear ground
        assert_eq!(pick_bank(&[cell(LAND_WATER, 1, 0), cell(g, 5, 0), cell(1, 5, 0)], false), Some(1));
        assert_eq!(pick_bank(&[None, cell(LAND_ROCK, 5, 0), cell(6, 5, 0)], false), Some(2));
        assert_eq!(pick_bank(&[cell(LAND_WATER, 1, 0), cell(LAND_WALL, 1, 0), None], false), None);
    }

    #[test]
    fn a_sentinel_zone_bank_is_passed_over() {
        // XMP04T8 bridge i=1 north end at `bbc59d12b3`: (199,171) is
        // ground but reads Zone.Normal 1. The bank is the next usable cell.
        let g = 0;
        let end = [cell(g, ZONE_BLOCKED, 0), cell(g, ZONE_INVALID, 0), cell(g, 0, 0), cell(g, 12, 0)];
        assert_eq!(pick_bank(&end, false), Some(3));
        assert_eq!(pick_bank(&end, true), Some(3));
        assert_eq!(pick_bank(&end[..3], false), None);
    }

    #[test]
    fn a_high_bridge_bank_is_on_the_cliff_top() {
        // The road under the deck (height 0) comes first; the cliff top
        // (height 4) is the bank.
        let g = 0;
        let end = [cell(g, 5, 0), cell(g, 5, 1), cell(g, 19, 4), cell(g, 19, 4), cell(LAND_ROCK, 1, 8)];
        assert_eq!(pick_bank(&end, true), Some(2));
        assert_eq!(pick_bank(&end, false), Some(0));
        // A higher cell with label 1 does not count.
        let end = [cell(g, 5, 0), cell(g, ZONE_BLOCKED, 6)];
        assert_eq!(pick_bank(&end, true), Some(0));
    }

    fn ore_fields(grid: &mut OreGrid, out: &mut [OreField], step: usize) -> (usize, usize) {
        loop {
            if let Some(done) = grid.fields(out, step) {
                return done;
            }
        }
    }

    #[test]
    fn ore_fields_split_by_gaps() {
        let mut grid = Box::new(OreGrid::new());
        // Field A: 8x8 at (0,0); field B: 4x4 at (40,40); a lone cell in
        // a bucket touching A diagonally joins A.
        for y in 0..8 {
            for x in 0..8 {
                grid.add(Xy::new(x, y));
            }
        }
        for y in 40..44 {
            for x in 40..44 {
                grid.add(Xy::new(x, y));
            }
        }
        grid.add(Xy::new(9, 9));
        grid.add(Xy::new(600, 2));
        // The far edge of the grid has a neighbour too.
        grid.add(Xy::new(511, 511));
        let mut out = [OreField::default(); 4];
        let (n, dropped) = ore_fields(&mut grid, &mut out, 1024);
        assert_eq!((n, dropped), (3, 0));
        assert_eq!(out[0].cells, 65);
        assert_eq!(out[0].anchor, Xy::new(0, 0));
        assert_eq!(out[1].cells, 16);
        assert_eq!(out[1].anchor, Xy::new(40, 40));
        assert_eq!((out[2].cells, out[2].anchor), (1, Xy::new(511, 511)));
        assert_eq!((grid.cells, grid.outside), (83, 1));
    }

    /// Deterministic shuffle (xorshift), for order tests.
    fn shuffled<T: Copy>(v: &[T], seed: u64) -> Vec<T> {
        let mut v = v.to_vec();
        let mut s = seed;
        for i in (1..v.len()).rev() {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            v.swap(i, (s % (i as u64 + 1)) as usize);
        }
        v
    }

    /// Fields as (cells, sorted) for an order-free comparison.
    fn field_sizes(cells: &[Xy], step: usize) -> Vec<u32> {
        let mut grid = Box::new(OreGrid::new());
        for &c in cells {
            grid.add(c);
        }
        let mut out = [OreField::default(); 64];
        let (n, dropped) = ore_fields(&mut grid, &mut out, step);
        assert_eq!(dropped, 0);
        let mut sizes: Vec<u32> = out[..n].iter().map(|f| f.cells).collect();
        sizes.sort_unstable();
        sizes
    }

    #[test]
    fn ore_fields_do_not_depend_on_the_cell_order_or_the_step() {
        // Shapes whose buckets touch only to the right, left-below, below
        // and right-below of the bucket filled first: an incremental join
        // that looked at the half plane above only would split them.
        let mut cells = Vec::new();
        // A diagonal chain down-left: buckets (10,0), (9,1), (8,2), ...
        for k in 0..6 {
            cells.push(Xy::new((10 - k) * 4, k * 4));
        }
        // A row whose right end is seen first.
        for bx in (20..26).rev() {
            cells.push(Xy::new(bx * 4, 40));
        }
        // A column seen bottom first.
        for by in (20..26).rev() {
            cells.push(Xy::new(200, by * 4));
        }
        // A blob and a lone cell.
        for y in 300..310 {
            for x in 300..311 {
                cells.push(Xy::new(x, y));
            }
        }
        cells.push(Xy::new(400, 400));
        let want = vec![1, 6, 6, 6, 110];
        assert_eq!(field_sizes(&cells, 1024), want);
        assert_eq!(field_sizes(&cells, 1), want);
        for seed in 1..20 {
            assert_eq!(field_sizes(&shuffled(&cells, seed), 7), want, "seed {seed}");
        }
    }

    #[test]
    fn ore_fields_resume_where_they_stopped() {
        let mut grid = Box::new(OreGrid::new());
        for k in 0..10 {
            grid.add(Xy::new(k * 40, 0));
        }
        assert_eq!(grid.buckets(), 10);
        let mut out = [OreField::default(); 4];
        assert_eq!(grid.fields(&mut out, 3), None);
        assert_eq!(grid.fields(&mut out, 3), None);
        assert_eq!(grid.fields(&mut out, 3), None);
        // 10 fields, 4 fit.
        assert_eq!(grid.fields(&mut out, 3), Some((4, 6)));
        assert_eq!(out[3].anchor, Xy::new(120, 0));
    }

    #[test]
    fn water_tally() {
        let mut t: ZoneTally<2> = ZoneTally::new();
        for z in [7, 7, 7, 3, 9, 1, ZONE_INVALID, 0, 3] {
            t.add(z);
        }
        assert_eq!(t.largest(), Some((7, 3)));
        assert_eq!((t.bodies(), t.overflow, t.unzoned, t.cells), (2, 1, 3, 9));
        assert_eq!(t.at_least(2), 2);
        let empty: ZoneTally<2> = ZoneTally::new();
        assert_eq!(empty.largest(), None);
    }

    #[test]
    fn water_tally_tie_goes_to_the_first_body() {
        let mut t: ZoneTally<4> = ZoneTally::new();
        for z in [5, 8, 8, 5] {
            t.add(z);
        }
        assert_eq!(t.largest(), Some((5, 2)));
    }

    #[test]
    fn scan_retries_are_capped() {
        let mut r = Retry::new();
        for _ in 1..Retry::MAX_FRAMES {
            assert!(r.fail(true));
        }
        assert!(!r.fail(false));
        assert_eq!((r.frames, r.errors), (Retry::MAX_FRAMES, 1));
    }

    #[test]
    fn anchors_retry_while_zones_are_not_ready() {
        let mut a: Anchors<4> = Anchors::new();
        a.push(Xy::new(1, 1), AnchorKind::Spawn(0));
        a.push(Xy::new(2, 2), AnchorKind::Spawn(1));
        let mut idx = [0usize; 4];
        // Frame 1: zones not built; the anchor stays pending.
        a.begin_frame();
        assert_eq!(a.batch(4, &mut idx), 2);
        assert!(!a.apply(idx[0], CellRead::NotReady));
        assert_eq!((a.pending(), a.retry_frames), (2, 1));
        // Frame 2: both read; one is off the map.
        a.begin_frame();
        assert_eq!(a.batch(4, &mut idx), 2);
        assert!(a.apply(idx[0], CellRead::Read([5, 5, 5, 6, 1, 0, 4])));
        assert!(a.apply(idx[1], CellRead::Missing));
        assert_eq!(a.pending(), 0);
        assert_eq!(a.value(0, Z_NORMAL), Some(5));
        assert_eq!(a.value(0, LAND_TYPE), Some(0));
        assert_eq!(a.bank_cell(0), Some(BankCell { land: 0, normal: 5, height: 4 }));
        assert_eq!(a.value(1, Z_NORMAL), None);
        assert_eq!(a.bank_cell(1), None);
        assert_eq!(a.retry_frames, 1);
    }

    #[test]
    fn anchors_give_up_after_the_retry_frames() {
        let mut a: Anchors<2> = Anchors::new();
        a.push(Xy::new(1, 1), AnchorKind::Ore(0));
        assert_eq!(a.push(Xy::new(1, 2), AnchorKind::Ore(1)), Some(1));
        assert_eq!(a.push(Xy::new(1, 3), AnchorKind::Ore(2)), None);
        assert_eq!(a.dropped, 1);
        let mut idx = [0usize; 2];
        for _ in 0..Anchors::<2>::MAX_RETRY_FRAMES {
            assert!(!a.exhausted());
            a.begin_frame();
            let n = a.batch(2, &mut idx);
            // Two not-ready answers in one frame count one retry frame.
            for &i in &idx[..n] {
                a.apply(i, CellRead::NotReady);
            }
        }
        assert!(a.exhausted());
        a.give_up();
        assert_eq!(a.pending(), 0);
        assert_eq!(a.state[0], AnchorState::Missing);
    }

    #[test]
    fn land_map() {
        let v = classify(&starts(&[4, 4, 4, 4]), &banks(&[(4, 4)]), 40).unwrap();
        assert_eq!((v.class, v.land, v.via, v.groups, v.bridged_groups), (Class::Land, LandLink::Yes, Via::None, 1, 1));
    }

    #[test]
    fn water_map_with_land_links() {
        let v = classify(&starts(&[4, 4]), &[], WATER_MIN).unwrap();
        assert_eq!((v.class, v.land), (Class::Water, LandLink::Yes));
        let v = classify(&starts(&[4, 4]), &[], WATER_MIN - 1).unwrap();
        assert_eq!(v.class, Class::Land);
    }

    #[test]
    fn a_split_bridge_is_a_conditional_land_link() {
        // Starts in zones 4 and 7; a bridge's banks lie in 7 and 4.
        let v = classify(&starts(&[4, 7]), &banks(&[(7, 4)]), 0).unwrap();
        assert_eq!((v.class, v.land, v.via, v.groups, v.bridged_groups), (Class::Land, LandLink::Cond, Via::Bridge, 2, 1));
        // Chained bridges 4-5-7 join too.
        let v = classify(&starts(&[4, 7]), &banks(&[(4, 5), (5, 7)]), WATER_MIN).unwrap();
        assert_eq!((v.class, v.land, v.via), (Class::Water, LandLink::Cond, Via::Bridge));
    }

    #[test]
    fn island_map() {
        let v = classify(&starts(&[4, 7, 4, 7]), &banks(&[(4, 5)]), 5000).unwrap();
        assert_eq!(
            (v.class, v.land, v.via, v.groups, v.bridged_groups, v.amph_groups, v.amph_warn),
            (Class::Island, LandLink::No, Via::None, 2, 2, 1, false)
        );
    }

    #[test]
    fn the_blocked_label_links_nothing() {
        // Two starts whose banks meet only through label 1 (or 0xFFFF):
        // not linked.
        for sentinel in [ZONE_BLOCKED, ZONE_INVALID, 0] {
            let v = classify(&starts(&[4, 7]), &banks(&[(4, sentinel), (sentinel, 7)]), 0).unwrap();
            assert_eq!((v.land, v.bridged_groups), (LandLink::No, 2), "{sentinel}");
        }
    }

    #[test]
    fn xmp04t8_bank_pairs_through_zone_1_do_not_link_wp3() {
        // The W3 smoke's eight bank pairs on XMP04T8 at `bbc59d12b3`
        // (runs/p0/w3/conn-XMP04T8.txt). wp3 (zone 12) met the others only
        // through two pairs with a zone-1 bank; without them it is cut off.
        let s = starts(&[5, 2, 11, 12]);
        let pairs = [(2, 11), (1, 12), (12, 12), (5, 15), (15, 11), (19, 11), (5, 5), (1, 19)];
        let v = classify(&s, &banks(&pairs), 8525).unwrap();
        assert_eq!((v.class, v.land, v.groups, v.bridged_groups), (Class::Island, LandLink::No, 4, 2));
    }

    #[test]
    fn a_start_outside_any_zone_gives_no_verdict() {
        assert_eq!(classify(&starts(&[4, ZONE_BLOCKED]), &[], 0), Err(Unknown::StartUnread));
        assert_eq!(classify(&starts(&[4, -1]), &[], 0), Err(Unknown::StartUnread));
        assert_eq!(classify(&starts(&[4]), &[], 0), Err(Unknown::TooFewStarts));
        assert_eq!(classify(&[], &[], 0), Err(Unknown::TooFewStarts));
    }

    #[test]
    fn a_wall_is_a_conditional_land_link() {
        // Zone.Normal splits the starts; Zone.Destroyer (walls can be
        // broken) joins them.
        let s = [
            Start { normal: 4, destroyer: 3, amph: 2 },
            Start { normal: 7, destroyer: 3, amph: 2 },
        ];
        let v = classify(&s, &[], WATER_MIN).unwrap();
        assert_eq!((v.class, v.land, v.via, v.wall_groups), (Class::Water, LandLink::Cond, Via::Wall, 1));
        // A wall and a split bridge together.
        let s = [
            Start { normal: 4, destroyer: 3, amph: 2 },
            Start { normal: 7, destroyer: 6, amph: 2 },
            Start { normal: 9, destroyer: 6, amph: 2 },
        ];
        let b = [Banks { normal: [4, 8], destroyer: [3, 6] }];
        let v = classify(&s, &b, 0).unwrap();
        assert_eq!((v.land, v.via, v.bridged_groups, v.wall_groups), (LandLink::Cond, Via::BridgeWall, 3, 1));
        // Destroyer zones apart as well: island.
        let s = [
            Start { normal: 4, destroyer: 3, amph: 2 },
            Start { normal: 7, destroyer: 6, amph: 2 },
        ];
        let v = classify(&s, &[], 0).unwrap();
        assert_eq!((v.class, v.via), (Class::Island, Via::None));
    }

    #[test]
    fn an_island_map_split_for_hovercraft_too_warns() {
        let s = [
            Start { normal: 4, destroyer: 4, amph: 2 },
            Start { normal: 7, destroyer: 7, amph: 3 },
        ];
        let v = classify(&s, &[], 9000).unwrap();
        assert_eq!((v.class, v.amph_groups, v.amph_warn), (Class::Island, 2, true));
    }
}
