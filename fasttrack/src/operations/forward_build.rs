//! ft/i-special item 10 (FASTTRACK §4b, user 12-19): forward buildings
//! after an IFV raid's engineer captures a building.
//!
//! Before the raid leaves (`may_go`), the building factory finishes a war
//! factory and the defense factory a defense, and both wait there
//! (`Prod::hold`: production does not place them); the war factory at
//! home builds a tank and is suspended (10 `SuspendProduction`) once it is
//! `UNIT_HOLD_PCT`% done. Once a building is ours (`captured`), the
//! defense and the war factory go down next to it (12
//! `PlaceReadyBuilding` on a `Placeable` cell near it), the new factory
//! becomes primary (24 `TogglePrimaryFactory`) and the tank's build
//! resumes (9 `QueueProduction` of its type), so it rolls out there.
//!
//! The engine facts it rests on are logged as `SC fwd probe` lines:
//! placeable cells next to the captured building (does it extend the
//! base?), the held buildings still ready frames later (nothing placed
//! them), the factories' progress, both pages ready at once.

use vera20k_sdk::get;
use vera20k_sdk::prelude::*;

use crate::econ::{B_DEFENSE, B_WARFACTORY, K_VEHICLE, R_TANK};
use crate::exec::{COST_FIND_PAGE, COST_FIND_ROW, COST_GET, COST_ORDER, charge};
use crate::perception::WorldView;
use crate::production::{self, Prod};
use crate::util::{Line, dist, dist2};

const UNIT_HOLD_PCT: i64 = 85;
/// Money needed to start the preparation, and how long it may take.
const PREP_MONEY: i64 = 4000;
const PREP_MAX: i32 = 3000;
/// Held this long at most waiting for a capture; then placed at home.
const WAIT_MAX: i32 = 6000;
const PLACE_RADIUS: i32 = 10;
const COOLDOWN: i32 = 6000;
/// Raids wait this long at most for the first look (production's types).
const DECIDE_MAX: i32 = 900;

const F_IDLE: u8 = 0;
const F_PREP: u8 = 1;
const F_READY: u8 = 2;
const F_PLACE: u8 = 3;
const F_NAMES: [&str; 4] = ["idle", "prep", "ready", "place"];

pub struct State {
    house: i64,
    phase: u8,
    since: i32,
    next: i32,
    def_ty: i64,
    fac_ty: i64,
    unit_ty: i64,
    unit_held: bool,
    /// The captured building and its cell, when.
    cap: i64,
    cap_cell: i64,
    cap_frame: i32,
    def_placed: i32,
    fac_placed: i32,
    fac: i64,
    resumed: i32,
    unit_out: i32,
    units_before: [i64; 16],
    nbefore: usize,
    last_probe: i32,
    /// The first look found what it needs (or not): raids wait for it.
    decided: bool,
    pub placed: i32,
    pub refused: i32,
}

const STATE_EMPTY: State = State {
    house: 0,
    phase: F_IDLE,
    since: 0,
    next: 0,
    def_ty: 0,
    fac_ty: 0,
    unit_ty: 0,
    unit_held: false,
    cap: 0,
    cap_cell: 0,
    cap_frame: 0,
    def_placed: 0,
    fac_placed: 0,
    fac: 0,
    resumed: 0,
    unit_out: 0,
    units_before: [0; 16],
    nbefore: 0,
    last_probe: 0,
    decided: false,
    placed: 0,
    refused: 0,
};

const SEATS: usize = 8;
static mut ST: [State; SEATS] = [STATE_EMPTY; SEATS];

fn state(house: i64) -> &'static mut State {
    // SAFETY: single-threaded module; callers keep no reference across calls.
    let all = unsafe { &mut *(&raw mut ST) };
    let k = all.iter().position(|s| s.house == house).or_else(|| all.iter().position(|s| s.house == 0)).unwrap_or(0);
    all[k].house = house;
    &mut all[k]
}

/// Whether an IFV raid may leave now: not while the forward buildings are
/// being prepared (they go with it).
pub fn may_go(house: i64, frame: i32) -> bool {
    let st = state(house);
    (st.decided || frame > DECIDE_MAX) && (st.phase != F_PREP || frame - st.since > PREP_MAX)
}

/// A raid's engineer captured `building` at `cell`.
pub fn captured(house: i64, building: i64, cell: i64, frame: i32) {
    let st = state(house);
    if st.phase == F_READY || st.phase == F_PREP {
        st.cap = building;
        st.cap_cell = cell;
        st.cap_frame = frame;
        st.phase = F_PLACE;
        st.since = frame;
    }
}

