//! Production rules without the SDK (host-tested like `logic.rs`): what the
//! base builds next, which unit each factory takes, how production bids
//! for money, and VERA's economy rules ported (refinery per field, spare
//! power, extra war factories on banked money, payback of the Ore
//! Purifier / Industrial Plant and of an expansion, selling a dying
//! building). `production.rs` reads the game and gives the orders.

// ------------------------------------------------------------ Roles

/// Building roles the base builder knows (`BuildRole`).
pub const B_NONE: u8 = 0;
pub const B_POWER: u8 = 1;
pub const B_REFINERY: u8 = 2;
pub const B_BARRACKS: u8 = 3;
pub const B_WARFACTORY: u8 = 4;
pub const B_RADAR: u8 = 5;
pub const B_DEPOT: u8 = 6;
pub const B_LAB: u8 = 7;
pub const B_PURIFIER: u8 = 8;
pub const B_PLANT: u8 = 9;
pub const B_DEFENSE: u8 = 10;
pub const B_AA_DEFENSE: u8 = 11;
/// r5 sinks: the aircraft factory and the naval yard (each a queue of its
/// own; the engine runs one queue per factory kind and extra factories of
/// a kind only speed it, `MultipleFactory=0.8` per extra).
pub const B_AIRFIELD: u8 = 12;
pub const B_NAVAL_YARD: u8 = 13;
/// ft/t3-sw: a superweapon building (`SuperWeapon=`, no factory or radar).
pub const B_SUPER: u8 = 14;
pub const B_ROLES: usize = 15;
pub const B_NAMES: [&str; B_ROLES] = [
    "none", "power", "refinery", "barracks", "warfactory", "radar", "depot", "lab", "purifier", "plant", "defense", "aa", "airfield", "naval", "super",
];

/// Unit roles (bits).
pub const R_AA: u8 = 1 << 0;
pub const R_ANTI_INF: u8 = 1 << 1;
pub const R_TANK: u8 = 1 << 2;
pub const R_HARVESTER: u8 = 1 << 3;
pub const R_INFANTRY: u8 = 1 << 4;

/// Factory kinds (`Factory.<Kind>` index order of `TakeProduct`).
pub const K_BUILDING: u8 = 0;
pub const K_DEFENSE: u8 = 1;
pub const K_INFANTRY: u8 = 2;
pub const K_VEHICLE: u8 = 3;
pub const K_NAVAL: u8 = 4;
pub const K_AIRCRAFT: u8 = 5;
pub const KINDS: usize = 6;

// ------------------------------------------------------ Unit choice

/// Prior cost-effectiveness (kill value per loss value, percent) measured
/// over r3's 16 games (DESIGN 10.6); unknown armed units count 100,
/// unknown infantry 60 (r3: cheap infantry did not pay).
pub const PRIOR: &[(&str, i32)] = &[
    ("HTNK", 354),
    // ft/e-macro (inbox 10): the lab's main units, at least a Rhino's
    // worth (no r3 record; unknown types count 100 and were never built).
    ("APOC", 360),
    ("MGTK", 360),
    ("ATESLA", 271),
    ("JUMPJET", 239),
    ("MTNK", 155),
    ("ORCA", 137),
    ("DRON", 128),
    ("E2", 120),
    ("HTK", 106),
    ("E1", 46),
    ("FV", 39),
    ("GGI", 25),
];

pub fn prior_eff(name: &str, infantry: bool) -> i32 {
    PRIOR.iter().find(|(n, _)| *n == name).map_or(if infantry { 60 } else { 100 }, |&(_, e)| e)
}

/// The prior blended with this match's own record of the type (kill and
/// loss value), by the losses seen: eight losses weigh as much as the prior.
pub fn blended_eff(prior: i32, kill_value: i64, lost_value: i64, lost: i32) -> i32 {
    if lost <= 0 || lost_value <= 0 {
        return prior;
    }
    let measured = (kill_value * 100 / lost_value).min(1000) as i64;
    let n = i64::from(lost.min(64));
    ((i64::from(prior) * 8 + measured * n) / (8 + n)) as i32
}

#[derive(Clone, Copy, Default)]
#[allow(dead_code)]
pub struct UnitCand {
    pub ty: i64,
    pub cost: i32,
    pub kind: u8,
    pub roles: u8,
    pub eff: i32,
}

/// What the army stands against and holds (values in credits).
#[derive(Clone, Copy, Default)]
pub struct MixIn {
    pub en_inf: i64,
    pub en_veh: i64,
    pub en_air: i64,
    pub own_army: i64,
    pub own_inf: i64,
    /// Own units and defenses that hit air.
    pub own_aa: i64,
    pub own_anti_inf: i64,
    /// Enough AA: `own_aa >= en_air * aa_cover_pct / 100`.
    pub aa_cover_pct: i64,
    /// Anti-infantry kept at this share of the enemy infantry.
    pub anti_inf_pct: i64,
    /// Infantry (other than needed AA / anti-infantry) past this share of
    /// the army only when infantry is at least as cost-effective as the
    /// best vehicle.
    pub inf_share_pct: i64,
    /// The war factory offers an anti-infantry vehicle (set by
    /// `pick_unit`): then infantry is never "needed" for anti-infantry.
    pub vehicle_anti_inf: bool,
    /// r5: the bank is sinking: infantry is not held back by its share.
    pub sink: bool,
    /// r6 Kirov defense (oracle 3.2): enemy air value that can reach the
    /// base in time (`reach_weight_pct`); home AA covers at least this.
    pub air_reach: i64,
}

impl MixIn {
    pub fn needs_aa(&self) -> bool {
        self.en_air > 0 && (self.own_aa * 100 < self.en_air * self.aa_cover_pct || self.own_aa < self.air_reach)
    }

    pub fn needs_anti_inf(&self) -> bool {
        let en = self.en_inf + self.en_veh;
        en > 0 && self.en_inf * 100 >= en * 40 && self.own_anti_inf * 100 < self.en_inf * self.anti_inf_pct
    }
}

/// A unit's worth in this situation: its cost-effectiveness, raised by
/// what the army lacks (AA against fliers, anti-infantry against an
/// infantry-heavy enemy). 0 = not wanted now.
pub fn unit_score(c: &UnitCand, m: &MixIn, best_vehicle_eff: i32) -> i64 {
    if c.roles & R_HARVESTER != 0 || c.eff <= 0 {
        return 0;
    }
    let mut s = i64::from(c.eff);
    let mut needed = false;
    if c.roles & R_AA != 0 && m.needs_aa() {
        s = s * 3 + 300;
        needed = true;
    }
    let infantry = c.roles & R_INFANTRY != 0;
    if c.roles & R_ANTI_INF != 0 && m.needs_anti_inf() && !(infantry && m.vehicle_anti_inf) {
        s = s * 2 + 100;
        needed = true;
    }
    if c.roles & R_INFANTRY != 0 && !needed && !(m.sink && c.eff >= SINK_MIN_EFF) {
        // No mass cheap infantry unless it pays here.
        let share_ok = m.own_army <= 0 || m.own_inf * 100 < m.own_army * m.inf_share_pct;
        if !share_ok && c.eff < best_vehicle_eff {
            return 0;
        }
        if c.eff < best_vehicle_eff / 2 {
            return 0;
        }
    }
    s
}

/// The best candidate of factory `kind` (index into `cands`), with ties
/// within `near_pct` of the best broken by `dice` (deterministic, from the
/// engine's random stream).
pub fn pick_unit(cands: &[UnitCand], m: &MixIn, kind: u8, near_pct: i64, dice: u32) -> Option<usize> {
    let mut m = *m;
    m.vehicle_anti_inf = cands.iter().any(|c| c.kind == K_VEHICLE && c.roles & R_ANTI_INF != 0);
    let m = &m;
    let best_vehicle_eff = cands
        .iter()
        .filter(|c| c.kind == K_VEHICLE && c.roles & R_HARVESTER == 0)
        .map(|c| c.eff)
        .max()
        .unwrap_or(0);
    let mut best = 0i64;
    for c in cands.iter().filter(|c| c.kind == kind) {
        best = best.max(unit_score(c, m, best_vehicle_eff));
    }
    if best <= 0 {
        return None;
    }
    let near = |c: &UnitCand| c.kind == kind && unit_score(c, m, best_vehicle_eff) * 100 >= best * near_pct;
    let n = cands.iter().filter(|c| near(c)).count() as u32;
    let mut k = dice % n.max(1);
    for (i, c) in cands.iter().enumerate() {
        if near(c) {
            if k == 0 {
                return Some(i);
            }
            k -= 1;
        }
    }
    None
}

// ------------------------------------------------------- Base builder

/// The base as the builder sees it. Counts include the building in the
/// building factory (`in_factory`).
#[derive(Clone, Copy, Default)]
pub struct BaseIn {
    pub frame: i32,
    pub money: i64,
    pub have: [i32; B_ROLES],
    /// The role buildable now (prerequisites met, a type known).
    pub can: [bool; B_ROLES],
    pub power_out: i64,
    pub power_drain: i64,
    /// Drain of the building it would build (for the spare-power rule).
    pub next_drain: i64,
    /// Unserved ore value of the best refinery site, credits.
    pub best_site: i64,
    /// Frames the money has stayed banked (>= `bank_credits`) with every
    /// war factory busy.
    pub banked_busy: i32,
    pub defense_value: i64,
    pub defense_want: i64,
    pub needs_aa_defense: bool,
    pub purifier_pays: bool,
    pub plant_pays: bool,
    /// r5: frames the money has stayed at or above the sink line (any
    /// factory state), the infantry queue busy, a naval yard has a use
    /// (water reaches an enemy base).
    pub sinking: i32,
    pub inf_busy: bool,
    /// r5-fix (user 12-06: turn money into useful army): the best
    /// cost-effectiveness of a unit each factory kind would make
    /// (`K_*` index; 0 = none known).
    pub eff: [i32; KINDS],
    /// An operation's plan asks for ships (a naval attack on a base
    /// reachable from water, or sea defense against enemy ships).
    pub naval_asked: bool,
    /// Aircraft an air plan wants (standing + asked), against the pads.
    pub air_planned: i32,
    /// Pad-bound aircraft standing now.
    pub air_docked: i32,
    /// r6: a battle lab pays back through the Ore Purifier it unlocks
    /// (`lab_purifier_pays`).
    pub lab_pays: bool,
    /// ft/t3-sw: the cost of a superweapon building not built yet (0: none
    /// buildable, or every one stands).
    pub super_cost: i64,
}

/// ft/t3-sw (DESIGN §6 row 33, B§4.12): a superweapon building once the
/// money covers it with this much to spare.
pub const SUPER_SPARE: i64 = 1000;

/// ft/t3-sw: build a superweapon when it is affordable (every type once),
/// past the opening (a war factory and two refineries stand).
pub fn super_wanted(b: &BaseIn) -> bool {
    b.super_cost > 0
        && b.can[B_SUPER as usize]
        && b.have[B_WARFACTORY as usize] >= 1
        && b.have[B_REFINERY as usize] >= 2
        && b.money >= b.super_cost + SUPER_SPARE
}

