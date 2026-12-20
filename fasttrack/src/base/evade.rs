//! ft/j-place (inbox 11, user 12-19 hard requirement; FASTTRACK J-10): the
//! bot packs a Construction Yard back into its MCV to dodge an attack it
//! would not survive, drives it clear, and deploys it again once the
//! threat has passed. "尤其是被飞机炸基地或者空艇来袭的时候，都可以通过收起
//! 基地车来躲避攻击" - and the only yard too.
//!
//! Threats (checked every tactics pass, 15 frames):
//! - aircraft (Harriers, Black Eagles, Kirovs) whose `Target` is the yard,
//!   a cell or one of our buildings by it, or (any flier within 16 cells)
//!   whose heading crosses it: their payload on the yard's armour, less
//!   what our anti-air by the yard shoots down before they release (a
//!   Kirov bombs until it dies);
//! - an enemy Nuke, Lightning Storm or Dominator launched at a cell whose
//!   blast reaches the yard (`superweapons::blast_at`).
//!
//! The yard packs (`UndeployBuilding`, engine #6663: a bot seat packs as a
//! player does when the match has MCV redeploy) when the expected damage
//! is at least `PACK_PCT` of its health. The MCV drives to the safest of
//! 16 cells around (away from the threat, under our anti-air, clear of
//! enemy ground forces, the yard's zone), waits until the threat has gone
//! for `CALM_FRAMES`, drives back and deploys where the yard stood. A
//! refused pack-up (no MCV redeploy) is not sent again.
//!
//! r2 (user 12-19, overrides the above where they differ): pack only when
//! the yard would be destroyed (expected damage >= health plus the repair
//! until then); otherwise repair it. Three branches by threat:
//! - jets (Harriers, Black Eagles, hornets): no pre-emptive pack; once a
//!   shot at the yard is fired (`Fire` event) and the wave would destroy
//!   it, pack at once and deploy the MCV again on the spot after the shots
//!   in the air have landed; repeat for the next shots (`fast`);
//! - Kirovs: pack before they are over the yard and keep running round
//!   them (`kirov_dest`: away, sideways, toward our anti-air, round our
//!   base, clear of enemy forces); deploy back at the old site when they
//!   are gone (shot down or after another target);
//! - superweapons: pack, drive clear, back to the site (as before).
//!
//! Production leaves an MCV held here alone (`holds`).

use vera20k_sdk::prelude::*;
use vera20k_sdk::{get, get_many};

use crate::base::threat::{Arms, arms};
use crate::exec::{COST_GET, COST_ORDER, COST_ROW_PROP, COST_STEP, Exec, charge};
use crate::logic::HIT_AIR;
use crate::perception::WorldView;
use crate::util::{F_MCV, F_YARD, Line, cell_at, cx, cy, dist, dist2, on_map_cell, type_info};

const S_IDLE: u8 = 0;
const S_PACK: u8 = 1;
const S_OUT: u8 = 2;
const S_BACK: u8 = 3;
/// J-11 r2 (user 12-19): packed to dodge shots already fired at the yard;
/// the MCV deploys again on the spot at once.
const S_SPOT: u8 = 4;
const STATE_NAMES: [&str; 5] = ["idle", "pack", "out", "back", "spot"];

/// A Kirov (slow airship, unlimited bombs): pack before it is over the
/// yard and keep driving round it (user 12-19).
const W_AIR: u8 = 1;
const W_SW: u8 = 2;
/// J-10: an economic move of the yard (`relocate`).
pub const W_MOVE: u8 = 3;
const W_SPOT: u8 = 4;
const WHY_NAMES: [&str; 5] = ["-", "kirov", "sw", "move", "spot"];

/// Pack when the expected damage reaches this share of the yard's health.
const PACK_PCT: i64 = 100;
const ALL: u8 = 0;
const KIROVS: u8 = 1;
const JETS: u8 = 2;
/// ... and the first threat is at most this many frames out (the pack-up
/// takes about 35 frames; J-11a: packing on first sight, 1300 frames
/// before the Kirov came, stopped the anti-air the base needed).
const PACK_LEAD: i32 = 150;
/// The threat has passed: expected damage on the site under this share of
/// the yard's full strength, this long.
const CALM_PCT: i64 = 40;
const CALM_FRAMES: i32 = 90;
/// No armed enemy flier within this many cells of the site.
const CALM_REACH: i64 = 12;
/// Out past `OUT_MOST`: settle where the MCV waits when no flier is within
/// this many cells (a Kirov needs ~1200 frames for 18 cells: time to build
/// anti-air).
const SETTLE_REACH: i64 = 18;
/// Volleys a bomber with unlimited ammo (the Kirov) is counted for when
/// nothing shoots it down.
const UNLIMITED_VOLLEYS: i64 = 30;
/// Our anti-air starts on an aircraft this many cells out.
const AA_REACH: i64 = 9;
/// Fliers looked at, nearest first, and how far.
const AIR_MOST: usize = 24;
const AIR_RANGE: i64 = 48;
/// The pack-up's MCV should show by then.
const PACK_WAIT: i32 = 150;
/// Out longer than this: deploy where it waits if that is calm.
const OUT_MOST: i32 = 1500;
/// After a redeploy, no new pack-up this long (unless a superweapon).
const COOLDOWN: i32 = 450;
const LOG_MOST: i32 = 80;

#[derive(Clone, Copy)]
struct Sw {
    id: i32,
    cell: i64,
    frame: i32,
}

#[derive(Clone, Copy)]
struct Ev {
    state: u8,
    why: u8,
    yard: i64,
    yard_ty: i64,
    /// Where the MCV redeploys (its cell), and where it waits.
    site: i64,
    dest: i64,
    pursuer: i64,
    heading: (i32, i32),
    mcv: i64,
    since: i32,
    calm_since: i32,
    next_act: i32,
    tries: i32,
    moves: i32,
    /// MCVs that stood when the pack-up went out (not ours to adopt).
    known: [i64; 4],
    /// J-10: since when the move gate has held (0: not now).
    move_since: i32,
    moves_done: i32,
    /// Flight cells the MCV stopped short of (unreachable), ring of 8.
    bad_dest: [i64; 8],
    bad_at: usize,
    sw: [Sw; 4],
    sw_at: usize,
    refused: i32,
    refused_until: i32,
    cooldown_until: i32,
    /// The seat's house (for the fire events).
    me: i64,
    /// J-11 r2: the latest enemy shot at one of our yards (frame, yard,
    /// shooter, projectile); 0 frame: none pending.
    inc_frame: i32,
    inc_yard: i64,
    inc_shooter: i64,
    inc_proj: i64,
    /// The spot cycle's yard health at the pack-up, the MCV's when it
    /// showed, the frame it showed.
    spot_hp: i32,
    spot_mcv_hp: i32,
    spot_mcv_frame: i32,
    /// Fires at our yards seen, spot cycles begun, yards back, cycles
    /// that failed (no MCV, deploy refused).
    fires: i32,
    spots: i32,
    spot_back: i32,
    spot_fail: i32,
    /// Shots judged survivable (no pack-up, repair only).
    spot_skip: i32,
    /// The last pass's forecast of the jets aimed at a yard (damage after
    /// our anti-air, `air_threat`): frame, yard, damage.
    jet_fc_frame: i32,
    jet_fc_yard: i64,
    jet_fc: i64,
    /// Damage of the shots at `inc_yard` in the current wave, and the last
    /// shot's frame.
    shot_sum: i64,
    shot_last: i32,
    /// User 12-19: a yard under fire is repaired (the yard we turned the
    /// repair on for, and when); count of repairs started.
    repair_h: i64,
    repair_frame: i32,
    repairs: i32,
    /// The jets' shots at our yards lately (projectiles, ring of 16): the
    /// spot MCV deploys once they have landed.
    projs: [i64; 16],
    proj_at: usize,
    /// J-08: a jet's shot at one of our MCVs (handle, shooter, frame) and
    /// the stats: sidesteps, drone deploys.
    mshot: (i64, i64, i32),
    sidesteps: i32,
    drone_deploys: i32,
    drone_last: i32,
    /// ft/cap2 item 2: the last late DeployMcv refusal (MCV, reason,
    /// frame), deploys refused, and the drone-chased MCV's moves away.
    dep_refused: (i64, i64, i32),
    dep_refusals: i32,
    drone_flees: i32,
    // Stats.
    checks: i32,
    packs: i32,
    adopted: i32,
    redeploys: i32,
    lost: i32,
    released: i32,
    worst_pct: i64,
    logs: i32,
}

const SW_EMPTY: Sw = Sw { id: -1, cell: 0, frame: 0 };
const EV_EMPTY: Ev = Ev {
    state: S_IDLE,
    why: 0,
    yard: 0,
    yard_ty: 0,
    site: 0,
    dest: 0,
    pursuer: 0,
    heading: (0, 0),
    mcv: 0,
    since: 0,
    calm_since: 0,
    next_act: 0,
    tries: 0,
    moves: 0,
    known: [0; 4],
    move_since: 0,
    moves_done: 0,
    bad_dest: [0; 8],
    bad_at: 0,
    sw: [SW_EMPTY; 4],
    sw_at: 0,
    refused: 0,
    refused_until: 0,
    cooldown_until: 0,
    me: 0,
    inc_frame: 0,
    inc_yard: 0,
    inc_shooter: 0,
    inc_proj: 0,
    spot_hp: 0,
    spot_mcv_hp: 0,
    spot_mcv_frame: 0,
    fires: 0,
    spots: 0,
    spot_back: 0,
    spot_fail: 0,
    spot_skip: 0,
    jet_fc_frame: 0,
    jet_fc_yard: 0,
    jet_fc: 0,
    shot_sum: 0,
    shot_last: 0,
    repair_h: 0,
    repair_frame: 0,
    repairs: 0,
    projs: [0; 16],
    proj_at: 0,
    mshot: (0, 0, 0),
    sidesteps: 0,
    drone_deploys: 0,
    drone_last: -1000,
    dep_refused: (0, 0, -1000),
    dep_refusals: 0,
    drone_flees: 0,
    checks: 0,
    packs: 0,
    adopted: 0,
    redeploys: 0,
    lost: 0,
    released: 0,
    worst_pct: 0,
    logs: 0,
};

