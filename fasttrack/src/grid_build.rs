//! Single-threaded split schedule. Only p1/p2 borrow the builder mutably.
//! Hide the single mutable grid until both row sets are reconciled.
use crate::{
    params::p,
    perception::WorldView,
    shared_grid::*,
    util::{cx, cy, type_info},
};
use core::cell::{Ref, RefCell};

// Read only the type name on a miss. Full weapon stats are unnecessary
// for the ten target tags and would spend the page budget on cold types.
fn target_tag(ty: i64) -> u16 {
    use crate::squad::target::*;
    use vera20k_sdk::prelude::{NameKind, TypeRef};
    static mut TAGS: [(i64, u16); 512] = [(0, 0); 512];
    // SAFETY: single-threaded wasm, no callbacks during name lookup.
    let entry = unsafe { &mut TAGS[(ty as usize).wrapping_mul(31) % 512] };
    if entry.0 != ty {
        let mut buf = [0; 32];
        let name =
            vera20k_sdk::name_of(NameKind::TechnoType, TypeRef(ty).id(), &mut buf).unwrap_or("");
        let tag = match name {
            "DISK" => T_DISK,
            "ZEP" => T_ZEP,
            "AEGIS" => T_AEGIS,
            "MGTK" => T_MGTK,
            "NAPSIS" => T_NAPSIS,
            "CLEG" => T_CLEG,
            "NATBNK" => T_TANK_BUNKER,
            "FV" => T_IFV,
            "GACNST" | "NACNST" | "YACNST" => T_YARD,
            "V3" => T_V3,
            _ => 0,
        };
        *entry = (ty, tag);
    }
    entry.1
}

struct Builder {
    pending: [Changes; 2],
    dirty: [Changes; 2],
    weight: i32,
    buf: Buf,
    units: [(i64, i64, u8); 480],
    buildings: [(i64, i64, u8, i32, i32, i32, i32, bool); 320],
    seat: usize,
    epoch: i32,
    stage: u8,
    at: usize,
}
static mut STATE: RefCell<Builder> = RefCell::new(Builder {
    pending: [Changes([0; 8]); 2],
    dirty: [Changes([0; 8]); 2],
    weight: 0,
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
pub fn notify(units: Changes, buildings: Changes) {
    let mut s = state().borrow_mut();
    s.pending[0].merge(units);
    s.pending[1].merge(buildings);
}

pub fn reset() {
    crate::squad::reset_fixed();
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
        // After preemption some rows may predate the last notification.
        let pending = core::mem::take(&mut s.pending);
        s.dirty = if s.buf.seat == seat + 1 {
            pending
        } else {
            [Changes([!0; 8]); 2]
        };
        if s.weight != p().defense_weight_pct {
            s.dirty[1] = Changes([!0; 8]);
            s.weight = p().defense_weight_pct;
        }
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
    let mut peaks = [0; 2];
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
        .kv("retire", peaks[1].into())
        .kv("rows", peaks[0].into())
        .log();
}
impl Builder {
    fn publish(&mut self) -> bool {
        self.buf.finish();
        self.buf.seat = self.seat;
        self.buf.epoch = self.epoch;
        self.seat = 0;
        true
    }

    fn page(&mut self, w: &WorldView) -> bool {
        let b = &mut self.buf;
        // Preserve the tail until we know whether a missing row was
        // removed in the middle. Bound the number of retirements per page.
        if self.stage == 1 {
            for _ in 0..24 {
                if b.en.len > w.en_len {
                    b.en.len -= 1;
                    b.remove_unit(b.en.len);
                } else if b.bld.len > w.en_bld_len {
                    b.bld.len -= 1;
                    b.remove_building(b.bld.len);
                } else {
                    return self.publish();
                }
            }
            return false;
        }
        let n = w.en_len + w.en_bld_len;
        // Each splice copies a suffix of several arrays. Bound even
        // adversarial alternating insertions and deletions per page.
        let mut shifted = false;
        for _ in 0..12 {
            if shifted {
                break;
            }
            if self.at < w.en_len {
                self.at = self.dirty[0].next(self.at, b.en.ranked.min(w.en_len));
            }
            if self.at >= w.en_len {
                self.at = w.en_len
                    + self.dirty[1].next(self.at - w.en_len, b.bld.ranked.min(w.en_bld_len));
            }
            if self.at == n {
                break;
            }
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
                let len = b.en.len;
                let mut inserted = false;
                if i < len && self.units[i].0 != u.handle {
                    if i + 1 < len && self.units[i + 1].0 == u.handle {
                        shifted = true;
                        b.shift_unit(i, false);
                        self.units.copy_within(i + 1..len, i);
                    } else if len < self.units.len()
                        && i + 1 < w.en_len
                        && self.units[i].0 == w.en[i + 1].handle
                    {
                        shifted = true;
                        b.shift_unit(i, true);
                        self.units.copy_within(i..len, i + 1);
                        inserted = true;
                    }
                }
                if i < len && !inserted {
                    if self.units[i] == id
                        && b.en.flags[i] == f
                        && b.en.value[i] == i64::from(u.value)
                    {
                        b.move_unit(i, x, y);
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
                b.en.classify(i, target_tag(u.ty));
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
                let len = b.bld.len;
                let mut inserted = false;
                if j < len && self.buildings[j].0 != e.handle {
                    if j + 1 < len && self.buildings[j + 1].0 == e.handle {
                        shifted = true;
                        b.shift_building(j, false);
                        self.buildings.copy_within(j + 1..len, j);
                    } else if len < self.buildings.len()
                        && j + 1 < w.en_bld_len
                        && self.buildings[j].0 == w.en_bld[j + 1].handle
                    {
                        shifted = true;
                        b.shift_building(j, true);
                        self.buildings.copy_within(j..len, j + 1);
                        inserted = true;
                    }
                }
                if j < len && !inserted {
                    if self.buildings[j] == id {
                        b.move_building(j, x, y);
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
                b.bld.classify(j, target_tag(e.ty));
                cold
            };
            if cold {
                break;
            }
        }
        if self.at < n {
            return false;
        }
        if b.en.len > w.en_len || b.bld.len > w.en_bld_len {
            self.stage = 1;
            return false;
        }
        self.publish()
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