#[derive(Clone, Copy)]
pub struct BaseRules {
    pub power_reserve: i64,
    pub refinery_every: i32,
    pub refineries_timed: i32,
    pub refineries_most: i32,
    pub field_min_value: i64,
    pub war_factories_most: i32,
    pub bank_frames: i32,
    pub lab_frame: i32,
    pub lab_credits: i64,
    pub defense_frame: i32,
    /// r5 sinks: money that has stayed past `sink_credits` for
    /// `bank_frames` buys more production lines.
    pub sink_credits: i64,
    pub barracks_most: i32,
    pub airfields_most: i32,
    /// Aircraft pads an airfield holds (`AirportBound=` units).
    pub pads_each: i32,
    /// r6 arm (user 12-06, data-driven candidate): 1 = the second refinery
    /// before the barracks; 0 = VERA's `SmartMacro=` order.
    pub opening_order: i32,
}

/// The role the base builds next (`B_NONE`: nothing). The opening is
/// VERA's `SmartMacro=` order (power, refinery, barracks, war factory,
/// second refinery, radar, depot); then more refineries (one every
/// `refinery_every` frames up to `refineries_timed`, sooner by a site of
/// `field_min_value` unserved ore up to `refineries_most`), more war
/// factories while money stays banked with every war factory busy,
/// defenses to `defense_want`, a battle lab, and an Ore Purifier or
/// Industrial Plant only where it pays back. Power comes first whenever
/// the next building would leave less than `power_reserve` spare (the
/// first two refineries excepted, as VERA).
pub fn next_building(b: &BaseIn, r: &BaseRules) -> u8 {
    let want = next_wanted(b, r);
    if want == B_NONE {
        return if b.power_out - b.power_drain < r.power_reserve && b.can[B_POWER as usize] { B_POWER } else { B_NONE };
    }
    let early_refinery = want == B_REFINERY && b.have[B_REFINERY as usize] < 2 && b.power_out > 0;
    if want != B_POWER && !early_refinery && b.can[B_POWER as usize] && b.power_out - b.power_drain - b.next_drain < r.power_reserve {
        return B_POWER;
    }
    want
}

/// The opening steps (role, count): VERA's `SmartMacro=` order, or (r6
/// arm 1) the second refinery before the barracks.
pub fn opening(order: i32) -> [(u8, i32); 7] {
    if order == 1 {
        [(B_POWER, 1), (B_REFINERY, 1), (B_REFINERY, 2), (B_BARRACKS, 1), (B_WARFACTORY, 1), (B_RADAR, 1), (B_DEPOT, 1)]
    } else {
        [(B_POWER, 1), (B_REFINERY, 1), (B_BARRACKS, 1), (B_WARFACTORY, 1), (B_REFINERY, 2), (B_RADAR, 1), (B_DEPOT, 1)]
    }
}

fn next_wanted(b: &BaseIn, r: &BaseRules) -> u8 {
    let have = |role: u8| b.have[role as usize];
    let can = |role: u8| b.can[role as usize];
    for (role, n) in opening(r.opening_order) {
        if role == B_RADAR {
            if let Some(r) = radar_step(b) {
                return r;
            }
            continue;
        }
        if have(role) < n && can(role) {
            return role;
        }
    }
    // One airfield is in the tech tree (the Allied one is also the radar,
    // `radar_step`); a further one only for an air plan (user 12-06).
    if can(B_AIRFIELD) && have(B_AIRFIELD) < r.airfields_most && airfield_wanted(have(B_AIRFIELD), b.air_docked, b.air_planned, r.pads_each) {
        return B_AIRFIELD;
    }
    if can(B_NAVAL_YARD) && naval_yard_wanted(have(B_NAVAL_YARD), b.naval_asked) {
        return B_NAVAL_YARD;
    }
    let refineries = have(B_REFINERY);
    let timed = refineries < r.refineries_timed && b.frame >= refineries * r.refinery_every;
    let field = refineries < r.refineries_most && b.best_site >= r.field_min_value;
    if (timed || field) && can(B_REFINERY) && b.best_site > 0 {
        return B_REFINERY;
    }
    if b.needs_aa_defense && can(B_AA_DEFENSE) {
        return B_AA_DEFENSE;
    }
    if have(B_WARFACTORY) < r.war_factories_most && b.banked_busy >= r.bank_frames && can(B_WARFACTORY) {
        return B_WARFACTORY;
    }
    if let Some(role) = sink_building(b, r) {
        return role;
    }
    if b.frame >= r.defense_frame && b.defense_value < b.defense_want && can(B_DEFENSE) {
        return B_DEFENSE;
    }
    if have(B_LAB) < 1 && ((b.frame >= r.lab_frame && b.money >= r.lab_credits) || b.lab_pays) && can(B_LAB) {
        return B_LAB;
    }
    if super_wanted(b) {
        return B_SUPER;
    }
    if have(B_PURIFIER) < 1 && b.purifier_pays && can(B_PURIFIER) {
        return B_PURIFIER;
    }
    if have(B_PLANT) < 1 && b.plant_pays && can(B_PLANT) {
        return B_PLANT;
    }
    B_NONE
}

/// FASTTRACK L2 (the production log's rule scores): the roles the base
/// builder's rules want now, each by its own condition. `next_building`
/// takes the first of them in its order (power also whenever the spare
/// runs short); the log lists them all as candidates.
#[cfg_attr(feature = "play", allow(dead_code))]
pub fn building_wants(b: &BaseIn, r: &BaseRules) -> [bool; B_ROLES] {
    let have = |role: u8| b.have[role as usize];
    let can = |role: u8| b.can[role as usize];
    let mut w = [false; B_ROLES];
    for (role, n) in opening(r.opening_order) {
        if role == B_RADAR {
            if let Some(x) = radar_step(b) {
                w[x as usize] = true;
            }
        } else if have(role) < n && can(role) {
            w[role as usize] = true;
        }
    }
    if can(B_AIRFIELD) && have(B_AIRFIELD) < r.airfields_most && airfield_wanted(have(B_AIRFIELD), b.air_docked, b.air_planned, r.pads_each) {
        w[B_AIRFIELD as usize] = true;
    }
    if can(B_NAVAL_YARD) && naval_yard_wanted(have(B_NAVAL_YARD), b.naval_asked) {
        w[B_NAVAL_YARD as usize] = true;
    }
    let refineries = have(B_REFINERY);
    let timed = refineries < r.refineries_timed && b.frame >= refineries * r.refinery_every;
    let field = refineries < r.refineries_most && b.best_site >= r.field_min_value;
    if (timed || field) && can(B_REFINERY) && b.best_site > 0 {
        w[B_REFINERY as usize] = true;
    }
    if b.needs_aa_defense && can(B_AA_DEFENSE) {
        w[B_AA_DEFENSE as usize] = true;
    }
    if have(B_WARFACTORY) < r.war_factories_most && b.banked_busy >= r.bank_frames && can(B_WARFACTORY) {
        w[B_WARFACTORY as usize] = true;
    }
    if let Some(role) = sink_building(b, r) {
        w[role as usize] = true;
    }
    if b.frame >= r.defense_frame && b.defense_value < b.defense_want && can(B_DEFENSE) {
        w[B_DEFENSE as usize] = true;
    }
    if have(B_LAB) < 1 && ((b.frame >= r.lab_frame && b.money >= r.lab_credits) || b.lab_pays) && can(B_LAB) {
        w[B_LAB as usize] = true;
    }
    // ft/t3-sw (ft/main merge): the superweapon step of `next_wanted`.
    if super_wanted(b) {
        w[B_SUPER as usize] = true;
    }
    if have(B_PURIFIER) < 1 && b.purifier_pays && can(B_PURIFIER) {
        w[B_PURIFIER as usize] = true;
    }
    if have(B_PLANT) < 1 && b.plant_pays && can(B_PLANT) {
        w[B_PLANT as usize] = true;
    }
    if can(B_POWER) && b.power_out - b.power_drain - b.next_drain < r.power_reserve {
        w[B_POWER as usize] = true;
    }
    w
}

/// Buildings the base builder leaves alone: walls and gates. ft/t3-sw:
/// superweapon buildings are built now (`B_SUPER`, `super_wanted`; before,
/// they were skipped unless also a radar or a factory, r5-fix: the
/// American Air Force Command AMRADR carries the paradrop `SuperWeapon=`).
pub fn building_skipped(wall: bool) -> bool {
    wall
}

/// r5-fix: the opening's radar step. YR's Allied Air Force Command
/// (GAAIRC) is both the radar and the aircraft factory (`Radar=yes`,
/// `Factory=AircraftType`) and is classed `B_AIRFIELD`: either one
/// fills the step; the radar when the side has one, else the airfield.
pub fn radar_step(b: &BaseIn) -> Option<u8> {
    if b.have[B_RADAR as usize] + b.have[B_AIRFIELD as usize] >= 1 {
        return None;
    }
    if b.can[B_RADAR as usize] {
        Some(B_RADAR)
    } else if b.can[B_AIRFIELD as usize] {
        Some(B_AIRFIELD)
    } else {
        None
    }
}

/// Least cost-effectiveness (kill value per loss value, percent) a unit
/// needs before banked money is turned into it (user 12-06: banked money
/// is better than wasted units).
pub const SINK_MIN_EFF: i32 = 100;

/// The worth of one more factory of a kind whose best unit has `eff` with
/// `have` of that factory standing: a new queue (`have` 0) adds a whole
/// line (eff x 100); an extra factory only speeds its queue (engine:
/// build time x `MultipleFactory=0.8` per extra factory, no cap, vera20k
/// factory.rs `time_to_build`: +25% of a line, then +31%, +39%), but each
/// extra line needs that much more income to stay busy, so its worth
/// halves per factory already extra: eff x 25 x (1.25/2)^(have-1).
/// 0 for a unit below `SINK_MIN_EFF`.
pub fn line_value(eff: i32, have: i32) -> i64 {
    if eff < SINK_MIN_EFF {
        return 0;
    }
    if have <= 0 {
        return i64::from(eff) * 100;
    }
    let mut v = i64::from(eff) * 25;
    for _ in 1..have.min(16) {
        v = v * 5 / 8;
    }
    v
}

/// Aircraft have a use in this game: targets worth flying at (enemy base
/// and army, credits) and enemy AA weak against them (below `weak_pct`
/// percent of the targets' value). An air plan asks for aircraft then.
pub fn air_useful(enemy_aa: i64, targets: i64, weak_pct: i64) -> bool {
    targets >= 3000 && enemy_aa * 100 < targets * weak_pct
}

/// The first airfield (tech tree), then one more only while an air plan
/// wants more aircraft than the pads standing hold and those pads are full
/// (r5 smoke3: an 8-plane ask on a poor economy wanted a second airfield
/// before the first had a plane, and its bid starved the planes).
pub fn airfield_wanted(have: i32, docked: i32, air_planned: i32, pads_each: i32) -> bool {
    have < 1 || (docked >= have * pads_each && air_planned > have * pads_each)
}

/// The naval yard only for a plan that asks for ships, and one only
/// (user 12-06: never just another queue for the bank).
pub fn naval_yard_wanted(have: i32, naval_asked: bool) -> bool {
    have < 1 && naval_asked
}

/// Ships for a naval attack (Dreadnoughts or carriers): by the value of an
/// enemy base the fleet can reach from water; none without one.
pub fn naval_attack_count(reachable: bool, base_value: i64, have: i32) -> i32 {
    if !reachable {
        return 0;
    }
    ask_count(base_value, 6000, have, 2, 4)
}

/// Ships for sea defense or control: by the value of enemy ships (or of
/// enemy aircraft over water, for AA ships) near home; none without them.
pub fn naval_defense_count(enemy_value: i64, have: i32) -> i32 {
    ask_count(enemy_value, 1000, have, 2, 6)
}

