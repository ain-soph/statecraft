# PROVENANCE：搬运和 vendored 文件的来源

规则见 AGENTS.md §5。每个从别处拿来的文件一行：新路径 ← 来源，改动摘要。搬运提交的说明里另有
`Salvaged-From:` / `Vendored-From:` 行。

来源仓库：
- `statecraft-draft`：`../statecraft-draft`（原 `../statecraft`，12-14 改名；开发初稿，只读）。
  参照提交 `118403e`（`118403e2a3513e98404e03233f71aff315399ef2`，分支 `wip/r6-smoke-fixes-2026-12-13`）。
- `wasm-sdk`：https://github.com/YuriPlanet/wasm-sdk ，提交 `7245c98`（`7245c9837546a6ce2ca43616c44777777214ca40`）。

## Vendored（第三方，原样）

| 新路径 | 来源 | 改动 |
| --- | --- | --- |
| `vendor/wasm-sdk/rust/vera20k-sdk/Cargo.toml` | wasm-sdk `7245c98`:`rust/vera20k-sdk/Cargo.toml` | 无 |
| `vendor/wasm-sdk/rust/vera20k-sdk/src/{client,decide,ini,lib,notify,props,sys,triggers,vars}.rs` | wasm-sdk `7245c98`:`rust/vera20k-sdk/src/` 同名文件 | 无 |
| `vendor/wasm-sdk/LICENSE` | wasm-sdk `7245c98`:`LICENSE` | 无 |

## 从 statecraft-draft 搬来

| 新路径 | 来源 | 改动 |
| --- | --- | --- |
| `Cargo.toml` 的 `[profile.release]` | statecraft-draft `118403e`:`Cargo.toml` 的 `[profile.release]` | 加 `codegen-units = 1`；移到 workspace 根 |
| `.cargo/config.toml` 的 `[target.wasm32-unknown-unknown]` | statecraft-draft `118403e`:`.cargo/config.toml`（与 wasm-sdk `7245c98`:`examples/rust/*/.cargo/config.toml` 相同） | 去掉 `[build] target`，让 `cargo test` 跑宿主；注释改写 |
| `crates/core/src/logic.rs` | statecraft-draft `118403e`:`src/logic.rs` | 无（`lib.rs` 加 `pub mod logic;`） |
| `crates/core/src/banter/logic.rs` | statecraft-draft `118403e`:`src/banter/logic.rs` | 无（新建 `banter/mod.rs`，`lib.rs` 加 `pub mod banter;`） |
| `crates/core/src/banter/triggers.rs` | statecraft-draft `118403e`:`src/banter/triggers.rs` | 无（`banter/mod.rs` 加 `pub mod triggers;`） |
| `BANTER.md` | statecraft-draft `118403e`:`BANTER.md` | 无（`banter/lines.rs` 的测试读它） |
| `crates/core/src/banter/lines.rs` | statecraft-draft `118403e`:`src/banter/lines.rs` | `include_str!` 路径 `../../BANTER.md` → `../../../../BANTER.md`；`banter/mod.rs` 加 `pub mod lines;` |

## 参考但未拷贝

| 新路径 | 参考 | 说明 |
| --- | --- | --- |
| `scripts/check-wasm.py` | vera20k `bbc59d12b3`:`crates/wasm-ext/src/module.rs`（`check`、`SimModuleOn::load`）、`crates/wasm-ext/abi/src/lib.rs`（`IMPORTS`、`Export`）、`src/sim/ext_modules/rules.rs`（`add_bot`）、RFC 0001 §3、§6j、§15.4 | 新写的 Python 检查，只抄了导入函数名表和限额数字 |

## Fasttrack · statecraft-draft ft/main ce50636

