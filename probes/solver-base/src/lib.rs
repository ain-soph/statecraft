//! `probe-solver-base.wasm` (P0-TASKS W4, DESIGN 8.5 T13): arm
//! [`probe_solver::BASE`]. Everything else is in `probes/solver`.
#![cfg_attr(target_arch = "wasm32", no_std)]

#[cfg(target_arch = "wasm32")]
mod bot {
    fn start() {
        probe_solver::bot::start(probe_solver::BASE);
    }

    fn tick() {
        probe_solver::bot::tick(probe_solver::BASE);
    }

    vera20k_sdk::on_scenario_start!(start);
    vera20k_sdk::on_frame!(tick);
}
