//! M2 S0 item 4 (`runs/m2/DECISION.md` vote 3
//! `prod-full-range-additive-residual`; DESIGN §4.8): the SDK-free part of
//! the production decision (the host tests check it).
//!
//! Each think, every factory queue that can take an order lists its
//! candidates ([`QCand`]) apart from how they are scored:
//! - capability (`cap`): what the queue can build now (type known and
//!   buildable, prerequisites, the factory, the hard caps the rule keeps:
//!   one MCV at a time, the opening's infantry, the defence class caps,
//!   aircraft and ships only for a plan's asks); `held`: the spending
//!   governor holds it (`econ_e::held`), or it costs nothing;
//! - the rule's score ([`rule_scores`]): the rule's choice of the queue
//!   (`pick`, the cascade it always had) keeps its bid priority; every other
//!   candidate keeps its own value (`nominal`) capped one point below the
//!   choice, or below 0 when the rule chooses nothing;
//! - the decision score (`dec`): the rule's, plus the prod model's
//!   full-range correction when it scores (`model::score_full`).
//!
//! The queues then decide one after another, the one with the best
//! candidate first ([`order`]: the allocator's order of the bid priorities),
//! each against the money the queues before it left ([`decide`]):
//! - a candidate whose start the money left covers is feasible
//!   ([`Gate::Ok`]);
//! - one it does not cover ([`Gate::Short`]) or the governor holds
//!   ([`Gate::Held`]) is not, but it is a target to save for: `save`
//!   (build nothing now, keep the money) scores what the best of them
//!   scores, and at least the floor (0, the rule's "nothing wanted"; below a
//!   choice of 0 or less);
//! - the greedy choice is the best feasible candidate when it scores above
//!   save, else save. So a queue that cannot afford its best candidate
//!   saves for it: never "the first one the money covers" (the HYD lesson).
//!
//! A queue that buys keeps its candidate's cost from the queues after it;
//! one that saves keeps its target's cost (`Short`; nothing for `Held`), as
//! the allocator before it kept an ungranted bid's cost. Without a model
//! the greedy choices are the rule's own: its choice when the money covers
//! it, else save, and nothing else ever (`rule_scores` keeps every other
//! candidate below both).

#[derive(Clone, Copy)]
pub struct Ask {
    pub id: u32,
    pub plan_id: u32,
    pub missing: i32,
    pub role: u8,
    pub site: i64,
    pub ty: i64,
    pub count: i32,
    pub priority: i32,
    pub op: u8,
    pub until: i32,
    pub member_until: i32,
}

/// A delayed submission may outlive its request slot. Zero denotes an
/// ordinary order, even when its type also has an outstanding request.
pub fn debit(asks: &mut [Ask], id: u32, ty: i64, frame: i32, accepted: bool) -> bool {
    if !accepted || id == 0 {
        return false;
    }
    let Some(a) = asks.iter_mut().find(|a| a.id == id && a.ty == ty && a.count > 0 && a.until > frame) else {
        return false;
    };
    a.count -= 1;
    true
}

/// Factory queues (building, defence, vehicle, infantry, aircraft, naval).
pub const QUEUES: usize = 6;
/// Candidates a queue lists at most (save aside).
pub const QCANDS: usize = 16;
/// `Choice` code of the save candidate.
pub const SAVE: u8 = u8::MAX;
/// Exploration temperature of a production decision, in its score units
/// (bid priority points: economy 90, radar 70, defence 50/85, the army
/// 30 + the attack share): 16 points halve a candidate's weight, so a
/// candidate one priority tier (~20) below the best keeps ~0.4 of its
/// weight and one three tiers below ~0.07.
pub const TAU: i64 = 16;

