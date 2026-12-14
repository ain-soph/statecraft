#!/usr/bin/env python3
"""pair.py: score rates, swapped-seat paired differences and the hard-target test (DESIGN v1.0 §8.2, P0-TASKS S2).

    python3 eval/pair.py SUBJECT [--baseline BASELINE] [--hard-target] [--zero-bonus] [--holdout FILE]
                         [--boot 10000] [--seed 20261214] [--out report.txt] [--json report.json]

SUBJECT / BASELINE name one arm's games, in one of two forms:
  <dir>[:kind=yr|ra2]            every <MAP>-s<seed>-<Country>-A<seat>.txt in <dir> (fold6337 layout); A<seat> is
                                 the subject's seat. kind defaults to ra2 for MP* maps, yr otherwise.
  <B.meta.tsv>[:col=val,...]     gen_p0.py's job meta (one row per game, column `out`); the filters keep rows whose
                                 columns equal the values (e.g. `:arm=zb-a6337-hard`). The subject's seat is the
                                 column `--seat-col` names (default: `bot_seat` if the meta has it, else `vera_seat`).
The subject is the tested arm (B, e.g. the new AI); the baseline is arm A (e.g. Adaptive with the #6337 keys).

Definitions (DESIGN §8.2):
  result, from the subject seat `Computer<seat>` against every other computer house:
    W  the subject stands and every other computer house is defeated
    L  the subject is defeated and some other house stands; also a subject bot that stopped (`bot ... stopped=yes`)
       or used AddMoney / IgnorePrerequisites / InstantProduction (`bot_audit`), whatever the board says (§8.2
       "BOT_FAULT 判负", T5 "停机与作弊都被拦截判负"); these are listed as faults
    D  every computer house is defeated
    T  timeout: the subject and some other house both stand at the end
    P  panic or broken run: `.exit` missing or not 0, or no `ticks=` / `final_hash=` / `computer` end lines
    E  (`--zero-bonus` only) the subject seat's ECON lines do not show the zero-bonus economy
  Defeat = the `computer <House> (...) defeated=true` end line or a `tick=N defeated <House>` line (`--watchers`).
  score = W 1, D 0.5, T 0.5, L 0; score rate = (W + 0.5 x (D + T)) / games, P and E games left out.
  pairs: same kind, map, seed and subject seat in both arms (same opponent by construction of the arms); a pair
  with a P or E game on either side is dropped whole and listed (§8.2); a game without a partner is listed.
  bootstrap: strata = (kind, map); clusters = (kind, map, seed), holding both seats' games or pairs. Each
  replicate draws, within every stratum, as many clusters as it has, with replacement, and takes the pooled
  mean over the drawn games (pairs). 95% interval = 2.5% and 97.5% percentiles (linear interpolation);
  "lower bound" is the 2.5% one. Fixed --seed gives the same numbers.
  main endpoint: paired difference subject - baseline, lower bound > 0.
  hard target: subject's score rate lower bound > 0.5, development and holdout pools reported apart (holdout =
  maps listed in --holdout; everything else is development). Timeouts count 0.5 for each side, so they cannot
  carry a rate over 0.5; the timeout rate T / games and the decided win rate W / (W + L) are reported apart.
"""
from __future__ import annotations

import argparse
import csv
import glob
import json
import math
import os
import random
import re
import sys
from collections import OrderedDict, defaultdict

SCORE = {'W': 1.0, 'D': 0.5, 'T': 0.5, 'L': 0.0}
VALID = ('W', 'L', 'D', 'T')
DROPPED = ('P', 'E')
YES = ('yes', 'true', '1')
CHEATS = ('add_money', 'ignore_prerequisites', 'instant_production')
LONG_WIN = 25000  # DESIGN §8.2 mid/late-game guardrail: share of wins decided after 25k frames

