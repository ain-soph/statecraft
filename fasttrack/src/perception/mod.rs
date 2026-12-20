//! Layer 1, perception: the only layer that reads the game state. Every
//! other layer reads the [`WorldView`] it fills (and orders through exec).
//!
//! [`Sensor`] is the interface; [`full_map::FullMap`] is the first
//! implementation (user decision 2026-12-06): it reads the whole map, with
//! no scouting, memory or unseen-force estimate, but it still
//! - scales enemy forces by their difficulty fire multiplier,
//! - sees cloaked units yet marks them (they need a detector to be shot),
//! - predicts enemy movement (clusters, their heading and arrival time).
//!
//! A later "fair" implementation (seat sight once #5755 lands, scouting,
//! memory, estimates) fills the same view.

pub mod disguise;
mod mirage;
pub mod full_map;

use crate::util::{cx, cy, dist2, lanchester_pct};

pub const MAX_OWN: usize = 320;
pub const MAX_OWN_BLD: usize = 160;
pub const MAX_EN: usize = 480;
pub const MAX_EN_BLD: usize = 320;
pub const MAX_ENEMIES: usize = 8;
pub const MAX_CLUSTERS: usize = 24;

/// What a layer above may know of one of our units. (The view carries
/// fields later layers will read: type, ownership, humans.)
#[derive(Clone, Copy)]
#[allow(dead_code)]
pub struct OwnUnit {
    pub handle: i64,
    pub ty: i64,
    pub cell: i64,
    pub hp: i32,
    pub category: i8,
    pub mission: i8,
    pub moving: bool,
    pub armed: bool,
    /// Not a combat unit the Forces domain plays (harvester, MCV, unarmed).
    pub support: bool,
    pub air: bool,
    /// `Zone_Crusher` of its cell: what it can drive to.
    pub zone: i32,
    pub speed: i32,
    /// Combat value (credits x health x our fire multiplier).
    pub value: i32,
    /// What its weapons can hit (`logic::HIT_*`): cap3, its current
    /// weapon (an IFV's gunner slot, a deploy-fire infantry's stance; 0
    /// for a passenger of a closed transport).
    pub hits: u8,
    /// cap3: 1 + the weapon slot it fires whatever the target (an IFV's
    /// gunner slot); 0 when it picks per target (0 keeps the seat tables
    /// zero, out of the wasm data segment).
    pub gun: u8,
    /// In a transport (r4): no orders but unloading.
    pub carried: bool,
}

#[derive(Clone, Copy)]
#[allow(dead_code)]
pub struct Building {
    pub handle: i64,
    pub ty: i64,
    pub cell: i64,
    pub hp: i32,
    pub cost: i32,
    pub flags: u16,
    pub defense: bool,
    /// Owner's index in `enemies` (enemy buildings), else 0.
    pub owner: u8,
}

#[derive(Clone, Copy)]
#[allow(dead_code)]
pub struct EnemyUnit {
    pub handle: i64,
    pub ty: i64,
    pub cell: i64,
    pub hp: i32,
    pub category: i8,
    pub armed: bool,
    pub cloaked: bool,
    pub air: bool,
    pub harvester: bool,
    pub owner: u8,
    /// Combat value with its owner's difficulty fire multiplier.
    pub value: i32,
    /// Movement since the last sense, cells per 100 frames (prediction).
    pub vx: i32,
    pub vy: i32,
    /// cap3: what its current weapon hits (as `OwnUnit::hits`).
    pub hits: u8,
    /// cap3: as `OwnUnit::gun`.
    pub gun: u8,
}

#[derive(Clone, Copy)]
#[allow(dead_code)]
pub struct EnemyHouse {
    pub handle: i64,
    pub index: i64,
    pub human: bool,
    /// Difficulty fire multiplier, percent.
    pub fire_pct: i32,
    /// Its base: the centroid of its buildings, 0 when it has none.
    pub base: i64,
    pub base_value: i64,
    pub army_value: i64,
}

/// A group of enemy combat units moving together, with where it heads.
#[derive(Clone, Copy)]
pub struct Cluster {
    pub cell: i64,
    pub value: i64,
    pub count: i32,
    pub vx: i32,
    pub vy: i32,
    /// Frames until it reaches our base at its current heading and speed;
    /// 0 when already there, `i32::MAX` when it is not coming.
    pub eta_home: i32,
    #[allow(dead_code)]
    pub owner: u8,
}

