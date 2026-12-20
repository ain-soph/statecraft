//! D lane item 4 (FASTTRACK §4a (5); probe `runs/defprobe/RESULT.md`):
//! focus fire of our base defenses, two rules only.
//!
//! - Prism towers: the tower nearest the most valuable enemy ground
//!   vehicle in reach (Apocalypse, tanks, IFVs) gets `Attack` on it. Only
//!   that main tower is ordered: a support tower must not be in Attack to
//!   be recruited (vera20k `building_missions.rs:2712`; probe: Apocalypse
//!   dead in 24 frames, 246 without the order). Towers within
//!   `SUPPORT_CELLS` of a main tower are left alone.
//! - Anti-air defenses: a paratrooper still falling (height above ground
//!   at least `DROP_MIN_AGL`, over the 208-lepton high-flight threshold)
//!   within `AA_CELLS` gets `Attack` from one AA tower each (user 12-19
//!   allowed it; probe: 7-8/8 killed in the air, 0/8 without). The towers
//!   never target falling troopers on their own; below 208 the engine
//!   drops the target, so the order goes in while they are high.
//!
//! Anti-air towers against intruding aircraft are left to the engine (the
//! probe found its own retargeting faster). Each order is read back on the
//! next pass (`Target`, H7): an Attack a building drops silently shows up
//! as `dropped`.

use vera20k_sdk::get;
use vera20k_sdk::prelude::*;

use crate::exec::{COST_FIND_PAGE, COST_FIND_ROW, COST_GET, COST_STEP, Exec, charge};
use crate::logic::HIT_AIR;
use crate::perception::WorldView;
use crate::util::{Line, dist2, type_info};

/// Prism tower reach (ATESLA PrismShot `Range=8`) and how close another
/// tower must stand to support the main one (no order for it).
const PRISM_CELLS: i64 = 8;
const SUPPORT_CELLS: i64 = 10;
/// AA tower reach for falling troopers (cells, flat; probe: 12 in 3D).
const AA_CELLS: i64 = 11;
/// Leptons above the ground a falling trooper must still be (probe 216).
const DROP_MIN_AGL: i64 = 216;
const LEVEL_LEPTONS: i64 = 104;
/// An order not taken by the next pass is not sent again for this long.
const RETRY_FRAMES: i32 = 45;
const MAX_TOWERS: usize = 24;
const MAX_SEATS: usize = 8;
const LOG_ORDERS: i32 = 40;

#[derive(Clone, Copy)]
struct Sent {
    tower: i64,
    target: i64,
    frame: i32,
    /// Read back already (`readback`).
    read: bool,
}

const SENT_EMPTY: Sent = Sent { tower: 0, target: 0, frame: 0, read: true };

pub struct State {
    sent: [Sent; MAX_TOWERS],
    sent_len: usize,
    pub prism_orders: i32,
    pub aa_orders: i32,
    /// Read back on the next pass: the tower's `Target` was the order's.
    pub took: i32,
    pub dropped: i32,
    pub troopers_seen: i32,
    logged: i32,
}

impl State {
    const EMPTY: Self = Self {
        sent: [SENT_EMPTY; MAX_TOWERS],
        sent_len: 0,
        prism_orders: 0,
        aa_orders: 0,
        took: 0,
        dropped: 0,
        troopers_seen: 0,
        logged: 0,
    };
}

static mut STATE: [State; MAX_SEATS] = [const { State::EMPTY }; MAX_SEATS];
static mut PRISM_TY: i64 = -1;

pub fn state(s: usize) -> &'static mut State {
    // SAFETY: single-threaded module; no reference is kept across calls.
    unsafe { &mut (*(&raw mut STATE))[s.min(MAX_SEATS - 1)] }
}

fn prism_ty() -> i64 {
    // SAFETY: single-threaded module.
    unsafe {
        if PRISM_TY < 0 {
            PRISM_TY = TypeRef::techno_type("ATESLA").map_or(0, |t| t.0);
        }
        PRISM_TY
    }
}

fn target_of(tower: i64) -> i64 {
    charge(COST_GET);
    get(Techno(tower), Prop::Target).unwrap_or(0)
}

/// Height above the ground under `obj`, leptons (0 unreadable).
fn agl(obj: i64) -> i64 {
    charge(3 * COST_GET);
    let (Ok(z), Ok(cell)) = (get(Techno(obj), Prop::Z), get(Techno(obj), Prop::Cell)) else {
        return 0;
    };
    z - get(Cell(cell), Prop::Height).unwrap_or(0) * LEVEL_LEPTONS
}