/// `[type, progress, ready, queued]` of factory kind `kind` (0..5).
fn factory(me: House, kind: usize) -> [i64; 4] {
    const P: [[Prop; 4]; 4] = [
        [Prop::Factory_Building_Type, Prop::Factory_Building_Progress, Prop::Factory_Building_Ready, Prop::Factory_Building_Queued],
        [Prop::Factory_Defense_Type, Prop::Factory_Defense_Progress, Prop::Factory_Defense_Ready, Prop::Factory_Defense_Queued],
        [Prop::Factory_Infantry_Type, Prop::Factory_Infantry_Progress, Prop::Factory_Infantry_Ready, Prop::Factory_Infantry_Queued],
        [Prop::Factory_Vehicle_Type, Prop::Factory_Vehicle_Progress, Prop::Factory_Vehicle_Ready, Prop::Factory_Vehicle_Queued],
    ];
    charge(COST_GET * 4);
    let p = &P[kind.min(3)];
    [0, 1, 2, 3].map(|j| get(me, p[j]).unwrap_or(0))
}

fn order(me: House, o: &Order) -> bool {
    charge(COST_ORDER);
    crate::exec::meter().orders += 1;
    crate::commit::send(me, o).is_ok()
}

fn names(ty: i64, buf: &mut [u8; 32]) -> &str {
    vera20k_sdk::name_of(NameKind::TechnoType, TypeRef(ty).id(), buf).unwrap_or("?")
}

/// Once per think (operations phase, before the raids' plan).
pub fn plan(prod: &mut Prod, world: &WorldView, frame: i32) {
    if !prod.on || world.home == 0 {
        return;
    }
    let me = House(world.me);
    let st = state(world.me);
    match st.phase {
        F_IDLE => {
            if frame < st.next {
                return;
            }
            // Only with an engineer and an IFV to take it, a yard and a war
            // factory at home, and money.
            let eng = crate::operations::infiltrate::have_engineer(world);
            let fv = crate::operations::infiltrate::has_ifv(world);
            let money = get(me, Prop::Money).unwrap_or(0);
            charge(COST_GET);
            let (def, fac) = (production::role_type(prod, B_DEFENSE), production::role_type(prod, B_WARFACTORY));
            let unit = production::best_unit(prod, K_VEHICLE, R_TANK);
            // Production's types are read by the first think: one look
            // decides.
            {
                if !st.decided && cfg!(not(feature = "play")) {
                    Line::new()
                        .text("SC fwd look f=")
                        .num(i64::from(frame))
                        .kv("eng", i64::from(eng))
                        .kv("fv", i64::from(fv))
                        .kv("money", money)
                        .kv("fac", i64::from(fac != 0))
                        .kv("def", i64::from(def != 0))
                        .log();
                }
                st.decided = true;
            }
            if !eng || !fv || money < PREP_MONEY || fac == 0 || world.enemy_buildings().is_empty() {
                return;
            }
            st.def_ty = def;
            st.fac_ty = fac;
            st.unit_ty = unit;
            st.unit_held = false;
            st.phase = F_PREP;
            st.since = frame;
            let (mut a, mut b, mut c) = ([0u8; 32], [0u8; 32], [0u8; 32]);
            Line::new()
                .text("SC fwd prep f=")
                .num(i64::from(frame))
                .text(" def=")
                .text(names(def, &mut a))
                .text(" fac=")
                .text(names(fac, &mut b))
                .text(" unit=")
                .text(names(unit, &mut c))
                .kv("money", money)
                .log();
        }
        F_PREP => {
            let (bf, df, vf) = (factory(me, 0), factory(me, 1), factory(me, 3));
            if st.fac_ty != 0 && bf[0] == 0 {
                if order(me, &Order::queue_production(TypeRef(st.fac_ty))) {
                    prod.hold[0] = st.fac_ty;
                }
            }
            if st.def_ty != 0 && df[0] == 0 {
                if order(me, &Order::queue_production(TypeRef(st.def_ty))) {
                    prod.hold[1] = st.def_ty;
                }
            }
            if st.unit_ty != 0 && !st.unit_held {
                if vf[0] == st.unit_ty && vf[1] >= UNIT_HOLD_PCT && vf[2] == 0 {
                    st.unit_held = order(me, &Order::new(Command::SuspendProduction, 0, st.unit_ty, &[]));
                    probe(st, world, frame, "suspend");
                } else if vf[0] != st.unit_ty {
                    production::ask(prod, st.unit_ty, 1, 40, super::OP_EXIT, frame);
                }
            }
            let fac_ok = st.fac_ty == 0 || (bf[0] == st.fac_ty && bf[2] != 0);
            let def_ok = st.def_ty == 0 || (df[0] == st.def_ty && df[2] != 0);
            // The raid does not wait for the tank: unheld by then, it is
            // left to production.
            if fac_ok && def_ok || frame - st.since > PREP_MAX {
                if !st.unit_held {
                    prod.ledger.retain(|a| a.op != super::OP_EXIT);
                    st.unit_ty = 0;
                }
                st.phase = F_READY;
                st.since = frame;
                probe(st, world, frame, "ready");
            }
        }
        F_READY => {
            if frame - st.last_probe >= 600 {
                probe(st, world, frame, "held");
            }
            if frame - st.since > WAIT_MAX {
                release(st, prod, world, frame, "timeout");
            }
        }
        _ => {}
    }
}

