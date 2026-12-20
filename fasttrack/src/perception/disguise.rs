//! Mirages use only movement and stationary shots. They never enter
//! the legacy detector/force-cell table described below.
//!
//! D lane item 8 (FASTTRACK §4a (2); user 12-19 via the vera20k sync,
//! item 4): disguised enemies are seen the way a player sees them, with a
//! delay: not at once, and not never.
//!
//! The full-map view would see through every disguise. `DisguiseType`
//! tells whether an object is disguised now (vera20k `ext_modules/props`:
//! 0 undisguised, a type for a spy, `Unsupported` for a Mirage shown as a
//! tree). A disguised enemy stays out of the view (`hidden`) until
//! something gave it away and the noticing delay passed. Delays follow the
//! vera20k scheme (player rules, inbox.md item 8), each stretched by a
//! fixed 0-50 % per unit (`jitter`):
//! - it fired at us (a `Fire` event of its type whose target is ours) —
//!   `DELAY_FIRE` after the shot;
//! - it stood still, disguised, near our base — `DELAY_STILL` after it
//!   stopped there;
//! - one of our disguise detectors (`DetectDisguise=yes`: dogs, Psi
//!   Commandos, Yuri, the psychic sensor...) has it in range —
//!   `DELAY_DETECT`.
//! Once seen through it stays known while it stays near our base or keeps
//! firing, and `KNOWN_FRAMES` after. A known enemy still disguised is
//! attacked the way a player does it: `ForceAttackCell` on its cell
//! (`exec.rs` turns an `Attack` on it into that, `force_cell`).

use vera20k_sdk::prelude::*;
use vera20k_sdk::{Rules, Status, get, name_of};

use super::WorldView;
use crate::exec::{COST_GET, COST_STEP, charge};
use crate::engage_log::Choice;
use crate::util::{Line, dist2};

const DELAY_FIRE: i32 = 45;
const DELAY_STILL: i32 = 120;
const DELAY_DETECT: i32 = 30;
/// Fixed per-unit stretch of a delay, 0..=`JITTER_PCT` %.
const JITTER_PCT: i64 = 50;
const KNOWN_FRAMES: i32 = 450;
/// "Near our base": the home zone plus this.
const NEAR_MARGIN: i64 = 12;
/// Detector reach without `DetectDisguiseRange=` (cells).
const DETECT_CELLS: i64 = 4;
const TRACKED: usize = 32;
const FIRES: usize = 16;
pub const KEY_FIRE: i32 = 81;
const LOG_MOST: i32 = 40;

// ------------------------------------------------------------- Types

const F_READ: u8 = 1;
const F_DISGUISER: u8 = 2;
const F_DETECTOR: u8 = 4;
const TYPES: usize = 128;

#[derive(Clone, Copy)]
struct TypeFlags {
    ty: i64,
    flags: u8,
    range: u8,
}

static mut TYPE_FLAGS: [TypeFlags; TYPES] = [TypeFlags { ty: 0, flags: 0, range: 0 }; TYPES];

fn yes(name: &str, key: &str) -> bool {
    let mut b = [0u8; 16];
    Rules::get(name, key, &mut b).ok().and_then(|t| crate::logic::ini_bool(t.split(';').next().unwrap_or(""))) == Some(true)
}

fn flags(ty: i64) -> TypeFlags {
    // SAFETY: single-threaded module; no reference is kept.
    let table = unsafe { &mut *(&raw mut TYPE_FLAGS) };
    let mut at = (ty as u64 as usize).wrapping_mul(31) % TYPES;
    for _ in 0..TYPES {
        let t = table[at];
        if t.ty == ty {
            return t;
        }
        if t.ty == 0 {
            let mut nb = [0u8; 32];
            let name = name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut nb).unwrap_or("");
            charge(4 * COST_GET);
            let mut f = F_READ;
            if yes(name, "CanDisguise") || yes(name, "DisguiseWhenStill") {
                f |= F_DISGUISER;
            }
            let mut range = 0;
            if yes(name, "DetectDisguise") {
                f |= F_DETECTOR;
                let mut b = [0u8; 16];
                range = Rules::get(name, "DetectDisguiseRange", &mut b)
                    .ok()
                    .and_then(|v| crate::params::parse_int(v.split(';').next().unwrap_or("")))
                    .map_or(DETECT_CELLS as i32, |r| r.max(DETECT_CELLS as i32))
                    .clamp(1, 60) as u8;
            }
            table[at] = TypeFlags { ty, flags: f, range };
            return table[at];
        }
        at = (at + 1) % TYPES;
    }
    TypeFlags { ty, flags: F_READ, range: 0 }
}

