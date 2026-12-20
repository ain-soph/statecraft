//! ft/j-place J-09 (FASTTRACK §4e, 后 10; DESIGN §6-34, MP 5.5): France's
//! Grand Cannons from a forward yard. Against a turtling enemy (its
//! defenses worth at least its army) with money for an MCV and a cannon,
//! a new MCV (or one standing idle) drives toward the enemy base under
//! escort, deploys 2-4 cells outside the range of the enemy defenses, and
//! the Grand Cannon built beforehand and held ready (`Prod::hold`) goes
//! down the moment the yard stands, on the placeable cell nearest the
//! enemy defenses still out of their reach; a second follows. Plain
//! defaults; every decision logged (`SC fwdbase look / go / site / march /
//! deploy / cannon / done`).
//!
//! The operation (`OP_FWDBASE`, 16) owns its escort; production leaves
//! the MCV alone (`holds`). Packing the old yard to go forward is J-10's
//! move (`base::evade`), not used here: the base keeps its yard.

use vera20k_sdk::get;
use vera20k_sdk::prelude::*;

use super::{OP_FWDBASE, Ops};
use crate::exec::{COST_FIND_PAGE, COST_FIND_ROW, COST_GET, COST_ORDER, COST_STEP, Exec, charge};
use crate::perception::WorldView;
use crate::production::{self, Prod};
use crate::util::{F_MCV, F_YARD, Line, dist, dist2, toward, type_info};

/// The yard's nearest cell this far outside the enemy defenses' reach.
const MARGIN_MIN: i64 = 2;
const MARGIN_MAX: i64 = 4;
/// The yard's cells reach this far round the MCV's.
const YARD_HALF: i64 = 2;
/// Escort: at most this many armed ground units.
const ESCORTS: usize = 6;
/// Cannons placed from the forward yard.
const CANNONS: i32 = 2;
const LOOK_EVERY: i32 = 300;
/// The site search: footprints read a think, round the band's point,
/// and in all before the nearest fit past the band is taken.
const SITE_LOOK: i32 = 4;
const SITE_RADIUS: i64 = 12;
const SITE_SKIP_MOST: usize = 240;
const MARCH_MOST: i32 = 5000;
const PLACE_MOST: i32 = 4000;
const COOLDOWN: i32 = 9000;

const F_IDLE: u8 = 0;
const F_PREP: u8 = 1;
const F_MARCH: u8 = 2;
const F_DEPLOY: u8 = 3;
const F_PLACE: u8 = 4;

#[derive(Clone, Copy)]
struct St {
    phase: u8,
    next: i32,
    since: i32,
    gcan: i64,
    mcv: i64,
    mcv_queued: i32,
    dest: i64,
    /// The nearest enemy defense to the site and its reach (cells).
    def_cell: i64,
    def_reach: i64,
    yard_cell: i64,
    deploy_frame: i32,
    deploys: i32,
    cannons: i32,
    escorts: i32,
    looked: i32,
    re_sited: i32,
    /// ft/cap2 item 2: late DeployMcv refusals of this MCV.
    refusals: i32,
    cands: [i64; 48],
    cand_n: usize,
    cand_i: usize,
    spare: i64,
    spare_m: i64,
}

const ST_EMPTY: St = St {
    phase: F_IDLE,
    next: 0,
    since: 0,
    gcan: 0,
    mcv: 0,
    mcv_queued: 0,
    dest: 0,
    def_cell: 0,
    def_reach: 0,
    yard_cell: 0,
    deploy_frame: 0,
    deploys: 0,
    cannons: 0,
    escorts: 0,
    looked: -9999,
    re_sited: 0,
    refusals: 0,
    cands: [0; 48],
    cand_n: 0,
    cand_i: 0,
    spare: 0,
    spare_m: 0,
};

const SEATS: usize = 8;
static mut ST: [St; SEATS] = [ST_EMPTY; SEATS];

fn st(s: usize) -> &'static mut St {
    // SAFETY: single-threaded module; one call at a time.
    unsafe { &mut (*(&raw mut ST))[s.min(SEATS - 1)] }
}