KV = re.compile(r'(\w+)=("[^"]*"|\S+)')
DEFEAT = re.compile(r'^tick=(\d+) defeated (\S+)')
DECIDED = re.compile(r'^tick=(\d+) match decided')
COMPUTER = re.compile(r'^computer (\S+) \((.*)\) (defeated=.*)$')
BOT = re.compile(r'^(?:bot|BOT) (seat=\d+ .*)$')
AUDIT = re.compile(r'^(?:bot_audit|BOT_AUDIT) (seat=\d+.*)$')
LEGACY_NAME = re.compile(r'^(?P<map>.+)-s(?P<seed>\d+)-(?P<country>[^-]+)-A(?P<seat>\d+)\.txt$')


def kv(text):
    return {k: v.strip('"') for k, v in KV.findall(text)}


# ----------------------------------------------------------------------------------------------- parsing

def parse_log(path):
    """The end-of-run facts of one sim-bench output (bbc59d12b3 + E0 ECON lines + U1 bot lines)."""
    g = {'missing': False, 'defeat': {}, 'decided': None, 'ticks': None, 'hash': None, 'final': {},
         'probe_defeat': {}, 'bots': {}, 'audit': {}, 'econ': defaultdict(list)}
    try:
        f = open(path, errors='replace')
    except OSError:
        g['missing'] = True
        return g
    with f:
        for line in f:
            line = line.rstrip('\n')
            if line.startswith('ECON '):
                d = kv(line)
                g['econ'][d.get('seat')].append(d)
            elif line.startswith('PROBE '):
                if 'defeated=true' in line:
                    d = kv(line)
                    h = d.get('house')
                    if h and h not in g['probe_defeat'] and d.get('tick', '').isdigit():
                        g['probe_defeat'][h] = int(d['tick'])
            elif line.startswith('tick='):
                m = DEFEAT.match(line)
                if m:
                    g['defeat'].setdefault(m.group(2), int(m.group(1)))
                else:
                    m = DECIDED.match(line)
                    if m and g['decided'] is None:
                        g['decided'] = int(m.group(1))
            elif line.startswith('ticks='):
                g['ticks'] = int(line.split()[0].split('=', 1)[1])
            elif line.startswith('final_hash='):
                g['hash'] = line.split('=', 1)[1].strip()
            elif line.startswith('computer '):
                m = COMPUTER.match(line)
                if m:
                    d = kv(m.group(3))
                    d['kind'] = m.group(2)
                    g['final'][m.group(1)] = d
            elif line.startswith(('bot ', 'BOT ')):
                m = BOT.match(line)
                if m:
                    body = m.group(1)
                    # reason= is last and may hold spaces (a JSON string); everything after it is the reason.
                    head, sep, reason = body.partition(' reason=')
                    d = kv(head)
                    d['reason'] = reason if sep else '-'
                    g['bots'][d['seat']] = d
            elif line.startswith(('bot_audit ', 'BOT_AUDIT ')):
                m = AUDIT.match(line)
                if m:
                    d = kv(m.group(1))
                    g['audit'][d['seat']] = d
    return g


def read_exit(path):
    try:
        with open(path + '.exit') as f:
            return f.read().strip()
    except OSError:
        return None


def zero_bonus_problems(g, seat):
    """Summary check of the subject seat's ECON lines (runs/p0/zero-bonus.md §3-§4; accept/econ.py has every
    formula): start pr=1 grant=0; each dock pr=1 eff==pur; each sell (site != grind, soy=0) refund ==
    floor(cost x rp); sum present with pr=1, vmax 0 (or -1: no dock) and docks == dock lines."""
    lines = g['econ'].get(str(seat), [])
    out = []
    start = [d for d in lines if d.get('ev') == 'start']
    summ = [d for d in lines if d.get('ev') == 'sum']
    docks = [d for d in lines if d.get('ev') == 'dock']
    if len(start) != 1:
        out.append(f'{len(start)} start lines')
    if len(summ) != 1:
        out.append(f'{len(summ)} sum lines')
    rp = None
    if start:
        s = start[0]
        if s.get('pr') != '1':
            out.append(f"start pr={s.get('pr')}")
        if s.get('grant') != '0':
            out.append(f"start grant={s.get('grant')}")
        try:
            rp = float(s.get('rp'))
        except (TypeError, ValueError):
            out.append('start rp missing')
    for d in docks:
        if d.get('pr') != '1' or d.get('eff') != d.get('pur'):
            out.append(f"dock tick={d.get('tick')} pr={d.get('pr')} eff={d.get('eff')} pur={d.get('pur')}")
            break
    for d in lines:
        if d.get('ev') == 'sell' and d.get('site') != 'grind' and d.get('soy') == '0' and rp is not None:
            if d.get('pr') != '1' or int(d['refund']) != math.floor(int(d['cost']) * rp):
                out.append(f"sell tick={d.get('tick')} pr={d.get('pr')} cost={d.get('cost')} "
                           f"refund={d.get('refund')}")
                break
    if summ:
        s = summ[0]
        if s.get('pr') != '1' or s.get('vmax') not in ('0', '-1'):
            out.append(f"sum pr={s.get('pr')} vmax={s.get('vmax')}")
        if s.get('docks') != str(len(docks)):
            out.append(f"sum docks={s.get('docks')} but {len(docks)} dock lines")
    return out


