//! ft/j-place J-06 (FASTTRACK §4e; inbox 同步第 3 条, vera20k
//! `ShoreCreep=`; DESIGN §6-73 补充): a base cut off from the water, with
//! no shore in reach where a naval yard goes down, either builds cheap
//! buildings toward the shore one by one until the naval yard fits
//! ("海岸铺建"), or packs its yard up and deploys it again by the shore
//! ("收车搬家", the bot seat's MCV redeploy, `evade::relocate`). The two
//! are priced and the cheaper taken (plain defaults, both logged as the
//! decision's candidates):
//! - creep: the steps to cover the gap (`CREEP_STEP` cells a step, the
//!   naval yard placeable within `NAVAL_REACH` of the last one) times the
//!   cheapest base-extending building (power plant or barracks);
//! - move: the frames the yard is gone (`PACK_DEPLOY` plus
//!   `FRAMES_PER_CELL` a cell, J-10 smoke: 545 frames for 15 cells) at
//!   `CREDITS_PER_FRAME`, when a deploy site by the shore is found.
//!
//! Wanted only while production wants a naval yard (a naval ask) and none
//! stands. While creeping, production leaves the building factory to it
//! (`wants_factory`); each building is queued, held (`Prod::hold`) and
//! placed here on the `Placeable` cell nearest the target water. Once the
//! naval yard is placeable by the water, production builds and places it
//! there (`anchor`). `SC shore` lines.

use vera20k_sdk::get;
use vera20k_sdk::get_many;
use vera20k_sdk::prelude::*;

use crate::econ::{B_BARRACKS, B_NAVAL_YARD, B_POWER};
use crate::exec::{COST_FIND_PAGE, COST_FIND_ROW, COST_GET, COST_ORDER, COST_ROW_PROP, charge};
use crate::perception::WorldView;
use crate::production::{self, Prod};
use crate::util::{F_YARD, Line, cell_at, cx, cy, dist, dist2, type_info};

/// A creep building covers about this many cells toward the water.
const CREEP_STEP: i64 = 5;
/// The naval yard goes down within this many cells of our last building.
const NAVAL_REACH: i64 = 5;
/// At most this many creep buildings.
const CREEP_MOST: i32 = 8;
/// The yard's move: pack and deploy, then frames a cell (J-10 smoke).
const PACK_DEPLOY: i64 = 150;
const FRAMES_PER_CELL: i64 = 25;
/// What a frame without a yard costs (plain default).
const CREDITS_PER_FRAME: i64 = 1;
/// Water searched this far from home.
const SEARCH: i64 = 44;
/// Checks while idle.
const CHECK_EVERY: i32 = 300;

const P_IDLE: u8 = 0;
const P_CREEP: u8 = 1;
const P_MOVE: u8 = 2;
const P_READY: u8 = 3;
/// Looking for the water ring by ring (a few a step: the whole search in
/// one frame ran past the module's operation budget, J-06 smoke).
const P_SCAN: u8 = 4;
/// The search's band a step (cells) and foundations tried a step.
const RING: i64 = 6;
const BLOCKS_A_STEP: usize = 4;

#[derive(Clone, Copy)]
struct St {
    phase: u8,
    next: i32,
    since: i32,
    /// The target water cell (the naval yard's top left) and the cell a
    /// naval yard was found placeable at.
    water: i64,
    anchor: i64,
    creep_ty: i64,
    steps: i32,
    cost: i64,
    last_gap: i64,
    placed_frame: i32,
    move_site: i64,
    plans: i32,
    yard_down: i32,
    logged_down: bool,
    stalls: i32,
    scan_r: i64,
}

const ST_EMPTY: St = St {
    phase: P_IDLE,
    next: 0,
    since: 0,
    water: 0,
    anchor: 0,
    creep_ty: 0,
    steps: 0,
    cost: 0,
    last_gap: 0,
    placed_frame: 0,
    move_site: 0,
    plans: 0,
    yard_down: 0,
    logged_down: false,
    stalls: 0,
    scan_r: 0,
};

const SEATS: usize = 8;
static mut ST: [St; SEATS] = [ST_EMPTY; SEATS];
static mut HOUSE: [i64; SEATS] = [0; SEATS];

