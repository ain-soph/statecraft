//! Seat-local unit queue. Marks stay in submission order even across seq wrap.
//! Each plan row represents one requested role/type. Callers already subtract
//! live units (including riders) when reporting their shortage.
use super::prod_logic::{Ask, debit};

const PUBLICATION_GRACE: i32 = 150;

#[derive(Clone, Copy, Default)]
pub struct Mark {
    pub seq: u32,
    pub ask_id: u32,
    pub plan_id: u32,
    pub role: u8,
    pub owner: u8,
    pub site: i64,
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

#[derive(Clone, Copy)]
pub struct Birth {
    pub h: i64,
    pub producer: i64,
    pub producer_missing: bool,
    pub frame: i32,
    pub house: i64,
    pub ty: i64,
    pub cell: i64,
    pub clone: bool,
    pub vats: [i64; 4],
    pub attempts: u8,
    #[cfg(not(feature = "play"))]
    pub visible: i32,
}
impl Birth {
    const EMPTY: Self = Self {
        h: 0,
        producer: 0,
        producer_missing: false,
        frame: 0,
        house: 0,
        ty: 0,
        cell: 0,
        clone: false,
        vats: [0; 4],
        attempts: 0,
        #[cfg(not(feature = "play"))]
        visible: -1,
    };
}

const TWIN_SLOTS: usize = 4;

pub struct Ledger {
    births: [Birth; 128],
    nbirth: usize,
    twins: [Option<(i32, Mark, i64)>; TWIN_SLOTS],
    uncertain_until: i32,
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
        births: [Birth::EMPTY; 128],
        nbirth: 0,
        twins: [None; TWIN_SLOTS],
        uncertain_until: -1,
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
            member_until: 0,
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
            site: 0,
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

    pub fn birth(&mut self, h: i64, producer: i64, frame: i32, house: i64) {
        if h == 0
            || (self.used == 0
                && !self
                    .twins
                    .iter()
                    .flatten()
                    .any(|(f, _, _)| (0..=150).contains(&(frame - f))))
            || self.births[..self.nbirth].iter().any(|b| b.h == h)
        {
            return;
        }
        if self.nbirth == self.births.len() {
            #[cfg(not(feature = "play"))]
            {
                self.full += 1;
            }
            return;
        }
        self.births[self.nbirth] = Birth {
            h,
            producer,
            frame,
            house,
            ..Birth::EMPTY
        };
        self.nbirth += 1;
    }

    // A producer identifies the factory, never a second queue completion
    // for the same factory in the same frame.
    fn primary(
        &mut self,
        b: Birth,
        distance: &mut impl FnMut(i64, i64) -> Option<i64>,
    ) -> Option<Mark> {
        let mut best = None;
        let mut rank = i64::MAX;
        let mut tied = false;
        for (i, m) in self.marks[..self.used].iter().enumerate() {
            if m.ty != b.ty || m.house != b.house || m.issued >= b.frame {
                continue;
            }
            // A complete queue read bounds the birth time. The grace period
            // lets an earlier callback reach publication, but a later birth
            // can belong to a new order of the same type.
            if m.gone && b.frame > m.deadline - PUBLICATION_GRACE {
                continue;
            }
            if m.paused {
                if m.factory == 0 || b.producer == 0 || b.producer == m.factory {
                    return None;
                }
                continue;
            }
            let score = if b.producer != 0 && m.factory == b.producer {
                0
            } else if m.factory == 0 && b.producer != 0 {
                // A real producer, but the category queue exposes no factory.
                40
            } else if m.factory == 0 {
                // No source or exit. Require an observed completed head and
                // never skip an earlier same-type slot to resolve uncertainty.
                if m.progress < 0
                    || !(m.ready || m.gone)
                    || b.frame <= self.uncertain_until
                    || self.twins.iter().flatten().any(|(f, t, _)| {
                        t.ty == b.ty && t.house == b.house && (0..=150).contains(&(b.frame - f))
                    })
                {
                    continue;
                }
                41
            } else if b.producer != 0 || m.exit == 0 {
                continue;
            } else if let Some(d) = distance(m.exit, b.cell).filter(|&d| d <= 36) {
                1 + d
            } else {
                continue;
            };
            if score < rank {
                best = Some((i, m.factory));
                rank = score;
                tied = false;
            } else if score == rank && best.is_some_and(|(_, f)| f != m.factory) {
                tied = true;
            }
        }
        if tied {
            return None;
        }
        best.map(|(i, _)| self.remove(i))
    }