def classify(path, seat, zero_bonus=False):
    """(result, flag, reason, length): result W/L/D/T/P/E; flag '', 'fault' or 'cheat'; length = frame the game
    was decided (W/L/D) or None."""
    g = parse_log(path)
    ex = read_exit(path)
    if g['missing']:
        return 'P', '', 'no log', None
    if ex is None:
        return 'P', '', 'no .exit', None
    if ex != '0':
        return 'P', '', f'exit {ex}', None
    if g['ticks'] is None or g['hash'] is None or not g['final']:
        return 'P', '', 'incomplete log (no ticks=/final_hash=/computer lines)', None
    me = f'Computer{seat}'
    if me not in g['final']:
        return 'P', '', f'no end line for {me}', None
    others = [h for h in g['final'] if h != me]
    if not others:
        return 'P', '', 'no opponent end line', None
    if zero_bonus:
        bad = zero_bonus_problems(g, seat)
        if bad:
            return 'E', '', 'ECON: ' + '; '.join(bad), None

    def dead(h):
        return g['final'][h].get('defeated') == 'true' or h in g['defeat']

    def when(h):
        for t in (g['defeat'].get(h), g['decided'], g['probe_defeat'].get(h)):
            if t is not None:
                return t
        return g['ticks']

    md, od = dead(me), [h for h in others if dead(h)]
    if md and len(od) == len(others):
        res, length = 'D', max([when(me)] + [when(h) for h in od])
    elif md:
        res, length = 'L', when(me)
    elif len(od) == len(others):
        res, length = 'W', max(when(h) for h in od)
    else:
        res, length = 'T', None
    flag, reason = '', ''
    bot = g['bots'].get(str(seat))
    if bot and bot.get('stopped', 'no').lower() in YES:
        flag = 'fault'
        reason = f"bot stopped at {bot.get('stop_tick')}: {bot.get('reason')}"
    audit = g['audit'].get(str(seat))
    if audit:
        used = [f'{k}={audit[k]}' for k in CHEATS if audit.get(k, '0') not in ('0', '-')]
        if used:
            flag = flag or 'cheat'
            reason = (reason + '; ' if reason else '') + 'bot_audit ' + ' '.join(used)
    if flag:
        reason = f'{res} on the board -> L; ' + reason
        res = 'L'
        length = None
    return res, flag, reason, length


# ----------------------------------------------------------------------------------------------- sources

def norm_map(name):
    base = os.path.basename(str(name))
    stem, ext = os.path.splitext(base)
    if ext.lower() in ('.map', '.mmx', '.yrm', '.mpr'):
        base = stem
    return base.upper()


def split_spec(spec):
    """'path[:k=v,k=v]' -> (path, {k: v})."""
    path, opts = spec, {}
    if ':' in spec:
        head, tail = spec.rsplit(':', 1)
        if tail and all(re.match(r'^\w+=.*$', p) for p in tail.split(',')):
            path = head
            opts = dict(p.split('=', 1) for p in tail.split(','))
    return os.path.expanduser(path), opts


