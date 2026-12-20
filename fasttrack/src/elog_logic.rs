//! Pure rules of the engagement lines (p0/sc-port step 5, `engage_log.rs`):
//! no SDK, so `tests/host` runs their tests on the host.
//!
//! - [`Grid`]: one bit per 2x2-cell block, for "an enemy object within
//!   weapon reach of this unit" without a pass over every enemy per unit.
//! - [`Members`]: an engagement's participants (sorted handles).
//! - [`op_result`]: how a sortie ended (the `oc` line's `res` and `why`).
//! - [`fights`], [`tally`], [`in_reach`], [`contact`]: which of our units
//!   count (armed, not support) and a sample's contact; [`enemy_counts`];
//!   [`emptied`] (a slot that stays out lost its last fighters).

/// Cells per block side of a [`Grid`], and blocks per side (2 x 256 = 512
/// cells, more than any map).
pub const BLOCK: i64 = 2;
pub const BLOCKS: usize = 256;
const WORDS: usize = BLOCKS / 64;

/// Marked blocks. All zero is the empty grid (static memory starts zeroed);
/// `clear` only wipes the rows marked since the last clear.
pub struct Grid {
    rows: [[u64; WORDS]; BLOCKS],
    /// Rows `lo..hi` may hold marks (`hi == 0`: none).
    lo: usize,
    hi: usize,
}

fn block(c: i64) -> Option<usize> {
    if c < 0 {
        return None;
    }
    let b = (c / BLOCK) as usize;
    (b < BLOCKS).then_some(b)
}

/// Blocks within `reach` cells of a unit, rounded up (no unit within reach
/// is missed; one up to 2 cells farther, or in the square's corners, may
/// count).
fn reach_blocks(reach: i64) -> i64 {
    (reach.max(0) + BLOCK - 1) / BLOCK
}

impl Grid {
    pub const EMPTY: Self = Self { rows: [[0; WORDS]; BLOCKS], lo: 0, hi: 0 };

    pub fn clear(&mut self) {
        for r in self.lo..self.hi {
            self.rows[r] = [0; WORDS];
        }
        self.lo = 0;
        self.hi = 0;
    }

    fn touch(&mut self, y0: usize, y1: usize) {
        if self.hi == 0 {
            self.lo = y0;
            self.hi = y1 + 1;
        } else {
            self.lo = self.lo.min(y0);
            self.hi = self.hi.max(y1 + 1);
        }
    }

    /// Marks the block of cell (x, y); off-grid cells are ignored.
    pub fn mark(&mut self, x: i64, y: i64) {
        let (Some(bx), Some(by)) = (block(x), block(y)) else { return };
        self.rows[by][bx / 64] |= 1 << (bx % 64);
        self.touch(by, by);
    }

    /// Whether the block of cell (x, y) is marked.
    pub fn has(&self, x: i64, y: i64) -> bool {
        let (Some(bx), Some(by)) = (block(x), block(y)) else { return false };
        self.rows[by][bx / 64] & (1 << (bx % 64)) != 0
    }

    /// The block span (x0..=x1, y0..=y1) within `reach` of cell (x, y),
    /// clipped to the grid; `None` when it misses the grid.
    fn span(x: i64, y: i64, reach: i64) -> Option<(usize, usize, usize, usize)> {
        let r = reach_blocks(reach);
        let (bx, by) = (x.div_euclid(BLOCK), y.div_euclid(BLOCK));
        let last = BLOCKS as i64 - 1;
        let (x0, x1, y0, y1) = ((bx - r).max(0), (bx + r).min(last), (by - r).max(0), (by + r).min(last));
        (x0 <= x1 && y0 <= y1).then_some((x0 as usize, x1 as usize, y0 as usize, y1 as usize))
    }

    fn mask(w: usize, x0: usize, x1: usize) -> u64 {
        let lo = if w == x0 / 64 { x0 % 64 } else { 0 };
        let hi = if w == x1 / 64 { x1 % 64 } else { 63 };
        (u64::MAX >> (63 - hi)) & (u64::MAX << lo)
    }

