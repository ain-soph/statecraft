//! FASTTRACK L2 (user 12-19: building and production choices scored by the
//! model; the mid-game income break foreseen): the production decisions and
//! the economy summary of the decision log. Log build only (`production.rs`
//! declares this module without the `play` feature).
//!
//! - `snap` (the production think, phase 15, after the queues decided,
//!   before the orders): copies the decisions (M2 S0 item 4:
//!   `prod_logic`).
//! - `step` part 0 (phase 19): for each factory queue that decided, a
//!   decision when it ordered, else (`save`) at most every `SAVE_EVERY`
//!   frames: `tk`, then per candidate in the decision's listing (feasible
//!   first, by decision score; save is one of them) a `cd` (`fam=prod_*`;
//!   `net` the rule's score plus the model's correction `adj`, `adj`
//!   omitted without the model; `ps` how much of its cost the free money
//!   covers, permille; `lo` its cost; `sel`, `rej` the outcome, never a
//!   feature) and a `cx` (`act` what it builds; `n`, `val` the own count and
//!   value of that class; `bud` the free money; `pri` its bid priority;
//!   `def` its cost; `en` the enemy value it answers), and the `xp` line
//!   (propensities, `k` its listing place). Save's numbers are its
//!   target's (the candidate it saves for: rule score, correction,
//!   priority, cost as `def`, `ps`), with no count, value, enemy or loss;
//!   without a target its rule score is the floor. These are the numbers
//!   the prod model scored (`production::row`). Before them, the production
//!   context `ft op=0` (`pe pu pn px` every time, `pb pc` when changed), `th`
//!   the first decision's.
//! - `step` part 1 (phase 22): every `ECON_EVERY` frames the mining summary
//!   `gm` (ore by the own refineries, income, time to mine out) and `gx`
//!   (free fields known), `th` the last strategy think's.
//!
//! The lines go through `engage_log`'s held-back queue (light frames, at
//! most 8 a frame). Nothing here charges the self-meter or fills a cache the
//! play build would fill later (no `ore_within`, `ini`, uncached `class`):
//! the log build decides what the play build decides.
use super::*;
use crate::botlog::{self, FeatGroup, Reject};
use crate::engage_log::{D1Rec, d1_later, d1_room, last_think, new_th};
use crate::xp_logic::Pick;
use prod_logic::Gate;

/// Frames between two `save` decisions of one queue.
const SAVE_EVERY: i32 = 450;
/// Frames between two economy summaries (FASTTRACK section 6: every 900).
const ECON_EVERY: i32 = 900;
/// Frames between two reads of the water around the base.
const WATER_EVERY: i32 = 3000;
/// Mined income buckets of `MINED_FRAMES` (the summary's `inc`: the last
/// eight, about 3,600 frames: a harvester's load comes every ~1,300).
const MINED_BUCKETS: usize = 8;
const MINED_FRAMES: i32 = 450;
/// Queue places left for the think's and fights' lines.
const ROOM_KEEP: usize = 24;

/// What the production think decided (`snap`'s argument).
pub struct Think<'a> {
    pub bi: &'a BaseIn,
    pub mix: &'a MixIn,
    pub qs: &'a [PQueue; 6],
    pub picks: &'a [Pick; 6],
    pub harvesters: i32,
    pub committed: i64,
    pub income: i64,
    pub enemy_army: i64,
}

#[derive(Clone, Copy)]
struct Snap {
    frame: i32,
    bi: BaseIn,
    mix: MixIn,
    qs: [PQueue; 6],
    picks: [Pick; 6],
    submitted: [bool; 6],
    harvesters: i32,
    committed: i64,
    income: i64,
    enemy_army: i64,
}

