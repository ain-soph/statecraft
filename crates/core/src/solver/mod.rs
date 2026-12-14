//! The multi-select solver prototype (DESIGN 3.2, 3.3; P0-TASKS W4, T13).
//!
//! Each thinking step the decision layer has up to 32 candidate actions,
//! at most 4 per tactic family (DESIGN 3.3). This module picks the set to
//! run:
//!
//! - **Resources**: each candidate needs a vector of [`RESOURCES`]; the
//!   chosen set's sum must fit what is available.
//! - **Exclusion**: two candidates sharing an exclusive item (the same
//!   units, superweapon, transport, or the same target at the same time)
//!   cannot both run ([`Candidate::exclusive`]).
//! - **Prerequisites**: "suppress the anti-air before landing" is
//!   [`Candidate::requires`]; a candidate comes only with what it requires.
//! - **Synergy is not a hand-written bonus**: the predictor values each
//!   member given the whole set, so actions in the same time window pin the
//!   enemy's reserve away from each other ([`Stub`]). This is why every
//!   pick recomputes the members it touches.
//! - **Commitment**: [`State::Committed`] actions (already engaged) are
//!   fixed in the solution with their resources taken first;
//!   [`State::Running`] ones carry an incumbency bonus in the predictor so
//!   they are not overturned every step (DESIGN 3.3 "滞回与承诺").
//!
//! Solvers:
//! - [`greedy`]: add the candidate (with what it requires) of best marginal
//!   net value per share of its tightest remaining resource, recompute, and
//!   repeat while one adds value;
//! - [`improve`]: then swap moves, "add one, drop up to two" (DESIGN 3.3,
//!   Astra), best improvement per pass;
//! - [`exhaustive`]: every subset of the free candidates, for the online
//!   question "exhaust at most 8" (T13) and the offline check at 12.
//!
//! Every solver reports [`Stats`] (predictor calls and the loop counts the
//! cost model prices) and honours [`Limits`] (a cap on the estimated cost
//! of the work so far, which the bot's scheduler sets from the decision
//! slot of its frame budget, DESIGN 2.8 strategy 1). The predictor is a trait: the stub here, the inference
//! interface later (DESIGN 2.3; its op charge comes from T19).
//!
//! The predictor contract the solvers rely on: a member's value depends
//! only on the members of the set in its own time window
//! ([`Candidate::window`]). Fixed capacity, integers only, no panics.

pub mod synth;

/// Candidates one solve takes at most (DESIGN 3.3: at most 4 per family,
/// 32 in all).
pub const MAX_CANDIDATES: usize = 32;
/// Candidates of one tactic family at most.
pub const MAX_PER_FAMILY: usize = 4;
/// Entries of the resource vector: ground, air, naval and infantry units,
/// transport capacity, cash, production-line time, superweapon charge
/// (DESIGN 3.3 "资源向量").
pub const RESOURCES: usize = 8;
/// Time windows; actions interact only within one.
pub const WINDOWS: usize = 4;
/// Free candidates [`exhaustive`] takes at most (subsets fit a `u32`; the
/// online question is at most 8, the offline check at most 12).
pub const MAX_EXHAUSTIVE: usize = 16;
/// Swap passes [`improve`] makes at most.
pub const MAX_PASSES: u32 = 4;

/// A set of candidates, bit `i` for candidate `i`.
pub type Set = u32;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    /// Not running: the solver may pick it or not.
    #[default]
    Fresh,
    /// Running but not engaged: the predictor adds an incumbency bonus.
    Running,
    /// Engaged: always in the solution, resources taken first.
    Committed,
}

/// What the predictor reads about one candidate (the stub's inputs; the
/// real model takes the family's inputs of DESIGN 3.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Features {
    /// Strength we send.
    pub force: u32,
    /// Defence at the target.
    pub defense: u32,
    /// Enemy reserve that can come back in time.
    pub reserve: u32,
    /// Enemy reserve this action pins down for other actions of its window
    /// in other sectors.
    pub pin: u32,
    /// Expected gain when it succeeds (credits).
    pub gain: u32,
    /// Cost when it fails.
    pub fail: u32,
    /// Value of our units exposed (expected loss scales with it).
    pub exposure: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Candidate {
    /// Tactic family (DESIGN 3.1 table).
    pub family: u8,
    /// Time window, below [`WINDOWS`].
    pub window: u8,
    /// Direction; pinning works only across sectors.
    pub sector: u8,
    pub state: State,
    pub need: [u32; RESOURCES],
    /// Exclusive items; two candidates sharing one conflict.
    pub exclusive: u32,
    /// Candidates that must be chosen with this one.
    pub requires: Set,
    pub f: Features,
}

