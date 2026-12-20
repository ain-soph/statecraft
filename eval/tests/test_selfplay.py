import csv
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import pair
from selfplay import collect, outcome


class ManifestTest(unittest.TestCase):
    def test_exit_matches_manifest_even_on_failure(self):
        with tempfile.TemporaryDirectory() as tmp, patch('selfplay.subprocess.call', return_value=7) as call:
            args = SimpleNamespace(out=Path(tmp), jobs=1, wrapper='', sim='', data='', bot='',
                                   d2_exit_v2='verify,6000,3000,15', ticks=60000,
                                   engine_commit='a' * 40, includes_6706='no')
            row = dict(game='g', seed='42', map='test',
                       args='["--computers","2","--difficulty","vera,hard","--seed","42"]')
            self.assertEqual(collect(args, [row]), 1)
            cmd = call.call_args.args[0]
            self.assertEqual(cmd[-2:], ['--d2-exit-v2', args.d2_exit_v2])
            self.assertNotIn('--d2-exit', cmd)
            with (args.out / 'manifest.tsv').open() as f:
                entry, = csv.DictReader(f, delimiter='\t')
            self.assertEqual(entry['invalid'], '1')
            self.assertEqual(entry['exit'], '7')
            self.assertEqual(pair.read_exit(entry['out']), '7')
            self.assertEqual(entry['engine_commit'], args.engine_commit)
            self.assertEqual(entry['includes_6706'], 'no')


class EndTest(unittest.TestCase):
    def setUp(self):
        self.end = dict(hash='abc', ticks=60000, decided=None,
                        bots={'1': {'house': 'Computer2'}, '2': {'house': 'Computer1'}},
                        final={h: {'defeated': 'false'} for h in ('Computer1', 'Computer2')})
        self.report = dict(final_hash='abc', ticks=60000, winner=None, predicted=None,
                           end_reason='timeout', d3='draw')

    def test_non_wins(self):
        self.assertEqual(outcome(self.end, self.report), ('timeout', [0.2, 0.2]))
        self.report.update(end_reason='stalemate')
        self.assertEqual(outcome(self.end, self.report), ('draw', [0.2, 0.2]))
        self.report.update(end_reason='adjudicated', predicted='Computer1', d3=None)
        self.assertEqual(outcome(self.end, self.report), ('adjudicated', [None, None]))
        self.report.update(d3='Computer1')
        with self.assertRaises(ValueError):
            outcome(self.end, self.report)

    def test_verify_prediction_does_not_override_survivor(self):
        self.end['decided'] = 60000
        self.end['final']['Computer1']['defeated'] = 'true'
        self.report.update(end_reason='natural', winner='Computer2', predicted='Computer1', d3='Computer2')
        self.assertEqual(outcome(self.end, self.report), ('win1', [1, 0]))

    def test_double_defeat_invalid_with_or_without_decision(self):
        for house in self.end['final'].values():
            house['defeated'] = 'true'
        for tick in (None, 60000):
            self.end['decided'] = tick
            with self.assertRaises(ValueError):
                outcome(self.end, self.report)
