//! The engine side of the kit (wasm32 only). See the crate docs.

use probe_common::sim::{emit, outcome, status_name};
use probe_common::{Line, Slot};
use vera20k_sdk::prelude::*;
use vera20k_sdk::{EventRecord, NO_HANDLE, Result, Rules, get, name_of, set, sys};

use crate::{Xy, dist2};

// ------------------------------------------------------------ Basics

/// `Factory.<Kind>` indices (appendix 7.5), also `TakeProduct`'s value.
pub const K_BUILDING: usize = 0;
pub const K_DEFENSE: usize = 1;
pub const K_INFANTRY: usize = 2;
pub const K_VEHICLE: usize = 3;
pub const K_NAVAL: usize = 4;
pub const K_AIRCRAFT: usize = 5;

const F_TYPE: [Prop; 6] = [
    Prop::Factory_Building_Type,
    Prop::Factory_Defense_Type,
    Prop::Factory_Infantry_Type,
    Prop::Factory_Vehicle_Type,
    Prop::Factory_Naval_Type,
    Prop::Factory_Aircraft_Type,
];
const F_READY: [Prop; 6] = [
    Prop::Factory_Building_Ready,
    Prop::Factory_Defense_Ready,
    Prop::Factory_Infantry_Ready,
    Prop::Factory_Vehicle_Ready,
    Prop::Factory_Naval_Ready,
    Prop::Factory_Aircraft_Ready,
];
const F_QUEUED: [Prop; 6] = [
    Prop::Factory_Building_Queued,
    Prop::Factory_Defense_Queued,
    Prop::Factory_Infantry_Queued,
    Prop::Factory_Vehicle_Queued,
    Prop::Factory_Naval_Queued,
    Prop::Factory_Aircraft_Queued,
];

/// Construction yards and MCVs of the three sides (YR).
const YARDS: [&str; 3] = ["GACNST", "NACNST", "YACNST"];
const MCVS: [&str; 3] = ["AMCV", "SMCV", "PCV"];

/// TechnoType `name`, `TypeRef(NO_HANDLE)` when the rules lack it.
pub fn ty(name: &str) -> TypeRef {
    TypeRef::techno_type(name).unwrap_or(TypeRef(NO_HANDLE))
}

/// A TechnoType reference's name, `?` when unreadable.
pub fn type_name(ty_ref: i64, buf: &mut [u8; 32]) -> &str {
    if ty_ref == NO_HANDLE {
        return "-";
    }
    name_of(NameKind::TechnoType, TypeRef(ty_ref).id(), buf).unwrap_or("?")
}

/// The type name of object `obj`.
pub fn obj_type_name(obj: i64, buf: &mut [u8; 32]) -> &str {
    match get(Techno(obj), Prop::Type) {
        Ok(t) => type_name(t, buf),
        Err(_) => "?",
    }
}

pub const fn cell(at: Xy) -> Cell {
    Cell::at(at.0 as u16, at.1 as u16)
}

pub fn xy(c: i64) -> Xy {
    let c = Cell(c);
    (i32::from(c.x()), i32::from(c.y()))
}

/// Object `obj`'s cell, `None` when gone or off the map.
pub fn cell_of(obj: i64) -> Option<Xy> {
    match get(Techno(obj), Prop::Cell) {
        Ok(c) if c != NO_HANDLE => Some(xy(c)),
        _ => None,
    }
}

/// The house index of object `obj`'s owner, -1 when unreadable.
pub fn owner_index(obj: i64) -> i64 {
    match get(Techno(obj), Prop::Owner) {
        Ok(h) => get(House(h), Prop::Index).unwrap_or(-1),
        Err(_) => -1,
    }
}

/// `OnMap` (0.4.3, not in the vendored SDK's table): 1 standing on the
/// map, 0 in limbo or dead; -1 when the reference is gone.
pub fn on_map(obj: i64) -> i64 {
    match Prop::named("OnMap") {
        Ok(p) => get(Techno(obj), p).unwrap_or(-1),
        Err(_) => -2,
    }
}

