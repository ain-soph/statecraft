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
| `kit/` | `probe-kit` | （rlib，不是 bot） | 宿主可测的几何（3×3 块、最密块、路线等待点）；wasm 下的 `sim`：读类型/格/超武状态、`REFUSED` 行、对象行，`Kit` 用探针作弊（`IgnorePrerequisites`、`InstantProduction`、`AddMoney`）按清单展开基地、造兵；造兵前给步兵/车辆工厂下集结点（命令 8，`KIT rally`）；开局 1,500 帧还没 `KIT done` 打一行 `KIT timeout` | T12、T14 |
| `t12/` | `probe-t12` | `probe-t12.wasm` | 引擎行为七项，每局一项，由 `[StateCraft] T12Item=heli\|crush\|sink\|ivan\|repair\|repack\|ally` 选（crush 另读 `T12Targets=own,building,enemy,ally`）；只打原始行 `T12 item= ev=`，不下可行性结论；超武在发射前丢了打 `ev=sw_lost` | T12 |
| `t14/` | `probe-t14` | `probe-t14.wasm` | 分段行军：`[StateCraft] T14Arm=move\|stop\|guard`；苏军 12 个单位集结后按 10 格等待点走向敌方基地，每点持守 300 帧，打出界、提前交战、补发命令的计数和敌情（`enemy_near`）；最后一个等待点在"对方最大射程 + 4 格"之外 | T14 |
| `r10/` | `probe-r10` | `probe-r10.wasm` | 不认领、不下令：每帧一次 `Health==0` 的 find，数还在地图上的己方/他方；每个 `Killed` 记下到离开地图的帧差，以及跟踪期间每帧读到的 `Health`（`hp0_frames`/`hp_pos_frames`） | R10 |

T12 各项要的局面（X8 照此开局；`[StateCraft]` 段用 `~/workspace/new-ai/runs/p0/w5/make_probe_map.py` 写进地图副本，
例如 `make_probe_map.py XMP03T4.MAP T12-crush-ally-XMP03T4.MAP T12Item=crush T12Targets=ally`）：

| 项 | 国家 | 地图/队伍 | 至少帧数 | 说明 |
| --- | --- | --- | --- | --- |
| `heli` | 苏联系 | XMP08T2 | 2,600 | 攻城直升机移出工厂后命令 6；再 6；移动中 6 |
| `crush` own/building/enemy | 盟军系 | XMP08T2 | 8,000（每多一发 +6,300） | 超时空充能约 6,300 帧；我方超时空常在第二发前被敌人拆掉，所以每个目标类一局：`T12Targets=own`、`building`、`enemy` |
| `crush` ally | 盟军系 + 盟友 | XMP03T4，`--computers 3 --teams 1,1,2 --countries America,America,Russia` | 8,000 | `T12Targets=ally`：3 辆灰熊坦克传到盟友最密块上，问"超时空压爆是否波及盟友"（DESIGN §6 第 31 行） |
| `sink` | 盟军系 | XMP08T2 | 8,000 | 敌方最密载具块传进最近的全水 3×3 |
| `ivan` | 苏联系 | XMP08T2 | 1,500 | 疯狂伊文对己方坦克、己方建筑、己方坦克所在格（强制攻击） |
| `repair` | 美国 | XMP08T2 | 3,500 | 驱逐舰、鹞式用强制攻击格打到 60% 后 Enter 船坞 |
| `repack` | 苏联系 | XMP08T2 | 600 | 基地车打包（命令 7），被拒后卖掉 |
| `ally` | 盟军系 + 盟友 | XMP03T4，`--computers 3 --teams 1,1,2` | 9,000 | 铁幕（NAIRON，靠 `IgnorePrerequisites`）罩盟友块，我方坦克强制攻击其中一辆车；之后超时空搬盟友块 |

R10 两局：XMP08T2 `--computers 2 --difficulty vera,hard` 18,000 帧；XMP03T4 `--computers 4 --difficulty vera,hard,hard,hard`
（四家各自为战，不加 `--teams`）18,000 帧。