fn st(s: usize) -> &'static mut St {
    // SAFETY: single-threaded module; one call at a time.
    unsafe { &mut (*(&raw mut ST))[s.min(SEATS - 1)] }
}

fn seat_of(house: i64) -> Option<usize> {
    // SAFETY: single-threaded read.
    let h = unsafe { &*(&raw const HOUSE) };
    h.iter().position(|&x| x == house && x != 0)
}

/// Production: leave the building factory to the creep.
pub fn wants_factory(house: i64) -> bool {
    seat_of(house).is_some_and(|s| st(s).phase == P_CREEP)
}

/// Production: where the naval yard goes (0: home as usual).
pub fn anchor(house: i64) -> i64 {
    seat_of(house).map_or(0, |s| {
        let t = st(s);
        if t.anchor != 0 { t.anchor } else { t.water }
    })
}

fn order(me: House, o: &Order) -> bool {
    charge(COST_ORDER);
    crate::exec::meter().orders += 1;
    crate::commit::send(me, o).is_ok()
}

/// `[type, progress, ready]` of the building factory.
fn building_factory(me: House) -> [i64; 3] {
    charge(COST_GET * 3);
    [Prop::Factory_Building_Type, Prop::Factory_Building_Progress, Prop::Factory_Building_Ready].map(|p| get(me, p).unwrap_or(0))
}

/// The `Placeable` cells for `ty` near `at` (radius cells): the one
/// nearest `to`, and how many.
fn placeable_near(me: House, ty: i64, at: i64, radius: i64, to: i64) -> (i64, usize) {
    let mut find = Find::cells().near(Cell(at), (radius.clamp(0, 26) * 256) as i32).of_type(TypeRef(ty)).seen_by(me).where_prop(Prop::Placeable, Op::Eq, 1);
    let mut cells = [0i64; 64];
    let mut after = 0;
    let mut best = (i64::MAX, 0i64);
    let mut n = 0;
    for _ in 0..4 {
        let Ok((k, next)) = find.page(&mut cells, after) else { break };
        charge(COST_FIND_PAGE + COST_FIND_ROW * k as i64);
        n += k;
        for &c in &cells[..k] {
            let d = dist2(c, to);
            if d < best.0 {
                best = (d, c);
            }
        }
        if next == 0 {
            break;
        }
        after = next;
    }
    (best.1, n)
}

/// One step of the search for the nearest water to home where a naval
/// yard's `w x h` foundation is all water of one zone: the water cells
/// (a `Find`, up to 3 pages) between `r - RING` and `r` cells of home,
/// the `BLOCKS_A_STEP` nearest tried with the foundation at each of its
/// corners. (Rings of cells read with `get_many` failed whole once a
/// cell was off the map, J-06 smoke.) `main_zone` (J-07): only that water
/// zone (the open sea), -1 any. The foundation's top left, or 0.
pub fn find_water_step(me: House, home: i64, w: i64, h: i64, main_zone: i64, r: i64) -> i64 {
    let mut find = Find::cells().near(Cell(home), (r.clamp(0, SEARCH) * 256) as i32).seen_by(me).where_prop(Prop::Passable_Float, Op::Eq, 1);
    let mut cells = [0i64; 64];
    let mut after = 0;
    let mut hits = [(i64::MAX, 0i64); BLOCKS_A_STEP];
    let inner = (r - RING).max(0);
    for _ in 0..3 {
        let Ok((k, next)) = find.page(&mut cells, after) else { break };
        charge(COST_FIND_PAGE + COST_FIND_ROW * k as i64);
        for &c in &cells[..k] {
            let d = dist2(c, home);
            if d <= inner * inner {
                continue;
            }
            // Keep the nearest few (insertion into a short sorted list).
            let mut at = hits.len();
            while at > 0 && d < hits[at - 1].0 {
                at -= 1;
            }
            if at < hits.len() {
                hits.copy_within(at..BLOCKS_A_STEP - 1, at + 1);
                hits[at] = (d, c);
            }
        }
        if next == 0 {
            break;
        }
        after = next;
    }
    for &(_, c) in hits.iter().filter(|h| h.1 != 0) {
        for (ox, oy) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
            let tl = cell_at(cx(c) - ox, cy(c) - oy);
            if let Some(z) = block_zone(tl, w, h) {
                if main_zone < 0 || z == main_zone {
                    return tl;
                }
            }
        }
    }
    0
}

