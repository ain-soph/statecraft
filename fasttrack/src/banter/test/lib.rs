//! Compiles the SDK-free files of `src/banter` for the host so their
//! `#[cfg(test)]` tests run with `cargo test` (see Cargo.toml).
#![cfg_attr(not(test), no_std)]

#[path = "../logic.rs"]
pub mod logic;
#[path = "../triggers.rs"]
pub mod triggers;
#[path = "../lines.rs"]
pub mod lines;