| 新路径 | 来源 | 改动 |
| --- | --- | --- |
| `fasttrack/Cargo.lock` | statecraft-draft `ce50636`:`Cargo.lock` | 原样 |
| `fasttrack/src/banter/detect.rs` | statecraft-draft `ce50636`:`src/banter/detect.rs` | 原样 |
| `fasttrack/src/banter/events.rs` | statecraft-draft `ce50636`:`src/banter/events.rs` | 原样 |
| `fasttrack/src/banter/kinds.rs` | statecraft-draft `ce50636`:`src/banter/kinds.rs` | 原样 |
| `fasttrack/src/banter/lines.rs` | statecraft-draft `ce50636`:`src/banter/lines.rs` | 测试引用仓库根目录 BANTER.md |
| `fasttrack/src/banter/logic.rs` | statecraft-draft `ce50636`:`src/banter/logic.rs` | 原样 |
| `fasttrack/src/banter/mod.rs` | statecraft-draft `ce50636`:`src/banter/mod.rs` | 原样 |
| `fasttrack/src/banter/say.rs` | statecraft-draft `ce50636`:`src/banter/say.rs` | 原样 |
| `fasttrack/src/banter/test/Cargo.lock` | statecraft-draft `ce50636`:`src/banter/test/Cargo.lock` | 原样 |
| `fasttrack/src/banter/test/Cargo.toml` | statecraft-draft `ce50636`:`src/banter/test/Cargo.toml` | 原样 |
| `fasttrack/src/banter/test/lib.rs` | statecraft-draft `ce50636`:`src/banter/test/lib.rs` | 原样 |
| `fasttrack/src/banter/triggers.rs` | statecraft-draft `ce50636`:`src/banter/triggers.rs` | 原样 |
| `fasttrack/src/base/evade.rs` | statecraft-draft `ce50636`:`src/base/evade.rs` | 原样 |
| `fasttrack/src/base/layout.rs` | statecraft-draft `ce50636`:`src/base/layout.rs` | 原样 |
| `fasttrack/src/base/mod.rs` | statecraft-draft `ce50636`:`src/base/mod.rs` | 原样 |
| `fasttrack/src/base/shore.rs` | statecraft-draft `ce50636`:`src/base/shore.rs` | 原样 |
| `fasttrack/src/base/sites.rs` | statecraft-draft `ce50636`:`src/base/sites.rs` | 原样 |
| `fasttrack/src/base/threat.rs` | statecraft-draft `ce50636`:`src/base/threat.rs` | 原样 |
| `fasttrack/src/botlog.rs` | statecraft-draft `ce50636`:`src/botlog.rs` | 原样 |
| `fasttrack/src/context.rs` | statecraft-draft `ce50636`:`src/context.rs` | 原样 |
| `fasttrack/src/econ.rs` | statecraft-draft `ce50636`:`src/econ.rs` | 原样 |
| `fasttrack/src/econ_e.rs` | statecraft-draft `ce50636`:`src/econ_e.rs` | 原样 |
| `fasttrack/src/elog_logic.rs` | statecraft-draft `ce50636`:`src/elog_logic.rs` | 原样 |
| `fasttrack/src/engage_log.rs` | statecraft-draft `ce50636`:`src/engage_log.rs` | 文档链接改用仓库相对路径 |
| `fasttrack/src/engage_log_off.rs` | statecraft-draft `ce50636`:`src/engage_log_off.rs` | 原样 |
| `fasttrack/src/exec.rs` | statecraft-draft `ce50636`:`src/exec.rs` | 原样 |
| `fasttrack/src/explore.rs` | statecraft-draft `ce50636`:`src/explore.rs` | 原样 |
| `fasttrack/src/feat_logic.rs` | statecraft-draft `ce50636`:`src/feat_logic.rs` | 原样 |
| `fasttrack/src/features.rs` | statecraft-draft `ce50636`:`src/features.rs` | 原样 |
| `fasttrack/src/lib.rs` | statecraft-draft `ce50636`:`src/lib.rs` | 原样 |
| `fasttrack/src/logic.rs` | statecraft-draft `ce50636`:`src/logic.rs` | 原样 |
| `fasttrack/src/model.rs` | statecraft-draft `ce50636`:`src/model.rs` | 原样 |
| `fasttrack/src/operations/air_defense.rs` | statecraft-draft `ce50636`:`src/operations/air_defense.rs` | 原样 |
| `fasttrack/src/operations/anticipate.rs` | statecraft-draft `ce50636`:`src/operations/anticipate.rs` | 原样 |
| `fasttrack/src/operations/bunker.rs` | statecraft-draft `ce50636`:`src/operations/bunker.rs` | 原样 |
| `fasttrack/src/operations/claim.rs` | statecraft-draft `ce50636`:`src/operations/claim.rs` | 原样 |
| `fasttrack/src/operations/defense_fire.rs` | statecraft-draft `ce50636`:`src/operations/defense_fire.rs` | 原样 |
| `fasttrack/src/operations/forward_base.rs` | statecraft-draft `ce50636`:`src/operations/forward_base.rs` | 原样 |
| `fasttrack/src/operations/forward_build.rs` | statecraft-draft `ce50636`:`src/operations/forward_build.rs` | 原样 |
| `fasttrack/src/operations/harass.rs` | statecraft-draft `ce50636`:`src/operations/harass.rs` | 原样 |
| `fasttrack/src/operations/home_defense.rs` | statecraft-draft `ce50636`:`src/operations/home_defense.rs` | 原样 |
| `fasttrack/src/operations/infiltrate.rs` | statecraft-draft `ce50636`:`src/operations/infiltrate.rs` | 原样 |
| `fasttrack/src/operations/ivan.rs` | statecraft-draft `ce50636`:`src/operations/ivan.rs` | 原样 |
| `fasttrack/src/operations/main_attack.rs` | statecraft-draft `ce50636`:`src/operations/main_attack.rs` | 原样 |
| `fasttrack/src/operations/mend.rs` | statecraft-draft `ce50636`:`src/operations/mend.rs` | 原样 |
| `fasttrack/src/operations/mod.rs` | statecraft-draft `ce50636`:`src/operations/mod.rs` | 原样 |
| `fasttrack/src/operations/mother.rs` | statecraft-draft `ce50636`:`src/operations/mother.rs` | 原样 |
| `fasttrack/src/params.rs` | statecraft-draft `ce50636`:`src/params.rs` | 原样 |
| `fasttrack/src/perception/disguise.rs` | statecraft-draft `ce50636`:`src/perception/disguise.rs` | 原样 |
| `fasttrack/src/perception/full_map.rs` | statecraft-draft `ce50636`:`src/perception/full_map.rs` | 原样 |
| `fasttrack/src/perception/mod.rs` | statecraft-draft `ce50636`:`src/perception/mod.rs` | 原样 |
| `fasttrack/src/production.rs` | statecraft-draft `ce50636`:`src/production.rs` | 原样 |
| `fasttrack/src/production/prod_log.rs` | statecraft-draft `ce50636`:`src/production/prod_log.rs` | 原样 |
| `fasttrack/src/production/prod_logic.rs` | statecraft-draft `ce50636`:`src/production/prod_logic.rs` | 原样 |
| `fasttrack/src/production/spend.rs` | statecraft-draft `ce50636`:`src/production/spend.rs` | 原样 |
| `fasttrack/src/squad/air.rs` | statecraft-draft `ce50636`:`src/squad/air.rs` | 原样 |
| `fasttrack/src/squad/air_logic.rs` | statecraft-draft `ce50636`:`src/squad/air_logic.rs` | 原样 |
| `fasttrack/src/squad/crew.rs` | statecraft-draft `ce50636`:`src/squad/crew.rs` | 原样 |
| `fasttrack/src/squad/crew_events.rs` | statecraft-draft `ce50636`:`src/squad/crew_events.rs` | 原样 |
| `fasttrack/src/squad/kinds.rs` | statecraft-draft `ce50636`:`src/squad/kinds.rs` | 原样 |
| `fasttrack/src/squad/logic.rs` | statecraft-draft `ce50636`:`src/squad/logic.rs` | 原样 |
| `fasttrack/src/squad/march.rs` | statecraft-draft `ce50636`:`src/squad/march.rs` | 原样 |
| `fasttrack/src/squad/mod.rs` | statecraft-draft `ce50636`:`src/squad/mod.rs` | 原样 |
| `fasttrack/src/squad/push.rs` | statecraft-draft `ce50636`:`src/squad/push.rs` | 原样 |
| `fasttrack/src/squad/reserve.rs` | statecraft-draft `ce50636`:`src/squad/reserve.rs` | 原样 |
| `fasttrack/src/squad/sniper.rs` | statecraft-draft `ce50636`:`src/squad/sniper.rs` | 原样 |
| `fasttrack/src/squad/target.rs` | statecraft-draft `ce50636`:`src/squad/target.rs` | 原样 |
| `fasttrack/src/strategy.rs` | statecraft-draft `ce50636`:`src/strategy.rs` | 原样 |
| `fasttrack/src/strike.rs` | statecraft-draft `ce50636`:`src/strike.rs` | 原样 |
| `fasttrack/src/superweapons.rs` | statecraft-draft `ce50636`:`src/superweapons.rs` | 原样 |
| `fasttrack/src/sw_logic.rs` | statecraft-draft `ce50636`:`src/sw_logic.rs` | 原样 |
| `fasttrack/src/tactics.rs` | statecraft-draft `ce50636`:`src/tactics.rs` | 原样 |
| `fasttrack/src/util.rs` | statecraft-draft `ce50636`:`src/util.rs` | 原样 |
| `fasttrack/src/xp_logic.rs` | statecraft-draft `ce50636`:`src/xp_logic.rs` | 原样 |
| `fasttrack/tests/host/Cargo.lock` | statecraft-draft `ce50636`:`tests/host/Cargo.lock` | 原样 |
| `fasttrack/tests/host/Cargo.toml` | statecraft-draft `ce50636`:`tests/host/Cargo.toml` | 原样 |
| `fasttrack/tests/host/lib.rs` | statecraft-draft `ce50636`:`tests/host/lib.rs` | 原样 |
| `fasttrack/vendor/sdk/rust/vera20k-sdk/Cargo.toml` | statecraft-draft `ce50636`:`vendor/sdk/rust/vera20k-sdk/Cargo.toml` | YuriPlanet/wasm-sdk f7ba08a 经草稿适配 sim-1-1，保留该版本 |
| `fasttrack/vendor/sdk/rust/vera20k-sdk/LICENSE` | statecraft-draft `ce50636`:`vendor/sdk/rust/vera20k-sdk/LICENSE` | YuriPlanet/wasm-sdk f7ba08a 经草稿适配 sim-1-1，保留该版本 |
| `fasttrack/vendor/sdk/rust/vera20k-sdk/README.md` | statecraft-draft `ce50636`:`vendor/sdk/rust/vera20k-sdk/README.md` | YuriPlanet/wasm-sdk f7ba08a 经草稿适配 sim-1-1，保留该版本 |
| `fasttrack/vendor/sdk/rust/vera20k-sdk/src/client.rs` | statecraft-draft `ce50636`:`vendor/sdk/rust/vera20k-sdk/src/client.rs` | YuriPlanet/wasm-sdk f7ba08a 经草稿适配 sim-1-1，保留该版本 |
| `fasttrack/vendor/sdk/rust/vera20k-sdk/src/decide.rs` | statecraft-draft `ce50636`:`vendor/sdk/rust/vera20k-sdk/src/decide.rs` | YuriPlanet/wasm-sdk f7ba08a 经草稿适配 sim-1-1，保留该版本 |
| `fasttrack/vendor/sdk/rust/vera20k-sdk/src/ini.rs` | statecraft-draft `ce50636`:`vendor/sdk/rust/vera20k-sdk/src/ini.rs` | YuriPlanet/wasm-sdk f7ba08a 经草稿适配 sim-1-1，保留该版本 |
| `fasttrack/vendor/sdk/rust/vera20k-sdk/src/lib.rs` | statecraft-draft `ce50636`:`vendor/sdk/rust/vera20k-sdk/src/lib.rs` | YuriPlanet/wasm-sdk f7ba08a 经草稿适配 sim-1-1，保留该版本 |
| `fasttrack/vendor/sdk/rust/vera20k-sdk/src/notify.rs` | statecraft-draft `ce50636`:`vendor/sdk/rust/vera20k-sdk/src/notify.rs` | YuriPlanet/wasm-sdk f7ba08a 经草稿适配 sim-1-1，保留该版本 |
| `fasttrack/vendor/sdk/rust/vera20k-sdk/src/props.rs` | statecraft-draft `ce50636`:`vendor/sdk/rust/vera20k-sdk/src/props.rs` | YuriPlanet/wasm-sdk f7ba08a 经草稿适配 sim-1-1，保留该版本 |
| `fasttrack/vendor/sdk/rust/vera20k-sdk/src/sys.rs` | statecraft-draft `ce50636`:`vendor/sdk/rust/vera20k-sdk/src/sys.rs` | YuriPlanet/wasm-sdk f7ba08a 经草稿适配 sim-1-1，保留该版本 |
| `fasttrack/vendor/sdk/rust/vera20k-sdk/src/triggers.rs` | statecraft-draft `ce50636`:`vendor/sdk/rust/vera20k-sdk/src/triggers.rs` | YuriPlanet/wasm-sdk f7ba08a 经草稿适配 sim-1-1，保留该版本 |
| `fasttrack/vendor/sdk/rust/vera20k-sdk/src/vars.rs` | statecraft-draft `ce50636`:`vendor/sdk/rust/vera20k-sdk/src/vars.rs` | YuriPlanet/wasm-sdk f7ba08a 经草稿适配 sim-1-1，保留该版本 |
| `fasttrack/Cargo.toml` | statecraft-draft `ce50636`:`Cargo.toml` | 原样 |
| `fasttrack/build-bots.sh` | statecraft-draft `ce50636`:`build-bots.sh` | 调整输出、检查路径并显式指定 wasm 目标 |

