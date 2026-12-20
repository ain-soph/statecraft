#!/bin/sh
# Builds the workspace's cdylib crates for wasm32-unknown-unknown (release),
# checks each against the engine's bot load rules (scripts/check-wasm.py)
# and copies it to $OUT (default out/) with $OUT/SHA256SUMS updated.
# Output names: the library name with '_' -> '-' (statecraft.wasm,
# probe-empty.wasm, ...).
#
# Usage: scripts/build-wasm.sh [cargo build selection, default --workspace]
#   OUT=../new-ai/bots scripts/build-wasm.sh -p probe-empty
# SC_CARGO (default cargo) runs the build, e.g. a wrapper that takes a
# shared build slot on a host other builds share.
set -eu
cd "$(dirname "$0")/.."
OUT=${OUT:-out}
if [ $# -eq 0 ]; then
    set -- --workspace
fi
json=$(mktemp "${TMPDIR:-/tmp}/build-wasm.XXXXXX")
trap 'rm -f "$json"' EXIT
${SC_CARGO:-cargo} build --release --target wasm32-unknown-unknown \
    --message-format=json-render-diagnostics "$@" > "$json"
python3 scripts/wasm-install.py "$OUT" < "$json"
