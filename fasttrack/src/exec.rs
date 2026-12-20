//! Layer 5, execution: every order the upper layers give goes out here,
//! batched (one `order` call per command, target and up to 64 units),
//! without repeating an order a unit already has, and metered.
//!
//! The meter is the module's own estimate of what it spends (host calls
//! weighted by rough costs); the engine's exact count comes from the
//! sim-bench probe (`--mod-stats`). Optional work asks `has_room` first and
//! uses exact admission on split bots. The module retains its soft cap.

use vera20k_sdk::get;
use vera20k_sdk::prelude::*;

use crate::params::p;
use crate::util::on_map_cell;

/// Rough operation costs of host calls, for the meter.
pub const COST_GET: i64 = 40;
pub const COST_ROW_PROP: i64 = 12;
pub const COST_FIND_PAGE: i64 = 120;
pub const COST_FIND_ROW: i64 = 30;
pub const COST_ORDER: i64 = 300;
/// A loop step of module work, per element.
pub const COST_STEP: i64 = 4;

pub const LAYERS: usize = 5;
pub const L_PERCEPTION: usize = 0;
pub const L_STRATEGY: usize = 1;
pub const L_OPERATIONS: usize = 2;
pub const L_TACTICS: usize = 3;
pub const L_EXEC: usize = 4;
pub const LAYER_NAMES: [&str; LAYERS] = ["perc", "strat", "ops", "tac", "exec"];

pub struct Meter {
    frame: i32,
    /// This frame's estimate.
    pub frame_ops: i64,
    /// Peak of one frame, and totals per layer since the start.
    pub peak: i64,
    pub per_layer: [i64; LAYERS],
    pub layer: usize,
    pub orders: i64,
    pub skipped_repeats: i64,
    pub deferred: i64,
    /// Orders not sent because their target was gone.
    pub carried_skipped: i64,
    pub dropped_dead: i64,
    /// Attack orders not given because the unit's weapons cannot hit the
    /// target (air / ground).
    pub blocked_hit: i64,
    /// `Killed` records whose victim neither read nor was sighted.
    pub kill_unknown: i64,
    /// ft/c-engage C-01: orders not sent again after their refusal
    /// (`Exec::note_refused`), and each execution guardrail's hits
    /// (`G_*`).
    pub refuse_skips: i64,
    pub guard_hits: [i64; GUARDS],
}

static mut METER: Meter = Meter {
    frame: -1,
    frame_ops: 0,
    peak: 0,
    per_layer: [0; LAYERS],
    layer: 0,
    orders: 0,
    skipped_repeats: 0,
    deferred: 0,
    dropped_dead: 0,
    carried_skipped: 0,
    blocked_hit: 0,
    kill_unknown: 0,
    refuse_skips: 0,
    guard_hits: [0; GUARDS],
};

pub fn meter() -> &'static mut Meter {
    // SAFETY: single-threaded; callers do not hold it across calls.
    unsafe { &mut *(&raw mut METER) }
}

/// Starts metering `layer` at `frame`.
pub fn enter(layer: usize, frame: i32) {
    let m = meter();
    if m.frame != frame {
        m.frame = frame;
        m.frame_ops = 0;
    }
    m.layer = layer;
}

pub fn charge(ops: i64) {
    let m = meter();
    m.frame_ops += ops;
    m.per_layer[m.layer] += ops;
    if m.frame_ops > m.peak {
        m.peak = m.frame_ops;
    }
}

/// This frame's estimate so far (0 when nothing was metered at `frame`).
/// Read by the SC1 lines only (none in the play build).
#[cfg_attr(feature = "play", allow(dead_code))]
pub fn frame_ops(frame: i32) -> i64 {
    let m = meter();
    if m.frame == frame { m.frame_ops } else { 0 }
}

/// Whether optional work of about `ops` still fits this frame.
pub fn has_room(ops: i64) -> bool {
    if crate::breaker::active() {
        return crate::breaker::admit(ops as i32);
    }
    let m = meter();
    if m.frame_ops + ops > i64::from(p().soft_ops_cap) {
        m.deferred += 1;
        return false;
    }
    true
}