/// Whether the MCV `handle` is this operation's (production leaves it).
pub fn holds(handle: i64) -> bool {
    // SAFETY: single-threaded read.
    let all = unsafe { &*(&raw const ST) };
    handle != 0 && all.iter().any(|t| t.phase != F_IDLE && t.mcv == handle)
}

/// ft/cap2 item 2 (late `OrderRefused` for a DeployMcv): the forward
/// yard's MCV was refused at its site. Deploy again at once (the escort
/// has moved off the foundation by then); a second blocked refusal
/// (reason 7: a slope, a unit that stays) moves the site to the nearest
/// clear, flat footprint within 4 cells.
pub fn on_deploy_refused(s: usize, prod: &Prod, mcv: i64, reason: i64, frame: i32) {
    let t = st(s);
    if t.phase != F_DEPLOY || mcv == 0 || mcv != t.mcv {
        return;
    }
    t.refusals += 1;
    t.phase = F_MARCH;
    let mut moved = 0;
    if reason == 7 && t.refusals >= 2 {
        let site = production::footprint_site_from(prod, t.dest, 4, 12, 0);
        if site != 0 && site != t.dest {
            t.dest = site;
            moved = site;
        }
    }
    Line::new().text("SC fwdbase refused f=").num(i64::from(frame)).kv("reason", reason).kv("n", i64::from(t.refusals)).text(" moved=").cell(moved).log();
}

fn order(me: House, o: &Order) -> bool {
    charge(COST_ORDER);
    crate::exec::meter().orders += 1;
    crate::commit::send(me, o).is_ok()
}

/// `[type, progress, ready]` of factory property set `p`.
fn factory(me: House, p: [Prop; 3]) -> [i64; 3] {
    charge(COST_GET * 3);
    p.map(|q| get(me, q).unwrap_or(0))
}

const DEF_FACTORY: [Prop; 3] = [Prop::Factory_Defense_Type, Prop::Factory_Defense_Progress, Prop::Factory_Defense_Ready];
const VEH_FACTORY: [Prop; 3] = [Prop::Factory_Vehicle_Type, Prop::Factory_Vehicle_Progress, Prop::Factory_Vehicle_Ready];

/// A weapon's reach in whole cells (rounded up), from its tenths.
fn reach(ty: i64) -> i64 {
    (i64::from(crate::squad::kinds::kind(ty).range10) + 9) / 10
}

/// The enemy defenses' worst margin at `c`: min over them of distance
/// less reach (cells), and the defense setting it. `(99, 0, 0)` none.
fn margin(world: &WorldView, c: i64) -> (i64, i64, i64) {
    let mut best = (99i64, 0i64, 0i64);
    for b in world.enemy_buildings().iter().filter(|b| b.defense) {
        let r = reach(b.ty);
        let m = dist(b.cell, c) - r;
        if m < best.0 {
            best = (m, b.cell, r);
        }
    }
    charge(COST_STEP * world.en_bld_len as i64);
    best
}

/// The enemy base nearest `from`.
fn enemy_base(world: &WorldView, from: i64) -> i64 {
    world.enemies[..world.enemies_len].iter().filter(|e| e.base != 0).min_by_key(|e| dist2(e.base, from)).map_or(0, |e| e.base)
}

