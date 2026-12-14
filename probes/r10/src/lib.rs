//! `probe-r10.wasm` (P0-TASKS W5; DESIGN 10 R10, "垂死单位是否都读出
//! Health 0"): does a dying object read `Health` 0 while it still stands on
//! the map, and how long from `Killed` until it leaves the map?
//!
//! The bot claims nothing (`ControlDomains` 0 in `on_scenario_start`), so
//! the seat's native AI plays it, and gives no orders.
//!
//! - `on_scenario_start`: one `Killed` trigger (module delivery only),
//!   bound to every TechnoType (`find` over types), so every unit,
//!   building and aircraft that dies is delivered.
//! - every frame: one object `find` with `Health == 0`; those reading
//!   `OnMap` 1 are followed (zero tracker): `R10_ZERO_GONE` when one stops
//!   reading `Health` 0 on the map, with the first and last frame seen,
//!   the frame count, and the event frame of its `Killed` record (-1: none
//!   arrived before or while it was followed). `R10_ZERO` per frame with any such object
//!   (`any`: health 0 anywhere, `onmap_own`, `onmap_other`).
//! - each `Killed` record: if the victim is already off the map when the
//!   record arrives (reference `Gone` or `OnMap` 0), `R10_GONE` at once
//!   with `at_record=1`, the record's event frame and the delivery frame;
//!   otherwise it is followed every frame until it leaves, then `R10_GONE`
//!   with `at_record=0` and its `Health` over the frames it was followed
//!   on the map (the delivery frame included): `hp0_frames` (read 0),
//!   `hp_pos_frames` (read above 0) and `hp_pos_max` (W5 review S5: a
//!   dying object reading `Health` > 0 shows here without matching lines). `dt` = leave (or delivery) frame - event frame.
//!   A victim still on the map [`STUCK`] frames after its kill gets
//!   `R10_STUCK`. `house` is the record's house index (the victim's owner
//!   is unreadable once it is gone).
//! - every [`SUMMARY`] frames: `R10_SUM` (kills, gone at record, gone
//!   later, stuck, zero-health frames and peak, `victims_hp_pos`: followed
//!   victims that read `Health` > 0 on at least one frame, a histogram of
//!   `dt`).
//!
//! Only raw lines; X8 runs it (XMP08T2 s1 `vera,hard` 18k, and XMP03T4
//! with four houses).
#![cfg_attr(target_arch = "wasm32", no_std)]

/// A victim still on the map this many frames after `Killed` is dropped.
pub const STUCK: i32 = 900;
/// Summary period.
pub const SUMMARY: i32 = 900;
/// Histogram buckets of kill-to-gone frames: 0, 1, 2, 3, 4-7, 8-15,
/// 16-31, 32-63, 64-127, 128+.
pub const BUCKETS: usize = 10;

/// The histogram bucket of a frame difference.
pub const fn bucket(dt: i32) -> usize {
    match dt {
        i32::MIN..=0 => 0,
        1 => 1,
        2 => 2,
        3 => 3,
        4..=7 => 4,
        8..=15 => 5,
        16..=31 => 6,
        32..=63 => 7,
        64..=127 => 8,
        _ => 9,
    }
}

#[cfg(target_arch = "wasm32")]
mod bot {
    use probe_common::sim::{claim, emit, house_index, outcome, seat, status_name};
    use probe_common::{Line, Slot};
    use probe_kit::sim::type_name;
    use vera20k_sdk::prelude::*;
    use vera20k_sdk::{EventRecord, NO_HANDLE, Status, get};

    use super::{BUCKETS, STUCK, SUMMARY, bucket};

    vera20k_sdk::named_actions! { ON_KILLED = "OnKilled" => 1 }

    const MAX_PENDING: usize = 512;
    const MAX_ZERO: usize = 256;
    /// Lines per frame from each list (the engine keeps 256 a frame).
    const LINES: usize = 48;

    #[derive(Clone, Copy)]
    struct Victim {
        obj: i64,
        killed: i32,
        house: i64,
        cat: i64,
        ty: i64,
        hp0: i32,
        hp_pos: i32,
        hp_pos_max: i64,
        /// Frame of the last `Health` read (one read a frame).
        read_at: i32,
    }

    const NO_VICTIM: Victim = Victim {
        obj: NO_HANDLE,
        killed: 0,
        house: -1,
        cat: -1,
        ty: NO_HANDLE,
        hp0: 0,
        hp_pos: 0,
        hp_pos_max: 0,
        read_at: -1,
    };

