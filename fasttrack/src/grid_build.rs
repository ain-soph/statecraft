//! Single-threaded split schedule. Only p1/p2 borrow the builder mutably.
//! Holding a published view also pins its slot until the query finishes.
use crate::{
    params::p,
    perception::WorldView,
    shared_grid::*,
    util::{cx, cy, type_info},
};
use core::cell::{Ref, RefCell};

struct Builder {
    bufs: [Buf; 2],
    active: u8,
    seat: usize,
    epoch: i32,
    stage: u8,
    at: usize,
}
static mut STATE: RefCell<Builder> = RefCell::new(Builder {
    bufs: [Buf::EMPTY, Buf::EMPTY],
    active: 0,
    seat: 0,
    epoch: 0,
    stage: 0,
    at: 0,
});
fn state() -> &'static RefCell<Builder> {
    // SAFETY: single-threaded wasm instance, all access through RefCell.
    unsafe { &*(&raw const STATE) }
}
pub fn reset() {
    let mut s = state().borrow_mut();
    s.seat = 0;
    for b in &mut s.bufs {
        b.seat = 0;
    }
}
pub fn get(w: &WorldView) -> Option<Ref<'static, Buf>> {
    let s = state().borrow();
    let b = &s.bufs[s.active as usize];
    if b.seat == 0 || b.seat != w.grid_seat || b.epoch != w.frame + 1 {
        return None;
    }
    Some(Ref::map(s, |s| &s.bufs[s.active as usize]))
}
pub fn run(w: &WorldView, seat: usize, start: bool) {
    if p().shared_grid == 0 {
        return;
    }
    let mut s = state().borrow_mut();
    if start {
        s.seat = seat + 1;
        s.epoch = w.frame + 1;
        s.stage = 0;
        s.at = 0;
    }
    if s.seat != seat + 1 || s.epoch != w.frame + 1 {
        return;
    }
    #[cfg(feature = "opsprof")]
    let mut peaks = [0; 4];
    prof!("grid.begin");
    // Background work yields before spending the last 180k, including
    // the next 30k page. Keep the frame exit and lane reservations too.
    while vera20k_sdk::budget_left() >= 180_000 && crate::breaker::admit(30_000) {
        #[cfg(feature = "opsprof")]
        let (stage, before) = (s.stage as usize, vera20k_sdk::budget_left());
        let done = s.page(w);
        #[cfg(feature = "opsprof")]
        {
            peaks[stage] = peaks[stage].max(before - vera20k_sdk::budget_left());
        }
        prof!("grid.page");
        if done {
            break;
        }
    }
    #[cfg(feature = "opsprof")]
    crate::Line::new()
        .text("SC grid")
        .kv("epoch", i64::from(w.frame + 1))
        .kv("done", i64::from(s.seat == 0))
        .kv("clear", peaks[0].into())
        .kv("rows", peaks[1].into())
        .kv("prefix", peaks[2].into())
        .kv("scatter", peaks[3].into())
        .log();
}
impl Builder {
    fn page(&mut self, w: &WorldView) -> bool {
        let back = self.active ^ 1;
        let b = &mut self.bufs[back as usize];
        match self.stage {
            0 => b.clear(),
            1 => {
                let n = w.en_len + w.en_bld_len;
                let end = (self.at + 12).min(n);
                while self.at < end {
                    let i = self.at;
                    self.at += 1;
                    let cold = if i < w.en_len {
                        let u = &w.en[i];
                        let (range, cold) = crate::squad::kinds::preview_range(u.ty);
                        let f = u.hits
                            | ARMED * u8::from(u.armed)
                            | AIR * u8::from(u.air)
                            | HARVESTER * u8::from(u.harvester);
                        b.unit(
                            i,
                            cx(u.cell) as u16,
                            cy(u.cell) as u16,
                            f,
                            u.value.into(),
                            range,
                            type_info(u.ty).speed as u8,
                        );
                        cold
                    } else {
                        let j = i - w.en_len;
                        let e = &w.en_bld[j];
                        let (range, cold) = crate::squad::kinds::preview_range(e.ty);
                        let f = type_info(e.ty).hits | DEFENSE * u8::from(e.defense);
                        b.building(
                            j,
                            cx(e.cell) as u16,
                            cy(e.cell) as u16,
                            f,
                            e.cost.into(),
                            e.hp.into(),
                            w.enemies[e.owner as usize].fire_pct.into(),
                            range,
                            p().defense_weight_pct.into(),
                        );
                        cold
                    };
                    if cold {
                        break;
                    }
                }
                if self.at < n {
                    return false;
                }
            }
            2 => {
                let end = (self.at + 128).min(CELLS);
                b.en.buckets.prefix(self.at, end);
                b.bld.buckets.prefix(self.at, end);
                self.at = end;
                if end < CELLS {
                    return false;
                }
            }
            _ => {
                let n = w.en_len + w.en_bld_len;
                let end = (self.at + 96).min(n);
                for offset in self.at..end {
                    let i = n - 1 - offset;
                    if i < w.en_len {
                        b.en.buckets.scatter(b.en.key(i), i);
                    } else {
                        let j = i - w.en_len;
                        b.bld.buckets.scatter(b.bld.key(j), j);
                    }
                }
                self.at = end;
                if end < n {
                    return false;
                }
                b.seat = self.seat;
                b.epoch = self.epoch;
                self.active = back;
                self.seat = 0;
                return true;
            }
        }
        self.stage += 1;
        self.at = 0;
        false
    }
}

/// Broad phase only. Callers retain exact predicates and first-match order.
pub fn nearby(w: &WorldView, x: i64, y: i64, r: i64) -> impl Iterator<Item = usize> {
    let mut hits = get(w).map(|g| g.en.buckets.near(x, y, r));
    let mut linear = 0..w.en_len;
    core::iter::from_fn(move || match &mut hits {
        Some(h) => h.next(),
        None => linear.next(),
    })
}