// ------------------------------------------------------------- State

#[derive(Clone, Copy)]
struct Tracked {
    handle: i64,
    cell: i64,
    /// When it is known (0: not yet given away), and until when.
    known_at: i32,
    known_until: i32,
    seen: i32,
    /// Since when it stands still, disguised, near our base (0: not).
    still_since: i32,
    /// Disguised at the last sense.
    masked: bool,
}

const TRACKED_EMPTY: Tracked = Tracked { handle: 0, cell: 0, known_at: 0, known_until: 0, seen: 0, still_since: 0, masked: false };

/// `d` stretched by the unit's fixed jitter (0..=50 %).
fn jitter(h: i64, d: i32) -> i32 {
    let j = ((h as u64).wrapping_mul(2654435761) >> 7) as i64 % (JITTER_PCT + 1);
    (i64::from(d) * (100 + j) / 100) as i32
}

struct Viewer {
    house: i64,
    tracked: [Tracked; TRACKED],
    detectors_frame: i32,
    detectors: [(i64, i64); 24],
    detectors_n: usize,
    // Stats: hidden at the last sense, given away (by cause), targets.
    hidden_now: i32,
    hidden_frames: i64,
    events: [i32; 4],
    known: i32,
    /// Attack orders sent as ForceAttackCell (`force_cell`).
    forced: i32,
    logged: i32,
    /// cap4: our seat (D1 log), raw exposure lines written.
    house_seat: usize,
    raw_logged: i32,
}

const VIEWER_EMPTY: Viewer = Viewer {
    house: 0,
    tracked: [TRACKED_EMPTY; TRACKED],
    detectors_frame: -1,
    detectors: [(0, 0); 24],
    detectors_n: 0,
    hidden_now: 0,
    hidden_frames: 0,
    events: [0; 4],
    known: 0,
    forced: 0,
    logged: 0,
    house_seat: 0,
    raw_logged: 0,
};

static mut VIEWERS: [Viewer; 8] = [VIEWER_EMPTY; 8];
/// Recent `Fire` events of disguisers (shooter, target, frame), a ring.
static mut FIRED: [(i64, i64, i32); FIRES] = [(0, 0, 0); FIRES];
static mut FIRED_AT: usize = 0;
static mut BOUND: bool = false;

fn viewer(house: i64) -> &'static mut Viewer {
    // SAFETY: single-threaded module; no reference is kept across calls.
    let vs = unsafe { &mut *(&raw mut VIEWERS) };
    let k = vs.iter().position(|v| v.house == house).or_else(|| vs.iter().position(|v| v.house == 0)).unwrap_or(0);
    vs[k].house = house;
    &mut vs[k]
}

/// Scenario start: the `Fire` trigger on the disguiser types.
pub fn start() {
    // SAFETY: single-threaded module.
    if unsafe { BOUND } {
        return;
    }
    unsafe { BOUND = true };
    unsafe {
        MIRAGE = TypeRef::techno_type("MGTK").map_or(-1, |t| t.0);
        RATE = super::mirage::fps(get(Global, Prop::GameSpeed).unwrap_or(0), crate::params::p().mirage_fps);
    }
    for name in ["MGTK", "SPY"] {
        if let Ok(t) = TypeRef::techno_type(name) {
            let _ = Trigger::on(Event::FIRE).bind(t).enqueue(KEY_FIRE).done();
        }
    }
}

pub fn on_fire(r: &EventRecord) {
    charge(2 * COST_GET);
    if get(Techno(r.subject), Prop::Type).ok() == Some(unsafe { MIRAGE }) {
        let now = r.frame as i32;
        let t = watch(r.subject, now);
        if get(Techno(r.subject), Prop::Moving).unwrap_or(0) == 0 {
            t.clock.shot(now, unsafe { RATE });
            trace(*t, now, "shot");
        }
        return;
    }
    // SAFETY: single-threaded event delivery.
    unsafe {
        let at = FIRED_AT;
        (*(&raw mut FIRED))[at] = (r.subject, r.other, r.frame as i32);
        FIRED_AT = (at + 1) % FIRES;
    }
}