/// Where a candidate stands in its queue's decision.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Gate {
    /// Feasible: capable, not held, the money left covers its start.
    Ok,
    /// Capable, but the money left does not cover its start (saving for
    /// it keeps its cost).
    Short,
    /// Capable, held by the spending governor or costless (saving for it
    /// keeps nothing).
    Held,
    /// Not capable now: not part of the decision (listed for the log).
    Off,
}

/// One candidate of a queue (module doc). `A`: what it builds, for the
/// log and the rows (opaque here).
#[derive(Clone, Copy, Debug)]
pub struct QCand<A: Copy> {
    pub ty: i64,
    pub act: A,
    pub ask_id: u32,
    /// The rule's own value of it (its bid priority when the rule wants
    /// it, a share of it for the classes, else 0).
    pub nominal: i64,
    /// The rule's choice of the queue (scoring input only: never a feature).
    pub pick: bool,
    pub cap: bool,
    pub held: bool,
    /// Off by one of the rule's caps (the log's `rej=cap`).
    pub capped: bool,
    pub cost: i64,
    /// The money its start needs (the allocator's `Bid::start`).
    pub start: i64,
    /// Set by [`rule_scores`].
    pub rule: i64,
    /// The model's correction (score units), when it scored.
    pub adj: Option<i64>,
    /// Decision score (rule, or rule plus correction).
    pub dec: i64,
    /// Set by [`decide`].
    pub gate: Gate,
    /// The row's numbers (log `cx`): bid priority, own count and value of
    /// its class, the enemy value it answers.
    pub pri: i32,
    pub n: i32,
    pub val: i64,
    pub en: i64,
}

impl<A: Copy> QCand<A> {
    pub const fn new(ty: i64, act: A) -> Self {
        Self {
            ty,
            act,
            ask_id: 0,
            nominal: 0,
            pick: false,
            cap: false,
            held: false,
            capped: false,
            cost: 0,
            start: 0,
            rule: 0,
            adj: None,
            dec: 0,
            gate: Gate::Off,
            pri: 0,
            n: 0,
            val: 0,
            en: 0,
        }
    }
}

/// A queue's decision ([`decide`], then the chosen one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    /// Save's decision score.
    pub save: i64,
    /// The candidate save saves for (`Short` or `Held`, at or above the
    /// floor).
    pub target: Option<u8>,
    /// The money saving keeps from the queues after this one.
    pub keep: i64,
    /// The greedy choice (index, or `SAVE`).
    pub greedy: u8,
    /// The choice taken (greedy, or explored).
    pub chosen: u8,
    /// The listing: feasible first (by decision score, save before a tie),
    /// then the others (by index); `len` places, `feasible` of them first.
    pub list: [u8; QCANDS + 1],
    pub len: usize,
    pub feasible: usize,
    /// The queue decided this think.
    pub decided: bool,
}

impl Choice {
    pub const EMPTY: Self = Self { save: 0, target: None, keep: 0, greedy: SAVE, chosen: SAVE, list: [SAVE; QCANDS + 1], len: 0, feasible: 0, decided: false };

}

/// A queue's candidates and decision.
#[derive(Clone, Copy, Debug)]
pub struct Queue<A: Copy> {
    pub c: [QCand<A>; QCANDS],
    pub n: usize,
    /// Save's least score (set by [`rule_scores`]).
    pub floor: i64,
    pub choice: Choice,
}

impl<A: Copy> Queue<A> {
    pub const fn new(fill: A) -> Self {
        Self { c: [QCand::new(0, fill); QCANDS], n: 0, floor: 0, choice: Choice::EMPTY }
    }

    /// Adds `c` (dropped when full); its index.
    pub fn push(&mut self, c: QCand<A>) -> Option<usize> {
        if self.n >= QCANDS {
            return None;
        }
        self.c[self.n] = c;
        self.n += 1;
        Some(self.n - 1)
    }

    pub fn cands(&self) -> &[QCand<A>] {
        &self.c[..self.n]
    }

