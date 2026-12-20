# T18 金向量 v1（`golden/t18-v1`）

DECISION.md v2 §5.1 的 T18 / X9 标准答案，由 Python 整数 oracle（`train/intref.py`）生成。种子 20261214，10,000 行
（`w8a8_k200000` 是 4,096 行，包和输入由下文"K=200,000 生成器"给出，别的实现可以照着逐字节复现）。包的字节布局是**草案**（`~/workspace/new-ai/gpu-infer/PACKAGE-LAYOUT-draft.md`，
`train/package.py`），等三方内核审阅轮确认；布局一改，这里的包和摘要全部重生成（目录名升版本）。

## 怎么重生成

```sh
cd train
P=$HOME/workspace/new-ai/runs/p0/t18        # 大文件（输入）不进 git
.venv/bin/python export.py --suite t18 --seed 20261214 --rows 10000 --out "$P"
.venv/bin/python intref.py --suite "$P" --batch 1,3,64,1000,4096 --order both > oracle.tsv
.venv/bin/python t18.py golden --suite "$P" --out golden/t18-v1     # 本目录（README 手写，不覆盖）
.venv/bin/python -m pytest -q tests/test_t18.py                       # 本目录和当前 oracle 一致
```

在 Studio CPU 上整套约 1 分钟，不用 GPU。

## 文件

| 文件 | 内容 |
| --- | --- |
| `suite.json` | 每个正例包的行数、输入 dtype 和宽度、输出行字节数、各输出的 (位宽, 宽度)、逐算子的 tier（`i32`/`segmented`）；每个负例包期望的拒绝原因 |
| `SHA256SUMS` | 整个套件目录（`$P`）里每个文件的 sha256：包 `*.scim`、输入 `*.in`、固定排列 `perm-*.u32`、负例 `neg/*.scim`、`suite.json`；另加每个包的 oracle 输出 `*.out`（原序，全部行） |
| `oracle.tsv` | §5.1 行格式：`<包> <batch> <顺序> <请求后端> <actual_backend> <dot变体> <sha256>`。oracle 的后端列写 `oracle`，dot 变体写 `-`。sha256 是输出字节（打乱顺序时先按逆排列还原）的摘要，所以同一个包的每一行相同，等于 `SHA256SUMS` 里的 `<包>.out` |
| `layers.tsv` | 逐层摘要：`<包> <值编号> <算子> <算子名> <sha256>`，该算子输出值在全部行（原序）上的字节摘要，用来找第一个不同的层 |
| `negatives.tsv` | 负例包：`<名字> <期望原因> <加载器实际报错>` |
| `raw/<包>.scim` | 64 KiB 以内的正例包原始字节（`small`、`mid`、`w8a8_k67`、`edge`、`w8a16_k4099`） |
| `raw/<包>.head64.in`、`.head64.out` | 输入行不超过 256 字节的包，前 64 行输入和对应输出的原始字节（前几十行就是边界行，见下） |
| `raw/neg/*.scim` | 全部负例包的原始字节 |
| `ops/requant.tsv` | 重缩放单元向量 `acc M n out_bits y`：i32::MIN、i32::MAX、宽累加值（到 2^41）、正负精确平局、n=1 和 n=62、M=1（n=62）、恒等缩放、饱和；每行都和 `intref.requant_digits`（§2.4.3 的四数位写法，含宽幅值先饱和）对过 |
| `ops/div_trunc.tsv` | `a b q`，`div-trunc`，含负分子、i32::MIN |
| `ops/isqrt.tsv` | `v isqrt(v)`：0..1023、所有 k²−1/k²/k²+1（k ≤ 255）、65000..65535（LayerNorm 定义域到 65,026） |
| `RAW-SHA256SUMS` | `raw/` 和 `ops/` 下每个文件的 sha256 |

文件格式：输入 `*.in` 按行优先、小端、包的输入 dtype（i8 或 i16）；输出每行依次是各个输出值，每个值按自己的 dtype 小端；
`perm-<行数>.u32` 是小端 u32，打乱顺序的第 i 行是原序第 `perm[i]` 行。

