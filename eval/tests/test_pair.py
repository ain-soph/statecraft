"""Unit tests for eval/pair.py on synthetic sim-bench logs (no games, no engine).

Run: python3 -m unittest discover -s eval/tests   (from the repository root)
The log lines copy the formats of sim-bench @ bbc59d12b3 (end lines, --watchers lines), the E0 ECON lines
(new-ai runs/p0/zero-bonus.md §3) and U1's bot / bot_audit lines (vera20k 6fe0d88f4e, PR #6352)."""
import csv
import io
import json
import os
import shutil
import sys
import tempfile
import unittest
from contextlib import redirect_stdout

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))
import pair  # noqa: E402

FOLD6337 = os.path.expanduser('~/workspace/pr-queue-20261213/fold6337/runs/pair')

def load(path):
    with open(path) as f:
        return json.load(f)


KIND = {1: 'computer, VERA AI', 2: 'computer, Original AI'}


def log_text(result, seat=1, *, watchers=True, end=None, kinds=None, bot=None, audit=None, econ=None,
             panic=False, probe_defeat=None):
    """A sim-bench output for a 2-computer game seen from `seat`.
    result: W/L/D/T from `seat`'s side. bot: dict of bot-line fields for `seat`; audit: bot_audit fields."""
    kinds = kinds or KIND
    other = 2 if seat == 1 else 1
    dead = {'W': {other}, 'L': {seat}, 'D': {1, 2}, 'T': set()}[result]
    end = end or (31000 if dead else 60000)
    out = ['loaded XMP08T2.MAP seed 0x00000001 in 0.3s: 5 houses (2 computer), 0 spawned, 34 live objects',
           'simulation_tick_ms=66', 'worker_threads=1']
    for e in econ or []:
        if 'ev=start' in e:
            out.append(e)
    if watchers:
        out.append('tick=2 defeated Watcher0 (watcher)')
    out.append('module_log tick=5 computer Computer9 (computer, bot) defeated=true')  # must be ignored
    for t in (900, 1800):
        for h in (1, 2):
            out.append(f'PROBE tick={t} house=Computer{h} ai="{kinds[h]}" defeated=false income=10 ref=1')
    if probe_defeat:
        for h in sorted(dead):
            out.append(f'PROBE tick={probe_defeat} house=Computer{h} ai="{kinds[h]}" defeated=true income=10 ref=0')
    if watchers and dead:
        for h in sorted(dead):
            out.append(f'tick={end} defeated Computer{h} ({kinds[h]})')
        if result != 'D':
            out.append(f'tick={end} match decided, left: Computer{seat if result == "W" else other} '
                       f'({kinds[seat if result == "W" else other]})')
    if panic:
        out.append("thread 'main' panicked at src/sim/world.rs:1:1:")
        return '\n'.join(out) + '\n'
    for e in econ or []:
        if 'ev=start' not in e:
            out.append(e)
    out.append(f'ticks={end} total_s=5.84 mean_ms=0.21 p50_ms=0.14 p95_ms=0.67 max_ms=9.12')
    out.append('ares=off')
    if bot is not None:
        b = {'seat': seat, 'house': f'Computer{seat}', 'launch_seat': seat + 1, 'file': 'statecraft.wasm',
             'sha256': 'ab' * 32, 'stopped': 'no', 'stop_tick': '-', 'frames': end, 'ops_p50': 1000,
             'ops_p99': 5000, 'ops_max': 9000, 'domains': '0xf', 'domains_seen': '0xf', 'reason': '-'}
        b.update(bot)
        out.append('bot ' + ' '.join(f'{k}={v}' for k, v in b.items()))
        a = {'seat': seat, 'add_money': 0, 'add_money_credits': 0, 'ignore_prerequisites': 0,
             'instant_production': 0, 'ignore_prerequisites_end': 0, 'instant_production_end': '0x0'}
        a.update(audit or {})
        out.append('bot_audit ' + ' '.join(f'{k}={v}' for k, v in a.items()))
    out.append('final_hash=d08ee77f783e23f2')
    for h in (1, 2):
        out.append(f'computer Computer{h} ({kinds[h]}) defeated={"true" if h in dead else "false"} buildings=3 '
                   f'objects=5 credits=100 spent=200 built=10 units_lost=3 buildings_lost=1')
    out.append('gattling_tails planned=0 charging=0')
    return '\n'.join(out) + '\n'