// ------------------------------------------------------------ Order memo

const MEMO: usize = 1024;
const PROBES: usize = 8;

#[derive(Clone, Copy)]
struct Memo {
    handle: i64,
    command: i32,
    target: i64,
    frame: i32,
}

/// `command` is the command plus one (0: none), so the table starts zeroed.
const MEMO_EMPTY: Memo = Memo {
    handle: 0,
    command: 0,
    target: 0,
    frame: 0,
};

const BUCKETS: usize = 24;

#[derive(Clone, Copy)]
struct Bucket {
    command: i32,
    target: i64,
    len: usize,
    units: [i64; vera20k_sdk::ORDER_UNITS],
    frames: [i32; vera20k_sdk::ORDER_UNITS],
}

const BUCKET_EMPTY: Bucket = Bucket {
    command: 0,
    target: 0,
    len: 0,
    units: [0; vera20k_sdk::ORDER_UNITS],
    frames: [0; vera20k_sdk::ORDER_UNITS],
};

/// One seat's order batch and its memory of the last order per unit.
pub struct Exec {
    // Final guard against stale squad, rescue or repair orders.
    pub post_tanks: [i64; crate::operations::bunker::MAX_POSTS],
    pub post_count: usize,
    memo: [Memo; MEMO],
    // Provisional same-pass decisions are visible to ordered_now and
    // last_target, never to the next batch after a rejected command.
    staged: [Memo; MEMO],
    pub cursor: crate::commit::Cursor,
    check_disguise: i32,
    buckets: [Bucket; BUCKETS],
    used: usize,
    /// Own units in transports this pass (r4): no orders but unloading.
    pub carried: crate::logic::Carried,
    /// ft/e-macro: live targets the engine refused an Attack on as
    /// ILLEGAL_TARGET (map D smoke: 59 on swimming Navy SEALs), not
    /// attacked again until the frame given.
    banned_until: i32,
    banned: [(i64, i32); 16],
    banned_at: usize,
    /// ft/c-engage C-01: refused orders (unit, target, command), and the
    /// targets refused as illegal for every unit a while.
    refused: refusals::History,
    bad: [(i64, i32); BAD],
    bad_next: usize,
    /// Guardrail 1: (unit, amphibious transport) pairs already sent `Enter`.
    amph: [(i64, i64); AMPH],
    amph_next: usize,
    /// C-02: allied houses (refreshed every 900 frames) and own/allied
    /// Attack orders dropped / let through (whitelist).
    allies: [i64; 8],
    /// The frame the allied houses are read again (all-zero `EMPTY`: the
    /// seats' `Exec` statics stay out of the module's data section).
    allies_next: i32,
    pub ff_dropped: i64,
    pub ff_allowed: i64,
    /// C-10: units held by the engagement lane until a frame: other
    /// layers' (unforced) orders skip them meanwhile.
    holds: crate::logic::UnitDeadlines,
    pub hold_skips: i64,
}

impl Exec {
    pub const EMPTY: Self = Self {
        post_tanks: [0; crate::operations::bunker::MAX_POSTS],
        post_count: 0,
        memo: [MEMO_EMPTY; MEMO],
        staged: [MEMO_EMPTY; MEMO],
        cursor: crate::commit::Cursor::EMPTY,
        check_disguise: 0,
        buckets: [BUCKET_EMPTY; BUCKETS],
        used: 0,
        carried: crate::logic::Carried::EMPTY,
        banned_until: 0,
        banned: [(0, 0); 16],
        banned_at: 0,
        refused: refusals::History::EMPTY,
        bad: [(0, 0); BAD],
        bad_next: 0,
        amph: [(0, 0); AMPH],
        amph_next: 0,
        allies: [0; 8],
        allies_next: 0,
        ff_dropped: 0,
        ff_allowed: 0,
        holds: crate::logic::UnitDeadlines::EMPTY,
        hold_skips: 0,
    };