const SEATS: usize = 8;
static mut EV: [Ev; SEATS] = [EV_EMPTY; SEATS];

fn ev(s: usize) -> &'static mut Ev {
    // SAFETY: single-threaded module; one call at a time.
    unsafe { &mut (*(&raw mut EV))[s.min(SEATS - 1)] }
}

/// ft/cap2 item 3: the yard seat `s` repairs under fire (0: none).
pub fn repairing_yard(s: usize) -> i64 {
    ev(s).repair_h
}

/// Whether the MCV `handle` is held here (production leaves it alone).
pub fn holds(handle: i64) -> bool {
    // SAFETY: single-threaded read.
    let all = unsafe { &*(&raw const EV) };
    all.iter().any(|e| (e.state == S_OUT || e.state == S_BACK || e.state == S_SPOT) && e.mcv == handle)
}

/// Whether seat `s` has a yard packed or packing (production: no yard
/// lost, nothing to rebuild).
#[allow(dead_code)]
pub fn busy(s: usize) -> bool {
    ev(s).state != S_IDLE
}

/// An enemy superweapon launch (`superweapons::on_launch`).
pub fn sw_launch(s: usize, id: i32, cell: i64, frame: i32) {
    let e = ev(s);
    e.sw[e.sw_at % 4] = Sw { id, cell, frame };
    e.sw_at += 1;
}

// ------------------------------------------------------------- Spot (J-11 r2)
//
// User 12-19: "飞机收基地是因为投弹的时候收基地能躲避子弹（确认对方子弹炸基地
// 的时候再收）。经典操作是收起立刻原地部署，如果还有子弹的话就重复这个操作";
// "飞机炸基地如果炸不掉，一般也不收起，只有在会被炸掉的时候再收起".
// A jet's shot (`Fire` of its type, target one of our yards) packs the yard
// at once when the wave would destroy it (the shots fired plus what the
// jets aimed at it still carry, after our anti-air and the repair); the MCV
// deploys on the spot as soon as it shows; a later shot at the new yard
// repeats it. Survivable: repair only. Frame by frame (`fast`), not on the
// 15-frame tactics pass: a missile is in the air for about 10-30 frames.

pub const KEY_AIRFIRE: i32 = 91;
/// Jets whose shots are dodged (missiles and bombs with ammo).
const JET_TYPES: [&str; 4] = ["ORCA", "BEAG", "HORNET", "ASW"];
/// A shot older than this no longer packs the yard.
const SHOT_FRESH: i32 = 20;
/// Shots closer than this belong to one wave.
const WAVE_GAP: i32 = 60;
/// Frames between deploy orders of a spot MCV, and the most orders.
const SPOT_RETRY: i32 = 30;
const SPOT_TRIES: i32 = 4;

/// Scenario start: a `Fire` trigger on every jet type.
pub fn install() {
    for name in JET_TYPES {
        if let Ok(t) = TypeRef::techno_type(name) {
            let _ = Trigger::on(Event::FIRE).bind(t).enqueue(KEY_AIRFIRE).done();
        }
    }
}

/// Repair per 1000 frames of a building (`RepairStep=` every
/// `RepairRate=` minutes, 900 frames a minute).
fn repair_k() -> i64 {
    // SAFETY: single-threaded module.
    let memo = unsafe { &mut *(&raw mut REPAIR_K) };
    if *memo == 0 {
        let mut b = [0u8; 32];
        charge(COST_GET * 2);
        let step = Rules::get("General", "RepairStep", &mut b).ok().and_then(|t| t.trim().parse::<i64>().ok()).unwrap_or(8);
        let rate = Rules::get("General", "RepairRate", &mut b).ok().and_then(|t| t.trim().parse::<f64>().ok()).unwrap_or(0.016);
        let frames = (rate * 900.0).max(1.0) as i64;
        *memo = (step * 1000 / frames).max(1);
    }
    *memo
}
static mut REPAIR_K: i64 = 0;

/// Whether `dmg` destroys a building of `hp` hit points within `frames`
/// (what the repair restores meanwhile counted, when we can pay).
fn destroys(dmg: i64, hp: i64, frames: i64, me: i64) -> bool {
    let pay = get(House(me), Prop::Money).unwrap_or(0) > 50;
    let heal = if pay { repair_k() * frames.max(0) / 1000 } else { 0 };
    dmg > 0 && dmg >= hp + heal
}

/// Turns the repair on for yard `h` (hurt, under fire), once per yard
/// until it is whole again.
fn ensure_repair(e: &mut Ev, s: usize, me: House, h: i64, frame: i32) -> bool {
    let pct = hp_pct(h);
    if e.repair_h == h {
        if pct >= 100 {
            e.repair_h = 0;
        }
        return true;
    }
    if pct >= 100 || pct <= 0 {
        return true;
    }
    charge(COST_ORDER);
    crate::exec::meter().orders += 1;
    let ok = crate::commit::send(me, &Order::toggle_repair(&[Techno(h)])).is_ok();
    if !crate::commit::accepted(&mut e.repair_h, h, ok) { return false; }
    e.repair_frame = frame;
    e.repairs += 1;
    if e.logs < LOG_MOST * 2 {
        e.logs += 1;
        Line::new().text("SC evade repair f=").num(i64::from(frame)).kv("seat", s as i64).kv("yard", h).kv("hp", i64::from(pct)).log();
    }
    true
}

/// `Fire` of a jet: a shot at one of a seat's yards (the target object, or
/// a cell under it) arms that seat's spot check.
pub fn on_air_fire(r: &EventRecord) {
    charge(COST_GET * 4);
    let shooter_owner = get(Techno(r.subject), Prop::Owner).unwrap_or(0);
    let shooter_ty = get(Techno(r.subject), Prop::Type).unwrap_or(0);
    let (t_owner, t_ty) = if r.other != 0 {
        (get(Techno(r.other), Prop::Owner).unwrap_or(0), get(Techno(r.other), Prop::Type).unwrap_or(0))
    } else {
        (0, 0)
    };
    for s in 0..SEATS {
        let e = ev(s);
        if e.me == 0 || shooter_owner == e.me {
            continue;
        }
        let mut yard = 0;
        let mut yty = 0;
        if t_owner == e.me && type_info(t_ty).has(F_MCV) && r.other != e.mcv {
            // J-08: a shot at an MCV on the move: sidestep (`fast`).
            e.mshot = (r.other, r.subject, r.frame.max(1));
            continue;
        }
        if t_owner == e.me && type_info(t_ty).has(F_YARD) {
            yard = r.other;
            yty = t_ty;
        } else if r.other == 0 && on_map_cell(r.cell) {
            // A cell shot: the yard whose foundation holds it.
            charge(crate::exec::COST_FIND_PAGE);
            let mut first = [0i64; 1];
            let one = Find::objects().within(Cell(cell_at(cx(r.cell) - 3, cy(r.cell) - 3)), 4, 4).owned_by(House(e.me)).page(&mut first, 0).map_or(0, |_| first[0]);
            let h = one;
            if h != NO_HANDLE && h != 0 {
                let ty = get(Techno(h), Prop::Type).unwrap_or(0);
                if type_info(ty).has(F_YARD) {
                    yard = h;
                    yty = ty;
                }
            }
        }
        if yard == 0 {
            continue;
        }
        let (armor, _) = crate::base::threat::body(yty);
        let shot = arms(shooter_ty).volley(armor);
        if yard != e.inc_yard || r.frame - e.shot_last > WAVE_GAP {
            e.shot_sum = 0;
        }
        e.shot_sum += shot;
        e.shot_last = r.frame;
        if r.projectile != 0 {
            e.projs[e.proj_at % 16] = r.projectile;
            e.proj_at += 1;
        }
        e.fires += 1;
        e.inc_frame = r.frame.max(1);
        e.inc_yard = yard;
        e.inc_shooter = r.subject;
        e.inc_proj = r.projectile;
        if e.logs < LOG_MOST * 2 {
            e.logs += 1;
            let (px, py, pz) = proj_xyz(r.projectile);
            Line::new()
                .text("SC evade fire f=")
                .num(i64::from(r.frame))
                .kv("seat", s as i64)
                .kv("yard", yard)
                .kv("shooter", r.subject)
                .kv("shot", shot)
                .kv("wave", e.shot_sum)
                .kv("proj", r.projectile)
                .kv("px", px / 256)
                .kv("py", py / 256)
                .kv("pz", pz)
                .text(" state=")
                .text(STATE_NAMES[usize::from(e.state.min(4))])
                .log();
        }
    }
}

/// A projectile's position (leptons), zeros when gone.
fn proj_xyz(p: i64) -> (i64, i64, i64) {
    if p == 0 {
        return (0, 0, 0);
    }
    charge(COST_GET * 3);
    let pr = Projectile(p);
    (get(pr, Prop::X).unwrap_or(0), get(pr, Prop::Y).unwrap_or(0), get(pr, Prop::Z).unwrap_or(0))
}

/// Our first object of type `ty` within `r` cells of `cell` that is not
/// in `but`, or 0.
fn own_near(me: i64, ty: i64, cell: i64, r: i64, but: &[i64]) -> i64 {
    let mut find = Find::objects().near(Cell(cell), (r * 256) as i32).owned_by(House(me)).of_type(TypeRef(ty));
    let mut out = [0i64; 8];
    charge(crate::exec::COST_FIND_PAGE);
    let Ok((n, _)) = find.page(&mut out, 0) else { return 0 };
    out[..n].iter().copied().find(|h| !but.contains(h)).unwrap_or(0)
}

fn hp_pct(h: i64) -> i32 {
    charge(COST_GET);
    get(Techno(h), Prop::HealthPercent).unwrap_or(0) as i32
}

