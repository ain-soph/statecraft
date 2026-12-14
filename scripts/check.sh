#!/bin/sh
# Everything a commit must pass (AGENTS.md): host tests, eval/ tests, the core/SDK
# boundary, and every wasm build loadable as a bot (debug and release).
# Release artifacts land in $OUT (default out/).
set -eu
cd "$(dirname "$0")/.."

echo "== host tests"
cargo test --workspace

echo "== eval/ unit tests (pair.py)"
python3 -m unittest discover -s eval/tests

echo "== statecraft-core stays SDK-free and no_std"
if cargo tree -p statecraft-core -e normal --target all | grep -q vera20k-sdk; then
    echo "FAIL: statecraft-core depends on vera20k-sdk" >&2
    exit 1
fi
grep -q '^#!\[cfg_attr(not(test), no_std)\]' crates/core/src/lib.rs || {
    echo "FAIL: crates/core/src/lib.rs lost #![cfg_attr(not(test), no_std)]" >&2
    exit 1
}

echo "== debug wasm build"
cargo build --target wasm32-unknown-unknown --workspace
python3 scripts/check-wasm.py target/wasm32-unknown-unknown/debug/*.wasm

echo "== release wasm build -> ${OUT:-out}/"
scripts/build-wasm.sh

echo "check.sh: all passed"
