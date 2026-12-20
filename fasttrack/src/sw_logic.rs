//! ft/t3-sw (FASTTRACK T3): the superweapon rules that need no SDK, so the
//! host tests cover them (`tests/host`). `superweapons.rs` reads the game
//! and orders; this file scores and decides.
//!
//! The rules (DESIGN §6 rows 28-33, MP 5.7, user 12-19):
//! - Nuke and Lightning Storm (and the Psychic Dominator's blast) score a
//!   target by the buildings they would destroy, weighted by role
//!   (construction yard x2, factories, labs and superweapons x1.5,
//!   refineries x1.3, power x1.2), plus the enemy units they would kill;
//!   our own losses count against. Economy by default; before an attack
//!   they clear the garrison and defenses 90-180 frames before the main
//!   force arrives. Under 4000 the weapon is held, at most 2700 frames.
//! - Iron Curtain: nine main battle tanks in a 3x3 (seven after 150
//!   frames), heavy vehicles filling in; or a building under attack; or
//!   terror drones in among enemy tanks and infantry.
//! - Chronosphere: the main force's 3x3 to the target, never onto our or
//!   our allies' units; enemy armour into the sea.
//! - Paratroopers: dropped as soon as ready, at home unless an enemy
//!   target is clearly open.

/// Armor types in `Verses=` order.
pub const ARMORS: usize = 11;
const ARMOR_NAMES: [&str; ARMORS] = [
    "none", "flak", "plate", "light", "medium", "heavy", "wood", "steel", "concrete", "special_1", "special_2",
];

/// `Armor=` name to its `Verses=` index (unknown: `none`).
pub fn armor_index(name: &str) -> usize {
    ARMOR_NAMES.iter().position(|a| a.eq_ignore_ascii_case(name.trim())).unwrap_or(0)
}

/// A decimal ini value ("10", ".02", "2.0", "60%") in thousandths; a
/// trailing `%` reads as percent (so "60%" is 600). `None` if no digit.
pub fn parse_milli(text: &str) -> Option<i64> {
    let t = text.split(';').next().unwrap_or("").trim();
    let (t, pct) = match t.strip_suffix('%') {
        Some(rest) => (rest.trim(), true),
        None => (t, false),
    };
    let mut whole = 0i64;
    let mut frac = 0i64;
    let mut scale = 1000i64;
    let mut seen = false;
    let mut dot = false;
    for ch in t.bytes() {
        match ch {
            b'0'..=b'9' => {
                seen = true;
                let d = i64::from(ch - b'0');
                if dot {
                    if scale > 1 {
                        scale /= 10;
                        frac += d * scale;
                    }
                } else {
                    whole = (whole * 10 + d).min(1_000_000_000);
                }
            }
            b'.' if !dot => dot = true,
            _ => return None,
        }
    }
    if !seen {
        return None;
    }
    let milli = whole * 1000 + frac;
    Some(if pct { milli / 100 } else { milli })
}

/// `Verses=` into percents (missing entries 100).
pub fn parse_verses(text: &str) -> [i16; ARMORS] {
    let mut out = [100i16; ARMORS];
    for (i, part) in text.split(';').next().unwrap_or("").split(',').take(ARMORS).enumerate() {
        if let Some(m) = parse_milli(part) {
            // "60%" reads 600 thousandths: 60 percent.
            out[i] = (m / 10).clamp(0, 10_000) as i16;
        }
    }
    out
}

/// What one shot does around its cell: `damage` per hit at the centre
/// falling off linearly to `at_max_pm` thousandths at `spread` leptons,
/// `hits` times on the centre; and `scatter` more damage on average
/// anywhere within `scatter_r` leptons (the storm's random bolts).
#[derive(Clone, Copy, Default)]
pub struct Blast {
    pub damage: i64,
    pub spread: i64,
    pub at_max_pm: i64,
    pub hits: i64,
    pub scatter: i64,
    pub scatter_r: i64,
    pub verses: [i16; ARMORS],
}

