//! `probe-t12.wasm` (P0-TASKS W5; DESIGN 8.5 T12, section 6 rows 11, 31,
//! 59, 19, 36, 34, 54): seven engine-behaviour scenarios, one per game.
//!
//! The scenario is `[StateCraft] T12Item=` of the merged rules (a map copy
//! with that section, W2's route 1; `make_probe_map.py` in the run folder
//! `~/workspace/new-ai/runs/p0/w5/`).
//!
//! | Item | DESIGN row | What it does | Raw lines | What the lines settle (X8 reads them) |
//! | --- | --- | --- | --- | --- |
//! | `heli` | 11 | two Siege Choppers (SCHP) moved off the factory; command 6 (DeployMcv) on one while it hovers, 6 again after 450 frames, then a Move and 6 while it moves | `state` every 15 frames: `Deployed`, `Z`, `Layer`, `Mission`, `Moving`, type | 6 accepted or `REFUSED`; frames from 6 to `Deployed` 1 and `Layer` 2; whether a second 6 undeploys; where a moving one lands |
//! | `crush` | 31 | Chronosphere: a tank group warped onto, in turn, `T12Targets=` (default `own,building,enemy`; also `ally`): own parked units, an enemy building's cell, the densest enemy unit block, the densest ally block | `pre`/`after` object lines of both 3x3 blocks at [`WATCH_AT`], the target block's cells; `land_plan` per source tank (its cell + (dst - src)) | which occupants of the destination are `Gone` right after the arrival (and which source tanks), against their health just before |
//! | `sink` | 59 | Chronosphere with the densest enemy vehicle block (else any enemy unit block) as the source, the nearest all-water 3x3 block as the destination; again every recharge | the same lines; whether the order is refused | order accepted for enemy units; the moved units' health and `Gone` frames on water |
//! | `ivan` | 19 | three Crazy Ivans: Attack (3) an own Rhino, Attack an own power plant, ForceAttackCell (21) on the other Rhino; after 150 frames the first Rhino drives toward the enemy | `watch` every 15 frames: Ivans' `Mission`/`Target`, targets' health and `OnMap` | each order's resulting `Mission`/`Target` (dropped, moved, attacking); whether any own target loses health |
//! | `repair` | 36 | a Destroyer and a Harrier, damaged by own Grizzlies (ForceAttackCell on the unit's cell, aimed again every 45 frames if it moved) to about 60 % (or 900 frames), then Enter (25) the Naval Yard; 450 frames later a Move next to it | `repair_hp` every 30 frames: health, `Mission`, distance to the yard | health rising near the yard, per unit, and how fast |
//! | `repack` | 34, 71 | command 7 (UndeployBuilding) on the construction yard; if no MCV appears, SellBuilding (13); an MCV that comes out moves 8 cells and deploys again | `yard` lines every 15 frames (yard, MCV count, money); `REFUSED` | 7 accepted or refused (reason); what selling the yard leaves |
//! | `ally` | 54 | needs an ally (`--teams`): own Grizzlies drive to the densest ally block as soon as the kit is done and follow it while the curtain charges; Iron Curtain on that block once the curtain is ready and they are within 6 cells (or 3,000 frames after ready); from +30 they ForceAttackCell an ally vehicle in it (aimed again every 45 frames if it moved) until +1,050 (the curtain lasts 750); then the Chronosphere moves the densest ally block next to the own base | block object lines; `shot_hp` every 15 frames (target health, tank `Target`, `Mission`, distance) | the curtain accepted on ally units and its effect on them (infantry); ally health under fire with and without the curtain; the warp accepted for ally units |
//!
//! Every scenario first builds what it needs with the probe cheats
//! (`probe_kit::sim::Kit`: `AddMoney`, `IgnorePrerequisites`,
//! `InstantProduction`), keeps every control domain (native AI idle for the
//! seat), logs each refused order (`REFUSED`) and a superweapon lost before
//! its shot (`sw_lost`), and judges nothing: X8 and
//! its reviewer read the lines. Superweapons charge at their own pace
//! (Iron Curtain 5 minutes, Chronosphere 7: about 4,500 and 6,300
//! frames after the building stands), so `crush`, `sink` and `ally` need
//! about 8,000 frames per shot.
//!
//! Line format: `T12 item=<item> ev=<event> tick=<frame> key=value ...`.
#![cfg_attr(target_arch = "wasm32", no_std)]

/// Frames after a superweapon at which the watched blocks are logged. The
/// Chronosphere's units arrive between +60 and +150 (smoke: still at the
/// source at +60, at the destination by +150), so that span goes every 15.
pub const WATCH_AT: [i32; 12] = [1, 5, 15, 30, 60, 75, 90, 105, 120, 135, 150, 300];

#[cfg(target_arch = "wasm32")]
mod bot {
    use probe_common::sim::{emit, house_index, outcome, seat, status_name};
    use probe_common::{Line, Slot};
    use probe_kit::sim::*;
    use probe_kit::{Xy, densest_block, dist2, isqrt};
    use vera20k_sdk::prelude::*;
    use vera20k_sdk::{EventRecord, NO_HANDLE, get};

    use super::WATCH_AT;

    vera20k_sdk::named_actions! { ON_REFUSED = "OnRefused" => 1 }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Item {
        None,
        Heli,
        Crush,
        Sink,
        Ivan,
        Repair,
        Repack,
        Ally,
    }

    impl Item {
        fn parse(s: &str) -> Self {
            match s {
                "heli" => Self::Heli,
                "crush" => Self::Crush,
                "sink" => Self::Sink,
                "ivan" => Self::Ivan,
                "repair" => Self::Repair,
                "repack" => Self::Repack,
                "ally" => Self::Ally,
                _ => Self::None,
            }
        }

