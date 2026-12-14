"""Mutation check of the integer functions: each mutant must make the test suite fail.

    cd train && .venv/bin/python tests/run_mutants.py        # exit 0 = every mutant killed

Copies train/ (without .venv) to a temp dir per mutant, applies one textual change, runs pytest there.
Not collected by pytest (no test_ prefix)."""
import os
import shutil
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# (name, file, exact old text, new text)
MUTANTS = [
    ("div_trunc uses numpy floor //", "intref.py",
     "    q = np.abs(a) // b            # both operands non-negative here: floor == trunc\n    return np.where(a < 0, -q, q)",
     "    return a // b"),
    ("div_floor forgets the remainder step", "intref.py",
     "    return np.where(a < 0, -q - (r != 0), q)\n\n\ndef div(", "    return np.where(a < 0, -q, q)\n\n\ndef div("),
    ("round_shift drops the rounding half", "intref.py", "    s = x + half\n", "    s = x\n"),
    ("round_shift truncates negatives", "intref.py",
     "    return np.where(s < 0, -q - (r != 0), q)\n\n\ndef saturate", "    return np.where(s < 0, -q, q)\n\n\ndef saturate"),
    ("shift range accepts 63", "intref.py", "if ((n < SHIFT_MIN) | (n > SHIFT_MAX)).any():",
     "if ((n < SHIFT_MIN) | (n > SHIFT_MAX + 1)).any():"),
    ("round_shift overflow guard off by one", "intref.py", "if (x > INT64_MAX - half).any():",
     "if (x > INT64_MAX - half + 1).any():"),
    ("saturate ignores the narrow range", "intref.py", "return (lo + 1, hi) if narrow else (lo, hi)", "return (lo, hi)"),
    ("requant accepts M = 0", "intref.py", "if (M <= 0).any():\n        raise IntSpecError(\"requant",
     "if (M < 0).any():\n        raise IntSpecError(\"requant"),
    ("linear checks only the final accumulator", "intref.py",
     "witness = np.abs(x) @ np.abs(w).T + np.abs(bias)", "witness = np.abs(x @ w.T + bias)"),
    ("linear bound off by one", "intref.py", "if (witness > hi).any():", "if (witness > hi + 1).any():"),
    ("isqrt without the min (plain Newton)", "intref.py", "x = np.maximum(np.minimum(x, nx), 1)", "x = np.maximum(nx, 1)"),
    ("isqrt one iteration short", "intref.py", "    return k + 1\n", "    return k\n"),
    ("isqrt initial guess too small", "intref.py", "x = np.left_shift(np.int64(1), (bl + 1) // 2)",
     "x = np.left_shift(np.int64(1), bl // 2)"),
    ("normalize ignores the sigma floor", "intref.py", "        sigma = np.maximum(sigma, sigma_min)\n", "        pass\n"),
    ("norm mean uses numpy floor //", "intref.py", "    mu = div(s, D, bits=sum_bits)", "    mu = s // D"),
    ("norm square-sum bound ignored", "intref.py", "    if any(int(t) > lim(sq_bits)[1] for t in np.ravel(tot)):",
     "    if False:"),
    ("dot_bound forgets the bias", "bounds.py", "int(np.abs(w[c]).sum()) * A + abs(int(b[c]))", "int(np.abs(w[c]).sum()) * A"),
    ("quantize_multiplier without the carry", "bounds.py", "    if m == 2 ** mbits:", "    if False:"),
    ("quantize_multiplier truncates", "bounds.py", "m = math.floor(r * Fraction(2) ** e + Fraction(1, 2))",
     "m = math.floor(r * Fraction(2) ** e)"),
    ("fake quant rounds half to even", "qat/fakequant.py", "    return torch.floor(t + 0.5)", "    return torch.round(t)"),
    ("activation STE without clipping", "qat/fakequant.py",
     "return g * ((v >= -ctx.q) & (v <= ctx.q)).to(g.dtype), None, None", "return g, None, None"),
]


def main() -> int:
    py = sys.executable
    survived = []
    for name, rel, old, new in MUTANTS:
        with tempfile.TemporaryDirectory() as td:
            dst = os.path.join(td, "train")
            shutil.copytree(ROOT, dst, ignore=shutil.ignore_patterns(".venv", "__pycache__", ".pytest_cache"))
            p = os.path.join(dst, rel)
            src = open(p).read()
            if src.count(old) != 1:
                print(f"BROKEN  {name}: pattern found {src.count(old)} times")
                survived.append(name)
                continue
            open(p, "w").write(src.replace(old, new))
            r = subprocess.run([py, "-m", "pytest", "-x", "-q", "-p", "no:cacheprovider"], cwd=dst,
                               capture_output=True, text=True)
            last = [ln for ln in r.stdout.splitlines() if ln.strip()][-1] if r.stdout.strip() else r.stderr[-200:]
            if r.returncode == 0:
                survived.append(name)
                print(f"SURVIVED {name}")
            else:
                failed = [ln for ln in r.stdout.splitlines() if ln.startswith("FAILED")]
                print(f"killed   {name}: {failed[0][7:] if failed else last}")
    print(f"{len(MUTANTS) - len(survived)}/{len(MUTANTS)} killed")
    return 1 if survived else 0


if __name__ == "__main__":
    sys.exit(main())