/// Expected damage `d` leptons from the centre to armor `armor`.
#[cfg(test)]
pub fn damage_at(b: &Blast, d: i64, armor: usize) -> i64 {
    raw_damage(b, d) * i64::from(b.verses[armor.min(ARMORS - 1)]) / 100
}

/// [`damage_at`] before the armor's `Verses=` percent.
pub fn raw_damage(b: &Blast, d: i64) -> i64 {
    let mut dmg = 0;
    if d <= b.spread {
        let fall = if b.spread > 0 { 1000 - (1000 - b.at_max_pm) * d / b.spread } else { 1000 };
        dmg = b.damage * b.hits.max(1) * fall / 1000;
    }
    if d <= b.scatter_r {
        dmg += b.scatter;
    }
    dmg
}

/// Squared cell distances a falloff table covers (to 16 cells; stock
/// blasts reach 10).
pub const FALL_N: usize = 256;

/// `out[d2]`: [`raw_damage`] at a cell `d2` squared cells away (whole
/// cells, as the scoring reads), built once per superweapon type so the
/// scoring needs no square roots.
pub fn fall_table(b: &Blast, out: &mut [i32; FALL_N]) {
    for (d2, o) in out.iter_mut().enumerate() {
        *o = raw_damage(b, (d2 as i64).isqrt() * 256).min(i64::from(i32::MAX)) as i32;
    }
}

/// From the table: damage at `d2` squared cells, `verse` percent.
pub fn fall_at(fall: &[i32; FALL_N], d2: i64, verse: i64) -> i64 {
    if (0..FALL_N as i64).contains(&d2) { i64::from(fall[d2 as usize]) * verse / 100 } else { 0 }
}

/// Damage to a building of `w` x `h` cells whose top-left cell is
/// (`dx`, `dy`) cells from the blast: the area damage hits a building once
/// per foundation cell in reach (`combat_aoe.rs`: one record per cell, no
/// `CellSpread.MaxAffect` in YR), each at that cell's own distance. T3
/// smoke: a nuke on a war factory (5x3, wood) destroyed it although one
/// hit is 360 of 1000.
pub fn building_damage(fall: &[i32; FALL_N], verse: i64, dx: i64, dy: i64, w: i64, h: i64) -> i64 {
    // The nearest foundation cell out of reach: nothing (most buildings);
    // the damage only falls with distance.
    let near = |d: i64, n: i64| if d > 0 { d } else if d + n - 1 < 0 { d + n - 1 } else { 0 };
    let (nx, ny) = (near(dx, w), near(dy, h));
    if fall_at(fall, nx * nx + ny * ny, 100) == 0 {
        return 0;
    }
    let mut sum = 0;
    for i in 0..w {
        for j in 0..h {
            let (x, y) = (dx + i, dy + j);
            sum += fall_at(fall, x * x + y * y, 100);
        }
    }
    sum * verse / 100
}

/// Foundation (cells wide, high) by building class, the stock YR sizes:
/// yard 4x4, war factory 5x3, refinery 4x3, barracks 2x3, lab and
/// superweapon 3x3, power 2x2, defense 1x1.
pub fn foundation(role: u8) -> (i64, i64) {
    match role {
        F_YARD_CELLS => (4, 4),
        F_WARFACTORY => (5, 3),
        F_REFINERY => (4, 3),
        F_BARRACKS => (2, 3),
        F_BIG => (3, 3),
        F_DEFENSE => (1, 1),
        _ => (2, 2),
    }
}

pub const F_OTHER: u8 = 0;
pub const F_YARD_CELLS: u8 = 1;
pub const F_WARFACTORY: u8 = 2;
pub const F_REFINERY: u8 = 3;
pub const F_BARRACKS: u8 = 4;
pub const F_BIG: u8 = 5;
pub const F_DEFENSE: u8 = 6;

/// How far the blast reaches (leptons).
pub fn reach(b: &Blast) -> i64 {
    b.spread.max(b.scatter_r)
}

