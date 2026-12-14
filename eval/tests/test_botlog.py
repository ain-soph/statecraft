"""Unit tests for eval/botlog.py (SC1 bot log lines, docs/log-format.md) on synthetic sim-bench logs.

Run: python3 -m unittest discover -s eval/tests   (from the repository root)
module_log lines copy U1's format (vera20k 6fe0d88f4e src/bin/sim_bench_bots.rs: `module_log tick=N <line>`, the
engine prefix `<file> (seat <launch seat>): `, the full-log marker); end lines as in test_pair.py."""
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
import botlog  # noqa: E402
import pair  # noqa: E402

SAMPLES = os.path.join(os.path.dirname(os.path.dirname(HERE)), 'docs', 'log-format.samples.txt')


def sample_lines():
    with open(SAMPLES) as f:
        return [l.rstrip('\n') for l in f if l.strip() and not l.startswith('#')]


class SchemaAndLines(unittest.TestCase):
    def test_schema_loads(self):
        s = botlog.SCHEMA
        self.assertEqual(s.version, 'SC1')
        self.assertEqual(s.max_line, 160)
        self.assertEqual(list(s.recs), ['hi', 'dec', 'tk', 'cd', 'oo', 'oc', 'pr', 'ft', 'eo', 'ec', 'err', 'bud',
                                        'gap'])
        self.assertEqual(list(s.groups), s.vocabs['g'])

    def test_worst_case_fits(self):
        for tag in botlog.SCHEMA.recs:
            self.assertLessEqual(botlog.SCHEMA.max_len(tag), botlog.SCHEMA.max_line, tag)

    def test_samples_round_trip(self):
        lines = sample_lines()
        seen = set()
        for line in lines:
            rec = botlog.parse_body(line)
            self.assertEqual(botlog.format_rec(rec), line)
            seen.add(rec.tag)
        self.assertEqual(seen, set(botlog.SCHEMA.recs))

    def test_values(self):
        r = botlog.parse_body('SC1 eo q=9 t=2985 eng=7 op=3 n=6 val=5400 en=4 ev=3600 at=81,64 who=9f0c11a2')
        self.assertEqual((r.tag, r.q, r.t), ('eo', 9, 2985))
        self.assertEqual(r['at'], (81, 64))
        self.assertEqual(r['who'], 0x9f0c11a2)
        r = botlog.parse_body('SC1 ft q=1 t=10 op=1 th=- g=ot v=-1,0,1000,1000,45')
        self.assertIsNone(r['th'])
        self.assertEqual(r['v'], (-1, 0, 1000, 1000, 45))

    def test_rejects_the_same_lines_as_the_rust_parser(self):
        # Same table as crates/core/src/botlog.rs parse_rejects_what_is_not_canonical.
        cases = [
            ('SC2 gap q=1 t=10 lost=3 from=8 to=9', 'tag', None),
            ('SC1 zz q=1 t=10', 'rec', None),
            ('SC1 gap t=10 q=1 lost=3 from=8 to=9', 'header', None),
            ('SC1 gap q=65536 t=10 lost=3 from=8 to=9', 'header', None),
            ('SC1 gap q=1 t=10 from=8 lost=3 to=9', 'name', 0),
            ('SC1 gap q=1 t=10 lost=03 from=8 to=9', 'value', 0),
            ('SC1 gap q=1 t=10 lost=- from=8 to=9', 'absent', 0),
            ('SC1 gap q=1 t=10 lost=3 from=8', 'count', None),
            ('SC1 gap q=1 t=10 lost=3 from=8 to=9 x=1', 'count', None),
            ('SC1 gap q=1 t=10 lost=3 from=8 to=9 ', 'text', None),
            ('SC1 gap q=1 t=10 lost=3  from=8 to=9', 'text', None),
            ('SC1 gap q=1 t=10 lost=3 from=8 to=9\n', 'text', None),
            ('SC1 dec q=1 t=10 what=urg from=-0 to=2 why=threat', 'value', 1),
            ('SC1 dec q=1 t=10 what=urgent from=1 to=2 why=threat', 'value', 0),
            ('SC1 pr q=1 t=10 op=1 th=- src=rule pc=1001 lo=0 ko=0 dur=0 blo=0 bko=0', 'value', 3),
            ('SC1 eo q=1 t=10 eng=1 op=1 n=1 val=1 en=1 ev=1 at=- who=9F0C11A2', 'value', 7),
            ('SC1 ft q=1 t=10 op=1 th=- g=ot v=1,2,3', 'list_len', 3),
            ('SC1 ft q=1 t=10 op=1 th=- g=fo v=1,2,3,4,5,6,7,8,9', 'value', 3),
            ('SC1 gap q=1 t=10 lost=3 from=8 to=9' + ' ' * 160, 'too_long', None),
        ]
        for text, code, at in cases:
            with self.assertRaises(botlog.LineError, msg=text) as cm:
                botlog.parse_body(text)
            self.assertEqual((cm.exception.code, cm.exception.at), (code, at), text)

    def test_module_log_prefix(self):
        self.assertEqual(botlog.parse_module_log('module_log tick=7 sc port 2.wasm (seat 3): SC1 x'),
                         ('bot', 7, 'sc port 2.wasm', 3, 'SC1 x'))
        self.assertEqual(botlog.parse_module_log('module_log tick=7 bot (seat 1): hello: world'),
                         ('bot', 7, 'bot', 1, 'hello: world'))
        self.assertEqual(botlog.parse_module_log(
            'module_log tick=9 (the log is full: older lines of this frame may be lost)'), ('full', 9))
        self.assertEqual(botlog.parse_module_log('module_log tick=5 computer Computer9 (computer, bot) x'),
                         ('module', 5, 'computer Computer9 (computer, bot) x'))
        self.assertIsNone(botlog.parse_module_log('PROBE tick=5 house=Computer1'))