/// Every frame: the spot cycle (pack on a fresh shot that would help
/// destroy the yard, deploy the MCV the moment it shows, until the yard
/// stands again).
pub fn fast(s: usize, me: House, frame: i32) {
    let e = ev(s);
    e.me = me.0;
    mcv_micro(e, s, me, frame);
    if e.state == S_IDLE {
        if e.inc_frame == 0 || frame - e.inc_frame > SHOT_FRESH || (e.refused_until != 0 && frame < e.refused_until) {
            return;
        }
        let yard = e.inc_yard;
        charge(COST_GET);
        if get(Techno(yard), Prop::Mission).unwrap_or(0) == Mission::Construction as i64 && frame - e.inc_frame < 45 {
            // Still unfolding (a pack-up now is refused): when it is done.
            return;
        }
        charge(COST_GET * 3);
        let (Ok(cell), Ok(ty), Ok(hp)) = (get(Techno(yard), Prop::Cell), get(Techno(yard), Prop::Type), get(Techno(yard), Prop::Health)) else { return };
        if get(Techno(yard), Prop::Owner).unwrap_or(0) != me.0 || hp <= 0 {
            return;
        }
        // The wave: the shots fired, or the last pass's forecast of what
        // the jets aimed at it carry (it counted these shots' jets while
        // they still had them), whichever is more.
        let fc = if e.jet_fc_yard == yard && frame - e.jet_fc_frame <= 30 { e.jet_fc } else { 0 };
        let wave = e.shot_sum.max(fc);
        if !destroys(wave, hp, 30, me.0) {
            if !ensure_repair(e, s, me, yard, frame) { return; }
            e.inc_frame = 0;
            e.spot_skip += 1;
            if e.logs < LOG_MOST * 2 {
                e.logs += 1;
                Line::new().text("SC evade spot_skip f=").num(i64::from(frame)).kv("seat", s as i64).kv("yard", yard).kv("hp", hp).kv("shots", e.shot_sum).kv("fc", fc).log();
            }
            return;
        }
        let (mty, _) = mcv_of(ty);
        let site = cell_at(cx(cell) + 1, cy(cell) + 1);
        let known = own_near(me.0, mty, site, 4, &[]);
        charge(COST_ORDER);
        crate::exec::meter().orders += 1;
        let one = [Techno(yard)];
        let ok = crate::commit::send(me, &Order::new(Command::UndeployBuilding, 0, 0, &one)).is_ok();
        if !crate::commit::accepted(&mut e.inc_frame, 0, ok) { return; }
        e.state = S_SPOT;
        e.why = W_SPOT;
        e.yard = yard;
        e.yard_ty = ty;
        e.site = site;
        e.since = frame;
        e.mcv = 0;
        e.tries = 0;
        e.known = [known, 0, 0, 0];
        e.spot_hp = hp_pct(yard);
        e.spot_mcv_hp = 0;
        e.spot_mcv_frame = 0;
        e.spots += 1;
        e.packs += 1;
        // The shots so far are dodged; the next count anew.
        let shots = e.shot_sum;
        e.shot_sum = 0;
        Line::new().text("SC evade spot_why f=").num(i64::from(frame)).kv("seat", s as i64).kv("hp", hp).kv("shots", shots).kv("fc", fc).log();
        spot_log(e, s, "spot_pack", frame);
        return;
    }
    if e.state != S_SPOT {
        return;
    }
    let (mty, _) = mcv_of(e.yard_ty);
    if e.mcv == 0 {
        let m = own_near(me.0, mty, e.site, 3, &e.known);
        if m != 0 {
            e.mcv = m;
            e.spot_mcv_frame = frame;
            e.spot_mcv_hp = hp_pct(m);
            e.tries = 0;
            spot_log(e, s, "spot_mcv", frame);
        }
        if e.mcv == 0 && frame - e.since > PACK_WAIT {
            charge(COST_GET);
            let standing = get(Techno(e.yard), Prop::Health).is_ok_and(|h| h > 0);
            if standing {
                e.refused += 1;
                e.refused_until = if e.refused >= 2 { i32::MAX } else { frame + 3000 };
            } else {
                e.lost += 1;
            }
            e.spot_fail += 1;
            spot_log(e, s, if standing { "spot_nopack" } else { "spot_yard_lost" }, frame);
            e.state = S_IDLE;
        }
        if e.mcv == 0 {
            return;
        }
    }
    if e.tries == 0 {
        // J-11e r2: a yard deployed in 3 frames took the missiles still in
        // the air (1000 -> dead in 29 frames): deploy once the shots have
        // landed (or 90 frames on).
        let flying = e.projs.iter().filter(|&&p| p != 0 && { charge(COST_GET); get(Projectile(p), Prop::X).is_ok() }).count();
        if flying > 0 && frame - e.spot_mcv_frame < 90 {
            return;
        }
        e.projs = [0; 16];
        charge(COST_ORDER);
        crate::exec::meter().orders += 1;
        let _ = crate::commit::send(me, &Order::deploy_mcv(&[Techno(e.mcv)]));
        e.tries = 1;
        e.next_act = frame + SPOT_RETRY;
        spot_log(e, s, "spot_deploy", frame);
        return;
    }
    let y = own_near(me.0, e.yard_ty, e.site, 3, &[e.yard]);
    if y != 0 {
        e.spot_back += 1;
        e.redeploys += 1;
        let old = e.yard;
        e.yard = y;
        e.state = S_IDLE;
        spot_log(e, s, "spot_back", frame);
        e.mcv = 0;
        e.why = 0;
        // The same wave goes on at the new yard (J-11e: the forecast was
        // the old yard's, the next shots read survivable).
        if e.inc_yard == old {
            e.inc_yard = y;
        }
        if e.jet_fc_yard == old {
            e.jet_fc_yard = y;
            e.jet_fc_frame = frame;
        }
        return;
    }
    charge(COST_GET);
    let mcv_alive = get(Techno(e.mcv), Prop::Health).is_ok_and(|h| h > 0);
    if !mcv_alive {
        // Deploying (the MCV is gone before the yard shows) or killed.
        if frame - e.next_act > 90 {
            e.spot_fail += 1;
            e.lost += 1;
            spot_log(e, s, "spot_mcv_lost", frame);
            e.state = S_IDLE;
            e.mcv = 0;
        }
        return;
    }
    if frame < e.next_act {
        return;
    }
    charge(COST_GET);
    if get(Techno(e.mcv), Prop::Mission).unwrap_or(0) == Mission::Unload as i64 {
        // Deploying (J-11b r2: an order again while it unfolds).
        e.next_act = frame + SPOT_RETRY;
        return;
    }
    if e.tries >= SPOT_TRIES {
        // Refused on the spot (units on the foundation): production finds
        // a site.
        e.spot_fail += 1;
        e.released += 1;
        spot_log(e, s, "spot_stuck", frame);
        e.state = S_IDLE;
        e.mcv = 0;
        e.cooldown_until = frame + COOLDOWN;
        return;
    }
    charge(COST_ORDER);
    crate::exec::meter().orders += 1;
    let _ = crate::commit::send(me, &Order::deploy_mcv(&[Techno(e.mcv)]));
    e.tries += 1;
    e.next_act = frame + SPOT_RETRY;
    spot_log(e, s, "spot_redeploy", frame);
}

// ------------------------------------------------------------- J-08
//
// DESIGN §6-82 (a): an MCV under an air strike sidesteps (the bombs fall
// where it was); one a Terror Drone leaps at deploys in that moment (the
// drone lands on a building and dies).

const MCV_NAMES: [&str; 3] = ["SMCV", "AMCV", "PCV"];

fn mcv_types() -> [i64; 3] {
    // SAFETY: single-threaded module.
    let memo = unsafe { &mut *(&raw mut MCV_TYS) };
    if memo[0] == 0 {
        for (i, n) in MCV_NAMES.iter().enumerate() {
            memo[i] = TypeRef::techno_type(n).map_or(-1, |t| t.0);
        }
    }
    *memo
}
static mut MCV_TYS: [i64; 3] = [0; 3];

fn drone_type() -> i64 {
    // SAFETY: single-threaded module.
    let memo = unsafe { &mut *(&raw mut DRONE_TY) };
    if *memo == 0 {
        *memo = TypeRef::techno_type("DRON").map_or(-1, |t| t.0);
    }
    *memo
}
static mut DRONE_TY: i64 = 0;

