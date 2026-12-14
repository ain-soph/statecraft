//! The solver probe (P0-TASKS W4, DESIGN 8.5 T13, 3.3): what the
//! multi-select solver costs in engine operations at 8, 12 and 32
//! candidates, and how far the bot's self-meter is from the engine's count.
//!
//! One arm per wasm (`probe-solver-<arm>.wasm`, crates `probes/solver-*`):
//!
//! | arm | candidates | solver |
//! | --- | --- | --- |
//! | `base`, `base8`, `base12` | 32, 8, 12 | none: instance and log line only (the overhead; W4 review S5) |
//! | `gs8`, `gs12`, `gs32` | 8, 12, 32 | greedy, then swap improvement |
//! | `g32` | 32 | greedy only (the swap phase's share at 32) |
//! | `ex8` | 8 | every subset (the online "exhaust at most 8" question) |
//!
//! One game measures one instance exactly: `on_scenario_start` draws the
//! game's instance seed from the bot's own random stream (so the game's
//! `--seed` picks it; arms with the same candidate count solve the same
//! instance in games of the same seed), and every `on_frame` solves that
//! same synthetic instance ([`statecraft_core::solver::synth`]) with the
//! predictor stub and logs the same line:
//!
//! `T13 arm= n= seed= preds= evals= feas= subsets= visits= iters= picks=
//! swaps= passes= cut= size= set= value= host= instr= self=`
//!
//! Every frame does the same work, so sim-bench's `ops_p50`, `ops_p99` and
//! `ops_max` are all the engine's exact count of one solve, which T13
//! compares with `self` (X7, V7); many seeds give the spread over
//! instances. `host` is the exact charge of the frame's two host calls
//! (`frame` and this `log`), `instr` the estimated instruction operations
//! ([`instr_estimate`]), `self = host + instr`; the three are zero-padded
//! to 7 digits so the line's length, and so the `log` charge, is known
//! before they are written.
//!
//! The solve stops once the frame's estimated cost reaches [`FRAME_CAP`]
//! (`cut=1`, [`limits`]), so that one frame stays inside the 500,000
//! budget; the uncapped work on
//! the same instance generator is in the host report `solver_report`. The
//! bot never claims, orders or cheats; it leaves the engine's default
//! claim alone.
#![cfg_attr(not(test), no_std)]

use statecraft_core::ops::{self, Meter};
use statecraft_core::solver::{
    self, CostModel, Limits, Prepared, Solution, Stats, Stub, synth,
};

/// Longest line the probe writes (the engine cuts none; T13 lines are
/// about 230 bytes).
pub const LINE_CAP: usize = 384;

/// A log line in a fixed buffer, written without any panic path (no
/// slicing, no `core::fmt`): a debug wasm at opt-level 1 keeps the
/// formatting code of bounds-check panics, whose `call_indirect` the
/// engine refuses (P0 W2/W3 finding). Bytes past [`LINE_CAP`] are dropped;
/// only ASCII is written.
pub struct Line {
    buf: [u8; LINE_CAP],
    len: usize,
}

impl Default for Line {
    fn default() -> Self {
        Self::new()
    }
}

impl Line {
    pub const fn new() -> Self {
        Self {
            buf: [0; LINE_CAP],
            len: 0,
        }
    }

    fn byte(&mut self, b: u8) {
        if let Some(slot) = self.buf.get_mut(self.len) {
            *slot = b;
            self.len += 1;
        }
    }

    /// Appends the ASCII bytes of `text` (others become `?`).
    pub fn s(&mut self, text: &str) -> &mut Self {
        for b in text.bytes() {
            self.byte(if b.is_ascii() { b } else { b'?' });
        }
        self
    }

    /// Appends `value` in decimal.
    pub fn i(&mut self, value: i64) -> &mut Self {
        if value < 0 {
            self.byte(b'-');
        }
        self.digits(value.unsigned_abs(), 1)
    }

    /// Appends `value` in decimal, at least `width` digits (zero-padded).
    fn digits(&mut self, value: u64, width: usize) -> &mut Self {
        let mut d = [0u8; 20];
        let mut n = value;
        let mut count = 0usize;
        for slot in d.iter_mut() {
            *slot = b'0' + (n % 10) as u8;
            n /= 10;
            count += 1;
            if n == 0 && count >= width {
                break;
            }
        }
        for b in d.iter().take(count).rev() {
            self.byte(*b);
        }
        self
    }