/// Target weight classes of an enemy building (MP 5.7).
pub const W_OTHER: u8 = 0;
pub const W_YARD: u8 = 1;
pub const W_FACTORY: u8 = 2;
pub const W_REFINERY: u8 = 3;
pub const W_POWER: u8 = 4;
pub const W_DEFENSE: u8 = 5;

/// Percent weight of a building class; defenses count double when the
/// shot clears the way for an attack (`pre_attack`).
pub fn building_weight_pct(class: u8, pre_attack: bool) -> i64 {
    match class {
        W_YARD => 200,
        W_FACTORY => 150,
        W_REFINERY => 130,
        W_POWER => 120,
        W_DEFENSE if pre_attack => 200,
        _ => 100,
    }
}

/// The credit a target earns: all of `value` when `dmg` destroys its
/// `health`, a fifth of the damaged share otherwise (MP 5.7 counts what
/// the shot destroys; the rest only breaks ties).
pub fn kill_credit(value: i64, health: i64, dmg: i64) -> i64 {
    if health <= 0 || dmg <= 0 || value <= 0 {
        0
    } else if dmg >= health {
        value
    } else {
        value * dmg / health / 5
    }
}

/// MP 5.7: fire at `score` (credits) when it reaches `min_score`; under
/// it hold, but no longer than `hold_most` frames since the weapon was
/// ready (then anything worth something goes).
pub fn fire_or_hold(score: i64, min_score: i64, ready_for: i32, hold_most: i32) -> bool {
    score >= min_score || (ready_for >= hold_most && score > 0)
}

pub const MIN_SCORE: i64 = 4000;
pub const HOLD_MOST: i32 = 2700;

/// Where a pre-attack shot stands: the main force arrives in `eta`
/// frames, the shot lands `delay` frames after the launch; it should land
/// `lo`..=`hi` frames before the force (90-180).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Window {
    Early,
    Now,
    Late,
}

pub fn landing_window(eta: i64, delay: i64, lo: i64, hi: i64) -> Window {
    let lead = eta - delay;
    if lead > hi {
        Window::Early
    } else if lead >= lo {
        Window::Now
    } else {
        Window::Late
    }
}

/// Iron Curtain on a 3x3 of tanks: all `full` (9) in place, or after
/// `timeout` (150) frames of gathering at least `least` (7).
pub fn gather_done(in_place: i32, full: i32, gathering_for: i32, timeout: i32, least: i32) -> bool {
    in_place >= full || (gathering_for >= timeout && in_place >= least)
}

/// The 3x3 block's cell offsets, the centre first.
pub const BLOCK: [(i64, i64); 9] = [(0, 0), (-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)];

pub fn in_block(dx: i64, dy: i64) -> bool {
    dx.abs() <= 1 && dy.abs() <= 1
}