/// The deploy site's candidates: walking from the enemy base back toward
/// `from`, the first point whose yard (its cells `YARD_HALF` round) is
/// `MARGIN_MIN` outside every enemy defense's reach; then the cells within
/// 12 of it (2 apart) whose yard margin is in [MARGIN_MIN, MARGIN_MAX],
/// nearest first, then those up to 4 past the band (XMP08T2: the band
/// toward the enemy base crosses a river, no yard fits there) (module work only: the yard footprints are read a few a think,
/// `site_step`; all at once ran past the operation budget).
fn site_cands(world: &WorldView, from: i64, zone: i64, out: &mut [i64; 48]) -> usize {
    let base = enemy_base(world, from);
    if base == 0 {
        return 0;
    }
    // The defenses and their reach, once (the cells below read them often).
    let mut defs = [(0i64, 0i64); 48];
    let mut nd = 0;
    for b in world.enemy_buildings().iter().filter(|b| b.defense) {
        if nd < defs.len() {
            defs[nd] = (b.cell, reach(b.ty));
            nd += 1;
        }
    }
    let defs = &defs[..nd];
    let marg = |c: i64| defs.iter().map(|&(d, r)| dist(d, c) - r).min().unwrap_or(99);
    let len = dist(base, from);
    let mut p0 = 0;
    for t in 0..=len {
        let p = toward(base, from, t);
        if marg(p) - YARD_HALF >= MARGIN_MIN {
            p0 = p;
            break;
        }
    }
    if p0 == 0 {
        return 0;
    }
    let mut c = [(i64::MAX, 0i64); 64];
    let mut dy = -12i64;
    while dy <= 12 {
        let mut dx = -12i64;
        while dx <= 12 {
            let q = crate::util::cell_at(crate::util::cx(p0) + dx, crate::util::cy(p0) + dy);
            let ym = marg(q) - YARD_HALF;
            // Nearest p0 in the band; past it, each cell of margin weighs
            // as about 6 cells off.
            let d = dx * dx + dy * dy + (ym - MARGIN_MAX).max(0) * 40;
            dx += 2;
            if ym < MARGIN_MIN || ym > MARGIN_MAX + 4 {
                continue;
            }
            let mut k = c.len();
            while k > 0 && d < c[k - 1].0 {
                k -= 1;
            }
            if k < c.len() {
                c.copy_within(k..63, k + 1);
                c[k] = (d, q);
            }
        }
        dy += 2;
    }
    // Water, beach and rock read once (a yard never fits there).
    let mut cells = [0i64; 64];
    let mut m = 0;
    for &(d, q) in &c {
        if d != i64::MAX {
            cells[m] = q;
            m += 1;
        }
    }
    // In rows of 16 (a long `get_many` was refused): the land type and
    // the crusher zone (the MCV's, or it cannot drive there).
    let mut land = [-1i64; 128];
    let mut i0 = 0;
    while i0 < m {
        let i1 = (i0 + 16).min(m);
        charge(crate::exec::COST_GET + crate::exec::COST_ROW_PROP * 2 * (i1 - i0) as i64);
        let _ = vera20k_sdk::get_many(&cells[i0..i1], &[Prop::LandType.0, Prop::Zone_Crusher.0], &mut land[2 * i0..2 * i1]);
        i0 = i1;
    }
    let mut n = 0;
    for i in 0..m {
        if matches!(land[2 * i], 2 | 3 | 6) || (zone >= 0 && land[2 * i + 1] >= 0 && land[2 * i + 1] != zone) {
            continue;
        }
        if n < out.len() {
            out[n] = cells[i];
            n += 1;
        }
    }
    n
}

/// The next few yard footprints read round the first candidate (the
/// band's nearest land cell), `SITE_LOOK` a think: the first whose yard
/// margin is in the band, with its margin, the nearest defense and its
/// reach. Fitting sites past the band are kept (`t.spare`) for when the
/// search runs out.
fn site_step(prod: &Prod, world: &WorldView, t: &mut St) -> Option<(i64, i64, i64, i64)> {
    if t.cand_n == 0 {
        return None;
    }
    let anchor = t.cands[0];
    let site = production::footprint_site_from(prod, anchor, SITE_RADIUS, SITE_LOOK, t.cand_i as i32);
    t.cand_i += SITE_LOOK as usize;
    if site != 0 {
        let (m, dc, dr) = margin(world, site);
        let ym = m - YARD_HALF;
        if (MARGIN_MIN..=MARGIN_MAX).contains(&ym) {
            return Some((site, ym, dc, dr));
        }
        if ym > MARGIN_MAX && (t.spare == 0 || ym < t.spare_m) {
            t.spare = site;
            t.spare_m = ym;
        }
    }
    if t.cand_i >= SITE_SKIP_MOST && t.spare != 0 {
        let (m, dc, dr) = margin(world, t.spare);
        return Some((t.spare, m - YARD_HALF, dc, dr));
    }
    None
}

