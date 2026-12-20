//! S0 reservations are empirical, including the pending tactics flush.
const EXIT: i32 = 20_000;
const MARGIN: i32 = 10_000;

/// Optional scenario-start work. Keep a full frame in reserve for the
/// last cold rules lookup and return. Missing types still load on demand.
pub fn warm_air_rules(mut left: impl FnMut() -> i32, mut load: impl FnMut(&str)) {
    for name in ["ZEP", "DISK", "ORCA", "BEAG", "JUMPJET", "HORNET", "ASW"] {
        if left() <= 500_000 {
            break;
        }
        load(name);
    }
}

/// First-pass defenders use the combat stats cache, distinct from the
/// yard forecast. Recheck remaining startup budget before each type.
pub fn warm_defenders(mut left: impl FnMut() -> i32, mut load: impl FnMut(&str)) {
    for name in ["AEGIS", "FV", "HTK"] {
        if left() <= 500_000 { break; }
        load(name);
    }
}

// Extra slack for scans inside an admitted lane. In large fights
// work scales with both armies (especially member x target loops).
// Empirical only, kept separate from the mandatory flush reserve.
pub fn pressure(phase: i32, units: usize) -> i32 {
    let limit = match phase {
        2 | 4 | 9 | 24 => 180_000,
        6 => 210_000,
        10 | 25 => 265_000,
        15 => 65_000,
        _ => 0,
    };
    (units.saturating_sub(72).min(90) as i32 * 3_000).min(limit)
}

/// A fresh muster can scan both forces and the entire squad before
/// the first member gets another budget check. A latched one cannot.
pub fn muster_budget(mustered: bool) -> i32 {
    // Allow another 12k for the measured scan before the first recheck.
    if mustered { 75_000 } else { 87_000 }
}

#[test]
fn deferred_muster_reserves_the_forecast_only_until_latched() {
    assert!(!fits(262_165, muster_budget(false), 150_000));
    assert!(fits(262_165, muster_budget(true), 150_000));
    assert!(!fits(266_999, muster_budget(false), 150_000));
    assert!(fits(267_000, muster_budget(false), 150_000));
}

/// Do not evaluate or advance a muster that cannot issue even the
/// first member's order. Members recheck after the forecast itself.
pub fn muster_if_ready(ready: bool, forecast: impl FnOnce() -> i64) -> Option<i64> {
    ready.then(forecast)
}

/// A forecast belongs to one published view and one defensive objective.
/// Only the three light frames after late tactics can consume it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct MusterKey {
    pub view: i32,
    pub since: i32,
    pub goal: i64,
}

impl MusterKey {
    const LAST: i32 = 4;

    pub fn current(self, now: Self, age: i32) -> bool {
        self == now && (2..=Self::LAST).contains(&age)
    }

    /// Only a denied, still-current forecast can reach this retry path.
    pub fn retry(age: i32) -> bool {
        (2..Self::LAST).contains(&age)
    }
}

#[test]
fn muster_resume_rejects_stale_and_replaced_objectives() {
    let k = MusterKey { view: 101, since: 90, goal: 43 };
    for age in 0..=5 {
        assert_eq!(k.current(k, age), matches!(age, 2 | 3 | 4));
    }
    assert!(!k.current(MusterKey { view: 102, ..k }, 2));
    assert!(!k.current(MusterKey { since: 91, ..k }, 2));
    assert!(!k.current(MusterKey { goal: 44, ..k }, 2));
}

#[test]
fn muster_resume_denial_retries_only_within_the_same_window() {
    let k = MusterKey { view: 420, since: 400, goal: 43 };
    for admitted in [2, 3, 4, 5] {
        let mut slot = Some(k);
        let mut consumed = None;
        for age in 2..=4 {
            let Some(job) = slot.take() else { break };
            assert!(job.current(k, age));
            if age >= admitted {
                consumed = Some(age);
            } else if MusterKey::retry(age) {
                slot = Some(job);
            }
        }
        assert!(slot.is_none());
        assert_eq!(consumed, (admitted <= 4).then_some(admitted));
    }
}

fn fits(left: i32, next: i32, pending: i32) -> bool {
    left >= next + pending + EXIT + MARGIN
}

/// One phase-6 denial, valid only until tactics consumes this view.
#[derive(Clone, Copy)]
pub struct AttackRetry {
    pub start: i32,
    pub view: i32,
    pub allocated: bool,
}

impl AttackRetry {
    pub fn current(self, frame: i32, phase: i32, view: i32) -> bool {
        self.view == view && matches!(phase, 7 | 8) && frame - self.start == phase - 6
    }
}

#[test]
fn attack_retry_expires_before_tactics_or_on_new_view() {
    let job = AttackRetry { start: 36, view: 30, allocated: false };
    assert!(job.current(37, 7, 30));
    assert!(job.current(38, 8, 30));
    assert!(!job.current(37, 7, 37));
    assert!(!job.current(39, 9, 30));
    assert!(!job.current(67, 7, 30));
}

