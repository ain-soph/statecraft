#!/usr/bin/env python3
"""botlog.py: the bot's structured log lines (SC1) in sim-bench outputs (docs/log-format.md, P0-TASKS S3).

    python3 eval/botlog.py check   LOG...                      every SC1 line valid (exit 1 if not)
    python3 eval/botlog.py summary LOG... [--json FILE]        per bot seat: operations, real-contact engagements
                                                               (de-duplicated), no-contact and en-route-retreat
                                                               operations, log gaps, faults (DESIGN §8.5 T9)
    python3 eval/botlog.py labels  LOG... [--horizon 900]      engagement-predictor labels, one JSON object a line
    python3 eval/botlog.py decisions LOG...                    decision log (FASTTRACK D1): one JSON object per
                                                               `tk` with its candidates (`cd` + `cx`), think-level
                                                               features (`ft op=0`), the operations it started
                                                               (`oo th=`) with their `oc`, and its `pr` lines;
                                                               `kind` think / fight / prod (L2 production queues);
                                                               M2 S0: `xp` and its context `ctx` (xa..xd)
    python3 eval/botlog.py econ LOG...                         economy forecast (FASTTRACK L2): one JSON object per
                                                               mining summary (`ft op=0 g=gm/gx`) with income
                                                               labels 1800/3600/7200 frames on and the income break
    python3 eval/botlog.py lanes LOG... [--kind K]...           lane text lines (FASTTRACK D3/Y/M/T1/J, `LANES`): one
                                                               JSON object per line with its fam, act and fields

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
import math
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
# The bot's legacy free-text production line (every 900 frames): its frame and the buildings sold so far.
SC_PROD2 = re.compile(r'^SC prod2 f=(\d+) .*\bsold=(\d+)\b')
COMPUTER_N = re.compile(r'^Computer(\d+)$')

RANGES = {'n': (0, 65535), 'u': (0, 2 ** 32 - 1), 'i': (-2 ** 31, 2 ** 31 - 1), 'pm': (0, 1000), 'b': (0, 1),
          'hex': (0, 2 ** 32 - 1)}
PROB_ONE = 100000  # probability 1 in a `probs` list (M2 S0 `xp p=`)
# M2 S0: the decision context groups (`ft op=0 g=xa..xd`, 32 raw values) and the econ model's outputs on it.
CTX_GROUPS = ('xa', 'xb', 'xc', 'xd')
ECON_OUT_GROUP = 'xe'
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
        # The engagement predictor's feature groups (the first `pred_groups`; the later ones are think-level).
        self.pred_groups = list(self.groups)[:self.consts.get('pred_groups', len(self.groups))]

    @staticmethod
    def _field(text):
        name, ty = text.split(':', 1)
        opt = ty.endswith('?')
        ty = ty.rstrip('?')
        ty, _, vocab = ty.partition('/')
        return name, ty, vocab or None, opt

    def max_width(self, ty, vocab):
        return {'n': 5, 'u': 10, 'i': 11, 'pm': 4, 'b': 1, 'pt': 11, 'hex': 8,
                'list': self.list_max * 12 - 1, 'probs': self.list_max * 7 - 1}.get(ty) or max(len(w) for w in self.vocabs[vocab])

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
    if ty == 'probs':
        vals = _value(text, 'list', None, schema)
        return vals if vals is not None and all(0 <= v <= PROB_ONE for v in vals) else None
    raise ValueError(f'unknown type {ty}')


def _list_len_ok(tag, f, schema):
    if 'g' in f and 'v' in f and f['g'] is not None and f['v'] is not None:
        return len(schema.groups.get(f['g'], ())) == len(f['v'])
    return True


def parse_body(body, schema=SCHEMA):
    """The Rec of a line body (without the engine's prefix); LineError if it is not canonical SC1."""
    if len(body.encode('utf-8', 'surrogatepass')) > schema.max_line:  # bytes, as the Rust parser counts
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
        elif ty in ('list', 'probs'):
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


# ------------------------------------------------------------------------------------- lane text lines

# The FASTTRACK lanes after D1/L2 log their decisions and state as text lines (`SC <lane> ...`), not SC1 records.
# `LANES` is their vocabulary: each kind's line prefix, the SC1 `fam` word it belongs to (schema vocabulary; M's
# march is `waypoint`, T1's air strike `air`), its `act` (what the line is: a candidate, an event, a status) and
# its leading fields in order as (key in the line, type, name in the row). Types: `i` integer, `pt` a cell `x,y`,
# `s` text without spaces (may be empty). A line of a known kind must carry these fields in this order; fields
# after them (a lane adding one) are kept with a guessed type. Lines of other kinds stay plain text.
_F = ('f', 'i', 'f')
_SEAT = ('seat', 'i', 'seat')


def _ints(*names):
    return tuple((n, 'i', n) for n in names)


def _pts(*names):
    return tuple((n, 'pt', n) for n in names)


LANES = OrderedDict([
    # D3 (ft/d3-anticipate): incoming ground attacks, the fronts. Candidate: one per incoming track, `sel` its
    # front (-1 none, 0 home guard, 1 second front).
    ('d3_cand', ('SC d3 cand ', 'front', 'cand',
                 (_F, _SEAT) + _ints('trk', 'own', 'val', 'fd', 'rate', 'eta', 'army_eta', 'arr', 'sel')
                 + _pts('entr', 'stand', 'fb'))),
    ('d3_in', ('SC d3 in ', 'front', 'in',
               (_F, _SEAT) + _ints('trk', 'own', 'val', 'fd', 'rate', 'eta') + _pts('at', 'entr', 'def', 'stand', 'key'))),
    ('d3_post', ('SC d3 post ', 'front', 'post',
                 (_F, _SEAT) + _ints('front', 'trk', 'score', 'fallback', 'army_eta', 'en_eta')
                 + _pts('stand', 'entr', 'def', 'from'))),
    ('d3_ready', ('SC d3 ready ', 'front', 'ready',
                  (_F, _SEAT) + _ints('front', 'trk', 'took', 'fallback', 'army_eta', 'en_eta', 'en_left', 'val')
                  + _pts('stand'))),
    ('d3_arrive', ('SC d3 arrive ', 'front', 'arrive', (_F, _SEAT) + _ints('trk', 'val', 'since_in') + _pts('at'))),
    ('d3_repel', ('SC d3 repel ', 'front', 'repel', (_F, _SEAT) + _ints('trk', 'peak', 'now', 'rate') + _pts('at'))),
    ('d3_out', ('SC d3 out ', 'front', 'out', (_F, _SEAT) + _ints('trk', 'why', 'val', 'rate', 'fd') + _pts('at'))),
    ('d3_gone', ('SC d3 gone ', 'front', 'gone', (_F, _SEAT) + _ints('trk', 'arrived', 'peak', 'last'))),
    ('d3_clear', ('SC d3 clear ', 'front', 'clear', (_F, _SEAT) + _ints('front', 'trk') + _pts('stand'))),
    ('d3_status', ('SC d3 f=', 'front', 'status',
                   (_F, _SEAT) + _ints('field', 'builds', 'trk', 'inc', 'ins', 'outs', 'arr', 'ready', 'late', 'fallb',
                                       'rer', 'split', 'repel') + _pts('f0', 'f1'))),
    # Y (ft/y-aa): the mobile anti-air's status lines and the AA towers' aim.
    ('aa_status', ('SC aa f=', 'aa', 'status',
                   (_F, _SEAT) + _ints('ready', 'kirov_mem', 'air_hp', 'need', 'have', 'fixed', 'fixed_n', 'raids',
                                       'bombs', 'home', 'escort', 'icpt', 'ship', 'escort_want', 'claimed',
                                       'released', 'asked', 'attacks', 'sidesteps', 'ship_rate', 'ship_counted'))),
    ('aa_tower', ('SC aa tower ', 'aa', 'tower', (_F,) + _pts('cell', 'dir') + _ints('cos_pct', 'out'))),
    ('aa_status2', ('SC aa2 f=', 'aa', 'status2',
                    (_F, _SEAT) + _ints('icpt_go', 'icpt_contacts', 'icpt_done', 'icpt_aborts', 'stay_danger',
                                        'stay_late', 'stay_weak', 'held_fire', 'leaps') + _pts('mid')
                    + _ints('err_n', 'err_curved', 'err_straight') + _pts('dir'))),
    # M (ft/m-march): the march's status line; `why` the progress watchdog's reasons `k:n,`.
    ('march_status', ('SC march f=', 'waypoint', 'status',
                      (_F, _SEAT) + _ints('paths', 'loops', 'wps', 'issue_rf', 'commits', 'rf_wp', 'rf_conn',
                                          'rf_commit', 'arrived', 'stagger', 'cleared', 'expired', 'stalls',
                                          'recovered', 'stragglers', 'waves', 'absorbed', 'routes', 'leashed',
                                          'max_ahead') + (('why', 's', 'why'),))),
    # T1 (ft/t1-air): the air field's threats (feature airtrace) and a lost jet (`air loss2`: what the field knew
    # of its killer; no frame field, the line's tick is the frame).
    ('air_threat', ('SC air threat ', 'air', 'threat',
                    (_F,) + _ints('built', 'h', 'x', 'y', 'r') + (('f', 'i', 'rate'),) + _ints('unit'))),
    ('air_loss', ('SC air loss ', 'air', 'loss',
                  (_F, _SEAT) + _ints('jet', 'killer') + (('kty', 's', 'kty'),) + _pts('kat'))),
    ('air_loss2', ('SC air loss2 ', 'air', 'loss2',
                   _ints('jet', 'en_now', 'bld_now', 'in_snap', 'snap_f', 'snap_n', 'built_at', 'in_map', 'map_reach',
                         'map_rate', 'anti_air', 'armed', 'hits', 'reach', 'rate', 'en_len', 'en_bld_len'))),
    # J (ft/j-place on ft/main): the expansion site search, one line a check (fields by danger, the best field,
    # whether it pays and has a deploy site).
    ('site_cand', ('SC expand f=', 'site', 'cand',
                   (_F, _SEAT) + _ints('why', 'top', 'small', 'danger', 'most_field', 'least_danger', 'best_field',
                                       'pays', 'site', 'money', 'lost', 'sites', 'nosite'))),
])
LANE_INT = re.compile(r'-?[0-9]+\Z')
LANE_PT = re.compile(r'(-?[0-9]+),(-?[0-9]+)\Z')


class LaneError(ValueError):
    """Why a line of a known lane kind does not read: `code` (`field` a missing or misnamed field, `value` a value
    of the wrong type, `text` a word that is not key=value), `at` the field index."""

    def __init__(self, code, at=None):
        super().__init__(code if at is None else f'{code}({at})')
        self.code = code
        self.at = at


def lane_kind(body):
    """The `LANES` kind of a line body, or None. The longest matching prefix wins (`SC air loss2` over `SC air
    loss`)."""
    best = None
    for kind, (prefix, *_rest) in LANES.items():
        if body.startswith(prefix) and (best is None or len(prefix) > len(LANES[best][0])):
            best = kind
    return best


def _lane_value(text, ty):
    if ty == 'i':
        return int(text) if LANE_INT.match(text) else None
    if ty == 'pt':
        m = LANE_PT.match(text)
        return (int(m.group(1)), int(m.group(2))) if m else None
    return text


def parse_lane(body, kind=None):
    """(kind, fields OrderedDict) of a lane line body; LaneError if a known kind's line does not read, None if the
    line is no known kind."""
    kind = kind or lane_kind(body)
    if kind is None:
        return None
    prefix, _fam, _act, spec = LANES[kind]
    # The prefix's own `f=` (status lines) belongs to the fields.
    rest = body[len(prefix) - 2:] if prefix.endswith('f=') else body[len(prefix):]
    words = rest.split(' ')
    f = OrderedDict()
    for i, (key, ty, name) in enumerate(spec):
        if i >= len(words) or not words[i].startswith(key + '='):
            raise LaneError('field', i)
        v = _lane_value(words[i][len(key) + 1:], ty)
        if v is None:
            raise LaneError('value', i)
        f[name] = v
    for i, w in enumerate(words[len(spec):], len(spec)):
        key, eq, text = w.partition('=')
        if not eq or not key:
            raise LaneError('text', i)
        for ty in ('i', 'pt', 's'):
            v = _lane_value(text, ty)
            if v is not None:
                break
        f[key if key not in f else f'{key}_{i}'] = v
    return kind, f


def lanes(run, kinds=None):
    """Every lane line of `run` (`read_run`) in log order: {file, seat, tick, kind, fam, act, f}."""
    out = []
    for seat in run['seats'].values():
        for tick, kind, f in seat.lanes:
            if kinds and kind not in kinds:
                continue
            _prefix, fam, act, _spec = LANES[kind]
            out.append(OrderedDict([('file', run['path']), ('seat', seat.key), ('tick', tick), ('kind', kind),
                                    ('fam', fam), ('act', act), ('f', f)]))
    return out


# ----------------------------------------------------------------------------------------------- one run

class SeatLog:
    """The SC1 records of one bot seat in one run, with what went wrong reading them."""

    def __init__(self, key, file, launch_seat):
        self.key, self.file, self.launch_seat = key, file, launch_seat
        self.recs = []       # Rec, in log order
        self.ticks = []      # module_log tick of each Rec
        self.text = 0        # other lines of this bot (banter, legacy `SC ...` lines)
        self.bad = []        # (tick, body, LineError)
        self.lanes = []      # (tick, kind, fields) of the text lines of a `LANES` kind
        self.lane_bad = []   # (tick, body, LaneError)
        self.life = []
        self.submits = {}
        self.sold = []       # (frame, buildings sold so far) of the legacy `SC prod2 f= ... sold=` lines
        self.q_jumps = []    # (tick of the line before, tick of this line, lines missing in between)
        self.nolog = True    # no line at all from this seat
        self._q = None
        self._tick = 0

    def add(self, tick, body, schema):
        self.nolog = False
        if not is_sc1(body, schema):
            self.text += 1
            if body.startswith(('SC life ', 'SC submit ', 'SC life_error ')):
                try:
                    _, tag, *kv = body.split()
                    if tag == 'life':
                        tag, *kv = kv
                    fields = dict(item.split('=') for item in kv)
                    required = {
                        'birth': 'f h owner ty factory', 'submit': 'th f owner ty k ok',
                        'board': 'f h', 'killed': 'f h', 'gone': 'f h', 'transfer': 'f h', 'offmap': 'f h',
                    }[tag].split()
                    if list(fields) != required or len(kv) != len(required):
                        raise ValueError
                    fields = {k: int(v) for k, v in fields.items()}
                    if tag == 'submit':
                        if fields['ok'] not in (0, 1):
                            raise ValueError
                        self.submits.setdefault(fields['th'], []).append((tick, fields))
                    else:
                        self.life.append((tag, fields))
                except (KeyError, ValueError):
                    self.bad.append((tick, body, 'invalid lifecycle record'))
                return
            kind = lane_kind(body)
            if kind is not None:
                try:
                    self.lanes.append((tick,) + parse_lane(body, kind))
                except LaneError as e:
                    self.lane_bad.append((tick, body, e))
            m = SC_PROD2.match(body)
            if m:
                self.sold.append((int(m.group(1)), int(m.group(2))))
            return
        try:
            rec = parse_body(body, schema)
        except LineError as e:
            self.bad.append((tick, body, e))
            return
        expect = 0 if self._q is None else (self._q + 1) % 65536
        if rec.q != expect:
            self.q_jumps.append((self._tick, tick, (rec.q - expect) % 65536))
        self._q = rec.q
        self._tick = tick
        self.recs.append(rec)
        self.ticks.append(tick)


def read_run(path, schema=SCHEMA):
    """One sim-bench output: {'path', 'end' (pair.parse_log), 'seats' {key: SeatLog}, 'full' [ticks],
    'modules' (non-bot module lines), 'bot_ops' {seat: dict}, 'last_tick'}. A seat's key is its --bot seat
    number (int) when the end lines map its launch seat, else 'L<launch seat>'. Every seat with a `bot` end
    line has a SeatLog, with or without lines (`nolog`)."""
    end = pair.parse_log(path)
    by_launch = {}
    run = {'path': path, 'end': end, 'seats': OrderedDict(), 'full': [], 'modules': 0, 'bot_ops': {},
           'last_tick': end['ticks']}
    for seat, d in sorted(end['bots'].items(), key=lambda kv_: int(kv_[0])):
        launch = int(d['launch_seat']) if str(d.get('launch_seat', '')).isdigit() else None
        if launch is not None:
            by_launch[launch] = int(seat)
        run['seats'][int(seat)] = SeatLog(int(seat), d.get('file', '-'), launch)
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


def lifetimes(run, start=0, stop=None):
    """Own production intervals intersecting [start, stop). Exit frames are
    observations except for Killed. A transfer ends the original owner's credit.
    Match only unambiguous same-type submissions since the preceding birth.
    A submission acknowledges the SDK call, not production completion."""
    if stop is not None and stop <= start:
        return
    for key, seat in run['seats'].items():
        end, stopped = log_end(run, key)
        active, previous = {}, {}
        orders = {}
        for batch in seat.submits.values():
            for _, order in batch:
                if order['ok']:
                    orders.setdefault((order['owner'], order['ty']), []).append(order)

        def events():
            yield from seat.life
            for h in list(active):
                yield 'stopped' if stopped else 'end', dict(f=end, h=h)

        for tag, event in events():
            h, t = event['h'], event['f']
            if tag == 'birth':
                if h in active:
                    continue
                ty = (event['owner'], event['ty'])
                choices = [o for o in orders.get(ty, ()) if previous.get(ty, -1) < o['f'] < t]
                previous[ty] = t
                active[h] = dict(event, seat=key, th=choices[0]['th'] if len(choices) == 1 else None)
            elif h in active:
                row = active.pop(h)
                if t >= start and (stop is None or row['f'] < stop):
                    yield dict(row, until=t, reason=tag, combat_loss=tag == 'killed')


def engagements(seat, schema=SCHEMA):
    """The seat's engagements after the parser's de-duplication (docs/log-format.md §5): a list of dicts
    {eng, op, who, open (Rec), close (Rec, None while open), dups}, the number of `eo` lines merged as duplicates,
    and the number of `ec` lines without an open `eo` of the same operation.

    The writer's definition rules: an engagement that ended `retr`, `wiped`, `clear` or `opend` is over, and a
    later contact is a new engagement. The parser merges an `eo` into an earlier engagement with the same
    (op, who) only when (a) that engagement is still open (overlapping windows: the writer opened twice), or
    (b) it ended `end=gap` and the new `eo` comes at most `cgap` frames (the `hi` line's, else the schema's)
    after its last contact (the writer closed too early). The merged close sums disjoint parts, uses maxima for
    overlapping counters (their exact intersection is unknown), takes the last part's `end`, and runs `dur` from the first open to
    the last contact."""
    cgap = _cgap(seat, schema)
    out, by_id, by_key = [], {}, {}
    dups = orphans = 0
    for rec in seat.recs:
        if rec.tag == 'eo':
            key = (rec['op'], rec['who'])
            if rec['eng'] in by_id and by_id[rec['eng']][0] is by_key.get(key):
                by_key[key]['dups'] += 1
                dups += 1
                continue
            prev = by_key.get(key)
            if prev is not None and (prev['pending'] > 0 or (
                    prev['parts'] and prev['parts'][-1]['end'] == 'gap' and rec.t - prev['last'] <= cgap)):
                prev['dups'] += 1
                prev['pending'] += 1
                dups += 1
                by_id[rec['eng']] = (prev, rec.t)
                continue
            e = {'eng': rec['eng'], 'op': rec['op'], 'who': rec['who'], 'open': rec, 'close': None, 'dups': 0,
                 'parts': [], 'segments': [], 'pending': 1, 'last': rec.t}
            out.append(e)
            by_id[rec['eng']] = (e, rec.t)
            by_key[key] = e
        elif rec.tag == 'ec':
            entry = by_id.get(rec['eng'])
            if entry is None or entry[0]['op'] != rec['op']:
                orphans += 1
                continue
            del by_id[rec['eng']]
            e, seg_t = entry
            e['parts'].append(rec)
            e['segments'].append((seg_t, rec))
            e['pending'] -= 1
            e['last'] = max(e['last'], seg_t + rec['dur'])
    for e in out:
        if e['pending'] > 0 or not e['parts']:
            continue
        last = e['parts'][-1]
        f = OrderedDict([('eng', e['eng']), ('op', e['op']), ('end', last['end']),
                         ('dur', e['last'] - e['open'].t)])
        groups = []
        right = -1
        for t, part in sorted(e['segments'], key=lambda pair: pair[0]):
            if t > right:
                groups.append([])
            groups[-1].append(part)
            right = max(right, t + part['dur'])
        e['ambiguous'] = any(len(group) > 1 for group in groups)
        for k in ('ctc', 'lo', 'ko', 'lc', 'kc', 'join', 'jval'):
            f[k] = sum(max(p[k] for p in group) for group in groups)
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


def log_end(run, key):
    """(last frame the seat's log covers, whether the bot stopped before the run's end): min(stop_tick,
    last tick) for a bot whose end line says stopped=yes."""
    end = run['last_tick']
    bot = run['end']['bots'].get(str(key), {})
    if bot.get('stopped') in pair.YES and str(bot.get('stop_tick', '')).isdigit():
        stop = int(bot['stop_tick'])
        if stop < end:
            return stop, True
    return end, False


def summarize(run, schema=SCHEMA):
    """One dict per bot seat (T9 counts and log health). `flags`: nolog (a bot seat without any line),
    no_end_line (lines of a launch seat no `bot` end line names), eng_mismatch (the engagements of the closed
    operations differ from the sum of their `oc eng=`)."""
    rows = []
    for key, seat in run['seats'].items():
        bot = run['end']['bots'].get(str(key), {})
        engs, dups, orphans = engagements(seat, schema)
        ops = operations(seat)
        closed = {op for op, o in ops.items() if o['close'] is not None}
        eng_oc = sum(ops[op]['close']['eng'] for op in closed)
        eng_closed = sum(1 for e in engs if e['op'] in closed)
        res = Counter(ops[op]['close']['res'] for op in closed)
        tags = Counter(r.tag for r in seat.recs)
        ops_d = run['bot_ops'].get(key, {})
        flags = []
        if seat.nolog:
            flags.append('nolog')
        if not bot:
            flags.append('no_end_line')
        per_op = Counter(e['op'] for e in engs)
        if any(per_op[op] != ops[op]['close']['eng'] for op in closed):
            flags.append('eng_mismatch')
        row = OrderedDict([
            ('file', os.path.basename(run['path'])), ('seat', key), ('bot', seat.file),
            ('launch_seat', seat.launch_seat), ('stopped', bot.get('stopped', '-')),
            ('stop_tick', bot.get('stop_tick', '-')), ('last_tick', run['last_tick']),
            ('sc1', len(seat.recs)), ('text', seat.text), ('bad', len(seat.bad)),
            ('ops', len(ops)), ('ops_open', len(ops) - len(closed)),
            ('eng', len(engs)), ('eng_closed', eng_closed), ('eng_oc', eng_oc), ('eng_dup', dups),
            ('eng_open', sum(1 for e in engs if e['close'] is None)), ('eng_orphan_close', orphans),
            ('noc', res['noc']), ('rway', res['rway']),
        ])
        for r in RESULTS:
            if r not in ('noc', 'rway'):
                row['res_' + r] = res[r]
        row['gap_lines'] = sum(r['lost'] for r in seat.recs if r.tag == 'gap')
        row['q_lost'] = sum(n for _, _, n in seat.q_jumps)
        row['log_full'] = len(run['full'])
        row['err'] = tags['err']
        row['bud'] = tags['bud']
        row['pr'] = tags['pr']
        row['tk'] = tags['tk']
        row['cd'] = tags['cd']
        row['ops_p99'] = ops_d.get('p99', bot.get('ops_p99', '-'))
        row['ops_max'] = ops_d.get('max', bot.get('ops_max', '-'))
        row['flags'] = ','.join(flags) or '-'
        rows.append(row)
    return rows


def _losses(seat, lo_t, hi_t, run):
    """Whether the seat's log may miss lines in [lo_t, hi_t]: a `gap` record, a q jump (lines lost between the
    two lines around it) or a full-log marker overlapping it. Lines lost after the seat's last line leave no
    trace."""
    if any(before <= hi_t and after >= lo_t for before, after, _ in seat.q_jumps):
        return True
    if any(r.tag == 'gap' and r['to'] >= lo_t and r['from'] <= hi_t for r in seat.recs):
        return True
    return any(lo_t <= t <= hi_t for t in run['full'])


def labels(run, horizon=None, schema=SCHEMA):
    """Engagement-predictor labels (docs/log-format.md §6): one dict per `pr` record.

    Window [t, t + horizon]. Every engagement of the same operation whose contact interval [open, last contact]
    (an open one: to the end of the seat's log) overlaps the window counts, also one already open at t
    (flag `open_at_t`). Its losses, kills and contact frames count in proportion to the overlap
    (floor(x * overlap / length); a zero-length interval counts whole); `dur` is the summed overlap. Loss ratios
    are permille of eo val + ec jval (own) and eo ev (enemy), clamped to 1000 (`clamped`)."""
    horizon = schema.consts['label_horizon'] if horizon is None else horizon
    out = []
    for key, seat in run['seats'].items():
        engs, _, _ = engagements(seat, schema)
        ops = operations(seat)
        obs_end, stopped = log_end(run, key)
        feats = {}
        for r in seat.recs:
            if r.tag == 'ft':
                feats.setdefault((r['op'], r['th'], r.t), OrderedDict())[r['g']] = list(r['v'])
        for r in seat.recs:
            if r.tag != 'pr':
                continue
            t, op = r.t, r['op']
            end_t = t + horizon
            close = ops.get(op, {}).get('close')
            need = min(end_t, close.t) if close is not None and close.t >= t else end_t
            mine = []
            for e in engs:
                if e['op'] != op:
                    continue
                a = e['open'].t
                b = a + e['close']['dur'] if e['close'] is not None else max(a, obs_end)
                if a <= end_t and b >= t:
                    mine.append((e, a, b))
            why = []
            if need > obs_end:
                why.append('bot stopped' if stopped else 'run ended')
            if any(e['close'] is None for e, _, _ in mine):
                why.append('engagement open')
            if any(e.get('ambiguous') for e, _, _ in mine):
                why.append('overlapping contact counters')
            if _losses(seat, t, min(need, obs_end), run):
                why.append('log gap')
            f = feats.get((op, r['th'], t), {})
            lab = OrderedDict([('contact', 1 if mine else 0), ('n_eng', len(mine)),
                               ('open_at_t', any(a < t for _, a, _ in mine))])
            if mine:
                val = ev = lo = ko = ctc = dur = 0
                for e, a, b in mine:
                    val += e['open']['val'] + (e['close']['jval'] if e['close'] is not None else 0)
                    ev += e['open']['ev']
                    if e['close'] is None:
                        continue
                    ov = max(0, min(b, end_t) - max(a, t))
                    part = (lambda x: x) if b == a else (lambda x, ov=ov, n=b - a: x * ov // n)
                    lo += part(e['close']['lo'])
                    ko += part(e['close']['ko'])
                    ctc += part(e['close']['ctc'])
                    dur += ov
                lab['lo'] = 1000 * lo // val if val else None
                lab['ko'] = 1000 * ko // ev if ev else None
                lab['clamped'] = any(x is not None and x > 1000 for x in (lab['lo'], lab['ko']))
                for k in ('lo', 'ko'):
                    if lab[k] is not None:
                        lab[k] = min(lab[k], 1000)
                lab['dur'] = dur
                lab['ctc'] = ctc
            out.append(OrderedDict([
                ('file', os.path.basename(run['path'])), ('seat', key), ('op', op), ('th', r['th']), ('t', t),
                ('src', r['src']),
                ('pred', OrderedDict((k, r[k]) for k in ('pc', 'lo', 'ko', 'dur', 'blo', 'bko'))),
                ('feat', f), ('feat_complete', set(schema.pred_groups) <= set(f)),
                ('label', lab), ('censored', bool(why)), ('why_censored', why),
            ]))
    return out


def decisions(run, schema=SCHEMA):
    """The decision log (FASTTRACK D1), one dict per `tk` record of each seat: `th`, `t`, the tk fields, `cands`
    (each `cd` with the same th, in log order, merged with the `cx` of the same (th, k); `cx` None when it was
    lost; it may come some frames after its `cd`), `feat` (the seat's latest think-level summary, `ft op=0`:
    the one with this th, written with the think or a few frames after it, else the latest before; the writer need
    not write one every think; `feat_t` the frame it was written, None before the first), `ops` (operations whose
    `oo th=` is this th: the oo and oc fields, `oc` None while open) and `pr` (the `pr` lines with this th). A
    think id is unique per seat within a run; a `tk` that comes again with the same th (id wrap) starts a new
    decision.

    M2 S0: `xp` (the fields of the decision's `xp` line after its `tk`, without th; None when there is none; the
    first one counts) and `ctx` (the seat's context snapshot that `xp.ctx` names: {'xa': [...], .., 'xd': [...]},
    the `ft op=0 th=<xp.ctx>` lines of those groups, the snapshot current at the `xp` line or, when it comes later,
    the last one with that th; None without `xp` or when a group is missing)."""
    out = []
    for key, seat in run['seats'].items():
        ops = operations(seat)
        cur = {}
        rows = []
        snaps = {}       # context th -> {group: values}, the latest snapshot with that th
        pending = []     # (decision, snapshot dict at its xp line or None)
        # The latest think-level line of each group (FASTTRACK L2: groups come at different times; the
        # production context `pe pb pc pu pn px` comes before the production decisions it is for).
        last, last_t = OrderedDict(), None
        submitted = {th: list(reversed(batch)) for th, batch in seat.submits.items()}
        for index, r in enumerate(seat.recs):
            if r.tag == 'ft' and r['op'] == 0 and r['th'] is not None and r['g'] in CTX_GROUPS + (ECON_OUT_GROUP,):
                snap = snaps.get(r['th'])
                if snap is None or (r['g'] in snap and r['g'] != ECON_OUT_GROUP):
                    # A new snapshot (the first, or the th came round again).
                    snap = snaps[r['th']] = OrderedDict()
                snap[r['g']] = list(r['v'])
            if r.tag == 'ft' and r['op'] == 0:
                last[r['g']] = list(r['v'])
                last_t = r.t
                if r['th'] in cur:
                    # The summary of that think (written with it or a few frames after it).
                    cur[r['th']]['feat'][r['g']] = list(r['v'])
                    cur[r['th']]['feat_t'] = r.t
                continue
            th = r.f.get('th') if r.tag != 'tk' else r['th']
            if r.tag == 'tk':
                d = OrderedDict([('file', os.path.basename(run['path'])), ('seat', key), ('th', r['th']),
                                 ('t', r.t)])
                d.update((k, v) for k, v in r.f.items() if k != 'th')
                d['cands'], d['feat'], d['feat_t'], d['ops'], d['pr'] = [], OrderedDict(last), last_t, [], []
                d['xp'], d['ctx'] = None, None
                batch = submitted.get(r['th'])
                if batch and batch[-1][0] <= seat.ticks[index]:
                    d['submit'] = batch.pop()[1]
                cur[r['th']] = d
                rows.append(d)
            elif th is None or th not in cur:
                continue
            elif r.tag == 'cd':
                c = OrderedDict((k, v) for k, v in r.f.items() if k != 'th')
                c['cx'] = None
                cur[th]['cands'].append(c)
            elif r.tag == 'cx':
                for c in cur[th]['cands']:
                    if c['k'] == r['k'] and c['cx'] is None:
                        c['cx'] = OrderedDict((k, v) for k, v in r.f.items() if k not in ('th', 'k'))
                        break
            elif r.tag == 'oo':
                close = ops.get(r['op'], {}).get('close')
                cur[th]['ops'].append(OrderedDict([
                    ('op', r['op']), ('t', r.t), ('fam', r['fam']), ('tgt', r['tgt']), ('n', r['n']),
                    ('val', r['val']), ('eta', r['eta']),
                    ('oc', None if close is None else OrderedDict([('t', close.t)] + list(close.f.items())))]))
            elif r.tag == 'pr':
                cur[th]['pr'].append(OrderedDict([('t', r.t)] + list(r.f.items())))
            elif r.tag == 'xp' and cur[th]['xp'] is None:
                cur[th]['xp'] = OrderedDict([('t', r.t)] + [(k, v) for k, v in r.f.items() if k != 'th'])
                pending.append((cur[th], snaps.get(r['ctx'])))
        for d, snap in pending:
            ctx = _ctx_groups(snap) or _ctx_groups(snaps.get(d['xp']['ctx']))
            d['ctx'] = ctx
        for d in rows:
            d['kind'] = decision_kind(d)
            if seat.submits and d['kind'] == 'prod' and d['pick'] and 'submit' not in d:
                d['submit'] = None
        out.extend(rows)
    return out


def _ctx_groups(snap):
    """xa..xd of a snapshot in order, None unless all four are there."""
    if not snap or any(g not in snap for g in CTX_GROUPS):
        return None
    return OrderedDict((g, snap[g]) for g in CTX_GROUPS)


def contexts(run, schema=SCHEMA):
    """The context snapshots of each seat (M2 S0; the econ model's inputs): one dict per complete
    `ft op=0 th=<snapshot> g=xa..xd` set, in log order: file, seat, th, t (the frame of its `xa` line, else its
    first line), `raw` (the 32 values, xa..xd in order) and `xe` (the econ model's outputs on it, the `xe` line of
    the same th, None when not written). A th that comes again (the writer starts a new snapshot when a group
    repeats) is a new snapshot."""
    out = []
    for key, seat in run['seats'].items():
        snaps, cur = [], {}
        for r in seat.recs:
            if r.tag != 'ft' or r['op'] != 0 or r['th'] is None:
                continue
            g = r['g']
            if g not in CTX_GROUPS and g != ECON_OUT_GROUP:
                continue
            s = cur.get(r['th'])
            if s is None or (g in s['g'] and g != ECON_OUT_GROUP):
                s = cur[r['th']] = {'th': r['th'], 't': r.t, 'g': OrderedDict()}
                snaps.append(s)
            if g == 'xa':
                s['t'] = r.t
            s['g'][g] = list(r['v'])
        for s in snaps:
            ctx = _ctx_groups(s['g'])
            if ctx is None:
                continue
            out.append(OrderedDict([
                ('file', os.path.basename(run['path'])), ('seat', key), ('th', s['th']), ('t', s['t']),
                ('raw', [x for g in CTX_GROUPS for x in ctx[g]]), ('xe', s['g'].get(ECON_OUT_GROUP))]))
    return out


def propensity_errors(rec):
    why = []
    if not 1 <= rec['k'] <= rec['n']:
        why.append('k outside 1..n')
    if len(rec['p']) != min(rec['n'], SCHEMA.list_max):
        why.append('p length is not min(n, 8)')
    if rec['lp'] > 0:
        why.append('lp > 0')
    if not why:
        p = rec['p']
        # Each listed probability is floored. lp is rounded to milli-nats.
        if sum(p) > 100000 or (len(p) == rec['n'] and sum(p) <= 100000 - len(p)):
            why.append('probability mass')
        if rec['k'] <= len(p):
            q = p[rec['k'] - 1]
            v = math.exp(rec['lp'] / 1000) * 100000
            if not q * 0.99948 <= v <= (q + 1) * 1.00052:
                why.append('lp differs from p')
    return why


def choice_problem(d):
    """Check the listing rank, not tk.pick (buy/save for production)."""
    x, cs = d['xp'], d['cands']
    if not x:
        return 'missing xp' if d['kind'] == 'prod' else None
    if propensity_errors(x):
        return 'invalid propensity'
    if [c['k'] for c in cs] != list(range(1, d['cand'] + 1)) or x['n'] > len(cs):
        return 'incomplete candidates'
    if any(c['cx'] is None for c in cs):
        return 'missing cx'
    if [c['k'] for c in cs if c['sel']] != [x['k']]:
        return 'selection differs from xp'
    chosen = cs[x['k'] - 1]
    if chosen['fam'] != x['fam'] or chosen['rej'] is not None:
        return 'selected family or rejection'
    if d['kind'] == 'prod':
        if any(not c['sel'] and c['rej'] is None for c in cs):
            return 'missing production rejection'
        if d['pick'] != int(chosen['cx']['act'] != 'save'):
            return 'buy/save mismatch'
        if 'submit' in d and d['submit'] is None:
            return 'missing order result'
        if d.get('submit') and (not d['pick'] or d['submit']['k'] != x['k']):
            return 'order differs from selection'
    elif d['pick'] != x['k']:
        return 'action rank mismatch'
    return None


def xp_problems(seat):
    """Inconsistent `xp` lines of a seat (M2 S0): (tick, body, why) for k outside 1..n, a `p` list whose length is
    not min(n, 8), or lp > 0."""
    out = []
    for rec, tick in zip(seat.recs, seat.ticks):
        if rec.tag != 'xp':
            continue
        why = propensity_errors(rec)
        if why:
            out.append((tick, format_rec(rec), ', '.join(why)))
    return out


def decision_kind(d):
    """'prod' (a production queue's choice, `cd fam=prod_*`), 'fight' (hold/retreat) or 'think' (operations)."""
    if any(str(c['fam']).startswith('prod_') for c in d['cands']):
        return 'prod'
    if any(c['cx'] is not None and c['cx']['act'] in ('hold', 'retr') for c in d['cands']):
        return 'fight'
    return 'think'


# Economy forecast (FASTTRACK L2): horizons of the income labels, the drop threshold (share of the running peak),
# the least running peak that counts (credits a minute) and the first frame a drop counts (the opening's income is
# still rising). ECON_INC_BUCKETS x ECON_INC_FRAMES is the bot's `gm inc` window (prod_log.rs MINED_BUCKETS,
# MINED_FRAMES: the current bucket and the seven before it).
ECON_HORIZONS = (1800, 3600, 7200)
ECON_DROP_PCT = 50
ECON_DROP_MIN_PEAK = 500
ECON_DROP_FROM = 2700
ECON_INC_BUCKETS = 8
ECON_INC_FRAMES = 450


def _inc_window(t):
    """(first frame, frames) of the bot's `gm inc` window at frame t (prod_log.rs mined_per_minute)."""
    b = t // ECON_INC_FRAMES
    lo = max(0, (b - ECON_INC_BUCKETS + 1) * ECON_INC_FRAMES)
    span = min((ECON_INC_BUCKETS - 1) * ECON_INC_FRAMES + t % ECON_INC_FRAMES + 1, max(t, 1))
    return lo, max(span, 1)


def seat_end(run, key):
    """How the seat's game ended, for the income-break risk set: (kind, frame). kind `stopped` (the bot was
    stopped), `elim` (its house was defeated: a competing event), `won` (the match was decided without it losing)
    or `cap` (the run hit its tick limit); all but `elim` are right censoring."""
    obs_end, stopped = log_end(run, key)
    if stopped:
        return 'stopped', obs_end
    end = run['end']
    house = end['bots'].get(str(key), {}).get('house')
    if house in end['defeat']:
        return 'elim', end['defeat'][house]
    if end['decided'] is not None:
        return 'won', end['decided']
    return 'cap', obs_end


def refunds(run, key):
    """The seat's sale refunds, to strip from `gm inc` (it sums every rise of the money, sales included):
    ('econ', [(tick, credits)]) from sim-bench's ECON `ev=sell` lines (vera20k local commit 51a81bc546: every
    `type_refund` payout of house Computer<N>: buildings, upgrades, units sold at a depot, undeploys, grinders) when
    the run has ECON lines; else ('sold', [(frame, buildings sold so far)]) from the bot's `SC prod2` lines (when
    its own sales happened, not what they paid; depot unit sales are not in it); else ('none', [])."""
    end = run['end']
    if end['econ']:
        m = COMPUTER_N.match(str(end['bots'].get(str(key), {}).get('house', '')))
        ev = end['econ'].get(m.group(1), []) if m else []
        return 'econ', [(int(d['tick']), int(d['refund'])) for d in ev
                        if d.get('ev') == 'sell' and str(d.get('tick', '')).isdigit()
                        and SINT.match(str(d.get('refund', '')))]
    seat = run['seats'].get(key)
    if seat is not None and seat.sold:
        return 'sold', list(seat.sold)
    return 'none', []


def econ(run, schema=SCHEMA):
    """Economy forecast rows (FASTTRACK L2), one per think-level mining summary (`ft op=0 g=gm`) of each seat:
    `gm` and `gx` (by element name; the gx right after its gm, same th, within 60 frames; None when lost; `gm inc`
    as the bot saw it), `refund_src` (`refunds`) and `label`:
    - `inc`: the income the labels use: gm `inc` less the sale refunds paid in its window (credits a minute,
      `refund`; source `econ`); None when sales of unknown value fall in the window (source `sold`); gm `inc` as is
      when the run says nothing about sales (source `none`).
    - `inc_<N>`: the label `inc` of the summary nearest `t + N` (within 450 frames) for N in ECON_HORIZONS (None
      past the seat's log or when that `inc` is None).
    - `peak`: the running peak of `inc` up to t; `dropped`: inc is under ECON_DROP_PCT % of it now (from
      ECON_DROP_FROM, peak at least ECON_DROP_MIN_PEAK). `drop_t`: the seat's first such frame (the income break).
    - First-drop risk set (M2 DECISION vote 7): `drop_risk` is t < drop_t (every row when no break). Rows at or
      after the break, recovered ones too, are out of it: `drop_in`, `drop_end`, `end_in`, `drop_cens` None. In it:
      `drop_end` `drop` (the break came: `drop_in` = drop_t - t), `elim` (the house was defeated first: a
      competing event) or `cens` (the game ended otherwise: tick cap, a win, the bot stopped); `end_in` the frames
      to that end (defeat frame for `elim`; the last summary for `cens`); `drop_cens` is `drop_end == 'cens'`.
    - `end`: the seat's `seat_end` kind."""
    gm_names, gx_names = schema.groups['gm'], schema.groups['gx']
    out = []
    for key, seat in run['seats'].items():
        rows = []
        for r in seat.recs:
            if r.tag != 'ft' or r['op'] != 0 or r['g'] not in ('gm', 'gx'):
                continue
            if r['g'] == 'gm':
                rows.append(OrderedDict([('file', os.path.basename(run['path'])), ('seat', key), ('t', r.t),
                                         ('th', r['th']), ('gm', OrderedDict(zip(gm_names, r['v']))), ('gx', None)]))
            elif rows and rows[-1]['gx'] is None and rows[-1]['th'] == r['th'] and r.t - rows[-1]['t'] <= 60:
                # Its gm's pair (the writer may put it a light frame later).
                rows[-1]['gx'] = OrderedDict(zip(gx_names, r['v']))
        if not rows:
            continue
        end = rows[-1]['t']
        end_kind, end_frame = seat_end(run, key)
        src, ev = refunds(run, key)
        ts = [d['t'] for d in rows]
        inc, refund = [], []
        for d in rows:
            raw = d['gm']['inc']
            lo, span = _inc_window(d['t'])
            if src == 'econ':
                cr = sum(c for tick, c in ev if lo <= tick <= d['t'])
                refund.append(cr * 900 // span)
                inc.append(max(0, raw - refund[-1]))
            elif src == 'sold':
                # A sale between two prod2 lines (counter up) whose interval meets the window: value unknown.
                hit = any(n1 > n0 and f1 >= lo and f0 < d['t'] for (f0, n0), (f1, n1) in zip(ev, ev[1:]))
                refund.append(None)
                inc.append(None if hit else raw)
            else:
                refund.append(None)
                inc.append(raw)
        peak, run_peak = [], 0
        for v in inc:
            run_peak = max(run_peak, v or 0)
            peak.append(run_peak)
        drop = [v is not None and t >= ECON_DROP_FROM and p >= ECON_DROP_MIN_PEAK and v * 100 < p * ECON_DROP_PCT
                for t, v, p in zip(ts, inc, peak)]
        first = next((t for t, x in zip(ts, drop) if x), None)
        for i, d in enumerate(rows):
            lab = OrderedDict()
            lab['inc'] = inc[i]
            lab['refund'] = refund[i]
            for n in ECON_HORIZONS:
                want = d['t'] + n
                j = min(range(len(ts)), key=lambda j: abs(ts[j] - want))
                lab[f'inc_{n}'] = inc[j] if want <= end + 450 and abs(ts[j] - want) <= 450 else None
            lab['peak'] = peak[i]
            lab['dropped'] = drop[i]
            risk = first is None or d['t'] < first
            lab['drop_risk'] = risk
            if not risk:
                lab['drop_in'] = lab['drop_end'] = lab['end_in'] = lab['drop_cens'] = None
            elif first is not None:
                lab['drop_in'], lab['drop_end'], lab['end_in'] = first - d['t'], 'drop', first - d['t']
            elif end_kind == 'elim':
                lab['drop_in'], lab['drop_end'], lab['end_in'] = None, 'elim', max(end_frame, end) - d['t']
            else:
                lab['drop_in'], lab['drop_end'], lab['end_in'] = None, 'cens', end - d['t']
            if risk:
                lab['drop_cens'] = lab['drop_end'] == 'cens'
            lab['drop_t'] = first
            lab['end'] = end_kind
            d['refund_src'] = src
            d['label'] = lab
        out.extend(rows)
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
    dc = sub.add_parser('decisions', help='decision log: thinks with candidates, features, results (JSON lines)')
    dc.add_argument('logs', nargs='+')
    sub.add_parser('lifetimes', help='own Birth to exit intervals').add_argument('logs', nargs='+')
    ec = sub.add_parser('econ', help='economy forecast: mining summaries with income labels (JSON lines)')
    ec.add_argument('logs', nargs='+')
    ln = sub.add_parser('lanes', help='lane text lines (D3/Y/M/T1/J) with fam, act and fields (JSON lines)')
    ln.add_argument('logs', nargs='+')
    ln.add_argument('--kind', action='append', choices=list(LANES))
    args = ap.parse_args(argv)

    if args.cmd == 'check':
        bad = mism = lane_bad = lane_n = 0
        for path in args.logs:
            run = read_run(path)
            for seat in run['seats'].values():
                for tick, body, err in seat.bad:
                    print(f'{path}: tick={tick} seat={seat.key}: {err}: {body}')
                    bad += 1
                for tick, body, err in seat.lane_bad:
                    print(f'{path}: tick={tick} seat={seat.key}: lane {lane_kind(body)} {err}: {body}')
                    lane_bad += 1
                lane_n += len(seat.lanes)
                for before, tick, n in seat.q_jumps:
                    print(f'{path}: ticks {before}..{tick} seat={seat.key}: {n} line(s) lost (q jump)')
                for tick, body, why in xp_problems(seat):
                    print(f'{path}: tick={tick} seat={seat.key}: xp: {why}: {body}')
                    bad += 1
            ds = decisions(run)
            if sum(len(batch) for seat in run['seats'].values() for batch in seat.submits.values()) != sum(
                    d.get('submit') is not None for d in ds):
                print(f'{path}: orphan order result')
                bad += 1
            for d in ds:
                problem = choice_problem(d)
                if problem and problem != 'invalid propensity':
                    print(f"{path}: seat={d['seat']} th={d['th']}: {problem}")
                    bad += 1
            for tick in run['full']:
                print(f'{path}: tick={tick}: module log full, older lines of this frame may be lost')
            for row in summarize(run):
                if 'eng_mismatch' in row['flags']:
                    print(f"{path}: seat={row['seat']}: {row['eng_closed']} engagements of closed operations "
                          f"(parser) vs sum of oc eng= {row['eng_oc']} (eng_mismatch)")
                    mism += 1
        print(f'check: {len(args.logs)} file(s), {bad} invalid SC1 line(s), {mism} engagement count mismatch(es), '
              f'{lane_n} lane line(s), {lane_bad} invalid lane line(s)')
        return 1 if bad or mism or lane_bad else 0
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
    if args.cmd == 'lanes':
        for path in args.logs:
            for row in lanes(read_run(path), args.kind):
                print(json.dumps(row, separators=(',', ':')))
        return 0
    if args.cmd in ('decisions', 'econ', 'lifetimes'):
        fn = {'decisions': decisions, 'econ': econ, 'lifetimes': lifetimes}[args.cmd]
        for path in args.logs:
            for d in fn(read_run(path)):
                print(json.dumps(d, separators=(',', ':')))
        return 0
    for path in args.logs:
        for lab in labels(read_run(path), args.horizon):
            print(json.dumps(lab, separators=(',', ':')))
    return 0


if __name__ == '__main__':
    sys.exit(main())