    /// ft/e-macro: no Attack on `target` until `until`.
    pub fn ban(&mut self, target: i64, until: i32) {
        self.banned_until = self.banned_until.max(until);
        if let Some(b) = self.banned.iter_mut().find(|b| b.0 == target) {
            b.1 = until;
            return;
        }
        self.banned[self.banned_at % 16] = (target, until);
        self.banned_at += 1;
    }

    /// Whether `target` is banned at `frame`.
    pub fn banned(&self, target: i64, frame: i32) -> bool {
        frame < self.banned_until && self.banned.iter().any(|b| b.0 == target && b.1 > frame)
    }

    /// Notes which own units ride in a transport (each tactics pass).
    pub fn note_carried(&mut self, world: &crate::perception::WorldView) {
        self.carried.clear();
        for u in world.own_units() {
            if u.carried {
                self.carried.add(u.handle);
            }
        }
    }

    fn current(&self, at: usize) -> &Memo {
        if self.staged[at].handle != 0 { &self.staged[at] } else { &self.memo[at] }
    }

    /// Only cancel a still-live lock matching our Attack. A new command
    /// or an engine retarget must survive the old target's expiry.
    pub fn release_disguised(&mut self, me: House, frame: i32) {
        if self.check_disguise == 0 || frame < self.check_disguise {
            return;
        }
        self.check_disguise = i32::MAX;
        let mut stop = [Techno(NO_HANDLE); vera20k_sdk::ORDER_UNITS];
        let mut n = 0;
        charge(COST_STEP * MEMO as i64);
        for m in &mut self.memo {
            if m.command != Command::Attack as i32 + 1 {
                continue;
            }
            let Some(end) = crate::perception::disguise::deadline(m.target) else { continue };
            if frame < end {
                self.check_disguise = self.check_disguise.min(end);
                continue;
            }
            charge(COST_GET);
            if get(Techno(m.handle), Prop::Target) == Ok(m.target) {
                if !cfg!(feature = "play") {
                    crate::util::Line::new().text("SC mirage release").kv("f", frame.into())
                        .kv("unit", m.handle).kv("h", m.target).log();
                }
                stop[n] = Techno(m.handle);
                n += 1;
                if n == stop.len() {
                    let _ = me.order(&Order::new(Command::Stop, 0, 0, &stop));
                    charge(COST_ORDER + COST_STEP * n as i64);
                    n = 0;
                }
            }
            *m = MEMO_EMPTY;
        }
        if self.check_disguise == i32::MAX {
            self.check_disguise = 0;
        }
        if n != 0 {
            let _ = me.order(&Order::new(Command::Stop, 0, 0, &stop[..n]));
            charge(COST_ORDER + COST_STEP * n as i64);
        }
    }

    fn memo_slot(&self, handle: i64, frame: i32) -> Option<usize> {
        let start = (handle as u64 as usize).wrapping_mul(2654435761) % MEMO;
        let stale = frame - 4 * p().reissue_frames.max(1);
        let mut free = None;
        for k in 0..PROBES {
            let at = (start + k) % MEMO;
            let m = self.current(at);
            if m.handle == handle {
                return Some(at);
            }
            if free.is_none() && (m.handle == 0 || m.frame < stale) {
                free = Some(at);
            }
        }
        free
    }

    /// Queues `command` at `target` for unit `handle`, unless it was given
    /// that same order within `reissue_frames` (or `force`).
    pub fn issue(&mut self, handle: i64, command: Command, target: i64, frame: i32, force: bool) {
        if self.post_tanks[..self.post_count].contains(&handle) {
            return;
        }
        self.issue_post(handle, command, target, frame, force);
    }

