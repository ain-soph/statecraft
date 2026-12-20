# bot 结构化日志格式 `SC1`

P0-TASKS S3 的产出。依据 DESIGN v1.0 §4.4（日志字段、真接触去重）、§4.7（engagement-predictor 的标签）、§4.2（预测器特征）、
§2.8（op 预算、256 行日志缓冲）、§8.5 T9（真接触交战数/局、无接触、途中撤退、日志缺口）、§0.1 问 9（`log` 的行宽和前缀）。

| 文件 | 内容 |
| --- | --- |
| `docs/log-format.md` | 本规格 |
| `docs/log-format.schema.tsv` | 机器可读的 schema（记录、字段顺序和类型、词表、特征组、常数）。**由 Rust 生成，不手改**：`BOTLOG_BLESS=1 cargo test -p statecraft-core botlog`；测试 `schema_file_is_current` 保证它和代码一致 |
| `docs/log-format.samples.txt` | 样例行，每种记录至少一行；Rust 和 Python 两个解析器都逐字节往返 |
| `crates/core/src/botlog.rs` | 写入侧 API（类型化记录、`Writer`、`ContactWindow`、`Who`）、格式化器、解析器、宿主测试；`no_std`、无依赖 |
| `eval/botlog.py` | Python 解析器：读 sim-bench 输出，按座位汇总（T9），导出预测器标签；局末行复用 `eval/pair.py` 的 `parse_log` |

## 1. 和已有格式的关系（不重复定义）

本格式只管 **bot 自己通过 `log` 写的行**（下表最后一行）。其余各行归各自的提交，这里只引用：

| 行 | 谁写 | 定义在 | 解析 |
| --- | --- | --- | --- |
| `bot seat=N house= launch_seat= file= sha256= stopped= stop_tick= frames= ops_p50= ops_p99= ops_max= domains= domains_seen= reason=`、`bot_audit seat=N …` | sim-bench，U1（PR #6352，`6fe0d88f4e`） | `vera20k-wt/simbench-bot/src/bin/sim_bench_bots.rs` `report` | `pair.parse_log`（`g['bots']`、`g['audit']`） |
| `module_log tick=N <模块的一行>`；整帧写满时 `module_log tick=N (the log is full: older lines of this frame may be lost)` | sim-bench，U1 | 同上 `drain_log` | `botlog.parse_module_log` |
| `BOT_OPS seat= p50= p99= max= max_tick=` | E3 本地补丁（进行中） | P0-TASKS E3 / DESIGN §8.5 | `botlog.read_run(...)['bot_ops']`（只按 `key=value` 读，不定死字段） |
| PROBE 行里的 bot 座位信息 | E3 本地补丁（进行中） | E3 | 未解析（格式未定；`pair.parse_log` 照旧只读 PROBE 的 `defeated=`） |
| `ECON seat= tick= ev=start\|dock\|sell\|sum …` | E0 本地提交 | `new-ai/runs/p0/zero-bonus.md` §3 | `pair.parse_log`（`g['econ']`） |
| **`SC1 …`**（本文） | bot（`statecraft.wasm`、W1 的 `sc-port.wasm`） | 本文 + `log-format.schema.tsv` | `botlog.parse_body`；Rust `statecraft_core::botlog::parse` |

引擎给 bot 的每行加前缀 `<文件名> (seat <L>): `（`ext_modules/mod.rs` `SimHost::log`；模块没有名字时文件名处是 `bot`）。
**`L` 是引擎的 launch 座位**（`raw_slot_index + 1`），不是 `--bot N` 的 `N`；两者的对应在局末 `bot seat=N … launch_seat=L`
行里。`eval/botlog.py` 按这一行把 `L` 换成 `N`；没有局末行（崩溃）时座位记作 `L<L>`。

同一个 `log` 调用里也有自由文本（嘲讽台词、旧代码的 `SC status …` 行）。规则：**自由文本不得以 `SC1 ` 开头**；解析器把
不以 `SC1 ` 开头的行计入 `text`，不报错。

## 2. 行的语法

```
SC1 <rec> q=<seq> t=<frame> <field>=<value> <field>=<value> ...
```

- 行体（bot 传给 `log` 的字符串，不含引擎前缀）只用可打印 ASCII（0x20–0x7E），单个空格分隔，首尾无空格，**≤160 字节**。
- `SC1`：格式族和版本。`<rec>`：记录类型（§3）。
- `q`：本 bot 已发出的结构化行序号，从 0 起，按 65536 回绕；`Writer` 自己丢弃的行**不占序号**（§4），所以 `q` 跳号 =
  行在发出后丢了（引擎 256 行缓冲溢出）。
- `t`：bot 写这行时的帧号（SDK `frame()`）。sim-bench 的 `module_log tick=` 是排空时的帧号，两者可能差 1，解析器不比较。
- 之后是该记录的字段，**全部出现、顺序固定**（schema 的顺序）。可选字段没有值时写 `-`，不能省略。
- 值是规范形式，解析器只认这一种写法（因此"解析后再格式化"逐字节相同）：

| 类型 | 取值 | 写法 | 最宽 |
| --- | --- | --- | --- |
| `n` | 0..=65535 | 十进制，无前导 0 | 5 |
| `u` | 0..=4294967295 | 同上 | 10 |
| `i` | i32 | 十进制，负数带 `-`，无 `-0`、无 `+` | 11 |
| `pm` | 0..=1000（千分比） | 同 `n` | 4 |
| `b` | 0 或 1 | | 1 |
| `pt` | 格坐标 | `x,y`，各为 `n` | 11 |
| `hex` | u32 | 恰好 8 位小写十六进制 | 8 |
| `tok/<词表>` | 词表里的一个词（≤8 字符） | 原样 | 词表最长词 |
| `list` | 1..=8 个 i32 | 逗号分隔 | 95 |
| `probs` | 1..=8 个概率，各 0..=100000（单位 1/100000） | 逗号分隔 | 55 |