/// The water zone of a `w x h` block at top left `c`, when every cell is
/// water of that zone.
pub fn block_zone(c: i64, w: i64, h: i64) -> Option<i64> {
    let mut cells = [0i64; 36];
    let n = (w * h).clamp(1, 36) as usize;
    for (i, x) in cells[..n].iter_mut().enumerate() {
        *x = cell_at(cx(c) + i as i64 % w, cy(c) + i as i64 / w);
    }
    let mut v = [0i64; 72];
    charge(COST_GET + COST_ROW_PROP * 2 * n as i64);
    get_many(&cells[..n], &[Prop::Passable_Float.0, Prop::Zone_Water.0], &mut v[..2 * n]).ok()?;
    let z = v[1];
    (0..n).all(|i| v[2 * i] != 0 && v[2 * i + 1] == z).then_some(z)
}

/// Our buildings' nearest cell to `c` (top lefts), cells.
fn base_gap(world: &WorldView, c: i64) -> i64 {
    world.own_bld[..world.own_bld_len].iter().map(|b| dist(b.cell, c)).min().unwrap_or(99)
}

/// The cheapest base-extending building we can build (power plant or
/// barracks): (type, cost).
fn creep_type(prod: &Prod) -> (i64, i64) {
    let mut best = (0i64, i64::MAX);
    for role in [B_BARRACKS, B_POWER] {
        let ty = production::role_type(prod, role);
        if ty != 0 && i64::from(type_info(ty).cost) < best.1 {
            best = (ty, i64::from(type_info(ty).cost));
        }
    }
    if best.0 == 0 { (0, 0) } else { best }
}

/// Once per slow step (phase 27).
pub fn step(s: usize, me: House, prod: &mut Prod, world: &WorldView, frame: i32) {
    // SAFETY: single-threaded write.
    unsafe { (*(&raw mut HOUSE))[s.min(SEATS - 1)] = world.me };
    let t = st(s);
    let naval_ty = production::role_type(prod, B_NAVAL_YARD);
    let have_yard = world.own_bld[..world.own_bld_len].iter().any(|b| production::class(b.ty).role == B_NAVAL_YARD);
    if have_yard {
        if !t.logged_down && t.plans > 0 {
            t.logged_down = true;
            t.yard_down = frame;
            let at = world.own_bld[..world.own_bld_len].iter().find(|b| production::class(b.ty).role == B_NAVAL_YARD).map_or(0, |b| b.cell);
            Line::new().text("SC shore yard_down f=").num(i64::from(frame)).text(" at ").cell(at).kv("steps", i64::from(t.steps)).kv("cost", t.cost).kv("from_plan", i64::from(frame - t.since)).log();
        }
        if t.phase == P_CREEP {
            prod.hold[0] = 0;
        }
        t.phase = P_IDLE;
        return;
    }
    match t.phase {
        P_IDLE => {
            if frame < t.next || naval_ty == 0 || world.home == 0 || !production::naval_wanted(prod, frame) {
                return;
            }
            t.next = frame + CHECK_EVERY;
            look(s, me, world, naval_ty, frame);
        }
        P_SCAN => {
            let (w, h) = crate::base::layout::foundation(naval_ty);
            // J-07: on the open sea (a pond's yard reaches nothing).
            let water = find_water_step(me, world.home, w, h, crate::base::sites::main_sea(world), t.scan_r);
            t.scan_r += RING;
            if water != 0 {
                t.water = water;
                plan(s, me, prod, world, naval_ty, frame);
            } else if t.scan_r > SEARCH {
                Line::new().text("SC shore no_water f=").num(i64::from(frame)).log();
                *t = St { next: frame + 3000, plans: t.plans, ..ST_EMPTY };
            }
        }
        P_CREEP => creep(s, me, prod, world, naval_ty, frame),
        P_MOVE => {
            // Done once a yard stands by the site.
            let moved = world.own_bld[..world.own_bld_len].iter().any(|b| type_info(b.ty).has(F_YARD) && dist2(b.cell, t.move_site) <= 4 * 4);
            if moved {
                let (at, n) = placeable_near(me, naval_ty, t.water, 10, t.water);
                t.anchor = at;
                t.phase = P_READY;
                Line::new().text("SC shore moved f=").num(i64::from(frame)).text(" at ").cell(t.move_site).kv("naval_placeable", n as i64).text(" anchor=").cell(at).kv("from_plan", i64::from(frame - t.since)).log();
            } else if frame - t.since > 6000 {
                Line::new().text("SC shore move_timeout f=").num(i64::from(frame)).log();
                *t = St { next: frame + 3000, plans: t.plans, ..ST_EMPTY };
            }
        }
        _ => {
            // Ready: production builds the naval yard (anchor); look again
            // if it is still wanted later and none went down.
            if frame - t.since > 9000 {
                *t = St { next: frame, plans: t.plans, ..ST_EMPTY };
            }
        }
    }
}

