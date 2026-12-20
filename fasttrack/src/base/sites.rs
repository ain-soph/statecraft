//! ft/j-place J-07 (FASTTRACK §4e; DESIGN §6-77 岛图与基地, the PR #6361
//! notes): base items for naval and island maps.
//! - Losses by place: each building of ours destroyed is counted at its
//!   site (losses within 2 cells merge). A site lost twice is not built on
//!   again (3 cells round it); a site lost once is where the same kind of
//!   building goes back first (记住重建位置).
//! - Factories (barracks, war factory, airfield, naval yard) keep off where
//!   we keep losing buildings: each loss within 6 cells costs.
//! - The planned centre: buildings without a site of their own go round
//!   the middle of the base (its key buildings), not the yard, which may
//!   have moved (J-06, J-10) or be a forward one (J-09).
//! - A new naval yard only on the open sea: its water zone the one by the
//!   enemy bases (`main_sea`), not a pond.
//! - The reactor guarded: the next defense goes between it and the enemy
//!   while no defense of ours stands there.
//! Plain defaults; each decision logged (`SC place lost_*`, `center`,
//! `naval_sea`, `reactor_guard`).

use vera20k_sdk::prelude::*;

use crate::econ::{B_AIRFIELD, B_BARRACKS, B_DEFENSE, B_NAVAL_YARD, B_WARFACTORY};
use crate::exec::{COST_FIND_PAGE, COST_FIND_ROW, COST_STEP, charge};
use crate::perception::WorldView;
use crate::util::{F_YARD, Line, cx, cy, dist, dist2, type_info};

/// Losses this close (cells) are one site.
const SAME_SITE: i64 = 2;
/// A site lost this often is left alone this far round.
const LOST_TWICE: i32 = 2;
const KEEP_OFF: i64 = 3;
/// Rebuilding a site lost once: the bonus (score units, cells squared).
const REBUILD_BONUS: i64 = 400;
/// A factory pays this a loss within `HEAT_REACH` cells.
const HEAT_COST: i64 = 60;
const HEAT_REACH: i64 = 6;
/// The open sea is looked up again this often.
const SEA_EVERY: i32 = 3000;

#[derive(Clone, Copy)]
struct Loss {
    cell: i64,
    ty: i64,
    role: u8,
    count: i32,
    frame: i32,
}

const LOSS_EMPTY: Loss = Loss { cell: 0, ty: 0, role: 0, count: 0, frame: 0 };

#[derive(Clone, Copy)]
struct St {
    house: i64,
    losses: [Loss; 32],
    n: usize,
    sea: i64,
    sea_frame: i32,
    center_logged: i32,
    skips: i32,
    rebuilds: i32,
    moved: i32,
    sea_skips: i32,
    /// Our buildings at the last look (handle, cell, type, hp %).
    prev: [(i64, i64, i64, i32); 96],
    np: usize,
}

const ST_EMPTY: St = St { house: 0, losses: [LOSS_EMPTY; 32], n: 0, sea: -1, sea_frame: -SEA_EVERY, center_logged: -9999, skips: 0, rebuilds: 0, moved: 0, sea_skips: 0, prev: [(0, 0, 0, 0); 96], np: 0 };

const SEATS: usize = 8;
static mut ST: [St; SEATS] = [ST_EMPTY; SEATS];

fn st(house: i64) -> &'static mut St {
    // SAFETY: single-threaded module; callers keep no reference across calls.
    let all = unsafe { &mut *(&raw mut ST) };
    let k = all.iter().position(|s| s.house == house).or_else(|| all.iter().position(|s| s.house == 0)).unwrap_or(0);
    all[k].house = house;
    &mut all[k]
}

/// Each slow step: our buildings gone since the last look were lost when
/// they were hurt or an armed enemy stood within 12 cells (not a sale, a
/// pack-up or a wall). The kill event is not bound for our unarmed
/// buildings (perception binds armed types only), so the base is compared.
pub fn watch(s: usize, world: &WorldView, frame: i32) {
    let t = st(world.me);
    let now = &world.own_bld[..world.own_bld_len];
    charge(COST_STEP * (t.np + now.len()) as i64);
    let packing = crate::base::evade::busy(s);
    for i in 0..t.np {
        let (h, cell, ty, hp) = t.prev[i];
        if now.iter().any(|b| b.handle == h) {
            continue;
        }
        if type_info(ty).has(F_YARD) && packing {
            continue;
        }
        let (w, hh) = crate::base::layout::foundation(ty);
        if w == 1 && hh == 1 && !type_info(ty).has(crate::util::F_ARMED) {
            continue;
        }
        let enemy = world.enemy_units().iter().any(|u| u.armed && dist2(u.cell, cell) <= 12 * 12);
        if hp < 100 || enemy {
            lost(world.me, cell, ty, frame);
        }
    }
    let t = st(world.me);
    t.np = 0;
    for b in now.iter().take(t.prev.len()) {
        t.prev[t.np] = (b.handle, b.cell, b.ty, b.hp);
        t.np += 1;
    }
}

