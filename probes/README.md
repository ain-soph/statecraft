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

## 现有探针（P0-TASKS W2、W3、W4）

| 目录 | 包名 | 产物 | 做什么 | 用在 |
| --- | --- | --- | --- | --- |
| `common/` | `probe-common` | （rlib，不是 bot） | 定长日志行 `Line`、`Slot`、读 `SeatHouse`、写 `ControlDomains`、noop 逻辑 | 下面所有探针 |
| `empty/` | `probe-empty` | `empty.wasm` | `on_scenario_start` 写 `ControlDomains=0`，之后什么都不做（不导出 `on_frame`） | T2 |
| `noop-m3/`、`noop-m7/`、`noop-m15/` | `probe-noop-m*` | `noop-m3.wasm` 等 | `on_scenario_start` 认领对应 mask，不下命令；帧号能被 900 整除时打一行状态 | T3 |
| `noop-late-m3/`、`noop-late-m7/`、`noop-late-m15/` | `probe-noop-late-m*` | `noop-late-m3.wasm` 等 | `on_scenario_start` 写 `ControlDomains=0`（不认领，原生 AI 先建基地）；第 3000 帧（`noop_late::CLAIM_AT`）认领对应 mask，打一行 `claim`；不下命令；帧号能被 900 整除时打一行状态 | T3b |
| `fault-ops/` | `fault-ops` | `fault-ops.wasm` | 第 300 帧的 `on_frame` 调 20,000 次 `frame`（>100 万 op），应被停机 | T5 |
| `fault-addmoney/` | `fault-addmoney` | `fault-addmoney.wasm` | 第 300 帧给自己 `AddMoney` 1,000 一次，应进 `bot_audit add_money=1` | T5 |
| `ini-probe/` | `probe-ini` | `ini-probe.wasm` | `on_scenario_start` 用 `rules_get` 读 `[StateCraft]` 和按座位的 `[StateCraft.House<Index>]`，每项一行 | T11 |
| `conn/` | `probe-conn` | `conn.wasm` | 连通性 bot：扫水格、桥、矿，读锚点 `Zone.*`，600 帧内打 `CONN` 行（判类逻辑在 `statecraft-core::conn`） | T8 |
| `solver/` | `probe-solver` | （rlib，不是 bot） | 多选求解器探针的本体：每局用 bot 自己的随机流抽一个合成实例（`statecraft-core::solver::synth`），每帧求解同一个实例并打一行 `T13 arm= … host= instr= self=`（自计量），帧帧相同，所以 `ops_p50` 就是引擎对一次求解的精确计数；按估算到 40 万截断（`cut=1`） | T13 |
| `solver-base/`、`solver-base8/`、`solver-base12/`、`solver-gs8/`、`solver-gs12/`、`solver-gs32/`、`solver-g32/`、`solver-ex8/` | `probe-solver-*` | `probe-solver-base.wasm` 等 | 各一臂：base、base8、base12 = 只生成 32、8、12 候选实例不求解（各候选数的实例生成开销，W4 审稿 S5）；gsN = 贪心 + 交换改进，N 个候选；g32 = 只贪心；ex8 = 8 候选穷举 | T13 |

## W5 探针（P0-TASKS W5：T12、T14、R10）

| 目录 | 包名 | 产物 | 做什么 | 用在 |
| --- | --- | --- | --- | --- |
| `kit/` | `probe-kit` | （rlib，不是 bot） | 宿主可测的几何（3×3 块、最密块、路线等待点）；wasm 下的 `sim`：读类型/格/超武状态、`REFUSED` 行、对象行，`Kit` 用探针作弊（`IgnorePrerequisites`、`InstantProduction`、`AddMoney`）按清单展开基地、造兵 | T12、T14 |
| `t12/` | `probe-t12` | `probe-t12.wasm` | 引擎行为七项，每局一项，由 `[StateCraft] T12Item=heli\|crush\|sink\|ivan\|repair\|repack\|ally` 选（crush 另读 `T12Targets=own,building,enemy,ally`）；只打原始行 `T12 item= ev=`，不下可行性结论 | T12 |
| `t14/` | `probe-t14` | `probe-t14.wasm` | 分段行军：`[StateCraft] T14Arm=move\|stop\|guard`；苏军 12 个单位集结后按 10 格等待点走向敌方基地，每点持守 300 帧，打出界、提前交战、补发命令的计数 | T14 |
| `r10/` | `probe-r10` | `probe-r10.wasm` | 不认领、不下令：每帧一次 `Health==0` 的 find，数还在地图上的己方/他方；每个 `Killed` 记下到离开地图的帧差 | R10 |

T12 各项要的局面（X8 照此开局；`[StateCraft]` 段用 `~/workspace/new-ai/runs/p0/w5/make_probe_map.py` 写进地图副本）：

| 项 | 国家 | 地图/队伍 | 至少帧数 | 说明 |
| --- | --- | --- | --- | --- |
| `heli` | 苏联系 | XMP08T2 | 2,600 | 攻城直升机移出工厂后命令 6；再 6；移动中 6 |
| `crush` | 盟军系 | XMP08T2 | 8,000（每多一发 +6,300） | 超时空充能约 6,300 帧；我方超时空常在第二发前被敌人拆掉，所以每个目标类一局：`T12Targets=own`、`building`、`enemy` |
| `sink` | 盟军系 | XMP08T2 | 8,000 | 敌方最密载具块传进最近的全水 3×3 |
| `ivan` | 苏联系 | XMP08T2 | 1,500 | 疯狂伊文对己方坦克、己方建筑、己方坦克所在格（强制攻击） |
| `repair` | 美国 | XMP08T2 | 3,500 | 驱逐舰、鹞式打伤后 Enter 船坞 |
| `repack` | 苏联系 | XMP08T2 | 600 | 基地车打包（命令 7），被拒后卖掉 |
| `ally` | 盟军系 + 盟友 | XMP03T4，`--computers 3 --teams 1,1,2` | 9,000 | 铁幕（NAIRON，靠 `IgnorePrerequisites`）罩盟友块，我方坦克打它；之后超时空搬盟友块 |

W2/W3/W4/W5 的产物先建到 `out/`（`scripts/build-wasm.sh -p <包>`），再拷进共用 Bots 目录
`$B=~/workspace/new-ai/bots`，校验和行**追加**到 `$B/SHA256SUMS` 末尾（不重排、不改原有行；
`OUT=$B scripts/build-wasm.sh` 会按文件名重排整个文件）。冒烟命令和结果在 `~/workspace/new-ai/runs/p0/w2/`、`w3/`、`w4/`、`w5/`。
