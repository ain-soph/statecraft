//! ft/cap2 item 3 (J-11, user 12-19): spending priority. A yard that
//! superweapons or aircraft cannot destroy is only repaired
//! (`base::evade`); when the money will not pay for that repair, the other
//! spending stops first.
//!
//! Capability only (inbox 19): the defaults below are plain and logged,
//! the choice of when and what to pause belongs to the model.
//! - Hold: the yard is being repaired (`evade::repairing_yard`) and the
//!   money is under what the rest of the repair costs (yard `Cost=` x
//!   `RepairPercent=` x missing health).
//! - While held: every factory build in progress (not finished) is put on
//!   hold (`SuspendProduction`, in `PAUSE_ORDER`), and production starts
//!   nothing new (`holding`).
//! - Release: the yard is whole or gone, or `HOLD_MOST` frames passed.
//!   Then the paused builds resume (`QueueProduction` resumes a suspended
//!   build), one kind a think in `RESUME_ORDER`.
//! - `SC spend` lines: hold / pause / release / resume events, and a status
//!   line (holds, pauses, resumes, frames held, last reserve and money).

use super::*;

/// What is paused first (all of them are, in this order).
const PAUSE_ORDER: [u8; KINDS] = [K_AIRCRAFT, K_NAVAL, K_VEHICLE, K_INFANTRY, K_DEFENSE, K_BUILDING];
/// What resumes first, one kind per think.
const RESUME_ORDER: [u8; KINDS] = [K_BUILDING, K_DEFENSE, K_VEHICLE, K_INFANTRY, K_NAVAL, K_AIRCRAFT];
/// The longest hold (frames): two minutes.
const HOLD_MOST: i32 = 1800;

#[derive(Clone, Copy)]
struct Hold {
    on: bool,
    since: i32,
    yard: i64,
    /// Per kind: the type put on hold (0: none / resumed).
    paused: [i64; KINDS],
    reserve: i64,
    money: i64,
    holds: i32,
    pauses: i32,
    resumes: i32,
    held_frames: i64,
    logs: i32,
}

const HOLD_EMPTY: Hold = Hold { on: false, since: 0, yard: 0, paused: [0; KINDS], reserve: 0, money: 0, holds: 0, pauses: 0, resumes: 0, held_frames: 0, logs: 0 };
const SEATS: usize = 8;
const LOG_MOST: i32 = 60;
static mut HOLDS: [Hold; SEATS] = [HOLD_EMPTY; SEATS];

fn hold(s: usize) -> &'static mut Hold {
    // SAFETY: single-threaded module; one call at a time.
    unsafe { &mut (*(&raw mut HOLDS))[s.min(SEATS - 1)] }
}

/// `RepairPercent=` of [General], percent (default 20).
fn repair_pct() -> i64 {
    // SAFETY: single-threaded module.
    let memo = unsafe { &mut *(&raw mut REPAIR_PCT) };
    if *memo == 0 {
        let mut b = [0u8; 32];
        charge(COST_GET);
        let v = vera20k_sdk::Rules::get("General", "RepairPercent", &mut b)
            .ok()
            .and_then(|t| t.split(';').next().unwrap_or("").trim().trim_end_matches('%').parse::<f64>().ok())
            .unwrap_or(0.2);
        let pct = if v <= 1.0 { v * 100.0 } else { v };
        *memo = (pct as i64).max(1);
    }
    *memo
}
static mut REPAIR_PCT: i64 = 0;

/// Whether seat `s` holds its spending now (production starts nothing).
pub fn holding(s: usize) -> bool {
    hold(s).on
}

fn line(s: usize, what: &str, frame: i32) -> Option<Line> {
    let h = hold(s);
    if cfg!(feature = "play") || h.logs >= LOG_MOST {
        return None;
    }
    h.logs += 1;
    let mut l = Line::new();
    l.text("SC spend ").text(what).text(" f=").num(i64::from(frame)).kv("seat", s as i64);
    Some(l)
}

