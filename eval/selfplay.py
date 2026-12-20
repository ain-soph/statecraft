"""Run a prepared two-seat D2 batch. Keep the original SC1 stream for each game."""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import csv
import json
import os
import re
from pathlib import Path
import subprocess
import sys
import traceback

import botlog


def outcome(end, report):
    """V2 only. The report rejects legacy logs and double defeat (no survivor).
    A prediction never awards points. Draws and timeouts score 0.2 per seat.
    """
    if (report['ticks'], report['final_hash']) != (end['ticks'], end['hash']):
        raise ValueError('report disagrees with log')
    houses = [end['bots'][str(i)]['house'] for i in (1, 2)]
    if set(houses) != {'Computer1', 'Computer2'} or set(end['final']) != set(houses):
        raise ValueError('invalid seat mapping')
    winner = report['winner']
    reason = report['end_reason']
    alive = [h for h in houses if end['final'][h]['defeated'] == 'false']
    if reason == 'natural':
        if alive != [winner] or end['decided'] != end['ticks'] or report['d3'] != winner:
            raise ValueError('invalid natural win')
        return 'win' + str(houses.index(winner) + 1), [int(h == winner) for h in houses]
    if winner or end['decided'] is not None or alive != houses:
        raise ValueError('inconsistent survivors')
    if reason == 'adjudicated' and report['predicted'] in houses and report['d3'] is None:
        return reason, [None, None]
    if reason in ('timeout', 'stalemate') and report['d3'] == 'draw':
        return ('draw' if reason == 'stalemate' else reason), [0.2, 0.2]
    raise ValueError('invalid V2 end')


def inspect(path, args):
    mode, windows = args.d2_exit_v2.split(',', 1)
    report = json.loads(subprocess.check_output(
        [sys.executable, args.report_v2, str(path), mode, '--cap', str(args.ticks),
         '--windows', windows], text=True))
    run = botlog.read_run(path)
    end = run['end']
    if set(run['seats']) != {1, 2} or set(end['bots']) != {'1', '2'}:
        raise ValueError('missing or unexpected seats')
    seats = {}
    for i, seat in run['seats'].items():
        bot = end['bots'][str(i)]
        counts = Counter(r.tag for r in seat.recs)
        selected = sum(r.f['sel'] for r in seat.recs if r.tag == 'cd')
        seats[i] = dict(launch=seat.launch_seat, stopped=bot['stopped'], peak=int(bot['ops_max']),
                        selected=selected, cd=counts['cd'], ft=counts['ft'], pr=counts['pr'],
                        xp=counts['xp'], bad=len(seat.bad), gaps=len(seat.q_jumps))
    with open(path, errors='replace') as f:
        active = {line.split('(seat ')[1].split(')')[0] for line in f
                  if '(seat ' in line and '): SC explore seat ' in line and
                  ' eps=100 tau_pct=75 profile=0' in line}
    for seat in seats.values():
        seat['exploring'] = str(seat['launch']) in active
    result, scores = outcome(end, report)
    return dict(report, hash=end['hash'], result=result, scores=scores, seats=seats)