    /// Only the post controller can route orders past the tank reservation.
    pub fn issue_post(&mut self, handle: i64, command: Command, target: i64, frame: i32, force: bool) {
        let Ok(slot) = self.prepare(handle, command, target, frame, force) else { return };
        let command = command as i32;
        let memo_command = command + 1;
        let bucket = match self.buckets[self.cursor.next..self.used]
            .iter()
            .position(|b| b.command == command && b.target == target && b.len < b.units.len())
        {
            Some(i) => self.cursor.next + i,
            None => {
                if self.used == BUCKETS {
                    // Full: the order waits for the next pass.
                    return;
                }
                self.buckets[self.used] = Bucket {
                    command,
                    target,
                    ..BUCKET_EMPTY
                };
                self.used += 1;
                self.used - 1
            }
        };
        let b = &mut self.buckets[bucket];
        b.units[b.len] = handle;
        b.frames[b.len] = frame;
        b.len += 1;
        if let Some(at) = slot {
            self.staged[at] = Memo { handle, command: memo_command, target, frame };
        }
    }

    /// Immediate bomber avoidance must not flush another lane's batch.
    pub fn sidestep(&mut self, me: House, handle: i64, target: i64, frame: i32) -> bool {
        if self.post_tanks[..self.post_count].contains(&handle) { return false; }
        let Ok(Some(at)) = self.prepare(handle, Command::Move, target, frame, false) else { return false };
        if self.staged[at].handle != 0 || !crate::commit::room(4_000) { return false; }
        let ok = crate::commit::send(me, &Order::new(Command::Move, target, 0, &[Techno(handle)])).is_ok();
        charge(COST_ORDER + COST_STEP);
        meter().orders += 1;
        if ok {
            self.memo[at] = Memo { handle, command: Command::Move as i32 + 1, target, frame };
            self.hold(handle, frame + 2);
        }
        ok
    }

    // Ok(None) preserves normal batching when all memo probes are occupied.
    fn prepare(&mut self, handle: i64, command: Command, target: i64, frame: i32, force: bool) -> core::result::Result<Option<usize>, ()> {
        if command == Command::Attack && (self.banned(target, frame)
            || crate::perception::disguise::blocked(target, frame)) {
            meter().blocked_hit += 1;
            return Err(());
        }
        let command = command as i32;
        if self.carried.blocks(handle, command) {
            meter().carried_skipped += 1;
            return Err(());
        }
        // ft/t3-sw: a superweapon gather holds its units (no other order).
        if crate::superweapons::held(handle, frame) {
            return Err(());
        }
        if !force && self.held(handle, frame) {
            self.hold_skips += 1;
            return Err(());
        }
        // C-01: an order refused twice for this unit and target is not
        // sent again (one retry; the F2 smoke re-sent a refused Attack on
        // a terror drone every 30 frames, 239 times).
        if target != 0 && self.refused.count(handle, target, command, frame) >= RETRIES + 1 {
            meter().refuse_skips += 1;
            return Err(());
        }
        let memo_command = command + 1;
        charge(COST_STEP * 4);
        let slot = self.memo_slot(handle, frame);
        if let Some(at) = slot {
            let m = self.current(at);
            if !force && m.handle == handle
                && m.command == memo_command
                && m.target == target
                && frame - m.frame < p().reissue_frames
            {
                meter().skipped_repeats += 1;
                return Err(());
            }
        }
        // Perception may predate the current attack. Check only orders
        // that survived the memo and retry guards, including auto-fire.
        if !force && command == Command::Attack as i32 && target != 0 {
            let staged = slot.is_some_and(|i| self.staged[i].handle == handle);
            let mut row = [0i64; 3];
            let props = [Prop::Mission.0, Prop::Target.0, Prop::TargetInRange.0];
            charge(50 + 10 * props.len() as i64);
            if vera20k_sdk::get_many(&[handle], &props, &mut row).is_ok()
                && crate::logic::keep_attack(staged, row[0] == Mission::Attack as i64, row[1], target, row[2])
            {
                meter().skipped_repeats += 1;
                return Err(());
            }
        }
        Ok(slot)
    }