## K=200,000 生成器（`w8a8_k200000` 的包和输入）

`w8a8_k200000` 的包约 800 KB、输入 819 MB，都不进 `raw/`。它们由下面的生成器决定，别的实现（如 Rust 测试）照着写，
自己构包、生成 4,096 行输入、跑自己的内核，再和 `SHA256SUMS` 里的 `w8a8_k200000.scim`、`.in`、`.out` 三个 sha 比。
其余 5 个包仍用 numpy 生成器（PCG64），原始字节在 `raw/`。代码在 `t18.py`（`sm_*`、`build_w8a8_k200000`、
`k200000_random_rows`），测试 `tests/test_t18.py::test_k200000_generator_matches_the_spec` 用标量实现逐条核对。

所有运算是 u64，`+`、`*` 取模 2^64（Rust `wrapping_add`/`wrapping_mul`），`>>` 是逻辑右移，`%` 是 u64 取余。

```text
GAMMA = 0x9E3779B97F4A7C15;  MUL1 = 0xBF58476D1CE4E5B9;  MUL2 = 0x94D049BB133111EB

mix(z):   z = (z ^ (z >> 30)) * MUL1
          z = (z ^ (z >> 27)) * MUL2
          return z ^ (z >> 31)

draw(s0, j) = mix(s0 + (j + 1) * GAMMA)          # 流的第 j 个输出（j 从 0 起），即标准 SplitMix64 第 j+1 次 next()
i8(d)       = (d >> 56) 当作补码字节（u8 → i8），范围 [-128, 127]

state0(tag) = 20261214 ^ u64_le(sha256(tag 的 UTF-8 字节)[0..8])
  包流   tag = "w8a8_k200000"        s0P = 0x4D4F2A9F93BB3E3D
  输入流 tag = "input:w8a8_k200000"  s0I = 0xBED9263DB1A89148
```

标准 SplitMix64 自检：`s0 = 0` 时 `draw(0, 0..2)` = `e220a8397b1dcdaf`、`6e789e6aa1b965f4`、`06c45d188009454f`。

**包**（一个 Linear 层，名字 `k200000`，W8A8，输入 i8 × 200,000、刻度 1/64，输出 i16 × 4，分段长 65,536，
权重刻度每通道 0.01 (f32)；字节布局按 `package.py`）：

```text
K = 200000, C = 4, 权重 w[c][k]（i8），偏置 b[c]（i32）
w[0][k] = -128
w[1][k] = 127 (k < 132104)，0 (k >= 132104)
w[2][k] = 127 若 (k / 65536) 为偶数，否则 -127      # 整数除法：段 0、2 为 +127，段 1、3 为 -127
w[3][k] = i8(draw(s0P, k))                          # k = 0 .. 199999
b = [0, -1024, (draw(s0P, 200000) >> 43) - 2^20, (draw(s0P, 200001) >> 43) - 2^20]   # 后两个在 [-2^20, 2^20)
(M, n) = [(32768, 33), (32768, 32), (32768, 32), (56195, 24)]                     # 常数
```

（M,n）就是 `quantize_multiplier` 对 2^-18、2^-17、2^-17 和 `_dot_scale(200000, 8, 16)` ≈ 0.0033495 的结果，
测试里核对过；Rust 侧直接用这四对常数。偏置结果是 `[0, -1024, -209999, -670478]`。

**输入**（4,096 行，每行 200,000 个 i8，行优先写进 `.in`）：前 19 行是边界行，后 4,077 行是随机行。