/// The first shot of `h` at one of `me`'s objects since `since` (a target
/// gone since counts).
fn fired_since(h: i64, me: i64, since: i32) -> Option<i32> {
    // SAFETY: single-threaded module.
    let ring = unsafe { &*(&raw const FIRED) };
    ring.iter()
        .filter(|f| f.0 == h && f.2 >= since)
        .filter(|f| {
            charge(COST_GET);
            get(Techno(f.1), Prop::Owner).map_or(true, |o| o == me)
        })
        .map(|f| f.2)
        .min()
}

/// The cell to force-fire at instead of attacking `target`: a known enemy
/// still disguised at the last sense (`exec.rs`).
pub fn force_cell(me: i64, target: i64) -> Option<i64> {
    // SAFETY: single-threaded module; no reference is kept.
    let vs = unsafe { &mut *(&raw mut VIEWERS) };
    let v = vs.iter_mut().find(|v| v.house == me)?;
    let cell = v.tracked.iter().find(|t| t.handle == target && t.masked && t.known_at != 0).map(|t| t.cell)?;
    v.forced += 1;
    Some(cell)
}

/// Whether the disguise of `h` holds now (see module docs).
fn disguised(h: i64) -> bool {
    charge(COST_GET);
    match get(Techno(h), Prop::DisguiseType) {
        Ok(t) => t != 0,
        Err(Status::Unsupported) => true,
        Err(_) => false,
    }
}

/// Our detectors' cells and reach (read once per sense).
fn detectors(v: &mut Viewer, world: &WorldView) {
    if v.detectors_frame == world.frame {
        return;
    }
    v.detectors_frame = world.frame;
    v.detectors_n = 0;
    let units = world.own_units().iter().map(|u| (u.ty, u.cell));
    let blds = world.own_bld[..world.own_bld_len].iter().map(|b| (b.ty, b.cell));
    for (ty, cell) in units.chain(blds) {
        let f = flags(ty);
        if f.flags & F_DETECTOR != 0 && v.detectors_n < v.detectors.len() {
            v.detectors[v.detectors_n] = (cell, i64::from(f.range));
            v.detectors_n += 1;
        }
    }
    charge(COST_STEP * 4 * (world.own_len + world.own_bld_len) as i64);
}

/// Perception, per enemy unit: whether to leave it out of the view now.
/// Our own objects must be read already (the detectors).
#[inline(always)]
pub fn hidden(world: &WorldView, h: i64, ty: i64, cell: i64, frame: i32, moving: bool) -> bool {
    if is_mirage(ty) {
        let t = watch(h, frame);
        observe(t, frame, moving);
        let hidden = !t.clock.exposed(frame);
        if !cfg!(feature = "play") && frame <= 1500 {
            trace(*t, frame, "sense");
        }
        if hidden {
            viewer(world.me).hidden_now += 1;
        }
        return hidden;
    }
    // Avoid setting up disguise tracking for a known ordinary type.
    let at = (ty as usize).wrapping_mul(31) % TYPES;
    // SAFETY: single-threaded module. Copy before any cache mutation.
    let t = unsafe { TYPE_FLAGS[at] };
    if t.ty == ty && t.flags & F_DISGUISER == 0 {
        return false;
    }
    check_hidden(world, h, ty, cell, frame)
}