每种记录的最坏长度（所有值取最宽）由 schema 算出，两边测试都断言 ≤160；目前最长的是 `ec` 159、`oc` 155、`cd` 154、`xp` 153、`cx` 150、`ft` 148（`xp` 的 `p` 用 `probs` 而不是 `list`，否则最坏 193）。

## 3. 记录

类别（`Writer` 的掩码位）：`core`=1、`decide`=2、`learn`=4。表中 `?` 表示可选（可写 `-`）。

| 记录 | 类别 | 字段（顺序固定） | 何时写 |
| --- | --- | --- | --- |
| `hi` | core | `house:n mask:n diag:n cgap:n cap:n build:hex` | `on_scenario_start` 一次：家序号（`SeatHouse` 去掉引用位）、认领的 `ControlDomains`、本 `Writer` 的类别掩码、交战窗口间隔帧数、每帧行数上限、构建号（源提交或 wasm 摘要前 8 位） |
| `dec` | decide | `what:tok/what from:i? to:i? why:tok/dwhy?` | 战略层改设定：紧急等级、战略档位、profile、进攻性、兵力份额等 |
| `tk` | decide | `th:n cand:n pre:n pick:n keep:n cost:u` | 每次行动思考（多选求解，DESIGN §3.3）：思考号、生成候选数、公式预筛后进完整打分的数、新选中数、保留的运行中行动数、本次自计量 op（宿主公式） |
| `cd` | decide | `th:n k:n fam:tok/fam tgt:pt? net:i adj:i? ps:pm lo:u dur:n sel:b rej:tok/rej?` | 预筛后的每个候选一行：名次、战术族、目标格、净值（§3.2，含模型修正）、模型修正量（无模型写 `-`）、成功概率、预计我方损失值、预计持续帧、是否选中、**放弃原因**（选中写 `-`） |
| `cx` | decide | `th:n k:n act:tok/act n:n val:u bud:u pri:i eta:n? def:u en:u` | 同一 `th`、`k` 的 `cd` 的补充（FASTTRACK D1 加；可以晚几帧写，按 `th`、`k` 对上）：候选做什么（`act`）、兵力（单位数、价值）、该族本次思考的预算和出价优先级、到目标的帧数、目标附近的敌方固定防御价值和敌方单位价值。`cd` 是规则分，`cx` 是它旁边的模型输入 |
| `oo` | core | `op:n th:n? fam:tok/fam tgt:pt? n:n val:u eta:n?` | 行动开始：行动号、选中它的思考号（求解器之外的行动写 `-`）、族、目标、兵数、兵值、预计到达帧数 |
| `oc` | core | `op:n res:tok/res dur:u eng:n ctc:u lo:u ko:u lc:n kc:n goal:pm? why:tok/why?` | **行动结果行**：结果、历时、交战数、接触帧、我方损失值、击毁敌方值、我方损失数、击毁数、目标完成度（千分比；族没有目标时 `-`）、原因 |
| `pr` | learn | `op:n th:n? src:tok/src pc:pm lo:pm ko:pm dur:n blo:pm bko:pm` | 交战预测（行动开始时必写；之后的思考可再写）：真接触概率、接触条件下我方损失比例、敌方损失比例、持续帧数，以及规则基线（兰彻斯特）的两个比例 |
| `ft` | learn | `op:n th:n? g:tok/g v:list` | 预测的决策前特征，每组一行（§6），紧跟同一 `op`、`th`、`t` 的 `pr` |
| `eo` | core | `eng:n op:n n:n val:u en:n ev:u at:pt? who:hex` | **交战开始**（一个接触窗的第一次接触）：交战号、行动号、我方参与数和值、接触中的敌方数和值、位置、参与者哈希 |
| `ec` | core | `eng:n op:n end:tok/end dur:u ctc:u lo:u ko:u lc:n kc:n join:n jval:u` | **交战结束**：结束方式、首末接触样本的帧差、接触帧（接触样本数 × 采样间隔）、双方损失（值、数）、开窗后加入的我方单位数和它们的价值（`eo val` + `jval` 是我方损失比例的分母） |
| `err` | core | `code:tok/code at:tok/erat a:i? b:i?` | bot 自己发现并活下来的错误（命令被拒、读失败、`find` 超预算等）；`a`、`b` 是附带数字（如命令号、句柄低位） |
| `bud` | core | `kind:tok/kind used:u lim:u task:tok/task n:n` | 预算告警：超软上限 22 万、接近 35 万、宽扫描开始时已用量超线、任务被推迟、一次性预算偏高；`used`/`lim` 是自计量值和比较的门槛，`n` 推迟的任务数 |
| `gap` | core | `lost:u from:u to:u` | `Writer` 为守每帧上限丢掉的行数和首末帧（§4）；不受类别掩码限制 |
| `xp` | learn | `th:n fam:tok/fam k:n n:n ex:b lp:i ctx:n p:probs` | M2 S0 探索与倾向（§6 末）：每个决策一行（同 `th` 的 `tk`），记录可行性掩码和预算仲裁**之后**的行为策略：族、选中候选在该决策候选表里的序号 `k`（从 1）、掩码后的候选数 `n`、是否探索抽样 `ex`（0 = 规则/模型的选择）、`lp` = round(ln π_b(选中) × 1000)（≤0）、所用全局上下文快照 `ctx`（= 写那份 `ft op=0 g=xa..xd` 的 `th`）、候选 k=1..min(n,8) 的 π_b（1/100000） |

词表（完整列表见 `log-format.schema.tsv`；含义见 `botlog.rs` 各枚举的文档）：