```text
lo = -128, hi = 127
边界行（依次）：
  0  全 0            1  全 lo           2  全 hi           3  全 -hi
  4  k 偶数 lo、奇数 hi                  5  k 偶数 hi、奇数 lo
  6  全 5            7  全 -3           8  x[k] = (k % 7) - 3
  9  x[0] = lo，其余 0                   10 x[K-1] = hi，其余 0
  11 + 2c, c = 0..3：x[k] = hi 若 w[c][k] >= 0 否则 lo     # 通道 c 最大正累加值
  12 + 2c, c = 0..3：x[k] = lo 若 w[c][k] >= 0 否则 hi     # 最大负累加值
随机行 r = 0 .. 4076（文件第 19 + r 行）：
  base = r * 200001
  sel  = draw(s0I, base)
  若 sel % 10 == 0（小值行，约 10%）： x[k] = ((draw(s0I, base + 1 + k) >> 32) % 17) - 8   # [-8, 8]
  否则：                              x[k] = i8(draw(s0I, base + 1 + k))
  k = 0 .. 199999；每个随机行固定用 200,001 个输出，和是不是小值行无关
```

固定排列 `perm-4096.u32`（只给打乱顺序的那几行 oracle 用）仍由 numpy 生成；`.out` 是原序输出，比 sha 用不到它。

Python 侧复核（不跑整套）：`.venv/bin/python -m pytest -q tests/test_t18.py -k "splitmix or k200000"` 检查包的 sha、
整份输入的 sha（分块生成，几秒）；输出 sha 要跑 oracle：`export.py --suite t18 ... --out "$P"` 后
`t18.py golden --suite "$P" --out <目录>`，看 `SHA256SUMS` 的 `w8a8_k200000.out` 行。

## 和 §5.1 的对应

