use super::synth::{self, generate};
use super::*;

/// A candidate needing `need` of resource 0 only, valued by the stub at
/// about `gain` (force 1000 against nothing: p = 1000, no loss).
fn plain(need0: u32, gain: u32) -> Candidate {
    let mut need = [0; RESOURCES];
    need[0] = need0;
    Candidate {
        need,
        f: Features {
            force: 1000,
            gain,
            ..Features::default()
        },
        ..Candidate::default()
    }
}

fn instance(cands: &[Candidate], avail0: u32) -> Instance {
    let mut inst = Instance::default();
    for (slot, c) in inst.cands.iter_mut().zip(cands) {
        *slot = *c;
    }
    inst.n = cands.len();
    inst.avail = [u32::MAX / 4; RESOURCES];
    inst.avail[0] = avail0;
    inst
}

#[test]
fn bits_and_all() {
    assert_eq!(Bits(0b1010_0001).collect::<Vec<_>>(), vec![0, 5, 7]);
    assert_eq!(Bits(0).count(), 0);
    assert_eq!(Bits(u32::MAX).count(), 32);
    assert_eq!(all(0), 0);
    assert_eq!(all(3), 0b111);
    assert_eq!(all(32), u32::MAX);
    assert_eq!(all(40), u32::MAX);
}

#[test]
fn prepared_closure_dependents_windows() {
    let mut cands = [plain(1, 100); 5];
    cands[2].requires = 0b010; // 2 needs 1
    cands[1].requires = 0b001; // 1 needs 0
    cands[4].requires = 0b100; // 4 needs 2
    cands[3].state = State::Committed;
    cands[3].window = 2;
    cands[4].window = 2;
    let inst = instance(&cands, 100);
    let p = Prepared::new(&inst);
    assert_eq!(p.all, 0b11111);
    assert_eq!(p.committed, 0b01000);
    assert_eq!(p.closure[2], 0b00111, "transitive");
    assert_eq!(p.closure[4], 0b10111);
    assert_eq!(p.closure[0], 0b00001);
    assert_eq!(p.dependents[0], 0b10110);
    assert_eq!(p.dependents[2], 0b10000);
    assert_eq!(p.dependents[4], 0);
    assert_eq!(p.window[0], 0b00111);
    assert_eq!(p.window[2], 0b11000);
    assert_eq!(p.with_dependents(0b00010), 0b10110);
}

#[test]
fn feasibility_rules() {
    let mut cands = [plain(4, 100); 4];
    cands[0].exclusive = 0b1;
    cands[1].exclusive = 0b1;
    cands[3].requires = 0b100;
    let inst = instance(&cands, 10);
    let p = Prepared::new(&inst);
    assert!(feasible(&inst, &p, 0b0001));
    assert!(!feasible(&inst, &p, 0b0011), "shared exclusive item");
    assert!(feasible(&inst, &p, 0b0101));
    assert!(!feasible(&inst, &p, 0b1000), "prerequisite missing");
    assert!(!feasible(&inst, &p, 0b1101), "12 of 10");
    assert!(feasible(&inst, &p, 0b1100));
    assert!(!feasible(&inst, &p, 0b10000), "not a candidate");
    // A committed action's needs come first.
    let mut cands2 = cands;
    cands2[2].state = State::Committed;
    let inst2 = instance(&cands2, 10);
    let p2 = Prepared::new(&inst2);
    assert!(feasible(&inst2, &p2, 0b1100));
    assert!(!feasible(&inst2, &p2, 0b1101));
}