| 词表 | 词 |
| --- | --- |
| `fam` | `main harass air amphib naval infil super defend siege scout road`（DESIGN §3.1 各族），加参照臂旧行动 `emerg reserve sniper push`，再加 FASTTRACK §4.2 括号里的族名 `sw ivan deffire bunker crew guard disguise steal fwdbuild aegis aakite retreat guardrl garrison prism ungarr schp dogpost towercap waypoint`（超过 8 字母的缩写：guardrail → `guardrl`、prism-mirage → `prism`、ungarrison → `ungarr`），再加生产队列 `prod_bld prod_def prod_veh prod_inf prod_air prod_nav`（FASTTRACK L2：基地建筑、防御建筑、战车工厂、兵营、机场、船厂各一个决策，§6 末），再加后来车道的 `front`（D3 预判来袭、前线）、`aa`（Y 机动防空）、`site`（J 选址）（M 行军用已有的 `waypoint`，T1 空袭用 `air`；这些车道目前写的是文本行，见 §7 `lanes`）。新词只加在末尾，旧词序号不变 |
| `act`（`cx`） | `go hold retr other`：思考的候选是 `go`（该族按它的兵力去它的目标）；交战决策的两个候选是 `hold`（继续打）和 `retr`（撤）。生产决策（L2）的候选：建筑 `power refinery barracks warfact radar depot lab purifier plant defense aadef airfield navyard sw`，单位类别 `tank antiinf aa inf harv mcv guard ask air ship unit`，以及 `save`（不造，存钱） |
| `rej`（放弃原因） | `low budget res excl prereq timing cap risk hold other` |
| `res`（行动结果） | `done fail wiped retr rway noc cancel recall merge`；`rway` = 途中撤退（未接触就撤），`noc` = 无接触结束 |
| `why` | `goal timeout ratio urgent budget tgone nounits other` |
| `end`（交战结束） | `gap retr wiped clear opend` |
| `src` | `rule model clamp off`（§4.3：规则、规则 × 夹紧后的模型修正、修正撞夹紧、模型跳过取规则值） |
| `g` | `fo fe ho he cr rg df rf ot`（§6 预测器特征），`go ge gs`（思考级局势摘要，§6 末），`gm gx`（经济摘要）、`pe pb pc pu pn px`（生产决策的局面，L2，§6 末），`xa xb xc xd`（M2 S0 决策的全局上下文，原始值）和 `xe`（econ 模型输出），§6 末 |
| `what` / `dwhy` | `urg lvl prof aggr share tech expand other` / `threat econ loss gain timer ini other` |
| `code` / `erat` | `refused invalid notfound readfail oob format invariant other` / `order read find write tick init event log other` |
| `kind` / `task` | `soft near scan defer init` / `percep infl decide prod ore orders log other` |

ID 都是 `n`（每局从 1 递增即可，回绕前一局用不完）：`th` 思考号、`op` 行动号、`eng` 交战号；同一座位内唯一。
`op=0` 不是行动：`ft op=0` 是思考级特征（§6 末）。`RECORDS` 里后加的记录排在末尾（`cx`、`xp`），已有记录的序号
（`err code=format a=`）不变。

## 4. 每帧行数、日志缺口、op 成本

- 引擎在两次排空之间保留 **256 行，所有模块共用**（`ext_state::LOG_KEPT`），满了丢最旧的；U1 的 sim-bench 每帧排空一次，
  某帧写满时多打一行 `(the log is full …)`。
- `Writer::new(mask, cap)` 每帧最多发 `cap` 行（默认 `DEFAULT_LINES_PER_FRAME` = 31：8 个 bot 座位都写满是 248 行，
  给其他模块和台词留 8 行）。超出的行不发、不占 `q`，计入待报数；下一次有空位时（下一次 `emit`，或每帧开头调用的 `flush`）
  先发一行 `gap lost= from= to=`。`cap` 夹在 2（留给 `gap` 行）到 256（`ENGINE_LOG_KEPT`）之间。
- 所以缺口有三种证据，解析器都报：`gap` 行（bot 自己丢的，区间 `[from, to]`）、`q` 跳号（发出后被引擎丢的，丢失发生在
  跳号前后两行的 tick 之间，解析器记这个区间）、sim-bench 的 full 行（本帧可能有模块丢行，不分座位）。
  **局末的丢行检测不出来**：最后一行之后丢的行没有后继行来暴露跳号；sim-bench 若在那一帧写了 full 行则仍可见。
- 自由文本（台词）也占 256 行的份额，不经 `Writer`，不计入 `cap`；台词本来就限频（BANTER.md）。
- 显示：引擎每帧把前 8 行（所有模块合计）截到 160 字符（含前缀）显示给玩家；日志文件和 `module_log` 是整行。结构化行
  是诊断输出，发布构建应关掉（`mask=0`，§0.1 问 9），否则会挤占台词的 8 行显示位。
- op：每次 `log` 引擎收 50 + 行字节数（`log_host_ops`，即每行最多 210）；格式化本身另算指令。`LINE_OPS_ESTIMATE` = 4,000/行
  是**未实测**的保守估计，调度器按它申报（§2.8 策略 1）；W4 式的微基准实测后替换。按估计，一帧写满 31 行约 12.4 万 op，
  所以常态应远低于上限：`core` 类只在行动和交战的边沿写，`decide`/`learn` 只在思考的那一帧写（一次思考约
  `tk` + 预筛候选数 + 每个新行动 `oo` + `pr` + 9 行 `ft`）。

## 5. 交战：定义、去重、和 T9 的计数

**交战 = 一个行动在一个连续接触窗里的战斗**（DESIGN §4.4"行动 + 参与者 + 连续接触窗"）。写入侧用
`ContactWindow`（每个行动一个）实现：

1. 每次战术轮对每个运行中的行动采样一次 `contact`：该行动的单位本轮受到敌方伤害，或有敌方对象在其武器射程内。
   `stride` 是距上次采样的帧数。
2. 无窗时遇到接触 → 开窗，写 `eo`（参与者 = 行动当前的单位，`who` = 它们的 `Who` 哈希）。
3. 窗内：接触样本累加 `ctc += stride`；距最后一次接触**超过 `cgap` 帧**（默认 `CONTACT_GAP_FRAMES` = 90，写在 `hi` 行）就关窗，
   写 `ec end=gap`：没有接触的样本到了这个间隔返回 `Step::Closed`；采样稀疏、下一个样本已经隔了 `cgap` 以上却又有接触时返回
   `Step::Reopened`（旧窗写 `ec end=gap`，新窗写 `eo`），不会把隔得更久的两段并成一个。撤退、全灭、无敌、行动结束时用
   `close()` 立即关窗，`end` 分别是 `retr wiped clear opend`。