/// Once per think (operations phase): the gate, the MCV, the cannon.
pub fn plan(s: usize, prod: &mut Prod, ops: &mut Ops, world: &WorldView, frame: i32) {
    if !prod.on || world.home == 0 {
        return;
    }
    let me = House(world.me);
    let t = st(s);
    match t.phase {
        F_IDLE => {
            if frame < t.next {
                return;
            }
            t.next = frame + LOOK_EVERY;
            look(s, prod, world, frame);
        }
        F_PREP => {
            // The cannon, built ahead and held.
            let df = factory(me, DEF_FACTORY);
            // ft/cap2 item 3: nothing new starts while the spending is held.
            let held = production::spend::holding(s);
            if df[0] == 0 && !held {
                if order(me, &Order::queue_production(TypeRef(t.gcan))) {
                    prod.hold[1] = t.gcan;
                }
            } else if df[0] == t.gcan {
                prod.hold[1] = t.gcan;
            }
            // The MCV: one standing idle, else a new one.
            if t.mcv == 0 {
                let mcv = world.own_units().iter().find(|u| type_info(u.ty).has(F_MCV) && !u.carried && u.hp > 0 && !crate::base::evade::holds(u.handle));
                if let Some(u) = mcv {
                    t.mcv = u.handle;
                    Line::new().text("SC fwdbase mcv f=").num(i64::from(frame)).kv("mcv", u.handle).text(" at ").cell(u.cell).kv("new", i64::from(t.mcv_queued != 0)).log();
                } else if t.mcv_queued == 0 {
                    let vf = factory(me, VEH_FACTORY);
                    let mcv_ty = production::mcv_type(prod);
                    if mcv_ty != 0 && vf[0] != mcv_ty && !held && order(me, &Order::queue_production(TypeRef(mcv_ty))) {
                        t.mcv_queued = frame;
                        Line::new().text("SC fwdbase mcv_queued f=").num(i64::from(frame)).log();
                    }
                }
            }
            if t.mcv != 0 {
                let Some(u) = world.own_units().iter().find(|u| u.handle == t.mcv).copied() else {
                    done(s, prod, ops, frame, "mcv_lost");
                    return;
                };
                if t.cand_n == 0 || (t.cand_i >= SITE_SKIP_MOST && frame - t.since > 1200) {
                    t.spare = 0;
                    let mut out = [0i64; 48];
                    t.cand_n = site_cands(world, u.cell, i64::from(u.zone), &mut out);
                    t.cands = out;
                    t.cand_i = 0;
                    let mut l = Line::new();
                    l.text("SC fwdbase cands f=").num(i64::from(frame)).kv("n", t.cand_n as i64).kv("zone", i64::from(u.zone)).text(" en_base=").cell(enemy_base(world, u.cell)).text(" :");
                    for &q in &out[..t.cand_n.min(12)] {
                        l.text(" ").cell(q);
                    }
                    l.log();
                    return;
                }
                match site_step(prod, world, t) {
                    Some((site, ym, dc, dr)) => {
                        t.dest = site;
                        t.def_cell = dc;
                        t.def_reach = dr;
                        t.escorts = claim(ops, world, u.cell, frame) as i32;
                        t.phase = F_MARCH;
                        t.since = frame;
                        Line::new()
                            .text("SC fwdbase site f=")
                            .num(i64::from(frame))
                            .text(" at ")
                            .cell(site)
                            .kv("yard_margin", ym)
                            .text(" def=")
                            .cell(dc)
                            .kv("def_reach", dr)
                            .kv("def_dist", dist(site, dc))
                            .kv("cannon_reach", reach(t.gcan))
                            .kv("from_mcv", dist(site, u.cell))
                            .kv("escorts", i64::from(t.escorts))
                            .log();
                    }
                    None => {
                        if frame - t.since > 3000 {
                            done(s, prod, ops, frame, "no_site");
                        }
                    }
                }
            } else if frame - t.since > 3000 {
                done(s, prod, ops, frame, "no_mcv");
            }
        }
        _ => {}
    }
}

