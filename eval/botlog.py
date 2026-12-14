#!/usr/bin/env python3
"""botlog.py: the bot's structured log lines (SC1) in sim-bench outputs (docs/log-format.md, P0-TASKS S3).

    python3 eval/botlog.py check   LOG...                      every SC1 line valid (exit 1 if not)
    python3 eval/botlog.py summary LOG... [--json FILE]        per bot seat: operations, real-contact engagements
                                                               (de-duplicated), no-contact and en-route-retreat
                                                               operations, log gaps, faults (DESIGN §8.5 T9)
    python3 eval/botlog.py labels  LOG... [--horizon 900]      engagement-predictor labels, one JSON object a line

A LOG is one sim-bench output. Bot lines reach it as U1's `module_log tick=N <file> (seat L): <body>` (vera20k
6fe0d88f4e; L is the engine's launch seat); the `bot seat=N ... launch_seat=L` end line maps L to the --bot seat N.
The end-of-run facts are pair.py's `parse_log` (reused as is, `read_run(...)['end']`); this file adds the
module_log lines, U1-less BOT_OPS lines (E3) and the SC1 records.

The schema (records, field order and types, vocabularies, feature groups) is docs/log-format.schema.tsv, generated
from crates/core/src/botlog.rs; both parsers accept exactly the canonical text, so a parsed line formats back to
the same bytes.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import sys
from collections import Counter, OrderedDict

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import pair  # noqa: E402  (end-of-run facts and key=value splitting, reused)

SCHEMA_PATH = os.path.join(os.path.dirname(HERE), 'docs', 'log-format.schema.tsv')

UINT = re.compile(r'(?:0|[1-9][0-9]*)\Z')
SINT = re.compile(r'(?:0|-?[1-9][0-9]*)\Z')
HEX8 = re.compile(r'[0-9a-f]{8}\Z')
MODULE_LOG = re.compile(r'^module_log tick=(\d+) (.*)$')
# The engine's prefix for a bot's line: `<file name> (seat <launch seat>): ` (file names: letters, digits, - _ .
# and spaces; vera20k skirmish_launch valid_bot_file_name), `bot` when the module has no name.
PREFIX = re.compile(r'^([A-Za-z0-9][A-Za-z0-9 ._-]*?) \(seat (\d+)\): (.*)$')
FULL = '(the log is full'
BOT_OPS = re.compile(r'^BOT_OPS (seat=\d+.*)$')

RANGES = {'n': (0, 65535), 'u': (0, 2 ** 32 - 1), 'i': (-2 ** 31, 2 ** 31 - 1), 'pm': (0, 1000), 'b': (0, 1),
          'hex': (0, 2 ** 32 - 1)}
RESULTS = ('done', 'fail', 'wiped', 'retr', 'rway', 'noc', 'cancel', 'recall', 'merge')


class LineError(ValueError):
    """Why a body is not a valid SC1 line: `code` as the Rust LineError variant (snake case), `at` the field index
    after q and t, or None."""

    def __init__(self, code, at=None):
        super().__init__(code if at is None else f'{code}({at})')
        self.code = code
        self.at = at


class Schema:
    def __init__(self, path=SCHEMA_PATH):
        self.version = None
        self.consts = {}
        self.classes = {}
        self.recs = OrderedDict()   # tag -> (class, [(name, type, vocab, opt)])
        self.vocabs = OrderedDict()  # name -> [words]
        self.groups = OrderedDict()  # feature group -> [element names]
        with open(path) as f:
            for raw in f:
                line = raw.rstrip('\n')
                if not line or line.startswith('#'):
                    continue
                kind, *rest = line.split('\t')
                if kind == 'version':
                    self.version = rest[0]
                elif kind == 'const':
                    self.consts[rest[0]] = int(rest[1])
                elif kind == 'class':
                    self.classes[rest[0]] = int(rest[1])
                elif kind == 'rec':
                    tag, cls, fields = rest
                    self.recs[tag] = (cls, [self._field(f) for f in fields.split(' ')])
                elif kind == 'vocab':
                    self.vocabs[rest[0]] = rest[1].split(' ')
                elif kind == 'group':
                    self.groups[rest[0]] = rest[1].split(' ')
        self.max_line = self.consts['max_line']
        self.list_max = self.consts['list_max']

    @staticmethod
    def _field(text):
        name, ty = text.split(':', 1)
        opt = ty.endswith('?')
        ty = ty.rstrip('?')
        ty, _, vocab = ty.partition('/')
        return name, ty, vocab or None, opt

    def max_width(self, ty, vocab):
        return {'n': 5, 'u': 10, 'i': 11, 'pm': 4, 'b': 1, 'pt': 11, 'hex': 8,
                'list': self.list_max * 12 - 1}.get(ty) or max(len(w) for w in self.vocabs[vocab])

    def max_len(self, tag):
        _, fields = self.recs[tag]
        head = len(self.version) + 1 + len(tag) + len(' q=') + 5 + len(' t=') + 10
        return head + sum(2 + len(n) + self.max_width(ty, v) for n, ty, v, _ in fields)


SCHEMA = Schema()


class Rec:
    """One SC1 line: tag, q, t and the fields in schema order (None = absent)."""
    __slots__ = ('tag', 'q', 't', 'f')

    def __init__(self, tag, q, t, f):
        self.tag, self.q, self.t, self.f = tag, q, t, f

    def __getitem__(self, name):
        return self.f[name]

    def __repr__(self):
        return f'Rec({format_rec(self)!r})'


def _uint(text, hi):
    if not UINT.match(text):
        return None
    v = int(text)
    return v if v <= hi else None


def _sint(text):
    if not SINT.match(text):
        return None
    v = int(text)
    return v if RANGES['i'][0] <= v <= RANGES['i'][1] else None


def _value(text, ty, vocab, schema):
    if ty == 'hex':
        return int(text, 16) if HEX8.match(text) else None
    if ty == 'i':
        return _sint(text)
    if ty in ('n', 'u', 'pm', 'b'):
        return _uint(text, RANGES[ty][1])
    if ty == 'pt':
        x, sep, y = text.partition(',')
        x, y = _uint(x, 65535), _uint(y, 65535)
        return (x, y) if sep and x is not None and y is not None else None
    if ty == 'tok':
        return text if text in schema.vocabs[vocab] else None
    if ty == 'list':
        parts = text.split(',')
        if len(parts) > schema.list_max:
            return None
        vals = [_sint(p) for p in parts]
        return tuple(vals) if None not in vals else None
    raise ValueError(f'unknown type {ty}')


def _list_len_ok(tag, f, schema):
    if 'g' in f and 'v' in f and f['g'] is not None and f['v'] is not None:
        return len(schema.groups.get(f['g'], ())) == len(f['v'])
    return True


def parse_body(body, schema=SCHEMA):
    """The Rec of a line body (without the engine's prefix); LineError if it is not canonical SC1."""
    if len(body) > schema.max_line:
        raise LineError('too_long')
    if any(not (0x20 <= ord(c) < 0x7f) for c in body):
        raise LineError('text')
    words = body.split(' ')
    if words[0] != schema.version:
        raise LineError('tag')
    if len(words) < 2 or words[1] not in schema.recs:
        raise LineError('rec')
    tag = words[1]
    _, fields = schema.recs[tag]
    if len(words) < 4 or not words[2].startswith('q=') or not words[3].startswith('t='):
        raise LineError('header')
    q, t = _uint(words[2][2:], 65535), _uint(words[3][2:], 2 ** 32 - 1)
    if q is None or t is None:
        raise LineError('header')
    rest = words[4:]
    f = OrderedDict()
    for i, (name, ty, vocab, opt) in enumerate(fields):
        if i >= len(rest):
            raise LineError('count')
        word = rest[i]
        if word == '':
            raise LineError('text')
        if not word.startswith(name + '='):
            raise LineError('name', i)
        text = word[len(name) + 1:]
        if text == '-':
            if not opt:
                raise LineError('absent', i)
            f[name] = None
            continue
        v = _value(text, ty, vocab, schema)
        if v is None:
            raise LineError('value', i)
        f[name] = v
    extra = rest[len(fields):]
    if extra:
        raise LineError('text' if extra[0] == '' else 'count')
    if not _list_len_ok(tag, f, schema):
        raise LineError('list_len', list(f).index('v'))
    return Rec(tag, q, t, f)


def format_rec(rec, schema=SCHEMA):
    """The canonical line of `rec` (inverse of parse_body)."""
    _, fields = schema.recs[rec.tag]
    out = [schema.version, rec.tag, f'q={rec.q}', f't={rec.t}']
    for name, ty, _, _ in fields:
        v = rec.f[name]
        if v is None:
            text = '-'
        elif ty == 'hex':
            text = f'{v:08x}'
        elif ty == 'pt':
            text = f'{v[0]},{v[1]}'
        elif ty == 'list':
            text = ','.join(str(x) for x in v)
        else:
            text = str(v)
        out.append(f'{name}={text}')
    return ' '.join(out)


def is_sc1(body, schema=SCHEMA):
    return body.startswith(schema.version + ' ')


def parse_module_log(line):
    """('full', tick) | ('bot', tick, file, launch_seat, body) | ('module', tick, body) | None."""
    m = MODULE_LOG.match(line)
    if not m:
        return None
    tick, rest = int(m.group(1)), m.group(2)
    if rest.startswith(FULL):
        return ('full', tick)
    p = PREFIX.match(rest)
    if p:
        return ('bot', tick, p.group(1), int(p.group(2)), p.group(3))
    return ('module', tick, rest)


# ----------------------------------------------------------------------------------------------- one run

class SeatLog:
    """The SC1 records of one bot seat in one run, with what went wrong reading them."""

    def __init__(self, key, file, launch_seat):
        self.key, self.file, self.launch_seat = key, file, launch_seat
        self.recs = []       # Rec, in log order
        self.ticks = []      # module_log tick of each Rec
        self.text = 0        # other lines of this bot (banter, legacy `SC ...` lines)
        self.bad = []        # (tick, body, LineError)
        self.q_jumps = []    # (tick, lines missing before this one)
        self._q = None

    def add(self, tick, body, schema):
        if not is_sc1(body, schema):
            self.text += 1
            return
        try:
            rec = parse_body(body, schema)
        except LineError as e:
            self.bad.append((tick, body, e))
            return
        expect = 0 if self._q is None else (self._q + 1) % 65536
        if rec.q != expect:
            self.q_jumps.append((tick, (rec.q - expect) % 65536))
        self._q = rec.q
        self.recs.append(rec)
        self.ticks.append(tick)


def read_run(path, schema=SCHEMA):
    """One sim-bench output: {'path', 'end' (pair.parse_log), 'seats' {key: SeatLog}, 'full' [ticks],
    'modules' (non-bot module lines), 'bot_ops' {seat: dict}, 'last_tick'}. A seat's key is its --bot seat
    number (int) when the end lines map its launch seat, else 'L<launch seat>'."""
    end = pair.parse_log(path)
    by_launch = {}
    for seat, d in end['bots'].items():
        if str(d.get('launch_seat', '')).isdigit():
            by_launch[int(d['launch_seat'])] = int(seat)
    run = {'path': path, 'end': end, 'seats': OrderedDict(), 'full': [], 'modules': 0, 'bot_ops': {},
           'last_tick': end['ticks']}
    last = 0
    if end['missing']:
        return run
    with open(path, errors='replace') as f:
        for raw in f:
            line = raw.rstrip('\n')
            if line.startswith('module_log '):
                m = parse_module_log(line)
                if m is None:
                    continue
                last = max(last, m[1])
                if m[0] == 'full':
                    run['full'].append(m[1])
                elif m[0] == 'module':
                    run['modules'] += 1
                else:
                    _, tick, file, launch, body = m
                    key = by_launch.get(launch, f'L{launch}')
                    seat = run['seats'].get(key)
                    if seat is None:
                        seat = run['seats'][key] = SeatLog(key, file, launch)
                    seat.add(tick, body, schema)
            elif line.startswith('BOT_OPS '):
                m = BOT_OPS.match(line)
                if m:
                    d = pair.kv(m.group(1))
                    run['bot_ops'][int(d['seat'])] = d
    if run['last_tick'] is None:
        run['last_tick'] = last
    return run


def _cgap(seat, schema):
    for rec in seat.recs:
        if rec.tag == 'hi':
            return rec['cgap']
    return schema.consts['contact_gap']


def engagements(seat, schema=SCHEMA):
    """The seat's engagements after de-duplication (operation + participants + continuous contact window,
    docs/log-format.md §5): a list of dicts {eng, op, who, open (Rec), close (Rec or None while open), dups},
    the number of `eo` lines merged as duplicates, and the number of `ec` lines without an open `eo`.
    An `eo` with the (op, who) of an engagement still open, or opened at most `cgap` frames (the `hi` line's,
    else the schema's) after its last contact, continues that engagement; the merged close sums the parts'
    contact frames, losses, kills and joins and runs `dur` from the first open to the last contact."""
    cgap = _cgap(seat, schema)
    out, by_id, by_key = [], {}, {}
    dups = orphans = 0
    for rec in seat.recs:
        if rec.tag == 'eo':
            key = (rec['op'], rec['who'])
            prev = by_key.get(key)
            if prev is not None and (prev['pending'] > 0 or rec.t - prev['last'] <= cgap):
                prev['dups'] += 1
                prev['pending'] += 1
                dups += 1
                by_id[rec['eng']] = (prev, rec.t)
                continue
            e = {'eng': rec['eng'], 'op': rec['op'], 'who': rec['who'], 'open': rec, 'close': None, 'dups': 0,
                 'parts': [], 'pending': 1, 'last': rec.t}
            out.append(e)
            by_id[rec['eng']] = (e, rec.t)
            by_key[key] = e
        elif rec.tag == 'ec':
            entry = by_id.pop(rec['eng'], None)
            if entry is None or entry[0]['op'] != rec['op']:
                orphans += 1
                continue
            e, seg_t = entry
            e['parts'].append(rec)
            e['pending'] -= 1
            e['last'] = max(e['last'], seg_t + rec['dur'])
    for e in out:
        if e['pending'] > 0 or not e['parts']:
            continue
        last = e['parts'][-1]
        f = OrderedDict([('eng', e['eng']), ('op', e['op']), ('end', last['end']),
                         ('dur', e['last'] - e['open'].t)])
        for k in ('ctc', 'lo', 'ko', 'lc', 'kc', 'join'):
            f[k] = sum(p[k] for p in e['parts'])
        e['close'] = Rec('ec', last.q, last.t, f)
    return out, dups, orphans


def operations(seat):
    """{op: {'open': Rec or None, 'close': Rec or None}} in first-seen order."""
    ops = OrderedDict()
    for rec in seat.recs:
        if rec.tag in ('oo', 'oc'):
            o = ops.setdefault(rec['op'], {'open': None, 'close': None})
            o['open' if rec.tag == 'oo' else 'close'] = rec
    return ops


def summarize(run, schema=SCHEMA):
    """One dict per bot seat (T9 counts and log health)."""
    rows = []
    for key, seat in run['seats'].items():
        bot = run['end']['bots'].get(str(key), {})
        engs, dups, orphans = engagements(seat, schema)
        ops = operations(seat)
        res = Counter(o['close']['res'] for o in ops.values() if o['close'] is not None)
        tags = Counter(r.tag for r in seat.recs)
        ops_d = run['bot_ops'].get(key, {})
        row = OrderedDict([
            ('file', os.path.basename(run['path'])), ('seat', key), ('bot', seat.file),
            ('launch_seat', seat.launch_seat), ('stopped', bot.get('stopped', '-')),
            ('stop_tick', bot.get('stop_tick', '-')), ('last_tick', run['last_tick']),
            ('sc1', len(seat.recs)), ('text', seat.text), ('bad', len(seat.bad)),
            ('ops', len(ops)), ('ops_open', sum(1 for o in ops.values() if o['close'] is None)),
            ('eng', len(engs)), ('eng_dup', dups), ('eng_open', sum(1 for e in engs if e['close'] is None)),
            ('eng_orphan_close', orphans),
            ('noc', res['noc']), ('rway', res['rway']),
        ])
        for r in RESULTS:
            if r not in ('noc', 'rway'):
                row['res_' + r] = res[r]
        row['gap_lines'] = sum(r['lost'] for r in seat.recs if r.tag == 'gap')
        row['q_lost'] = sum(n for _, n in seat.q_jumps)
        row['log_full'] = len(run['full'])
        row['err'] = tags['err']
        row['bud'] = tags['bud']
        row['pr'] = tags['pr']
        row['ops_p99'] = ops_d.get('p99', bot.get('ops_p99', '-'))
        row['ops_max'] = ops_d.get('max', bot.get('ops_max', '-'))
        rows.append(row)
    return rows


def _losses(seat, lo_t, hi_t, run):
    """Whether the seat's log may miss lines in [lo_t, hi_t]: a q jump, a gap record or a full log marker."""
    if any(lo_t <= t <= hi_t for t, _ in seat.q_jumps):
        return True
    if any(r.tag == 'gap' and r['to'] >= lo_t and r['from'] <= hi_t for r in seat.recs):
        return True
    return any(lo_t <= t <= hi_t for t in run['full'])


def labels(run, horizon=None, schema=SCHEMA):
    """Engagement-predictor labels (docs/log-format.md §6): one dict per `pr` record."""
    horizon = schema.consts['label_horizon'] if horizon is None else horizon
    out = []
    for key, seat in run['seats'].items():
        engs, _, _ = engagements(seat, schema)
        ops = operations(seat)
        feats = {}
        for r in seat.recs:
            if r.tag == 'ft':
                feats.setdefault((r['op'], r['th'], r.t), OrderedDict())[r['g']] = list(r['v'])
        for r in seat.recs:
            if r.tag != 'pr':
                continue
            t, op = r.t, r['op']
            end_t = t + horizon
            mine = [e for e in engs if e['op'] == op and t <= e['open'].t <= end_t]
            close = ops.get(op, {}).get('close')
            why = []
            if close is None and run['last_tick'] < end_t:
                why.append('run ended')
            if any(e['close'] is None for e in mine):
                why.append('engagement open')
            if _losses(seat, t, min(end_t, run['last_tick']), run):
                why.append('log gap')
            f = feats.get((op, r['th'], t), {})
            lab = OrderedDict([('contact', 1 if mine else 0), ('n_eng', len(mine))])
            if mine:
                val = sum(e['open']['val'] for e in mine)
                ev = sum(e['open']['ev'] for e in mine)
                closed = [e['close'] for e in mine if e['close'] is not None]
                lab['lo'] = 1000 * sum(c['lo'] for c in closed) // val if val else None
                lab['ko'] = 1000 * sum(c['ko'] for c in closed) // ev if ev else None
                lab['dur'] = sum(c['dur'] for c in closed)
                lab['ctc'] = sum(c['ctc'] for c in closed)
            out.append(OrderedDict([
                ('file', os.path.basename(run['path'])), ('seat', key), ('op', op), ('th', r['th']), ('t', t),
                ('src', r['src']),
                ('pred', OrderedDict((k, r[k]) for k in ('pc', 'lo', 'ko', 'dur', 'blo', 'bko'))),
                ('feat', f), ('feat_complete', list(f) == list(schema.groups)),
                ('label', lab), ('censored', bool(why)), ('why_censored', why),
            ]))
    return out


# ----------------------------------------------------------------------------------------------- CLI

def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split('\n\n')[0])
    sub = ap.add_subparsers(dest='cmd', required=True)
    c = sub.add_parser('check', help='every SC1 line valid')
    c.add_argument('logs', nargs='+')
    s = sub.add_parser('summary', help='per bot seat counts (TSV)')
    s.add_argument('logs', nargs='+')
    s.add_argument('--json')
    lb = sub.add_parser('labels', help='engagement-predictor labels (JSON lines)')
    lb.add_argument('logs', nargs='+')
    lb.add_argument('--horizon', type=int, default=None)
    args = ap.parse_args(argv)

    if args.cmd == 'check':
        bad = 0
        for path in args.logs:
            run = read_run(path)
            for seat in run['seats'].values():
                for tick, body, err in seat.bad:
                    print(f'{path}: tick={tick} seat={seat.key}: {err}: {body}')
                    bad += 1
                for tick, n in seat.q_jumps:
                    print(f'{path}: tick={tick} seat={seat.key}: {n} line(s) lost before this one (q jump)')
            for tick in run['full']:
                print(f'{path}: tick={tick}: module log full, older lines of this frame may be lost')
        print(f'check: {len(args.logs)} file(s), {bad} invalid SC1 line(s)')
        return 1 if bad else 0
    if args.cmd == 'summary':
        rows = [row for path in args.logs for row in summarize(read_run(path))]
        if rows:
            cols = list(rows[0])
            print('\t'.join(cols))
            for row in rows:
                print('\t'.join(str(row[c]) for c in cols))
        if args.json:
            with open(args.json, 'w') as fh:
                json.dump(rows, fh, indent=1)
        return 0
    for path in args.logs:
        for lab in labels(read_run(path), args.horizon):
            print(json.dumps(lab, separators=(',', ':')))
    return 0


if __name__ == '__main__':
    sys.exit(main())
