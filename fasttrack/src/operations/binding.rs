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
// 17-19 reserved for the J lane.
/// ft/d3-anticipate: the second front: home guard units split off to the
/// stand of a second incoming attack (`anticipate`), fighting as the home
/// guard does; back to home defense when that front clears.
pub const OP_FRONT: u8 = 20;
/// ft/y-aa: mobile anti-air (`air_defense`).
pub const OP_AA: u8 = 21;
pub const OPS: usize = 22;
pub const OP_NAMES: [&str; OPS] = [
    "pool", "home", "attack", "harass", "emerg", "reserve", "sniper", "push", "naval", "air",
    "post", "ivan", "steal", "pending", "crew", "mend", "fwdbase", "-", "-", "-", "front", "aa",
];

#[derive(Clone, Copy)]
pub struct Entry {
    pub handle: i64,
    /// Index into `world.own` since the last sync.
    pub idx: u16,
    pub op: u8,
    pub purpose: u8,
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
    idx: 0,
    op: 0,
    purpose: 0,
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

impl Entry {
    pub fn attach(&mut self, to: u8, plan: u32, role: u8, frame: i32) {
        self.op = to;
        self.purpose = to;
        self.plan_id = plan;
        self.role = role;
        self.joined = frame;
        self.epoch = frame;
    }

    pub fn can_take(&self, to: u8, epoch: i32) -> bool {
        self.epoch == epoch
            && self.op != OP_PENDING
            && self.loan_reason == 0
            && (self.plan_id == 0 || self.purpose == to)
    }

    pub fn transfer(&mut self, to: u8, epoch: i32, frame: i32) -> bool {
        if !self.can_take(to, epoch) || frame < epoch {
            return false;
        }
        self.op = to;
        self.joined = frame;
        true
    }

    /// Only the current owner can end a completed assignment.
    pub fn finish(&mut self, owner: u8, epoch: i32, frame: i32) -> bool {
        if self.op != owner || !self.can_take(owner, epoch) || frame < epoch {
            return false;
        }
        self.plan_id = 0;
        self.purpose = OP_POOL;
        self.role = 0;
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
        self.loan_reason = reason;
        self.loan_until = until;
        self.loan_from = if self.op == OP_POOL { OP_HOME } else { self.op };
        self.op = to;
        self.joined = frame;
        true
    }

    pub fn return_due(&mut self, frame: i32, finished: u8) -> bool {
        if self.loan_reason == 0 || (finished != self.loan_reason && frame < self.loan_until) {
            return false;
        }
        self.op = if self.plan_id != 0 {
            self.purpose
        } else {
            self.loan_from
        };
        self.loan_reason = 0;
        self.loan_from = 0;
        self.loan_until = 0;
        self.joined = frame;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
