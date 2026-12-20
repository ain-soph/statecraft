//! The full-map perception (user decision 2026-12-06): reads every object
//! on the map through `find` without a sight clause. No scouting, memory or
//! estimate of unseen forces; difficulty multipliers, cloaking marks and
//! movement prediction stay.

use vera20k_sdk::prelude::*;
use vera20k_sdk::{get, get_many};

use super::{Building, Cluster, EnemyHouse, EnemyUnit, MAX_CLUSTERS, MAX_EN, MAX_EN_BLD, MAX_ENEMIES, MAX_OWN, MAX_OWN_BLD, OwnUnit, Sensor, WorldView};
use crate::exec::{COST_FIND_PAGE, COST_FIND_ROW, COST_GET, COST_ROW_PROP, COST_STEP, charge};
use crate::params::{p, parse_pct};
use crate::util::{
    F_ARMED, F_DEPLOY_HITS, F_DEPOT, F_GUNNER, F_HARVESTER, F_MCV, F_OPEN_TOP, F_YARD, TypeInfo, cell_at, cx, cy, dist, dist2,
    on_map_cell, toward, type_info, type_seen, watch_kills,
};

/// `Mission` of an object with none: a factory's product before it exits.
const NO_MISSION: i64 = 255;
const PAGE: usize = 64;
const OBJ_PROPS: [i32; 9] = [
    Prop::Type.0,
    Prop::Category.0,
    Prop::Cell.0,
    Prop::HealthPercent.0,
    Prop::Mission.0,
    Prop::Moving.0,
    Prop::PrimaryWeapon.0,
    Prop::Cloaked.0,
    // r4: the transport carrying it (0: none). Passengers read the
    // transport's cell and took ground orders (squad branch: AttackMove
    // refused 158, Move 70); `OwnUnit.carried` keeps orders off them.
    Prop::Transport.0,
];
const NP: usize = OBJ_PROPS.len();

// ------------------------------------------------------------------ Track

const TRACK: usize = 2048;
const PROBES: usize = 16;

#[derive(Clone, Copy)]
struct Seen {
    handle: i64,
    cell: i64,
    value: i32,
    frame: i32,
}

const SEEN_EMPTY: Seen = Seen {
    handle: 0,
    cell: 0,
    value: 0,
    frame: 0,
};

/// Where each object was at the last senses (movement, kills, the speed
/// model), by handle.
#[derive(Clone, Copy)]
pub struct Track {
    slots: [Seen; TRACK],
    last_frame: i32,
    /// A sense has run (kills are counted from the second on).
    primed: bool,
    /// p0/sc-port W1c: the slots this sense (`cur`) and the last one
    /// (`prev`) wrote with a value (enemy units): the kill pass reads only
    /// those, in slot order, instead of all 2048 (37k operations).
    cur: [u64; TRACK / 64],
    prev: [u64; TRACK / 64],
    /// W1c: the frame of the sense before the last one (`derive`'s kills).
    prev_frame: i32,
}

impl Track {
    pub const EMPTY: Self = Self {
        slots: [SEEN_EMPTY; TRACK],
        last_frame: 0,
        primed: false,
        cur: [0; TRACK / 64],
        prev: [0; TRACK / 64],
        prev_frame: 0,
    };

    fn mark(&mut self, at: usize, value: i32) {
        if value > 0 {
            self.cur[at / 64] |= 1 << (at % 64);
        }
    }

    /// The previous sighting of `handle`, and records this one.
    fn update(&mut self, handle: i64, cell: i64, value: i32, frame: i32) -> Option<Seen> {
        let start = (handle as u64 as usize).wrapping_mul(2654435761) % TRACK;
        let mut free = None;
        for k in 0..PROBES {
            let at = (start + k) % TRACK;
            let s = self.slots[at];
            if s.handle == handle {
                self.slots[at] = Seen {
                    handle,
                    cell,
                    value,
                    frame,
                };
                self.mark(at, value);
                return (s.frame >= self.last_frame).then_some(s);
            }
            if free.is_none() && (s.handle == 0 || s.frame < self.last_frame) {
                free = Some(at);
            }
            // Slots are replaced in place, never cleared. A matching
            // handle cannot lie beyond a never-used slot. Keep the
            // earliest stale slot as the insertion point.
            if s.handle == 0 {
                break;
            }
        }
        if let Some(at) = free {
            self.slots[at] = Seen {
                handle,
                cell,
                value,
                frame,
            };
            self.mark(at, value);
        }
        None
    }
}

pub struct FullMap;

static mut ROWS: [i64; PAGE * NP] = [0; PAGE * NP];
static mut PAGE_BUF: [i64; PAGE] = [0; PAGE];

