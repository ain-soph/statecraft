//! ft/k-crew K-04 (FASTTRACK §4e, DESIGN §6 rows 62 and 64): passenger
//! events, one module for every lane that carries infantry (raids,
//! amphibious drops, Desolators in a flak track, engineers to a bridge).
//!
//! - Landing: `PassengerRemoved` on our transports (the engine raises it
//!   with `TransportExited` once the passenger is placed, also when the
//!   transport died and its passengers got out). The passenger gets its
//!   task the frame it is on the map (`OnMap`; an order sent now runs next
//!   frame): the one an operation registered with `expect`, else, when
//!   the transport is gone, Guard where it stands (a survivor otherwise
//!   idles or hunts across the map until the next think). A voluntary
//!   unload without a plan is left to the operation that unloaded it.
//! - Hunt: for `WATCH` frames after landing, a passenger the computer
//!   side put on Hunt gets its task again (counted).
//! - Mind control: units we took over (`HouseTransferred`, value 1) never
//!   board (`may_board`).
//! - Aboard or not: `aboard(transport)`, the transport's
//!   `PassengerCount` (a rider's own flags lag a frame or two).

use vera20k_sdk::prelude::*;
use vera20k_sdk::get;

use crate::exec::{COST_GET, COST_ORDER, charge, meter};
use crate::util::Line;

pub const KEY_LANDED: i32 = 71;
pub const KEY_MC: i32 = 72;

/// Transports whose passengers we follow.
const TRANSPORTS: &[&str] = &["FV", "HTK", "BFRT", "SAPC", "LCRF", "YHVR", "SHAD", "HIND"];
/// Infantry that may board (the mind-control watch).
const RIDERS: &[&str] = &[
    "E1", "E2", "GGI", "SNIPE", "GHOST", "TANY", "SHK", "ENGINEER", "SENGINEER", "YENGINEER", "SPY", "DESO", "IVAN", "FLAKT", "INIT",
    "BRUTE", "VIRUS", "CLEG", "LUNR", "CCOMAND", "PTROOP", "YURI", "YURIPR", "DOG", "ADOG", "SLAV", "JUMPJET",
];

/// Frames after landing in which a Hunt gets overridden.
const WATCH: i32 = 90;
/// A registered plan stands this long.
#[allow(dead_code)]
const PLAN_FRAMES: i32 = 6000;
const MAX_PLANS: usize = 32;
const MAX_LANDED: usize = 32;
const MAX_MC: usize = 64;
const MAX_HOUSES: usize = 8;

#[derive(Clone, Copy)]
struct Plan {
    passenger: i64,
    command: Command,
    target: i64,
    until: i32,
}

#[derive(Clone, Copy)]
struct Landed {
    passenger: i64,
    house: i64,
    /// The exit event's frame, and when our order went out (0: not yet).
    at: i32,
    ordered: i32,
    command: Command,
    target: i64,
    /// Survivor of a dead transport (gets Guard without a plan).
    survivor: bool,
}

struct State {
    houses: [i64; MAX_HOUSES],
    nh: usize,
    plans: [Option<Plan>; MAX_PLANS],
    landed: [Option<Landed>; MAX_LANDED],
    mc: [i64; MAX_MC],
    landings: i32,
    survivors: i32,
    orders: i32,
    planned: i32,
    delay_max: i32,
    delay_sum: i32,
    hunts: i32,
    offmap_waits: i32,
    mc_seen: i32,
    logged: i32,
}

static mut ST: State = State {
    houses: [0; MAX_HOUSES],
    nh: 0,
    plans: [None; MAX_PLANS],
    landed: [None; MAX_LANDED],
    mc: [0; MAX_MC],
    landings: 0,
    survivors: 0,
    orders: 0,
    planned: 0,
    delay_max: 0,
    delay_sum: 0,
    hunts: 0,
    offmap_waits: 0,
    mc_seen: 0,
    logged: 0,
};

fn st() -> &'static mut State {
    // SAFETY: single-threaded module; callers keep no reference across calls.
    unsafe { &mut *(&raw mut ST) }
}

