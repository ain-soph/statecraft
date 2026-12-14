//! Map connectivity from engine zones: the anchor reads of the
//! connectivity service (DESIGN 2.11) and the map classes of the T8
//! connectivity bot (P0-TASKS W3, DESIGN 8.3).
//!
//! The bot reads cells; this module decides what to read and what it
//! means:
//! - [`is_bridge_overlay`]: which overlay IDs are bridge decks;
//! - [`group_bridges`]: bridge deck cells into bridges, and
//!   [`Bridge::bank_candidates`]: the cells just past each end, where the
//!   service reads a bank's zone (a deck cell reads the zone below it,
//!   DESIGN 2.11);
//! - [`OreGrid`]: ore cells into fields, one anchor cell per field;
//! - [`ZoneTally`]: water cells per `Zone.Water` body;
//! - [`Anchors`]: anchor cells and their zone reads, retried while the
//!   engine answers that zones are not built yet (`Zone.*` is
//!   `Unsupported` before the first frame's zones, R28);
//! - [`classify`]: land, water or island.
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
/// Positions in an anchor's read: the five [`ZONES`], then `LandType`.
pub const Z_NORMAL: usize = 0;
pub const Z_DESTROYER: usize = 1;
pub const Z_INFANTRY: usize = 2;
pub const Z_AMPHIBIOUS: usize = 3;
pub const Z_WATER: usize = 4;
pub const LAND_TYPE: usize = 5;
/// Values one anchor read gives: the five zones and `LandType`.
pub const READ: usize = 6;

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

/// One bridge: a connected group of deck cells (8-neighbour).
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
}

/// How far past a bridge end the bank candidates reach. A high bridge's
/// deck can end over a ramp or cliff cell, so its bank may lie a few cells
/// further (XMP04T8 at `bbc59d12b3`: three cells were not enough).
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

    /// Bank candidates: for each of the four ends (low x, high x, low y,
    /// high y), the [`BANK_REACH`] cells beyond it through the middle of
    /// the bridge, nearest first. The bot takes, per end, the first
    /// candidate that is ground ([`pick_bank`]) and the ends of the axis
    /// [`Bridge::along_x`] names; the other two ends are kept for one-cell
    /// bridges whose axis the box does not show.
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

/// The first candidate whose `LandType` (`None`: not read, off the map) is
/// ground: its position in `lands`.
pub fn pick_bank(lands: &[Option<i64>]) -> Option<usize> {
    lands.iter().position(|land| land.is_some_and(is_ground))
}