struct Log {
    snap: Option<Snap>,
    save_at: [i32; 6],
    pb: [i32; 8],
    pc: [i32; 8],
    ctx_once: bool,
    econ_next: i32,
    retry_econ: bool,
    water_at: i32,
    water: (bool, bool),
    side: (i64, i64),
    side_read: bool,
    /// Decisions not logged for want of queue room.
    pub skipped: i32,
    /// Mined income: the money's rises (harvester loads, sales, crates)
    /// in 450-frame buckets (`log_frame`), the last money read.
    mined: [i64; MINED_BUCKETS],
    mined_bucket: i32,
    money_last: i64,
    money_seen: bool,
    /// The home ore of the last two summaries (frame, ore, refineries).
    homes: [(i32, i64, i64); 2],
    /// The economy summary in progress (`econ_step`): its part due next
    /// (0 none), its `gm`, the free fields found so far (x, y, value).
    econ_part: u8,
    gm: [i64; 8],
    fields: [(i64, i64, i64); 16],
    nf: usize,
}

impl Log {
    const EMPTY: Self = Self {
        snap: None,
        save_at: [0; 6],
        pb: [0; 8],
        pc: [0; 8],
        ctx_once: false,
        econ_next: 0,
        retry_econ: false,
        water_at: 0,
        water: (false, false),
        side: (0, 0),
        side_read: false,
        skipped: 0,
        mined: [0; MINED_BUCKETS],
        mined_bucket: 0,
        money_last: 0,
        money_seen: false,
        homes: [(0, 0, 0); 2],
        econ_part: 0,
        gm: [0; 8],
        fields: [(0, 0, 0); 16],
        nf: 0,
    };
}

static mut LOG: [Log; 8] = [const { Log::EMPTY }; 8];

fn log(s: usize) -> &'static mut Log {
    // SAFETY: single-threaded module; callers do not keep it across calls.
    unsafe { &mut (*(&raw mut LOG))[s.min(7)] }
}

/// The production think of seat `s` (module doc).
pub fn snap(s: usize, t: &Think, frame: i32) {
    if !t.qs.iter().any(|q| q.choice.decided) {
        log(s).snap = None;
        return;
    }
    log(s).snap = Some(Snap {
        frame,
        bi: *t.bi,
        mix: *t.mix,
        qs: *t.qs,
        picks: *t.picks,
        submitted: [false; 6],
        harvesters: t.harvesters,
        committed: t.committed,
        income: t.income,
        enemy_army: t.enemy_army,
    });
}

pub(super) fn pending(s: usize) -> bool {
    log(s).snap.is_some()
}

pub fn submitted(s: usize, q: usize, ok: bool) {
    if let Some(sn) = &mut log(s).snap {
        sn.submitted[q] = ok;
    }
}

/// Every frame: the money's rise since the last frame counts as income
/// (harvester loads, sales, crates; production pays a few credits a frame,
/// so a load in the same frame counts a little short).
pub fn log_frame(s: usize, me: House, frame: i32) {
    let g = log(s);
    let m = get(me, Prop::Money).unwrap_or(0);
    let b = frame / MINED_FRAMES;
    if b != g.mined_bucket {
        for k in (g.mined_bucket + 1)..=b.min(g.mined_bucket + MINED_BUCKETS as i32) {
            g.mined[k.rem_euclid(MINED_BUCKETS as i32) as usize] = 0;
        }
        g.mined_bucket = b;
    }
    if g.money_seen && m > g.money_last {
        g.mined[b.rem_euclid(MINED_BUCKETS as i32) as usize] += m - g.money_last;
    }
    g.money_last = m;
    g.money_seen = true;
}

/// Mined income, credits a minute (900 frames), over the last buckets.
fn mined_per_minute(s: usize, frame: i32) -> i64 {
    let g = log(s);
    let span = i64::from((MINED_BUCKETS as i32 - 1) * MINED_FRAMES + frame.rem_euclid(MINED_FRAMES) + 1).min(i64::from(frame.max(1)));
    g.mined.iter().sum::<i64>() * 900 / span.max(1)
}