fn look(s: usize, prod: &Prod, world: &WorldView, frame: i32) {
    let me = House(world.me);
    let t = st(s);
    let gcan = TypeRef::techno_type("GTGCAN").map_or(0, |x| x.0);
    let buildable = gcan != 0 && {
        charge(COST_FIND_PAGE);
        let h = Find::types(TypeRef(gcan)).seen_by(me).where_prop(Prop::Buildable, Op::Eq, 1).first();
        h != 0 && h != NO_HANDLE
    };
    let (mut def_n, mut def_v) = (0i64, 0i64);
    for b in world.enemy_buildings().iter().filter(|b| b.defense) {
        def_n += 1;
        def_v += i64::from(b.cost);
    }
    let base = enemy_base(world, world.home);
    let army = world.enemies[..world.enemies_len].iter().filter(|e| e.base == base).map(|e| e.army_value).max().unwrap_or(0);
    let mcv_have = world.own_units().iter().any(|u| type_info(u.ty).has(F_MCV) && !crate::base::evade::holds(u.handle));
    let mcv_cost = if mcv_have { 0 } else { i64::from(type_info(production::mcv_type(prod)).cost) };
    let cost = i64::from(type_info(gcan).cost) + mcv_cost;
    let yards = world.own_bld[..world.own_bld_len].iter().filter(|b| type_info(b.ty).has(F_YARD)).count();
    let turtle = def_n > 0 && def_v >= army;
    let go = buildable && turtle && prod.money >= cost && yards > 0 && base != 0;
    if go || frame - t.looked >= 1500 {
        t.looked = frame;
        Line::new()
            .text("SC fwdbase look f=")
            .num(i64::from(frame))
            .kv("gcan", i64::from(buildable))
            .kv("en_def_n", def_n)
            .kv("en_def_value", def_v)
            .kv("en_army", army)
            .kv("turtle", i64::from(turtle))
            .kv("money", prod.money)
            .kv("cost", cost)
            .kv("mcv_have", i64::from(mcv_have))
            .kv("go", i64::from(go))
            .log();
    }
    if go {
        *t = St { phase: F_PREP, since: frame, gcan, looked: t.looked, ..ST_EMPTY };
    }
}

/// Takes up to `ESCORTS` armed ground units nearest `at` from what an
/// operation may claim (`claim::free`: pool, home, reserve, an attack or
/// harassment not out).
fn claim(ops: &mut Ops, world: &WorldView, at: i64, frame: i32) -> usize {
    let mut pick = [(i64::MAX, 0usize); ESCORTS];
    for (i, e) in ops.roster[..ops.len].iter().enumerate() {
        let free = super::claim::free(ops, e);
        let Some(u) = world.own.get(usize::from(e.idx)) else { continue };
        if !free || u.handle != e.handle || u.air || u.support || !u.armed || u.carried || crate::squad::kinds::kind(u.ty).naval {
            continue;
        }
        let d = dist2(u.cell, at);
        let mut k = ESCORTS;
        while k > 0 && d < pick[k - 1].0 {
            k -= 1;
        }
        if k < ESCORTS {
            pick.copy_within(k..ESCORTS - 1, k + 1);
            pick[k] = (d, i);
        }
    }
    let mut n = 0;
    for &(d, i) in &pick {
        if d == i64::MAX {
            continue;
        }
        let e = &mut ops.roster[i];
        if !e.transfer(OP_FWDBASE, world.frame, frame) { continue; }
        n += 1;
    }
    n
}

