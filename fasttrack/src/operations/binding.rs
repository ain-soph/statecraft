pub const OP_POOL: u8 = 0;
pub(super) const OP_PENDING: u8 = 13;
pub const OP_HOME: u8 = 1;
pub const OP_ATTACK: u8 = 2;
pub const OP_HARASS: u8 = 3;
/// The strategy layer's emergency force (borrowed units).
pub const OP_EMERGENCY: u8 = 4;
/// The squad-tactics layer's operations (`crate::squad`): the reserve
/// (return and pool), sniper kiting, the escorted artillery push (ground
/// and naval lanes).
pub const OP_RESERVE: u8 = 5;
pub const OP_SNIPER: u8 = 6;
pub const OP_PUSH: u8 = 7;
pub const OP_NAVAL: u8 = 8;
// ft/main numbering (fixed for every lane merge): 9 OP_AIR (ft/t1-air),
// 10 OP_POST (ft/d-defense), 11 OP_IVAN, 12 OP_STEAL.
/// ft/t1-air: airfield jets' strikes around the anti-air (`squad::air`).
pub const OP_AIR: u8 = 9;
/// ft/d-defense: units bound to a bunker (`bunker.rs`): a tank bunker's
/// tank, a battle bunker's conscripts. Never released, lent, stolen or
/// sent to repair.
pub const OP_POST: u8 = 10;
/// ft/i-special: Crazy Ivan car bombs (`ivan`).
pub const OP_IVAN: u8 = 11;
/// ft/i-special: IFV raids with spies or engineers (`infiltrate`).
pub const OP_STEAL: u8 = 12;
// ft/k-crew: 13 stays for the C lane; 14 OP_CREW, 15 OP_MEND.
/// ft/k-crew: IFV crews boarding (`squad::crew`).
pub const OP_CREW: u8 = 14;
/// ft/k-crew: repair IFVs (IFV + engineer, `mend`).
pub const OP_MEND: u8 = 15;
/// ft/j-place J-09: the escorted forward yard (`forward_base`).
pub const OP_FWDBASE: u8 = 16;
/// Held tank awaiting observation at the forward factory exit.
pub const OP_EXIT: u8 = 17;
/// ft/d3-anticipate: the second front: home guard units split off to the
/// stand of a second incoming attack (`anticipate`), fighting as the home
/// guard does; back to home defense when that front clears.
pub const OP_FRONT: u8 = 20;
/// ft/y-aa: mobile anti-air (`air_defense`).
pub const OP_AA: u8 = 21;
pub const OPS: usize = 22;
pub const OP_NAMES: [&str; OPS] = [
    "pool", "home", "attack", "harass", "emerg", "reserve", "sniper", "push", "naval", "air",
    "post", "ivan", "steal", "pending", "crew", "mend", "fwdbase", "exit", "-", "-", "front", "aa",
];

#[derive(Clone, Copy)]
pub struct Entry {
    pub handle: i64,
    pub ty: i64,
    /// Index into `world.own` since the last sync.
    pub idx: u16,
    pub op: u8,
    pub purpose: u8,
    #[cfg(all(not(feature = "play"), target_arch = "wasm32"))]
    pub seq: u32,
    #[cfg(all(not(feature = "play"), target_arch = "wasm32"))]
    pub ask_id: u32,
    pub plan_id: u32,
    pub role: u8,
    /// The operation a borrowed unit returns to (0: not borrowed).
    pub loan_from: u8,
    pub loan_reason: u8,
    pub loan_until: i32,
    pub epoch: i32,
    pub repair_until: i32,
    /// After a timed-out repair: no new trip before this frame (r4).
    pub repair_rest: i32,
    /// Stay out of offensive squads on the way back to home defense.
    pub return_until: i32,
    pub queue_extended: bool,
    pub value: i32,
    /// Frame it joined its current operation (the main attack keeps units
    /// that joined after its launch back as reserves).
    pub joined: i32,
    /// In the squad layer's reserve: the operation it came from.
    pub origin: u8,
}