4. **以 `retr`、`wiped`、`clear`、`opend` 结束的交战就此结束，之后再接触一律是新的交战**（新 `eng` 号），哪怕只隔了几帧；
   开窗后加入的单位只计入 `ec join=`/`jval=`，不另开交战；两个行动打同一场仗各算一次（各是一个决策）。

旧计数的毛病（§4.4：StateCraft 进入 `M_ENGAGE` 就加一，无接触的行军超时也算）由此去掉：没有接触就没有 `eo`；
这类行动以 `oc res=noc`（无接触）或 `oc res=rway`（途中撤退）结束。

解析器的去重只防写入侧出错，以上面的写入侧定义为准。同一座位里一条 `eo` 与之前某交战的 `(op, who)` 相同时，只在两种情况下
并入那个交战（计 `eng_dup`）：(a) 那个交战还开着（两段在时间上重叠：写入侧对同一窗开了两次）；(b) 那个交战以 `end=gap` 结束，
且新 `eo` 在它最后一次接触后 ≤`cgap` 帧内（写入侧关窗过早）。以 `retr`/`wiped`/`clear`/`opend` 结束的交战之后再接触，不合并。
同一未闭合 `eng` 的重复开窗只需一次关闭。按接触区间分组，互不相交的组累加；组内重叠时各计数
（`ctc lo ko lc kc join jval`）取最大值作为下界，保留原始分段，相关预测标签标为删失。
`end` 取最后一段的，`dur` 从第一次开窗算到最后一次接触。
`ec` 的 `op` 与开着的同号交战对不上时，这条 `ec` 记为孤立（`eng_orphan_close`），不关闭那个交战。

一致性检查：已结束行动（有 `oc`）的交战，解析器数出的个数（`eng_closed`）必须等于这些行动 `oc eng=` 之和（`eng_oc`）；
不等时 `flags` 带 `eng_mismatch`，`check` 退出码 1（通常说明写入侧对一个窗开了两次 `eo`，或交战号用错）。

`python3 eval/botlog.py summary LOG...` 每个 bot 座位一行（TSV，`--json` 另存）：局末 `bot` 行列出的每个座位都有一行，
一行日志都没有的座位 `sc1=0`、`flags` 带 `nolog`（不会从表里消失）；日志里有、局末行没有的 launch 座位记作 `L<L>`，带 `no_end_line`。
T9 用的列：

| 列 | 含义 |
| --- | --- |
| `eng` | 真接触交战数（去重后） |
| `eng_closed` / `eng_oc` | 已结束行动的交战数（解析器）/ 这些行动 `oc eng=` 之和；应相等 |
| `flags` | `nolog`、`no_end_line`、`eng_mismatch`，没有时 `-` |
| `eng_dup` / `eng_open` / `eng_orphan_close` | 被并入的重复 `eo` / 局末仍开着的交战 / 没有对应 `eo` 的 `ec` |
| `noc` / `rway` | 无接触结束的行动 / 途中撤退的行动；其余结果在 `res_*` 列 |
| `ops` / `ops_open` | 行动数 / 局末未结束的行动 |
| `gap_lines` / `q_lost` / `log_full` | `gap` 行报告的丢行数 / `q` 跳号丢行数 / sim-bench full 行数（整局，不分座位） |
| `bad` / `text` / `sc1` | 不合格式的 `SC1` 行 / 自由文本行 / 合格的结构化行 |
| `stopped` `stop_tick` `ops_p99` `ops_max` | 取自局末 `bot` 行和 `BOT_OPS` 行（有 `BOT_OPS` 时用它） |

`python3 eval/botlog.py check LOG...` 列出所有不合格行、跳号区间、full 行和 `eng_mismatch`，有不合格行或 `eng_mismatch` 时退出码 1。

## 6. engagement-predictor 的标签和特征

**标签**（`python3 eval/botlog.py labels LOG... [--horizon 900]`，每个 `pr` 一个 JSON 对象）：标签窗口是
`[t, t + LABEL_HORIZON_FRAMES]`（900 帧，§4.4"900 帧看交换"）。同一 `op` 的交战（去重后）里，**接触区间**
`[eo.t, eo.t + ec.dur]`（还开着的：到该座位日志结束）与窗口有重叠的都算，包括 `pr` 写出时已经开着的交战（此时标记
`open_at_t`，后续思考的 `pr` 就是这种情况）：

- `contact` = 有无这样的交战；`n_eng` = 个数；`open_at_t` = 其中有在 `t` 之前开窗的。
- **损失按窗口截断**：每个交战的 `lo`、`ko`、`ctc` 按"接触区间落在窗口内的长度 / 接触区间长度"线性折算（向下取整；
  长度为 0 的交战整个计入），即假设损失在接触区间内均匀发生；`dur` = 各交战落在窗口内的长度之和。日志只有交战的合计，
  没有逐帧损失，所以这是近似。
- 比例：`lo` = ⌊1000 × Σ截断后 `ec.lo` / Σ(`eo.val` + `ec.jval`)⌋，`ko` = ⌊1000 × Σ截断后 `ec.ko` / Σ`eo.ev`⌋（与 `pr.lo`/`pr.ko`
  同为接触条件下的损失比例）。分母是投入的全部价值，所以写入正确时 `lo` ≤ 1000；`ko` 可能因后到的敌方援军被击毁而超过
  `ev`。两者都夹到 1000，夹过时 `clamped` = true。
- `censored`（`why_censored` 列原因）：
  - `bot stopped` / `run ended`：需要观察到的终点（窗口末，或行动在窗口内结束时的 `oc` 帧）晚于该座位日志的结束点。
    日志结束点 = 局末帧；bot 停机（局末 `bot … stopped=yes`）时取 `min(stop_tick, 局末帧)`，越过它的窗口记 `bot stopped`。
    行动没结束、但局在窗口之后才结束，不删失。
  - `engagement open`：计入的交战里有没关的。
  - `log gap`：观察区间内有缺口证据（`gap` 行区间、`q` 跳号区间、full 行任一与之重叠）。
  删失样本留给训练端决定取舍，不丢。