### V8 读法（每个探针；取自 `~/workspace/new-ai/runs/p0/w5/REVIEW.md` 第 2、3 节）

只看 `KIT done` 之后的行；`KIT` 阶段的 `REFUSED`（cmd 9 QueueFull、cmd 27 CannotPlace）是造兵噪声。出现 `KIT timeout`
就是开局没展开好，这一局不判，记"未到下令步骤"。命令 7 被拒、伊文对己方 Attack 被丢、对盟友/己方 Attack 被丢，都是
**引擎有意的电脑家规则，与原版一致**（审稿第 2 节），不记成 bug。

**T12 heli**：第一个 `ev=order what=deploy` 之后的 `ev=state unit=0`：`deployed` 变成 1、`layer` 变成 2 的帧（冒烟约
+200）；`deploy_again` 之后 `deployed` 回到 0；`deploy_moving` 之后停下、就地展开。

**T12 crush**（own/building/enemy/ally 同一读法）：`ev=land_plan` 每辆源坦克一行，`in_src=1` 的会被传走，落点格是
`land_x,land_y`（= 原格 + `dst − src`）。`ev=after dt=75/150` 时，`pre block=dst` 里原本就在某个落点格上的对象，
`hp=0` 或 `Gone` 就是被压了；不在落点格上的活着是正常的（所以只能说"落点上的被压"，不能说"某类全活"）。
building：落点在建筑上时建筑不毁，坦克落在旁边。**ally 的判据**：`pre block=dst` 里 `owner` 是盟友的对象，落点格上的
`Gone`/`hp=0` 就是"压爆波及盟友"；落点格上没有盟友对象时记"不确定"。源坦克自己 `Gone`（落在建筑或被挤掉）单独记。
出现 `ev=sw_lost` 而没有 `launch` 就是超时空在发射前被拆，这一局记"未到下令步骤"。

**T12 sink**：`ev=launch sw=ChronoWarpSpecial order=ok` 而且没有 REFUSED，说明可以对敌方单位发超时空；`T12 cells` 的
`land=` 全是 2（水），而且被传单位在 `in_dst=1` 之后变成 `Gone`，说明落水即毁。

**T12 ivan**：三条 `watch_ivan`：0 号 `target=0 mission=5`（Attack 被丢），1 号先 `mission=2` 再 5，2 号 `mission=1`、目标是
格子，走到后变 5；三个 `watch_target` 900 帧内 hp 都没掉、坦克开出去也没有爆。结论记"bot 不能给己方单位绑伊文炸弹"
（Attack 被电脑家规则丢掉，打格子绑不上，原因见审稿第 2 节）。

**T12 repair**：`repair_hp unit=destroyer` 的 `hp` 在 `mission=7`（Enter）、`dist_yard≤4` 时上升，记速率（帧差/hp 差）；
`unit=harrier` 在船坞旁不涨，就是"飞机不能在船厂修"（它若一直停在机场 `dist_yard` 大，记"没进船坞"，看 `ORCA` 的
`mission`）。`damaged` 行给出开修前的 hp（目标约 60%）。

**T12 repack**：`REFUSED cmd=7 reason=0 type=NACNST` 表示命令 7 被拒；`sell_yard` 之后 `mcvs=0`、`money` 增加、yard 变
`Gone`，表示带集结点卖掉只是出售。判"不可行"。

**T12 ally**：铁幕：`launch sw=IronCurtainSpecial order=ok` 且没有 REFUSED 就是被接受；`after` 行里盟友 E1 在 +5 时
hp=0（YR 铁幕杀步兵）说明打中了。被罩的盟友车辆：在 `shot_hp` 里找 `tank_dist ≤ 3` 且 `tank_mission=1` 的帧，hp 在
dt<750 时不变、dt>750 后下降，才算"罩住时打不动"；dt<750 期间没有一帧 `tank_dist ≤ 3`，这一小项记"不确定"
（`curtain_plan` 的 `tanks_near`/`tank_dist` 给出放铁幕时坦克离块多远）。超时空：`warp_plan` 之后盟友单位 `in_dst=1`
就是可以搬盟友。

