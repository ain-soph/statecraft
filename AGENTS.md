# AGENTS.md：在 statecraft 仓库里工作的规则（所有 agent 必读）

本仓库是新 AI（仍叫 StateCraft）的正式实现。设计依据 `~/workspace/new-ai/DESIGN.md`（v1.0），P0 任务表
`~/workspace/new-ai/P0-TASKS.md`。旧仓库 `~/workspace/statecraft-draft` 只是开发初稿，只读。

## 1. 构建和测试

| 做什么 | 命令（在仓库根目录） |
| --- | --- |
| 宿主测试（全部 crate） | `cargo test` |
| 只测 core | `cargo test -p statecraft-core` |
| wasm 构建（debug） | `cargo build --target wasm32-unknown-unknown` |
| wasm 发布构建 + 检查 + 拷出 | `scripts/build-wasm.sh`（默认全部 cdylib → `out/`；`-p <包>` 只建一个；`OUT=<目录>` 改输出目录） |
| 检查任意 `.wasm` 能否当 bot 加载 | `python3 scripts/check-wasm.py <文件>...` |
| `train/` 单元测试（Python，需 `train/.venv`，见 `train/README.md`） | `cd train && .venv/bin/python -m pytest -q` |
| 提交前全套 | `scripts/check.sh` |

- `scripts/check.sh` 必须通过才能提交：宿主测试、core 不依赖 SDK 且保持 `no_std`、debug 和 release 的每个 wasm 都过
  `check-wasm.py`。
- `.cargo/config.toml` 不设默认 target：`cargo test` 跑宿主，wasm 构建要写 `--target wasm32-unknown-unknown`。
  它给 wasm32 加的 `target-cpu=mvp` 和特性表照 RFC 0001 §3，不要改。
  - **唯一例外**：同一组 rustflags 里的两个链接参数 `-C link-arg=--compress-relocations -C link-arg=--strip-debug`
    （P0 编排者 2026-12-14 批准，依据 `~/workspace/new-ai/runs/p0/w3/REVIEW.md` S10，W3 修复提交加入）。
    原因：rustc 预编译的 wasm32 `core` 把 `call_indirect` 的表下标写成可重定位的 5 字节填充 LEB，wasm-ld 默认原样保留，
    引擎加载器拒载（"zero byte expected"）；opt-level 1 下只要有数组下标，越界 panic 的格式化路径就会把它带进来。
    压缩重定位把这些 LEB 改成最短编码（必须配 `--strip-debug`，否则链接器报错）。只是链接参数，不动特性表，
    不改代码，release 产物只有 sha 变化。
  - 因此**不许**再加 `[profile.*.package.*]` 的 opt-level 覆盖（`check.sh` 会拒绝）；debug 构建一律 opt-level 1。
- `[profile.dev]` 的 `opt-level = 1` + `lto = true` 不要去掉：rustc 预编译的 wasm32 `core` 带 reference types，
  不经 LTO 重编时 debug 产物会被引擎拒载（"zero byte expected"，已用 `bbc59d12b3` 的加载器核实）。
- `scripts/build-wasm.sh` 只更新 `$OUT/SHA256SUMS` 里自己写出的那几行，`OUT` 可以指向共用的 Bots 目录。
- **SHA256SUMS 规则**（P0 编排者 2026-12-14 定，W5 审稿第 4 节）：每个产物在 `SHA256SUMS` 里**只占一行**。重建时
  **原地替换**自己那一行（位置不动），新产物的行加在末尾；**不追加重复行**，不重排别人的行。`build-wasm.sh`
  （`wasm-install.py`）就是这样写的；手工改也照此办。历史版本靠两处保留：各批次启动时冻结的 `$R/<批>/bots/`
  （连同它自己的 `SHA256SUMS`），以及修复前的备份目录（例如 `~/workspace/new-ai/runs/p0/w3/fix/bots-pre-fix/`）。
  重建前若旧产物还没被任何批次冻结、又要留作对照，先拷进本任务的 `bots-pre-fix/`；旧 sha 记进本任务的 checkpoint。
- 本机工具链 rustc 1.100.1，已装 `wasm32-unknown-unknown`。构建不需要网络（SDK 已 vendored，core 无依赖）。
- P0 全程不用 GPU；本仓库的构建和测试不需要 gpu-lock。

## 2. 结构边界

- `crates/core`（`statecraft-core`）：纯逻辑。**不得依赖 SDK**（`cargo tree -p statecraft-core -e normal` 不出现
  `vera20k-sdk`），`#![cfg_attr(not(test), no_std)]`，`#![forbid(unsafe_code)]`。能力表、信念、决策层、花名册、经济规则、
  影响图、状态机、台词逻辑都放这里，并带宿主测试。`no_std` 这一条是**暂定**，P0 后的架构冻结（G3）复核。
- `crates/wasm`（`statecraft-wasm`，产物 `statecraft.wasm`）：薄壳。SDK 绑定、读 `SeatHouse` 认领座位、事件收发、
  帧调度、op 计量与熔断、批量发令。SDK 只在 `cfg(target_arch = "wasm32")` 下引入，宿主上这个 crate 是空的。
- **一个实例只管一个座位**：座位只从全局属性 `SeatHouse` 读（`Prop::named("SeatHouse")` + `get(Global, …)`），
  读到 0 或失败就不玩任何家。不扫描 `MAX_SEATS` 之类的多座位表（DESIGN §2.3）。