/// One solve's input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instance {
    pub cands: [Candidate; MAX_CANDIDATES],
    /// Candidates in use: `cands[..n]`.
    pub n: usize,
    pub avail: [u32; RESOURCES],
    /// Our and the enemy's total force value (DESIGN 3.2 "全队比例").
    pub own_total: u32,
    pub enemy_total: u32,
}

impl Default for Instance {
    fn default() -> Self {
        Self {
            cands: [Candidate::default(); MAX_CANDIDATES],
            n: 0,
            avail: [0; RESOURCES],
            own_total: 1,
            enemy_total: 1,
        }
    }
}

/// The bits of `set`, lowest first.
#[derive(Clone, Copy)]
pub struct Bits(pub Set);

impl Iterator for Bits {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        if self.0 == 0 {
            return None;
        }
        let i = self.0.trailing_zeros();
        self.0 &= self.0 - 1;
        Some(i as usize)
    }
}

const fn bit(i: usize) -> Set {
    if i < MAX_CANDIDATES { 1 << i } else { 0 }
}

/// The candidates in use, `(1 << n) - 1`.
pub const fn all(n: usize) -> Set {
    if n >= MAX_CANDIDATES { Set::MAX } else { (1 << n) - 1 }
}

/// Values a candidate given the set it runs in.
pub trait Predictor {
    /// The net value of candidate `c` (a member of `set`) when `set` runs
    /// together (DESIGN 3.2: success-weighted gain, minus failure cost,
    /// minus losses weighted by the force ratio). It may read only the
    /// members of `set` in `c`'s window.
    fn value(&mut self, inst: &Instance, c: usize, set: Set) -> i64;

    /// A round boundary: the solver's next calls depend on the answers
    /// since the previous boundary, while the calls between two boundaries
    /// do not depend on each other's answers, so a batched predictor (the
    /// inference interface, DESIGN 2.3) could ask them as one batch. The
    /// solvers call it after each greedy step, after each phase of a swap
    /// pass and once at the end of [`exhaustive`]; the refill moves of a
    /// pass are counted one after another, as the code runs them. The
    /// default does nothing; a counter of boundaries that had calls before
    /// them gives a solve's rounds (T13, W4 review M4).
    fn flush(&mut self) {}
}

/// The predictor stub of T13: an integer formula of the candidate's
/// features and of the enemy reserve its window's other sectors pin down.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stub {
    pub calls: u32,
    /// Set members the calls looked at (the stub's own work, for the
    /// cost model).
    pub iters: u32,
}

/// The incumbency bonus of a [`State::Running`] action: this fraction of
/// its gain (1/`RUNNING_BONUS_DIV`).
pub const RUNNING_BONUS_DIV: i64 = 5;

impl Predictor for Stub {
    fn value(&mut self, inst: &Instance, c: usize, set: Set) -> i64 {
        self.calls = self.calls.saturating_add(1);
        let Some(me) = inst.cands.get(c) else {
            return 0;
        };
        let mut pinned: i64 = 0;
        for i in Bits(set & !bit(c)) {
            if let Some(o) = inst.cands.get(i)
                && o.window == me.window
                && o.sector != me.sector
            {
                pinned += i64::from(o.f.pin);
            }
            self.iters = self.iters.saturating_add(1);
        }
        let f = me.f;
        let force = i64::from(f.force);
        let against = i64::from(f.defense) + (i64::from(f.reserve) - pinned).max(0);
        let total = force + against;
        // Success chance in permille.
        let p = (force * 1000).checked_div(total).unwrap_or(0);
        let win = p * i64::from(f.gain) / 1000;
        let lose = (1000 - p) * i64::from(f.fail) / 1000;
        let loss = (i64::from(f.exposure) * against).checked_div(total).unwrap_or(0);
        let ratio = (loss * i64::from(inst.enemy_total))
            .checked_div(i64::from(inst.own_total.max(1)))
            .unwrap_or(0);
        let mut value = win - lose - ratio;
        if me.state == State::Running {
            value += i64::from(f.gain) / RUNNING_BONUS_DIV;
        }
        value
    }
}

