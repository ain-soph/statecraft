//! Join roster removals and Killed records in either callback order.
//! The engine's stable object IDs start at one and never repeat in a match
//! (StableIdCursor). A fresh match starts with fresh module memory. A host
//! recycling numeric IDs would need generation-tagged keys on both streams.

/// Bind each page in lockstep, including types perception has never seen.
pub fn bind_page<T: Copy>(
    types: &[i64],
    triggers: [T; 4],
    mut bind: impl FnMut(T, i64) -> bool,
) -> bool {
    types
        .iter()
        .all(|&ty| triggers.iter().all(|&t| bind(t, ty)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Loss {
    pub h: i64,
    pub seat: usize,
    pub op: usize,
    pub sortie: u16,
    pub value: i32,
}

const EMPTY: Loss = Loss {
    h: 0,
    seat: 0,
    op: 0,
    sortie: 0,
    value: 0,
};
pub const GRACE: i32 = 2;

pub struct Join<const N: usize> {
    deaths: [i64; 256],
    slots: [[u64; 4]; 64],
    cursor: usize,
    pending: [(Loss, i32); N],
    len: usize,
}

impl<const N: usize> Join<N> {
    pub const NEW: Self = Self {
        deaths: [0; 256],
        slots: [[0; 4]; 64],
        cursor: 0,
        pending: [(EMPTY, 0); N],
        len: 0,
    };

    pub fn confirmed(&self, h: i64) -> bool {
        if h == 0 { return false; }
        // The low bits only select candidates. Keep the full stable ID
        // check even when several callbacks occupy the same bucket.
        for (word, &mask) in self.slots[h as usize & 63].iter().enumerate() {
            let mut bits = mask;
            while bits != 0 {
                let i = word * 64 + bits.trailing_zeros() as usize;
                if self.deaths[i] == h { return true; }
                bits &= bits - 1;
            }
        }
        false
    }

    pub fn removed(&mut self, loss: Loss, now: i32) -> Result<Option<Loss>, ()> {
        if loss.h == 0 {
            return Ok(None);
        }
        if self.confirmed(loss.h) {
            return Ok(Some(loss));
        }
        let slot = self.pending.get_mut(self.len).ok_or(())?;
        *slot = (loss, now);
        self.len += 1;
        Ok(None)
    }

    pub fn killed(&mut self, h: i64, event_frame: i32) -> Option<Loss> {
        if h == 0 {
            return None;
        }
        let word = self.cursor / 64;
        let bit = 1u64 << (self.cursor % 64);
        let old = self.deaths[self.cursor];
        self.slots[old as usize & 63][word] &= !bit;
        self.slots[h as usize & 63][word] |= bit;
        self.deaths[self.cursor] = h;
        self.cursor = (self.cursor + 1) % self.deaths.len();
        // A passenger dying later cannot turn an earlier boarding into a loss.
        let i = self.pending[..self.len]
            .iter()
            .position(|(loss, at)| loss.h == h && event_frame <= *at)?;
        let loss = self.pending[i].0;
        self.len -= 1;
        self.pending[i] = self.pending[self.len];
        Some(loss)
    }

    pub fn expire(&mut self, now: i32) {
        let mut kept = 0;
        for i in 0..self.len {
            if now - self.pending[i].1 <= GRACE {
                self.pending[kept] = self.pending[i];
                kept += 1;
            }
        }
        self.len = kept;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOSS: Loss = Loss {
        h: 99,
        seat: 2,
        op: 3,
        sortie: 17,
        value: 800,
    };

    #[test]
    fn unseen_type_receives_both_bindings() {
        let mut bound = [[false; 4]; 3];
        assert!(bind_page(&[1, 2], [0, 1, 2, 3], |trigger, ty| {
            bound[ty as usize][trigger] = true;
            true
        }));
        assert_eq!(bound[2], [true; 4]);
        let mut j = Join::<1>::NEW;
        assert_eq!(j.killed(99, 8), None);
        assert_eq!(j.removed(LOSS, 10), Ok(Some(LOSS)));
    }

    #[test]
    fn frame_first_credits_original_slot_once() {
        for delay in 0..=GRACE {
            let mut j = Join::<1>::NEW;
            assert_eq!(j.removed(LOSS, 10), Ok(None));
            j.expire(10 + delay);
            assert_eq!(j.killed(99, 10), Some(LOSS));
            assert_eq!(j.killed(99, 10), None);
        }
    }

    #[test]
    fn same_frame_callback_order_is_irrelevant() {
        let mut events_first = Join::<1>::NEW;
        let mut frame_first = Join::<1>::NEW;
        assert_eq!(events_first.killed(99, 10), None);
        assert_eq!(frame_first.removed(LOSS, 10), Ok(None));
        let expected = events_first.removed(LOSS, 10).unwrap();
        assert_eq!(expected, Some(LOSS));
        assert_eq!(frame_first.killed(99, 10), expected);
    }

    #[test]
    fn death_index_preserves_collisions_and_ring_expiry() {
        let mut j = Join::<1>::NEW;
        for i in 1..=513 {
            let h = 99 + (i << 32);
            j.killed(h, 10);
            assert!(j.confirmed(h));
            assert!(!j.confirmed(h - (256i64 << 32)));
            if i >= 256 { assert!(j.confirmed(h - (255i64 << 32))); }
        }
        j.killed(LOSS.h, 11);
        j.killed(LOSS.h, 11);
        for h in 1..=255 { j.killed(h + 500, 12); }
        assert_eq!(j.removed(LOSS, 12), Ok(Some(LOSS)));
        j.killed(999, 12);
        assert!(!j.confirmed(LOSS.h));
    }

    #[test]
    fn sentinel_and_noncombat_exit() {
        let mut j = Join::<1>::NEW;
        assert!(!j.confirmed(0));
        assert_eq!(j.killed(0, 10), None);
        assert_eq!(j.removed(EMPTY, 10), Ok(None));
        assert!(!j.confirmed(0));
        assert_eq!(j.removed(LOSS, 10), Ok(None));
        assert_eq!(j.killed(99, 11), None);
        j.expire(13);
        assert_eq!(j.killed(99, 10), None);
    }
}