        fn name(self) -> &'static str {
            match self {
                Self::None => "none",
                Self::Heli => "heli",
                Self::Crush => "crush",
                Self::Sink => "sink",
                Self::Ivan => "ivan",
                Self::Repair => "repair",
                Self::Repack => "repack",
                Self::Ally => "ally",
            }
        }
    }

    /// Chronosphere shot targets (`crush`).
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Target {
        Own,
        Building,
        Enemy,
        Ally,
    }

    impl Target {
        fn name(self) -> &'static str {
            match self {
                Self::Own => "own",
                Self::Building => "building",
                Self::Enemy => "enemy",
                Self::Ally => "ally",
            }
        }
    }

    const MAX_GROUP: usize = 32;
    const MAX_WATCH: usize = 64;

    struct State {
        item: Item,
        kit: Kit,
        phase: u8,
        t0: i32,
        /// Groups of the scenario (handles).
        a: [i64; MAX_GROUP],
        na: usize,
        b: [i64; MAX_GROUP],
        nb: usize,
        /// Objects followed after a superweapon, and the next `WATCH_AT`.
        watch: [i64; MAX_WATCH],
        nwatch: usize,
        watch_step: usize,
        src: Xy,
        dst: Xy,
        /// `crush` targets and the next one.
        targets: [Target; 4],
        ntargets: usize,
        shot: usize,
        /// A handle the scenario follows (yard, MCV, shot vehicle).
        x: i64,
        y: i64,
        hp0: i64,
        /// The cell the last ForceAttackCell aimed at (`repair`, `ally`).
        aim: Xy,
        /// Per superweapon (0 Chronosphere, 1 Iron Curtain): granted at
        /// the last poll, and its charge then (`sw_lost`).
        sw_granted: [bool; 2],
        sw_pct: [i64; 2],
    }

    static STATE: Slot<State> = Slot::new(State {
        item: Item::None,
        kit: Kit::new("T12"),
        phase: 0,
        t0: 0,
        a: [0; MAX_GROUP],
        na: 0,
        b: [0; MAX_GROUP],
        nb: 0,
        watch: [0; MAX_WATCH],
        nwatch: 0,
        watch_step: 0,
        src: (0, 0),
        dst: (0, 0),
        targets: [Target::Own; 4],
        ntargets: 0,
        shot: 0,
        x: 0,
        y: 0,
        hp0: 0,
        aim: (0, 0),
        sw_granted: [false; 2],
        sw_pct: [0; 2],
    });

    /// `T12 item=<item> ev=<ev> tick=<now>`.
    fn ev(s: &State, name: &str) -> Line {
        let mut line = Line::new();
        line.s("T12").kw("item", s.item.name()).kw("ev", name);
        line.kv("tick", i64::from(vera20k_sdk::frame()));
        line
    }

    fn start() {
        let mut buf = [0u8; 64];
        let item = match ini("T12Item", &mut buf) {
            Ok(v) => Item::parse(v),
            Err(_) => Item::None,
        };
        let me = seat();
        STATE.with(|s| {
            s.item = item;
            let mut line = ev(s, "start");
            match me {
                Ok(h) => {
                    line.kv("index", house_index(h));
                    line.kv("side", get(h, Prop::Side).unwrap_or(-1));
                }
                Err(st) => {
                    line.kw("seat", status_name(st));
                }
            }
            let r = probe_kit::sim::refused_setup(ON_REFUSED);
            line.kw("refused_trigger", outcome(&r));
            emit(&line);
            let Ok(me) = me else { return };
            if item == Item::None {
                let mut l = ev(s, "no_item");
                l.s(" need=[StateCraft]_T12Item=heli|crush|sink|ivan|repair|repack|ally");
                emit(&l);
                return;
            }
            plan(s);
            if matches!(item, Item::Sink) {
                let (cells, blocks) = scan_water_blocks();
                let mut l = ev(s, "water");
                l.kv("cells", cells as i64).kv("blocks", blocks as i64);
                emit(&l);
            }
            if item == Item::Crush {
                read_targets(s);
            }
            s.kit.start(me);
        });
    }

    fn plan(s: &mut State) {
        let k = &mut s.kit;
        match s.item {
            Item::None => {}
            Item::Heli => {
                k.build("NAPOWR");
                k.build("NAPOWR");
                k.build("NAWEAP");
                k.unit("SCHP", K_VEHICLE, 2);
            }
            Item::Crush => {
                for _ in 0..4 {
                    k.build("GAPOWR");
                }
                k.build("GAPILE");
                k.build("GAWEAP");
                k.build("GACSPH");
                k.unit("MTNK", K_VEHICLE, 6);
                k.unit("E1", K_INFANTRY, 6);
            }
            Item::Sink => {
                for _ in 0..4 {
                    k.build("GAPOWR");
                }
                k.build("GACSPH");
            }
            Item::Ivan => {
                k.build("NAPOWR");
                k.build("NAPOWR");
                k.build("NAHAND");
                k.build("NAWEAP");
                k.unit("IVAN", K_INFANTRY, 3);
                k.unit("HTNK", K_VEHICLE, 2);
            }
            Item::Repair => {
                for _ in 0..3 {
                    k.build("GAPOWR");
                }
                k.build("GAWEAP");
                k.build("GAYARD");
                k.build("GAAIRC");
                k.unit("DEST", K_NAVAL, 1);
                k.unit("ORCA", K_AIRCRAFT, 1);
                k.unit("MTNK", K_VEHICLE, 4);
            }
            Item::Repack => {
                k.build("NAPOWR");
            }
            Item::Ally => {
                for _ in 0..5 {
                    k.build("GAPOWR");
                }
                k.build("GAWEAP");
                k.build("GACSPH");
                k.build("NAIRON");
                k.unit("MTNK", K_VEHICLE, 4);
            }
        }
    }

    fn read_targets(s: &mut State) {
        let mut buf = [0u8; 64];
        let raw = match vera20k_sdk::Rules::get("StateCraft", "T12Targets", &mut buf) {
            Ok(v) => v,
            Err(_) => "own,building,enemy",
        };
        s.ntargets = 0;
        for word in raw.split([',', ' ']) {
            let t = match word.trim() {
                "own" => Target::Own,
                "building" => Target::Building,
                "enemy" => Target::Enemy,
                "ally" => Target::Ally,
                _ => continue,
            };
            if s.ntargets < s.targets.len() {
                s.targets[s.ntargets] = t;
                s.ntargets += 1;
            }
        }
        let mut line = ev(s, "targets");
        line.kv("n", s.ntargets as i64).kw("raw", raw);
        emit(&line);
    }

    fn tick() {
        let now = vera20k_sdk::frame();
        STATE.with(|s| {
            if s.item == Item::None || s.kit.me.is_none() {
                return;
            }
            s.kit.step(now);
            if !s.kit.done() {
                return;
            }
            match s.item {
                Item::None => {}
                Item::Heli => heli(s, now),
                Item::Crush => crush(s, now),
                Item::Sink => sink(s, now),
                Item::Ivan => ivan(s, now),
                Item::Repair => repair(s, now),
                Item::Repack => repack(s, now),
                Item::Ally => ally(s, now),
            }
        });
    }

    fn on_refused(rec: &EventRecord) {
        STATE.with(|s| {
            if !s.kit.me.is_none() {
                refused_line("T12", rec, s.kit.me);
            }
        });
    }

    // ------------------------------------------------------- helpers

    fn group(me: House, name: &str, out: &mut [i64]) -> usize {
        own_of_type(me, ty(name), out)
    }

    fn technos(raw: &[i64], out: &mut [Techno; MAX_GROUP]) -> usize {
        let n = raw.len().min(MAX_GROUP);
        for i in 0..n {
            out[i] = Techno(raw[i]);
        }
        n
    }

    /// Sends `o` built for `units` and logs `ev=order`.
    fn send(s: &State, what: &str, units: &[i64], make: impl Fn(&[Techno]) -> Order) {
        let mut t = [Techno(NO_HANDLE); MAX_GROUP];
        let n = technos(units, &mut t);
        let o = make(&t[..n]);
        let r = order(s.kit.me, &o);
        let mut line = ev(s, "order");
        line.kw("what", what)
            .kv("cmd", o.command as i32 as i64)
            .kv("units", n as i64);
        if n > 0 {
            line.kv("first", units[0]);
        }
        if o.target != 0 {
            line.kv("target", o.target);
        }
        line.kw("order", r);
        emit(&line);
    }

    /// The object line `ev=<name> <object line>` with extra fields.
    fn obj_ev(s: &State, name: &str, obj: i64) -> Line {
        let mut line = ev(s, name);
        object_line(&mut line, obj);
        line
    }

    /// A passable (track), unobstructed cell between `lo` and `hi` cells
    /// from `center` (`hi` at most 20), at least `apart` cells from every
    /// cell of `avoid`, preferring one whose 3x3 block is all such cells.
    /// One cell `find`; the block test reads a local grid, not the engine.
    fn open_cell(center: Xy, lo: i32, hi: i32, avoid: &[Xy], apart: i32) -> Option<Xy> {
        const R: i32 = 22;
        const W: i32 = 2 * R + 1;
        let hi = hi.min(20);
        let mut grid = [false; (W * W) as usize];
        let at_grid = |p: Xy| -> Option<usize> {
            let gx = p.0 - center.0 + R;
            let gy = p.1 - center.1 + R;
            (gx >= 0 && gy >= 0 && gx < W && gy < W).then_some((gy * W + gx) as usize)
        };
        let mut find = Find::cells()
            .near(cell(center), (hi + 1) * 256)
            .where_prop(Prop::Passable_Track, Op::Eq, 1)
            .where_prop(Prop::Obstructed, Op::Eq, 0);
        let mut cells = [0i64; 64];
        let mut after = 0;
        for _ in 0..64 {
            let Ok((n, next)) = find.page(&mut cells, after) else {
                break;
            };
            for &c in &cells[..n] {
                if let Some(i) = at_grid(xy(c)) {
                    grid[i] = true;
                }
            }
            if next == 0 {
                break;
            }
            after = next;
        }
        let free = |p: Xy| at_grid(p).is_some_and(|i| grid[i]);
        // Squared distances only; the block test runs only for a cell that
        // could beat the best so far (wasm instructions count as ops).
        let want2 = ((lo + hi) / 2) * ((lo + hi) / 2);
        let (lo2, hi2) = (lo * lo, hi * hi);
        let mut best: Option<(i32, Xy)> = None;
        for gy in (R - hi)..=(R + hi) {
            for gx in (R - hi)..=(R + hi) {
                if !grid[(gy * W + gx) as usize] {
                    continue;
                }
                let at = (center.0 + gx - R, center.1 + gy - R);
                let d2 = dist2(at, center);
                if d2 < lo2 || d2 > hi2 {
                    continue;
                }
                let near = (d2 - want2).abs();
                if best.is_some_and(|(b, _)| near >= b) {
                    continue;
                }
                if avoid.iter().any(|&a| dist2(a, at) < apart * apart) {
                    continue;
                }
                let open = (-1..=1).all(|dy| (-1..=1).all(|dx| free((at.0 + dx, at.1 + dy))));
                let score = near + if open { 0 } else { 100_000 };
                if best.is_none_or(|(b, _)| score < b) {
                    best = Some((score, at));
                }
            }
        }
        best.map(|(_, at)| at)
    }

    /// The densest 3x3 block of the objects in `objs` (their cells).
    fn densest(objs: &[i64]) -> Option<(Xy, usize)> {
        let mut pts = [(0i32, 0i32); 64];
        let mut n = 0;
        for &o in objs {
            if let Some(at) = cell_of(o)
                && n < pts.len()
            {
                pts[n] = at;
                n += 1;
            }
        }
        densest_block(&pts[..n])
    }

    /// Fills the watch list from the objects of the blocks around `src`
    /// and `dst` and logs them (`<tag>_src`, `<tag>_dst`) with the
    /// destination cells.
    fn snapshot(s: &mut State, tag: &str) {
        let mut objs = [0i64; 32];
        s.nwatch = 0;
        for (center, suffix) in [(s.src, "src"), (s.dst, "dst")] {
            let n = block_objects(center, &mut objs);
            for &o in &objs[..n] {
                if s.nwatch < MAX_WATCH && !s.watch[..s.nwatch].contains(&o) {
                    s.watch[s.nwatch] = o;
                    s.nwatch += 1;
                }
                let mut line = obj_ev(s, tag, o);
                line.kw("block", suffix);
                emit(&line);
            }
            let mut line = ev(s, tag);
            line.kw("block", suffix)
                .kv("x", center.0 as i64)
                .kv("y", center.1 as i64);
            line.kv("objects", n as i64);
            emit(&line);
        }
        log_block_cells("T12 cells", s.dst);
        s.watch_step = 0;
    }

    /// Object lines of the watch list at the `WATCH_AT` frames after `t0`;
    /// `true` once the last is written.
    fn follow(s: &mut State, now: i32) -> bool {
        if s.watch_step >= WATCH_AT.len() {
            return true;
        }
        if now - s.t0 < WATCH_AT[s.watch_step] {
            return false;
        }
        let dt = i64::from(now - s.t0);
        for i in 0..s.nwatch {
            let mut line = obj_ev(s, "after", s.watch[i]);
            line.kv("dt", dt);
            line.kv(
                "in_src",
                i64::from(cell_of(s.watch[i]).is_some_and(|c| probe_kit::in_block(s.src, c))),
            );
            line.kv(
                "in_dst",
                i64::from(cell_of(s.watch[i]).is_some_and(|c| probe_kit::in_block(s.dst, c))),
            );
            emit(&line);
        }
        s.watch_step += 1;
        s.watch_step >= WATCH_AT.len()
    }

    /// Polls superweapon `name`: `true` when ready; a `charge` line every
    /// 900 frames; `sw_lost` once when a granted one is no longer granted
    /// (its building destroyed or captured).
    fn sw_ready(s: &mut State, name: &str, now: i32) -> bool {
        let (granted, ready, pct) = sw_state(s.kit.me, sw_type(name));
        let k = usize::from(name.starts_with("Iron"));
        if granted {
            s.sw_granted[k] = true;
            s.sw_pct[k] = pct;
        } else if s.sw_granted[k] {
            s.sw_granted[k] = false;
            let mut line = ev(s, "sw_lost");
            line.kw("sw", name).kv("last_pct", s.sw_pct[k]);
            emit(&line);
        }
        if now % 900 == 0 {
            let mut line = ev(s, "charge");
            line.kw("sw", name)
                .kv("granted", i64::from(granted))
                .kv("ready", ready);
            line.kv("pct", pct);
            emit(&line);
        }
        granted && ready == 1
    }

    fn launch(s: &State, name: &str, at: Xy) {
        let t = sw_type(name);
        let r = order(s.kit.me, &Order::launch_super_weapon(t, cell(at)));
        let mut line = ev(s, "launch");
        line.kw("sw", name)
            .kv("x", at.0 as i64)
            .kv("y", at.1 as i64)
            .kw("order", r);
        line.kv("type_id", i64::from(t.id()));
        emit(&line);
    }

    fn end(s: &mut State, why: &str) {
        let line = {
            let mut l = ev(s, "end");
            l.kw("why", why);
            l
        };
        emit(&line);
        s.phase = 250;
    }

    // ------------------------------------------------------------ heli

    /// 0: both choppers move off the factory (command 6 is ignored on a
    /// WeaponsFactory cell); 1: once there, 6 on the first; 2: 6 again
    /// after 450 frames; 3: a Move and, 30 frames later, 6 while it moves.
    fn heli(s: &mut State, now: i32) {
        let me = s.kit.me;
        let dt = now - s.t0;
        match s.phase {
            0 => {
                s.na = group(me, "SCHP", &mut s.a);
                if s.na < 1 {
                    return end(s, "no_schp");
                }
                let home = s.kit.home;
                let Some(to) = open_cell(home, 8, 12, &[], 0) else {
                    return end(s, "no_cell");
                };
                s.dst = to;
                let a = s.a;
                let na = s.na.min(2);
                send(s, "move_off_factory", &a[..na], |u| {
                    Order::move_to(u, cell(to))
                });
                s.phase = 1;
                s.t0 = now;
            }
            1 => {
                if dt % 15 == 0 {
                    heli_state(s);
                }
                let a0 = s.a[0];
                // A hovering jumpjet reads `Moving` 1: arrival by distance.
                let there = cell_of(a0).is_some_and(|c| dist2(c, s.dst) <= 9);
                if (there && dt >= 60) || dt >= 600 {
                    heli_state(s);
                    send(s, "deploy", &[a0], |u| Order::deploy_mcv(u));
                    s.phase = 2;
                    s.t0 = now;
                }
            }
            2 => {
                if dt % 15 == 0 {
                    heli_state(s);
                }
                if dt >= 450 {
                    let a0 = s.a[0];
                    send(s, "deploy_again", &[a0], |u| Order::deploy_mcv(u));
                    s.phase = 3;
                    s.t0 = now;
                }
            }
            3 => {
                if dt % 15 == 0 {
                    heli_state(s);
                }
                if dt >= 300 {
                    let home = s.kit.home;
                    let from = s.dst;
                    let to = open_cell(home, 8, 14, &[from], 7).unwrap_or(home);
                    s.dst = to;
                    let a0 = s.a[0];
                    send(s, "move", &[a0], |u| Order::move_to(u, cell(to)));
                    s.phase = 4;
                    s.t0 = now;
                }
            }
            4 => {
                if dt == 30 {
                    let a0 = s.a[0];
                    send(s, "deploy_moving", &[a0], |u| Order::deploy_mcv(u));
                }
                if dt % 15 == 0 {
                    heli_state(s);
                }
                if dt >= 450 {
                    end(s, "done");
                }
            }
            _ => {}
        }
    }

    fn heli_state(s: &State) {
        for i in 0..s.na.min(2) {
            let o = s.a[i];
            let mut line = obj_ev(s, "state", o);
            line.kv("unit", i as i64);
            line.kv("deployed", get(Techno(o), Prop::Deployed).unwrap_or(-1));
            line.kv("z", get(Techno(o), Prop::Z).unwrap_or(-1));
            line.kv("layer", get(Techno(o), Prop::Layer).unwrap_or(-1));
            line.kv("moving", get(Techno(o), Prop::Moving).unwrap_or(-1));
            line.kv("target", get(Techno(o), Prop::Target).unwrap_or(-1));
            emit(&line);
        }
    }

    // ----------------------------------------------- crush, sink, ally

    /// Phases of one Chronosphere shot: 0 pick, 1 gather, 2 charge,
    /// 3 warp, 4 watch.
    fn crush(s: &mut State, now: i32) {
        let me = s.kit.me;
        if s.phase == 0 {
            if s.shot >= s.ntargets {
                return end(s, "targets_done");
            }
            // Source group: up to 3 living Grizzlies (else any own tank or
            // infantry); victims for `own`: the rest.
            let mut tanks = [0i64; 32];
            let nt = group(me, "MTNK", &mut tanks);
            let mut gis = [0i64; 32];
            let ng = group(me, "E1", &mut gis);
            s.na = 0;
            s.nb = 0;
            for &t in &tanks[..nt] {
                if s.na < 3 {
                    s.a[s.na] = t;
                    s.na += 1;
                } else if s.nb < MAX_GROUP {
                    s.b[s.nb] = t;
                    s.nb += 1;
                }
            }
            for &g in &gis[..ng] {
                if s.na == 0 {
                    s.a[0] = g;
                    s.na = 1;
                } else if s.nb < MAX_GROUP {
                    s.b[s.nb] = g;
                    s.nb += 1;
                }
            }
            let home = s.kit.home;
            let Some(src) = open_cell(home, 5, 8, &[], 0) else {
                return end(s, "no_source_cell");
            };
            s.src = src;
            let target = s.targets[s.shot];
            let dst = match target {
                Target::Own => {
                    let d = open_cell(home, 9, 13, &[src], 7);
                    if let Some(d) = d {
                        let b = s.b;
                        let nb = s.nb;
                        send(s, "victims_to_dst", &b[..nb], |u| {
                            Order::move_to(u, cell(d))
                        });
                    }
                    d
                }
                Target::Building => {
                    let mut objs = [0i64; 64];
                    let n = related(me, 2, 3, &mut objs);
                    let mut best: Option<(i32, Xy)> = None;
                    for &o in &objs[..n] {
                        if let Some(at) = cell_of(o) {
                            let d = dist2(at, home);
                            if best.is_none_or(|(b, _)| d < b) {
                                best = Some((d, at));
                            }
                        }
                    }
                    best.map(|(_, at)| at)
                }
                Target::Enemy | Target::Ally => {
                    let rel = if target == Target::Enemy { 2 } else { 1 };
                    let mut objs = [0i64; 128];
                    let mut n = related(me, rel, 1, &mut objs);
                    n += related(me, rel, 0, &mut objs[n..]);
                    densest(&objs[..n]).map(|(at, _)| at)
                }
            };
            let mut line = ev(s, "shot_plan");
            line.kv("shot", s.shot as i64).kw("target", target.name());
            line.kv("src_x", src.0 as i64).kv("src_y", src.1 as i64);
            line.kv("source_units", s.na as i64)
                .kv("victims", s.nb as i64);
            match dst {
                Some(d) => {
                    line.kv("dst_x", d.0 as i64).kv("dst_y", d.1 as i64);
                }
                None => {
                    line.kw("dst", "none");
                }
            }
            emit(&line);
            let Some(dst) = dst else {
                s.shot += 1;
                return;
            };
            s.dst = dst;
            let a = s.a;
            let na = s.na;
            send(s, "source_to_src", &a[..na], |u| {
                Order::move_to(u, cell(src))
            });
            s.phase = 1;
            s.t0 = now;
            return;
        }
        if s.phase == 1 && now - s.t0 >= 300 {
            s.phase = 2;
        }
        if s.phase == 2 && sw_ready(s, "ChronoSphereSpecial", now) {
            // Re-aim at moving targets: enemy and ally blocks right now.
            let target = s.targets[s.shot];
            if matches!(target, Target::Enemy | Target::Ally) {
                let rel = if target == Target::Enemy { 2 } else { 1 };
                let mut objs = [0i64; 128];
                let mut n = related(s.kit.me, rel, 1, &mut objs);
                n += related(s.kit.me, rel, 0, &mut objs[n..]);
                if let Some((at, _)) = densest(&objs[..n]) {
                    s.dst = at;
                }
            }
            snapshot(s, "pre");
            land_plan(s);
            let src = s.src;
            launch(s, "ChronoSphereSpecial", src);
            s.phase = 3;
            s.t0 = now;
            return;
        }
        if s.phase == 3 && now - s.t0 >= 2 {
            let dst = s.dst;
            launch(s, "ChronoWarpSpecial", dst);
            s.phase = 4;
            s.t0 = now;
            return;
        }
        if s.phase == 4 && follow(s, now) {
            s.shot += 1;
            s.phase = 0;
        }
    }

    /// `land_plan` per source tank: its cell, whether it stands in the
    /// source block (only those are warped), and its landing cell = its
    /// cell + (`dst` - `src`) (W5 review S3).
    fn land_plan(s: &State) {
        let off = (s.dst.0 - s.src.0, s.dst.1 - s.src.1);
        for i in 0..s.na {
            let o = s.a[i];
            let mut line = ev(s, "land_plan");
            line.kv("obj", o);
            match cell_of(o) {
                Some(at) => {
                    line.kv("x", at.0 as i64).kv("y", at.1 as i64);
                    line.kv("in_src", i64::from(probe_kit::in_block(s.src, at)));
                    line.kv("land_x", (at.0 + off.0) as i64)
                        .kv("land_y", (at.1 + off.1) as i64);
                }
                None => {
                    line.kw("cell", "none");
                }
            }
            emit(&line);
        }
    }

    /// ForceAttackCell (21) by group `a` on `v`'s cell when it is not the
    /// cell aimed at last (the first time, or `v` moved); returns whether
    /// an order went out. A cell target is never "allied", so unlike Attack
    /// (3) on an own or ally object a computer house keeps it (W5 review
    /// section 2).
    fn aim_at(s: &mut State, what: &str, v: i64, first: bool) -> bool {
        let Some(at) = cell_of(v) else {
            return false;
        };
        if !first && at == s.aim {
            return false;
        }
        s.aim = at;
        let a = s.a;
        let na = s.na;
        send(s, what, &a[..na], |u| {
            Order::new(Command::ForceAttackCell, cell(at).0, 0, u)
        });
        true
    }

    fn sink(s: &mut State, now: i32) {
        let me = s.kit.me;
        match s.phase {
            0 => {
                if !sw_ready(s, "ChronoSphereSpecial", now) {
                    return;
                }
                let mut objs = [0i64; 128];
                let mut n = related(me, 2, 1, &mut objs);
                let mut kind = "vehicles";
                if n == 0 {
                    n = related(me, 2, 0, &mut objs);
                    kind = "infantry";
                }
                let Some((src, count)) = densest(&objs[..n]) else {
                    if now % 900 == 0 {
                        let line = ev(s, "no_enemy_units");
                        emit(&line);
                    }
                    return;
                };
                let Some(dst) = water_block_near(src) else {
                    return end(s, "no_water_block");
                };
                s.src = src;
                s.dst = dst;
                let mut line = ev(s, "shot_plan");
                line.kv("shot", s.shot as i64)
                    .kw("source", kind)
                    .kv("in_block", count as i64);
                line.kv("src_x", src.0 as i64).kv("src_y", src.1 as i64);
                line.kv("dst_x", dst.0 as i64).kv("dst_y", dst.1 as i64);
                line.kv("dist", i64::from(isqrt(dist2(src, dst))));
                emit(&line);
                snapshot(s, "pre");
                launch(s, "ChronoSphereSpecial", src);
                s.phase = 1;
                s.t0 = now;
            }
            1 if now - s.t0 >= 2 => {
                let dst = s.dst;
                launch(s, "ChronoWarpSpecial", dst);
                s.phase = 2;
                s.t0 = now;
            }
            2 => {
                if follow(s, now) {
                    s.shot += 1;
                    s.phase = 0;
                }
            }
            _ => {}
        }
    }

    /// The densest 3x3 block of living ally vehicles and infantry.
    fn ally_block(me: House) -> Option<(Xy, usize)> {
        let mut objs = [0i64; 128];
        let mut n = related(me, 1, 1, &mut objs);
        n += related(me, 1, 0, &mut objs[n..]);
        densest(&objs[..n])
    }

    /// Sends the tanks to the densest ally block again if it moved more
    /// than 3 cells (`tanks_follow_ally`).
    fn follow_ally(s: &mut State, _now: i32) {
        let Some((at, _)) = ally_block(s.kit.me) else {
            return;
        };
        if dist2(at, s.dst) <= 9 {
            return;
        }
        s.dst = at;
        s.na = group(s.kit.me, "MTNK", &mut s.a);
        let a = s.a;
        let na = s.na;
        send(s, "tanks_follow_ally", &a[..na], |u| {
            Order::move_to(u, cell(at))
        });
    }

    fn ally(s: &mut State, now: i32) {
        let me = s.kit.me;
        match s.phase {
            0 => {
                let ally = first_house(me, 1);
                let mut line = ev(s, "ally");
                line.kv(
                    "house",
                    if ally.is_none() {
                        -1
                    } else {
                        house_index(ally)
                    },
                );
                emit(&line);
                if ally.is_none() {
                    return end(s, "no_ally_needs_teams");
                }
                s.phase = 1;
            }
            // Own Grizzlies drive to the densest ally block at once and
            // follow it (every 300 frames) while the Iron Curtain charges,
            // so they are next to it when the curtain goes up (W5 review
            // S1: waiting for the charge first left them about 285 frames
            // of the curtain).
            1 => {
                let Some((at, _)) = ally_block(me) else {
                    if now % 900 == 0 {
                        let line = ev(s, "no_ally_units");
                        emit(&line);
                    }
                    return;
                };
                s.dst = at;
                s.na = group(me, "MTNK", &mut s.a);
                let a = s.a;
                let na = s.na;
                send(s, "tanks_to_ally", &a[..na], |u| {
                    Order::move_to(u, cell(at))
                });
                s.y = -1;
                s.phase = 7;
                s.t0 = now;
            }
            // Curtain ready: the densest ally block of that moment once the
            // first tank is within 6 cells of it (checked every 15 frames;
            // after 3,000 frames without that, curtained anyway with
            // `tanks_near=0`).
            7 => {
                let ready = sw_ready(s, "IronCurtainSpecial", now);
                if !ready {
                    if (now - s.t0) % 300 == 0 {
                        follow_ally(s, now);
                    }
                    return;
                }
                if s.y < 0 {
                    s.y = i64::from(now);
                }
                let waited = now - s.y as i32;
                if waited % 15 != 0 {
                    return;
                }
                let Some((at, count)) = ally_block(me) else {
                    return end(s, "ally_units_gone");
                };
                let tank_d2 = if s.na > 0 {
                    cell_of(s.a[0]).map_or(i32::MAX, |c| dist2(c, at))
                } else {
                    i32::MAX
                };
                let near = tank_d2 <= 36;
                if !near && waited < 3000 {
                    if waited % 300 == 0 {
                        follow_ally(s, now);
                    }
                    return;
                }
                s.src = at;
                s.dst = at;
                let mut line = ev(s, "curtain_plan");
                line.kv("x", at.0 as i64)
                    .kv("y", at.1 as i64)
                    .kv("in_block", count as i64);
                line.kv("tanks_near", i64::from(near))
                    .kv("waited", i64::from(waited));
                line.kv(
                    "tank_dist",
                    if tank_d2 == i32::MAX {
                        -1
                    } else {
                        i64::from(isqrt(tank_d2))
                    },
                );
                emit(&line);
                snapshot(s, "pre_curtain");
                launch(s, "IronCurtainSpecial", at);
                s.phase = 2;
                s.t0 = now;
            }
            // Follow the block; at +30 own Grizzlies fire on one curtained
            // ally vehicle with ForceAttackCell on its cell (Attack (3) on
            // an ally is dropped by a computer house, review section 2),
            // aimed again every 45 frames if it moved; they keep firing
            // past the curtain's 750 frames ([CombatDamage]
            // IronCurtainDuration) to +1050, the uncurtained control.
            2 => {
                let dt = now - s.t0;
                let followed = follow(s, now);
                if dt == 30 {
                    let mut veh = NO_HANDLE;
                    for i in 0..s.nwatch {
                        let o = s.watch[i];
                        if owner_index(o) != house_index(me)
                            && get(Techno(o), Prop::Category).unwrap_or(-1) == 1
                            && alive(o)
                        {
                            veh = o;
                            break;
                        }
                    }
                    s.x = veh;
                    s.na = group(me, "MTNK", &mut s.a);
                    if veh != NO_HANDLE && s.na > 0 {
                        s.hp0 = get(Techno(veh), Prop::Health).unwrap_or(-1);
                        aim_at(s, "force_fire_ally", veh, true);
                    } else {
                        s.x = NO_HANDLE;
                        let mut line = ev(s, "no_shot");
                        line.kv("vehicle", veh).kv("tanks", s.na as i64);
                        emit(&line);
                    }
                }
                if dt > 30 && dt < 1050 && s.x != NO_HANDLE && (dt - 30) % 45 == 0 && alive(s.x) {
                    let v = s.x;
                    aim_at(s, "force_fire_ally_again", v, false);
                }
                if dt > 30 && s.x != NO_HANDLE && dt % 15 == 0 {
                    let mut line = obj_ev(s, "shot_hp", s.x);
                    line.kv("dt", i64::from(dt)).kv("hp0", s.hp0);
                    line.kv(
                        "tank_target",
                        get(Techno(s.a[0]), Prop::Target).unwrap_or(-1),
                    );
                    line.kv(
                        "tank_mission",
                        get(Techno(s.a[0]), Prop::Mission).unwrap_or(-1),
                    );
                    let tank_d = match (cell_of(s.a[0]), cell_of(s.x)) {
                        (Some(t), Some(v)) => i64::from(isqrt(dist2(t, v))),
                        _ => -1,
                    };
                    line.kv("tank_dist", tank_d);
                    emit(&line);
                }
                if followed && dt >= 1050 {
                    if s.na > 0 {
                        let a = s.a;
                        let na = s.na;
                        send(s, "stop", &a[..na], |u| Order::stop(u));
                    }
                    s.phase = 4;
                }
            }
            // Chronosphere: the densest ally block to the own base.
            4 => {
                if !sw_ready(s, "ChronoSphereSpecial", now) {
                    return;
                }
                let mut objs = [0i64; 128];
                let mut n = related(me, 1, 1, &mut objs);
                n += related(me, 1, 0, &mut objs[n..]);
                let Some((src, count)) = densest(&objs[..n]) else {
                    return;
                };
                let home = s.kit.home;
                let Some(dst) = open_cell(home, 8, 12, &[], 0) else {
                    return end(s, "no_dst_cell");
                };
                s.src = src;
                s.dst = dst;
                let mut line = ev(s, "warp_plan");
                line.kv("src_x", src.0 as i64)
                    .kv("src_y", src.1 as i64)
                    .kv("in_block", count as i64);
                line.kv("dst_x", dst.0 as i64).kv("dst_y", dst.1 as i64);
                emit(&line);
                snapshot(s, "pre_warp");
                launch(s, "ChronoSphereSpecial", src);
                s.phase = 5;
                s.t0 = now;
            }
            5 if now - s.t0 >= 2 => {
                let dst = s.dst;
                launch(s, "ChronoWarpSpecial", dst);
                s.phase = 6;
                s.t0 = now;
            }
            6 => {
                if follow(s, now) {
                    end(s, "done");
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------ ivan

    fn ivan(s: &mut State, now: i32) {
        let me = s.kit.me;
        match s.phase {
            0 => {
                s.na = group(me, "IVAN", &mut s.a);
                s.nb = group(me, "HTNK", &mut s.b);
                let mut pp = [0i64; 4];
                let npp = group(me, "NAPOWR", &mut pp);
                if s.na < 3 || s.nb < 2 || npp == 0 {
                    return end(s, "missing_units");
                }
                s.x = pp[0];
                let (i0, i1, i2) = (s.a[0], s.a[1], s.a[2]);
                let (t0, t1) = (s.b[0], s.b[1]);
                send(s, "ivan_attack_own_tank", &[i0], |u| {
                    Order::attack(u, Techno(t0))
                });
                let p = s.x;
                send(s, "ivan_attack_own_building", &[i1], |u| {
                    Order::attack(u, Techno(p))
                });
                if let Some(at) = cell_of(t1) {
                    send(s, "ivan_force_cell_own_tank", &[i2], |u| {
                        Order::new(Command::ForceAttackCell, cell(at).0, 0, u)
                    });
                }
                s.phase = 1;
                s.t0 = now;
            }
            1 => {
                let dt = now - s.t0;
                if dt % 15 == 0 {
                    for i in 0..3 {
                        let o = s.a[i];
                        let mut line = obj_ev(s, "watch_ivan", o);
                        line.kv("ivan", i as i64).kv("dt", i64::from(dt));
                        line.kv("target", get(Techno(o), Prop::Target).unwrap_or(-1));
                        emit(&line);
                    }
                    for (i, o) in [(0, s.b[0]), (1, s.b[1]), (2, s.x)] {
                        let mut line = obj_ev(s, "watch_target", o);
                        line.kv("target_no", i).kv("dt", i64::from(dt));
                        emit(&line);
                    }
                }
                if dt == 150 {
                    let enemy = yard_of(first_house(me, 2));
                    let home = s.kit.home;
                    let toward = cell_of(enemy).map_or(home, |e| {
                        let d = isqrt(dist2(e, home)).max(1);
                        (
                            home.0 + (e.0 - home.0) * 12 / d,
                            home.1 + (e.1 - home.1) * 12 / d,
                        )
                    });
                    let t0 = s.b[0];
                    send(s, "bombed_tank_toward_enemy", &[t0], |u| {
                        Order::move_to(u, cell(toward))
                    });
                }
                if dt >= 900 {
                    end(s, "done");
                }
            }
            _ => {}
        }
    }

    // ---------------------------------------------------------- repair

    fn repair(s: &mut State, now: i32) {
        let me = s.kit.me;
        match s.phase {
            0 => {
                let mut d = [0i64; 4];
                let mut o = [0i64; 4];
                let mut y = [0i64; 4];
                if group(me, "DEST", &mut d) == 0
                    || group(me, "ORCA", &mut o) == 0
                    || group(me, "GAYARD", &mut y) == 0
                {
                    return end(s, "missing_units");
                }
                s.b[0] = d[0];
                s.b[1] = o[0];
                s.nb = 2;
                s.x = y[0];
                s.na = group(me, "MTNK", &mut s.a);
                let mut line = obj_ev(s, "naval_yard", s.x);
                line.kv("tanks", s.na as i64);
                emit(&line);
                s.y = 0;
                s.phase = 1;
            }
            // Damage the destroyer (y = 0), then the Harrier (y = 1).
            1 => {
                let v = s.b[s.y as usize];
                let what = if s.y == 0 {
                    "damage_destroyer"
                } else {
                    "damage_harrier"
                };
                // ForceAttackCell from the start: Attack (3) on an own unit
                // is dropped by a computer house (W5 review section 2, S2).
                if !aim_at(s, what, v, true) {
                    let a = s.a;
                    let na = s.na;
                    send(s, what, &a[..na], |u| Order::attack(u, Techno(v)));
                }
                s.hp0 = get(Techno(v), Prop::Health).unwrap_or(-1);
                s.phase = 2;
                s.t0 = now;
            }
            2 => {
                let v = s.b[s.y as usize];
                let dt = now - s.t0;
                let hp = get(Techno(v), Prop::Health).unwrap_or(-1);
                let full = get(Techno(v), Prop::Strength).unwrap_or(0).max(1);
                if dt % 15 == 0 {
                    let mut line = obj_ev(s, "damage_hp", v);
                    line.kv("dt", i64::from(dt)).kv("strength", full);
                    emit(&line);
                }
                // Aim again when the unit moved off the cell (a hit ship
                // shifts; the tanks would keep shelling the old cell).
                if dt > 0 && dt % 45 == 0 && hp > 0 {
                    aim_at(s, "force_fire_cell_again", v, false);
                }
                if hp * 100 <= full * 60 || dt >= 900 || hp <= 0 {
                    let a = s.a;
                    let na = s.na;
                    send(s, "stop_tanks", &a[..na], |u| Order::stop(u));
                    let mut line = obj_ev(s, "damaged", v);
                    line.kv("dt", i64::from(dt)).kv("strength", full);
                    emit(&line);
                    if s.y == 0 {
                        s.y = 1;
                        s.phase = 1;
                    } else {
                        s.phase = 3;
                    }
                }
            }
            3 => {
                let yard = s.x;
                for i in 0..2 {
                    let v = s.b[i];
                    let what = if i == 0 {
                        "destroyer_enter_yard"
                    } else {
                        "harrier_enter_yard"
                    };
                    send(s, what, &[v], |u| Order::new(Command::Enter, yard, 0, u));
                }
                s.phase = 4;
                s.t0 = now;
            }
            4 => {
                let dt = now - s.t0;
                let yard_at = cell_of(s.x).unwrap_or((0, 0));
                if dt % 30 == 0 {
                    for i in 0..2 {
                        let v = s.b[i];
                        let mut line = obj_ev(s, "repair_hp", v);
                        line.kw("unit", if i == 0 { "destroyer" } else { "harrier" });
                        line.kv("dt", i64::from(dt));
                        line.kv(
                            "dist_yard",
                            i64::from(cell_of(v).map_or(-1, |c| isqrt(dist2(c, yard_at)))),
                        );
                        emit(&line);
                    }
                }
                if dt == 450 {
                    for i in 0..2 {
                        let v = s.b[i];
                        let what = if i == 0 {
                            "destroyer_move_yard"
                        } else {
                            "harrier_move_yard"
                        };
                        send(s, what, &[v], |u| Order::move_to(u, cell(yard_at)));
                    }
                }
                if dt >= 1200 {
                    end(s, "done");
                }
            }
            _ => {}
        }
    }

    // ---------------------------------------------------------- repack

    /// 0: wait for the yard to idle; 1: command 7; 2: watch, and if no
    /// MCV comes out, sell the yard (13, the player's repack click: SetRally
    /// then SellBuilding); 3: watch; 4: the MCV moves; 5: it deploys.
    fn repack(s: &mut State, now: i32) {
        let me = s.kit.me;
        let dt = now - s.t0;
        match s.phase {
            0 => {
                s.x = s.kit.yard;
                s.phase = 1;
                s.t0 = now;
            }
            1 if dt >= 120 => {
                let yard = s.x;
                let line = obj_ev(s, "yard_before", yard);
                emit(&line);
                send(s, "undeploy_yard", &[yard], |u| {
                    Order::new(Command::UndeployBuilding, 0, 0, u)
                });
                s.phase = 2;
                s.t0 = now;
            }
            2 | 3 => {
                let mut mcvs = [0i64; 4];
                let n = own_mcvs(me, &mut mcvs);
                if dt % 15 == 0 {
                    let mut line = obj_ev(s, "yard", s.x);
                    line.kv("dt", i64::from(dt)).kv("mcvs", n as i64);
                    line.kv("money", me.money().unwrap_or(-1));
                    if n > 0 {
                        line.kv("mcv", mcvs[0]);
                    }
                    emit(&line);
                }
                if n > 0 && dt >= 30 {
                    s.y = mcvs[0];
                    let home = s.kit.home;
                    let to = open_cell(home, 7, 10, &[], 0).unwrap_or(home);
                    s.dst = to;
                    let m = s.y;
                    let mut line = obj_ev(s, "mcv_out", m);
                    line.kw("via", if s.phase == 2 { "undeploy" } else { "sell" });
                    emit(&line);
                    send(s, "mcv_move", &[m], |u| Order::move_to(u, cell(to)));
                    s.phase = 4;
                    s.t0 = now;
                } else if s.phase == 2 && dt >= 150 {
                    let yard = s.x;
                    let home = s.kit.home;
                    let rally = open_cell(home, 4, 6, &[], 0).unwrap_or(home);
                    send(s, "yard_rally", &[yard], |u| {
                        Order::set_rally(u, cell(rally))
                    });
                    send(s, "sell_yard", &[yard], |u| Order::sell(u));
                    s.phase = 3;
                    s.t0 = now;
                } else if s.phase == 3 && dt >= 450 {
                    end(s, "no_mcv");
                }
            }
            4 => {
                let m = s.y;
                let arrived = cell_of(m).is_some_and(|c| dist2(c, s.dst) <= 2)
                    && get(Techno(m), Prop::Moving).unwrap_or(1) == 0;
                if dt % 15 == 0 {
                    let mut line = obj_ev(s, "mcv", m);
                    line.kv("dt", i64::from(dt))
                        .kv("arrived", i64::from(arrived));
                    emit(&line);
                }
                if arrived || dt >= 450 {
                    send(s, "mcv_deploy", &[m], |u| Order::deploy_mcv(u));
                    s.phase = 5;
                    s.t0 = now;
                }
            }
            5 => {
                if dt % 15 == 0 {
                    let yard = yard_of(me);
                    let mut line = ev(s, "after_deploy");
                    line.kv("dt", i64::from(dt)).kv("yard", yard);
                    if yard != NO_HANDLE {
                        object_line(&mut line, yard);
                    }
                    line.kv("mcv_hp", get(Techno(s.y), Prop::Health).unwrap_or(-1));
                    emit(&line);
                }
                if dt >= 300 {
                    end(s, "done");
                }
            }
            _ => {}
        }
    }

    vera20k_sdk::on_scenario_start!(start);
    vera20k_sdk::on_frame!(tick);
    vera20k_sdk::on_events!(ON_REFUSED => on_refused);
}