/// `[StateCraft] <key>` of the merged rules (a map copy's section, see
/// W2's ini-probe), its first word in `buf`.
pub fn ini<'b>(key: &str, buf: &'b mut [u8; 64]) -> core::result::Result<&'b str, Status> {
    let raw = Rules::get("StateCraft", key, buf)?;
    Ok(crate::ini_word(raw))
}

/// An order for `me`, its outcome as text.
pub fn order(me: House, o: &Order) -> &'static str {
    outcome(&me.order(o))
}

/// The own objects of type `t` standing on the map (`OnMap` 1: not a
/// product still in its factory, not a passenger), up to `out.len()`, by
/// creation serial.
pub fn own_of_type(me: House, t: TypeRef, out: &mut [i64]) -> usize {
    if t.is_none() {
        return 0;
    }
    let mut find = Find::objects().owned_by(me).of_type(t);
    if let Ok(p) = Prop::named("OnMap") {
        find = find.where_prop(p, Op::Eq, 1);
    }
    let mut n = 0;
    let mut after = 0;
    loop {
        match find.page(&mut out[n..], after) {
            Ok((got, next)) => {
                n += got;
                if next == 0 || n == out.len() {
                    return n;
                }
                after = next;
            }
            Err(_) => return n,
        }
    }
}

/// The objects whose `Relation` to `me` is `relation` (1 ally, 2 enemy) and
/// whose `Category` is `category` (-1: any), up to `out.len()`.
pub fn related(me: House, relation: i64, category: i64, out: &mut [i64]) -> usize {
    let mut find = Find::objects()
        .seen_by(me)
        .where_prop(Prop::Relation, Op::Eq, relation)
        .where_prop(Prop::Health, Op::Gt, 0);
    if category >= 0 {
        find = find.where_prop(Prop::Category, Op::Eq, category);
    }
    let mut n = 0;
    let mut after = 0;
    loop {
        match find.page(&mut out[n..], after) {
            Ok((got, next)) => {
                n += got;
                if next == 0 || n == out.len() {
                    return n;
                }
                after = next;
            }
            Err(_) => return n,
        }
    }
}

/// The first house whose `Relation` to `me` is `relation`, `House(0)` for
/// none.
pub fn first_house(me: House, relation: i64) -> House {
    House(
        Find::houses()
            .seen_by(me)
            .where_prop(Prop::Relation, Op::Eq, relation)
            .where_prop(Prop::IsDefeated, Op::Eq, 0)
            .first(),
    )
}

/// The first own building of `house` among the construction yards.
pub fn yard_of(house: House) -> i64 {
    for name in YARDS {
        let t = ty(name);
        if t.is_none() {
            continue;
        }
        let found = Find::objects().owned_by(house).of_type(t).first();
        if found != NO_HANDLE {
            return found;
        }
    }
    NO_HANDLE
}

/// The own MCVs (up to `out.len()`).
pub fn own_mcvs(me: House, out: &mut [i64]) -> usize {
    let mut n = 0;
    for name in MCVS {
        n += own_of_type(me, ty(name), &mut out[n..]);
    }
    n
}

// ----------------------------------------------------------- Snapshots

/// Every object in the 3x3 block around `center` (up to `out.len()`).
pub fn block_objects(center: Xy, out: &mut [i64]) -> usize {
    let top = cell((center.0 - 1, center.1 - 1));
    let mut find = Find::objects().within(top, 3, 3);
    find.page(out, 0).map_or(0, |(n, _)| n)
}

/// One object line: `<tag> obj= type= owner= cat= hp= x= y= onmap=
/// mission= deployed=`.
pub fn object_line(line: &mut Line, obj: i64) {
    let mut nb = [0u8; 32];
    line.kv("obj", obj).kw("type", obj_type_name(obj, &mut nb));
    line.kv("owner", owner_index(obj));
    line.kv("cat", get(Techno(obj), Prop::Category).unwrap_or(-1));
    match get(Techno(obj), Prop::Health) {
        Ok(h) => line.kv("hp", h),
        Err(s) => line.kw("hp", status_name(s)),
    };
    let at = cell_of(obj).unwrap_or((-1, -1));
    line.kv("x", at.0 as i64).kv("y", at.1 as i64);
    line.kv("onmap", on_map(obj));
    line.kv("mission", get(Techno(obj), Prop::Mission).unwrap_or(-1));
}