#[derive(Clone, Copy)]
pub struct WorldView {
    pub grid_seat: usize,
    /// Per own type: had, lost, killed (r3, user 12-06: what pays off);
    /// own units and defenses seen so far; own harvesters (lost ones).
    pub types: crate::logic::TypeStats,
    pub seen: crate::logic::HandleSet,
    pub harv: crate::logic::HarvWatch,
    pub harv_now: i32,
    pub frame: i32,
    pub me: i64,
    pub sensed: bool,
    pub own: [OwnUnit; MAX_OWN],
    pub own_len: usize,
    pub own_bld: [Building; MAX_OWN_BLD],
    pub own_bld_len: usize,
    pub enemies: [EnemyHouse; MAX_ENEMIES],
    pub enemies_len: usize,
    pub en: [EnemyUnit; MAX_EN],
    pub en_len: usize,
    pub armed_air: bool,
    pub en_bld: [Building; MAX_EN_BLD],
    pub en_bld_len: usize,
    pub clusters: [Cluster; MAX_CLUSTERS],
    pub clusters_len: usize,
    /// Exclusive unit ends in the current read, in enemy house order.
    pub owner_end: [usize; MAX_ENEMIES],
    /// First cluster and count per house in the last completed derive.
    pub of_owner: [usize; MAX_ENEMIES],
    pub owner_n: [usize; MAX_ENEMIES],
    /// Our fire multiplier, percent.
    pub my_fire_pct: i32,
    /// Base centre (yard, else buildings' centroid), radius of the home
    /// zone, and the value of what stands in it.
    pub home: i64,
    pub home_radius: i64,
    pub base_value: i64,
    pub home_zone: i32,
    pub army_value: i64,
    pub defense_value: i64,
    pub depot: i64,
    /// Movement model: cells per 1000 frames per point of `Speed=`,
    /// calibrated from our own units.
    pub kspeed: i64,
    /// Enemy value destroyed since the last sense, and where (for the
    /// exchange ratio of the operation that fought there).
    pub killed: [(i64, i64); 32],
    pub killed_len: usize,
    /// The sensor's own record of past sightings.
    pub track: full_map::Track,
}

type EnemyIndex = crate::spatial::Buckets<{ MAX_EN + MAX_EN_BLD }>;
static mut INDEX: (Option<(i64, i32)>, EnemyIndex) = (None, EnemyIndex::EMPTY);

pub fn reset_index() {
    // SAFETY: scenario start runs before the first snapshot query.
    unsafe { INDEX.0 = None };
}

impl WorldView {
    pub const EMPTY: Self = Self {
        types: crate::logic::TypeStats::EMPTY,
        seen: crate::logic::HandleSet::EMPTY,
        harv: crate::logic::HarvWatch::EMPTY,
        harv_now: 0,
        grid_seat: 0,
        frame: 0,
        me: 0,
        sensed: false,
        own: [OwnUnit {
            handle: 0,
            ty: 0,
            cell: 0,
            hp: 0,
            category: 0,
            mission: 0,
            moving: false,
            armed: false,
            support: false,
            air: false,
            zone: 0,
            speed: 0,
            value: 0,
            hits: 0,
            gun: 0,
            carried: false,
        }; MAX_OWN],
        own_len: 0,
        own_bld: [Building {
            handle: 0,
            ty: 0,
            cell: 0,
            hp: 0,
            cost: 0,
            flags: 0,
            defense: false,
            owner: 0,
        }; MAX_OWN_BLD],
        own_bld_len: 0,
        enemies: [EnemyHouse {
            handle: 0,
            index: 0,
            human: false,
            fire_pct: 0,
            base: 0,
            base_value: 0,
            army_value: 0,
        }; MAX_ENEMIES],
        enemies_len: 0,
        en: [EnemyUnit {
            handle: 0,
            ty: 0,
            cell: 0,
            hp: 0,
            category: 0,
            armed: false,
            cloaked: false,
            air: false,
            harvester: false,
            owner: 0,
            value: 0,
            vx: 0,
            vy: 0,
            hits: 0,
            gun: 0,
        }; MAX_EN],
        en_len: 0,
        armed_air: false,
        en_bld: [Building {
            handle: 0,
            ty: 0,
            cell: 0,
            hp: 0,
            cost: 0,
            flags: 0,
            defense: false,
            owner: 0,
        }; MAX_EN_BLD],
        en_bld_len: 0,
        clusters: [Cluster {
            cell: 0,
            value: 0,
            count: 0,
            vx: 0,
            vy: 0,
            eta_home: 0,
            owner: 0,
        }; MAX_CLUSTERS],
        clusters_len: 0,
        of_owner: [0; MAX_ENEMIES],
        owner_end: [0; MAX_ENEMIES],
        owner_n: [0; MAX_ENEMIES],
        my_fire_pct: 0,
        home: 0,
        home_radius: 0,
        base_value: 0,
        home_zone: 0,
        army_value: 0,
        defense_value: 0,
        depot: 0,
        kspeed: 0,
        killed: [(0, 0); 32],
        killed_len: 0,
        track: full_map::Track::EMPTY,
    };

    pub fn own_units(&self) -> &[OwnUnit] {
        &self.own[..self.own_len]
    }

