//! Layer 3, operations: parallel undertakings (main attack, home defense,
//! harvester raids; later mine escort, anti-spy, paradrops, scouting,
//! superweapons, infiltration) that each own units and a value budget and
//! bid for the units they want.
//!
//! Ownership is one table (the roster): every combat unit belongs to the
//! pool or to exactly one operation; a unit the strategy layer borrowed
//! in an emergency remembers whom to go back to.
//!
//! Allocation, once per think, after the strategy set the budgets:
//! 1. an operation over budget (plus slack) and not fighting releases units;
//! 2. each pool unit goes to the operation with the best bid for it
//!    (priority x suitability of that unit), among those under budget;
//! 3. an operation under budget may take unengaged units from one whose
//!    priority is lower by more than `steal_margin_pct`.

pub mod air_defense;
pub mod anticipate;
pub mod bunker;
pub mod claim;
pub mod defense_fire;
pub mod forward_base;
pub mod forward_build;
pub mod harass;
pub mod home_defense;
pub mod infiltrate;
pub mod ivan;
pub mod main_attack;
pub mod mend;
pub mod mother;
pub mod post_logic;

use crate::exec::{COST_STEP, Exec, charge};
use crate::params::p;
use crate::perception::{MAX_OWN, WorldView};
use crate::strategy::Strategy;
use crate::logic::RepairStep;
use crate::tactics::{MAX_MEMBERS, Squad, needs_repair};
use crate::util::dist2;

use crate::production::ledger;
mod publication;
mod binding;
pub use binding::*;

#[derive(Clone, Copy)]
pub struct OpState {
    pub squad: Squad,
    /// Wanted value (set by the strategy's shares) and owned value.
    pub budget: i64,
    pub owned: i64,
    pub owned_units: i32,
    /// Bid priority this think (percent).
    pub priority: i32,
    pub paused: bool,
    pub cooldown_until: i32,
    pub last_launch: i32,
    pub launches: i32,
    /// Enemy value destroyed near its squad and own value lost, totals and
    /// this think's.
    pub kills: i64,
    pub losses: i64,
    pub kills_now: i64,
    pub losses_now: i64,
    /// What it expects to win where it fights (for recall decisions).
    pub expected_gain: i64,
    /// Main attack: targets taken after the one before fell, and launches
    /// held back for low odds (with the frame of the last such log).
    pub chained: i32,
    pub held: i32,
    pub held_logged: i32,
    /// Main attack: out since its launch until home again (its units are
    /// not released or taken meanwhile), and what it had at the launch
    /// (for the outcome line): odds, units, value, kills, losses,
    /// retreats, targets fallen so far.
    pub launched: bool,
    pub sortie_odds: i64,
    pub sortie_units: i32,
    pub sortie_value: i64,
    pub sortie_kills: i64,
    pub sortie_losses: i64,
    pub sortie_retreats: i32,
    pub sortie_fell: i32,
    /// Targets that fell under the main attack, and launches held for the
    /// force ratio.
    pub fell: i32,
    pub held_force: i32,
    /// r4: regroups of an engaged attack with nobody at its centroid (no
    /// retreat), the sortie's target, and zero-contact cooldown.
    pub regroups: i32,
    pub sortie_regroups: i32,
    pub sortie_target: i64,
    pub cool: crate::logic::TargetCooldown,
    pub cooled: i32,
    pub zero_contact: i32,
}

impl OpState {
    pub const EMPTY: Self = Self {
        squad: Squad::EMPTY,
        budget: 0,
        owned: 0,
        owned_units: 0,
        priority: 0,
        paused: false,
        cooldown_until: 0,
        last_launch: 0,
        launches: 0,
        kills: 0,
        losses: 0,
        kills_now: 0,
        losses_now: 0,
        expected_gain: 0,
        chained: 0,
        held: 0,
        held_logged: 0,
        launched: false,
        sortie_odds: 0,
        sortie_units: 0,
        sortie_value: 0,
        sortie_kills: 0,
        sortie_losses: 0,
        sortie_retreats: 0,
        sortie_fell: 0,
        fell: 0,
        held_force: 0,
        regroups: 0,
        sortie_regroups: 0,
        sortie_target: 0,
        cool: crate::logic::TargetCooldown::EMPTY,
        cooled: 0,
        zero_contact: 0,
    };

