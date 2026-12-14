//! `probe-t14.wasm` (P0-TASKS W5; DESIGN 8.5 T14, 5.1 "等待点用什么命令"):
//! a segmented march toward the enemy, holding at each wait point with one
//! of three commands, `[StateCraft] T14Arm=` of the merged rules (a map
//! copy, `make_probe_map.py`):
//!
//! - `move`: Move (0) to the wait point, nothing more while holding;
//! - `stop`: Move to the wait point, then Stop (2) to each unit within
//!   [`STOP_RADIUS`] cells of it (once per unit and segment);
//! - `guard`: Guard (5) with the wait point's cell (GuardArea) instead of
//!   Move.
//!
//! Squad: 4 Rhino tanks (HTNK, speed 6), 4 Flak Tracks (HTK, 8), 4
//! Conscripts (E2, 4), built with the probe cheats (`probe_kit`). Route:
//! straight from the own yard to the enemy yard, a wait point every
//! [`STEP`] cells, the last one outside "the enemy's longest range +
//! [`RANGE_PAD`] cells" (DESIGN 5.1 step 4): R = the longest `Range` of the
//! `Primary`/`Secondary` weapons of the enemy objects within
//! [`RANGE_AREA`] cells of the enemy yard when the route is drawn; the
//! last point is the first point back along the route from the enemy yard
//! that is at least R + [`RANGE_PAD`] cells from every one of those
//! objects ([`STOP_SHORT`] short of the yard when no range reads;
//! `ev=contact` logs the choice, `ev=contact_check` the same distances
//! again when the last segment starts, the enemy having grown meanwhile);
//! each point moves to the nearest cell within
//! [`SNAP`] that a tank can stand on in the squad's ground zone
//! (`Zone_Normal`), so every point is reachable. Before the first segment
//! the squad gathers [`GATHER`] cells out (up to [`GATHER_MAX`] frames);
//! units still outside [`LEASH`] then leave the squad (`gather_drop`). Per segment: the arm's command to every living
//! squad unit; travel until 80 % are within [`LEASH`] cells or
//! [`TRAVEL_MAX`] frames; then [`HOLD`] frames of holding, sampled every
//! [`SAMPLE`] frames. While holding, a unit farther than [`REISSUE`] cells
//! from the wait point with no target gets the arm's command again (the
//! re-issue count). No other command is given; the probe does not attack.
//!
//! Raw lines (judging is X8's reviewer's): `T14 arm= ev=sample seg= t=
//! alive= over= far= engaged= moving= reissue= enemy_near=` per sample
//! (`enemy_near`: living enemy objects within [`ENEMY_NEAR`] cells of the
//! wait point); `ev=seg` per segment: travel frames, arrived, `over_max`,
//! `over_samples` (unit-samples beyond [`LEASH`]), `alive_samples`,
//! `hold_samples`, `enemy_samples` (hold samples with `enemy_near` > 0),
//! `over_samples_enemy` and `alive_samples_enemy` (the `over_samples` and
//! `alive_samples` of those samples),
//! `engaged_units` (distinct units with a target during the segment),
//! plus one `ev=outside` line per unit beyond [`LEASH`] at the segment end,
//! `reissue_orders`, `reissue_units`, `stops`, `lost`; `ev=end` totals,
//! with `engaged_before_contact` (distinct units that had a target before
//! the last segment's hold).
#![cfg_attr(target_arch = "wasm32", no_std)]