    /// Appends `value` as `0x` and lowercase hexadecimal.
    pub fn hex(&mut self, value: u64) -> &mut Self {
        const HEX: [u8; 16] = *b"0123456789abcdef";
        self.s("0x");
        let mut started = false;
        for k in (0..16u32).rev() {
            let nib = ((value >> (k * 4)) & 15) as usize;
            if nib != 0 || started || k == 0 {
                started = true;
                self.byte(HEX.get(nib).copied().unwrap_or(b'?'));
            }
        }
        self
    }

    /// ` key=value`, decimal.
    pub fn kv(&mut self, key: &str, value: i64) -> &mut Self {
        self.s(" ").s(key).s("=").i(value)
    }

    /// ` key=value`, text.
    pub fn kw(&mut self, key: &str, value: &str) -> &mut Self {
        self.s(" ").s(key).s("=").s(value)
    }

    pub fn as_str(&self) -> &str {
        self.buf
            .get(..self.len)
            .and_then(|b| core::str::from_utf8(b).ok())
            .unwrap_or("")
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// Which solver an arm runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Solver {
    None,
    Greedy,
    GreedySwap,
    Exhaustive,
}

/// One wasm's configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arm {
    pub name: &'static str,
    pub n: usize,
    pub solver: Solver,
}

pub const BASE: Arm = Arm { name: "base", n: 32, solver: Solver::None };
pub const BASE8: Arm = Arm { name: "base8", n: 8, solver: Solver::None };
pub const BASE12: Arm = Arm { name: "base12", n: 12, solver: Solver::None };
pub const GS8: Arm = Arm { name: "gs8", n: 8, solver: Solver::GreedySwap };
pub const GS12: Arm = Arm { name: "gs12", n: 12, solver: Solver::GreedySwap };
pub const GS32: Arm = Arm { name: "gs32", n: 32, solver: Solver::GreedySwap };
pub const G32: Arm = Arm { name: "g32", n: 32, solver: Solver::Greedy };
pub const EX8: Arm = Arm { name: "ex8", n: 8, solver: Solver::Exhaustive };
pub const ARMS: [Arm; 8] = [BASE, BASE8, BASE12, GS8, GS12, GS32, G32, EX8];

/// The instances' seed base ("T13").
pub const SEED: u64 = 0x5C13_7133;

/// A solver's instruction-operation estimate: `fixed + per_cand x n +
/// model.estimate(stats) + per_iter x stub iterations`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Calib {
    pub fixed: u64,
    pub per_cand: u64,
    pub model: CostModel,
    pub per_iter: u64,
}

const fn model(per_pred: u64, per_eval: u64, per_feas: u64, per_subset: u64, per_visit: u64, per_pick: u64) -> CostModel {
    CostModel {
        base: 0,
        per_pred,
        per_eval,
        per_feas,
        per_subset,
        per_visit,
        per_pick,
        per_pass: 0,
    }
}

/// The estimates, fitted per solver by least squares (coefficients that
/// came out negative dropped) to the engine's exact counts of the W4
/// calibration games (`c5`: game seeds 1-40 of every arm, 240 games, run
/// with this code and the previous fit's values, which leave the code's
/// shape unchanged; `~/workspace/new-ai/runs/p0/w4/smoke/fit2.py`,
/// residuals in `~/workspace/new-ai/runs/p0/w4/README.md`). Everything of
/// a frame but its two host calls: instance generation, the solve, the
/// stub, the line. T13 checks them on other seeds.
///
/// `CALIB_NONE` (instance generation and the line) is linear in the
/// candidate count: at 32 it is the c5 fit's 46,545, unchanged; the slope
/// is the least-squares fit, with that point fixed, to the W4 fix's smoke
/// games of `base8` and `base12` (seeds 1 and 2, engine minus host 18,990
/// and 18,774 at 8, 23,397 and 24,035 at 12;
/// `~/workspace/new-ai/runs/p0/w4/fix/smoke/s1.tsv`).
pub const CALIB_NONE: Calib = Calib {
    fixed: 46_545 - 32 * 1_148,
    per_cand: 1_148,
    model: CostModel::ZERO,
    per_iter: 0,
};
pub const CALIB_GREEDY: Calib = Calib {
    fixed: 35_739,
    per_cand: 0,
    model: model(580, 371, 0, 0, 0, 5_449),
    per_iter: 0,
};
pub const CALIB_GREEDY_SWAP: Calib = Calib {
    fixed: 5_626,
    per_cand: 2_649,
    model: model(214, 880, 421, 0, 169, 4_002),
    per_iter: 26,
};
pub const CALIB_EXHAUSTIVE: Calib = Calib {
    fixed: 23_182,
    per_cand: 0,
    model: model(216, 180, 269, 666, 36, 0),
    per_iter: 0,
};