    /// Fighting, on its way, or a launched main attack not home yet: its
    /// units are not released or taken.
    pub fn engaged(&self) -> bool {
        crate::logic::holds_units(self.squad.mode, self.launched)
    }
}

pub struct Ops {
    pub roster: [Entry; MAX_OWN],
    detached: Detached<MAX_OWN>,
    pub len: usize,
    pub ops: [OpState; OPS],
    pub lost_units: i64,
    /// The frame of the last sync (when assignments happen).
    pub now: i32,
    /// r4: units whose depot `Enter` was refused as gone (lib.rs).
    pub enter_refused: crate::logic::EnterRefused,
    /// cap4 item 4: the home core's main battle tanks (`home_defense::
    /// guard`, nearest home first up to the core floor): the allocation
    /// neither releases nor hands them to another operation.
    pub core: [i64; 4],
    pub core_n: usize,
}

/// Scratch for one operation's member list.
static mut MEMBERS: [u16; MAX_MEMBERS] = [0; MAX_MEMBERS];

pub fn members_buf() -> &'static mut [u16; MAX_MEMBERS] {
    // SAFETY: single-threaded scratch, one operation at a time.
    unsafe { &mut *(&raw mut MEMBERS) }
}

impl Ops {
    pub const EMPTY: Self = Self {
        roster: [ENTRY_EMPTY; MAX_OWN],
        detached: Detached::EMPTY,
        len: 0,
        ops: [OpState::EMPTY; OPS],
        lost_units: 0,
        enter_refused: crate::logic::EnterRefused::EMPTY,
        now: 0,
        core: [0; 4],
        core_n: 0,
    };