    /// Marks every block within `reach` cells of cell (x, y).
    pub fn mark_square(&mut self, x: i64, y: i64, reach: i64) {
        let Some((x0, x1, y0, y1)) = Self::span(x, y, reach) else { return };
        // Most weapon footprints fit in one word per row.
        let w = x0 / 64;
        if w == x1 / 64 {
            let bits = (u64::MAX << (x0 % 64)) & (u64::MAX >> (63 - x1 % 64));
            for row in &mut self.rows[y0..=y1] {
                row[w] |= bits;
            }
            self.touch(y0, y1);
            return;
        }
        // Every row covers the same horizontal interval.
        for w in x0 / 64..=x1 / 64 {
            let bits = Self::mask(w, x0, x1);
            for row in &mut self.rows[y0..=y1] {
                row[w] |= bits;
            }
        }
        self.touch(y0, y1);
    }

    /// Whether a marked block lies within `reach` cells of cell (x, y).
    pub fn any_near(&self, x: i64, y: i64, reach: i64) -> bool {
        if self.hi == 0 {
            return false;
        }
        let Some((x0, x1, y0, y1)) = Self::span(x, y, reach) else { return false };
        let (y0, y1) = (y0.max(self.lo), y1.min(self.hi - 1));
        if y0 > y1 {
            return false;
        }
        self.rows[y0..=y1].iter().any(|row| (x0 / 64..=x1 / 64).any(|w| row[w] & Self::mask(w, x0, x1) != 0))
    }
}

/// Most participants one engagement records (an operation's member list
/// holds at most `tactics::MAX_MEMBERS` = 160).
pub const MAX_PART: usize = 160;

/// An engagement's participants: handles, sorted. All zero is empty.
pub struct Members {
    h: [i64; MAX_PART],
    n: usize,
}

impl Members {
    pub const EMPTY: Self = Self { h: [0; MAX_PART], n: 0 };

    pub fn clear(&mut self) {
        self.n = 0;
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.n
    }

    pub fn snapshot(&mut self, source: &Self) {
        self.n = source.n;
        self.h[..self.n].copy_from_slice(&source.h[..self.n]);
    }

    pub fn contains(&self, h: i64) -> bool {
        self.h[..self.n].binary_search(&h).is_ok()
    }

    /// Adds `h`; false when it is there already or the set is full.
    pub fn insert(&mut self, h: i64) -> bool {
        // The previous sample is rebuilt in roster order. Keep the
        // sorted insertion fallback for late joiners and mixed groups.
        if self.n == MAX_PART { return false; }
        if self.n == 0 || self.h[self.n - 1] < h {
            self.h[self.n] = h;
            self.n += 1;
            return true;
        }
        match self.h[..self.n].binary_search(&h) {
            Ok(_) => false,
            Err(at) => {
                self.h.copy_within(at..self.n, at + 1);
                self.h[at] = h;
                self.n += 1;
                true
            }
        }
    }
}

/// Whether the units sampled last time all died since: `before` live
/// fighters at the previous sample, `lost` of those booked as lost since.
pub fn wiped(before: i32, lost: i64) -> bool {
    before > 0 && lost >= i64::from(before)
}

/// A slot that stays out with no fighter left (home defense, emergency
/// force, reserve: they wait for the threat to go, not for units): wiped
/// at the sample where its last fighters died (`n_prev` at the sample
/// before, `n_now` now, `lost` of the former booked as lost in between).
pub fn emptied(n_prev: i32, n_now: i32, lost: i64) -> bool {
    n_now == 0 && wiped(n_prev, lost)
}

/// One of our units as the engagement lines see it (from
/// `perception::OwnUnit`; `reach` in cells, `x`/`y` its cell).
#[derive(Clone, Copy, Debug)]
pub struct Unit {
    pub hp: i32,
    pub armed: bool,
    pub support: bool,
    pub value: i32,
    /// What its weapons can hit (`logic::HIT_*`). Unarmed types read as
    /// `HIT_ANY` (util.rs: "never block an order"), so this alone does
    /// not tell a fighter.
    pub hits: u8,
    pub x: i64,
    pub y: i64,
    pub reach: i64,
}

/// Whether a unit counts in the engagement lines (participant, weapon
/// reach, the units an operation needs to open): alive, armed, not
/// support (perception: unarmed, harvester or MCV) and of some combat
/// value. The last test is the one that catches the spy plane: its rules
/// give it a weapon (`Primary=SpyCameraWeapon`), so perception has it
/// armed and not support, but it costs nothing (spawned by the radar), so
/// its value is 0. Over the enemy base it is neither contact nor an
/// operation. (A cheap unit at 1% health whose value rounds to 0 drops
/// out too; it has no combat value left to count.)
pub fn fights(u: &Unit) -> bool {
    u.hp > 0 && u.armed && !u.support && u.value > 0
}