#[test]
fn stub_values_pinning_within_a_window_across_sectors() {
    let mut a = plain(1, 1000);
    a.f = Features {
        force: 50,
        defense: 0,
        reserve: 50,
        pin: 0,
        gain: 1000,
        fail: 0,
        exposure: 0,
    };
    let mut b = a;
    b.f.pin = 50;
    b.sector = 1;
    let inst = instance(&[a, b], 100);
    let mut s = Stub::default();
    // Alone: p = 500 permille.
    assert_eq!(s.value(&inst, 0, 0b01), 500);
    // b in another sector of the same window pins the whole reserve.
    assert_eq!(s.value(&inst, 0, 0b11), 1000);
    // Same sector: no pinning.
    let mut b2 = b;
    b2.sector = 0;
    let inst2 = instance(&[a, b2], 100);
    assert_eq!(s.value(&inst2, 0, 0b11), 500);
    // Another window: no pinning.
    let mut b3 = b;
    b3.window = 1;
    let inst3 = instance(&[a, b3], 100);
    assert_eq!(s.value(&inst3, 0, 0b11), 500);
    // Failure cost, losses scaled by the force ratio, running bonus.
    let mut c = a;
    c.f.fail = 400;
    c.f.exposure = 100;
    let mut inst4 = instance(&[c], 100);
    inst4.own_total = 1000;
    inst4.enemy_total = 2000;
    // win 500 - lose 200 - loss 50 x 2 = 200
    assert_eq!(s.value(&inst4, 0, 0b1), 200);
    inst4.cands[0].state = State::Running;
    assert_eq!(s.value(&inst4, 0, 0b1), 200 + 1000 / RUNNING_BONUS_DIV);
    assert_eq!(s.calls, 6);
    // Out of range and empty force do not panic.
    assert_eq!(s.value(&inst4, 40, 0b1), 0);
    let inst5 = instance(&[Candidate::default()], 1);
    assert_eq!(s.value(&inst5, 0, 0b1), 0);
}

#[test]
fn greedy_ranks_by_gain_per_tightest_share() {
    // 0: gain 900 for all 10; 1 and 2: gain 500 for 5 each.
    let inst = instance(&[plain(10, 900), plain(5, 500), plain(5, 500)], 10);
    let p = Prepared::new(&inst);
    let s = greedy(&inst, &p, &mut Stub::default(), Limits::NONE);
    assert_eq!(s.set, 0b110);
    assert_eq!(s.value, 1000);
    assert_eq!(s.stats.picks, 2);
    // The share is of what is left: after 1 (5 of 10), 2 takes all of
    // the remaining 5; still the only positive move.
    let inst = instance(&[plain(6, 900), plain(5, 500), plain(4, 100)], 10);
    let p = Prepared::new(&inst);
    let s = greedy(&inst, &p, &mut Stub::default(), Limits::NONE);
    assert_eq!(s.set, 0b101, "900/600 beats 500/500; then only 2 fits");
}

#[test]
fn greedy_tie_goes_to_the_lower_index() {
    let inst = instance(&[plain(5, 500), plain(5, 500)], 5);
    let p = Prepared::new(&inst);
    let s = greedy(&inst, &p, &mut Stub::default(), Limits::NONE);
    assert_eq!(s.set, 0b01);
    // An equal swap is no improvement: the set stays.
    let s = greedy_swap(&inst, &p, &mut Stub::default(), Limits::NONE);
    assert_eq!((s.set, s.stats.swaps), (0b01, 0));
}

#[test]
fn greedy_brings_prerequisites_and_keeps_commitments() {
    // 1 is worthless alone but 2 requires it; 0 is committed and its
    // item blocks 3.
    let mut cands = [plain(1, 100), plain(1, 0), plain(1, 800), plain(1, 900)];
    cands[1].f.gain = 0;
    cands[2].requires = 0b0010;
    cands[0].state = State::Committed;
    cands[0].exclusive = 0b1;
    cands[3].exclusive = 0b1;
    let inst = instance(&cands, 3);
    let p = Prepared::new(&inst);
    let s = greedy(&inst, &p, &mut Stub::default(), Limits::NONE);
    assert_eq!(s.set, 0b0111);
    assert!(feasible(&inst, &p, s.set));
    // Committed even when worth nothing.
    let mut cands = cands;
    cands[0].f.gain = 0;
    let inst = instance(&cands, 3);
    let p = Prepared::new(&inst);
    assert_eq!(greedy(&inst, &p, &mut Stub::default(), Limits::NONE).set & 1, 1);
}

#[test]
fn greedy_values_synergy() {
    // b is worth nothing alone but pins a's reserve: together they gain.
    let mut a = plain(1, 1000);
    a.f = Features {
        force: 50,
        reserve: 50,
        gain: 1000,
        ..Features::default()
    };
    let mut b = plain(1, 0);
    b.f = Features {
        force: 1,
        defense: 1000,
        pin: 50,
        ..Features::default()
    };
    b.sector = 1;
    let inst = instance(&[a, b], 10);
    let p = Prepared::new(&inst);
    let s = greedy(&inst, &p, &mut Stub::default(), Limits::NONE);
    assert_eq!(s.set, 0b11, "b's marginal value is a's gain from pinning");
    assert_eq!(s.value, 1000);
}

