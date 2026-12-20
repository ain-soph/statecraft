#!/usr/bin/env python3
"""After a scenario batch: per run the scenario reward (terms), the behaviour assertions (pass/fail/na), the D1 exports
(botlog check / decisions / labels / lanes, same format as D2) and the tactic families used; then per batch
manifest.tsv, summary.tsv (family x arm) and ab.tsv (paired arm - base differences).

    python3 post_scn.py <batch> [--root DIR]      (safe to rerun)

Seat keys: scenario seat N is game seat N+1, so botlog calls it `L<N+1>`.
"""
import argparse, csv, json, math, os, statistics, sys
from collections import Counter, defaultdict

R = os.path.dirname(os.path.abspath(__file__))
BOTLOG_DIR = os.path.dirname(os.getenv('SCN_BOTLOG') or os.path.join(os.path.dirname(__file__), '../eval/botlog.py'))
sys.path.insert(0, BOTLOG_DIR)
import asserts_zt
import botlog  # noqa: E402
import post_econ  # noqa: E402  (E/J lanes: extra terms, assertions, ab_metrics.tsv)

DEAD = {'death', 'gone', 'sold'}
YARDS = {'GACNST', 'NACNST', 'YACNST'}
MCVS = {'AMCV', 'SMCV', 'PCV'}


def tsv(path):
    with open(path) as f:
        return list(csv.DictReader(f, delimiter='\t'))


class Run:
    def __init__(self, out, meta):
        self.out, self.meta = out, meta
        self.runtxt = {}
        self.modules = []
        self.empty_orders = {}
        for line in open(f'{out}/run.txt'):
            p = line.rstrip('\n').split('\t')
            if p[0] == 'units_zero_reason':
                self.empty_orders[p[1]] = int(p[2])
            elif p[0] == 'module':
                self.modules.append(p[1:])
            elif len(p) >= 2:
                self.runtxt.setdefault(p[0], p[1:])
        self.setup = int(self.runtxt.get('setup_frame', ['0'])[0])
        self.final = int(self.runtxt.get('final_frame', ['0'])[0])
        self.starts = {}
        for k, v in self.runtxt.items():
            if k.startswith('seat') and k[4:].isdigit() and v[-1].startswith('start='):
                x, y = v[-1][6:].split(',')
                self.starts[int(k[4:])] = (int(x), int(y))
        self.track = tsv(f'{out}/track.tsv')
        self.events = tsv(f'{out}/events.tsv')
        self.houses = tsv(f'{out}/houses.tsv')
        self.samples = sorted({int(r['frame']) for r in self.track})
        self.ids = defaultdict(set)          # tag -> ids at the setup sample
        first = self.samples[0] if self.samples else 0
        for r in self.track:
            if int(r['frame']) == first and r['state'] == 'alive':
                self.ids[r['tag']].add(r['id'])
        self.owner0 = {r['id']: r['owner'] for r in self.track if int(r['frame']) == first}
        self.lost = defaultdict(list)        # tag -> [frame] of each loss (death, gone, sold, captured)
        for e in self.events:
            for tag, ids in self.ids.items():
                if e['id'] in ids and (e['event'] in DEAD or (e['event'] == 'owner' and e['owner'] != self.owner0.get(e['id']))):
                    self.lost[tag].append(int(e['frame']))
        self.pos = defaultdict(dict)         # frame -> {id: (tag, x, y)} alive
        for r in self.track:
            if r['state'] == 'alive' and r['x'] not in ('', '-'):
                self.pos[int(r['frame'])][r['id']] = (r['tag'], int(r['x']), int(r['y']), r['type'], r['owner'])

    def n(self, tag):
        return len(self.ids.get(tag, ()))

    def kill_frac(self, tag, until=None):
        n = self.n(tag)
        if not n:
            return None
        k = sum(1 for f in self.lost[tag] if until is None or f <= until)
        return min(1.0, k / n)

    def frame_kill(self, tag, pct):
        n = self.n(tag)
        if not n:
            return None
        need = math.ceil(n * pct / 100)
        fs = sorted(self.lost[tag])
        return fs[need - 1] if len(fs) >= need and need > 0 else None

    def first_loss(self, tag):
        return min(self.lost[tag]) if self.lost[tag] else None

    def house_last(self, seat):
        rows = [r for r in self.houses if r['seat'] == str(seat)]
        return rows[-1] if rows else None

    def alive_of(self, frame, tag):
        return [(x, y) for (t, x, y, _, _) in self.pos.get(frame, {}).values() if t == tag]