/// The fighters among `units`: count and value. A slot opens an operation
/// only when the count is above 0.
pub fn tally(units: impl Iterator<Item = Unit>) -> (i32, i64) {
    units.filter(fights).fold((0, 0), |(n, v), u| (n + 1, v + i64::from(u.value)))
}

/// Whether a fighter has an enemy object of `ground` / `air` within its
/// reach, by what its weapons can hit; and how many fighters were checked.
pub fn in_reach(units: impl Iterator<Item = Unit>, ground: &Grid, air: &Grid) -> (bool, i64) {
    use crate::logic::{HIT_AIR, HIT_GROUND};
    let mut n = 0;
    let mut units = units.filter(fights);
    let hit = units.any(|u| {
        n += 1;
        (u.hits & HIT_GROUND != 0 && ground.any_near(u.x, u.y, u.reach))
            || (u.hits & HIT_AIR != 0 && air.any_near(u.x, u.y, u.reach))
    });
    (hit, n)
}

/// A sample's contact: the slot has a fighter, and its fighters lost or it
/// killed since the last sample (`changed`), or a fighter has an enemy in
/// reach (`reach`, only asked when needed).
pub fn contact(fighters: i32, changed: bool, reach: impl FnOnce() -> bool) -> bool {
    fighters > 0 && (changed || reach())
}

/// Whether an enemy object (unit value, or building cost) is something to
/// be in contact with: not one worth nothing (the spy plane, built by a
/// superweapon at no cost).
pub fn enemy_counts(value: i64) -> bool {
    value > 0
}

/// `err` lines of refused orders a seat writes in one frame; more are only
/// counted, and one `err code=refused at=log a=<count>` reports them at
/// the start of the next frame (so they cannot crowd out the `oo`, `oc`,
/// `eo`, `ec` lines of the frame's 31).
pub const ERR_LINES: u32 = 4;

/// The operation families of sc-port's slots, as far as the result rule
/// differs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// The main attack: has a target building (`fell`).
    Attack,
    /// Home defense, emergency force, reserve, harassment, sniper kiting.
    Task,
    /// The escorted artillery push (ground or naval lane).
    Push,
}

/// What made a sortie last leave its task.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Exit {
    None,
    /// Gave the fight up on the odds (or, a push, after stalling).
    Retreat,
    /// Went home after the job was done or its reason went away.
    Return,
}

#[derive(Clone, Copy, Debug)]
pub struct EndIn {
    pub kind: Kind,
    /// It had an engagement (an `eo` line).
    pub contacted: bool,
    /// It had one before its last retreat.
    pub contacted_before_retreat: bool,
    pub wiped: bool,
    /// The strategy layer recalled it (main attack).
    pub recalled: bool,
    pub exit: Exit,
    /// A push retreat after stalling (no way on), not on the odds.
    pub stalled: bool,
    /// Main attack: a target fell during the sortie.
    pub fell: bool,
    /// No units left to fight: the squad emptied without a retreat or
    /// return (main attack: all repairing or taken), or a push lost its
    /// artillery.
    pub no_units: bool,
}

/// `oc res=` (vocabulary `res` of SC1).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Res {
    Done,
    Fail,
    Wiped,
    Retr,
    Rway,
    Noc,
    Recall,
}

/// `oc why=` (vocabulary `why` of SC1).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Why {
    Goal,
    Timeout,
    Ratio,
    Urgent,
    Tgone,
    Nounits,
}

