//! Seat-local unit queue. Marks stay in submission order even across seq wrap.
//! Each plan row represents one requested role/type. Callers already subtract
//! live units (including riders) when reporting their shortage.
use super::prod_logic::{Ask, debit};

#[derive(Clone, Copy, Default)]
pub struct Mark {
    pub seq: u32,
    pub ask_id: u32,
    pub plan_id: u32,
    pub role: u8,
    pub owner: u8,
    pub house: i64,
    pub kind: u8,
    pub factory: i64,
    pub exit: i64,
    pub ty: i64,
    pub issued: i32,
    pub deadline: i32,
    pub progress: i64,
    pub paused: bool,
    pub ready: bool,
    pub gone: bool,
}

pub struct Ledger {
    rows: [Ask; 64],
    len: usize,
    serial: u32,
    pub marks: [Mark; 128],
    pub used: usize,
    seq: u32,
    #[cfg(not(feature = "play"))]
    pub full: u32,
}

impl Ledger {
    pub const EMPTY: Self = Self {
        rows: [Ask {
            id: 0,
            plan_id: 0,
            missing: 0,
            role: 0,
            site: 0,
            ty: 0,
            count: 0,
            priority: 0,
            op: 0,
            until: 0,
        }; 64],
        len: 0,
        serial: 0,
        used: 0,
        seq: 0,
        marks: [Mark {
            seq: 0,
            ask_id: 0,
            plan_id: 0,
            role: 0,
            owner: 0,
            house: 0,
            kind: 0,
            factory: 0,
            exit: 0,
            ty: 0,
            issued: 0,
            deadline: 0,
            progress: 0,
            paused: false,
            ready: false,
            gone: false,
        }; 128],
        #[cfg(not(feature = "play"))]
        full: 0,
    };

    pub fn asks(&self) -> &[Ask] {
        &self.rows[..self.len]
    }

    pub fn retain(&mut self, keep: impl Fn(&Ask) -> bool) -> i32 {
        let mut dropped = 0;
        let mut n = 0;
        for i in 0..self.len {
            let a = self.rows[i];
            if keep(&a) {
                self.rows[n] = a;
                n += 1;
            } else {
                dropped += i32::from(a.count > 0);
                for m in &mut self.marks[..self.used] {
                    if m.ask_id == a.id {
                        m.ask_id = 0;
                        m.plan_id = 0;
                        m.owner = 0;
                        m.role = 0;
                    }
                }
            }
        }
        self.len = n;
        dropped
    }

    pub fn refresh(
        &mut self,
        op: u8,
        site: i64,
        role: u8,
        ty: i64,
        missing: i32,
        priority: i32,
        frame: i32,
    ) {
        self.retain(|a| a.until > frame);
        let index = self
            .asks()
            .iter()
            .position(|a| (a.op, a.site, a.role, a.ty) == (op, site, role, ty));
        let i = if let Some(i) = index {
            i
        } else {
            if self.len == self.rows.len() || missing <= 0 {
                return;
            }
            loop {
                self.serial = self.serial.wrapping_add(1).max(1);
                if !self
                    .asks()
                    .iter()
                    .any(|a| a.id == self.serial || a.plan_id == self.serial)
                {
                    break;
                }
            }
            let plan_id = self
                .asks()
                .iter()
                .find(|a| a.op == op && a.site == site)
                .map_or(self.serial, |a| a.plan_id);
            let i = self.len;
            self.len += 1;
            self.rows[i] = Ask {
                id: self.serial,
                plan_id,
                role,
                site,
                ty,
                count: 0,
                missing: 0,
                priority,
                op,
                until: 0,
            };
            i
        };
        let a = &mut self.rows[i];
        let pending = self.marks[..self.used]
            .iter()
            .filter(|m| m.ask_id == a.id)
            .count();
        a.missing = missing.max(0);
        a.count = a.missing.saturating_sub(pending as i32).max(0);
        a.priority = priority;
        a.until = frame + 900;
    }

    // No yield between reservation, host submission and commit.
    pub fn reserve(&mut self, id: u32, ty: i64, frame: i32) -> bool {
        if self.used == self.marks.len() {
            #[cfg(not(feature = "play"))]
            {
                self.full += 1;
            }
            return false;
        }
        id == 0
            || self
                .asks()
                .iter()
                .any(|a| a.id == id && a.ty == ty && a.count > 0 && a.until > frame)
    }

    pub fn commit(&mut self, house: i64, kind: u8, ty: i64, id: u32, frame: i32) {
        loop {
            self.seq = self.seq.wrapping_add(1).max(1);
            if !self.marks[..self.used]
                .iter()
                .any(|m| m.seq == self.seq && m.house == house)
            {
                break;
            }
        }
        let mut m = Mark {
            seq: self.seq,
            house,
            kind,
            ty,
            issued: frame,
            deadline: frame + 900,
            progress: -1,
            ..Mark::default()
        };
        if debit(&mut self.rows[..self.len], id, ty, frame, true) {
            let a = self.asks().iter().find(|a| a.id == id).unwrap();
            m.ask_id = id;
            m.plan_id = a.plan_id;
            m.role = a.role;
            m.owner = a.op;
        }
        self.marks[self.used] = m;
        self.used += 1;
    }