/// Once per production think, after the factories are read: hold, pause,
/// release, resume.
pub fn step(prod: &Prod, me: House, s: usize, frame: i32) {
    let yard = crate::base::evade::repairing_yard(s);
    let (pct, cost) = if yard != 0 {
        charge(COST_GET * 2);
        let pct = get(Techno(yard), Prop::HealthPercent).unwrap_or(0);
        let ty = get(Techno(yard), Prop::Type).unwrap_or(0);
        (pct, i64::from(type_info(ty).cost))
    } else {
        (0, 0)
    };
    let alive = yard != 0 && pct > 0;
    let reserve = if alive && pct < 100 { cost * repair_pct() / 100 * (100 - pct) / 100 } else { 0 };
    let h = hold(s);
    h.reserve = reserve;
    h.money = prod.money;
    if !h.on {
        if reserve > 0 && prod.money < reserve {
            h.on = true;
            h.since = frame;
            h.yard = yard;
            h.holds += 1;
            if let Some(mut l) = line(s, "hold", frame) {
                l.kv("yard", yard).kv("hp", pct).kv("money", prod.money).kv("reserve", reserve).log();
            }
        }
    } else {
        let why = if !alive || h.yard != yard {
            Some("yard_gone")
        } else if pct >= 100 {
            Some("repaired")
        } else if frame - h.since >= HOLD_MOST {
            Some("timeout")
        } else {
            None
        };
        if let Some(why) = why {
            h.on = false;
            h.held_frames += i64::from(frame - h.since);
            if let Some(mut l) = line(s, "release", frame) {
                l.text(" why=").text(why).kv("held", i64::from(frame - h.since)).kv("money", prod.money).log();
            }
        }
    }
    let h = hold(s);
    if h.on {
        for k in PAUSE_ORDER {
            let ki = k as usize;
            let ty = prod.fq[ki][0];
            if ty == 0 || prod.fq[ki][2] != 0 || h.paused[ki] == ty {
                continue;
            }
            charge(COST_ORDER);
            crate::exec::meter().orders += 1;
            if crate::commit::send(me, &Order::new(Command::SuspendProduction, 0, ty, &[])).is_ok() {
                h.paused[ki] = ty;
                h.pauses += 1;
                if let Some(mut l) = line(s, "pause", frame) {
                    l.kv("kind", i64::from(k)).kv("type", ty).kv("progress", prod.fq[ki][1]).log();
                }
            }
        }
        return;
    }
    // Released: one paused kind a think, in RESUME_ORDER.
    for k in RESUME_ORDER {
        let ki = k as usize;
        let ty = hold(s).paused[ki];
        if ty == 0 {
            continue;
        }
        charge(COST_ORDER);
        crate::exec::meter().orders += 1;
        if crate::commit::send(me, &Order::queue_production(TypeRef(ty))).is_ok() {
            hold(s).paused[ki] = 0;
            hold(s).resumes += 1;
            if let Some(mut l) = line(s, "resume", frame) {
                l.kv("kind", i64::from(k)).kv("type", ty).log();
            }
        }
        break;
    }
}

/// Status line (every 900 frames, log builds).
pub fn status(s: usize, frame: i32) {
    if cfg!(feature = "play") {
        return;
    }
    let h = hold(s);
    Line::new()
        .text("SC spend f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("on", i64::from(h.on))
        .kv("holds", i64::from(h.holds))
        .kv("pauses", i64::from(h.pauses))
        .kv("resumes", i64::from(h.resumes))
        .kv("held_frames", h.held_frames)
        .kv("reserve", h.reserve)
        .kv("money", h.money)
        .log();
}

pub(super) fn paused(s: usize, kind: usize, ty: i64) -> bool {
    ty != 0 && hold(s).paused[kind] == ty
}

// A stale resume would submit a new order for the former head.
pub(super) fn revalidate(s: usize, kind: usize, ty: i64) {
    let h = hold(s);
    if h.paused[kind] != ty {
        h.paused[kind] = 0;
    }
}
