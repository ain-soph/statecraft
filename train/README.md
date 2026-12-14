# train/：QAT 训练、导出和整数参考实现

DESIGN v1.1 §2.3"训练与导出包"、§4.4（QAT、导出门）、§4.5（整数规格）；任务 P0-TASKS Q1。Python，**不进 wasm、
不进引擎**，`crates/core` 不依赖它。

现在是 Q1 第一部分（Q1a）：G0（`~/workspace/new-ai/gpu-infer/`）还没定稿，算子细节和模型包格式会被它改。已在 DESIGN
写死的部分已实现，G0 要定的地方是参数或桩，代码里统一标 `TODO(G0)`（`grep -rn "TODO(G0)" train --include=*.py`）。

## 结构

| 路径 | 内容 |
| --- | --- |
| `intref.py` | 整数参考实现（"标准答案"）：numpy int64 逐元素，每个操作数和中间值先查宽度再算（numpy 溢出会静默回绕）。除法（`div_trunc`/`div_floor`，不用 numpy 的 `//`）、`round_shift`（移位量 [1, 62]）、`requant`（int32 乘数，int64 乘积）、`saturate`、`linear`（W8A8/W8A16 → int32，按"Σ\|x\|\|w\| + \|b\|"见证值检查所有求和顺序的部分和）、`isqrt`（固定迭代牛顿法，迭代次数由 `isqrt_iters` 证明）、归一化的 `mean_var`/`normalize`（σ=0 行）、内存里的 `IntGraph` |
| `bounds.py` | 导出时的上界证明：逐输出通道的点积上界、再缩放乘积 + 舍入加数的 int64 上界、移位量和乘数范围；`quantize_multiplier`（实数刻度 → (M, n)，精确有理数） |
| `export.py` | QAT 模型（`QLinear`/`ReLU` 链）→ `IntGraph` + 证明记录，证明不过就拒绝（`BoundError`）；`write_package` 是桩 |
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

Surface 的 venv、包装器和规则见 `~/workspace/new-ai/runs/q0/SURFACE.md`。入口是
`python <仓库>\train\run_train.py --config <配置> [--set key=value ...]`，退出码 0 = 完成、75 = STOP。循环按 `sctrain`
约定写：从建数据到最终保存在一个 `try/except KeyboardInterrupt` 里；`optimizer.step()` 是节流点，梯度累积时每个
micro-batch、评估每批都调 `gpu_tick()`；STOP 时有未保存的进度就先存检查点再以 75 退出；重启自动从最新检查点续训，
批次只取决于 (seed, step)，所以续训和不中断的一次逐位相同（`tests/test_pipeline.py` 验证）。`ckpt_dir` 必须在
`C:\work\statecraft-train\` 下（`sctrain` 的规则）。

## 整数规格的当前取值（DESIGN §4.5 底稿；G0 会改）

| 项 | 当前实现 | 出处 |
| --- | --- | --- |
| 除法 | 向零截断：\|a\| // b 再补符号；除数必须 > 0；另有 `div_floor` | `intref.DIV_MODE` |
| 再缩放 | `saturate(round_shift(acc × M, n))`，M 为 int32 且 > 0，乘积 int64；`round_shift(x, n) = (x + 2^(n−1)) >> n`（算术右移，负数同式，即"半数向 +∞"） | `intref.requant` |
| 移位量 | n ∈ [1, 62]，越界报错 | `intref.SHIFT_MIN/MAX` |
| 饱和范围 | 对称窄范围 ±127 / ±32767（fake-quant 训练用同一范围） | `intref.NARROW`、`qat.QMAX` |
| 点积 | int32 累加；见证值 Σ\|x\|\|w\| + \|b\| ≤ 2^31 − 1 才算，否则报"需要分段" | `intref.linear` |
| 乘数 | M ∈ [2^30, 2^31)，四舍五入（半数向上），进位时 M 归一、n 减一 | `bounds.quantize_multiplier` |
| 整数开方 | x0 = 2^⌈bitlen/2⌉，固定 `isqrt_iters(62)` = 6 次 `x = max(1, min(x, (x + n // x) >> 1))`，n = 0 → 0 | `intref.isqrt` |
| 激活刻度 | 按张量；float32 | `qat.ActQuant` |