#[test]
fn swap_one_for_one() {
    // Greedy takes 0 (best density 1000/600); then neither 1 nor 2 fits
    // with it, and no single swap gains: drop 0 and refill (one for two).
    let inst = instance(&[plain(6, 1000), plain(5, 800), plain(5, 800)], 10);
    let p = Prepared::new(&inst);
    let g = greedy(&inst, &p, &mut Stub::default(), Limits::NONE);
    assert_eq!(g.set, 0b001);
    let s = greedy_swap(&inst, &p, &mut Stub::default(), Limits::NONE);
    assert_eq!(s.set, 0b110);
    assert_eq!(s.value, 1600);
    assert!(s.stats.swaps >= 1);
}

#[test]
fn swap_add_one_drop_two() {
    // Greedy takes the dense 1 and 2 (each 350 for 3); 0 (1000 for 10)
    // needs both their shares: add 0, drop 1 and 2.
    let inst = instance(&[plain(10, 1000), plain(3, 350), plain(3, 350)], 10);
    let p = Prepared::new(&inst);
    let g = greedy(&inst, &p, &mut Stub::default(), Limits::NONE);
    assert_eq!(g.set, 0b110);
    let s = greedy_swap(&inst, &p, &mut Stub::default(), Limits::NONE);
    assert_eq!(s.set, 0b001);
    assert_eq!(s.stats.swaps, 1);
}

#[test]
fn swap_adds_a_pinning_pair_neither_pays_alone() {
    // Alone each wins 500 and loses 600; together each pins the other's
    // reserve: 1000 each.
    let mut a = plain(1, 1000);
    a.f = Features {
        force: 50,
        reserve: 50,
        pin: 50,
        gain: 1000,
        fail: 1200,
        ..Features::default()
    };
    let mut b = a;
    b.sector = 1;
    let mut c = a;
    c.window = 1; // another window: no help
    let inst = instance(&[a, c, b], 10);
    let p = Prepared::new(&inst);
    assert_eq!(greedy(&inst, &p, &mut Stub::default(), Limits::NONE).set, 0);
    let s = greedy_swap(&inst, &p, &mut Stub::default(), Limits::NONE);
    assert_eq!(s.set, 0b101);
    assert_eq!(s.value, 2000);
}

#[test]
fn swap_keeps_dependents_with_their_prerequisites() {
    // 2 requires 1. Dropping 1 drops 2 with it.
    let mut cands = [plain(10, 2000), plain(5, 100), plain(5, 600)];
    cands[2].requires = 0b010;
    let inst = instance(&cands, 10);
    let p = Prepared::new(&inst);
    let s = greedy_swap(&inst, &p, &mut Stub::default(), Limits::NONE);
    assert_eq!(s.set, 0b001);
    assert!(feasible(&inst, &p, s.set));
}

/// A predictor of fixed values per candidate (it reads nothing of the set,
/// so it keeps the "own window only" contract).
struct Fixed([i64; MAX_CANDIDATES]);

impl Predictor for Fixed {
    fn value(&mut self, _inst: &Instance, c: usize, _set: Set) -> i64 {
        self.0.get(c).copied().unwrap_or(0)
    }
}

#[test]
fn swap_drops_dependents_with_their_prerequisite() {
    // W4 review M1. a (0) needs 10 of 100; d1 (1) and d2 (2) require a and
    // need nothing; j (3) needs 100; k (4) needs 91. Values 32, 32, 32,
    // 100, 95. Greedy takes {a, d1, d2} = 96. The optimum {j} = 100 is "add
    // j, drop a": only dropping a's dependents with it makes room. Without
    // that, every add-j move keeps d1 or d2 without a (infeasible) and the
    // refill move picks k first (95/910 beats 100/1000) and stops at 95.
    let need = |n: u32, requires: Set| {
        let mut c = plain(n, 0);
        c.requires = requires;
        c
    };
    let cands = [need(10, 0), need(0, 0b1), need(0, 0b1), need(100, 0), need(91, 0)];
    let inst = instance(&cands, 100);
    let p = Prepared::new(&inst);
    let mut values = [0i64; MAX_CANDIDATES];
    values[..5].copy_from_slice(&[32, 32, 32, 100, 95]);
    let g = greedy(&inst, &p, &mut Fixed(values), Limits::NONE);
    assert_eq!((g.set, g.value), (0b111, 96));
    let ex = exhaustive(&inst, &p, &mut Fixed(values), Limits::NONE).unwrap();
    assert_eq!((ex.set, ex.value), (0b1000, 100));
    let gs = greedy_swap(&inst, &p, &mut Fixed(values), Limits::NONE);
    assert_eq!((gs.set, gs.value), (0b1000, 100), "add j, drop a with d1 and d2");
}