/// How a sortie ended (docs/log-format.md section 9): all units lost ->
/// wiped; recalled -> recall (or rway before any contact); a retreat ->
/// retr after contact, rway (retreat on the way) before; no units left ->
/// fail after contact, noc before; else the task was done (main attack:
/// a target fell) after contact, or ended without contact (noc).
pub fn op_result(i: &EndIn) -> (Res, Why) {
    let after = |yes: Res, no: Res| if i.contacted { yes } else { no };
    if i.wiped {
        return (Res::Wiped, Why::Nounits);
    }
    if i.recalled {
        return (after(Res::Recall, Res::Rway), Why::Urgent);
    }
    if i.exit == Exit::Retreat {
        let res = if i.contacted_before_retreat { Res::Retr } else { Res::Rway };
        return (res, if i.stalled { Why::Timeout } else { Why::Ratio });
    }
    if i.no_units {
        return (after(Res::Fail, Res::Noc), Why::Nounits);
    }
    match i.kind {
        Kind::Attack if i.fell => (after(Res::Done, Res::Noc), if i.contacted { Why::Goal } else { Why::Tgone }),
        // Stood down without a target falling: too many regroups.
        Kind::Attack => (after(Res::Fail, Res::Noc), Why::Timeout),
        Kind::Task | Kind::Push => (after(Res::Done, Res::Noc), if i.contacted { Why::Goal } else { Why::Tgone }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_finds_marks_within_reach_only() {
        let mut g = Grid::EMPTY;
        assert!(!g.any_near(50, 50, 10));
        g.mark(60, 50);
        assert!(g.has(60, 50) && g.has(61, 51) && !g.has(62, 50));
        assert!(g.any_near(50, 50, 10));
        assert!(g.any_near(55, 50, 5));
        // 10 cells away: out of reach 6 (the rounding adds at most 2).
        assert!(!g.any_near(50, 50, 6));
        // Diagonal corner of the square (Chebyshev): counts.
        assert!(g.any_near(55, 45, 5));
        g.clear();
        assert!(!g.any_near(55, 50, 5) && !g.has(60, 50));
    }

    #[test]
    fn square_union_matches_block_distance() {
        let mut g = Grid::EMPTY;
        let marks = [(75i64, 92i64, 7i64), (125, 86, 8), (0, 0, 3), (511, 511, 10)];
        for (x, y, r) in marks { g.mark_square(x, y, r); }
        for x in 0i64..256 {
            for y in 0i64..256 {
                let hit = marks.iter().any(|&(a, b, r)| {
                    (x - a / 2).abs().max((y - b / 2).abs()) <= (r + 1) / 2
                });
                assert_eq!(g.has(2 * x, 2 * y), hit);
            }
        }
    }

    #[test]
    fn square_single_word_keeps_both_endpoints_and_clears() {
        let mut g = Grid::EMPTY;
        for x in [0, 126, 128, 254, 256, 510] {
            g.mark_square(x, 20, 0);
            assert!(g.has(x, 20));
            assert!(!g.has(x ^ 2, 20));
            g.clear();
            assert!(!g.has(x, 20));
        }
    }

    #[test]
    fn grid_words_and_edges() {
        let mut g = Grid::EMPTY;
        // Block 64 (cells 128-129): the second word.
        g.mark(129, 3);
        assert!(g.any_near(124, 3, 5));
        assert!(!g.any_near(118, 3, 5));
        // Off the grid and negative cells are ignored.
        g.mark(-1, 3);
        g.mark(600, 3);
        g.mark(3, 600);
        assert!(!g.any_near(0, 3, 2));
        assert!(!g.any_near(511, 3, 2));
        // A unit off the grid near its edge still sees marks in reach.
        g.mark(510, 10);
        assert!(g.any_near(514, 10, 4));
        // A mask spanning a word boundary.
        let mut s = Grid::EMPTY;
        s.mark_square(128, 40, 6);
        assert!(s.has(122, 40) && s.has(134, 40) && s.has(128, 34) && s.has(128, 46));
        assert!(!s.has(120, 40) && !s.has(137, 40) && !s.has(128, 31));
        s.clear();
        assert!(!s.has(128, 40));
    }

    #[test]
    fn opening_snapshot_replaces_previous_members_and_stays_independent() {
        let mut live = Members::EMPTY;
        let mut prev = Members::EMPTY;
        prev.insert(77);
        for h in [4, 2, 4, 9] { live.insert(h); }
        prev.snapshot(&live);
        live.insert(7);
        assert_eq!(prev.len(), 3);
        assert!(prev.contains(4) && !prev.contains(7) && !prev.contains(77));
        prev.snapshot(&Members::EMPTY);
        assert!(!prev.contains(4));
    }

    #[test]
    fn members_sorted_unique_bounded() {
        let mut m = Members::EMPTY;
        assert!(m.insert(30) && m.insert(10) && m.insert(20));
        assert!(!m.insert(20));
        assert_eq!(m.len(), 3);
        assert!(m.contains(10) && m.contains(30) && !m.contains(15));
        m.clear();
        assert!(!m.contains(10));
        for h in 0..MAX_PART as i64 {
            assert!(m.insert(1000 - h));
        }
        assert!(!m.insert(5));
        assert!(m.contains(1000) && m.contains(1000 - MAX_PART as i64 + 1));
    }

    #[test]
    fn wiped_needs_every_sampled_unit_lost() {
        assert!(wiped(3, 3));
        assert!(wiped(3, 4));
        assert!(!wiped(3, 2));
        assert!(!wiped(0, 2));
    }

    use crate::logic::{HIT_ANY, HIT_GROUND};

    /// A unit at cell (x, y) as perception reports it.
    fn unit(armed: bool, support: bool, value: i32, hits: u8, x: i64, y: i64) -> Unit {
        Unit { hp: 100, armed, support, value, hits, x, y, reach: 5 }
    }

    /// Review W1 M1: the spy plane (perception: `armed` from its
    /// `Primary=SpyCameraWeapon`, not `support`, `value` 0 as it costs
    /// nothing; `hits` `HIT_ANY`) over the enemy base is no operation, no
    /// participant and no contact; next to a tank it does not count either.
    /// Nor does an unarmed unit (`armed` false, `support` true).
    #[test]
    fn unarmed_units_open_no_engagement() {
        let mut ground = Grid::EMPTY;
        let mut air = Grid::EMPTY;
        // Enemy buildings and a unit at (100, 100); an enemy plane there too.
        ground.mark(100, 100);
        ground.mark(101, 103);
        air.mark(100, 100);
        let spy = unit(true, false, 0, HIT_ANY, 100, 101);
        assert!(!fights(&spy));
        let unarmed = unit(false, true, 0, HIT_ANY, 100, 102);
        assert!(!fights(&unarmed));
        let few = [unarmed];
        assert_eq!(tally(few.iter().copied()), (0, 0));
        assert_eq!(in_reach(few.iter().copied(), &ground, &air), (false, 0));
        // A slot holding only the spy plane: no fighter, so no operation
        // opens, nothing is in reach and the sample has no contact, even
        // with a loss or kill booked.
        let only = [spy];
        assert_eq!(tally(only.iter().copied()), (0, 0));
        assert_eq!(in_reach(only.iter().copied(), &ground, &air), (false, 0));
        assert!(!contact(0, false, || in_reach(only.iter().copied(), &ground, &air).0));
        assert!(!contact(0, true, || true));
        // The armed harvester (war miner) and the MCV are support too.
        assert!(!fights(&unit(true, true, 0, HIT_GROUND, 100, 100)));
        assert!(!fights(&unit(true, true, 900, HIT_GROUND, 100, 100)));
        // With a tank far from the enemy: one fighter (the tank's value),
        // still nothing in reach.
        let tank = unit(true, false, 700, HIT_GROUND, 20, 20);
        let both = [spy, tank];
        assert_eq!(tally(both.iter().copied()), (1, 700));
        assert_eq!(in_reach(both.iter().copied(), &ground, &air), (false, 1));
        assert!(!contact(1, false, || in_reach(both.iter().copied(), &ground, &air).0));
        // The tank next to the enemy: contact.
        let near = [spy, Unit { x: 98, y: 100, ..tank }];
        assert_eq!(in_reach(near.iter().copied(), &ground, &air), (true, 1));
        assert!(contact(1, false, || in_reach(near.iter().copied(), &ground, &air).0));
        // A dead tank does not fight.
        assert!(!fights(&Unit { hp: 0, ..tank }));
    }

    #[test]
    fn enemies_worth_nothing_do_not_count() {
        assert!(!enemy_counts(0));
        assert!(enemy_counts(1));
    }

    /// Review W1 S2: a slot that stays out wipes at the sample where its
    /// last fighters died.
    #[test]
    fn emptied_slot_is_wiped() {
        assert!(emptied(2, 0, 2));
        assert!(!emptied(2, 0, 1));
        assert!(!emptied(2, 1, 2));
        assert!(!emptied(0, 0, 0));
    }

    fn base(kind: Kind) -> EndIn {
        EndIn {
            kind,
            contacted: false,
            contacted_before_retreat: false,
            wiped: false,
            recalled: false,
            exit: Exit::None,
            stalled: false,
            fell: false,
            no_units: false,
        }
    }

    #[test]
    fn results() {
        let r = |i: EndIn| op_result(&i);
        let a = base(Kind::Attack);
        assert_eq!(r(EndIn { wiped: true, contacted: true, ..a }), (Res::Wiped, Why::Nounits));
        assert_eq!(r(EndIn { recalled: true, ..a }), (Res::Rway, Why::Urgent));
        assert_eq!(r(EndIn { recalled: true, contacted: true, ..a }), (Res::Recall, Why::Urgent));
        // A retreat: judged by contact before it, not contact while leaving.
        assert_eq!(r(EndIn { exit: Exit::Retreat, contacted: true, ..a }), (Res::Rway, Why::Ratio));
        assert_eq!(
            r(EndIn { exit: Exit::Retreat, contacted: true, contacted_before_retreat: true, ..a }),
            (Res::Retr, Why::Ratio)
        );
        let p = base(Kind::Push);
        assert_eq!(r(EndIn { exit: Exit::Retreat, stalled: true, ..p }), (Res::Rway, Why::Timeout));
        assert_eq!(r(EndIn { no_units: true, contacted: true, exit: Exit::Return, ..p }), (Res::Fail, Why::Nounits));
        assert_eq!(r(EndIn { exit: Exit::Return, ..p }), (Res::Noc, Why::Tgone));
        assert_eq!(r(EndIn { exit: Exit::Return, contacted: true, ..p }), (Res::Done, Why::Goal));
        assert_eq!(r(EndIn { exit: Exit::Return, fell: true, contacted: true, ..a }), (Res::Done, Why::Goal));
        assert_eq!(r(EndIn { exit: Exit::Return, fell: true, ..a }), (Res::Noc, Why::Tgone));
        assert_eq!(r(EndIn { exit: Exit::Return, contacted: true, ..a }), (Res::Fail, Why::Timeout));
        assert_eq!(r(EndIn { exit: Exit::Return, ..a }), (Res::Noc, Why::Timeout));
        assert_eq!(r(EndIn { no_units: true, ..a }), (Res::Noc, Why::Nounits));
        let t = base(Kind::Task);
        assert_eq!(r(EndIn { exit: Exit::Return, ..t }), (Res::Noc, Why::Tgone));
        assert_eq!(r(EndIn { exit: Exit::Return, contacted: true, ..t }), (Res::Done, Why::Goal));
    }
}

/// The Birth may precede placement. Only an observed on-map to off-map
/// transition ends that interval. None of these observations proves combat.
#[cfg(not(feature = "play"))]
pub fn departure(original: i64, seen: bool, owner: Option<i64>, on_map: Option<i64>) -> Option<&'static str> {
    match owner {
        None => Some("gone"),
        Some(h) if h != original => Some("transfer"),
        _ if seen && on_map == Some(0) => Some("offmap"),
        _ => None,
    }
}

#[cfg(all(test, not(feature = "play")))]
#[test]
fn birth_before_placement_and_noncombat_departures() {
    assert_eq!(departure(7, false, Some(7), Some(0)), None);
    assert_eq!(departure(7, true, Some(7), None), None);
    assert_eq!(departure(7, true, Some(7), Some(0)), Some("offmap"));
    assert_eq!(departure(7, true, Some(8), Some(1)), Some("transfer"));
    assert_eq!(departure(7, true, None, None), Some("gone"));
}

/// Weapon reach in the engagement log depends only on the techno type.
pub fn cached_reach(last: &mut Option<(i64, i64)>, ty: i64, read: impl FnOnce(i64) -> i64) -> i64 {
    if let Some((prev, r)) = *last {
        if prev == ty { return r; }
    }
    let r = read(ty);
    *last = Some((ty, r));
    r
}

#[test]
fn reach_changes_with_type_including_zero() {
    let mut last = None;
    let mut reads = 0;
    let got = [0, 0, 7, 7, 0].map(|ty| cached_reach(&mut last, ty, |t| {
        reads += 1;
        5 + t
    }));
    assert_eq!(got, [5, 5, 12, 12, 5]);
    assert_eq!(reads, 3);
}