    /// Counts one `Health` read of a followed victim (once per frame).
    fn count_hp(v: &mut Victim, now: i32) {
        if v.read_at == now {
            return;
        }
        v.read_at = now;
        match get(Techno(v.obj), Prop::Health) {
            Ok(0) => v.hp0 += 1,
            Ok(h) if h > 0 => {
                v.hp_pos += 1;
                v.hp_pos_max = v.hp_pos_max.max(h);
            }
            _ => {}
        }
    }

    #[derive(Clone, Copy)]
    struct Zero {
        obj: i64,
        first: i32,
        last: i32,
        own: bool,
        cat: i64,
        ty: i64,
        killed: i32,
    }

    const NO_ZERO: Zero = Zero {
        obj: NO_HANDLE,
        first: 0,
        last: 0,
        own: false,
        cat: -1,
        ty: NO_HANDLE,
        killed: -1,
    };

    struct State {
        me: House,
        onmap: Prop,
        pending: [Victim; MAX_PENDING],
        npending: usize,
        zero: [Zero; MAX_ZERO],
        nzero: usize,
        kills: i64,
        gone_at_record: i64,
        gone_later: i64,
        stuck: i64,
        overflow: i64,
        zero_overflow: i64,
        zero_frames: i64,
        zero_max: i64,
        zero_objects: i64,
        hist: [i64; BUCKETS],
        victims_hp_pos: i64,
        dup: i64,
        dropped: i64,
        lines: usize,
        line_frame: i32,
    }

    static STATE: Slot<State> = Slot::new(State {
        me: House(NO_HANDLE),
        onmap: Prop(-1),
        pending: [NO_VICTIM; MAX_PENDING],
        npending: 0,
        zero: [NO_ZERO; MAX_ZERO],
        nzero: 0,
        kills: 0,
        gone_at_record: 0,
        gone_later: 0,
        stuck: 0,
        overflow: 0,
        zero_overflow: 0,
        zero_frames: 0,
        zero_max: 0,
        zero_objects: 0,
        hist: [0; BUCKETS],
        victims_hp_pos: 0,
        dup: 0,
        dropped: 0,
        lines: 0,
        line_frame: -1,
    });

    /// Emits `line` unless this frame already wrote [`LINES`] * 3 lines.
    fn put(s: &mut State, line: &Line) {
        let now = vera20k_sdk::frame();
        if s.line_frame != now {
            s.line_frame = now;
            s.lines = 0;
        }
        if s.lines >= LINES * 3 {
            s.dropped += 1;
            return;
        }
        s.lines += 1;
        emit(line);
    }

    fn start() {
        let me = seat();
        let mut line = Line::new();
        line.s("R10 start");
        let Ok(me) = me else {
            if let Err(st) = me {
                line.kw("seat", status_name(st));
            }
            emit(&line);
            return;
        };
        let (wrote, now) = claim(me, 0);
        line.kv("index", house_index(me))
            .kw("release", outcome(&wrote))
            .kv("domains", now);
        let onmap = Prop::named("OnMap");
        line.kw("onmap_prop", outcome(&onmap));
        // One Killed trigger, bound to every TechnoType.
        let (mut bound, mut failed) = (0i64, 0i64);
        match Trigger::on(Event::KILLED).enqueue(ON_KILLED).done() {
            Ok(trigger) => {
                let mut find = Find::types(TypeRef::any(NameKind::TechnoType));
                let mut types = [0i64; 64];
                let mut after = 0;
                for _ in 0..64 {
                    let Ok((n, next)) = find.page(&mut types, after) else {
                        break;
                    };
                    for &t in &types[..n] {
                        match trigger.bind(TypeRef(t)) {
                            Ok(()) => bound += 1,
                            Err(_) => failed += 1,
                        }
                    }
                    if next == 0 {
                        break;
                    }
                    after = next;
                }
                line.kw("trigger", "ok");
            }
            Err(st) => {
                line.kw("trigger", status_name(st));
            }
        }
        line.kv("types_bound", bound).kv("bind_failed", failed);
        emit(&line);
        STATE.with(|s| {
            s.me = me;
            s.onmap = onmap.unwrap_or(Prop(-1));
        });
    }

    /// `OnMap` of `obj`: 1, 0, or -1 when the reference is gone.
    fn read_onmap(onmap: Prop, obj: i64) -> i64 {
        match get(Techno(obj), onmap) {
            Ok(v) => v,
            Err(Status::Gone) => -1,
            Err(_) => -2,
        }
    }