/// The side of country index `c` (`Side=` of its rules section): 0
/// Allied (GDI), 1 Soviet (Nod), 2 Yuri (ThirdSide), 3 other; -1 unknown.
fn side_of(c: i64) -> i64 {
    if c < 0 {
        return -1;
    }
    let mut nb = [0u8; 32];
    let Ok(name) = name_of(NameKind::Country, TypeRef(c).id(), &mut nb) else { return -1 };
    let mut vb = [0u8; 16];
    match Rules::get(name, "Side", &mut vb).map(|t| t.split(';').next().unwrap_or("").trim()) {
        Ok(t) if t.eq_ignore_ascii_case("GDI") => 0,
        Ok(t) if t.eq_ignore_ascii_case("Nod") => 1,
        Ok(t) if t.eq_ignore_ascii_case("ThirdSide") => 2,
        Ok(_) => 3,
        Err(_) => -1,
    }
}

/// The step after the think (module doc).
pub fn step(prod: &mut Prod, world: &WorldView, strat: &Strategy, s: usize, frame: i32, part: u8) {
    if part == 1 {
        econ_step(prod, world, s, frame);
        return;
    }
    let Some(sn) = log(s).snap.take() else { return };
    if frame - sn.frame > 15 {
        return;
    }
    let mut decs = [false; 6];
    let mut nd = 0;
    let tally = own_tally(world);
    let (en_navy, en_def) = enemy_naval_def(world);
    let bud = (sn.bi.money - sn.committed).max(0);
    for (q, qd) in sn.qs.iter().enumerate() {
        if !qd.choice.decided {
            continue;
        }
        let ordered = qd.bought().is_some();
        if !ordered && frame - log(s).save_at[q] < SAVE_EVERY {
            continue;
        }
        decs[q] = true;
        nd += 1;
    }
    if nd == 0 {
        return;
    }
    // The context groups.
    if !log(s).side_read {
        let me = House(world.me);
        let c = get(me, Prop::Country).map_or(-1, |v| i64::from(TypeRef(v).id()));
        log(s).side = (side_of(c), c);
        log(s).side_read = true;
    }
    let have = &sn.bi.have;
    let h = |r: u8| have[r as usize];
    let pb = [h(B_POWER), h(B_REFINERY), h(B_BARRACKS), h(B_WARFACTORY), h(B_RADAR), h(B_DEPOT), h(B_LAB), prod.yards];
    let pc = [
        h(B_PURIFIER),
        h(B_PLANT),
        h(B_DEFENSE),
        h(B_AA_DEFENSE),
        h(B_AIRFIELD),
        h(B_NAVAL_YARD),
        i32c(sn.bi.defense_value),
        i32c(world.base_value),
    ];
    let tank = tally[ui(Act::Tank)].1;
    let air_v = tally[ui(Act::Air)].1;
    let navy_v = tally[ui(Act::Ship)].1;
    let m = &sn.mix;
    let since = |f: i32| if f > 0 { i64::from(frame - f) } else { -1 };
    let araid = prod.air_raid_frame.max(prod.harv_air_frame);
    let g = log(s);
    let groups: [(FeatGroup, [i64; 8], bool); 6] = [
        (
            FeatGroup::Pe,
            [sn.bi.money, sn.income, sn.committed, sn.bi.power_out, sn.bi.power_drain, i64::from(sn.harvesters), i64::from(prod.harv_want), i64::from(sn.bi.sinking)],
            true,
        ),
        (FeatGroup::Pb, pb.map(i64::from), !g.ctx_once || pb != g.pb),
        (FeatGroup::Pc, pc.map(i64::from), !g.ctx_once || pc != g.pc),
        (
            FeatGroup::Pu,
            [m.own_army, tank, m.own_inf, m.own_aa, m.own_anti_inf, air_v, navy_v, if m.own_army > 0 { tank * 1000 / m.own_army } else { 0 }],
            true,
        ),
        (FeatGroup::Pn, [m.en_inf, m.en_veh, m.en_air, m.air_reach, en_navy, en_def, sn.enemy_army, world.enemies_len as i64], true),
        (
            FeatGroup::Px,
            [
                g.side.0,
                g.side.1,
                if g.water_at > 0 { i64::from(g.water.0) } else { -1 },
                if g.water_at > 0 { i64::from(g.water.1) } else { -1 },
                i64::from(strat.level),
                since(prod.raid_frame),
                since(araid),
                i64::from(prod.yard_hurt),
            ],
            true,
        ),
    ];
    let ctx_lines = groups.iter().filter(|x| x.2).count();
    let lines: usize = ctx_lines + (0..6).filter(|&q| decs[q]).map(|q| 2 + 2 * sn.qs[q].choice.len).sum::<usize>();
    if d1_room(s) < lines + ROOM_KEEP {
        g.skipped += 1;
        g.snap = Some(sn);
        return;
    }
    for (q, &decided) in decs.iter().enumerate() {
        if decided && sn.qs[q].bought().is_none() {
            g.save_at[q] = sn.frame;
        }
    }
    g.ctx_once = true;
    g.pb = pb;
    g.pc = pc;
    let due = frame + 1;
    let mut ths = [0u16; 6];
    for (q, d) in decs.iter().enumerate() {
        if *d {
            ths[q] = new_th(s);
        }
    }
    let first = ths.iter().copied().find(|&t| t != 0);
    for (grp, v, on) in groups {
        if !on {
            continue;
        }
        let mut w = [0i32; 8];
        for (a, b) in w.iter_mut().zip(v) {
            *a = i32c(b);
        }
        if let Some(v) = botlog::List::new(&w) {
            d1_later(s, frame, due, D1Rec::Feat(botlog::Features { op: 0, th: first, g: grp, v }));
        }
    }
    for q in 0..6 {
        if decs[q] {
            if let Some(c) = sn.qs[q].bought() {
                crate::util::Line::new().text("SC submit").kv("th", ths[q].into())
                    .kv("f", sn.frame.into()).kv("owner", world.me).kv("ty", c.ty)
                    .kv("k", (sn.qs[q].choice.list[..sn.qs[q].choice.len].iter()
                        .position(|&k| k == sn.qs[q].choice.chosen).unwrap_or(sn.qs[q].choice.len) + 1) as i64).kv("ok", sn.submitted[q] as i64).log();
            }
            emit_dec(s, frame, due, ths[q], q, &sn.qs[q], &sn.picks[q], bud);
        }
    }
}