class Lines:
    """A bot's module_log lines with automatic sequence numbers."""

    def __init__(self, launch_seat=2, file='statecraft.wasm'):
        self.prefix = f'{file} (seat {launch_seat}): '
        self.q = 0
        self.out = []

    def raw(self, tick, body):
        self.out.append(f'module_log tick={tick} {self.prefix}{body}')

    def sc(self, tick, tag, fields, skip=0):
        self.q = (self.q + skip) % 65536
        self.raw(tick, f'SC1 {tag} q={self.q} t={tick} {fields}')
        self.q = (self.q + 1) % 65536


def game_log():
    """Seat 1 is a bot (launch seat 2) against a Brutal seat 2; ends at tick 2000."""
    b = Lines()
    b.sc(1, 'hi', 'house=3 mask=15 diag=7 cgap=90 cap=32 build=0572e942')
    b.raw(1, 'statecraft: seat claimed')
    feats = {'fo': '1,2,3,4,5,6,7,8', 'fe': '1,2,3,4,5,6,7,8', 'cr': '1,2,3,4,5,6,7,8', 'rg': '1,2,3,4,5,6',
             'df': '1,2,3,4,5,6,7,8', 'rf': '1,2,3,4,5,6', 'ot': '1,2,3,4,5'}
    # op 1: main attack; two contact windows; the second eo of the first window is a duplicate.
    b.sc(100, 'oo', 'op=1 th=1 fam=main tgt=50,50 n=10 val=1000 eta=300')
    b.sc(100, 'pr', 'op=1 th=1 src=rule pc=800 lo=300 ko=500 dur=200 blo=300 bko=500')
    for g, v in feats.items():
        b.sc(100, 'ft', f'op=1 th=1 g={g} v={v}')
    # op 2: defend, never in contact; op 3: harass, retreats on the way.
    b.sc(200, 'oo', 'op=2 th=- fam=defend tgt=- n=4 val=400 eta=-')
    b.sc(200, 'pr', 'op=2 th=- src=rule pc=100 lo=0 ko=0 dur=0 blo=0 bko=0')
    b.sc(300, 'oo', 'op=3 th=2 fam=harass tgt=90,10 n=3 val=300 eta=500')
    b.sc(400, 'eo', 'eng=1 op=1 n=10 val=1000 en=5 ev=800 at=60,60 who=aaaa0001')
    b.sc(500, 'oc', 'op=3 res=rway dur=200 eng=0 ctc=0 lo=0 ko=0 lc=0 kc=0 goal=0 why=urgent')
    b.raw(550, 'SC status f=550 seat=1 en_units=4')  # the reference arm's legacy free-text line
    # Retreat at 510 (last contact 500), back in contact at 560: within cgap=90, so the same engagement.
    b.sc(510, 'ec', 'eng=1 op=1 end=retr dur=100 ctc=90 lo=200 ko=400 lc=2 kc=4 join=0')
    b.sc(560, 'eo', 'eng=2 op=1 n=8 val=800 en=2 ev=200 at=61,61 who=aaaa0001')
    b.sc(700, 'ec', 'eng=2 op=1 end=clear dur=40 ctc=30 lo=100 ko=100 lc=1 kc=1 join=1')
    b.sc(900, 'eo', 'eng=3 op=1 n=7 val=1000 en=3 ev=200 at=70,70 who=aaaa0001')
    b.sc(1000, 'ec', 'eng=3 op=1 end=clear dur=0 ctc=15 lo=0 ko=50 lc=0 kc=1 join=0')
    b.sc(1100, 'oc', 'op=1 res=done dur=1000 eng=2 ctc=135 lo=300 ko=550 lc=3 kc=6 goal=1000 why=goal')
    b.sc(1100, 'oc', 'op=2 res=noc dur=900 eng=0 ctc=0 lo=0 ko=0 lc=0 kc=0 goal=- why=timeout')
    # Log trouble after 1100: a writer gap, a q jump (2 lines lost), a full engine log, a bad line.
    b.sc(1120, 'gap', 'lost=2 from=1119 to=1119')
    b.sc(1130, 'bud', 'kind=soft used=231400 lim=220000 task=ore n=2', skip=2)
    b.out.append('module_log tick=1140 (the log is full: older lines of this frame may be lost)')
    b.raw(1140, 'SC1 oc q=99 t=1140 op=9 res=bogus dur=0 eng=0 ctc=0 lo=0 ko=0 lc=0 kc=0 goal=- why=-')
    b.sc(1150, 'err', 'code=refused at=order a=3 b=-')
    # op 4 is still in contact when the run ends.
    b.sc(1200, 'oo', 'op=4 th=3 fam=main tgt=50,50 n=6 val=600 eta=300')
    b.sc(1200, 'pr', 'op=4 th=3 src=rule pc=900 lo=400 ko=400 dur=300 blo=400 bko=400')
    b.sc(1300, 'eo', 'eng=4 op=4 n=6 val=600 en=4 ev=500 at=50,50 who=bbbb0002')
    lines = ['loaded XMP08T2.MAP seed 0x00000001 in 0.3s: 5 houses (2 computer), 0 spawned, 34 live objects',
             'module_log tick=1 a map module says hello']
    lines += b.out
    lines += ['BOT_OPS seat=1 p50=1000 p99=40000 max=120000 max_tick=1234',
              'ticks=2000 total_s=5.84 mean_ms=0.21 p50_ms=0.14 p95_ms=0.67 max_ms=9.12',
              'bot seat=1 house=Computer1 launch_seat=2 file=statecraft.wasm sha256=' + 'ab' * 32 +
              ' stopped=no stop_tick=- frames=2000 ops_p50=1000 ops_p99=40000 ops_max=120000 domains=0xf'
              ' domains_seen=0xf reason=-',
              'bot_audit seat=1 add_money=0 add_money_credits=0 ignore_prerequisites=0 instant_production=0'
              ' ignore_prerequisites_end=0 instant_production_end=0x0',
              'final_hash=d08ee77f783e23f2',
              'computer Computer1 (computer, VERA AI) defeated=false buildings=3 objects=5 credits=100 spent=200',
              'computer Computer2 (computer, Original AI) defeated=false buildings=3 objects=5 credits=100 spent=200']
    return '\n'.join(lines) + '\n'