/// The 3x3 block (centred on one of the points) holding the most value
/// of `points` (x, y, value): (index of the centre point, value, count).
pub fn best_block(points: &[(i64, i64, i64)]) -> Option<(usize, i64, i32)> {
    // Values summed per cell in a small hash grid, then each point's block
    // is nine lookups: linear, not quadratic (T3 smoke: the quadratic form
    // over 48 points took ~100,000 operations of the frame budget).
    const SLOTS: usize = 256;
    if points.is_empty() {
        return None;
    }
    let mut keys = [i64::MIN; SLOTS];
    let mut vals = [(0i64, 0i32); SLOTS];
    let key = |x: i64, y: i64| (x + 2) * 8192 + (y + 2);
    let slot = |keys: &[i64; SLOTS], k: i64| {
        let mut at = ((k as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as usize;
        while keys[at] != k && keys[at] != i64::MIN {
            at = (at + 1) % SLOTS;
        }
        at
    };
    for &(x, y, v) in points.iter().take(SLOTS / 2) {
        let k = key(x, y);
        let at = slot(&keys, k);
        keys[at] = k;
        vals[at].0 += v;
        vals[at].1 += 1;
    }
    let mut best: Option<(usize, i64, i32)> = None;
    for (i, &(x, y, _)) in points.iter().enumerate().take(SLOTS / 2) {
        let (mut v, mut n) = (0, 0);
        for &(ox, oy) in &BLOCK {
            let at = slot(&keys, key(x + ox, y + oy));
            if keys[at] != i64::MIN {
                v += vals[at].0;
                n += vals[at].1;
            }
        }
        if best.is_none_or(|b| v > b.1) {
            best = Some((i, v, n));
        }
    }
    best
}

/// Where the paratroopers go (DESIGN §6 row 28, user 12-19: the draft):
/// onto a raid on our base first, an open enemy target only when there is
/// clearly one, else our main force's rally point.
pub const DROP_HOME: u8 = 0;
pub const DROP_RAID: u8 = 1;
pub const DROP_ENEMY: u8 = 2;

pub fn paradrop_pick(raid_value: i64, enemy_value: i64, enemy_aa: i64, enemy_guard: i64) -> u8 {
    if raid_value >= 600 {
        DROP_RAID
    } else if enemy_value >= 1500 && enemy_aa == 0 && enemy_guard <= 400 {
        DROP_ENEMY
    } else {
        DROP_HOME
    }
}

/// The Chronosphere's pick: drown or kill enemy units (`sink`: their
/// value), or carry our main force (`carry`: its value in the block, the
/// value it crushes where it lands and the threat there). `None`: hold.
pub const CHRONO_SINK: u8 = 1;
pub const CHRONO_CARRY: u8 = 2;

pub fn chrono_pick(sink: i64, carry: i64, carry_units: i32, ready_for: i32) -> Option<u8> {
    let carry_ok = carry_units >= 4 && carry > 0;
    if sink >= 2500 && (!carry_ok || sink >= carry) {
        Some(CHRONO_SINK)
    } else if carry_ok {
        Some(CHRONO_CARRY)
    } else if ready_for >= HOLD_MOST && sink >= 1000 {
        Some(CHRONO_SINK)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_building_is_hit_once_per_foundation_cell() {
        let nuke = Blast { damage: 600, spread: 2560, at_max_pm: 20, hits: 1, scatter: 0, scatter_r: 0, verses: [100; ARMORS] };
        let mut fall = [0; FALL_N];
        fall_table(&nuke, &mut fall);
        assert_eq!(building_damage(&fall, 100, 0, 0, 1, 1), 600);
        assert_eq!(building_damage(&fall, 60, 0, 0, 1, 1), 360);
        let wf = building_damage(&fall, 100, 0, 0, 5, 3);
        assert!(wf > 12 * 500, "fifteen cells near the centre: {wf}");
        // Out of reach: nothing.
        assert_eq!(building_damage(&fall, 100, 20, 20, 2, 2), 0);
        // Reached only by its far corner: that one cell.
        assert_eq!(building_damage(&fall, 100, -11, 0, 2, 1), damage_at(&nuke, 2560, 0));
        assert_eq!(building_damage(&fall, 100, 0, -12, 1, 3), damage_at(&nuke, 2560, 0));
        assert_eq!(fall_at(&fall, 49, 100), damage_at(&nuke, 7 * 256, 0));
        assert_eq!(fall_at(&fall, 121, 100), 0);
    }

    #[test]
    fn parses_ini_numbers() {
        assert_eq!(parse_milli("10"), Some(10_000));
        assert_eq!(parse_milli(".02 ;used to be .8"), Some(20));
        assert_eq!(parse_milli("2.0"), Some(2000));
        assert_eq!(parse_milli("60%"), Some(600));
        assert_eq!(parse_milli("abc"), None);
        let v = parse_verses("100%,100%,100%,200%,100%,100%,60%,100%,8%,100%,100%");
        assert_eq!((v[3], v[6], v[8]), (200, 60, 8));
        assert_eq!(armor_index("Concrete"), 8);
        assert_eq!(armor_index("special_2"), 10);
    }

    fn nuke() -> Blast {
        Blast { damage: 600, spread: 10 * 256, at_max_pm: 20, hits: 1, verses: parse_verses("100%,100%,100%,200%,100%,100%,60%,100%,8%,100%,100%"), ..Default::default() }
    }

    #[test]
    fn nuke_damage_falls_off() {
        let b = nuke();
        assert_eq!(damage_at(&b, 0, 7), 600);
        assert_eq!(damage_at(&b, 5 * 256, 7), 600 * 510 / 1000);
        assert_eq!(damage_at(&b, 11 * 256, 7), 0);
        assert_eq!(damage_at(&b, 0, 8), 48, "concrete 8%");
    }

    #[test]
    fn kill_credit_counts_destroyed_whole() {
        assert_eq!(kill_credit(2000, 1000, 1200), 2000);
        assert_eq!(kill_credit(2000, 1000, 500), 200);
        assert_eq!(kill_credit(2000, 0, 500), 0);
    }

    #[test]
    fn weights_follow_mp_5_7() {
        assert_eq!(building_weight_pct(W_YARD, false), 200);
        assert_eq!(building_weight_pct(W_FACTORY, false), 150);
        assert_eq!(building_weight_pct(W_REFINERY, false), 130);
        assert_eq!(building_weight_pct(W_POWER, false), 120);
        assert_eq!(building_weight_pct(W_DEFENSE, false), 100);
        assert_eq!(building_weight_pct(W_DEFENSE, true), 200);
    }

    #[test]
    fn holds_under_4000_at_most_2700() {
        assert!(fire_or_hold(4000, MIN_SCORE, 0, HOLD_MOST));
        assert!(!fire_or_hold(3999, MIN_SCORE, 2699, HOLD_MOST));
        assert!(fire_or_hold(1, MIN_SCORE, 2700, HOLD_MOST));
        assert!(!fire_or_hold(0, MIN_SCORE, 9000, HOLD_MOST));
    }

    #[test]
    fn lands_90_to_180_before_the_force() {
        assert_eq!(landing_window(500, 200, 90, 180), Window::Early);
        assert_eq!(landing_window(380, 200, 90, 180), Window::Now);
        assert_eq!(landing_window(290, 200, 90, 180), Window::Now);
        assert_eq!(landing_window(289, 200, 90, 180), Window::Late);
    }

    #[test]
    fn curtain_nine_or_seven_after_timeout() {
        assert!(gather_done(9, 9, 0, 150, 7));
        assert!(!gather_done(8, 9, 149, 150, 7));
        assert!(gather_done(7, 9, 150, 150, 7));
        assert!(!gather_done(6, 9, 400, 150, 7));
    }

    #[test]
    fn best_block_finds_the_dense_3x3() {
        let pts = [(10, 10, 100), (11, 10, 100), (11, 11, 100), (20, 20, 250), (30, 30, 50)];
        let (i, v, n) = best_block(&pts).unwrap();
        assert_eq!((v, n), (300, 3));
        assert!(i <= 2);
        assert!(best_block(&[]).is_none());
    }

    #[test]
    fn paradrop_defaults_home() {
        assert_eq!(paradrop_pick(0, 0, 0, 0), DROP_HOME);
        assert_eq!(paradrop_pick(800, 5000, 0, 0), DROP_RAID);
        assert_eq!(paradrop_pick(0, 2000, 0, 0), DROP_ENEMY);
        assert_eq!(paradrop_pick(0, 2000, 1, 0), DROP_HOME, "anti-air near the target");
        assert_eq!(paradrop_pick(0, 2000, 0, 900), DROP_HOME, "guarded");
    }

    #[test]
    fn chrono_prefers_the_bigger_job() {
        assert_eq!(chrono_pick(3000, 0, 0, 0), Some(CHRONO_SINK));
        assert_eq!(chrono_pick(3000, 5000, 6, 0), Some(CHRONO_CARRY));
        assert_eq!(chrono_pick(1000, 0, 0, 0), None);
        assert_eq!(chrono_pick(1000, 0, 0, 2700), Some(CHRONO_SINK));
        assert_eq!(chrono_pick(0, 3000, 3, 0), None, "too few to carry");
    }
}