/// What a solve did, for the cost model and the T13 log line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    /// Predictor calls.
    pub preds: u32,
    /// Moves or additions weighed (greedy: candidate x step; improve:
    /// add-drop combinations; exhaustive: 0).
    pub evals: u32,
    /// Feasibility checks of a whole set (improve and exhaustive).
    pub feas: u32,
    /// Subsets enumerated (exhaustive).
    pub subsets: u32,
    /// Set members visited by feasibility checks and objective updates
    /// (the solver's work that grows with the set's size).
    pub visits: u32,
    /// Greedy additions made.
    pub picks: u32,
    /// Swap moves applied.
    pub swaps: u32,
    /// Swap passes run.
    pub passes: u32,
    /// The predictor-call cap stopped the search early.
    pub cut: bool,
}

/// Caps on one solve's work: the search stops (keeping the best set so far,
/// `Stats::cut`) once `model`'s estimate of the work done reaches
/// `budget`. Checked before each move, so one move (at most one greedy
/// step's candidate or one swap's predictor calls) may pass it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub budget: u64,
    pub model: CostModel,
}

impl Limits {
    pub const NONE: Self = Self {
        budget: u64::MAX,
        model: CostModel::ZERO,
    };

    /// A cap of `max` predictor calls, nothing else counted.
    pub const fn preds(max: u32) -> Self {
        Self {
            budget: max as u64,
            model: CostModel {
                per_pred: 1,
                ..CostModel::ZERO
            },
        }
    }

    fn spent(&self, stats: &Stats) -> bool {
        self.model.estimate(stats) >= self.budget
    }
}

/// A solve's answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Solution {
    pub set: Set,
    /// The objective: the members' values summed.
    pub value: i64,
    pub stats: Stats,
}

/// Facts about an instance every solver needs, computed once.
#[derive(Clone, Copy, Debug)]
pub struct Prepared {
    /// Candidates in use.
    pub all: Set,
    pub committed: Set,
    /// Each candidate with everything it requires, transitively.
    pub closure: [Set; MAX_CANDIDATES],
    /// Each candidate's dependents: those whose closure holds it.
    pub dependents: [Set; MAX_CANDIDATES],
    /// The candidates of each window.
    pub window: [Set; WINDOWS],
}

impl Prepared {
    pub fn new(inst: &Instance) -> Self {
        let all = all(inst.n.min(MAX_CANDIDATES));
        let mut p = Self {
            all,
            committed: 0,
            closure: [0; MAX_CANDIDATES],
            dependents: [0; MAX_CANDIDATES],
            window: [0; WINDOWS],
        };
        for i in Bits(all) {
            if let Some(c) = inst.cands.get(i) {
                if c.state == State::Committed {
                    p.committed |= bit(i);
                }
                if let Some(w) = p.window.get_mut(usize::from(c.window)) {
                    *w |= bit(i);
                }
            }
        }
        for i in Bits(all) {
            // At most 32 rounds: each adds a bit or ends.
            let mut set = bit(i);
            for _ in 0..MAX_CANDIDATES {
                let mut more = set;
                for k in Bits(set) {
                    more |= inst.cands.get(k).map_or(0, |c| c.requires) & all;
                }
                if more == set {
                    break;
                }
                set = more;
            }
            if let Some(slot) = p.closure.get_mut(i) {
                *slot = set;
            }
            for k in Bits(set & !bit(i)) {
                if let Some(d) = p.dependents.get_mut(k) {
                    *d |= bit(i);
                }
            }
        }
        p
    }

    fn closure_of(&self, i: usize) -> Set {
        self.closure.get(i).copied().unwrap_or(0)
    }

    /// `set` and every member's dependents.
    fn with_dependents(&self, set: Set) -> Set {
        Bits(set).fold(set, |acc, i| acc | self.dependents.get(i).copied().unwrap_or(0))
    }

    /// The candidates sharing a window with any member of `set`.
    fn windows_of(&self, inst: &Instance, set: Set) -> Set {
        Bits(set).fold(0, |acc, i| {
            let w = inst.cands.get(i).map_or(usize::MAX, |c| usize::from(c.window));
            acc | self.window.get(w).copied().unwrap_or(0)
        })
    }
}

/// Resources `set` needs, summed (saturating).
fn need_of(inst: &Instance, set: Set) -> [u32; RESOURCES] {
    let mut sum = [0u32; RESOURCES];
    for i in Bits(set) {
        if let Some(c) = inst.cands.get(i) {
            for (s, n) in sum.iter_mut().zip(c.need.iter()) {
                *s = s.saturating_add(*n);
            }
        }
    }
    sum
}

/// Whether `set`'s members share no exclusive item.
fn disjoint(inst: &Instance, set: Set, mut items: u32) -> bool {
    for i in Bits(set) {
        let e = inst.cands.get(i).map_or(0, |c| c.exclusive);
        if items & e != 0 {
            return false;
        }
        items |= e;
    }
    true
}