fn i32c(v: i64) -> i32 {
    v.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// The lines of one decision of queue `q`: `tk`, then `cd` + `cx` per
/// candidate in the listing, then `xp`.
#[allow(clippy::too_many_arguments)]
fn emit_dec(s: usize, now: i32, due: i32, th: u16, q: usize, qd: &PQueue, pick: &Pick, bud: i64) {
    let ch = &qd.choice;
    let lines = 2 + 2 * ch.len;
    d1_later(s, now, due, D1Rec::Think(botlog::Think {
        th,
        cand: ch.len as u16,
        pre: ch.len as u16,
        pick: u16::from(qd.bought().is_some()),
        keep: 0,
        cost: botlog::LINE_OPS_ESTIMATE * lines as u32,
    }));
    for (at, &k) in ch.list[..ch.len].iter().enumerate() {
        let (r, adj, gate, capped) = if k == SAVE {
            let (r, adj) = save_row(q, qd, bud);
            (r, adj, Gate::Ok, false)
        } else {
            let c = &qd.c[usize::from(k)];
            (row(q, c, bud), c.adj, c.gate, c.capped)
        };
        let sel = k == ch.chosen;
        let rej = if sel {
            None
        } else {
            Some(match gate {
                Gate::Ok if k != SAVE && r.rule > 0 => Reject::Excl,
                Gate::Ok => Reject::Low,
                Gate::Short | Gate::Held => Reject::Budget,
                Gate::Off if capped => Reject::Cap,
                Gate::Off => Reject::Prereq,
            })
        };
        let k = (at + 1) as u16;
        d1_later(s, now, due, D1Rec::Cand(botlog::Candidate {
            th,
            k,
            fam: r.fam,
            tgt: None,
            net: i32c(i64::from(r.rule) + adj.unwrap_or(0)),
            adj: adj.map(i32c),
            ps: botlog::Permille(r.ps),
            lo: r.lo,
            dur: 0,
            sel,
            rej,
        }));
        d1_later(s, now, due, D1Rec::Force(botlog::CandForce {
            th,
            k,
            act: r.act,
            n: r.n,
            val: r.val,
            bud: r.bud,
            pri: r.pri,
            eta: None,
            def: r.def,
            en: r.en,
        }));
    }
    crate::engage_log::xp(s, now, due, th, QFAM[q], pick);
}

/// Save's numbers (module doc) and its correction.
fn save_row(q: usize, qd: &PQueue, bud: i64) -> (crate::features::Row, Option<i64>) {
    let ch = &qd.choice;
    match ch.target {
        Some(t) => {
            let c = &qd.c[usize::from(t)];
            let r = row(q, c, bud);
            (crate::features::Row { act: Act::Save, n: 0, val: 0, en: 0, lo: 0, ..r }, c.adj)
        }
        None => {
            let mut c = PCand::new(0, Act::Save);
            c.rule = qd.floor;
            (row(q, &c, bud), None)
        }
    }
}

// ------------------------------------------------------- Economy summary

/// Ore value within `r` cells of `cell` (`ore_within` without its charge).
fn ore_near(cell: i64, r: i64) -> i64 {
    let o = ore();
    let (x, y) = (cx(cell), cy(cell));
    let rb = r / OB + 1;
    let (bx, by) = (x / OB, y / OB);
    let mut sum = 0;
    for yy in (by - rb).max(0)..=(by + rb).min(GRID as i64 - 1) {
        for xx in (bx - rb).max(0)..=(bx + rb).min(GRID as i64 - 1) {
            let v = o.val[(yy as usize) * GRID + xx as usize];
            if v > 0 && block_d2(xx, yy, x, y) <= r * r {
                sum += i64::from(v);
            }
        }
    }
    sum
}

/// The economy summary in parts, one a think cycle (phase 22; the whole
/// of it on one frame cost ~130k operations, L2 smoke): part 1 the home
/// ore and `gm`, the claimed blocks, the first quarter of the free-field
/// scan; parts 2-4 the other quarters, then `gm` and `gx` are written
/// (`th` the last strategy think's); part 5 (every `WATER_EVERY`) the water
/// and the superweapon type.
fn econ_step(prod: &mut Prod, world: &WorldView, s: usize, frame: i32) {
    log(s).retry_econ = false;
    let part = log(s).econ_part;
    if part == 0 {
        if frame < log(s).econ_next {
            return;
        }
        // A resumed placement can already have used 240k. Leave part 0
        // due for the next log slot if the home and claim scans cannot fit.
        if !crate::breaker::admit(250_000) {
            log(s).retry_econ = true;
            return;
        }
        log(s).econ_next = frame + ECON_EVERY;
        econ_start(world, s, frame);
        econ_scan(s, 0);
        log(s).econ_part = 2;
    } else if part <= 4 {
        econ_scan(s, usize::from(part) - 1);
        if part < 4 {
            log(s).econ_part = part + 1;
            return;
        }
        log(s).econ_part = if log(s).water_at == 0 || frame - log(s).water_at >= WATER_EVERY { 5 } else { 0 };
        econ_write(prod, world, s, frame);
    } else {
        // The water probe alone took 193k on XMP22S8. Keep the last
        // published answer until this whole probe can run in one slot.
        if !crate::breaker::admit(340_000) {
            log(s).retry_econ = true;
            return;
        }
        log(s).econ_part = 0;
        log(s).water = water(world);
        log(s).water_at = frame.max(1);
    }
}

/// Placement can consume every phase 22 for many consecutive cycles.
/// Retry only a rejected part, after the phase 28 expansion work, while
/// this cycle's perception snapshot is still current.
pub fn retry_econ(prod: &mut Prod, world: &WorldView, s: usize, frame: i32) {
    if log(s).retry_econ {
        econ_step(prod, world, s, frame);
    }
}

/// Blocks claimed for the free-field scan: within 12 cells of a refinery
/// (any side's) or 25 of an own yard (as `expansion_check`).
static mut CLAIMED: [bool; BLOCKS] = [false; BLOCKS];

/// Part 1: `gm` (kept for the write), the claimed blocks, no fields yet.
fn econ_start(world: &WorldView, s: usize, frame: i32) {
    let o = ore();
    // The own refineries; their fields (12 cells), the home ore (each
    // block once, 15 cells of any).
    let mut refs = [0i64; 16];
    let mut nr = 0;
    for b in &world.own_bld[..world.own_bld_len] {
        if type_info(b.ty).has(F_REFINERY) && nr < refs.len() {
            refs[nr] = b.cell;
            nr += 1;
        }
    }
    let mut f = [0i64; 16];
    for i in 0..nr {
        f[i] = ore_near(refs[i], 12);
    }
    f[..nr].sort_unstable_by(|a, b| b.cmp(a));
    let mut home = 0i64;
    for i in 0..nr {
        let (x, y) = (cx(refs[i]), cy(refs[i]));
        let (bx, by) = (x / OB, y / OB);
        for yy in (by - 4).max(0)..=(by + 4).min(GRID as i64 - 1) {
            for xx in (bx - 4).max(0)..=(bx + 4).min(GRID as i64 - 1) {
                let v = o.val[(yy as usize) * GRID + xx as usize];
                if v <= 0 || block_d2(xx, yy, x, y) > 15 * 15 {
                    continue;
                }
                let before = refs[..i].iter().any(|&r| block_d2(xx, yy, cx(r), cy(r)) <= 15 * 15);
                if !before {
                    home += i64::from(v);
                }
            }
        }
    }
    let inc = mined_per_minute(s, frame);
    let g = log(s);
    // Depletion over the last two summaries (the ore grid is rescanned
    // about every 1,800 frames), while the refineries stay the same.
    let (f0, h0, n0) = g.homes[0];
    let dep = if f0 > 0 && n0 == nr as i64 && frame > f0 { (h0 - home) * 900 / i64::from(frame - f0) } else { 0 };
    g.homes[0] = g.homes[1];
    g.homes[1] = (frame, home, nr as i64);
    let empty = if inc > 0 { home * 900 / inc } else { -1 };
    g.gm = [home, f[0], f[1], f[2], inc, dep, empty, nr as i64];
    g.nf = 0;
    // SAFETY: single-threaded scratch.
    let claimed = unsafe { &mut *(&raw mut CLAIMED) };
    claimed.fill(false);
    let mut mark = |cell: i64, r: i64| {
        let (x, y) = (cx(cell), cy(cell));
        let rb = r / OB + 1;
        let (bx, by) = (x / OB, y / OB);
        for yy in (by - rb).max(0)..=(by + rb).min(GRID as i64 - 1) {
            for xx in (bx - rb).max(0)..=(bx + rb).min(GRID as i64 - 1) {
                if block_d2(xx, yy, x, y) <= r * r {
                    claimed[(yy as usize) * GRID + xx as usize] = true;
                }
            }
        }
    };
    for b in world.own_bld[..world.own_bld_len].iter().chain(world.enemy_buildings()) {
        if type_info(b.ty).has(F_REFINERY) {
            mark(b.cell, 12);
        }
    }
    for b in &world.own_bld[..world.own_bld_len] {
        if type_info(b.ty).has(F_YARD) {
            mark(b.cell, 24);
        }
    }
}

/// Quarter `q` of the free-field scan: blocks of 300+ not claimed,
/// gathered into fields of 10 cells (the first within reach takes it).
fn econ_scan(s: usize, q: usize) {
    let o = ore();
    // SAFETY: single-threaded scratch.
    let claimed = unsafe { &*(&raw const CLAIMED) };
    let g = log(s);
    let quarter = BLOCKS / 4;
    for b in q * quarter..(q + 1) * quarter {
        let v = o.val[b];
        if v < 300 || claimed[b] {
            continue;
        }
        let (px, py) = ((b % GRID) as i64 * OB + OB / 2, (b / GRID) as i64 * OB + OB / 2);
        let nf = g.nf;
        if let Some(fl) = g.fields[..nf].iter_mut().find(|fl| (fl.0 - px) * (fl.0 - px) + (fl.1 - py) * (fl.1 - py) <= 100) {
            fl.2 += i64::from(v);
        } else if nf < g.fields.len() {
            g.fields[nf] = (px, py, i64::from(v));
            g.nf += 1;
        }
    }
}

/// After the last quarter: `gx` from the fields, and both lines.
fn econ_write(prod: &Prod, world: &WorldView, s: usize, frame: i32) {
    let g = log(s);
    let field_min = i64::from(p().expand_field_min);
    let (hx, hy) = (cx(world.home), cy(world.home));
    let (mut n, mut near, mut best) = (0i64, (i64::MAX, 0i64), (-1i64, 0i64));
    for fl in &g.fields[..g.nf] {
        if fl.2 < field_min {
            continue;
        }
        n += 1;
        let d = ((fl.0 - hx) * (fl.0 - hx) + (fl.1 - hy) * (fl.1 - hy)).isqrt();
        if d < near.0 {
            near = (d, fl.2);
        }
        if fl.2 > best.1 || best.0 < 0 {
            best = (d, fl.2);
        }
    }
    let gx = [
        n,
        if n > 0 { near.0 } else { -1 },
        near.1,
        if n > 0 { best.0 } else { -1 },
        best.1,
        prod.rate_now,
        prod.trip,
        i64::from(prod.expands),
    ];
    let gm = g.gm;
    if d1_room(s) < 2 + ROOM_KEEP {
        g.skipped += 1;
        return;
    }
    let th = last_think(s);
    for (grp, v) in [(FeatGroup::Gm, gm), (FeatGroup::Gx, gx)] {
        let mut w = [0i32; 8];
        for (a, b) in w.iter_mut().zip(v) {
            *a = i32c(b);
        }
        if let Some(v) = botlog::List::new(&w) {
            d1_later(s, frame, frame + 1, D1Rec::Feat(botlog::Features { op: 0, th, g: grp, v }));
        }
    }
}

/// Water around the base (16 probes at 6, 10, 14 cells), and whether it
/// reaches an enemy base (as the production think's naval check).
fn water(world: &WorldView) -> (bool, bool) {
    use crate::squad::{cell, push::water, xy};
    if world.home == 0 {
        return (false, false);
    }
    let mut zone = -2;
    'probe: for r in [6i64, 10, 14] {
        for k in 0..16 {
            let a = k as f64 * core::f64::consts::PI / 8.0;
            let (dx, dy) = ((r as f64 * libm_cos(a)) as i64, (r as f64 * libm_sin(a)) as i64);
            let z = water(crate::util::cell_at(cx(world.home) + dx, cy(world.home) + dy));
            if z >= 0 {
                zone = z;
                break 'probe;
            }
        }
    }
    if zone < 0 {
        return (false, false);
    }
    let reach = world.enemies[..world.enemies_len]
        .iter()
        .any(|e| e.base != 0 && crate::squad::logic::approach(xy(e.base), 25, 8, xy(world.home), |c| water(cell(c)) == zone).is_some());
    (true, reach)
}