def load_games(spec, seat_col=None, zero_bonus=False):
    """[(game dict)] for one arm."""
    path, opts = split_spec(spec)
    rows = []
    if os.path.isdir(path):
        kind_opt = opts.pop('kind', None)
        if opts:
            raise SystemExit(f'pair.py: {spec}: a directory takes only kind=, not {sorted(opts)}')
        for f in sorted(glob.glob(os.path.join(path, '*.txt'))):
            m = LEGACY_NAME.match(os.path.basename(f))
            if not m:
                continue
            mp = m.group('map')
            kind = kind_opt or ('ra2' if mp.upper().startswith('MP') else 'yr')
            rows.append({'kind': kind, 'map': norm_map(mp), 'seed': int(m.group('seed')),
                         'seat': int(m.group('seat')), 'out': f})
    elif os.path.isfile(path):
        with open(path) as fh:
            meta = list(csv.DictReader(fh, delimiter='\t'))
        if not meta:
            raise SystemExit(f'pair.py: {path}: no rows')
        cols = meta[0].keys()
        for k in opts:
            if k not in cols:
                raise SystemExit(f'pair.py: {spec}: the meta has no column {k!r}')
        sc = seat_col or ('bot_seat' if 'bot_seat' in cols else 'vera_seat')
        for need in ('out', 'map', 'seed', 'kind', sc):
            if need not in cols:
                raise SystemExit(f'pair.py: {path}: the meta has no column {need!r}')
        for r in meta:
            if all(r[k] == v for k, v in opts.items()):
                rows.append({'kind': r['kind'], 'map': norm_map(r['map']), 'seed': int(r['seed']),
                             'seat': int(r[sc]), 'out': r['out']})
    else:
        raise SystemExit(f'pair.py: {path}: no such directory or meta file')
    if not rows:
        raise SystemExit(f'pair.py: {spec}: no games')
    seen = set()
    for r in rows:
        key = (r['kind'], r['map'], r['seed'], r['seat'])
        if key in seen:
            raise SystemExit(f'pair.py: {spec}: two games for {key}; narrow the filter')
        seen.add(key)
        r['key'] = key
        r['res'], r['flag'], r['reason'], r['length'] = classify(r['out'], r['seat'], zero_bonus)
        r['score'] = SCORE.get(r['res'])
    return rows


def read_holdout(path):
    """Map names of the holdout pool: a TSV with a `map` column, or the first field of each non-comment line."""
    maps = set()
    with open(os.path.expanduser(path)) as fh:
        lines = [ln.rstrip('\n') for ln in fh if ln.strip() and not ln.lstrip().startswith('#')]
    if not lines:
        return maps
    header = lines[0].split('\t')
    if 'map' in header:
        i = header.index('map')
        body = lines[1:]
    else:
        i = 0
        body = lines
    for ln in body:
        fields = ln.split('\t') if '\t' in ln else ln.split()
        if len(fields) > i:
            maps.add(norm_map(fields[i]))
    return maps


# ----------------------------------------------------------------------------------------------- statistics

def quantile(sorted_xs, q):
    """Linear interpolation between order statistics (numpy's default, R type 7)."""
    if not sorted_xs:
        return None
    h = (len(sorted_xs) - 1) * q
    lo = math.floor(h)
    hi = min(lo + 1, len(sorted_xs) - 1)
    return sorted_xs[lo] + (h - lo) * (sorted_xs[hi] - sorted_xs[lo])