#[test]
fn exhaustive_finds_the_optimum_and_breaks_ties_first() {
    let inst = instance(&[plain(6, 1000), plain(5, 800), plain(5, 800)], 10);
    let p = Prepared::new(&inst);
    let e = exhaustive(&inst, &p, &mut Stub::default(), Limits::NONE).unwrap();
    assert_eq!(e.set, 0b110);
    // Leaves: sets that fit 10: {}, {0}, {1}, {2}, {1,2}.
    assert_eq!(e.stats.subsets, 5);
    // Two equal optima: the smaller mask (0b01).
    let inst = instance(&[plain(5, 500), plain(5, 500)], 5);
    let p = Prepared::new(&inst);
    assert_eq!(exhaustive(&inst, &p, &mut Stub::default(), Limits::NONE).unwrap().set, 0b01);
    // Nothing worth doing: the empty set.
    let inst = instance(&[plain(5, 0)], 5);
    let p = Prepared::new(&inst);
    let e = exhaustive(&inst, &p, &mut Stub::default(), Limits::NONE).unwrap();
    assert_eq!((e.set, e.value), (0, 0));
    // Over 16 free candidates: not attempted.
    let inst = instance(&[plain(1, 1); 17], 5);
    let p = Prepared::new(&inst);
    assert!(exhaustive(&inst, &p, &mut Stub::default(), Limits::NONE).is_none());
}

/// Full recomputation of the objective, for checking the solvers' caches.
fn full(inst: &Instance, set: Set) -> i64 {
    let mut stats = Stats::default();
    objective(inst, set, &mut Stub::default(), &mut stats)
}

#[test]
fn solutions_on_synthetic_instances() {
    for n in [1usize, 4, 8, 12] {
        for seed in 0..300u64 {
            let inst = generate(synth::frame_seed(7, seed as i64, n), n);
            let p = Prepared::new(&inst);
            let g = greedy(&inst, &p, &mut Stub::default(), Limits::NONE);
            let gs = greedy_swap(&inst, &p, &mut Stub::default(), Limits::NONE);
            let ex = exhaustive(&inst, &p, &mut Stub::default(), Limits::NONE).unwrap();
            for s in [g, gs, ex] {
                assert!(feasible(&inst, &p, s.set), "n {n} seed {seed}: {s:?}");
                assert_eq!(s.set & p.committed, p.committed);
                assert_eq!(s.value, full(&inst, s.set), "cached objective, n {n} seed {seed}");
                assert!(!s.stats.cut);
            }
            assert!(gs.value >= g.value, "n {n} seed {seed}");
            assert!(ex.value >= gs.value, "n {n} seed {seed}");
        }
    }
}

/// Every subset by mask with `feasible`, the smallest mask among equals.
fn brute(inst: &Instance, p: &Prepared) -> (i64, Set) {
    let free: Vec<usize> = Bits(p.all & !p.committed).collect();
    let mut best: Option<(i64, Set)> = None;
    for m in 0u32..(1 << free.len()) {
        let set = Bits(m).fold(p.committed, |acc, k| acc | (1 << free[k]));
        if !feasible(inst, p, set) {
            continue;
        }
        let v = full(inst, set);
        if best.is_none_or(|(bv, bs)| v > bv || (v == bv && set < bs)) {
            best = Some((v, set));
        }
    }
    best.unwrap_or((0, p.committed))
}

#[test]
fn exhaustive_search_equals_brute_force() {
    for n in [3usize, 8, 12] {
        for seed in 0..300u64 {
            let inst = generate(synth::frame_seed(19, seed as i64, n), n);
            let p = Prepared::new(&inst);
            let e = exhaustive(&inst, &p, &mut Stub::default(), Limits::NONE).unwrap();
            assert_eq!((e.value, e.set), brute(&inst, &p), "n {n} seed {seed}");
        }
    }
    // One window with more than MEMO_WINDOW free candidates: no memo.
    for seed in 0..40u64 {
        let mut inst = generate(synth::frame_seed(23, seed as i64, 13), 13);
        for c in inst.cands.iter_mut() {
            c.window = 0;
        }
        let p = Prepared::new(&inst);
        let e = exhaustive(&inst, &p, &mut Stub::default(), Limits::NONE).unwrap();
        assert_eq!((e.value, e.set), brute(&inst, &p), "one window, seed {seed}");
        assert_eq!(e.stats.evals, 0, "no window parts looked up");
    }
}