pub fn wait_for_page(split: bool, ready: bool) -> bool {
    split && !ready
}

#[cfg(target_arch = "wasm32")]
pub use runtime::*;

#[cfg(target_arch = "wasm32")]
mod runtime {
    // One single-threaded bot instance. No references held across host calls.
    static mut ACTIVE: bool = false;
    static mut PENDING: i32 = 0;
    static mut DENSE: bool = false;
    static mut SLACK: i32 = 0;
    static mut TRIPS: i64 = 0;
    static mut MIN_LEFT: i32 = i32::MAX;
    static mut DIRTY: bool = false;

    pub fn begin(split: bool, phase: i32) {
        unsafe {
            ACTIVE = split;
            DENSE = false;
            SLACK = 0;
            PENDING = if matches!(phase, 10 | 25) { 80_000 } else { 0 };
        }
    }

    pub fn reserve_load(phase: i32, units: usize) {
        unsafe {
            DENSE = units > 72;
            SLACK = super::pressure(phase, units);
        }
    }

    pub fn dense() -> bool {
        unsafe { DENSE }
    }

    pub fn committed() {
        unsafe { PENDING = 0 };
    }

    pub fn active() -> bool {
        unsafe { ACTIVE }
    }

    pub fn admit(next: i32) -> bool {
        check(next, unsafe { PENDING + SLACK })
    }

    /// Reflexes retain the exit and commit reserves, but need not wait
    /// behind the population-dependent slack for background work.
    #[track_caller]
    pub fn urgent(next: i32) -> bool {
        let ok = check(next, unsafe { PENDING });
        if !ok && unsafe { WATCH } {
            unsafe { LOST += 1; }
            let loc = core::panic::Location::caller();
            crate::Line::new().text("SC late miss ").text(loc.file()).kv("line", loc.line().into()).log();
        }
        ok
    }

    static mut WATCH: bool = false;
    static mut DUE: i64 = 0;
    static mut LOST: i64 = 0;
    pub fn monitor(enable: bool) {
        unsafe {
            WATCH = enable;
            if enable { DUE += 1; DIRTY = true; }
        }
    }

    fn check(next: i32, reserve: i32) -> bool {
        // Keep the 350k frame target independent of the hard stop. Large
        // whole-lane estimates already include most of that headroom.
        let floor = (150_000 - (next - 230_000).max(0)).max(0);
        let reserve = if !dense() || unsafe { WATCH } { reserve } else { reserve.max(floor) };
        if !active() || super::fits(vera20k_sdk::budget_left(), next, reserve) {
            return true;
        }
        unsafe {
            TRIPS += 1;
            DIRTY = true;
        }
        false
    }

    pub fn reject_room(loc: &'static core::panic::Location<'static>) {
        static mut COUNTS: [Option<(&core::panic::Location, u32)>; 64] = [None; 64];
        unsafe {
            TRIPS += 1;
            if WATCH { LOST += 1; }
            DIRTY = true;
            for slot in &mut *(&raw mut COUNTS) {
                let (site, count) = slot.get_or_insert((loc, 0));
                if *site == loc {
                    *count += 1;
                    if count.is_power_of_two() {
                        crate::Line::new().text("SC room ").text(loc.file()).kv("line", loc.line().into()).kv("count", (*count).into()).log();
                    }
                    break;
                }
            }
        }
    }