fn items_of(inst: &Instance, set: Set) -> u32 {
    Bits(set).fold(0, |acc, i| acc | inst.cands.get(i).map_or(0, |c| c.exclusive))
}

/// Whether `set` can run: its needs fit, no two members share an exclusive
/// item, and each member's prerequisites are in it. The committed actions
/// are not checked against each other's needs (they run regardless).
pub fn feasible(inst: &Instance, prep: &Prepared, set: Set) -> bool {
    if set & !prep.all != 0 {
        return false;
    }
    let need = need_of(inst, set & !prep.committed);
    let base = need_of(inst, prep.committed);
    let fits = need
        .iter()
        .zip(base.iter())
        .zip(inst.avail.iter())
        .all(|((n, b), a)| *n <= a.saturating_sub(*b));
    fits && disjoint(inst, set, 0)
        && Bits(set).all(|i| {
            let req = inst.cands.get(i).map_or(0, |c| c.requires);
            req & !set == 0
        })
}

/// The objective of `set`: every member's value summed (one predictor call
/// each).
pub fn objective<P: Predictor>(inst: &Instance, set: Set, pred: &mut P, stats: &mut Stats) -> i64 {
    part(inst, set, set, pred, stats)
}

/// The values of `members` (a part of `set`) when `set` runs, summed.
fn part<P: Predictor>(inst: &Instance, members: Set, set: Set, pred: &mut P, stats: &mut Stats) -> i64 {
    let mut sum = 0i64;
    for i in Bits(members) {
        sum += pred.value(inst, i, set);
        stats.preds = stats.preds.saturating_add(1);
    }
    sum
}

/// The working state of [`greedy`] and [`improve`]: the chosen set, each
/// member's current value and their sum.
#[derive(Clone, Copy)]
struct Work {
    set: Set,
    val: [i64; MAX_CANDIDATES],
    total: i64,
}

impl Work {
    fn new<P: Predictor>(inst: &Instance, set: Set, pred: &mut P, stats: &mut Stats) -> Self {
        let mut w = Self {
            set,
            val: [0; MAX_CANDIDATES],
            total: 0,
        };
        for i in Bits(set) {
            let v = pred.value(inst, i, set);
            stats.preds = stats.preds.saturating_add(1);
            if let Some(slot) = w.val.get_mut(i) {
                *slot = v;
            }
            w.total += v;
        }
        w
    }

    fn val_of(&self, i: usize) -> i64 {
        self.val.get(i).copied().unwrap_or(0)
    }

    /// The objective of `next` and the new values of the members whose
    /// values can differ from the current set's: those in the windows of
    /// the changed members (the predictor contract).
    fn try_set<P: Predictor>(
        &self,
        inst: &Instance,
        prep: &Prepared,
        next: Set,
        pred: &mut P,
        stats: &mut Stats,
        fresh: &mut [i64; MAX_CANDIDATES],
    ) -> i64 {
        let touched = prep.windows_of(inst, self.set ^ next);
        let mut total = self.total;
        stats.visits = stats.visits.saturating_add((self.set & touched).count_ones());
        for i in Bits(self.set & touched) {
            total -= self.val_of(i);
        }
        for i in Bits(next & touched) {
            let v = pred.value(inst, i, next);
            stats.preds = stats.preds.saturating_add(1);
            if let Some(slot) = fresh.get_mut(i) {
                *slot = v;
            }
            total += v;
        }
        total
    }

    fn apply(&mut self, inst: &Instance, prep: &Prepared, next: Set, fresh: &[i64; MAX_CANDIDATES], total: i64) {
        let touched = prep.windows_of(inst, self.set ^ next);
        for i in Bits(next & touched) {
            if let (Some(slot), Some(v)) = (self.val.get_mut(i), fresh.get(i)) {
                *slot = *v;
            }
        }
        self.set = next;
        self.total = total;
    }
}

/// The share (permille, at least 1) of its tightest remaining resource that
/// `need` takes, or `None` when it does not fit.
fn tightest(need: &[u32; RESOURCES], left: &[u32; RESOURCES]) -> Option<u64> {
    let mut worst = 1u64;
    for (n, l) in need.iter().zip(left.iter()) {
        if *n == 0 {
            continue;
        }
        if n > l {
            return None;
        }
        // n <= l and n > 0, so l > 0.
        let share = (u64::from(*n) * 1000 + u64::from(*l) - 1)
            .checked_div(u64::from(*l))
            .unwrap_or(u64::MAX);
        worst = worst.max(share);
    }
    Some(worst)
}