- 每条带同一 `(op, th, t)` 的 `ft` 特征（`feat`，按组）和 `feat_complete`（9 组齐全，与写入顺序无关）。快照分叉的标签
  （§4.4 三类分叉）在 P1 由场景工具产生，行格式相同。

**特征组**（`ft g=`，每组元素顺序固定，见 schema 的 `group` 行）。覆盖 DESIGN §4.2 交战预测器特征表的每一组；
24 维特征由训练端从这些原始量算出（比例、差值、对数等），日志只记原始量：

| 组 | 元素 | §4.2 来源 | 单位 |
| --- | --- | --- | --- |
| `fo` 我方兵力 | `at ai aa sg hl hp hpin n`：反甲、反步兵、对空、攻城、治疗各能力类的价值，总血量，**射程内**有效血量，单位数 | 双方兵力 | 价值 = 造价；血量 = Strength 点 |
| `fe` 敌方兵力 | 同 `fo` | 双方兵力 | 同上 |
| `ho` 我方各类血量 | `at ai aa sg hl`：反甲、反步兵、对空、攻城、治疗各能力类的血量 | 双方兵力（"按能力类聚合的价值和血量"的血量一半） | Strength 点 |
| `he` 敌方各类血量 | 同 `ho` | 同上 | 同上 |
| `cr` 克制与溅射 | `dpo dpe dpoin dpein splo sple dnso dnse`：我→敌、敌→我的 DPS，射程内的同两项，双方溅射火力占比，双方密集度 | 克制、溅射 | DPS = 每 100 帧伤害；占比千分比；密集度 = 每 3×3 格平均单位数 × 100 |
| `rg` 射程 | `r50o r90o r50e r90e inro inre`：双方射程 50/90 分位，双方射程内兵力比例 | 射程 | 射程 lepton（每格 256）；比例千分比 |
| `df` 固定防御与地形 | `dpg dpa dtg dta choke water land fire`：路径上和目标处的对地/对空防御价值，隘口数，渡水（0/1），登陆（0/1），可达射击格比例 | 固定防御、地形 | 价值；可达射击格千分比 |
| `rf` 援军 | `ro3 ro6 ro9 re3 re6 re9`：双方 300/600/900 帧内可到达的价值 | 援军 | 价值 |
| `ot` 其他 | `veto vete mulo mule stale`：双方老兵比例，双方难度倍率，信息陈旧度 | 其他 | 千分比；倍率 ×1000；帧 |

schema 的 `const pred_groups 9`：前 9 组是预测器特征，`labels` 的 `feat_complete` 只看这 9 组。

**思考级特征**（FASTTRACK D1）：某次思考（`tk`）之后写 `ft op=0 th=<这次思考>`，三组，局势摘要，字段仿 sim-bench
PROBE 行（bot 看得到的部分；敌方的钱不读）。不必每次思考都写（每行约 6,500 op）：sc-fast 每 900 帧写一次（FASTTRACK §6），而且和 `cx` 一起晚 2 帧写
（思考那一帧是重帧）。读的一方先找同 `th` 的那份，没有就取该座位之前最近的一份：

| 组 | 元素 | 单位 |
| --- | --- | --- |
| `go` 我方 | `cash army armyn def base bldn harv air`：钱，机动部队价值，机动作战单位数，固定防御价值，基地价值，建筑数，矿车数，空军价值 | 价值 = 造价 |
| `ge` 敌方合计 | `n army armyn def base bldn harv air`：存活敌方家数，其余同 `go`（没有钱） | 同上 |
| `gs` 战略状态 | `lvl thr teta reach aggr home atk inf`：紧急等级 0–3，威胁价值，威胁到家帧数（没有写 -1），能及时到家的敌方价值，进攻性 %，守家份额 %，进攻份额 %，整体劣势 0/1 | |

`python3 eval/botlog.py decisions LOG...`：每个 `tk` 一个 JSON 对象：`tk` 的字段，`cands`（同 `th` 的 `cd`，按日志顺序，
并上同 `(th, k)` 的 `cx`，丢了是 `null`），`feat`/`feat_t`（`tk` 那一刻每组 `ft op=0` 最新的一行，再由之后写出的同 `th` 的行覆盖；`feat_t` 是其中最后一行的帧），`ops`（`oo th=` 是这次思考的行动，带它的 `oc`；
还没结束是 `null`），`pr`（同 `th` 的 `pr`），`kind`（`think` 行动思考、`fight` 交战、`prod` 生产队列，L2）。这是 D3 转换器的输入。

**生产决策**（FASTTRACK L2，用户 12-19：造什么由模型打分）。sc-fast 每次生产思考后（晚 4 帧），对每个能接单的队列
（基地建筑、防御建筑、战车工厂、兵营、机场、船厂），这次下了单就记一个决策；没下单的队列每 450 帧最多记一个 `save`
决策。一个决策是 `tk`（`pick` 1 = 下了单，0 = 没下）加每个候选一对 `cd`+`cx`，候选是该队列此刻能造的每个建筑角色或
单位类别，再加 `save`：

- `cd fam=prod_*`：`tgt=-`；`net` 规则分 = 规则要它时分配器给它的出价优先级（经济建筑 90，雷达/维修厂 70，其余按
  战略的进攻份额；单位按 `pick_unit` 的单位分折算到兵种出价），规则不要时 0；`ps` 空闲钱能付它造价的千分比；`lo`
  造价；`dur=0`；`sel` 该队列实际下的单（没下就是 `save`）；`rej`：`budget` 规则选了它但钱不够，`excl` 规则也要它但
  选了别的，`cap` 开局兵营上限，`other` 规则从不造（超武），`low` 规则不要。
- `cx`：`act` 造什么；`n`、`val` 我方该角色/类别现有的数量和价值；`bud` 空闲钱（钱减去在造的余款）；`pri` 它会拿到的
  出价优先级；`eta=-`；`def` 造价；`en` 它针对的敌方价值（防空、飞机 → 敌方空军；反步兵、步兵 → 敌步兵；坦克 → 敌战车；
  防御、维修厂、工厂 → 敌方最大机动部队；船厂、舰船 → 敌方海军）。