    fn how(onmap: i64) -> &'static str {
        match onmap {
            0 => "OnMap0",
            -1 => "Gone",
            1 => "still_on_map",
            _ => "unreadable",
        }
    }

    fn on_killed(rec: &EventRecord) {
        let delivered = vera20k_sdk::frame();
        STATE.with(|s| {
            if s.me.is_none() {
                return;
            }
            s.kills += 1;
            let obj = rec.subject;
            let house = if rec.house == NO_HANDLE {
                -1
            } else {
                house_index(House(rec.house))
            };
            let mut zero_first = -1;
            let mut zty = NO_HANDLE;
            let mut zcat = -1;
            for z in s.zero[..s.nzero].iter_mut() {
                if z.obj == obj {
                    z.killed = rec.frame;
                    zero_first = z.first;
                    zty = z.ty;
                    zcat = z.cat;
                }
            }
            let onmap = read_onmap(s.onmap, obj);
            let t = Techno(obj);
            if onmap != 1 {
                // Already off the map when the record arrives.
                let dt = delivered - rec.frame;
                s.gone_at_record += 1;
                s.hist[bucket(dt)] += 1;
                let ty = get(t, Prop::Type).unwrap_or(zty);
                let cat = get(t, Prop::Category).unwrap_or(zcat);
                let mut nb = [0u8; 32];
                let mut line = Line::new();
                line.s("R10_GONE")
                    .kv("victim", obj)
                    .kw("type", type_name(ty, &mut nb));
                line.kv("cat", cat)
                    .kv("house", house)
                    .kv("own", i64::from(rec.house == s.me.0));
                line.kv("killed_tick", i64::from(rec.frame))
                    .kv("gone_tick", i64::from(delivered));
                line.kv("dt", i64::from(dt))
                    .kw("how", how(onmap))
                    .kv("at_record", 1);
                line.kv("zero_first", i64::from(zero_first));
                put(s, &line);
                return;
            }
            if s.pending[..s.npending].iter().any(|v| v.obj == obj) {
                s.dup += 1;
                return;
            }
            if s.npending == MAX_PENDING {
                s.overflow += 1;
                return;
            }
            let mut v = Victim {
                obj,
                killed: rec.frame,
                house,
                cat: get(t, Prop::Category).unwrap_or(-1),
                ty: get(t, Prop::Type).unwrap_or(NO_HANDLE),
                hp0: 0,
                hp_pos: 0,
                hp_pos_max: 0,
                read_at: -1,
            };
            count_hp(&mut v, delivered);
            s.pending[s.npending] = v;
            s.npending += 1;
        });
    }

    fn tick() {
        let now = vera20k_sdk::frame();
        STATE.with(|s| {
            if s.me.is_none() {
                return;
            }
            zero_scan(s, now);
            follow(s, now);
            if now % SUMMARY == 0 && now > 0 {
                summary(s, now);
            }
        });
    }

    /// Objects reading `Health` 0; those on the map enter the zero tracker,
    /// and tracked ones not seen this frame leave it with a line.
    fn zero_scan(s: &mut State, now: i32) {
        let mut find = Find::objects().where_prop(Prop::Health, Op::Eq, 0);
        let mut objs = [0i64; 64];
        let (mut any, mut own, mut other) = (0i64, 0i64, 0i64);
        let mut after = 0;
        for _ in 0..16 {
            let Ok((n, next)) = find.page(&mut objs, after) else {
                break;
            };
            for &o in &objs[..n] {
                any += 1;
                if read_onmap(s.onmap, o) != 1 {
                    continue;
                }
                let t = Techno(o);
                let mine = get(t, Prop::Owner).unwrap_or(NO_HANDLE) == s.me.0;
                if mine {
                    own += 1;
                } else {
                    other += 1;
                }
                if let Some(z) = s.zero[..s.nzero].iter_mut().find(|z| z.obj == o) {
                    z.last = now;
                } else if s.nzero < MAX_ZERO {
                    let killed = s.pending[..s.npending]
                        .iter()
                        .find(|v| v.obj == o)
                        .map_or(-1, |v| v.killed);
                    s.zero[s.nzero] = Zero {
                        obj: o,
                        first: now,
                        last: now,
                        own: mine,
                        cat: get(t, Prop::Category).unwrap_or(-1),
                        ty: get(t, Prop::Type).unwrap_or(NO_HANDLE),
                        killed,
                    };
                    s.nzero += 1;
                    s.zero_objects += 1;
                } else {
                    s.zero_overflow += 1;
                }
            }
            if next == 0 {
                break;
            }
            after = next;
        }
        if own + other > 0 {
            s.zero_frames += 1;
            s.zero_max = s.zero_max.max(own + other);
        }
        if any > 0 {
            let mut line = Line::new();
            line.s("R10_ZERO").kv("tick", i64::from(now)).kv("any", any);
            line.kv("onmap_own", own).kv("onmap_other", other);
            put(s, &line);
        }
        let mut i = 0;
        while i < s.nzero {
            let z = s.zero[i];
            if z.last == now {
                i += 1;
                continue;
            }
            let mut nb = [0u8; 32];
            let mut line = Line::new();
            line.s("R10_ZERO_GONE")
                .kv("obj", z.obj)
                .kw("type", type_name(z.ty, &mut nb));
            line.kv("cat", z.cat).kv("own", i64::from(z.own));
            line.kv("first", i64::from(z.first))
                .kv("last", i64::from(z.last));
            line.kv("frames", i64::from(z.last - z.first + 1));
            line.kv("killed_tick", i64::from(z.killed));
            let onmap = read_onmap(s.onmap, z.obj);
            line.kw("now", how(onmap));
            if onmap == 1 {
                line.kv("hp_now", get(Techno(z.obj), Prop::Health).unwrap_or(-1));
            }
            put(s, &line);
            s.nzero -= 1;
            s.zero[i] = s.zero[s.nzero];
        }
    }

    fn follow(s: &mut State, now: i32) {
        let mut i = 0;
        while i < s.npending {
            let onmap = read_onmap(s.onmap, s.pending[i].obj);
            if onmap == 1 {
                count_hp(&mut s.pending[i], now);
            }
            let v = s.pending[i];
            let dt = now - v.killed;
            if onmap == 1 && dt < STUCK {
                i += 1;
                continue;
            }
            let mut nb = [0u8; 32];
            let mut line = Line::new();
            line.s(if onmap == 1 { "R10_STUCK" } else { "R10_GONE" });
            line.kv("victim", v.obj)
                .kw("type", type_name(v.ty, &mut nb));
            line.kv("cat", v.cat).kv("house", v.house);
            line.kv("own", i64::from(v.house == house_index(s.me)));
            line.kv("killed_tick", i64::from(v.killed))
                .kv("gone_tick", i64::from(now));
            line.kv("dt", i64::from(dt))
                .kw("how", how(onmap))
                .kv("at_record", 0);
            if onmap == 0 {
                line.kv("hp_now", get(Techno(v.obj), Prop::Health).unwrap_or(-1));
            }
            line.kv("hp0_frames", i64::from(v.hp0))
                .kv("hp_pos_frames", i64::from(v.hp_pos));
            line.kv("hp_pos_max", v.hp_pos_max);
            put(s, &line);
            if v.hp_pos > 0 {
                s.victims_hp_pos += 1;
            }
            if onmap == 1 {
                s.stuck += 1;
            } else {
                s.gone_later += 1;
                s.hist[bucket(dt)] += 1;
            }
            s.npending -= 1;
            s.pending[i] = s.pending[s.npending];
        }
    }

    fn summary(s: &mut State, now: i32) {
        let mut line = Line::new();
        line.s("R10_SUM")
            .kv("tick", i64::from(now))
            .kv("kills", s.kills);
        line.kv("gone_at_record", s.gone_at_record)
            .kv("gone_later", s.gone_later);
        line.kv("stuck", s.stuck).kv("pending", s.npending as i64);
        line.kv("overflow", s.overflow)
            .kv("dup", s.dup)
            .kv("lines_dropped", s.dropped);
        line.kv("zero_objects", s.zero_objects)
            .kv("zero_overflow", s.zero_overflow);
        line.kv("zero_onmap_frames", s.zero_frames)
            .kv("zero_onmap_max", s.zero_max);
        line.kv("victims_hp_pos", s.victims_hp_pos);
        line.s(" dt_hist=");
        for (k, n) in s.hist.iter().enumerate() {
            if k > 0 {
                line.s(",");
            }
            line.i(*n);
        }
        line.s(" buckets=0,1,2,3,4-7,8-15,16-31,32-63,64-127,128+");
        put(s, &line);
    }

    vera20k_sdk::on_scenario_start!(start);
    vera20k_sdk::on_frame!(tick);
    vera20k_sdk::on_events!(ON_KILLED => on_killed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets() {
        assert_eq!(bucket(-3), 0);
        assert_eq!(bucket(0), 0);
        assert_eq!(bucket(3), 3);
        assert_eq!(bucket(4), 4);
        assert_eq!(bucket(15), 5);
        assert_eq!(bucket(64), 8);
        assert_eq!(bucket(10_000), 9);
    }
}
