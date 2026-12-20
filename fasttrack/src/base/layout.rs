//! ft/j-place (FASTTRACK J-01..J-05): building and yard placement.

use vera20k_sdk::prelude::*;
use vera20k_sdk::get_many;

use crate::util::{Line, cell_at, cx, cy};

/// Logs the cell readings of an MCV site's 4x4 foundation (MCV cell - 1
/// .. + 2): land type, ore, obstructed, height, crusher zone, track
/// passability (a site the engine refused).
pub fn foot_debug(at: i64) {
    if cfg!(feature = "play") {
        return;
    }
    let mut cells = [0i64; 16];
    for (i, c) in cells.iter_mut().enumerate() {
        *c = cell_at(cx(at) - 1 + (i as i64 % 4), cy(at) - 1 + (i as i64 / 4));
    }
    let props = [Prop::LandType.0, Prop::Ore.0, Prop::Obstructed.0, Prop::Height.0, Prop::Zone_Crusher.0, Prop::Passable_Track.0, Prop::Overlay.0];
    let mut v = [0i64; 16 * 7];
    let _ = get_many(&cells, &props, &mut v);
    for row in 0..4 {
        let mut line = Line::new();
        line.text("SC foot x=").num(cx(at)).kv("y", cy(at)).kv("row", row as i64);
        for i in row * 4..row * 4 + 4 {
            let (c, r) = (cells[i], &v[i * 7..i * 7 + 7]);
            line.text(" ").cell(c).text(":");
            for (k, x) in r.iter().enumerate() {
                line.num(if k == 6 { i64::from(*x != 0) } else { *x }).text(if k < 6 { "/" } else { "" });
            }
        }
        line.log();
    }
}

/// Logs cells' readings (land type, ore, obstructed, height, overlay,
/// track passability) under `tag` (why the engine refused a cell).
pub fn cells_debug(tag: &str, cells: &[i64]) {
    if cfg!(feature = "play") || cells.is_empty() || cells.len() > 8 {
        return;
    }
    let props = [Prop::LandType.0, Prop::Ore.0, Prop::Obstructed.0, Prop::Height.0, Prop::Overlay.0, Prop::Passable_Track.0];
    let mut v = [0i64; 8 * 6];
    let _ = get_many(cells, &props, &mut v[..cells.len() * 6]);
    let mut line = Line::new();
    line.text("SC cells ").text(tag);
    for (i, &c) in cells.iter().enumerate() {
        line.text(" ").cell(c).text(":");
        for k in 0..6 {
            line.num(v[i * 6 + k]).text(if k < 5 { "/" } else { "" });
        }
    }
    line.log();
}

/// Whether a foundation's cells all read the same crusher zone (a tree or
/// other blocker drops its cell out of the zone).
pub fn one_zone(mut zones: impl Iterator<Item = i64>) -> bool {
    let Some(z) = zones.next() else { return true };
    zones.all(|x| x == z)
}

// ------------------------------------------------------------ J-01
//
// FASTTRACK J-01 (DESIGN §6-78; ra-arena §3 items 4, 5): keep the war
// factory's exit corridor and the refinery's dock clear, keep a 5x3 slot
// for the first war factory, remember refused cells, and when an exit is
// blocked anyway switch the primary factory (command 24) or sell what
// blocks it.
//
// Geometry (probe runs/ft/j exit.scn, XMP08T2): a vehicle leaves NAWEAP
// (5x3 at x0,y0) through x0+5 on row y0+1 and turns +x+y; the harvester
// spawned with NAREFN (4x3) stands at its +x/-y corner. Foundations are
// art (`Foundation=`), not rules: a table by type name.

use crate::econ::{B_BARRACKS, B_NAVAL_YARD, B_REFINERY, B_WARFACTORY, B_AIRFIELD};
use crate::perception::WorldView;
use crate::util::{F_YARD, type_info};