/// Logs `<tag> tick= <object line>` for each of `objs`.
pub fn log_objects(tag: &str, objs: &[i64]) {
    let now = i64::from(vera20k_sdk::frame());
    for &obj in objs {
        let mut line = Line::new();
        line.s(tag).kv("tick", now);
        object_line(&mut line, obj);
        emit(&line);
    }
}

/// Logs the nine cells of the block around `center`: `LandType`,
/// `Obstructed`, `Height`.
pub fn log_block_cells(tag: &str, center: Xy) {
    let mut line = Line::new();
    line.s(tag).kv("tick", i64::from(vera20k_sdk::frame()));
    line.kv("cx", center.0 as i64).kv("cy", center.1 as i64);
    line.s(" land=");
    for dy in -1..=1 {
        for dx in -1..=1 {
            let c = cell((center.0 + dx, center.1 + dy));
            line.i(get(c, Prop::LandType).unwrap_or(-1)).s(",");
        }
    }
    line.s(" obstructed=");
    for dy in -1..=1 {
        for dx in -1..=1 {
            let c = cell((center.0 + dx, center.1 + dy));
            line.i(i64::from(get(c, Prop::Obstructed).unwrap_or(-1) != 0))
                .s(",");
        }
    }
    emit(&line);
}

/// Centers of 3x3 blocks whose nine cells are all `LandType` Water (2),
/// found once by [`scan_water_blocks`] (call it in `on_scenario_start`,
/// whose one-time budget is 5,000,000: one map-wide cell `find` plus a
/// memory pass).
const MAX_WATER_BLOCKS: usize = 4096;
static WATER_BLOCKS: Slot<([Xy; MAX_WATER_BLOCKS], usize)> =
    Slot::new(([(0, 0); MAX_WATER_BLOCKS], 0));

/// Fills the water block list (see [`WATER_BLOCKS`]); returns
/// `(water cells, blocks)`.
pub fn scan_water_blocks() -> (usize, usize) {
    const WATER: i64 = 2;
    const GRID: i32 = 512;
    static BITS: Slot<[u8; (GRID * GRID / 8) as usize]> =
        Slot::new([0; (GRID * GRID / 8) as usize]);
    static CELLS: Slot<([Xy; 16384], usize)> = Slot::new(([(0, 0); 16384], 0));
    let bit = |at: Xy| -> Option<usize> {
        (at.0 >= 0 && at.1 >= 0 && at.0 < GRID && at.1 < GRID)
            .then_some((at.1 * GRID + at.0) as usize)
    };
    BITS.with(|bits| {
        CELLS.with(|(list, nlist)| {
            let mut find = Find::cells().where_prop(Prop::LandType, Op::Eq, WATER);
            let mut cells = [0i64; 64];
            let mut after = 0;
            for _ in 0..4096 {
                let Ok((n, next)) = find.page(&mut cells, after) else {
                    break;
                };
                for &c in &cells[..n] {
                    let at = xy(c);
                    if let Some(i) = bit(at) {
                        bits[i / 8] |= 1 << (i % 8);
                        if *nlist < list.len() {
                            list[*nlist] = at;
                            *nlist += 1;
                        }
                    }
                }
                if next == 0 {
                    break;
                }
                after = next;
            }
            let water = |at: Xy| bit(at).is_some_and(|i| bits[i / 8] & (1 << (i % 8)) != 0);
            WATER_BLOCKS.with(|(blocks, nb)| {
                *nb = 0;
                for &(x, y) in &list[..*nlist] {
                    if *nb < blocks.len()
                        && (-1..=1).all(|dy| (-1..=1).all(|dx| water((x + dx, y + dy))))
                    {
                        blocks[*nb] = (x, y);
                        *nb += 1;
                    }
                }
                (*nlist, *nb)
            })
        })
    })
}

/// The water block center nearest to `near`, `None` when the map has none.
pub fn water_block_near(near: Xy) -> Option<Xy> {
    WATER_BLOCKS.with(|(blocks, n)| {
        let mut best: Option<(i32, Xy)> = None;
        for &at in &blocks[..*n] {
            let d = dist2(at, near);
            if best.is_none_or(|(b, _)| d < b) {
                best = Some((d, at));
            }
        }
        best.map(|(_, at)| at)
    })
}