fn mcv_micro(e: &mut Ev, s: usize, me: House, frame: i32) {
    // A shot at an MCV: a step of 3 cells across the shot's line.
    if e.mshot.2 != 0 {
        let (m, shooter, f) = e.mshot;
        e.mshot = (0, 0, 0);
        if frame - f <= 10 {
            charge(COST_GET * 3);
            if let (Ok(mc), Ok(sc)) = (get(Techno(m), Prop::Cell), get(Techno(shooter), Prop::Cell)) {
                let (dx, dy) = (cx(mc) - cx(sc), cy(mc) - cy(sc));
                let d = (dx * dx + dy * dy).isqrt().max(1);
                // Perpendicular, alternating sides.
                let side = if e.sidesteps % 2 == 0 { 1 } else { -1 };
                let to = cell_at(cx(mc) - dy * 3 * side / d, cy(mc) + dx * 3 * side / d);
                charge(COST_ORDER);
                crate::exec::meter().orders += 1;
                let _ = crate::commit::send(me, &Order::new(Command::Move, to, 0, &[Techno(m)]));
                e.sidesteps += 1;
                if e.logs < LOG_MOST * 2 {
                    e.logs += 1;
                    Line::new().text("SC evade sidestep f=").num(i64::from(frame)).kv("seat", s as i64).kv("mcv", m).text(" from ").cell(mc).text(" to ").cell(to).kv("hp", i64::from(hp_pct(m))).log();
                }
            }
        }
    }
    // Terror Drones by an MCV, every 3 frames.
    if frame % 3 != 0 || drone_type() <= 0 || frame - e.drone_last < 30 {
        return;
    }
    for mty in mcv_types() {
        if mty <= 0 {
            continue;
        }
        let mut out = [0i64; 4];
        let mut find = Find::objects().owned_by(me).of_type(TypeRef(mty));
        charge(crate::exec::COST_FIND_PAGE);
        let Ok((n, _)) = find.page(&mut out, 0) else { continue };
        for &m in &out[..n] {
            if m == e.mcv && e.state == S_SPOT {
                continue;
            }
            charge(COST_GET);
            let Ok(mc) = get(Techno(m), Prop::Cell) else { continue };
            let mut dr = [0i64; 4];
            // ft/cap2: the 6 cells the rule below means (the search was 3:
            // the first order went out at 3 cells and the drone stood in
            // the foundation before the MCV had turned).
            let scoped = || Find::objects().near(Cell(mc), 6 * 256).of_type(TypeRef(drone_type()));
            charge(crate::exec::COST_FIND_PAGE);
            let Some(nd) = crate::util::nearby(scoped, &mut dr) else { continue };
            for &d in &dr[..nd] {
                charge(COST_GET * 2);
                if get(Techno(d), Prop::Owner).unwrap_or(0) == me.0 || get(Techno(d), Prop::Target).unwrap_or(0) != m {
                    continue;
                }
                // Coming at it (aimed at it, within 6 cells): deploy now, so
                // the yard stands when it leaps. Beside it the drone stands
                // in the foundation and the deploy fails (J-08 smoke: four
                // orders at 2 cells, none taken); its leap reads no height
                // here (Z 0 throughout).
                let dc = get(Techno(d), Prop::Cell).unwrap_or(0);
                charge(COST_GET * 2);
                let z = get(Techno(d), Prop::Z).unwrap_or(0) - get(Cell(dc), Prop::Height).unwrap_or(0) * 104;
                if dist2(dc, mc) > 6 * 6 {
                    continue;
                }
                // ft/cap2 item 2: the engine refused this MCV's deploy just
                // now (the drone in the foundation, or already inside it):
                // drive away from the drone instead, toward home.
                if e.dep_refused.0 == m && frame - e.dep_refused.2 <= 60 {
                    let to = away_from(mc, dc, 5);
                    charge(COST_ORDER);
                    crate::exec::meter().orders += 1;
                    let _ = crate::commit::send(me, &Order::new(Command::Move, to, 0, &[Techno(m)]));
                    e.drone_flees += 1;
                    e.drone_last = frame;
                    Line::new().text("SC evade drone_flee f=").num(i64::from(frame)).kv("seat", s as i64).kv("mcv", m).kv("drone", d).kv("reason", e.dep_refused.1).text(" from ").cell(mc).text(" to ").cell(to).log();
                    return;
                }
                charge(COST_ORDER);
                crate::exec::meter().orders += 1;
                let _ = crate::commit::send(me, &Order::deploy_mcv(&[Techno(m)]));
                let _ = z;
                e.drone_deploys += 1;
                e.drone_last = frame;
                Line::new().text("SC evade drone_deploy f=").num(i64::from(frame)).kv("seat", s as i64).kv("mcv", m).kv("drone", d).text(" at ").cell(mc).kv("d2", dist2(dc, mc)).kv("z", z).log();
                return;
            }
        }
    }
}