impl Solver {
    pub const fn calib(self) -> Calib {
        match self {
            Solver::None => CALIB_NONE,
            Solver::Greedy => CALIB_GREEDY,
            Solver::GreedySwap => CALIB_GREEDY_SWAP,
            Solver::Exhaustive => CALIB_EXHAUSTIVE,
        }
    }
}

/// The estimated frame total a solve may reach before the solver stops
/// (DESIGN 2.8: under the 500,000 budget with room for the estimate's
/// error, which is what T13 measures).
pub const FRAME_CAP: u64 = 400_000;
/// Stub iterations per predictor call assumed by the cap (the cap's model
/// cannot see the stub).
pub const CAP_ITERS_PER_PRED: u64 = 4;

/// `arm`'s solver cap: the [`FRAME_CAP`] left after the fixed part, with
/// the stub's work folded into the predictor-call price.
pub const fn limits(arm: Arm) -> Limits {
    let c = arm.solver.calib();
    let fixed = c.fixed + c.per_cand * arm.n as u64;
    let mut model = c.model;
    model.per_pred += c.per_iter * CAP_ITERS_PER_PRED;
    Limits {
        budget: FRAME_CAP.saturating_sub(fixed),
        model,
    }
}

/// Width of the zero-padded `host`, `instr` and `self` fields.
const WIDTH: usize = 7;
/// What `" host=" + 7 + " instr=" + 7 + " self=" + 7` adds to a line.
pub const TAIL: usize = 6 + WIDTH + 7 + WIDTH + 6 + WIDTH;

/// The estimated instruction operations of a frame of `arm` whose solve
/// did `stats` and whose stub looked at `iters` set members.
pub fn instr_estimate(arm: Arm, stats: &Stats, iters: u32) -> u64 {
    let c = arm.solver.calib();
    c.fixed
        .saturating_add(c.per_cand.saturating_mul(arm.n as u64))
        .saturating_add(c.model.estimate(stats))
        .saturating_add(c.per_iter.saturating_mul(iters.into()))
}

/// Appends `value` as exactly [`WIDTH`] decimal digits (capped at
/// 9,999,999).
fn padded(line: &mut Line, value: u64) {
    line.digits(value.min(9_999_999), WIDTH);
}

/// One frame's work: the solve, its self-meter and the line to log.
pub struct Thought {
    pub solution: Solution,
    pub host: u64,
    pub instr: u64,
    pub line: Line,
}

impl Thought {
    pub fn self_ops(&self) -> u64 {
        self.host.saturating_add(self.instr)
    }
}

/// Solves game seed `seed`'s instance for `arm` (everything `on_frame`
/// does but the `frame` and `log` calls).
pub fn think(arm: Arm, seed: u32) -> Thought {
    let inst = synth::generate(synth::frame_seed(SEED, seed.into(), arm.n), arm.n);
    let mut stub = Stub::default();
    let solution = match arm.solver {
        Solver::None => Solution::default(),
        Solver::Greedy => {
            let prep = Prepared::new(&inst);
            solver::greedy(&inst, &prep, &mut stub, limits(arm))
        }
        Solver::GreedySwap => {
            let prep = Prepared::new(&inst);
            solver::greedy_swap(&inst, &prep, &mut stub, limits(arm))
        }
        Solver::Exhaustive => {
            let prep = Prepared::new(&inst);
            solver::exhaustive(&inst, &prep, &mut stub, limits(arm)).unwrap_or_default()
        }
    };
    let s = solution.stats;
    let mut line = Line::new();
    line.s("T13").kw("arm", arm.name).kv("n", arm.n as i64);
    line.s(" seed=").hex(seed.into());
    line.kv("preds", s.preds.into()).kv("evals", s.evals.into());
    line.kv("feas", s.feas.into()).kv("subsets", s.subsets.into());
    line.kv("visits", s.visits.into()).kv("iters", stub.iters.into());
    line.kv("picks", s.picks.into()).kv("swaps", s.swaps.into());
    line.kv("passes", s.passes.into()).kv("cut", i64::from(s.cut));
    line.kv("size", solution.set.count_ones().into());
    line.s(" set=").hex(solution.set.into()).kv("value", solution.value);
    let len = line.len() + TAIL;
    let mut meter = Meter::frame();
    // `frame` and this line's `log`; neither can fail on a fresh meter.
    meter.charge(ops::host_call());
    meter.charge(ops::log(len as u64));
    let host = meter.used();
    let instr = instr_estimate(arm, &s, stub.iters);
    line.s(" host=");
    padded(&mut line, host);
    line.s(" instr=");
    padded(&mut line, instr);
    line.s(" self=");
    padded(&mut line, host.saturating_add(instr));
    Thought {
        solution,
        host,
        instr,
        line,
    }
}

