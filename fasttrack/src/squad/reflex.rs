//! Recheck bomber proximity between published perception snapshots.
use super::intercept::{Air, ZEP};
use crate::exec::{Exec, charge};
use crate::operations::claim;
use crate::perception::{MAX_EN, MAX_OWN, WorldView};
use crate::util::{Line, cx, cy, on_map_cell};
use vera20k_sdk::prelude::*;
use vera20k_sdk::{get, get_many};

pub struct Watch {
    enemy: [i64; MAX_EN],
    own: [u16; MAX_OWN],
    n: usize,
    defenders: usize,
    logged: usize,
}

impl Watch {
    pub const EMPTY: Self = Self {
        enemy: [0; MAX_EN],
        own: [0; MAX_OWN],
        n: 0,
        defenders: 0,
        logged: 0,
    };

    pub fn publish(&mut self, w: &WorldView) {
        self.n = 0;
        self.defenders = 0;
        if !w.armed_air {
            return;
        }
        let Ok(zep) = TypeRef::techno_type("ZEP") else {
            return;
        };
        for e in w.enemy_units() {
            if e.air && e.hp > 0 && e.ty == zep.0 {
                self.enemy[self.n] = e.handle;
                self.n += 1;
            }
        }
        if self.n == 0 {
            return;
        }
        for (i, u) in w.own_units().iter().enumerate() {
            if u.hp > 0 && !u.carried && !u.air && !u.support && crate::logic::can_hit(u.hits, true)
            {
                self.own[self.defenders] = i as u16;
                self.defenders += 1;
            }
        }
    }

    pub fn active(&self) -> bool {
        self.n > 0 && self.defenders > 0
    }

    pub fn step(&mut self, w: &WorldView, exec: &mut Exec, me: House, frame: i32) {
        if self.n <= 8 {
            self.check::<8>(w, exec, me, frame);
        } else {
            self.check::<MAX_EN>(w, exec, me, frame);
        }
    }

    #[inline(never)]
    fn check<const N: usize>(&mut self, w: &WorldView, exec: &mut Exec, me: House, frame: i32) {
        if !crate::breaker::urgent(35_000) {
            return;
        }
        let mut cells = [0; N];
        let mut map = Air::<N>::EMPTY;
        let mut live = false;
        for (page, handles) in self.enemy[..self.n].chunks(32).enumerate() {
            if !crate::breaker::urgent(20_000) {
                return;
            }
            let mut rows = [0; 64];
            let _ = get_many(
                handles,
                &[Prop::Cell.0, Prop::Health.0],
                &mut rows[..2 * handles.len()],
            );
            charge(50 + 20 * handles.len() as i64);
            for (i, r) in rows[..2 * handles.len()].chunks_exact(2).enumerate() {
                if r[1] <= 0 || !on_map_cell(r[0]) {
                    continue;
                }
                let j = page * 32 + i;
                cells[j] = r[0];
                map.add(ZEP, cx(r[0]), cy(r[0]), j);
                live = true;
            }
        }
        if !live {
            return;
        }
        for (k, &i) in self.own[..self.defenders].iter().enumerate() {
            if k % 8 == 0 && !crate::breaker::urgent(45_000) {
                return;
            }
            let u = &w.own[i as usize];
            charge(50);
            let Ok(cell) = get(Techno(u.handle), Prop::Cell) else {
                continue;
            };
            if !on_map_cell(cell) {
                continue;
            }
            let Some(j) = map.overhead(cx(cell), cy(cell)) else {
                continue;
            };
            let mut row = [0; 5];
            let props = [
                Prop::Owner.0,
                Prop::Health.0,
                Prop::Mission.0,
                Prop::Moving.0,
                Prop::Transport.0,
            ];
            charge(100);
            if get_many(&[u.handle], &props, &mut row).is_err()
                || row[0] != me.0
                || row[1] <= 0
                || row[2] == Mission::Enter as i64
                || row[3] != 0
                || row[4] != 0
                || !claim::may_unit(u, claim::REFLEX)
            {
                continue;
            }
            let to = super::target::away(cell, cells[j], super::target::PULL_CELLS);
            if exec.sidestep(me, u.handle, to, frame) {
                super::target::counters().kites += 1;
                if !cfg!(feature = "play") && self.logged < 8 {
                    self.logged += 1;
                    Line::new()
                        .text("SC kite accepted")
                        .kv("f", frame.into())
                        .kv("unit", u.handle)
                        .kv("zep", self.enemy[j])
                        .text(" at=")
                        .cell(cell)
                        .text(" threat=")
                        .cell(cells[j])
                        .text(" to=")
                        .cell(to)
                        .log();
                }
            }
        }
    }
}
