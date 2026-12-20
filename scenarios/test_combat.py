"""Run with python3 -m unittest discover -s scenarios."""
import unittest

from asserts_combat import a_exch_ratio, exchange_ratio
from post_scn import terms


class Run:
    def __init__(self, own, enemy):
        self.loss = {1: own, 2: enemy}

    def house_last(self, seat):
        return {'lost_value': self.loss[seat]}

    def kill_frac(self, tag):
        assert tag == 'byard'
        return 1.0


class CombatTest(unittest.TestCase):
    def test_trade(self):
        for own, enemy, ratio, status, reward in [
                (0, 0, None, 'na', 0), (0, 500, 2, 'pass', 1),
                (500, 0, 0.5, 'fail', 0.5), (5000, 5000, 1, 'pass', 1),
                (5000, 10500, 2, 'pass', 1)]:
            with self.subTest(own=own, enemy=enemy):
                run = Run(own, enemy)
                self.assertEqual(exchange_ratio(own, enemy), ratio)
                self.assertEqual(a_exch_ratio(run, 1, {'min': 1}, {}), (status, ratio))
                self.assertEqual(terms(run, 1, [('trade', None, 1)])[1], reward)

    def test_threshold_before_rounding(self):
        self.assertEqual(a_exch_ratio(Run(500, 499), 1, {'min': 1}, {}), ('fail', 1.0))

    def test_protected_yard(self):
        self.assertEqual(terms(Run(0, 500), 1, [('survive', 'byard', 1)])[1], 0)
