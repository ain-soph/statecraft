# train/：QAT 训练、导出和整数参考实现

DESIGN v1.1 §2.3"训练与导出包"、§4.4（QAT、导出门）、§4.5（整数规格）；任务 P0-TASKS Q1。Python，**不进 wasm、
不进引擎**，`crates/core` 不依赖它。

Q1c 的 CPU 路径在 `build_mlp` 冻结观察器并开启量化后生效。每个 QLinear 用 int64 累加，
按规范 M/2^n 重缩放，反向沿浮点代理传梯度。校准期间仍用浮点，已有 checkpoint 格式不变。
手工串联隐藏层时要用 `qat.layers.QSequential` 传下层输入刻度。
`IntGELU`（i8 LUT）、`IntSoftmax`、`IntLayerNorm` 接收以整数为单位的浮点张量，
用 `integer_op()` 接入整数图，输出位宽见各层定义。`export_sequential` 只处理 MLP。

在 train/ 下运行 `.venv/bin/python scale_packages.py /tmp/scale` 生成 T18 大包和四档 T19 单层包，
用 `(cd /tmp/scale && shasum -a 256 -c -) < golden/scale.sha256` 核对。
`.venv/bin/python compare.py expected.out actual.out --bits 16` 比较小端有符号整数，首个差异下标从 0 开始。

## 结构

| 路径 | 内容 |
| --- | --- |
| `intref.py` | 整数参考实现（"标准答案"）：numpy int64，每个操作数和中间值先查宽度再算。输入按 dtype 全范围（`in_lim`，`A_max`=128/32768），输出饱和窄对称（`sat_lim`，±127/±32767），两者分开；`div_trunc`（只做无符号除法 `udiv`）；宽域重缩放 `requant`（u16 M、n∈[1,62]、规范形、符号—幅值、中间值 <2^62）和 WGSL 四数位版 `requant_digits`；`linear`（i32 快路径）、`linear_segmented`（`acc-segmented`）；按位试根 `isqrt`；`layernorm`、`softmax`（`ds`）、`lut_i8`、`resadd`、`masked_sum`、`embedding`；SSA 图 `IntGraph`（`ops-full-v1`）；`--suite` 命令行出 `oracle.tsv` |
| `bounds.py` | 上界证明（导出器和加载器共用）：`prove_linear` 三档（i32 快路径 / 分段 / 拒绝），LayerNorm（和、平方和、isqrt 迭代值、\|c·γ\|、\|β\|、\|z\|）、Softmax（D、`ds`、`lut[0]`、分母、分子）、MaskedSum、ResAdd、重缩放乘积；`quantize_multiplier`（实数刻度 → 规范 (M, n)） |
| `package.py` | 模型包字节布局（草案）：`write_package` 导出时证明不过就拒绝，`read_package` 加载时严格解析、重算全部证明并和包里的记录逐项对账 |
| `t18.py` | T18 套件：正例包（small、mid、W8A16 K=4,099、W8A8 K=200,000、W8A8 K=67、edge）、负例包、输入行、固定排列、oracle 表、单元向量；`t18.py golden` 生成 `golden/t18-v1` |
| `golden/t18-v1/` | 提交在仓库里的 T18 金向量（sha256 清单、oracle 表、逐层摘要、小包原始字节、单元向量），说明见其 README |
| `export.py` | QAT 模型（`QLinear`/`ReLU` 链）→ `IntGraph` + 证明记录，超 i32 快路径的层自动分段，证明不过就拒绝；`layer_agreement` 逐层核对重缩放；`write_package`；`--suite t18` |
| `qat/` | fake-quant：权重按输出通道对称 int8；激活按张量对称 int8/int16；舍入 floor(x + 0.5)（与 `round_shift` 一致）；直通估计（激活带截断）；观察器 `ema`/`max`/`lsq`，`freeze()`；`QLinear`、`build_mlp`、`set_fake_quant`、`freeze_observers` |
| `pipeline/` | 训练骨架：`config.py`（TOML，未知键报错）、`data.py`（数据源、按组哈希切分、只依赖 (seed, step) 的批采样）、`ckpt.py`（Surface 上用 `sctrain`，别处用同名同格式的本地替身）、`loop.py`（训练循环） |
| `run_train.py` | 从任意工作目录启动（Surface 包装器作业用） |
| `configs/smoke.toml` | 随机数据冒烟配置（CPU 约 1 秒） |
| `tests/` | pytest；`tests/run_mutants.py` 是整数函数的变异检查（不被 pytest 收集） |

## 环境（Studio，CPU）

```sh
cd train
uv venv .venv --python 3.12
uv pip install --python .venv/bin/python torch numpy pytest     # torch 2.15.0 CPU，numpy 2.5.5（与 Surface 同版本）
.venv/bin/python -m pytest -q                                   # 单元测试
.venv/bin/python tests/run_mutants.py                           # 变异检查：每个变异体都必须让测试失败
.venv/bin/python -m pipeline.loop --config configs/smoke.toml   # 冒烟训练 + 导出检查
```