## statecraft-draft ft/cap4（7249e6d 至 8f1048a，六项增量）

| 新路径 | 来源 | 改动 |
|---|---|---|
| `fasttrack/src/engage_log.rs` | statecraft-draft `7249e6d`:`src/engage_log.rs` | 分区碉堡数量与填车候选，适配公开版日志接口 |
| `fasttrack/src/engage_log_off.rs` | statecraft-draft `7249e6d`:`src/engage_log_off.rs` | 分区碉堡数量与填车候选，适配公开版日志接口 |
| `fasttrack/src/operations/bunker.rs` | statecraft-draft `7249e6d`:`src/operations/bunker.rs` | 分区碉堡数量与填车候选 |
| `fasttrack/src/operations/bunker.rs` | statecraft-draft `59a2545`:`src/operations/bunker.rs` | 驻军归属与禁卖 |
| `fasttrack/src/operations/claim.rs` | statecraft-draft `59a2545`:`src/operations/claim.rs` | 驻军归属与禁卖 |
| `fasttrack/src/production.rs` | statecraft-draft `59a2545`:`src/production.rs` | 驻军归属与禁卖 |
| `fasttrack/src/lib.rs` | statecraft-draft `6561cf6`:`src/lib.rs` | 幻影识破候选 |
| `fasttrack/src/perception/disguise.rs` | statecraft-draft `6561cf6`:`src/perception/disguise.rs` | 幻影识破候选 |
| `fasttrack/src/lib.rs` | statecraft-draft `e5ac794`:`src/lib.rs` | 守家坦克核心与补产 |
| `fasttrack/src/operations/home_defense.rs` | statecraft-draft `e5ac794`:`src/operations/home_defense.rs` | 守家坦克核心与补产 |
| `fasttrack/src/operations/mod.rs` | statecraft-draft `e5ac794`:`src/operations/mod.rs` | 守家坦克核心与补产 |
| `fasttrack/src/production.rs` | statecraft-draft `e5ac794`:`src/production.rs` | 守家坦克核心与补产 |
| `fasttrack/src/operations/air_defense.rs` | statecraft-draft `e89ec10`:`src/operations/air_defense.rs` | 机动防空与拦截特征 |
| `fasttrack/src/operations/mother.rs` | statecraft-draft `8f1048a`:`src/operations/mother.rs` | 远程猎杀母舰与应答候选 |
| `scenarios/*.py`, `scenarios/x14/*.scn` | M2 场景工具同名文件（2026-12-19 快照） | 场景生成、探测、断言与统计，外置资源路径，移除地图提取依赖 |