// --------------------------------------------------------- Superweapons

/// `[SuperWeaponTypes]` entry `name`, `TypeRef(NO_HANDLE)` when missing.
pub fn sw_type(name: &str) -> TypeRef {
    TypeRef::super_weapon(name).unwrap_or(TypeRef(NO_HANDLE))
}

/// House `me`'s Super of type `t`: `(granted, Ready, ChargePercent)`
/// through `find` scope 8 (`SuperWeapons`, granted ones only), which the
/// SDK has no constructor for.
pub fn sw_state(me: House, t: TypeRef) -> (bool, i64, i64) {
    let query = sys::Query {
        scope: 8,
        type_: t.0,
        owner: me.0,
        ..Default::default()
    };
    let mut out = [NO_HANDLE];
    let mut res = sys::FindResult::default();
    // SAFETY: `query` is a whole `Query` with no clauses; `out` holds one.
    let status = unsafe {
        sys::find(
            (&raw const query).cast(),
            size_of::<sys::Query>() as i32,
            out.as_mut_ptr(),
            1,
            &mut res,
        )
    };
    if status != 0 || res.count == 0 {
        return (false, 0, 0);
    }
    let sw = Techno(out[0]);
    (
        true,
        get(sw, Prop::Ready).unwrap_or(-1),
        get(sw, Prop::ChargePercent).unwrap_or(-1),
    )
}

// ------------------------------------------------------- Refused orders

/// A global `OrderRefused` trigger delivering to `key`.
pub fn refused_setup(key: i32) -> Result<()> {
    Trigger::on(Event::ORDER_REFUSED)
        .enqueue(key)
        .done()
        .map(|_| ())
}

/// `REFUSED tick= cmd= reason= subject= other= cell= id=` for `me`'s
/// records (RefuseReason: 1 Gone, 2 IgnoresOrders, 3 IllegalTarget,
/// 4 Prerequisite, 5 CannotAfford, 6 QueueFull, 7 CannotPlace, 8 NotReady,
/// 9 Vetoed, 10 RateLimited, 0 other).
pub fn refused_line(prefix: &str, rec: &EventRecord, me: House) {
    if rec.house != me.0 {
        return;
    }
    let mut line = Line::new();
    line.s(prefix)
        .s(" REFUSED")
        .kv("tick", i64::from(rec.frame));
    line.kv("cmd", rec.value).kv("reason", rec.value2);
    line.kv("subject", rec.subject).kv("other", rec.other);
    if rec.cell != NO_HANDLE {
        let at = xy(rec.cell);
        line.kv("x", at.0 as i64).kv("y", at.1 as i64);
    }
    let mut nb = [0u8; 32];
    if rec.subject != NO_HANDLE {
        line.kw("type", obj_type_name(rec.subject, &mut nb));
    }
    line.kv("id", i64::from(rec.id));
    emit(&line);
}

// ----------------------------------------------------------------- Kit

const MAX_BUILDS: usize = 16;
const MAX_UNITS: usize = 16;
/// Kit steps run every this many frames.
const STEP: i32 = 3;
/// Placement search radii (cells), one more per two failed tries.
const RADII: [i32; 6] = [10, 14, 20, 28, 40, 56];
/// A plan still not complete this many frames after [`Kit::start`] gets
/// one `KIT timeout` line.
pub const KIT_TIMEOUT: i32 = 1500;
/// Infantry and vehicle factories (YR, three sides): each gets a rally
/// point before the first unit is queued.
const FACTORIES: [&str; 6] = ["GAPILE", "NAHAND", "YABRCK", "GAWEAP", "NAWEAP", "YAWEAP"];
/// Rally points lie this many cells (squared bounds) from their factory.
const RALLY_MIN: i32 = 6;
const RALLY_MAX: i32 = 8;

#[derive(Clone, Copy)]
struct UnitReq {
    ty: TypeRef,
    kind: u8,
    want: u8,
}

