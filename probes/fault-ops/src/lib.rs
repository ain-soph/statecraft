//! `fault-ops.wasm` (P0-TASKS W2, DESIGN 8.5 T5): on frame [`FAULT_FRAME`]
//! one `on_frame` spends far over the engine's 500,000 operations (DESIGN
//! 2.8), so the engine must stop the bot for good. It leaves the engine's
//! default claim (all four domains) alone and gives no orders.
//!
//! The spend is host calls, which the optimizer cannot drop: `frame` costs
//! the 50-operation base each, so [`CALLS`] calls cost over 1,000,000.
#![cfg_attr(target_arch = "wasm32", no_std)]

/// The frame whose `on_frame` overspends; the smoke runs 600 frames.
pub const FAULT_FRAME: i32 = 300;
/// `frame` calls in that `on_frame`: 20,000 x 50 = 1,000,000 operations
/// before the loop's own instructions.
pub const CALLS: u32 = 20_000;

#[cfg(target_arch = "wasm32")]
mod bot {
    use probe_common::Line;
    use probe_common::sim::{emit, house_index, seat, status_name};

    use super::{CALLS, FAULT_FRAME};

    fn start() {
        let mut line = Line::new();
        line.s("fault-ops start").kv("fault_frame", FAULT_FRAME as i64);
        line.kv("calls", CALLS as i64);
        match seat() {
            Ok(house) => line.kv("index", house_index(house)),
            Err(status) => line.kw("seat", status_name(status)),
        };
        emit(&line);
    }

    fn tick() {
        let now = vera20k_sdk::frame();
        if now != FAULT_FRAME {
            return;
        }
        let mut line = Line::new();
        line.s("fault-ops overspend").kv("frame", now as i64);
        emit(&line);
        let mut sum: i64 = 0;
        for _ in 0..CALLS {
            sum = sum.wrapping_add(vera20k_sdk::frame() as i64);
        }
        // Only reached if the engine did not stop the bot.
        let mut line = Line::new();
        line.s("fault-ops survived").kv("sum", sum);
        emit(&line);
    }

    vera20k_sdk::on_scenario_start!(start);
    vera20k_sdk::on_frame!(tick);
}