/// Scenario start: the two triggers.
pub fn install() {
    let mut first = true;
    let mut trig = TriggerRef(0);
    for name in TRANSPORTS {
        let Ok(t) = TypeRef::techno_type(name) else { continue };
        if first {
            match Trigger::on(Event::PASSENGER_REMOVED).bind(t).enqueue(KEY_LANDED).done() {
                Ok(r) => {
                    trig = r;
                    first = false;
                }
                Err(_) => return,
            }
        } else {
            let _ = trig.bind(t);
        }
    }
    let mut first = true;
    for name in RIDERS {
        let Ok(t) = TypeRef::techno_type(name) else { continue };
        if first {
            match Trigger::on(Event::HOUSE_TRANSFERRED).bind(t).enqueue(KEY_MC).done() {
                Ok(r) => {
                    trig = r;
                    first = false;
                }
                Err(_) => return,
            }
        } else {
            let _ = trig.bind(t);
        }
    }
}

/// A house this module plays (lib.rs `add_seat`).
pub fn note_house(house: i64) {
    let s = st();
    if s.nh < MAX_HOUSES && !s.houses[..s.nh].contains(&house) {
        s.houses[s.nh] = house;
        s.nh += 1;
    }
}

/// An operation's task for `passenger` once it is out of its transport
/// (any `Command` with its target: an object handle, a cell, or 0). The
/// API for the lanes that drop riders (I-06, T, Z-09, B-08).
#[allow(dead_code)]
pub fn expect(passenger: i64, command: Command, target: i64, frame: i32) {
    let s = st();
    let slot = s
        .plans
        .iter()
        .position(|p| p.is_some_and(|p| p.passenger == passenger))
        .or_else(|| s.plans.iter().position(|p| p.is_none_or(|p| p.until <= frame)));
    if let Some(k) = slot {
        s.plans[k] = Some(Plan { passenger, command, target, until: frame + PLAN_FRAMES });
    }
}

pub fn forget(passenger: i64) {
    for p in st().plans.iter_mut() {
        if p.is_some_and(|p| p.passenger == passenger) {
            *p = None;
        }
    }
}

/// Whether `h` may board a transport: not a unit we mind-control.
pub fn may_board(h: i64) -> bool {
    !st().mc.contains(&h)
}

/// The passengers `transport` carries now (0 when gone).
pub fn aboard(transport: i64) -> i64 {
    charge(COST_GET);
    get(Techno(transport), Prop::PassengerCount).unwrap_or(0)
}

/// `PassengerRemoved` on a transport (`subject`), `other` the passenger.
pub fn on_landed(r: &EventRecord) {
    let p = r.other;
    let Ok(owner) = get(Techno(p), Prop::Owner) else { return };
    let s = st();
    if !s.houses[..s.nh].contains(&owner) {
        return;
    }
    let dead = get(Techno(r.subject), Prop::Health).map_or(true, |hp| hp <= 0);
    let plan = s.plans.iter().flatten().find(|q| q.passenger == p && q.until > r.frame).copied();
    s.landings += 1;
    if dead {
        s.survivors += 1;
    }
    let (command, target) = match plan {
        Some(q) => (q.command, q.target),
        // A survivor stands and fights where it landed; an unload without
        // a plan is the unloading operation's.
        None if dead => (Command::Guard, NO_HANDLE),
        None => (Command::Stop, -1),
    };
    let Some(k) = s.landed.iter().position(|l| l.is_none()) else { return };
    s.landed[k] = Some(Landed { passenger: p, house: owner, at: r.frame, ordered: 0, command, target, survivor: dead });
    if plan.is_some() {
        forget(p);
        st().planned += 1;
    }
    step(k, r.frame);
}

