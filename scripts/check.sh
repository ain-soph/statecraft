#!/bin/sh
# Everything a commit must pass (AGENTS.md): host tests, eval/ tests, the core/SDK
# boundary, and every wasm build loadable as a bot (debug and release).
# Release artifacts land in $OUT (default out/).
set -eu
cd "$(dirname "$0")/.."

echo "== host tests"
${SC_CARGO:-cargo} test --workspace

echo "== eval/ unit tests (pair.py)"
python3 -m unittest discover -s eval/tests

echo "== train/ unit tests (train/.venv)"
if [ -x train/.venv/bin/python ]; then
    (cd train && .venv/bin/python -m pytest -q -p no:cacheprovider)
else
    echo "skipped: no train/.venv (setup in train/README.md)"
fi

echo "== statecraft-core stays SDK-free and no_std"
if cargo tree -p statecraft-core -e normal --target all | grep -q vera20k-sdk; then
    echo "FAIL: statecraft-core depends on vera20k-sdk" >&2
    exit 1
fi
grep -q '^#!\[cfg_attr(not(test), no_std)\]' crates/core/src/lib.rs || {
    echo "FAIL: crates/core/src/lib.rs lost #![cfg_attr(not(test), no_std)]" >&2
    exit 1
}

echo "== no per-package opt-level overrides (AGENTS.md section 1)"
if grep -n '^\[profile\.[a-z]*\.package\.' Cargo.toml crates/*/Cargo.toml probes/*/Cargo.toml; then
    echo "FAIL: [profile.*.package.*] overrides are not allowed; debug wasm loads at opt-level 1" >&2
    echo "      through the link arguments in .cargo/config.toml" >&2
    exit 1
fi

echo "== debug wasm build"
${SC_CARGO:-cargo} build --target wasm32-unknown-unknown --workspace
python3 scripts/check-wasm.py target/wasm32-unknown-unknown/debug/*.wasm

echo "== release wasm build -> ${OUT:-out}/"
scripts/build-wasm.sh

echo "== fasttrack host tests and release bots"
${SC_CARGO:-cargo} test --locked --manifest-path fasttrack/tests/host/Cargo.toml
${SC_CARGO:-cargo} test --locked --manifest-path fasttrack/src/banter/test/Cargo.toml
OUT="${OUT:-out}" fasttrack/build-bots.sh

echo "check.sh: all passed"