/// A building's foundation (cells), by its type name (artmd.ini);
/// memoized per type.
pub fn foundation(ty: i64) -> (i64, i64) {
    // SAFETY: single-threaded module.
    let memo = unsafe { &mut *(&raw mut FOUND) };
    if let Some(m) = memo.iter().find(|m| m.0 == ty) {
        return (m.1, m.2);
    }
    let mut b = [0u8; 32];
    crate::exec::charge(crate::exec::COST_GET);
    let name = vera20k_sdk::name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut b).unwrap_or("");
    let wh = match name {
        "GAWEAP" | "NAWEAP" | "YAWEAP" => (5, 3),
        "GAREFN" | "NAREFN" | "NADEPT" => (4, 3),
        "GACNST" | "NACNST" | "YACNST" | "NANRCT" | "GAYARD" | "NAYARD" | "YAYARD" => (4, 4),
        "GACSPH" | "NAIRON" | "GAWEAT" | "NAMISL" | "YAPPET" | "YAGNTC" | "NATECH" | "GADEPT" | "NACLON" | "GAOREP" => (3, 3),
        "NAPOWR" | "GAPILE" | "GAAIRC" | "AMRADR" | "GATECH" => (3, 2),
        "GAPILL" | "NALASR" | "NAFLAK" | "NASAM" | "TESLA" | "ATESLA" | "GAGAP" | "GAPRIS" | "YAGGUN" | "GACSPN" | "GAWALL" | "NAWALL" | "GAFWLL" | "NAFNCE" => (1, 1),
        "NABNKR" | "NAPSIS" => (2, 2),
        _ => (2, 2),
    };
    if let Some(slot) = memo.iter_mut().find(|m| m.0 == 0) {
        *slot = (ty, wh.0, wh.1);
    }
    wh
}
static mut FOUND: [(i64, i64, i64); 64] = [(0, 0, 0); 64];

/// A cell rectangle, inclusive.
#[derive(Clone, Copy, Default)]
pub struct Rect {
    pub x0: i64,
    pub y0: i64,
    pub x1: i64,
    pub y1: i64,
}

impl Rect {
    pub fn of(x: i64, y: i64, w: i64, h: i64) -> Self {
        Self { x0: x, y0: y, x1: x + w - 1, y1: y + h - 1 }
    }
    pub fn grow(self, n: i64) -> Self {
        Self { x0: self.x0 - n, y0: self.y0 - n, x1: self.x1 + n, y1: self.y1 + n }
    }
    pub fn hits(&self, o: &Rect) -> bool {
        self.x0 <= o.x1 && o.x0 <= self.x1 && self.y0 <= o.y1 && o.y0 <= self.y1
    }
}

/// Whether a building of `role` (or a yard) has a door or dock to keep
/// clear (as VERA AI's `has_door_or_dock`).
pub fn has_door(role: u8, yard: bool) -> bool {
    yard || matches!(role, B_BARRACKS | B_WARFACTORY | B_REFINERY | B_AIRFIELD | B_NAVAL_YARD)
}

/// The cells a building at top-left `x, y` of `role` and size `w, h`
/// keeps clear: its ring, and the war factory's exit lane / the refinery's
/// dock side.
pub fn keep_rects(role: u8, yard: bool, x: i64, y: i64, w: i64, h: i64) -> [Rect; 2] {
    let r = Rect::of(x, y, w, h);
    if !has_door(role, yard) {
        return [Rect { x0: 1, y0: 1, x1: 0, y1: 0 }; 2];
    }
    let lane = match role {
        // Out through x+5 on row y+1, then +x+y: 3 cells by h+1.
        B_WARFACTORY => Rect { x0: x + w, y0: y, x1: x + w + 2, y1: y + h },
        // The dock side.
        B_REFINERY => Rect { x0: x + w, y0: y - 1, x1: x + w + 1, y1: y + h },
        _ => Rect { x0: 1, y0: 1, x1: 0, y1: 0 },
    };
    [r.grow(1), lane]
}

/// The base's keep-clear zones and footprints (own buildings), plus the
/// reserved war factory slot.
pub struct Keep {
    pub keep: [Rect; 96],
    pub nk: usize,
    pub foot: [(Rect, u8, bool); 64],
    pub nf: usize,
}