fn rows() -> &'static mut [i64; PAGE * NP] {
    // SAFETY: single-threaded scratch, used within one call.
    unsafe { &mut *(&raw mut ROWS) }
}

fn page_buf() -> &'static mut [i64; PAGE] {
    // SAFETY: as `rows`.
    unsafe { &mut *(&raw mut PAGE_BUF) }
}

/// Fire multiplier of a difficulty section (`100 / ROF`), percent.
fn section_fire_pct(section: &str) -> i32 {
    let mut buf = [0u8; 24];
    let rof = Rules::get(section, "ROF", &mut buf)
        .ok()
        .and_then(parse_pct)
        .unwrap_or(100)
        .max(10);
    10_000 / rof
}

/// The fire multiplier of a house: humans play [Normal]; computers the
/// assumed difficulty (Brutal: [Easy], the inverted table).
pub fn fire_pct(human: bool) -> i32 {
    if human {
        return section_fire_pct("Normal");
    }
    match p().assumed_ai_fire_pct {
        0 => section_fire_pct("Easy"),
        v => v,
    }
}

// One split bot per instance. Tracking uses the cycle timestamp,
// while the scheduler records the actual publication frame.
static mut BACK: WorldView = WorldView::EMPTY;
#[derive(Default)]
struct Scan {
    initial: bool,
    first: bool,
    units: Changes,
    buildings: Changes,
    own: Changes,
    fire_changed: bool,
    initialized: bool,
    pages: crate::breaker::Pages,
    speed_sum: i64,
    speed_n: i64,
    harv: [i64; crate::logic::HARV_WATCH],
    harv_n: usize,
    pax_n: usize,
    home: bool,
    own_done: bool,
    enemy: usize,
    center: (i64, i64, i64, i64),
    en_from: usize,
}

impl Scan {
    fn room(&self, cost: i32) -> bool {
        (!self.initial || crate::breaker::initial_slice_room(vera20k_sdk::budget_left()))
            && crate::breaker::urgent(cost)
    }
}

use crate::shared_grid::Changes;
// track_own changes the front buffer between scans. Compare new rows
// with the last publication, even if tracking ran during a prefetch.
struct OwnJournal {
    published: [OwnUnit; MAX_OWN],
    dirty: Changes,
    tracked: bool,
}

static mut OWN: [OwnJournal; crate::MAX_SEATS] = [const { OwnJournal {
    published: WorldView::EMPTY.own,
    dirty: Changes([0; 8]),
    tracked: false,
} }; crate::MAX_SEATS];

// One thread. No borrow spans a sensor or assessment call.
fn pending_own(seat: usize) -> &'static mut OwnJournal {
    unsafe { &mut (*(&raw mut OWN))[seat - 1] }
}

pub(crate) fn take_own(seat: usize) -> Changes {
    let journal = pending_own(seat);
    if journal.tracked {
        // The assessment used live positions. Reconcile both now and
        // after publication, which may roll those positions back.
        journal.dirty = Changes([!0; 8]);
        return journal.dirty;
    }
    core::mem::take(&mut journal.dirty)
}

static mut SCAN: Option<Scan> = None;

impl FullMap {
    pub fn pending() -> bool {
        unsafe { (&*(&raw const SCAN)).is_some() }
    }

    // Single split seat. Only the completed back buffer is visible to consumers.
    pub fn sense_read(world: &mut WorldView, frame: i32, prefetch: bool) -> bool {
        if !crate::breaker::urgent(70_000) { return false; }
        let back = unsafe { &mut *(&raw mut BACK) };
        let slot = unsafe { &mut *(&raw mut SCAN) };
        let scan = slot.get_or_insert_with(|| {
            *back = *world;
            // On first publication every row is new. Invalidate all
            // three sets once instead of comparing against empty rows.
            let first = !world.sensed;
            let dirty = if first { Changes([!0; 8]) } else { Changes::default() };
            Scan { initial: first && crate::breaker::active(), first, own: dirty, units: dirty, buildings: dirty, ..Scan::default() }
        });
        if !scan.own_done {
            if !Self::read_own(back, frame, scan) { return false; }
            scan.own_done = true;
            scan.pages = Default::default();
            scan.pax_n = 0;
        }
        if !prefetch && Self::read_enemy(back, back.frame, scan) && crate::breaker::urgent(45_000) {
            let journal = pending_own(back.grid_seat);
            journal.dirty.merge(scan.own);
            journal.published[..back.own_len].copy_from_slice(&back.own[..back.own_len]);
            journal.tracked = false;
            crate::grid_build::notify(scan.units, scan.buildings);
            *world = *back;
            *slot = None;
            return true;
        }
        false
    }