- `probes/<名字>/`：P0 探针，一个探针一个 cdylib crate，约定见 `probes/README.md`。
- `vendor/wasm-sdk/`：SDK 原样拷贝，不在这里改（`vendor/wasm-sdk/VENDOR.md`）。
- 新的顶层目录（如 S2 的 `eval/`）在 README 的结构表里登记。

## 3. bot 产物必须满足的加载条件（RFC 0001 §3、§6j、§15.4；`check-wasm.py` 逐条检查）

- 只导入 `vera:sim@1.0` 的函数；没有 start 段；内存导出名为 `memory`，初始 ≤32 MiB；整个文件 ≤8 MiB，
  函数 ≤20,000 个，单个函数体 ≤1 MiB；指令只用 MVP + 可变全局、符号扩展、非陷入浮点转整数、多值、
  `memory.copy`/`memory.fill`（不许 SIMD、引用类型、线程、尾调用、异常等）。
- bot 不导出 `on_rules`，不声明 `vera.vars`（SDK 的 `vars!`），否则不能入座。
- **bot 文件名**：≤64 字节，以 `.wasm` 结尾，首字符是字母或数字，只含字母、数字、`-`、`_`、`.` 和空格；单文件 ≤8 MiB。
- 每个发布的 `.wasm` 按 SHA-256 存档（`SHA256SUMS`）；回放按文件名和 SHA-256 找 bot（DESIGN §2.10）。

## 4. 对局行为规则

- **确定性**（DESIGN §2.10）：决策只用整数；遍历按句柄序；随机只用 bot 自己的随机流（SDK `random`），不自造种子、
  不读时钟。门：同种子两遍 `final_hash` 相同。
- **op 预算**（DESIGN §2.8）：每帧引擎给 50 万 op，超出即停机（bot 永久停用）。三个数：**软上限 22 万**（调度器每帧
  装到这里为止）、**实测峰值 ≤35 万**（评估二进制逐帧采样的验收门）、**停机 0 次**。`vera_init`、`on_scenario_start`
  各有一次性 500 万。
- **自计量必须用宿主公式**，不许自己估：每条 wasm 指令 1 op；每次宿主调用基价 50；`get_many` 每个值 +10；`find`
  每个被检查的候选 `2 + 6×子句数`，高价派生属性子句每候选再 +60，每个返回引用 +10；`order` 每单位 +10；批量内存操作
  每 8 字节 +1。`find` 按"页上限 × 单候选价"预扣，宽扫描开始时已用量 ≤约 23.3 万（§2.8 策略 2）。
- **经济永远不作弊**：参赛 bot（`statecraft.wasm` 及以后任何参加成绩评估或发布的 bot）**不调用**
  `AddMoney`、`InstantProduction`、`IgnorePrerequisites`。例外只有：
  - 探针 crate，包名以 `probe-` 或 `fault-` 开头；
  - 陪练 bot（DESIGN §8.4，评估专用刺激发生器，另一个 `.wasm`）。
  这两类**永不进发布包**。
- **内部开关只做 ini key**；公平模式 = 信息公平（bot 自己按 `Visible`/`Revealed` 限读），和全知模式用**同一个
  `.wasm`**，不为模式另编产物。
- 模型推理相关的规则（定点还是浮点、参数上限、推理放不放在 wasm 内）**这里不写**：等 GPU 路线决定和 G3
  （`~/workspace/new-ai/gpu-inference-findings.md`）。

## 5. 搬运旧代码（salvage）

- 来源只读：`git -C ~/workspace/statecraft-draft show <提交>:<路径>`。不改旧仓库已有的分支、提交和文件。
- 每个搬来的源文件一个提交。提交说明首行 `salvage: <模块> from statecraft-draft <短 sha>`，正文每个文件一行
  `Salvaged-From: statecraft-draft <短 sha>:<原路径>`。
- 同一提交里在 `PROVENANCE.md` 加一行：新路径 ← 来源提交:原路径，改动摘要。
- "原样搬"只做最小改动（路径、`mod` 声明、`use` 路径，以及 `include_str!` 等随新位置变化的相对路径），
  逻辑改动另起提交，不和搬运混在一起。
- 第三方代码（如 SDK）记 `Vendored-From:`，同样进 `PROVENANCE.md`。

## 6. 提交、审阅和对外

- **写审分离**：写的人不审自己的提交；每个任务一个写入者，审阅者是另一个 agent（P0-TASKS 的"写入者 → 审阅者"列）。
- 只提交自己的路径：先 `git status`，`git add <路径>`，不用 `git add -A`/`-f`、`git commit -a`。不做破坏性 git 操作
  （`git reset --hard`、`git clean`、`git checkout .`、`git stash -u`）。`target/`、`out/` 已忽略。
- 本仓库是用户自己的仓库：Claude agent 写的提交，说明末尾加署名行 `Co-Authored-By: Claude <实际模型名> <noreply@anthropic.com>`
  （如 `Claude Opus 5.5`）。本地 worker 等非 Claude 写入者不加 Claude 署名。
- **vera20k 上游的提交和 PR 不加 Claude 署名**；上游 issue/PR 的文字**不出现自有 AI 的名字**（StateCraft 等），
  措辞写成通用功能。
- **本仓库暂无远端**。以后会推到 GitHub；上传和可见性（公开/私有）到时候问用户，不要自己加远端或推送。