/// A base and units built with the probe cheats. Fill the plan with
/// [`Kit::build`] and [`Kit::unit`] in `on_scenario_start`, call
/// [`Kit::start`] once and [`Kit::step`] every frame; [`Kit::done_frame`]
/// is set when every building stands and every unit count is reached.
pub struct Kit {
    pub me: House,
    pub prefix: &'static str,
    pub yard: i64,
    pub home: Xy,
    builds: [TypeRef; MAX_BUILDS],
    nbuilds: usize,
    next: usize,
    /// Own count of the current building when it was queued.
    count_before: usize,
    queued_frame: i32,
    place_tries: usize,
    units: [UnitReq; MAX_UNITS],
    nunits: usize,
    ready_seen: [bool; 6],
    /// Frame of the last unit queue order per factory kind.
    queued_at: [i32; 6],

    mcv_frame: i32,
    money_frame: i32,
    pub money_calls: i32,
    pub done_frame: i32,
    /// Units are queued only once every building stands.
    units_after_builds: bool,
    start_frame: i32,
    timeout_logged: bool,
    rallied: bool,
}

impl Kit {
    pub const fn new(prefix: &'static str) -> Self {
        Self {
            me: House(NO_HANDLE),
            prefix,
            yard: NO_HANDLE,
            home: (0, 0),
            builds: [TypeRef(NO_HANDLE); MAX_BUILDS],
            nbuilds: 0,
            next: 0,
            count_before: 0,
            queued_frame: -1,
            place_tries: 0,
            units: [UnitReq {
                ty: TypeRef(NO_HANDLE),
                kind: 0,
                want: 0,
            }; MAX_UNITS],
            nunits: 0,
            ready_seen: [false; 6],
            queued_at: [-1000; 6],
            mcv_frame: -1000,
            money_frame: -1000,
            money_calls: 0,
            done_frame: 0,
            units_after_builds: true,
            start_frame: 0,
            timeout_logged: false,
            rallied: false,
        }
    }

    /// Adds building `name` to the plan (in order); logs a missing type.
    pub fn build(&mut self, name: &str) {
        let t = ty(name);
        if t.is_none() {
            self.missing(name);
            return;
        }
        if self.nbuilds < MAX_BUILDS {
            self.builds[self.nbuilds] = t;
            self.nbuilds += 1;
        }
    }

    /// Adds `count` units of `name` from factory `kind` to the plan.
    pub fn unit(&mut self, name: &str, kind: usize, count: u8) {
        let t = ty(name);
        if t.is_none() {
            self.missing(name);
            return;
        }
        if self.nunits < MAX_UNITS {
            self.units[self.nunits] = UnitReq {
                ty: t,
                kind: kind as u8,
                want: count,
            };
            self.nunits += 1;
        }
    }

    fn missing(&self, name: &str) {
        let mut line = Line::new();
        line.s(self.prefix).s(" KIT missing").kw("type", name);
        emit(&line);
    }

    /// The cheats (probe only): `IgnorePrerequisites` 1, `InstantProduction`
    /// all six kinds, `AddMoney` 100,000. One `KIT start` line.
    pub fn start(&mut self, me: House) {
        self.me = me;
        self.start_frame = vera20k_sdk::frame();
        let ip = set(me, Prop::IgnorePrerequisites, 1);
        let ins = set(me, Prop::InstantProduction, 0b11_1111);
        let money = Action::add_money(me, 100_000);
        self.money_calls += 1;
        let mut line = Line::new();
        line.s(self.prefix).s(" KIT start");
        line.kw("ignore_prereq", outcome(&ip))
            .kw("instant", outcome(&ins));
        line.kw("add_money", outcome(&money));
        line.kv("builds", self.nbuilds as i64)
            .kv("unit_types", self.nunits as i64);
        emit(&line);
    }

    /// Whether the plan is complete.
    pub fn done(&self) -> bool {
        self.done_frame != 0
    }