/// Cells between wait points.
pub const STEP: i32 = 10;
/// The last wait point stops this many cells short of the enemy yard when
/// no enemy weapon range reads (fallback of the contact point).
pub const STOP_SHORT: i32 = 14;
/// The contact point: the enemy's longest range plus this many cells.
pub const RANGE_PAD: i32 = 4;
/// Enemy objects within this many cells of the enemy yard count for the
/// contact point (the enemy base and what stands around it).
pub const RANGE_AREA: i32 = 30;
/// `enemy_near`: enemies within this many cells of the wait point
/// ([`REISSUE`] + 4).
pub const ENEMY_NEAR: i32 = REISSUE + 4;
/// "At the wait point": within this many cells (DESIGN 5.1 step 1, 6).
pub const LEASH: i32 = 6;
/// A holding unit farther than this gets its command again.
pub const REISSUE: i32 = 8;
/// `stop` arm: Stop a unit once it is this close.
pub const STOP_RADIUS: i32 = 2;
/// Travel timeout per segment (DESIGN 5.1: 600 frames).
pub const TRAVEL_MAX: i32 = 600;
/// Frames held at each wait point.
pub const HOLD: i32 = 300;
/// Sample period while travelling and holding.
pub const SAMPLE: i32 = 15;
/// A wait point moves to the nearest reachable cell within this many.
pub const SNAP: i32 = 4;
/// The squad first gathers this many cells from home toward the enemy.
pub const GATHER: i32 = 5;
/// Gathering timeout; units still outside [`LEASH`] then leave the squad.
pub const GATHER_MAX: i32 = 450;

#[cfg(target_arch = "wasm32")]
mod bot {
    use probe_common::sim::{emit, house_index, outcome, seat, status_name};
    use probe_common::{Line, Slot};
    use probe_kit::sim::*;
    use probe_kit::{Xy, dist2, route_points};
    use vera20k_sdk::prelude::*;
    use vera20k_sdk::{EventRecord, NO_HANDLE, get};

    use super::*;

    vera20k_sdk::named_actions! { ON_REFUSED = "OnRefused" => 1 }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Arm {
        None,
        Move,
        Stop,
        Guard,
    }