    pub fn enemy_units(&self) -> &[EnemyUnit] {
        &self.en[..self.en_len]
    }

    pub fn enemy_buildings(&self) -> &[Building] {
        &self.en_bld[..self.en_bld_len]
    }

    pub fn clusters(&self) -> &[Cluster] {
        &self.clusters[..self.clusters_len]
    }

    /// Frames a unit of `Speed=` `speed` needs for `cells` cells.
    pub fn travel_frames(&self, cells: i64, speed: i32) -> i64 {
        let per_kframe = (self.kspeed * i64::from(speed.max(1))).max(1);
        cells * 1000 / per_kframe
    }

    /// cap3 item 3: cells from home to the nearest enemy base (0 unknown).
    pub fn base_span(&self) -> i64 {
        if self.home == 0 {
            return 0;
        }
        self.enemies[..self.enemies_len].iter().filter(|e| e.base != 0).map(|e| crate::util::dist(e.base, self.home)).min().unwrap_or(0)
    }

    /// cap3 item 3: `cell`'s distance from home in permille of `span`
    /// (`base_span`; -1 unknown): "near" as a share of the way between
    /// the bases.
    pub fn span_pm(&self, cell: i64, span: i64) -> i64 {
        if span <= 0 || cell == 0 {
            return -1;
        }
        crate::util::dist(cell, self.home) * 1000 / span
    }

    /// Snapshot indices below MAX_EN are units, the rest are buildings.
    /// The result owns its bits, so nested queries may reuse the scratch.
    pub fn nearby(&self, cell: i64, radius: i64) -> crate::spatial::Candidates {
        // SAFETY: single-threaded module. A seat publishes one immutable
        // roster per sense frame. No reference escapes the query.
        let (key, index) = unsafe { &mut *(&raw mut INDEX) };
        if *key != Some((self.me, self.frame)) {
            index.clear();
            for (i, u) in self.enemy_units().iter().enumerate() {
                index.insert(i, cx(u.cell), cy(u.cell));
            }
            for (i, b) in self.enemy_buildings().iter().enumerate() {
                if b.defense {
                    index.insert(MAX_EN + i, cx(b.cell), cy(b.cell));
                }
            }
            *key = Some((self.me, self.frame));
        }
        index.near(cx(cell), cy(cell), radius)
    }

    /// Enemy (units, defenses) value within `radius` cells of `cell`;
    /// defenses at `defense_weight_pct`. Air units count only with
    /// `with_air`.
    pub fn enemy_value_near(&self, cell: i64, radius: i64, defense_weight_pct: i64) -> (i64, i64) {
        if let Some(g) = crate::grid_build::get(self) {
            return g.values(crate::util::cx(cell), crate::util::cy(cell), radius, Some(defense_weight_pct));
        }
        let r2 = radius * radius;
        let mut units = 0;
        let mut defenses = 0;
        for i in self.nearby(cell, radius) {
            if i < MAX_EN {
                let u = &self.en[i];
                if u.armed && dist2(u.cell, cell) <= r2 {
                    units += i64::from(u.value);
                }
            } else {
                let b = &self.en_bld[i - MAX_EN];
                if dist2(b.cell, cell) <= r2 {
                    let fire = self.enemies[b.owner as usize].fire_pct;
                    defenses += i64::from(b.cost) * i64::from(b.hp) / 100 * i64::from(fire) / 100 * defense_weight_pct / 100;
                }
            }
        }
        (units, defenses)
    }

    /// Our combat value within `radius` of `cell` (units and defenses,
    /// these at `defense_weight_pct` like the enemy's).
    pub fn own_value_near(&self, cell: i64, radius: i64, defense_weight_pct: i64) -> i64 {
        let r2 = radius * radius;
        let mut value = 0;
        for u in self.own_units() {
            if !u.support && dist2(u.cell, cell) <= r2 {
                value += i64::from(u.value);
            }
        }
        for b in &self.own_bld[..self.own_bld_len] {
            if b.defense && dist2(b.cell, cell) <= r2 {
                value += i64::from(b.cost) * i64::from(b.hp) / 100 * i64::from(self.my_fire_pct) / 100 * defense_weight_pct / 100;
            }
        }
        value
    }

    /// The local Lanchester ratio around `cell` for a squad worth `ours`.
    pub fn local_ratio(&self, cell: i64, radius: i64, ours: i64, defense_weight_pct: i64) -> i64 {
        let (u, d) = self.enemy_value_near(cell, radius, defense_weight_pct);
        lanchester_pct(ours, u + d)
    }
}

/// The perception interface (static dispatch: one implementation is
/// compiled in per menu entry).
pub trait Sensor {
    /// The full refresh, once per think.
    fn sense(world: &mut WorldView, frame: i32);
    /// The cheap refresh before a tactics pass: our units' places, health
    /// and missions, by handle.
    fn track_own(world: &mut WorldView, frame: i32);
}