/// Groups `cells` (in scan order: y, then x) into bridges, 8-neighbour,
/// written to `out` in the scan order of their first cell; returns how
/// many, and how many did not fit in `out`. `parent` and `slot` are
/// scratch, one entry per cell (cells past them are left out).
pub fn group_bridges(
    cells: &[DeckCell],
    parent: &mut [u16],
    slot: &mut [u16],
    out: &mut [Bridge],
) -> (usize, usize) {
    let n = cells.len().min(parent.len()).min(slot.len()).min(u16::MAX as usize);
    for (i, p) in parent.iter_mut().enumerate().take(n) {
        *p = i as u16;
    }
    for i in 0..n {
        // Earlier cells within one row above; scan order keeps them close.
        let mut j = i;
        while j > 0 {
            j -= 1;
            let (a, b) = (cells[i].at, cells[j].at);
            if a.y - b.y > 1 {
                break;
            }
            if (a.x - b.x).abs() <= 1 {
                union(parent, i, j);
            }
        }
    }
    let (mut count, mut dropped) = (0usize, 0usize);
    for i in 0..n {
        let root = find(parent, i);
        if root == i {
            // A root is its bridge's first cell (`union` keeps the smaller
            // index), so it comes before the rest of its cells.
            if count == out.len() {
                dropped += 1;
                slot[i] = u16::MAX;
                continue;
            }
            slot[i] = count as u16;
            out[count] = Bridge {
                min: cells[i].at,
                max: cells[i].at,
                cells: 0,
                high: false,
                overlay_min: cells[i].overlay,
                overlay_max: cells[i].overlay,
                high_overlay: 0,
            };
            count += 1;
        }
        let s = slot[root];
        if s == u16::MAX {
            continue;
        }
        let bridge = &mut out[s as usize];
        let at = cells[i].at;
        bridge.min = Xy::new(bridge.min.x.min(at.x), bridge.min.y.min(at.y));
        bridge.max = Xy::new(bridge.max.x.max(at.x), bridge.max.y.max(at.y));
        bridge.cells += 1;
        if is_high_bridge(cells[i].overlay) && !bridge.high {
            bridge.high = true;
            bridge.high_overlay = cells[i].overlay;
        }
        bridge.overlay_min = bridge.overlay_min.min(cells[i].overlay);
        bridge.overlay_max = bridge.overlay_max.max(cells[i].overlay);
    }
    (count, dropped)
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
pub struct OreGrid {
    counts: [u16; Self::SIDE * Self::SIDE],
    /// The first ore cell seen in each bucket.
    first: [u32; Self::SIDE * Self::SIDE],
    /// Occupied buckets in first-seen order.
    occupied: [u16; Self::SIDE * Self::SIDE],
    /// Each bucket's position in `occupied`.
    index: [u16; Self::SIDE * Self::SIDE],
    used: usize,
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

    pub const fn new() -> Self {
        Self {
            counts: [0; Self::SIDE * Self::SIDE],
            first: [0; Self::SIDE * Self::SIDE],
            occupied: [0; Self::SIDE * Self::SIDE],
            index: [0; Self::SIDE * Self::SIDE],
            used: 0,
            outside: 0,
            cells: 0,
        }
    }

    pub fn add(&mut self, at: Xy) {
        self.cells += 1;
        let (bx, by) = (at.x / Self::BUCKET, at.y / Self::BUCKET);
        if at.x < 0 || at.y < 0 || bx as usize >= Self::SIDE || by as usize >= Self::SIDE {
            self.outside += 1;
            return;
        }
        let b = by as usize * Self::SIDE + bx as usize;
        if self.counts[b] == 0 {
            self.first[b] = (at.x as u32) << 16 | at.y as u32;
            self.occupied[self.used] = b as u16;
            self.index[b] = self.used as u16;
            self.used += 1;
        }
        self.counts[b] = self.counts[b].saturating_add(1);
    }

    /// The fields, in the order their first bucket was seen, written to
    /// `out`; returns how many, and how many did not fit. `parent`, `slot`
    /// and `best` are scratch, one entry per occupied bucket.
    pub fn fields(
        &self,
        parent: &mut [u16],
        slot: &mut [u16],
        out: &mut [OreField],
    ) -> (usize, usize) {
        let n = self.used.min(parent.len()).min(slot.len());
        for (i, p) in parent.iter_mut().enumerate().take(n) {
            *p = i as u16;
        }
        for i in 0..n {
            let b = self.occupied[i] as usize;
            let (bx, by) = ((b % Self::SIDE) as i32, (b / Self::SIDE) as i32);
            for (dx, dy) in [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)] {
                let (nx, ny) = (bx + dx, by + dy);
                if nx < 0 || ny < 0 || nx as usize >= Self::SIDE || ny as usize >= Self::SIDE {
                    continue;
                }
                let nb = ny as usize * Self::SIDE + nx as usize;
                let j = self.index[nb] as usize;
                if self.counts[nb] != 0 && j < n {
                    union(parent, i, j);
                }
            }
        }
        let (mut count, mut dropped) = (0usize, 0usize);
        // The fullest bucket's count so far, per field.
        for i in 0..n {
            let root = find(parent, i);
            if root == i {
                if count == out.len() {
                    dropped += 1;
                    slot[i] = u16::MAX;
                    continue;
                }
                slot[i] = count as u16;
                out[count] = OreField::default();
                count += 1;
            }
            let s = slot[root];
            if s == u16::MAX {
                continue;
            }
            let b = self.occupied[i] as usize;
            let field = &mut out[s as usize];
            let first = self.first[b];
            let anchor = Xy::new((first >> 16) as i32, (first & 0xFFFF) as i32);
            // The anchor: the first cell of the fullest bucket (the earlier
            // bucket on a tie).
            let fullest = field.cells == 0 || self.counts[b] > field.bucket_cells;
            if fullest {
                field.anchor = anchor;
                field.bucket_cells = self.counts[b];
            }
            field.cells += u32::from(self.counts[b]);
        }
        (count, dropped)
    }
}