def collect(args, rows):
    def game(row):
        name = row['game']
        path = args.out / (name + '.txt')
        cmd = [args.wrapper, args.sim, '--scenario', 'skirmish', '--threads', '1',
               '--ra2-dir', args.data, '--ticks', str(args.ticks), *row['options'],
               '--bot', '1=' + args.bot, '--bot', '2=' + args.bot]
        cmd.extend(['--d2-exit-v2', args.d2_exit_v2])
        with path.open('x') as log:
            rc = subprocess.call(cmd, stdout=log, stderr=subprocess.STDOUT)
        with Path(str(path) + '.exit').open('x') as marker:
            print(rc, file=marker)
        return dict(source='selfplay', game=name, exit=rc, command=cmd)

    for row in rows:
        opts = row['options'] = json.loads(row['args'])
        for flag, value in [('--computers', '2'), ('--seed', row['seed'])]:
            if opts.count(flag) != 1 or opts[opts.index(flag) + 1] != value:
                raise ValueError(f'invalid {flag}')
        if (opts.count('--difficulty') != 1 or not re.fullmatch(
                r'(vera|hard),(vera|hard)', opts[opts.index('--difficulty') + 1])
                or any(x.startswith(('--d2-', '--bot', '--ticks', '--threads', '--original-ai',
                                     '--previous-vera', '--legacy-commander')) for x in opts)):
            raise ValueError('invalid selfplay options')

    with ThreadPoolExecutor(args.jobs) as pool:
        records = list(pool.map(game, rows))
    # Parse serially to bound peak memory for full game logs.
    counts = Counter()
    failed = False
    with (args.out / 'results.jsonl').open('x') as f:
        for record in records:
            try:
                path = args.out / (record['game'] + '.txt')
                if record['exit'] or Path(str(path) + '.exit').read_text().strip() != '0':
                    raise ValueError('unsuccessful game exit')
                record.update(inspect(path, args))
                counts[record['end_reason']] += 1
                record['invalid'] = int(any(
                    s['stopped'] != 'no' or not s['exploring'] or not s['selected'] or not s['ft']
                    or s['bad'] or s['gaps'] for s in record['seats'].values()))
            except Exception as exc:
                record['error'] = str(exc)
                counts['invalid'] += 1
                record['invalid'] = 1
            failed |= bool(record['invalid'])
            print(json.dumps(record), file=f)
    with (args.out / 'manifest.tsv').open('x', newline='') as f:
        writer = csv.writer(f, delimiter='\t', lineterminator='\n')
        writer.writerow(['out', 'opp', 'seed', 'exit', 'invalid', 'mode', 'bots', 'map',
                         'frames', 'winner', 'end_reason', 'd3', 'predicted_winner',
                         'prediction_frame', 'engine_commit', 'includes_6706', 'd2_exit_v2'])
        for row, r in zip(rows, records):
            writer.writerow([str((args.out / (r['game'] + '.txt')).resolve()), r['source'],
                             row['seed'], r['exit'], r['invalid'], '1v1', 2, row['map'],
                             r.get('ticks'), r.get('winner') or '-', r.get('end_reason', 'invalid'),
                             r.get('d3') or '-', r.get('predicted') or '-',
                             r.get('trigger_frame') if r.get('predicted') else '-',
                             args.engine_commit, args.includes_6706, args.d2_exit_v2])
    print(dict(counts), 'decisive', counts['natural'], '/', len(rows))
    return int(failed)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('action', choices=['start', '_worker'])
    p.add_argument('plan', type=Path)
    p.add_argument('out', type=Path)
    for key in ('sim', 'bot', 'wrapper', 'data', 'report-v2'):
        p.add_argument('--' + key, required=True)
    p.add_argument('--jobs', type=int, choices=range(1, 19), required=True)
    p.allow_abbrev = False
    p.add_argument('--d2-exit-v2', required=True, metavar='MODE,N,M,K')
    p.add_argument('--ticks', type=int, default=60000)
    p.add_argument('--engine-commit', required=True)
    p.add_argument('--includes-6706', choices=['yes', 'no'], required=True)
    args = p.parse_args()
    if not re.fullmatch('[0-9a-f]{40}', args.engine_commit):
        p.error('expected full engine commit')
    if not re.fullmatch(r'(stop|verify),[0-9]+,[0-9]+,[0-9]+', args.d2_exit_v2):
        p.error('expected stop or verify followed by N,M,K')
    n, m, k = map(int, args.d2_exit_v2.split(',')[1:])
    if not (0 < args.ticks <= 60000 and 0 < n <= 60000 and 0 < m <= 60000 and 0 < k <= 100):
        p.error('invalid cap or windows')
    if args.action == 'start':
        for path in (args.plan, args.sim, args.bot, args.wrapper, args.data, args.report_v2):
            if not Path(path).exists():
                p.error(f'missing {path}')
        args.out.mkdir()
        with (args.out / 'batch.log').open('x') as log:
            proc = subprocess.Popen([sys.executable, __file__, '_worker', *sys.argv[2:]],
                                    stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT,
                                    start_new_session=True)
        (args.out / 'started').write_text(f'{proc.pid}\n')
        return 0
    rc = 1
    try:
        with args.plan.open() as f:
            rows = list(csv.DictReader(f, delimiter='\t'))
        if not rows or len(set(r['game'] for r in rows)) != len(rows) or any(
                Path(r['game']).name != r['game'] or r['source'] != 'selfplay' for r in rows):
            raise ValueError('invalid selfplay plan')
        rc = collect(args, rows)
    except Exception:
        traceback.print_exc()
    finally:
        tmp = args.out / 'exit.tmp'
        tmp.write_text(f'{rc}\n')
        os.replace(tmp, args.out / 'exit')
    return rc


if __name__ == '__main__':
    sys.exit(main())