// ------------------------------------------------------ Naval roles

/// Naval roles (user 12-06, checked against rulesmd.ini): DEST 155mm
/// (ARTYHE, range 8: ships, the shore) + ASWLauncher (subs), screens
/// carriers; AEGIS Medusa (MedusaProjectile AA=yes AG=no: air only); HYD
/// FlakWeapon (FlakProj AA=yes, range 12) + a weak FlakTrackGun (25):
/// naval AA, not a ship counter; DLPH SonicZap: ships, frees ships a
/// squid grabbed, counters squids; SUB SubTorpedo (Torpedo AG): ships;
/// SQD SquidGrab: ships; DRED / CARRIER range 25: strikes on the shore.
pub const NV_ANTI_SHIP: u8 = 1 << 0;
pub const NV_ANTI_SUB: u8 = 1 << 1;
pub const NV_ANTI_AIR: u8 = 1 << 2;
pub const NV_ANTI_SQUID: u8 = 1 << 3;
pub const NV_STRIKE: u8 = 1 << 4;
pub const NV_SHORE: u8 = 1 << 5;
pub const NV_ESCORT: u8 = 1 << 6;

pub fn naval_roles(name: &str) -> u8 {
    match name {
        "DEST" => NV_ANTI_SHIP | NV_ANTI_SUB | NV_SHORE | NV_ESCORT,
        "AEGIS" | "HYD" => NV_ANTI_AIR,
        "DLPH" => NV_ANTI_SHIP | NV_ANTI_SQUID,
        "SUB" | "SQD" => NV_ANTI_SHIP,
        "DRED" | "CARRIER" => NV_STRIKE,
        _ => 0,
    }
}

/// What a naval plan has to answer (credits of value each).
#[derive(Clone, Copy, Default)]
pub struct NavalNeed {
    /// Enemy surface ships, submarines, Giant Squids near our water.
    pub ships: i64,
    pub subs: i64,
    pub squids: i64,
    /// Enemy aircraft over water (near home water or our fleet).
    pub air: i64,
    /// An enemy base the fleet can reach from water (its value).
    pub strike: i64,
    /// Our strike ships (standing or asked) that want a screen.
    pub escort: i64,
}

/// A naval unit's worth for the plan's need: by its roles; squids count
/// double for Dolphins (they free grabbed ships), destroyers add part of
/// the shore and escort need.
pub fn naval_score(roles: u8, n: &NavalNeed) -> i64 {
    let mut s = 0;
    if roles & NV_ANTI_SHIP != 0 {
        s += n.ships;
    }
    if roles & NV_ANTI_SUB != 0 {
        s += n.subs;
    }
    if roles & NV_ANTI_SQUID != 0 {
        s += n.squids * 2;
    }
    if roles & NV_ANTI_AIR != 0 {
        s += n.air;
    }
    if roles & NV_STRIKE != 0 {
        s += n.strike;
    }
    if roles & NV_SHORE != 0 {
        s += n.strike / 4;
    }
    if roles & NV_ESCORT != 0 {
        s += n.escort / 2;
    }
    s
}

/// The best naval unit for the need among `roles` (one entry per
/// candidate type; the first wins a tie), `None` when none answers it.
pub fn pick_naval(roles: &[u8], n: &NavalNeed) -> Option<usize> {
    let mut best = (0i64, None);
    for (i, &r) in roles.iter().enumerate() {
        let v = naval_score(r, n);
        if v > best.0 {
            best = (v, Some(i));
        }
    }
    best.1
}

/// r5 (fixed by the user 12-06): the bank's next production line, by the
/// worth of the units it would turn the money into (`line_value`): war
/// factories (the main converter: the best tank, each extra one faster),
/// a second barracks while its queue is busy. Airfields and naval yards
/// never come from the bank, only from plans that use their units
/// (`airfield_wanted`, `naval_yard_wanted`). None when no line makes a
/// cost-effective unit: the money stays banked.
pub fn sink_building(b: &BaseIn, r: &BaseRules) -> Option<u8> {
    if !sinking(b.sinking, b.money, r.bank_frames, r.sink_credits) {
        return None;
    }
    let have = |role: u8| b.have[role as usize];
    let can = |role: u8| b.can[role as usize];
    let mut best = (0i64, B_NONE);
    let mut consider = |role: u8, ok: bool, kind: u8| {
        if ok && can(role) {
            let v = line_value(b.eff[kind as usize], have(role));
            if v > best.0 {
                best = (v, role);
            }
        }
    };
    consider(B_WARFACTORY, have(B_WARFACTORY) < r.war_factories_most, K_VEHICLE);
    consider(B_BARRACKS, b.inf_busy && have(B_BARRACKS) < r.barracks_most, K_INFANTRY);
    (best.1 != B_NONE).then_some(best.1)
}

/// Money past the sink line long enough: every queue may spend it.
pub fn sinking(frames: i32, money: i64, bank_frames: i32, sink_credits: i64) -> bool {
    frames >= bank_frames && money >= sink_credits
}

/// A refinery's harvesters have ore to haul: its own field (`near`, 12
/// cells) or, once that is mined out, a farther one (`far`, `harv_far`
/// cells; longer trips still pay, r5 smoke3). r6 (econ audit #5): not
/// the far one while another refinery's own field still has ore
/// (`fields_elsewhere`): no more harvesters for a mined-out field, those
/// there move to the field that has ore.
pub fn refinery_has_ore(near: i64, far: i64, far_min: i64, fields_elsewhere: bool) -> bool {
    near > 500 || (!fields_elsewhere && far > far_min)
}

/// Harvesters wanted: `each` per refinery that has ore in reach, plus
/// (r6 opening-cash policy) one for each rich field no harvester works
/// yet while early money is surplus.
pub fn harvesters_wanted(refineries_with_ore: i32, each: i32, unserved_rich: i32) -> i32 {
    refineries_with_ore.max(0) * each + unserved_rich.max(0)
}

// ------------------------------------------------- r6: expansion

/// Hauling output a harvester, credits per 1000 frames, from the income
/// (a minute is 900 frames) and the harvesters at work.
pub fn output_per_harvester(income_per_minute: i64, harvesters: i32) -> i64 {
    if harvesters <= 0 || income_per_minute <= 0 {
        return 0;
    }
    income_per_minute * 1000 / 900 / i64::from(harvesters)
}

/// Why an expansion is due (econ audit #2, oracle 4.4: the field should
/// produce by about frame 15-18k): output a harvester has fallen under
/// `drop_pct` of the early rate, or the mean one-way trip is over
/// `trip_most` cells, or the ore by the refineries lasts its harvesters
/// fewer than `loads_left` loads of 1000 each, or early money is
/// surplus (opening-cash policy: an investment with payback). 0: not
/// due; 1 output, 2 trip, 3 ore left, 4 surplus.
pub fn expand_reason(rate_now: i64, rate_early: i64, drop_pct: i64, trip: i64, trip_most: i64, ore_near: i64, harvesters: i32, loads_left: i64, surplus: bool) -> u8 {
    if rate_early > 0 && rate_now > 0 && rate_now * 100 < rate_early * drop_pct {
        1
    } else if trip > trip_most {
        2
    } else if harvesters > 0 && ore_near < i64::from(harvesters) * loads_left * 1000 {
        3
    } else if surplus {
        4
    } else {
        0
    }
}

/// An expansion field's score (higher is better; `None`: not taken):
/// at least `field_min` ore, and enemy fire at the site and along the way
/// (the full-map danger map) at most `danger_most`; the safest first:
/// each 30 credits of ore (up to three times `field_min`) weigh as one
/// credit of enemy fire.
pub fn expand_field_score(field: i64, field_min: i64, danger: i64, danger_most: i64) -> Option<i64> {
    if field < field_min || danger > danger_most {
        return None;
    }
    Some(field.min(3 * field_min) / 30 - danger)
}

/// Frames until an enemy `dist` cells away, with weapon reach `reach`,
/// can fire on a harvester, moving `cells_per_kframe` (`i64::MAX` when
/// it does not move: then only within reach, 0).
pub fn arrival_frames(dist: i64, reach: i64, cells_per_kframe: i64) -> i64 {
    let gap = (dist - reach).max(0);
    if gap == 0 {
        0
    } else if cells_per_kframe <= 0 {
        i64::MAX
    } else {
        gap * 1000 / cells_per_kframe
    }
}

/// A battle lab for the Ore Purifier it unlocks (r6, user 12-06: by
/// payback): the purifier's quarter more income pays both back within
/// `minutes`, and the ore in reach lasts long enough to earn half again.
pub fn lab_purifier_pays(income: i64, lab_cost: i64, purifier_cost: i64, power_short: bool, ore_left: i64, minutes: i64) -> bool {
    let cost = lab_cost + purifier_cost + if power_short { 800 } else { 0 };
    let gain = income / 4;
    if gain <= 0 || gain * minutes < cost {
        return false;
    }
    let lasts = (ore_left / income).min(30);
    gain * lasts >= cost * 3 / 2
}

// ------------------------------------------------------------ Money

/// One production item asking for money this think.
#[derive(Clone, Copy, Default)]
pub struct Bid {
    pub priority: i32,
    pub cost: i64,
    /// Credits it must see free to start (production pays as it goes; a
    /// start with too little stalls the factory).
    pub start: i64,
    /// (`allocate`'s output; the bot decides through `prod_logic` since M2
    /// S0 item 4.)
    #[cfg_attr(not(test), allow(dead_code))]
    pub granted: bool,
}

/// Grants bids from `money` in priority order: each takes its whole cost
/// from what is left, and starts only while at least its `start` is left.
/// A higher bid that cannot start still reserves its cost from lower ones
/// when `reserve` (the base's next building keeps its money).
/// M2 S0 item 4: the bot decides through `production/prod_logic.rs` now;
/// this stays as the reference its model-off test compares with.
#[cfg_attr(not(test), allow(dead_code))]
pub fn allocate(bids: &mut [Bid], money: i64) {
    let mut order = [0usize; 16];
    let n = bids.len().min(order.len());
    for (i, o) in order[..n].iter_mut().enumerate() {
        *o = i;
    }
    // Insertion sort (core slices have no stable sort): equal priorities
    // keep the order given.
    for i in 1..n {
        let mut j = i;
        while j > 0 && bids[order[j]].priority > bids[order[j - 1]].priority {
            order.swap(j, j - 1);
            j -= 1;
        }
    }
    let mut left = money;
    for &i in &order[..n] {
        let b = &mut bids[i];
        b.granted = b.cost > 0 && left >= b.start;
        left -= b.cost;
    }
}

/// Priorities: economy first while short of it, then by the strategy's
/// split (`attack_pct`: the share it wants on the army).
pub fn bid_priority(base: i32, army: bool, attack_pct: i32) -> i32 {
    if army { base + attack_pct } else { base + (100 - attack_pct) }
}

// ------------------------------------------------- Banked money, income

/// Frames the money has stayed at or above the bank line.
#[derive(Clone, Copy, Default)]
pub struct Bank {
    pub since: i32,
    pub banked_frames: i64,
    pub last: i32,
}

impl Bank {
    pub fn step(&mut self, money: i64, line: i64, frame: i32) -> i32 {
        let dt = (frame - self.last).max(0);
        self.last = frame;
        if money >= line {
            self.banked_frames += i64::from(dt);
            if self.since == 0 {
                self.since = frame.max(1);
            }
            frame - self.since
        } else {
            self.since = 0;
            0
        }
    }
}

