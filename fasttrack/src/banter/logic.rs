//! The pure part of the banter system: trigger and pool tables, the shared
//! "already said" record, line choice, the frequency gates and the
//! escalation chain. No SDK call and no crate import, so the host test
//! crate (`src/banter/test`) compiles this file as it is.
//!
//! One [`Banter`] serves every seat the module plays (one module instance
//! controls all its seats), so "said" and the global gates are shared by
//! all of them. All state is plain integers in a static (saved with the
//! match, part of the state hash); the random stream is a splitmix64 seeded
//! once from the engine's synchronized random call, so every machine picks
//! the same line.

/// Seats one module instance may play (as `lib.rs`).
pub const MAX_SEATS: usize = 8;
/// Triggers in a table (bit masks are `u64`).
pub const MAX_TRIGGERS: usize = 64;
/// Pools in a table (per-pool "last pick" for cycling).
pub const MAX_POOLS: usize = 192;
/// Remembered said lines (a ring: past this the oldest is forgotten).
pub const SAID_CAP: usize = 512;

/// Who hears a line.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Audience {
    /// Every player.
    All,
    /// The speaker's allies only.
    Allies,
}

/// How often a trigger may speak.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Limit {
    /// At most one line per seat per match.
    SeatOnce,
    /// At most one line per match among all seats of this module.
    MatchOnce,
    /// Every occurrence may speak (gated by `trigger_gap` and the global
    /// gates); the occurrence count picks the escalation step.
    Repeat,
}

/// One trigger: an event of the match a seat may comment on.
pub struct TriggerDef {
    pub name: &'static str,
    pub audience: Audience,
    pub limit: Limit,
    /// Condition tiers the detector chooses among (at least 1), e.g. enemy
    /// Kirov: 0 our air defense is enough, 1 short but we can build more,
    /// 2 short and we cannot.
    pub conds: u8,
    /// Escalation steps (at least 1): occurrence n of this trigger at one
    /// seat uses step min(n - 1, steps - 1).
    pub steps: u8,
    /// Detectors submit a seat's events of one pass highest first (only one
    /// line per frame gets through).
    pub priority: u8,
    /// What the detector reads to tell the event (documentation: the
    /// detectors use the AI's full-map perception and engine events; user
    /// 2026-12-06: lines need not hide what the speaker's screen would not
    /// show). Read by the table test only.
    #[allow(dead_code)]
    pub basis: &'static str,
}

/// The lines of one (trigger, condition, escalation step), per language.
pub struct Pool {
    pub trigger: u8,
    pub cond: u8,
    pub step: u8,
    /// The first `lead` lines are preferred while any of them is unsaid
    /// (the user's own lines go first).
    pub lead: u8,
    pub zh: &'static [&'static str],
    pub en: &'static [&'static str],
}

impl Pool {
    pub fn lines(&self, lang: u8) -> &'static [&'static str] {
        if lang == 1 { self.en } else { self.zh }
    }
}

/// The gates, from the parameter table.
#[derive(Clone, Copy)]
pub struct Config {
    pub enabled: bool,
    /// 0 Chinese, 1 English.
    pub lang: u8,
    /// false: a pool whose lines were all said stops (default);
    /// true: it starts over (never the line it said last).
    pub cycle: bool,
    /// Frames between two lines of the module (all seats).
    pub cooldown: i32,
    /// Lines per match, all seats.
    pub max_per_match: i32,
    /// Lines per frame, all seats.
    pub per_frame: i32,
    /// Frames between two lines of one repeatable trigger at one seat.
    pub trigger_gap: i32,
    /// No line before this frame.
    pub start: i32,
}

/// What `event` did.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Said {
        text: &'static str,
        audience: Audience,
        step: u8,
    },
    Off,
    UnknownTrigger,
    /// A once-trigger that already spoke.
    Once,
    TooEarly,
    FrameFull,
    MatchCap,
    Cooldown,
    TriggerGap,
    /// No line for this trigger, condition and language (yet).
    NoPool,
    /// Every line of the pool was said and cycling is off: the trigger
    /// stays silent.
    Exhausted,
}

/// FNV-1a over the trimmed text: the key of the said record, shared with
/// lines heard from other players.
pub fn text_hash(text: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in text.trim().bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    // 0 marks an empty slot.
    if h == 0 { 1 } else { h }
}