/// Whether the naval yard has nowhere to go by home: then the search.
fn look(s: usize, me: House, world: &WorldView, naval_ty: i64, frame: i32) {
    let t = st(s);
    // A naval yard placeable now (by home): nothing to do.
    let (here, n_here) = placeable_near(me, naval_ty, world.home, 26, world.home);
    if here != 0 {
        if t.plans == 0 && cfg!(not(feature = "play")) && t.next <= frame + CHECK_EVERY && t.steps == 0 && t.stalls == 0 {
            t.stalls = 1;
            Line::new().text("SC shore none_needed f=").num(i64::from(frame)).kv("placeable", n_here as i64).text(" at ").cell(here).log();
        }
        return;
    }
    t.phase = P_SCAN;
    t.scan_r = RING;
    t.since = frame;
}

/// The water found: the two ways priced, one taken.
fn plan(s: usize, me: House, prod: &mut Prod, world: &WorldView, naval_ty: i64, frame: i32) {
    let t = st(s);
    let water = t.water;
    let gap = base_gap(world, water);
    let (cty, ccost) = creep_type(prod);
    let steps = ((gap - NAVAL_REACH).max(0) + CREEP_STEP - 1) / CREEP_STEP;
    let creep_cost = if cty != 0 { steps.max(1) * ccost } else { i64::MAX };
    // The move: a deploy site by the shore (5 cells inland of the water).
    let yard = world.own_bld[..world.own_bld_len].iter().find(|b| type_info(b.ty).has(F_YARD));
    let inland = crate::util::toward(water, world.home, 5);
    let site = if yard.is_some() { production::footprint_site_pub(prod, inland, 10, 20) } else { 0 };
    let travel = if site != 0 { yard.map_or(0, |y| dist(y.cell, site)) } else { -1 };
    let move_frames = if site != 0 { PACK_DEPLOY + FRAMES_PER_CELL * travel } else { -1 };
    let move_cost = if site != 0 { move_frames * CREDITS_PER_FRAME } else { i64::MAX };
    // The `jshore` smoke build always creeps (the move is J-10's, tested).
    let forced = cfg!(feature = "jshore");
    let pick_move = site != 0 && !forced && move_cost < creep_cost;
    t.plans += 1;
    t.water = water;
    t.since = frame;
    t.creep_ty = cty;
    t.last_gap = gap;
    Line::new()
        .text("SC shore plan f=")
        .num(i64::from(frame))
        .text(" water=")
        .cell(water)
        .kv("gap", gap)
        .kv("creep_steps", steps)
        .kv("creep_cost", if creep_cost == i64::MAX { -1 } else { creep_cost })
        .kv("creep_ty", cty)
        .text(" site=")
        .cell(site)
        .kv("move_cells", travel)
        .kv("move_frames", move_frames)
        .kv("move_cost", if move_cost == i64::MAX { -1 } else { move_cost })
        .text(" pick=")
        .text(if pick_move { "move" } else if cty != 0 { "creep" } else { "none" })
        .kv("forced", i64::from(forced))
        .log();
    if pick_move {
        let y = yard.map_or(0, |y| y.handle);
        if crate::base::evade::relocate(s, me, world, y, site, frame) {
            t.phase = P_MOVE;
            t.move_site = site;
        } else {
            Line::new().text("SC shore move_refused f=").num(i64::from(frame)).log();
            t.phase = P_IDLE;
            t.next = frame + 1500;
        }
        return;
    }
    if cty == 0 {
        t.phase = P_IDLE;
        t.next = frame + 3000;
        return;
    }
    t.phase = P_CREEP;
    // A naval yard production already started cannot go down: give the
    // factory back.
    let bf = building_factory(me);
    if bf[0] == naval_ty {
        let _ = order(me, &Order::cancel_production(TypeRef(naval_ty)));
    }
}