pub fn keep_of(world: &WorldView, slot: Option<Rect>) -> Keep {
    let mut k = Keep { keep: [Rect::default(); 96], nk: 0, foot: [(Rect::default(), 0, false); 64], nf: 0 };
    for b in &world.own_bld[..world.own_bld_len] {
        let role = crate::production::class(b.ty).role;
        let yard = type_info(b.ty).has(F_YARD);
        let (w, h) = foundation(b.ty);
        let (x, y) = (cx(b.cell), cy(b.cell));
        if k.nf < 64 {
            k.foot[k.nf] = (Rect::of(x, y, w, h), role, yard);
            k.nf += 1;
        }
        for r in keep_rects(role, yard, x, y, w, h) {
            if r.x1 >= r.x0 && k.nk < 96 {
                k.keep[k.nk] = r;
                k.nk += 1;
            }
        }
    }
    if let Some(s) = slot {
        if k.nk < 96 {
            k.keep[k.nk] = s;
            k.nk += 1;
        }
    }
    crate::exec::charge(crate::exec::COST_STEP * 4 * world.own_bld_len as i64);
    k
}

/// Whether a building `ty` of `role` may go with its top left at `raw`:
/// not in a keep-clear zone, and (one with a door) its own zones not on a
/// building. Walls and 1x1 defenses only keep off the exits (a ring of
/// defenses round a refinery is fine).
/// `relaxed` (after repeated failures): rings may be built on, the exit
/// lanes and the slot still not.
pub fn site_ok(k: &Keep, ty: i64, role: u8, raw: i64, is_slot_owner: bool, relaxed: bool) -> bool {
    let (w, h) = foundation(ty);
    let (x, y) = (cx(raw), cy(raw));
    let me = Rect::of(x, y, w, h);
    let small = w == 1 && h == 1;
    for (i, r) in k.keep[..k.nk].iter().enumerate() {
        // The last zone may be the reserved slot: the war factory itself
        // takes it.
        if is_slot_owner && i + 1 == k.nk {
            continue;
        }
        if r.hits(&me) {
            // A 1x1 may stand on a ring, not on an exit lane.
            if (small || relaxed) && is_ring(k, r) {
                continue;
            }
            return false;
        }
    }
    let yard = type_info(ty).has(F_YARD);
    for (n, z) in keep_rects(role, yard, x, y, w, h).iter().enumerate() {
        if z.x1 < z.x0 || (relaxed && n == 0) {
            continue;
        }
        if k.foot[..k.nf].iter().any(|(f, _, _)| f.hits(z) && !(f.x1 == f.x0 && f.y1 == f.y0)) {
            return false;
        }
    }
    true
}

/// Whether zone `r` is some building's ring (its footprint grown by one),
/// not an exit lane or the slot.
fn is_ring(k: &Keep, r: &Rect) -> bool {
    k.foot[..k.nf].iter().any(|(f, _, _)| {
        let g = f.grow(1);
        g.x0 == r.x0 && g.y0 == r.y0 && g.x1 == r.x1 && g.y1 == r.y1
    })
}

// ------------------------------------------------------------ J-02

/// A type's `Power=` (plants positive, consumers negative), memoized.
pub fn power_of(ty: i64) -> i64 {
    // SAFETY: single-threaded module.
    let memo = unsafe { &mut *(&raw mut POWER) };
    if let Some(m) = memo.iter().find(|m| m.0 == ty) {
        return m.1;
    }
    let mut nb = [0u8; 32];
    let mut vb = [0u8; 32];
    crate::exec::charge(crate::exec::COST_GET * 2);
    let name = vera20k_sdk::name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut nb).unwrap_or("");
    let v = vera20k_sdk::Rules::get(name, "Power", &mut vb).ok().and_then(|t| t.split(';').next().unwrap_or("").trim().parse::<i64>().ok()).unwrap_or(0);
    if let Some(slot) = memo.iter_mut().find(|m| m.0 == 0) {
        *slot = (ty, v);
    }
    v
}
static mut POWER: [(i64, i64); 96] = [(0, 0); 96];

