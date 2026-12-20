"""Run a prepared two-seat D2 batch. Keep the original SC1 stream for each game."""
import argparse
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
import csv
import json
import os
from pathlib import Path
import subprocess
import sys
import traceback

import botlog


def outcome(end):
    flags = [end['final'][end['bots'][str(i)]['house']]['defeated'] for i in (1, 2)]
    if not end['hash'] or not 0 < end['ticks'] <= 60000:
        raise ValueError('incomplete end')
    if end['decided'] is not None:
        if sorted(flags) == ['false', 'true']:
            return 'win' + str(flags.index('false') + 1)
        if flags == ['true', 'true']:
            return 'draw'
    elif flags == ['false', 'false']:
        return 'timeout' if end['ticks'] == 60000 else 'early_unresolved'
    raise ValueError('inconsistent end')


def inspect(path):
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
    return dict(ticks=end['ticks'], hash=end['hash'], result=outcome(end), seats=seats)


def collect(args, rows):
    def game(row):
        name = row['game']
        path = args.out / (name + '.txt')
        cmd = [args.wrapper, args.sim, '--scenario', 'skirmish', '--threads', '1',
               '--ra2-dir', args.data, '--ticks', '60000', *json.loads(row['args']),
               '--bot', '1=' + args.bot, '--bot', '2=' + args.bot]
        if args.d2_exit:
            cmd.extend(['--d2-exit', args.d2_exit])
        with path.open('x') as log:
            rc = subprocess.call(cmd, stdout=log, stderr=subprocess.STDOUT)
        with Path(str(path) + '.exit').open('x') as marker:
            print(rc, file=marker)
        return dict(source='selfplay', game=name, exit=rc, command=cmd)

    with ThreadPoolExecutor(args.jobs) as pool:
        records = list(pool.map(game, rows))
    # Parse serially to bound peak memory for full game logs.
    counts = Counter()
    failed = False
    with (args.out / 'results.jsonl').open('x') as f:
        for record in records:
            try:
                record.update(inspect(args.out / (record['game'] + '.txt')))
                counts[record['result']] += 1
                seats = record['seats'].values()
                failed |= any(s['stopped'] != 'no' or not s['exploring'] or not s['selected'] or not s['ft']
                              or s['bad'] or s['gaps'] for s in seats)
                failed |= record['result'] == 'early_unresolved'
            except Exception as exc:
                record['error'] = str(exc)
                counts['invalid'] += 1
                failed = True
            failed |= record['exit'] != 0
            print(json.dumps(record), file=f)
    with (args.out / 'manifest.tsv').open('x', newline='') as f:
        writer = csv.writer(f, delimiter='\t', lineterminator='\n')
        writer.writerow(['out', 'opp', 'seed', 'exit'])
        for row, record in zip(rows, records):
            writer.writerow([record['game'] + '.txt', record['source'], row['seed'], record['exit']])
    print(dict(counts), 'decisive', counts['win1'] + counts['win2'], '/', len(rows))
    return int(failed)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('action', choices=['start', '_worker'])
    p.add_argument('plan', type=Path)
    p.add_argument('out', type=Path)
    for key in ('sim', 'bot', 'wrapper', 'data'):
        p.add_argument('--' + key, required=True)
    p.add_argument('--jobs', type=int, choices=range(12, 19), required=True)
    p.add_argument('--d2-exit', help='approved host mode and windows, if available')
    args = p.parse_args()
    if args.action == 'start':
        for path in (args.plan, args.sim, args.bot, args.wrapper, args.data):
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