#[derive(Clone, Copy)]
pub struct SeatMemory {
    /// Occurrences of each trigger at this seat (said or not; logs only).
    pub count: [u16; MAX_TRIGGERS],
    /// Lines each trigger said at this seat: the escalation step reached
    /// (a blocked occurrence does not advance the chain).
    pub said_n: [u16; MAX_TRIGGERS],
    /// Frame of this seat's last line of each trigger.
    pub last: [i32; MAX_TRIGGERS],
    /// Triggers that spoke at this seat.
    pub spoke: u64,
}

impl SeatMemory {
    pub const EMPTY: Self = Self {
        count: [0; MAX_TRIGGERS],
        said_n: [0; MAX_TRIGGERS],
        last: [0; MAX_TRIGGERS],
        spoke: 0,
    };
}

pub struct Banter {
    rng: u64,
    said: [u32; SAID_CAP],
    said_len: usize,
    said_next: usize,
    /// Lines spoken by this module this match.
    pub spoken: i32,
    last_frame: i32,
    frame_lines: i32,
    /// MatchOnce triggers that spoke.
    match_spoke: u64,
    last_pick: [u32; MAX_POOLS],
    pub seats: [SeatMemory; MAX_SEATS],
}

impl Banter {
    /// All zero: a static of it costs nothing in the wasm file.
    pub const EMPTY: Self = Self {
        rng: 0,
        said: [0; SAID_CAP],
        said_len: 0,
        said_next: 0,
        spoken: 0,
        last_frame: 0,
        frame_lines: 0,
        match_spoke: 0,
        last_pick: [0; MAX_POOLS],
        seats: [SeatMemory::EMPTY; MAX_SEATS],
    };

    /// Starts the deterministic stream (call once, with a synchronized
    /// seed: every machine must pass the same).
    pub fn seed(&mut self, seed: u64) {
        self.rng = seed;
    }