/// Income: credits plus spending, sampled; credits a minute (900 frames)
/// over the window.
#[derive(Clone, Copy, Default)]
pub struct Income {
    pub samples: [(i32, i64); 8],
    pub len: usize,
}

impl Income {
    pub fn note(&mut self, frame: i32, money_plus_spent: i64) {
        if self.len == self.samples.len() {
            self.samples.copy_within(1.., 0);
            self.len -= 1;
        }
        self.samples[self.len] = (frame, money_plus_spent);
        self.len += 1;
    }

    pub fn per_minute(&self) -> i64 {
        if self.len < 2 {
            return 0;
        }
        let (f0, v0) = self.samples[0];
        let (f1, v1) = self.samples[self.len - 1];
        if f1 - f0 < 900 {
            return 0;
        }
        (v1 - v0) * 900 / i64::from(f1 - f0)
    }
}

/// VERA `MultiplierPayback=`: an Ore Purifier (a quarter more income) pays
/// back within 8 minutes, and the ore near the refineries lasts long
/// enough for it to earn half again its cost; a power plant counts when
/// its drain leaves less than 100 spare.
pub fn purifier_pays(income: i64, cost: i64, power_short: bool, ore_near: i64) -> bool {
    let cost = cost + if power_short { 800 } else { 0 };
    let gain = income / 4;
    if gain <= 0 || gain * 8 < cost {
        return false;
    }
    // Ore mined at the current income lasts ore_near / income minutes
    // (at most 15 ahead); the purifier earns a quarter of that.
    let minutes = if income > 0 { (ore_near / income).min(15) } else { 0 };
    gain * minutes >= cost * 3 / 2
}

/// VERA: an Industrial Plant saves a quarter of the vehicles' share of
/// spending and pays back within 10 minutes.
pub fn plant_pays(income: i64, vehicle_share_pct: i64, cost: i64, power_short: bool) -> bool {
    let cost = cost + if power_short { 800 } else { 0 };
    let gain = income * vehicle_share_pct / 100 / 4;
    gain > 0 && gain * 10 >= cost
}

/// VERA `ExpandPayback=`: a harvester earns a 1000-credit load every
/// 1300 frames plus 45 frames a cell of haul (thousandths of a credit per
/// frame).
pub fn harvester_rate(haul: i64) -> i64 {
    1_000_000 / (1300 + 45 * haul.max(0))
}

/// Whether an MCV and refinery (`cost`) by a field holding `field` ore
/// pay back within `frames`: the field holds twice the cost, and the new
/// refinery's harvester plus `moved` harvesters hauling `haul_now` cells
/// now haul `new_haul`.
pub fn expand_pays(field: i64, cost: i64, haul_now: i64, new_haul: i64, moved: i64, frames: i64) -> bool {
    if field < cost * 2 {
        return false;
    }
    let gain = harvester_rate(new_haul) + moved * (harvester_rate(new_haul) - harvester_rate(haul_now)).max(0);
    gain * frames / 1000 >= cost
}

/// Sell a building that is going to fall: under `hp_pct` health with
/// enemy fire on it worth at least half what it costs, or nearly dead.
/// A construction yard only when nearly dead.
pub fn sell_dying(hp: i32, cost: i64, enemy_near: i64, own_near: i64, yard: bool, hp_pct: i32) -> bool {
    if hp <= 0 {
        return false;
    }
    let losing = enemy_near * 2 >= cost && enemy_near > own_near;
    if yard {
        return hp <= hp_pct / 2 && losing;
    }
    hp <= hp_pct && losing
}

/// Defense wanted (credits of standing defenses): a share of the strongest
/// enemy army, at least a floor, at most a share of the base.
pub fn defense_want(enemy_army: i64, base_value: i64, share_pct: i64, floor: i64, cap_pct: i64) -> i64 {
    (enemy_army * share_pct / 100).max(floor).min(base_value * cap_pct / 100)
}

// ------------------------------------------------------------ MCVs

/// What an MCV is for (r4 fix): the opening one, a remote ore field
/// (`ExpandPayback=`), a spare yard in the base (VERA `YardFrames=`), or a
/// new yard after the last one fell.
pub const MCV_OPENING: u8 = 0;
pub const MCV_EXPAND: u8 = 1;
pub const MCV_SPARE: u8 = 2;
pub const MCV_REBUILD: u8 = 3;
pub const MCV_NAMES: [&str; 4] = ["opening", "expand", "spare", "rebuild"];

/// VERA's spare Construction Yard (`army/expand.rs`, ported): at most
/// `most` yards, `credits` banked per yard standing, and from
/// `spare_frame` (27000 with `ExpandPayback=`) or at once when a single
/// yard is at risk (raided lately or below 75%).
pub fn wants_spare_yard(frame: i32, yards: i32, most: i32, money: i64, credits: i64, at_risk: bool, spare_frame: i32) -> bool {
    if yards <= 0 || yards >= most {
        return false;
    }
    if frame < spare_frame && !(yards == 1 && at_risk) {
        return false;
    }
    money >= credits * i64::from(yards)
}

/// Which MCV the vehicle factory takes, with its bid priority, or none:
/// none while one is out or queued, or while the house cannot build one;
/// with no yard left a new one before anything else (r4-dbg: the last
/// yard fell at 12183 and 12000 credits sat unused for 9000 frames);
/// else an expansion that pays back, else a spare.
pub fn mcv_want(yards: i32, mcv_out: bool, can_build: bool, expand_pays: bool, spare: bool) -> Option<(u8, i32)> {
    if mcv_out || !can_build {
        return None;
    }
    if yards == 0 {
        Some((MCV_REBUILD, 98))
    } else if expand_pays {
        Some((MCV_EXPAND, 70))
    } else if spare {
        Some((MCV_SPARE, 60))
    } else {
        None
    }
}

/// What the vehicle factory bids for this think (r6-fix: the r6 smoke
/// never built an expansion MCV in 4 games: the squad's asks (V3, Prism
/// tanks for a push) came before the MCV every think the factory was
/// free, and the army bid over it for the money).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VehPick {
    Rebuild,
    Harvester,
    Expansion,
    Ask,
    Mcv,
    Army,
}

/// The order: a new yard after the last fell, harvesters short, an
/// expansion the economy needs (output fallen, long trips, home ore
/// running out: `econ_expand`) unless the base is threatened, the
/// squad's asks, any other MCV (surplus expansion, spare yard), the army.
pub fn vehicle_pick(rebuild: bool, harv_short: bool, ask: bool, mcv: bool, econ_expand: bool, threatened: bool) -> VehPick {
    if rebuild {
        VehPick::Rebuild
    } else if harv_short {
        VehPick::Harvester
    } else if mcv && econ_expand && !threatened {
        VehPick::Expansion
    } else if ask {
        VehPick::Ask
    } else if mcv {
        VehPick::Mcv
    } else {
        VehPick::Army
    }
}

/// An economic expansion's bid: above every army bid of this think (it
/// keeps its cost from them until it starts: with home ore gone, income
/// fell to 100-300 a minute and the army took every credit), and at least
/// `floor` (over the economy buildings, 90).
pub fn expansion_priority(army_top: i32, floor: i32) -> i32 {
    army_top.saturating_add(1).max(floor)
}

/// What an expansion check does with the deploy site (r6-fix: the r6
/// check dropped the site every 450 frames and probed elsewhere).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SiteStep {
    /// Same field, its site still good: keep it.
    Keep,
    /// Another field (over 6 cells from the last): probe it from the start.
    NewField,
    /// Same field, no site yet: the next probe round.
    Probe,
    /// Same field, no site after `most_probes` rounds: give it up.
    GiveUp,
}

/// `moved2`: the squared distance from the last check's field (`None`:
/// there was none).
pub fn expand_site_step(moved2: Option<i64>, site_ok: bool, probes: i32, most_probes: i32) -> SiteStep {
    if moved2.is_none_or(|d2| d2 > 6 * 6) {
        SiteStep::NewField
    } else if site_ok {
        SiteStep::Keep
    } else if probes >= most_probes {
        SiteStep::GiveUp
    } else {
        SiteStep::Probe
    }
}

/// Side of the box `yard_footprint_ok` reads: the 4x4 yard foundation
/// (unit cell - 1 .. + 2) and a ring of one.
pub const FOOT_BOX: i64 = 6;

/// Whether a yard deploys with the MCV on the box's cell (2, 2) (the
/// foundation is cells 1..=4 each way), read from the box's cells in
/// row order: the foundation on buildable land (Clear 0, Road 1, Rough 7),
/// with no ore and nothing standing; the whole box at one height (no
/// slope under the foundation). Trees are not readable: a deploy that
/// still fails moves on to the next site (r4-mcv1: an expansion MCV
/// stood on its ore field and was refused 17 times).
pub fn yard_footprint_ok(land: &[i64], ore: &[i64], obstructed: &[i64], height: &[i64]) -> bool {
    let n = (FOOT_BOX * FOOT_BOX) as usize;
    if land.len() < n || ore.len() < n || obstructed.len() < n || height.len() < n {
        return false;
    }
    let h = height[0];
    for i in 0..n {
        if height[i] != h {
            return false;
        }
        let (x, y) = (i as i64 % FOOT_BOX, i as i64 / FOOT_BOX);
        if (1..=4).contains(&x) && (1..=4).contains(&y) && (!matches!(land[i], 0 | 1 | 7) || ore[i] != 0 || obstructed[i] != 0) {
            return false;
        }
    }
    true
}

/// Read the foundation first. Only otherwise deployable sites need
/// the outer ring. Rows contain land, ore, obstruction, height and
/// crusher zone, in that order.
pub fn yard_site(
    c: impl Fn(i64, i64) -> i64,
    read: impl FnOnce(&[i64; 16], &mut [i64; 80]) -> bool,
    heights: impl FnOnce(&[i64; 20], &mut [i64; 20]) -> bool,
) -> bool {
    let inner = [
        c(1, 1),
        c(2, 1),
        c(3, 1),
        c(4, 1),
        c(1, 2),
        c(2, 2),
        c(3, 2),
        c(4, 2),
        c(1, 3),
        c(2, 3),
        c(3, 3),
        c(4, 3),
        c(1, 4),
        c(2, 4),
        c(3, 4),
        c(4, 4),
    ];
    let mut a = [0; 80];
    if !read(&inner, &mut a) {
        return false;
    }
    for row in a.chunks_exact(5) {
        if !matches!(row[0], 0 | 1 | 7) || row[1] != 0 || row[2] != 0 || row[3] != a[3] || row[4] != a[4] {
            return false;
        }
    }
    let ring = [
        c(0, 0),
        c(1, 0),
        c(2, 0),
        c(3, 0),
        c(4, 0),
        c(5, 0),
        c(0, 1),
        c(5, 1),
        c(0, 2),
        c(5, 2),
        c(0, 3),
        c(5, 3),
        c(0, 4),
        c(5, 4),
        c(0, 5),
        c(1, 5),
        c(2, 5),
        c(3, 5),
        c(4, 5),
        c(5, 5),
    ];
    let mut b = [0; 20];
    heights(&ring, &mut b) && b.iter().all(|&h| h == a[3])
}

