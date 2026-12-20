# statecraft

VERA20K（红警 2 / 尤里的复仇引擎）的电脑对手 bot：一个 `vera:sim@1.0` bot 模块（RFC 0001 §6j），玩家在遭遇战里把
它放到一个电脑座位上。设计见 `../new-ai/DESIGN.md` v1.0；工作规则见 [AGENTS.md](AGENTS.md)。

可对局的 bot 用 `fasttrack/build-bots.sh` 构建。默认输出到 `out/`，可用 `OUT` 指定目录。
`sc-fast.wasm` 开启 `play`，只保留台词；`sc-fast-log.wasm` 不启用额外特性，记录决策。
根工作区的 `statecraft.wasm` 仍是 P0 座位骨架。

## 结构（单座位双 crate，DESIGN §2.3）

| 路径 | 内容 |
| --- | --- |
| `fasttrack/` | 独立 Cargo 工作区，含实战 bot、宿主测试和配套 SDK。运行 `scripts/check.sh` 一并验收。 |
| `Cargo.toml` | workspace；release/dev profile；`members = ["crates/*", "probes/*"]` |
| `.cargo/config.toml` | wasm32 的 MVP 特性表（RFC 0001 §3），不设默认 target |
| `crates/core/` | `statecraft-core`：纯逻辑，不依赖 SDK，`no_std`（测试除外），宿主 `cargo test` |
| `crates/wasm/` | `statecraft-wasm`：cdylib 薄壳，产物 `statecraft.wasm`；只在 wasm32 下链接 SDK |
| `probes/` | P0 探针，每个一个 cdylib crate（`probe-*`、`fault-*`），见 `probes/README.md` |
| `vendor/wasm-sdk/` | YuriPlanet/wasm-sdk `7245c98` 的 `rust/vera20k-sdk` 原样拷贝，见 `VENDOR.md` |
| `scripts/check.sh` | 提交前全套：宿主测试、`eval/` 和 `train/` 单元测试、core 边界、debug/release wasm 检查 |
| `scripts/build-wasm.sh` | release 构建全部 cdylib，检查后拷到 `$OUT`（默认 `out/`），更新 `SHA256SUMS` |
| `scripts/check-wasm.py` | 不用引擎，按 vera20k `bbc59d12b3` 的加载规则检查 `.wasm` 能否入座 |
| `scripts/wasm-install.py` | `build-wasm.sh` 用：从 cargo 的 JSON 输出取产物、检查、拷贝、写校验和 |
| `docs/` | 规格文档：`log-format.md`（bot 结构化日志 `SC1`，S3）及其 `log-format.schema.tsv`（由 `crates/core/src/botlog.rs` 生成）、`log-format.samples.txt` |
| `scenarios/` | 短场景生成、行为断言和配对统计，见目录说明 |
| `eval/` | 评估统计：`pair.py`（得分率、换座位配对差、按图分层 + 种子聚类自助法、硬目标检验，DESIGN §8.2，P0-TASKS S2）；`botlog.py`（读 bot 的 `SC1` 日志行：按座位汇总交战/行动/缺口，导出交战预测器标签，P0-TASKS S3）；`tests/` 是它们的单元测试 |
| `train/` | QAT 训练、导出和整数参考实现（Python，不进 wasm、不进引擎；DESIGN §2.3、§4.4、§4.5，P0-TASKS Q1）：`intref.py` 整数规格的标准答案、`bounds.py` 上界证明、`export.py`、`qat/` fake-quant、`pipeline/` 训练骨架；自己的 venv `train/.venv`，见 `train/README.md` |
| `PROVENANCE.md` | 搬运和 vendored 文件的来源表 |

和 P0-TASKS R2 的建议结构相比的调整：
- `crates/wasm` 的库名是 `statecraft`，所以产物直接叫 `statecraft.wasm`；
- 多了 `scripts/check-wasm.py`、`scripts/wasm-install.py`（加载规则检查、共享输出目录的校验和合并）；
- provenance 说明写在 `PROVENANCE.md` 和 `AGENTS.md` §5，`docs/` 由 S3 创建。

## 快速开始

```sh
cargo test                                      # 宿主测试
cargo build --target wasm32-unknown-unknown     # debug wasm
scripts/build-wasm.sh                           # out/statecraft.wasm + out/SHA256SUMS
scripts/check.sh                                # 提交前全套
```

把 `out/statecraft.wasm` 放进游戏设置目录的 `Bots` 文件夹，遭遇战里就能选到它；评估二进制和对局批次见 P0-TASKS。

## 许可和远端

许可证未定。本仓库暂无远端，以后推到 GitHub，可见性到时候定。`vendor/wasm-sdk` 是 MIT（见其 `LICENSE`）。