    /// The chosen candidate (`None`: save, or no decision).
    pub fn bought(&self) -> Option<&QCand<A>> {
        let ch = &self.choice;
        if !ch.decided || ch.chosen == SAVE { None } else { self.c.get(usize::from(ch.chosen)) }
    }
}

/// The rule's scores of queue `q` (module doc); the decision scores start
/// as the rule's. The rule's choice counts only when capable (the queues
/// make it so).
pub fn rule_scores<A: Copy>(q: &mut Queue<A>) {
    let pick = q.c[..q.n].iter().find(|c| c.pick && c.cap).map(|c| c.nominal);
    let below = pick.map_or(-1, |p| p.saturating_sub(1));
    let mut first = true;
    for c in &mut q.c[..q.n] {
        let is_pick = c.pick && c.cap && first;
        if is_pick {
            first = false;
        }
        c.rule = if is_pick { c.nominal } else { c.nominal.min(below) };
        c.adj = None;
        c.dec = c.rule;
    }
    q.floor = pick.map_or(0, |p| p.saturating_sub(1).min(0));
}

/// ft/cap2 item 3 (`spend::holding`): every candidate of `q` held, so the
/// queue saves and keeps nothing (the rule then starts nothing).
pub fn hold_all<A: Copy>(q: &mut Queue<A>) {
    for c in &mut q.c[..q.n] {
        c.held = true;
    }
}

/// Queue `q`'s rank: its best capable candidate's decision score.
pub fn best<A: Copy>(q: &Queue<A>) -> Option<i64> {
    q.c[..q.n].iter().filter(|c| c.cap).map(|c| c.dec).max()
}

/// The order the queues decide in: best candidate first, ties in queue
/// order (the allocator's stable sort of the bid priorities).
pub fn order<A: Copy>(qs: &[Queue<A>; QUEUES]) -> [usize; QUEUES] {
    let key = |q: usize| best(&qs[q]).unwrap_or(i64::MIN);
    let mut o = [0usize, 1, 2, 3, 4, 5];
    for i in 1..QUEUES {
        let mut j = i;
        while j > 0 && key(o[j]) > key(o[j - 1]) {
            o.swap(j, j - 1);
            j -= 1;
        }
    }
    o
}

/// Candidate `c`'s gate with `left` money.
pub fn gate<A: Copy>(c: &QCand<A>, left: i64) -> Gate {
    if !c.cap {
        Gate::Off
    } else if c.held || c.cost <= 0 {
        Gate::Held
    } else if left >= c.start {
        Gate::Ok
    } else {
        Gate::Short
    }
}

/// Queue `q`'s decision with `left` money (module doc): the gates, save's
/// score and target, the listing and the greedy choice (`chosen` is the
/// greedy one until the caller takes another).
pub fn decide<A: Copy>(q: &mut Queue<A>, left: i64) -> Choice {
    let mut ch = Choice::EMPTY;
    let mut target: Option<usize> = None;
    for i in 0..q.n {
        let g = gate(&q.c[i], left);
        q.c[i].gate = g;
        if matches!(g, Gate::Short | Gate::Held) && target.is_none_or(|t| q.c[i].dec > q.c[t].dec) {
            target = Some(i);
        }
    }
    let target = target.filter(|&t| q.c[t].dec >= q.floor);
    ch.save = target.map_or(q.floor, |t| q.c[t].dec);
    ch.target = target.map(|t| t as u8);
    ch.keep = target.map_or(0, |t| if q.c[t].gate == Gate::Short { q.c[t].cost } else { 0 });
    // The listing: save and the feasible ones by score (save first on a
    // tie, then by index), then the others by index.
    let score = |k: u8| if k == SAVE { ch.save } else { q.c[usize::from(k)].dec };
    let mut n = 0;
    ch.list[n] = SAVE;
    n += 1;
    for i in 0..q.n {
        if q.c[i].gate == Gate::Ok {
            ch.list[n] = i as u8;
            n += 1;
        }
    }
    ch.feasible = n;
    for i in 1..n {
        let mut j = i;
        while j > 0 && {
            let (a, b) = (ch.list[j], ch.list[j - 1]);
            score(a) > score(b) || (score(a) == score(b) && b != SAVE && a < b)
        } {
            ch.list.swap(j, j - 1);
            j -= 1;
        }
    }
    for i in 0..q.n {
        if q.c[i].gate != Gate::Ok {
            ch.list[n] = i as u8;
            n += 1;
        }
    }
    ch.len = n;
    ch.greedy = ch.list[0];
    ch.chosen = ch.greedy;
    ch
}