/// The engine calls (wasm only).
#[cfg(target_arch = "wasm32")]
pub mod bot {
    use core::sync::atomic::{AtomicU32, Ordering};

    use probe_common::sim::{house_index, seat, status_name};

    use super::{Arm, FRAME_CAP, Line, SEED, think};

    /// This game's instance seed, drawn once.
    static GAME_SEED: AtomicU32 = AtomicU32::new(0);

    fn emit(line: &Line) {
        vera20k_sdk::log(line.as_str());
    }

    /// `on_scenario_start`: draws the game's instance seed, one line.
    pub fn start(arm: Arm) {
        let seed = vera20k_sdk::random(0, 999_999_999) as u32;
        GAME_SEED.store(seed, Ordering::Relaxed);
        let mut line = Line::new();
        line.s("T13 start").kw("arm", arm.name).kv("n", arm.n as i64);
        line.s(" seed=").hex(seed.into()).s(" base=").hex(SEED);
        line.kv("frame_cap", FRAME_CAP as i64);
        match seat() {
            Ok(house) => line.kv("index", house_index(house)),
            Err(status) => line.kw("seat", status_name(status)),
        };
        emit(&line);
    }

    /// `on_frame`: the game's solve, one line; the same every frame.
    pub fn tick(arm: Arm) {
        // `frame` is charged in the self-meter; its value is not used.
        let _ = vera20k_sdk::frame();
        let thought = think(arm, GAME_SEED.load(Ordering::Relaxed));
        emit(&thought.line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use statecraft_core::solver::{Instance, Predictor, Set};

    /// The stub, counting the solve's rounds: [`Predictor::flush`]
    /// boundaries with at least one call before them (W4 review M4).
    #[derive(Default)]
    struct Rounds {
        stub: Stub,
        rounds: u32,
        pending: bool,
    }

    impl Predictor for Rounds {
        fn value(&mut self, inst: &Instance, c: usize, set: Set) -> i64 {
            self.pending = true;
            self.stub.value(inst, c, set)
        }

        fn flush(&mut self) {
            if self.pending {
                self.rounds += 1;
                self.pending = false;
            }
        }
    }

    /// `think`'s solve for `arm` on instance seed `seed`, with the round
    /// counter; `limits` as `think` (capped) or [`Limits::NONE`].
    fn solve_counted(arm: Arm, seed: u32, limits: Limits) -> (Solution, Rounds) {
        let inst = synth::generate(synth::frame_seed(SEED, seed.into(), arm.n), arm.n);
        let prep = Prepared::new(&inst);
        let mut r = Rounds::default();
        let s = match arm.solver {
            Solver::None => Solution::default(),
            Solver::Greedy => solver::greedy(&inst, &prep, &mut r, limits),
            Solver::GreedySwap => solver::greedy_swap(&inst, &prep, &mut r, limits),
            Solver::Exhaustive => solver::exhaustive(&inst, &prep, &mut r, limits).unwrap_or_default(),
        };
        (s, r)
    }

    #[test]
    fn rounds_counted() {
        for seed in 0..200u32 {
            for arm in ARMS {
                let (s, r) = solve_counted(arm, seed, limits(arm));
                let t = think(arm, seed);
                assert_eq!(s, t.solution, "the counter changes nothing");
                match arm.solver {
                    Solver::None => assert_eq!(r.rounds, 0),
                    Solver::Exhaustive => assert_eq!(r.rounds, 1, "every leaf in one batch"),
                    // A step per pick, and the last step that finds
                    // nothing when it asks anything.
                    Solver::Greedy => assert!(
                        (s.stats.picks..=s.stats.picks + 1).contains(&r.rounds) || s.stats.cut
                    ),
                    Solver::GreedySwap => assert!(r.rounds > s.stats.passes),
                }
            }
        }
    }

    fn field<'a>(line: &'a str, key: &str) -> &'a str {
        let pat = format!(" {key}=");
        let at = line.find(&pat).unwrap() + pat.len();
        line[at..].split(' ').next().unwrap()
    }