    pub fn publish(
        &mut self,
        frame: i32,
        mut inspect: impl FnMut(&mut Birth) -> bool,
        mut distance: impl FnMut(i64, i64) -> Option<i64>,
        mut attach: impl FnMut(Birth, Option<Mark>),
    ) {
        #[cfg(all(not(feature = "play"), target_arch = "wasm32"))]
        if self.full != 0 {
            crate::earmark_log::missing("overflow", 0, i64::from(self.full));
            self.full = 0;
        }
        let n = self.nbirth;
        let earliest = self.births[..n]
            .iter()
            .map(|b| b.frame)
            .min()
            .unwrap_or(frame);
        for slot in &mut self.twins {
            if slot.is_some_and(|(f, _, _)| earliest - f > 150) {
                *slot = None;
            }
        }
        if n == 0 {
            return;
        }
        self.births[..n].sort_unstable_by_key(|b| (b.frame, b.h));
        // Resolve producers first. A vat may have the lower handle.
        for i in 0..n {
            let b = &mut self.births[i];
            if b.frame > frame {
                continue;
            }
            b.clone = false;
            b.attempts += 1;
            if !inspect(b) {
                b.ty = 0;
            }
            #[cfg(not(feature = "play"))]
            if b.ty != 0 && b.visible < 0 {
                b.visible = frame;
            }
        }
        for i in 0..n {
            let b = self.births[i];
            if b.frame > frame || b.ty == 0 || b.h == 0 {
                continue;
            }
            // A destroyed building can spawn infantry on its death frame.
            // Keep its callback handle for diagnostics. It cannot establish
            // completion of a category queue or fill a vat slot.
            if b.producer_missing {
                self.births[i].h = 0;
                attach(Birth { attempts: 2, ..b }, None);
                continue;
            }
            if b.clone {
                let mut possible = self.twins.iter().enumerate().filter(|(_, slot)| {
                    slot.is_some_and(|(f, m, vat)| {
                        (0..=150).contains(&(b.frame - f))
                            && m.ty == b.ty
                            && m.house == b.house
                            && (b.producer == 0 || vat == b.producer || vat < 0)
                    })
                });
                if let Some((j, &Some((_, m, _)))) = possible.next() {
                    if possible.next().is_none()
                        && b.frame > self.uncertain_until
                        && !self.births[..n].iter().any(|other| {
                            other.h != 0
                                && !other.clone
                                && other.ty == b.ty
                                && other.frame == b.frame
                        })
                    {
                        self.twins[j] = None;
                        attach(b, Some(m));
                        self.births[i].h = 0;
                    }
                }
                continue;
            }
            if !self.marks[..self.used]
                .iter()
                .any(|m| m.ty == b.ty && m.issued < b.frame)
            {
                self.births[i].h = 0;
                attach(Birth { attempts: 2, ..b }, None);
                continue;
            }
            let m = self.primary(b, &mut distance);
            attach(b, m);
            if let Some(m) = m {
                if m.plan_id != 0 {
                    self.member(m.plan_id, m.owner, m.role, m.ty, frame);
                }
                self.births[i].h = 0;
                let mut remaining = b.vats;
                for c in &mut self.births[..n] {
                    if c.h != 0
                        && !c.producer_missing
                        && c.frame == b.frame
                        && c.ty == b.ty
                        && c.house == b.house
                        && (c.clone || c.producer == 0 || c.producer == b.producer)
                    {
                        // Unknown second exit cannot establish another completion.
                        let source = remaining.iter_mut().find(|v| **v > 0 && **v == c.producer);
                        if let Some(vat) = source.filter(|_| c.clone) {
                            *vat = 0;
                            attach(*c, Some(m));
                        } else {
                            attach(Birth { attempts: 2, ..*c }, None);
                        }
                        c.h = 0;
                    }
                }
                for vat in remaining.into_iter().filter(|&v| m.kind == 2 && v != 0) {
                    if let Some(slot) = self
                        .twins
                        .iter_mut()
                        .find(|slot| slot.is_none())
                        .filter(|_| vat > 0)
                    {
                        *slot = Some((b.frame, m, vat));
                    } else {
                        // An untracked primary makes later singleton matches unsafe.
                        self.uncertain_until = self.uncertain_until.max(b.frame + 150);
                        #[cfg(not(feature = "play"))]
                        {
                            self.full += 1;
                        }
                    }
                }
            }
        }
        let mut keep = 0;
        for i in 0..n {
            let b = self.births[i];
            if b.clone && b.h != 0 && b.ty != 0 {
                attach(b, None);
            }
            #[cfg(all(not(feature = "play"), target_arch = "wasm32"))]
            if b.h != 0 && b.attempts >= 2 && b.ty == 0 {
                crate::earmark_log::missing("unseen", b.h, 0);
            }
            if b.h != 0 && b.attempts < 2 {
                self.births[keep] = b;
                keep += 1;
            }
        }
        self.nbirth = keep;
    }