def bootstrap(units, reps, seed):
    """units: [(stratum, cluster, values tuple)]. Stratified cluster bootstrap of the pooled means of each value.
    Returns (point estimates, [(lo, hi)] per value, warnings)."""
    if not units:
        return None, None, []
    width = len(units[0][2])
    strata = OrderedDict()
    for st, cl, vals in sorted(units, key=lambda u: (u[0], u[1])):
        clusters = strata.setdefault(st, OrderedDict())
        acc = clusters.setdefault(cl, [0.0] * width + [0])
        for i, v in enumerate(vals):
            acc[i] += v
        acc[width] += 1
    n = len(units)
    point = tuple(sum(u[2][i] for u in units) / n for i in range(width))
    warnings = []
    if len(strata) == 1:
        warnings.append(f'only one map ({_fmt_stratum(next(iter(strata)))}): the stratified bootstrap is a plain '
                        f'seed-cluster bootstrap')
    for st, clusters in strata.items():
        if len(clusters) == 1:
            warnings.append(f'{_fmt_stratum(st)}: one seed cluster, so this map adds no bootstrap variance')
    rng = random.Random(seed)
    lists = [list(c.values()) for c in strata.values()]
    draws = [[] for _ in range(width)]
    for _ in range(reps):
        tot = [0.0] * (width + 1)
        for cl in lists:
            for acc in rng.choices(cl, k=len(cl)):
                for i in range(width + 1):
                    tot[i] += acc[i]
        for i in range(width):
            draws[i].append(tot[i] / tot[width])
    ci = []
    for d in draws:
        d.sort()
        ci.append((quantile(d, 0.025), quantile(d, 0.975)))
    return point, ci, warnings


def _fmt_stratum(st):
    return f'{st[0]} {st[1]}'


def counts(games):
    c = {k: 0 for k in VALID + DROPPED}
    for g in games:
        c[g['res']] += 1
    c['fault'] = sum(1 for g in games if g['flag'])
    return c


def arm_stats(games, reps, seed):
    c = counts(games)
    valid = [g for g in games if g['res'] in VALID]
    n = len(valid)
    units = [((g['kind'], g['map']), (g['kind'], g['map'], g['seed']), (g['score'],)) for g in valid]
    point, ci, warn = bootstrap(units, reps, seed)
    decided = c['W'] + c['L']
    lengths = sorted(g['length'] for g in valid if g['length'] is not None)
    wins = [g for g in valid if g['res'] == 'W' and g['length'] is not None]
    return {
        'n': n, 'counts': c,
        'score': point[0] if point else None,
        'lo': ci[0][0] if ci else None, 'hi': ci[0][1] if ci else None,
        'timeout_rate': c['T'] / n if n else None,
        'decided_win_rate': c['W'] / decided if decided else None,
        'median_decided_len': _median(lengths),
        'long_win_share': (sum(1 for g in wins if g['length'] > LONG_WIN) / len(wins)) if wins else None,
        'warnings': warn,
    }


def _median(xs):
    if not xs:
        return None
    m = len(xs) // 2
    return xs[m] if len(xs) % 2 else (xs[m - 1] + xs[m]) / 2


def make_pairs(base, subj):
    """(pairs, dropped, unpaired): pairs = [(a, b)] with both games valid."""
    bk = {g['key']: g for g in base}
    sk = {g['key']: g for g in subj}
    pairs, dropped, unpaired = [], [], []
    for key in sorted(set(bk) | set(sk)):
        a, b = bk.get(key), sk.get(key)
        if a is None or b is None:
            unpaired.append((key, 'baseline' if a else 'subject', (a or b)))
        elif a['res'] in DROPPED or b['res'] in DROPPED:
            dropped.append((key, a, b))
        else:
            pairs.append((a, b))
    return pairs, dropped, unpaired


def pair_stats(pairs, reps, seed):
    units = [((a['kind'], a['map']), (a['kind'], a['map'], a['seed']),
              (b['score'] - a['score'], a['score'], b['score'])) for a, b in pairs]
    point, ci, warn = bootstrap(units, reps, seed)
    better = sum(1 for a, b in pairs if b['score'] > a['score'])
    worse = sum(1 for a, b in pairs if b['score'] < a['score'])
    if point is None:
        return {'n': 0, 'better': 0, 'worse': 0, 'same': 0, 'diff': None, 'lo': None, 'hi': None,
                'a_score': None, 'b_score': None, 'warnings': warn}
    return {'n': len(pairs), 'better': better, 'worse': worse, 'same': len(pairs) - better - worse,
            'diff': point[0], 'lo': ci[0][0], 'hi': ci[0][1], 'a_score': point[1], 'b_score': point[2],
            'warnings': warn}


# ----------------------------------------------------------------------------------------------- report