| §5.1 条目 | 这里的文件或用例 |
| --- | --- |
| 正例包 · 小（`24→64→64→4`，W8A8 加 ReLU） | `small`：三层 W8A8，两层后接 ReLU，输出头 i16 |
| 正例包 · 中（W8A16 输出头、`LUT_i8`、`Softmax_int`、`LayerNorm_int`；编排者建议的补层） | `mid`：`LayerNorm_int`（γ 含 −32768 和 32767，β 有 2^30、−2^30、2^30−1 三个通道）→ W8A8 → ReLU → **W8A16 输出头** → `Softmax_int` i16 输入 **ds=4**；另一支 `Softmax_int` i8 输入 **ds=0**；`LUT_i8`（GELU 表）→ `ResAdd` → `MaskedSum`（8 项 × 8 维，掩码取输入第 56–63 列）；**非分段单刻度 i32 logits 头**；`Concat`。四个输出：Concat(i16×40)、Softmax i8 支(i16×64)、i32 头(i32×6)、W8A16 头(i16×32) |
| 长点积 · W8A16 K=4,099 | `w8a16_k4099`：每段 256 项，16 段加 3 项尾段（`K%4=3`）。通道 0 权重全 −128，全 −32768 行每段正好 2^30（段界）；通道 1 前半 +127、后半 −127（段间抵消）；通道 3 偏置 i32::MIN |
| 长点积 · W8A8 K=200,000 | `w8a8_k200000`：每段 65,536 项，3 段加 3,392 项尾段。全 −128 行：通道 0 宽累加值 3,276,800,000（> 2^31，测宽重缩放）；通道 1 正好 i32::MIN（132,104 个 127 加偏置 −1,024）；通道 2 按段交替 ±127（段间抵消） |
| GPU 尾项 · 非分段 W8A8 K=67 | `w8a8_k67`：i32 快路径，尾 3 项权重非零；全 −128 行通道 0 累加值正好 i32::MAX、通道 1 正好 −i32::MAX（快路径上界） |
| 大包（约 1,000 万参数）、T19 规模包 | **没有生成**（不在本次任务清单里，见"待确认"） |
| 负例包 · 超上界 | `neg/over_bound`：W8A16 K=512、权重全 127、偏置 2^24 声明走 i32 快路径。按 `A_max`=32768 上界是 2^31（拒绝）；Q1 旧代码按 32767 算是 2,147,418,624（误放行） |
| 负例包 · 非规范 (M,n) | `neg/noncanonical_mn`：`small` 的一个通道改成 M=16384、n 减一（同一刻度的非规范写法） |
| 负例包 · 移位越界 | `neg/shift_range`：n=63 |
| 负例包 · 文件截断 | `neg/truncated`：`small.scim` 去掉最后 7 字节 |
| 负例包 · `\|β\| > 2^30` | `neg/ln_beta`：`mid` 的 β 通道 5 改成 2^30+1 |
| 负例包 · `ds` 违规 | `neg/softmax_ds_i8`（i8 输入 ds=1）、`neg/softmax_ds_i16`（i16 输入 ds=9） |
| 负例包 · 分段或多刻度的 i32 头 | `neg/i32_head_segmented`（W8A16 K=600 i32 头声明分段）、`neg/i32_head_multiscale`（`mid` 的 i32 头带 6 个逐通道刻度） |
| 输入 10,000 行，种子 20261214 | 每个包的 `<包>.in`；前面是边界行，后面是随机行（90% 全范围均匀，10% 落在 [−8, 8]）。`w8a8_k200000` 是 4,096 行，随机行来自下文的 SplitMix64 生成器 |
| 边界输入 · 全 0、全 −128、int8/int16 极值 | 每个包输入的前几行：全 0、全最小值（−128 / −32768）、全最大值、全 −127/−32767、最小最大交替（两种相位）、单个最小值、单个最大值、第一层前 4 个通道的最坏正负符号行 |
| 边界输入 · 常量行（`var=0`、`σ=1`） | 全 5、全 −3 两行（`mid` 的 LayerNorm 在这两行上输出 requant(β)） |
| 边界输入 · `acc = i32::MIN` | `w8a8_k200000` 通道 1 的全 −128 行；`ops/requant.tsv` |
| 边界输入 · 正负精确平局 | `edge` 包（M=32768,n=16 和 M=32769,n=1 两个通道，输入 x0 穷举 −128..127）；`ops/requant.tsv` 的平局行 |
| 边界输入 · 移位量 n=1 和 n=62 | `edge` 包（n=1；n=62 时 M=65535 和 M=1）；`ops/requant.tsv` |
| 边界输入 · 上界附近（i32 快路径界、段界 2^30、各归约） | 快路径界：`w8a8_k67` 通道 0/1；段界：`w8a16_k4099` 通道 0；LayerNorm \|β\| 到 2^30：`mid`；Softmax 的 i16 差值 65,535 被 `>>ds` 后夹到 255：`mid` 的交替行；ResAdd 两边 −128：`mid` |
| 边界输入 · 输出饱和到 ±127/±32767 | `edge`：i16 输出 −32768→−32767、+32768→+32767（最后三个通道），i8 输出 −128→−127（`edge_i8`）；全最大值行在各包都饱和 |
| 边界输入 · 跨字进位、负分子除法、`isqrt(k²±1)` | `ops/requant.tsv`（随机宽值覆盖 16 位数位进位）、`ops/div_trunc.tsv`、`ops/isqrt.tsv`；LayerNorm 的负 `c·γ` 在 `mid` 的随机行里 |
| 矩阵 · batch 1、3、64、1000、4096 × 原序和打乱 | `oracle.tsv` 每个包 10 行（`--order both`）；打乱用 `perm-<行数>.u32` |
| 矩阵 · dot packed/unpacked | oracle 没有这一维（列写 `-`），由 I2 的运行器各跑一遍 |

`edge` 包不在 §5.1 的包清单里，是为了在包一级覆盖"正负平局、n=1、n=62、饱和边界"另加的（`requant` 的单元向量另在 `ops/`）。

## 待确认（交编排者或三方）

1. **K=200,000 的行数**：编排者定为 4,096 行（819 MB；10,000 行时约 2 GB），batch 4096 在这个包上只有一批。
2. **大包（约 1,000 万参数）和四个 T19 规模包**没有生成。
3. 包布局是草案；`MaskedSum` 的输出段（这里按层一组 (M,n) 重缩放到 i8/i16）和掩码语义（非零即选中）是 §2 没写的地方，见布局草案的"待审"一节。
