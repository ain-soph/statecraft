//! `fault-addmoney.wasm` (P0-TASKS W2, DESIGN 8.5 T5): on frame
//! [`FAULT_FRAME`] gives its own house [`AMOUNT`] credits once with
//! `AddMoney`, the one action a bot may run (RFC 0001 6j), so the
//! evaluation binary's cheat audit (`bot_audit ... add_money=1`) must see
//! it. Leaves the default claim alone, gives no orders.
//!
//! A cheat on purpose: allowed only because the package name starts with
//! `fault-` (AGENTS.md, "economy never cheats"); never in a release.
#![cfg_attr(target_arch = "wasm32", no_std)]

/// The frame of the single `AddMoney` call; the smoke runs 600 frames.
pub const FAULT_FRAME: i32 = 300;
/// Credits given.
pub const AMOUNT: i32 = 1000;

#[cfg(target_arch = "wasm32")]
mod bot {
    use core::sync::atomic::{AtomicI64, Ordering};

    use probe_common::Line;
    use probe_common::sim::{emit, house_index, outcome, seat, status_name};
    use vera20k_sdk::prelude::*;

    use super::{AMOUNT, FAULT_FRAME};

    static HOUSE: AtomicI64 = AtomicI64::new(0);

    fn start() {
        let mut line = Line::new();
        line.s("fault-addmoney start").kv("fault_frame", FAULT_FRAME as i64);
        line.kv("amount", AMOUNT as i64);
        match seat() {
            Ok(house) => {
                HOUSE.store(house.0, Ordering::Relaxed);
                line.kv("index", house_index(house));
            }
            Err(status) => {
                line.kw("seat", status_name(status));
            }
        }
        emit(&line);
    }

    fn tick() {
        let now = vera20k_sdk::frame();
        let house = House(HOUSE.load(Ordering::Relaxed));
        if now != FAULT_FRAME || house.is_none() {
            return;
        }
        let before = house.money().unwrap_or(-1);
        let result = Action::add_money(house, AMOUNT);
        let after = house.money().unwrap_or(-1);
        let mut line = Line::new();
        line.s("fault-addmoney call").kv("frame", now as i64);
        line.kw("result", outcome(&result)).kv("money_before", before);
        line.kv("money_after", after);
        emit(&line);
    }

    vera20k_sdk::on_scenario_start!(start);
    vera20k_sdk::on_frame!(tick);
}