    /// The target of the last order given to `handle` within the memo
    /// (0: none known).
    pub fn last_target(&self, handle: i64) -> i64 {
        let start = (handle as u64 as usize).wrapping_mul(2654435761) % MEMO;
        for k in 0..PROBES {
            let m = self.current((start + k) % MEMO);
            if m.handle == handle {
                return m.target;
            }
        }
        0
    }

    /// Whether `handle` was given an order at `frame` (a later order in
    /// the same pass would replace it: the batches go out in order).
    pub fn ordered_now(&self, handle: i64, frame: i32) -> bool {
        let start = (handle as u64 as usize).wrapping_mul(2654435761) % MEMO;
        (0..PROBES).any(|k| {
            let m = self.current((start + k) % MEMO);
            m.handle == handle && m.command != 0 && m.frame == frame
        })
    }

    /// Forgets the last order of `handle` (its next order goes out).
    pub fn forget(&mut self, handle: i64, frame: i32) {
        if let Some(at) = self.memo_slot(handle, frame) {
            if self.memo[at].handle == handle { self.memo[at] = MEMO_EMPTY; }
            self.staged[at] = MEMO_EMPTY;
        }
    }

    /// Sends every queued order for house `me`.
    pub fn flush(&mut self, me: House) -> bool {
        let saved = meter().layer;
        meter().layer = L_EXEC;
        while self.cursor.next < self.used {
            let i = self.cursor.next;
            let b = &self.buckets[i];
            if !self.cursor.take(crate::commit::room(12_000 + 3_500 * b.len as i32)) {
                meter().layer = saved;
                return false;
            }
            let original = b.command;
            let original_target = b.target;
            let mut units = [Techno(NO_HANDLE); vera20k_sdk::ORDER_UNITS];
            for (k, &h) in b.units[..b.len].iter().enumerate() {
                units[k] = Techno(h);
            }
            let Some(command) = command_of(b.command) else {
                continue;
            };
            // An object target may have died or left the map since the
            // sense this order was planned on (r1: most refusals were
            // attacks on dead targets): check it once per batch.
            if matches!(command, Command::Attack | Command::Enter | Command::CaptureBuilding) {
                charge(COST_GET);
                match get(Techno(b.target), Prop::Cell) {
                    Ok(cell) if on_map_cell(cell) => {}
                    _ => {
                        meter().dropped_dead += b.len as i64;
                        continue;
                    }
                }
                // ft/e-macro (weakness 4): a dying target still stands on
                // the map with Health 0 and the engine refuses the attack
                // as ILLEGAL_TARGET (watch-v0 A: 34 of the 48 refusals were
                // on targets whose Health read 0).
                if command == Command::Attack {
                    charge(COST_GET);
                    if !matches!(get(Techno(b.target), Prop::Health), Ok(hp) if hp > 0) {
                        meter().dropped_dead += b.len as i64;
                        continue;
                    }
                }
            }
            let (target, mut n) = (b.target, b.len);
            if command == Command::Attack {
                if let Some(end) = crate::perception::disguise::deadline(target) {
                    if meter().frame >= end || p().mirage_attack == 0 {
                        continue;
                    }
                    if self.check_disguise == 0 || end < self.check_disguise {
                        self.check_disguise = end;
                    }
                    if !cfg!(feature = "play") {
                        crate::util::Line::new().text("SC mirage attack").kv("f", meter().frame.into())
                            .kv("h", target).kv("n", n as i64).log();
                    }
                }
                n = self.guard_friendly(me, target, &mut units, n);
            }
            if command == Command::Enter {
                n = self.guard_amphibious(target, &mut units, n);
                n = guard_chrono_ifv(target, &mut units, n);
            }
            if command == Command::UnloadPassengers && !unload_facing_ok(&units[..n]) {
                meter().guard_hits[G_UNLOAD_SW] += 1;
                continue;
            }
            if n == 0 {
                continue;
            }
            // Non-Mirage disguisers retain the legacy force-fire rule.
            let (command, target) = match command {
                Command::Attack => match crate::perception::disguise::force_cell(me.0, target) {
                    Some(cell) => (Command::ForceAttackCell, cell),
                    None => (command, target),
                },
                _ => (command, target),
            };
            if crate::commit::send(me, &Order::new(command, target, 0, &units[..n])).is_ok() {
                let b = &self.buckets[i];
                let mut pos = 0;
                for unit in &units[..n] {
                    // Guards compact in original order.
                    while pos < b.len && b.units[pos] != unit.0 { pos += 1; }
                    if pos == b.len { break; }
                    let frame = b.frames[pos];
                    if let Some(at) = self.memo_slot(unit.0, frame) {
                        self.memo[at] = Memo { handle: unit.0, command: original + 1, target: original_target, frame };
                    }
                    pos += 1;
                }
            }
            charge(COST_ORDER + COST_STEP * n as i64);
            meter().orders += 1;
        }
        self.used = 0;
        self.cursor = crate::commit::Cursor::EMPTY;
        self.staged.fill(MEMO_EMPTY);
        meter().layer = saved;
        true
    }
}

