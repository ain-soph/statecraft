//! StateCraft core: the bot's pure logic (DESIGN v1.0 section 2.3).
//!
//! No SDK and no engine calls: inputs are plain integers and slices that the
//! `statecraft-wasm` shell reads from the engine, outputs are decisions the
//! shell turns into host calls. `no_std` outside tests (provisional, to be
//! confirmed at the post-P0 architecture freeze, G3), so the same code
//! builds for `wasm32-unknown-unknown` and runs its tests on the host with
//! `cargo test`.
//!
//! Decisions use integers only, iterate in handle order and draw randomness
//! only from the bot's own stream (DESIGN 2.10, AGENTS.md).
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod banter;
pub mod botlog;
pub mod conn;
pub mod logic;
pub mod ops;
pub mod seat;
pub mod solver;