pub(crate) fn held(house: i64, ty: i64) -> bool {
    let st = state(house);
    st.unit_held && st.resumed == 0 && st.unit_ty == ty
}

pub(super) fn waiting_for_exit(house: i64) -> bool {
    let st = state(house);
    st.unit_held && st.unit_out == 0
}

/// Each tactics pass: the placements after a capture.
pub fn tactics(prod: &mut Prod, ops: &mut super::Ops, world: &WorldView, frame: i32) {
    let st = state(world.me);
    if st.phase != F_PLACE {
        return;
    }
    let me = House(world.me);
    // The captured building ours still?
    charge(COST_GET);
    let ours = get(Techno(st.cap), Prop::Owner).unwrap_or(0) == world.me;
    if !ours && st.fac_placed == 0 && st.def_placed == 0 {
        release(st, prod, world, frame, "lost");
        return;
    }
    let (bf, df) = (factory(me, 0), factory(me, 1));
    // The factory first (the larger, it needs the room), the defense on a
    // later pass (its cells were read before the factory went down). A
    // building stays held until it left the factory: a placement the
    // engine refused is tried again (production would put it at home).
    let fac_waits = st.fac_ty != 0 && bf[0] == st.fac_ty && bf[2] != 0;
    let def_waits = st.def_ty != 0 && df[0] == st.def_ty && df[2] != 0;
    if fac_waits && (st.fac_placed == 0 || frame - st.fac_placed > 45) {
        if place(st, me, st.fac_ty, frame, "fac") {
            st.fac_placed = frame;
        }
    } else if !fac_waits && st.fac_placed != 0 {
        prod.hold[0] = 0;
    }
    let fac_down = st.fac_ty == 0 || (st.fac_placed != 0 && !fac_waits) || frame - st.since > 300;
    if fac_down && def_waits && (st.def_placed == 0 || frame - st.def_placed > 45) {
        if place(st, me, st.def_ty, frame, "def") {
            st.def_placed = frame;
        }
    } else if !def_waits && st.def_placed != 0 {
        prod.hold[1] = 0;
    }
    // The new factory: primary, then the tank resumes.
    if st.fac_placed != 0 && st.fac == 0 {
        let near = world.own_bld[..world.own_bld_len]
            .iter()
            .filter(|b| b.ty == st.fac_ty && dist2(b.cell, st.cap_cell) <= 14 * 14)
            .min_by_key(|b| dist2(b.cell, st.cap_cell));
        if let Some(b) = near {
            st.fac = b.handle;
            let primary = prod.ensure_primary(me, b.handle).unwrap_or(true);
            st.nbefore = 0;
            for u in world.own_units().iter().filter(|u| u.ty == st.unit_ty) {
                if st.nbefore < st.units_before.len() {
                    st.units_before[st.nbefore] = u.handle;
                    st.nbefore += 1;
                }
            }
            let resumed = st.unit_held && factory(me, K_VEHICLE as usize)[0] == st.unit_ty
                && order(me, &Order::queue_production(TypeRef(st.unit_ty)));
            if resumed {
                st.resumed = frame;
                if let Some(m) = prod.ledger.marks[..prod.ledger.used].iter_mut().find(|m| m.kind == K_VEHICLE && !m.gone && m.ty == st.unit_ty) {
                    m.paused = false;
                    if primary { m.factory = b.handle; m.exit = b.cell; }
                }
            } else if st.unit_held {
                st.fac = 0;
            }
            Line::new()
                .text("SC fwd primary f=")
                .num(i64::from(frame))
                .kv("factory", b.handle)
                .text(" at ")
                .cell(b.cell)
                .kv("primary_ok", i64::from(primary))
                .kv("resume_ok", i64::from(resumed))
                .kv("from_capture", i64::from(frame - st.cap_frame))
                .log();
            probe(st, world, frame, "resumed");
        }
    }
    // The tank out: where (next to the forward factory or at home).
    if st.resumed != 0 && st.unit_out == 0 {
        if let Some(u) = world.own_units().iter().find(|u| u.ty == st.unit_ty && !st.units_before[..st.nbefore].contains(&u.handle)) {
            st.unit_out = frame;
            if let Some(e) = ops.roster[..ops.len].iter_mut().find(|e| e.handle == u.handle) {
                e.finish(super::OP_EXIT, world.frame, frame);
            }
            let fwd = world.own_bld[..world.own_bld_len].iter().find(|b| b.handle == st.fac).map_or(0, |b| b.cell);
            Line::new()
                .text("SC fwd unit f=")
                .num(i64::from(frame))
                .kv("unit", u.handle)
                .text(" at ")
                .cell(u.cell)
                .kv("to_fwd", if fwd != 0 { dist(u.cell, fwd) } else { -1 })
                .kv("to_home", dist(u.cell, world.home))
                .kv("from_resume", i64::from(frame - st.resumed))
                .log();
        }
    }
    let done_units = st.unit_ty == 0 || !st.unit_held || st.unit_out != 0 || (st.resumed != 0 && frame - st.resumed > 1500);
    let def_done = st.def_ty == 0 || (st.def_placed != 0 && !def_waits);
    let fac_done = st.fac_ty == 0 || (st.fac_placed != 0 && !fac_waits);
    if def_done && fac_done && done_units || frame - st.since > 1800 {
        release(st, prod, world, frame, "done");
    }
}