ZB_ECON = [
    'ECON seat=1 tick=0 ev=start pr=1 cmd=1 diff=0 rof=1.000000 grant=0 money=10000 pb=0.250000 rp=0.500000',
    'ECON seat=2 tick=0 ev=start pr=0 cmd=0 diff=0 rof=0.800000 grant=40000 money=50000 pb=0.250000 rp=0.500000',
    'ECON seat=1 tick=1234 ev=dock slot=0 bales=20 value=25 inc=1.000000 pr=1 pur=0 eff=0 ore_value=500 credited=500',
    'ECON seat=2 tick=1250 ev=dock slot=0 bales=20 value=25 inc=1.000000 pr=0 pur=0 eff=4 ore_value=500 credited=1000',
    'ECON seat=1 tick=9000 ev=sell site=bld type=NAPOWR pr=1 soy=0 cost=601 refund=300',
    'ECON seat=1 tick=30000 ev=sum docks=1 ore_value=500 credited=500 sells=1 cost=601 refund=300 pr=1 vmax=0',
    'ECON seat=2 tick=30000 ev=sum docks=1 ore_value=500 credited=1000 sells=0 cost=0 refund=0 pr=0 vmax=4',
]
# The same seat 1 with Vera's native economy (1 virtual purifier): not zero-bonus.
VERA_ECON = [e.replace('pur=0 eff=0 ore_value=500 credited=500', 'pur=0 eff=1 ore_value=500 credited=625')
             .replace('seat=1 tick=30000 ev=sum docks=1 ore_value=500 credited=500',
                      'seat=1 tick=30000 ev=sum docks=1 ore_value=500 credited=625').replace('vmax=0', 'vmax=1')
             for e in ZB_ECON]