fn named(ty: i64, names: &[&str]) -> bool {
    let mut nb = [0u8; 32];
    let name = vera20k_sdk::name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut nb).unwrap_or("");
    names.contains(&name)
}

/// The nuclear reactor (explodes when destroyed).
pub fn is_reactor(ty: i64) -> bool {
    named(ty, &["NANRCT"])
}

pub fn is_engineer(ty: i64) -> bool {
    named(ty, &["ENGINEER", "SENGINEER", "YENGINEER"])
}

pub fn is_tank_bunker(ty: i64) -> bool {
    named(ty, &["NATBNK", "GATBNK"])
}

/// MP 5.5 power reserve: enough to lose the largest plant (default 1;
/// "扛得住丢 1–2 座电厂") and a quarter of the defenses' drain, at least
/// `floor`. Returns (reserve, largest plant, defense drain).
pub fn power_reserve(world: &WorldView, floor: i64) -> (i64, i64, i64) {
    let mut largest = 0;
    let mut def_drain = 0;
    for b in &world.own_bld[..world.own_bld_len] {
        let p = power_of(b.ty);
        if p > 0 {
            largest = largest.max(p);
        } else if b.defense {
            def_drain -= p;
        }
    }
    crate::exec::charge(crate::exec::COST_STEP * 2 * world.own_bld_len as i64);
    (floor.max(largest).max(def_drain / 4), largest, def_drain)
}

/// The key buildings (yard, factories, lab, power, refinery) within `r`
/// cells of `cell`: the reactor keeps 10 from them (DESIGN §6-47).
pub fn keys_near(world: &WorldView, cell: i64, r: i64) -> i64 {
    use crate::econ::{B_LAB, B_POWER};
    world.own_bld[..world.own_bld_len]
        .iter()
        .filter(|b| {
            let role = crate::production::class(b.ty).role;
            (type_info(b.ty).has(F_YARD) || matches!(role, B_BARRACKS | B_WARFACTORY | B_LAB | B_POWER | B_REFINERY)) && crate::util::dist2(b.cell, cell) < r * r
        })
        .count() as i64
}

// ------------------------------------------------------------ J-03

/// Tech buildings placed safe (DESIGN §6-50): lab, reactor, spy
/// satellite, purifier, industrial plant, radar.
pub fn is_tech(ty: i64, role: u8) -> bool {
    use crate::econ::{B_LAB, B_PLANT, B_PURIFIER, B_RADAR};
    matches!(role, B_LAB | B_PLANT | B_PURIFIER | B_RADAR) || is_reactor(ty) || named(ty, &["GASPYSAT", "NASPYSAT"])
}

/// Water cells among the 8 at `r` cells round `cell` (a shore within
/// reach of ships' guns).
pub fn water_near(cell: i64, r: i64) -> i64 {
    let (x, y) = (cx(cell), cy(cell));
    let d = r * 7 / 10;
    let pts = [(r, 0), (-r, 0), (0, r), (0, -r), (d, d), (-d, d), (d, -d), (-d, -d)];
    let mut cells = [0i64; 8];
    for (i, (dx, dy)) in pts.iter().enumerate() {
        cells[i] = cell_at(x + dx, y + dy);
    }
    let mut v = [0i64; 8];
    crate::exec::charge(crate::exec::COST_GET + crate::exec::COST_ROW_PROP * 8);
    if get_many(&cells, &[Prop::Passable_Float.0], &mut v).is_err() {
        return 0;
    }
    v.iter().filter(|&&f| f != 0).count() as i64
}