    /// One kit step (every [`STEP`] frames). Once the plan is complete the
    /// kit stops: lost units are not replaced, so a scenario's group stays
    /// the one it read.
    pub fn step(&mut self, now: i32) {
        if self.me.is_none() || now % STEP != 0 || self.done_frame != 0 {
            return;
        }
        self.money(now);
        if !self.timeout_logged && now - self.start_frame >= KIT_TIMEOUT {
            self.timeout_logged = true;
            self.timeout_line(now);
        }
        if !self.find_yard(now) {
            return;
        }
        let builds_done = self.step_build(now);
        if builds_done || !self.units_after_builds {
            if builds_done && !self.rallied {
                self.rallied = true;
                self.rally(now);
            }
            self.take_products();
            let units_done = self.step_units(now);
            if builds_done && units_done && self.done_frame == 0 {
                self.done_frame = now;
                let mut line = Line::new();
                line.s(self.prefix)
                    .s(" KIT done")
                    .kv("tick", i64::from(now));
                line.kv("money_calls", i64::from(self.money_calls));
                line.kv("yard_x", self.home.0 as i64)
                    .kv("yard_y", self.home.1 as i64);
                emit(&line);
            }
        }
    }

    /// `KIT timeout`: the plan is not complete after [`KIT_TIMEOUT`]
    /// frames (yard found, buildings standing of planned, unit types still
    /// short).
    fn timeout_line(&self, now: i32) {
        let mut short = 0;
        for i in 0..self.nunits {
            let mut have = [0i64; 64];
            if own_of_type(self.me, self.units[i].ty, &mut have) < usize::from(self.units[i].want) {
                short += 1;
            }
        }
        let mut line = Line::new();
        line.s(self.prefix)
            .s(" KIT timeout")
            .kv("tick", i64::from(now));
        line.kv("yard", i64::from(self.yard != NO_HANDLE));
        line.kv("built", self.next as i64)
            .kv("builds", self.nbuilds as i64);
        line.kv("unit_types_short", short)
            .kv("unit_types", self.nunits as i64);
        line.kv("place_tries", self.place_tries as i64);
        emit(&line);
    }

    /// Rally points (command 8) for the own infantry and vehicle
    /// factories, once, before the first unit is queued, so finished units
    /// leave the factory door instead of piling up on it (W5 review S6).
    /// Fix smoke 2026-12-14: the order is accepted, but the first vehicle
    /// out of a war factory can still stay on the door cell (AreaGuard,
    /// a Move does not take it away); T14 keeps dropping such units
    /// (`gather_drop`).
    /// The point is a passable, unobstructed cell [`RALLY_MIN`] to
    /// [`RALLY_MAX`] cells from the factory, in the ground zone most of
    /// the nearby open cells share, the one farthest from the yard. One
    /// `KIT rally` line per factory.
    fn rally(&self, now: i32) {
        for name in FACTORIES {
            let mut objs = [0i64; 8];
            let n = own_of_type(self.me, ty(name), &mut objs);
            for &f in &objs[..n] {
                let mut line = Line::new();
                line.s(self.prefix)
                    .s(" KIT rally")
                    .kv("tick", i64::from(now));
                line.kv("factory", f).kw("type", name);
                let Some(at) = cell_of(f) else {
                    line.kw("cell", "none");
                    emit(&line);
                    continue;
                };
                match rally_cell(at, self.home) {
                    Some((p, zone)) => {
                        let r = order(self.me, &Order::set_rally(&[Techno(f)], cell(p)));
                        line.kv("x", p.0 as i64).kv("y", p.1 as i64);
                        line.kv("dist", i64::from(crate::isqrt(dist2(p, at))));
                        line.kv("zone", zone).kw("order", r);
                    }
                    None => {
                        line.kw("cell", "none");
                    }
                }
                emit(&line);
            }
        }
    }

    fn money(&mut self, now: i32) {
        if now - self.money_frame < 150 {
            return;
        }
        self.money_frame = now;
        if self.me.money().unwrap_or(0) < 30_000 {
            let _ = Action::add_money(self.me, 100_000);
            self.money_calls += 1;
        }
    }