fn command_of(n: i32) -> Option<Command> {
    Some(match n {
        0 => Command::Move,
        2 => Command::Stop,
        3 => Command::Attack,
        4 => Command::AttackMove,
        5 => Command::Guard,
        6 => Command::DeployMcv,
        16 => Command::UnloadPassengers,
        17 => Command::CaptureBuilding,
        20 => Command::ToggleInfantryDeploy,
        21 => Command::ForceAttackCell,
        25 => Command::Enter,
        26 => Command::Harvest,
        _ => return None,
    })
}

// ------------------------------------------------ ft/c-engage C-01 guardrails

/// The execution guardrails (DESIGN v1.2 execution-layer hard rules,
/// `inbox.md:72`), counted in `Meter::guard_hits`:
/// 1. one `Enter` per unit to an amphibious transport;
/// 2. no `Enter` to the repair depot while the vehicle is still in the
///    war factory's footprint or exit (`tactics::send_to_repair`);
/// 3. a repair IFV's path not through enemy vehicles (no repair-IFV order
///    yet: K lane; `repair_path_ok` for it);
/// 4. a Nighthawk does not unload facing south-west;
/// 5. no selling a nuke silo while its missile flies
///    (`production::sell_dying`, `sell_ok`).
pub const GUARDS: usize = 5;
pub const G_AMPHIBIOUS: usize = 0;
pub const G_FACTORY_EXIT: usize = 1;
#[allow(dead_code)]
pub const G_REPAIR_PATH: usize = 2;
pub const G_UNLOAD_SW: usize = 3;
pub const G_NUKE_SELL: usize = 4;

/// Retries after a refusal of the same order (unit, target, command).
const RETRIES: u8 = 1;
const BAD: usize = 16;
const AMPH: usize = 32;

#[path = "refusals.rs"]
mod refusals;

/// `RefuseReason::ILLEGAL_TARGET`: the target cannot be attacked at all
/// now (the F2 smoke: a terror drone inside one of our vehicles).
const REASON_ILLEGAL_TARGET: i64 = 3;

impl Exec {
    /// Notes an `OrderRefused` record (`lib::on_refused`).
    pub fn note_refused(&mut self, unit: i64, target: i64, command: i64, reason: i64, frame: i32) {
        if target == 0 {
            return;
        }
        let command = command as i32;
        if command == Command::Attack as i32 && reason == REASON_ILLEGAL_TARGET {
            match self.bad.iter_mut().find(|b| b.0 == target) {
                Some(b) => b.1 = frame,
                None => {
                    self.bad[self.bad_next] = (target, frame);
                    self.bad_next = (self.bad_next + 1) % BAD;
                }
            }
        }
        self.refused.note(unit, target, command, frame);
    }

    /// Whether `target` was refused as an illegal Attack target within the
    /// last 600 frames: no unit takes it meanwhile (focus fire skips it).
    pub fn bad_target(&self, target: i64, frame: i32) -> bool {
        self.bad.iter().any(|b| b.0 == target && frame - b.1 < 600)
    }