pub(super) const ENTRY_EMPTY: Entry = Entry {
    handle: 0,
    ty: 0,
    idx: 0,
    op: 0,
    purpose: 0,
    #[cfg(all(not(feature = "play"), target_arch = "wasm32"))]
    seq: 0,
    #[cfg(all(not(feature = "play"), target_arch = "wasm32"))]
    ask_id: 0,
    plan_id: 0,
    role: 0,
    loan_from: 0,
    loan_reason: 0,
    loan_until: 0,
    epoch: 0,
    repair_until: 0,
    repair_rest: 0,
    return_until: 0,
    queue_extended: false,
    value: 0,
    joined: 0,
    origin: 0,
};

pub const ALARM: u8 = 1;
pub const SERVICE: u8 = 2;

/// The caller checks tactical availability before borrowing the roster mutably.
/// A support-only engineer may have no row. Medic::eng still reserves its handle.
pub fn bind_medic(roster: &mut [Entry], vehicle: usize, rider: Option<usize>, epoch: i32, frame: i32) -> bool {
    let eligible = |i: usize| roster.get(i).is_some_and(|e| e.can_take(OP_MEND, epoch));
    if frame < epoch || !eligible(vehicle) || rider.is_some_and(|i| i == vehicle || !eligible(i)) {
        return false;
    }
    // Both writes have passed the transfer guard before either member changes.
    roster[vehicle].transfer(OP_MEND, epoch, frame);
    if let Some(i) = rider {
        roster[i].transfer(OP_MEND, epoch, frame);
    }
    true
}

impl Entry {
    pub fn publish_birth(
        &mut self,
        to: u8,
        plan: u32,
        role: u8,
        frame: i32,
        register: impl FnOnce() -> bool,
    ) {
        if plan == 0
            || frame < self.epoch
            || self.loan_reason != 0
            || (self.plan_id != 0 && (self.plan_id, self.role, self.purpose) != (plan, role, to))
            || !register()
        {
            return;
        }
        self.attach(to, plan, role, frame);
    }

    pub fn invalidate(&mut self, frame: i32) {
        #[cfg(all(not(feature = "play"), target_arch = "wasm32"))]
        crate::earmark_log::member("drop", self, OP_POOL, 0);
        self.plan_id = 0;
        self.purpose = OP_POOL;
        self.role = 0;
        self.op = OP_POOL;
        self.loan_from = 0;
        self.loan_reason = 0;
        self.loan_until = 0;
        self.origin = OP_POOL;
        self.joined = frame;
        #[cfg(all(feature = "ownership_trace", not(feature = "play"), target_arch = "wasm32"))]
        crate::ownership_trace::record("invalidate", self);
    }

    pub fn rebind_post(&mut self, bound: bool, epoch: i32, frame: i32) {
        if bound && self.op != OP_POST {
            self.transfer(OP_POST, epoch, frame);
        } else if !bound && self.op == OP_POST {
            self.finish(OP_POST, epoch, frame);
        }
    }

    fn attach(&mut self, to: u8, plan: u32, role: u8, frame: i32) {
        self.op = to;
        self.purpose = to;
        self.plan_id = plan;
        self.role = role;
        self.joined = frame;
        self.epoch = frame;
        #[cfg(all(feature = "ownership_trace", not(feature = "play"), target_arch = "wasm32"))]
        crate::ownership_trace::record("bind", self);
    }

    pub fn can_take(&self, to: u8, epoch: i32) -> bool {
        self.epoch == epoch
            && self.op != OP_PENDING
            && self.loan_reason == 0
            && (self.plan_id == 0 || self.purpose == to)
    }

    pub fn transfer(&mut self, to: u8, epoch: i32, frame: i32) -> bool {
        if !self.can_take(to, epoch) || frame < epoch {
            #[cfg(all(not(feature = "play"), target_arch = "wasm32"))]
            crate::earmark_log::member("deny", self, to, 0);
            return false;
        }
        #[cfg(all(not(feature = "play"), target_arch = "wasm32"))]
        if self.op != to {
            crate::earmark_log::member("retask", self, to, 0);
        }
        self.op = to;
        self.joined = frame;
        #[cfg(all(feature = "ownership_trace", not(feature = "play"), target_arch = "wasm32"))]
        crate::ownership_trace::record("move", self);
        true
    }