    #[test]
    fn line_length_and_self_meter() {
        for arm in ARMS {
            for seed in [0u32, 1, 17, 599, u32::MAX] {
                let t = think(arm, seed);
                let line = t.line.as_str();
                // The log charge used the final length.
                assert_eq!(t.host, 50 + 50 + line.len() as u64, "{line}");
                assert_eq!(field(line, "host").len(), 7);
                assert_eq!(field(line, "self").parse::<u64>().unwrap(), t.self_ops());
                assert_eq!(field(line, "instr").parse::<u64>().unwrap(), t.instr);
                assert_eq!(field(line, "arm"), arm.name);
                assert_eq!(field(line, "seed"), format!("{seed:#x}"));
                assert_eq!(field(line, "preds"), t.solution.stats.preds.to_string());
                assert!(line.starts_with("T13 arm="));
                assert!(line.len() < LINE_CAP);
            }
        }
    }

    #[test]
    fn line_writer() {
        let mut line = Line::new();
        line.s("T").kv("a", 0).kv("b", -12).kv("c", i64::MIN).s(" h=").hex(0xf0);
        line.kw("w", "x").s(" ").hex(0).s(" ").hex(u64::MAX).s("é");
        assert_eq!(
            line.as_str(),
            "T a=0 b=-12 c=-9223372036854775808 h=0xf0 w=x 0x0 0xffffffffffffffff??"
        );
        let mut long = Line::new();
        for _ in 0..LINE_CAP + 10 {
            long.s("y");
        }
        assert_eq!(long.len(), LINE_CAP);
        assert!(!long.is_empty());
    }

    #[test]
    fn padded_fields() {
        let mut line = Line::new();
        padded(&mut line, 0);
        padded(&mut line, 42);
        padded(&mut line, 123_456_789);
        assert_eq!(line.as_str(), "000000000000429999999");
    }

    #[test]
    fn arms_with_one_count_share_instances() {
        // gs8 and ex8 solve the same instance on a frame; ex8 is optimal.
        for seed in 0..300 {
            let g = think(GS8, seed).solution;
            let e = think(EX8, seed).solution;
            assert!(e.value >= g.value || e.stats.cut, "seed {seed}");
            let a = think(GS32, seed).solution;
            let b = think(G32, seed).solution;
            assert!(a.value >= b.value || a.stats.cut, "seed {seed}");
        }
    }

    #[test]
    fn base_arm_solves_nothing() {
        let t = think(BASE, 5);
        assert_eq!(t.solution, Solution::default());
        assert_eq!(t.instr, instr_estimate(BASE, &Stats::default(), 0));
    }

    #[test]
    fn deterministic() {
        for arm in ARMS {
            assert_eq!(think(arm, 123).line.as_str(), think(arm, 123).line.as_str());
        }
    }