    /// W1c: what `sense` computes from its reads alone: the enemies
    /// destroyed since the last sense, and the clusters.
    pub fn derive(world: &mut WorldView) {
        // 4. Enemies seen at the last sense and gone now: destroyed (or
        // hidden in a transport), credited where they were.
        let prev_frame = world.track.prev_frame;
        world.killed_len = 0;
        if world.track.primed {
            // W1c: a slot with frame == prev_frame and a value was written
            // with that value by the last sense (a slot of that sense is
            // not free in this one), so `prev` holds every such slot; read
            // in slot order, as the pass over all slots did.
            'kills: for w in 0..TRACK / 64 {
                let mut bits = world.track.prev[w];
                // A slot refreshed on a different frame cannot be a kill.
                if world.frame != prev_frame {
                    bits &= !world.track.cur[w];
                }
                while bits != 0 {
                    let at = w * 64 + bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    if world.killed_len == world.killed.len() {
                        break 'kills;
                    }
                    let s = world.track.slots[at];
                    if s.handle != 0 && s.frame == prev_frame && s.value > 0 {
                        world.killed[world.killed_len] = (i64::from(s.value), s.cell);
                        world.killed_len += 1;
                    }
                }
            }
            charge(COST_STEP * TRACK as i64);
        }
        world.track.last_frame = world.frame;
        world.track.primed = true;
        prof!("s.killed");