#[test]
fn yard_site_matches_full_box() {
    // Vary every property at every position, including the reference row.
    for pos in 0..36 {
        for prop in 0..5 {
            for value in [-1, 0, 1, 2, 7] {
                let mut cols = [[0; 36]; 5];
                cols[prop][pos] = value;
                let expected = yard_footprint_ok(&cols[0], &cols[1], &cols[2], &cols[3])
                    && (1..5).all(|y| (1..5).all(|x| cols[4][6 * y + x] == cols[4][7]));
                let got = yard_site(
                    |x, y| 6 * y + x,
                    |cells, out| {
                        for (&idx, row) in cells.iter().zip(out.chunks_exact_mut(5)) {
                            for j in 0..5 {
                                row[j] = cols[j][idx as usize];
                            }
                        }
                        true
                    },
                    |cells, out| {
                        *out = cells.map(|i| cols[3][i as usize]);
                        true
                    },
                );
                assert_eq!(got, expected, "pos={pos} prop={prop} value={value}");
            }
        }
    }
    assert!(!yard_site(|_, _| 0, |_, _| false, |_, _| panic!()));
    assert!(!yard_site(|_, _| 0, |_, _| true, |_, _| false));
}

/// A spare yard site's score (lower is better), VERA `spare_yard_site`:
/// three a cell toward the enemy, one a cell from the base's middle, two
/// against each cell from the nearest yard (up to 16), 8 by ore; none
/// within `apart` of a yard or past `radius` from the middle. `(dx, dy)`
/// from the middle, `(ex, ey)` the enemy's direction from it.
pub fn spare_site_score(dx: i64, dy: i64, ex: i64, ey: i64, nearest_yard: i64, ore_near: bool, apart: i64, radius: i64) -> Option<i64> {
    let from_middle2 = dx * dx + dy * dy;
    if nearest_yard < apart || from_middle2 > radius * radius {
        return None;
    }
    let len = (ex * ex + ey * ey).isqrt().max(1);
    let toward_enemy = (dx * ex + dy * ey) / len;
    Some(3 * toward_enemy + from_middle2.isqrt() - 2 * nearest_yard.min(16) + if ore_near { 8 } else { 0 })
}

// ------------------------------------------------------------ r5 rules

/// Guardian GIs kept deployed at home (user 12-06): one per `per` credits
/// of base, one more while the enemy flies, at most `most`; none without
/// a base.
pub fn home_guards_wanted(base_value: i64, enemy_air: i64, per: i64, most: i32, has_type: bool) -> i32 {
    // r5-fix: none for a side without a guard type (smoke: the Soviets
    // showed guards_want=6).
    if !has_type || base_value <= 0 || per <= 0 || most <= 0 {
        return 0;
    }
    let n = base_value / per + i64::from(enemy_air > 0);
    n.clamp(0, i64::from(most)) as i32
}

/// Static AA only where it pays (user 12-06): mobile AA (HTK, IFV,
/// rocketeers, Gattling tanks) and deployed Guardian GIs come first; a
/// fixed AA defense when enemy aircraft have hit the base lately, or the
/// AA shortfall has lasted `need_frames` while mobile AA was being built,
/// and only up to `cap_pct` of the base's value.
pub fn static_aa_wanted(enemy_air: i64, air_raid: bool, short_frames: i32, need_frames: i32, static_aa: i64, base_value: i64, cap_pct: i64) -> bool {
    if enemy_air <= 0 || static_aa * 100 >= base_value * cap_pct {
        return false;
    }
    air_raid || short_frames >= need_frames
}

/// A harvester under fire outside the base goes back to a refinery
/// (r4: harvester losses doubled, 3.9 -> 8.2 a match): enemies worth
/// `flee_value` within reach and fewer own guns there. r5-fix (smoke:
/// 47 flights, income halved): a healthy harvester shrugs off trivial
/// threats (the line falls with its health, `hp_pct`, to half at 0), and
/// one that fled lately (`since_fled` frames ago) does not flee again
/// before `cooldown`.
pub fn harvester_flees(threat: i64, guard: i64, in_base: bool, flee_value: i64, hp_pct: i32, since_fled: i32, cooldown: i32) -> bool {
    if in_base || since_fled < cooldown {
        return false;
    }
    let line = flee_value * (100 + i64::from(hp_pct.clamp(0, 100))) / 200;
    threat >= line && guard < threat
}

/// The last frame something was done to each of a few units (an order
/// with a cooldown: a harvester's flight, an infantry deploy toggle); the
/// oldest entry gives way.
#[derive(Clone, Copy)]
pub struct Recent<const N: usize> {
    pub h: [i64; N],
    pub f: [i32; N],
}

impl<const N: usize> Recent<N> {
    pub const EMPTY: Self = Self { h: [0; N], f: [0; N] };

    /// Frames since `h` was marked; `i32::MAX` when not held.
    pub fn since(&self, h: i64, frame: i32) -> i32 {
        match self.h.iter().position(|&x| x == h && h != 0) {
            Some(i) => frame - self.f[i],
            None => i32::MAX,
        }
    }

    pub fn mark(&mut self, h: i64, frame: i32) {
        let i = self.h.iter().position(|&x| x == h).unwrap_or_else(|| {
            let mut oldest = 0;
            for j in 1..N {
                if self.f[j] < self.f[oldest] {
                    oldest = j;
                }
            }
            oldest
        });
        self.h[i] = h;
        self.f[i] = frame;
    }
}

/// An ore block a harvester may be sent to: not under an enemy defense,
/// not avoided since a harvester was lost or chased there.
pub fn ore_block_ok(defended: bool, avoid_until: i32, frame: i32) -> bool {
    !defended && frame >= avoid_until
}

/// Opportunity-sized squad asks (user 12-06: no fixed minimums). Units
/// wanted for `value` credits of opportunity at `per` each, minus those
/// held, at most `most`; a group that needs `group` to act asks for at
/// least that many once it asks at all.
pub fn ask_count(value: i64, per: i64, have: i32, group: i32, most: i32) -> i32 {
    if per <= 0 || value <= 0 {
        return 0;
    }
    let want = ((value + per - 1) / per).min(i64::from(most)) as i32;
    if want <= 0 {
        return 0;
    }
    (want.max(group) - have).max(0)
}

/// The ask's bid, relative to the army's own bid (r5-fix: absolute bids
/// of 35..90 never beat the army's 30 + attack share, smoke asked=0): one
/// per `step` credits of opportunity, at most `top`, less 2, so an ask
/// outbids the army's own pick from two steps of opportunity on.
pub fn ask_bonus(value: i64, step: i64, top: i32) -> i32 {
    (value / step.max(1)).min(i64::from(top)) as i32 - 2
}

/// V3 against AA saturation: rockets can be shot down, so a V3 group
/// pays only when its salvo outnumbers what the target's AA intercepts
/// (`aa` interceptors in reach, `per_aa` rockets each a salvo). Returns
/// the launchers wanted for `targets` targets, 0 when it would need more
/// than `most`.
pub fn v3_wanted(targets: i32, aa: i32, per_aa: i32, most: i32) -> i32 {
    if targets <= 0 {
        return 0;
    }
    let n = targets + aa * per_aa;
    if n > most { 0 } else { n }
}