#[test]
fn cached_objective_holds_at_32() {
    for seed in 0..300u64 {
        let inst = generate(synth::frame_seed(11, seed as i64, 32), 32);
        let p = Prepared::new(&inst);
        let mut stub = Stub::default();
        let s = greedy_swap(&inst, &p, &mut stub, Limits::NONE);
        assert!(feasible(&inst, &p, s.set));
        assert_eq!(s.value, full(&inst, s.set), "seed {seed}");
        assert_eq!(stub.calls, s.stats.preds, "the solver counts every call");
        assert!(s.stats.passes <= MAX_PASSES);
    }
}

#[test]
fn predictor_cap_cuts() {
    let inst = generate(synth::frame_seed(3, 5, 32), 32);
    let p = Prepared::new(&inst);
    let limits = Limits::preds(40);
    let s = greedy_swap(&inst, &p, &mut Stub::default(), limits);
    assert!(s.stats.cut);
    assert!(feasible(&inst, &p, s.set));
    assert_eq!(s.value, full(&inst, s.set));
    // At most one move's calls past the cap.
    assert!(s.stats.preds <= 40 + 32, "{:?}", s.stats);
    let inst8 = generate(synth::frame_seed(3, 5, 8), 8);
    let p8 = Prepared::new(&inst8);
    let e = exhaustive(&inst8, &p8, &mut Stub::default(), Limits::preds(10)).unwrap();
    assert!(e.stats.cut);
    assert!(feasible(&inst8, &p8, e.set));
}

#[test]
fn synthetic_instances_follow_design_3_3() {
    for seed in 0..500u64 {
        for n in [8usize, 12, 32] {
            let inst = generate(seed, n);
            assert_eq!(inst, generate(seed, n), "deterministic");
            assert_eq!(inst.n, n);
            let mut per_family = [0usize; synth::FAMILIES];
            let mut committed = 0;
            for (i, c) in inst.cands.iter().enumerate().take(n) {
                per_family[usize::from(c.family)] += 1;
                assert!(usize::from(c.window) < WINDOWS);
                assert_eq!(c.requires & !((1u32 << i) - 1), 0, "only earlier");
                for k in Bits(c.requires) {
                    assert_eq!(inst.cands[k].window, c.window);
                }
                if c.state == State::Committed {
                    committed += 1;
                    assert_eq!(c.requires, 0);
                }
            }
            assert!(per_family.iter().all(|k| *k <= MAX_PER_FAMILY));
            assert!(committed <= 1);
            let p = Prepared::new(&inst);
            assert!(feasible(&inst, &p, p.committed), "committed set fits");
            for i in Bits(p.committed) {
                for (need, avail) in inst.cands[i].need.iter().zip(inst.avail.iter()) {
                    assert!(need <= avail, "committed needs are available");
                }
            }
            assert!(inst.cands[n..].iter().all(|c| *c == Candidate::default()));
        }
    }
    assert_ne!(synth::frame_seed(1, 100, 8), synth::frame_seed(1, 101, 8));
    assert_ne!(synth::frame_seed(1, 100, 8), synth::frame_seed(1, 100, 12));
    assert_eq!(generate(5, 40).n, MAX_CANDIDATES);
}

#[test]
fn rng_range_bounds() {
    let mut r = synth::Rng::new(1);
    let mut seen = [false; 4];
    for _ in 0..1000 {
        let v = r.range(3, 6);
        assert!((3..=6).contains(&v));
        seen[(v - 3) as usize] = true;
    }
    assert!(seen.iter().all(|s| *s));
    assert_eq!(r.range(5, 5), 5);
    assert_eq!(r.range(7, 2), 7);
    assert!(r.range(0, u32::MAX) <= u32::MAX);
}

#[test]
fn cost_model_estimate() {
    let m = CostModel {
        base: 100,
        per_pred: 7,
        per_eval: 5,
        per_feas: 3,
        per_subset: 2,
        per_visit: 1,
        per_pick: 1000,
        per_pass: 10_000,
    };
    let s = Stats {
        preds: 10,
        evals: 4,
        feas: 3,
        subsets: 2,
        visits: 6,
        picks: 2,
        passes: 1,
        ..Stats::default()
    };
    assert_eq!(m.estimate(&s), 100 + 70 + 20 + 9 + 4 + 6 + 2_000 + 10_000);
}

