//! The engine's operation charges, for the bot's self-meter (DESIGN 2.8,
//! P0-TASKS W4).
//!
//! Every number here is the engine's own, read at vera20k `bbc59d12b3`:
//! `crates/wasm-ext/src/host.rs` (what each import charges),
//! `crates/wasm-ext/abi/src/lib.rs` (`HOST_CALL_COST`, `ENTRY_COST`,
//! `SCAN_COST`, `CLAUSE_COST`, `HIGH_CLAUSE_COST`, `HIGH_COST_PROPERTIES`,
//! `MAX_SCAN`, `SKIPS_PER_OP`, `Order::HEADER`, `Order::MAX_UNITS`,
//! `MAX_NOTIFY_BYTES`) and `crates/wasm-ext/src/instrument.rs` (one
//! operation per original instruction, charged a basic block at a time
//! before it runs; bulk memory one per 8 bytes). The bot cannot read its
//! own meter, so it counts with these formulas (AGENTS.md "自计量必须用宿主
//! 公式"). Host-call charges are exact; the instruction part is an estimate
//! the shell adds with [`Meter::instr`], checked against the engine's
//! `BOT_OPS` in T13.
//!
//! All arithmetic saturates: a count too large to charge is a fault either
//! way, and saturation keeps the functions free of panic paths.

/// Operations one `on_frame` call may spend; past it the bot stops for good
/// (DESIGN 2.8, #6276).
pub const FRAME_BUDGET: u64 = 500_000;
/// Operations of `vera_init` and of `on_scenario_start`, once each.
pub const ONE_TIME_BUDGET: u64 = 5_000_000;
/// The scheduler fills each frame up to here (DESIGN 2.8, "软 22 万").
pub const SOFT_TARGET: u64 = 220_000;
/// The evaluation gate on the engine-measured peak (DESIGN 2.8, "实测 ≤35 万").
pub const PEAK_GATE: u64 = 350_000;
/// Largest use at which a wide scan may start (DESIGN 2.8 strategy 2,
/// "宽扫描开始时已用量 ≤ 约 23.3 万"). Not a safety check alone: its
/// derivation leaves out the returned references, which [`Meter::find_ok`]
/// reserves too (W4 review M2).
pub const WIDE_SCAN_START_MAX: u64 = 233_000;

/// Every host call's base charge (`HOST_CALL_COST`).
pub const HOST_CALL: u64 = 50;
/// Per value `get_many` reads, per reference `find` returns, per unit entry
/// of an `order` (`ENTRY_COST`).
pub const ENTRY: u64 = 10;
/// Per candidate `find` examines (`SCAN_COST`) ...
pub const SCAN: u64 = 2;
/// ... plus this per clause of the query (`CLAUSE_COST`) ...
pub const CLAUSE: u64 = 6;
/// ... plus this per clause on a high-cost derived property
/// (`HIGH_CLAUSE_COST`; see [`HIGH_COST_PROPERTIES`]).
pub const HIGH_CLAUSE: u64 = 60;
/// The properties whose clauses cost [`HIGH_CLAUSE`] more per candidate.
pub const HIGH_COST_PROPERTIES: [&str; 4] =
    ["Engage", "NearbyEnemyCount", "TargetInRange", "CanFireAtTarget"];
/// Candidates one `find` page examines at most (`MAX_SCAN`).
pub const MAX_SCAN: u64 = 16_384;
/// Empty keys a `find` passes over per operation (`SKIPS_PER_OP`).
pub const SKIPS_PER_OP: u64 = 8;
/// Empty keys one `find` call passes over at most (`FindPage::skip`:
/// `MAX_SCAN * SKIPS_PER_OP`), so at most `MAX_SCAN` operations of skips.
pub const MAX_SKIPPED: u64 = MAX_SCAN * SKIPS_PER_OP;
/// Bytes per operation of `memory.copy`/`memory.fill` (`BULK_BYTES_PER_OP`).
pub const BULK_BYTES_PER_OP: u64 = 8;
/// An order's header bytes, not charged (`Order::HEADER`).
pub const ORDER_HEADER: u64 = 24;
/// Unit entries one order may carry; more is an invalid call, which stops
/// the bot (`Order::MAX_UNITS`; the SDK documents 64).
pub const ORDER_MAX_UNITS: u64 = 1024;
/// Largest `send_notify` payload; a larger one is refused after the base
/// charge (`MAX_NOTIFY_BYTES`).
pub const MAX_NOTIFY_BYTES: u64 = 256;

