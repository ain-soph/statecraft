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
        with tempfile.TemporaryDirectory() as tmp, patch('selfplay.subprocess.call', return_value=7):
            args = SimpleNamespace(out=Path(tmp), jobs=1, wrapper='', sim='', data='', bot='', d2_exit=None)
            self.assertEqual(collect(args, [dict(game='g', seed='42', args='[]')]), 1)
            with (args.out / 'manifest.tsv').open() as f:
                rows = list(csv.DictReader(f, delimiter='\t'))
            self.assertEqual(rows, [dict(out='g.txt', opp='selfplay', seed='42', exit='7')])
            self.assertEqual(pair.read_exit(str(args.out / rows[0]['out'])), '7')


class EndTest(unittest.TestCase):
    def setUp(self):
        self.end = dict(hash='abc', ticks=60000, decided=None,
                        bots={'1': {'house': 'b'}, '2': {'house': 'a'}},
                        final={'a': {'defeated': 'false'}, 'b': {'defeated': 'false'}})

    def test_timeout(self):
        self.assertEqual(outcome(self.end), 'timeout')
        self.end['ticks'] -= 1
        self.assertEqual(outcome(self.end), 'early_unresolved')

    def test_decided(self):
        self.end['decided'] = 60000
        with self.assertRaises(ValueError):
            outcome(self.end)
        self.end['final']['a']['defeated'] = 'true'
        self.assertEqual(outcome(self.end), 'win1')
        self.end['final']['b']['defeated'] = 'true'
        self.assertEqual(outcome(self.end), 'draw')
        self.end['final']['a']['defeated'] = 'false'
        self.assertEqual(outcome(self.end), 'win2')