def f3(x):
    return '-' if x is None else f'{x:.3f}'


def wldt(c):
    return f"{c['W']}/{c['L']}/{c['D']}/{c['T']}"


def pools_of(games, holdout):
    if holdout is None:
        return [('全部', games)]
    return [('全部', games), ('开发池', [g for g in games if g['map'] not in holdout]),
            ('留出池', [g for g in games if g['map'] in holdout])]


def analyse(subject, baseline, holdout, reps, seed):
    res = {'arms': {}, 'pairs': {}, 'per_map': []}
    arms = [('subject', subject)] + ([('baseline', baseline)] if baseline is not None else [])
    for name, games in arms:
        res['arms'][name] = {pool: arm_stats(gs, reps, seed) for pool, gs in pools_of(games, holdout)}
    if baseline is not None:
        pairs, dropped, unpaired = make_pairs(baseline, subject)
        res['pairs'] = {}
        for pool, _ in pools_of([], holdout):
            keep = [p for p in pairs if pool == '全部' or (p[0]['map'] in holdout) == (pool == '留出池')]
            res['pairs'][pool] = pair_stats(keep, reps, seed)
        res['pair_list'], res['dropped'], res['unpaired'] = pairs, dropped, unpaired
    strata = sorted({(g['kind'], g['map']) for g in subject + (baseline or [])})
    for st in strata:
        row = {'kind': st[0], 'map': st[1]}
        for name, games in arms:
            gs = [g for g in games if (g['kind'], g['map']) == st]
            c = counts(gs)
            n = sum(c[k] for k in VALID)
            row[name] = {'n': n, 'counts': c,
                         'score': (sum(g['score'] for g in gs if g['res'] in VALID) / n) if n else None}
        if baseline is not None:
            ps = [(a, b) for a, b in res['pair_list'] if (a['kind'], a['map']) == st]
            row['pairs'] = len(ps)
            row['diff'] = (sum(b['score'] - a['score'] for a, b in ps) / len(ps)) if ps else None
            row['better'] = sum(1 for a, b in ps if b['score'] > a['score'])
            row['worse'] = sum(1 for a, b in ps if b['score'] < a['score'])
        res['per_map'].append(row)
    return res