    pub fn remove(&mut self, i: usize) -> Mark {
        let m = self.marks[i];
        self.marks.copy_within(i + 1..self.used, i);
        self.used -= 1;
        m
    }

    // Only a complete host read is evidence of disappearance. A head
    // leaving the queue may have a birth awaiting the next publication.
    pub fn observe(&mut self, kind: u8, q: [i64; 4], paused: bool, factory: i64, frame: i32) {
        let [ty, progress, ready, queued] = q;
        let mut head = false;
        let mut waiting = queued;
        let mut i = 0;
        while i < self.used {
            let m = &mut self.marks[i];
            if m.kind != kind || m.issued > frame {
                i += 1;
                continue;
            }
            if m.gone {
                if frame >= m.deadline {
                    let old = self.remove(i);
                    if let Some(a) = self.rows[..self.len]
                        .iter_mut()
                        .find(|a| a.id == old.ask_id && a.until > frame)
                    {
                        let pending = self.marks[..self.used]
                            .iter()
                            .filter(|m| m.ask_id == a.id)
                            .count();
                        a.count = (a.count + 1).min((a.missing - pending as i32).max(0));
                    }
                    continue;
                }
            } else if !head && m.ty == ty {
                head = true;
                if m.factory != factory {
                    m.factory = factory;
                    m.exit = 0;
                }
                m.paused = paused;
                m.ready = ready != 0;
                if m.ready {
                    m.deadline = frame + 150;
                } else if paused || m.progress != progress || frame >= m.deadline {
                    m.deadline = frame + 900;
                }
                m.progress = progress;
            } else if waiting > 0
                && (head
                    || m.progress < 0
                        && !self.marks[i + 1..self.used]
                            .iter()
                            .any(|n| n.kind == kind && n.ty == ty && !n.gone))
            {
                waiting -= 1;
            } else {
                let m = &mut self.marks[i];
                m.gone = true;
                m.paused = false;
                m.deadline = frame + 150;
            }
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn issue(b: &mut Ledger, id: u32, frame: i32) {
        assert!(b.reserve(id, 11, frame));
        b.commit(42, 2, 11, id, frame);
    }

    #[test]
    fn shared_roles_distinct_sites_and_refresh() {
        let mut b = Ledger::EMPTY;
        b.refresh(10, 100, 1, 11, 2, 30, 0);
        b.refresh(10, 100, 2, 12, 1, 30, 0);
        b.refresh(10, 200, 1, 11, 2, 30, 0);
        let a = b.asks();
        assert_eq!(a[0].plan_id, a[1].plan_id);
        assert_ne!(a[0].plan_id, a[2].plan_id);
        let id = a[0].id;
        issue(&mut b, id, 1);
        b.refresh(10, 100, 1, 11, 2, 40, 2);
        assert_eq!(b.asks()[0].count, 1);
        issue(&mut b, id, 3);
        assert!(!b.reserve(id, 11, 4));
        b.retain(|a| a.site != 100);
        assert_eq!(b.used, 2);
        assert_eq!(b.marks[0].plan_id, 0);
        assert_eq!(b.marks[1].ask_id, 0);
        assert!(!b.reserve(id, 11, 5));
    }

    #[test]
    fn pause_rebind_blocked_exit_and_rejection() {
        let mut b = Ledger::EMPTY;
        b.refresh(10, 100, 1, 11, 1, 30, 0);
        let id = b.asks()[0].id;
        issue(&mut b, id, 1);
        b.observe(2, [11, 3, 0, 0], true, 15, 10);
        let seq = b.marks[0].seq;
        b.observe(2, [11, 3, 0, 0], true, 15, 920);
        assert!(b.marks[0].paused);
        b.observe(2, [11, 4, 0, 0], false, 16, 950);
        assert_eq!((b.marks[0].seq, b.marks[0].factory, b.used), (seq, 16, 1));
        assert!(!b.marks[0].paused);
        b.observe(2, [11, 100, 1, 0], false, 16, 960);
        b.observe(2, [11, 100, 1, 0], false, 16, 1200);
        assert_eq!(b.marks[0].deadline, 1350);
        b.refresh(10, 100, 1, 11, 1, 30, 1201);
        let id = b.asks()[0].id;
        issue(&mut b, id, 1202);
        b.observe(2, [0; 4], false, 0, 1210);
        b.observe(2, [0; 4], false, 0, 1359);
        assert_eq!(b.asks()[0].count, 0);
        b.observe(2, [0; 4], false, 0, 1360);
        assert_eq!(b.used, 0);
        assert_eq!(b.asks()[0].count, 1);
    }

    #[test]
    fn full_queue_never_overwrites_and_plan_wrap_skips_live() {
        let mut b = Ledger::EMPTY;
        b.refresh(1, 0, 0, 11, 1, 30, 0);
        b.serial = u32::MAX;
        b.refresh(2, 0, 0, 11, 1, 30, 0);
        assert_eq!(b.asks()[1].plan_id, 2);
        for i in 0..128 {
            issue(&mut b, 0, i);
        }
        assert!(!b.reserve(1, 11, 129));
        assert_eq!(b.marks[0].seq, 1);
        assert_eq!(b.asks()[0].count, 1);
    }
}