`.venv/` 不进 git。本目录不用 GPU，也不需要 gpu-lock。

## 在 Surface 上跑（P1 起；本次没有在 Surface 上跑）

Surface 的 venv、包装器和规则见 Surface 运行规范 `SURFACE.md`（不在本仓库）。入口是
`python <仓库>\train\run_train.py --config <配置> [--set key=value ...]`，退出码 0 = 完成、75 = STOP。循环按 `sctrain`
约定写：从建数据到最终保存在一个 `try/except KeyboardInterrupt` 里；`optimizer.step()` 是节流点，梯度累积时每个
micro-batch、评估每批都调 `gpu_tick()`；STOP 时有未保存的进度就先存检查点再以 75 退出；重启自动从最新检查点续训，
批次只取决于 (seed, step)，所以续训和不中断的一次逐位相同（`tests/test_pipeline.py` 验证）。`ckpt_dir` 必须在
`C:\work\statecraft-train\` 下（`sctrain` 的规则）。

## 整数规格的取值（G0 定稿，DECISION.md v2 §2.4）

| 项 | 实现 | 出处 |
| --- | --- | --- |
| 输入范围 | dtype 全范围，−128、−32768 合法；证明里 `A_max` = 128、32768 | `intref.in_lim`、`a_max`（`amax-dtype-full`） |
| 输出饱和 | 重缩放和 ResAdd 饱和到 ±127、±32767 | `intref.sat_lim`、`qat.QMAX`（`sat-narrow-symmetric`） |
| 除法 | `sign(a)·(\|a\|/b)`，只有无符号除法 | `intref.div_trunc`、`udiv`（`div-trunc`） |
| 重缩放 | M∈[1,65535]、n∈[1,62]，拒绝 M<32768 且 n<62；`(a·M + 2^(n−1) − [acc<0]) >> n`，平局向 +∞；输出只到 i8/i16，i32 头绕过（不分段、单一刻度） | `intref.requant`（`requant-wide-domain`、`requant-out-i8-i16`） |
| 点积 | i32 快路径：每行 Σ\|w\|·A_max + \|b\| ≤ 2^31−1；否则分段：K ≤ 262,144，段长 A8 ≤ 65,536、A16 ≤ 256，段内 i32，段间精确宽加，偏置只加一次 | `intref.linear`、`linear_segmented`、`bounds.prove_linear`（`acc-segmented`） |
| 整数开方 | `floor(sqrt(v))`，按位试根 8 步，v < 2^16 | `intref.isqrt` |
| LayerNorm | 输入 i8，1≤D≤4096，σ = isqrt(var+1)，\|β\| ≤ 2^30，每层一组 (M,n) | `intref.layernorm` |
| Softmax | u16 表，`lut[0]` ≥ 1，i8 输入 ds=0、i16 输入 ds∈[0,8]，输出 i16、刻度 1/32767 | `intref.softmax`（`softmax-ds-shift`） |
| 激活刻度 | 按张量；float32 | `qat.ActQuant` |

冻结后按导出刻度模拟重缩放，测试要求逐层和端到端均为 0 LSB。输入量化仍采用窄对称范围，
推理包另接受原始全范围输入（例如 i8 的 −128）。

## 测试

`tests/` 共 153 项（pytest 约 6 秒）；`tests/run_mutants.py` 有 52 个变异体（全范围改回窄范围、去掉 \|β\| 检查、除法改成
floor、去掉规范形检查、i32 头放行分段等），要求全部被测试杀死；文件头列了刻意不收的等价变异体。

## 契约 2 实体编码器

`qat.attention.EntityEncoder` 接收按行展开的整数 token 和尾部有效位，零表示无效。
默认两层、单头、4 个 token、每个 64 个 i8。投影权重刻度固定为 1/16，激活刻度为 1。
输出按行先写 256 个 i8，再写末层 4×4 注意力概率（小端 i16，刻度 1/32767）。
在 train 目录用 CPU 生成与 fasttrack 的 `entity` 特性配套的样例包和预期结果：

```python
from pathlib import Path
import torch
import export
from qat.attention import EntityEncoder

torch.manual_seed(23)
model = EntityEncoder()
rows = torch.tensor([[i % 31 - 15 for i in range(256)] + [1, 1, 0, 1]])
opt = torch.optim.SGD(model.parameters(), lr=.01)
model(rows)[:, :256].square().mean().backward()
opt.step()
graph, _ = export.export_encoder(model)
export.write_package(graph, "entity.scim")
out = graph.run(rows.numpy())
assert (model(rows).detach().numpy() == out).all()
Path("entity.out").write_bytes(graph.output_bytes(out))
```

`entity` 构建使用 vera:sim@1.2，启动时必须绑定同名模型。保持 model_mode > 0，
首帧提交上述合成行，F+2 取回。日志版的 `SC entity bytes` 每行先给块号，再给 32 个十进制字节。
按块号拼接后与 entity.out 比较。该探针只验证接口，结果不参与决策。
原 `infer` 构建仍用 1.1 和三个契约 1 可选槽。
