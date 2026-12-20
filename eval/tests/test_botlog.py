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
                                        'gap', 'cx', 'xp'])
        self.assertEqual(list(s.groups), s.vocabs['g'])
        self.assertEqual(s.pred_groups, list(FEATS))

    def test_worst_case_fits(self):
        for tag in botlog.SCHEMA.recs:
            self.assertLessEqual(botlog.SCHEMA.max_len(tag), botlog.SCHEMA.max_line, tag)
        # xp's widest line (crates/core/src/botlog.rs explore_line): 153 bytes.
        self.assertEqual(botlog.SCHEMA.max_len('xp'), 153)
        widest = ('SC1 xp q=65535 t=4294967295 th=65535 fam=waypoint k=65535 n=65535 ex=1 lp=-2147483648 ctx=65535 '
                  'p=' + ','.join(['100000'] * 8))
        self.assertEqual(len(widest), 153)
        self.assertEqual(botlog.format_rec(botlog.parse_body(widest)), widest)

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
            # M2 S0 xp: probabilities 0..=100000, at most 8 (crates/core/src/botlog.rs explore_line).
            ('SC1 xp q=1 t=2 th=8 fam=main k=1 n=1 ex=0 lp=0 ctx=7 p=100001', 'value', 7),
            ('SC1 xp q=1 t=2 th=8 fam=main k=1 n=1 ex=0 lp=0 ctx=7 p=-1', 'value', 7),
            ('SC1 xp q=1 t=2 th=8 fam=main k=1 n=1 ex=0 lp=0 ctx=7 p=1,2,3,4,5,6,7,8,9', 'value', 7),
            ('SC1 xp q=1 t=2 th=8 fam=main k=1 n=1 ex=0 lp=0 ctx=7 p=-', 'absent', 7),
            ('SC1 gap q=1 t=10 lost=3 from=8 to=9' + ' ' * 160, 'too_long', None),
            # 120 characters but 180 UTF-8 bytes: too long by bytes, as in Rust (checked before the text).
            ('SC1 gap q=1 t=10 lost=3 from=8 to=9 ' + '\u00e9' * 84, 'too_long', None),
            ('SC1 gap q=1 t=10 lost=3 from=8 to=\u00e9', 'text', None),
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


FEATS = {'fo': '1,2,3,4,5,6,7,8', 'fe': '1,2,3,4,5,6,7,8', 'ho': '1,2,3,4,5', 'he': '1,2,3,4,5',
         'cr': '1,2,3,4,5,6,7,8', 'rg': '1,2,3,4,5,6', 'df': '1,2,3,4,5,6,7,8', 'rf': '1,2,3,4,5,6',
         'ot': '1,2,3,4,5'}


def end_lines(ticks=2000, bots=((1, 2, 'no', '-'),)):
    """End of a sim-bench run: (seat, launch seat, stopped, stop_tick) per bot."""
    out = [f'ticks={ticks} total_s=5.84 mean_ms=0.21 p50_ms=0.14 p95_ms=0.67 max_ms=9.12']
    for seat, launch, stopped, stop_tick in bots:
        out.append(f'bot seat={seat} house=Computer{seat} launch_seat={launch} file=statecraft.wasm sha256='
                   + 'ab' * 32 + f' stopped={stopped} stop_tick={stop_tick} frames={ticks} ops_p50=1000'
                   ' ops_p99=40000 ops_max=120000 domains=0xf domains_seen=0xf reason=-')
        out.append(f'bot_audit seat={seat} add_money=0 add_money_credits=0 ignore_prerequisites=0'
                   ' instant_production=0 ignore_prerequisites_end=0 instant_production_end=0x0')
    out += ['final_hash=d08ee77f783e23f2',
            'computer Computer1 (computer, VERA AI) defeated=false buildings=3 objects=5 credits=100 spent=200',
            'computer Computer2 (computer, Original AI) defeated=false buildings=3 objects=5 credits=100 spent=200']
    return out


def game_log():
    """Seat 1 is a bot (launch seat 2) against a Brutal seat 2; ends at tick 2000."""
    b = Lines()
    b.sc(1, 'hi', 'house=3 mask=15 diag=7 cgap=90 cap=31 build=0572e942')
    b.raw(1, 'statecraft: seat claimed')
    # op 1: main attack, three engagements: retreat at 510 and contact again at 560 is a new one (M1).
    b.sc(100, 'oo', 'op=1 th=1 fam=main tgt=50,50 n=10 val=1000 eta=300')
    b.sc(100, 'pr', 'op=1 th=1 src=rule pc=800 lo=300 ko=500 dur=200 blo=300 bko=500')
    for g, v in reversed(list(FEATS.items())):  # any order of the groups is complete
        b.sc(100, 'ft', f'op=1 th=1 g={g} v={v}')
    # op 2: defend, never in contact; op 3: harass, retreats on the way.
    b.sc(200, 'oo', 'op=2 th=- fam=defend tgt=- n=4 val=400 eta=-')
    b.sc(200, 'pr', 'op=2 th=- src=rule pc=100 lo=0 ko=0 dur=0 blo=0 bko=0')
    b.sc(300, 'oo', 'op=3 th=2 fam=harass tgt=90,10 n=3 val=300 eta=500')
    b.sc(400, 'eo', 'eng=1 op=1 n=10 val=1000 en=5 ev=800 at=60,60 who=aaaa0001')
    b.sc(500, 'oc', 'op=3 res=rway dur=200 eng=0 ctc=0 lo=0 ko=0 lc=0 kc=0 goal=0 why=urgent')
    b.sc(510, 'ec', 'eng=1 op=1 end=retr dur=100 ctc=90 lo=200 ko=400 lc=2 kc=4 join=0 jval=0')
    b.raw(550, 'SC status f=550 seat=1 en_units=4')  # the reference arm's legacy free-text line
    b.sc(560, 'eo', 'eng=2 op=1 n=8 val=800 en=2 ev=200 at=61,61 who=aaaa0001')
    b.sc(700, 'ec', 'eng=2 op=1 end=clear dur=40 ctc=30 lo=100 ko=100 lc=1 kc=1 join=1 jval=200')
    b.sc(900, 'eo', 'eng=3 op=1 n=7 val=1000 en=3 ev=200 at=70,70 who=aaaa0001')
    b.sc(1000, 'ec', 'eng=3 op=1 end=clear dur=0 ctc=15 lo=0 ko=50 lc=0 kc=1 join=0 jval=0')
    b.sc(1100, 'oc', 'op=1 res=done dur=1000 eng=3 ctc=135 lo=300 ko=550 lc=3 kc=6 goal=1000 why=goal')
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
    lines += ['BOT_OPS seat=1 p50=1000 p99=40000 max=120000 max_tick=1234']
    lines += end_lines()
    return '\n'.join(lines) + '\n'