#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> BaseRules {
        BaseRules {
            power_reserve: 100,
            refinery_every: 6000,
            refineries_timed: 4,
            refineries_most: 6,
            field_min_value: 4000,
            war_factories_most: 3,
            bank_frames: 900,
            lab_frame: 15000,
            lab_credits: 3000,
            defense_frame: 3000,
            sink_credits: 3000,
            barracks_most: 2,
            airfields_most: 2,
            pads_each: 4,
            opening_order: 0,
        }
    }

    fn base() -> BaseIn {
        // No airfield or naval yard type unless a test gives one.
        let mut can = [true; B_ROLES];
        can[B_AIRFIELD as usize] = false;
        can[B_NAVAL_YARD as usize] = false;
        BaseIn { can, power_out: 200, frame: 1000, money: 5000, ..Default::default() }
    }

    #[test]
    fn opening_follows_smart_macro_order() {
        let r = rules();
        let mut b = base();
        b.have[B_POWER as usize] = 1;
        assert_eq!(next_building(&b, &r), B_REFINERY);
        b.have[B_REFINERY as usize] = 1;
        assert_eq!(next_building(&b, &r), B_BARRACKS);
        b.have[B_BARRACKS as usize] = 1;
        assert_eq!(next_building(&b, &r), B_WARFACTORY);
        b.have[B_WARFACTORY as usize] = 1;
        assert_eq!(next_building(&b, &r), B_REFINERY);
    }

    /// FASTTRACK L2: whatever `next_building` picks, `building_wants` wants
    /// (the log's rule pick is always among the wanted candidates).
    #[test]
    fn building_wants_holds_the_pick() {
        let r = rules();
        let mut b = base();
        let mut picks = 0;
        for step in 0..400u32 {
            // A walk over bases: counts, power, money, frame, sites.
            let x = step.wrapping_mul(2_654_435_761);
            for role in 1..B_ROLES {
                b.have[role] = ((x >> (role * 2)) & 3) as i32;
            }
            b.power_out = i64::from(x % 900);
            b.power_drain = i64::from((x >> 7) % 900);
            b.money = i64::from((x >> 3) % 20_000);
            b.frame = ((x >> 5) % 40_000) as i32;
            b.best_site = i64::from((x >> 9) % 30_000);
            b.sinking = ((x >> 11) % 3000) as i32;
            b.banked_busy = ((x >> 13) % 3000) as i32;
            b.defense_want = i64::from((x >> 15) % 5000);
            b.needs_aa_defense = x & (1 << 17) != 0;
            b.purifier_pays = x & (1 << 18) != 0;
            b.lab_pays = x & (1 << 19) != 0;
            b.can[B_AA_DEFENSE as usize] = x & (1 << 20) != 0;
            b.can[B_DEFENSE as usize] = x & (1 << 21) != 0;
            b.eff = [150; KINDS];
            let pick = next_building(&b, &r);
            let w = building_wants(&b, &r);
            if pick != B_NONE {
                picks += 1;
                assert!(w[pick as usize], "step {step}: pick {pick} not wanted");
            }
        }
        assert!(picks > 100, "{picks}");
    }

    #[test]
    fn radar_step_takes_the_air_force_command() {
        let r = rules();
        let mut b = base();
        for (role, n) in [(B_POWER, 2), (B_REFINERY, 2), (B_BARRACKS, 1), (B_WARFACTORY, 1)] {
            b.have[role as usize] = n;
        }
        b.power_out = 1000;
        b.money = 0; // no sinking
        // Soviet: a radar.
        assert_eq!(next_building(&b, &r), B_RADAR);
        // YR Allies: no B_RADAR type, the Air Force Command is the radar.
        b.can[B_RADAR as usize] = false;
        b.can[B_AIRFIELD as usize] = true;
        assert_eq!(next_building(&b, &r), B_AIRFIELD);
        b.have[B_AIRFIELD as usize] = 1;
        assert_eq!(next_building(&b, &r), B_DEPOT, "the airfield filled the radar step");
        // A radar also fills it.
        b.have[B_AIRFIELD as usize] = 0;
        b.can[B_AIRFIELD as usize] = false;
        b.can[B_RADAR as usize] = true;
        b.have[B_RADAR as usize] = 1;
        assert_eq!(next_building(&b, &r), B_DEPOT);
    }

    #[test]
    fn power_first_when_spare_runs_out_except_first_refineries() {
        let r = rules();
        let mut b = base();
        b.have[B_POWER as usize] = 1;
        b.power_out = 100;
        b.power_drain = 60;
        b.next_drain = 50;
        // The first refinery is not held up for power.
        assert_eq!(next_building(&b, &r), B_REFINERY);
        b.have[B_REFINERY as usize] = 2;
        b.have[B_BARRACKS as usize] = 1;
        assert_eq!(next_building(&b, &r), B_POWER);
    }

    #[test]
    fn more_war_factories_only_when_banked_and_busy() {
        let r = rules();
        let mut b = base();
        for (role, n) in [(B_POWER, 2), (B_REFINERY, 2), (B_BARRACKS, 1), (B_WARFACTORY, 1), (B_RADAR, 1), (B_DEPOT, 1)] {
            b.have[role as usize] = n;
        }
        b.power_out = 1000;
        b.frame = 4000;
        assert_eq!(next_building(&b, &r), B_NONE);
        b.banked_busy = 900;
        assert_eq!(next_building(&b, &r), B_WARFACTORY);
        b.have[B_WARFACTORY as usize] = 3;
        assert_eq!(next_building(&b, &r), B_NONE);
    }

    #[test]
    fn refinery_by_a_rich_field_before_its_time() {
        let r = rules();
        let mut b = base();
        for (role, n) in [(B_POWER, 2), (B_REFINERY, 2), (B_BARRACKS, 1), (B_WARFACTORY, 1), (B_RADAR, 1), (B_DEPOT, 1)] {
            b.have[role as usize] = n;
        }
        b.power_out = 1000;
        b.frame = 4000;
        b.best_site = 3000;
        assert_eq!(next_building(&b, &r), B_NONE, "not yet: frame < 2*6000, site < 4000");
        b.best_site = 4500;
        assert_eq!(next_building(&b, &r), B_REFINERY);
        b.have[B_REFINERY as usize] = 6;
        assert_eq!(next_building(&b, &r), B_NONE);
    }

    #[test]
    fn no_purifier_or_plant_unless_it_pays() {
        assert!(!purifier_pays(1000, 2500, false, 100_000), "250/min * 8 < 2500");
        assert!(purifier_pays(2000, 2500, false, 100_000));
        assert!(!purifier_pays(2000, 2500, false, 4000), "ore runs out");
        assert!(!plant_pays(2000, 20, 2500, false));
        assert!(plant_pays(6000, 80, 2500, false));
    }

    #[test]
    fn expansion_pays_only_with_a_rich_field() {
        assert!(!expand_pays(8000, 5000, 20, 6, 2, 9000));
        assert!(expand_pays(12000, 5000, 20, 6, 2, 9000));
        assert!(!expand_pays(12000, 5000, 20, 6, 2, 3000));
    }

    fn cands() -> [UnitCand; 5] {
        [
            UnitCand { ty: 1, cost: 900, kind: K_VEHICLE, roles: R_TANK, eff: 354 },
            UnitCand { ty: 2, cost: 500, kind: K_VEHICLE, roles: R_AA | R_ANTI_INF, eff: 106 },
            UnitCand { ty: 3, cost: 200, kind: K_INFANTRY, roles: R_INFANTRY | R_ANTI_INF, eff: 46 },
            UnitCand { ty: 4, cost: 100, kind: K_INFANTRY, roles: R_INFANTRY, eff: 120 },
            UnitCand { ty: 5, cost: 1400, kind: K_VEHICLE, roles: R_HARVESTER, eff: 0 },
        ]
    }

    #[test]
    fn tanks_by_default_aa_when_the_enemy_flies() {
        let c = cands();
        let mut m = MixIn { aa_cover_pct: 60, anti_inf_pct: 40, inf_share_pct: 15, en_veh: 10000, own_army: 5000, ..Default::default() };
        assert_eq!(pick_unit(&c, &m, K_VEHICLE, 90, 7), Some(0));
        m.en_air = 4000;
        assert_eq!(pick_unit(&c, &m, K_VEHICLE, 90, 7), Some(1));
        m.own_aa = 3000;
        assert_eq!(pick_unit(&c, &m, K_VEHICLE, 90, 7), Some(0), "enough AA");
    }

    #[test]
    fn no_mass_cheap_infantry() {
        let c = cands();
        let mut m = MixIn { aa_cover_pct: 60, anti_inf_pct: 40, inf_share_pct: 15, en_veh: 10000, own_army: 5000, own_inf: 2000, ..Default::default() };
        // GI (46) below half the best tank (354): never; conscript (120)
        // only while infantry is under its share of the army.
        assert_eq!(pick_unit(&c, &m, K_INFANTRY, 90, 0), None);
        m.own_inf = 300;
        assert_eq!(pick_unit(&c, &m, K_INFANTRY, 90, 0), None, "120 < 354/2");
        let mut c2 = c;
        c2[0].eff = 200;
        assert_eq!(pick_unit(&c2, &m, K_INFANTRY, 90, 0), Some(3));
        // Anti-infantry needed against an infantry army: the war factory's
        // anti-infantry vehicle, not GIs; without one, the GI comes.
        m.en_inf = 9000;
        m.en_veh = 1000;
        assert_eq!(pick_unit(&c, &m, K_INFANTRY, 90, 0), None);
        // (the Rhino, 354, still beats the boosted flak track, 312: it
        // crushes infantry, and tanks count half toward anti-infantry)
        assert_eq!(pick_unit(&c, &m, K_VEHICLE, 90, 0), Some(0));
        let mut c3 = c;
        c3[1].roles = R_AA;
        assert_eq!(pick_unit(&c3, &m, K_INFANTRY, 90, 0), Some(2));
    }

    #[test]
    fn measured_effectiveness_takes_over_the_prior() {
        assert_eq!(blended_eff(354, 0, 0, 0), 354);
        assert_eq!(blended_eff(100, 3000, 1000, 8), 200);
        assert!(blended_eff(120, 370, 1000, 56) < 60);
    }

    #[test]
    fn bids_take_money_in_priority_order() {
        let mut bids = [
            Bid { priority: 50, cost: 900, start: 450, granted: false },
            Bid { priority: 90, cost: 2000, start: 1000, granted: false },
            Bid { priority: 70, cost: 600, start: 300, granted: false },
        ];
        allocate(&mut bids, 2500);
        assert!(bids[1].granted && bids[2].granted && !bids[0].granted);
        allocate(&mut bids, 800);
        assert!(!bids[1].granted, "800 < start 1000");
        assert!(!bids[2].granted && !bids[0].granted, "the refinery's cost is held back");
    }

    #[test]
    fn bank_counts_frames_at_or_over_the_line() {
        let mut b = Bank::default();
        assert_eq!(b.step(5000, 3000, 30), 0);
        assert_eq!(b.step(5000, 3000, 930), 900);
        assert_eq!(b.banked_frames, 930);
        assert_eq!(b.step(100, 3000, 960), 0);
        assert_eq!(b.step(5000, 3000, 990), 0);
    }

    #[test]
    fn income_per_minute() {
        let mut i = Income::default();
        i.note(0, 10000);
        i.note(450, 10500);
        assert_eq!(i.per_minute(), 0);
        i.note(1800, 12000);
        assert_eq!(i.per_minute(), 1000);
    }

    #[test]
    fn sell_only_what_is_falling() {
        assert!(sell_dying(20, 2000, 1500, 200, false, 25));
        assert!(!sell_dying(20, 2000, 500, 200, false, 25), "light fire: repair instead");
        assert!(!sell_dying(60, 2000, 5000, 0, false, 25));
        assert!(!sell_dying(20, 3000, 5000, 0, true, 25), "a yard only nearly dead");
        assert!(sell_dying(10, 3000, 5000, 0, true, 25));
    }

    #[test]
    fn mcv_rebuilds_a_lost_yard_first() {
        assert_eq!(mcv_want(0, false, true, false, false), Some((MCV_REBUILD, 98)));
        assert_eq!(mcv_want(0, true, true, true, true), None, "one out already");
        assert_eq!(mcv_want(0, false, false, false, false), None, "no depot: cannot build");
        assert_eq!(mcv_want(1, false, true, true, true).map(|w| w.0), Some(MCV_EXPAND));
        assert_eq!(mcv_want(1, false, true, false, true).map(|w| w.0), Some(MCV_SPARE));
        assert_eq!(mcv_want(1, false, true, false, false), None);
        assert!(mcv_want(0, false, true, false, false).unwrap().1 > 95, "above harvesters");
    }

    #[test]
    fn spare_yard_rules() {
        assert!(!wants_spare_yard(20000, 1, 3, 9000, 4000, false, 27000), "too early");
        assert!(wants_spare_yard(20000, 1, 3, 9000, 4000, true, 27000), "at risk: at once");
        assert!(!wants_spare_yard(20000, 2, 3, 9000, 4000, true, 27000), "at risk only counts for one yard");
        assert!(wants_spare_yard(27000, 2, 3, 8000, 4000, false, 27000));
        assert!(!wants_spare_yard(27000, 2, 3, 7999, 4000, false, 27000), "4000 a yard");
        assert!(!wants_spare_yard(30000, 3, 3, 90000, 4000, true, 27000), "MostYards");
        assert!(!wants_spare_yard(30000, 0, 3, 90000, 4000, true, 27000), "no yard: rebuild, not spare");
    }

    #[test]
    fn yard_footprint_needs_clear_flat_land() {
        let n = (FOOT_BOX * FOOT_BOX) as usize;
        let z = vec![0i64; n];
        let h = vec![4i64; n];
        assert!(yard_footprint_ok(&z, &z, &z, &h));
        let at = |x: i64, y: i64| (y * FOOT_BOX + x) as usize;
        let mut ore = z.clone();
        ore[at(2, 3)] = 120;
        assert!(!yard_footprint_ok(&z, &ore, &z, &h), "ore under the foundation");
        let mut ore_ring = z.clone();
        ore_ring[at(0, 0)] = 120;
        ore_ring[at(5, 5)] = 120;
        assert!(yard_footprint_ok(&z, &ore_ring, &z, &h), "ore on the ring is fine");
        let mut land = z.clone();
        land[at(4, 4)] = 5;
        assert!(!yard_footprint_ok(&land, &z, &z, &h), "tiberium land");
        land[at(4, 4)] = 7;
        assert!(yard_footprint_ok(&land, &z, &z, &h), "rough is buildable");
        land[at(1, 1)] = 2;
        assert!(!yard_footprint_ok(&land, &z, &z, &h), "water");
        let mut obst = z.clone();
        obst[at(3, 2)] = 1;
        assert!(!yard_footprint_ok(&z, &z, &obst, &h));
        let mut slope = h.clone();
        slope[at(5, 0)] = 5;
        assert!(!yard_footprint_ok(&z, &z, &z, &slope), "a height step in the box");
        assert!(!yard_footprint_ok(&z[..10], &z, &z, &h));
    }

    #[test]
    fn spare_site_keeps_away_from_the_enemy_and_the_yard() {
        // Enemy to the east (+x).
        let west = spare_site_score(-12, 0, 50, 0, 12, false, 10, 18).unwrap();
        let east = spare_site_score(12, 0, 50, 0, 12, false, 10, 18).unwrap();
        assert!(west < east);
        assert_eq!(spare_site_score(-4, 0, 50, 0, 4, false, 10, 18), None, "too near the yard");
        assert_eq!(spare_site_score(-16, -12, 50, 0, 20, false, 10, 18), None, "past the radius");
        let ore = spare_site_score(-12, 0, 50, 0, 12, true, 10, 18).unwrap();
        assert_eq!(ore, west + 8);
    }

    // ------------------------------------------------------------ r5

    fn built() -> BaseIn {
        let mut b = base();
        for (role, n) in [(B_POWER, 3), (B_REFINERY, 2), (B_BARRACKS, 1), (B_WARFACTORY, 1), (B_RADAR, 1), (B_DEPOT, 1), (B_LAB, 1)] {
            b.have[role as usize] = n;
        }
        b.power_out = 1000;
        b.frame = 20000;
        b
    }

    #[test]
    fn bank_without_air_or_naval_plans_buys_war_factories() {
        let r = rules();
        let mut b = built();
        b.can[B_AIRFIELD as usize] = true;
        b.can[B_NAVAL_YARD as usize] = true;
        b.have[B_AIRFIELD as usize] = 1; // the tech-tree airfield
        b.eff[K_VEHICLE as usize] = 354;
        b.eff[K_INFANTRY as usize] = 120;
        // Units that would be worth more than tanks: still no queue
        // without a plan that uses them.
        b.eff[K_AIRCRAFT as usize] = 400;
        b.eff[K_NAVAL as usize] = 400;
        assert_eq!(sink_building(&b, &r), None, "not banked: no sink");
        b.sinking = 900;
        b.money = 2000;
        assert_eq!(sink_building(&b, &r), None, "under the sink line");
        b.money = 8000;
        assert_eq!(sink_building(&b, &r), Some(B_WARFACTORY));
        assert_eq!(next_building(&b, &r), B_WARFACTORY, "no airfield, no naval yard");
        b.have[B_WARFACTORY as usize] = 3;
        assert_eq!(sink_building(&b, &r), None, "barracks queue idle; banked beats a naval yard");
        assert_eq!(next_building(&b, &r), B_NONE);
        b.inf_busy = true;
        assert_eq!(sink_building(&b, &r), Some(B_BARRACKS));
        b.eff[K_INFANTRY as usize] = 46;
        assert_eq!(sink_building(&b, &r), None, "no line for low-value units");
    }

    #[test]
    fn extra_factories_by_unit_worth_with_diminishing_returns() {
        assert_eq!(line_value(99, 1), 0, "below SINK_MIN_EFF");
        assert_eq!(line_value(354, 0), 35400, "a new line");
        assert_eq!(line_value(354, 1), 8850);
        assert_eq!(line_value(354, 2), 5531);
        assert!(line_value(354, 3) < line_value(354, 2));
        // A second war factory for Rhinos beats a second barracks for
        // middling infantry; a third does not beat it any more.
        let r = rules();
        let mut b = built();
        b.sinking = 900;
        b.money = 8000;
        b.inf_busy = true;
        b.eff[K_VEHICLE as usize] = 354;
        b.eff[K_INFANTRY as usize] = 300;
        assert_eq!(sink_building(&b, &r), Some(B_WARFACTORY));
        b.have[B_WARFACTORY as usize] = 2;
        assert_eq!(sink_building(&b, &r), Some(B_BARRACKS));
    }

    #[test]
    fn airfield_beyond_the_first_only_for_an_air_plan() {
        let r = rules();
        let mut b = built();
        b.can[B_AIRFIELD as usize] = true;
        assert_eq!(next_building(&b, &r), B_AIRFIELD, "one in the build order");
        b.have[B_AIRFIELD as usize] = 1;
        b.sinking = 900;
        b.money = 20000;
        assert_ne!(next_building(&b, &r), B_AIRFIELD, "no plan: the bank buys none");
        b.air_planned = 4;
        assert_ne!(next_building(&b, &r), B_AIRFIELD, "the pads hold the plan");
        b.air_planned = 6;
        b.air_docked = 3;
        assert_ne!(next_building(&b, &r), B_AIRFIELD, "a pad still free: fill it first");
        b.air_docked = 4;
        assert_eq!(next_building(&b, &r), B_AIRFIELD, "an air plan past the full pads");
        b.air_planned = 4;
        assert_ne!(next_building(&b, &r), B_AIRFIELD, "full pads that hold the plan");
        b.air_planned = 6;
        b.have[B_AIRFIELD as usize] = 2;
        b.air_planned = 12;
        assert_ne!(next_building(&b, &r), B_AIRFIELD, "at most airfields_most");
        assert!(air_useful(500, 20000, 10));
        assert!(!air_useful(2500, 20000, 10), "strong AA");
        assert!(!air_useful(0, 2000, 10), "nothing to hit");
    }

    #[test]
    fn naval_yard_only_for_a_plan_that_asks_ships() {
        let r = rules();
        let mut b = built();
        b.can[B_NAVAL_YARD as usize] = true;
        b.sinking = 900;
        b.money = 20000;
        b.eff[K_NAVAL as usize] = 400;
        assert_ne!(next_building(&b, &r), B_NAVAL_YARD, "money alone builds none");
        b.naval_asked = true;
        assert_eq!(next_building(&b, &r), B_NAVAL_YARD);
        b.have[B_NAVAL_YARD as usize] = 1;
        assert_ne!(next_building(&b, &r), B_NAVAL_YARD, "one is enough");
        // Attack plan: a base reachable from water.
        assert_eq!(naval_attack_count(false, 30000, 0), 0);
        assert_eq!(naval_attack_count(true, 30000, 0), 4);
        assert_eq!(naval_attack_count(true, 7000, 1), 1);
        // Defense plan: enemy ships (or air over water) near home.
        assert_eq!(naval_defense_count(0, 0), 0);
        assert_eq!(naval_defense_count(1500, 0), 2);
        assert_eq!(naval_defense_count(4000, 1), 3);
    }

    #[test]
    fn sinking_lifts_infantry_only_when_it_pays() {
        let e1 = UnitCand { ty: 1, cost: 200, kind: K_INFANTRY, roles: R_INFANTRY, eff: 46 };
        let e2 = UnitCand { ty: 2, cost: 200, kind: K_INFANTRY, roles: R_INFANTRY, eff: 120 };
        let mut m = MixIn { own_army: 10000, own_inf: 5000, inf_share_pct: 15, ..MixIn::default() };
        assert_eq!(unit_score(&e1, &m, 354), 0, "no mass cheap infantry normally");
        assert_eq!(unit_score(&e2, &m, 354), 0);
        m.sink = true;
        assert_eq!(unit_score(&e1, &m, 354), 0, "banked money is better than wasted units");
        assert!(unit_score(&e2, &m, 354) > 0, "banked money buys cost-effective infantry");
    }

    #[test]
    fn guardian_gis_by_base_size() {
        assert_eq!(home_guards_wanted(0, 0, 4000, 6, true), 0);
        assert_eq!(home_guards_wanted(9000, 0, 4000, 6, true), 2);
        assert_eq!(home_guards_wanted(9000, 500, 4000, 6, true), 3);
        assert_eq!(home_guards_wanted(90000, 500, 4000, 6, true), 6);
        assert_eq!(home_guards_wanted(90000, 500, 4000, 6, false), 0, "no guard type (Soviets)");
    }

    #[test]
    fn static_aa_only_where_it_pays() {
        assert!(!static_aa_wanted(0, true, 9999, 900, 0, 20000, 10), "no enemy air");
        assert!(!static_aa_wanted(2000, false, 300, 900, 0, 20000, 10), "mobile AA gets its chance");
        assert!(static_aa_wanted(2000, false, 900, 900, 0, 20000, 10));
        assert!(static_aa_wanted(2000, true, 0, 900, 0, 20000, 10), "air hit the base");
        assert!(!static_aa_wanted(2000, true, 900, 900, 2000, 20000, 10), "capped by base value");
    }

    #[test]
    fn mined_out_refineries_keep_harvesters_while_far_ore_lasts() {
        assert!(refinery_has_ore(800, 800, 2000, false), "own field");
        assert!(refinery_has_ore(0, 5000, 2000, false), "own field gone, far ore left");
        assert!(!refinery_has_ore(400, 1500, 2000, false), "both gone");
        assert!(refinery_has_ore(800, 0, 2000, true), "own field, others too");
        assert!(!refinery_has_ore(0, 5000, 2000, true), "r6: mined out while another refinery's field has ore: no far trips");
        assert_eq!(harvesters_wanted(3, 2, 0), 6);
        assert_eq!(harvesters_wanted(3, 2, 2), 8);
        assert_eq!(harvesters_wanted(-1, 2, 0), 0);
    }

    #[test]
    fn harvesters_flee_outside_the_base() {
        let never = i32::MAX;
        assert!(harvester_flees(900, 0, false, 900, 100, never, 900));
        assert!(!harvester_flees(900, 0, true, 900, 100, never, 900), "inside the base: defenders fight");
        assert!(!harvester_flees(400, 0, false, 900, 100, never, 900), "trivial threat to a healthy harvester");
        assert!(harvester_flees(500, 0, false, 900, 10, never, 900), "a hurt one flees sooner");
        assert!(!harvester_flees(900, 1000, false, 900, 100, never, 900), "guarded");
        assert!(!harvester_flees(2000, 0, false, 900, 100, 600, 900), "fled lately: cooldown");
        assert!(harvester_flees(2000, 0, false, 900, 100, 900, 900), "cooldown over");
        assert!(ore_block_ok(false, 0, 100));
        assert!(!ore_block_ok(true, 0, 100));
        assert!(!ore_block_ok(false, 200, 100));
    }

    #[test]
    fn asks_sized_by_opportunity() {
        assert_eq!(ask_count(0, 1500, 0, 2, 6), 0, "no opportunity, no ask (no fixed minimum)");
        assert_eq!(ask_count(1000, 1500, 0, 2, 6), 2, "a group needs two to act");
        assert_eq!(ask_count(7000, 1500, 1, 2, 6), 4);
        assert_eq!(ask_count(90000, 1500, 0, 2, 6), 6);
        assert_eq!(ask_count(4500, 1500, 5, 2, 6), 0);
        assert_eq!(ask_bonus(0, 500, 20), -2, "a small chance loses to the army's own pick");
        assert_eq!(ask_bonus(1000, 500, 20), 0, "two steps: level with the army");
        assert_eq!(ask_bonus(5000, 500, 20), 8);
        assert_eq!(ask_bonus(90000, 500, 20), 18);
        assert_eq!(v3_wanted(0, 0, 1, 8), 0);
        assert_eq!(v3_wanted(3, 2, 1, 8), 5);
        assert_eq!(v3_wanted(3, 6, 1, 8), 0, "AA would eat the salvo");
    }

    #[test]
    fn recent_orders_hold_a_cooldown() {
        let mut r: Recent<2> = Recent::EMPTY;
        assert_eq!(r.since(7, 100), i32::MAX);
        r.mark(7, 100);
        assert_eq!(r.since(0, 300), i32::MAX, "an empty slot is no unit");
        assert_eq!(r.since(7, 160), 60);
        r.mark(8, 120);
        r.mark(7, 200);
        assert_eq!(r.since(7, 260), 60, "re-marked in place");
        r.mark(9, 300); // replaces the oldest (8 at 120)
        assert_eq!(r.since(8, 300), i32::MAX);
        assert_eq!(r.since(7, 300), 100);
        assert_eq!(r.since(0, 300), i32::MAX, "no handle");
    }

    #[test]
    fn naval_choice_by_the_plan_and_roles() {
        // Allied yard: destroyer first in the list (a tie keeps it).
        let allied = [naval_roles("DEST"), naval_roles("AEGIS"), naval_roles("DLPH"), naval_roles("CARRIER")];
        let soviet = [naval_roles("SUB"), naval_roles("HYD"), naval_roles("SQD"), naval_roles("DRED")];
        let ships = NavalNeed { ships: 1000, ..NavalNeed::default() };
        assert_eq!(pick_naval(&allied, &ships), Some(0), "ships: destroyer");
        assert_eq!(pick_naval(&soviet, &ships), Some(0), "ships: Typhoon, never the Sea Scorpion");
        // Destroyer 3000 + 1000 (subs) against Dolphin 3000 + 2 x 1000.
        let squids = NavalNeed { ships: 3000, subs: 1000, squids: 1000, ..NavalNeed::default() };
        assert_eq!(pick_naval(&allied, &squids), Some(2), "enemy squids raise the Dolphin");
        let subs = NavalNeed { ships: 3000, subs: 1000, ..NavalNeed::default() };
        assert_eq!(pick_naval(&allied, &subs), Some(0), "subs: destroyers (ASW)");
        let air = NavalNeed { ships: 500, air: 3000, ..NavalNeed::default() };
        assert_eq!(pick_naval(&allied, &air), Some(1), "air over water: Aegis, not destroyers");
        assert_eq!(pick_naval(&soviet, &air), Some(1), "air over water: Sea Scorpions");
        let strike = NavalNeed { strike: 30000, ..NavalNeed::default() };
        assert_eq!(pick_naval(&allied, &strike), Some(3), "a base from water: carrier");
        assert_eq!(pick_naval(&soviet, &strike), Some(3), "a base from water: Dreadnought");
        let screen = NavalNeed { escort: 4000, ..NavalNeed::default() };
        assert_eq!(pick_naval(&allied, &screen), Some(0), "destroyers screen carriers");
        assert_eq!(pick_naval(&soviet, &screen), None);
        assert_eq!(naval_roles("HYD") & NV_ANTI_SHIP, 0, "the Sea Scorpion is no ship counter");
        assert_eq!(pick_naval(&soviet, &NavalNeed::default()), None);
    }

    #[test]
    fn only_walls_are_skipped() {
        assert!(building_skipped(true), "wall");
        assert!(!building_skipped(false), "anything else, superweapons too (ft/t3-sw)");
    }

    #[test]
    fn superweapon_when_affordable_after_the_opening() {
        let mut b = base();
        b.have[B_POWER as usize] = 2;
        b.have[B_REFINERY as usize] = 2;
        b.have[B_BARRACKS as usize] = 1;
        b.have[B_WARFACTORY as usize] = 1;
        b.have[B_RADAR as usize] = 1;
        b.have[B_DEPOT as usize] = 1;
        b.have[B_LAB as usize] = 1;
        b.power_out = 2000;
        b.super_cost = 5000;
        b.money = 6000;
        assert!(super_wanted(&b));
        assert_eq!(next_building(&b, &rules()), B_SUPER);
        b.money = 5999;
        assert!(!super_wanted(&b), "not affordable with the spare");
        b.money = 6000;
        b.have[B_REFINERY as usize] = 1;
        assert!(!super_wanted(&b), "still in the opening");
        b.have[B_REFINERY as usize] = 2;
        b.super_cost = 0;
        assert!(!super_wanted(&b), "every superweapon stands");
    }

    #[test]
    fn opening_order_arm_puts_the_second_refinery_first() {
        let mut r = rules();
        let mut b = base();
        b.have[B_POWER as usize] = 1;
        b.have[B_REFINERY as usize] = 1;
        assert_eq!(next_building(&b, &r), B_BARRACKS, "SmartMacro order");
        r.opening_order = 1;
        assert_eq!(next_building(&b, &r), B_REFINERY, "arm: refinery 2 before the barracks");
        b.have[B_REFINERY as usize] = 2;
        assert_eq!(next_building(&b, &r), B_BARRACKS);
        b.have[B_BARRACKS as usize] = 1;
        assert_eq!(next_building(&b, &r), B_WARFACTORY);
        assert_eq!(opening(0)[2], (B_BARRACKS, 1));
        assert_eq!(opening(1)[4], (B_WARFACTORY, 1));
    }

    #[test]
    fn expansion_reasons() {
        // Output per harvester: 1800 a minute over 4 = 500 a kiloframe.
        assert_eq!(output_per_harvester(1800, 4), 500);
        assert_eq!(output_per_harvester(1800, 0), 0);
        assert_eq!(expand_reason(240, 500, 50, 10, 24, 50_000, 4, 4, false), 1, "output halved");
        assert_eq!(expand_reason(260, 500, 50, 10, 24, 50_000, 4, 4, false), 0, "not yet half");
        assert_eq!(expand_reason(0, 500, 50, 10, 24, 50_000, 4, 4, false), 0, "no income sample is not a drop");
        assert_eq!(expand_reason(400, 500, 50, 25, 24, 50_000, 4, 4, false), 2, "long trips");
        assert_eq!(expand_reason(400, 500, 50, 24, 24, 15_000, 4, 4, false), 3, "home ore runs out");
        assert_eq!(expand_reason(400, 500, 50, 24, 24, 16_000, 4, 4, false), 0);
        assert_eq!(expand_reason(400, 500, 50, 10, 24, 50_000, 4, 4, true), 4, "surplus early money");
    }

    #[test]
    fn vehicle_factory_order() {
        use VehPick::*;
        assert_eq!(vehicle_pick(true, true, true, true, true, true), Rebuild, "no yard left: rebuild first");
        assert_eq!(vehicle_pick(false, true, true, true, true, false), Harvester, "harvesters short");
        assert_eq!(vehicle_pick(false, false, true, true, true, false), Expansion, "the economy's expansion over the asks");
        assert_eq!(vehicle_pick(false, false, true, true, true, true), Ask, "threatened: the asks first");
        assert_eq!(vehicle_pick(false, false, true, true, false, false), Ask, "a surplus expansion or spare yard after the asks");
        assert_eq!(vehicle_pick(false, false, false, true, false, false), Mcv);
        assert_eq!(vehicle_pick(false, false, false, false, false, false), Army);
        assert_eq!(expansion_priority(80, 91), 91, "over power and refineries");
        assert_eq!(expansion_priority(108, 91), 109, "over every army bid");
    }

    /// r6 smoke, XMP14T2 seed 1 at frame 18000: home ore gone (income
    /// 90 a harvester against 455 early), a 1-yard base, the push asking
    /// V3s, aggression 120 (army bids 90, asks up to 108), 300-1600 in
    /// the bank. In 4 games no expansion MCV was ever queued: the ask took
    /// the vehicle factory and the army took the money.
    #[test]
    fn scenario_mined_out_home_builds_the_expansion_mcv() {
        let why = expand_reason(90, 455, 50, 4, 24, 0, 6, 4, false);
        assert_eq!(why, 1);
        // MCV 3000 + refinery 2000 by a 20k field, 4-cell trips now.
        assert!(expand_pays(20_000, 5000, 8, 6, 2, 9000));
        let mcv = mcv_want(1, false, true, true, false);
        assert_eq!(mcv.map(|m| m.0), Some(MCV_EXPAND));
        let econ_expand = (1..=3).contains(&why);
        let pick = vehicle_pick(false, false, true, mcv.is_some(), econ_expand, false);
        assert_eq!(pick, VehPick::Expansion, "the vehicle factory takes the MCV, not the V3");
        // Bids: [vehicle MCV, infantry ask, infantry army, aircraft ask].
        let army_priority = bid_priority(30, true, 60);
        let army = [army_priority + 18, army_priority - 10, army_priority + 8];
        let top = *army.iter().max().unwrap();
        let mut bids = [
            Bid { priority: expansion_priority(top, 91), cost: 3000, start: 1500, granted: false },
            Bid { priority: army[0], cost: 1500, start: 750, granted: false },
            Bid { priority: army[1], cost: 200, start: 100, granted: false },
            Bid { priority: army[2], cost: 1200, start: 600, granted: false },
        ];
        allocate(&mut bids, 1600);
        assert!(bids[0].granted, "the MCV starts with 1600");
        assert!(bids[1..].iter().all(|b| !b.granted), "the army waits for it");
        let mut bids2 = bids;
        for b in &mut bids2 {
            b.granted = false;
        }
        allocate(&mut bids2, 900);
        assert!(bids2.iter().all(|b| !b.granted), "saving: 900 stays for the MCV");
    }

    #[test]
    fn expansion_takes_the_safest_rich_field() {
        assert_eq!(expand_field_score(9_000, 10_000, 0, 1500), None, "too small");
        assert_eq!(expand_field_score(20_000, 10_000, 1600, 1500), None, "too dangerous");
        let safe = expand_field_score(12_000, 10_000, 0, 1500).unwrap();
        let rich = expand_field_score(30_000, 10_000, 1500, 1500).unwrap();
        assert!(safe > rich, "safety first");
        let a = expand_field_score(12_000, 10_000, 100, 1500).unwrap();
        let b = expand_field_score(25_000, 10_000, 100, 1500).unwrap();
        assert!(b > a, "richer breaks ties");
        assert_eq!(expand_field_score(90_000, 10_000, 0, 1500), expand_field_score(30_000, 10_000, 0, 1500), "capped");
    }

    #[test]
    fn harvesters_flee_by_arrival_time() {
        assert_eq!(arrival_frames(5, 6, 100), 0, "in reach");
        assert_eq!(arrival_frames(16, 6, 100), 100);
        assert_eq!(arrival_frames(16, 6, 0), i64::MAX, "a defense out of reach never arrives");
        assert_eq!(arrival_frames(16, 6, 50), 200);
    }

    #[test]
    fn lab_and_purifier_by_payback() {
        // 4500 back within 10 minutes needs 1800 a minute.
        assert!(lab_purifier_pays(1800, 2000, 2500, false, 60_000, 10));
        assert!(!lab_purifier_pays(1700, 2000, 2500, false, 60_000, 10), "slower than 10 minutes");
        assert!(!lab_purifier_pays(1800, 2000, 2500, true, 60_000, 10), "power plant too");
        assert!(!lab_purifier_pays(1800, 2000, 2500, false, 10_000, 10), "ore runs out first");
        let mut b = base();
        b.frame = 9000;
        b.money = 0;
        b.have = [1; B_ROLES];
        b.have[B_LAB as usize] = 0;
        b.have[B_PURIFIER as usize] = 0;
        b.have[B_REFINERY as usize] = 6;
        b.power_out = 10_000;
        b.can = [false; B_ROLES];
        b.can[B_LAB as usize] = true;
        assert_eq!(next_building(&b, &rules()), B_NONE, "before lab_frame, no cash");
        b.lab_pays = true;
        assert_eq!(next_building(&b, &rules()), B_LAB, "the purifier pays for it");
    }

    #[test]
    fn home_aa_covers_the_air_that_can_reach() {
        let mut m = MixIn { en_air: 6000, own_aa: 4000, aa_cover_pct: 60, ..MixIn::default() };
        assert!(!m.needs_aa(), "60% cover");
        m.air_reach = 4500;
        assert!(m.needs_aa(), "Kirovs in reach outvalue home AA");
        m.own_aa = 4500;
        assert!(!m.needs_aa());
    }
}
