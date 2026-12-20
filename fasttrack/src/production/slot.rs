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