决策之前写局面 `ft op=0 th=<本轮第一个生产决策>`（`pe pu pn px` 每次写，`pb pc` 变了才写；读的一方取每组最新的一行）：

| 组 | 元素 | 单位 |
| --- | --- | --- |
| `pe` 经济 | `cash inc commit pout pdrain harv harvw bank`：钱，bot 自己算的收入（钱 + 花费，每分钟），在造余款，发电，耗电，矿车数，想要的矿车数，钱压线的帧数 | 价值；每 900 帧 |
| `pb` 建筑一 | `power ref barr fact radar depot lab yard`：电厂、矿厂、兵营、战车工厂、雷达、维修厂、实验室、基地车数量（含工厂里在造的） | 个 |
| `pc` 建筑二 | `puri plant def aa air navy defv base`：矿石精炼器、工业工厂、防御、防空、机场、船厂数量，防御价值，基地价值 | 个；价值 |
| `pu` 我方部队 | `army tank inf aa ainf air navy tankpm`：机动部队价值，坦克、步兵、对空（含防空建筑）、反步兵（坦克算一半）、空军、海军价值，坦克占比 | 价值；千分比 |
| `pn` 敌方 | `inf veh air reach navy def army n`：敌步兵、战车、空军价值，能及时飞到我家的空军价值，海军价值，固定防御价值，最大一家的机动部队价值，敌方家数 | 价值 |
| `px` 局势 | `side ctry water nreach lvl raid araid hurt`：阵营（0 盟军、1 苏军、2 尤里、3 其他、-1 不明），国家序号，家附近有水（0/1，还没读是 -1），水路通敌方基地（0/1/-1），紧急等级，距上次基地遇袭帧数，距上次空袭帧数（没有写 -1），基地车受伤（0/1） | |

**经济摘要**（L2，用户 12-19：中期经济断档要能提前看到）：约每 900 帧一份 `ft op=0 th=<最近一次行动思考>`，`gm` 后跟 `gx`
（写出可能差一个轻帧）：

| 组 | 元素 | 单位 |
| --- | --- | --- |
| `gm` 采矿 | `home f1 f2 f3 inc dep empty nref`：我方矿厂 15 格内的矿（每块只算一次），最大三个矿厂 12 格内的矿，采矿收入（钱上涨之和，近 3,600 帧，每分钟），家门口矿的减少速度（近两份摘要之间，每分钟；矿厂数变了写 0），按 `home ÷ inc` 估的采空帧数（没收入写 -1），矿厂数 | 价值；帧 |
| `gx` 扩张 | `nfld neard nearv bestd bestv rate trip exp`：已知可扩张矿区数（没被任何矿厂 12 格、我方基地车 25 格占的 300+ 矿块，按 10 格聚成矿区，够扩张最小值的），最近一个的距离和矿量，最大一个的距离和矿量（没有写 -1、0），每辆矿车的产出，矿车平均单程，已扩张次数 | 格；价值 |

`python3 eval/botlog.py econ LOG...`：每份 `gm` 一个 JSON 对象，带 `gm`、`gx`（`gm inc` 原样，是 bot 看到的特征）、
`refund_src` 和标签（M2 DECISION 第 7 票，2026-12-19）：
- `inc`：标签用的收入。`gm inc` 是钱上涨之和，含卖建筑的退款，所以减去窗口（当前 450 帧桶和前 7 个桶）里付的退款（`refund`，
  每分钟）。退款来源 `refund_src`：`econ` = sim-bench 的 `ECON ev=sell` 行（vera20k 本地提交 51a81bc546，含卖楼、升级件、
  维修厂卖单位、收起、粉碎机），精确扣除；`sold` = 没有 ECON 行，只有 bot 的 `SC prod2 sold=` 计数，知道卖了但不知道值，
  窗口里有出售的行 `inc` 记 `null`；`none` = 两者都没有，原样使用。
- `inc_1800`/`inc_3600`/`inc_7200`：N 帧后那份摘要的 `inc`（超出日志或那份是 `null` 时写 `null`）。
- `peak`（到此为止 `inc` 的峰值），`dropped`（此刻低于峰值的 50%；只算 2,700 帧以后、峰值至少 500 的），`drop_t`（该座位
  第一次断档的帧）。
- 首次断档的风险集：`drop_risk` = `t < drop_t`（没有断档时全部为真）。断档那一行和之后的行（包括恢复后的）不在风险集里，
  `drop_in`、`drop_end`、`end_in`、`drop_cens` 都是 `null`。风险集内：`drop_end` 为 `drop`（`drop_in` = drop_t − t）、
  `elim`（先被消灭：竞争事件，`end_in` 到被消灭那帧）或 `cens`（打到帧数上限、赢了、bot 被停：右删失，`end_in` 到最后一份
  摘要）；`drop_cens` = `drop_end == 'cens'`。`end`：该座位怎么结束的（`cap won stopped elim`）。

**全局上下文和探索记录**（M2 S0，`runs/m2/DECISION.md`）：bot 取一份全局上下文快照时写 `ft op=0 th=<快照号>`，`xa xb xc xd`
四组共 32 个**原始值**（量化在模型行里做：bot 的 `src/feat_logic.rs` `CTX_FEATURES`，孪生 `eval/features.py`）；econ 模型在这份
快照上跑完后写同 `th` 的 `xe`（6 个输出整数，`e0..e5`）。之后每个用这份快照的决策写一行 `xp ctx=<快照号>`。

| 组 | 元素 |
| --- | --- |
| `xa` 时间和钱 | `frame cash inc army earmy base ebase def` |
| `xb` 兵力 | `edef armyn earmyn harv eharv air eair pwr` |
| `xc` 电、威胁、战略 | `lowp lvl thr teta reach aggr homep atkp`（`teta` 无威胁时 65535） |
| `xd` 谁 | `inf allied soviet yuri ctry nen prof doct`（`allied soviet yuri` 三个都写阵营序号 0/1/2，-1 不明；模型行里各自变成 one-hot） |
| `xe` econ 输出 | `e0 e1 e2 e3 e4 e5` |

