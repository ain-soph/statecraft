//! Single-threaded split schedule. Only p1/p2 borrow the builder mutably.
//! Hide the single mutable grid until both row sets are reconciled.
use crate::{
    params::p,
    perception::WorldView,
    shared_grid::*,
    util::{cx, cy, type_info},
};
use core::cell::{Ref, RefCell};

struct Builder {
    buf: Buf,
    units: [(i64, i64, u8); 480],
    buildings: [(i64, i64, u8, i32, i32, i32, i32, bool); 320],
    seat: usize,
    epoch: i32,
    stage: u8,
    at: usize,
}
static mut STATE: RefCell<Builder> = RefCell::new(Builder {
    buf: Buf::EMPTY,
    units: [(0, 0, 0); 480],
    buildings: [(0, 0, 0, 0, 0, 0, 0, false); 320],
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
    s.buf = Buf::EMPTY;
}
pub fn get(w: &WorldView) -> Option<Ref<'static, Buf>> {
    let s = state().borrow();
    let b = &s.buf;
    if b.seat == 0 || b.seat != w.grid_seat || b.epoch != w.frame + 1 {
        return None;
    }
    Some(Ref::map(s, |s| &s.buf))
}
pub fn run(w: &WorldView, seat: usize, start: bool) {
    if p().shared_grid == 0 {
        return;
    }
    let mut s = state().borrow_mut();
    if start {
        s.seat = seat + 1;
        s.epoch = w.frame + 1;
        s.buf.begin();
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
        let b = &mut self.buf;
        // Shrink from the tail first. len always describes the links
        // currently present, even if another snapshot preempts this one.
        if self.stage == 0 {
            for _ in 0..24 {
                if b.en.len > w.en_len {
                    b.en.len -= 1;
                    b.remove_unit(b.en.len);
                } else if b.bld.len > w.en_bld_len {
                    b.bld.len -= 1;
                    b.remove_building(b.bld.len);
                } else {
                    self.stage = 1;
                    break;
                }
            }
            return false;
        }
        let n = w.en_len + w.en_bld_len;
        let end = (self.at + 12).min(n);
        while self.at < end {
            let i = self.at;
            self.at += 1;
            let cold = if i < w.en_len {
                let u = &w.en[i];
                let id = (u.handle, u.ty, u.owner);
                let f = u.hits
                    | ARMED * u8::from(u.armed)
                    | AIR * u8::from(u.air)
                    | HARVESTER * u8::from(u.harvester);
                let (x, y) = (cx(u.cell) as u16, cy(u.cell) as u16);
                if i < b.en.len {
                    if self.units[i] == id
                        && b.en.flags[i] == f
                        && b.en.value[i] == i64::from(u.value)
                        && b.en.position(i, x, y)
                    {
                        b.retain_unit(i);
                        continue;
                    }
                    b.remove_unit(i);
                }
                self.units[i] = id;
                let (range, cold) = crate::squad::kinds::preview_range(u.ty);
                b.unit(
                    i,
                    x,
                    y,
                    f,
                    u.value.into(),
                    range,
                    type_info(u.ty).speed as u8,
                );
                cold
            } else {
                let j = i - w.en_len;
                let e = &w.en_bld[j];
                let fire = w.enemies[e.owner as usize].fire_pct;
                let weight = p().defense_weight_pct;
                let id = (
                    e.handle, e.ty, e.owner, e.cost, e.hp, fire, weight, e.defense,
                );
                let (x, y) = (cx(e.cell) as u16, cy(e.cell) as u16);
                if j < b.bld.len {
                    if self.buildings[j] == id && b.bld.position(j, x, y) {
                        b.retain_building(j);
                        continue;
                    }
                    b.remove_building(j);
                }
                self.buildings[j] = id;
                let (range, cold) = crate::squad::kinds::preview_range(e.ty);
                let f = type_info(e.ty).hits | DEFENSE * u8::from(e.defense);
                b.building(
                    j,
                    x,
                    y,
                    f,
                    e.cost.into(),
                    e.hp.into(),
                    fire.into(),
                    range,
                    weight.into(),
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
        b.seat = self.seat;
        b.epoch = self.epoch;
        self.seat = 0;
        true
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