fn spot_log(e: &mut Ev, s: usize, what: &str, frame: i32) {
    if e.logs >= LOG_MOST * 2 {
        return;
    }
    e.logs += 1;
    let hp = if e.mcv != 0 && e.state == S_SPOT { hp_pct(e.mcv) } else if e.yard != 0 { hp_pct(e.yard) } else { 0 };
    Line::new()
        .text("SC evade ")
        .text(what)
        .text(" f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("since", i64::from(frame - e.since))
        .kv("yard", e.yard)
        .kv("mcv", e.mcv)
        .kv("x", cx(e.site))
        .kv("y", cy(e.site))
        .kv("hp_pack", i64::from(e.spot_hp))
        .kv("hp_mcv", i64::from(e.spot_mcv_hp))
        .kv("hp_now", i64::from(hp))
        .kv("mcv_at", i64::from(if e.spot_mcv_frame != 0 { e.spot_mcv_frame - e.since } else { -1 }))
        .kv("tries", i64::from(e.tries))
        .kv("fires", i64::from(e.fires))
        .log();
}

/// `OrderRefused` of seat `s`: a refused pack-up is not sent again (twice:
/// never; the match has no MCV redeploy).
/// The cell `cells` away from `threat`, beyond `from`.
fn away_from(from: i64, threat: i64, cells: i64) -> i64 {
    let (dx, dy) = (cx(from) - cx(threat), cy(from) - cy(threat));
    let (dx, dy) = if dx == 0 && dy == 0 { (0, 1) } else { (dx, dy) };
    let n = (dx * dx + dy * dy).isqrt().max(1);
    cell_at(cx(from) + dx * cells / n, cy(from) + dy * cells / n)
}

/// ft/cap2 item 2: a DeployMcv the engine took and then refused (late
/// `OrderRefused`, reason 7 blocked foundation, 0 may not deploy now).
pub fn on_deploy_refused(s: usize, mcv: i64, reason: i64, frame: i32) {
    let e = ev(s);
    e.dep_refused = (mcv, reason, frame);
    e.dep_refusals += 1;
    // The drone check reacts at once, not 30 frames after its last order.
    e.drone_last = e.drone_last.min(frame - 30);
    if e.logs < LOG_MOST * 2 {
        e.logs += 1;
        Line::new().text("SC evade deploy_refused f=").num(i64::from(frame)).kv("seat", s as i64).kv("mcv", mcv).kv("reason", reason).kv("spot", i64::from(e.state == S_SPOT && e.mcv == mcv)).log();
    }
}

pub fn on_refused(s: usize, command: i64, reason: i64, frame: i32) {
    if command != Command::UndeployBuilding as i64 {
        return;
    }
    let e = ev(s);
    e.refused += 1;
    e.refused_until = if e.refused >= 2 { i32::MAX } else { frame + 3000 };
    if e.state == S_PACK {
        e.state = S_IDLE;
    }
    Line::new()
        .text("SC evade refused f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .kv("reason", reason)
        .kv("n", i64::from(e.refused))
        .kv("until", i64::from(e.refused_until))
        .log();
}

// ------------------------------------------------------------- Threat

#[derive(Clone, Copy, Default)]
struct Inc {
    /// Expected damage on the yard (its armour).
    dmg: i64,
    eta: i32,
    n: i32,
    /// Sum of the threats' cells (the approach), and their count.
    sx: i64,
    sy: i64,
    /// Fliers aimed at the MCV `mcv`.
    on_mcv: i32,
    kirov: i32,
}

/// The fliers near `cell` (fresh cells and targets), nearest first.
struct Fliers {
    n: usize,
    h: [i64; AIR_MOST],
    ty: [i64; AIR_MOST],
    hp: [i32; AIR_MOST],
    vx: [i32; AIR_MOST],
    vy: [i32; AIR_MOST],
    /// A flying vehicle (the Kirov's jumpjet hover), not an aircraft.
    jj: [bool; AIR_MOST],
    cell: [i64; AIR_MOST],
    target: [i64; AIR_MOST],
}

fn fliers(world: &WorldView, cell: i64) -> Fliers {
    let mut f = Fliers { n: 0, h: [0; AIR_MOST], ty: [0; AIR_MOST], hp: [0; AIR_MOST], vx: [0; AIR_MOST], vy: [0; AIR_MOST], jj: [false; AIR_MOST], cell: [0; AIR_MOST], target: [0; AIR_MOST] };
    const { assert!(crate::perception::MAX_EN <= u16::MAX as usize && AIR_RANGE * AIR_RANGE <= u16::MAX as i64) };
    let enemies = world.enemy_units();
    let nearby = enemies.iter().enumerate().filter_map(|(i, u)| {
        if !u.air || !u.armed || u.hp <= 0 {
            return None;
        }
        let d2 = dist2(u.cell, cell);
        (d2 <= AIR_RANGE * AIR_RANGE).then_some((i, d2))
    });
    f.n = super::coverage::nearest::<AIR_MOST>(nearby, |at, i| {
        let u = &enemies[i];
        f.h[at] = u.handle;
        f.ty[at] = u.ty;
        f.hp[at] = u.hp;
        f.vx[at] = u.vx;
        f.vy[at] = u.vy;
        f.jj[at] = i64::from(u.category) != Category::Aircraft as i64;
    });
    charge(COST_STEP * world.en_len as i64);
    if f.n == 0 {
        return f;
    }
    // Fresh cells and targets (perception is up to 30 frames old).
    // A jet that has fired its ammo flies home still aiming at the target
    // (J-11b: a pack-up after the strike): no threat.
    let mut out = [0i64; AIR_MOST * 3];
    charge(COST_GET + COST_ROW_PROP * 3 * f.n as i64);
    let _ = get_many(&f.h[..f.n], &[Prop::Cell.0, Prop::Target.0, Prop::Ammo.0], &mut out[..f.n * 3]);
    for i in 0..f.n {
        let c = out[i * 3];
        let spent = out[i * 3 + 2] == 0 && arms(f.ty[i]).ammo > 0;
        f.cell[i] = if on_map_cell(c) && !spent { c } else { 0 };
        f.target[i] = out[i * 3 + 1];
    }
    f
}

fn is_cell_ref(r: i64) -> bool {
    (r >> 48) == 2
}

/// Where flier `i` is aimed: a cell (0: no target). An object target that
/// is one of our buildings or units reads its cell.
fn aim_cell(world: &WorldView, f: &Fliers, i: usize) -> i64 {
    let t = f.target[i];
    if t == 0 {
        return 0;
    }
    if is_cell_ref(t) {
        return t;
    }
    if let Some(b) = world.own_bld[..world.own_bld_len].iter().find(|b| b.handle == t) {
        return b.cell;
    }
    if let Some(u) = world.own_units().iter().find(|u| u.handle == t) {
        return u.cell;
    }
    0
}

/// Cells per 1000 frames of flier `i`.
fn speed_k(_world: &WorldView, f: &Fliers, i: usize, a: &Arms) -> i64 {
    let (vx, vy) = (i64::from(f.vx[i]), i64::from(f.vy[i]));
    let seen = (vx * vx + vy * vy).isqrt() * 10;
    // Unseen yet: aircraft by the ground model; a hovering Kirov makes
    // about 3 cells per 1000 frames a point of `Speed=` (J-11a: 20 cells
    // in 1300 frames at Speed=5).
    // Aircraft about 7 (J-11b: Harriers, Speed=14, 1 cell in 10 frames).
    let per = if f.jj[i] { 3 } else { 7 };
    if seen > 0 { seen } else { (i64::from(a.speed) * per).max(10) }
}

/// Our anti-air on fliers of `armor` within `AA_REACH` of `cell`, damage per
/// 1000 frames.
fn aa_near(world: &WorldView, cell: i64, armor: u8) -> i64 {
    let r2 = (AA_REACH + 1) * (AA_REACH + 1);
    let mut rate = 0;
    for u in world.own_units() {
        if u.carried || dist2(u.cell, cell) > r2 || u.hits & HIT_AIR == 0 {
            continue;
        }
        rate += arms(u.ty).aa_rate(armor) * i64::from(u.hp) / 100;
    }
    for b in &world.own_bld[..world.own_bld_len] {
        if !b.defense || dist2(b.cell, cell) > r2 {
            continue;
        }
        rate += arms(b.ty).aa_rate(armor) * i64::from(b.hp) / 100;
    }
    charge(COST_STEP * 3 * (world.own_len + world.own_bld_len) as i64);
    rate
}

/// The fliers aimed at `cell` (a yard of armour `armor`, or its site) and
/// what they would do to it; `mcv`: also count those aimed at that MCV.
/// `outrun`: cells per 1000 frames of an MCV driving off; fliers slower
/// than it do it no harm (0: a standing yard).
/// `only`: `ALL`, `KIROVS` (unlimited bombs) or `JETS` (J-11 r2: jets are
/// dodged shot by shot, `fast`).
fn air_threat(world: &WorldView, f: &Fliers, cell: i64, armor: u8, mcv: i64, outrun: i64, only: u8) -> Inc {
    let mut inc = Inc { eta: i32::MAX, ..Inc::default() };
    let mut aimed = [false; AIR_MOST];
    for i in 0..f.n {
        let at = if f.cell[i] != 0 { f.cell[i] } else { continue };
        let jet = arms(f.ty[i]).ammo > 0;
        if (only == KIROVS && jet) || (only == JETS && !jet) {
            continue;
        }
        let aim = aim_cell(world, f, i);
        if mcv != 0 && f.target[i] == mcv {
            inc.on_mcv += 1;
        }
        let mut hit = aim != 0 && dist2(aim, cell) <= 3 * 3;
        if !hit && aim == 0 {
            // No target read: heading toward the cell, within 16 cells.
            let (vx, vy) = (i64::from(f.vx[i]), i64::from(f.vy[i]));
            let (dx, dy) = (cx(cell) - cx(at), cy(cell) - cy(at));
            let d = (dx * dx + dy * dy).isqrt();
            let v = (vx * vx + vy * vy).isqrt();
            if d <= 16 && v > 0 && dx * vx + dy * vy > 0 {
                // Distance of the cell from the flight line.
                let cross = (dx * vy - dy * vx).abs() / v;
                hit = cross <= 3;
            }
        }
        aimed[i] = hit;
    }
    let n = aimed[..f.n].iter().filter(|&&a| a).count() as i64;
    if n == 0 {
        return inc;
    }
    let mut aa_cache = [(255u8, 0i64); 4];
    for i in 0..f.n {
        if !aimed[i] {
            continue;
        }
        let a = arms(f.ty[i]);
        let d = dist(f.cell[i], cell);
        let v = speed_k(world, f, i, &a);
        let eta = (d * 1000 / v.max(1)) as i32;
        inc.eta = inc.eta.min(eta);
        inc.n += 1;
        inc.sx += cx(f.cell[i]);
        inc.sy += cy(f.cell[i]);
        if a.ammo <= 0 {
            inc.kirov += 1;
        }
        let rate = match aa_cache.iter().find(|c| c.0 == a.armor) {
            Some(c) => c.1,
            None => {
                let r = aa_near(world, cell, a.armor);
                if let Some(slot) = aa_cache.iter_mut().find(|c| c.0 == 255) {
                    *slot = (a.armor, r);
                }
                r
            }
        };
        let share = rate / n;
        let window = i64::from(eta).min(AA_REACH * 1000 / v.max(1));
        if outrun > 0 && v * 5 < outrun * 4 {
            continue;
        }
        let strength = i64::from(a.strength) * i64::from(f.hp[i]) / 100;
        let kill = if share > 0 { strength * 1000 / share } else { i64::MAX / 4 };
        inc.dmg += if a.ammo > 0 {
            if kill <= window { 0 } else { a.payload(armor, 1) }
        } else {
            let bombing = (kill - window).max(0);
            let volleys = (bombing / i64::from(a.g_rof.max(1)) + 1).min(UNLIMITED_VOLLEYS);
            a.volley(armor) * volleys
        };
    }
    inc
}

/// The enemy superweapons launched lately whose blast reaches a building
/// of type `ty` whose top-left foundation cell is `cell`: their damage on
/// it, the first blast's frame, and the frame the last is over.
fn sw_threat(e: &Ev, ty: i64, cell: i64, frame: i32) -> (i64, i32, i32) {
    let mut out = (0i64, i32::MAX, 0i32);
    for w in e.sw.iter().filter(|w| w.id >= 0) {
        let (dmg, delay, lasts, linger) = crate::superweapons::enemy_blast(w.id, ty, cx(cell) - cx(w.cell), cy(cell) - cy(w.cell));
        let over = w.frame + delay + lasts + linger + 60;
        if dmg <= 0 || frame > over {
            continue;
        }
        // The blast itself (J-11c: a pack-up after the nuke had hit).
        if frame <= w.frame + delay + lasts + 10 {
            out.0 += dmg;
        }
        out.1 = out.1.min(w.frame + delay);
        out.2 = out.2.max(over);
    }
    out
}

// ------------------------------------------------------------- Step

/// Every tactics pass (15 frames), after the own units' cells are fresh.
pub fn step(s: usize, me: House, world: &WorldView, exec: &mut Exec, frame: i32) {
    let e = ev(s);
    e.me = me.0;
    match e.state {
        S_SPOT => {}
        S_IDLE => idle(e, s, me, world, frame),
        S_PACK => packing(e, s, world, exec, frame),
        _ => out(e, s, me, world, exec, frame),
    }
}

fn idle(e: &mut Ev, s: usize, me: House, world: &WorldView, frame: i32) {
    if frame < e.refused_until && e.refused_until != 0 {
        return;
    }
    let yards = &world.own_bld[..world.own_bld_len];
    if !yards.iter().any(|b| b.flags & F_YARD != 0) {
        return;
    }
    e.checks += 1;
    let any_sw = e.sw.iter().any(|w| w.id >= 0 && frame - w.frame < 600);
    let mut fl: Option<Fliers> = None;
    let mut best: Option<(i64, i64, u8, i32, i64)> = None; // (pct, yard handle, why, eta, approach)
    for b in yards.iter().filter(|b| b.flags & F_YARD != 0 && b.hp > 0) {
        if !crate::commit::room(155_000) { break; }
        let (armor, strength) = crate::base::threat::body(b.ty);
        let hp = i64::from(strength) * i64::from(b.hp) / 100;
        // User 12-19: "面对超级武器一般是不躲避的，只是维修。除非确定要被炸毁"
        // - a blast the yard survives (the repair until it lands counted)
        // is repaired, not dodged. cap1: the blast on the yard's own
        // foundation (`enemy_blast` per cell, the warhead's verses).
        let (sdmg, sat, _) = sw_threat(e, b.ty, b.cell, frame);
        let mut eta = if sat == i32::MAX { i32::MAX } else { sat - frame };
        let mut pct = if destroys(sdmg, hp, i64::from(eta.min(2000)), me.0) { sdmg * 100 / hp.max(1) } else { 0 };
        let mut why = W_SW;
        let mut approach = 0;
        let mut under_fire = sdmg > 0 || frame - e.shot_last < 300;
        if world.enemy_units().iter().any(|u| u.air && u.armed) {
            let f = fl.get_or_insert_with(|| fliers(world, b.cell));
            // Jets: their forecast for the shot-by-shot check (`fast`).
            let jets = air_threat(world, f, b.cell, armor, 0, 0, JETS);
            e.jet_fc_frame = frame;
            e.jet_fc_yard = b.handle;
            e.jet_fc = jets.dmg;
            under_fire |= jets.n > 0;
            // Kirovs: pack before they are over the yard, only when they
            // would destroy it ("只有在会被炸掉的时候再收起").
            let inc = air_threat(world, f, b.cell, armor, 0, 0, KIROVS);
            under_fire |= inc.n > 0;
            let mut apct = if destroys(inc.dmg, hp, i64::from(inc.eta.min(2000)), me.0) { inc.dmg * 100 / hp.max(1) } else { 0 };
            // Packed, would the MCV fare better? (a Kirov is outrun.)
            if apct >= PACK_PCT {
                let (mty, mspeed) = mcv_of(b.ty);
                let (marmor, mstrength) = crate::base::threat::body(mty);
                let mhp = i64::from(mstrength) * i64::from(b.hp) / 100;
                let minc = air_threat(world, f, b.cell, marmor, 0, mspeed * world.kspeed, KIROVS);
                if minc.dmg * 100 >= mhp.max(1) * 70 {
                    if e.logs < LOG_MOST && frame % 150 < 15 {
                        e.logs += 1;
                        Line::new().text("SC evade stay f=").num(i64::from(frame)).kv("seat", s as i64).kv("yard_pct", apct).kv("mcv_dmg", minc.dmg).kv("mcv_hp", mhp).log();
                    }
                    apct = 0;
                }
            }
            if apct > pct {
                pct = apct;
                why = W_AIR;
                eta = inc.eta;
                approach = if inc.n > 0 { cell_at(inc.sx / i64::from(inc.n), inc.sy / i64::from(inc.n)) } else { 0 };
            }
            if (inc.n > 0 || jets.n > 0) && e.logs < LOG_MOST && frame % 150 < 15 {
                e.logs += 1;
                Line::new()
                    .text("SC evade watch f=")
                    .num(i64::from(frame))
                    .kv("seat", s as i64)
                    .kv("yard", b.handle)
                    .kv("kirov", i64::from(inc.n))
                    .kv("dmg", inc.dmg)
                    .kv("jets", i64::from(jets.n))
                    .kv("jet_dmg", jets.dmg)
                    .kv("hp", hp)
                    .kv("eta", i64::from(inc.eta.min(99_999)))
                    .log();
            }
        }
        if under_fire && b.hp < 100 {
            ensure_repair(e, s, me, b.handle, frame);
        }
        e.worst_pct = e.worst_pct.max(pct);
        if frame < e.cooldown_until && !any_sw {
            continue;
        }
        // Not before it is needed: the yard keeps building (anti-air)
        // until the strike is `PACK_LEAD` frames out.
        // A superweapon's blast needs the MCV well clear of it: at once
        // (J-11c: packed 147 frames out, the MCV had not left the cell).
        let lead = if why == W_SW { i32::MAX } else { PACK_LEAD };
        if pct >= PACK_PCT && eta <= lead && best.is_none_or(|x| pct > x.0) {
            best = Some((pct, b.handle, why, eta, approach));
        }
    }
    let Some((pct, yard, why, eta, approach)) = best else { return };
    let Some(b) = yards.iter().find(|b| b.handle == yard) else { return };
    if !pack(e, s, me, world, b.handle, b.ty, b.cell, why, frame) { return; }
    Line::new()
        .text("SC evade pack f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .text(" why=")
        .text(WHY_NAMES[usize::from(why)])
        .kv("yard", yard)
        .kv("x", cx(b.cell))
        .kv("y", cy(b.cell))
        .kv("pct", pct)
        .kv("eta", i64::from(eta.min(99_999)))
        .kv("from_x", cx(approach))
        .kv("from_y", cy(approach))
        .log();
}

/// Sends the pack-up of yard `yard` (also J-10's move).
#[allow(clippy::too_many_arguments)]
fn pack(e: &mut Ev, _s: usize, me: House, world: &WorldView, yard: i64, ty: i64, cell: i64, why: u8, frame: i32) -> bool {
    charge(COST_ORDER);
    crate::exec::meter().orders += 1;
    let one = [Techno(yard)];
    let ok = crate::commit::send(me, &Order::new(Command::UndeployBuilding, 0, 0, &one)).is_ok();
    if !crate::commit::accepted(&mut e.state, S_PACK, ok) { return false; }
    e.why = why;
    e.yard = yard;
    e.yard_ty = ty;
    // The MCV stands on the yard's top left + (1, 1) (probe: NACNST at
    // 81,86 from an MCV at 82,87); the real cell is read when it shows.
    e.site = cell_at(cx(cell) + 1, cy(cell) + 1);
    e.since = frame;
    e.mcv = 0;
    e.tries = 0;
    e.moves = 0;
    e.known = [0; 4];
    e.bad_dest = [0; 8];
    let mut k = 0;
    for u in world.own_units().iter().filter(|u| type_info(u.ty).has(F_MCV)) {
        if k < 4 {
            e.known[k] = u.handle;
            k += 1;
        }
    }
    e.packs += 1;
    true
}

fn packing(e: &mut Ev, s: usize, world: &WorldView, exec: &mut Exec, frame: i32) {
    let mcv = world
        .own_units()
        .iter()
        .find(|u| type_info(u.ty).has(F_MCV) && !e.known.contains(&u.handle) && dist2(u.cell, e.site) <= 3 * 3);
    if let Some(u) = mcv {
        e.mcv = u.handle;
        e.site = u.cell;
        e.adopted += 1;
        e.state = S_OUT;
        e.since = frame;
        e.calm_since = 0;
        if e.why != W_MOVE {
            e.dest = flee_dest(e, world, u.cell, u.zone, frame);
            exec.issue(u.handle, Command::Move, e.dest, frame, true);
        } else {
            e.site = e.dest;
            e.state = S_BACK;
        }
        log(e, s, "out", frame);
        return;
    }
    if frame - e.since > PACK_WAIT {
        let standing = world.own_bld[..world.own_bld_len].iter().any(|b| b.handle == e.yard);
        if standing {
            // Accepted but never packed (no refusal came): as refused once.
            e.refused += 1;
            e.refused_until = if e.refused >= 2 { i32::MAX } else { frame + 3000 };
        } else {
            e.lost += 1;
        }
        log(e, s, if standing { "nopack" } else { "yard_lost" }, frame);
        e.state = S_IDLE;
    }
}

fn out(e: &mut Ev, s: usize, _me: House, world: &WorldView, exec: &mut Exec, frame: i32) {
    let alive = world.own_units().iter().find(|u| u.handle == e.mcv && u.hp > 0);
    if e.state == S_BACK && e.tries > 0 && alive.is_none() {
        // Deployed (or killed): a yard shows at the site with the next
        // perception pass.
        if world.own_bld[..world.own_bld_len].iter().any(|b| b.flags & F_YARD != 0 && dist2(b.cell, e.site) <= 4) {
            e.redeploys += 1;
            log(e, s, "redeployed", frame);
            e.state = S_IDLE;
            e.mcv = 0;
            e.why = 0;
            e.cooldown_until = frame + COOLDOWN;
            return;
        }
        if frame - e.next_act < 60 {
            return;
        }
    }
    let Some(&u) = alive else {
        e.lost += 1;
        log(e, s, "mcv_lost", frame);
        e.state = S_IDLE;
        e.mcv = 0;
        return;
    };
    let (armor, strength) = crate::base::threat::body(e.yard_ty);
    let full = i64::from(strength);
    let air = world.enemy_units().iter().any(|v| v.air && v.armed);
    let fl = if air { Some(fliers(world, e.site)) } else { None };
    let inc = fl.as_ref().map_or(Inc { eta: i32::MAX, ..Inc::default() }, |f| air_threat(world, f, e.site, armor, u.handle, 0, if e.why == W_AIR { KIROVS } else { ALL }));
    // The yard would unpack with its top-left cell up-left of the MCV.
    let (sdmg, _, sw_over) = sw_threat(e, e.yard_ty, cell_at(cx(e.site) - 1, cy(e.site) - 1), frame);
    let danger = inc.dmg + sdmg;
    // Armed fliers still over the base (a Kirov bombing the next building
    // turns back to the yard): not calm. Nor by the MCV, to settle there.
    let near = |c: i64, r: i64| fl.as_ref().map_or(0, |f| (0..f.n).filter(|&i| f.cell[i] != 0 && dist2(f.cell[i], c) <= r * r).count());
    let calm = danger * 100 < full * CALM_PCT && frame > sw_over && near(e.site, CALM_REACH) == 0;
    // Kirov: calm once none is within reach of the MCV or after it (shot
    // down, gone for another target).
    let kirov_near = |c: i64, r: i64| fl.as_ref().map_or(0, |f| (0..f.n).filter(|&i| f.cell[i] != 0 && arms(f.ty[i]).ammo <= 0 && (dist2(f.cell[i], c) <= r * r || f.target[i] == u.handle)).count());
    let calm = if e.why == W_AIR { kirov_near(u.cell, CALM_REACH + 4) == 0 } else { calm };
    if e.state == S_OUT && e.why == W_AIR {
        if calm {
            if e.calm_since == 0 {
                e.calm_since = frame;
            }
        } else {
            e.calm_since = 0;
        }
        if !u.moving && e.dest != 0 && dist2(u.cell, e.dest) > 3 * 3 {
            e.bad_dest[e.bad_at % 8] = e.dest;
            e.bad_at += 1;
            e.dest = 0;
        }
        // Keep running round it while one is near: a new leg each pass
        // once the last is nearly done (or stopped).
        let chased = kirov_near(u.cell, 16) > 0;
        if chased && frame >= e.next_act {
            // Only reconsider a moving leg when the same pursuer turns
            // at least 90 degrees onto the route. Ignore identity swaps.
            let arrived = e.dest == 0 || dist2(u.cell, e.dest) <= 4 * 4;
            let turned = !arrived && fl.as_ref().is_some_and(|f| {
                (0..f.n).any(|i| f.h[i] == e.pursuer && f.cell[i] != 0
                    && super::coverage::turned(e.heading, (f.vx[i], f.vy[i]))
                    && path_near(u.cell, e.dest, f.cell[i], 4))
            });
            if !arrived && !turned { return; }
            let next = kirov_dest(e, world, u.cell, u.zone);
            if next == e.dest && u.moving { return; }
            e.dest = next;
            exec.issue(u.handle, Command::Move, e.dest, frame, true);
            e.next_act = frame + 30;
            e.moves += 1;
            let kd = fl.as_ref().map_or(99, |f| (0..f.n).filter(|&i| f.cell[i] != 0 && arms(f.ty[i]).ammo <= 0).map(|i| dist(f.cell[i], u.cell)).min().unwrap_or(99));
            if e.logs < LOG_MOST * 2 {
                e.logs += 1;
                Line::new()
                    .text("SC evade circle f=")
                    .num(i64::from(frame))
                    .kv("seat", s as i64)
                    .kv("x", cx(u.cell))
                    .kv("y", cy(u.cell))
                    .kv("dest_x", cx(e.dest))
                    .kv("dest_y", cy(e.dest))
                    .kv("kirov_d", kd)
                    .kv("hp", i64::from(u.hp))
                    .log();
            }
        }
        if e.calm_since != 0 && frame - e.calm_since >= CALM_FRAMES {
            // "就近找安全点展开": the old site (a known foundation) when it
            // is close or clear of Kirovs, else production's site search
            // (J-11f r2: three deploys refused where the MCV stopped, and
            // production's fallback there failed too).
            if dist(u.cell, e.site) > 10 && kirov_near(e.site, CALM_REACH + 4) > 0 {
                // Kirovs still over the base: wait out here a while, then
                // production's search.
                if frame - e.calm_since >= OUT_MOST {
                    release(e, s, frame);
                }
                return;
            }
            e.state = S_BACK;
            e.moves = 0;
            e.tries = 0;
            log(e, s, "back", frame);
        }
        return;
    }
    if e.state == S_OUT {
        if calm {
            if e.calm_since == 0 {
                e.calm_since = frame;
            }
        } else {
            e.calm_since = 0;
        }
        // Fliers on the MCV itself: keep driving, elsewhere.
        if !u.moving && e.dest != 0 && dist2(u.cell, e.dest) > 3 * 3 {
            // Stopped short: that cell is out of reach.
            e.bad_dest[e.bad_at % 8] = e.dest;
            e.bad_at += 1;
            e.dest = 0;
        }
        if (inc.on_mcv > 0 || e.dest == 0) && !u.moving && frame >= e.next_act {
            e.dest = flee_dest(e, world, u.cell, u.zone, frame);
            exec.issue(u.handle, Command::Move, e.dest, frame, true);
            e.next_act = frame + 60;
            log(e, s, "reflee", frame);
        }
        if e.calm_since != 0 && frame - e.calm_since >= CALM_FRAMES {
            e.state = S_BACK;
            e.moves = 0;
            e.tries = 0;
            log(e, s, "back", frame);
        } else if frame - e.since > OUT_MOST && !u.moving && near(u.cell, SETTLE_REACH) == 0 && frame > sw_over {
            // Too long (the bombers stay over the old site): deploy where
            // it waits.
            e.site = u.cell;
            e.state = S_BACK;
            e.moves = 0;
            e.tries = 0;
            log(e, s, "settle", frame);
        }
        return;
    }
    // S_BACK: back to the site and deploy; flee again if it turns bad.
    if e.why != W_MOVE && danger * 100 >= full * PACK_PCT {
        e.state = S_OUT;
        e.since = frame;
        e.calm_since = 0;
        e.dest = flee_dest(e, world, u.cell, u.zone, frame);
        exec.issue(u.handle, Command::Move, e.dest, frame, true);
        log(e, s, "reflee", frame);
        return;
    }
    if frame < e.next_act {
        return;
    }
    let d2 = dist2(u.cell, e.site);
    if d2 == 0 || (d2 <= 2 && !u.moving && e.moves >= 3) {
        if e.tries > 0 && world.own_bld[..world.own_bld_len].iter().any(|b| b.flags & F_YARD != 0 && dist2(b.cell, e.site) <= 4) {
            // Deployed (the MCV still reads until the next pass).
            return;
        }
        if e.tries >= 3 {
            release(e, s, frame);
            return;
        }
        exec.issue(u.handle, Command::DeployMcv, 0, frame, true);
        e.tries += 1;
        e.next_act = frame + 90;
        log(e, s, "deploy", frame);
        return;
    }
    if u.moving {
        return;
    }
    if e.moves >= 12 {
        release(e, s, frame);
        return;
    }
    exec.issue(u.handle, Command::Move, e.site, frame, true);
    e.moves += 1;
    e.next_act = frame + 45;
}

/// Hands the MCV to production (it finds a site itself).
fn release(e: &mut Ev, s: usize, frame: i32) {
    e.released += 1;
    log(e, s, "release", frame);
    e.state = S_IDLE;
    e.mcv = 0;
    e.cooldown_until = frame + COOLDOWN;
}

/// The MCV a yard type packs into (`UndeploysInto=`) and its `Speed=`.
fn mcv_of(yard_ty: i64) -> (i64, i64) {
    // SAFETY: single-threaded module.
    let memo = unsafe { &mut *(&raw mut MCV_OF) };
    if let Some(m) = memo.iter().find(|m| m.0 == yard_ty) {
        return (m.1, m.2);
    }
    let mut nb = [0u8; 32];
    let name = vera20k_sdk::name_of(NameKind::TechnoType, TypeRef(yard_ty).id(), &mut nb).unwrap_or("");
    let mut ub = [0u8; 32];
    charge(COST_GET * 2);
    let mty = match Rules::get(name, "UndeploysInto", &mut ub) {
        Ok(t) => TypeRef::techno_type(t.split(';').next().unwrap_or("").trim()).map_or(0, |t| t.0),
        Err(_) => 0,
    };
    let speed = i64::from(type_info(mty).speed.max(1));
    if let Some(slot) = memo.iter_mut().find(|m| m.0 == 0) {
        *slot = (yard_ty, mty, speed);
    }
    (mty, speed)
}

static mut MCV_OF: [(i64, i64, i64); 4] = [(0, 0, 0); 4];

/// Whether the straight path `a`-`b` passes within `r` cells of `p`.
fn path_near(a: i64, b: i64, p: i64, r: i64) -> bool {
    let (ax, ay, bx, by, px, py) = (cx(a), cy(a), cx(b), cy(b), cx(p), cy(p));
    let (dx, dy) = (bx - ax, by - ay);
    let len2 = (dx * dx + dy * dy).max(1);
    let t = ((px - ax) * dx + (py - ay) * dy).clamp(0, len2);
    let (qx, qy) = (ax * len2 + dx * t, ay * len2 + dy * t);
    let (ex, ey) = (px * len2 - qx, py * len2 - qy);
    ex * ex + ey * ey <= r * r * len2 * len2
}

/// The box of everything seen (the playable map is not readable), or
/// `None` before anything is.
fn seen_box(world: &WorldView) -> Option<(i64, i64, i64, i64)> {
    let (mut x0, mut y0, mut x1, mut y1) = (i64::MAX, i64::MAX, 0i64, 0i64);
    let cells = world.own_bld[..world.own_bld_len].iter().map(|b| b.cell).chain(world.enemy_buildings().iter().map(|b| b.cell)).chain(world.own_units().iter().map(|u| u.cell)).chain(world.enemy_units().iter().map(|u| u.cell));
    for c in cells.filter(|&c| on_map_cell(c)) {
        x0 = x0.min(cx(c));
        y0 = y0.min(cy(c));
        x1 = x1.max(cx(c));
        y1 = y1.max(cy(c));
    }
    charge(COST_STEP * (world.own_bld_len + world.en_bld_len + world.own_len + world.en_len) as i64);
    (x1 != 0).then_some((x0, y0, x1, y1))
}

// Both searches keep the same armor for all destinations. Compute each
// gun's rounded contribution once, including every overlapping gun.
const OWN_CAP: usize = crate::perception::MAX_OWN + crate::perception::MAX_OWN_BLD;

fn cover(world: &WorldView, from: i64, span: i64, armor: u8) -> super::coverage::Coverage<OWN_CAP> {
    let mut map = super::coverage::Coverage::new((cx(from), cy(from)), span, AA_REACH + 1);
    for u in world.own_units() {
        if !u.carried && u.hits & HIT_AIR != 0 {
            map.add(cx(u.cell), cy(u.cell), || arms(u.ty).aa_rate(armor) * i64::from(u.hp) / 100);
        }
    }
    for b in &world.own_bld[..world.own_bld_len] {
        if b.defense {
            map.add(cx(b.cell), cy(b.cell), || arms(b.ty).aa_rate(armor) * i64::from(b.hp) / 100);
        }
    }
    charge(COST_STEP * 3 * (world.own_len + world.own_bld_len) as i64);
    map
}

// Equivalent to enemy_value_near(..., 100), summed before scoring.
// Avoid constructing a new spatial candidate set for each direction.
const EN_CAP: usize = crate::perception::MAX_EN + crate::perception::MAX_EN_BLD;

fn danger(world: &WorldView, from: i64, span: i64, radius: i64) -> super::coverage::Coverage<EN_CAP> {
    let mut map = super::coverage::Coverage::new((cx(from), cy(from)), span, radius);
    for u in world.enemy_units().iter().filter(|u| u.armed) {
        map.add(cx(u.cell), cy(u.cell), || i64::from(u.value));
    }
    for b in world.enemy_buildings().iter().filter(|b| b.defense) {
        map.add(cx(b.cell), cy(b.cell), || {
            let fire = world.enemies[b.owner as usize].fire_pct;
            i64::from(b.cost) * i64::from(b.hp) / 100 * i64::from(fire) / 100
        });
    }
    map
}

/// User 12-19: "躲避空艇的时候才是收起来然后一直跑，利用移动速度优势和飞艇绕
/// 圈圈". The MCV's next cell (8 or 12 cells off, 16 directions) running
/// round the Kirovs: away from them and never under one on the way,
/// sideways rather than into a corner (room to the seen box's edge), toward
/// our anti-air (to lead them into it), clear of enemy ground forces and
/// defenses.
fn kirov_dest(e: &mut Ev, world: &WorldView, from: i64, zone: i32) -> i64 {
    let fl = fliers(world, from);
    let bx = seen_box(world);
    let mut close = [None; AIR_MOST];
    let mut far = [(0, 0); AIR_MOST];
    let (mut nc, mut nf) = (0, 0);
    e.pursuer = 0;
    let mut armor = 0;
    for i in 0..fl.n {
        if fl.cell[i] == 0 { continue; }
        let weapon = arms(fl.ty[i]);
        if weapon.ammo > 0 { continue; }
        armor = weapon.armor; // same last eligible flier as the scalar loop
        if e.pursuer == 0 {
            e.pursuer = fl.h[i];
            e.heading = (fl.vx[i], fl.vy[i]);
        }
        let x = cx(fl.cell[i]) - cx(from);
        let y = cy(fl.cell[i]) - cy(from);
        if let Some(row) = super::coverage::close(x, y) {
            close[nc] = Some(row);
            nc += 1;
        } else {
            far[nf] = (x, y);
            nf += 1;
        }
    }
    let aa = cover(world, from, 12, armor);
    let enemy = danger(world, from, 12, 8);
    let mut buildings = super::coverage::Coverage::<{ crate::perception::MAX_EN_BLD }>::new(
        (cx(from), cy(from)), 12, 14,
    );
    for b in world.enemy_buildings() {
        buildings.add(cx(b.cell), cy(b.cell), || 1);
    }
    let aa = aa.rings();
    let enemy = enemy.rings();
    let buildings = buildings.rings();
    let mut best = (i64::MIN, 0i64);
    for i in 0..32 {
        let r = if i < 16 { 8 } else { 12 };
        let (dx, dy) = super::coverage::offset(i);
        let c = cell_at(cx(from) + dx, cy(from) + dy);
        if c == 0 || cx(c) <= 2 || cy(c) <= 2 {
            continue;
        }
        if e.bad_dest.iter().any(|&b| b != 0 && dist2(b, c) <= 3 * 3) {
            continue;
        }
        let mut score = 0i64;
        if let Some((x0, y0, x1, y1)) = bx {
            let room = (cx(c) - x0).min(x1 - cx(c)).min(cy(c) - y0).min(y1 - cy(c));
            if room < -2 {
                continue;
            }
            if room < 8 {
                score -= (8 - room) * 1500;
            }
        }
        charge(COST_GET);
        let z = get(Cell(c), Prop::Zone_Crusher).unwrap_or(-1) as i32;
        if zone >= 0 && z != zone {
            continue;
        }
        let mut nearest2 = 400u16;
        let mut penalty = 0i64;
        for row in close[..nc].iter().flatten() {
            let v = row[i];
            nearest2 = nearest2.min(v & 511);
            penalty += i64::from(v >> 9);
        }
        for &(x, y) in &far[..nf] {
            let v = super::coverage::geometry(dx, dy, x, y);
            nearest2 = nearest2.min(v & 511);
            penalty += i64::from(v >> 9);
        }
        score += i64::from(nearest2.isqrt()) * 400 - penalty * 2000;
        score -= enemy[i] / 2;
        // Lead it into our anti-air (J-11f: the MCV left the flak and
        // the Kirovs bombed it).
        score += aa[i].min(8000);
        // Round our base, not away from it (J-11a r2: a straight run
        // ended by the enemy yard, cornered there).
        let home = dist(c, e.site);
        if home > 12 {
            score -= (home - 12) * 600;
        }
        if buildings[i] > 0 {
            score -= 8000;
        }
        score -= r * 20;
        if score > best.0 {
            best = (score, c);
        }
    }
    if best.1 != 0 { best.1 } else { cell_at(cx(from) + 8, cy(from)) }
}

/// The safest of 24 cells around `from`: away from the threats and the
/// superweapon blasts, under our anti-air, clear of enemy ground forces,
/// in the MCV's zone.
fn flee_dest(e: &mut Ev, world: &WorldView, from: i64, zone: i32, frame: i32) -> i64 {
    if e.why == W_AIR {
        return kirov_dest(e, world, from, zone);
    }
    const DIRS: [(i64, i64); 8] = [(10, 0), (7, 7), (0, 10), (-7, 7), (-10, 0), (-7, -7), (0, -10), (7, -7)];
    let fl = fliers(world, from);
    // The blasts to clear: their cell and reach.
    let mut blasts = [(0i64, 0i64); 4];
    let mut nb = 0;
    for w in e.sw.iter().filter(|w| w.id >= 0) {
        let (_, delay, lasts, linger) = crate::superweapons::enemy_blast(w.id, 0, 0, 0);
        if frame <= w.frame + delay + lasts + linger + 60 && nb < 4 {
            blasts[nb] = (w.cell, crate::superweapons::blast_reach(w.id) + 2);
            nb += 1;
        }
    }
    let far = blasts[..nb].iter().map(|b| b.1).max().unwrap_or(0).max(9);
    // The map's playable part is not readable: keep inside the box of
    // everything seen (J-11a: cells past the map edge read the MCV's zone
    // and it stood still trying to reach them while the Kirov came).
    let (mut x0, mut y0, mut x1, mut y1) = (i64::MAX, i64::MAX, 0i64, 0i64);
    let cells = world.own_bld[..world.own_bld_len].iter().map(|b| b.cell).chain(world.enemy_buildings().iter().map(|b| b.cell)).chain(world.own_units().iter().map(|u| u.cell)).chain(world.enemy_units().iter().map(|u| u.cell));
    for c in cells.filter(|&c| on_map_cell(c)) {
        x0 = x0.min(cx(c));
        y0 = y0.min(cy(c));
        x1 = x1.max(cx(c));
        y1 = y1.max(cy(c));
    }
    charge(COST_STEP * (world.own_bld_len + world.en_bld_len + world.own_len + world.en_len) as i64);
    let inside = |c: i64| x1 == 0 || (cx(c) >= x0 - 2 && cx(c) <= x1 + 2 && cy(c) >= y0 - 2 && cy(c) <= y1 + 2);
    let mut best = (i64::MIN, 0i64);
    let aa = cover(world, from, far * 2, 0);
    let enemy = danger(world, from, far * 2, 7);
    for scale in [far, far + far / 2, far * 2] {
        for (dx, dy) in DIRS {
            let c = cell_at(cx(from) + dx * scale / 10, cy(from) + dy * scale / 10);
            if c == 0 || cx(c) <= 2 || cy(c) <= 2 {
                continue;
            }
            charge(COST_GET);
            let z = get(Cell(c), Prop::Zone_Crusher).unwrap_or(-1) as i32;
            if zone >= 0 && z != zone {
                continue;
            }
            if !inside(c) || e.bad_dest.iter().any(|&b| b != 0 && dist2(b, c) <= 3 * 3) {
                continue;
            }
            let mut score = 0i64;
            for &(bc, reach) in &blasts[..nb] {
                let d = dist(c, bc);
                score += if d <= reach { -100_000 + d * 1000 } else { 2000 };
            }
            // Away from the fliers, and not under one on the way (a slow
            // Kirov can be passed at a distance: J-11a, the MCV cornered at
            // the map edge).
            let mut nearest2 = 400i64;
            for i in 0..fl.n {
                if fl.cell[i] == 0 {
                    continue;
                }
                nearest2 = nearest2.min(dist2(c, fl.cell[i]));
                if path_near(from, c, fl.cell[i], 4) {
                    score -= 20_000;
                }
            }
            score += nearest2.isqrt() * 400;
            score -= enemy.at(cx(c), cy(c)) / 5;
            score += world.own_value_near(c, 6, 100) / 20;
            score += aa.at(cx(c), cy(c)) / 10;
            // Nearer is quicker.
            score -= dist(c, from) * 50;
            if score > best.0 {
                best = (score, c);
            }
        }
    }
    if best.1 != 0 { best.1 } else { cell_at(cx(from) + 9, cy(from)) }
}

fn log(e: &Ev, s: usize, what: &str, frame: i32) {
    Line::new()
        .text("SC evade ")
        .text(what)
        .text(" f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .text(" state=")
        .text(STATE_NAMES[usize::from(e.state.min(4))])
        .text(" why=")
        .text(WHY_NAMES[usize::from(e.why.min(4))])
        .kv("mcv", e.mcv)
        .kv("site_x", cx(e.site))
        .kv("site_y", cy(e.site))
        .kv("dest_x", cx(e.dest))
        .kv("dest_y", cy(e.dest))
        .kv("tries", i64::from(e.tries))
        .log();
}

/// J-10: move the yard (the only one too) to `site` (an MCV cell): pack it
/// up, drive there, deploy. False when it cannot now.
pub fn relocate(s: usize, me: House, world: &WorldView, yard: i64, site: i64, frame: i32) -> bool {
    let e = ev(s);
    if e.state != S_IDLE || (e.refused_until != 0 && frame < e.refused_until) {
        return false;
    }
    let Some(b) = world.own_bld[..world.own_bld_len].iter().find(|b| b.handle == yard) else { return false };
    if !pack(e, s, me, world, b.handle, b.ty, b.cell, W_MOVE, frame) { return false; }
    // `pack` sets the site to the yard's; the move's goes in once the MCV
    // shows (`packing` keeps `why`).
    e.dest = site;
    true
}


pub fn status(s: usize, frame: i32) {
    if cfg!(feature = "play") {
        return;
    }
    let e = ev(s);
    Line::new()
        .text("SC evade f=")
        .num(i64::from(frame))
        .kv("seat", s as i64)
        .text(" state=")
        .text(STATE_NAMES[usize::from(e.state.min(4))])
        .kv("checks", i64::from(e.checks))
        .kv("packs", i64::from(e.packs))
        .kv("adopted", i64::from(e.adopted))
        .kv("redeploys", i64::from(e.redeploys))
        .kv("released", i64::from(e.released))
        .kv("lost", i64::from(e.lost))
        .kv("refused", i64::from(e.refused))
        .kv("moves", i64::from(e.moves_done))
        .kv("worst_pct", e.worst_pct)
        .kv("spots", i64::from(e.spots))
        .kv("spot_back", i64::from(e.spot_back))
        .kv("spot_skip", i64::from(e.spot_skip))
        .kv("repairs", i64::from(e.repairs))
        .kv("sidesteps", i64::from(e.sidesteps))
        .kv("drone_deploys", i64::from(e.drone_deploys))
        .kv("dep_refusals", i64::from(e.dep_refusals))
        .kv("drone_flees", i64::from(e.drone_flees))
        .log();
}

/// J-10's gate held this long before the yard moves (a new MCV may still
/// become affordable).
const MOVE_HOLD: i32 = 900;

/// J-10, from production's slow step: `wish` is `production::relocate_wish`.
pub fn move_step(s: usize, me: House, world: &WorldView, wish: Option<(i64, i64)>, frame: i32) {
    let e = ev(s);
    let Some((yard, site)) = wish else {
        e.move_since = 0;
        return;
    };
    if e.move_since == 0 {
        e.move_since = frame;
        return;
    }
    if frame - e.move_since < MOVE_HOLD || world.enemy_units().iter().any(|u| u.armed && !u.air && dist2(u.cell, site) <= 12 * 12) {
        return;
    }
    if relocate(s, me, world, yard, site, frame) {
        e.move_since = 0;
        e.moves_done += 1;
        log(e, s, "move", frame);
    }
}