    /// Guardrail 1: drops the units of an `Enter` batch that were already
    /// sent into this amphibious transport; returns the units left.
    fn guard_amphibious(&mut self, target: i64, units: &mut [Techno], n: usize) -> usize {
        charge(COST_GET);
        let ty = get(Techno(target), Prop::Type).unwrap_or(0);
        if !type_named_in(ty, &["LCRF", "SAPC", "YHVR"]) {
            return n;
        }
        let mut kept = 0;
        for k in 0..n {
            let h = units[k].0;
            if self.amph.iter().any(|&(u, t)| u == h && t == target) {
                meter().guard_hits[G_AMPHIBIOUS] += 1;
                continue;
            }
            self.amph[self.amph_next] = (h, target);
            self.amph_next = (self.amph_next + 1) % AMPH;
            units[kept] = units[k];
            kept += 1;
        }
        kept
    }
}

/// Whether `ty` is one of `names` (rules ids).
pub fn type_named_in(ty: i64, names: &[&str]) -> bool {
    if ty == 0 {
        return false;
    }
    let mut buf = [0u8; 32];
    let name = vera20k_sdk::name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut buf).unwrap_or("");
    names.iter().any(|n| *n == name)
}

/// Guardrail 4: a Nighthawk (`SHAD`) facing south-west (body facing
/// 144..176 of 256, clockwise from north) does not unload: its passengers
/// came out stuck there (video research P-list).
fn unload_facing_ok(units: &[Techno]) -> bool {
    for &u in units {
        charge(COST_GET * 2);
        let ty = get(u, Prop::Type).unwrap_or(0);
        if type_named_in(ty, &["SHAD"]) {
            let f = get(u, Prop::Facing).unwrap_or(0) & 255;
            if (144..176).contains(&f) {
                return false;
            }
        }
    }
    true
}

/// Guardrail 3 (for the repair-IFV order, K lane): whether the straight
/// path `from` -> `to` keeps off every enemy vehicle's cell (driving
/// through one repairs it).
#[allow(dead_code)]
pub fn repair_path_ok(from: i64, to: i64, enemy_vehicles: &[i64]) -> bool {
    let d = crate::util::dist(from, to).max(1);
    for k in 0..=d {
        let c = crate::util::toward(from, to, k);
        if enemy_vehicles.contains(&c) {
            meter().guard_hits[G_REPAIR_PATH] += 1;
            return false;
        }
    }
    true
}

/// Guardrail 5: own superweapon launches (frame per house), from
/// `SuperWeaponLaunched`.
static mut LAUNCHES: [(i64, i32); 8] = [(0, 0); 8];

pub fn note_launch(house: i64, frame: i32) {
    // SAFETY: single-threaded event delivery.
    let l = unsafe { &mut *(&raw mut LAUNCHES) };
    match l.iter().position(|e| e.0 == house).or_else(|| l.iter().position(|e| e.0 == 0)) {
        Some(k) => l[k] = (house, frame),
        None => l[0] = (house, frame),
    }
}

/// Guardrail 5: whether `house` may sell a building of `ty` at `frame`:
/// not a nuke silo within 600 frames of its launch.
pub fn sell_ok(house: i64, ty: i64, frame: i32) -> bool {
    // SAFETY: single-threaded.
    let l = unsafe { &*(&raw const LAUNCHES) };
    let flying = l.iter().any(|e| e.0 == house && e.1 > 0 && frame - e.1 < 600);
    if flying && type_named_in(ty, &["NAMISL"]) {
        meter().guard_hits[G_NUKE_SELL] += 1;
        return false;
    }
    true
}