        // 5. Clusters and where they head.
        cluster(world);
    }

    fn read_own(world: &mut WorldView, frame: i32, scan: &mut Scan) -> bool {
        let me = House(world.me);
        if !scan.initialized {
            world.frame = frame;
            world.sensed = true;
            world.track.prev_frame = world.track.last_frame;
            // W1c: the slots the last sense wrote with a value; this one's anew.
            world.track.prev = world.track.cur;
            world.track.cur = [0; TRACK / 64];

            // 1. Enemy houses.
            let mut houses = [NO_HANDLE; 16];
            let n_houses = Find::houses()
                .seen_by(me)
                .where_prop(Prop::Relation, Op::Eq, Relation::Enemy as i64)
                .where_prop(Prop::IsDefeated, Op::Eq, 0)
                .page(&mut houses, 0)
                .map(|r| r.0.min(MAX_ENEMIES));
            let Ok(n_houses) = n_houses else { return false };
            charge(COST_FIND_PAGE + COST_FIND_ROW * n_houses as i64);
            world.enemies_len = 0;
            for &raw in &houses[..n_houses] {
                let human = get(House(raw), Prop::IsHuman).unwrap_or(0) != 0;
                let old_fire = world.enemies[world.enemies_len].fire_pct;
                world.enemies[world.enemies_len] = EnemyHouse {
                    handle: raw,
                    index: get(House(raw), Prop::Index).unwrap_or(-1),
                    human,
                    fire_pct: fire_pct(human),
                    base: 0,
                    base_value: 0,
                    army_value: 0,
                };
                scan.fire_changed |= old_fire != world.enemies[world.enemies_len].fire_pct;
                world.enemies_len += 1;
                charge(2 * COST_GET);
            }

            prof!("s.houses");
            // 2. Our objects.

            world.own_len = 0;
            world.own_bld_len = 0;
            world.army_value = 0;
            world.defense_value = 0;
            world.depot = 0;
            scan.initialized = true;
        }
        let frame = world.frame;
        let my_fire = i64::from(world.my_fire_pct);
        if !scan.home {
            let mut find = Find::objects()
                .owned_by(me)
                .where_prop(Prop::Category, Op::Le, Category::Building as i64);
            while !scan.pages.done {
                if !scan.room(105_000) {
                    return false;
                }
                let page = page_buf();
                let Ok((n, next)) = find.page(&mut page[..32], scan.pages.after) else {
                    return false;
                };
                charge(COST_FIND_PAGE + COST_FIND_ROW * n as i64);
                let rows = rows();
                // get_many writes every value (0 where a property has none, e.g.
                // PrimaryWeapon of an unarmed unit) and returns the first non-Ok
                // status, so its error does not void the page.
                if n > 0 {
                    if get_many(&page[..n], &OBJ_PROPS, &mut rows[..n * NP]) == Err(vera20k_sdk::Status::Refused) { return false; }
                    charge(COST_ROW_PROP * (n * NP) as i64);
                    for i in 0..n {
                        let r = &rows[i * NP..i * NP + NP];
                        let (ty, category, cell, hp, mission) = (r[0], r[1], r[2], r[3], r[4]);
                        if !on_map_cell(cell) || mission == NO_MISSION || ty == 0 {
                            continue;
                        }
                        // W1c: one cache probe (`type_seen`); an own building's
                        // kill watch stays where it was (armed ones only, below).
                        let building = category == Category::Building as i64;
                        let info = type_seen(ty, r[6] != 0, false);
                        let armed = info.has(F_ARMED);
                        if building {
                            if world.own_bld_len < MAX_OWN_BLD {
                                world.own_bld[world.own_bld_len] = Building {
                                    handle: page[i],
                                    ty,
                                    cell,
                                    hp: hp as i32,
                                    cost: info.cost,
                                    flags: info.flags,
                                    defense: armed,
                                    owner: 0,
                                };
                                world.own_bld_len += 1;
                                if armed {
                                    world.defense_value += i64::from(info.cost) * hp / 100 * my_fire / 100;
                                    if world.seen.insert(page[i]) {
                                        world.types.built(ty);
                                    }
                                    watch_kills(ty);
                                }
                                if info.has(F_DEPOT) && world.depot == 0 {
                                    world.depot = page[i];
                                }
                            }
                            continue;
                        }
                        if world.own_len == MAX_OWN {
                            continue;
                        }
                        let (hits, gun) = row_hits(&info, category, page[i]);
                        if r[8] != 0 && scan.pax_n < PAX {
                            pax_buf()[scan.pax_n] = (r[8], ty, world.own_len);
                            scan.pax_n += 1;
                        }
                        let support = !armed || info.has(F_HARVESTER) || info.has(F_MCV);
                        let value = if support {
                            0
                        } else {
                            i64::from(info.cost) * hp / 100 * my_fire / 100
                        };
                        let air = category == Category::Aircraft as i64;
                        let handle = page[i];
                        let moving = r[5] != 0;
                        if let Some(prev) = world.track.update(handle, cell, 0, frame) {
                            let dt = i64::from(frame - prev.frame);
                            let d = dist(prev.cell, cell);
                            if moving && !air && d >= 2 && (20..=90).contains(&dt) && info.speed > 0 {
                                scan.speed_sum += d * 1000 * 1000 / (dt * i64::from(info.speed));
                                scan.speed_n += 1;
                            }
                        }
                        if world.seen.insert(handle) {
                            world.types.built(ty);
                        }
                        watch_kills(ty);
                        if info.has(F_HARVESTER) && scan.harv_n < scan.harv.len() {
                            scan.harv[scan.harv_n] = handle;
                            scan.harv_n += 1;
                        }
                        let new = OwnUnit {
                            handle,
                            ty,
                            cell,
                            hp: hp as i32,
                            category: category as i8,
                            mission: mission as i8,
                            moving,
                            armed,
                            support,
                            air,
                            zone: -1,
                            speed: info.speed,
                            value: value as i32,
                            hits,
                            gun,
                            carried: r[8] != 0,
                        };
                        if !scan.first {
                            let old = &pending_own(world.grid_seat).published[world.own_len];
                            if old.handle != new.handle
                                || old.ty != new.ty
                                || old.cell != new.cell
                                || old.gun != new.gun
                                || old.hits != new.hits
                                || old.air != new.air
                                || old.support != new.support
                                || (old.hp > 0) != (new.hp > 0)
                            {
                                scan.own.mark(world.own_len);
                            }
                        }
                        world.own[world.own_len] = new;
                        world.own_len += 1;
                        world.army_value += value;
                    }
                }
                scan.pages.advance(next);
            }
            if !scan.room(125_000) {
                return false;
            }
            if scan.pax_n > 0 {
                let mut ids = [(0i64, 0i64); MAX_OWN];
                for (k, u) in world.own[..world.own_len].iter().enumerate() {
                    ids[k] = (u.handle, u.ty);
                }
                let own = &mut world.own[..world.own_len];
                gunners(&pax_buf()[..scan.pax_n], &ids[..own.len()], |k, hits, gun| {
                    scan.own.mark(k);
                    if let Some(h) = hits {
                        own[k].hits = h;
                    }
                    if gun != 0 {
                        own[k].gun = gun;
                    }
                });
            }
            prof!("s.own");
            // Harvesters seen before and missing now: lost unless still alive
            // (docked in a refinery).
            world.harv_now = scan.harv_n as i32;
            world.harv.update(&scan.harv[..scan.harv_n], |h| {
                charge(COST_GET);
                get(Techno(h), Prop::Health).map_or(false, |hp| hp > 0)
            });
            if scan.speed_n >= 3 {
                // Mean of this think's samples, folded in at 25%.
                let sample = scan.speed_sum / scan.speed_n / 1000;
                world.kspeed = ((world.kspeed * 3 + sample) / 4).clamp(5, 80);
            }
            prof!("s.harv");
            // Zones of our ground combat units.
            for u in world.own[..world.own_len].iter_mut() {
                if !u.support && !u.air {
                    u.zone = get(Cell(u.cell), Prop::Zone_Crusher).unwrap_or(-1) as i32;
                    charge(COST_GET);
                }
            }
            prof!("s.zones");
            scan.home = true;
        }
        if !crate::commit::room(85_000) { return false; }
        locate_home(world);
        prof!("s.home");

        super::disguise::begin(world.me, p().think_frames);
        world.en_len = 0;
        world.armed_air = false;
        world.en_bld_len = 0;
        true
    }

    fn read_enemy(world: &mut WorldView, frame: i32, scan: &mut Scan) -> bool {
        let prev_frame = world.track.last_frame;
        // 3. Enemy objects, with movement and kills.
        while scan.enemy < world.enemies_len {
            let e = scan.enemy;
            let fire = i64::from(world.enemies[e].fire_pct);
            let mut find = Find::objects()
                .owned_by(House(world.enemies[e].handle))
                .where_prop(Prop::Category, Op::Le, Category::Building as i64);
            let (mut bx, mut by, mut bn, mut yard) = scan.center;
            let en_from = scan.en_from;
            while !scan.pages.done {
                if !scan.room(105_000) {
                    return false;
                }
                let page = page_buf();
                let Ok((n, next)) = find.page(&mut page[..32], scan.pages.after) else {
                    return false;
                };
                charge(COST_FIND_PAGE + COST_FIND_ROW * n as i64);
                let rows = rows();
                // get_many writes every value (0 where a property has none, e.g.
                // PrimaryWeapon of an unarmed unit) and returns the first non-Ok
                // status, so its error does not void the page.
                if n > 0 {
                    if get_many(&page[..n], &OBJ_PROPS, &mut rows[..n * NP]) == Err(vera20k_sdk::Status::Refused) { return false; }
                    charge(COST_ROW_PROP * (n * NP) as i64);
                    // Every accepted page has one fixed-width row per handle.
                    let records = rows[..n * NP].chunks_exact(NP);
                    for (&handle, r) in page[..n].iter().zip(records) {
                        let (ty, category, cell, hp, mission) = (r[0], r[1], r[2], r[3], r[4]);
                        if !on_map_cell(cell) || mission == NO_MISSION || ty == 0 {
                            continue;
                        }
                        // W1c: type, armed and kill watch in one probe.
                        let info = type_seen(ty, r[6] != 0, true);
                        let armed = info.has(F_ARMED);
                        if category == Category::Building as i64 {
                            if world.en_bld_len < MAX_EN_BLD {
                                let new = Building {
                                    handle,
                                    ty,
                                    cell,
                                    hp: hp as i32,
                                    cost: info.cost,
                                    flags: info.flags,
                                    defense: armed,
                                    owner: e as u8,
                                };
                                if !scan.first {
                                    let old = &world.en_bld[world.en_bld_len];
                                    if old.handle != new.handle
                                        || old.ty != new.ty
                                        || old.cell != new.cell
                                        || old.owner != new.owner
                                        || old.hp != new.hp
                                        || old.cost != new.cost
                                        || old.defense != new.defense
                                        || scan.fire_changed
                                    {
                                        scan.buildings.mark(world.en_bld_len);
                                    }
                                }
                                world.en_bld[world.en_bld_len] = new;
                                world.en_bld_len += 1;
                                world.enemies[e].base_value += i64::from(info.cost);
                                bx += cx(cell);
                                by += cy(cell);
                                bn += 1;
                                if yard == 0 && info.has(F_YARD) {
                                    yard = cell;
                                }
                            }
                            continue;
                        }
                        if world.en_len == MAX_EN {
                            continue;
                        }
                        let combat = armed && !info.has(F_HARVESTER);
                        let value = if combat {
                            i64::from(info.cost) * hp / 100 * fire / 100
                        } else {
                            i64::from(info.cost) * hp / 100
                        };
                        let (mut vx, mut vy) = (0, 0);
                        if let Some(prev) = world.track.update(handle, cell, value as i32, frame).filter(|p| p.cell != cell) {
                            let dt = i64::from(frame - prev.frame).max(1);
                            vx = ((cx(cell) - cx(prev.cell)) * 100 / dt) as i32;
                            vy = ((cy(cell) - cy(prev.cell)) * 100 / dt) as i32;
                        }
                        // ft/d-defense item 8: a disguise not seen through yet.
                        if super::disguise::hidden(world, handle, ty, cell, frame, r[5] != 0) {
                            continue;
                        }
                        let (hits, gun) = row_hits(&info, category, handle);
                        if r[8] != 0 && scan.pax_n < PAX {
                            pax_buf()[scan.pax_n] = (r[8], ty, world.en_len);
                            scan.pax_n += 1;
                        }
                        let air = category == Category::Aircraft as i64 || info.has(crate::util::F_FLIES);
                        let new = EnemyUnit {
                            handle,
                            ty,
                            cell,
                            hp: hp as i32,
                            category: category as i8,
                            armed: combat,
                            cloaked: r[7] != 0,
                            air,
                            harvester: info.has(F_HARVESTER),
                            owner: e as u8,
                            value: value as i32,
                            vx,
                            vy,
                            hits,
                            gun,
                        };
                        if !scan.first {
                            let old = &world.en[world.en_len];
                            if old.handle != new.handle
                                || old.ty != new.ty
                                || old.cell != new.cell
                                || old.owner != new.owner
                                || old.hits != new.hits
                                || old.air != new.air
                                || old.armed != new.armed
                                || old.harvester != new.harvester
                                || old.value != new.value
                            {
                                scan.units.mark(world.en_len);
                            }
                        }
                        world.en[world.en_len] = new;
                        world.en_len += 1;
                        if combat {
                            if air && hp > 0 {
                                world.armed_air = true;
                            }
                            world.enemies[e].army_value += value;
                        }
                    }
                }
                scan.center = (bx, by, bn, yard);
                scan.pages.advance(next);
            }
            if scan.pax_n > 0 {
                if !crate::commit::room(95_000) { return false; }
                let mut ids = [(0i64, 0i64); MAX_EN];
                let n = world.en_len - en_from;
                for (k, u) in world.en[en_from..world.en_len].iter().enumerate() {
                    ids[k] = (u.handle, u.ty);
                }
                for p in pax_buf()[..scan.pax_n].iter_mut() {
                    p.2 -= en_from;
                }
                let en = &mut world.en[en_from..world.en_len];
                gunners(&pax_buf()[..scan.pax_n], &ids[..n], |k, hits, gun| {
                    scan.units.mark(en_from + k);
                    if let Some(h) = hits {
                        en[k].hits = h;
                    }
                    if gun != 0 {
                        en[k].gun = gun;
                    }
                });
            }
            world.owner_end[e] = world.en_len;
            prof!("s.enemy");
            scan.enemy += 1;
            scan.center = Default::default();
            scan.en_from = world.en_len;
            scan.pages = Default::default();
            scan.pax_n = 0;
            world.enemies[e].base = if yard != 0 {
                yard
            } else if bn > 0 {
                cell_at(bx / bn, by / bn)
            } else {
                0
            };
        }

        // W1c: 4 and 5 (kills, clusters) are `derive`'s. The track keeps
        // the frame it compares against until then.
        world.track.prev_frame = prev_frame;
        true
    }
}


