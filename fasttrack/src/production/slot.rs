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

#[cfg(test)]
mod tests {
    use super::*;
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