fn check_hidden(world: &WorldView, h: i64, ty: i64, cell: i64, frame: i32) -> bool {
    if flags(ty).flags & F_DISGUISER == 0 {
        return false;
    }
    let v = viewer(world.me);
    let k = match v.tracked.iter().position(|t| t.handle == h) {
        Some(k) => k,
        None => {
            // A free slot, else the one seen longest ago.
            let k = v.tracked.iter().enumerate().min_by_key(|(_, t)| if t.handle == 0 { i32::MIN } else { t.seen }).map_or(0, |(k, _)| k);
            v.tracked[k] = Tracked { handle: h, cell, ..TRACKED_EMPTY };
            k
        }
    };
    let prev = v.tracked[k];
    let near = world.home != 0 && {
        let r = world.home_radius + NEAR_MARGIN;
        dist2(cell, world.home) <= r * r
    };
    let masked = disguised(h);
    if masked && !prev.masked {
        raw_line(v, h, ty, frame);
    }
    // Still, disguised, near our base: since when.
    let still_since = if masked && near && prev.seen > 0 && prev.cell == cell {
        if prev.still_since > 0 { prev.still_since } else { prev.seen }
    } else {
        0
    };
    // What gave it away since the last sense, and when it counts.
    let mut cause = None;
    if let Some(f) = fired_since(h, world.me, prev.seen.max(1)) {
        cause = Some((0, f + jitter(h, DELAY_FIRE)));
    }
    if cause.is_none() && still_since > 0 {
        cause = Some((1, still_since + jitter(h, DELAY_STILL)));
    }
    if cause.is_none() && masked {
        detectors(v, world);
        if v.detectors[..v.detectors_n].iter().any(|&(c, r)| dist2(c, cell) <= r * r) {
            cause = Some((2, frame + jitter(h, DELAY_DETECT)));
        }
    }
    // A known one near our base stays known.
    if cause.is_none() && near && prev.known_at != 0 && frame <= prev.known_until {
        cause = Some((3, prev.known_at));
    }
    let t = &mut v.tracked[k];
    t.cell = cell;
    t.seen = frame;
    t.still_since = still_since;
    t.masked = masked;
    if let Some((why, at)) = cause {
        let fresh = t.known_at == 0 || frame > t.known_until;
        if fresh {
            t.known_at = at;
            v.events[why] += 1;
        }
        t.known_until = t.known_until.max(at.max(frame) + KNOWN_FRAMES);
        if fresh {
            reveal_cands(v.house_seat, world, h, ty, cell, frame, why, at, still_since, masked, v.hidden_now);
        }
        if fresh && v.logged < LOG_MOST {
            v.logged += 1;
            let mut nb = [0u8; 32];
            Line::new()
                .text("SC disg f=")
                .num(i64::from(frame))
                .text(" ")
                .text(name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut nb).unwrap_or("?"))
                .kv("h", h)
                .text(" ev=")
                .text(["fire", "still", "detect", "near"][why])
                .kv("masked", i64::from(masked))
                .kv("known_at", i64::from(at))
                .log();
        }
    }
    let t = v.tracked[k];
    let known = t.known_at != 0 && frame >= t.known_at && frame <= t.known_until;
    let hide = masked && !known;
    if hide {
        v.hidden_now += 1;
    } else if masked {
        v.known += 1;
    }
    hide
}

/// Perception, before its enemy pass: this sense's counts start over.
pub fn begin(house: i64, frame_step: i32) {
    let v = viewer(house);
    v.house_seat = crate::seat_of_house(house);
    v.hidden_frames += i64::from(v.hidden_now) * i64::from(frame_step);
    v.hidden_now = 0;
}

/// The status line.
pub fn status(house: i64, s: usize, frame: i32) {
    let v = viewer(house);
    if v.events == [0; 4] && v.hidden_frames == 0 && v.hidden_now == 0 {
        return;
    }
    Line::new()
        .text("SC disg f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("hidden", i64::from(v.hidden_now))
        .kv("hidden_fr", v.hidden_frames)
        .kv("known_reads", i64::from(v.known))
        .kv("ev_fire", i64::from(v.events[0]))
        .kv("ev_still", i64::from(v.events[1]))
        .kv("ev_detect", i64::from(v.events[2]))
        .kv("forced", i64::from(v.forced))
        .log();
}

// ------------------------------------------------------- cap4 item 3

/// What the engine shows a module of a disguiser (logged once per unit,
/// first `RAW_MOST`): its real type (`Type`, the full-map view sees
/// through the disguise) and `DisguiseType`: 0 undisguised, a type (a
/// spy), or `Unsupported` (a Mirage as a tree: no name kind for terrain).
const RAW_MOST: i32 = 12;

fn raw_line(v: &mut Viewer, h: i64, ty: i64, frame: i32) {
    if cfg!(feature = "play") || v.raw_logged >= RAW_MOST {
        return;
    }
    v.raw_logged += 1;
    charge(COST_GET);
    let mut nb = [0u8; 32];
    let mut db = [0u8; 32];
    let mut l = Line::new();
    l.text("SC disg raw f=").num(i64::from(frame)).kv("h", h).text(" type=").text(name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut nb).unwrap_or("?")).text(" disguise=");
    match get(Techno(h), Prop::DisguiseType) {
        Ok(0) => l.text("none"),
        Ok(t) => l.text(name_of(NameKind::TechnoType, TypeRef(t).id(), &mut db).unwrap_or("?")),
        Err(Status::Unsupported) => l.text("unsupported"),
        Err(_) => l.text("error"),
    }
    .log();
}