    /// Only one primary and one new unit may qualify per type and vat.
    /// Each vat can contribute at most one companion to this completion.
    pub fn infer_visible(
        &mut self,
        owner: u8,
        frame: i32,
        candidates: impl Iterator<Item = (i64, i64, i64)> + Clone,
        mut attach: impl FnMut(Birth, Mark),
    ) {
        if frame <= self.uncertain_until {
            return;
        }
        for i in 0..TWIN_SLOTS {
            let Some((born, m, vat)) = self.twins[i] else {
                continue;
            };
            if vat <= 0
                || m.owner != owner
                || m.plan_id == 0
                || !(0..=150).contains(&(frame - born))
            {
                continue;
            }
            if self.twins.iter().enumerate().any(|(j, t)| {
                j != i
                    && t.is_some_and(|(f, other, v)| {
                        other.ty == m.ty
                            && other.house == m.house
                            && (v == vat || v < 0)
                            && (0..=150).contains(&(frame - f))
                    })
            }) {
                continue;
            }
            let mut matching = candidates
                .clone()
                .filter(|&(_, ty, v)| ty == m.ty && v == vat);
            let Some((h, _, _)) = matching.next() else {
                continue;
            };
            if matching.next().is_some() {
                continue;
            }
            self.twins[i] = None;
            attach(
                Birth {
                    h,
                    frame: born,
                    house: m.house,
                    ty: m.ty,
                    clone: true,
                    #[cfg(not(feature = "play"))]
                    visible: frame,
                    ..Birth::EMPTY
                },
                m,
            );
        }
    }

    pub fn forget_birth(&mut self, h: i64) {
        if let Some(i) = self.births[..self.nbirth].iter().position(|b| b.h == h) {
            self.nbirth -= 1;
            self.births[i] = self.births[self.nbirth];
        }
    }

    pub fn factory_lost(&mut self, h: i64) {
        for m in &mut self.marks[..self.used] {
            if m.factory == h && !m.gone {
                // No new producer is trusted until the queue has been reread.
                m.paused = true;
                m.exit = 0;
            }
        }
    }

    /// Preserve plan identity independently of the deadline for bidding.
    pub fn member(&mut self, plan: u32, owner: u8, role: u8, ty: i64, frame: i32) -> bool {
        let Some(a) = self.rows[..self.len]
            .iter_mut()
            .find(|a| (a.plan_id, a.op, a.role, a.ty) == (plan, owner, role, ty))
        else {
            return false;
        };
        a.member_until = frame + 150;
        true
    }

    /// Recompute from live records, so cancellation, expiry and consumption
    /// release capacity without a second counter to reconcile.
    pub fn reserved(
        &self,
        owner: u8,
        site: i64,
        role: u8,
        ty: i64,
        frame: i32,
        vats: usize,
    ) -> usize {
        let belongs =
            |m: &Mark| m.plan_id != 0 && (m.owner, m.site, m.role, m.ty) == (owner, site, role, ty);
        let pending = self.marks[..self.used]
            .iter()
            .filter(|m| belongs(m))
            .count();
        let late = self
            .twins
            .iter()
            .flatten()
            .filter(|(f, m, _)| belongs(m) && (0..=150).contains(&(frame - f)))
            .count();
        pending * (1 + vats) + late.min(vats)
    }

    pub fn awaiting(&self, h: i64, ty: i64, frame: i32) -> bool {
        (self.marks[..self.used]
            .iter()
            .any(|m| m.ty == ty && m.plan_id != 0 && m.issued < frame)
            || self
                .twins
                .iter()
                .flatten()
                .any(|(f, m, _)| m.ty == ty && m.plan_id != 0 && (0..=150).contains(&(frame - f))))
            && !self.births[..self.nbirth].iter().any(|b| b.h == h)
    }

    pub fn asks(&self) -> &[Ask] {
        &self.rows[..self.len]
    }

    /// Closing the training gate does not cancel work already accepted.
    pub fn stop_training(&mut self, keep: impl Fn(&Ask) -> bool) -> i32 {
        let mut n = 0;
        for a in &mut self.rows[..self.len] {
            if !keep(a) {
                n += i32::from(a.count > 0);
                a.count = 0;
                a.missing = 0;
            }
        }
        n
    }