/// A tech site's danger (lower is safer): toward the enemy's approach
/// (cells along the home -> enemy line), the shore, no defense of ours
/// between it and the enemy. Returns (penalty, toward, water, covered).
pub fn tech_penalty(world: &WorldView, cell: i64, enemy: i64) -> (i64, i64, i64, bool) {
    let home = world.home;
    let mut toward = 0;
    if enemy != 0 && home != 0 {
        let (ex, ey) = (cx(enemy) - cx(home), cy(enemy) - cy(home));
        let d = (ex * ex + ey * ey).isqrt().max(1);
        toward = ((cx(cell) - cx(home)) * ex + (cy(cell) - cy(home)) * ey) / d;
    }
    let water = water_near(cell, 5) + water_near(cell, 9);
    // Behind a defense: one of ours nearer the enemy within 8 cells.
    let covered = enemy != 0
        && world.own_bld[..world.own_bld_len].iter().any(|b| b.defense && crate::util::dist2(b.cell, cell) <= 8 * 8 && crate::util::dist2(b.cell, enemy) < crate::util::dist2(cell, enemy));
    let pen = toward.max(0) * 60 + water * 80 + if covered { 0 } else { 100 };
    (pen, toward, water, covered)
}

// ------------------------------------------------------------ J-04

/// The widest blast (cells) of an enemy superweapon building we have seen
/// (Nuke, Lightning Storm, Dominator), 0 none (DESIGN §6-48).
pub fn enemy_sw_reach(world: &WorldView) -> i64 {
    let mut reach = 0;
    for b in world.enemy_buildings() {
        let sw = if named(b.ty, &["NAMISL"]) {
            "NukeSpecial"
        } else if named(b.ty, &["GAWEAT"]) {
            "LightningStormSpecial"
        } else if named(b.ty, &["YAPPET"]) {
            "PsychicDominatorSpecial"
        } else {
            continue;
        };
        if let Ok(t) = TypeRef::super_weapon(sw) {
            reach = reach.max(crate::superweapons::blast_reach(t.id()));
        }
    }
    crate::exec::charge(crate::exec::COST_GET * world.en_bld_len as i64);
    reach
}

/// A key building (losing two to one blast hurts): yard, factories,
/// refinery, power, tech, superweapons.
pub fn is_key(ty: i64, role: u8) -> bool {
    use crate::econ::{B_POWER, B_SUPER};
    type_info(ty).has(F_YARD) || matches!(role, B_BARRACKS | B_WARFACTORY | B_REFINERY | B_POWER | B_SUPER | B_AIRFIELD) || is_tech(ty, role)
}

/// The nearest key building of ours to a building `ty` at top-left `raw`
/// (centre to centre, cells), 99 none.
pub fn key_gap(k: &Keep, ty: i64, raw: i64) -> i64 {
    let (w, h) = foundation(ty);
    let (mx, my) = (cx(raw) * 2 + w, cy(raw) * 2 + h);
    let mut best = 99 * 99;
    for (f, role, yard) in &k.foot[..k.nf] {
        if !(*yard || is_key_role(*role)) {
            continue;
        }
        let (fx, fy) = (f.x0 + f.x1 + 1, f.y0 + f.y1 + 1);
        let d2 = ((mx - fx) * (mx - fx) + (my - fy) * (my - fy)) / 4;
        best = best.min(d2);
    }
    best.isqrt()
}

fn is_key_role(role: u8) -> bool {
    use crate::econ::{B_LAB, B_PLANT, B_POWER, B_PURIFIER, B_RADAR, B_SUPER};
    matches!(role, B_BARRACKS | B_WARFACTORY | B_REFINERY | B_POWER | B_SUPER | B_AIRFIELD | B_LAB | B_PLANT | B_PURIFIER | B_RADAR)
}

// ------------------------------------------------------------ J-05

/// A wall plan (DESIGN §6-76): posts at the four corners of the base's box
/// (own footprints grown by `margin`) and every `step` cells along its
/// edges (the engine fills a wall line between posts up to 5 apart, the
/// fill free), and the box cells in front of the war factories' exits,
/// sold once the line stands.
pub struct WallPlan {
    pub posts: [i64; 64],
    pub n: usize,
    pub exits: [i64; 16],
    pub ne: usize,
    pub bx: Rect,
}