/// The experimental reveal rule (the
/// last "识别幻影坦克" note) beside ours: after it fired, standing within
/// any of our objects' weapon reach + 2 for `VERA_FIRE_STILL` frames;
/// standing within `VERA_BLD_CELLS` of a building of ours for
/// `VERA_BLD_STILL` frames; both stretched by the same jitter.
const VERA_FIRE_STILL: i32 = 45;
const VERA_BLD_STILL: i32 = 120;
const VERA_BLD_CELLS: i64 = 12;

/// cap4 item 3 (the delays are the model's): when something
/// gives a disguised enemy away, the reveal as D1 candidates: at once,
/// the rule's delay (`sel`), the vera20k trial rule's delay, never. n the
/// disguised enemies hidden now, val its cost, bud frames since its last
/// shot at us (-1 none), pri the cause (0 fire, 1 still, 2 detector, 3
/// near and known), eta the delay, def the distance to our nearest
/// building, en how far it stands inside (+) or outside (-) our nearest
/// object's weapon reach + 2. Text line `SC disg cand`.
#[allow(clippy::too_many_arguments)]
fn reveal_cands(s: usize, world: &WorldView, h: i64, ty: i64, cell: i64, frame: i32, why: usize, at: i32, still_since: i32, masked: bool, hidden: i32) {
    if cfg!(feature = "play") || !crate::breaker::admit(130_000) {
        return;
    }
    use crate::botlog::{Act, Fam, Reject};
    let bld_d = world.own_bld[..world.own_bld_len].iter().map(|b| crate::util::dist(b.cell, cell)).min().unwrap_or(-1);
    // Inside our reach + 2: the best margin over our armed objects.
    let mut margin = i64::MIN;
    for u in world.own_units() {
        if u.hits == 0 || u.carried {
            continue;
        }
        let r = i64::from(crate::squad::target::stats(u.ty).range10) / 10 + 2;
        margin = margin.max(r - crate::util::dist(u.cell, cell));
    }
    for b in &world.own_bld[..world.own_bld_len] {
        if !b.defense {
            continue;
        }
        let r = i64::from(crate::squad::target::stats(b.ty).range10) / 10 + 2;
        margin = margin.max(r - crate::util::dist(b.cell, cell));
    }
    charge(COST_STEP * 6 * (world.own_len + world.own_bld_len) as i64);
    let fired = fired_since(h, world.me, frame - 900).map_or(-1, |f| i64::from(frame - f));
    let still = if still_since > 0 { frame - still_since } else { 0 };
    // The trial rule's moment (still frames counted from now when not yet).
    let vera = if fired >= 0 && margin >= 0 {
        Some(jitter(h, VERA_FIRE_STILL) - still)
    } else if bld_d >= 0 && bld_d <= VERA_BLD_CELLS {
        Some(jitter(h, VERA_BLD_STILL) - still)
    } else {
        None
    };
    let rule = i64::from((at - frame).max(0));
    let value = i64::from(crate::util::type_info(ty).cost);
    let mut c = [Choice::new(Fam::Disguise, Act::Go); 4];
    let etas = [0i64, rule, vera.map_or(-1, |d| i64::from(d.max(0))), -1];
    for (i, x) in c.iter_mut().enumerate() {
        x.act = if i == 3 { Act::Hold } else { Act::Go };
        x.eta = etas[i];
        x.net = if etas[i] >= 0 { -etas[i] } else { -100_000 };
        x.n = i64::from(hidden);
        x.val = value;
        x.bud = fired;
        x.pri = why as i64;
        x.def = bld_d;
        x.en = if margin == i64::MIN { -999 } else { margin };
        x.sel = i == 1;
        x.rej = if i == 2 && vera.is_none() { Reject::Prereq } else { Reject::Timing };
    }
    crate::engage_log::choice(s, frame, cell, rule, &c);
    Line::new()
        .text("SC disg cand f=")
        .num(i64::from(frame))
        .kv("h", h)
        .kv("why", why as i64)
        .kv("masked", i64::from(masked))
        .kv("rule", rule)
        .kv("vera", vera.map_or(-1, |d| i64::from(d.max(0))))
        .kv("fired", fired)
        .kv("still", i64::from(still))
        .kv("bld_d", bld_d)
        .kv("reach_m", if margin == i64::MIN { -999 } else { margin })
        .log();
}