/// C-01's status line (`lib::status`): orders not re-sent after refusals,
/// guardrail hits, illegal targets held.
pub fn log_guards(exec: &Exec, frame: i32) {
    if cfg!(feature = "play") {
        return;
    }
    let m = meter();
    crate::util::Line::new()
        .text("SC guard f=")
        .num(i64::from(frame))
        .kv("refuse_skips", m.refuse_skips)
        .kv("amph", m.guard_hits[G_AMPHIBIOUS])
        .kv("factory_exit", m.guard_hits[G_FACTORY_EXIT])
        .kv("repair_path", m.guard_hits[G_REPAIR_PATH])
        .kv("unload_sw", m.guard_hits[G_UNLOAD_SW])
        .kv("nuke_sell", m.guard_hits[G_NUKE_SELL])
        .kv("bad_targets", exec.bad.iter().filter(|b| b.0 != 0 && frame - b.1 < 600).count() as i64)
        .kv("ff_dropped", exec.ff_dropped)
        .kv("ff_allowed", exec.ff_allowed)
        .kv("hold_skips", exec.hold_skips)
        .log();
}

// ------------------------------------------------ ft/c-engage C-02 friendly fire

/// Shooters that may attack an own or allied unit (keeps-ally, #6352):
/// Ivan binding a bomb, an IFV repairing (engineer inside).
const FRIENDLY_OK: &[&str] = &["IVAN", "FV"];

impl Exec {
    /// C-02: an Attack on an own or allied object goes out only for the
    /// whitelisted shooters; the rest of the batch is dropped. A Chrono
    /// Legionnaire never erases a friend; a mind-controlled unit counts
    /// for its controller (its `Owner`); a spy is judged by its real
    /// `Owner`, not its disguise. Returns the units left.
    fn guard_friendly(&mut self, me: House, target: i64, units: &mut [Techno], n: usize) -> usize {
        charge(COST_GET);
        let owner = get(Techno(target), Prop::Owner).unwrap_or(0);
        if owner == 0 || !(owner == me.0 || self.allied(me, owner)) {
            return n;
        }
        let mut kept = 0;
        for k in 0..n {
            charge(COST_GET);
            let ty = get(units[k], Prop::Type).unwrap_or(0);
            if type_named_in(ty, FRIENDLY_OK) {
                self.ff_allowed += 1;
                units[kept] = units[k];
                kept += 1;
            } else {
                self.ff_dropped += 1;
            }
        }
        kept
    }

    fn allied(&mut self, me: House, owner: i64) -> bool {
        let frame = vera20k_sdk::frame();
        if frame >= self.allies_next {
            self.allies_next = frame + 900;
            self.allies = [0; 8];
            let mut find = Find::houses().seen_by(me).where_prop(Prop::Relation, Op::Eq, Relation::Ally as i64);
            let mut page = [NO_HANDLE; 8];
            charge(COST_FIND_PAGE);
            if let Ok((count, _)) = find.page(&mut page, 0) {
                self.allies[..count].copy_from_slice(&page[..count]);
            }
        }
        self.allies.contains(&owner)
    }
}

/// C-11 (H10): no Chrono Legionnaire into an IFV (its damage drops from
/// 8 to 5). Drops them from an `Enter` batch into an IFV.
fn guard_chrono_ifv(target: i64, units: &mut [Techno], n: usize) -> usize {
    use crate::squad::target::{T_CLEG, T_IFV, counters, is};
    charge(COST_GET);
    if !is(get(Techno(target), Prop::Type).unwrap_or(0), T_IFV) {
        return n;
    }
    let mut kept = 0;
    for k in 0..n {
        charge(COST_GET);
        if is(get(units[k], Prop::Type).unwrap_or(0), T_CLEG) {
            counters().cleg_ifv_dropped += 1;
            continue;
        }
        units[kept] = units[k];
        kept += 1;
    }
    kept
}

impl Exec {
    /// C-10: keeps other layers' unforced orders off `handle` until
    /// `until` (the lane's own orders to it go out forced).
    pub fn hold(&mut self, handle: i64, until: i32) {
        self.holds.set(handle, until);
    }

    fn held(&self, handle: i64, frame: i32) -> bool {
        self.holds.active(handle, frame)
    }
}