pub fn wall_plan(world: &WorldView, margin: i64, step: i64) -> Option<WallPlan> {
    let k = keep_of(world, None);
    if k.nf == 0 {
        return None;
    }
    let mut b = k.foot[0].0;
    for (f, _, _) in &k.foot[..k.nf] {
        b = Rect { x0: b.x0.min(f.x0), y0: b.y0.min(f.y0), x1: b.x1.max(f.x1), y1: b.y1.max(f.y1) };
    }
    // Past the exit lanes too.
    for z in &k.keep[..k.nk] {
        b = Rect { x0: b.x0.min(z.x0), y0: b.y0.min(z.y0), x1: b.x1.max(z.x1), y1: b.y1.max(z.y1) };
    }
    let b = b.grow(margin);
    let mut p = WallPlan { posts: [0; 64], n: 0, exits: [0; 16], ne: 0, bx: b };
    let add = |c: i64, p: &mut WallPlan| {
        if c != 0 && p.n < 64 && !p.posts[..p.n].contains(&c) {
            p.posts[p.n] = c;
            p.n += 1;
        }
    };
    // Corners first, then the edges.
    for (x, y) in [(b.x0, b.y0), (b.x1, b.y0), (b.x1, b.y1), (b.x0, b.y1)] {
        add(cell_at(x, y), &mut p);
    }
    let mut x = b.x0 + step;
    while x < b.x1 {
        add(cell_at(x, b.y0), &mut p);
        add(cell_at(x, b.y1), &mut p);
        x += step;
    }
    let mut y = b.y0 + step;
    while y < b.y1 {
        add(cell_at(b.x0, y), &mut p);
        add(cell_at(b.x1, y), &mut p);
        y += step;
    }
    // The exits: where each war factory's lane, carried on, meets the box
    // (its rows on the +x edge), widened by one.
    for (f, role, _) in &k.foot[..k.nf] {
        if *role != B_WARFACTORY {
            continue;
        }
        for yy in f.y0 - 1..=f.y1 + 1 {
            if p.ne < 16 && yy >= b.y0 && yy <= b.y1 {
                p.exits[p.ne] = cell_at(b.x1, yy);
                p.ne += 1;
            }
        }
    }
    Some(p)
}

/// The posts' spacing along the box (the engine fills up to 5 apart).
pub const WALL_STEP: i64 = 5;

/// Stand-ins for a planned post the engine will not take (J-05 smoke: 3
/// of 18 posts skipped left the line open): along the box edge on each
/// side of it, 1 then 2 cells off (a post on each side keeps both gaps
/// within the fill's reach; the blocked cell itself is a tree, a building
/// or a cliff); at a corner, along each of its two edges. `inward`: the
/// cell inside the box, when no side has one. `None` for a cell off the
/// plan's grid (a stand-in itself, so stand-ins never chain). `bx`: the
/// box (its four corners are the plan's first posts).
pub struct PostSubs {
    pub sides: [[i64; 2]; 2],
    pub inward: i64,
}

pub fn post_subs(bx: Rect, c: i64) -> Option<PostSubs> {
    let (x, y) = (cx(c), cy(c));
    let on_h = y == bx.y0 || y == bx.y1;
    let on_v = x == bx.x0 || x == bx.x1;
    let corner = on_h && on_v;
    let grid = corner || (on_h && (x - bx.x0) % WALL_STEP == 0) || (on_v && (y - bx.y0) % WALL_STEP == 0);
    if !grid || bx.x1 <= bx.x0 || bx.y1 <= bx.y0 {
        return None;
    }
    // Directions along the edge(s); inward = toward the box's middle.
    let ix = if x == bx.x0 { 1 } else if x == bx.x1 { -1 } else { 0 };
    let iy = if y == bx.y0 { 1 } else if y == bx.y1 { -1 } else { 0 };
    let dirs: [(i64, i64); 2] = if corner {
        [(ix, 0), (0, iy)]
    } else if on_h {
        [(-1, 0), (1, 0)]
    } else {
        [(0, -1), (0, 1)]
    };
    let inside = |xx: i64, yy: i64| xx >= bx.x0 && xx <= bx.x1 && yy >= bx.y0 && yy <= bx.y1;
    let mut s = PostSubs { sides: [[0; 2]; 2], inward: 0 };
    for (k, (dx, dy)) in dirs.iter().enumerate() {
        for d in 1..=2 {
            let (xx, yy) = (x + dx * d, y + dy * d);
            if inside(xx, yy) {
                s.sides[k][d as usize - 1] = cell_at(xx, yy);
            }
        }
    }
    let (wx, wy) = if corner { (x + ix, y + iy) } else if on_h { (x, y + iy) } else { (x + ix, y) };
    if inside(wx, wy) {
        s.inward = cell_at(wx, wy);
    }
    Some(s)
}