/// Whether a clause on `name` costs [`HIGH_CLAUSE`] more per candidate.
pub fn is_high_cost(name: &str) -> bool {
    HIGH_COST_PROPERTIES.iter().any(|high| *high == name)
}

/// A call that charges only the base: `frame`, `random`, `has_kind`, `get`,
/// `set`, `modify`, `unmodify`, `var_get`, `var_set`, `trigger_remove`,
/// `trigger_bind`, `trigger_unbind`, `ini_register` (plus its name, see
/// [`text_call`]).
pub const fn host_call() -> u64 {
    HOST_CALL
}

/// A call that also copies `bytes` of text in or out: `log` (the line),
/// `lookup` (the name), `name_of` (the name written back), `ini_register`
/// (the name), `action` (its text).
pub const fn text_call(bytes: u64) -> u64 {
    HOST_CALL.saturating_add(bytes)
}

/// `log(line)`: base plus one per byte.
pub const fn log(line_bytes: u64) -> u64 {
    text_call(line_bytes)
}

/// `rules_get(section, key)` returning `value_bytes` (0 when missing).
pub const fn rules_get(section_bytes: u64, key_bytes: u64, value_bytes: u64) -> u64 {
    HOST_CALL
        .saturating_add(section_bytes)
        .saturating_add(key_bytes)
        .saturating_add(value_bytes)
}

/// `rules_set(section, key, value)`.
pub const fn rules_set(section_bytes: u64, key_bytes: u64, value_bytes: u64) -> u64 {
    rules_get(section_bytes, key_bytes, value_bytes)
}

/// `send_notify` with `bytes` of data to a declared notification: the data
/// is charged only when it fits [`MAX_NOTIFY_BYTES`].
pub const fn send_notify(bytes: u64) -> u64 {
    if bytes > MAX_NOTIFY_BYTES {
        HOST_CALL
    } else {
        HOST_CALL.saturating_add(bytes)
    }
}

/// `trigger_create` of a `def_bytes` definition whose action texts total
/// `text_bytes`.
pub const fn trigger_create(def_bytes: u64, text_bytes: u64) -> u64 {
    HOST_CALL.saturating_add(def_bytes).saturating_add(text_bytes)
}

/// `get_many` of `refs` references by `props` properties: one entry per
/// value, at least one per property (a query with no references still
/// checks each property).
pub const fn get_many(refs: u64, props: u64) -> u64 {
    let values = refs.saturating_mul(props);
    let entries = if values > props { values } else { props };
    HOST_CALL.saturating_add(entries.saturating_mul(ENTRY))
}

/// `order` with `units` unit entries (charged up to [`ORDER_MAX_UNITS`]).
pub const fn order(units: u64) -> u64 {
    let units = if units > ORDER_MAX_UNITS { ORDER_MAX_UNITS } else { units };
    HOST_CALL.saturating_add(units.saturating_mul(ENTRY))
}

/// `order` sent as a buffer of `bytes` (header included), as the engine
/// counts it: whole 8-byte unit entries past the header.
pub const fn order_bytes(bytes: u64) -> u64 {
    order(bytes.saturating_sub(ORDER_HEADER) / 8)
}

/// `memory.copy`/`memory.fill` of `bytes`, on top of the instruction.
pub const fn bulk(bytes: u64) -> u64 {
    bytes / BULK_BYTES_PER_OP
}

/// Operations per candidate a `find` with `clauses` clauses, `high` of them
/// on [`HIGH_COST_PROPERTIES`], examines.
pub const fn scan_cost(clauses: u64, high: u64) -> u64 {
    SCAN.saturating_add(CLAUSE.saturating_mul(clauses))
        .saturating_add(HIGH_CLAUSE.saturating_mul(high))
}

/// Candidates one `find` page may examine under a call budget of `budget`
/// (500,000 in `on_frame`): at most half of it, at most [`MAX_SCAN`], at
/// least one.
pub const fn page_limit(budget: u64, scan_cost: u64) -> u64 {
    let half = match (budget / 2).checked_div(scan_cost) {
        Some(n) => n,
        None => MAX_SCAN,
    };
    let limit = if half < MAX_SCAN { half } else { MAX_SCAN };
    if limit == 0 { 1 } else { limit }
}

/// What one `find` page charges in all: base, `scanned` candidates at
/// `scan_cost`, `skipped` empty keys, `found` references returned.
pub const fn find(scanned: u64, scan_cost: u64, skipped: u64, found: u64) -> u64 {
    HOST_CALL
        .saturating_add(scanned.saturating_mul(scan_cost))
        .saturating_add(skipped / SKIPS_PER_OP)
        .saturating_add(found.saturating_mul(ENTRY))
}

