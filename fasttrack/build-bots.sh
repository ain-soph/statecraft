#!/bin/sh
# ft/main (FASTTRACK F2): builds the two sc-fast bots and copies them to
# $OUT (default ../out), updating only their own
# lines in $OUT/SHA256SUMS:
#   sc-fast.wasm      --features play: human play. Its module log (the
#                     chat) carries the banter lines only, no debug lines.
#   sc-fast-log.wasm  no features: every log line (SC1 core lines, status,
#                     per-type, banter with its trigger), for data
#                     collection and smoke runs.
# Both play the same game (the play build only skips the log work).
# Each file is checked with the new repo's engine-free bot load check
# (../scripts/check-wasm.py; CHECK_WASM overrides).
# SC_CARGO (default cargo) runs the builds, e.g. a wrapper that takes a
# shared build slot on a host other builds share.
set -eu
CARGO_CMD=${SC_CARGO:-cargo}
OUT=${OUT:-$(dirname "$0")/../out}
case "$OUT" in /*) ;; *) OUT="$PWD/$OUT" ;; esac
cd "$(dirname "$0")"
CHECK=${CHECK_WASM:-../scripts/check-wasm.py}
REL=wasm32-unknown-unknown/release/statecraft.wasm
mkdir -p "$OUT"
# Build id of the SC1 `hi` line: the source commit, so the same commit
# always gives the same bytes. A tree with uncommitted changes in what the
# build reads gets 00000000 (and a warning).
if [ -n "$(git status --porcelain --untracked-files=no -- src Cargo.toml Cargo.lock vendor ../.cargo)" ]; then
    echo "build-bots.sh: uncommitted changes, build id 00000000" >&2
    SC_PORT_BUILD=00000000
else
    SC_PORT_BUILD=$(git rev-parse --short=8 HEAD)
fi
export SC_PORT_BUILD
# One target directory per variant, so neither copies the other's artifact.
$CARGO_CMD build --target wasm32-unknown-unknown --locked --release --features play --target-dir target/sc-fast
cp "target/sc-fast/$REL" "$OUT/sc-fast.wasm.tmp"
$CARGO_CMD build --target wasm32-unknown-unknown --locked --release --target-dir target/sc-fast-log
cp "target/sc-fast-log/$REL" "$OUT/sc-fast-log.wasm.tmp"
for n in sc-fast sc-fast-log; do
    mv "$OUT/$n.wasm.tmp" "$OUT/$n.wasm"
done
python3 "$CHECK" "$OUT/sc-fast.wasm" "$OUT/sc-fast-log.wasm"
# Our two lines change in place (appended when missing); every other line
# stays as it is, in its order.
touch "$OUT/SHA256SUMS"
a=$(cd "$OUT" && shasum -a 256 sc-fast.wasm)
b=$(cd "$OUT" && shasum -a 256 sc-fast-log.wasm)
awk -v a="$a" -v b="$b" '
    $2 == "sc-fast.wasm" { if (!da) print a; da = 1; next }
    $2 == "sc-fast-log.wasm" { if (!db) print b; db = 1; next }
    { print }
    END { if (!da) print a; if (!db) print b }
' "$OUT/SHA256SUMS" > "$OUT/SHA256SUMS.tmp"
mv "$OUT/SHA256SUMS.tmp" "$OUT/SHA256SUMS"
(cd "$OUT" && ls -l sc-fast.wasm sc-fast-log.wasm && grep -E '  sc-fast(-log)?\.wasm$' SHA256SUMS)