/// cap3 (item 1): what an object's current weapon hits, and 1 + the slot
/// it fires whatever the target (0: it picks per target). A deploy-fire
/// infantry fires slot 0 standing and its `DeployFireWeapon=` deployed
/// (the Guardian GI: no AA standing); an IFV fires its gunner slot, set
/// from its passenger after the pass (`gunners`), slot 0 when empty.
fn row_hits(info: &TypeInfo, category: i64, handle: i64) -> (u8, u8) {
    if info.has(F_DEPLOY_HITS) {
        charge(COST_GET);
        let deployed = get(Techno(handle), Prop::Deployed).unwrap_or(0) != 0;
        let infantry = category == Category::Infantry as i64;
        return match (deployed, infantry) {
            (true, _) => (info.hits_dep, 0),
            (false, true) => (info.hits0, 0),
            (false, false) => (info.hits, 0),
        };
    }
    if info.has(F_GUNNER) {
        return (crate::util::slot_hits(info.ty, 0), 1);
    }
    (info.hits, 0)
}

/// Passengers seen in one pass: (transport, passenger type, index in the
/// unit list or `usize::MAX`).
const PAX: usize = 64;
static mut PAX_BUF: [(i64, i64, usize); PAX] = [(0, 0, 0); PAX];

fn pax_buf() -> &'static mut [(i64, i64, usize); PAX] {
    // SAFETY: single-threaded module; no reference outlives the pass.
    unsafe { &mut *(&raw mut PAX_BUF) }
}

