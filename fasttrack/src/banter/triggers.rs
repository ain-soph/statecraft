//! The trigger table: every banter trigger, its audience, how often it may
//! speak, its condition tiers and escalation steps, and what its detector
//! reads (`basis`). The detectors in `detect.rs` use the AI's full-map
//! perception and a few engine events (user 2026-12-06: lines need not
//! hide what the speaker's own screen would not show).
//!
//! "Detector: TODO" marks triggers whose pools exist but whose event the
//! current data cannot tell yet (named in DESIGN.md "台词系统").

use super::logic::{Audience, Limit, TriggerDef};

// Ids are indices into `TRIGGERS`.
pub const T_OPENING: u8 = 0;
pub const T_FIRST_CONTACT: u8 = 1;
pub const T_ENEMY_KIROV: u8 = 2;
pub const T_OWN_KIROV: u8 = 3;
pub const T_KIROV_BOMBING: u8 = 4;
pub const T_AIR_STRIKE_HIT: u8 = 5;
pub const T_SPY_STOLE: u8 = 6;
pub const T_ENEMY_SPY_DIED: u8 = 7;
pub const T_ENEMY_HARV_KILLED: u8 = 8;
pub const T_OWN_HARV_LOST: u8 = 9;
pub const T_BREAKTHROUGH: u8 = 10;
pub const T_ROUTED: u8 = 11;
pub const T_ENTERED_BASE: u8 = 12;
pub const T_BASE_ATTACKED: u8 = 13;
pub const T_WAVE_HELD: u8 = 14;
pub const T_LOST_LAST_YARD: u8 = 15;
pub const T_LOW_POWER: u8 = 16;
pub const T_ENEMY_NUKE: u8 = 17;
pub const T_ENEMY_WEATHER: u8 = 18;
pub const T_ENEMY_SW_OTHER: u8 = 19;
pub const T_OWN_SW_READY: u8 = 20;
pub const T_MIND_CONTROLLED: u8 = 21;
pub const T_CAPTURED_ENEMY: u8 = 22;
pub const T_ENEMY_UNIT_SPAM: u8 = 23;
pub const T_ENEMY_MANY_HARV: u8 = 24;
pub const T_STALEMATE: u8 = 25;
pub const T_ALLY_SUPPORT: u8 = 26;
pub const T_VICTORY: u8 = 27;
pub const T_DEFEAT: u8 = 28;
pub const T_KIROV_BOMBED: u8 = 29;
pub const T_BASE_RAIDED: u8 = 30;
pub const T_HIT_BY_SW: u8 = 31;
pub const T_OWN_STORM: u8 = 32;
pub const T_SHOT_DOWN: u8 = 33;
pub const T_CAPTURED_BLD: u8 = 34;
pub const T_TANYA: u8 = 35;
pub const T_ENEMY_CURTAIN: u8 = 36;
pub const TRIGGER_COUNT: usize = 37;

/// `T_ENEMY_KIROV` conditions (air-defense tiers, `kinds::aa_tier`).
pub const AA_ENOUGH: u8 = 0;
pub const AA_CAN_FIX: u8 = 1;
pub const AA_CANNOT_FIX: u8 = 2;
/// `T_AIR_STRIKE_HIT` conditions.
pub const HIT_NO_AA: u8 = 0;
pub const HIT_AA_BYPASSED: u8 = 1;
/// `T_OWN_SW_READY` conditions.
pub const SW_NUKE: u8 = 0;
pub const SW_WEATHER: u8 = 1;
pub const SW_OTHER: u8 = 2;
/// `T_LOW_POWER` conditions: any side; a Soviet house (its own lines).
pub const POWER_ANY: u8 = 0;
pub const POWER_SOVIET: u8 = 1;
/// `T_ENEMY_UNIT_SPAM` conditions: the type (only these have lines).
pub const SPAM_APOC: u8 = 0;
pub const SPAM_KIROV: u8 = 1;
/// `T_SHOT_DOWN` conditions.
pub const DOWN_PLANE: u8 = 0;
pub const DOWN_KIROV: u8 = 1;

const fn t(
    name: &'static str,
    audience: Audience,
    limit: Limit,
    conds: u8,
    steps: u8,
    priority: u8,
    basis: &'static str,
) -> TriggerDef {
    TriggerDef { name, audience, limit, conds, steps, priority, basis }
}

use Audience::{All, Allies};
use Limit::{MatchOnce, Repeat, SeatOnce};