// Shared full-map observations. Fire is delivered once per module, even
// when several seats read the same shooter on different frames.
#[derive(Clone, Copy)]
struct Watch {
    handle: i64,
    seen: i32,
    moving: bool,
    clock: super::mirage::Exposure,
}

const EMPTY: Watch = Watch { handle: 0, seen: 0, moving: false, clock: super::mirage::Exposure::EMPTY };
static mut MIRAGE: i64 = -1;
static mut RATE: i32 = 60;
static mut WATCH: [Watch; super::MAX_EN] = [EMPTY; super::MAX_EN];
static mut COUNT: usize = 0;
static mut TRACES: usize = 0;

pub fn is_mirage(ty: i64) -> bool {
    ty == unsafe { MIRAGE }
}

fn watch(handle: i64, frame: i32) -> &'static mut Watch {
    // SAFETY: single threaded; no borrow survives another lookup.
    unsafe {
        let all = &mut *(&raw mut WATCH);
        let n = COUNT;
        let k = all[..n].iter().position(|t| t.handle == handle).unwrap_or_else(|| {
            let k = if n < all.len() {
                COUNT += 1;
                n
            } else {
                all.iter().enumerate().min_by_key(|(_, t)| t.seen).unwrap().0
            };
            all[k] = Watch { handle, ..EMPTY };
            k
        });
        all[k].seen = frame;
        &mut all[k]
    }
}

fn trace(t: Watch, frame: i32, event: &str) {
    if !cfg!(feature = "play") && unsafe { TRACES < 256 } {
        unsafe { TRACES += 1 };
        Line::new().text("SC mirage ").text(event).kv("f", frame.into()).kv("h", t.handle)
            .kv("fps", unsafe { RATE }.into()).kv("move", t.clock.movement.into())
            .kv("fire", t.clock.fire.into()).kv("open", t.clock.exposed(frame).into()).log();
    }
}

fn observe(t: &mut Watch, frame: i32, moving: bool) {
    if moving || t.moving {
        t.clock.moved(frame, unsafe { RATE });
    }
    if moving != t.moving {
        t.moving = moving;
        trace(*t, frame, if moving { "move" } else { "stop" });
    }
}

/// Observe stops between world snapshots. Bound host calls for mass armies.
pub fn tick(frame: i32) {
    // SAFETY: single-threaded callback; no references escape.
    unsafe {
        if frame <= 1 || frame % 30 == 0 {
            charge(COST_GET);
            RATE = super::mirage::fps(get(Global, Prop::GameSpeed).unwrap_or(0), crate::params::p().mirage_fps);
        }
        let n = COUNT;
        let all = &mut *(&raw mut WATCH);
        for i in 0..n.min(16) {
            let t = &mut all[(frame as usize * 16 + i) % n];
            if frame - t.seen <= 60 {
                charge(COST_GET);
                if let Ok(moving) = get(Techno(t.handle), Prop::Moving) {
                    observe(t, frame, moving != 0);
                }
            }
        }
    }
}

/// Final guard for all attack lanes, including stale world snapshots.
pub fn blocked(handle: i64, frame: i32) -> bool {
    deadline(handle).is_some_and(|end| frame >= end || crate::params::p().mirage_attack == 0)
}

pub fn deadline(handle: i64) -> Option<i32> {
    // SAFETY: transient shared lookup outside watch updates.
    let tracks = unsafe { &(&*(&raw const WATCH))[..COUNT] };
    tracks.iter().find(|t| t.handle == handle)
        .map(|t| t.clock.movement.max(t.clock.fire))
}