**T14**（每臂每段一行 `ev=seg`，全局一行 `ev=end`）：
- 越界率 = `over_samples / alive_samples`；**有敌时的越界率** = `over_samples_enemy / alive_samples_enemy`（只算持守采样里
  等待点 12 格内有活着的敌方对象的那些，`enemy_samples` 是这种采样的个数，`hold_samples` 是持守采样总数，正常 20）。
  `enemy_samples=0` 的段只说明"无敌时站不站得住"，不能用来比 GuardArea 守不守得住；"守卫臂漂移"看无敌段的越界，
  "被敌人拉走"看有敌段的越界。三臂之间比有敌越界率时，各臂的 `enemy_samples` 要相近才可比。
- 提前接敌 = `ev=end engaged_before_contact / squad`；重发 = `reissue_orders`（只算在 8 格外且没有目标的单位，追敌的
  不算）。
- 接触点：`ev=contact` 的 `reach`（对方最大射程格数 + 4）和 `stop_short`（最后一个等待点离敌方建造厂的距离）；
  `ev=contact_check`（最后一段出发时）的 `nearest_enemy < reach` 说明敌人已经长过来，最后一段的数据按"接敌段"读。
- 集结时 `gather_drop` 的单位不进统计（卡在工厂门口，见 kit 一节）；同一种子下三臂剔除结果一样，臂间比较不受影响。
  每臂只有 2 个种子，只能看方向。

**R10**：直接看 `R10_GONE at_record=0` 的 `hp_pos_frames`：**大于 0 就是"垂死期间 Health 不为 0"，也就是 R10 成立**；
`R10_SUM victims_hp_pos` 是这种受害者的个数。交叉核对（审稿第 3 节的关联读法）：每条 `R10_GONE at_record=0` 应有一条
同一对象（`victim=` = `obj=`）的 `R10_ZERO_GONE`，且 `frames ≥ dt − 1`（`hp0_frames` 一般就是 `dt − 1`）。`at_record=1`
（送到时已离开地图）不影响感知。`R10_ZERO_GONE killed_tick=-1` 的行：Health 已经是 0，但还没收到 Killed。
多家混战下同时垂死的数量看 `zero_onmap_max`。

### SHA256SUMS（P0 编排者 2026-12-14 定）

W2/W3/W4/W5 的产物建到共用 Bots 目录 `$B=~/workspace/new-ai/bots`（`OUT=$B scripts/build-wasm.sh -p <包>`，或先建到
`out/` 再拷）。**每个产物在 `$B/SHA256SUMS` 里只占一行**；重建时**原地替换**自己那一行（位置不动），新产物的行加在末尾，
**不追加重复行**，不重排别人的行（`scripts/wasm-install.py` 就是这样写的）。历史版本靠两处保留：各批次启动时冻结的
`$R/<批>/bots/`（带自己的 `SHA256SUMS`），以及修复前的备份目录（例如 `runs/p0/w3/fix/bots-pre-fix/`、
`runs/p0/w5/fix/bots-pre-fix/`）。旧 sha 写进对应任务的 checkpoint。冒烟命令和结果在 `~/workspace/new-ai/runs/p0/w2/`、
`w3/`、`w4/`、`w5/`（W5 审稿修复：`w5/fix/`）。

## probe-defense（REPORT2 第 3 节：固定防御“主动集火”）

| 目录 | 包名 | 产物 | 做什么 | 用在 |
| --- | --- | --- | --- | --- |
| `defense/` | `probe-defense` | `probe-defense.wasm` | 两个座位跑同一个文件，房屋序号 1 守、2 攻。`[StateCraft] DefCase=prism\|aa\|para\|edge`、`DefArm=auto\|order`（其余键见 `src/lib.rs` 开头）。`auto` 臂塔自己索敌（对照），`order` 臂 bot 对塔下 `Attack`(3)/`ForceAttackCell`(21)（实验）。只打原始行 `DEF case= arm= role= ev=`，`DefEnd` 帧打 `summary*` 行 | 主动集火探针 |

四个案例（地图副本由 `~/workspace/new-ai/runs/defprobe/mkmaps.sh` 生成，冒烟命令 `runs/defprobe/run.zsh`）：