/// The money choice `k` of queue `q` keeps from the queues after it.
pub fn spent<A: Copy>(q: &Queue<A>, ch: &Choice, k: u8) -> i64 {
    if k == SAVE { ch.keep } else { q.c.get(usize::from(k)).map_or(0, |c| c.cost) }
}

/// The queues' decisions with `money` free (module doc): `choose(queue,
/// queue's state, greedy decision)` returns the choice taken (the greedy
/// one, or an explored one: a feasible candidate or `SAVE`).
pub fn allocate<A: Copy>(qs: &mut [Queue<A>; QUEUES], money: i64, mut choose: impl FnMut(usize, &Queue<A>, &Choice) -> u8) {
    let o = order(qs);
    let mut left = money;
    for &q in &o {
        if qs[q].n == 0 {
            qs[q].choice = Choice::EMPTY;
            continue;
        }
        let mut ch = decide(&mut qs[q], left);
        let k = choose(q, &qs[q], &ch);
        let ok = k == SAVE || qs[q].c.get(usize::from(k)).is_some_and(|c| c.gate == Gate::Ok);
        ch.chosen = if ok { k } else { ch.greedy };
        ch.decided = true;
        left -= spent(&qs[q], &ch, ch.chosen);
        qs[q].choice = ch;
    }
}

/// Command 24 toggles rather than assigns. None means no order was needed.
/// Keep the last accepted handle through failed switches and blocked exits.
pub fn ensure_primary(current: &mut i64, factory: i64, send: impl FnOnce() -> bool) -> Option<bool> {
    if *current == factory {
        return None;
    }
    let ok = send();
    if ok {
        *current = factory;
    }
    Some(ok)
}

