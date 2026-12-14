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

构建：`scripts/build-wasm.sh -p probe-empty`，产物是库名（`[lib] name`）里的 `_` 换成 `-`：`probe-empty` 包的库名是 `empty`，产物 `out/empty.wasm`。
探针永不进发布包。

## 现有探针（P0-TASKS W2、W3）

| 目录 | 包名 | 产物 | 做什么 | 用在 |
| --- | --- | --- | --- | --- |
| `common/` | `probe-common` | （rlib，不是 bot） | 定长日志行 `Line`、`Slot`、读 `SeatHouse`、写 `ControlDomains`、noop 逻辑 | 下面所有探针 |
| `empty/` | `probe-empty` | `empty.wasm` | `on_scenario_start` 写 `ControlDomains=0`，之后什么都不做（不导出 `on_frame`） | T2 |
| `noop-m3/`、`noop-m7/`、`noop-m15/` | `probe-noop-m*` | `noop-m3.wasm` 等 | `on_scenario_start` 认领对应 mask，不下命令；帧号能被 900 整除时打一行状态 | T3 |
| `fault-ops/` | `fault-ops` | `fault-ops.wasm` | 第 300 帧的 `on_frame` 调 20,000 次 `frame`（>100 万 op），应被停机 | T5 |
| `fault-addmoney/` | `fault-addmoney` | `fault-addmoney.wasm` | 第 300 帧给自己 `AddMoney` 1,000 一次，应进 `bot_audit add_money=1` | T5 |
| `ini-probe/` | `probe-ini` | `ini-probe.wasm` | `on_scenario_start` 用 `rules_get` 读 `[StateCraft]` 和按座位的 `[StateCraft.House<Index>]`，每项一行 | T11 |
| `conn/` | `probe-conn` | `conn.wasm` | 连通性 bot：扫水格、桥、矿，读锚点 `Zone.*`，600 帧内打 `CONN` 行（判类逻辑在 `statecraft-core::conn`） | T8 |

W2/W3 的产物先建到 `out/`（`scripts/build-wasm.sh -p <包>`），再拷进共用 Bots 目录
`$B=~/workspace/new-ai/bots`，校验和行**追加**到 `$B/SHA256SUMS` 末尾（不重排、不改原有行；
`OUT=$B scripts/build-wasm.sh` 会按文件名重排整个文件）。冒烟命令和结果在 `~/workspace/new-ai/runs/p0/w2/`、`w3/`。