    /// Matches the roster to the units perception found (both in creation
    /// order, so one merge pass), books the dead as losses of their
    /// operation, adds new combat units to the pool, and credits kills.
    pub fn sync(&mut self, world: &WorldView, ledger: &mut crate::production::ledger::Ledger, seat: usize) {
        #[cfg(not(feature = "play"))]
        prof!("earmark.sync.begin");
        self.now = world.frame;
        #[cfg(not(feature = "play"))]
        crate::earmark_log::context(seat, crate::frame(), self.now, self.ops[OP_ATTACK as usize].squad.mode);
        self.detached.retain(|e| {
            let live = ledger.member(e.plan_id, e.purpose, e.role, e.ty, world.frame);
            #[cfg(not(feature = "play"))]
            if !live { crate::earmark_log::member("drop",e,OP_POOL,3); }
            live
        });
        self.detached.publish(world.frame);
        for e in &mut self.roster[..self.len] {
            if e.plan_id != 0 && !ledger.member(e.plan_id, e.purpose, e.role, e.ty, world.frame) {
                e.invalidate(world.frame);
            }
        }
        let mut missing_event = [false; MAX_OWN];
        let mut restored = [false; MAX_OWN];
        let mut next = [ENTRY_EMPTY; MAX_OWN];
        let mut n = 0;
        let mut r = 0;
        for (i, u) in world.own_units().iter().enumerate() {
            if u.support {
                continue;
            }
            // Roster entries before this unit are gone.
            let mut k = r;
            while k < self.len && self.roster[k].handle != u.handle {
                k += 1;
            }
            let found = k < self.len;
            if found {
                for dead in r..k {
                    self.missing(dead, seat);
                }
                r = k + 1;
            }
            let mut e = if found {
                self.roster[k]
            } else if let Some(e) = self.detached.take(u.handle) {
                restored[i] = true;
                e
            } else {
                Entry {
                    handle: u.handle,
                    joined: self.now,
                    ..ENTRY_EMPTY
                }
            };
            if e.op == OP_PENDING { e.op = OP_POOL; }
            if e.plan_id != 0 && e.ty != u.ty { e.invalidate(world.frame); }
            if !found && !restored[i] && ledger.awaiting(u.handle, u.ty, world.frame) {
                #[cfg(not(feature = "play"))]
                crate::earmark_log::missing("no_event",u.handle,u.ty);
                missing_event[i] = true;
                // A missing/overflowed event is never authority to consume a slot.
                e.op = OP_PENDING;
            }
            #[cfg(all(feature = "ownership_trace", not(feature = "play")))]
            if !found || self.roster[k].op != e.op { crate::ownership_trace::record("input", &e); }
            e.epoch = world.frame;
            e.return_due(world.frame, 0);
            if e.op == OP_EXIT && !forward_build::waiting_for_exit(world.me) {
                e.finish(OP_EXIT, world.frame, world.frame);
            }
            e.ty = u.ty;
            e.idx = i as u16;
            e.value = u.value;
            if n < MAX_OWN {
                next[n] = e;
                n += 1;
            }
        }
        for dead in r..self.len {
            self.missing(dead, seat);
        }
        for m in &mut ledger.marks[..ledger.used] {
            if m.factory != 0 && m.exit == 0 {
                m.exit = world.own_bld[..world.own_bld_len].iter().find(|b| b.handle == m.factory).map_or(0, |b| b.cell);
            }
        }
        let detached = &mut self.detached;
        let known = detached.entries().len();
        let mut previous = [0; MAX_OWN];
        for (h, e) in previous.iter_mut().zip(detached.entries()) { *h = e.handle; }
        use crate::production::ledger::{Birth, Mark};
        let mut attach = |b: Birth, mark: Option<Mark>| {
            #[cfg(not(feature = "play"))]
            crate::earmark_log::birth(b,mark);
            let Some(idx) = world.own_units().iter().position(|u| u.handle == b.h) else { return };
            let u = &world.own[idx];
            let mut support = Entry { handle: b.h, ty: b.ty, ..ENTRY_EMPTY };
            let e = if u.support { &mut support }
                else if let Some(e) = next[..n].iter_mut().find(|e| e.handle == b.h) { e }
                else { return };
            if e.op == OP_PENDING {
                e.op = OP_POOL;
                #[cfg(all(feature = "ownership_trace", not(feature = "play")))]
                crate::ownership_trace::record("release", e);
            }
            let Some(m) = mark else {
                if b.attempts < 2 {
                    e.op = OP_PENDING;
                    #[cfg(all(feature = "ownership_trace", not(feature = "play")))]
                    crate::ownership_trace::record("hold", e);
                }
                return;
            };
            if m.plan_id == 0 || b.clone && m.owner != OP_POST { return; }
            #[cfg(not(feature = "play"))]
            let mut reason = "binding";
            e.publish_birth(m.owner, m.plan_id, m.role, world.frame, || match m.owner {
                OP_POST => {
                    let result = bunker::attach_birth(seat, b.h, b.ty, m.site, m.role, u.zone);
                    #[cfg(not(feature = "play"))]
                    if let Err(ref refusal) = result {
                        use bunker::PostRefusal::*;
                        reason = match refusal {
                            Missing => "missing",
                            Zone => "zone",
                            OtherCrew => "crew",
                            Type => "type",
                            Full => "full",
                        };
                    }
                    result.is_ok()
                }
                OP_AA => air_defense::attach_birth(seat, u, world.frame),
                _ => true,
            });
            #[cfg(not(feature = "play"))]
            if e.plan_id == m.plan_id {
                e.seq = m.seq;
                e.ask_id = m.ask_id;
                crate::earmark_log::member("attach",e,e.op,0);
            } else {
                crate::earmark_log::deny(&m, b.h, reason);
            }
            if u.support && e.plan_id != 0 && !detached.store(*e) {
                #[cfg(not(feature = "play"))]
                crate::earmark_log::member("drop",e,OP_POOL,4);
            }
        };
        let nearby = world.own_units().iter().enumerate().filter_map(|(i, u)| {
            if !missing_event[i] || u.cell == 0 { return None; }
            let mut vats = world.own_bld[..world.own_bld_len].iter().filter(|p|
                p.cell != 0 && dist2(p.cell, u.cell) <= 9 && bunker::is_vat(p.ty));
            let vat = vats.next()?.handle;
            vats.next().is_none().then_some((u.handle, u.ty, vat))
        });
        publication::sync(ledger, world.frame, OP_POST, |b| {
            let Some((i,u)) = world.own_units().iter().enumerate().find(|(_,u)| u.handle == b.h) else { return false };
            if restored[i] || previous[..known].contains(&b.h) { return false; }
            if self.roster[..self.len].iter().any(|e| e.handle == b.h && e.op != OP_PENDING) { return false; }
            b.ty = u.ty;
            b.cell = u.cell;
            b.house = world.me;
            b.producer_missing = b.producer != 0
                && !world.own_bld[..world.own_bld_len].iter().any(|p| p.handle == b.producer);
            b.vats = [0; 4];
            for (j, vat) in world.own_bld[..world.own_bld_len].iter()
                .filter(|p| bunker::is_vat(p.ty)).enumerate() {
                if j == b.vats.len() { b.vats = [-1, 0, 0, 0]; break; }
                b.vats[j] = vat.handle;
            }
            b.clone = world.own_bld[..world.own_bld_len].iter().any(|p|
                (p.handle == b.producer || (b.producer == 0 && dist2(p.cell, b.cell) <= 36)) && bunker::is_vat(p.ty));
            true
        }, |exit, cell| {
            if exit == 0 || dist2(exit, cell) > 36 { return None; }
            let zone = bunker::zone_near(exit);
            (zone >= 0 && zone == bunker::zone_near(cell)).then(|| dist2(exit,cell))
        }, nearby, &mut attach);
        #[cfg(not(feature = "play"))]
        prof!("earmark.sync.end");
        #[cfg(not(feature = "play"))]
        for e in &next[..n] {
            if e.plan_id != 0 && e.loan_reason == 0 && e.op != e.purpose {
                crate::earmark_log::member("mismatch", e, e.op, 0);
            }
        }
        self.roster = next;
        #[cfg(all(feature = "ownership_trace", not(feature = "play")))]
        crate::ownership_trace::snapshot(world.frame, &self.roster[..n], detached.entries());
        self.len = n;
        charge(COST_STEP * 2 * (n + world.own_len) as i64);
        // Kills near a squad are that operation's.
        for &(value, cell) in &world.killed[..world.killed_len] {
            let mut best = (i64::MAX, OPS);
            for (o, op) in self.ops.iter().enumerate() {
                if o == OP_POOL as usize || op.squad.centroid == 0 {
                    continue;
                }
                let d = dist2(op.squad.centroid, cell);
                let reach = i64::from(p().fight_radius + 6);
                if d <= reach * reach && d < best.0 {
                    best = (d, o);
                }
            }
            if best.1 < OPS {
                self.ops[best.1].kills += value;
                self.ops[best.1].kills_now += value;
                crate::engage_log::killed(best.1, value);
            }
        }
    }