`xp`：`k` 是实际选中的候选（`cd` 的同一 `th`、`k`），`n` 是可行性掩码后剩下的候选数，`p` 是这 `n` 个候选里前 8 个的 π_b
（掩码和预算仲裁之后的条件概率，1/100000）；`lp` 是选中那个的 ln π_b × 1000（四舍五入；确定性选择写 0）。离策略估计用 `lp`
（`p` 截到 8 个，选中的可能不在里面）。

`eval/botlog.py decisions` 给每个决策加 `xp`（该 `th` 的 `xp` 字段，没有是 `null`）和 `ctx`（`xp.ctx` 指向的 `xa..xd` 四组，
不全是 `null`）；`contexts(run)` 列出每份完整快照（含 `xe`）。`eval/features.py`（`CAND_VERSION` 2）的 `rows` 用它们拼 96 维
i8 候选行，`ctx_rows` 拼 econ 模型的 32 维输入。

`cr` 的 DPS 是**压缩**：§4.2 的"我方每类对敌方每种护甲的 DPS"是一个能力类 × 护甲种类的矩阵，日志不记整个矩阵，只记
按对方当前护甲构成（各护甲种类的血量占比）加权求和后的一个数，每个方向两项（全部、射程内）。需要矩阵时由能力表和
`fe`/`he`（或 `fo`/`ho`）的构成在离线重算。

单位一栏是本格式的约定；某项 bot 暂时算不出时写 0 并在提交说明里记下，不改列。改动元素表就是改 schema（§8）。

### 6.1 生产归因与倾向校验

对象句柄是引擎单局单调分配的稳定 ID（`StableIdCursor`），从 1 开始，不复用；0 是空值，不能确认战死。
归因仅在同一对局实例内匹配，跨局不继承；存档恢复沿用该局的对象和模块状态。若宿主改为复用 ID，
需先让事件和名册同时携带代次，再以句柄和代次联合匹配，单靠时间窗无法区分两代对象。

日志专用 `Killed` 和 `Birth` 按同一份完整类型表逐页绑定，独立于玩法统计的按需订阅。
当前引擎先投递事件再执行帧回调，积压事件可能延后。先到的战死保留最近 256 个句柄；
名册先报消失时，暂存原座位、行动槽、行动编号和价值，等待 2 帧。事件帧不得晚于消失帧，
避免把登车后才发生的战死倒算到登车时。采样离场同样延后 2 帧结清，保留首次观察帧。
超过等待期或确认缓存容量的事件不能保证回填；行动编号变化时报告 `SC life_error late_sortie`，不转记给新行动。

v2 本地块第 16–63 位留给族 one-hot，已用 44 位。新特征不能覆盖这些位置。下列旁路记录只在日志构建中输出，
不占用模型输入，也不改变 SC1 词表。

- `SC submit th f owner ty k ok` 记录生产决策、下单帧、所有者、类型、候选排名和 SDK 返回结果。生产的
  `tk.pick` 只表示买或存，`xp.k` 才是排名。提交成功不保证出厂。旧日志没有提交记录。
- `SC life birth f h owner ty factory` 按事件帧开始归因，工厂未知时为 0。`eval/botlog.py lifetimes` 按座位、所有者和类型
  关联上次同类出生以来唯一的成功下单，歧义或无单时 `th=null`。这是时间关联，不能证明取消或替代订单的因果关系。
- `SC life <原因> f h` 结清区间。仅 `killed` 记战损。乘车 `board` 和转移 `transfer` 有事件；
  其余离场按首次观察到的 `gone` 或 `offmap` 结清（512 槽，每帧检查 8 槽），不猜具体原因。局末和停机分别以
  `end`、`stopped` 截断。交战未闭合的预测仍按 §6 删失。
- `features.policy_samples` 输出完整决策中选中的一行及原始 `lp`，跳过下单失败。训练端
  `pipeline.propensity.log_weight` 在对数域计算 AWR 和可选 IPS 修正，即使排名超过 8 也用 `lp`。

## 7. API

**Rust**（`statecraft_core::botlog`，`no_std`、无分配、无依赖）：

```rust
use statecraft_core::botlog::{self, class, Cell, ContactWindow, EngOpen, Step, Who, Writer};

// 壳的状态里（crates/wasm 的 Slot）：一个 Writer，每个运行中的行动一个 ContactWindow
let mut w = Writer::new(class::ALL, botlog::DEFAULT_LINES_PER_FRAME);
let mut sink = |s: &str| log(s); // SDK 的 log
w.flush(frame, &mut sink);        // 每帧开头：补发待报的 gap 行
match win.sample(frame, contact, stride, u32::from(botlog::CONTACT_GAP_FRAMES)) {
    Step::Opened => {
        let who = units.iter().fold(Who::new(), |h, u| h.with(*u)).value();
        w.emit(frame, &EngOpen { eng, op, n, val, en, ev, at: Some(Cell { x, y }), who }, &mut sink);
    }
    Step::Closed(c) => { /* emit EngClose { dur: c.dur, ctc: c.ctc, end: EngEnd::Gap, .. } */ }
    Step::Reopened(c) => { /* emit EngClose for c (end=gap), then EngOpen with a new eng id */ }
    Step::Quiet | Step::Continued => {}
}
if w.enabled(class::LEARN) { /* 开了才去算特征 */ }
```

- 每种记录一个 `pub` 字段的结构体（`Hi Decision Think Candidate OpOpen OpClose Prediction Features EngOpen EngClose Fault Budget Gap CandForce Explore`），
  字段顺序就是行里的顺序；`Option<_>` 字段是可选字段。千分比用 `Permille`，坐标 `Cell`，哈希 `Hex32`，特征 `List::new(&[..])`，`xp` 的概率 `Probs::new(&[..])`（值超出 0..=`PROB_ONE` 返回 `None`）。
