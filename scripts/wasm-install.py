#!/usr/bin/env python3
"""Copies the .wasm files a cargo build produced into OUT, checked.

Reads cargo's `--message-format=json` lines on stdin, takes every
compiler artifact ending in .wasm, checks it with check-wasm.py under its
output name (the library name with '_' turned into '-', so probe_empty.wasm
becomes probe-empty.wasm), copies the passing ones to OUT and updates
OUT/SHA256SUMS: one line per file; the line of a file written is replaced
where it stands, a new file's line goes at the end, other lines are kept
as they are (order included), so OUT may be a Bots folder shared with
other builds (rule: probes/README.md, "SHA256SUMS").

Usage: cargo build ... --message-format=json | wasm-install.py OUT
Exit 1 if any artifact fails its check (that one is not copied) or none
was built.
"""
import hashlib
import importlib.util
import json
import os
import shutil
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("check_wasm", os.path.join(HERE, "check-wasm.py"))
check_wasm = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check_wasm)


def main(out):
    built = []
    for line in sys.stdin:
        try:
            msg = json.loads(line)
        except ValueError:
            continue
        if msg.get("reason") == "compiler-artifact":
            built += [f for f in msg.get("filenames", []) if f.endswith(".wasm")]
    if not built:
        sys.exit("wasm-install: the build produced no .wasm")
    os.makedirs(out, exist_ok=True)
    sums_path = os.path.join(out, "SHA256SUMS")
    sums = {}  # name -> digest, in file order (dicts keep insertion order)
    if os.path.exists(sums_path):
        with open(sums_path) as f:
            for line in f:
                digest, _, name = line.rstrip("\n").partition("  ")
                if name:
                    # A duplicate name keeps its first place, the last digest.
                    sums[name] = digest
    failed = 0
    for src in sorted(set(built)):
        name = os.path.basename(src).replace("_", "-")
        errors = check_wasm.check(src, name)
        if errors:
            failed += 1
            for e in errors:
                print("FAIL %s: %s" % (name, e))
            continue
        dst = os.path.join(out, name)
        shutil.copyfile(src, dst)
        with open(dst, "rb") as f:
            sums[name] = hashlib.sha256(f.read()).hexdigest()
        print("ok   %s (%d bytes)" % (dst, os.path.getsize(dst)))
    with open(sums_path, "w") as f:
        for name in sums:
            f.write("%s  %s\n" % (sums[name], name))
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    main(sys.argv[1])
