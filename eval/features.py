"""Model input rows of decision candidates (FASTTRACK D6, M2 S0): the Python twin of statecraft-draft `src/feat_logic.rs`.

`CAND_VERSION` 2 (runs/m2/DECISION.md). The bot scores each decision candidate with the "prod" or "action" model
of its `vera.models` section: one row of `CAND_LEN` = 96 int8 values per candidate, built from exactly the numbers
the decision log writes for it (`cd`: fam, net, adj, ps, lo; `cx`: act, n, val, bud, pri, eta, def, en) and the
seat's global context of the decision (the 32 raw values of `ft op=0 th=<xp ctx> g=xa..xd`). The "econ" model reads
the context block alone (`CTX_LEN` = 32 int8). `pack` and `pack_ctx` here must give the same values as the bot's
`feat_logic::pack` and `pack_ctx` for the same log fields: training samples come from the log
(`botlog.decisions`), inference rows from the bot, so both see the same numbers. `eval/tests/test_features.py`
and the Rust host test check the same golden rows; change both sides together and bump `CAND_VERSION` (a new
layout needs new models).

Quantization (G0): symmetric, zero point 0; a package's input scale reads 1.0 as `ONE` = 64 (real = q / 64);
every value saturates to the narrow range +-127. Integer division truncates toward zero (Rust semantics: `tdiv`,
not `//`). Selection outcomes (`sel`, `rej`, `pick`) are never features.

A model's int16 output per row is a correction of the row's rule score, in score points: output integer times the
package's output scale. The rule score of a logged candidate is `net - adj` (`adj` is `-` without a model).
"""
from __future__ import annotations

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import botlog  # noqa: E402

CAND_LEN = 96
LOCAL_LEN = 64
CTX_LEN = 32
CAND_VERSION = 2
FAM_AT = 16
if FAM_AT + len(botlog.SCHEMA.vocabs['fam']) > LOCAL_LEN:
    raise ValueError('v2 family vocabulary exceeds the local block')
ONE = 64
Q_MAX = 127
TETA_NONE = 65535
# Lanchester odds (percent) above this are scored as this (feat_logic.rs ODDS_MAX).
ODDS_MAX = 10000

CAND_FEATURES = [
    (0, 'lg(n)'), (1, 'lg(val/8)'), (2, 'lg(bud/8)'), (3, 'slg(pri)'), (4, 'lg(eta) (0 without)'),
    (5, 'has_eta*ONE'), (6, 'lg(def/8)'), (7, 'lg(en/8)'), (8, 'slg(rule) (net, points)'), (9, 'ps/8'),
    (10, 'lg(lo/8)'), (11, 'act=go*ONE'), (12, 'act=hold*ONE'), (13, 'act=retr*ONE'), (14, 'act=other*ONE'),
    (15, 'act vocabulary index'), (FAM_AT, 'fam one-hot*ONE (vocabulary index), 48 places'),
]

# The context block: (name, quantization) at LOCAL_LEN + index of a row; the names are the elements of the log
# groups xa (0..8), xb, xc, xd (24..32). Quantizations: ('lg', d) lg(x/d); ('slg', d) signed lg(x/d); ('div', d)
# x/d; ('mul', m) clamp(x, +-127)*m; ('flag',) ONE when x != 0; ('is', v) ONE when x == v; all saturated.
CTX_FEATURES = [
    # xa: time and money
    ('frame', ('div', 450)), ('cash', ('lg', 8)), ('inc', ('lg', 8)), ('army', ('lg', 8)),
    ('earmy', ('lg', 8)), ('base', ('lg', 8)), ('ebase', ('lg', 8)), ('def', ('lg', 8)),
    # xb: forces
    ('edef', ('lg', 8)), ('armyn', ('lg', 1)), ('earmyn', ('lg', 1)), ('harv', ('lg', 1)),
    ('eharv', ('lg', 1)), ('air', ('lg', 8)), ('eair', ('lg', 8)), ('pwr', ('slg', 1)),
    # xc: power, threat, strategy
    ('lowp', ('flag',)), ('lvl', ('mul', 16)), ('thr', ('lg', 8)), ('teta', ('lg', 1)),
    ('reach', ('lg', 8)), ('aggr', ('div', 4)), ('homep', ('div', 1)), ('atkp', ('div', 1)),
    # xd: who
    ('inf', ('flag',)), ('allied', ('is', 0)), ('soviet', ('is', 1)), ('yuri', ('is', 2)),
    ('ctry', ('div', 1)), ('nen', ('div', 1)), ('prof', ('mul', 16)), ('doct', ('mul', 16)),
]
CTX_GROUPS = ('xa', 'xb', 'xc', 'xd')
# Raw context values that are one-hot of the same source (allied, soviet, yuri hold the side index).
CTX_SIDE = (25, 26, 27)


def tdiv(a: int, b: int) -> int:
    """Rust's integer division: truncates toward zero."""
    q = abs(a) // abs(b)
    return q if (a >= 0) == (b > 0) else -q


def lg(x: int) -> int:
    """A log scale in i8 for x >= 0: 0 for 0, else 1 + 8e + m (e = floor(log2 x), m the 3 bits after the leading
    one), at most 127; negative x gives 0."""
    if x <= 0:
        return 0
    x = min(x, 1 << 40)
    e = x.bit_length() - 1
    m = ((x << 3) >> e) & 7
    return min(1 + 8 * e + m, Q_MAX)


def slg(x: int) -> int:
    return -lg(-x) if x < 0 else lg(x)


def sat(v: int) -> int:
    return max(-Q_MAX, min(Q_MAX, int(v)))