/// The wall box's four edges read cell by cell (top, bottom, left,
/// right; corners on the top and bottom): '#' our wall (`wall_ov`, the
/// overlay a placed post reads), 'o' ore, 'x' obstructed, '+' open and
/// a wall piece may go there now, '.' open but not (out of the build
/// area, a slope).
pub struct EdgeMap {
    pub s: [[u8; 64]; 4],
    pub len: [usize; 4],
    pub cells: [[i64; 64]; 4],
}

pub fn edge_map(bx: Rect, wall_ov: i64, me: House, wall_ty: i64) -> EdgeMap {
    let mut m = EdgeMap { s: [[b'.'; 64]; 4], len: [0; 4], cells: [[0; 64]; 4] };
    let edges = [(bx.x0, bx.y0, 1i64, 0i64, bx.x1 - bx.x0 + 1), (bx.x0, bx.y1, 1, 0, bx.x1 - bx.x0 + 1), (bx.x0, bx.y0, 0, 1, bx.y1 - bx.y0 + 1), (bx.x1, bx.y0, 0, 1, bx.y1 - bx.y0 + 1)];
    for (k, &(sx, sy, dx, dy, len)) in edges.iter().enumerate() {
        let len = (len.max(0) as usize).min(64);
        for i in 0..len {
            m.cells[k][i] = cell_at(sx + dx * i as i64, sy + dy * i as i64);
        }
        let mut v = [0i64; 64 * 3];
        crate::exec::charge(crate::exec::COST_GET + crate::exec::COST_ROW_PROP * 3 * len as i64);
        if get_many(&m.cells[k][..len], &[Prop::Overlay.0, Prop::Ore.0, Prop::Obstructed.0], &mut v[..len * 3]).is_err() {
            continue;
        }
        // The cells a wall piece may go on now (one query an edge).
        let mut ok = [0i64; 64];
        let mut nok = 0;
        if wall_ty != 0 {
            let (w, h) = if dx == 1 { (len as i32, 1) } else { (1, len as i32) };
            let mut find = vera20k_sdk::Find::cells().within(Cell(cell_at(sx, sy)), w, h).of_type(TypeRef(wall_ty)).seen_by(me).where_prop(Prop::Placeable, Op::Eq, 1);
            crate::exec::charge(crate::exec::COST_FIND_PAGE);
            if let Ok((n, _)) = find.page(&mut ok, 0) {
                nok = n;
            }
        }
        for i in 0..len {
            let (ov, ore, ob) = (v[i * 3], v[i * 3 + 1], v[i * 3 + 2]);
            m.s[k][i] = if ov == wall_ov {
                b'#'
            } else if ore > 0 {
                b'o'
            } else if ob != 0 {
                b'x'
            } else if ok[..nok].contains(&m.cells[k][i]) {
                b'+'
            } else {
                b'.'
            };
        }
        m.len[k] = len;
    }
    m
}

impl EdgeMap {
    /// (wall cells, open cells, all cells): corners once.
    pub fn counts(&self) -> (i64, i64, i64) {
        let (mut w, mut h, mut t) = (0, 0, 0);
        for k in 0..4 {
            let len = self.len[k];
            for i in 0..len {
                if k >= 2 && (i == 0 || i + 1 == len) {
                    continue;
                }
                t += 1;
                match self.s[k][i] {
                    b'#' => w += 1,
                    b'.' | b'+' => h += 1,
                    _ => {}
                }
            }
        }
        (w, h, t)
    }

