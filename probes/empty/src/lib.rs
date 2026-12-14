//! `empty.wasm` (P0-TASKS W2, DESIGN 8.5 T2): writes `ControlDomains=0` on
//! its house in `on_scenario_start`, so the native AI plays every domain,
//! logs the claim, and does nothing after that (no `on_frame` export).
#![cfg_attr(target_arch = "wasm32", no_std)]

#[cfg(target_arch = "wasm32")]
mod bot {
    use probe_common::Line;
    use probe_common::sim::{claim, emit, house_index, outcome, seat, status_name};

    fn start() {
        let mut line = Line::new();
        line.s("empty start");
        match seat() {
            Ok(house) => {
                let (wrote, now) = claim(house, 0);
                line.kv("index", house_index(house)).kv("mask", 0);
                line.kw("set", outcome(&wrote)).kv("domains", now);
            }
            Err(status) => {
                line.kw("seat", status_name(status));
            }
        }
        emit(&line);
    }

    vera20k_sdk::on_scenario_start!(start);
}
