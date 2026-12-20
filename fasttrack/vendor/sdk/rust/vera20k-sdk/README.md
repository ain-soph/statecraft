# VERA20K Rust SDK

Build [VERA20K](https://github.com/YuriPlanet/vera20k) mods, map scripts and skirmish bots in Rust. The SDK targets `wasm32-unknown-unknown` and follows the RFC 0001 preview. The API may change before version 1.0.

## Build a rules module

This example gives house 0 an extra 100 credits every 15 simulation frames. Start with [Rust](https://rustup.rs) 1.85 or later.

```sh
rustup target add wasm32-unknown-unknown
cargo new --lib my-rules
cd my-rules
```

Replace `Cargo.toml` with the following configuration.

```toml
[package]
name = "my-rules"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
vera20k-sdk = "0.1"

[profile.release]
opt-level = "s"
lto = true
panic = "abort"
strip = true
```

Create `.cargo/config.toml` in the project directory to limit the generated Wasm to the features the engine supports.

```toml
[build]
target = "wasm32-unknown-unknown"

[target.wasm32-unknown-unknown]
rustflags = [
    "-C", "target-cpu=mvp",
    "-C", "target-feature=+mutable-globals,+sign-ext,+nontrapping-fptoint,+bulk-memory,+multivalue",
]
```

Replace `src/lib.rs` with the module code.

```rust
#![no_std]

use vera20k_sdk::prelude::*;

fn pay_house() {
    let _ = Action::add_money(House::from_index(0), 100);
}

vera20k_sdk::on_frame!(every = 15, pay_house);
```

Run `cargo build --release` from the project directory. Copy `target/wasm32-unknown-unknown/release/my_rules.wasm` to `Mods/<Mod>/rules.wasm`, alongside `mod.ini`.

## Panic handling

The default `panic-handler` feature supplies a panic handler for `no_std` Wasm modules. If your module uses `std` or defines its own panic handler, use this dependency entry to avoid a duplicate `panic_impl`.

```toml
vera20k-sdk = { version = "0.1", default-features = false }
```

## Client modules

Build `ui.wasm` as a separate library using `vera20k_sdk::client::prelude::*`. The engine rejects client modules that import simulation functions. The [UI ping example](https://github.com/YuriPlanet/wasm-sdk/tree/main/examples/rust/ui-ping) shows how to send a message to `rules.wasm` and receive a notification in return.

[Rust examples](https://github.com/YuriPlanet/wasm-sdk/tree/main/examples/rust) · [SDK reference](https://github.com/YuriPlanet/vera20k/blob/main/docs/en/wasm-modules/rust-sdk.md) · [中文参考](https://github.com/YuriPlanet/vera20k/blob/main/docs/zh-CN/wasm-modules/rust-sdk.md)