/// Each tactics pass: the march, the deploy, the cannons.
pub fn tactics(s: usize, prod: &mut Prod, ops: &mut Ops, world: &WorldView, exec: &mut Exec, frame: i32) {
    let t = st(s);
    if t.phase < F_MARCH {
        return;
    }
    let me = House(world.me);
    match t.phase {
        F_MARCH | F_DEPLOY => {
            let yard = world.own_bld[..world.own_bld_len].iter().find(|b| type_info(b.ty).has(F_YARD) && dist2(b.cell, t.dest) <= 4 * 4);
            if let Some(y) = yard {
                t.yard_cell = y.cell;
                t.deploy_frame = frame;
                t.phase = F_PLACE;
                t.since = frame;
                let (m, dc, dr) = margin(world, y.cell);
                Line::new()
                    .text("SC fwdbase deployed f=")
                    .num(i64::from(frame))
                    .text(" at ")
                    .cell(y.cell)
                    .kv("yard_margin", m - YARD_HALF)
                    .text(" def=")
                    .cell(dc)
                    .kv("def_reach", dr)
                    .kv("def_dist", dist(y.cell, dc))
                    .kv("deploys", i64::from(t.deploys))
                    .log();
                return;
            }
            let Some(u) = world.own_units().iter().find(|u| u.handle == t.mcv).copied() else {
                done(s, prod, ops, frame, "mcv_lost");
                return;
            };
            if frame - t.since > MARCH_MOST {
                done(s, prod, ops, frame, "march_timeout");
                return;
            }
            // A defense seen since: the site again.
            let (m, _, _) = margin(world, t.dest);
            if m - YARD_HALF < MARGIN_MIN && t.re_sited < 3 {
                if t.cand_n == 0 || t.cand_i >= SITE_SKIP_MOST {
                    t.spare = 0;
                    let mut out = [0i64; 48];
                    t.cand_n = site_cands(world, u.cell, i64::from(u.zone), &mut out);
                    t.cands = out;
                    t.cand_i = 0;
                }
                if let Some((site, ym, dc, dr)) = site_step(prod, world, t) {
                    t.re_sited += 1;
                    t.dest = site;
                    t.def_cell = dc;
                    t.def_reach = dr;
                    t.cand_n = 0;
                    t.cand_i = 0;
                    Line::new().text("SC fwdbase re_site f=").num(i64::from(frame)).text(" at ").cell(site).kv("yard_margin", ym).log();
                }
            }
            let near = dist(u.cell, t.dest) <= 1 || (!u.moving && dist(u.cell, t.dest) <= 3 && t.phase == F_MARCH);
            if near {
                if t.phase == F_MARCH || frame - t.since > 120 {
                    if t.deploys >= 4 {
                        done(s, prod, ops, frame, "deploy_failed");
                        return;
                    }
                    let _ = order(me, &Order::deploy_mcv(&[Techno(t.mcv)]));
                    t.deploys += 1;
                    t.phase = F_DEPLOY;
                    t.since = frame;
                    Line::new().text("SC fwdbase deploy f=").num(i64::from(frame)).text(" at ").cell(u.cell).kv("to_site", dist(u.cell, t.dest)).kv("try", i64::from(t.deploys)).log();
                }
            } else {
                exec.issue(t.mcv, Command::Move, t.dest, frame, false);
                if t.phase == F_DEPLOY && frame - t.since > 120 {
                    t.phase = F_MARCH;
                }
            }
            // The escort keeps 3 cells ahead of the MCV; near the site, 5
            // past it toward the enemy, off the yard's footprint (escorts
            // standing on it refused the first deploys).
            let ahead = if dist(u.cell, t.dest) <= 6 {
                toward(t.dest, enemy_base(world, t.dest), 5)
            } else {
                toward(u.cell, t.dest, 3)
            };
            for e in ops.roster[..ops.len].iter().filter(|e| e.op == OP_FWDBASE) {
                exec.issue(e.handle, Command::AttackMove, ahead, frame, false);
            }
            if frame % 300 < 15 {
                Line::new().text("SC fwdbase march f=").num(i64::from(frame)).text(" mcv=").cell(u.cell).kv("to_site", dist(u.cell, t.dest)).kv("escorts", ops.roster[..ops.len].iter().filter(|e| e.op == OP_FWDBASE).count() as i64).log();
            }
        }
        F_PLACE => {
            let df = factory(me, DEF_FACTORY);
            if df[0] == t.gcan && df[2] != 0 {
                prod.hold[1] = t.gcan;
                if let Some((c, m)) = cannon_cell(world, me, t.gcan, t.yard_cell) {
                    if order(me, &Order::place_ready_building(TypeRef(t.gcan), Cell(c))) {
                        t.cannons += 1;
                        let (_, dc, dr) = margin(world, c);
                        Line::new()
                            .text("SC fwdbase cannon f=")
                            .num(i64::from(frame))
                            .kv("n", i64::from(t.cannons))
                            .text(" at ")
                            .cell(c)
                            .kv("margin", m)
                            .text(" def=")
                            .cell(dc)
                            .kv("def_dist", dist(c, dc))
                            .kv("def_reach", dr)
                            .kv("cannon_reach", reach(t.gcan))
                            .kv("hits", i64::from(dist(c, dc) <= reach(t.gcan)))
                            .kv("from_deploy", i64::from(frame - t.deploy_frame))
                            .log();
                    }
                }
            } else if df[0] == 0 && t.cannons < CANNONS && prod.money >= i64::from(type_info(t.gcan).cost) && !production::spend::holding(s) {
                if order(me, &Order::queue_production(TypeRef(t.gcan))) {
                    prod.hold[1] = t.gcan;
                }
            }
            if t.cannons >= CANNONS || frame - t.since > PLACE_MOST {
                done(s, prod, ops, frame, if t.cannons >= CANNONS { "done" } else { "place_timeout" });
            }
        }
        _ => {}
    }
}