def render(res, args, labels):
    L = []
    L.append('# pair.py 报告')
    L.append(f"受试臂 B：{labels['subject']}  ({args.subject})")
    if args.baseline:
        L.append(f"基线臂 A：{labels['baseline']}  ({args.baseline})")
    L.append(f'口径：得分率 = (胜 + 0.5 × (平 + 超时)) / 局数（panic 和 ECON 不合格局不计）；层 = (版本, 图)，聚类 = '
             f'(版本, 图, 种子)；自助法 {args.boot} 次，随机种子 {args.seed}；95% 区间取 2.5%/97.5% 分位，下界 = 2.5% 分位。')
    L.append(f"零加成 ECON 检查：{'开（--zero-bonus）' if args.zero_bonus else '关'}；留出池："
             f"{args.holdout if args.holdout else '未给（全部算开发池）'}")
    L.append('')
    L.append('## 每臂结果')
    L.append('| 臂 | 池 | 局 | 胜/负/平/超时 | 丢弃 panic/ECON | 判负(停机/作弊) | 得分率 | 95% 区间 | 超时率 | 决出局胜率 '
             '| 决出局时长中位数 | >25k 帧胜局占比 |')
    L.append('|---|---|---|---|---|---|---|---|---|---|---|---|')
    for name in ('baseline', 'subject'):
        if name not in res['arms']:
            continue
        for pool, s in res['arms'][name].items():
            c = s['counts']
            med = '-' if s['median_decided_len'] is None else f"{s['median_decided_len']:,.0f}"
            L.append(f"| {labels[name]} | {pool} | {s['n']} | {wldt(c)} | {c['P']}/{c['E']} | {c['fault']} | "
                     f"{f3(s['score'])} | [{f3(s['lo'])}, {f3(s['hi'])}] | {f3(s['timeout_rate'])} | "
                     f"{f3(s['decided_win_rate'])} | {med} | {f3(s['long_win_share'])} |")
    if res['pairs']:
        L.append('')
        L.append('## 换座位配对（B − A，同版本、同图、同种子、同座位、同对手）')
        L.append('| 池 | 对数 | B 好/B 差/相同 | A 得分率 | B 得分率 | 得分率差 | 95% 区间 | 主终点（下界 > 0） |')
        L.append('|---|---|---|---|---|---|---|---|')
        for pool, p in res['pairs'].items():
            verdict = '-' if p['lo'] is None else ('通过' if p['lo'] > 0 else '未通过')
            L.append(f"| {pool} | {p['n']} | {p['better']}/{p['worse']}/{p['same']} | {f3(p['a_score'])} | "
                     f"{f3(p['b_score'])} | {f3(p['diff'])} | [{f3(p['lo'])}, {f3(p['hi'])}] | {verdict} |")
    if args.hard_target:
        L.append('')
        L.append('## 硬目标（受试臂 B 对 Brutal 的得分率 95% 下界 > 0.5；开发池、留出池分报）')
        if not args.zero_bonus:
            L.append('注意：没开 --zero-bonus，没有核对受试座位是零加成经济；这一节只作参考，不能当硬目标判定。')
        L.append('| 池 | 局 | 得分率 | 95% 下界 | 超时率 | 决出局胜率 | 判定 |')
        L.append('|---|---|---|---|---|---|---|')
        for pool, s in res['arms']['subject'].items():
            if pool == '全部' and args.holdout:
                continue
            verdict = '-' if s['lo'] is None else ('通过' if s['lo'] > 0.5 else '未通过')
            L.append(f"| {pool} | {s['n']} | {f3(s['score'])} | {f3(s['lo'])} | {f3(s['timeout_rate'])} | "
                     f"{f3(s['decided_win_rate'])} | {verdict} |")
    L.append('')
    L.append('## 按图（点估计；每图只有几个种子，不给区间）')
    if args.baseline:
        L.append('| 版本 | 图 | A 局 | A 胜/负/平/超时 | A 得分率 | B 局 | B 胜/负/平/超时 | B 得分率 | 对数 | B 好/B 差 | 得分率差 |')
        L.append('|---|---|---|---|---|---|---|---|---|---|---|')
        for r in res['per_map']:
            a, b = r['baseline'], r['subject']
            L.append(f"| {r['kind']} | {r['map']} | {a['n']} | {wldt(a['counts'])} | {f3(a['score'])} | {b['n']} | "
                     f"{wldt(b['counts'])} | {f3(b['score'])} | {r['pairs']} | {r['better']}/{r['worse']} | "
                     f"{f3(r['diff'])} |")
    else:
        L.append('| 版本 | 图 | 局 | 胜/负/平/超时 | 丢弃 | 得分率 |')
        L.append('|---|---|---|---|---|---|')
        for r in res['per_map']:
            b = r['subject']
            L.append(f"| {r['kind']} | {r['map']} | {b['n']} | {wldt(b['counts'])} | "
                     f"{b['counts']['P'] + b['counts']['E']} | {f3(b['score'])} |")
    L.append('')
    L.append('## 丢弃、判负和提醒')
    any_note = False
    for key, a, b in res.get('dropped', []):
        any_note = True
        why = '; '.join(f"{lab} {g['res']} ({g['reason']})" for lab, g in (('A', a), ('B', b)) if g['res'] in DROPPED)
        L.append(f'- 整对丢弃 {_fmt_key(key)}：{why}')
    for key, side, g in res.get('unpaired', []):
        any_note = True
        L.append(f"- 未配对 {_fmt_key(key)}：只有{'基线臂' if side == 'baseline' else '受试臂'}有这局（{g['res']}）")
    for name in ('baseline', 'subject'):
        games = args._games.get(name) or []
        for g in games:
            if g['res'] in DROPPED and not args.baseline:
                any_note = True
                L.append(f"- 丢弃 {labels[name]} {_fmt_key(g['key'])}：{g['res']} ({g['reason']})")
            if g['flag']:
                any_note = True
                L.append(f"- 判负 {labels[name]} {_fmt_key(g['key'])}：{g['flag']}，{g['reason']}")
    warns = []
    for name in res['arms']:
        for pool, s in res['arms'][name].items():
            warns += [f'{labels[name]} {pool}：{w}' for w in s['warnings']]
    for pool, p in res['pairs'].items():
        warns += [f'配对 {pool}：{w}' for w in p['warnings']]
    for w in dict.fromkeys(warns):
        any_note = True
        L.append(f'- 提醒 {w}')
    if not any_note:
        L.append('- 无')
    if args.baseline:
        L.append('')
        L.append('## 逐对（A → B）')
        L.append(', '.join(f"{_fmt_key(a['key'])} {a['res']}->{b['res']}" for a, b in res['pair_list']))
    return '\n'.join(L) + '\n'


