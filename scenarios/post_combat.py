#!/usr/bin/env python3
"""Paired A/B and assertion tables for the attack/defence families (families_combat.py). Run after post_scn.py
(it reads each run's result.json and the arm's .json spec).

    python3 post_combat.py <batch> [--root DIR]

Writes in batches/<batch>/:
  combat_ab.tsv       per family and spec['ab'] pair (arm_a vs arm_b, same variants): mean reward, own / enemy lost
                      value, exchange ratio, success, t_obj, and every spec['cmetrics'] value for both arms
  combat_asserts.tsv  per family, arm and assertion: pass / fail / na counts and the values
  combat_runs.tsv     one row per run (stopped flag, reward, losses, metrics)
"""
import argparse, json, math, os, statistics, sys
from collections import Counter, defaultdict

R = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, R)
from asserts_combat import exchange_ratio
import post_scn  # noqa: E402
import families_combat  # noqa: E402

from families_zt import FAMILIES_ZT  # noqa: E402

FAMS = set(families_combat.FAMILIES_COMBAT) | set(FAMILIES_ZT)


def num(x):
    return x if isinstance(x, (int, float)) and not isinstance(x, bool) else None


def mean(xs):
    xs = [x for x in xs if num(x) is not None]
    return round(statistics.fmean(xs), 3) if xs else None


def one(scn):
    meta = json.load(open(scn[:-4] + '.json'))
    out = scn[:-4] + '.out'
    row = dict(family=meta['family'], variant=meta['variant'], arm=meta['arm'], map=meta['map'], opp=meta['opp'])
    rp = f'{out}/result.json'
    if not os.path.exists(rp):
        ex = open(out + '.exit').read().strip() if os.path.exists(out + '.exit') else '-'
        row.update(exit=ex, ok=False)
        return row
    res = json.load(open(rp))
    s1 = res['seats'].get('1') or res['seats'].get(1) if res.get('seats') else None
    row.update(exit=res.get('exit'), ok=res.get('exit') == '0' and s1 is not None, invalid=res.get('invalid', 0), stopped=res.get('stopped', 0))
    if not row['ok']:
        return row
    run = post_scn.Run(out, meta)
    h1, h2 = run.house_last(1), run.house_last(2)
    own, en = float(h1['lost_value']), float(h2['lost_value'])
    ratio = exchange_ratio(own, en)
    row.update(reward=s1['reward'], own=own, enemy=en, xr=round(ratio, 2) if ratio is not None else None,
               success=s1['success'], t_obj=s1['t_obj'], asserts=s1['asserts'], ops=s1['ops'])
    if meta['family'] == 'v08':
        row['selected'] = post_scn.asserts_zt.operation_counts(run, 1)
    met = {}
    for name, kind, p in meta.get('cmetrics', []):
        try:
            _, v = post_scn.ASSERTS[kind](run, 1, p, {'fams': s1['ops']})
        except Exception as e:  # a metric must not stop the table
            v = f'error:{e}'
        met[name] = v
    row['metrics'] = met
    row['ab'] = meta.get('ab', [])
    row['entries'] = meta.get('entries', [])
    return row