    pub fn finish(frame: i32) {
        if !active() {
            return;
        }
        let left = vera20k_sdk::budget_left();
        unsafe {
            ACTIVE = false;
            if left < MIN_LEFT {
                MIN_LEFT = left;
                DIRTY = true;
            }
            if DIRTY {
                DIRTY = false;
                crate::Line::new()
                    .text("SC scheduler")
                    .kv("f", i64::from(frame))
                    .kv("breaker_trip", TRIPS)
                    .kv("min_budget_left", i64::from(MIN_LEFT))
                    .kv("large_due", DUE).kv("late_miss", LOST)
                    .log();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn air_rules_recheck_room_between_types() {
        let mut room = [600_000, 500_001, 500_000].into_iter();
        let mut loaded = Vec::new();
        warm_air_rules(|| room.next().unwrap(), |name| loaded.push(name.to_owned()));
        assert_eq!(loaded, ["ZEP", "DISK"]);
        warm_air_rules(|| 0, |_| panic!("no startup headroom"));
        let mut count = 0;
        warm_air_rules(|| 5_000_000, |_| count += 1);
        assert_eq!(count, 7);
    }

    #[test]
    fn defenders_stop_before_a_cold_lookup_without_headroom() {
        let mut room = [600_000, 500_001, 500_000].into_iter();
        let mut seen = Vec::new();
        warm_defenders(|| room.next().unwrap(), |name| seen.push(name.to_owned()));
        assert_eq!(seen, ["AEGIS", "FV"]);
    }

    #[test]
    fn pressure_preserves_light_frames_and_caps_large_fights() {
        assert_eq!(pressure(9, 72), 0);
        assert_eq!(pressure(10, 73), 3_000);
        assert_eq!(pressure(24, 200), 180_000);
        assert_eq!(pressure(0, 200), 0);
        assert_eq!(pressure(6, 200), 210_000);
        assert_eq!(pressure(10, 200), 265_000);
        assert_eq!(pressure(15, 200), 65_000);
    }

    #[test]
    fn deferred_muster_does_not_mutate_squad_state() {
        let mut calls = 0;
        let mut forecast = || { calls += 1; 0 };
        assert_eq!(muster_if_ready(false, &mut forecast), None);
        assert_eq!(muster_if_ready(true, &mut forecast), Some(0));
        assert_eq!(calls, 1);
        assert_eq!(muster_if_ready(true, || 91), Some(91));
    }

    #[test]
    fn inclusive_gate_reserves_pending_and_tail() {
        assert!(fits(260_000, 100_000, 130_000));
        assert!(!fits(259_999, 100_000, 130_000));
        assert!(fits(259_999, 100_000, 0));
    }

    #[test]
    fn split_misses_never_run_inline() {
        assert!(wait_for_page(true, false));
        assert!(!wait_for_page(true, true));
        assert!(!wait_for_page(false, false));
    }
}

/// Initial perception has no previous roster for pressure() or phase-29
/// prefetch. Leave half the frame plus room for the next warm page or
/// own-unit finalization. The normal urgent checks still apply.
pub fn initial_slice_room(left: i32) -> bool {
    left >= 250_000 + 40_000
}

#[cfg(test)]
#[test]
fn initial_slice_defers_without_advancing_the_page() {
    let mut pages = Pages::default();
    pages.advance(96);
    let mut seen = 0;
    for left in [289_999, 290_000] {
        if initial_slice_room(left) {
            assert_eq!(pages.after, 96);
            assert!(!pages.done);
            seen += 1;
            pages.advance(0);
        } else {
            assert_eq!(left, 289_999);
        }
    }
    assert_eq!(seen, 1);
    assert!(pages.done);
}

#[derive(Default, Clone, Copy)]
pub struct Pages {
    pub after: i64,
    pub done: bool,
}

impl Pages {
    pub fn advance(&mut self, next: i64) {
        self.after = next;
        self.done = next == 0;
    }
}

pub struct Deadline {
    pub published: i32,
    pub misses: i32,
    pub worst: i32,
}

impl Deadline {
    pub const EMPTY: Self = Self { published: -1, misses: 0, worst: 0 };

    // Always called before retrying a flush, even when the retry stalls.
    pub fn tick(&mut self, frame: i32) -> bool {
        if self.published < 0 { return false; }
        let age = frame - self.published;
        if age > 45 { self.misses += 1; }
        let record = age > self.worst;
        self.worst = self.worst.max(age);
        record
    }
}

pub fn forced_retreat(ratio: i64, rout: i64, committed: bool) -> Option<bool> {
    if ratio < rout { Some(true) } else { committed.then_some(false) }
}

#[cfg(test)]
#[test]
fn resume_264_rows_before_publish() {
    let mut pages = Pages::default();
    let mut sum = 0;
    for frame in 0..9 {
        assert!(!pages.done);
        let end = (pages.after + 32).min(264);
        for h in pages.after..end { sum += h; }
        pages.advance(if end == 264 { 0 } else { end });
        assert_eq!(pages.done, frame == 8);
    }
    assert_eq!(sum, 263 * 132);
}

#[cfg(test)]
#[test]
fn pending_flush_does_not_reset_deadline() {
    let mut d = Deadline::EMPTY;
    assert!(!d.tick(99));
    d.published = 100;
    let mut pending = crate::commit::Cursor::EMPTY;
    for frame in 101..=160 {
        d.tick(frame);
        if !pending.take(frame == 160) { continue; }
        assert_eq!((d.misses, d.worst), (15, 60));
        d.published = frame;
    }
    assert!(!d.tick(161));
    assert_eq!(d.misses, 15);
}

#[cfg(test)]
#[test]
fn rout_and_commit_override_scores_and_exploration() {
    for score in [Some(i64::MIN), Some(i64::MAX), None] {
        for eps in [0, crate::xp_logic::P_ONE] {
            use crate::xp_logic::{XCand, decide};
            for (ratio, committed, expected) in [(49, false, true), (49, true, true), (50, true, false)] {
                let gate = forced_retreat(ratio, 50, committed);
                let pick = gate.unwrap_or(score.is_some_and(|s| s < 0));
                let c = [
                    XCand { score: 0, ok: true, fav: false },
                    XCand { score: score.unwrap_or(0), ok: gate.is_none(), fav: true },
                ];
                let choice = decide(&c, 0, 1, eps, || 0);
                assert_eq!(choice.n, 1);
                assert_eq!(pick ^ (choice.k == 1), expected);
            }
        }
    }
}