/// The placeable cell by the forward yard out of the enemy defenses'
/// reach (margin >= 0): the safest whose cannon reaches one, else the
/// nearest them; and its margin.
fn cannon_cell(world: &WorldView, me: House, ty: i64, yard: i64) -> Option<(i64, i64)> {
    let mut find = Find::cells().near(Cell(yard), 10 * 256).of_type(TypeRef(ty)).seen_by(me).where_prop(Prop::Placeable, Op::Eq, 1);
    let mut cells = [0i64; 64];
    let mut after = 0;
    let mut best: Option<(i64, i64, i64)> = None;
    for _ in 0..3 {
        let Ok((k, next)) = find.page(&mut cells, after) else { break };
        charge(COST_FIND_PAGE + COST_FIND_ROW * k as i64);
        for &c in &cells[..k] {
            let (m, dc, _) = margin(world, c);
            if m < 0 {
                continue;
            }
            // Cells whose cannon reaches a defense first (the safest of
            // them), else the nearest the defenses.
            let hits = dc != 0 && dist(c, dc) <= reach(ty);
            let key = if hits { -1000 - m } else { m };
            if best.is_none_or(|(_, bk, _)| key < bk) {
                best = Some((c, key, m));
            }
        }
        if next == 0 {
            break;
        }
        after = next;
    }
    best.map(|(c, _, m)| (c, m))
}

/// Ends the operation: the cannon let go, the escort back to the pool.
fn done(s: usize, prod: &mut Prod, ops: &mut Ops, frame: i32, why: &str) {
    let t = st(s);
    if prod.hold[1] == t.gcan {
        prod.hold[1] = 0;
    }
    for e in ops.roster[..ops.len].iter_mut().filter(|e| e.op == OP_FWDBASE) {
        e.finish(OP_FWDBASE, ops.now, frame);
    }
    Line::new()
        .text("SC fwdbase done f=")
        .num(i64::from(frame))
        .text(" why=")
        .text(why)
        .kv("cannons", i64::from(t.cannons))
        .kv("deploy_frame", i64::from(t.deploy_frame))
        .text(" yard=")
        .cell(t.yard_cell)
        .log();
    let looked = t.looked;
    *t = St { next: frame + COOLDOWN, looked, ..ST_EMPTY };
}