/// One pass (tactics, every 15 frames): reads back the last orders, then
/// the prism and the paratrooper rules.
pub fn tactics(s: usize, world: &WorldView, exec: &mut Exec, frame: i32) {
    let st = state(s);
    let blds = &world.own_bld[..world.own_bld_len];
    mirage_fire(world, exec, frame);
    if !blds.iter().any(|b| b.defense) {
        st.sent_len = 0;
        return;
    }
    readback(st, frame);
    let prism = prism_ty();
    // Prism towers: main tower per target, supporters left alone.
    let mut used = [0i64; MAX_TOWERS];
    let mut used_n = 0;
    if prism != 0 && blds.iter().any(|b| b.ty == prism) {
        let mut towers = [(0, 0); crate::perception::MAX_OWN_BLD];
        let mut n = 0;
        for b in blds.iter().filter(|b| b.ty == prism && b.hp > 0) {
            towers[n] = (b.handle, b.cell);
            n += 1;
        }
        for _ in 0..4 {
            let mut best = (0i64, 0i64, 0i64); // value, target, tower
            for (i, e) in world.enemy_units().iter().enumerate() {
                if i % 8 == 0 && !crate::breaker::urgent(60_000) {
                    return;
                }
                if crate::perception::disguise::is_mirage(e.ty) || e.air || e.category != Category::Vehicle as i8 || !e.armed || e.harvester {
                    continue;
                }
                if i64::from(e.value) <= best.0 || used[..used_n].iter().any(|&t| t == -e.handle) {
                    continue;
                }
                let mut tower = (i64::MAX, 0i64);
                for &(handle, cell) in &towers[..n] {
                    let d = dist2(cell, e.cell);
                    if d > PRISM_CELLS * PRISM_CELLS || used[..used_n].contains(&handle) {
                        continue;
                    }
                    // A tower beside a main tower supports it.
                    let support = used[..used_n].iter().filter(|&&t| t > 0).any(|&t| {
                        towers[..n].iter().any(|&(h, c)| h == t && dist2(c, cell) <= SUPPORT_CELLS * SUPPORT_CELLS)
                    });
                    if !support && d < tower.0 {
                        tower = (d, handle);
                    }
                }
                if tower.1 != 0 {
                    best = (i64::from(e.value), e.handle, tower.1);
                }
            }
            charge(COST_STEP * (world.en_len * blds.len()) as i64 / 4);
            if best.1 == 0 || used_n + 2 > MAX_TOWERS {
                break;
            }
            used[used_n] = best.2;
            used[used_n + 1] = -best.1;
            used_n += 2;
            order(st, exec, best.2, best.1, frame, true);
        }
    }
    // AA towers: falling paratroopers, one tower each.
    let mut aa = [(0i64, 0i64); MAX_TOWERS];
    let mut aa_n = 0;
    for b in blds {
        if b.defense && b.hp > 0 && type_info(b.ty).hits & HIT_AIR != 0 && b.ty != prism && aa_n < MAX_TOWERS {
            aa[aa_n] = (b.handle, b.cell);
            aa_n += 1;
        }
    }
    if aa_n == 0 {
        return;
    }
    let me = House(world.me);
    let mut taken = [0i64; MAX_TOWERS];
    let mut taken_n = 0;
    for &(tower, cell) in &aa[..aa_n] {
        if !crate::breaker::urgent(60_000) {
            return;
        }
        // Busy on a falling trooper already (still high): leave it.
        let cur = target_of(tower);
        if cur != 0 && st.sent[..st.sent_len].iter().any(|x| x.tower == tower && x.target == cur) && agl(cur) >= DROP_MIN_AGL {
            taken[taken_n] = cur;
            taken_n += 1;
            continue;
        }
        let scoped = || Find::objects()
            .near(Cell(cell), (AA_CELLS * 256) as i32)
            .seen_by(me)
            .where_prop(Prop::Category, Op::Eq, Category::Infantry as i64)
            .where_prop(Prop::Relation, Op::Eq, Relation::Enemy as i64);
        let mut page = [0i64; 24];
        let Some(n) = crate::util::nearby(scoped, &mut page) else { continue };
        charge(COST_FIND_PAGE + COST_FIND_ROW * n as i64);
        let mut best = (0i64, 0i64);
        for &h in &page[..n] {
            if taken[..taken_n].contains(&h) {
                continue;
            }
            let a = agl(h);
            if a >= DROP_MIN_AGL && a > best.0 {
                best = (a, h);
            }
        }
        if best.1 != 0 {
            st.troopers_seen += 1;
            if taken_n < MAX_TOWERS {
                taken[taken_n] = best.1;
                taken_n += 1;
            }
            order(st, exec, tower, best.1, frame, false);
        }
    }
}

