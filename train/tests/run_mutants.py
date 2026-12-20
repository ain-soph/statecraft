"""Mutation check of the integer spec code: each mutant must make the test suite fail.

    cd train && .venv/bin/python tests/run_mutants.py [-j 6]       # exit 0 = every mutant killed

Copies train/ (without .venv) to a temp dir per mutant, applies the mutant's textual changes (one or more sites, all
must match exactly once), runs pytest there. Not collected by pytest (no test_ prefix).

Equivalent mutants left out on purpose (no input can tell them apart, so no test can kill them):
- requant without the `acc == 0` branch: (0*M + 2^(n-1)) >> n is already 0.
- a looser runtime segment witness (2^30) or proof `seg_max` limit: with |w| <= 128 and the segment length limits
  (65,536 / 256) a segment can never exceed 2^30; the length limits are mutated instead.
- a looser MaskedSum `ms_sum_max` limit: N <= 4096 already caps it at 2^27; the N limit is mutated instead.
- the kernel's lower M bound alone (M >= 1): M = 0 is still refused by udiv's divisor guard in the same call; the
  proof's M range and the kernel's upper bound are mutated instead.
"""
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

# (name, [(file, exact old text, new text), ...])
MUTANTS = [
    ("masked maximum includes padding", [("intref.py", "np.where(valid, scores, in_lim(self.in_bits)[0])", "scores")]),
    ("matrix proof ignores negative i8 endpoint", [("bounds.py", "I.a_max(graph.values[op.a].bits) * 128",
                                                   "I.a_max(graph.values[op.a].bits) * 127")]),
    ("loader permits contract 2 operators in contract 1", [("intref.py", "self.contract == 1 and any(",
                                                              "False and any(")]),
    ("QAT drops rounding offset", [("qat/layers.py", "a * m + (1 << (n - 1))", "a * m")]),
    ("QAT ignores hidden target", [("qat/layers.py", "layer(x, self[j].in_quant)", "layer(x)")]),
    # --- DECISION §7 Q1b (1): input range and A_max are the full dtype, output saturation is narrow
    ("input range reverts to narrow (rejects -128)", [("intref.py",
     "    lo, hi = -(1 << (bits - 1)), (1 << (bits - 1)) - 1\n    return lo, hi", "    lo, hi = -(1 << (bits - 1)), (1 << (bits - 1)) - 1\n    return lo + 1, hi")]),
    ("A_max reverts to 127 / 32767", [("intref.py", "    return -in_lim(bits)[0]", "    return in_lim(bits)[1]")]),
    ("output saturation full range (-128 / -32768)", [("intref.py", "    return -hi, hi", "    return -hi - 1, hi")]),
    ("proof rejects weight -128 (narrow weights)", [("bounds.py", "if w.size and (int(w.min()) < I.INT8_MIN",
                                                     "if w.size and (int(w.min()) < I.INT8_MIN + 1")]),
    ("ResAdd saturates to the full range", [("intref.py", "    return saturate(a + b, bits)",
                                             "    return np.clip(a + b, *in_lim(bits))")]),
    # --- requant (§2.4.3)
    ("requant drops the -[acc<0] term (ties of negatives)", [("intref.py", "t = a * M + half - neg", "t = a * M + half")]),
    ("requant intermediate bound off by one", [("intref.py", "if (a > room).any():", "if (a > room + 1).any():")]),
    ("canonical (M, n) not checked (kernel + proof)", [
        ("intref.py", "if ((M < M_CANON) & (n < SHIFT_MAX)).any():\n        raise", "if False:\n        raise"),
        ("bounds.py", "if ((M < I.M_CANON) & (n < SHIFT_MAX)).any():\n        r.append", "if False:\n        r.append")]),
    ("shift range accepts 63 (kernel + proof)", [
        ("intref.py", "if ((n < SHIFT_MIN) | (n > SHIFT_MAX)).any():\n        bad", "if ((n < SHIFT_MIN) | (n > SHIFT_MAX + 1)).any():\n        bad"),
        ("bounds.py", "if ((n < SHIFT_MIN) | (n > SHIFT_MAX)).any():\n        r.append", "if ((n < SHIFT_MIN) | (n > SHIFT_MAX + 1)).any():\n        r.append")]),
    ("kernel multiplier accepts M = 65536", [("intref.py", "if ((M < M_MIN) | (M > M_MAX)).any():",
                                              "if ((M < M_MIN) | (M > M_MAX + 1)).any():")]),
    ("proof accepts M = 0", [("bounds.py", "if ((M < I.M_MIN) | (M > I.M_MAX)).any():", "if ((M < 0) | (M > I.M_MAX)).any():")]),
    ("digit requant narrows before saturating", [("intref.py", "if hi32 != 0 or lo32 >= clamp:", "if lo32 >= clamp:")]),
    ("requant bound forgets the rounding half", [("bounds.py", "best = max(best, int(a) * int(m) + (1 << (int(k) - 1)))",
                                                  "best = max(best, int(a) * int(m))")]),
    # --- div-trunc (§2.4.4)
    ("div_trunc becomes floor (numpy //)", [("intref.py", "    q = udiv(np.abs(a), b)\n    return np.where(a < 0, -q, q)",
                                             "    return a // b")]),
    ("LayerNorm mean uses floor", [("intref.py", "    mu = div_trunc(s, D)", "    mu = s // D")]),
    ("LayerNorm q = (c*gamma) / sigma uses floor", [("intref.py",
     "    q = udiv(np.abs(p), sigma[:, None])\n    q = np.where(p < 0, -q, q)", "    q = p // sigma[:, None]")]),
    # --- dot products, segments (§2.4.2, §2.4.5)
    ("fast path checks only the final accumulator", [("intref.py",
     "witness = _matmul(np.abs(x.astype(np.int64)), np.abs(w)) + np.abs(bias)", "witness = np.abs(_matmul(x, w) + bias)")]),
    ("dot_bound forgets the bias", [("bounds.py", "int(np.abs(w[c]).sum()) * A + abs(int(b[c]))", "int(np.abs(w[c]).sum()) * A")]),
    ("fast-path proof limit off by one", [("bounds.py", '_add(p, "dot_max", dmax, INT32_MAX)', '_add(p, "dot_max", dmax, INT32_MAX + 1)')]),
    ("bias added in every segment", [("intref.py", "wide += _matmul(xs, ws) ", "wide += _matmul(xs, ws) + bias ")]),
    ("A16 segment length 512", [("intref.py", "SEG_MAX = {8: 65536, 16: 256}", "SEG_MAX = {8: 65536, 16: 512}")]),
    ("K_MAX one larger", [("intref.py", "K_MAX = 262144 ", "K_MAX = 262145 ")]),
    ("i32 head may be segmented (graph + proof)", [
        ("intref.py", 'need(op.seg_len == 0, "i32 head must use', 'need(True, "i32 head must use'),
        ("bounds.py", 'if p.tier != "i32":\n            p.reasons.append', 'if False:\n            p.reasons.append')]),
    ("i32 head may have per-channel scales (graph + proof)", [
        ("intref.py", "need(np.size(op.w_scales) <= 1,", "need(np.size(op.w_scales) <= 1000,"),
        ("bounds.py", "if n_scales is not None and n_scales != 1:", "if False:")]),
    # --- isqrt (§2.4.2)
    ("isqrt starts one digit too low", [("intref.py", "    one = 1 << (bits - 2)\n", "    one = 1 << (bits - 4)\n")]),
    ("isqrt forgets the result shift", [("intref.py",
     "res = np.where(ge, np.right_shift(res, 1) + one, np.right_shift(res, 1))", "res = np.where(ge, res + one, res)")]),
    # --- LayerNorm_int
    ("sigma = max(isqrt(var), 1) instead of isqrt(var + 1)", [("intref.py", "    sigma = isqrt(var + 1) ", "    sigma = np.maximum(isqrt(var), 1) ")]),
    ("|beta| <= 2^30 not checked (kernel + proof)", [
        ("intref.py", "if (np.abs(beta) > BETA_MAX).any():", "if False:"),
        ("bounds.py", "    if bmax > I.BETA_MAX:\n", "    if False:\n"),
        ("bounds.py", '_add(p, "ln_beta_max", bmax, I.BETA_MAX)', '_add(p, "ln_beta_max", bmax, INT32_MAX)')]),
    ("LayerNorm D <= 4096 not checked (kernel + proof)", [
        ("intref.py", "if not 1 <= D <= NORM_D_MAX:", "if not 1 <= D <= NORM_D_MAX + 1:"),
        ("bounds.py", "if not 1 <= D <= I.NORM_D_MAX:\n        p.reasons.append(f\"D = {D} outside [1, {I.NORM_D_MAX}]\")\n    g =",
         "if not 1 <= D <= I.NORM_D_MAX + 1:\n        p.reasons.append(f\"D = {D} outside [1, {I.NORM_D_MAX}]\")\n    g =")]),
    ("LayerNorm |z| bound forgets beta", [("bounds.py", '_add(p, "ln_z_max", cg + bmax, INT32_MAX)', '_add(p, "ln_z_max", cg, INT32_MAX)')]),
    ("square-sum bound uses |x - mu| <= 254", [("bounds.py", "    dmax = 2 * a_max(in_bits) - 1\n", "    dmax = 2 * a_max(in_bits) - 2\n")]),
    # --- Softmax_int
    ("softmax allows ds = 1 on i8 input", [("intref.py", "SOFTMAX_DS_MAX = {8: 0, 16: 8}", "SOFTMAX_DS_MAX = {8: 1, 16: 8}")]),
    ("softmax allows ds = 9 on i16 input", [("intref.py", "SOFTMAX_DS_MAX = {8: 0, 16: 8}", "SOFTMAX_DS_MAX = {8: 0, 16: 9}")]),
    ("softmax lut[0] >= 1 not checked (kernel + proof)", [
        ("intref.py", "    if lut[0] < 1:\n", "    if False:\n"),
        ("bounds.py", "    if int(lut[0]) < 1:\n", "    if False:\n")]),
    ("softmax index wraps instead of clamping at 255", [("intref.py",
     "idx = np.minimum(np.right_shift(d, int(ds)), 255)", "idx = np.right_shift(d, int(ds)) & 255")]),
    ("softmax numerator bound uses 32768", [("bounds.py", '"sm_num_max", emax * I.SOFTMAX_ONE', '"sm_num_max", emax * 32768')]),
    # --- other ops
    ("MaskedSum N <= 4096 not checked (kernel + proof)", [
        ("intref.py", "if not 1 <= N <= MASKED_N_MAX:", "if not 1 <= N <= MASKED_N_MAX + 1:"),
        ("bounds.py", "if not 1 <= N <= I.MASKED_N_MAX:", "if not 1 <= N <= I.MASKED_N_MAX + 1:")]),
    ("LUT_i8 index off by one", [("intref.py", "    return table[x + 128]", "    return table[x + 127]")]),
    ("Embedding accepts index == V", [("intref.py", "if ((idx < 0) | (idx >= V)).any():", "if ((idx < 0) | (idx > V)).any():")]),
    # --- package loader
    ("loader accepts trailing bytes in the length check", [("package.py", "    if total != len(data):", "    if total > len(data):")]),
    ("loader trusts the stored proof records", [("package.py", "if [tuple(x) for x in p.items] != st:", "if False:")]),
    ("loader skips the bound limits", [("package.py", "        if not p.ok:\n            raise PackageError(f\"proof:",
                                        "        if False:\n            raise PackageError(f\"proof:")]),
    # --- (M, n) from a real scale
    ("quantize_multiplier without the carry", [("bounds.py", "    if m == 2 ** 16:", "    if False:")]),
    ("quantize_multiplier truncates", [("bounds.py", "m = math.floor(r * Fraction(2) ** e + Fraction(1, 2))",
                                        "m = math.floor(r * Fraction(2) ** e)")]),
    ("quantize_multiplier without the n = 62 clamp", [("bounds.py", "    if e > SHIFT_MAX:  ", "    if False:  ")]),
    # --- K=200,000 SplitMix64 generator (golden README "K=200,000 生成器")
    ("SplitMix64 vector draw skips the pre-increment", [("t18.py",
     "    j = np.arange(start + 1, start + count + 1, dtype=np.uint64)", "    j = np.arange(start, start + count, dtype=np.uint64)")]),
    ("small rows span [-8, 7]", [("t18.py", "K200K_SMALL_SPAN = 17 ", "K200K_SMALL_SPAN = 16 ")]),
    ("random rows share one selector stride", [("t18.py", "d = sm_draws(s0, (start + i) * (K200K + 1), K200K + 1)",
                                                "d = sm_draws(s0, (start + i) * K200K, K200K + 1)")]),
    # --- fake quant (Q1a)
    ("fake quant rounds half to even", [("qat/fakequant.py", "    return torch.floor(t + 0.5)", "    return torch.round(t)")]),
    ("activation STE without clipping", [("qat/fakequant.py",
     "return g * ((v >= -ctx.q) & (v <= ctx.q)).to(g.dtype), None, None", "return g, None, None")]),
]