class Tmp(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp(prefix='pair-test-')

    def tearDown(self):
        shutil.rmtree(self.dir)

    def write(self, rel, text, exit_code='0'):
        p = os.path.join(self.dir, rel)
        os.makedirs(os.path.dirname(p), exist_ok=True)
        with open(p, 'w') as f:
            f.write(text)
        if exit_code is not None:
            with open(p + '.exit', 'w') as f:
                f.write(f'{exit_code}\n')
        return p

    def arm(self, name, games, **kw):
        """games: {(map, seed, seat): result or (result, extra kwargs, exit)} -> directory of the arm."""
        for (mp, seed, seat), spec in games.items():
            res, extra, ex = (spec, {}, '0') if isinstance(spec, str) else spec
            self.write(f'{name}/{mp}-s{seed}-Russia-A{seat}.txt', log_text(res, seat, **{**kw, **extra}), ex)
        return os.path.join(self.dir, name)

    def run_cli(self, *argv):
        buf = io.StringIO()
        with redirect_stdout(buf):
            rc = pair.main(list(argv))
        self.assertEqual(rc, 0)
        return buf.getvalue()


class Classify(Tmp):
    def res(self, text, seat=1, exit_code='0', **kw):
        p = self.write('g.txt', text, exit_code)
        return pair.classify(p, seat, **kw)

    def test_win_loss_draw_timeout_watchers(self):
        self.assertEqual(self.res(log_text('W'))[0], 'W')
        self.assertEqual(self.res(log_text('L'))[0], 'L')
        self.assertEqual(self.res(log_text('D'))[0], 'D')
        self.assertEqual(self.res(log_text('T'))[0], 'T')

    def test_seat_two_view(self):
        self.assertEqual(self.res(log_text('W', seat=2), seat=2)[0], 'W')
        self.assertEqual(self.res(log_text('W', seat=2), seat=1)[0], 'L')

    def test_no_watchers_uses_end_lines(self):
        # RA2 template has no --watchers: no `tick=N defeated` lines, only the end lines (and PROBE).
        r = self.res(log_text('W', watchers=False, end=60000, probe_defeat=27900))
        self.assertEqual(r[0], 'W')
        self.assertEqual(r[3], 27900)  # decided length from the first PROBE defeated=true
        self.assertEqual(self.res(log_text('L', watchers=False))[0], 'L')
        self.assertEqual(self.res(log_text('T', watchers=False))[0], 'T')

    def test_decided_length_from_watch_line(self):
        r = self.res(log_text('L', end=27440))
        self.assertEqual((r[0], r[3]), ('L', 27440))
        self.assertIsNone(self.res(log_text('T'))[3])

    def test_labels_do_not_matter(self):
        # Seat-ini VERA and bot seats are found by seat number, not by the house label.
        for kinds in ({1: 'computer, seat VERA AI', 2: 'computer, Original AI'},
                      {1: 'computer, bot', 2: 'computer, Original AI'},
                      {1: 'computer, VERA AI, bot seat', 2: 'computer, Original AI'}):
            self.assertEqual(self.res(log_text('W', kinds=kinds))[0], 'W')

    def test_panic_and_broken_runs(self):
        self.assertEqual(self.res(log_text('W', panic=True), exit_code='101')[:3:2], ('P', 'exit 101'))
        self.assertEqual(self.res(log_text('W'), exit_code=None)[0], 'P')            # no .exit
        self.assertEqual(self.res(log_text('W', panic=True), exit_code='0')[0], 'P')  # exit 0 but no end lines
        self.assertEqual(pair.classify(os.path.join(self.dir, 'nope.txt'), 1)[0], 'P')

    def test_bot_stop_is_a_loss(self):
        r = self.res(log_text('W', bot={'stopped': 'yes', 'stop_tick': 4000,
                                        'reason': '"the bot statecraft.wasm on seat 2 stopped in on_frame: op limit"'}))
        self.assertEqual(r[:2], ('L', 'fault'))
        self.assertIn('op limit', r[2])
        self.assertEqual(self.res(log_text('W', bot={}))[0:2], ('W', ''))

    def test_cheat_is_a_loss(self):
        r = self.res(log_text('T', bot={}, audit={'add_money': 2, 'add_money_credits': 5000}))
        self.assertEqual(r[:2], ('L', 'cheat'))
        self.assertIn('add_money=2', r[2])

    def test_opponent_bot_stop_is_not_the_subjects_loss(self):
        text = log_text('W', seat=1).replace('final_hash=', 'bot seat=2 house=Computer2 launch_seat=3 file=x.wasm '
                                             'sha256=00 stopped=yes stop_tick=10 frames=9 ops_p50=1 ops_p99=1 '
                                             'ops_max=1 domains=0x0 domains_seen=0xf reason="x y"\nfinal_hash=')
        self.assertEqual(self.res(text)[0], 'W')

    def test_zero_bonus_check(self):
        self.assertEqual(self.res(log_text('W', econ=ZB_ECON), zero_bonus=True)[0], 'W')
        r = self.res(log_text('W', econ=VERA_ECON), zero_bonus=True)
        self.assertEqual(r[0], 'E')
        self.assertIn('eff=1', r[2])
        self.assertEqual(self.res(log_text('W'), zero_bonus=True)[0], 'E')  # no ECON lines at all
        self.assertEqual(self.res(log_text('W', econ=VERA_ECON))[0], 'W')    # check off
        bad_refund = [e.replace('refund=300', 'refund=601') for e in ZB_ECON]
        self.assertIn('sell', self.res(log_text('W', econ=bad_refund), zero_bonus=True)[2])


class Stats(unittest.TestCase):
    def test_quantile(self):
        xs = [0.0, 1.0, 2.0, 3.0, 4.0]
        self.assertEqual(pair.quantile(xs, 0.5), 2.0)
        self.assertAlmostEqual(pair.quantile(xs, 0.025), 0.1)
        self.assertEqual(pair.quantile([7.0], 0.975), 7.0)

    def test_bootstrap_reproducible(self):
        units = [(('yr', m), ('yr', m, s), (float((s * 7 + i) % 3) / 2,)) for m in 'ABC' for s in range(4)
                 for i in range(2)]
        a = pair.bootstrap(units, 2000, 1)
        b = pair.bootstrap(units, 2000, 1)
        c = pair.bootstrap(units, 2000, 2)
        self.assertEqual(a, b)
        self.assertNotEqual(a[1], c[1])
        self.assertLess(a[1][0][0], a[0][0])
        self.assertGreater(a[1][0][1], a[0][0])

    def test_stratified(self):
        # Map A always 1, map B always 0, two seeds each: every stratified replicate keeps two clusters per map,
        # so the pooled mean is exactly 0.5 each time; an unstratified bootstrap would spread.
        units = [(('yr', 'A'), ('yr', 'A', s), (1.0,)) for s in (1, 2)] + \
                [(('yr', 'B'), ('yr', 'B', s), (0.0,)) for s in (1, 2)]
        point, ci, warn = pair.bootstrap(units, 500, 3)
        self.assertEqual(point, (0.5,))
        self.assertEqual(ci, [(0.5, 0.5)])
        self.assertEqual(warn, [])

    def test_seed_clusters_hold_both_seats(self):
        # Seed 1: both seats win; seed 2: both lose. Clusters are seeds, so a replicate draws 0, 1/2 or 1 only.
        units = [(('yr', 'A'), ('yr', 'A', s), (v,)) for s, v in ((1, 1.0), (1, 1.0), (2, 0.0), (2, 0.0))]
        point, ci, _ = pair.bootstrap(units, 4000, 5)
        self.assertEqual(ci, [(0.0, 1.0)])

    def test_single_map_and_single_seed_warn(self):
        units = [(('yr', 'A'), ('yr', 'A', 1), (1.0,)), (('yr', 'A'), ('yr', 'A', 1), (0.5,))]
        point, ci, warn = pair.bootstrap(units, 100, 1)
        self.assertEqual(point, (0.75,))
        self.assertEqual(ci, [(0.75, 0.75)])
        self.assertTrue(any('only one map' in w for w in warn))
        self.assertTrue(any('one seed cluster' in w for w in warn))


class Report(Tmp):
    def test_timeout_scores_half_and_cannot_pass(self):
        games = {(m, s, seat): 'T' for m in ('XMP03T4', 'XMP08T2') for s in (1, 2, 3) for seat in (1, 2)}
        d = self.arm('allT', games)
        js = os.path.join(self.dir, 'r.json')
        out = self.run_cli(d, '--hard-target', '--boot', '200', '--json', js)
        s = load(js)['arms']['subject']['全部']
        self.assertEqual((s['score'], s['lo'], s['timeout_rate'], s['decided_win_rate']), (0.5, 0.5, 1.0, None))
        self.assertIn('| 全部 | 12 | 0.500 | 0.500 | 1.000 | - | 未通过 |', out)

    def test_hard_target_pass(self):
        games = {(m, s, seat): ('W' if (s + seat) % 4 else 'L') for m in ('XMP03T4', 'XMP08T2', 'XMP14T2')
                 for s in range(1, 7) for seat in (1, 2)}
        d = self.arm('strong', games)
        js = os.path.join(self.dir, 'r.json')
        out = self.run_cli(d, '--hard-target', '--boot', '1000', '--json', js)
        s = load(js)['arms']['subject']['全部']
        self.assertGreater(s['lo'], 0.5)
        self.assertIn('通过 |', out)
        self.assertIn('没开 --zero-bonus', out)

    def test_pairs_panic_dropped_whole_and_listed(self):
        keys = [(m, s, seat) for m in ('XMP03T4', 'XMP08T2') for s in (1, 2) for seat in (1, 2)]
        a = {k: 'L' for k in keys}
        b = {k: 'W' for k in keys}
        b[('XMP08T2', 2, 1)] = ('W', {'panic': True}, '101')
        a[('XMP03T4', 1, 2)] = ('T', {'panic': True}, '101')
        da, db = self.arm('A', a), self.arm('B', b)
        os.remove(os.path.join(db, 'XMP03T4-s2-Russia-A1.txt'))
        os.remove(os.path.join(db, 'XMP03T4-s2-Russia-A1.txt.exit'))
        js = os.path.join(self.dir, 'r.json')
        out = self.run_cli(db, '--baseline', da, '--boot', '300', '--json', js)
        r = load(js)
        p = r['pairs']['全部']
        self.assertEqual((p['n'], p['better'], p['diff'], p['a_score'], p['b_score']), (5, 5, 1.0, 0.0, 1.0))
        self.assertEqual(len(r['dropped']), 2)
        self.assertEqual(len(r['unpaired']), 1)
        self.assertIn('整对丢弃 yr:XMP08T2-s2-A1：B P (exit 101)', out)
        self.assertIn('整对丢弃 yr:XMP03T4-s1-A2：A P (exit 101)', out)
        self.assertIn('未配对 yr:XMP03T4-s2-A1', out)
        # Each arm alone drops only its own panic game.
        self.assertEqual(r['arms']['baseline']['全部']['n'], 7)
        self.assertEqual(r['arms']['subject']['全部']['n'], 6)

    def test_single_map_sample(self):
        a = self.arm('A', {('XMP08T2', 1, 1): 'L', ('XMP08T2', 1, 2): 'T'})
        b = self.arm('B', {('XMP08T2', 1, 1): 'W', ('XMP08T2', 1, 2): 'T'})
        js = os.path.join(self.dir, 'r.json')
        out = self.run_cli(b, '--baseline', a, '--hard-target', '--boot', '50', '--json', js)
        p = load(js)['pairs']['全部']
        self.assertEqual((p['n'], p['diff'], p['lo'], p['hi']), (2, 0.5, 0.5, 0.5))
        self.assertIn('only one map', out)
        self.assertIn('one seed cluster', out)

    def test_holdout_pools(self):
        games = {('XMP03T4', s, seat): 'W' for s in (1, 2) for seat in (1, 2)}
        games.update({('XMP99T2', s, seat): 'L' for s in (1, 2) for seat in (1, 2)})
        d = self.arm('arm', games)
        ho = self.write('holdout-v1.tsv', 'kind\tmap\tclass\nyr\tXMP99T2.MAP\tland\n', exit_code=None)
        js = os.path.join(self.dir, 'r.json')
        out = self.run_cli(d, '--hard-target', '--holdout', ho, '--boot', '100', '--json', js)
        arms = load(js)['arms']['subject']
        self.assertEqual((arms['开发池']['score'], arms['留出池']['score'], arms['全部']['score']), (1.0, 0.0, 0.5))
        self.assertIn('| 开发池 | 4 | 1.000 | 1.000', out)
        self.assertIn('| 留出池 | 4 | 0.000 | 0.000', out)

    def test_meta_source_and_filters(self):
        rows = []
        for arm, res in (('zb-a6337-hard', 'L'), ('zb-adef-hard', 'W')):
            for seat in (1, 2):
                p = self.write(f'X2/T7/{arm}/XMP08T2-s1-Russia-A{seat}.txt', log_text(res, seat, econ=ZB_ECON
                               if seat == 1 else None))
                rows.append({'batch': 'X2', 'test': 'T7', 'arm': arm, 'out': p, 'kind': 'yr', 'map': 'XMP08T2',
                             'seed': '1', 'vera_seat': str(seat)})
        meta = os.path.join(self.dir, 'X2.meta.tsv')
        with open(meta, 'w', newline='') as f:
            w = csv.DictWriter(f, fieldnames=list(rows[0]), delimiter='\t')
            w.writeheader()
            w.writerows(rows)
        js = os.path.join(self.dir, 'r.json')
        self.run_cli(f'{meta}:arm=zb-adef-hard', '--baseline', f'{meta}:arm=zb-a6337-hard', '--boot', '50',
                     '--json', js)
        r = load(js)
        self.assertEqual(r['labels'], {'subject': 'arm=zb-adef-hard', 'baseline': 'arm=zb-a6337-hard'})
        self.assertEqual(r['pairs']['全部']['n'], 2)
        self.assertEqual(r['pairs']['全部']['diff'], 1.0)
        # --zero-bonus: seat 2 has no ECON lines here, so its games become E and the pair drops.
        self.run_cli(f'{meta}:arm=zb-adef-hard', '--baseline', f'{meta}:arm=zb-a6337-hard', '--zero-bonus',
                     '--boot', '50', '--json', js)
        r = load(js)
        self.assertEqual(r['pairs']['全部']['n'], 1)
        self.assertEqual(r['dropped'][0][2]['res'], 'E')

    def test_bootstrap_seed_reproducible_cli(self):
        games = {(m, s, seat): 'WLT'[(s * seat + len(m)) % 3] for m in ('XMP03T4', 'XMP04T8') for s in (1, 2, 3)
                 for seat in (1, 2)}
        d = self.arm('arm', games)
        self.assertEqual(self.run_cli(d, '--boot', '500', '--seed', '9'), self.run_cli(d, '--boot', '500', '--seed', '9'))


@unittest.skipUnless(os.path.isdir(os.path.join(FOLD6337, 'main60', 'P1')), 'fold6337 data not on this machine')
class Fold6337Regression(unittest.TestCase):
    """fold6337/checkpoint.md: vs Brutal 19/23/18 -> 21/20/19 (W/L/T), paired 12/8; vs fair Original 50/0/10 -> 52/0/8."""

    def run_pair(self, part):
        js = os.path.join(tempfile.mkdtemp(prefix='pair-fold-'), 'r.json')
        try:
            with redirect_stdout(io.StringIO()):
                pair.main([f'{FOLD6337}/on60/{part}', '--baseline', f'{FOLD6337}/main60/{part}', '--boot', '200',
                           '--json', js])
            return load(js)
        finally:
            shutil.rmtree(os.path.dirname(js))

    def test_brutal(self):
        r = self.run_pair('P1')
        a, b = r['arms']['baseline']['全部']['counts'], r['arms']['subject']['全部']['counts']
        self.assertEqual((a['W'], a['L'], a['D'], a['T'], a['P']), (19, 23, 0, 18, 0))
        self.assertEqual((b['W'], b['L'], b['D'], b['T'], b['P']), (21, 20, 0, 19, 0))
        self.assertEqual((r['pairs']['全部']['better'], r['pairs']['全部']['worse']), (12, 8))

    def test_fair(self):
        r = self.run_pair('P3')
        a, b = r['arms']['baseline']['全部']['counts'], r['arms']['subject']['全部']['counts']
        self.assertEqual((a['W'], a['L'], a['T']), (50, 0, 10))
        self.assertEqual((b['W'], b['L'], b['T']), (52, 0, 8))
        self.assertEqual((r['pairs']['全部']['better'], r['pairs']['全部']['worse']), (4, 2))


if __name__ == '__main__':
    unittest.main()