    /// splitmix64.
    fn next(&mut self) -> u64 {
        self.rng = self.rng.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn was_said(&self, hash: u32) -> bool {
        self.said[..self.said_len].contains(&hash)
    }

    fn remember(&mut self, hash: u32) {
        if self.was_said(hash) {
            return;
        }
        self.said[self.said_next] = hash;
        self.said_next = (self.said_next + 1) % SAID_CAP;
        if self.said_len < SAID_CAP {
            self.said_len += 1;
        }
    }

    /// A line someone else said (another AI's or a player's chat): it
    /// counts as said for the "prefer unsaid" choice and for exhaustion.
    /// Not called yet: the SDK has no chat history to read (DESIGN.md
    /// "台词系统", interface gap).
    #[allow(dead_code)]
    pub fn heard(&mut self, text: &str) {
        self.remember(text_hash(text));
    }

    /// An occurrence of trigger `trig` (condition `cond`) at `seat` in
    /// `frame`. Counts the occurrence, applies the gates and picks a
    /// line; an escalation chain takes the step after the lines it said,
    /// so an occurrence the gates block retries the same step next time.
    pub fn event(
        &mut self,
        cfg: &Config,
        triggers: &[TriggerDef],
        pools: &[Pool],
        seat: usize,
        trig: u8,
        cond: u8,
        frame: i32,
    ) -> Outcome {
        let t = trig as usize;
        if t >= triggers.len() || t >= MAX_TRIGGERS || seat >= MAX_SEATS {
            return Outcome::UnknownTrigger;
        }
        let def = &triggers[t];
        if cond >= def.conds.max(1) {
            return Outcome::UnknownTrigger;
        }
        let mem = &mut self.seats[seat];
        mem.count[t] = mem.count[t].saturating_add(1);
        let n = mem.said_n[t];
        let bit = 1u64 << t;
        if !cfg.enabled {
            return Outcome::Off;
        }
        match def.limit {
            Limit::SeatOnce if mem.spoke & bit != 0 => return Outcome::Once,
            Limit::MatchOnce if self.match_spoke & bit != 0 => return Outcome::Once,
            _ => {}
        }
        if frame < cfg.start {
            return Outcome::TooEarly;
        }
        if self.spoken > 0 && self.last_frame == frame && self.frame_lines >= cfg.per_frame.max(1) {
            return Outcome::FrameFull;
        }
        if self.spoken >= cfg.max_per_match {
            return Outcome::MatchCap;
        }
        if self.spoken > 0 && frame != self.last_frame && frame - self.last_frame < cfg.cooldown {
            return Outcome::Cooldown;
        }
        if def.limit == Limit::Repeat && mem.spoke & bit != 0 && frame - mem.last[t] < cfg.trigger_gap {
            return Outcome::TriggerGap;
        }
        let want = n.min(u16::from(def.steps.max(1)) - 1) as u8;
        let Some((p, step)) = find_pool(pools, trig, cond, want, cfg.lang) else {
            return Outcome::NoPool;
        };
        let Some(text) = self.pick(&pools[p], p, cfg) else {
            return Outcome::Exhausted;
        };
        let hash = text_hash(text);
        self.remember(hash);
        if p < MAX_POOLS {
            self.last_pick[p] = hash;
        }
        if self.last_frame == frame && self.spoken > 0 {
            self.frame_lines += 1;
        } else {
            self.frame_lines = 1;
        }
        self.last_frame = frame;
        self.spoken += 1;
        let mem = &mut self.seats[seat];
        mem.spoke |= bit;
        mem.last[t] = frame;
        mem.said_n[t] = mem.said_n[t].saturating_add(1);
        if def.limit == Limit::MatchOnce {
            self.match_spoke |= bit;
        }
        Outcome::Said {
            text,
            audience: def.audience,
            step,
        }
    }

    /// Random among the unsaid lines (the lead lines first); when all were
    /// said, `None`, or with cycling any but the pool's last line.
    fn pick(&mut self, pool: &Pool, index: usize, cfg: &Config) -> Option<&'static str> {
        let lines = pool.lines(cfg.lang);
        let lead = (pool.lead as usize).min(lines.len());
        for range in [0..lead, 0..lines.len()] {
            let unsaid = lines[range.clone()].iter().filter(|l| !self.was_said(text_hash(l))).count();
            if unsaid > 0 {
                let mut k = (self.next() % unsaid as u64) as usize;
                for l in &lines[range] {
                    if !self.was_said(text_hash(l)) {
                        if k == 0 {
                            return Some(l);
                        }
                        k -= 1;
                    }
                }
            }
        }
        if !cfg.cycle || lines.is_empty() {
            return None;
        }
        let last = if index < MAX_POOLS { self.last_pick[index] } else { 0 };
        let others = lines.iter().filter(|l| text_hash(l) != last).count();
        if others == 0 {
            return Some(lines[0]);
        }
        let mut k = (self.next() % others as u64) as usize;
        for l in lines {
            if text_hash(l) != last {
                if k == 0 {
                    return Some(l);
                }
                k -= 1;
            }
        }
        None
    }
}