| 案例 | 地图 / 国家（守,攻） | 帧数 | 局面 |
| --- | --- | --- | --- |
| `prism` | `D-prism-<臂>` / America,Russia | 3,030 | 3 座光棱塔；8 个动员兵在前当肉盾，1 辆天启在后 |
| `aa` | `D-aa-<臂>` / America,America | 5,430 | 防空炮 + 爱国者；2 架入侵者先飞，伞兵运输机按入侵者到达时间放 |
| `para` | `D-para-<臂>` / America,America，种子 1、2、3 | 5,430 | 防空炮 + 爱国者；美国伞兵空投在防空炮前 3 格 |
| `edge` | `D-edge-<臂>`（巨炮）、`D-edgep-<臂>`（光棱塔）/ France,America | 3,630 | 攻方基地车在“中心超出射程、最近一格在射程内”的位置展开（`DefEdgeBand=a`） |

判读（只看行，不解释；每局先查：两行 `bot seat=` 都是 `stopped=no`，有 `ev=summary` 行；`edge` 的 `summary` 在攻方基地被打掉那一帧打出，之后对局结束，属正常）：

| 案例 | 有效局面（不满足就记“局面无效”，不判结果） | 要抄的数（两臂各一份） | 结果怎么读 |
| --- | --- | --- | --- |
| `prism` | `summary` 的 `tank_in_range` ≥ 0；`main=1` 那行 `summary_tower` 的 `first_ttype=E2`（肉盾先进射程） | `tank_dead_after_in_range`、`inf_dead_before_tank`；`main=1` 行的 `at_tank`、`boosted_after` | `order` 臂 `tank_dead_after_in_range` 小于 `auto` 臂 = 主动打坦克更快；`order` 臂 `main=1` 行 `boosted_after` ≥ 1 = 下令后仍有聚能（伤害 > 120 的命中；支援塔的发射不产生 `Fire` 记录，所以 `support*` 恒为 0，不看） |
| `aa` | `orca_in_range` ≥ 0；`plane_dead` 为 -1 或大于 `orca_in_range`（入侵者进射程时运输机还在） | 每个 `summary_tower` 的 `first_ttype`、`at_orca`、`at_plane`；`summary` 的 `orca_dead`（每架一个）、`plane_dead`、`troopers` | `order` 臂第一个 `orca_dead` 减 `orca_in_range` 小于 `auto` 臂 = 主动打入侵者更快；`troopers` = 运输机放下的伞兵数 |
| `para` | `troopers` ≥ 1 且至少一个 `summary_track type=E1` 的 `max_agl` ≥ 1,000 | `refused`；每个 `summary_tower` 的 `orders`、`orders_ok`、`took`、`at_trooper_air`、`hits_air`、`kills_air`；`summary` 的 `killed_air`、`landed`、`dmg_air` | `order` 臂：`orders_ok` ≥ 1 且 `took` ≥ 1 = 命令被接受并换上目标；`at_trooper_air` ≥ 1 = 对空中伞兵开火；`killed_air` = 落地前打死的数。`auto` 臂 `at_trooper_air=0` = 自动索敌不打下落的伞兵 |
| `edge` | `ev=geom` 行存在且 `band=a`；`center_dist` > `range`，`near_dist` ≤ `range` | `geom` 行的 `tower`、`arcing`、`center_dist`、`near_dist`、`range`、`center_reach`；`summary` 的 `dmg_no_order`、`dmg_after_attack`、`dmg_after_cell`、`bld_dead`；`order` 臂 `what=gc_attack_building` 后的 `ev=order_check` 的 `took` | `took=0` = `Attack`(建筑) 被塔丢掉；`dmg_after_attack` > 0 = `Attack`(建筑) 打得到；`dmg_after_cell` > 0 = `ForceAttackCell`(边缘格) 打得到；`auto` 臂 `dmg_no_order` > 0 = 不下令也会打 |

产物装进 `$B/SHA256SUMS` 的规则同上一节（新产物一行加在末尾，重建原地替换）。