    /// Posts to mend the open runs: in each run of open cells a wall may
    /// go on (none of
    /// `skip`, the exits), its middle cell, and in a long run one each
    /// `WALL_STEP - 1` cells (a post fills up to 5 cells each way when
    /// every cell between is clear to build).
    pub fn mend_cells(&self, skip: &[i64], out: &mut [i64]) -> usize {
        let mut n = 0;
        for k in 0..4 {
            let len = self.len[k];
            let mut i = 0;
            while i < len {
                if self.s[k][i] != b'+' || skip.contains(&self.cells[k][i]) {
                    i += 1;
                    continue;
                }
                let start = i;
                while i < len && self.s[k][i] == b'+' && !skip.contains(&self.cells[k][i]) {
                    i += 1;
                }
                let run = i - start;
                let step = (WALL_STEP - 1) as usize;
                let mut at = start + (run.min(step + 1)) / 2;
                while at < i && n < out.len() {
                    if !out[..n].contains(&self.cells[k][at]) {
                        out[n] = self.cells[k][at];
                        n += 1;
                    }
                    at += step;
                }
            }
        }
        n
    }

    pub fn log<'a>(&self, line: &'a mut Line) -> &'a mut Line {
        for (k, name) in [" top=", " bottom=", " left=", " right="].iter().enumerate() {
            line.text(name).text(core::str::from_utf8(&self.s[k][..self.len[k]]).unwrap_or("?"));
        }
        line
    }
}

/// The yard's own wall type.
pub fn wall_type(yard_ty: i64) -> i64 {
    let name = if named(yard_ty, &["GACNST"]) {
        "GAWALL"
    } else if named(yard_ty, &["YACNST"]) {
        "GAFWLL"
    } else {
        "NAWALL"
    };
    TypeRef::techno_type(name).map_or(0, |t| t.0)
}

// ------------------------------------------------------------ Expansion

/// ft/j-place (J-10c: an expansion MCV sent to 41,42 by the enemy base at
/// 27,50 died at 33,55): a field for an expansion is refused when an enemy
/// building stands within 18 cells of it, or it lies on the enemy's march
/// (within 8 cells of the home - enemy base line, on their half). Plain
/// defaults; the reason is logged.
pub fn expansion_site_ok(world: &WorldView, field: i64, enemy_base: i64) -> bool {
    let near = world.enemy_buildings().iter().map(|b| crate::util::dist2(b.cell, field)).min().unwrap_or(i64::MAX);
    crate::exec::charge(crate::exec::COST_STEP * world.en_bld_len as i64);
    // An enemy MCV counts as its base (J-10 smoke: the enemy never
    // deployed, nothing read "base", 41,42 again).
    let mcv = world.enemy_units().iter().filter(|u| type_info(u.ty).has(crate::util::F_MCV)).map(|u| (crate::util::dist2(u.cell, field), u.cell)).min().unwrap_or((i64::MAX, 0));
    let enemy_base = if enemy_base != 0 { enemy_base } else { mcv.1 };
    let (fire, def) = world.enemy_value_near(field, 10, 100);
    let mut why = "";
    if near <= 18 * 18 {
        why = "enemy_building";
    } else if mcv.0 <= 18 * 18 {
        why = "enemy_mcv";
    } else if fire + def >= 1000 {
        why = "enemy_fire";
    } else if enemy_base != 0 && world.home != 0 {
        let (hx, hy, ex, ey, fx, fy) = (cx(world.home), cy(world.home), cx(enemy_base), cy(enemy_base), cx(field), cy(field));
        let (dx, dy) = (ex - hx, ey - hy);
        let len2 = (dx * dx + dy * dy).max(1);
        let t = ((fx - hx) * dx + (fy - hy) * dy).clamp(0, len2);
        let (px, py) = (hx * len2 + dx * t, hy * len2 + dy * t);
        let (qx, qy) = (fx * len2 - px, fy * len2 - py);
        let off2 = (qx * qx + qy * qy) / (len2 * len2).max(1);
        if off2 <= 8 * 8 && t * 2 >= len2 {
            why = "march";
        }
    }
    if why.is_empty() {
        return true;
    }
    Line::new().text("SC place exp_reject").text(" at ").cell(field).text(" why=").text(why).kv("enemy_bld_d", near.min(99 * 99).isqrt()).log();
    false
}
