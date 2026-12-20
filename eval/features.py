"""Model input rows of decision candidates (FASTTRACK D6): the Python twin of statecraft-draft `src/feat_logic.rs`.

The bot (sc-fast, ft/d6-infer) scores each decision candidate with the model "cand" of its `vera.models` section: one
row of `CAND_LEN` int16 values per candidate, built from exactly the numbers the decision log writes for it (`cd`:
fam, net, adj, ps, lo; `cx`: act, n, val, bud, pri, eta, def, en). `pack` here must give the same row as the bot's
`feat_logic::pack` for the same log fields: training samples come from the log (`botlog.decisions`), inference rows
from the bot, so both see the same numbers. `eval/tests/test_features.py` and the Rust host test check the same
golden rows; change both sides together and bump `CAND_VERSION` (a new layout needs a new model).

The model's one int16 output per row is a correction of the row's rule score, in score points (Lanchester odds
percent): output integer times the package's output scale. The rule score of a logged candidate is `net - adj`
(`adj` is `-` without a model).

Layout (`CAND_FEATURES`): every value saturates to int16; integer division truncates (all divided values are >= 0).
"""
from __future__ import annotations

import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import botlog  # noqa: E402

CAND_LEN = 64
CAND_VERSION = 1
FAM_AT = 16
ONE = 1024
CAND_FEATURES = [
    (0, 'n*64'), (1, 'val/16'), (2, 'bud/16'), (3, 'pri*8'), (4, 'eta (0 without)'), (5, 'has_eta*1024'),
    (6, 'def/16'), (7, 'en/16'), (8, 'rule (net, points)'), (9, 'ps*4'), (10, 'lo/16'), (11, 'act=go*1024'),
    (12, 'act=hold*1024'), (13, 'act=retr*1024'), (14, 'act=other*1024'),
    (FAM_AT, 'fam one-hot*1024 (vocabulary index)'),
]


def sat16(v: int) -> int:
    return max(-32768, min(32767, int(v)))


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


def pack(v: dict) -> list[int]:
    """`v` (`vals`) as the model's input row, as `feat_logic::pack` packs it."""
    out = [0] * CAND_LEN
    out[0] = sat16(v['n'] * 64)
    out[1] = sat16(v['val'] // 16)
    out[2] = sat16(v['bud'] // 16)
    out[3] = sat16(v['pri'] * 8)
    out[4] = sat16(v['eta'] if v['eta'] is not None else 0)
    out[5] = ONE if v['eta'] is not None else 0
    out[6] = sat16(v['def'] // 16)
    out[7] = sat16(v['en'] // 16)
    out[8] = sat16(v['rule'])
    out[9] = sat16(v['ps'] * 4)
    out[10] = sat16(v['lo'] // 16)
    out[11 + min(v['act'], 3)] = ONE
    if FAM_AT + v['fam'] < CAND_LEN:
        out[FAM_AT + v['fam']] = ONE
    return out


def rows(decisions, schema=None):
    """Every candidate of `decisions` (`botlog.decisions`) that has its `cx`: (rows, meta), rows a list of
    `CAND_LEN`-lists, meta (file, seat, th, t, k, sel, rule, adj) per row in the same order."""
    out, meta = [], []
    for d in decisions:
        for c in d['cands']:
            v = vals(c, schema)
            if v is None:
                continue
            out.append(pack(v))
            meta.append((d['file'], d['seat'], d['th'], d['t'], c['k'], c['sel'], v['rule'], c.get('adj')))
    return out, meta