def quant(q, x: int) -> int:
    """One context value as the row holds it (feat_logic::quant)."""
    kind = q[0]
    if kind == 'lg':
        v = lg(tdiv(x, q[1]))
    elif kind == 'slg':
        v = slg(tdiv(x, q[1]))
    elif kind == 'div':
        v = tdiv(x, q[1])
    elif kind == 'mul':
        v = max(-Q_MAX, min(Q_MAX, x)) * q[1]
    elif kind == 'flag':
        v = ONE if x != 0 else 0
    elif kind == 'is':
        v = ONE if x == q[1] else 0
    else:
        raise ValueError(f'unknown quantization {q}')
    return sat(v)


def pack_ctx(raw) -> list[int]:
    """The context block of a row, or the econ model's whole input: `CTX_LEN` raw values -> `CTX_LEN` i8."""
    if len(raw) != CTX_LEN:
        raise ValueError(f'context of {len(raw)} values, want {CTX_LEN}')
    return [quant(q, int(x)) for (_, q), x in zip(CTX_FEATURES, raw)]


def ctx_raw(groups) -> list[int] | None:
    """The 32 raw context values of a snapshot's groups ({'xa': [...], ..., 'xd': [...]}), None when one is
    missing or of the wrong length."""
    if not groups:
        return None
    out = []
    for g in CTX_GROUPS:
        v = groups.get(g)
        if v is None or len(v) != 8:
            return None
        out.extend(v)
    return out


def vals(cand: dict, schema=None) -> dict | None:
    """The numbers of one candidate of `botlog.decisions` (its `cd` fields and `cx` dict); None without its `cx`."""
    schema = schema or botlog.SCHEMA
    cx = cand.get('cx')
    if cx is None:
        return None
    adj = cand.get('adj') or 0
    return {
        'fam': schema.vocabs['fam'].index(cand['fam']),
        'act': schema.vocabs['act'].index(cx['act']),
        'n': cx['n'], 'val': cx['val'], 'bud': cx['bud'], 'pri': cx['pri'], 'eta': cx['eta'],
        'def': cx['def'], 'en': cx['en'],
        'rule': cand['net'] - adj, 'ps': cand['ps'], 'lo': cand['lo'],
    }


def pack(v: dict, ctx) -> list[int]:
    """`v` (`vals`) with the raw context `ctx` (`CTX_LEN` values) as the model's input row, as `feat_logic::pack`
    packs it."""
    out = [0] * CAND_LEN
    out[0] = sat(lg(v['n']))
    out[1] = sat(lg(tdiv(v['val'], 8)))
    out[2] = sat(lg(tdiv(v['bud'], 8)))
    out[3] = sat(slg(v['pri']))
    out[4] = sat(lg(v['eta']) if v['eta'] is not None else 0)
    out[5] = ONE if v['eta'] is not None else 0
    out[6] = sat(lg(tdiv(v['def'], 8)))
    out[7] = sat(lg(tdiv(v['en'], 8)))
    out[8] = sat(slg(v['rule']))
    out[9] = sat(tdiv(v['ps'], 8))
    out[10] = sat(lg(tdiv(v['lo'], 8)))
    # act: go, hold, retr, other (vocabulary order), and its index.
    out[11 + min(v['act'], 3)] = ONE
    out[15] = sat(v['act'])
    if FAM_AT + v['fam'] < LOCAL_LEN:
        out[FAM_AT + v['fam']] = ONE
    out[LOCAL_LEN:] = pack_ctx(ctx)
    return out


def rows(decisions, schema=None):
    """Every candidate with its `cx` of the decisions (`botlog.decisions`) whose context is known: the decision's
    `xp` names its snapshot (`xp.ctx`) and `botlog.decisions` found the seat's `ft op=0 th=<ctx> g=xa..xd` (`ctx`).
    Returns (rows, meta, skipped): rows a list of `CAND_LEN`-lists; meta per row (file, seat, th, t, k, sel, rule,
    adj, ctx); skipped the number of decisions left out for want of an `xp` or of its complete context."""
    out, meta = [], []
    skipped = 0
    for d in decisions:
        xp = d.get('xp')
        raw = ctx_raw(d.get('ctx')) if xp is not None else None
        if raw is None:
            skipped += 1
            continue
        for c in d['cands']:
            v = vals(c, schema)
            if v is None:
                continue
            out.append(pack(v, raw))
            meta.append((d['file'], d['seat'], d['th'], d['t'], c['k'], c['sel'], v['rule'], c.get('adj'),
                         xp['ctx']))
    return out, meta, skipped


def policy_samples(decisions):
    """One chosen row per validated decision. Preserve milli-nats even for
    ranks beyond the eight displayed probabilities or p rounded down to 0."""
    for d in decisions:
        if not d.get('xp') or botlog.choice_problem(d) or d.get('submit', {}).get('ok') == 0:
            continue
        raw = ctx_raw(d.get('ctx'))
        if raw is None:
            continue
        x = d['xp']
        chosen = d['cands'][x['k'] - 1]
        yield dict(file=d['file'], seat=d['seat'], th=d['th'], k=x['k'], lp=x['lp'], ex=x['ex'],
                   row=pack(vals(chosen), raw), act=chosen['cx']['act'])


def ctx_rows(contexts):
    """The econ model's inputs: one `CTX_LEN` i8 row per context snapshot (`botlog.contexts`: dicts with `raw`,
    the 32 values). Returns (rows, meta), meta (file, seat, th, t) per row."""
    out, meta = [], []
    for c in contexts:
        out.append(pack_ctx(c['raw']))
        meta.append((c['file'], c['seat'], c['th'], c['t']))
    return out, meta