/// Command 24 toggles a primary off, or selects a non-primary and
/// clears its peers. Touching a distinct peer first guarantees the
/// destination is off, even if it was primary before the request.
pub fn primary_sequence(peer: i64, destination: i64) -> Option<[i64; 2]> {
    (peer != 0 && destination != 0 && peer != destination).then_some([peer, destination])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_toggle_is_not_replayed_across_exit_checks() {
        let mut current = 0;
        assert_eq!(ensure_primary(&mut current, 41, || true), Some(true));
        assert_eq!(ensure_primary(&mut current, 41, || panic!("duplicate toggle")), None);
        assert_eq!(ensure_primary(&mut current, 52, || false), Some(false));
        assert_eq!(ensure_primary(&mut current, 41, || panic!("lost primary")), None);
        assert_eq!(ensure_primary(&mut current, 52, || true), Some(true));
        assert_eq!(ensure_primary(&mut current, 52, || panic!("duplicate switch")), None);
        assert_eq!(ensure_primary(&mut current, 41, || true), Some(true));
        assert_eq!(current, 41);
    }

    #[test]
    fn island_vehicle_restores_home_even_when_already_primary() {
        let (home, island) = (23, 47);
        for initial in [0, home, island, 71] {
            for (peer, target) in [(home, island), (island, home)] {
                let mut primary = initial;
                for h in primary_sequence(peer, target).unwrap() {
                    primary = if primary == h { 0 } else { h };
                }
                assert_eq!(primary, target);
            }
        }
        assert_eq!(primary_sequence(home, home), None);
        assert_eq!(primary_sequence(0, island), None);
        assert_eq!(primary_sequence(island, 0), None);
    }

    #[test]
    fn same_type_priority_reversal() {
        let low = Ask { id: 1, plan_id: 1, missing: 1, role: 0, site: 0, ty: 101, count: 1, priority: 10, op: 1, member_until: 0, until: 900 };
        let mut asks = [low, Ask { id: 2, priority: 80, op: 2, ..low }];
        let winner = asks.iter().max_by_key(|a| a.priority).unwrap();
        let mut special = cand(1, i64::from(winner.priority), 100, true);
        special.ask_id = winner.id;
        let mut qs = empty();
        qs[2] = queue(&[cand(1, 30, 100, false), special]);
        greedy_all(&mut qs, 500);
        let c = qs[2].bought().unwrap();
        assert!(!debit(&mut asks, c.ask_id, c.ty, 10, false));
        assert!(debit(&mut asks, c.ask_id, c.ty, 10, true));
        assert_eq!(asks.map(|a| a.count), [1, 0]);
        allocate(&mut qs, 500, |i, _, ch| if i == 2 { 0 } else { ch.greedy });
        let ordinary = qs[2].bought().unwrap();
        assert!(!debit(&mut asks, ordinary.ask_id, ordinary.ty, 11, true));
        asks[1] = Ask { id: 3, ..low };
        assert!(!debit(&mut asks, 2, 101, 12, true));
    }

    type Q = Queue<u8>;

    fn cand(act: u8, nominal: i64, cost: i64, pick: bool) -> QCand<u8> {
        let mut c = QCand::new(i64::from(act) + 100, act);
        c.nominal = nominal;
        c.cost = cost;
        c.start = cost / 2;
        c.pick = pick;
        c.cap = true;
        c
    }

    fn queue(cs: &[QCand<u8>]) -> Q {
        let mut q = Q::new(0);
        for &c in cs {
            q.push(c);
        }
        rule_scores(&mut q);
        q
    }

    fn greedy_all(qs: &mut [Q; QUEUES], money: i64) {
        allocate(qs, money, |_, _, ch| ch.greedy);
    }

    fn empty() -> [Q; QUEUES] {
        [Q::new(0); QUEUES]
    }

    /// The allocator before item 4 (econ::allocate on the rule's bids):
    /// granted per queue.
    fn old_allocate(bids: &[(i32, i64, i64, bool)], money: i64) -> [bool; QUEUES] {
        let mut b = [crate::econ::Bid::default(); QUEUES];
        for (i, &(priority, cost, start, held)) in bids.iter().enumerate() {
            b[i] = crate::econ::Bid { priority, cost: if held { 0 } else { cost }, start, granted: false };
        }
        crate::econ::allocate(&mut b, money);
        let mut g = [false; QUEUES];
        for i in 0..QUEUES {
            g[i] = b[i].granted;
        }
        g
    }

    #[test]
    fn affordable_pick_is_bought() {
        let mut qs = empty();
        qs[2] = queue(&[cand(1, 95, 1400, false), cand(2, 50, 900, true), cand(3, 49, 600, false)]);
        greedy_all(&mut qs, 1000);
        assert_eq!(qs[2].choice.chosen, 1);
        assert_eq!(qs[2].bought().map(|c| c.act), Some(2));
    }

    #[test]
    fn short_of_the_pick_saves_and_never_downgrades() {
        // The HYD lesson: the best is 1500, the money 500; a cheap one (the
        // first the money covers) must not be bought.
        let mut qs = empty();
        qs[5] = queue(&[cand(1, 60, 1500, true), cand(2, 59, 600, false), cand(3, 10, 300, false)]);
        greedy_all(&mut qs, 500);
        let ch = qs[5].choice;
        assert_eq!(ch.chosen, SAVE);
        assert_eq!(ch.target, Some(0));
        assert_eq!(ch.keep, 1500);
        assert_eq!(qs[5].c[0].gate, Gate::Short);
        assert_eq!(qs[5].c[2].gate, Gate::Ok);
    }

    #[test]
    fn save_scores_its_target() {
        let mut qs = empty();
        qs[2] = queue(&[cand(1, 70, 3000, true), cand(2, 40, 500, false)]);
        greedy_all(&mut qs, 1000);
        let ch = qs[2].choice;
        assert_eq!(ch.save, qs[2].c[0].dec);
        assert_eq!(ch.save, 70);
        // With a model correction the target's decision score is save's.
        let mut q = queue(&[cand(1, 70, 3000, true), cand(2, 40, 500, false)]);
        q.c[0].adj = Some(25);
        q.c[0].dec = q.c[0].rule + 25;
        let ch = decide(&mut q, 1000);
        assert_eq!(ch.save, 95);
        assert_eq!(ch.greedy, SAVE);
        // A cheaper candidate the model rates above the target is bought.
        q.c[1].dec = 96;
        let ch = decide(&mut q, 1000);
        assert_eq!(ch.greedy, 1);
    }

    #[test]
    fn nothing_wanted_saves_at_the_floor() {
        let mut qs = empty();
        qs[3] = queue(&[cand(1, 40, 200, false), cand(2, 0, 100, false)]);
        greedy_all(&mut qs, 5000);
        let ch = qs[3].choice;
        assert_eq!(ch.chosen, SAVE);
        assert_eq!(ch.save, 0);
        assert_eq!(ch.keep, 0);
        assert!(qs[3].c.iter().take(2).all(|c| c.rule < 0));
    }

    #[test]
    fn held_pick_saves_without_keeping_money() {
        let mut qs = empty();
        let mut b = cand(1, 50, 1000, true);
        b.held = true;
        qs[0] = queue(&[b, cand(2, 90, 800, false)]);
        qs[2] = queue(&[cand(3, 40, 700, true)]);
        greedy_all(&mut qs, 800);
        assert_eq!(qs[0].choice.chosen, SAVE);
        assert_eq!(qs[0].choice.keep, 0);
        assert_eq!(qs[0].c[0].gate, Gate::Held);
        assert_eq!(qs[2].choice.chosen, 0, "the vehicle queue gets the money");
    }

    #[test]
    fn listing_puts_feasible_first_by_score() {
        let mut q = queue(&[cand(1, 30, 5000, false), cand(2, 50, 100, true), cand(3, 20, 100, false), cand(4, 49, 100, false)]);
        let ch = decide(&mut q, 1000);
        // Feasible: 1 (50), 3 (49), save (30: its target, the short 0),
        // 2 (20); then 0.
        assert_eq!(&ch.list[..ch.len], &[1, 3, SAVE, 2, 0]);
        assert_eq!(ch.feasible, 4);
        assert_eq!(ch.greedy, 1);
        assert_eq!((ch.save, ch.target), (30, Some(0)));
        // Save before a feasible candidate of the same score.
        let mut q = queue(&[cand(1, 60, 5000, true), cand(2, 60, 100, false)]);
        q.c[1].dec = 60;
        let ch = decide(&mut q, 1000);
        assert_eq!(&ch.list[..ch.len], &[SAVE, 1, 0]);
        assert_eq!(ch.greedy, SAVE);
    }

    #[test]
    fn six_queues_log_the_explored_rank() {
        use crate::xp_logic::{decide, XCand};
        let mut qs = [queue(&[cand(1, 60, 100, true), cand(2, 30, 100, false)]); QUEUES];
        allocate(&mut qs, 5000, |_, _, choice| {
            let xs = [XCand { score: 0, ok: true, fav: false }; 3];
            let mut draw = [0, 65536].into_iter();
            let p = decide(&xs, 0, TAU, 1000, || draw.next().unwrap());
            assert_eq!((p.k, p.n, p.p[1], p.lp), (1, 3, 33333, -1099));
            choice.list[p.k]
        });
        for q in qs {
            assert_eq!(q.bought().unwrap().act, 2);
        }
    }

    #[test]
    fn an_explored_choice_must_be_feasible() {
        let mut qs = empty();
        qs[2] = queue(&[cand(1, 60, 5000, true), cand(2, 30, 300, false)]);
        allocate(&mut qs, 1000, |_, _, _| 0);
        assert_eq!(qs[2].choice.chosen, SAVE, "short: the greedy save stands");
        allocate(&mut qs, 1000, |_, _, _| 1);
        assert_eq!(qs[2].choice.chosen, 1);
    }

    #[test]
    fn a_correction_reorders_the_queues_and_their_savings() {
        // Rule: the building queue (90, short) saves first and keeps its
        // 4000; the vehicle queue (60, 800) gets nothing of 1500.
        let mut qs = empty();
        qs[0] = queue(&[cand(1, 90, 4000, true)]);
        qs[2] = queue(&[cand(2, 60, 800, true)]);
        greedy_all(&mut qs, 1500);
        assert_eq!((qs[0].choice.chosen, qs[0].choice.keep), (SAVE, 4000));
        assert_eq!(qs[2].choice.chosen, SAVE);
        // The model rates the vehicle 40 points higher: it decides first
        // and buys; the building queue then saves with what is left.
        qs[2].c[0].adj = Some(40);
        qs[2].c[0].dec = 100;
        greedy_all(&mut qs, 1500);
        assert_eq!(order(&qs)[0], 2);
        assert_eq!(qs[2].choice.chosen, 0);
        assert_eq!(qs[0].choice.chosen, SAVE);
        assert_eq!(qs[0].choice.save, 90);
    }

    /// Without a model the new decision takes what the rule and the old
    /// allocator took, over many random tables.
    #[test]
    fn model_off_matches_the_rule() {
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut rnd = |m: i64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 33) as i64).rem_euclid(m.max(1))
        };
        for _ in 0..20_000 {
            let mut qs = empty();
            let mut bids = [(0i32, 0i64, 0i64, false); QUEUES];
            for (q, bid) in bids.iter_mut().enumerate() {
                let n = rnd(6) as usize;
                if n == 0 {
                    continue;
                }
                let pick = if rnd(4) == 0 { None } else { Some(rnd(n as i64) as usize) };
                let mut cs = [QCand::new(0, 0u8); 6];
                for (i, c) in cs.iter_mut().enumerate().take(n) {
                    *c = cand(i as u8, rnd(140) - 20, rnd(3000), pick == Some(i));
                    c.start = if rnd(2) == 0 { c.cost / 2 } else { c.cost / 4 };
                    c.held = rnd(8) == 0;
                    c.cap = pick == Some(i) || rnd(6) != 0;
                }
                if let Some(p) = pick {
                    let c = cs[p];
                    *bid = (c.nominal as i32, c.cost, c.start, c.held);
                }
                qs[q] = queue(&cs[..n]);
            }
            let money = rnd(6000) - 500;
            // ft/main round 5: the merged rule (ft/cap2 item 3): while the
            // spending is held the rule starts nothing (its loop skips every
            // granted bid); the think holds every candidate (`hold_all`).
            let holding = rnd(10) == 0;
            if holding {
                for q in qs.iter_mut() {
                    hold_all(q);
                    rule_scores(q);
                }
            }
            greedy_all(&mut qs, money);
            let old = old_allocate(&bids, money);
            for q in 0..QUEUES {
                let bought = qs[q].bought().map(|c| c.act as usize);
                let want = if old[q] && !holding { qs[q].c[..qs[q].n].iter().position(|c| c.pick) } else { None };
                assert_eq!(bought, want, "queue {q}: {:?} money {money}", bids);
            }
        }
    }
}