pub static TRIGGERS: [TriggerDef; TRIGGER_COUNT] = [
    t("opening", All, SeatOnce, 1, 1, 1,
      "the clock: frame >= banter_opening_frame"),
    t("first_contact", All, SeatOnce, 1, 1, 2,
      "our own operations' first kill or loss"),
    t("enemy_kirov", All, SeatOnce, 3, 1, 6,
      "a new enemy Kirov (ZEP) on the map; tier from our own air defense, \
       money and construction yard"),
    t("own_kirov", All, SeatOnce, 1, 1, 5,
      "our own new Kirov"),
    t("kirov_bombing", All, Repeat, 1, 1, 4,
      "engine Fire event of our Kirov, once per bombing run (a run ends \
       after banter_bomb_run_gap frames without a bomb)"),
    t("air_strike_hit", All, Repeat, 2, 1, 4,
      "engine Killed event: an enemy building, harvester or valuable unit \
       killed by our aircraft (not a Kirov); tier: enemy anti-air within \
       banter_strike_aa_radius of the kill"),
    t("spy_stole", All, Repeat, 1, 1, 4,
      "engine SpiedBy event: our spy infiltrated an enemy refinery"),
    t("enemy_spy_died", All, Repeat, 1, 1, 3,
      "an enemy spy gone inside our home radius without a SpiedBy event on \
       our buildings (died, not infiltrated)"),
    t("enemy_harv_killed", All, Repeat, 1, 1, 3,
      "engine Killed event: an enemy harvester, killer ours"),
    t("own_harv_lost", All, Repeat, 1, 1, 4,
      "engine Killed event: our harvester"),
    t("breakthrough", All, Repeat, 1, 1, 3,
      "our attack sortie's own kills vs losses"),
    t("routed", All, Repeat, 1, 1, 4,
      "our attack squad retreating after heavy own losses"),
    t("entered_base", All, Repeat, 1, 1, 3,
      "our attack squad fighting within banter_base_reach of an enemy base"),
    t("base_attacked", All, Repeat, 1, 1, 5,
      "our emergency level reaching critical with an enemy group inside \
       our home radius (heavy attack)"),
    t("wave_held", All, Repeat, 1, 1, 2,
      "our emergency level back to normal after critical, base standing"),
    t("lost_last_yard", All, SeatOnce, 1, 1, 7,
      "our last construction yard gone (no MCV of ours on the way)"),
    t("low_power", All, Repeat, 2, 1, 3,
      "our own house's LowPower turning on; tier: our house's Country is \
       a Soviet one (Russians, Confederation, Africans, Arabs; the engine \
       answers no house Side)"),
    t("enemy_nuke", All, SeatOnce, 1, 1, 6,
      "a new enemy missile silo (NAMISL)"),
    t("enemy_weather", All, SeatOnce, 1, 1, 6,
      "a new enemy weather control device (GAWEAT)"),
    t("enemy_sw_other", All, SeatOnce, 1, 1, 5,
      "a new enemy iron curtain, chronosphere, psychic dominator or genetic \
       mutator"),
    t("own_sw_ready", All, Repeat, 3, 1, 5,
      "our superweapon's ChargePercent crossing banter_sw_soon_pct"),
    t("mind_controlled", All, Repeat, 1, 1, 5,
      "a valuable unit of ours (cost >= banter_valuable_cost) now an \
       enemy's, same handle (mind control); also counts as base_raided"),
    t("captured_enemy", All, Repeat, 1, 1, 4,
      "an enemy MCV now ours, same handle (captured or mind-controlled)"),
    t("enemy_unit_spam", All, Repeat, 2, 1, 2,
      "an enemy house with at least banter_spam_count live Apocalypse tanks \
       (HTNK) or Kirovs (ZEP); other types have no lines"),
    t("enemy_many_harv", All, SeatOnce, 1, 1, 2,
      "an enemy house with at least banter_many_harv harvesters"),
    t("stalemate", All, Repeat, 1, 1, 1,
      "no kills or losses of our own for banter_stalemate_frames"),
    t("ally_support", Allies, Repeat, 1, 1, 3,
      "Detector: TODO (our units arriving to help an ally under attack: \
       needs allied houses in the view)"),
    t("victory", All, MatchOnce, 1, 1, 9,
      "every enemy house defeated"),
    t("defeat", All, SeatOnce, 1, 1, 9,
      "our own house defeated"),
    t("kirov_bombed", All, Repeat, 1, 1, 5,
      "engine Fire event of an enemy Kirov at our object or within \
       banter_bombed_radius of our buildings, once per bombing run"),
    t("base_raided", All, Repeat, 1, 6, 6,
      "a raid: an enemy group inside our home radius and a building or \
       home-defense unit of ours lost, once per raid (a raid ends after \
       banter_raid_clear_frames without an enemy inside); a valuable unit \
       of ours mind-controlled counts too; escalates with repeats"),
    t("hit_by_sw", All, Repeat, 1, 1, 6,
      "engine SuperWeaponLaunched event: an enemy nuke, lightning storm, \
       psychic dominator or genetic mutator aimed within \
       banter_sw_hit_radius of our buildings"),
    t("own_storm", All, Repeat, 1, 1, 6,
      "engine SuperWeaponLaunched event: our lightning storm"),
    t("shot_down", All, Repeat, 2, 1, 4,
      "engine Killed event: an enemy aircraft (tier: a Kirov) killed by \
       us"),
    t("captured_bld", All, Repeat, 1, 1, 4,
      "engine HouseTransferred event: an enemy building now ours (not by \
       mind control)"),
    t("tanya", All, Repeat, 1, 1, 5,
      "engine Killed event: a building of ours killed by an enemy Tanya \
       (TANY)"),
    t("enemy_curtain", All, Repeat, 1, 1, 5,
      "engine SuperWeaponLaunched event: an enemy iron curtain"),
];