def dist(a, b):
    return math.hypot(a[0] - b[0], a[1] - b[1])


def event_frame(run, ev):
    kind = ev[0]
    if kind == 'kill_frac':
        return run.frame_kill(ev[1], ev[2])
    if kind == 'first_loss':
        return run.first_loss(ev[1])
    raise ValueError(kind)


# ------------------------------------------------------------------------------------------------ reward terms
def terms(run, seat, spec_terms):
    out, total, wsum = {}, 0.0, 0.0
    other = 2 if seat == 1 else 1
    for kind, tag, w in spec_terms:
        if kind == 'kill':
            v = run.kill_frac(tag)
        elif kind == 'survive':
            k = run.kill_frac(tag)
            v = None if k is None else 1 - k
        elif kind == 'trade':
            me, op = run.house_last(seat), run.house_last(other)
            ratio = asserts_combat.exchange_ratio(float(me['lost_value']), float(op['lost_value']))
            # Full credit for breaking even or better. An idle force earns no survival bonus.
            v = min(1.0, ratio) if ratio is not None else 0.0
        elif kind == 'exch':
            me, op = run.house_last(seat), run.house_last(other)
            o, e = float(me['lost_value']), float(op['lost_value'])
            v = (e - o) / (e + o + 500)
        elif kind == 'yard_alive':
            v = yard_alive(run, seat)
        # Economy uses role groups for alive. Tactical scenarios use TYPES:N.
        elif kind in asserts_zt.TERMS and (kind != 'alive' or ':' in tag):
            v = asserts_zt.TERMS[kind](run, seat, tag)
        elif kind in post_econ.TERMS:
            v = post_econ.TERMS[kind](run, seat, tag)
        else:
            raise ValueError(kind)
        out[f'{kind}:{tag}' if tag else kind] = None if v is None else round(v, 4)
        if v is not None:
            total += w * v
            wsum += w
    return out, (round(total / wsum, 4) if wsum else None)


def yard_alive(run, seat):
    owner = f'Computer{seat}'
    last = run.samples[-1]
    have = [t for (_, _, _, t, o) in run.pos.get(last, {}).values() if o == owner]
    if any(t in YARDS for t in have):
        return 1.0
    if any(t in MCVS for t in have):
        return 0.7
    return 0.0


# ------------------------------------------------------------------------------------------------ assertions
def a_fam_used(run, seat, p, ctx):
    fams = p['fam'] if isinstance(p['fam'], (list, tuple)) else [p['fam']]
    n = sum(ctx['fams'].get(f, 0) for f in fams)
    return ('pass' if n > 0 else 'fail'), n


def a_no_dither(run, seat, p, ctx):
    """Back-and-forth along the line between the starts: per unit, a reversal is a swing of >= `swing` cells (default
    5) against the direction of the last swing (hysteresis, so jostling in a fight does not count); fail when some
    unit has more than max_rev reversals within `window` frames."""
    a, b = run.starts.get(1), run.starts.get(2)
    if not a or not b:
        return 'na', None
    ux, uy = (b[0] - a[0]) / (dist(a, b) or 1), (b[1] - a[1]) / (dist(a, b) or 1)
    swing = p.get('swing', 5)
    proj = defaultdict(list)
    for f in run.samples:
        for i, (t, x, y, _, _) in run.pos.get(f, {}).items():
            if t == p['tag']:
                proj[i].append((f, x * ux + y * uy))
    if not proj:
        return 'na', None
    worst = 0
    for seq in proj.values():
        revs, direction, ext = [], 0, seq[0][1]
        for f, v in seq[1:]:
            if direction >= 0 and v > ext or direction <= 0 and v < ext:
                if direction == 0 and abs(v - ext) >= swing:
                    direction = 1 if v > ext else -1
                if direction:
                    ext = v
                continue
            if abs(v - ext) >= swing:
                if direction:
                    revs.append(f)
                direction, ext = (1 if v > ext else -1), v
        for i, f in enumerate(revs):
            worst = max(worst, sum(1 for g in revs[i:] if g - f <= p['window']))
    return ('pass' if worst <= p['max_rev'] else 'fail'), worst