    /// Visible riders are already counted by production. Count only absent
    /// members here, including planned riders inside a transport.
    pub fn absent(&self, world: &WorldView, op: u8, accepts: impl Fn(i64) -> bool) -> i32 {
        self.detached.entries().iter().filter(|e| e.purpose == op && accepts(e.ty)
            && !world.own_units().iter().any(|u| u.handle == e.handle)).count() as i32
    }

    fn missing(&mut self, k: usize, seat: usize) {
        let e = self.roster[k];
        if e.plan_id == 0 { self.book_loss(e, seat); }
        else if !self.detached.store(e) {
            #[cfg(not(feature = "play"))]
            crate::earmark_log::member("drop",&e,OP_POOL,4);
        }
    }

    pub fn transferred(&mut self, seat: usize, h: i64) {
        #[cfg(not(feature = "play"))]
        if let Some(e) = self.detached.entries().iter().chain(&self.roster[..self.len]).find(|e| e.handle == h) {
            crate::earmark_log::member("drop",e,OP_POOL,2);
        }
        self.detached.take(h);
        if let Some(i) = self.roster[..self.len].iter().position(|e| e.handle == h) {
            self.roster.copy_within(i+1..self.len, i);
            self.len -= 1;
        }
        bunker::forget(seat, h);
        air_defense::forget(seat, h);
    }

    pub fn killed_member(&mut self, h: i64, seat: usize) {
        #[cfg(not(feature = "play"))]
        if let Some(e) = self.detached.entries().iter().chain(&self.roster[..self.len]).find(|e| e.handle == h) {
            crate::earmark_log::member("drop",e,OP_POOL,1);
        }
        bunker::forget(seat,h);
        if let Some(e) = self.detached.take(h) {
            self.book_loss(e, seat);
        } else if let Some(e) = self.roster[..self.len].iter_mut().find(|e| e.handle == h) {
            // Normal loss accounting happens when this handle leaves the roster.
            e.plan_id = 0;
            #[cfg(all(feature = "ownership_trace", not(feature = "play")))]
            crate::ownership_trace::record("killed", e);
        }
    }

    fn book_loss(&mut self, e: Entry, seat: usize) {
        let op = &mut self.ops[e.op as usize];
        op.losses += i64::from(e.value);
        op.losses_now += i64::from(e.value);
        self.lost_units += 1;
        crate::engage_log::lost(seat, e.op, e.handle, e.value);
    }