/// cap3 (item 1): after a pass, each gunner transport fires the slot its
/// passenger's `IFVMode=` picks (an IFV with a GI: the M60, no AA), and a
/// passenger of a closed transport hits nothing (it does not fire). Calls
/// `units` lists (handle, type) of the pass's units; calls
/// `set(transport index, hits, gun)` and `set(passenger index, 0, 0)`.
fn gunners(pax: &[(i64, i64, usize)], units: &[(i64, i64)], mut set: impl FnMut(usize, Option<u8>, u8)) {
    charge(COST_STEP * (pax.len() * units.len()) as i64);
    for &(t, pty, idx) in pax {
        charge(COST_STEP * 4);
        let Some(k) = units.binary_search_by_key(&t, |u| u.0).ok()
            .or_else(|| units.iter().position(|u| u.0 == t)) else { continue };
        let tty = units[k].1;
        let ti = type_info(tty);
        if ti.has(F_GUNNER) {
            let mode = type_info(pty).ifv_mode;
            set(k, Some(crate::util::slot_hits(tty, mode)), mode + 1);
        }
        if !ti.has(F_OPEN_TOP) && idx != usize::MAX {
            set(idx, Some(0), 0);
        }
    }
}

/// cap3 (item 1): the current-weapon status line (log builds, with the
/// other status lines): own and enemy units whose type hits air, how many
/// of them do now (`aa_now`), the gunners (IFVs) and how many have a
/// passenger's slot, the closed-transport passengers.
pub fn weapon_status(world: &WorldView, s: usize, frame: i32) {
    use crate::logic::HIT_AIR;
    let mut c = [0i64; 8];
    for u in world.own_units() {
        let t = type_info(u.ty);
        if t.hits & HIT_AIR != 0 {
            c[0] += 1;
            c[1] += i64::from(u.hits & HIT_AIR != 0);
        }
        if t.has(F_GUNNER) {
            c[2] += 1;
            c[3] += i64::from(u.gun > 1);
        }
        c[4] += i64::from(u.carried && u.hits == 0);
    }
    for e in world.enemy_units() {
        if type_info(e.ty).hits & HIT_AIR != 0 {
            c[5] += 1;
            c[6] += i64::from(e.hits & HIT_AIR != 0);
        }
        c[7] += i64::from(type_info(e.ty).has(F_GUNNER) && e.gun > 1);
    }
    charge(COST_STEP * (world.own_len + world.en_len) as i64);
    crate::util::Line::new()
        .text("SC wpn f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("aa_type", c[0])
        .kv("aa_now", c[1])
        .kv("gunners", c[2])
        .kv("crewed", c[3])
        .kv("pax_quiet", c[4])
        .kv("en_aa_type", c[5])
        .kv("en_aa_now", c[6])
        .kv("en_crewed", c[7])
        .log();
}

impl Sensor for FullMap {
    fn sense(world: &mut WorldView, frame: i32) {
        unsafe { SCAN = None; }
        if Self::sense_read(world, frame, false) { Self::derive(world); }
    }

    fn track_own(world: &mut WorldView, _frame: i32) {
        let n = world.own_len;
        if n == 0 {
            return;
        }
        pending_own(world.grid_seat).tracked = true;
        const PROPS: [i32; 5] = [Prop::Cell.0, Prop::HealthPercent.0, Prop::Mission.0, Prop::Moving.0, Prop::Transport.0];
        let page = page_buf();
        let rows = rows();
        let mut at = 0;
        while at < n {
            let len = (n - at).min(PAGE);
            for i in 0..len {
                page[i] = world.own[at + i].handle;
            }
            charge(COST_ROW_PROP * (len * 5) as i64);
            // A gone unit's values come back 0 (the call still fills every row).
            let _ = get_many(&page[..len], &PROPS, &mut rows[..len * 5]);
            for i in 0..len {
                let u = &mut world.own[at + i];
                let r = &rows[i * 5..i * 5 + 5];
                if on_map_cell(r[0]) {
                    u.cell = r[0];
                    u.hp = r[1] as i32;
                    u.mission = r[2] as i8;
                    u.moving = r[3] != 0;
                    u.carried = r[4] != 0;
                } else {
                    u.hp = 0;
                }
            }
            at += len;
        }
    }
}

/// The base centre, home radius and home zone.
fn locate_home(world: &mut WorldView) {
    let blds = &world.own_bld[..world.own_bld_len];
    let mut home = blds.iter().find(|b| b.flags & F_YARD != 0).map_or(0, |b| b.cell);
    if home == 0 && !blds.is_empty() {
        let (sx, sy) = blds.iter().fold((0, 0), |a, b| (a.0 + cx(b.cell), a.1 + cy(b.cell)));
        home = cell_at(sx / blds.len() as i64, sy / blds.len() as i64);
    }
    if home == 0 {
        // No building: the MCV, else the army.
        home = world.own[..world.own_len]
            .iter()
            .find(|u| type_info(u.ty).has(F_MCV))
            .map_or(0, |u| u.cell);
    }
    world.home = home;
    world.base_value = blds.iter().map(|b| i64::from(b.cost)).sum();
    world.home_radius = blds.iter().map(|b| dist(b.cell, home)).max().unwrap_or(0)
        + i64::from(p().home_margin);
    // The zone most of our ground units near home stand in.
    let mut best = (-1i32, 0i32);
    let near = world.home_radius * world.home_radius;
    // Count each zone only once, retaining the near-unit tie order.
    let mut counted = [-1i32; MAX_OWN];
    let mut zones = 0;
    for u in &world.own[..world.own_len] {
        if u.zone < 0 || dist2(u.cell, home) > near {
            continue;
        }
        if counted[..zones].contains(&u.zone) { continue; }
        counted[zones] = u.zone;
        zones += 1;
        let n = world.own[..world.own_len].iter().filter(|v| v.zone == u.zone).count() as i32;
        if n > best.1 {
            best = (u.zone, n);
        }
        if n * 2 > world.own_len as i32 {
            break;
        }
    }
    if best.0 < 0 && home != 0 {
        for (dx, dy) in [(4, 0), (-4, 0), (0, 4), (0, -4), (5, 5)] {
            let z = get(Cell(cell_at(cx(home) + dx, cy(home) + dy)), Prop::Zone_Crusher).unwrap_or(-1);
            if z >= 0 {
                best.0 = z as i32;
                break;
            }
        }
    }
    world.home_zone = best.0;
    charge(COST_STEP * (world.own_len * world.own_len / 4) as i64);
}

/// Greedy clusters of armed enemy units, with heading and arrival time.
fn cluster(world: &mut WorldView) {
    world.clusters_len = 0;
    let r = i64::from(p().cluster_radius);
    let r2 = r * r;
    let mut sums = [(0i64, 0i64, 0i64, 0i64, 0i64); MAX_CLUSTERS];
    // W1c: each owner's clusters in the order they were opened (the first
    // of the unit's owner within reach, as the pass over all clusters
    // found), and each cluster's seed cell as (x, y).
    let mut of_owner = [0usize; MAX_ENEMIES];
    let mut owner_n = [0usize; MAX_ENEMIES];
    let mut seed = [(0i64, 0i64); MAX_CLUSTERS];
    let mut from = 0;
    for (o, &end) in world.owner_end[..world.enemies_len].iter().enumerate() {
        let start = world.clusters_len;
        let units = &world.en[from..end];
        from = end;
        for u in units {
            if !u.armed {
                continue;
            }
            let (ux, uy) = (cx(u.cell), cy(u.cell));
            let mut k = world.clusters_len;
            for i in start..world.clusters_len {
                let (dx, dy) = (seed[i].0 - ux, seed[i].1 - uy);
                if dx * dx + dy * dy <= r2 {
                    k = i;
                    break;
                }
            }
            if k == world.clusters_len {
                if k == MAX_CLUSTERS {
                    continue;
                }
                seed[k] = (ux, uy);
                world.clusters[k] = Cluster {
                    cell: u.cell,
                    value: 0,
                    count: 0,
                    vx: 0,
                    vy: 0,
                    eta_home: i32::MAX,
                    owner: u.owner,
                };
                world.clusters_len += 1;
            }
            let c = &mut world.clusters[k];
            c.value += i64::from(u.value);
            c.count += 1;
            let s = &mut sums[k];
            s.0 += ux;
            s.1 += uy;
            s.2 += i64::from(u.vx);
            s.3 += i64::from(u.vy);
            s.4 += 1;
        }
        of_owner[o] = start;
        owner_n[o] = world.clusters_len - start;
    }
    charge(COST_STEP * (world.en_len * world.clusters_len.max(1)) as i64);
    let home = world.home;
    let home_r = world.home_radius;
    let horizon = i64::from(p().approach_horizon);
    let _ = horizon;
    for k in 0..world.clusters_len {
        let s = sums[k];
        let c = &mut world.clusters[k];
        c.cell = cell_at(s.0 / s.4, s.1 / s.4);
        c.vx = (s.2 / s.4) as i32;
        c.vy = (s.3 / s.4) as i32;
        if home == 0 {
            continue;
        }
        let d = dist(c.cell, home);
        if d <= home_r {
            c.eta_home = 0;
            continue;
        }
        // Speed toward home, cells per 100 frames.
        let (dx, dy) = (cx(home) - cx(c.cell), cy(home) - cy(c.cell));
        let closing = (i64::from(c.vx) * dx + i64::from(c.vy) * dy) / d.max(1);
        if closing >= 1 {
            c.eta_home = ((d - home_r) * 100 / closing).min(i64::from(i32::MAX - 1)) as i32;
        }
    }
    // Keep the ordered lists with the centroids, including across a
    // skipped derive. D3 only needs the nearest-centroid pass when ready.
    world.of_owner = of_owner;
    world.owner_n = owner_n;
    let _ = toward;
}