/// The pool for (trigger, cond) at the highest step <= `want` that has
/// lines in `lang`: an escalation chain longer than its written steps
/// stays on its last written step.
pub fn find_pool(pools: &[Pool], trig: u8, cond: u8, want: u8, lang: u8) -> Option<(usize, u8)> {
    let mut best: Option<(usize, u8)> = None;
    for (i, p) in pools.iter().enumerate() {
        if p.trigger == trig && p.cond == cond && p.step <= want && !p.lines(lang).is_empty() {
            if best.is_none_or(|(_, s)| p.step > s) {
                best = Some((i, p.step));
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    const T_A: u8 = 0;
    const T_CHAIN: u8 = 1;
    const T_ONCE: u8 = 2;
    const T_MATCH: u8 = 3;
    const T_TIER: u8 = 4;

    static TRIGGERS: [TriggerDef; 5] = [
        TriggerDef { name: "a", audience: Audience::All, limit: Limit::Repeat, conds: 1, steps: 1, priority: 1, basis: "" },
        TriggerDef { name: "chain", audience: Audience::All, limit: Limit::Repeat, conds: 1, steps: 4, priority: 1, basis: "" },
        TriggerDef { name: "once", audience: Audience::Allies, limit: Limit::SeatOnce, conds: 1, steps: 1, priority: 1, basis: "" },
        TriggerDef { name: "match", audience: Audience::All, limit: Limit::MatchOnce, conds: 1, steps: 1, priority: 1, basis: "" },
        TriggerDef { name: "tier", audience: Audience::All, limit: Limit::Repeat, conds: 3, steps: 1, priority: 1, basis: "" },
    ];

    static POOLS: [Pool; 10] = [
        Pool { trigger: T_A, cond: 0, step: 0, lead: 0, zh: &["a1", "a2", "a3"], en: &["A1"] },
        Pool { trigger: T_CHAIN, cond: 0, step: 0, lead: 0, zh: &["c1"], en: &[] },
        Pool { trigger: T_CHAIN, cond: 0, step: 1, lead: 0, zh: &["c2"], en: &[] },
        Pool { trigger: T_CHAIN, cond: 0, step: 2, lead: 0, zh: &["c3"], en: &[] },
        Pool { trigger: T_CHAIN, cond: 0, step: 3, lead: 0, zh: &["c4"], en: &[] },
        Pool { trigger: T_ONCE, cond: 0, step: 0, lead: 0, zh: &["o1", "o2", "o3"], en: &[] },
        Pool { trigger: T_MATCH, cond: 0, step: 0, lead: 0, zh: &["m1", "m2"], en: &[] },
        Pool { trigger: T_TIER, cond: 0, step: 0, lead: 0, zh: &["enough"], en: &[] },
        Pool { trigger: T_TIER, cond: 1, step: 0, lead: 2, zh: &["fix-u1", "fix-u2", "fix-3", "fix-4"], en: &[] },
        Pool { trigger: T_TIER, cond: 2, step: 0, lead: 0, zh: &[], en: &[] },
    ];

    /// No frequency gate: each test opens only the one it checks.
    const FREE: Config = Config {
        enabled: true,
        lang: 0,
        cycle: false,
        cooldown: 0,
        max_per_match: 1000,
        per_frame: 1000,
        trigger_gap: 0,
        start: 0,
    };

    fn fresh(seed: u64) -> std::boxed::Box<Banter> {
        let mut b = std::boxed::Box::new(Banter::EMPTY);
        b.seed(seed);
        b
    }

    fn say(b: &mut Banter, cfg: &Config, seat: usize, trig: u8, cond: u8, frame: i32) -> Outcome {
        b.event(cfg, &TRIGGERS, &POOLS, seat, trig, cond, frame)
    }

    fn text(o: Outcome) -> &'static str {
        match o {
            Outcome::Said { text, .. } => text,
            other => panic!("not said: {other:?}"),
        }
    }

    #[test]
    fn unsaid_first_then_stop() {
        let mut b = fresh(7);
        let mut got = Vec::new();
        for i in 0..3 {
            got.push(text(say(&mut b, &FREE, 0, T_A, 0, 10 * i)));
        }
        got.sort();
        assert_eq!(got, ["a1", "a2", "a3"], "each line once before any repeats");
        assert_eq!(say(&mut b, &FREE, 0, T_A, 0, 100), Outcome::Exhausted);
    }

    #[test]
    fn said_record_is_shared_across_seats() {
        let mut b = fresh(3);
        let mut got = Vec::new();
        for seat in 0..3 {
            got.push(text(say(&mut b, &FREE, seat, T_A, 0, 10 * seat as i32)));
        }
        got.sort();
        assert_eq!(got, ["a1", "a2", "a3"]);
        // A fourth seat finds the pool spent.
        assert_eq!(say(&mut b, &FREE, 3, T_A, 0, 50), Outcome::Exhausted);
    }

    #[test]
    fn heard_lines_count_as_said() {
        let mut b = fresh(11);
        b.heard("a1");
        b.heard("  a3 ");
        assert_eq!(text(say(&mut b, &FREE, 0, T_A, 0, 0)), "a2");
        assert_eq!(say(&mut b, &FREE, 0, T_A, 0, 1), Outcome::Exhausted);
    }

    #[test]
    fn cycle_restarts_without_immediate_repeat() {
        let cfg = Config { cycle: true, ..FREE };
        let mut b = fresh(5);
        let mut last = "";
        for i in 0..30 {
            let t = text(say(&mut b, &cfg, 0, T_A, 0, i));
            assert_ne!(t, last, "no line twice in a row");
            last = t;
        }
    }

    #[test]
    fn lead_lines_go_first() {
        let mut b = fresh(9);
        let mut first = [text(say(&mut b, &FREE, 0, T_TIER, 1, 0)), text(say(&mut b, &FREE, 0, T_TIER, 1, 1))];
        first.sort();
        assert_eq!(first, ["fix-u1", "fix-u2"]);
        let mut rest = [text(say(&mut b, &FREE, 0, T_TIER, 1, 2)), text(say(&mut b, &FREE, 0, T_TIER, 1, 3))];
        rest.sort();
        assert_eq!(rest, ["fix-3", "fix-4"]);
    }

    #[test]
    fn condition_tiers_and_empty_pools() {
        let mut b = fresh(1);
        assert_eq!(text(say(&mut b, &FREE, 0, T_TIER, 0, 0)), "enough");
        assert_eq!(say(&mut b, &FREE, 0, T_TIER, 2, 1), Outcome::NoPool, "empty pool = TODO lines");
        let en = Config { lang: 1, ..FREE };
        assert_eq!(say(&mut b, &en, 0, T_CHAIN, 0, 2), Outcome::NoPool, "no English chain yet");
        assert_eq!(text(say(&mut b, &en, 0, T_A, 0, 3)), "A1");
    }

    #[test]
    fn escalation_follows_said_lines() {
        let mut b = fresh(2);
        let got: Vec<_> = (0..4).map(|i| say(&mut b, &FREE, 0, T_CHAIN, 0, i)).collect();
        assert_eq!(got.iter().map(|o| text(*o)).collect::<Vec<_>>(), ["c1", "c2", "c3", "c4"]);
        assert!(matches!(got[3], Outcome::Said { step: 3, .. }));
        // Past the last step: stays on it, whose line is spent → silent.
        assert_eq!(say(&mut b, &FREE, 0, T_CHAIN, 0, 9), Outcome::Exhausted);
        // Another seat's chain is its own count, but the said record is shared.
        assert_eq!(say(&mut b, &FREE, 1, T_CHAIN, 0, 10), Outcome::Exhausted);
    }

    #[test]
    fn blocked_first_step_is_said_next_time() {
        let cfg = Config { cooldown: 100, ..FREE };
        let mut b = fresh(2);
        // Another trigger's line starts the cooldown; the chain's first
        // occurrence is blocked and does not advance it.
        assert_eq!(text(say(&mut b, &cfg, 0, T_TIER, 0, 0)), "enough");
        assert_eq!(say(&mut b, &cfg, 0, T_CHAIN, 0, 10), Outcome::Cooldown);
        assert!(matches!(say(&mut b, &cfg, 0, T_CHAIN, 0, 200), Outcome::Said { text: "c1", step: 0, .. }));
    }

    #[test]
    fn next_step_only_after_a_said_one() {
        let cfg = Config { cooldown: 100, ..FREE };
        let mut b = fresh(2);
        assert_eq!(text(say(&mut b, &cfg, 0, T_CHAIN, 0, 0)), "c1");
        // Blocked twice (cooldown, then the match cap): still step 1 next.
        assert_eq!(say(&mut b, &cfg, 0, T_CHAIN, 0, 10), Outcome::Cooldown);
        let capped = Config { max_per_match: 1, ..cfg };
        assert_eq!(say(&mut b, &capped, 0, T_CHAIN, 0, 300), Outcome::MatchCap);
        assert!(matches!(say(&mut b, &cfg, 0, T_CHAIN, 0, 400), Outcome::Said { text: "c2", step: 1, .. }));
        assert_eq!(text(say(&mut b, &cfg, 0, T_CHAIN, 0, 600)), "c3");
    }

    #[test]
    fn missing_steps_fall_back_to_the_last_written() {
        static P: [Pool; 1] = [Pool { trigger: T_CHAIN, cond: 0, step: 0, lead: 0, zh: &["x", "y"], en: &[] }];
        let mut b = fresh(4);
        let a = text(b.event(&FREE, &TRIGGERS, &P, 0, T_CHAIN, 0, 0));
        let c = text(b.event(&FREE, &TRIGGERS, &P, 0, T_CHAIN, 0, 1));
        assert_ne!(a, c);
    }

    #[test]
    fn once_limits() {
        let mut b = fresh(6);
        assert!(matches!(say(&mut b, &FREE, 0, T_ONCE, 0, 0), Outcome::Said { audience: Audience::Allies, .. }));
        assert_eq!(say(&mut b, &FREE, 0, T_ONCE, 0, 1), Outcome::Once);
        assert!(matches!(say(&mut b, &FREE, 1, T_ONCE, 0, 2), Outcome::Said { .. }), "per seat");
        assert!(matches!(say(&mut b, &FREE, 0, T_MATCH, 0, 3), Outcome::Said { .. }));
        assert_eq!(say(&mut b, &FREE, 1, T_MATCH, 0, 4), Outcome::Once, "per match, all seats");
    }

    #[test]
    fn once_trigger_suppressed_may_speak_later() {
        let cfg = Config { cooldown: 100, ..FREE };
        let mut b = fresh(6);
        assert!(matches!(say(&mut b, &cfg, 0, T_A, 0, 0), Outcome::Said { .. }));
        assert_eq!(say(&mut b, &cfg, 0, T_ONCE, 0, 50), Outcome::Cooldown);
        assert!(matches!(say(&mut b, &cfg, 0, T_ONCE, 0, 150), Outcome::Said { .. }));
    }

    #[test]
    fn global_cooldown_cap_and_frame_limit() {
        let cfg = Config { cooldown: 900, max_per_match: 2, per_frame: 1, ..FREE };
        let mut b = fresh(8);
        assert!(matches!(say(&mut b, &cfg, 0, T_A, 0, 100), Outcome::Said { .. }));
        assert_eq!(say(&mut b, &cfg, 1, T_TIER, 0, 100), Outcome::FrameFull, "one line per frame, any seat");
        assert_eq!(say(&mut b, &cfg, 1, T_TIER, 0, 999), Outcome::Cooldown, "cooldown spans seats");
        assert!(matches!(say(&mut b, &cfg, 1, T_TIER, 0, 1000), Outcome::Said { .. }));
        assert_eq!(say(&mut b, &cfg, 0, T_A, 0, 5000), Outcome::MatchCap);
    }

    #[test]
    fn per_frame_two() {
        let cfg = Config { cooldown: 900, per_frame: 2, ..FREE };
        let mut b = fresh(8);
        assert!(matches!(say(&mut b, &cfg, 0, T_A, 0, 100), Outcome::Said { .. }));
        assert!(matches!(say(&mut b, &cfg, 1, T_A, 0, 100), Outcome::Said { .. }));
        assert_eq!(say(&mut b, &cfg, 2, T_A, 0, 100), Outcome::FrameFull);
    }

    #[test]
    fn trigger_gap_per_seat() {
        let cfg = Config { trigger_gap: 500, ..FREE };
        let mut b = fresh(8);
        assert!(matches!(say(&mut b, &cfg, 0, T_A, 0, 0), Outcome::Said { .. }));
        assert_eq!(say(&mut b, &cfg, 0, T_A, 0, 499), Outcome::TriggerGap);
        assert!(matches!(say(&mut b, &cfg, 1, T_A, 0, 499), Outcome::Said { .. }), "other seat");
        assert!(matches!(say(&mut b, &cfg, 0, T_A, 0, 1000), Outcome::Said { .. }));
    }

    #[test]
    fn start_frame_and_off() {
        let mut b = fresh(8);
        let late = Config { start: 100, ..FREE };
        assert_eq!(say(&mut b, &late, 0, T_A, 0, 99), Outcome::TooEarly);
        let off = Config { enabled: false, ..FREE };
        assert_eq!(say(&mut b, &off, 0, T_A, 0, 200), Outcome::Off);
        assert_eq!(say(&mut b, &FREE, 0, T_A, 0, 9, ), say(&mut fresh(8), &FREE, 0, T_A, 0, 9), "gated calls draw nothing");
        assert_eq!(b.event(&FREE, &TRIGGERS, &POOLS, 0, 31, 0, 0), Outcome::UnknownTrigger);
        assert_eq!(say(&mut b, &FREE, 0, T_TIER, 3, 0), Outcome::UnknownTrigger, "no such tier");
    }

    #[test]
    fn deterministic_for_a_seed() {
        let run = |seed| {
            let cfg = Config { cycle: true, ..FREE };
            let mut b = fresh(seed);
            (0..40).map(|i| text(say(&mut b, &cfg, (i % 3) as usize, if i % 2 == 0 { T_A } else { T_TIER }, (i % 2) as u8, i))).collect::<Vec<_>>()
        };
        assert_eq!(run(42), run(42));
        let others: Vec<_> = (0..8).map(run).collect();
        assert!(others.iter().any(|r| *r != others[0]), "the seed matters");
    }
}