/// The most a `find` page can charge: a full page examined, `max_skipped`
/// empty keys passed and `cap` references returned (at most one per
/// examined candidate). The scheduler reserves this before the call
/// (DESIGN 2.8 strategy 1, "`find` 按 `page_limit × scan_cost` 预扣").
pub const fn find_reserve(budget: u64, scan_cost: u64, cap: u64, max_skipped: u64) -> u64 {
    let limit = page_limit(budget, scan_cost);
    let found = if cap < limit { cap } else { limit };
    find(limit, scan_cost, max_skipped, found)
}

/// Whether a `find` started with `left` operations of the call's `budget`
/// still unspent can be cut short by the budget, which the engine treats as
/// a budget fault (`host.rs` `find`: after the base charge the page
/// examines at most `left / scan_cost` candidates; if that is below the
/// page limit and the scan does not end first, the bot stops). Safe means
/// the whole page limit is paid for.
pub const fn find_may_fault(left: u64, budget: u64, scan_cost: u64) -> bool {
    if left < HOST_CALL {
        return true;
    }
    let after_base = left - HOST_CALL;
    let affordable = match after_base.checked_div(scan_cost) {
        Some(n) => n,
        None => u64::MAX,
    };
    affordable < page_limit(budget, scan_cost)
}

/// The bot's own count of one call's operations.
///
/// [`Meter::charge`] mirrors the engine: a charge that does not fit what is
/// left is refused (the engine would stop the bot there), and nothing is
/// taken. The shell charges host calls with the formulas above and its own
/// instructions with [`Meter::instr`] from a cost model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meter {
    budget: u64,
    used: u64,
}

impl Meter {
    pub const fn new(budget: u64) -> Self {
        Self { budget, used: 0 }
    }

    /// One `on_frame` call: [`FRAME_BUDGET`].
    pub const fn frame() -> Self {
        Self::new(FRAME_BUDGET)
    }

    /// `vera_init` or `on_scenario_start`: [`ONE_TIME_BUDGET`].
    pub const fn one_time() -> Self {
        Self::new(ONE_TIME_BUDGET)
    }

    pub const fn budget(&self) -> u64 {
        self.budget
    }

    pub const fn used(&self) -> u64 {
        self.used
    }

    pub const fn left(&self) -> u64 {
        self.budget.saturating_sub(self.used)
    }

    /// Whether `cost` fits what is left.
    pub const fn fits(&self, cost: u64) -> bool {
        cost <= self.left()
    }

    /// Takes `cost`; `false` (and nothing taken) when it does not fit,
    /// where the engine would stop the bot.
    pub fn charge(&mut self, cost: u64) -> bool {
        if !self.fits(cost) {
            return false;
        }
        self.used = self.used.saturating_add(cost);
        true
    }

    /// Adds `ops` estimated instruction operations. Never refuses: the
    /// estimate is a count, and the shell decides what to do past the
    /// soft target.
    pub fn instr(&mut self, ops: u64) {
        self.used = self.used.saturating_add(ops);
    }

    /// Whether `cost` more still stays within `limit` (the soft target, for
    /// a scheduler deciding to start a step).
    pub const fn within(&self, cost: u64, limit: u64) -> bool {
        self.used.saturating_add(cost) <= limit
    }

    /// Whether a `find` with `scan_cost` per candidate, an output capacity
    /// of `cap` references and at most `max_skipped` empty keys passed
    /// (capped at [`MAX_SKIPPED`]) is safe to start: the call has not
    /// passed [`WIDE_SCAN_START_MAX`] (DESIGN 2.8 strategy 2), and what is
    /// left pays for the most the page can charge, [`find_reserve`]: the
    /// base, the whole page limit scanned, the skips and up to `cap`
    /// references at 10 each. The engine charges skips and references after
    /// the scan, and a charge past what is left is a budget fault too
    /// (`host.rs` `find` and `charge`), so a paid scan alone is not enough
    /// (W4 review M2).
    pub const fn find_ok(&self, scan_cost: u64, cap: u64, max_skipped: u64) -> bool {
        let skipped = if max_skipped < MAX_SKIPPED { max_skipped } else { MAX_SKIPPED };
        self.used <= WIDE_SCAN_START_MAX
            && find_reserve(self.budget, scan_cost, cap, skipped) <= self.left()
    }
}