    /// Only the current owner can end a completed assignment.
    pub fn finish(&mut self, owner: u8, epoch: i32, frame: i32) -> bool {
        if self.op != owner || !self.can_take(owner, epoch) || frame < epoch {
            return false;
        }
        #[cfg(all(not(feature = "play"), target_arch = "wasm32"))]
        crate::earmark_log::member("drop", self, OP_POOL, 0);
        self.plan_id = 0;
        self.purpose = OP_POOL;
        self.role = 0;
        #[cfg(all(feature = "ownership_trace", not(feature = "play"), target_arch = "wasm32"))]
        crate::ownership_trace::record("finish", self);
        self.transfer(OP_POOL, epoch, frame)
    }

    pub fn borrow(&mut self, reason: u8, until: i32, epoch: i32, frame: i32) -> bool {
        if self.epoch != epoch
            || frame < epoch
            || until <= frame
            || self.loan_reason != 0
            || self.repair_until > frame
            || self.return_until > frame
            || matches!(
                self.op,
                OP_PENDING
                    | OP_EMERGENCY
                    | OP_EXIT
                    | OP_AA
                    | OP_POST
                    | OP_CREW
                    | OP_IVAN
                    | OP_STEAL
                    | OP_MEND
                    | OP_SNIPER
                    | OP_AIR
            )
        {
            return false;
        }
        // Repair trips are scheduled by repair_until. OP_MEND owns medics only.
        let to = match reason {
            ALARM => OP_EMERGENCY,
            SERVICE => self.op,
            _ => return false,
        };
        #[cfg(all(not(feature = "play"), target_arch = "wasm32"))]
        crate::earmark_log::member("loan", self, to, reason);
        self.loan_reason = reason;
        self.loan_until = until;
        self.loan_from = if self.op == OP_POOL { OP_HOME } else { self.op };
        self.op = to;
        self.joined = frame;
        #[cfg(all(feature = "ownership_trace", not(feature = "play"), target_arch = "wasm32"))]
        crate::ownership_trace::record("borrow", self);
        true
    }

    pub fn return_due(&mut self, frame: i32, finished: u8) -> bool {
        if self.loan_reason == 0 || (finished != self.loan_reason && frame < self.loan_until) {
            return false;
        }
        #[cfg(all(not(feature = "play"), target_arch = "wasm32"))]
        crate::earmark_log::member("return", self, self.purpose, self.loan_reason);
        self.op = if self.plan_id != 0 {
            self.purpose
        } else {
            self.loan_from
        };
        self.loan_reason = 0;
        self.loan_from = 0;
        self.loan_until = 0;
        self.joined = frame;
        #[cfg(all(feature = "ownership_trace", not(feature = "play"), target_arch = "wasm32"))]
        crate::ownership_trace::record("return", self);
        true
    }
}

/// Support units and absent planned members have no usable combat roster index.
pub struct Detached<const N: usize> {
    entries: [Entry; N],
    len: usize,
}

impl<const N: usize> Detached<N> {
    pub const EMPTY: Self = Self {
        entries: [ENTRY_EMPTY; N],
        len: 0,
    };

    pub fn entries(&self) -> &[Entry] {
        &self.entries[..self.len]
    }

    pub fn get_mut(&mut self, h: i64) -> Option<&mut Entry> {
        self.entries[..self.len].iter_mut().find(|e| e.handle == h)
    }

    pub fn store(&mut self, e: Entry) -> bool {
        if let Some(old) = self.get_mut(e.handle) {
            *old = e;
        } else if self.len < N {
            self.entries[self.len] = e;
            self.len += 1;
        } else {
            return false;
        }
        true
    }

    pub fn take(&mut self, h: i64) -> Option<Entry> {
        let i = self.entries().iter().position(|e| e.handle == h)?;
        let e = self.entries[i];
        self.len -= 1;
        self.entries[i] = self.entries[self.len];
        Some(e)
    }

    pub fn retain(&mut self, mut valid: impl FnMut(&Entry) -> bool) {
        let mut i = 0;
        while i < self.len {
            if valid(&self.entries[i]) {
                i += 1;
            } else {
                self.len -= 1;
                self.entries[i] = self.entries[self.len];
            }
        }
    }

