//! StateCraft bot shell (DESIGN v1.0 section 2.3): a `vera:sim@1.0` bot
//! module (RFC 0001 section 6j) for one computer seat.
//!
//! This crate holds what needs the engine: SDK bindings, reading `SeatHouse`,
//! events, frame scheduling, operation metering and batched orders. Logic
//! lives in `statecraft-core`. Built only for `wasm32-unknown-unknown`; on
//! the host the crate is empty.
#![cfg_attr(target_arch = "wasm32", no_std)]

#[cfg(target_arch = "wasm32")]
mod bot;
#[cfg(target_arch = "wasm32")]
mod slot;