def run_one(mutant) -> tuple[str, str, str]:
    name, sites = mutant
    with tempfile.TemporaryDirectory() as td:
        dst = os.path.join(td, "train")
        shutil.copytree(ROOT, dst, ignore=shutil.ignore_patterns(".venv", "__pycache__", ".pytest_cache"))
        # test_schema_v2 reads the repository's packer and log vocabulary.
        for sibling in ("eval", "fasttrack", "docs"):
            os.symlink(os.path.join(os.path.dirname(ROOT), sibling), os.path.join(td, sibling))
        for rel, old, new in sites:
            p = os.path.join(dst, rel)
            src = open(p).read()
            if src.count(old) != 1:
                return name, "BROKEN", f"{rel}: pattern found {src.count(old)} times"
            open(p, "w").write(src.replace(old, new))
        r = subprocess.run([sys.executable, "-m", "pytest", "-x", "-q", "-p", "no:cacheprovider"], cwd=dst,
                           capture_output=True, text=True)
        if r.returncode == 0:
            return name, "SURVIVED", ""
        failed = [ln for ln in r.stdout.splitlines() if ln.startswith("FAILED")]
        last = [ln for ln in r.stdout.splitlines() if ln.strip()]
        if r.returncode != 1 or not failed:
            return name, "BROKEN", last[-1] if last else r.stderr[-200:]
        return name, "killed", failed[0][7:]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("-j", type=int, default=6)
    a = ap.parse_args()
    with ThreadPoolExecutor(a.j) as ex:
        res = list(ex.map(run_one, MUTANTS))
    for name, status, detail in res:
        print(f"{status:8} {name}: {detail[:150]}")
    killed = sum(s == "killed" for _, s, _ in res)
    print(f"{killed}/{len(MUTANTS)} killed")
    return 0 if killed == len(MUTANTS) else 1


if __name__ == "__main__":
    sys.exit(main())