/// Greedy selection: start from the committed actions; each step adds the
/// candidate (with its missing prerequisites) of the best marginal net value
/// per share of its tightest remaining resource ("边际净值 ÷ 最紧缺资源"),
/// among those that fit and add value; ties go to the lower index.
pub fn greedy<P: Predictor>(inst: &Instance, prep: &Prepared, pred: &mut P, limits: Limits) -> Solution {
    let mut stats = Stats::default();
    let mut work = Work::new(inst, prep.committed, pred, &mut stats);
    greedy_from(inst, prep, pred, limits, &mut work, &mut stats, 0);
    Solution {
        set: work.set,
        value: work.total,
        stats,
    }
}

fn greedy_from<P: Predictor>(
    inst: &Instance,
    prep: &Prepared,
    pred: &mut P,
    limits: Limits,
    work: &mut Work,
    stats: &mut Stats,
    exclude: Set,
) {
    let mut left = inst.avail;
    let used = need_of(inst, work.set);
    for (l, u) in left.iter_mut().zip(used.iter()) {
        *l = l.saturating_sub(*u);
    }
    let mut items = items_of(inst, work.set);
    let mut fresh = [0i64; MAX_CANDIDATES];
    let mut best_fresh = [0i64; MAX_CANDIDATES];
    loop {
        // (gain, share, added set, objective)
        let mut best: Option<(i64, u64, Set, i64)> = None;
        for j in Bits(prep.all & !work.set & !prep.committed & !exclude) {
            if limits.spent(stats) {
                stats.cut = true;
                break;
            }
            let add = prep.closure_of(j) & !work.set;
            if add & (prep.committed | exclude) != 0 {
                continue;
            }
            stats.evals = stats.evals.saturating_add(1);
            stats.visits = stats.visits.saturating_add(add.count_ones());
            if !disjoint(inst, add, items) {
                continue;
            }
            let need = need_of(inst, add);
            let Some(share) = tightest(&need, &left) else {
                continue;
            };
            let next = work.set | add;
            let total = work.try_set(inst, prep, next, pred, stats, &mut fresh);
            let gain = total - work.total;
            if gain <= 0 {
                continue;
            }
            // gain / share > best_gain / best_share, cross-multiplied
            // (gains stay far below 2^63 / 1000).
            let better = match best {
                None => true,
                Some((bg, bs, _, _)) => {
                    i128::from(gain) * i128::from(bs) > i128::from(bg) * i128::from(share)
                }
            };
            if better {
                best = Some((gain, share, add, total));
                best_fresh = fresh;
            }
        }
        pred.flush();
        let Some((_, _, add, total)) = best else {
            break;
        };
        let next = work.set | add;
        work.apply(inst, prep, next, &best_fresh, total);
        let need = need_of(inst, add);
        for (l, n) in left.iter_mut().zip(need.iter()) {
            *l = l.saturating_sub(*n);
        }
        items |= items_of(inst, add);
        stats.picks = stats.picks.saturating_add(1);
        if stats.cut {
            break;
        }
    }
}

/// Swap improvement after [`greedy`] ("加一换二", DESIGN 3.3). Each pass
/// weighs every move "add one free candidate (with its prerequisites), drop
/// zero, one or two chosen ones (with their dependents)"; when none of them
/// improves, it weighs adding two free candidates that pin for each other
/// (same window, other sectors; neither may pay alone), and then "drop one
/// chosen candidate (with its dependents) and refill greedily without it",
/// which covers dropping one for two. The best
/// strict improvement is applied, followed by a greedy refill; at most
/// [`MAX_PASSES`] passes. Committed actions never drop.
pub fn improve<P: Predictor>(
    inst: &Instance,
    prep: &Prepared,
    pred: &mut P,
    limits: Limits,
    start: Solution,
) -> Solution {
    let mut stats = start.stats;
    let mut work = Work::new(inst, start.set, pred, &mut stats);
    improve_from(inst, prep, pred, limits, &mut work, &mut stats);
    Solution {
        set: work.set,
        value: work.total,
        stats,
    }
}