/// The value at `num/den` of `sorted` as sim-bench reports `ops_p50` and
/// `ops_p99` (vera20k `653a37c069` `src/bin/sim_bench_bots.rs` `percentile`:
/// index `round((len - 1) * fraction)`, half away from zero), 0 when empty.
/// Integer arithmetic: it can differ from the float only where
/// `(len - 1) * num / den` lands within float rounding error of a half; for
/// 1/2 and 99/100 the host test checks every length below 5,000.
pub fn percentile(sorted: &[u64], num: u64, den: u64) -> u64 {
    let len = sorted.len() as u64;
    if len == 0 || den == 0 {
        return 0;
    }
    let twice = (len - 1).saturating_mul(num).saturating_mul(2);
    let index = twice.saturating_add(den) / den.saturating_mul(2);
    sorted.get(index as usize).copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_call_charges_match_the_engine() {
        assert_eq!(host_call(), 50);
        assert_eq!(log(0), 50);
        assert_eq!(log(120), 170);
        assert_eq!(rules_get(10, 7, 0), 67);
        assert_eq!(rules_get(10, 7, 3), 70);
        // get_many: n x m values, at least m.
        assert_eq!(get_many(0, 6), 50 + 60);
        assert_eq!(get_many(1, 6), 50 + 60);
        assert_eq!(get_many(100, 6), 50 + 6_000);
        assert_eq!(get_many(100, 0), 50);
        // order: per unit entry, capped at 1,024; header not charged.
        assert_eq!(order(0), 50);
        assert_eq!(order(64), 50 + 640);
        assert_eq!(order(5_000), 50 + 10_240);
        assert_eq!(order_bytes(24), 50);
        assert_eq!(order_bytes(24 + 8 * 3), 80);
        assert_eq!(order_bytes(24 + 8 * 3 + 7), 80);
        assert_eq!(order_bytes(0), 50);
        // send_notify: data charged only when it fits.
        assert_eq!(send_notify(256), 306);
        assert_eq!(send_notify(257), 50);
        assert_eq!(trigger_create(100, 20), 170);
        assert_eq!(bulk(15), 1);
        assert_eq!(bulk(16), 2);
    }

    #[test]
    fn find_charges() {
        // No clause: 2 per candidate; one clause 8; one high clause 68.
        assert_eq!(scan_cost(0, 0), 2);
        assert_eq!(scan_cost(1, 0), 8);
        assert_eq!(scan_cost(1, 1), 68);
        assert_eq!(scan_cost(3, 1), 2 + 18 + 60);
        // A page is at most half the budget, at most MAX_SCAN, at least 1.
        assert_eq!(page_limit(FRAME_BUDGET, 2), MAX_SCAN);
        assert_eq!(page_limit(FRAME_BUDGET, 8), MAX_SCAN);
        assert_eq!(page_limit(FRAME_BUDGET, 20), 12_500);
        assert_eq!(page_limit(FRAME_BUDGET, 68), 3_676);
        assert_eq!(page_limit(10, 68), 1);
        assert_eq!(page_limit(FRAME_BUDGET, 0), MAX_SCAN);
        // DESIGN 2.8: a full 16,384-candidate page at 8 per candidate
        // costs 131,072 before base and references.
        assert_eq!(find(16_384, 8, 0, 0), 50 + 131_072);
        assert_eq!(find(100, 8, 80, 3), 50 + 800 + 10 + 30);
        assert_eq!(find(0, 8, 7, 0), 50);
        // The reserve: full page, skips and at most one reference per
        // examined candidate.
        assert_eq!(find_reserve(FRAME_BUDGET, 8, 64, 0), 50 + 131_072 + 640);
        assert_eq!(find_reserve(10, 68, 64, 16), 50 + 68 + 2 + 10);
    }

    #[test]
    fn find_budget_cut() {
        // DESIGN 2.8: after 393,366 spent only 106,634 are left; at 8 per
        // candidate that pays for 13,323 candidates, below the 16,384 page:
        // a scan that does not end first stops the bot.
        let left = FRAME_BUDGET - 393_366;
        assert_eq!((left - HOST_CALL) / 8, 13_323);
        assert!(find_may_fault(left, FRAME_BUDGET, 8));
        // A whole page paid for is safe; one candidate short is not.
        let page = HOST_CALL + MAX_SCAN * 8;
        assert!(!find_may_fault(page, FRAME_BUDGET, 8));
        assert!(find_may_fault(page - 1, FRAME_BUDGET, 8));
        assert!(find_may_fault(49, FRAME_BUDGET, 8));
    }

    #[test]
    fn meter_refuses_what_the_engine_would_stop() {
        let mut m = Meter::frame();
        assert_eq!(m.left(), FRAME_BUDGET);
        assert!(m.charge(host_call()));
        m.instr(1_000);
        assert_eq!(m.used(), 1_050);
        assert!(m.within(SOFT_TARGET - 1_050, SOFT_TARGET));
        assert!(!m.within(SOFT_TARGET - 1_049, SOFT_TARGET));
        assert!(!m.charge(FRAME_BUDGET));
        assert_eq!(m.used(), 1_050, "a refused charge takes nothing");
        assert!(m.charge(FRAME_BUDGET - 1_050));
        assert_eq!(m.left(), 0);
        assert!(!m.charge(1));
        assert!(m.charge(0));
        assert_eq!(Meter::one_time().budget(), ONE_TIME_BUDGET);
    }

    #[test]
    fn find_ok_needs_a_paid_page_and_an_early_start() {
        let mut m = Meter::frame();
        m.instr(WIDE_SCAN_START_MAX);
        assert!(m.find_ok(8, 64, 0));
        m.instr(1);
        assert!(!m.find_ok(8, 64, 0), "past 233,000 a wide scan may not start");
        let mut m = Meter::frame();
        m.instr(FRAME_BUDGET - (HOST_CALL + MAX_SCAN * 8) + 1);
        assert!(!m.find_ok(8, 0, 0));
        // Exactly the reserve left is enough (the engine faults on less).
        let mut m = Meter::new(300_000);
        m.instr(300_000 - find_reserve(300_000, 8, 64, 800));
        assert!(m.find_ok(8, 64, 800));
        m.instr(1);
        assert!(!m.find_ok(8, 64, 800));
    }

    #[test]
    fn find_ok_reserves_references_and_skips() {
        // W4 review M2: 233,000 used, 267,000 left; 3 clauses (20 per
        // candidate), page 12,500, a full page's scan 250,000. The scan is
        // paid for, but references (10 each) and skips (one per 8) are
        // charged after it, and past what is left the bot stops.
        let mut m = Meter::frame();
        m.instr(WIDE_SCAN_START_MAX);
        let sc = scan_cost(3, 0);
        assert_eq!((sc, page_limit(FRAME_BUDGET, sc), m.left()), (20, 12_500, 267_000));
        assert!(!find_may_fault(m.left(), FRAME_BUDGET, sc), "the scan alone is paid");
        // 1,696 references: 50 + 250,000 + 16,960 = 267,010 > 267,000.
        assert_eq!(find(12_500, sc, 0, 1_696), 267_010);
        assert!(!m.find_ok(sc, 1_696, 0));
        // 1,695 still fit: 267,000.
        assert!(m.find_ok(sc, 1_695, 0));
        // Every skip allowed (131,072, so 16,384) and 57 references: 267,004.
        assert_eq!(find(12_500, sc, MAX_SKIPPED, 57), 267_004);
        assert!(!m.find_ok(sc, 57, MAX_SKIPPED));
        assert!(!m.find_ok(sc, 57, u64::MAX), "skips are capped, not ignored");
        assert!(m.find_ok(sc, 56, MAX_SKIPPED));
        assert!(m.find_ok(sc, 56, u64::MAX));
    }

    #[test]
    fn high_cost_properties() {
        assert!(is_high_cost("Engage"));
        assert!(is_high_cost("CanFireAtTarget"));
        assert!(!is_high_cost("Health"));
        assert_eq!(scan_cost(2, HIGH_COST_PROPERTIES.len() as u64), 2 + 12 + 240);
    }

    /// sim-bench's float percentile (`sim_bench_bots.rs`), for comparison.
    fn engine_index(len: usize, fraction: f64) -> usize {
        ((len as f64 - 1.0) * fraction).round() as usize
    }

    #[test]
    fn percentile_matches_sim_bench() {
        for len in 1..5_000usize {
            let sorted: Vec<u64> = (0..len as u64).collect();
            assert_eq!(percentile(&sorted, 1, 2), engine_index(len, 0.50) as u64, "p50 len {len}");
            assert_eq!(
                percentile(&sorted, 99, 100),
                engine_index(len, 0.99) as u64,
                "p99 len {len}"
            );
        }
        assert_eq!(percentile(&[], 1, 2), 0);
        assert_eq!(percentile(&[7, 9], 1, 2), 9, "index 0.5 rounds up");
    }
}