    impl Arm {
        fn name(self) -> &'static str {
            match self {
                Self::None => "none",
                Self::Move => "move",
                Self::Stop => "stop",
                Self::Guard => "guard",
            }
        }
    }

    const SQUAD: usize = 16;
    const MAX_POINTS: usize = 24;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Phase {
        Build,
        Gather,
        Route,
        Travel,
        Hold,
        Done,
    }

    struct State {
        arm: Arm,
        kit: Kit,
        phase: Phase,
        t0: i32,
        squad: [i64; SQUAD],
        n: usize,
        points: [Xy; MAX_POINTS],
        npoints: usize,
        gather: Xy,
        /// The enemy yard's cell (the route's end).
        target: Xy,
        seg: usize,
        // Per segment.
        travel: i32,
        arrived: usize,
        over_max: i64,
        over_samples: i64,
        alive_samples: i64,
        hold_samples: i64,
        enemy_samples: i64,
        over_samples_enemy: i64,
        alive_samples_enemy: i64,
        engaged_mask: u32,
        stopped_mask: u32,
        reissue_orders: i64,
        reissue_units: i64,
        stops: i64,
        alive_at_start: usize,
        // Whole run.
        engaged_before_contact: u32,
        total_reissue_orders: i64,
        total_reissue_units: i64,
        total_over: i64,
        total_alive: i64,
        total_enemy_samples: i64,
        total_over_enemy: i64,
        total_alive_enemy: i64,
    }

    static STATE: Slot<State> = Slot::new(State {
        arm: Arm::None,
        kit: Kit::new("T14"),
        phase: Phase::Build,
        t0: 0,
        squad: [0; SQUAD],
        n: 0,
        points: [(0, 0); MAX_POINTS],
        npoints: 0,
        gather: (0, 0),
        target: (0, 0),
        seg: 0,
        travel: 0,
        arrived: 0,
        over_max: 0,
        over_samples: 0,
        alive_samples: 0,
        hold_samples: 0,
        enemy_samples: 0,
        over_samples_enemy: 0,
        alive_samples_enemy: 0,
        engaged_mask: 0,
        stopped_mask: 0,
        reissue_orders: 0,
        reissue_units: 0,
        stops: 0,
        alive_at_start: 0,
        engaged_before_contact: 0,
        total_reissue_orders: 0,
        total_reissue_units: 0,
        total_over: 0,
        total_alive: 0,
        total_enemy_samples: 0,
        total_over_enemy: 0,
        total_alive_enemy: 0,
    });

    fn ev(s: &State, name: &str) -> Line {
        let mut line = Line::new();
        line.s("T14").kw("arm", s.arm.name()).kw("ev", name);
        line.kv("tick", i64::from(vera20k_sdk::frame()));
        line
    }

    fn start() {
        let mut buf = [0u8; 64];
        let arm = match ini("T14Arm", &mut buf) {
            Ok("move") => Arm::Move,
            Ok("stop") => Arm::Stop,
            Ok("guard") => Arm::Guard,
            _ => Arm::None,
        };
        let me = seat();
        STATE.with(|s| {
            s.arm = arm;
            let mut line = ev(s, "start");
            match me {
                Ok(h) => {
                    line.kv("index", house_index(h));
                }
                Err(st) => {
                    line.kw("seat", status_name(st));
                }
            }
            let r = refused_setup(ON_REFUSED);
            line.kw("refused_trigger", outcome(&r));
            line.kv("step", i64::from(STEP))
                .kv("leash", i64::from(LEASH));
            line.kv("reissue", i64::from(REISSUE))
                .kv("hold", i64::from(HOLD));
            line.kv("travel_max", i64::from(TRAVEL_MAX));
            emit(&line);
            let Ok(me) = me else { return };
            if arm == Arm::None {
                let mut l = ev(s, "no_arm");
                l.s(" need=[StateCraft]_T14Arm=move|stop|guard");
                emit(&l);
                return;
            }
            let k = &mut s.kit;
            k.build("NAPOWR");
            k.build("NAPOWR");
            k.build("NAHAND");
            k.build("NAWEAP");
            k.unit("HTNK", K_VEHICLE, 4);
            k.unit("HTK", K_VEHICLE, 4);
            k.unit("E2", K_INFANTRY, 4);
            s.kit.start(me);
        });
    }

    fn on_refused(rec: &EventRecord) {
        STATE.with(|s| {
            if !s.kit.me.is_none() {
                refused_line("T14", rec, s.kit.me);
            }
        });
    }

    fn tick() {
        let now = vera20k_sdk::frame();
        STATE.with(|s| {
            if s.arm == Arm::None || s.kit.me.is_none() {
                return;
            }
            s.kit.step(now);
            if !s.kit.done() {
                return;
            }
            match s.phase {
                Phase::Build => route(s, now),
                Phase::Gather => gather(s, now),
                Phase::Route => go(s, now),
                Phase::Travel => travel(s, now),
                Phase::Hold => hold(s, now),
                Phase::Done => {}
            }
        });
    }

    /// The squad: the first 4 of each planned type (produced or from the
    /// start), and the route to the enemy yard.
    fn route(s: &mut State, now: i32) {
        let me = s.kit.me;
        s.n = 0;
        for name in ["HTNK", "HTK", "E2"] {
            let mut raw = [0i64; 32];
            let got = own_of_type(me, ty(name), &mut raw).min(4);
            for &o in &raw[..got] {
                if s.n < SQUAD {
                    s.squad[s.n] = o;
                    s.n += 1;
                }
            }
        }
        let enemy = first_house(me, 2);
        let yard = yard_of(enemy);
        let target = cell_of(yard);
        let home = s.kit.home;
        let mut line = ev(s, "route");
        line.kv("squad", s.n as i64)
            .kv("home_x", home.0 as i64)
            .kv("home_y", home.1 as i64);
        line.kv(
            "enemy",
            if enemy.is_none() {
                -1
            } else {
                house_index(enemy)
            },
        );
        let Some(target) = target else {
            line.kw("enemy_yard", "none");
            emit(&line);
            s.phase = Phase::Done;
            return;
        };
        let stop_short = contact_distance(s, me, home, target);
        s.target = target;
        s.npoints = route_points(home, target, STEP, stop_short, &mut s.points);
        line.kv("enemy_x", target.0 as i64)
            .kv("enemy_y", target.1 as i64);
        line.kv("points", s.npoints as i64);
        // Ground zone of the squad (its first tank's cell).
        let zone = cell_of(s.squad[0])
            .and_then(|c| get(cell(c), Prop::Zone_Normal).ok())
            .unwrap_or(-1);
        line.kv("zone", zone);
        emit(&line);
        for i in 0..s.npoints {
            let raw = s.points[i];
            let snapped = reachable_near(raw, zone);
            if let Some(p) = snapped {
                s.points[i] = p;
            }
            let at = s.points[i];
            let mut l = ev(s, "point");
            l.kv("seg", i as i64)
                .kv("x", at.0 as i64)
                .kv("y", at.1 as i64);
            l.kv("line_x", raw.0 as i64).kv("line_y", raw.1 as i64);
            l.kv("snapped", i64::from(snapped.is_some()));
            l.kv("land", get(cell(at), Prop::LandType).unwrap_or(-1));
            l.kv("zone", get(cell(at), Prop::Zone_Normal).unwrap_or(-1));
            emit(&l);
        }
        s.seg = 0;
        if s.npoints == 0 {
            s.phase = Phase::Done;
            return;
        }
        // Gather point: GATHER cells from home toward the enemy.
        let mut g = [(0, 0); 1];
        route_points(home, target, GATHER, 0, &mut g);
        s.gather = reachable_near(g[0], zone).unwrap_or(g[0]);
        let mut units = [Techno(NO_HANDLE); SQUAD];
        let n = alive_units(s, &mut units);
        let r = order(s.kit.me, &Order::move_to(&units[..n], cell(s.gather)));
        let mut l = ev(s, "gather_go");
        l.kv("x", s.gather.0 as i64)
            .kv("y", s.gather.1 as i64)
            .kv("units", n as i64)
            .kw("order", r);
        emit(&l);
        s.phase = Phase::Gather;
        s.t0 = now;
    }

    /// Enemy objects within [`RANGE_AREA`] cells of `at` (up to 128), their
    /// cells in `cells`, and the longest weapon range among them: (count,
    /// range in leptons, its type, distinct types read).
    fn enemy_reach(me: House, at: Xy, cells: &mut [Xy; 128]) -> (usize, i64, i64, usize) {
        let mut find = Find::objects()
            .near(cell(at), RANGE_AREA * 256)
            .seen_by(me)
            .where_prop(Prop::Relation, Op::Eq, 2)
            .where_prop(Prop::Health, Op::Gt, 0);
        let mut objs = [0i64; 128];
        let mut n = 0;
        let mut after = 0;
        for _ in 0..16 {
            let Ok((got, next)) = find.page(&mut objs[n..], after) else {
                break;
            };
            n += got;
            if next == 0 || n == objs.len() {
                break;
            }
            after = next;
        }
        // Types already read (each type once).
        let mut seen = [NO_HANDLE; 48];
        let mut nseen = 0;
        let mut best: (i64, i64) = (0, NO_HANDLE);
        let mut nc = 0;
        for &o in &objs[..n] {
            if let Some(c) = cell_of(o) {
                cells[nc] = c;
                nc += 1;
            }
            let Ok(t) = get(Techno(o), Prop::Type) else {
                continue;
            };
            if seen[..nseen].contains(&t) {
                continue;
            }
            if nseen < seen.len() {
                seen[nseen] = t;
                nseen += 1;
            }
            let r = type_range(t);
            if r > best.0 {
                best = (r, t);
            }
        }
        (nc, best.0, best.1, nseen)
    }

    /// The nearest of `cells` to `p` (cells), -1 for none.
    fn nearest(cells: &[Xy], p: Xy) -> i64 {
        cells
            .iter()
            .map(|&c| dist2(c, p))
            .min()
            .map_or(-1, |d| i64::from(probe_kit::isqrt(d)))
    }

    /// The last wait point's distance from the enemy yard `target` along
    /// the route from `home` (see the crate docs): the smallest d >= R +
    /// [`RANGE_PAD`] whose route point is at least R + [`RANGE_PAD`] cells
    /// from every enemy object near the yard; [`STOP_SHORT`] when no range
    /// reads. One `ev=contact` line.
    fn contact_distance(s: &State, me: House, home: Xy, target: Xy) -> i32 {
        let mut cells = [(0, 0); 128];
        let (nc, range, rtype, ntypes) = enemy_reach(me, target, &mut cells);
        let len = probe_kit::isqrt(dist2(home, target));
        let reach = ((range + 255) / 256) as i32 + RANGE_PAD;
        let mut stop_short = STOP_SHORT;
        if range > 0 && len > 0 {
            stop_short = len;
            let r2 = reach * reach;
            for d in reach..=len {
                let p = (
                    target.0 + (home.0 - target.0) * d / len,
                    target.1 + (home.1 - target.1) * d / len,
                );
                if cells[..nc].iter().all(|&c| dist2(c, p) >= r2) {
                    stop_short = d;
                    break;
                }
            }
        }
        let mut nb = [0u8; 32];
        let mut line = ev(s, "contact");
        line.kw(
            "contact_point",
            if range > 0 {
                "outside_max_range_plus_4"
            } else {
                "fallback_14"
            },
        );
        line.kv("enemies", nc as i64).kv("types", ntypes as i64);
        line.kv("max_range_leptons", range)
            .kw("max_range_type", type_name(rtype, &mut nb));
        line.kv("reach", i64::from(reach))
            .kv("stop_short", i64::from(stop_short));
        line.kv("route_len", i64::from(len));
        emit(&line);
        stop_short
    }

    /// `ev=contact_check` when the last segment starts: the enemy reach
    /// and nearest enemy object around the last wait point `w` now.
    fn contact_check(s: &State, w: Xy, target: Xy) {
        let mut cells = [(0, 0); 128];
        let (nc, range, rtype, _) = enemy_reach(s.kit.me, target, &mut cells);
        let mut nb = [0u8; 32];
        let mut line = ev(s, "contact_check");
        line.kv("x", w.0 as i64).kv("y", w.1 as i64);
        line.kv("enemies", nc as i64)
            .kv("max_range_leptons", range);
        line.kw("max_range_type", type_name(rtype, &mut nb));
        line.kv("reach", ((range + 255) / 256) + i64::from(RANGE_PAD));
        line.kv("nearest_enemy", nearest(&cells[..nc], w));
        emit(&line);
    }

    /// The longer `Range` (leptons) of TechnoType `t`'s `Primary` and
    /// `Secondary` weapons, 0 when neither reads.
    fn type_range(t: i64) -> i64 {
        let mut nb = [0u8; 32];
        let name = type_name(t, &mut nb);
        let mut best = 0;
        for key in ["Primary", "Secondary"] {
            let mut wb = [0u8; 64];
            let Ok(raw) = vera20k_sdk::Rules::get(name, key, &mut wb) else {
                continue;
            };
            let w = probe_kit::ini_word(raw);
            if w.is_empty() {
                continue;
            }
            if let Ok(wt) = TypeRef::weapon(w)
                && let Ok(r) = get(wt, Prop::Range)
            {
                best = best.max(r);
            }
        }
        best
    }

    /// Living enemy objects within [`ENEMY_NEAR`] cells of `w`.
    fn enemies_near(me: House, w: Xy) -> i64 {
        let mut find = Find::objects()
            .near(cell(w), ENEMY_NEAR * 256)
            .seen_by(me)
            .where_prop(Prop::Relation, Op::Eq, 2)
            .where_prop(Prop::Health, Op::Gt, 0);
        let mut objs = [0i64; 64];
        let mut n = 0i64;
        let mut after = 0;
        for _ in 0..8 {
            let Ok((got, next)) = find.page(&mut objs, after) else {
                break;
            };
            n += got as i64;
            if next == 0 {
                break;
            }
            after = next;
        }
        n
    }

    /// The nearest cell within [`SNAP`] cells of `p` that tracked units
    /// can stand on (`Passable_Track` 1, `Obstructed` 0) in ground zone
    /// `zone` (`Zone_Normal`, the squad's: reachable). `None` keeps `p`.
    fn reachable_near(p: Xy, zone: i64) -> Option<Xy> {
        let mut find = Find::cells()
            .near(cell(p), SNAP * 256)
            .where_prop(Prop::Passable_Track, Op::Eq, 1)
            .where_prop(Prop::Obstructed, Op::Eq, 0)
            .where_prop(Prop::Zone_Normal, Op::Eq, zone);
        let mut cells = [0i64; 64];
        let mut best: Option<(i32, Xy)> = None;
        let mut after = 0;
        for _ in 0..8 {
            let Ok((n, next)) = find.page(&mut cells, after) else {
                break;
            };
            for &c in &cells[..n] {
                let q = xy(c);
                let d = dist2(p, q);
                if best.is_none_or(|(bd, bq)| d < bd || (d == bd && q < bq)) {
                    best = Some((d, q));
                }
            }
            if next == 0 {
                break;
            }
            after = next;
        }
        best.map(|(_, q)| q)
    }

    /// Gathering: all within [`LEASH`] of the gather point, or
    /// [`GATHER_MAX`] frames; those still outside leave the squad (each
    /// logged: units stuck at a factory door would skew every segment).
    fn gather(s: &mut State, now: i32) {
        let dt = now - s.t0;
        if dt % SAMPLE != 0 {
            return;
        }
        let mut outside = 0;
        for i in 0..s.n {
            let o = s.squad[i];
            if alive(o) && cell_of(o).is_none_or(|c| dist2(c, s.gather) > LEASH * LEASH) {
                outside += 1;
            }
        }
        if outside > 0 && dt < GATHER_MAX {
            return;
        }
        let mut kept = 0;
        for i in 0..s.n {
            let o = s.squad[i];
            let inside =
                alive(o) && cell_of(o).is_some_and(|c| dist2(c, s.gather) <= LEASH * LEASH);
            if inside {
                s.squad[kept] = o;
                kept += 1;
                continue;
            }
            let mut l = ev(s, "gather_drop");
            object_line(&mut l, o);
            if let Some(c) = cell_of(o) {
                l.kv("dist", i64::from(probe_kit::isqrt(dist2(c, s.gather))));
            }
            emit(&l);
        }
        let mut l = ev(s, "gather");
        l.kv("t", i64::from(dt))
            .kv("kept", kept as i64)
            .kv("dropped", (s.n - kept) as i64);
        emit(&l);
        s.n = kept;
        s.phase = Phase::Route;
    }

    fn alive_units(s: &State, out: &mut [Techno; SQUAD]) -> usize {
        let mut n = 0;
        for i in 0..s.n {
            if alive(s.squad[i]) {
                out[n] = Techno(s.squad[i]);
                n += 1;
            }
        }
        n
    }

    /// The arm's command toward wait point `w` for `units`.
    fn arm_order<'a>(arm: Arm, units: &'a [Techno], w: Xy) -> Order<'a> {
        match arm {
            Arm::Guard => Order::new(Command::Guard, cell(w).0, 0, units),
            _ => Order::move_to(units, cell(w)),
        }
    }

    fn go(s: &mut State, now: i32) {
        let w = s.points[s.seg];
        if s.seg + 1 == s.npoints {
            contact_check(s, w, s.target);
        }
        let mut units = [Techno(NO_HANDLE); SQUAD];
        let n = alive_units(s, &mut units);
        let o = arm_order(s.arm, &units[..n], w);
        let r = order(s.kit.me, &o);
        let mut line = ev(s, "go");
        line.kv("seg", s.seg as i64)
            .kv("x", w.0 as i64)
            .kv("y", w.1 as i64);
        line.kv("alive", n as i64)
            .kv("cmd", o.command as i32 as i64)
            .kw("order", r);
        emit(&line);
        s.travel = 0;
        s.arrived = 0;
        s.over_max = 0;
        s.over_samples = 0;
        s.alive_samples = 0;
        s.hold_samples = 0;
        s.enemy_samples = 0;
        s.over_samples_enemy = 0;
        s.alive_samples_enemy = 0;
        s.engaged_mask = 0;
        s.stopped_mask = 0;
        s.reissue_orders = 0;
        s.reissue_units = 0;
        s.stops = 0;
        s.alive_at_start = n;
        s.phase = Phase::Travel;
        s.t0 = now;
        if n == 0 {
            finish(s);
        }
    }

    /// One sample: counts and (stop arm) Stops; returns (alive, within
    /// LEASH).
    fn sample(s: &mut State, now: i32, holding: bool) -> (usize, usize) {
        let w = s.points[s.seg];
        let (mut alive_n, mut within, mut over, mut far, mut engaged, mut moving) =
            (0, 0, 0, 0, 0, 0);
        let mut stop_now = [Techno(NO_HANDLE); SQUAD];
        let mut nstop = 0;
        let mut again = [Techno(NO_HANDLE); SQUAD];
        let mut nagain = 0;
        let contact = s.seg + 1 == s.npoints;
        for i in 0..s.n {
            let o = s.squad[i];
            if !alive(o) {
                continue;
            }
            alive_n += 1;
            let d2 = cell_of(o).map_or(i32::MAX, |c| dist2(c, w));
            let target = get(Techno(o), Prop::Target).unwrap_or(0);
            if d2 <= LEASH * LEASH {
                within += 1;
            } else {
                over += 1;
            }
            if d2 > REISSUE * REISSUE {
                far += 1;
            }
            if target != 0 {
                engaged += 1;
                s.engaged_mask |= 1 << i;
                if !(contact && holding) {
                    s.engaged_before_contact |= 1 << i;
                }
            }
            if get(Techno(o), Prop::Moving).unwrap_or(0) != 0 {
                moving += 1;
            }
            if s.arm == Arm::Stop
                && d2 <= STOP_RADIUS * STOP_RADIUS
                && s.stopped_mask & (1 << i) == 0
            {
                s.stopped_mask |= 1 << i;
                stop_now[nstop] = Techno(o);
                nstop += 1;
            }
            if holding && d2 > REISSUE * REISSUE && target == 0 {
                again[nagain] = Techno(o);
                nagain += 1;
            }
        }
        if nstop > 0 {
            let _ = s.kit.me.order(&Order::stop(&stop_now[..nstop]));
            s.stops += nstop as i64;
        }
        if nagain > 0 {
            // A re-sent Move un-stops: the stop arm may Stop it again.
            for u in &again[..nagain] {
                for i in 0..s.n {
                    if s.squad[i] == u.0 {
                        s.stopped_mask &= !(1 << i);
                    }
                }
            }
            let _ = s.kit.me.order(&arm_order(s.arm, &again[..nagain], w));
            s.reissue_orders += 1;
            s.reissue_units += nagain as i64;
        }
        let enemy_near = enemies_near(s.kit.me, w);
        if holding {
            s.over_samples += over;
            s.alive_samples += alive_n as i64;
            s.over_max = s.over_max.max(over);
            s.hold_samples += 1;
            if enemy_near > 0 {
                s.enemy_samples += 1;
                s.over_samples_enemy += over;
                s.alive_samples_enemy += alive_n as i64;
            }
        }
        let mut line = ev(s, "sample");
        line.kv("seg", s.seg as i64)
            .kw("stage", if holding { "hold" } else { "travel" });
        line.kv("t", i64::from(now - s.t0))
            .kv("alive", alive_n as i64);
        line.kv("within", within as i64)
            .kv("over", over)
            .kv("far", far);
        line.kv("engaged", engaged).kv("moving", moving);
        line.kv("stopped", nstop as i64)
            .kv("reissued", nagain as i64);
        line.kv("enemy_near", enemy_near);
        emit(&line);
        (alive_n, within as usize)
    }

    fn travel(s: &mut State, now: i32) {
        let dt = now - s.t0;
        if dt % SAMPLE != 0 {
            return;
        }
        let (alive_n, within) = sample(s, now, false);
        if alive_n == 0 {
            return finish(s);
        }
        if within * 5 >= alive_n * 4 || dt >= TRAVEL_MAX {
            s.travel = dt;
            s.arrived = within;
            s.phase = Phase::Hold;
            s.t0 = now;
        }
    }

    fn hold(s: &mut State, now: i32) {
        let dt = now - s.t0;
        if dt % SAMPLE != 0 || dt == 0 {
            return;
        }
        sample(s, now, true);
        if dt >= HOLD {
            seg_line(s);
            s.seg += 1;
            if s.seg >= s.npoints {
                return finish(s);
            }
            s.phase = Phase::Route;
        }
    }

    fn seg_line(s: &mut State) {
        let mut alive_n = 0;
        for i in 0..s.n {
            if alive(s.squad[i]) {
                alive_n += 1;
            }
        }
        let mut line = ev(s, "seg");
        line.kv("seg", s.seg as i64)
            .kv("travel", i64::from(s.travel));
        line.kv("arrived", s.arrived as i64)
            .kv("alive", alive_n as i64);
        line.kv("over_max", s.over_max)
            .kv("over_samples", s.over_samples);
        line.kv("alive_samples", s.alive_samples)
            .kv("hold_samples", s.hold_samples);
        line.kv("enemy_samples", s.enemy_samples)
            .kv("over_samples_enemy", s.over_samples_enemy);
        line.kv("alive_samples_enemy", s.alive_samples_enemy);
        line.kv("engaged_units", i64::from(s.engaged_mask.count_ones()));
        line.kv("reissue_orders", s.reissue_orders)
            .kv("reissue_units", s.reissue_units);
        line.kv("stops", s.stops);
        line.kv("lost", s.alive_at_start as i64 - alive_n as i64);
        emit(&line);
        // Units outside the leash at the segment's end, one line each.
        let w = s.points[s.seg];
        for i in 0..s.n {
            let o = s.squad[i];
            let Some(c) = cell_of(o).filter(|_| alive(o)) else {
                continue;
            };
            let d2 = dist2(c, w);
            if d2 <= LEASH * LEASH {
                continue;
            }
            let mut l = ev(s, "outside");
            l.kv("seg", s.seg as i64);
            object_line(&mut l, o);
            l.kv("dist", i64::from(probe_kit::isqrt(d2)));
            l.kv("zone", get(cell(c), Prop::Zone_Normal).unwrap_or(-1));
            emit(&l);
        }
        s.total_reissue_orders += s.reissue_orders;
        s.total_reissue_units += s.reissue_units;
        s.total_over += s.over_samples;
        s.total_alive += s.alive_samples;
        s.total_enemy_samples += s.enemy_samples;
        s.total_over_enemy += s.over_samples_enemy;
        s.total_alive_enemy += s.alive_samples_enemy;
    }

    fn finish(s: &mut State) {
        let mut alive_n = 0;
        for i in 0..s.n {
            if alive(s.squad[i]) {
                alive_n += 1;
            }
        }
        let mut line = ev(s, "end");
        line.kv("segments", s.seg as i64)
            .kv("points", s.npoints as i64);
        line.kv("squad", s.n as i64).kv("alive", alive_n as i64);
        line.kv("over_samples", s.total_over)
            .kv("alive_samples", s.total_alive);
        line.kv("enemy_samples", s.total_enemy_samples)
            .kv("over_samples_enemy", s.total_over_enemy);
        line.kv("alive_samples_enemy", s.total_alive_enemy);
        line.kv(
            "engaged_before_contact",
            i64::from(s.engaged_before_contact.count_ones()),
        );
        line.kv("reissue_orders", s.total_reissue_orders);
        line.kv("reissue_units", s.total_reissue_units);
        line.kv("money_calls", i64::from(s.kit.money_calls));
        emit(&line);
        s.phase = Phase::Done;
    }

    vera20k_sdk::on_scenario_start!(start);
    vera20k_sdk::on_frame!(tick);
    vera20k_sdk::on_events!(ON_REFUSED => on_refused);
}