class Base(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.mkdtemp()

    def tearDown(self):
        shutil.rmtree(self.dir)

    def write(self, text, name='XMP08T2-s1-Russia-A1.txt'):
        path = os.path.join(self.dir, name)
        with open(path, 'w') as f:
            f.write(text)
        with open(path + '.exit', 'w') as f:
            f.write('0\n')
        return path

    def run_of(self, b, **end):
        return botlog.read_run(self.write('\n'.join(b.out + end_lines(**end)) + '\n'))


class Runs(Base):
    def setUp(self):
        super().setUp()
        self.path = self.write(game_log())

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
        self.assertEqual(seat.q_jumps, [(1120, 1130, 2)])
        self.assertEqual(run['full'], [1140])
        self.assertEqual(run['modules'], 1)
        self.assertEqual(run['bot_ops'][1]['max'], '120000')
        self.assertEqual(run['last_tick'], 2000)

    def test_engagements_follow_the_writer(self):
        seat = botlog.read_run(self.path)['seats'][1]
        engs, dups, orphans = botlog.engagements(seat)
        self.assertEqual([e['eng'] for e in engs], [1, 2, 3, 4])
        self.assertEqual((dups, orphans), (0, 0))
        self.assertEqual(engs[1]['close']['jval'], 200)
        self.assertIsNone(engs[3]['close'])

    def test_summary(self):
        (row,) = botlog.summarize(botlog.read_run(self.path))
        want = {'seat': 1, 'bot': 'statecraft.wasm', 'stopped': 'no', 'sc1': 30, 'text': 2, 'bad': 1, 'ops': 4,
                'ops_open': 1, 'eng': 4, 'eng_closed': 3, 'eng_oc': 3, 'eng_dup': 0, 'eng_open': 1,
                'eng_orphan_close': 0, 'noc': 1, 'rway': 1, 'res_done': 1, 'gap_lines': 2, 'q_lost': 2,
                'log_full': 1, 'err': 1, 'bud': 1, 'pr': 3, 'ops_max': '120000', 'flags': '-'}
        self.assertEqual({k: row[k] for k in want}, want)

    def test_labels(self):
        labs = botlog.labels(botlog.read_run(self.path))
        self.assertEqual([(l['op'], l['t']) for l in labs], [(1, 100), (2, 200), (4, 1200)])
        one, two, four = labs
        # Own: (200 + 100 + 0) / (1000 + 800 + 200 + 1000); enemy: (400 + 100 + 50) / (800 + 200 + 200).
        self.assertEqual(dict(one['label']), {'contact': 1, 'n_eng': 3, 'open_at_t': False, 'lo': 100,
                                              'ko': 458, 'clamped': False, 'dur': 140, 'ctc': 135})
        self.assertFalse(one['censored'])
        self.assertTrue(one['feat_complete'])
        self.assertEqual(one['pred']['pc'], 800)
        self.assertEqual(dict(two['label']), {'contact': 0, 'n_eng': 0, 'open_at_t': False})
        self.assertFalse(two['censored'])
        self.assertFalse(two['feat_complete'])
        self.assertTrue(four['censored'])
        self.assertEqual(four['why_censored'], ['run ended', 'engagement open'])

    def test_cli(self):
        buf = io.StringIO()
        with redirect_stdout(buf):
            self.assertEqual(botlog.main(['summary', self.path, '--json', os.path.join(self.dir, 's.json')]), 0)
        head, row = buf.getvalue().splitlines()
        self.assertEqual(dict(zip(head.split('\t'), row.split('\t')))['eng'], '4')
        with open(os.path.join(self.dir, 's.json')) as f:
            self.assertEqual(json.load(f)[0]['eng_dup'], 0)
        buf = io.StringIO()
        with redirect_stdout(buf):
            self.assertEqual(botlog.main(['check', self.path]), 1)
        self.assertIn('1 invalid SC1 line', buf.getvalue())
        self.assertIn('ticks 1120..1130 seat=1: 2 line(s) lost (q jump)', buf.getvalue())
        buf = io.StringIO()
        with redirect_stdout(buf):
            self.assertEqual(botlog.main(['labels', self.path]), 0)
        self.assertEqual(len(buf.getvalue().splitlines()), 3)

    def test_missing_log(self):
        run = botlog.read_run(os.path.join(self.dir, 'nope.txt'))
        self.assertEqual(run['seats'], {})
        self.assertEqual(botlog.summarize(run), [])


def op1(b, t=100, pr=True):
    b.sc(t, 'oo', 'op=1 th=1 fam=main tgt=- n=5 val=500 eta=-')
    if pr:
        b.sc(t, 'pr', 'op=1 th=1 src=rule pc=500 lo=100 ko=100 dur=100 blo=100 bko=100')


class Regressions(Base):
    """One case per review item (M1-M6, L1, L4) and per gap evidence."""

    def labels_of(self, b, **end):
        return botlog.labels(self.run_of(b, **end))

    # M1: the writer's definition rules; the parser merges only gap-ended or overlapping windows.
    def test_m1_contact_after_clear_or_retreat_is_a_new_engagement(self):
        for end in ('clear', 'retr', 'wiped', 'opend'):
            b = Lines()
            op1(b, pr=False)
            b.sc(200, 'eo', 'eng=1 op=1 n=5 val=500 en=2 ev=200 at=- who=0000abcd')
            b.sc(260, 'ec', f'eng=1 op=1 end={end} dur=60 ctc=75 lo=0 ko=200 lc=0 kc=2 join=0 jval=0')
            b.sc(290, 'eo', 'eng=2 op=1 n=5 val=500 en=3 ev=300 at=- who=0000abcd')
            b.sc(400, 'ec', 'eng=2 op=1 end=gap dur=15 ctc=30 lo=100 ko=0 lc=1 kc=0 join=0 jval=0')
            b.sc(500, 'oc', 'op=1 res=done dur=400 eng=2 ctc=105 lo=100 ko=200 lc=1 kc=2 goal=- why=goal')
            (row,) = botlog.summarize(self.run_of(b))
            self.assertEqual((row['eng'], row['eng_dup'], row['flags']), (2, 0, '-'), end)

    def test_m1_reopen_within_cgap_after_a_gap_close_is_merged(self):
        b = Lines()
        op1(b, pr=False)
        b.sc(200, 'eo', 'eng=1 op=1 n=5 val=500 en=2 ev=200 at=- who=0000abcd')
        b.sc(260, 'ec', 'eng=1 op=1 end=gap dur=10 ctc=15 lo=0 ko=200 lc=0 kc=2 join=0 jval=0')
        b.sc(300, 'eo', 'eng=2 op=1 n=5 val=500 en=3 ev=300 at=- who=0000abcd')  # 90 after 210: merged
        b.sc(450, 'ec', 'eng=2 op=1 end=clear dur=30 ctc=45 lo=100 ko=0 lc=1 kc=0 join=1 jval=50')
        b.sc(500, 'oc', 'op=1 res=done dur=400 eng=2 ctc=60 lo=100 ko=200 lc=1 kc=2 goal=- why=goal')
        run = self.run_of(b)
        engs, dups, _ = botlog.engagements(run['seats'][1])
        self.assertEqual((len(engs), dups), (1, 1))
        c = engs[0]['close']
        self.assertEqual((c['end'], c['dur'], c['ctc'], c['lo'], c['jval']), ('clear', 130, 60, 100, 50))
        # The bot counted 2, the parser 1: the summary flags it and check fails.
        (row,) = botlog.summarize(run)
        self.assertEqual((row['eng_closed'], row['eng_oc'], row['flags']), (1, 2, 'eng_mismatch'))
        buf = io.StringIO()
        with redirect_stdout(buf):
            self.assertEqual(botlog.main(['check', run['path']]), 1)
        self.assertIn('eng_mismatch', buf.getvalue())

    def test_duplicate_open_same_id_needs_one_close(self):
        seat = botlog.SeatLog(1, 'x', 2)
        for q in range(2):
            seat.add(1, f'SC1 eo q={q} t=1 eng=2 op=5 n=1 val=100 en=1 ev=100 at=- who=00000001', botlog.SCHEMA)
        seat.add(20, 'SC1 ec q=2 t=20 eng=2 op=5 end=gap dur=15 ctc=15 lo=10 ko=20 lc=0 kc=0 join=0 jval=0',
                 botlog.SCHEMA)
        engs, dups, orphans = botlog.engagements(seat)
        self.assertEqual((len(engs), dups, orphans, engs[0]['close']['lo']), (1, 1, 0, 10))

    def test_birth_window_owner_and_end_settlement(self):
        seat = botlog.SeatLog(1, 'x', 2)
        run = dict(seats={1: seat}, last_tick=100, end={'bots': {}})
        for th, owner in enumerate([7, 8], 1):
            seat.add(11, f'SC submit th={th} f=10 owner={owner} ty=4 k=1 ok=1', botlog.SCHEMA)
        for h, reason in enumerate(['board', 'transfer', 'offmap', 'gone', 'killed', 'end'], 1):
            seat.add(25, f'SC life birth f=20 h={h} owner=7 ty=4 factory=42', botlog.SCHEMA)
            if reason != 'end':
                seat.add(41, f'SC life {reason} f=40 h={h}', botlog.SCHEMA)
        self.assertFalse(seat.bad)
        rows = list(botlog.lifetimes(run, 20, 21))
        self.assertEqual([r['th'] for r in rows], [1] + [None] * 5)
        self.assertEqual([r['h'] for r in rows if r['combat_loss']], [5])
        self.assertEqual([r['until'] for r in rows], [40] * 5 + [100])
        self.assertEqual(list(botlog.lifetimes(run, 0, 20)), [])
        self.assertEqual(len(list(botlog.lifetimes(run, 41))), 1)

    def test_m1_overlapping_open_windows_are_merged(self):
        seat = botlog.SeatLog(1, 'x.wasm', 2)
        for i, body in enumerate([
                'eo q=0 t=100 eng=1 op=5 n=2 val=200 en=1 ev=100 at=- who=00000001',
                'eo q=1 t=130 eng=2 op=5 n=2 val=200 en=1 ev=100 at=- who=00000001',
                'eo q=2 t=140 eng=3 op=5 n=1 val=100 en=1 ev=100 at=- who=00000002',
                'ec q=3 t=300 eng=1 op=5 end=gap dur=90 ctc=60 lo=10 ko=20 lc=0 kc=0 join=0 jval=0',
                'ec q=4 t=310 eng=2 op=5 end=gap dur=100 ctc=75 lo=5 ko=5 lc=0 kc=0 join=0 jval=0',
                'ec q=5 t=320 eng=9 op=5 end=gap dur=1 ctc=15 lo=0 ko=0 lc=0 kc=0 join=0 jval=0']):
            seat.add(100 + i, 'SC1 ' + body, botlog.SCHEMA)
        engs, dups, orphans = botlog.engagements(seat)
        self.assertEqual((len(engs), dups, orphans), (2, 1, 1))
        self.assertEqual((engs[0]['close']['dur'], engs[0]['close']['ctc']), (130, 75))
        self.assertTrue(engs[0]['ambiguous'])
        self.assertEqual((engs[0]['close']['lo'], engs[0]['close']['ko']), (10, 20))
        self.assertIsNone(engs[1]['close'])  # who=00000002 is another participant set: its own engagement

    def test_l4_ec_of_another_op_does_not_close(self):
        seat = botlog.SeatLog(1, 'x.wasm', 2)
        for i, body in enumerate([
                'eo q=0 t=100 eng=1 op=5 n=2 val=200 en=1 ev=100 at=- who=00000001',
                'ec q=1 t=300 eng=1 op=6 end=gap dur=90 ctc=60 lo=10 ko=20 lc=0 kc=0 join=0 jval=0',
                'ec q=2 t=310 eng=1 op=5 end=gap dur=90 ctc=60 lo=10 ko=20 lc=0 kc=0 join=0 jval=0']):
            seat.add(100 + i, 'SC1 ' + body, botlog.SCHEMA)
        engs, dups, orphans = botlog.engagements(seat)
        self.assertEqual(orphans, 1)
        self.assertEqual(engs[0]['close'].t, 310)

    # M2: every bot seat of the end lines has a row.
    def test_m2_bot_seat_without_lines_has_a_row(self):
        b = Lines()
        op1(b, pr=False)
        rows = botlog.summarize(self.run_of(b, bots=((1, 2, 'no', '-'), (2, 3, 'yes', '40'))))
        self.assertEqual([(r['seat'], r['sc1'], r['flags']) for r in rows], [(1, 1, '-'), (2, 0, 'nolog')])
        self.assertEqual(rows[1]['launch_seat'], 3)

    # M3: a prediction made while an engagement is open.
    def test_m3_engagement_open_at_prediction_time(self):
        b = Lines()
        op1(b)
        b.sc(200, 'eo', 'eng=1 op=1 n=5 val=500 en=2 ev=200 at=- who=0000abcd')
        b.sc(300, 'pr', 'op=1 th=2 src=rule pc=900 lo=100 ko=100 dur=100 blo=100 bko=100')
        b.sc(1500, 'ec', 'eng=1 op=1 end=wiped dur=1300 ctc=1300 lo=500 ko=130 lc=5 kc=1 join=0 jval=0')
        b.sc(1500, 'oc', 'op=1 res=wiped dur=1400 eng=1 ctc=1300 lo=500 ko=100 lc=5 kc=1 goal=0 why=other')
        first, second = self.labels_of(b, ticks=6000)
        # [100, 1000] holds 800 of the 1300 contact frames [200, 1500].
        self.assertEqual(dict(first['label']), {'contact': 1, 'n_eng': 1, 'open_at_t': False, 'lo': 614,
                                                'ko': 400, 'clamped': False, 'dur': 800, 'ctc': 800})
        # [300, 1200] holds 900 of them, and the engagement was already open at 300.
        self.assertEqual(dict(second['label']), {'contact': 1, 'n_eng': 1, 'open_at_t': True, 'lo': 692,
                                                 'ko': 450, 'clamped': False, 'dur': 900, 'ctc': 900})
        self.assertFalse(second['censored'])

    def test_l1_join_value_in_the_denominator_and_clamp(self):
        b = Lines()
        op1(b)
        b.sc(200, 'eo', 'eng=1 op=1 n=5 val=500 en=2 ev=200 at=- who=0000abcd')
        b.sc(300, 'ec', 'eng=1 op=1 end=wiped dur=100 ctc=100 lo=1000 ko=900 lc=9 kc=3 join=4 jval=500')
        b.sc(300, 'oc', 'op=1 res=wiped dur=200 eng=1 ctc=100 lo=1000 ko=900 lc=9 kc=3 goal=0 why=other')
        (lab,) = self.labels_of(b)
        self.assertEqual((lab['label']['lo'], lab['label']['ko'], lab['label']['clamped']), (1000, 1000, True))

    # M4: a stopped bot's log ends at stop_tick.
    def test_m4_bot_stopped_censors_windows_past_the_stop(self):
        b = Lines()
        op1(b, t=800)
        (lab,) = self.labels_of(b, ticks=6000, bots=((1, 2, 'yes', '1000'),))
        self.assertTrue(lab['censored'])
        self.assertEqual(lab['why_censored'], ['bot stopped'])
        (lab,) = self.labels_of(b, ticks=6000, bots=((1, 2, 'yes', '1700'),))
        self.assertFalse(lab['censored'])

    def test_open_operation_with_the_run_ending_after_the_window(self):
        b = Lines()
        op1(b)
        (lab,) = self.labels_of(b, ticks=1000)
        self.assertEqual((lab['label']['contact'], lab['censored']), (0, False))
        (lab,) = self.labels_of(b, ticks=999)
        self.assertEqual(lab['why_censored'], ['run ended'])

    # Gap evidence, one at a time.
    def test_gap_line_censors(self):
        b = Lines()
        op1(b)
        b.sc(700, 'gap', 'lost=3 from=650 to=650')
        (lab,) = self.labels_of(b)
        self.assertEqual(lab['why_censored'], ['log gap'])

    def test_q_jump_censors(self):
        b = Lines()
        op1(b)
        b.sc(600, 'err', 'code=other at=tick a=- b=-', skip=1)
        (lab,) = self.labels_of(b)
        self.assertEqual(lab['why_censored'], ['log gap'])

    def test_m5_q_jump_reaching_into_the_window_censors(self):
        # The lines lost fall between 100 and 1200; the line after the loss is past the window [100, 1000].
        b = Lines()
        op1(b)
        b.sc(1200, 'oc', 'op=1 res=done dur=1100 eng=1 ctc=100 lo=0 ko=0 lc=0 kc=0 goal=- why=goal', skip=2)
        run = self.run_of(b)
        self.assertEqual(run['seats'][1].q_jumps, [(100, 1200, 2)])
        (lab,) = botlog.labels(run)
        self.assertEqual(lab['why_censored'], ['log gap'])
        # A jump wholly after the window does not.
        b = Lines()
        op1(b)
        b.sc(1100, 'err', 'code=other at=tick a=- b=-')
        b.sc(1200, 'err', 'code=other at=tick a=- b=-', skip=2)
        (lab,) = self.labels_of(b)
        self.assertFalse(lab['censored'])

    def test_full_marker_censors(self):
        b = Lines()
        op1(b)
        b.out.append('module_log tick=500 (the log is full: older lines of this frame may be lost)')
        (lab,) = self.labels_of(b)
        self.assertEqual(lab['why_censored'], ['log gap'])


class Decisions(Base):
    """FASTTRACK D1: thinks (tk) with their candidates (cd + cx), think-level features (ft op=0), the operations
    they started (oo th=) and their results, and fight decisions with their pr."""

    def test_decisions(self):
        b = Lines()
        b.sc(93, 'tk', 'th=1 cand=2 pre=2 pick=1 keep=0 cost=24000')
        b.sc(93, 'cd', 'th=1 k=1 fam=main tgt=50,50 net=60 adj=- ps=615 lo=200 dur=300 sel=1 rej=-')
        b.sc(93, 'cd', 'th=1 k=2 fam=harass tgt=- net=-100 adj=- ps=0 lo=0 dur=0 sel=0 rej=res')
        # cx and the summary come two frames later (sc-fast); the second candidate's cx was lost.
        b.sc(95, 'cx', 'th=1 k=1 act=go n=10 val=1000 bud=1200 pri=100 eta=300 def=300 en=200')
        for g, v in (('go', '1,2,3,4,5,6,7,8'), ('ge', '1,2,3,4,5,6,7,8'), ('gs', '1,2,3,4,5,6,7,8')):
            b.sc(95, 'ft', f'op=0 th=1 g={g} v={v}')
        b.sc(99, 'oo', 'op=1 th=1 fam=main tgt=50,50 n=10 val=1000 eta=300')
        b.sc(99, 'pr', 'op=1 th=1 src=rule pc=1000 lo=200 ko=1000 dur=0 blo=200 bko=1000')
        b.sc(400, 'tk', 'th=2 cand=2 pre=2 pick=1 keep=1 cost=24000')
        b.sc(400, 'cd', 'th=2 k=1 fam=main tgt=60,60 net=-20 adj=- ps=400 lo=0 dur=0 sel=1 rej=-')
        b.sc(400, 'cx', 'th=2 k=1 act=retr n=7 val=700 bud=0 pri=100 eta=- def=0 en=900')
        b.sc(400, 'pr', 'op=1 th=2 src=rule pc=1000 lo=1000 ko=600 dur=0 blo=1000 bko=600')
        b.sc(600, 'oc', 'op=1 res=retr dur=501 eng=0 ctc=0 lo=300 ko=100 lc=3 kc=1 goal=0 why=ratio')
        one, two = botlog.decisions(self.run_of(b))
        self.assertEqual((one['th'], one['t'], one['cand'], one['pick']), (1, 93, 2, 1))
        self.assertEqual([c['k'] for c in one['cands']], [1, 2])
        self.assertEqual(one['cands'][0]['cx']['act'], 'go')
        self.assertEqual(one['cands'][0]['cx']['def'], 300)
        self.assertIsNone(one['cands'][1]['cx'])
        self.assertEqual((list(one['feat']), one['feat_t']), (['go', 'ge', 'gs'], 95))
        (op,) = one['ops']
        self.assertEqual((op['op'], op['oc']['res'], op['oc']['t']), (1, 'retr', 600))
        self.assertEqual(len(one['pr']), 1)
        self.assertEqual(two['cands'][0]['cx']['act'], 'retr')
        self.assertEqual(two['ops'], [])
        # No summary at th 2: the latest one (th 1's) stands.
        self.assertEqual((list(two['feat']), two['feat_t']), (['go', 'ge', 'gs'], 95))
        self.assertEqual(two['pr'][0]['lo'], 1000)
        # The think-level ft lines are not a prediction's features.
        (lab, _) = botlog.labels(self.run_of(b))
        self.assertEqual(lab['feat'], {})
        buf = io.StringIO()
        with redirect_stdout(buf):
            self.assertEqual(botlog.main(['decisions', self.write('\n'.join(b.out + end_lines()) + '\n')]), 0)
        self.assertEqual(len(buf.getvalue().splitlines()), 2)

    def test_production_decisions(self):
        """FASTTRACK L2: the production context comes before the queue's tk; each group's latest line holds."""
        b = Lines()
        for g, v in (('go', '1,2,3,4,5,6,7,8'), ('ge', '1,2,3,4,5,6,7,8'), ('gs', '1,2,3,4,5,6,7,8')):
            b.sc(95, 'ft', f'op=0 th=1 g={g} v={v}')
        for g in ('pe', 'pb', 'pc', 'pu', 'pn', 'px'):
            b.sc(109, 'ft', f'op=0 th=2 g={g} v=1,2,3,4,5,6,7,8')
        b.sc(109, 'tk', 'th=2 cand=2 pre=2 pick=1 keep=0 cost=32500')
        b.sc(109, 'cd', 'th=2 k=1 fam=prod_bld tgt=- net=90 adj=- ps=1000 lo=2000 dur=0 sel=1 rej=-')
        b.sc(109, 'cx', 'th=2 k=1 act=refinery n=1 val=2000 bud=2400 pri=90 eta=- def=2000 en=0')
        b.sc(110, 'cd', 'th=2 k=2 fam=prod_bld tgt=- net=0 adj=- ps=1000 lo=0 dur=0 sel=0 rej=low')
        b.sc(110, 'cx', 'th=2 k=2 act=save n=0 val=0 bud=2400 pri=0 eta=- def=0 en=0')
        # A later production think sends only the groups that changed.
        b.sc(139, 'ft', 'op=0 th=3 g=pe v=9,9,9,9,9,9,9,9')
        b.sc(139, 'tk', 'th=3 cand=1 pre=1 pick=0 keep=0 cost=19500')
        b.sc(139, 'cd', 'th=3 k=1 fam=prod_veh tgt=- net=0 adj=- ps=0 lo=0 dur=0 sel=1 rej=-')
        b.sc(139, 'cx', 'th=3 k=1 act=save n=0 val=0 bud=0 pri=0 eta=- def=0 en=0')
        one, two = botlog.decisions(self.run_of(b))
        self.assertEqual(one['kind'], 'prod')
        self.assertEqual(list(one['feat']), ['go', 'ge', 'gs', 'pe', 'pb', 'pc', 'pu', 'pn', 'px'])
        self.assertEqual(one['feat_t'], 109)
        self.assertEqual([c['cx']['act'] for c in one['cands']], ['refinery', 'save'])
        self.assertEqual(two['feat']['pe'], [9] * 8)
        self.assertEqual(two['feat']['pb'], [1, 2, 3, 4, 5, 6, 7, 8])
        self.assertEqual((two['pick'], two['kind']), (0, 'prod'))

    def test_kinds(self):
        b = Lines()
        b.sc(93, 'tk', 'th=1 cand=1 pre=1 pick=1 keep=0 cost=6500')
        b.sc(93, 'cd', 'th=1 k=1 fam=main tgt=50,50 net=60 adj=- ps=615 lo=200 dur=300 sel=1 rej=-')
        b.sc(94, 'tk', 'th=2 cand=1 pre=1 pick=1 keep=0 cost=6500')
        b.sc(94, 'cd', 'th=2 k=1 fam=main tgt=50,50 net=60 adj=- ps=615 lo=200 dur=0 sel=1 rej=-')
        b.sc(94, 'cx', 'th=2 k=1 act=hold n=7 val=700 bud=0 pri=100 eta=- def=0 en=900')
        self.assertEqual([d['kind'] for d in botlog.decisions(self.run_of(b))], ['think', 'fight'])


class Econ(Base):
    """FASTTRACK L2: income labels N frames on and the income break from the mining summaries."""

    def test_econ_labels(self):
        b = Lines()
        incs = [0, 600, 1200, 1500, 1400, 1300, 900, 700, 650, 1000, 1100]
        for i, inc in enumerate(incs):
            t = 100 + 900 * i
            b.sc(t, 'ft', f'op=0 th={i + 1} g=gm v=40000,20000,10000,0,{inc},0,-1,2')
            b.sc(t, 'ft', f'op=0 th={i + 1} g=gx v=3,40,9000,60,15000,500,9,0')
        rows = botlog.econ(self.run_of(b))
        self.assertEqual(len(rows), len(incs))
        first = rows[0]
        self.assertEqual(first['gm']['inc'], 0)
        self.assertEqual(first['gx']['nfld'], 3)
        lab = first['label']
        self.assertEqual((lab['inc_1800'], lab['inc_3600'], lab['inc_7200']), (1200, 1400, 650))
        # Peak 1500 at t=2800; 700 < 750 at t=6400 is the first break.
        self.assertEqual(lab['drop_t'], 6400)
        self.assertEqual(lab['drop_in'], 6300)
        self.assertFalse(lab['drop_cens'])
        self.assertEqual(rows[6]['label']['drop_in'], 0 + 900)
        self.assertTrue(rows[7]['label']['dropped'])
        last = rows[-1]['label']
        self.assertIsNone(last['inc_1800'])
        # Rows at or after the break are out of the first-drop risk set.
        self.assertFalse(last['drop_risk'])
        self.assertIsNone(last['drop_in'])
        self.assertIsNone(last['drop_cens'])
        self.assertEqual(rows[0]['refund_src'], 'none')
        self.assertEqual(lab['inc'], 0)
        # 1000 < 1500/2 is false: back over the line.
        self.assertFalse(rows[9]['label']['dropped'])
        buf = io.StringIO()
        with redirect_stdout(buf):
            self.assertEqual(botlog.main(['econ', self.write('\n'.join(b.out + end_lines()) + '\n')]), 0)
        self.assertEqual(len(buf.getvalue().splitlines()), len(incs))

    @staticmethod
    def summaries(b, incs, t0=900, step=900):
        for i, inc in enumerate(incs):
            t = t0 + step * i
            b.sc(t, 'ft', f'op=0 th={i + 1} g=gm v=40000,20000,10000,0,{inc},0,-1,2')
            b.sc(t, 'ft', f'op=0 th={i + 1} g=gx v=3,40,9000,60,15000,500,9,0')

    def econ_of(self, b, extra=(), **end):
        return botlog.econ(botlog.read_run(self.write('\n'.join(b.out + list(extra) + end_lines(**end)) + '\n')))

    def test_first_drop_risk_set(self):
        """M2 review (t6-codex, t8-claude): incomes 400/1200/500/1100/300 every 900 frames. The old labels gave the
        break row drop_in=0 (a trivial label) and the recovered row 3600 drop_in=900 (a recurrent drop)."""
        b = Lines()
        self.summaries(b, [400, 1200, 500, 1100, 300])
        rows = self.econ_of(b, ticks=6000)
        labs = [r['label'] for r in rows]
        self.assertEqual([x['drop_t'] for x in labs], [2700] * 5)
        self.assertEqual([x['dropped'] for x in labs], [False, False, True, False, True])
        self.assertEqual([x['drop_risk'] for x in labs], [True, True, False, False, False])
        self.assertEqual([x['drop_in'] for x in labs], [1800, 900, None, None, None])
        self.assertEqual([x['drop_end'] for x in labs], ['drop', 'drop', None, None, None])
        self.assertEqual([x['drop_cens'] for x in labs], [False, False, None, None, None])
        self.assertEqual(labs[0]['end'], 'cap')

    def test_elimination_is_a_competing_event(self):
        b = Lines()
        self.summaries(b, [400, 1200, 1100, 1000])
        rows = self.econ_of(b, ['tick=4000 defeated Computer1 (computer, bot)',
                                'tick=4000 match decided, left: Computer2 (computer, Original AI)'], ticks=4000)
        labs = [r['label'] for r in rows]
        self.assertTrue(all(x['drop_risk'] for x in labs))
        self.assertEqual({x['drop_end'] for x in labs}, {'elim'})
        self.assertEqual([x['end_in'] for x in labs], [3100, 2200, 1300, 400])
        self.assertEqual({x['drop_cens'] for x in labs}, {False})
        self.assertEqual(labs[0]['end'], 'elim')

    def test_cap_win_and_stop_are_censoring(self):
        for extra, end, kind in (((), {}, 'cap'),
                                 (('tick=4000 defeated Computer2 (computer, Original AI)',
                                   'tick=4000 match decided, left: Computer1 (computer, bot)'), {}, 'won'),
                                 ((), {'bots': ((1, 2, 'yes', '3900'),)}, 'stopped')):
            b = Lines()
            self.summaries(b, [400, 1200, 1100, 1000])
            labs = [r['label'] for r in self.econ_of(b, extra, ticks=6000, **end)]
            self.assertEqual({x['drop_end'] for x in labs}, {'cens'}, kind)
            self.assertEqual({x['drop_cens'] for x in labs}, {True}, kind)
            self.assertEqual([x['end_in'] for x in labs], [2700, 1800, 900, 0], kind)
            self.assertEqual(labs[0]['end'], kind)

    # Raw gm inc 1800 from t=4049 on is a 4,000-credit sale at 4000 (1,000 a minute over the 3,600-frame window);
    # left in, the 1,800 peak makes 800 a false break.
    SALE_INCS = [0, 600, 800, 800, 1800, 1800, 1800, 1800, 800, 800]

    def test_sale_refunds_stripped_from_econ_lines(self):
        b = Lines()
        self.summaries(b, self.SALE_INCS, t0=449)
        econ = ['ECON seat=1 tick=0 ev=start pr=0 cmd=1 diff=0 rof=1.000000 grant=0 money=10000 pb=1.000000'
                ' rp=0.500000',
                'ECON seat=1 tick=4000 ev=sell site=bld type=GAPOWR pr=0 soy=0 cost=4000 refund=4000',
                'ECON seat=2 tick=4100 ev=sell site=bld type=NAPOWR pr=0 soy=0 cost=800 refund=800']
        rows = self.econ_of(b, econ, ticks=10000)
        self.assertEqual({r['refund_src'] for r in rows}, {'econ'})
        labs = [r['label'] for r in rows]
        self.assertEqual([x['refund'] for x in labs], [0, 0, 0, 0, 1000, 1000, 1000, 1000, 0, 0])
        self.assertEqual([x['inc'] for x in labs], [0, 600, 800, 800, 800, 800, 800, 800, 800, 800])
        self.assertEqual(rows[4]['gm']['inc'], 1800)  # the feature stays what the bot saw
        self.assertEqual(labs[2]['inc_1800'], 800)
        self.assertIsNone(labs[0]['drop_t'])
        self.assertEqual(labs[0]['peak'], 0)
        self.assertEqual(labs[-1]['peak'], 800)
        # Without the strip the same summaries break at 7649.
        b = Lines()
        self.summaries(b, self.SALE_INCS, t0=449)
        self.assertEqual(self.econ_of(b, ticks=10000)[0]['label']['drop_t'], 7649)

    def test_sales_of_unknown_value_mask_the_income(self):
        b = Lines()
        self.summaries(b, self.SALE_INCS, t0=449)
        for k in range(11):
            f = 12 + 900 * k
            b.raw(f + 1, f'SC prod2 f={f} seat=0 inf=0 veh=0 harv_built=0 mcv=0 asked=0 b=0/0 placed=0'
                         f' place_rf=0 cancel=0 sold={1 if f > 4000 else 0} harvest=0 deploys=0')
        rows = self.econ_of(b, ticks=10000)
        self.assertEqual({r['refund_src'] for r in rows}, {'sold'})
        labs = [r['label'] for r in rows]
        self.assertEqual([x['inc'] for x in labs], [0, 600, 800, 800, None, None, None, None, None, 800])
        self.assertEqual(labs[0]['inc_3600'], None)  # the summary at 4049 is masked
        self.assertEqual([x['dropped'] for x in labs], [False] * 10)
        self.assertIsNone(labs[0]['drop_t'])


# One real line of each lane kind (sim-bench / scn smokes of ft/main and its lanes, 2026-12-19).
LANE_SAMPLES = {
    'd3_cand': 'SC d3 cand f=1086 seat=0 trk=1 own=0 val=7000 fd=26 rate=49 eta=448 army_eta=272 arr=0 sel=0 '
               'entr=43,64 stand=39,60 fb=29,56',
    'd3_in': 'SC d3 in f=1053 seat=0 trk=1 own=0 val=5250 fd=28 rate=49 eta=489 at=66,79 entr=43,64 def=38,59 '
             'stand=39,60 key=27,55',
    'd3_post': 'SC d3 post f=1056 seat=0 front=0 trk=1 score=7276 fallback=0 army_eta=236 en_eta=489 stand=39,60 '
               'entr=43,64 def=38,59 from=31,52',
    'd3_ready': 'SC d3 ready f=1644 seat=0 front=1 trk=2 took=558 fallback=0 army_eta=381 en_eta=530 en_left=-1 '
                'val=1250 stand=45,40',
    'd3_arrive': 'SC d3 arrive f=1383 seat=0 trk=1 val=4375 since_in=330 at=41,66',
    'd3_repel': 'SC d3 repel f=1713 seat=0 trk=3 peak=4987 now=875 rate=-39 at=46,45',
    'd3_out': 'SC d3 out f=1713 seat=0 trk=3 why=2 val=875 rate=-39 fd=8 at=46,45',
    'd3_gone': 'SC d3 gone f=1503 seat=0 trk=2 arrived=0 peak=5250 last=875',
    'd3_clear': 'SC d3 clear f=1836 seat=0 front=0 trk=5 stand=39,60',
    'd3_status': 'SC d3 f=12 seat=0 field=5 builds=0 trk=0 inc=0 ins=0 outs=0 arr=0 ready=0 late=0 fallb=0 rer=0 '
                 'split=0 repel=0 f0=0,0 f1=0,0',
    'aa_status': 'SC aa f=12 seat=0 ready=1 kirov_mem=2 air_hp=4000 need=7407 have=0 fixed=0 fixed_n=0 raids=0 '
                 'bombs=0 home=0 escort=0 icpt=0 ship=0 escort_want=0 claimed=0 released=0 asked=0 attacks=0 '
                 'sidesteps=0 ship_rate=0 ship_counted=0',
    'aa_tower': 'SC aa tower f=846 cell=79,84 dir=75,80 cos_pct=116 out=4',
    'aa_status2': 'SC aa2 f=912 seat=0 icpt_go=0 icpt_contacts=0 icpt_done=0 icpt_aborts=0 stay_danger=0 '
                  'stay_late=0 stay_weak=0 held_fire=0 leaps=3 mid=75,80 err_n=2 err_curved=0 err_straight=0 '
                  'dir=76,81',
    'march_status': 'SC march f=1209 seat=0 paths=0 loops=0 wps=0 issue_rf=0 commits=0 rf_wp=0 rf_conn=0 '
                    'rf_commit=0 arrived=0 stagger=0 cleared=0 expired=0 stalls=1 recovered=1 stragglers=0 waves=0 '
                    'absorbed=0 routes=1 leashed=8 max_ahead=9 why=1:2,3:1,',
    'air_threat': 'SC air threat f=640 built=600 h=1234 x=80 y=85 r=9 f=1700 unit=0',
    'air_loss': 'SC air loss f=2213 seat=0 jet=4567 killer=890 kty=NAFLAK kat=70,82',
    'air_loss2': 'SC air loss2 jet=4567 en_now=0 bld_now=1 in_snap=1 snap_f=2190 snap_n=31 built_at=1800 in_map=1 '
                 'map_reach=8 map_rate=1700 anti_air=1 armed=1 hits=3 reach=8 rate=1700 en_len=40 en_bld_len=22',
    'site_cand': 'SC expand f=4527 seat=0 why=3 top=16 small=4 danger=11 most_field=17100 least_danger=200 '
                 'best_field=11900 pays=1 site=0 money=4023 lost=0 sites=0 nosite=0',
}


class Lanes(Base):
    def test_every_kind_has_a_sample_that_reads(self):
        self.assertEqual(set(LANE_SAMPLES), set(botlog.LANES))
        for kind, body in LANE_SAMPLES.items():
            got, f = botlog.parse_lane(body)
            self.assertEqual(got, kind)
            self.assertEqual(list(f)[:len(botlog.LANES[kind][3])], [n for _, _, n in botlog.LANES[kind][3]])

    def test_fam_words_are_schema_words(self):
        fams = botlog.SCHEMA.vocabs['fam']
        for kind, (_prefix, fam, _act, _spec) in botlog.LANES.items():
            self.assertIn(fam, fams, kind)
        # Appended at the end: the D1/L2 words keep their indices (eval/features.py one-hot).
        self.assertEqual(fams[-3:], ['front', 'aa', 'site'])
        self.assertEqual(fams.index('prod_nav'), 40)

    def test_values(self):
        _, f = botlog.parse_lane(LANE_SAMPLES['d3_cand'])
        self.assertEqual((f['f'], f['seat'], f['sel'], f['entr'], f['fb']), (1086, 0, 0, (43, 64), (29, 56)))
        _, f = botlog.parse_lane(LANE_SAMPLES['d3_ready'])
        self.assertEqual(f['en_left'], -1)
        _, f = botlog.parse_lane(LANE_SAMPLES['march_status'])
        self.assertEqual(f['why'], '1:2,3:1,')
        _, f = botlog.parse_lane(LANE_SAMPLES['march_status'].rsplit(' ', 1)[0] + ' why=')
        self.assertEqual(f['why'], '')
        # The threat's second `f` is its fire rate.
        _, f = botlog.parse_lane(LANE_SAMPLES['air_threat'])
        self.assertEqual((f['f'], f['rate']), (640, 1700))
        _, f = botlog.parse_lane(LANE_SAMPLES['air_loss'])
        self.assertEqual((f['kty'], f['kat']), ('NAFLAK', (70, 82)))

    def test_longest_prefix_and_unknown_kinds(self):
        self.assertEqual(botlog.lane_kind(LANE_SAMPLES['air_loss2']), 'air_loss2')
        self.assertEqual(botlog.lane_kind(LANE_SAMPLES['aa_status2']), 'aa_status2')
        self.assertEqual(botlog.lane_kind('SC aa icpt weak f=1626 lead=780 rate=5600 need=7407'), None)
        self.assertEqual(botlog.lane_kind('SC d3 map f=642 seat=0 ox=-37 oy=-14 step=2 n=65 home=27,50'), None)
        self.assertIsNone(botlog.parse_lane('SC status f=900 seat=0'))

    def test_bad_lines(self):
        body = LANE_SAMPLES['d3_cand']
        with self.assertRaises(botlog.LaneError) as e:
            botlog.parse_lane(body.replace('val=7000', 'val=x'))
        self.assertEqual((e.exception.code, e.exception.at), ('value', 4))
        with self.assertRaises(botlog.LaneError) as e:
            botlog.parse_lane(body.replace(' fd=26', ''))
        self.assertEqual((e.exception.code, e.exception.at), ('field', 5))
        with self.assertRaises(botlog.LaneError) as e:
            botlog.parse_lane(body.replace('stand=39,60', 'stand=39'))
        self.assertEqual(e.exception.code, 'value')
        with self.assertRaises(botlog.LaneError) as e:
            botlog.parse_lane(body + ' oops')
        self.assertEqual(e.exception.code, 'text')

    def test_a_field_added_after_the_known_ones_is_kept(self):
        _, f = botlog.parse_lane(LANE_SAMPLES['d3_clear'] + ' took=12 at=3,4 why=gone seat=1')
        self.assertEqual((f['took'], f['at'], f['why'], f['seat_8']), (12, (3, 4), 'gone', 1))

    def test_run_rows_and_cli(self):
        b = Lines()
        b.sc(0, 'hi', 'house=2 mask=15 diag=7 cgap=90 cap=31 build=0000abcd')
        for t, kind in enumerate(LANE_SAMPLES, 1):
            b.raw(t * 10, LANE_SAMPLES[kind])
        b.raw(500, LANE_SAMPLES['d3_out'].replace('why=2', 'why=two'))
        b.raw(510, 'SC status f=900 seat=0 level=0')
        path = self.write('\n'.join(b.out + end_lines()) + '\n')
        run = botlog.read_run(path)
        seat = run['seats'][1]
        self.assertEqual(seat.text, len(LANE_SAMPLES) + 2)
        self.assertEqual(len(seat.lanes), len(LANE_SAMPLES))
        self.assertEqual([(t, e.code) for t, _, e in seat.lane_bad], [(500, 'value')])
        rows = botlog.lanes(run)
        self.assertEqual([r['kind'] for r in rows], list(LANE_SAMPLES))
        self.assertEqual((rows[0]['fam'], rows[0]['act'], rows[0]['tick']), ('front', 'cand', 10))
        self.assertEqual([r['act'] for r in botlog.lanes(run, {'aa_tower', 'site_cand'})], ['tower', 'cand'])
        buf = io.StringIO()
        with redirect_stdout(buf):
            self.assertEqual(botlog.main(['check', path]), 1)
        self.assertIn(f'{len(LANE_SAMPLES)} lane line(s), 1 invalid lane line(s)', buf.getvalue())
        self.assertIn('lane d3_out value(3)', buf.getvalue())
        buf = io.StringIO()
        with redirect_stdout(buf):
            self.assertEqual(botlog.main(['lanes', path, '--kind', 'march_status']), 0)
        (line,) = buf.getvalue().splitlines()
        row = json.loads(line)
        self.assertEqual((row['fam'], row['act'], row['f']['leashed']), ('waypoint', 'status', 8))


if __name__ == '__main__':
    unittest.main()