    /// The self-meter of each arm over 1,800 game seeds, how often the cap
    /// cut a solve, and the estimate of the same solves without the cap
    /// (the calibrated model applied to the uncapped work).
    /// `cargo test -p probe-solver --release -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn arm_report() {
        for arm in ARMS {
            let mut ops = Vec::new();
            let mut free = Vec::new();
            let mut cut = 0;
            let mut preds = Vec::new();
            let mut rounds = Vec::new();
            for seed in 0..1800 {
                let t = think(arm, seed);
                ops.push(t.self_ops());
                preds.push(u64::from(t.solution.stats.preds));
                rounds.push(u64::from(solve_counted(arm, seed, limits(arm)).1.rounds));
                cut += usize::from(t.solution.stats.cut);
                let inst = synth::generate(synth::frame_seed(SEED, seed.into(), arm.n), arm.n);
                let prep = Prepared::new(&inst);
                let mut stub = Stub::default();
                let none = Limits::NONE;
                let s = match arm.solver {
                    Solver::None => Solution::default(),
                    Solver::Greedy => solver::greedy(&inst, &prep, &mut stub, none),
                    Solver::GreedySwap => solver::greedy_swap(&inst, &prep, &mut stub, none),
                    Solver::Exhaustive => solver::exhaustive(&inst, &prep, &mut stub, none).unwrap(),
                };
                free.push(t.host + instr_estimate(arm, &s.stats, stub.iters));
            }
            for v in [&mut ops, &mut free, &mut preds, &mut rounds] {
                v.sort_unstable();
            }
            let over = free.iter().filter(|v| **v > ops::FRAME_BUDGET).count();
            println!(
                "ARM {} capped_self_p50={} capped_self_p90={} capped_self_p99={} capped_self_max={} cut={cut} preds_p50={} preds_p90={} preds_max={} rounds_p50={} rounds_p90={} rounds_max={} uncapped_est_p50={} uncapped_est_p99={} uncapped_est_max={} uncapped_over_500k={over}",
                arm.name,
                ops::percentile(&ops, 1, 2),
                ops::percentile(&ops, 9, 10),
                ops::percentile(&ops, 99, 100),
                ops.last().unwrap(),
                ops::percentile(&preds, 1, 2),
                ops::percentile(&preds, 9, 10),
                preds.last().unwrap(),
                ops::percentile(&rounds, 1, 2),
                ops::percentile(&rounds, 9, 10),
                rounds.last().unwrap(),
                ops::percentile(&free, 1, 2),
                ops::percentile(&free, 99, 100),
                free.last().unwrap(),
            );
        }
    }
    /// X7's rounds (W4 review M4): for every game of an X7 `raw.tsv`
    /// (`T13_RAW`), the host repeats the arm's capped solve on the logged
    /// instance seed with the round counter, checks that it did the same
    /// work as the engine's game (every logged counter, the value and
    /// `self`), and writes `file arm seed rounds preds same` to
    /// `T13_ROUNDS_OUT`. Run at the commit the X7 wasm files were built
    /// from: `T13_RAW=... T13_ROUNDS_OUT=... cargo test -p probe-solver
    /// --release -- --ignored x7_rounds`.
    #[test]
    #[ignore]
    fn x7_rounds() {
        use std::io::Write;
        let raw = std::fs::read_to_string(std::env::var("T13_RAW").expect("T13_RAW")).unwrap();
        let mut out = std::fs::File::create(std::env::var("T13_ROUNDS_OUT").expect("T13_ROUNDS_OUT")).unwrap();
        writeln!(out, "file\tarm\tseed\trounds\tpreds\tsame").unwrap();
        let mut lines = raw.lines();
        let head: Vec<&str> = lines.next().unwrap().split('\t').collect();
        let col = |k: &str| head.iter().position(|h| *h == k).unwrap();
        let (mut games, mut differ) = (0, 0);
        for line in lines {
            let f: Vec<&str> = line.split('\t').collect();
            let get = |k: &str| f.get(col(k)).copied().unwrap_or("");
            let Some(arm) = ARMS.iter().copied().find(|a| a.name == get("arm")) else { continue };
            let Ok(seed) = u32::from_str_radix(get("seed").trim_start_matches("0x"), 16) else { continue };
            let t = think(arm, seed);
            let (s, r) = solve_counted(arm, seed, limits(arm));
            let st = s.stats;
            let mine = [
                ("preds", st.preds.to_string()),
                ("evals", st.evals.to_string()),
                ("feas", st.feas.to_string()),
                ("subsets", st.subsets.to_string()),
                ("visits", st.visits.to_string()),
                ("iters", r.stub.iters.to_string()),
                ("picks", st.picks.to_string()),
                ("swaps", st.swaps.to_string()),
                ("passes", st.passes.to_string()),
                ("cut", u8::from(st.cut).to_string()),
                ("value", s.value.to_string()),
                ("self", t.self_ops().to_string()),
            ];
            let same = mine.iter().all(|(k, v)| get(k) == v);
            games += 1;
            differ += usize::from(!same);
            writeln!(out, "{}\t{}\t{}\t{}\t{}\t{}", get("file"), arm.name, get("seed"), r.rounds, st.preds,
                     if same { "yes" } else { "no" }).unwrap();
        }
        println!("X7_ROUNDS games={games} differ={differ}");
        assert_eq!(differ, 0, "the host's solve must repeat the engine's");
    }
}