/// `Attack` from `tower` on `target`, unless it holds that target already
/// or the same order went out within `RETRY_FRAMES`.
fn order(st: &mut State, exec: &mut Exec, tower: i64, target: i64, frame: i32, prism: bool) {
    if target_of(tower) == target {
        return;
    }
    // The world is up to a think old: a target killed since is not
    // ordered (smoke d-dfire-prism-1: an order on a dying Apocalypse).
    charge(COST_GET);
    if !get(Techno(target), Prop::Health).map_or(false, |hp| hp > 0) {
        return;
    }
    if st.sent[..st.sent_len].iter().any(|x| x.tower == tower && x.target == target && frame - x.frame < RETRY_FRAMES) {
        return;
    }
    exec.issue(tower, Command::Attack, target, frame, true);
    if prism {
        st.prism_orders += 1;
    } else {
        st.aa_orders += 1;
    }
    let rec = Sent { tower, target, frame, read: false };
    match st.sent[..st.sent_len].iter().position(|x| x.tower == tower) {
        Some(i) => st.sent[i] = rec,
        None if st.sent_len < MAX_TOWERS => {
            st.sent[st.sent_len] = rec;
            st.sent_len += 1;
        }
        None => st.sent[(frame as usize) % MAX_TOWERS] = rec,
    }
    if st.logged < LOG_ORDERS {
        st.logged += 1;
        let mut buf = [0u8; 32];
        let ty = get(Techno(target), Prop::Type).unwrap_or(0);
        Line::new()
            .text("SC dfire f=")
            .num(i64::from(frame))
            .text(if prism { " prism" } else { " aa" })
            .kv("tower", tower)
            .kv("target", target)
            .text(" ty=")
            .text(if ty == 0 { "?" } else { vera20k_sdk::name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut buf).unwrap_or("?") })
            .kv("agl", if prism { 0 } else { agl(target) })
            .log();
    }
}

/// H7: orders of the last pass, read back once.
fn readback(st: &mut State, frame: i32) {
    for x in st.sent[..st.sent_len].iter_mut() {
        if x.read || frame - x.frame < 3 {
            continue;
        }
        x.read = true;
        if target_of(x.tower) == x.target {
            st.took += 1;
        } else if get(Techno(x.target), Prop::Health).map_or(false, |hp| hp > 0) {
            st.dropped += 1;
        }
    }
}

/// The status line (with the other `SC` lines, every status cycle).
pub fn status(s: usize, frame: i32) {
    let st = state(s);
    if st.prism_orders + st.aa_orders == 0 {
        return;
    }
    Line::new()
        .text("SC dfire f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("prism", i64::from(st.prism_orders))
        .kv("aa", i64::from(st.aa_orders))
        .kv("took", i64::from(st.took))
        .kv("dropped", i64::from(st.dropped))
        .kv("troopers", i64::from(st.troopers_seen))
        .log();
}

/// Shared ground-fire entry for mobile weapons and base defenses.
/// Prism support towers stay free for the nearest main tower.
fn mirage_fire(world: &WorldView, exec: &mut Exec, frame: i32) {
    use crate::perception::disguise::{blocked, is_mirage};
    use crate::squad::target::{shot, stats};
    if crate::params::p().mirage_attack == 0 {
        return;
    }
    let mut targets = [(0i64, 0i64); 16];
    let mut count = 0;
    let mut ty = 0;
    for (i, e) in world.enemy_units().iter().enumerate() {
        if i % 8 == 0 && !crate::breaker::urgent(60_000) {
            return;
        }
        if is_mirage(e.ty) && e.hp > 0 && !blocked(e.handle, frame) {
            targets[count] = (e.handle, e.cell);
            ty = e.ty;
            count += 1;
            if count == targets.len() {
                break;
            }
        }
    }
    if count == 0 {
        return;
    }
    let armor = stats(ty);
    let pick = |ty, cell| {
        let weapon = stats(ty);
        let r = i64::from(weapon.range10);
        if r <= 0 || shot(&weapon, &armor) == 0 && !weapon.mind_control {
            return None;
        }
        charge(COST_STEP * count as i64);
        targets[..count].iter().map(|&(h, c)| (dist2(cell, c), h))
            .filter(|&(d, _)| d * 100 <= r * r).min()
    };
    let fire = |exec: &mut Exec, h, target| {
        // Adopt an engine-acquired lock once too, so its expiry is tracked.
        if exec.last_target(h) != target || target_of(h) != target {
            exec.issue(h, Command::Attack, target, frame, false);
        }
    };
    for (i, u) in world.own_units().iter().enumerate() {
        if i % 8 == 0 && !crate::breaker::urgent(60_000) {
            return;
        }
        if !u.carried && !u.support && u.armed && u.hp > 0 && u.hits & crate::logic::HIT_GROUND != 0 {
            if let Some((_, target)) = pick(u.ty, u.cell) {
                fire(exec, u.handle, target);
            }
        }
    }
    let prism = prism_ty();
    let mut main = None;
    for (i, b) in world.own_bld[..world.own_bld_len].iter().enumerate() {
        if i % 8 == 0 && !crate::breaker::urgent(60_000) {
            return;
        }
        if !b.defense || b.hp <= 0 || type_info(b.ty).hits & crate::logic::HIT_GROUND == 0 {
            continue;
        }
        if let Some((d, target)) = pick(b.ty, b.cell) {
            if b.ty == prism {
                let key = (d, b.handle, target);
                main = Some(main.map_or(key, |old| key.min(old)));
            } else {
                fire(exec, b.handle, target);
            }
        }
    }
    if let Some((_, h, target)) = main {
        fire(exec, h, target);
    }
}