def _fmt_key(key):
    kind, mp, seed, seat = key
    return f'{kind}:{mp}-s{seed}-A{seat}'


def to_json(res, labels):
    def game(g):
        return {k: g[k] for k in ('kind', 'map', 'seed', 'seat', 'res', 'flag', 'reason', 'length', 'out')}
    out = {'labels': labels, 'arms': res['arms'], 'pairs': res['pairs'], 'per_map': res['per_map']}
    if 'pair_list' in res:
        out['pair_list'] = [[game(a), game(b)] for a, b in res['pair_list']]
        out['dropped'] = [[list(k), game(a), game(b)] for k, a, b in res['dropped']]
        out['unpaired'] = [[list(k), side, game(g)] for k, side, g in res['unpaired']]
    return out


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument('subject', help='the tested arm B: <dir>[:kind=..] or <meta.tsv>[:col=val,...]')
    ap.add_argument('--baseline', help='arm A, paired with B by (kind, map, seed, seat)')
    ap.add_argument('--subject-label')
    ap.add_argument('--baseline-label')
    ap.add_argument('--seat-col', help='meta column with the subject seat (default bot_seat, else vera_seat)')
    ap.add_argument('--hard-target', action='store_true', help="report B's hard-target test (lower bound > 0.5)")
    ap.add_argument('--zero-bonus', action='store_true',
                    help="check the subject seat's ECON lines show the zero-bonus economy; failing games count as E")
    ap.add_argument('--baseline-zero-bonus', action='store_true', help='the same check on the baseline arm')
    ap.add_argument('--holdout', help='holdout pool map list (eval/holdout-v1.tsv); other maps are development')
    ap.add_argument('--boot', type=int, default=10000, help='bootstrap replicates (default 10000)')
    ap.add_argument('--seed', type=int, default=20261214, help='bootstrap random seed (default 20261214)')
    ap.add_argument('--out', help='also write the report here')
    ap.add_argument('--json', help='write the numbers and every game as JSON here')
    args = ap.parse_args(argv)
    if args.boot < 1:
        ap.error('--boot must be at least 1')
    subject = load_games(args.subject, args.seat_col, args.zero_bonus)
    baseline = load_games(args.baseline, args.seat_col, args.baseline_zero_bonus) if args.baseline else None
    holdout = read_holdout(args.holdout) if args.holdout else None
    labels = {'subject': args.subject_label or _label(args.subject),
              'baseline': args.baseline_label or (_label(args.baseline) if args.baseline else None)}
    args._games = {'subject': subject, 'baseline': baseline}
    res = analyse(subject, baseline, holdout, args.boot, args.seed)
    text = render(res, args, labels)
    sys.stdout.write(text)
    if args.out:
        with open(args.out, 'w') as fh:
            fh.write(text)
    if args.json:
        with open(args.json, 'w') as fh:
            json.dump(to_json(res, labels), fh, ensure_ascii=False, indent=1)
    return 0


def _label(spec):
    path, opts = split_spec(spec)
    if opts:
        return ','.join(f'{k}={v}' for k, v in opts.items())
    parts = os.path.normpath(path).split(os.sep)
    return '/'.join(parts[-2:])


if __name__ == '__main__':
    sys.exit(main())