/// Places the held `ty` on a `Placeable` cell nearest the captured building.
fn place(st: &mut State, me: House, ty: i64, frame: i32, what: &str) -> bool {
    let mut find = Find::cells().near(Cell(st.cap_cell), PLACE_RADIUS * 256).of_type(TypeRef(ty)).seen_by(me).where_prop(Prop::Placeable, Op::Eq, 1);
    let mut cells = [0i64; 64];
    let mut after = 0;
    let mut best = (i64::MAX, 0i64);
    let mut n = 0;
    for _ in 0..4 {
        let Ok((k, next)) = find.page(&mut cells, after) else { break };
        charge(COST_FIND_PAGE + COST_FIND_ROW * k as i64);
        n += k;
        for &c in &cells[..k] {
            let d = dist2(c, st.cap_cell);
            if d < best.0 {
                best = (d, c);
            }
        }
        if next == 0 {
            break;
        }
        after = next;
    }
    let ok = best.1 != 0 && order(me, &Order::place_ready_building(TypeRef(ty), Cell(best.1)));
    if ok {
        st.placed += 1;
    } else {
        st.refused += 1;
    }
    let mut nb = [0u8; 32];
    Line::new()
        .text("SC fwd place f=")
        .num(i64::from(frame))
        .text(" ")
        .text(what)
        .text("=")
        .text(names(ty, &mut nb))
        .kv("placeable", n as i64)
        .kv("ok", i64::from(ok))
        .text(" at ")
        .cell(best.1)
        .kv("to_captured", if best.1 != 0 { dist(best.1, st.cap_cell) } else { -1 })
        .kv("from_capture", i64::from(frame - st.cap_frame))
        .log();
    ok
}

/// Lets go of the held buildings (production places them as usual).
fn release(st: &mut State, prod: &mut Prod, world: &WorldView, frame: i32, why: &str) {
    probe(st, world, frame, why);
    prod.ledger.retain(|a| a.op != super::OP_EXIT);
    prod.hold = [0; 2];
    if st.unit_held && st.resumed == 0 && factory(House(world.me), K_VEHICLE as usize)[0] == st.unit_ty {
        let _ = order(House(world.me), &Order::queue_production(TypeRef(st.unit_ty)));
    }
    let placed = st.placed;
    let refused = st.refused;
    *st = State { house: st.house, next: frame + COOLDOWN, placed, refused, decided: true, ..STATE_EMPTY };
}

/// The `SC fwd probe` line: the factories as the engine reports them.
fn probe(st: &mut State, world: &WorldView, frame: i32, what: &str) {
    st.last_probe = frame;
    if cfg!(feature = "play") {
        return;
    }
    let me = House(world.me);
    let (bf, df, vf) = (factory(me, 0), factory(me, 1), factory(me, 3));
    Line::new()
        .text("SC fwd probe f=")
        .num(i64::from(frame))
        .text(" ")
        .text(what)
        .text(" phase=")
        .text(F_NAMES[usize::from(st.phase).min(3)])
        .kv("bld_ty_ok", i64::from(bf[0] == st.fac_ty))
        .kv("bld_pct", bf[1])
        .kv("bld_ready", bf[2])
        .kv("def_ty_ok", i64::from(df[0] == st.def_ty))
        .kv("def_pct", df[1])
        .kv("def_ready", df[2])
        .kv("veh_ty_ok", i64::from(vf[0] == st.unit_ty))
        .kv("veh_pct", vf[1])
        .kv("veh_ready", vf[2])
        .kv("veh_q", vf[3])
        .kv("held", i64::from(st.unit_held))
        .log();
}
