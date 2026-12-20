"""eval/features.py (CAND_VERSION 2): the model rows of decision candidates, checked on the golden rows the bot's
Rust host test (statecraft-draft src/feat_logic.rs `tests`: `log_scale`, `golden_rows`) checks, and on a synthetic
log read through botlog.decisions.

Run: python3 -m unittest discover -s eval/tests   (from the repository root)"""
import io
import os
import shutil
import sys
import tempfile
import unittest
from contextlib import redirect_stdout

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))
sys.path.insert(0, HERE)
import botlog  # noqa: E402
import features  # noqa: E402
from test_botlog import Lines, end_lines  # noqa: E402

# feat_logic.rs tests::GOLDEN_CTX.
GOLDEN_CTX = [
    12_345, 10_000, 2_345, 23_456, 456_789, 30_000, 0, 1_601,
    800, 17, 3, 4, 0, 2_000, 99_999_999, -350,
    1, 2, 7_000, features.TETA_NONE, 640, 120, 60, 25,
    0, 1, 1, 1, 7, 3, 2, -1,
]
# feat_logic.rs golden_rows: ctx_want.
GOLDEN_CTX_Q = [
    27, 82, 66, 92, 126, 95, 0, 61,
    53, 33, 13, 17, 0, 64, 127, -67,
    64, 32, 78, 127, 51, 30, 60, 25,
    0, 0, 64, 0, 7, 3, 32, -16,
]
ROW = {'fam': 1, 'act': 1, 'n': 12, 'val': 23456, 'bud': 70000, 'pri': 120, 'eta': 345, 'def': 1601, 'en': 9999,
       'rule': -250, 'ps': 333, 'lo': 4567}


def golden(pairs, ctx=None):
    out = [0] * features.CAND_LEN
    for i, v in pairs:
        out[i] = v
    if ctx is not None:
        out[features.LOCAL_LEN:] = ctx
    return out


class Golden(unittest.TestCase):
    def test_constants(self):
        self.assertEqual((features.CAND_LEN, features.LOCAL_LEN, features.CTX_LEN, features.ONE,
                          features.CAND_VERSION), (96, 64, 32, 64, 2))
        self.assertEqual(len(features.CTX_FEATURES), features.CTX_LEN)
        # The context names are the log groups xa..xd in order.
        names = [x for g in features.CTX_GROUPS for x in botlog.SCHEMA.groups[g]]
        self.assertEqual([n for n, _ in features.CTX_FEATURES], names)
        self.assertEqual(botlog.SCHEMA.groups['xe'], ['e0', 'e1', 'e2', 'e3', 'e4', 'e5'])
        self.assertEqual([names[i] for i in features.CTX_SIDE], ['allied', 'soviet', 'yuri'])

    def test_log_scale(self):
        want = [(0, 0), (-5, 0), (1, 1), (2, 9), (3, 13), (7, 23), (8, 25), (1000, 80), (61_439, 127),
                (1 << 50, 127)]
        for x, y in want:
            self.assertEqual(features.lg(x), y, f'lg({x})')
        self.assertEqual(features.slg(-1000), -80)

    def test_truncating_division(self):
        # Rust `/` (toward zero), not Python `//` (toward -inf).
        self.assertEqual(features.tdiv(-7, 2), -3)
        self.assertEqual(features.tdiv(7, -2), -3)
        self.assertEqual(features.tdiv(-7, -2), 3)
        self.assertEqual(features.tdiv(7, 2), 3)
        # pwr -350 (slg /1) and an aggr of -5 (div 4): -1, where -5 // 4 would give -2.
        self.assertEqual(features.quant(('div', 4), -5), -1)
        self.assertEqual(features.quant(('slg', 8), -15), -features.lg(1))

    def test_golden_rows(self):
        self.assertEqual(features.pack_ctx(GOLDEN_CTX), GOLDEN_CTX_Q)
        self.assertEqual(features.pack(ROW, GOLDEN_CTX),
                         golden([(0, 29), (1, 92), (2, 105), (3, 56), (4, 67), (5, 64), (6, 61), (7, 82), (8, -64),
                                 (9, 41), (10, 73), (12, 64), (15, 1), (17, 64)], GOLDEN_CTX_Q))
        # Saturation, no eta, act `other` (index 30), a family past the one-hot, an empty context.
        wide = dict(ROW, fam=50, act=30, n=9000, val=4_000_000, eta=None, rule=-40_000, ps=1000, pri=-5000)
        want = golden([(0, 105), (1, 127), (2, 105), (3, -98), (6, 61), (7, 82), (8, -122), (9, 125), (10, 73),
                       (14, 64), (15, 30)])
        # An all-zero context: only `allied` (side 0) is set.
        want[features.LOCAL_LEN + 25] = 64
        self.assertEqual(features.pack(wide, [0] * features.CTX_LEN), want)

    def test_values_stay_i8(self):
        extreme = [2 ** 31 - 1] * 16 + [-2 ** 31] * 16
        for v in features.pack_ctx(extreme) + features.pack_ctx([-x for x in extreme]):
            self.assertLessEqual(abs(v), features.Q_MAX)

    def test_vals_from_a_logged_candidate(self):
        # botlog.decisions shape: the rule score is net less adj.
        cand = {'k': 1, 'fam': 'harass', 'tgt': (10, 20), 'net': -230, 'adj': 20, 'ps': 333, 'lo': 4567, 'dur': 345,
                'sel': True, 'rej': None,
                'cx': {'act': 'hold', 'n': 12, 'val': 23456, 'bud': 70000, 'pri': 120, 'eta': 345, 'def': 1601,
                       'en': 9999}}
        self.assertEqual(features.vals(cand), ROW)
        self.assertEqual(features.vals(dict(cand, cx=None)), None)
        self.assertEqual(features.vals(dict(cand, adj=None))['rule'], -230)

    def test_vocabulary_fits(self):
        # Every family has its one-hot slot, and act's words are go, hold, retr, other in this order.
        self.assertEqual(len(botlog.SCHEMA.vocabs['fam']), 44)
        for i in range(48):
            packed = features.pack(dict(ROW, fam=i), GOLDEN_CTX)
            self.assertEqual(packed[16:64], [64 * int(j == i) for j in range(48)])
        self.assertLessEqual(features.FAM_AT + len(botlog.SCHEMA.vocabs['fam']), features.LOCAL_LEN)
        self.assertEqual(botlog.SCHEMA.vocabs['act'][:4], ['go', 'hold', 'retr', 'other'])