/// A building of ours destroyed at `cell` (its top left).
fn lost(house: i64, cell: i64, ty: i64, frame: i32) {
    let role = crate::production::class(ty).role;
    let t = st(house);
    let k = t.losses[..t.n].iter().position(|l| dist2(l.cell, cell) <= SAME_SITE * SAME_SITE);
    let k = match k {
        Some(k) => k,
        None if t.n < t.losses.len() => {
            t.n += 1;
            t.n - 1
        }
        // Full: the oldest goes.
        None => (0..t.n).min_by_key(|&i| t.losses[i].frame).unwrap_or(0),
    };
    let l = &mut t.losses[k];
    if l.count == 0 || dist2(l.cell, cell) > SAME_SITE * SAME_SITE {
        *l = Loss { cell, ty, role, count: 0, frame };
    }
    l.count += 1;
    l.frame = frame;
    l.ty = ty;
    l.role = role;
    Line::new().text("SC place lost f=").num(i64::from(frame)).kv("ty", ty).kv("role", i64::from(role)).text(" at ").cell(cell).kv("count", i64::from(l.count)).log();
}

fn is_factory(role: u8, ty: i64) -> bool {
    type_info(ty).has(F_YARD) || matches!(role, B_BARRACKS | B_WARFACTORY | B_AIRFIELD | B_NAVAL_YARD)
}

/// A candidate cell's cost from the losses: `None` keeps off it (a site
/// lost twice), else the score change (a site lost once by the same kind
/// of building pulls; a factory pays for losses round it). Walls and
/// 1x1 defenses are not affected.
pub fn site_cost(house: i64, raw: i64, ty: i64, role: u8) -> Option<i64> {
    let t = st(house);
    if t.n == 0 || role == B_DEFENSE {
        return Some(0);
    }
    charge(COST_STEP * t.n as i64);
    let mut cost = 0;
    let factory = is_factory(role, ty);
    for l in &t.losses[..t.n] {
        let d2 = dist2(l.cell, raw);
        if l.count >= LOST_TWICE && d2 <= KEEP_OFF * KEEP_OFF {
            return None;
        }
        if l.count == 1 && l.role == role && d2 <= 1 {
            cost -= REBUILD_BONUS;
        }
        if factory && d2 <= HEAT_REACH * HEAT_REACH {
            cost += HEAT_COST * i64::from(l.count);
        }
    }
    Some(cost)
}

/// The pick, against the losses: logged when one of the same kind is near
/// (rebuilt on the old site, moved off a site lost twice) or, for a
/// factory, when losses lie within `HEAT_REACH` (`heat`, their count).
pub fn note_pick(house: i64, raw: i64, ty: i64, role: u8, skipped: i32, frame: i32) {
    let t = st(house);
    let heat: i32 = t.losses[..t.n].iter().filter(|l| dist2(l.cell, raw) <= HEAT_REACH * HEAT_REACH).map(|l| l.count).sum();
    let factory = is_factory(role, ty);
    let near = t.losses[..t.n].iter().filter(|l| l.role == role).min_by_key(|l| dist2(l.cell, raw)).copied();
    let d = near.map_or(99, |l| dist(l.cell, raw));
    if (d > 8 && skipped == 0) && !(factory && heat > 0) {
        return;
    }
    let what = match near {
        Some(_) if d <= 1 => {
            t.rebuilds += 1;
            "rebuild_same"
        }
        Some(l) if l.count >= LOST_TWICE && d <= 8 + KEEP_OFF => {
            t.moved += 1;
            "moved"
        }
        _ => "other",
    };
    t.skips += skipped;
    let (oc, cnt) = near.map_or((0, 0), |l| (l.cell, l.count));
    Line::new()
        .text("SC place lost_pick f=")
        .num(i64::from(frame))
        .kv("ty", ty)
        .text(" at ")
        .cell(raw)
        .text(" ")
        .text(what)
        .text(" old=")
        .cell(oc)
        .kv("count", i64::from(cnt))
        .kv("dist", d)
        .kv("skipped", i64::from(skipped))
        .kv("factory", i64::from(factory))
        .kv("heat", i64::from(heat))
        .log();
}

