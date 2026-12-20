//! Deterministic broad phase. Return source indices in source order, so
//! callers can keep their exact distance tests and first-match tie breaks.
const SIDE: usize = 20;
const WORDS: usize = 13;

#[derive(Clone, Copy)]
pub struct Buckets<const N: usize> {
    heads: [u16; SIDE * SIDE],
    next: [u16; N],
}

fn block(v: i64) -> usize {
    (v / 16).clamp(0, SIDE as i64 - 1) as usize
}

impl<const N: usize> Buckets<N> {
    pub const EMPTY: Self = Self { heads: [0; SIDE * SIDE], next: [0; N] };

    pub fn clear(&mut self) {
        self.heads.fill(0);
    }

    /// Insert each source index once between clears.
    pub fn insert(&mut self, i: usize, x: i64, y: i64) {
        const { assert!(N <= WORDS * 64) };
        let head = &mut self.heads[block(y) * SIDE + block(x)];
        self.next[i] = *head;
        *head = (i + 1) as u16;
    }

    pub fn near(&self, x: i64, y: i64, radius: i64) -> Candidates {
        let r = radius.saturating_abs();
        let mut out = Candidates { words: [0; WORDS], at: 0 };
        for row in block(y.saturating_sub(r))..=block(y.saturating_add(r)) {
            for col in block(x.saturating_sub(r))..=block(x.saturating_add(r)) {
                let mut link = self.heads[row * SIDE + col];
                while link != 0 {
                    let i = usize::from(link - 1);
                    out.words[i / 64] |= 1 << (i % 64);
                    link = self.next[i];
                }
            }
        }
        out
    }
}

pub struct Candidates {
    words: [u64; WORDS],
    at: usize,
}

impl Iterator for Candidates {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        while self.at < WORDS {
            let w = &mut self.words[self.at];
            if *w != 0 {
                let i = self.at * 64 + w.trailing_zeros() as usize;
                *w &= *w - 1;
                return Some(i);
            }
            self.at += 1;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_filter_preserves_order_at_edges_and_capacity() {
        let mut buckets = Buckets::<800>::EMPTY;
        let point = |i: usize| ((i * 17 % 350) as i64, (i * 43 % 350) as i64);
        for i in 0..800 {
            let (x, y) = point(i);
            buckets.insert(i, x, y);
        }
        for (x, y) in [(0, 0), (16, 31), (319, 320), (349, 345)] {
            for r in [0, 1, 16, 35, 500] {
                let inside = |&i: &usize| {
                    let (a, b) = point(i);
                    (x - a).pow(2) + (y - b).pow(2) <= r * r
                };
                assert!(buckets.near(x, y, r).filter(inside).eq((0..800).filter(inside)));
            }
        }
        buckets.clear();
        assert_eq!(buckets.near(0, 0, 500).next(), None);
    }
}