    pub fn publish(&mut self, frame: i32) {
        for e in &mut self.entries[..self.len] {
            e.epoch = frame;
            e.return_due(frame, 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn medic_owns_both_members_until_release() {
        let mut pair = [ENTRY_EMPTY; 2];
        pair[1].op = OP_HOME;
        assert!(bind_medic(&mut pair, 0, Some(1), 0, 6));
        for e in &mut pair {
            assert_eq!(e.op, OP_MEND);
            assert!(!e.borrow(ALARM, 60, 0, 7));
            assert!(e.finish(OP_MEND, 0, 8));
            assert_eq!(e.op, OP_POOL);
        }
        assert!(bind_medic(&mut pair, 0, None, 0, 10));
    }

    #[test]
    fn medic_rejects_stale_or_committed_engineer_before_taking_vehicle() {
        let mut pair = [ENTRY_EMPTY; 2];
        pair[1].epoch = 30;
        assert!(!bind_medic(&mut pair, 0, Some(1), 0, 36));
        pair[0].epoch = 30;
        pair[1].publish_birth(OP_STEAL, 7, 1, 30, || true);
        assert!(!bind_medic(&mut pair, 0, Some(1), 30, 36));
        assert_eq!((pair[0].op, pair[1].op, pair[1].plan_id), (OP_POOL, OP_STEAL, 7));
    }

    #[test]
    fn cancellation_clears_detached_and_active_loans_and_rejects_cross_plan() {
        let mut book = crate::ledger::Ledger::EMPTY;
        book.refresh(OP_PUSH, 10, 2, 44, 1, 30, 0);
        let mut e = Entry {
            handle: 81,
            ty: 44,
            ..ENTRY_EMPTY
        };
        e.publish_birth(OP_PUSH, 1, 2, 30, || true);
        e.publish_birth(OP_PUSH, 2, 2, 31, || panic!("wrong site registered"));
        assert_eq!(e.plan_id, 1);
        assert!(e.borrow(ALARM, 180, 30, 32));
        let mut d = Detached::<2>::EMPTY;
        assert!(d.store(e));
        assert!(book.member(1, OP_PUSH, 2, 44, 880));
        book.expire(930);
        assert_eq!(book.asks().len(), 1);
        book.retain(|a| a.site != 10);
        d.retain(|e| book.member(e.plan_id, e.purpose, e.role, e.ty, 940));
        assert!(d.entries().is_empty());
        e.invalidate(940);
        assert!(!e.return_due(941, ALARM));
        assert_eq!((e.op, e.plan_id, e.loan_from, e.role), (OP_POOL, 0, 0, 0));
    }

    #[test]
    fn exit_task_releases_after_observation() {
        let mut e = ENTRY_EMPTY;
        e.publish_birth(OP_EXIT, 11, 1, 60, || true);
        assert!(!e.transfer(OP_STEAL, 60, 61));
        assert!(!e.borrow(ALARM, 160, 60, 61));
        assert!(e.finish(OP_EXIT, 60, 62));
        assert_eq!((e.op, e.plan_id), (OP_POOL, 0));
    }

    #[test]
    fn detached_member_returns_once_and_death_ends_loan() {
        let mut d = Detached::<2>::EMPTY;
        let mut e = Entry {
            handle: 81,
            ty: 44,
            ..ENTRY_EMPTY
        };
        e.attach(OP_PUSH, 9, 2, 30);
        assert!(e.borrow(ALARM, 60, 30, 31));
        assert!(d.store(e) && d.store(e));
        assert_eq!(d.entries().len(), 1);
        d.publish(75);
        let restored = d.take(81).unwrap();
        assert_eq!(
            (restored.op, restored.plan_id, restored.role, restored.epoch),
            (OP_PUSH, 9, 2, 75)
        );
        assert!(d.take(81).is_none());
        assert!(d.store(e));
        assert_eq!(d.take(81).unwrap().loan_reason, ALARM);
        d.publish(120);
        assert!(d.entries().is_empty());
    }

    #[test]
    fn raid_first_visible_snapshot() {
        use crate::ledger::Ledger;
        let mut book = Ledger::EMPTY;
        book.refresh(OP_STEAL, 8, 2, 11, 1, 50, 0);
        let ask = book.asks()[0];
        assert!(book.reserve(ask.id, 11, 10));
        book.commit(42, 3, 11, ask.id, 10);
        book.birth(71, 99, 29, 42);
        let mut e = Entry {
            handle: 71,
            ..ENTRY_EMPTY
        };
        book.publish(
            30,
            |b| {
                b.ty = 11;
                true
            },
            |_, _| None,
            |b, mark| {
                assert_eq!(b.h, e.handle);
                let m = mark.unwrap();
                e.publish_birth(m.owner, m.plan_id, m.role, 30, || true);
            },
        );
        assert_eq!(
            (e.op, e.joined, e.plan_id, e.role),
            (OP_STEAL, 30, ask.plan_id, 2)
        );
        assert!(!e.transfer(OP_HOME, 30, 31));
    }

    #[test]
    fn post_rebind_preserves_second_bunker_against_ivan() {
        use crate::{
            ledger::Ledger,
            post_logic::{BATTLE, register},
        };
        let mut book = Ledger::EMPTY;
        book.refresh(OP_POST, 10, BATTLE, 11, 1, 20, 0);
        book.refresh(OP_POST, 20, BATTLE, 11, 1, 20, 0);
        book.refresh(OP_IVAN, 0, 3, 11, 1, 5, 0);
        let ask = book.asks()[1];
        assert_ne!(book.asks()[0].plan_id, ask.plan_id);
        book.commit(42, 2, 11, ask.id, 1);
        book.retain(|a| a.site != 10);
        book.birth(88, 9, 24, 42);
        let mut e = Entry {
            handle: 88,
            ..ENTRY_EMPTY
        };
        let mut crew = [0; 5];
        let mut used = 0;
        book.publish(
            30,
            |b| {
                b.ty = 11;
                true
            },
            |_, _| None,
            |b, mark| {
                let m = mark.unwrap();
                assert_eq!((m.site, m.role), (20, BATTLE));
                e.publish_birth(m.owner, m.plan_id, m.role, 30, || {
                    register(&mut crew, &mut used, 5, b.h)
                });
            },
        );
        assert_eq!(e.op, OP_POST);
        e.rebind_post(crew[..used].contains(&88), 30, 36);
        assert_eq!((e.op, e.plan_id), (OP_POST, ask.plan_id));
        assert!(!e.transfer(OP_IVAN, 30, 36));
        assert_eq!(book.asks()[1].count, 1);
    }

    #[test]
    fn planned_fv_waits_and_only_owner_can_finish() {
        let mut e = ENTRY_EMPTY;
        e.attach(OP_SNIPER, 31, 2, 90);
        for op in [OP_POOL, OP_STEAL, OP_MEND, OP_AA, OP_CREW, OP_RESERVE] {
            assert!(!e.transfer(op, 90, 95));
        }
        assert!(!e.finish(OP_AA, 90, 95));
        assert!(e.finish(OP_SNIPER, 90, 96));
        assert_eq!((e.op, e.plan_id, e.role), (OP_POOL, 0, 0));
        assert!(e.transfer(OP_AA, 90, 97));
    }

    #[test]
    fn alarm_and_repair_restore_original_plan() {
        let mut e = ENTRY_EMPTY;
        e.attach(OP_PUSH, 72, 4, 30);
        assert!(e.borrow(ALARM, 180, 30, 31));
        assert!(!e.borrow(SERVICE, 500, 30, 32));
        assert!(!e.return_due(179, 0));
        assert!(e.return_due(180, 0));
        assert_eq!((e.op, e.plan_id, e.role), (OP_PUSH, 72, 4));
        assert!(e.borrow(SERVICE, 400, 30, 181));
        assert!(!e.return_due(182, ALARM));
        assert!(e.return_due(190, SERVICE));
        assert_eq!((e.op, e.plan_id, e.role), (OP_PUSH, 72, 4));
        assert!(e.borrow(ALARM, 600, 30, 200));
        assert!(e.return_due(201, ALARM));
        assert_eq!(e.op, OP_PUSH);
    }

    #[test]
    fn stale_task_after_delayed_publication() {
        let mut e = ENTRY_EMPTY;
        e.attach(OP_HOME, 44, 3, 45);
        assert!(!e.transfer(OP_HOME, 0, 46));
        assert_eq!(e.joined, 45);
        assert!(!e.transfer(OP_FRONT, 45, 46));
        assert!(e.transfer(OP_HOME, 45, 46));
        e.attach(OP_SNIPER, 45, 4, 90);
        assert!(!e.transfer(OP_POOL, 90, 91));
        assert!(!e.borrow(ALARM, 200, 90, 91));
        e.attach(OP_POST, 46, 1, 120);
        assert!(!e.borrow(ALARM, 200, 120, 121));
    }
}