/// Cells per zone ID, for water bodies (`Zone.Water` of water cells).
pub struct ZoneTally<const N: usize> {
    zones: [i64; N],
    counts: [u32; N],
    used: usize,
    /// Cells whose zone did not fit in the table.
    pub overflow: u32,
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
            overflow: 0,
            cells: 0,
        }
    }

    pub fn add(&mut self, zone: i64) {
        self.cells += 1;
        if let Some(i) = self.zones[..self.used].iter().position(|&z| z == zone) {
            self.counts[i] += 1;
        } else if self.used < N {
            self.zones[self.used] = zone;
            self.counts[self.used] = 1;
            self.used += 1;
        } else {
            self.overflow += 1;
        }
    }

    /// Distinct zones seen (overflowed ones not counted).
    pub fn bodies(&self) -> usize {
        self.used
    }

    /// The largest body's zone and cell count.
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

/// What a cell read gave.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CellRead {
    /// The five [`ZONES`] and `LandType`.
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
    pub const MAX_RETRY_FRAMES: u32 = 120;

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

    /// Anchor `i`'s value at `slot` ([`Z_NORMAL`] .. [`LAND_TYPE`]).
    pub fn value(&self, i: usize, slot: usize) -> Option<i64> {
        match self.state[i] {
            AnchorState::Read(values) => Some(values[slot]),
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
    /// Every start reaches every other by land (possibly only over a
    /// broken bridge, `land=cond`), and a water body of [`WATER_MIN`]
    /// cells or more.
    Water,
    /// Some start cannot reach another by land, not even over a bridge.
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
    /// They share one only once the bridges whose banks lie in different
    /// zones (broken now) count as links.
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

/// The smallest water body that makes a map a water map. DESIGN 8.3 names
/// no size; set between the two calibration maps of the W3 smoke at
/// `bbc59d12b3`: XMP14T2's largest body is 288 cells and the VERA sea
/// survey found no water route to the enemy there; XMP08T2's is 670
/// cells and VERA built a naval yard in about a third of its games
/// (`~/workspace/ai-vera-air/checkpoint-sea.md:38-39`).
/// The bot prints the largest body, so the T8 batch can be re-cut at
/// another size without rerunning.
pub const WATER_MIN: u32 = 512;

/// The verdict and the numbers behind it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Verdict {
    pub class: Class,
    pub land: LandLink,
    /// Distinct `Zone.Normal` among the starts.
    pub groups: usize,
    /// The same with bridges counted as links.
    pub bridged_groups: usize,
    /// Distinct `Zone.Amphibious` among the starts.
    pub amph_groups: usize,
}

/// Most distinct zones [`classify`] handles (starts plus two per bridge).
pub const MAX_ZONES: usize = 256;

/// Classifies a map from its starts' `Zone.Normal` and `Zone.Amphibious`
/// (`spawn_land`, `spawn_amph`), the `Zone.Normal` pairs of each bridge's
/// two banks (`banks`) and its largest water body in cells. `None` for no
/// starts.
pub fn classify(
    spawn_land: &[i64],
    spawn_amph: &[i64],
    banks: &[(i64, i64)],
    water_max: u32,
) -> Option<Verdict> {
    if spawn_land.is_empty() {
        return None;
    }
    let mut zones = [0i64; MAX_ZONES];
    let mut parent = [0u16; MAX_ZONES];
    let mut used = 0usize;
    let mut slot = |zone: i64, zones: &mut [i64; MAX_ZONES], parent: &mut [u16; MAX_ZONES]| {
        if let Some(i) = zones[..used].iter().position(|&z| z == zone) {
            return Some(i);
        }
        if used == MAX_ZONES {
            return None;
        }
        zones[used] = zone;
        parent[used] = used as u16;
        used += 1;
        Some(used - 1)
    };
    let mut spawn_slots = [0usize; 16];
    let starts = spawn_land.len().min(spawn_slots.len());
    for (k, &zone) in spawn_land.iter().take(starts).enumerate() {
        spawn_slots[k] = slot(zone, &mut zones, &mut parent)?;
    }
    let groups = distinct(&spawn_slots[..starts]);
    for &(a, b) in banks {
        if a == b {
            continue;
        }
        let (Some(sa), Some(sb)) = (
            slot(a, &mut zones, &mut parent),
            slot(b, &mut zones, &mut parent),
        ) else {
            continue;
        };
        union(&mut parent, sa, sb);
    }
    let mut roots = [0usize; 16];
    for k in 0..starts {
        roots[k] = find(&mut parent, spawn_slots[k]);
    }
    let bridged_groups = distinct(&roots[..starts]);
    let amph_groups = {
        let mut seen = [0i64; 16];
        let mut n = 0;
        for &z in spawn_amph.iter().take(16) {
            if !seen[..n].contains(&z) {
                seen[n] = z;
                n += 1;
            }
        }
        n
    };
    let land = if groups == 1 {
        LandLink::Yes
    } else if bridged_groups == 1 {
        LandLink::Cond
    } else {
        LandLink::No
    };
    let class = match land {
        LandLink::No => Class::Island,
        _ if water_max >= WATER_MIN => Class::Water,
        _ => Class::Land,
    };
    Some(Verdict {
        class,
        land,
        groups,
        bridged_groups,
        amph_groups,
    })
}

fn distinct(values: &[usize]) -> usize {
    let mut n = 0;
    for (i, v) in values.iter().enumerate() {
        if !values[..i].contains(v) {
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
        let (mut parent, mut slot) = ([0u16; 64], [0u16; 64]);
        let mut out = [Bridge::default(); 4];
        let (n, dropped) = group_bridges(&cells, &mut parent, &mut slot, &mut out);
        assert_eq!((n, dropped), (2, 0));
        assert_eq!(out[0].min, Xy::new(5, 10));
        assert_eq!(out[0].max, Xy::new(9, 12));
        assert_eq!(out[0].cells, 15);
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
    }

    #[test]
    fn a_high_bridge_takes_its_axis_from_its_overlay() {
        // BRIDGE2 (25) runs along y even where only a short row of its
        // cells carries the overlay.
        let cells = [deck(10, 5, 25), deck(11, 5, 25), deck(12, 5, 25)];
        let (mut parent, mut slot) = ([0u16; 4], [0u16; 4]);
        let mut out = [Bridge::default(); 1];
        group_bridges(&cells, &mut parent, &mut slot, &mut out);
        assert!(out[0].high && !out[0].along_x() && out[0].axis_known());
        assert_eq!(out[0].high_overlay, 25);
        // A one-cell low bridge has no known axis.
        let cells = [deck(3, 3, 90)];
        group_bridges(&cells, &mut parent, &mut slot, &mut out);
        assert!(!out[0].high && !out[0].axis_known());
    }

    #[test]
    fn a_diagonal_deck_is_one_bridge_and_overflow_is_counted() {
        let cells = [deck(1, 1, 80), deck(2, 2, 80), deck(3, 3, 80), deck(9, 9, 80)];
        let (mut parent, mut slot) = ([0u16; 8], [0u16; 8]);
        let mut out = [Bridge::default(); 1];
        assert_eq!(group_bridges(&cells, &mut parent, &mut slot, &mut out), (1, 1));
        assert_eq!(out[0].cells, 3);
    }

    #[test]
    fn bank_is_the_first_ground_candidate() {
        assert_eq!(pick_bank(&[Some(LAND_WATER), Some(0), Some(1)]), Some(1));
        assert_eq!(pick_bank(&[None, Some(LAND_ROCK), Some(6)]), Some(2));
        assert_eq!(pick_bank(&[Some(LAND_WATER), Some(LAND_WALL), None]), None);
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
        let (mut parent, mut slot) = ([0u16; 64], [0u16; 64]);
        let mut out = [OreField::default(); 4];
        let (n, dropped) = grid.fields(&mut parent, &mut slot, &mut out);
        assert_eq!((n, dropped), (2, 0));
        assert_eq!(out[0].cells, 65);
        assert_eq!(out[0].anchor, Xy::new(0, 0));
        assert_eq!(out[1].cells, 16);
        assert_eq!(out[1].anchor, Xy::new(40, 40));
        assert_eq!((grid.cells, grid.outside), (82, 1));
    }

    #[test]
    fn water_tally() {
        let mut t: ZoneTally<2> = ZoneTally::new();
        for z in [7, 7, 7, 3, 9] {
            t.add(z);
        }
        assert_eq!(t.largest(), Some((7, 3)));
        assert_eq!((t.bodies(), t.overflow, t.cells), (2, 1, 5));
        assert_eq!(t.at_least(2), 1);
        let empty: ZoneTally<2> = ZoneTally::new();
        assert_eq!(empty.largest(), None);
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
        assert!(a.apply(idx[0], CellRead::Read([5, 5, 5, 6, 1, 0])));
        assert!(a.apply(idx[1], CellRead::Missing));
        assert_eq!(a.pending(), 0);
        assert_eq!(a.value(0, Z_NORMAL), Some(5));
        assert_eq!(a.value(0, LAND_TYPE), Some(0));
        assert_eq!(a.value(1, Z_NORMAL), None);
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
        let v = classify(&[4, 4, 4, 4], &[9, 9, 9, 9], &[(4, 4)], 40).unwrap();
        assert_eq!((v.class, v.land, v.groups, v.bridged_groups), (Class::Land, LandLink::Yes, 1, 1));
    }

    #[test]
    fn water_map_with_land_links() {
        let v = classify(&[4, 4], &[9, 9], &[], WATER_MIN).unwrap();
        assert_eq!((v.class, v.land), (Class::Water, LandLink::Yes));
        let v = classify(&[4, 4], &[9, 9], &[], WATER_MIN - 1).unwrap();
        assert_eq!(v.class, Class::Land);
    }

    #[test]
    fn a_broken_bridge_is_a_conditional_land_link() {
        // Starts in zones 4 and 7; a bridge's banks lie in 7 and 4.
        let v = classify(&[4, 7], &[9, 9], &[(7, 4)], 0).unwrap();
        assert_eq!((v.class, v.land, v.groups, v.bridged_groups), (Class::Land, LandLink::Cond, 2, 1));
        // Chained bridges 4-5-7 join too.
        let v = classify(&[4, 7], &[9, 9], &[(4, 5), (5, 7)], WATER_MIN).unwrap();
        assert_eq!((v.class, v.land), (Class::Water, LandLink::Cond));
    }

    #[test]
    fn island_map() {
        let v = classify(&[4, 7, 4, 7], &[9, 9, 9, 9], &[(4, 5)], 5000).unwrap();
        assert_eq!((v.class, v.land, v.groups, v.bridged_groups, v.amph_groups), (Class::Island, LandLink::No, 2, 2, 1));
        assert_eq!(classify(&[], &[], &[], 0), None);
    }
}