def a_concentrate(run, seat, p, ctx):
    """At the first loss of a `near` object: the share of the alive `tag` units within r cells of where it stood."""
    f0 = run.first_loss(p['near'])
    if f0 is None:
        return 'na', None
    ids = run.ids[p['near']]
    where, fs = None, [f for f in run.samples if f <= f0]
    for f in reversed(fs):
        hit = [(x, y) for i, (t, x, y, _, _) in run.pos[f].items() if i in ids]
        if hit:
            tags = p['tag'] if isinstance(p['tag'], (list, tuple)) else [p['tag']]
            tanks = [u for tag in tags for u in run.alive_of(f, tag)]
            if not tanks:
                return 'na', None
            best = max(sum(1 for t in tanks if dist(t, d) <= p['r']) for d in hit)
            share = 100 * best / len(tanks)
            return ('pass' if share >= p['min_share'] else 'fail'), round(share)
    return 'na', None


def a_before(run, seat, p, ctx):
    fa, fb = event_frame(run, p['a']), event_frame(run, p['b'])
    if fa is None and fb is None:
        return 'na', None
    if fa is None:
        return 'fail', fb
    return ('pass' if fb is None or fa <= fb else 'fail'), fa - (fb if fb is not None else run.final)


def a_kill_before(run, seat, p, ctx):
    return a_before(run, seat, {'a': ('kill_frac', p['tag'], p['frac']), 'b': p['before']}, ctx)


def a_keep_off(run, seat, p, ctx):
    until = run.frame_kill(*p['until_kill']) or run.final
    near = tot = 0
    for f in run.samples:
        if f > until:
            break
        enemies = run.alive_of(f, p['from'])
        for t in run.alive_of(f, p['tag']):
            tot += 1
            near += any(dist(t, e) <= p['r'] for e in enemies)
    if not tot:
        return 'na', None
    share = 100 * near / tot
    return ('pass' if share <= p['max_share'] else 'fail'), round(share)


def a_screened(run, seat, p, ctx):
    exposed = threat = 0
    for f in run.samples:
        en, esc = run.alive_of(f, p['enemy']), run.alive_of(f, p['escort'])
        for v in run.alive_of(f, p['tag']):
            if any(dist(v, e) <= p['r_enemy'] for e in en):
                threat += 1
                exposed += not any(dist(v, s) <= p['r_escort'] for s in esc)
    if not threat:
        return 'na', None
    share = 100 * exposed / threat
    return ('pass' if share <= p['max_share'] else 'fail'), round(share)


def a_yard_ok(run, seat, p, ctx):
    v = yard_alive(run, seat)
    return ('pass' if v > 0 else 'fail'), v


ASSERTS = {'fam_used': a_fam_used, 'no_dither': a_no_dither, 'concentrate': a_concentrate, 'before': a_before,
           'kill_before': a_kill_before, 'keep_off': a_keep_off, 'screened': a_screened, 'yard_ok': a_yard_ok}
ASSERTS.update(post_econ.ASSERTS)
import asserts_combat  # noqa: E402  (A/S/I/D/C/G/H lanes, families_combat.py)
ASSERTS.update(asserts_combat.ASSERTS_COMBAT)
ASSERTS.update(asserts_zt.ASSERTS)


