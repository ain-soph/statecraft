//! Pure factory transitions. A reserve belongs only to the observed head.
pub const COOLDOWN: i32 = 300;

#[derive(Clone, Copy, Default)]
pub struct Head {
    pub ty: i64,
    pub priority: i64,
    pub reserve: bool,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Action {
    Keep,
    Deploy,
    Yield,
    Refund,
    Stock,
}

impl Head {
    pub const EMPTY: Self = Self {
        ty: 0,
        priority: 0,
        reserve: false,
    };

    pub fn observe(&mut self, ty: i64) {
        if self.ty != ty {
            *self = Self::EMPTY;
        }
    }

    pub fn release(self, needed: bool, replacement: i64) -> Action {
        if !self.reserve {
            return Action::Keep;
        }
        if needed || replacement == self.ty {
            Action::Deploy
        } else if replacement != 0 {
            Action::Yield
        } else {
            Action::Keep
        }
    }

    pub fn refundable(self, priority: i64, progress: i64, waiting: bool, frame: i32, cancel_after: i32) -> bool {
        self.ty != 0 && !waiting && frame >= cancel_after && (progress < 50 || self.reserve) && priority > self.priority
    }
}

pub fn affordable(left: i64, cost: i64) -> bool {
    cost > 0 && left >= cost
}

// A partially funded lower bid alone must not cause a cancel/restart loop.
pub fn short(cash: i64, cost: i64, pct: i64) -> bool {
    cash < cost * (100 - pct.clamp(0, 100)) / 100
}

pub fn current(generation: i32, world: i32, released: i32, now: i32) -> bool {
    generation == world && (0..15).contains(&(now - released))
}

pub fn claim<T>(stage: &mut Option<T>, admitted: bool) -> Option<T> {
    if admitted { stage.take() } else { None }
}

#[test]
fn rejected_stage_survives_until_one_claim_in_the_same_generation() {
    let mut work = Some(42);
    for _ in 0..7 {
        assert_eq!(claim(&mut work, false), None);
        assert_eq!(work, Some(42));
    }
    assert!(current(30, 30, 45, 52));
    assert!(!current(30, 31, 45, 52));
    assert!(!current(30, 30, 45, 60));
    assert_eq!(claim(&mut work, true), Some(42));
    assert_eq!(claim(&mut work, true), None);
}

/// Physical availability at allocation, after the planning snapshot.
/// Queued includes the active unit. Construction also requires an empty head.
pub fn available(q: usize, [ty, _, ready, queued]: [i64; 4]) -> bool {
    ready == 0 && queued == 0 && (q >= 2 || ty == 0)
}

#[test]
fn recheck_all_six_queues_before_allocation() {
    for q in 0..6 {
        assert!(available(q, [0; 4]));
        assert!(!available(q, [9, 100, 1, 0]));
        assert!(!available(q, [9, 30, 0, 1]));
        assert_eq!(available(q, [9, 0, 0, 0]), q >= 2);
    }
}

/// New stand-ins are inserted at the cursor, so bound the number examined,
/// not the length of the original plan.
pub fn wall_limit(cursor: usize) -> usize {
    cursor + 4
}

pub fn still_ready(expected: i64, actual: i64, ready: i64, age: i32) -> bool {
    expected != 0 && actual == expected && ready != 0 && (0..15).contains(&age)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocked_wall_yields_without_skipping_inserted_posts() {
        let mut cursor = 0;
        let mut posts: Vec<_> = (0..22).collect();
        let mut seen = vec![];
        while cursor < posts.len() {
            let end = wall_limit(cursor);
            let first = cursor;
            while cursor < posts.len() && cursor < end {
                seen.push(posts[cursor]);
                cursor += 1;
                if cursor == 4 {
                    posts.insert(cursor, 99);
                }
            }
            assert!((1..=4).contains(&(cursor - first)));
        }
        assert_eq!(seen, posts);
    }

    #[test]
    fn placement_requires_the_same_live_ready_head() {
        assert!(still_ready(7, 7, 1, 14));
        assert!(!still_ready(7, 7, 1, 15));
        assert!(!still_ready(7, 8, 1, 1));
        assert!(!still_ready(7, 7, 0, 1));
    }
    #[test]
    fn active_target_needs_its_own_remaining_cost() {
        assert!(!short(350, 700, 50));
        assert!(short(349, 700, 50));
    }
    #[test]
    fn shortage_only_preempts_lower_active_work() {
        let h = Head {
            ty: 8,
            priority: 30,
            reserve: false,
        };
        assert!(!h.refundable(85, 49, false, 299, 300));
        assert!(h.refundable(85, 49, false, 300, 300));
        assert!(!h.refundable(30, 49, false, 300, 300));
        assert!(!h.refundable(85, 50, false, 300, 300));
        assert!(!h.refundable(85, 0, true, 300, 300));
    }
    #[test]
    fn defense_and_power_hold_release_or_yield_then_refill() {
        for ty in [3, 7] {
            let mut h = Head {
                ty,
                priority: 0,
                reserve: true,
            };
            assert_eq!(h.release(false, 0), Action::Keep);
            assert_eq!(h.release(true, 0), Action::Deploy);
            assert_eq!(h.release(false, ty), Action::Deploy);
            assert_eq!(h.release(false, 9), Action::Yield);
            assert!(h.refundable(30, 100, false, 300, 300));
            assert!(!h.refundable(30, 100, false, 299, 300));
            h.observe(9);
            assert!(!h.reserve);
            assert!(!affordable(499, 500));
            assert!(affordable(500, 500));
        }
    }
}

pub const WARM_ROWS: usize = 6;

/// The caller supplies a fresh accumulator on every attempt. Do not expose
/// it until Find reports its terminal page, even after a short or empty page.
pub fn collect_types<T>(
    mut draft: T,
    mut page: impl FnMut(&mut [i64], i64) -> Option<(usize, i64)>,
    mut add: impl FnMut(&mut T, i64) -> Option<()>,
) -> Option<T> {
    let mut buf = [0; 64];
    let mut after = 0;
    loop {
        let (n, next) = page(&mut buf, after)?;
        for &ty in buf.get(..n)? {
            add(&mut draft, ty)?;
        }
        if next == 0 {
            return Some(draft);
        }
        if next == after {
            return None;
        }
        after = next;
    }
}

/// A denied entry or incomplete refresh retains the request. Claim it
/// exactly once, before any money, spending or ready-queue side effects.
pub fn claim_think(pending: &mut bool, ready: bool) -> bool {
    ready && core::mem::take(pending)
}

#[test]
fn cold_refresh_rechecks_membership_and_only_publishes_complete_pages() {
    let mut pending = true;
    let mut published = vec![99];
    let mut charges = 0;
    for attempt in 0..9 {
        let draft = collect_types(Vec::new(), |buf, after| match after {
            0 => Some((0, 7)),
            7 => { buf[0] = attempt; Some((1, 9)) }
            9 if attempt == 3 => None,
            9 => { buf[..2].copy_from_slice(&[20, 21]); Some((2, 0)) }
            _ => unreachable!(),
        }, |v, ty| {
            if ty == 21 && attempt < 7 { return None; }
            v.push(ty);
            Some(())
        });
        if claim_think(&mut pending, draft.is_some()) {
            published = draft.unwrap();
            charges += 1;
        }
        if attempt < 7 {
            assert_eq!(published, [99]);
            assert!(pending);
        }
    }
    assert_eq!(published, [7, 20, 21]);
    assert_eq!(charges, 1);
}

#[test]
fn refresh_accepts_the_last_role_beyond_six_full_pages() {
    for count in [0, 1, 383, 384, 385, 449, 1025] {
        let result = collect_types((0, 0), |buf, after| {
            let n = (count - after).min(64) as usize;
            for (i, ty) in buf[..n].iter_mut().enumerate() {
                *ty = after + i as i64 + 1;
            }
            let end = after + n as i64;
            Some((n, if end == count { 0 } else { end }))
        }, |(n, last), ty| {
            assert_eq!(ty, *last + 1);
            *n += 1;
            *last = ty;
            Some(())
        });
        assert_eq!(result, Some((count, count)));
    }
}

/// Two observations must refer to the same ready type. A send consumes
/// both observations, even if the engine refuses it.
pub fn take_ready(seen: &mut i64, [ty, _, ready, _]: [i64; 4]) -> bool {
    let current = if ready != 0 { ty } else { 0 };
    let take = current != 0 && *seen == current;
    *seen = if take { 0 } else { current };
    take
}

/// Expiration discards the unclaimed suffix. A budget refusal preserves it.
pub fn claim_queue(cursor: &mut crate::commit::Cursor, live: bool, room: impl FnOnce() -> bool) -> Option<usize> {
    if !live {
        cursor.next = 6;
    }
    let q = cursor.next;
    (q < 6 && cursor.take(room())).then_some(q)
}

pub fn can_resume(q: usize, head: i64, start: i64, cash: i64, queue: [i64; 4], buildable: bool) -> bool {
    cash >= start && queue[0] == head && available(q, queue) && buildable
}

#[test]
fn ready_observations_do_not_cross_type_changes_or_empty_heads() {
    let mut seen = 0;
    for (ty, ready, send) in [(5,1,false),(7,1,false),(7,1,true),(7,1,false),(7,0,false),(7,1,false),(0,1,false)] {
        assert_eq!(take_ready(&mut seen, [ty, 100, ready, 0]), send);
    }
}

#[test]
fn six_queue_resume_preserves_denials_and_expires_only_unsent_work() {
    for stop in 0..=6 {
        let mut c = crate::commit::Cursor::EMPTY;
        for q in 0..stop {
            for _ in 0..3 {
                assert_eq!(claim_queue(&mut c, true, || false), None);
            }
            assert_eq!(claim_queue(&mut c, true, || true), Some(q));
            assert!(can_resume(q, 0, 50, 50, [0; 4], true));
            assert!(!can_resume(q, 0, 50, 49, [0; 4], true));
            assert!(!can_resume(q, 0, 50, 50, [7, 0, 0, 0], true));
            assert!(!can_resume(q, 0, 50, 50, [0, 0, 0, 1], true));
            assert!(!can_resume(q, 0, 50, 50, [0; 4], false));
        }
        assert_eq!(claim_queue(&mut c, current(30, 30, 45, 60), || true), None);
        assert_eq!(claim_queue(&mut c, true, || panic!("reopened expired batch")), None);
        assert_eq!(c.next, 6);
    }
}

/// A roster index is valid only until the next perception publication.
#[derive(Clone, Copy)]
pub struct HarvestScan {
    pub generation: i32,
    pub next: usize,
    pub steered: u8,
}

impl HarvestScan {
    pub fn resume(pending: &mut Option<Self>, generation: i32, admitted: impl FnOnce() -> bool) -> Option<Self> {
        if pending.as_ref()?.generation != generation {
            *pending = None;
            return None;
        }
        if admitted() { pending.take() } else { None }
    }
}

#[test]
fn harvest_resume_keeps_first_unchecked_unit_and_steering_limit() {
    let mut pending = Some(HarvestScan { generation: 30, next: 17, steered: 4 });
    assert!(HarvestScan::resume(&mut pending, 30, || false).is_none());
    let scan = HarvestScan::resume(&mut pending, 30, || true).unwrap();
    assert_eq!((scan.next, scan.steered), (17, 4));
    assert!(HarvestScan::resume(&mut pending, 30, || panic!()).is_none());
    pending = Some(scan);
    assert!(HarvestScan::resume(&mut pending, 60, || panic!()).is_none());
    assert!(pending.is_none());
}