- `Writer::emit` 返回 `Sent`/`Off`（类别没开，不占序号）/`Dropped`（本帧满）。记录值越界（如 `Permille(1001)`、特征个数和组不符）
  时不发原行，改发 `err code=format at=log a=<记录序号> b=<字段序号>`。
- `format`/`format_vals` 只格式化；`parse` 解析行体（不含前缀）为 `Parsed`，`Parsed::format` 还原；`RECORDS`/`VOCABS`/`FEAT_ELEMENTS`
  是 schema；`write_schema` 生成 `log-format.schema.tsv`。

**Python**（`eval/botlog.py`，只用标准库）：`parse_body`、`format_rec`、`parse_module_log`、`read_run`（含 `pair.parse_log` 的
结果 `['end']`）、`engagements`、`operations`、`summarize`、`labels`；命令行见 §5、§6。

**车道文本行**（FASTTRACK D1/L2 之后的车道还没写成 SC1 记录）：`eval/botlog.py` 的 `LANES` 是它们的词表，每种行一条：行前缀、
所属 `fam`（上面的 SC1 词）、`act`（这行是什么：`cand` 候选、事件名、`status` 状态）、开头字段的顺序和类型（`i` 整数、`pt` 格
`x,y`、`s` 不含空格的文本）。现有种类：D3 `SC d3 cand|in|post|ready|arrive|repel|out|gone|clear` 和状态行 `SC d3 f=`（fam
`front`）；Y `SC aa f=`、`SC aa2 f=`、`SC aa tower`（`aa`）；M 状态行 `SC march f=`（`waypoint`）；T1 `SC air threat`（airtrace 构建）、
`SC air loss`、`SC air loss2`（`air`）；J 选址 `SC expand f=`（`site`）。`read_run` 把这些行解析进 `SeatLog.lanes`，读不出的进
`lane_bad`；`check` 报告车道行数和读不出的行（有就退出 1）；`lanes LOG... [--kind K]` 每行输出一个 JSON（file、seat、tick、kind、
fam、act、字段）。已知字段之后多出来的字段照样保留（猜类型），所以车道加字段不会让旧解析器报错；改已知字段的顺序或类型要同步
改 `LANES` 和 `eval/tests/test_botlog.py` 的样例。

## 8. 版本和改动规则

- schema 的唯一来源是 `crates/core/src/botlog.rs`。改完跑 `BOTLOG_BLESS=1 cargo test -p statecraft-core botlog` 重写
  `log-format.schema.tsv`，同一提交里改本文和样例；`scripts/check.sh` 会因 schema 文件过期失败。
- 只**加**记录类型或词，旧行仍然有效：版本不变（旧解析器会把新词报成不合格，升级解析器即可）。
- 改已有记录的字段（增删、换顺序、换类型或单位）、删词或改特征组元素：版本升为 `SC2`，并保留读 `SC1` 的能力直到旧日志不再需要。

## 9. 交给 W1（sc-port 第 5 步）

sc-port 在旧仓库（`statecraft-draft` 分支 `p0/sc-port`），可以用路径依赖直接用本 crate
（`statecraft-core = { path = "../../statecraft/crates/core" }`，core 无依赖、`no_std`），或按本文自己实现同样的行。
参照臂至少写 `core` 类：`hi`、`oo`/`oc`、`eo`/`ec`、`err`、`bud`、`gap`（T9 只要这些）；`decide`/`learn` 可不写。
对应关系建议：

- 一个行动 = 一个行动槽的一次出击（从出发到回到 `M_IDLE`），每次出击分配新 `op` 号；`fam` 用槽名映射：`home`→`defend`、
  `attack`→`main`、`harass`、`naval`，`emerg`、`reserve`、`sniper`、`push` 照用；`pool` 不是行动，不写。
- 接触采样在 `after_tactics` 里：本轮该槽 `kills_now`/`losses_now` 有增量，或 `can_hit` 意义下有敌方在射程内。
- `oc res`：到达并完成 → `done`；有过接触后按赔率撤退（`retreats` 加一）→ `retr`；未接触就撤（紧急回防）→ `rway`；
  行军超时或目标消失且从未接触 → `noc`；全灭 → `wiped`。`lo`/`ko` 用 `sortie_losses`/`sortie_kills`。
- squad 层（`squad::push`/`sniper`）自己的出击也按上面写，不能漏（`sc-port.md` 末节）。

## 10. 和 P0-TASKS / DESIGN 的差异

1. **160 的含义**：P0-TASKS S3 和 DESIGN §0.1 问 9 说 bot `log` "每行上限 160"。`bbc59d12b3` 的引擎实际是：只把**显示给玩家**的
   前 8 行截到 160 字符（含 `文件名 (seat N): ` 前缀），日志文件和 sim-bench 的 `module_log` 不截断（`SimHost::log`、
   `wasm-ext host::log` 只按字节收 op）。本格式按任务要求把**行体**限在 160 字节以内；带前缀后可能超过 160，只影响屏显。
2. **256 行是全模块共用、两次排空之间的总数**（不是每个 bot 每帧 256）；默认每 bot 每帧 31 行由此而来（8 × 31 = 248，留 8 行给其他模块和台词）。
3. **"core 里的行格式编码/解析器"**：Rust 侧做了编码和解析；sim-bench 输出的读取和统计放在 `eval/botlog.py`（与 `pair.py`
   同处），因为 T9 的验收在宿主上用 Python 跑。
4. **24 维特征**：日志记 9 组共 59 个原始量（§6），不是 24 维成品；克制矩阵按对方护甲构成压缩成 DPS 标量；24 维由训练端从原始量算出，这样改特征工程不用改 bot。
5. **格式化 op 未实测**：`LINE_OPS_ESTIMATE` 是估计值，见 §4。
6. **`pair.py` 未改**：`eval/botlog.py` 复用 `pair.parse_log`（局末行）和 `pair.kv`，没有再写一份；`pair.py` 本身不读 `module_log`
   和 `BOT_OPS`，需要时从 `botlog.read_run` 取。
