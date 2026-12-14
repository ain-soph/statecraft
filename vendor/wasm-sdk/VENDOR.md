# vendor/wasm-sdk

VERA20K 的 Rust SDK，原样拷贝，没有任何改动。

| 项 | 值 |
| --- | --- |
| 来源仓库 | https://github.com/YuriPlanet/wasm-sdk |
| 提交 | `7245c9837546a6ce2ca43616c44777777214ca40`（`7245c98`，Merge pull request #8，2026-12-10） |
| 拷贝的路径 | `rust/vera20k-sdk/`（`Cargo.toml`、`src/*.rs`）、`LICENSE`（MIT） |
| 拷贝方式 | `git -C <wasm-sdk 克隆> archive 7245c98 rust/vera20k-sdk LICENSE \| tar -x -C vendor/wasm-sdk` |
| 本地克隆 | `~/workspace/ai-prep-20261213/build-tp/wasm-sdk` |

为什么 vendored 而不是 git 依赖：本地 worker 没有网络，离线构建要可复现（P0-TASKS R2）。

规则：
- 不在这里改 SDK。需要的改动先进 SDK 上游（或另开 fork），再整体换一个提交号重新拷贝，同时更新本表和 `PROVENANCE.md`。
- 换提交号的核对：`diff -r <(克隆在新提交的 rust/vera20k-sdk) vendor/wasm-sdk/rust/vera20k-sdk` 为空。
- workspace 的 `exclude = ["vendor"]` 让它不进 `cargo test`；只作为 `statecraft-wasm` 和探针在 wasm32 下的依赖。