    /// Finds the yard (deploying the start MCV first); `false` while there
    /// is none.
    fn find_yard(&mut self, now: i32) -> bool {
        if self.yard != NO_HANDLE && get(Techno(self.yard), Prop::Health).unwrap_or(0) > 0 {
            return true;
        }
        self.yard = yard_of(self.me);
        if self.yard != NO_HANDLE {
            self.home = cell_of(self.yard).unwrap_or((0, 0));
            let mut line = Line::new();
            line.s(self.prefix)
                .s(" KIT yard")
                .kv("tick", i64::from(now));
            object_line(&mut line, self.yard);
            emit(&line);
            return true;
        }
        if now - self.mcv_frame >= 90 {
            self.mcv_frame = now;
            let mut mcvs = [0i64; 4];
            let n = own_mcvs(self.me, &mut mcvs);
            if n > 0 {
                let unit = [Techno(mcvs[0])];
                let r = order(self.me, &Order::deploy_mcv(&unit));
                let mut line = Line::new();
                line.s(self.prefix)
                    .s(" KIT deploy_mcv")
                    .kv("tick", i64::from(now));
                line.kv("mcv", mcvs[0]).kw("order", r);
                emit(&line);
            }
        }
        false
    }

    /// One building step; `true` once every planned building stands.
    fn step_build(&mut self, now: i32) -> bool {
        if self.next >= self.nbuilds {
            return true;
        }
        let t = self.builds[self.next];
        let mut have = [0i64; 64];
        let count = own_of_type(self.me, t, &mut have);
        if self.queued_frame >= 0 && count > self.count_before {
            let mut nb = [0u8; 32];
            let mut line = Line::new();
            line.s(self.prefix)
                .s(" KIT built")
                .kv("tick", i64::from(now));
            line.kw("type", type_name(t.0, &mut nb))
                .kv("count", count as i64);
            line.kv("tries", self.place_tries as i64);
            emit(&line);
            self.next += 1;
            self.queued_frame = -1;
            self.place_tries = 0;
            return self.next >= self.nbuilds;
        }
        let mut kind = None;
        for k in [K_BUILDING, K_DEFENSE] {
            if get(self.me, F_TYPE[k]).unwrap_or(0) == t.0 {
                kind = Some(k);
            }
        }
        match kind {
            None => {
                if self.queued_frame < 0 || now - self.queued_frame > 90 {
                    self.count_before = count;
                    self.queued_frame = now;
                    let r = order(self.me, &Order::queue_production(t));
                    let mut nb = [0u8; 32];
                    let mut line = Line::new();
                    line.s(self.prefix)
                        .s(" KIT queue")
                        .kv("tick", i64::from(now));
                    line.kw("type", type_name(t.0, &mut nb)).kw("order", r);
                    emit(&line);
                }
            }
            Some(k) => {
                if get(self.me, F_READY[k]).unwrap_or(0) != 0 && now % 9 == 0 {
                    self.place(t, now);
                }
            }
        }
        false
    }

    fn place(&mut self, t: TypeRef, now: i32) {
        let radius = RADII[(self.place_tries / 2).min(RADII.len() - 1)];
        self.place_tries += 1;
        let mut find = Find::cells()
            .near(cell(self.home), radius * 256)
            .of_type(t)
            .seen_by(self.me)
            .where_prop(Prop::Placeable, Op::Eq, 1);
        let mut cells = [0i64; 64];
        let mut after = 0;
        let mut best: Option<(i32, Xy)> = None;
        // Keep about 4 cells from the yard; a later try takes another cell.
        let want = 16 + 4 * (self.place_tries as i32 / 3);
        for _ in 0..64 {
            let Ok((n, next)) = find.page(&mut cells, after) else {
                break;
            };
            for &c in &cells[..n] {
                let at = xy(c);
                let score = (dist2(at, self.home) - want).abs();
                if best.is_none_or(|(b, _)| score < b) {
                    best = Some((score, at));
                }
            }
            if next == 0 {
                break;
            }
            after = next;
        }
        let mut nb = [0u8; 32];
        let mut line = Line::new();
        line.s(self.prefix)
            .s(" KIT place")
            .kv("tick", i64::from(now));
        line.kw("type", type_name(t.0, &mut nb))
            .kv("radius", radius as i64);
        match best {
            Some((_, at)) => {
                let r = order(self.me, &Order::place_ready_building(t, cell(at)));
                line.kv("x", at.0 as i64)
                    .kv("y", at.1 as i64)
                    .kw("order", r);
            }
            None => {
                line.kw("cell", "none");
            }
        }
        if self.place_tries <= 12 || self.place_tries % 10 == 0 {
            emit(&line);
        }
    }