/// The planned centre: the middle of our key buildings (3 or more, not
/// walls or defenses), else home. Logged when it is 4+ cells off home
/// (once in 1500 frames).
pub fn center(world: &WorldView) -> i64 {
    let (mut sx, mut sy, mut n) = (0i64, 0i64, 0i64);
    for b in &world.own_bld[..world.own_bld_len] {
        let role = crate::production::class(b.ty).role;
        if b.defense || !crate::base::layout::is_key(b.ty, role) {
            continue;
        }
        let (w, h) = crate::base::layout::foundation(b.ty);
        sx += cx(b.cell) * 2 + w;
        sy += cy(b.cell) * 2 + h;
        n += 1;
    }
    charge(COST_STEP * world.own_bld_len as i64);
    if n < 3 || world.home == 0 {
        return world.home;
    }
    let c = crate::util::cell_at(sx / (2 * n), sy / (2 * n));
    let t = st(world.me);
    if dist(c, world.home) >= 4 && world.frame - t.center_logged >= 1500 {
        t.center_logged = world.frame;
        Line::new().text("SC place center f=").num(i64::from(world.frame)).text(" at ").cell(c).text(" home=").cell(world.home).kv("off", dist(c, world.home)).kv("keys", n).log();
    }
    c
}

/// The open sea's water zone: the zone most of the water by the enemy
/// bases (20 cells) reads; -1 when none is known (any water will do).
pub fn main_sea(world: &WorldView) -> i64 {
    let t = st(world.me);
    if world.frame - t.sea_frame < SEA_EVERY {
        return t.sea;
    }
    t.sea_frame = world.frame;
    let mut zones = [(0i64, 0i32); 8];
    for e in &world.enemies[..world.enemies_len] {
        if e.base == 0 {
            continue;
        }
        let mut find = Find::cells().near(Cell(e.base), 20 * 256).seen_by(House(world.me)).where_prop(Prop::Passable_Float, Op::Eq, 1);
        let mut cells = [0i64; 64];
        charge(COST_FIND_PAGE);
        let Ok((k, _)) = find.page(&mut cells, 0) else { continue };
        charge(COST_FIND_ROW * k as i64);
        for &c in cells[..k].iter().step_by(4) {
            let z = crate::squad::push::water(c);
            if z < 0 {
                continue;
            }
            if let Some(slot) = zones.iter_mut().find(|s| s.1 > 0 && s.0 == z) {
                slot.1 += 1;
            } else if let Some(slot) = zones.iter_mut().find(|s| s.1 == 0) {
                *slot = (z, 1);
            }
        }
    }
    let best = zones.iter().filter(|s| s.1 > 0).max_by_key(|s| s.1).map_or(-1, |s| s.0);
    if best != t.sea {
        Line::new().text("SC place main_sea f=").num(i64::from(world.frame)).kv("zone", best).kv("was", t.sea).log();
    }
    t.sea = best;
    best
}

/// A naval yard at top left `raw`: its water reaches the open sea.
pub fn open_sea_ok(world: &WorldView, raw: i64, ty: i64, frame: i32) -> bool {
    let main = main_sea(world);
    if main < 0 {
        return true;
    }
    let (w, h) = crate::base::layout::foundation(ty);
    let zone = crate::base::shore::block_zone(raw, w, h).unwrap_or_else(|| crate::squad::push::water(raw));
    let ok = zone == main;
    if !ok {
        let t = st(world.me);
        t.sea_skips += 1;
        if t.sea_skips <= 40 {
            Line::new().text("SC place naval_sea f=").num(i64::from(frame)).text(" at ").cell(raw).kv("zone", zone).kv("main", main).text(" ok=0").log();
        }
    }
    ok
}

/// The reactor's guard: while a reactor of ours has no defense of ours
/// within 6 cells on the enemy's side, the next defense goes 3 cells from
/// it toward the enemy.
pub fn reactor_guard(world: &WorldView, enemy: i64, frame: i32) -> Option<i64> {
    if enemy == 0 {
        return None;
    }
    let r = world.own_bld[..world.own_bld_len].iter().find(|b| crate::base::layout::is_reactor(b.ty))?;
    let guarded = world.own_bld[..world.own_bld_len].iter().any(|b| b.defense && dist2(b.cell, r.cell) <= 6 * 6 && dist2(b.cell, enemy) < dist2(r.cell, enemy));
    if guarded {
        return None;
    }
    let at = crate::util::toward(r.cell, enemy, 3);
    Line::new().text("SC place reactor_guard f=").num(i64::from(frame)).text(" reactor=").cell(r.cell).text(" at ").cell(at).log();
    Some(at)
}

/// The `SC sites` status line: sites with losses, cells skipped for
/// them, rebuilds on the old site, moves off a site lost twice, naval
/// cells off the open sea, the open sea's zone.
pub fn status(house: i64, s: usize, frame: i32) {
    if cfg!(feature = "play") {
        return;
    }
    let t = st(house);
    Line::new()
        .text("SC sites f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("lost_sites", t.n as i64)
        .kv("lost_twice", t.losses[..t.n].iter().filter(|l| l.count >= LOST_TWICE).count() as i64)
        .kv("skips", i64::from(t.skips))
        .kv("rebuilt_same", i64::from(t.rebuilds))
        .kv("moved_off", i64::from(t.moved))
        .kv("sea_skips", i64::from(t.sea_skips))
        .kv("sea", t.sea)
        .log();
}
