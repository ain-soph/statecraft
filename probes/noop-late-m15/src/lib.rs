//! `noop-late-m15.wasm` (T3b, runs/p0 ACCEPT S1b.1b): writes ControlDomains=0
//! in `on_scenario_start`, so the native AI plays the whole house and builds
//! a base; claims ControlDomains=15 at frame 3000; gives no orders, and logs
//! its house's state on frames divisible by 900.
#![cfg_attr(target_arch = "wasm32", no_std)]

#[cfg(target_arch = "wasm32")]
mod bot {
    use probe_common::sim::noop_late;

    fn start() {
        noop_late::start("noop-late-m15");
    }

    fn tick() {
        noop_late::frame("noop-late-m15", 15);
    }

    vera20k_sdk::on_scenario_start!(start);
    vera20k_sdk::on_frame!(tick);
}