    /// A refresh deadline stops bidding. Only explicit cancellation
    /// demotes a submitted slot, even if a hold spans several deadlines.
    pub fn expire(&mut self, frame: i32) {
        let mut n = 0;
        for i in 0..self.len {
            let a = self.rows[i];
            if a.until > frame
                || a.member_until > frame
                || self.marks[..self.used].iter().any(|m| m.ask_id == a.id)
            {
                if n != i {
                    self.rows[n] = a;
                }
                n += 1;
            } else {
                #[cfg(all(not(feature = "play"), target_arch = "wasm32"))]
                crate::earmark_log::ask_end(&a, frame);
            }
        }
        self.len = n;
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
                for slot in &mut self.twins {
                    if slot.is_some_and(|(_, m, _)| m.ask_id == a.id) {
                        *slot = None;
                    }
                }
                for m in &mut self.marks[..self.used] {
                    if m.ask_id == a.id {
                        #[cfg(all(not(feature = "play"), target_arch = "wasm32"))]
                        crate::earmark_log::order("cancel", m);
                        m.ask_id = 0;
                        m.plan_id = 0;
                        m.owner = 0;
                        m.site = 0;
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
        self.expire(frame);
        let index = self
            .asks()
            .iter()
            .position(|a| (a.op, a.site, a.role, a.ty) == (op, site, role, ty));
        let i = if let Some(i) = index {
            i
        } else {
            if self.len == self.rows.len() || missing <= 0 {
                #[cfg(not(feature = "play"))]
                if missing > 0 {
                    self.full += 1;
                }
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
                member_until: 0,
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
            m.site = a.site;
        }
        #[cfg(all(not(feature = "play"), target_arch = "wasm32"))]
        crate::earmark_log::order("issue", &m);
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
                    let active = self.rows[..self.len]
                        .iter_mut()
                        .find(|a| a.id == old.ask_id && a.until > frame);
                    let _count = if let Some(a) = active {
                        let pending = self.marks[..self.used]
                            .iter()
                            .filter(|m| m.ask_id == a.id)
                            .count();
                        a.count = (a.count + 1).min((a.missing - pending as i32).max(0));
                        a.count
                    } else {
                        -1
                    };
                    #[cfg(all(not(feature = "play"), target_arch = "wasm32"))]
                    crate::earmark_log::expired(&old, _count);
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
                m.deadline = frame + PUBLICATION_GRACE;
            }
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inspect(b: &mut Birth) -> bool {
        b.ty = 11;
        b.cell = 100;
        b.vats[0] = 99;
        b.clone = b.producer == 99;
        true
    }

    #[test]
    fn expired_order_restores_only_remaining_demand_and_preserves_live_plan() {
        let mut b = Ledger::EMPTY;
        b.refresh(10, 17, 2, 11, 2, 30, 0);
        issue(&mut b, 1, 1);
        issue(&mut b, 1, 2);
        b.observe(2, [0; 4], false, 0, 10);
        b.refresh(10, 17, 2, 11, 1, 30, 20);
        b.observe(2, [0; 4], false, 0, 159);
        assert_eq!((b.used, b.asks()[0].count), (2, 0));
        for frame in [160, 161] {
            b.observe(2, [0; 4], false, 0, frame);
            assert_eq!((b.used, b.asks()[0].count), (0, 1));
        }
        assert!(b.member(1, 10, 2, 11, 900));
        b.expire(920);
        assert!(!b.reserve(1, 11, 920));
        b.refresh(10, 17, 2, 11, 1, 30, 921);
        assert_eq!((b.asks().len(), b.asks()[0].plan_id), (1, 1));
        issue(&mut b, 1, 922);
        assert!(!b.reserve(1, 11, 923));
        b.expire(1821);
        assert_eq!(b.asks().len(), 1);
        b.observe(2, [0; 4], false, 0, 1822);
        b.observe(2, [0; 4], false, 0, 1972);
        assert_eq!(b.asks()[0].count, 0);
        b.expire(1972);
        assert!(b.asks().is_empty());
    }

    #[test]
    fn lost_producer_does_not_consume_the_surviving_queue() {
        for same_publication in [false, true] {
            let mut book = Ledger::EMPTY;
            book.refresh(10, 17, 1, 11, 1, 30, 0);
            issue(&mut book, 1, 1);
            book.observe(2, [11, 40, 0, 0], false, 0, 15);
            book.birth(12, 919, 28, 42);
            let mut hits = Vec::new();
            let mut publish = |book: &mut Ledger, frame| {
                book.publish(frame, |b| {
                    b.ty = 11;
                    b.producer_missing = b.producer == 919;
                    true
                }, |_, _| None, |b, m| hits.push((b.h, b.producer, m.map(|m| m.seq))));
            };
            if !same_publication {
                publish(&mut book, 30);
                assert_eq!(book.used, 1);
            }
            book.birth(13, 0, 37, 42);
            book.observe(2, [0; 4], false, 0, 45);
            publish(&mut book, 60);
            assert_eq!(hits, [(12, 919, None), (13, 0, Some(1))]);
            assert_eq!(book.used, 0);
        }
    }

    #[test]
    fn nearest_exit_beats_fifo_but_missing_exit_has_no_distance() {
        let mut b = Ledger::EMPTY;
        issue(&mut b, 0, 1);
        issue(&mut b, 0, 2);
        b.marks[0].factory = 7;
        b.marks[1].factory = 8;
        b.marks[1].exit = 101;
        b.birth(21, 0, 30, 42);
        b.publish(
            31,
            inspect,
            |exit, _| {
                assert_ne!(exit, 0);
                Some(1)
            },
            |_, m| assert_eq!(m.unwrap().seq, 2),
        );
        assert_eq!(b.marks[0].seq, 1);
    }

    #[test]
    fn unknown_exit_needs_confirmation_and_overflow_never_consumes() {
        let mut b = Ledger::EMPTY;
        b.refresh(10, 17, 2, 11, 1, 30, 0);
        issue(&mut b, 1, 1);
        b.birth(21, 0, 30, 42);
        b.publish(31, inspect, |_, _| None, |_, m| assert!(m.is_none()));
        assert_eq!(b.used, 1);
        b.publish(
            61,
            inspect,
            |_, _| None,
            |e, m| assert!(m.is_none() && e.attempts == 2),
        );
        assert_eq!((b.used, b.nbirth), (1, 0));
        for h in 1..=129 {
            b.birth(h, 7, 65, 42);
        }
        assert_eq!(b.nbirth, 128);
        assert!(b.awaiting(129, 11, 66));
        b.forget_birth(1);
        assert_eq!((b.nbirth, b.used), (127, 1));
    }

    #[test]
    fn factory_transfer_rechecks_head_before_rebinding() {
        let mut b = Ledger::EMPTY;
        issue(&mut b, 0, 1);
        issue(&mut b, 0, 2);
        b.observe(2, [11, 30, 0, 1], false, 7, 10);
        b.factory_lost(7);
        b.birth(21, 7, 30, 42);
        b.publish(31, inspect, |_, _| None, |_, m| assert!(m.is_none()));
        assert_eq!(b.used, 2);
        b.forget_birth(21);
        b.observe(2, [11, 40, 0, 1], false, 8, 32);
        b.birth(22, 8, 40, 42);
        b.publish(
            41,
            inspect,
            |_, _| None,
            |_, m| assert_eq!(m.unwrap().seq, 1),
        );
        assert_eq!(b.used, 1);
    }

    #[test]
    fn consecutive_infantry_without_vats_complete_inside_clone_window() {
        let mut book = Ledger::EMPTY;
        let mut completed = Vec::new();
        for (issued, born, h) in [(45, 136, 1825), (165, 256, 1827)] {
            issue(&mut book, 0, issued);
            book.observe(2, [11, 40, 0, 1], false, 0, issued + 15);
            book.observe(2, [0; 4], false, 0, born + 1);
            book.birth(h, 0, born, 42);
            book.publish(
                born + 14,
                |b| {
                    b.ty = 11;
                    true
                },
                |_, _| None,
                |b, mark| completed.push((b.h, mark.map(|m| m.seq))),
            );
        }
        assert_eq!(completed, [(1825, Some(1)), (1827, Some(2))]);
        assert_eq!(book.used, 0);
    }

    #[test]
    fn missing_vat_event_requires_unique_companion_and_preserves_next_order() {
        let mut b = Ledger::EMPTY;
        b.refresh(10, 17, 2, 11, 2, 30, 0);
        issue(&mut b, 1, 1);
        issue(&mut b, 0, 2);
        b.birth(689, 7, 196, 42);
        b.publish(
            210,
            inspect,
            |_, _| None,
            |_, m| assert_eq!(m.unwrap().seq, 1),
        );
        let one = || [(690, 11, 99)].into_iter();
        b.infer_visible(7, 210, one(), |_, _| panic!());
        b.infer_visible(
            10,
            210,
            [(690, 11, 99), (691, 11, 99)].into_iter(),
            |_, _| panic!(),
        );
        let mut hit = None;
        b.infer_visible(10, 210, one(), |c, m| hit = Some((c.h, c.clone, m.seq)));
        assert_eq!(hit, Some((690, true, 1)));
        b.infer_visible(10, 210, one(), |_, _| panic!());
        assert_eq!((b.used, b.marks[0].seq), (1, 2));
    }

    fn primary_at(b: &mut Ledger, f: i32, vat: i64) {
        issue(b, 1, f - 1);
        b.birth(1000 + i64::from(f), 7, f, 42);
        b.publish(
            f,
            |e| {
                inspect(e);
                e.vats[0] = vat;
                true
            },
            |_, _| None,
            |_, m| assert!(m.is_some()),
        );
    }

    #[test]
    fn late_companion_without_another_queue_head() {
        for delay in [1, 30, 149, 150, 151] {
            let mut b = Ledger::EMPTY;
            b.refresh(10, 17, 2, 11, 1, 30, 0);
            primary_at(&mut b, 10, 99);
            let f = 10 + delay;
            assert_eq!(b.awaiting(21, 11, f), delay <= 150);
            b.publish(f, inspect, |_, _| None, |_, _| panic!());
            let mut got = None;
            b.infer_visible(10, f, [(21, 11, 99)].into_iter(), |_, m| got = Some(m.seq));
            assert_eq!(got, (delay <= 150).then_some(1));
            assert_eq!(b.used, 0);
        }
    }

    #[test]
    fn consecutive_primaries_keep_independent_vat_evidence() {
        let mut b = Ledger::EMPTY;
        b.refresh(10, 17, 2, 11, 3, 30, 0);
        primary_at(&mut b, 10, 99);
        primary_at(&mut b, 20, 98);
        issue(&mut b, 1, 21);
        let mut hits = Vec::new();
        b.infer_visible(10, 30, [(23, 11, 98), (24, 11, 99)].into_iter(), |e, m| {
            hits.push((e.h, m.seq))
        });
        assert_eq!(hits, [(24, 1), (23, 2)]);
        assert_eq!((b.used, b.marks[0].seq), (1, 3));
    }

    #[test]
    fn ambiguous_vats_or_primaries_never_guess() {
        for vats in [[99, 99], [-1, -1]] {
            let mut b = Ledger::EMPTY;
            b.refresh(10, 17, 2, 11, 2, 30, 0);
            primary_at(&mut b, 10, vats[0]);
            primary_at(&mut b, 20, vats[1]);
            b.infer_visible(10, 30, [(21, 11, 99)].into_iter(), |_, _| panic!());
            assert_eq!(b.used, 0);
        }
    }

    #[test]
    fn reserved_places_follow_orders_and_release_on_cancel_or_timeout() {
        let mut b = Ledger::EMPTY;
        b.refresh(10, 17, 2, 11, 1, 30, 0);
        let places = |b: &Ledger, f| b.reserved(10, 17, 2, 11, f, 3);
        assert_eq!(places(&b, 1), 0);
        issue(&mut b, 1, 2);
        assert_eq!(places(&b, 3), 4);
        assert_eq!(b.reserved(10, 18, 2, 11, 3, 3), 0);
        assert_eq!(b.reserved(10, 17, 2, 11, 3, 0), 1);
        b.observe(2, [0; 4], false, 0, 4);
        assert_eq!(places(&b, 153), 4);
        b.observe(2, [0; 4], false, 0, 154);
        assert_eq!(places(&b, 154), 0);
        issue(&mut b, 1, 155);
        b.retain(|_| false);
        assert_eq!(places(&b, 156), 0);
        assert_eq!(b.used, 1);
    }

    #[test]
    fn mixed_callbacks_one_per_vat_keep_next_order() {
        let mut b = Ledger::EMPTY;
        b.refresh(10, 17, 2, 11, 2, 30, 0);
        issue(&mut b, 1, 1);
        issue(&mut b, 1, 2);
        b.birth(21, 7, 30, 42);
        b.birth(22, 99, 30, 42);
        let mut hits = Vec::new();
        b.publish(
            31,
            |e| {
                inspect(e);
                e.vats = [99, 98, 97, 0];
                true
            },
            |_, _| None,
            |e, m| hits.push((e.h, m.unwrap().seq)),
        );
        assert_eq!(b.reserved(10, 17, 2, 11, 31, 3), 6);
        b.infer_visible(10, 31, [(23, 11, 98), (24, 11, 99)].into_iter(), |e, m| {
            hits.push((e.h, m.seq))
        });
        assert_eq!(b.reserved(10, 17, 2, 11, 31, 3), 5);
        assert_eq!(b.reserved(10, 17, 2, 11, 181, 3), 4);
        b.infer_visible(10, 60, [(25, 11, 97)].into_iter(), |e, m| {
            hits.push((e.h, m.seq))
        });
        assert_eq!(hits, [(21, 1), (22, 1), (23, 1), (25, 1)]);
        assert_eq!((b.used, b.marks[0].seq), (1, 2));
    }

    #[test]
    fn twin_capacity_never_overwrites_or_misattributes() {
        let mut b = Ledger::EMPTY;
        b.refresh(10, 17, 2, 11, 6, 30, 0);
        for f in 10..15 {
            primary_at(&mut b, f, 99);
        }
        assert_eq!(b.twins[0].unwrap().1.seq, 1);
        #[cfg(not(feature = "play"))]
        assert_eq!(b.full, 1);
        b.infer_visible(10, 20, [(21, 11, 99)].into_iter(), |_, _| panic!());
        primary_at(&mut b, 200, 99);
        let mut got = None;
        b.infer_visible(10, 201, [(22, 11, 99)].into_iter(), |_, m| {
            got = Some(m.seq)
        });
        assert_eq!(got, Some(6));
    }

    #[test]
    fn offset_vat_birth_cannot_take_following_order() {
        let mut b = Ledger::EMPTY;
        b.refresh(10, 17, 2, 11, 1, 30, 0);
        issue(&mut b, 1, 1);
        issue(&mut b, 0, 2);
        b.birth(21, 7, 28, 42);
        b.publish(
            30,
            inspect,
            |_, _| None,
            |_, m| assert_eq!(m.unwrap().seq, 1),
        );
        b.birth(22, 99, 33, 42);
        let mut clone = 0;
        b.publish(
            60,
            inspect,
            |_, _| None,
            |e, m| {
                assert!(e.clone);
                clone = m.unwrap().seq;
            },
        );
        assert_eq!((clone, b.used, b.marks[0].seq), (1, 1, 2));
    }

    #[test]
    fn closed_vats_keep_accepted_order_only() {
        let mut b = Ledger::EMPTY;
        b.refresh(10, 17, 2, 11, 3, 30, 0);
        let a = b.asks()[0];
        issue(&mut b, a.id, 1);
        assert_eq!(b.stop_training(|r| r.role != 2), 1);
        assert!(!b.reserve(a.id, 11, 2));
        assert_eq!((b.marks[0].site, b.marks[0].plan_id), (17, a.plan_id));
        b.observe(2, [0; 4], false, 0, 3);
        b.observe(2, [0; 4], false, 0, 153);
        assert_eq!(b.asks()[0].count, 0);
    }

    #[test]
    fn late_vat_sighting_uses_previous_completion() {
        let mut b = Ledger::EMPTY;
        b.refresh(10, 17, 2, 11, 1, 30, 0);
        issue(&mut b, 1, 1);
        issue(&mut b, 0, 2);
        b.birth(21, 99, 30, 42);
        b.birth(22, 7, 30, 42);
        b.publish(
            31,
            |e| e.h == 22 && inspect(e),
            |_, _| None,
            |_, m| assert_eq!(m.unwrap().seq, 1),
        );
        let mut matched = 0;
        b.publish(
            61,
            inspect,
            |_, _| None,
            |e, m| {
                assert!(e.clone);
                matched = m.unwrap().seq;
            },
        );
        assert_eq!(matched, 1);
        assert_eq!((b.used, b.marks[0].seq), (1, 2));
    }

    #[test]
    fn paused_then_removed_head_cannot_claim_a_reorder() {
        for producer in [0, 7] {
            let mut book = Ledger::EMPTY;
            book.refresh(10, 17, 1, 11, 2, 30, 0);
            issue(&mut book, 1, 405);
            book.observe(2, [11, 55, 0, 1], true, 0, 495);
            book.observe(2, [0; 4], false, 0, 525);
            issue(&mut book, 1, 525);
            book.observe(2, [11, 100, 1, 1], false, 0, 585);
            book.birth(12, producer, 616, 42);
            let mut hits = Vec::new();
            book.publish(630, inspect, |_, _| None, |_, m| hits.push(m.unwrap().seq));
            assert_eq!(hits, [2]);
            assert_eq!((book.used, book.marks[0].seq), (1, 1));
            book.observe(2, [0; 4], false, 0, 675);
            assert_eq!((book.used, book.asks()[0].count), (0, 1));
        }
    }

    #[test]
    fn delayed_publication_uses_birth_time_at_queue_disappearance() {
        for (born, expected) in [(29, Some(1)), (30, Some(1)), (31, None)] {
            let mut book = Ledger::EMPTY;
            issue(&mut book, 0, 1);
            book.observe(2, [11, 100, 1, 1], false, 0, 15);
            book.observe(2, [0; 4], false, 0, 30);
            book.birth(12, 0, born, 42);
            let mut hits = Vec::new();
            book.publish(60, inspect, |_, _| None, |_, m| hits.push(m.map(|m| m.seq)));
            assert_eq!(hits, [expected]);
        }
    }

    #[test]
    fn held_order_survives_bid_expiry_and_resumes_once() {
        let mut b = Ledger::EMPTY;
        b.refresh(17, 0, 1, 11, 1, 30, 0);
        issue(&mut b, 1, 1);
        b.observe(2, [11, 85, 0, 0], true, 55, 40);
        b.expire(1200);
        b.refresh(17, 0, 1, 11, 1, 30, 1200);
        assert_eq!(b.asks()[0].count, 0);
        b.observe(2, [11, 88, 0, 0], false, 56, 1300);
        assert_eq!(
            (b.marks[0].seq, b.marks[0].factory, b.marks[0].plan_id),
            (1, 56, 1)
        );
    }

    #[test]
    fn twins_preserve_next_order() {
        let mut b = Ledger::EMPTY;
        b.refresh(10, 100, 1, 11, 1, 30, 0);
        b.refresh(11, 0, 2, 11, 1, 50, 0);
        issue(&mut b, 1, 1);
        issue(&mut b, 2, 2);
        b.birth(22, 7, 30, 42);
        b.birth(21, 99, 30, 42);
        b.birth(22, 7, 30, 42);
        let mut owners = [0; 3];
        b.publish(
            31,
            inspect,
            |_, _| None,
            |e, m| owners[(e.h - 21) as usize] = m.unwrap().owner,
        );
        assert_eq!(b.used, 1);
        assert_eq!(b.marks[0].seq, 2);
        b.birth(23, 7, 60, 42);
        b.publish(
            61,
            inspect,
            |_, _| None,
            |e, m| owners[(e.h - 21) as usize] = m.unwrap().owner,
        );
        assert_eq!(owners, [10, 10, 11]);
    }

    #[test]
    fn delayed_publication_orders_ordinary_before_special() {
        let mut b = Ledger::EMPTY;
        b.refresh(11, 0, 2, 11, 1, 50, 0);
        issue(&mut b, 0, 1);
        issue(&mut b, 1, 2);
        b.birth(47, 7, 41, 42);
        b.birth(48, 7, 25, 42);
        let mut result = [(0, 0); 2];
        let mut n = 0;
        b.publish(
            45,
            inspect,
            |_, _| None,
            |e, m| {
                result[n] = (e.h, m.unwrap().owner);
                n += 1;
            },
        );
        assert_eq!(result, [(48, 0), (47, 11)]);
        assert_eq!(b.used, 0);
    }

    #[test]
    fn tied_exits_wait_then_exact_producer_wins() {
        let mut b = Ledger::EMPTY;
        issue(&mut b, 0, 1);
        issue(&mut b, 0, 2);
        b.marks[0].factory = 7;
        b.marks[1].factory = 8;
        b.marks[0].exit = 98;
        b.marks[1].exit = 102;
        b.birth(21, 0, 30, 42);
        b.publish(
            31,
            inspect,
            |_, _| Some(4),
            |e, m| assert!(e.attempts == 1 && m.is_none()),
        );
        assert_eq!(b.used, 2);
        b.publish(
            61,
            inspect,
            |_, _| Some(4),
            |e, m| assert!(e.attempts == 2 && m.is_none()),
        );
        assert_eq!(b.nbirth, 0);
        b.birth(22, 8, 62, 42);
        b.publish(
            63,
            inspect,
            |_, _| None,
            |_, m| assert_eq!(m.unwrap().seq, 2),
        );
        assert_eq!(b.marks[0].seq, 1);
    }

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
        assert_eq!(b.asks()[0].id, id);
        assert!(!b.reserve(id, 11, 1202));
        assert_eq!(b.used, 1);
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