/// The stub, counting rounds: [`Predictor::flush`] boundaries with calls
/// before them.
#[derive(Default)]
struct Counted {
    stub: Stub,
    rounds: u32,
    pending: bool,
}

impl Predictor for Counted {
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

#[test]
fn rounds_mark_where_answers_are_needed() {
    // Greedy: step 1 asks about all three and picks 0, step 2 asks about
    // 1 and 2 and picks 1, step 3 finds nothing that fits and asks
    // nothing: 2 rounds.
    let inst = instance(&[plain(5, 500), plain(5, 400), plain(5, 300)], 10);
    let p = Prepared::new(&inst);
    let mut c = Counted::default();
    let g = greedy(&inst, &p, &mut c, Limits::NONE);
    assert_eq!((g.set, g.stats.picks), (0b011, 2));
    assert_eq!(c.rounds, 2);
    // Exhaustive: every leaf's calls in one round.
    let mut c = Counted::default();
    exhaustive(&inst, &p, &mut c, Limits::NONE).unwrap();
    assert_eq!(c.rounds, 1);
    // Greedy then swap: the greedy rounds, then each pass's add/drop
    // round (and, finding nothing, the pair and refill rounds).
    let mut c = Counted::default();
    let s = greedy_swap(&inst, &p, &mut c, Limits::NONE);
    assert_eq!((s.set, s.stats.passes, s.stats.swaps), (0b011, 1, 0));
    assert_eq!(c.rounds, 2 + 1 + 2, "greedy 2, add/drop 1, refill 2 (no pair: one sector)");
}

/// W4 review S1: a control distribution without the synthetic generator's
/// bias toward greedy plus swap. From [`generate`]'s instance:
/// - prerequisites: each fresh candidate requires an earlier candidate of
///   its window with chance 1/2 (the generator only lets amphibious and
///   ground attacks require air strikes and road repairs, the latter
///   absent below 11 candidates);
/// - features redrawn so that fewer candidates are worth nothing alone
///   (more force, less defence, failure cost and exposure);
/// - the predictor [`Stress`] adds negative synergy.
fn stress_instance(seed: u64, n: usize) -> Instance {
    let mut inst = generate(seed, n);
    let mut r = synth::Rng::new(seed ^ 0x5157_8E55);
    for i in 0..n {
        let Some(&me) = inst.cands.get(i) else { break };
        let f = Features {
            force: r.range(30, 100),
            defense: r.range(0, 50),
            reserve: r.range(0, 80),
            pin: r.range(0, 40),
            gain: r.range(400, 3000),
            fail: r.range(0, 400),
            exposure: r.range(50, 600),
        };
        let mut requires = me.requires;
        if me.state != State::Committed && r.chance(1, 2) {
            let earlier: Vec<usize> = (0..i).filter(|&k| inst.cands[k].window == me.window).collect();
            if !earlier.is_empty() {
                let k = earlier[r.range(0, earlier.len() as u32 - 1) as usize];
                requires |= 1 << k;
            }
        }
        inst.cands[i].f = f;
        inst.cands[i].requires = requires;
    }
    inst
}

/// Land families, which crowd each other in a window (roads, production).
fn land(family: u8) -> bool {
    matches!(
        family,
        synth::GROUND | synth::HARASS | synth::AMPHIBIOUS | synth::INFILTRATION | synth::LONG_RANGE | synth::DEFENSE
    )
}

/// The stub's formula with negative synergy (`crowd`): each other land
/// action in the window takes 1/6 of the smaller gain from a land action.
/// `hidden`: the pinning comes from members of the same sector and another
/// family (a feint with the main attack), a partner rule the swap's pair
/// move does not try (it pairs across sectors, the stub's rule). Reads only
/// the window's members (the solvers' contract).
struct Stress {
    hidden: bool,
    crowd: bool,
}

impl Predictor for Stress {
    fn value(&mut self, inst: &Instance, c: usize, set: Set) -> i64 {
        let Some(me) = inst.cands.get(c) else { return 0 };
        let mut pinned = 0i64;
        let mut crowd = 0i64;
        for i in Bits(set & !(1 << c)) {
            let o = &inst.cands[i];
            if o.window != me.window {
                continue;
            }
            let partner = if self.hidden {
                o.sector == me.sector && o.family != me.family
            } else {
                o.sector != me.sector
            };
            if partner {
                pinned += i64::from(o.f.pin);
            }
            if self.crowd && land(me.family) && land(o.family) {
                crowd += i64::from(me.f.gain.min(o.f.gain)) / 6;
            }
        }
        let f = me.f;
        let force = i64::from(f.force);
        let against = i64::from(f.defense) + (i64::from(f.reserve) - pinned).max(0);
        let total = force + against;
        let p = (force * 1000).checked_div(total).unwrap_or(0);
        let win = p * i64::from(f.gain) / 1000;
        let lose = (1000 - p) * i64::from(f.fail) / 1000;
        let loss = (i64::from(f.exposure) * against).checked_div(total).unwrap_or(0);
        let ratio = (loss * i64::from(inst.enemy_total))
            .checked_div(i64::from(inst.own_total.max(1)))
            .unwrap_or(0);
        let mut value = win - lose - ratio - crowd;
        if me.state == State::Running {
            value += i64::from(f.gain) / RUNNING_BONUS_DIV;
        }
        value
    }
}

/// Every subset by mask, valued by `pred`: the smallest mask among equals.
fn brute_with<P: Predictor>(inst: &Instance, p: &Prepared, pred: &mut P) -> (i64, Set) {
    let free: Vec<usize> = Bits(p.all & !p.committed).collect();
    let mut best: Option<(i64, Set)> = None;
    for m in 0u32..(1 << free.len()) {
        let set = Bits(m).fold(p.committed, |acc, k| acc | (1 << free[k]));
        if !feasible(inst, p, set) {
            continue;
        }
        let v = objective(inst, set, pred, &mut Stats::default());
        if best.is_none_or(|(bv, bs)| v > bv || (v == bv && set < bs)) {
            best = Some((v, set));
        }
    }
    best.unwrap_or((0, p.committed))
}

#[test]
fn stress_instances_are_valid_and_exhaustive_stays_exact() {
    for hidden in [false, true] {
        for seed in 0..150u64 {
            let inst = stress_instance(synth::frame_seed(29, seed as i64, 8), 8);
            let p = Prepared::new(&inst);
            assert!(feasible(&inst, &p, p.committed));
            for i in 0..8 {
                assert_eq!(inst.cands[i].requires & !((1u32 << i) - 1), 0, "only earlier");
            }
            let e = exhaustive(&inst, &p, &mut Stress { hidden, crowd: true }, Limits::NONE).unwrap();
            assert_eq!((e.value, e.set), brute_with(&inst, &p, &mut Stress { hidden, crowd: true }), "seed {seed}");
            let gs = greedy_swap(&inst, &p, &mut Stress { hidden, crowd: true }, Limits::NONE);
            assert!(feasible(&inst, &p, gs.set));
            assert_eq!(gs.value, objective(&inst, gs.set, &mut Stress { hidden, crowd: true }, &mut Stats::default()));
        }
    }
}

/// Offline regret and work of the solvers on synthetic instances (DESIGN
/// 3.3 "离线校验": P95 regret <= 5% means no beam search). A report, not a
/// gate: `cargo test -p statecraft-core --release -- --ignored
/// --nocapture solver_report`.
///
/// Regret is reported with its tail (share over 20%, maximum; W4 review
/// S1) on three distributions: `stub` (the T13 generator and [`Stub`]),
/// `stress` ([`stress_instance`] with [`Stress`]: more prerequisites, fewer
/// candidates worth nothing alone, negative synergy) and `stress-hidden`
/// (the same with a pinning rule the swap's pair move does not try), and
/// `stub-hidden` (the T13 generator, the stub's formula with that hidden
/// partner rule and no crowding: pairs that pay only together, which the
/// pair move cannot find).
#[test]
#[ignore]
fn solver_report() {
    fn pct(sorted: &[u64], num: u64) -> u64 {
        crate::ops::percentile(sorted, num, 100)
    }
    const COUNT: u64 = 2000;
    fn regret<P: Predictor, F: FnMut() -> P>(dist: &str, n: usize, make: impl Fn(u64, usize) -> Instance, mut pred: F) {
        let mut regret_g = Vec::new();
        let mut regret_gs = Vec::new();
        let mut zero = 0u64;
        let mut ex_preds = Vec::new();
        let (mut with_req, mut alone_le0) = (0u64, 0u64);
        for seed in 0..COUNT {
            let inst = make(synth::frame_seed(0x7133, seed as i64, n), n);
            let p = Prepared::new(&inst);
            if inst.cands[..n].iter().any(|c| c.requires != 0) {
                with_req += 1;
            }
            for i in 0..n {
                if pred().value(&inst, i, 1 << i) <= 0 {
                    alone_le0 += 1;
                }
            }
            let g = greedy(&inst, &p, &mut pred(), Limits::NONE);
            let gs = greedy_swap(&inst, &p, &mut pred(), Limits::NONE);
            let ex = exhaustive(&inst, &p, &mut pred(), Limits::NONE).unwrap();
            ex_preds.push(u64::from(ex.stats.preds));
            // Regret in basis points of the optimum's gain over running only
            // the committed actions.
            let base = objective(&inst, p.committed, &mut pred(), &mut Stats::default());
            if ex.value <= base {
                zero += 1;
                regret_g.push(0);
                regret_gs.push(0);
                continue;
            }
            let r = |v: i64| ((ex.value - v) * 10_000 / (ex.value - base)) as u64;
            regret_g.push(r(g.value));
            regret_gs.push(r(gs.value));
        }
        for v in [&mut regret_g, &mut regret_gs, &mut ex_preds] {
            v.sort_unstable();
        }
        let worse = |v: &[u64]| v.iter().filter(|r| **r > 0).count();
        let sev = |v: &[u64]| v.iter().filter(|r| **r > 2000).count();
        println!(
            "REGRET dist={dist} n={n} instances={COUNT} with_prereq={with_req} alone_le0_share={:.3} zero_opt={zero} greedy_p50_bp={} greedy_p95_bp={} greedy_max_bp={} greedy_suboptimal={} greedy_over20pct={} ({:.2}%) gs_p50_bp={} gs_p95_bp={} gs_p99_bp={} gs_max_bp={} gs_suboptimal={} gs_over20pct={} ({:.2}%) ex_preds_p50={} ex_preds_max={}",
            alone_le0 as f64 / (COUNT * n as u64) as f64,
            pct(&regret_g, 50),
            pct(&regret_g, 95),
            regret_g.last().unwrap(),
            worse(&regret_g),
            sev(&regret_g),
            sev(&regret_g) as f64 * 100.0 / COUNT as f64,
            pct(&regret_gs, 50),
            pct(&regret_gs, 95),
            pct(&regret_gs, 99),
            regret_gs.last().unwrap(),
            worse(&regret_gs),
            sev(&regret_gs),
            sev(&regret_gs) as f64 * 100.0 / COUNT as f64,
            pct(&ex_preds, 50),
            ex_preds.last().unwrap(),
        );
    }
    for n in [8usize, 12] {
        regret("stub", n, generate, Stub::default);
        regret("stress", n, stress_instance, || Stress { hidden: false, crowd: true });
        regret("stress-hidden", n, stress_instance, || Stress { hidden: true, crowd: true });
        regret("stub-hidden", n, generate, || Stress { hidden: true, crowd: false });
    }
    for n in [8usize, 12, 32] {
        let mut g_preds = Vec::new();
        let mut gs_preds = Vec::new();
        let mut gs_evals = Vec::new();
        let mut picks = Vec::new();
        for seed in 0..COUNT {
            let inst = generate(synth::frame_seed(0x7133, seed as i64, n), n);
            let p = Prepared::new(&inst);
            let g = greedy(&inst, &p, &mut Stub::default(), Limits::NONE);
            let gs = greedy_swap(&inst, &p, &mut Stub::default(), Limits::NONE);
            g_preds.push(u64::from(g.stats.preds));
            gs_preds.push(u64::from(gs.stats.preds));
            gs_evals.push(u64::from(gs.stats.evals));
            picks.push(u64::from(g.set.count_ones()));
        }
        for v in [&mut g_preds, &mut gs_preds, &mut gs_evals, &mut picks] {
            v.sort_unstable();
        }
        println!(
            "WORK n={n} greedy_preds_p50={} greedy_preds_max={} gs_preds_p50={} gs_preds_max={} gs_evals_p50={} gs_evals_max={} set_size_p50={} set_size_max={}",
            pct(&g_preds, 50),
            g_preds.last().unwrap(),
            pct(&gs_preds, 50),
            gs_preds.last().unwrap(),
            pct(&gs_evals, 50),
            gs_evals.last().unwrap(),
            pct(&picks, 50),
            picks.last().unwrap(),
        );
    }
}
