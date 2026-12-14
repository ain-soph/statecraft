//! `noop-m15.wasm` (P0-TASKS W2, DESIGN 8.5 T3): claims ControlDomains=15 in
//! `on_scenario_start` (the earliest a bot may hand domains back; `vera_init`
//! is refused, DESIGN 2.7), gives no orders, and logs its house's state on
//! frames divisible by 900.
#![cfg_attr(target_arch = "wasm32", no_std)]

#[cfg(target_arch = "wasm32")]
mod bot {
    use probe_common::sim::noop;

    fn start() {
        noop::start("noop-m15", 15);
    }

    fn tick() {
        noop::frame("noop-m15");
    }

    vera20k_sdk::on_scenario_start!(start);
    vera20k_sdk::on_frame!(tick);
}