# ------------------------------------------------------------------------------------------------ one run
def post_run(scn):
    meta = json.load(open(scn[:-4] + '.json'))
    out = scn[:-4] + '.out'
    res_path = f'{out}/result.json'
    ex = open(out + '.exit').read().strip() if os.path.exists(out + '.exit') else '-'
    if ex != '0' or not os.path.exists(f'{out}/run.txt'):
        return dict(meta=meta, out=out, exit=ex)
    run = Run(out, meta)
    log = botlog.read_run(f'{out}/bot.log')
    stopped = [m for m in run.modules if m[0].startswith('Bot') and m[1] != 'running']
    bad = sum(len(s.bad) + len(s.lane_bad) for s in log['seats'].values())
    bad += sum(len(botlog.xp_problems(s)) for s in log['seats'].values())
    for kind, fn in (('decisions', botlog.decisions), ('labels', botlog.labels), ('lanes', botlog.lanes)):
        with open(f'{out}/{kind}.jsonl', 'w') as f:
            for d in fn(log):
                d = dict(d, source='scn', family=meta['family'], variant=meta['variant'], arm=meta['arm'])
                f.write(json.dumps(d, separators=(',', ':')) + '\n')
    bot_seats = [1, 2] if meta['opp'] == 'bot' else [1]
    seats = {}
    for seat in bot_seats:
        sl = log['seats'].get(f'L{seat + 1}')
        fams, xp, xp_ex = Counter(), Counter(), 0
        if sl is not None:
            for rec in sl.recs:
                if rec.tag == 'oo':
                    fams[rec['fam']] += 1
                elif rec.tag == 'xp':
                    xp[rec['fam']] += 1
                    xp_ex += int(rec['ex'])
        spec_terms = meta['score'] if seat == 1 else meta.get('score2', meta['score'])
        tv, reward = terms(run, seat, spec_terms)
        ctx = {'fams': fams}
        asserts = {}
        if seat == 1:
            for name, p in meta['asserts']:
                status, value = ASSERTS[name](run, seat, p, ctx)
                asserts[p.get('name', name if name not in asserts else f'{name}:{p.get("tag")}')] = [status, value]
        obj = meta.get('time_obj')
        tag = obj if seat == 1 else ('byard' if obj == 'eyard' else obj)
        t_obj = run.frame_kill(tag, 100) if tag else None
        seats[seat] = dict(reward=reward, terms=tv, asserts=asserts, ops=dict(fams), xp=dict(xp), xp_explored=xp_ex,
                           success=(None if not tag else t_obj is not None),
                           t_obj=None if t_obj is None else t_obj - run.setup,
                           decisions=len([1 for _ in open(f'{out}/decisions.jsonl')]))
    res = dict(meta={k: meta[k] for k in ('family', 'variant', 'arm', 'map', 'opp', 'side', 'eside', 'ticks')},
               out=out, exit=ex, frames=run.final - run.setup, stopped=len(stopped), invalid=bad, seats=seats)
    if 'units_zero' in run.runtxt:
        res['units_zero'] = int(run.runtxt['units_zero'][0])
        res['units_zero_reason'] = run.empty_orders
    if meta.get('metrics'):
        res['metrics'] = post_econ.run_metrics(run, meta)
    json.dump(res, open(res_path, 'w'), indent=1, ensure_ascii=False)
    return res