fn creep(s: usize, me: House, prod: &mut Prod, world: &WorldView, naval_ty: i64, frame: i32) {
    let t = st(s);
    // The naval yard placeable by the water now?
    let (at, n) = placeable_near(me, naval_ty, t.water, 8, t.water);
    if at != 0 {
        t.anchor = at;
        t.phase = P_READY;
        t.since = frame;
        prod.hold[0] = 0;
        Line::new().text("SC shore reached f=").num(i64::from(frame)).kv("steps", i64::from(t.steps)).kv("cost", t.cost).kv("naval_placeable", n as i64).text(" at ").cell(at).log();
        return;
    }
    if t.steps >= CREEP_MOST || frame - t.since > 9000 {
        Line::new().text("SC shore creep_gave_up f=").num(i64::from(frame)).kv("steps", i64::from(t.steps)).kv("gap", t.last_gap).log();
        prod.hold[0] = 0;
        *t = St { next: frame + 6000, plans: t.plans, ..ST_EMPTY };
        return;
    }
    let bf = building_factory(me);
    if bf[0] == 0 {
        // ft/cap2 item 3: nothing new starts while the spending is held.
        if crate::production::spend::holding(s) {
            return;
        }
        if order(me, &Order::queue_production(TypeRef(t.creep_ty))) {
            prod.hold[0] = t.creep_ty;
        }
        return;
    }
    if bf[0] != t.creep_ty {
        if bf[0] == naval_ty {
            let _ = order(me, &Order::cancel_production(TypeRef(naval_ty)));
        }
        return;
    }
    if bf[2] == 0 || frame - t.placed_frame < 45 {
        return;
    }
    // Ready: on the placeable cell nearest the water, clear of exits.
    let keep = crate::base::layout::keep_of(world, None);
    let role = production::class(t.creep_ty).role;
    let mut find = Find::cells().near(Cell(t.water), 26 * 256).of_type(TypeRef(t.creep_ty)).seen_by(me).where_prop(Prop::Placeable, Op::Eq, 1);
    let mut cells = [0i64; 64];
    let mut after = 0;
    let mut best = (i64::MAX, 0i64);
    for _ in 0..4 {
        let Ok((k, next)) = find.page(&mut cells, after) else { break };
        charge(COST_FIND_PAGE + COST_FIND_ROW * k as i64);
        for &c in &cells[..k] {
            if !crate::commit::room(70_000) { return; }
            if !crate::base::layout::site_ok(&keep, t.creep_ty, role, c, false, true) {
                continue;
            }
            let d = dist2(c, t.water);
            if d < best.0 {
                best = (d, c);
            }
        }
        if next == 0 {
            break;
        }
        after = next;
    }
    if best.1 == 0 {
        t.stalls += 1;
        return;
    }
    if order(me, &Order::place_ready_building(TypeRef(t.creep_ty), Cell(best.1))) {
        t.steps += 1;
        t.cost += i64::from(type_info(t.creep_ty).cost);
        t.placed_frame = frame;
        let gap = dist(best.1, t.water);
        Line::new().text("SC shore creep f=").num(i64::from(frame)).kv("step", i64::from(t.steps)).text(" at ").cell(best.1).kv("to_water", gap).kv("gap_before", t.last_gap).kv("cost", t.cost).log();
        t.last_gap = gap;
    }
}