class Runs(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()
        self.path = os.path.join(self.dir, 'XMP08T2-s1-Russia-A1.txt')
        with open(self.path, 'w') as f:
            f.write(game_log())
        with open(self.path + '.exit', 'w') as f:
            f.write('0\n')

    def tearDown(self):
        shutil.rmtree(self.dir)

    def test_end_facts_are_pair_parse_log(self):
        run = botlog.read_run(self.path)
        self.assertEqual(run['end'], pair.parse_log(self.path))
        self.assertEqual(pair.classify(self.path, 1)[0], 'T')

    def test_seat_mapping_and_line_kinds(self):
        run = botlog.read_run(self.path)
        self.assertEqual(list(run['seats']), [1])
        seat = run['seats'][1]
        self.assertEqual((seat.file, seat.launch_seat), ('statecraft.wasm', 2))
        self.assertEqual(seat.text, 2)
        self.assertEqual(len(seat.bad), 1)
        self.assertEqual(seat.bad[0][2].code, 'value')
        self.assertEqual(seat.q_jumps, [(1130, 2)])
        self.assertEqual(run['full'], [1140])
        self.assertEqual(run['modules'], 1)
        self.assertEqual(run['bot_ops'][1]['max'], '120000')
        self.assertEqual(run['last_tick'], 2000)

    def test_engagements_are_deduplicated(self):
        seat = botlog.read_run(self.path)['seats'][1]
        engs, dups, orphans = botlog.engagements(seat)
        self.assertEqual([e['eng'] for e in engs], [1, 3, 4])
        self.assertEqual((dups, orphans), (1, 0))
        first = engs[0]['close']
        self.assertEqual(engs[0]['dups'], 1)
        self.assertEqual((first['ctc'], first['lo'], first['ko'], first['join']), (120, 300, 500, 1))
        # From the first open (400) to the last contact (560 + 40).
        self.assertEqual((first['dur'], first['end']), (200, 'clear'))
        self.assertEqual(engs[1]['close']['dur'], 0)
        self.assertIsNone(engs[2]['close'])

    def test_an_eo_while_open_is_a_duplicate(self):
        seat = botlog.SeatLog(1, 'x.wasm', 2)
        for i, body in enumerate([
                'eo q=0 t=100 eng=1 op=5 n=2 val=200 en=1 ev=100 at=- who=00000001',
                'eo q=1 t=130 eng=2 op=5 n=2 val=200 en=1 ev=100 at=- who=00000001',
                'eo q=2 t=140 eng=3 op=5 n=1 val=100 en=1 ev=100 at=- who=00000002',
                'ec q=3 t=300 eng=1 op=5 end=gap dur=90 ctc=60 lo=10 ko=20 lc=0 kc=0 join=0',
                'ec q=4 t=310 eng=2 op=5 end=gap dur=100 ctc=75 lo=5 ko=5 lc=0 kc=0 join=0',
                'ec q=5 t=320 eng=9 op=5 end=gap dur=1 ctc=15 lo=0 ko=0 lc=0 kc=0 join=0']):
            seat.add(100 + i, 'SC1 ' + body, botlog.SCHEMA)
        engs, dups, orphans = botlog.engagements(seat)
        self.assertEqual((len(engs), dups, orphans), (2, 1, 1))
        self.assertEqual((engs[0]['close']['dur'], engs[0]['close']['ctc']), (130, 135))
        self.assertIsNone(engs[1]['close'])  # who=00000002 is another participant set: its own engagement

    def test_summary(self):
        (row,) = botlog.summarize(botlog.read_run(self.path))
        want = {'seat': 1, 'bot': 'statecraft.wasm', 'stopped': 'no', 'sc1': 28, 'text': 2, 'bad': 1, 'ops': 4,
                'ops_open': 1, 'eng': 3, 'eng_dup': 1, 'eng_open': 1, 'eng_orphan_close': 0, 'noc': 1, 'rway': 1,
                'res_done': 1, 'gap_lines': 2, 'q_lost': 2, 'log_full': 1, 'err': 1, 'bud': 1, 'pr': 3,
                'ops_max': '120000'}
        self.assertEqual({k: row[k] for k in want}, want)

    def test_labels(self):
        labs = botlog.labels(botlog.read_run(self.path))
        self.assertEqual([(l['op'], l['t']) for l in labs], [(1, 100), (2, 200), (4, 1200)])
        one, two, four = labs
        self.assertEqual(dict(one['label']), {'contact': 1, 'n_eng': 2, 'lo': 150, 'ko': 550, 'dur': 200,
                                              'ctc': 135})
        self.assertFalse(one['censored'])
        self.assertTrue(one['feat_complete'])
        self.assertEqual(one['pred']['pc'], 800)
        self.assertEqual(dict(two['label']), {'contact': 0, 'n_eng': 0})
        self.assertFalse(two['censored'])
        self.assertFalse(two['feat_complete'])
        self.assertTrue(four['censored'])
        self.assertEqual(four['why_censored'], ['run ended', 'engagement open'])
        # A window holding a log loss is censored.
        self.assertEqual(botlog.labels(botlog.read_run(self.path), horizon=950)[1]['why_censored'], ['log gap'])

    def test_cli(self):
        buf = io.StringIO()
        with redirect_stdout(buf):
            self.assertEqual(botlog.main(['summary', self.path, '--json', os.path.join(self.dir, 's.json')]), 0)
        head, row = buf.getvalue().splitlines()
        self.assertEqual(dict(zip(head.split('\t'), row.split('\t')))['eng'], '3')
        with open(os.path.join(self.dir, 's.json')) as f:
            self.assertEqual(json.load(f)[0]['eng_dup'], 1)
        buf = io.StringIO()
        with redirect_stdout(buf):
            self.assertEqual(botlog.main(['check', self.path]), 1)
        self.assertIn('1 invalid SC1 line', buf.getvalue())
        buf = io.StringIO()
        with redirect_stdout(buf):
            self.assertEqual(botlog.main(['labels', self.path]), 0)
        self.assertEqual(len(buf.getvalue().splitlines()), 3)

    def test_missing_log(self):
        run = botlog.read_run(os.path.join(self.dir, 'nope.txt'))
        self.assertEqual(run['seats'], {})
        self.assertEqual(botlog.summarize(run), [])


if __name__ == '__main__':
    unittest.main()
