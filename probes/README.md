# probes/

P0 探针，每个探针一个 `cdylib` crate：`probes/<名字>/`，包名就是名字，必须以 `probe-` 或 `fault-` 开头
（AGENTS.md「经济永远不作弊」的例外只给这两个前缀）。`Cargo.toml` 的 `members = ["probes/*"]` 自动收进 workspace，
不用改根 `Cargo.toml`。

模板（照 `crates/wasm`）：

```toml
[package]
name = "probe-empty"
version.workspace = true
edition.workspace = true
publish.workspace = true

[lib]
crate-type = ["cdylib"]

[dependencies]
statecraft-core.workspace = true      # 需要时

[target.'cfg(target_arch = "wasm32")'.dependencies]
vera20k-sdk.workspace = true
```

`src/lib.rs` 以 `#![cfg_attr(target_arch = "wasm32", no_std)]` 开头，SDK 相关代码放在
`#[cfg(target_arch = "wasm32")]` 后面，这样宿主 `cargo test` 不碰 SDK。

构建：`scripts/build-wasm.sh -p probe-empty`，产物 `out/probe-empty.wasm`（库名里的 `_` 换成 `-`）。
探针永不进发布包。
