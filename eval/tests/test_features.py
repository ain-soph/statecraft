"""eval/features.py: the model rows of decision candidates, checked on the golden rows the bot's Rust host test
(statecraft-draft src/feat_logic.rs `golden_rows`) checks.

Run: python3 -m unittest discover -s eval/tests   (from the repository root)"""
import os
import sys
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))
import botlog  # noqa: E402
import features  # noqa: E402


def golden(pairs):
    out = [0] * features.CAND_LEN
    for i, v in pairs:
        out[i] = v
    return out


ROW = {'fam': 1, 'act': 1, 'n': 12, 'val': 23456, 'bud': 70000, 'pri': 120, 'eta': 345, 'def': 1601, 'en': 9999,
       'rule': -250, 'ps': 333, 'lo': 4567}


class Golden(unittest.TestCase):
    def test_golden_rows(self):
        self.assertEqual(features.pack(ROW), golden([(0, 768), (1, 1466), (2, 4375), (3, 960), (4, 345), (5, 1024),
                                                     (6, 100), (7, 624), (8, -250), (9, 1332), (10, 285), (12, 1024),
                                                     (17, 1024)]))
        wide = dict(ROW, fam=50, act=3, n=9000, val=4000000, eta=None, rule=-40000, ps=1000, pri=-5000)
        self.assertEqual(features.pack(wide), golden([(0, 32767), (1, 32767), (2, 4375), (3, -32768), (6, 100),
                                                     (7, 624), (8, -32768), (9, 4000), (10, 285), (14, 1024)]))

    def test_from_the_log(self):
        # A logged candidate (botlog.decisions shape): the rule score is net less adj.
        cand = {'k': 1, 'fam': 'harass', 'tgt': (10, 20), 'net': -230, 'adj': 20, 'ps': 333, 'lo': 4567, 'dur': 345,
                'sel': True, 'rej': None,
                'cx': {'act': 'hold', 'n': 12, 'val': 23456, 'bud': 70000, 'pri': 120, 'eta': 345, 'def': 1601,
                       'en': 9999}}
        self.assertEqual(features.vals(cand), ROW)
        self.assertEqual(features.vals(dict(cand, cx=None)), None)
        self.assertEqual(features.vals(dict(cand, adj=None))['rule'], -230)
        rows, meta = features.rows([{'file': 'a.txt', 'seat': 'Computer1', 'th': 3, 't': 99, 'cands': [cand]}])
        self.assertEqual(rows, [features.pack(ROW)])
        self.assertEqual(meta, [('a.txt', 'Computer1', 3, 99, 1, True, -250, 20)])

    def test_vocabulary_fits(self):
        # Every family has its one-hot slot, and act's words are go, hold, retr, other in this order.
        self.assertLessEqual(features.FAM_AT + len(botlog.SCHEMA.vocabs['fam']), features.CAND_LEN)
        self.assertEqual(botlog.SCHEMA.vocabs['act'][:4], ['go', 'hold', 'retr', 'other'])


if __name__ == '__main__':
    unittest.main()