fn improve_from<P: Predictor>(
    inst: &Instance,
    prep: &Prepared,
    pred: &mut P,
    limits: Limits,
    work: &mut Work,
    stats: &mut Stats,
) {
    let mut fresh = [0i64; MAX_CANDIDATES];
    for _ in 0..MAX_PASSES {
        if stats.cut {
            break;
        }
        stats.passes = stats.passes.saturating_add(1);
        let droppable = work.set & !prep.committed;
        let mut singles: [Set; MAX_CANDIDATES] = [0; MAX_CANDIDATES];
        let mut ns = 0usize;
        for (slot, a) in singles.iter_mut().zip(Bits(droppable)) {
            *slot = bit(a);
            ns += 1;
        }
        let mut best: Option<Work> = None;
        'moves: for j in Bits(prep.all & !work.set & !prep.committed) {
            // Drop sets: none, then {a} and {a, b} with a < b.
            let mut m = Move { work, j, stats: &mut *stats, fresh: &mut fresh, best: &mut best };
            if !m.weigh(inst, prep, pred, limits, 0) {
                break 'moves;
            }
            for (k, &one) in singles.iter().enumerate().take(ns) {
                if !m.weigh(inst, prep, pred, limits, one) {
                    break 'moves;
                }
                for &other in singles.iter().take(ns).skip(k + 1) {
                    if !m.weigh(inst, prep, pred, limits, one | other) {
                        break 'moves;
                    }
                }
            }
        }
        pred.flush();
        if best.is_none() && !stats.cut {
            // Pairs that pin for each other (same window, other sector):
            // neither may pay alone.
            let free = prep.all & !work.set & !prep.committed;
            'pairs: for j in Bits(free) {
                let Some(cj) = inst.cands.get(j) else { continue };
                let partners = prep.window.get(usize::from(cj.window)).copied().unwrap_or(0);
                for k in Bits(free & partners & !all(j + 1)) {
                    if inst.cands.get(k).is_none_or(|ck| ck.sector == cj.sector) {
                        continue;
                    }
                    let mut m = Move { work, j, stats: &mut *stats, fresh: &mut fresh, best: &mut best };
                    if !m.weigh_add(inst, prep, pred, limits, prep.closure_of(k)) {
                        break 'pairs;
                    }
                }
            }
            pred.flush();
        }
        if best.is_none() && !stats.cut {
            for &one in singles.iter().take(ns) {
                if limits.spent(stats) {
                    stats.cut = true;
                    break;
                }
                stats.evals = stats.evals.saturating_add(1);
                let dropped = prep.with_dependents(one) & work.set;
                if dropped & prep.committed != 0 {
                    continue;
                }
                let kept = work.set & !dropped;
                let total = work.try_set(inst, prep, kept, pred, stats, &mut fresh);
                let mut trial = *work;
                trial.apply(inst, prep, kept, &fresh, total);
                greedy_from(inst, prep, pred, limits, &mut trial, stats, dropped);
                let target = best.map_or(work.total, |b| b.total);
                if trial.total > target {
                    best = Some(trial);
                }
            }
            pred.flush();
        }
        match best {
            Some(next) => {
                *work = next;
                stats.swaps = stats.swaps.saturating_add(1);
                greedy_from(inst, prep, pred, limits, work, stats, 0);
            }
            None => break,
        }
    }
}

/// One free candidate's moves in a pass of [`improve`].
struct Move<'a> {
    work: &'a Work,
    j: usize,
    stats: &'a mut Stats,
    fresh: &'a mut [i64; MAX_CANDIDATES],
    best: &'a mut Option<Work>,
}

impl Move<'_> {
    /// Weighs adding `j` and dropping `drop`; `false` when the predictor
    /// cap is hit.
    fn weigh<P: Predictor>(&mut self, inst: &Instance, prep: &Prepared, pred: &mut P, limits: Limits, drop: Set) -> bool {
        self.weigh_move(inst, prep, pred, limits, drop, 0)
    }

    /// Weighs adding `j` and `also` together, dropping nothing.
    fn weigh_add<P: Predictor>(&mut self, inst: &Instance, prep: &Prepared, pred: &mut P, limits: Limits, also: Set) -> bool {
        self.weigh_move(inst, prep, pred, limits, 0, also)
    }

    fn weigh_move<P: Predictor>(
        &mut self,
        inst: &Instance,
        prep: &Prepared,
        pred: &mut P,
        limits: Limits,
        drop: Set,
        also: Set,
    ) -> bool {
        if limits.spent(self.stats) {
            self.stats.cut = true;
            return false;
        }
        self.stats.evals = self.stats.evals.saturating_add(1);
        let dropped = prep.with_dependents(drop) & self.work.set;
        if dropped & prep.committed != 0 {
            return true;
        }
        let next = (self.work.set & !dropped) | prep.closure_of(self.j) | also;
        self.stats.feas = self.stats.feas.saturating_add(1);
        self.stats.visits = self.stats.visits.saturating_add(next.count_ones());
        if !feasible(inst, prep, next) {
            return true;
        }
        let total = self.work.try_set(inst, prep, next, pred, self.stats, self.fresh);
        let target = self.best.map_or(self.work.total, |b| b.total);
        if total > target {
            let mut trial = *self.work;
            trial.apply(inst, prep, next, self.fresh, total);
            *self.best = Some(trial);
        }
        true
    }
}