def mean(xs):
    xs = [x for x in xs if x is not None]
    return round(statistics.fmean(xs), 3) if xs else None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('batch')
    ap.add_argument('--root', default=os.path.join(os.getenv('OUT_DIR', 'out'), 'batches'))
    a = ap.parse_args()
    root = f'{a.root}/{a.batch}'
    res = [post_run(line.split('\t')[0]) for line in open(f'{root}/jobs.tsv') if line.strip()]
    with open(f'{root}/manifest.tsv', 'w') as f:
        f.write('family\tvariant\tarm\tmap\topp\texit\tframes\tstopped\tinvalid\tseat\treward\tsuccess\tt_obj\t'
                'decisions\tasserts\tops\n')
        for r in res:
            m = r['meta']
            if r.get('exit') != '0' or 'seats' not in r:
                f.write(f"{m['family']}\t{m['variant']}\t{m['arm']}\t{m['map']}\t{m['opp']}\t{r.get('exit')}\t-\t-\t-\t-\t-\t-\t-\t-\t-\t-\n")
                continue
            for seat, s in r['seats'].items():
                asr = ','.join(f'{k}={v[0]}' for k, v in s['asserts'].items())
                ops = ','.join(f'{k}:{v}' for k, v in sorted(s['ops'].items()))
                f.write(f"{m['family']}\t{m['variant']}\t{m['arm']}\t{m['map']}\t{m['opp']}\t{r['exit']}\t{r['frames']}\t"
                        f"{r['stopped']}\t{r['invalid']}\t{seat}\t{s['reward']}\t{s['success']}\t{s['t_obj']}\t"
                        f"{s['decisions']}\t{asr}\t{ops}\n")
    groups = defaultdict(list)
    for r in res:
        if r.get('exit') == '0' and 'seats' in r:
            groups[(r['meta']['family'], r['meta']['arm'])].append(r)
    with open(f'{root}/summary.tsv', 'w') as f:
        f.write('family\tarm\truns\tfailed_runs\tstopped_runs\treward\tsuccess_rate\texch\tlost_own\tlost_enemy\t'
                'assert_pass\tfam_use\n')
        fails = Counter((r['meta']['family'], r['meta']['arm']) for r in res if r.get('exit') != '0')
        for (fam, arm), rs in sorted(groups.items()):
            s1 = [r['seats']['1'] if '1' in r['seats'] else r['seats'][1] for r in rs]
            succ = [s['success'] for s in s1 if s['success'] is not None]
            ap_ = defaultdict(lambda: [0, 0])
            for s in s1:
                for k, (st, _) in s['asserts'].items():
                    if st != 'na':
                        ap_[k][1] += 1
                        ap_[k][0] += st == 'pass'
            famc = Counter()
            for s in s1:
                famc.update(s['ops'])
            tot = sum(famc.values()) or 1
            own, enemy = [], []
            for r in rs:
                h = {}
                for row in tsv(f"{r['out']}/houses.tsv"):
                    h[row['seat']] = row
                own.append(float(h['1']['lost_value']))
                enemy.append(float(h['2']['lost_value']))
            f.write(f"{fam}\t{arm}\t{len(rs)}\t{fails[(fam, arm)]}\t{sum(1 for r in rs if r['stopped'])}\t"
                    f"{mean([s['reward'] for s in s1])}\t"
                    f"{round(sum(succ) / len(succ), 3) if succ else '-'}\t{mean([s['terms'].get('exch') for s in s1])}\t"
                    f"{round(statistics.median(own))}\t{round(statistics.median(enemy))}\t"
                    f"{','.join(f'{k}={v[0]}/{v[1]}' for k, v in sorted(ap_.items())) or '-'}\t"
                    f"{','.join(f'{k}:{round(100 * v / tot)}%' for k, v in famc.most_common()) or '-'}\n")
    # Paired A/B: arm minus base on the same variant.
    by = {(r['meta']['family'], r['meta']['variant'], r['meta']['arm']): r for r in res if r.get('exit') == '0' and 'seats' in r}
    with open(f'{root}/ab.tsv', 'w') as f:
        f.write('family\tarm\tpairs\treward_diff_mean\treward_diff_median\tarm_better\n')
        diffs = defaultdict(list)
        for (fam, v, arm), r in by.items():
            b = by.get((fam, v, 'base'))
            if arm == 'base' or not b:
                continue
            ra = (r['seats'].get('1') or r['seats'].get(1))['reward']
            rb = (b['seats'].get('1') or b['seats'].get(1))['reward']
            if ra is not None and rb is not None:
                diffs[(fam, arm)].append(ra - rb)
        for (fam, arm), d in sorted(diffs.items()):
            f.write(f'{fam}\t{arm}\t{len(d)}\t{round(statistics.fmean(d), 3)}\t{round(statistics.median(d), 3)}\t'
                    f'{sum(x > 0 for x in d)}/{len(d)}\n')
    post_econ.ab_metrics(root, res)
    print(f'{root}: {len(res)} runs; manifest.tsv summary.tsv ab.tsv ab_metrics.tsv')


if __name__ == '__main__':
    main()
