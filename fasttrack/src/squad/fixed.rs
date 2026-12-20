//! Fixed danger consumes changes by stable grid slot, not snapshot rank.
use super::{Danger, MAX_DEFS, weight};
use crate::shared_grid::{Buf, MapIndex};

type Site = (i64, i64, i64, i64);
pub struct FixedLayer {
    valid: bool,
    old: [Site; 320],
    counts: [i64; 320],
    touched: i64,
}

impl FixedLayer {
    pub const EMPTY: Self = Self {
        valid: false,
        old: [(0, 0, 0, 0); 320],
        counts: [0; 320],
        touched: 0,
    };

    pub fn invalidate(&mut self) {
        self.valid = false;
    }

    pub fn update(
        &mut self,
        d: &mut Danger,
        g: &Buf,
        mut admit: impl FnMut() -> bool,
    ) -> Option<i64> {
        let mut changed = g.fixed_dirty.get();
        if self.valid && changed == [0; 5] {
            return Some(self.touched);
        }
        // Removing an old stamp from a saturated sum loses information.
        // A partially applied batch must also restart with an empty layer.
        let rebuild = !self.valid || d.bound[1] > i64::from(i32::MAX);
        self.valid = false;
        if rebuild {
            self.counts.fill(0);
            self.touched = 0;
            d.fixed.fill(0);
            d.bound[1] = 0;
            changed = [0; 5];
            for &slot in &g.def_slots[..g.defs as usize] {
                let i = slot as usize;
                changed[i / 64] |= 1 << (i % 64);
            }
        } else {
            // Withdraw all old contributions before adding replacements.
            for i in slots(changed) {
                let (x, y, r, v) = self.old[i];
                if r != 0 {
                    if !admit() {
                        return None;
                    }
                    d.stamp_weight(x, y, r, -weight(v), true);
                    self.touched -= self.counts[i];
                    self.old[i].2 = 0;
                }
            }
        }
        if rebuild {
            self.old.fill((0, 0, 0, 0));
        }
        for i in slots(changed) {
            if let Some(site @ (x, y, r, v)) = g.fixed_site(i) {
                if !admit() {
                    return None;
                }
                self.old[i] = site;
                self.counts[i] = d.stamp(x, y, r, v, true);
                self.touched += self.counts[i];
            }
        }
        d.defs_n = MAX_DEFS.min(g.defs as usize);
        d.def_index = MapIndex::EMPTY;
        for (rank, &slot) in g.def_slots[..d.defs_n].iter().enumerate() {
            let site = self.old[slot as usize];
            d.defs[rank] = site;
            d.def_index.add(rank, site.0, site.1, site.2);
        }
        g.fixed_dirty.set([0; 5]);
        self.valid = true;
        Some(self.touched)
    }
}

fn slots(words: [u64; 5]) -> impl Iterator<Item = usize> {
    words.into_iter().enumerate().flat_map(|(j, mut bits)| {
        core::iter::from_fn(move || {
            if bits == 0 {
                return None;
            }
            let i = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            Some(j * 64 + i)
        })
    })
}

#[test]
fn fixed_events_match_full_map() {
    let mut grid = Buf::EMPTY;
    let mut d = Danger::EMPTY;
    let mut layer = FixedLayer::EMPTY;
    let mut ids: Vec<usize> = (0..150).collect();
    let add = |g: &mut Buf, i: usize, id: usize, fire| {
        g.building(
            i,
            (id % 17) as u16,
            9,
            crate::shared_grid::DEFENSE | 1,
            400 + id as i64,
            73,
            fire,
            60,
            123,
        );
    };
    for (i, &id) in ids.iter().enumerate() {
        add(&mut grid, i, id, 100);
    }
    for frame in 0..9 {
        grid.begin();
        if frame == 2 {
            grid.remove_building(9);
            add(&mut grid, 9, 9, 150);
        }
        if frame == 4 {
            grid.shift_building(3, false);
            ids.remove(3);
        }
        if frame == 6 {
            grid.shift_building(4, true);
            ids.insert(4, 302);
            add(&mut grid, 4, 302, 100);
        }
        let mut full = Danger::EMPTY;
        let mut count = 0;
        for (i, &id) in ids.iter().enumerate() {
            let x = (id % 17) as u16 + u16::from(id == 1 && frame >= 3);
            let fire = if id == 9 && frame >= 2 { 150 } else { 100 };
            grid.move_building(i, x, 9);
            count += full.add_defense(x.into(), 9, 7, (400 + id as i64) * 73 / 100 * fire / 100);
        }
        grid.finish();
        if frame == 6 && ids.len() == 150 {
            layer.invalidate();
        }
        if frame == 6 {
            let mut calls = 0;
            assert_eq!(
                layer.update(&mut d, &grid, || {
                    calls += 1;
                    calls < 2
                }),
                None
            );
            continue;
        }
        let mut stamps = 0;
        assert_eq!(
            layer.update(&mut d, &grid, || {
                stamps += 1;
                true
            }),
            Some(count)
        );
        if frame == 1 || frame == 8 {
            assert_eq!(stamps, 0);
        }
        if frame == 2 || frame == 3 {
            assert_eq!(stamps, 2);
        }
        if frame == 4 {
            assert_eq!(stamps, 1);
        }
        assert_eq!(d.fixed, full.fixed, "fixed layer frame {frame}");
        assert_eq!(d.bound, full.bound);
        assert_eq!(d.defs[..d.defs_n], full.defs[..full.defs_n]);
        for x in 0..28 {
            assert_eq!(d.covered(x, 10, 0), full.covered(x, 10, 0));
        }
    }
}