/// Greedy, then swap improvement.
pub fn greedy_swap<P: Predictor>(inst: &Instance, prep: &Prepared, pred: &mut P, limits: Limits) -> Solution {
    let mut stats = Stats::default();
    let mut work = Work::new(inst, prep.committed, pred, &mut stats);
    greedy_from(inst, prep, pred, limits, &mut work, &mut stats, 0);
    improve_from(inst, prep, pred, limits, &mut work, &mut stats);
    Solution {
        set: work.set,
        value: work.total,
        stats,
    }
}

/// The best feasible set over every subset of the free (non-committed)
/// candidates, committed ones always in; among equal values the smallest
/// set mask wins. Depth-first over the free candidates in index order,
/// excluding before including, so a branch whose resources or exclusive
/// items already clash is cut where it clashes; prerequisites are checked
/// at the leaves. A leaf's objective is the sum of its windows' parts, and
/// by the predictor contract a window's part depends only on the set's
/// members in that window, so each part is computed once per subset of the
/// window's free candidates and remembered (when every window has at most
/// [`MEMO_WINDOW`] free candidates; otherwise every leaf asks the
/// predictor for every member). `None` past [`MAX_EXHAUSTIVE`] free
/// candidates. The cost cap ends the search early (`cut`).
///
/// `Stats`: `feas` counts inclusion checks, `subsets` the leaves reached
/// (sets that fit resources and items), `visits` their members, `evals`
/// the window parts looked up.
pub fn exhaustive<P: Predictor>(inst: &Instance, prep: &Prepared, pred: &mut P, limits: Limits) -> Option<Solution> {
    let free = prep.all & !prep.committed;
    let count = free.count_ones() as usize;
    if count > MAX_EXHAUSTIVE {
        return None;
    }
    let mut left = inst.avail;
    for (l, n) in left.iter_mut().zip(need_of(inst, prep.committed).iter()) {
        *l = l.saturating_sub(*n);
    }
    let mut search = Search {
        inst,
        pred,
        limits,
        free: [0; MAX_EXHAUSTIVE],
        count,
        stats: Stats::default(),
        best: None,
        windows: prep.window,
        memo: None,
    };
    for (slot, i) in search.free.iter_mut().zip(Bits(free)) {
        *slot = i;
    }
    if prep.window.iter().all(|w| (w & free).count_ones() as usize <= MEMO_WINDOW) {
        search.memo = Some(Memo::new(prep, free));
    }
    search.go(0, prep.committed, left, items_of(inst, prep.committed));
    search.pred.flush();
    let stats = search.stats;
    let (value, set) = search.best.unwrap_or((0, prep.committed));
    Some(Solution { set, value, stats })
}

/// Free candidates per window up to which [`exhaustive`] remembers window
/// parts (a table of `2^MEMO_WINDOW` values per window).
pub const MEMO_WINDOW: usize = 8;

/// Remembered window parts of [`exhaustive`]: per window, its free
/// candidates and one value per subset of them.
struct Memo {
    free: [[Set; MEMO_WINDOW]; WINDOWS],
    count: [usize; WINDOWS],
    value: [[i64; 1 << MEMO_WINDOW]; WINDOWS],
    known: [[u32; (1 << MEMO_WINDOW) / 32]; WINDOWS],
}

impl Memo {
    fn new(prep: &Prepared, free: Set) -> Self {
        let mut m = Self {
            free: [[0; MEMO_WINDOW]; WINDOWS],
            count: [0; WINDOWS],
            value: [[0; 1 << MEMO_WINDOW]; WINDOWS],
            known: [[0; (1 << MEMO_WINDOW) / 32]; WINDOWS],
        };
        for ((slots, count), w) in m.free.iter_mut().zip(m.count.iter_mut()).zip(prep.window.iter()) {
            for (slot, i) in slots.iter_mut().zip(Bits(w & free)) {
                *slot = bit(i);
                *count += 1;
            }
        }
        m
    }
}

/// The depth-first search of [`exhaustive`].
struct Search<'a, P> {
    inst: &'a Instance,
    pred: &'a mut P,
    limits: Limits,
    /// The free candidates, ascending.
    free: [usize; MAX_EXHAUSTIVE],
    count: usize,
    stats: Stats,
    best: Option<(i64, Set)>,
    /// The candidates of each window.
    windows: [Set; WINDOWS],
    memo: Option<Memo>,
}