    /// Indices into `world.own` of operation `op`'s units that are not
    /// repairing.
    pub fn members(&self, op: u8, frame: i32) -> &'static [u16] {
        let buf = members_buf();
        let mut n = 0;
        for e in &self.roster[..self.len] {
            if e.op == op && e.return_until <= frame && e.repair_until <= frame && n < MAX_MEMBERS {
                buf[n] = e.idx;
                n += 1;
            }
        }
        &buf[..n]
    }

    /// `members`, those that go out with a squad in `mode` launched at
    /// `since` first (`logic::goes_out`): returns the list and how many of
    /// it go out; the rest wait at the rally point.
    pub fn members_by_join(&self, op: u8, frame: i32, since: i32, mode: u8) -> (&'static [u16], usize) {
        let buf = members_buf();
        let mut n = 0;
        let mut early = 0;
        for late in [false, true] {
            for e in &self.roster[..self.len] {
                if e.op == op && e.return_until <= frame && e.repair_until <= frame && !crate::logic::goes_out(mode, e.joined, since) == late && n < MAX_MEMBERS {
                    buf[n] = e.idx;
                    n += 1;
                }
            }
            if !late {
                early = n;
            }
        }
        (&buf[..n], early)
    }

    /// Owned value and count per operation.
    pub fn tally(&mut self) {
        for op in self.ops.iter_mut() {
            op.owned = 0;
            op.owned_units = 0;
        }
        for e in &self.roster[..self.len] {
            let op = &mut self.ops[e.op as usize];
            op.owned += i64::from(e.value);
            op.owned_units += 1;
        }
    }

    /// How well unit `u` suits operation `op`, percent (0: not at all).
    fn suitability(world: &WorldView, op: u8, i: u16) -> i32 {
        let u = &world.own[i as usize];
        // Guardian GIs (r5, user 12-06) stay out of every operation: the
        // production layer keeps them deployed at home.
        if crate::production::class(u.ty).guard {
            return 0;
        }
        let ground_ok = u.air || u.zone == world.home_zone;
        match op {
            OP_HOME => {
                if u.category == 0 {
                    130
                } else if u.air {
                    60
                } else {
                    100
                }
            }
            OP_ATTACK if ground_ok => {
                if u.air {
                    100
                } else if u.category == 0 {
                    90
                } else {
                    130
                }
            }
            OP_HARASS if ground_ok && !u.air && u.category == 1 && u.speed >= p().harass_min_speed => 100,
            _ => 0,
        }
    }

    /// Steps 1-3 of the allocation (module docs).
    pub fn allocate<const RETRY: bool>(&mut self, world: &WorldView, frame: i32) {
        if world.frame != self.now || frame < self.now { return; }
        self.tally();
        let slack = i64::from(p().release_slack_pct);
        // 1. Release.
        for o in [OP_HOME, OP_ATTACK, OP_HARASS] {
            let op = &self.ops[o as usize];
            if op.engaged() || op.owned <= op.budget * (100 + slack) / 100 {
                continue;
            }
            let mut excess = op.owned - op.budget;
            for e in self.roster[..self.len].iter_mut().rev() {
                if excess <= 0 {
                    break;
                }
                if e.op == o && e.plan_id == 0 && e.loan_from == 0 && !(o == OP_HOME && self.core[..self.core_n].contains(&e.handle)) {
                    excess -= i64::from(e.value);
                    e.transfer(OP_POOL, world.frame, frame);
                }
            }
        }
        self.tally();
        // Bound the work of the next gather. A deferred allocation can
        // otherwise move an entire accumulated pool into one sortie.
        let attack_limit = p().attack_max_units;
        // 2. Bids for the pool.
        for k in 0..self.len {
            let e = self.roster[k];
            if e.op != OP_POOL || e.repair_until > frame {
                continue;
            }
            let mut best = (0i64, OP_POOL);
            for o in [OP_HOME, OP_ATTACK, OP_HARASS] {
                let op = &self.ops[o as usize];
                if op.paused || op.owned >= op.budget || (RETRY && o == OP_ATTACK && op.owned_units >= attack_limit) {
                    continue;
                }
                let bid = i64::from(op.priority) * i64::from(Self::suitability(world, o, e.idx));
                if bid > best.0 {
                    best = (bid, o);
                }
            }
            if best.1 != OP_POOL {
                self.roster[k].transfer(best.1, world.frame, frame);
                let op = &mut self.ops[best.1 as usize];
                op.owned += i64::from(e.value);
                op.owned_units += 1;
            }
        }
        // 3. Taking from a lower-priority operation.
        let margin = i64::from(100 + p().steal_margin_pct);
        for taker in [OP_HOME, OP_ATTACK, OP_HARASS] {
            for giver in [OP_HARASS, OP_ATTACK, OP_HOME] {
                if taker == giver {
                    continue;
                }
                let (t, g) = (&self.ops[taker as usize], &self.ops[giver as usize]);
                if t.paused
                    || t.owned >= t.budget
                    || g.engaged()
                    || i64::from(t.priority) * 100 < i64::from(g.priority) * margin
                {
                    continue;
                }
                let mut slots = if RETRY && taker == OP_ATTACK { attack_limit - t.owned_units } else { i32::MAX };
                let mut need = t.budget - t.owned;
                for k in 0..self.len {
                    if need <= 0 || (RETRY && slots <= 0) {
                        break;
                    }
                    let e = self.roster[k];
                    if e.op == giver
                        && e.plan_id == 0
                        && e.loan_from == 0
                        && Self::suitability(world, taker, e.idx) > 0
                        && !(giver == OP_HOME && self.core[..self.core_n].contains(&e.handle))
                    {
                        if self.roster[k].transfer(taker, world.frame, frame) && RETRY { slots -= 1; }
                        need -= i64::from(e.value);
                    }
                }
                self.tally();
            }
        }
        charge(COST_STEP * 8 * self.len as i64);
    }

    /// Lends unit `k` to the emergency force.
    pub fn borrow(&mut self, k: usize, world: &WorldView, frame: i32) -> bool {
        let e = &mut self.roster[k];
        let u = &world.own[e.idx as usize];
        if u.handle != e.handle || u.carried || u.mission == vera20k_sdk::prelude::Mission::Enter as i8 {
            return false;
        }
        e.borrow(ALARM, frame + 150, world.frame, frame)
    }

    pub fn return_loans(&mut self) -> i32 {
        let mut n = 0;
        for e in &mut self.roster[..self.len] {
            n += i32::from(e.return_due(self.now, ALARM));
        }
        n
    }

    /// Damaged units leave their squads to repair; repaired ones rejoin.
    pub fn repairs(&mut self, world: &WorldView, exec: &mut Exec, frame: i32) {
        let p = p();
        let mut scan_left = 96;
        // Yard lines first: a ship dropped this pass gets no Enter below.
        mend::yard_tick(world, exec, frame);
        for e in self.roster[..self.len].iter_mut() {
            if !crate::breaker::urgent(70_000) {
                return;
            }
            let u = &world.own[e.idx as usize];
            // ft/d-defense: a bunker's unit stays in it.
            if u.handle != e.handle || u.hp <= 0 || matches!(e.op, OP_POST | OP_PENDING | OP_EXIT) {
                continue;
            }
            if e.op == OP_AIR {
                if e.repair_until != 0 && frame >= e.repair_until {
                    e.repair_rest = frame + p.repair_timeout;
                }
                if frame < e.repair_rest
                    || !crate::squad::air::repair(e.repair_until != 0, u, world, exec, frame) {
                    e.repair_until = 0;
                } else if e.repair_until == 0 {
                    e.repair_until = frame + p.repair_timeout;
                }
                continue;
            }
            if e.return_until > frame && world.home != 0 && dist2(u.cell, world.home) > 36 {
                mend::home(world, u, exec, frame);
                continue;
            }
            e.return_until = 0;
            // Only a repair order consumes the depot refusal history.
            let refused = || self.enter_refused.refused(u.handle, frame, p.repair_refused_frames);
            // A ship at a yard's berth stays until the yard has finished
            // it (cheap and quick there; taking it off at 85% left the
            // berth to the next ship with 14% to go, K-03-ship).
            let done_pct = if e.repair_until != 0 && mend::at_berth(world.me, u) { 100 } else { p.repair_done_pct };
            match crate::logic::repair_step(e.repair_until, u.hp, frame, done_pct) {
                RepairStep::Away => mend::send(world, u, exec, frame, refused()), // ft/k-crew K-03
                // A single medic services its queue serially. Allow one
                // extra half-timeout only for patients already beside it.
                // A yard line moves one ship at a time; its own stall check
                // (`mend::yard_tick`) bounds the wait, so ships in it extend
                // again.
                RepairStep::TimedOut if (!e.queue_extended || mend::in_yard(world.me, u.handle)) && mend::queued(world, u) => {
                    e.queue_extended = true;
                    e.repair_until = frame + p.repair_timeout / 2;
                    if e.loan_reason == SERVICE { e.loan_until = e.repair_until; }
                }
                RepairStep::Repaired | RepairStep::TimedOut => {
                    // A timed-out unit rests a whole timeout before retrying.
                    e.queue_extended = false;
                    e.repair_until = 0;
                    e.repair_rest = if u.hp < p.repair_done_pct { frame + p.repair_timeout } else { 0 };
                    mend::back(world.me, u.hp >= p.repair_done_pct); // ft/k-crew K-03
                    mend::yard_leave(world.me, u);
                    exec.forget(u.handle, frame);
                    if e.plan_id != 0 {
                        e.return_due(frame, SERVICE);
                        continue;
                    }
                    if world.home != 0 && !crate::squad::kinds::kind(u.ty).naval {
                        e.transfer(OP_HOME, world.frame, frame);
                        e.return_until = frame + p.repair_timeout;
                        mend::home(world, u, exec, frame);
                    } else {
                        // No home left. Release the unit to the reserve or pool.
                        crate::squad::reserve::after_repair(e, u, world, frame);
                        let to = crate::logic::op_after_repair(e.op, &[OP_HOME, OP_EMERGENCY, OP_RESERVE], OP_POOL);
                        e.transfer(to, world.frame, frame);
                    }
                }
                RepairStep::None => {
                    if matches!(e.op, OP_POOL | OP_HOME | OP_EMERGENCY | OP_RESERVE | OP_ATTACK)
                        && crate::tactics::step_back(world, u, exec, frame, &mut scan_left,
                            e.op == OP_ATTACK && self.ops[OP_ATTACK as usize].squad.commit_until > frame) {
                        continue;
                    }
                    // ft/i-special: a car bomb team or a raid keeps its units.
                    if needs_repair(u) && frame >= e.repair_rest
                        && !matches!(e.op, OP_EMERGENCY | OP_IVAN | OP_STEAL)
                        && mend::wants_trip(world, u)
                        && !u.carried && u.mission != vera20k_sdk::prelude::Mission::Enter as i8
                        && (e.plan_id == 0 || e.borrow(SERVICE, frame + p.repair_timeout, world.frame, frame))
                    {
                        e.repair_until = frame + p.repair_timeout;
                        mend::send(world, u, exec, frame, refused()); // ft/k-crew K-03
                    }
                }
            }
        }
    }

    /// One tactics pass for every operation.
    pub fn tactics(&mut self, world: &WorldView, strat: &mut Strategy, exec: &mut Exec, frame: i32) {
        if gate!("repair", crate::breaker::urgent(130_000)) {
            measured!("repair", self.repairs(world, exec, frame));
        }
        if gate!("attack", crate::breaker::urgent(200_000)) {
            measured!("attack", main_attack::tactics(self, world, strat, exec, frame));
        }
        if crate::breaker::urgent(130_000) {
            home_defense::tactics(self, world, strat, exec, frame, OP_HOME);
        }
        if crate::breaker::urgent(130_000) {
            home_defense::tactics(self, world, strat, exec, frame, OP_EMERGENCY);
        }
        if crate::breaker::urgent(130_000) {
            home_defense::tactics(self, world, strat, exec, frame, OP_FRONT);
        }
        if crate::breaker::admit(130_000) {
            harass::tactics(self, world, strat, exec, frame);
        }
    }

    /// p0/sc-port W1c: part `part` of the main attack's read-ahead target
    /// search (`main_attack::prepare`).
    pub fn prepare_attack_part(&self, world: &WorldView, part: u8, parts: u8) {
        main_attack::prepare(self, world, part, parts);
    }

    /// Returns whether the main attack got its planning pass.
    pub fn plan(&mut self, world: &WorldView, strat: &mut Strategy, frame: i32) -> bool {
        let planned = gate!("main", crate::breaker::admit(200_000));
        if planned {
            measured!("main", main_attack::plan(self, world, strat, frame));
        }
        prof!("p6.main");
        if crate::breaker::admit(130_000) {
            home_defense::plan(self, world, strat, frame);
        }
        prof!("p6.home");
        if crate::breaker::admit(130_000) {
            harass::plan(self, world, strat, frame);
        }
        planned
    }
}