    fn take_products(&mut self) {
        for k in [K_INFANTRY, K_VEHICLE, K_NAVAL, K_AIRCRAFT] {
            let ready = get(self.me, F_READY[k]).unwrap_or(0) != 0;
            if ready && self.ready_seen[k] {
                let _ = self.me.order(&Order::take_product(k as i64));
                self.ready_seen[k] = false;
            } else {
                self.ready_seen[k] = ready;
            }
        }
    }

    /// Queues the next missing unit on each idle factory; `true` when every
    /// count is reached.
    fn step_units(&mut self, now: i32) -> bool {
        let mut all = true;
        let mut busy = [false; 6];
        for k in K_INFANTRY..=K_AIRCRAFT {
            // One queue order per kind and 30 frames: the factory reads
            // idle for a moment while a product leaves it.
            busy[k] = get(self.me, F_QUEUED[k]).unwrap_or(0) != 0 || now - self.queued_at[k] < 30;
        }
        for i in 0..self.nunits {
            let req = self.units[i];
            let mut have = [0i64; 64];
            let n = own_of_type(self.me, req.ty, &mut have);
            if n >= usize::from(req.want) {
                continue;
            }
            all = false;
            let k = usize::from(req.kind);
            if k < 6 && !busy[k] {
                busy[k] = true;
                self.queued_at[k] = now;
                let _ = self.me.order(&Order::queue_production(req.ty));
            }
        }
        all
    }
}

/// A rally cell for a factory at `at` (see [`Kit::rally`]) and its
/// `Zone_Normal`.
fn rally_cell(at: Xy, home: Xy) -> Option<(Xy, i64)> {
    let mut find = Find::cells()
        .near(cell(at), (RALLY_MAX + 1) * 256)
        .where_prop(Prop::Passable_Track, Op::Eq, 1)
        .where_prop(Prop::Obstructed, Op::Eq, 0);
    let mut cand = [((0i32, 0i32), 0i64); 320];
    let mut nc = 0;
    let mut cells = [0i64; 64];
    let mut after = 0;
    for _ in 0..8 {
        let Ok((n, next)) = find.page(&mut cells, after) else {
            break;
        };
        for &c in &cells[..n] {
            if nc < cand.len() {
                let zone = get(Cell(c), Prop::Zone_Normal).unwrap_or(-1);
                cand[nc] = (xy(c), zone);
                nc += 1;
            }
        }
        if next == 0 {
            break;
        }
        after = next;
    }
    // The zone most open cells around the factory share (its ground).
    let mut zones = [(0i64, 0usize); 8];
    let mut nz = 0;
    for &(_, z) in &cand[..nc] {
        if let Some(e) = zones[..nz].iter_mut().find(|e| e.0 == z) {
            e.1 += 1;
        } else if nz < zones.len() {
            zones[nz] = (z, 1);
            nz += 1;
        }
    }
    let zone = zones[..nz].iter().max_by_key(|e| e.1)?.0;
    let (lo2, hi2) = (RALLY_MIN * RALLY_MIN, RALLY_MAX * RALLY_MAX);
    let mut best: Option<(i32, Xy)> = None;
    for &(p, z) in &cand[..nc] {
        let d2 = dist2(p, at);
        if z != zone || d2 < lo2 || d2 > hi2 {
            continue;
        }
        let far = dist2(p, home);
        if best.is_none_or(|(b, bp)| far > b || (far == b && p < bp)) {
            best = Some((far, p));
        }
    }
    best.map(|(_, p)| (p, zone))
}

/// The own units of type `name` (up to `out.len()`) as `Techno`s.
pub fn squad(me: House, name: &str, out: &mut [Techno]) -> usize {
    let mut raw = [0i64; 64];
    let n = own_of_type(me, ty(name), &mut raw).min(out.len());
    for i in 0..n {
        out[i] = Techno(raw[i]);
    }
    n
}

/// Whether `obj` still lives (health above 0).
pub fn alive(obj: i64) -> bool {
    get(Techno(obj), Prop::Health).unwrap_or(0) > 0
}