def csv(v):
    return ','.join(str(x) for x in v)


class FromTheLog(unittest.TestCase):
    """Synthetic sim-bench log: a context snapshot (ft op=0 th=1 g=xa..xd, and xe), two decisions that use it
    (tk/cd/cx/xp), one whose xp names a snapshot never written, one without xp."""

    def setUp(self):
        self.dir = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.dir)

    def log(self):
        b = Lines()
        b.sc(1, 'hi', 'house=3 mask=15 diag=7 cgap=90 cap=31 build=0572e942')
        b.sc(90, 'tk', 'th=1 cand=0 pre=0 pick=0 keep=0 cost=1000')
        for i, g in enumerate(features.CTX_GROUPS):
            b.sc(90, 'ft', f'op=0 th=1 g={g} v={csv(GOLDEN_CTX[8 * i:8 * i + 8])}')
        b.sc(91, 'ft', 'op=0 th=1 g=xe v=1450,1300,-120,900,35,600')
        # A production decision: cd + cx per candidate, then its xp (explored, second of two).
        b.sc(100, 'tk', 'th=2 cand=2 pre=2 pick=1 keep=0 cost=3000')
        b.sc(100, 'cd', 'th=2 k=1 fam=harass tgt=10,20 net=-230 adj=20 ps=333 lo=4567 dur=345 sel=0 rej=low')
        b.sc(100, 'cd', 'th=2 k=2 fam=prod_veh tgt=- net=40 adj=- ps=1000 lo=0 dur=0 sel=1 rej=-')
        b.sc(102, 'cx', 'th=2 k=1 act=hold n=12 val=23456 bud=70000 pri=120 eta=345 def=1601 en=9999')
        b.sc(102, 'cx', 'th=2 k=2 act=tank n=3 val=2700 bud=1800 pri=90 eta=- def=0 en=0')
        b.sc(102, 'xp', 'th=2 fam=prod_veh k=2 n=2 ex=1 lp=-1204 ctx=1 p=70000,30000')
        # Context of a later snapshot that never came (th=9): skipped.
        b.sc(200, 'tk', 'th=3 cand=1 pre=1 pick=1 keep=0 cost=1000')
        b.sc(200, 'cd', 'th=3 k=1 fam=main tgt=50,50 net=60 adj=- ps=615 lo=200 dur=300 sel=1 rej=-')
        b.sc(200, 'cx', 'th=3 k=1 act=go n=10 val=1000 bud=1200 pri=100 eta=300 def=300 en=200')
        b.sc(200, 'xp', 'th=3 fam=main k=1 n=1 ex=0 lp=0 ctx=9 p=100000')
        # No xp at all: skipped.
        b.sc(300, 'tk', 'th=4 cand=1 pre=1 pick=1 keep=0 cost=1000')
        b.sc(300, 'cd', 'th=4 k=1 fam=main tgt=50,50 net=60 adj=- ps=615 lo=200 dur=300 sel=1 rej=-')
        b.sc(300, 'cx', 'th=4 k=1 act=go n=10 val=1000 bud=1200 pri=100 eta=300 def=300 en=200')
        # A decision whose context snapshot (th=5) is written after its xp line.
        b.sc(400, 'tk', 'th=6 cand=1 pre=1 pick=1 keep=0 cost=1000')
        b.sc(400, 'cd', 'th=6 k=1 fam=main tgt=50,50 net=60 adj=- ps=615 lo=200 dur=300 sel=1 rej=-')
        b.sc(400, 'cx', 'th=6 k=1 act=go n=10 val=1000 bud=1200 pri=100 eta=300 def=300 en=200')
        b.sc(400, 'xp', 'th=6 fam=main k=1 n=1 ex=0 lp=0 ctx=5 p=100000')
        for g in features.CTX_GROUPS:
            b.sc(402, 'ft', f'op=0 th=5 g={g} v=0,0,0,0,0,0,0,0')
        path = os.path.join(self.dir, 'XMP08T2-s1-Russia-A1.txt')
        with open(path, 'w') as f:
            f.write('\n'.join(b.out + end_lines()) + '\n')
        with open(path + '.exit', 'w') as f:
            f.write('0\n')
        return path

    def test_policy_rank_and_submission(self):
        ds = botlog.decisions(botlog.read_run(self.log()))
        d = next(d for d in ds if d['th'] == 2)
        sample, = features.policy_samples([d])
        self.assertEqual((sample['act'], sample['k'], sample['lp'], sample['ex']), ('tank', 2, -1204, True))
        d['submit'] = dict(k=1, ok=1)
        self.assertEqual(botlog.choice_problem(d), 'order differs from selection')
        d['submit'] = dict(k=2, ok=0)
        self.assertEqual(list(features.policy_samples([d])), [])
        d['cands'][0]['rej'] = None
        self.assertEqual(botlog.choice_problem(d), 'missing production rejection')

    def test_rows(self):
        run = botlog.read_run(self.log())
        ds = botlog.decisions(run)
        self.assertEqual([d['th'] for d in ds], [1, 2, 3, 4, 6])
        by = {d['th']: d for d in ds}
        self.assertEqual(by[2]['xp'], {'t': 102, 'fam': 'prod_veh', 'k': 2, 'n': 2, 'ex': 1, 'lp': -1204, 'ctx': 1,
                                       'p': (70000, 30000)})
        self.assertEqual(features.ctx_raw(by[2]['ctx']), GOLDEN_CTX)
        self.assertIsNone(by[3]['ctx'])
        self.assertIsNone(by[4]['xp'])
        self.assertIsNone(by[4]['ctx'])
        self.assertEqual(features.ctx_raw(by[6]['ctx']), [0] * 32)
        rows, meta, skipped = features.rows(ds)
        # th 1 (no xp, no candidates), 3 (no snapshot 9) and 4 (no xp) are skipped.
        self.assertEqual(skipped, 3)
        self.assertEqual(len(rows), 3)
        self.assertEqual(rows[0], golden([(0, 29), (1, 92), (2, 105), (3, 56), (4, 67), (5, 64), (6, 61), (7, 82),
                                          (8, -64), (9, 41), (10, 73), (12, 64), (15, 1), (17, 64)], GOLDEN_CTX_Q))
        tank = botlog.SCHEMA.vocabs['act'].index('tank')
        prod_veh = botlog.SCHEMA.vocabs['fam'].index('prod_veh')
        self.assertEqual(rows[1][15], tank)
        self.assertEqual(rows[1][11 + 3], features.ONE)
        self.assertEqual(rows[1][features.FAM_AT + prod_veh], features.ONE)
        self.assertEqual(rows[1][features.LOCAL_LEN:], GOLDEN_CTX_Q)
        self.assertEqual(meta[:2], [('XMP08T2-s1-Russia-A1.txt', 1, 2, 100, 1, False, -250, 20, 1),
                                    ('XMP08T2-s1-Russia-A1.txt', 1, 2, 100, 2, True, 40, None, 1)])
        self.assertEqual(meta[2][2], 6)
        for r in rows:
            self.assertEqual(len(r), features.CAND_LEN)

    def test_contexts_and_ctx_rows(self):
        run = botlog.read_run(self.log())
        cs = botlog.contexts(run)
        self.assertEqual([(c['th'], c['t']) for c in cs], [(1, 90), (5, 402)])
        self.assertEqual(cs[0]['raw'], GOLDEN_CTX)
        self.assertEqual(cs[0]['xe'], [1450, 1300, -120, 900, 35, 600])
        self.assertIsNone(cs[1]['xe'])
        rows, meta = features.ctx_rows(cs)
        self.assertEqual(rows[0], GOLDEN_CTX_Q)
        self.assertEqual(rows[1], [0] * 25 + [64] + [0] * 6)
        self.assertEqual(meta[0], ('XMP08T2-s1-Russia-A1.txt', 1, 1, 90))

    def test_check_reads_xp(self):
        path = self.log()
        out = io.StringIO()
        with redirect_stdout(out):
            self.assertEqual(botlog.main(['check', path]), 0, out.getvalue())
        run = botlog.read_run(path)
        seat = run['seats'][1]
        self.assertEqual(seat.bad, [])
        self.assertEqual(botlog.xp_problems(seat), [])
        # k past n, p of the wrong length, lp > 0.
        b = Lines()
        b.sc(10, 'xp', 'th=2 fam=main k=3 n=2 ex=0 lp=5 ctx=1 p=100000')
        sl = botlog.SeatLog(1, 'x', 2)
        for line in b.out:
            _, tick, _, _, body = botlog.parse_module_log(line)
            sl.add(tick, body, botlog.SCHEMA)
        (prob,) = botlog.xp_problems(sl)
        self.assertEqual(prob[2], 'k outside 1..n, p length is not min(n, 8), lp > 0')


if __name__ == '__main__':
    unittest.main()