def variation_summary(root, valid):
    """Pool operation counts across valid games of each arm, keeping profiles separate."""
    groups = defaultdict(Counter)
    for (fam, _, arm), row in valid.items():
        if fam == 'v08':
            groups[(fam, arm)].update(row['selected'])
        elif fam == 'v03':
            profile = row['asserts']['profile'][1]
            if profile is not None:
                groups[(fam, arm)][str(profile)] += 1
    if groups:
        with open(f'{root}/variation.tsv', 'w') as f:
            f.write('family\tarm\tcounts\tentropy_bits\n')
            for (fam, arm), counts in sorted(groups.items()):
                n = sum(counts.values())
                bits = round(sum(v/n * math.log2(n/v) for v in counts.values() if v), 3) if n else '-'
                f.write(f'{fam}\t{arm}\t{json.dumps(counts, sort_keys=True)}\t{bits}\n')


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('batch')
    ap.add_argument('--root', default=os.path.join(os.getenv('OUT_DIR', 'out'), 'batches'))
    a = ap.parse_args()
    root = f'{a.root}/{a.batch}'
    rows = []
    for line in open(f'{root}/jobs.tsv'):
        scn = line.split('\t')[0]
        if line.strip() and os.path.basename(os.path.dirname(os.path.dirname(scn))) in FAMS:
            rows.append(one(scn))
    with open(f'{root}/combat_runs.tsv', 'w') as f:
        f.write('family\tvariant\tarm\tmap\topp\texit\tstopped\tinvalid\treward\town_lost\tenemy_lost\txr\tsuccess\tt_obj\tmetrics\n')
        for r in rows:
            f.write(f"{r['family']}\t{r['variant']}\t{r['arm']}\t{r['map']}\t{r['opp']}\t{r.get('exit')}\t{r.get('stopped', '-')}\t{r.get('invalid', '-')}\t"
                    f"{r.get('reward')}\t{r.get('own')}\t{r.get('enemy')}\t{r.get('xr')}\t{r.get('success')}\t{r.get('t_obj')}\t"
                    f"{json.dumps(r.get('metrics', {}), ensure_ascii=False)}\n")
    by = {(r['family'], r['variant'], r['arm']): r for r in rows if r['ok'] and not r['stopped'] and not r['invalid']}
    variation_summary(root, by)
    stops = Counter((r['family'], r['arm']) for r in rows if r.get('stopped'))
    pairs = {}
    for r in rows:
        if r['ok']:
            for x in r['ab']:
                pairs[(r['family'], tuple(x))] = 1
    with open(f'{root}/combat_ab.tsv', 'w') as f:
        f.write('family\tarm_a\tarm_b\tpairs\tstopped_a\tstopped_b\treward_a\treward_b\treward_diff\ta_better\t'
                'own_lost_a\town_lost_b\tenemy_lost_a\tenemy_lost_b\txr_a\txr_b\tsuccess_a\tsuccess_b\tt_obj_a\tt_obj_b\tmetrics\n')
        for (fam, (aa, bb)) in sorted(pairs):
            ra, rb = [], []
            for (f2, v, arm), r in by.items():
                if f2 == fam and arm == aa and (fam, v, bb) in by:
                    ra.append(r)
                    rb.append(by[(fam, v, bb)])
            if not ra:
                continue
            d = [x['reward'] - y['reward'] for x, y in zip(ra, rb) if num(x['reward']) is not None and num(y['reward']) is not None]
            mets = []
            for k in ra[0].get('metrics', {}):
                mets.append(f"{k}={mean([x['metrics'].get(k) for x in ra])}/{mean([y['metrics'].get(k) for y in rb])}")
            sa = [x['success'] for x in ra if x['success'] is not None]
            sb = [y['success'] for y in rb if y['success'] is not None]
            f.write(f"{fam}\t{aa}\t{bb}\t{len(ra)}\t{stops[fam, aa]}\t{stops[fam, bb]}\t"
                    f"{mean([x['reward'] for x in ra])}\t{mean([y['reward'] for y in rb])}\t{mean(d)}\t"
                    f"{sum(1 for x in d if x > 0)}/{len(d)}\t"
                    f"{mean([x['own'] for x in ra])}\t{mean([y['own'] for y in rb])}\t"
                    f"{mean([x['enemy'] for x in ra])}\t{mean([y['enemy'] for y in rb])}\t"
                    f"{mean([x['xr'] for x in ra])}\t{mean([y['xr'] for y in rb])}\t"
                    f"{f'{sum(sa)}/{len(sa)}' if sa else '-'}\t{f'{sum(sb)}/{len(sb)}' if sb else '-'}\t"
                    f"{mean([x['t_obj'] for x in ra])}\t{mean([y['t_obj'] for y in rb])}\t{' '.join(mets) or '-'}\n")
    agg = defaultdict(lambda: {'pass': 0, 'fail': 0, 'na': 0, 'vals': [], 'stopped_fail': 0})
    for r in rows:
        if not r['ok'] or r['invalid']:
            continue
        for k, (st, v) in r['asserts'].items():
            g = agg[(r['family'], r['arm'], k)]
            if r['stopped']:
                g['stopped_fail'] += int(st == 'fail')
                continue
            g[st] += 1
            g['vals'].append(v)
    with open(f'{root}/combat_asserts.tsv', 'w') as f:
        f.write('family\tarm\tassert\tpass\tfail\tna\tfail_in_stopped_runs\tvalues\n')
        for (fam, arm, k), g in sorted(agg.items()):
            f.write(f"{fam}\t{arm}\t{k}\t{g['pass']}\t{g['fail']}\t{g['na']}\t{g['stopped_fail']}\t"
                    f"{','.join(str(v) for v in g['vals'])}\n")
    print(f'{root}: {len(rows)} runs; combat_ab.tsv combat_asserts.tsv combat_runs.tsv')


if __name__ == '__main__':
    main()