impl<P: Predictor> Search<'_, P> {
    /// Decides free candidate `d` onwards given `set` so far, the resources
    /// `left` and the exclusive `items` taken. Depth at most
    /// [`MAX_EXHAUSTIVE`].
    fn go(&mut self, d: usize, set: Set, left: [u32; RESOURCES], items: u32) {
        if self.stats.cut {
            return;
        }
        if d >= self.count {
            self.leaf(set);
            return;
        }
        let Some(&i) = self.free.get(d) else {
            return;
        };
        self.go(d + 1, set, left, items);
        let Some(c) = self.inst.cands.get(i) else {
            return;
        };
        self.stats.feas = self.stats.feas.saturating_add(1);
        if c.exclusive & items != 0 {
            return;
        }
        let mut rest = left;
        for (l, n) in rest.iter_mut().zip(c.need.iter()) {
            if *n > *l {
                return;
            }
            *l -= *n;
        }
        self.go(d + 1, set | bit(i), rest, items | c.exclusive);
    }

    fn leaf(&mut self, set: Set) {
        if self.limits.spent(&self.stats) {
            self.stats.cut = true;
            return;
        }
        self.stats.subsets = self.stats.subsets.saturating_add(1);
        self.stats.visits = self.stats.visits.saturating_add(set.count_ones());
        let inst = self.inst;
        if !Bits(set).all(|i| inst.cands.get(i).map_or(0, |c| c.requires) & !set == 0) {
            return;
        }
        let v = match self.memo.as_mut() {
            None => objective(inst, set, self.pred, &mut self.stats),
            Some(memo) => {
                let mut v = 0i64;
                for w in 0..WINDOWS {
                    self.stats.evals = self.stats.evals.saturating_add(1);
                    let (Some(slots), Some(&count)) = (memo.free.get(w), memo.count.get(w)) else {
                        continue;
                    };
                    let key = slots
                        .iter()
                        .take(count)
                        .enumerate()
                        .fold(0usize, |k, (j, b)| if set & b != 0 { k | (1 << j) } else { k });
                    let (Some(values), Some(known)) = (memo.value.get_mut(w), memo.known.get_mut(w)) else {
                        continue;
                    };
                    let (Some(word), Some(slot)) = (known.get_mut(key / 32), values.get_mut(key)) else {
                        continue;
                    };
                    if *word & (1 << (key % 32)) == 0 {
                        let members = set & self.windows.get(w).copied().unwrap_or(0);
                        *slot = part(inst, members, set, self.pred, &mut self.stats);
                        *word |= 1 << (key % 32);
                    }
                    v += *slot;
                }
                v
            }
        };
        let better = match self.best {
            None => true,
            Some((bv, bs)) => v > bv || (v == bv && set < bs),
        };
        if better {
            self.best = Some((v, set));
        }
    }
}

/// Estimated wasm instruction operations of a solve, from its [`Stats`]:
/// `base + per_pred·preds + per_eval·evals + per_feas·feas +
/// per_subset·subsets + per_visit·visits + per_pick·picks +
/// per_pass·passes`. The bot adds it to its [`crate::ops::Meter`];
/// T13 compares the total with the engine's count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CostModel {
    pub base: u64,
    pub per_pred: u64,
    pub per_eval: u64,
    pub per_feas: u64,
    pub per_subset: u64,
    pub per_visit: u64,
    pub per_pick: u64,
    pub per_pass: u64,
}

impl CostModel {
    pub const ZERO: Self = Self {
        base: 0,
        per_pred: 0,
        per_eval: 0,
        per_feas: 0,
        per_subset: 0,
        per_visit: 0,
        per_pick: 0,
        per_pass: 0,
    };

    pub fn estimate(&self, s: &Stats) -> u64 {
        self.base
            .saturating_add(self.per_pred.saturating_mul(u64::from(s.preds)))
            .saturating_add(self.per_eval.saturating_mul(u64::from(s.evals)))
            .saturating_add(self.per_feas.saturating_mul(u64::from(s.feas)))
            .saturating_add(self.per_subset.saturating_mul(u64::from(s.subsets)))
            .saturating_add(self.per_visit.saturating_mul(u64::from(s.visits)))
            .saturating_add(self.per_pick.saturating_mul(u64::from(s.picks)))
            .saturating_add(self.per_pass.saturating_mul(u64::from(s.passes)))
    }
}

#[cfg(test)]
mod tests;