/// `HouseTransferred` on a rider type: `house` the old house, `value` 1
/// for mind control.
pub fn on_mc(r: &EventRecord) {
    let s = st();
    let owner = get(Techno(r.subject), Prop::Owner).unwrap_or(0);
    let ours = s.houses[..s.nh].contains(&owner);
    if ours && r.value == 1 {
        if !s.mc.contains(&r.subject) {
            if let Some(k) = s.mc.iter().position(|&h| h == 0 || get(Techno(h), Prop::Health).map_or(true, |hp| hp <= 0)) {
                s.mc[k] = r.subject;
                s.mc_seen += 1;
            }
        }
    } else if let Some(k) = s.mc.iter().position(|&h| h == r.subject) {
        s.mc[k] = 0;
    }
}

/// Every frame (lib.rs): passengers not on the map yet get their order
/// once they are; landed ones put on Hunt get theirs again.
pub fn frame(frame: i32) {
    let s = st();
    if s.landed.iter().all(|l| l.is_none()) {
        return;
    }
    for k in 0..MAX_LANDED {
        if st().landed[k].is_some() {
            step(k, frame);
        }
    }
}

fn step(k: usize, frame: i32) {
    let s = st();
    let Some(mut l) = s.landed[k] else { return };
    if frame - l.at > WATCH {
        s.landed[k] = None;
        return;
    }
    charge(COST_GET * 3);
    let alive = get(Techno(l.passenger), Prop::Health).is_ok_and(|hp| hp > 0);
    if !alive {
        s.landed[k] = None;
        return;
    }
    if l.ordered == 0 {
        if get(Techno(l.passenger), Prop::OnMap).unwrap_or(0) == 0 {
            s.offmap_waits += 1;
            s.landed[k] = Some(l);
            return;
        }
        if l.target == -1 {
            // No order of ours: only the Hunt watch.
            l.ordered = frame;
        } else {
            let ok = order(&l, frame);
            if !crate::commit::accepted(&mut l.ordered, frame, ok) { return; }
            let delay = frame - l.at;
            s.delay_max = s.delay_max.max(delay);
            s.delay_sum += delay;
            s.orders += 1;
        }
        if s.logged < 24 {
            s.logged += 1;
            Line::new()
                .text("SC crewev land f=")
                .num(i64::from(frame))
                .kv("p", l.passenger)
                .kv("exit_f", i64::from(l.at))
                .kv("survivor", i64::from(l.survivor))
                .kv("cmd", if l.target == -1 { -1 } else { l.command as i64 })
                .kv("mission", get(Techno(l.passenger), Prop::Mission).unwrap_or(-1))
                .log();
        }
        s.landed[k] = Some(l);
        return;
    }
    if get(Techno(l.passenger), Prop::Mission).unwrap_or(-1) == Mission::Hunt as i64 {
        if l.target == -1 {
            l.command = Command::Guard;
            l.target = NO_HANDLE;
        }
        if !order(&l, frame) { return; }
        s.hunts += 1;
        Line::new().text("SC crewev hunt f=").num(i64::from(frame)).kv("p", l.passenger).kv("landed_f", i64::from(l.at)).log();
    }
    s.landed[k] = Some(l);
}

fn order(l: &Landed, _frame: i32) -> bool {
    charge(COST_ORDER);
    meter().orders += 1;
    let units = [Techno(l.passenger)];
    crate::commit::send(House(l.house), &Order::new(l.command, l.target, 0, &units)).is_ok()
}

pub fn status(frame: i32) {
    if cfg!(feature = "play") {
        return;
    }
    let s = st();
    if s.landings == 0 && s.mc_seen == 0 {
        return;
    }
    Line::new()
        .text("SC crewev f=")
        .num(i64::from(frame))
        .kv("landings", i64::from(s.landings))
        .kv("survivors", i64::from(s.survivors))
        .kv("planned", i64::from(s.planned))
        .kv("orders", i64::from(s.orders))
        .kv("delay_max", i64::from(s.delay_max))
        .kv("delay_sum", i64::from(s.delay_sum))
        .kv("offmap_waits", i64::from(s.offmap_waits))
        .kv("hunts", i64::from(s.hunts))
        .kv("mc", i64::from(s.mc_seen))
        .log();
}
