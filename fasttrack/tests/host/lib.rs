//! Compiles `src/logic.rs` and `src/econ.rs` for the host so their
//! `#[cfg(test)]` tests run with `cargo test` (see Cargo.toml).
#![cfg_attr(not(test), no_std)]

#[path = "../../src/logic.rs"]
pub mod logic;
#[path = "../../src/econ.rs"]
pub mod econ;
#[path = "../../src/econ_e.rs"]
pub mod econ_e;
#[path = "../../src/production/prod_logic.rs"]
pub mod prod_logic;
#[path = "../../src/production/ledger.rs"]
pub mod ledger;
#[path = "../../src/operations/publication.rs"]
pub mod publication;

#[path = "../../src/squad/logic.rs"]
pub mod squad_logic;

#[path = "../../src/elog_logic.rs"]
pub mod elog_logic;

#[path = "../../src/feat_logic.rs"]
pub mod feat_logic;
#[path = "../../src/xp_logic.rs"]
pub mod xp_logic;

#[path = "../../src/sw_logic.rs"]
pub mod sw_logic;
#[path = "../../src/squad/air_logic.rs"]
pub mod air_logic;

#[path = "../../src/operations/post_logic.rs"]
pub mod post_logic;

#[cfg(test)]
#[path = "../../src/breaker.rs"]
mod breaker;

#[path = "../../src/commit.rs"]
pub mod commit;

#[path = "../../src/spatial.rs"]
pub mod spatial;
#[path = "../../src/shared_grid.rs"]
pub mod shared_grid;

#[cfg(not(feature = "play"))]
#[path = "../../src/loss_join.rs"]
pub mod loss_join;
#[path = "../../src/production/slot.rs"]
pub mod slot;
#[path = "../../src/perception/mirage.rs"]
pub mod mirage;
#[path = "../../src/operations/bunker/entry.rs"]
pub mod bunker_entry;

#[cfg(test)]
#[path = "../../src/operations/binding.rs"]
pub mod binding;
#[path = "../../src/base/coverage.rs"]
mod coverage;

#[path = "../../src/squad/intercept.rs"]
pub mod intercept;

#[path = "../../src/refusals.rs"]
pub mod refusals;

#[cfg(test)]
#[path = "../../src/operations/forward_range.rs"]
mod forward_range;
