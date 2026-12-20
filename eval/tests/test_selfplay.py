import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from selfplay import outcome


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
