"""Small fixtures for the tactical generators and the shared scorer."""
import random
import unittest
from types import SimpleNamespace
from unittest.mock import Mock, patch

import asserts_zt as z
import families
import post_scn as post
import scnlib as L
import zt_maps


class TacticalTest(unittest.TestCase):
    def test_registry(self):
        expected = {f'{lane}{i:02}' for lane, n in zip('ztnbvmky', (9, 8, 6, 9, 9, 9, 4, 6))
                    for i in range(1, n + 1)} | {'x23', 'x24', 'k04_mc'}
        self.assertEqual(set(families.FAMILIES_ZT), expected)
        self.assertTrue(expected <= families.FAMILIES.keys())
        self.assertTrue(z.ASSERTS.items() <= post.ASSERTS.items())
        self.assertFalse(z.ASSERTS.keys() & post.asserts_combat.ASSERTS_COMBAT.keys())
        self.assertFalse(z.ASSERTS.keys() & post.post_econ.ASSERTS.keys())
        self.assertEqual(set(z.TERMS), {'hp', 'late', 'alive', 'money', 'deck'})

    def test_legacy_and_tactical_alive(self):
        with patch.dict(post.post_econ.TERMS, alive=lambda *args: 0.5):
            self.assertEqual(post.terms(None, 1, [('alive', 'power', 1)])[1], 0.5)
        e = SimpleNamespace(frames=[0], alive=Mock(return_value=[{}]))
        run = SimpleNamespace(_zt=e)
        self.assertEqual(post.terms(run, 1, [('alive', 'GACNST:4', 1)])[1], 0.25)
        e.alive.assert_called_once_with(0, owner='Computer1', types={'GACNST'})

    def test_all_arms(self):
        info = SimpleNamespace(starts={0: (10, 10), 1: (70, 70), 2: (10, 70)},
                               snap=lambda x, y, *args, **kwargs: (round(x), round(y)),
                               snap_any=lambda x, y: (x, y),
                               comp={(10, 10): 0, (70, 70): 1, (10, 70): 2},
                               land={(10, 11): 'W', (70, 71): 'W', (10, 71): 'W'})
        with patch.object(zt_maps, 'harbors', return_value=[[(10, 11), (70, 71)], [(10, 71)]]):
            for key, build in families.FAMILIES_ZT.items():
                for m in build.pool:
                    info.m = m
                    with self.subTest(family=key, map=m['name']):
                        base, spec = build(random.Random(12), info, 'base', 'test.wasm')
                        self.assertTrue(spec['asserts'])
                        for arm in {**families.COMMON_ARMS, **spec['arms']}:
                            scene, meta = build(random.Random(12), info, arm, 'test.wasm')
                            self.assertEqual(base.lines[2], scene.lines[2])
                            self.assertTrue(all(a in post.ASSERTS for a, _ in meta['asserts']))
                            self.assertEqual(' dummy ' in scene.lines[3], arm.startswith('s_'))
                            self.assertFalse(any(line.startswith('order 1 ') for line in scene.lines)
                                             and not arm.startswith('s_'))

    def test_seat_and_relative_spawn(self):
        scene = L.Scene('test')
        scene.seat(1, 'dummy', 'Russians', 0, team=2)
        scene.spawn(1, 'E1', ('@house', 0, 1))
        self.assertEqual(scene.lines[1:], ['seat 1 dummy Russians team=2 pos=0', 'spawn 1 E1 @house 0 1'])
        with self.assertRaises(ValueError):
            scene.seat(2, 'dummy', 'Russians', 1, team=16)
        self.assertEqual([L.BASE['yuri'][k] for k in ('air', 'radar')], ['NAPSIS', 'NAPSIS'])

    def test_bridge_sequence(self):
        seq = [(0, 32), (60, 64), (510, 0), (750, 64), (870, 0)]
        run = SimpleNamespace(setup=0, _zt=SimpleNamespace(decks={'b': seq}))
        for by, want in [(60, 'up'), (600, 'down'), (750, 'up'), (900, 'down')]:
            self.assertEqual(z.a_deck_state(run, 1, dict(name='b', want=want, by=by), {})[0], 'pass')
        self.assertEqual(z.t_deck(run, 1, 'down:b'), 1)
        self.assertIsNone(z.t_deck(run, 1, 'down:missing'))
        p = dict(span='b', max=120)
        self.assertEqual(z.a_rebomb(run, 1, p, {}), ('pass', 120))
        seq.pop()
        self.assertEqual(z.a_rebomb(run, 1, p, {})[0], 'fail')
        seq.pop()
        self.assertEqual(z.a_rebomb(run, 1, p, {})[0], 'na')

    def test_water_and_exit(self):
        land = {(0, 0): 'W', (1, 0): 'W', (2, 1): 'W', (1, 1): 'D'}
        self.assertEqual(zt_maps.water_body(land, (0, 0)), {(0, 0), (1, 0)})
        e = SimpleNamespace(frames=[0], alive=Mock(return_value=[dict(x='3', y='4')]))
        run = SimpleNamespace(_zt=e, events=[dict(event='exit', frame=f, cell='0,0', tag='inf')
                                             for f in (20, 80)])
        self.assertEqual(z.a_exit(run, 1, dict(tag='inf', max=60), {}), ('pass', 60))
        self.assertEqual(z.a_exit(run, 1, dict(tag='inf', to='tower', min=6), {}), ('fail', 5))
        self.assertEqual(z.a_exit(run, 1, dict(tag='tank', max=60), {}), ('na', None))

    def test_selected_operations(self):
        records = [(0, tag, dict(fam=fam, sel=sel), '') for tag, fam, sel in [
            ('cd', 'main', '1'), ('oo', 'defend', ''), ('cd', 'main', '0'), ('oo', 'prod_air', '')]]
        run = SimpleNamespace(_zt=SimpleNamespace(log=lambda seat: records))
        self.assertEqual(z.operation_counts(run, 1), {'main': 1, 'defend': 1})
        self.assertEqual(z.a_ops_entropy(run, 1, {}, {}), ('pass', 1.0))
