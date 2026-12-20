"""Assertions and reward terms of the ZTNBV/MKY lane families (families_zt.py). post_scn.py merges
ASSERTS into its own registry and TERMS into its term kinds (append-only hooks at the end of its tables).

Every assertion is `(run, seat, params, ctx) -> (status, value)` with status pass / fail / na, as post_scn.ASSERTS.
`run` is post_scn.Run; the extra per-run data (full track rows with mission/cargo/inside, decks.tsv, bot.log records,
the map's land types) is parsed lazily here and cached on the run object.
Thresholds are provisional judgement lines that expose problems, not targets for the bot.
"""
import csv, math, os, re
from collections import Counter, defaultdict

DEAD = {'death', 'gone', 'sold'}
SUICIDE = {'TERROR', 'DTRUCK'}
# The bin-zt engine marks deployed infantry as `<mission>:Deployed` in track.tsv.
DEPLOYED_MISSIONS = {'Unload', 'Open', 'Deploy', 'Sticky'}
NAVAL = {'DEST', 'AEGIS', 'CARRIER', 'DRED', 'HYD', 'SUB', 'DLPH', 'SQD', 'BSUB', 'LCRF', 'SAPC', 'YHVR'}
COST = {'DEST': 1000, 'AEGIS': 1200, 'CARRIER': 2000, 'DRED': 2000, 'HYD': 600, 'SUB': 1000, 'DLPH': 500, 'SQD': 1000,
        'BSUB': 2000, 'LCRF': 900, 'SAPC': 900, 'YHVR': 900, 'MTNK': 700, 'HTNK': 900, 'LTNK': 600, 'APOC': 1750,
        'FV': 600, 'HTK': 500, 'YTNK': 800, 'SREF': 1200, 'TNKD': 900, 'MGTK': 1000, 'V3': 800, 'E1': 200, 'E2': 100,
        'INIT': 200, 'GGI': 400, 'FLAKT': 300, 'BRUTE': 500, 'ENGINEER': 500, 'SENGINEER': 500, 'YENGINEER': 500,
        'HARV': 1400, 'CMIN': 1400, 'SMIN': 1500, 'AMCV': 3000, 'SMCV': 3000, 'PCV': 3000, 'JUMPJET': 600, 'DOG': 200,
        'ADOG': 200, 'SNIPE': 600, 'TANY': 1500, 'GHOST': 1000, 'DESO': 600, 'TERROR': 200, 'DTRUCK': 1500,
        'ORCA': 1200, 'BEAG': 1200, 'ZEP': 2000, 'SHAD': 1000, 'SCHP': 1100}


def dist(a, b):
    return math.hypot(a[0] - b[0], a[1] - b[1])


# ------------------------------------------------------------------------------------------------ per-run extras
class Ext:
    def __init__(self, run):
        self.run = run
        self.rows = defaultdict(list)        # id -> [(frame, row)] in frame order
        self.at = defaultdict(dict)          # frame -> id -> row (alive)
        for r in csv.DictReader(open(f'{run.out}/track.tsv'), delimiter='\t'):
            f = int(r['frame'])
            self.rows[r['id']].append((f, r))
            if r['state'] == 'alive' and r['x'] not in ('', '-'):
                self.at[f][r['id']] = r
        self.frames = sorted(self.at)
        self.decks = defaultdict(list)       # name -> [(frame, n)]
        p = f'{run.out}/decks.tsv'
        if os.path.exists(p):
            for r in csv.DictReader(open(p), delimiter='\t'):
                # deck + structural + overlay cells: low bridges carry no structural flag, high ones may keep
                # their overlay; the sum moves whenever a span falls or is mended.
                n = sum(int(r.get(k) or 0) for k in ('deck_cells', 'structural_cells', 'overlay_cells'))
                self.decks[r['name']].append((int(r['frame']), n))
        self._log = None
        self._land = None

    def log(self, seat):
        """bot.log records of a bot seat: [(tick, tag, kv dict, text)]; SC1 records parsed, SC text lines kept."""
        if self._log is None:
            self._log = defaultdict(list)
            pat = re.compile(r'^module_log tick=(\d+) \S+ \(seat (\d+)\): (SC1? .*)$')
            for line in open(f'{self.run.out}/bot.log', errors='replace'):
                m = pat.match(line.rstrip('\n'))
                if not m:
                    continue
                tick, gseat, body = int(m.group(1)), int(m.group(2)), m.group(3)
                parts = body.split()
                kv = {k: v for k, _, v in (w.partition('=') for w in parts[2:]) if _}
                self._log[gseat - 1].append((tick, parts[1] if parts[0] == 'SC1' else 'text', kv, body))
        return self._log.get(seat, [])

    def land(self):
        if self._land is None:
            self._land = {}
            p = self.run.meta.get('landmap')
            if p and os.path.exists(p):
                for line in open(p):
                    if line[:1] == '#' or line.startswith('box') or line.startswith('     '):
                        continue
                    y = int(line[:4])
                    for x, ch in enumerate(line[5:].rstrip('\n')):
                        if ch != ' ':
                            self._land[(x, y)] = ch
        return self._land

    def tag_ids(self, tag):
        return self.run.ids.get(tag, set())

    def alive(self, f, tag=None, owner=None, types=None, exclude_tags=()):
        out = []
        for i, r in self.at.get(f, {}).items():
            if tag is not None and r['tag'] != tag and not (isinstance(tag, (set, list, tuple)) and r['tag'] in tag):
                continue
            if owner is not None and r['owner'] != owner:
                continue
            if types is not None and r['type'] not in types:
                continue
            if r['tag'] in exclude_tags:
                continue
            out.append(r)
        return out


def ext(run):
    if not hasattr(run, '_zt'):
        run._zt = Ext(run)
    return run._zt


def xy(r):
    return int(r['x']), int(r['y'])


def outside(r):
    return r['inside'] in ('-', '', None)


def own(seat):
    return f'Computer{seat}'


def tags_of(p, key):
    v = p.get(key)
    return set(v) if isinstance(v, (list, tuple, set)) else ({v} if v else set())


def cmp(v, p):
    if v is None:
        return 'na'
    if 'max' in p and v > p['max']:
        return 'fail'
    if 'min' in p and v < p['min']:
        return 'fail'
    return 'pass'


# ------------------------------------------------------------------------------------------------ event frames
def ev_frame(run, seat, spec):
    """Frame of an event spec, relative to the setup frame (None if it never happened).
    ('death'|'lost', tag, [pct]), ('owner', tag), ('sold', tag), ('gone', tag), ('exit', tag), ('enter', tag),
    ('deck_drop'|'deck_rise', name), ('mission', tag, {missions}), ('near', tag, (x, y) | tag2, r), ('at', F)."""
    e = ext(run)
    kind = spec[0]
    s0 = run.setup
    if kind == 'at':
        return spec[1]
    if kind in ('death', 'lost'):
        pct = spec[2] if len(spec) > 2 else 1
        f = run.frame_kill(spec[1], pct) if pct > 1 else run.first_loss(spec[1])
        return None if f is None else f - s0
    if kind in ('owner', 'sold', 'gone', 'exit', 'enter', 'deploy', 'birth'):
        ids = e.tag_ids(spec[1]) if spec[1] else None
        for ev in run.events:
            if ev['event'] == kind and (ids is None or ev['id'] in ids or ev['tag'] == spec[1]):
                return int(ev['frame']) - s0
        return None
    if kind in ('deck_drop', 'deck_rise'):
        seq = e.decks.get(spec[1], [])
        if not seq:
            return None
        n0 = seq[0][1]
        for f, n in seq:
            if (kind == 'deck_drop' and n < n0) or (kind == 'deck_rise' and n > n0):
                return f - s0
        return None
    if kind == 'deployed':
        return next((f-s0 for f in e.frames if any(
            r['mission'].endswith(':Deployed') for r in e.alive(f, spec[1]))), None)
    if kind == 'mission':
        ids = e.tag_ids(spec[1])
        for f in e.frames:
            if any(i in ids and r['mission'] in spec[2] for i, r in e.at[f].items()):
                return f - s0
        return None
    if kind == 'near':
        tag, to, r = spec[1], spec[2], spec[3]
        for f in e.frames:
            pts = [to] if isinstance(to, (tuple, list)) else [xy(x) for x in e.alive(f, to)]
            if any(dist(xy(u), q) <= r for u in e.alive(f, tag) for q in pts):
                return f - s0
        return None
    raise ValueError(kind)


# ------------------------------------------------------------------------------------------------ assertions
def a_event_delay(run, seat, p, ctx):
    """Frames from event a to event b; pass if b happened and b - a <= max (and >= min). na if a never happened."""
    fa, fb = ev_frame(run, seat, p['a']), ev_frame(run, seat, p['b'])
    if fa is None:
        return 'na', None
    if fb is None:
        return ('pass' if p.get('absent_ok') else 'fail'), None
    v = fb - fa
    return cmp(v, p), v


def a_event_count(run, seat, p, ctx):
    """Number of events of kind `event` on tag's objects (or of `types` owned by `owner_seat`)."""
    e = ext(run)
    ids = set().union(*(e.tag_ids(t) for t in tags_of(p, 'tag'))) if p.get('tag') else None
    n = 0
    for ev in run.events:
        if ev['event'] != p['event']:
            continue
        if ids is not None and ev['id'] not in ids:
            continue
        if p.get('types') and ev['type'] not in p['types']:
            continue
        if p.get('owner_seat') and ev['owner'] != own(p['owner_seat']):
            continue
        n += 1
    return cmp(n, p), n


def a_min_gap(run, seat, p, ctx):
    """Share (percent) of samples where two `tag` units (outside transports) stand closer than r: suicide units
    bunched up lose several to one blast."""
    e = ext(run)
    bad = tot = 0
    for f in e.frames:
        us = [xy(r) for r in e.alive(f, tags_of(p, 'tag')) if outside(r)]
        if len(us) < 2:
            continue
        tot += 1
        bad += any(dist(a, b) < p['r'] for i, a in enumerate(us) for b in us[i + 1:])
    if not tot:
        return 'na', None
    v = round(100 * bad / tot)
    return ('pass' if v <= p['max_share'] else 'fail'), v


def a_near_own(run, seat, p, ctx):
    """Share (percent) of unit-samples where a `tag` unit stands within r of an own unit that is not in `tag`
    (`others` restricts the others to tags)."""
    e = ext(run)
    tg = tags_of(p, 'tag')
    oth = tags_of(p, 'others')
    bad = tot = 0
    for f in e.frames:
        if p.get('after') and f - run.setup < p['after']:
            continue
        mine = [r for r in e.alive(f, owner=own(seat)) if outside(r)]
        us = [xy(r) for r in mine if r['tag'] in tg]
        ot = [xy(r) for r in mine if r['tag'] not in tg and (not oth or r['tag'] in oth)]
        for u in us:
            tot += 1
            bad += any(dist(u, o) <= p['r'] for o in ot)
    if not tot:
        return 'na', None
    v = round(100 * bad / tot)
    return ('pass' if v <= p['max_share'] else 'fail'), v


def a_blast_ff(run, seat, p, ctx):
    """Own losses next to an own suicide unit's death (friendly fire of its blast): own objects (not `tag`) that die
    within `dt` frames and r cells of a `tag` death. pass if <= max."""
    e = ext(run)
    tg = tags_of(p, 'tag')
    ids = set().union(*(e.tag_ids(t) for t in tg))
    last = {}
    for i, seq in e.rows.items():
        for f, r in seq:
            if r['x'] not in ('', '-'):
                last[i] = (f, xy(r))
    booms = [(int(ev['frame']), last.get(ev['id'], (0, None))[1]) for ev in run.events
             if ev['event'] == 'death' and ev['id'] in ids]
    booms = [b for b in booms if b[1]]
    if not booms:
        return 'na', 0
    n = 0
    for ev in run.events:
        if ev['event'] != 'death' or ev['id'] in ids or ev['owner'] != own(seat):
            continue
        f = int(ev['frame'])
        c = tuple(int(v) for v in ev['cell'].split(',')) if ev.get('cell', '-') not in ('-', '') else last.get(ev['id'], (0, None))[1]
        if c and any(abs(f - bf) <= p.get('dt', 4) and dist(c, bc) <= p['r'] for bf, bc in booms):
            n += 1
    return ('pass' if n <= p.get('max', 0) else 'fail'), n


def a_in_blast(run, seat, p, ctx):
    """At each death of an enemy suicide unit (`tag`), how many own `own_tag` units stood within r (last sample
    before it). Mean; pass if <= max_avg."""
    e = ext(run)
    ids = e.tag_ids(p['tag'])
    vals = []
    for ev in run.events:
        if ev['event'] != 'death' or ev['id'] not in ids:
            continue
        f = int(ev['frame'])
        fs = [g for g in e.frames if g <= f]
        if not fs:
            continue
        g = fs[-1]
        me = e.at[g].get(ev['id'])
        if not me:
            continue
        vals.append(sum(1 for r in e.alive(g, p['own_tag']) if dist(xy(r), xy(me)) <= p['r']))
    if not vals:
        return 'na', None
    v = round(sum(vals) / len(vals), 2)
    return ('pass' if v <= p['max_avg'] else 'fail'), v


def deployed(seq, i):
    f, r = seq[i]
    return r['mission'].endswith(':Deployed') or r['mission'] in DEPLOYED_MISSIONS


def a_deploy_clear(run, seat, p, ctx):
    """Desolator rule: a `tag` unit never deploys (rad eruption) with an own non-`tag` unit within r. Value = the
    number of deployments with own units inside the radius; na when no deployment was seen."""
    e = ext(run)
    tg = tags_of(p, 'tag')
    bad = deps = 0
    for i in set().union(*(e.tag_ids(t) for t in tg)):
        seq = [(f, r) for f, r in e.rows[i] if r['state'] == 'alive' and r['x'] not in ('', '-')]
        for k in range(len(seq)):
            if deployed(seq, k) and (k == 0 or not deployed(seq, k - 1)):
                deps += 1
                f, r = seq[k]
                if any(dist(xy(o), xy(r)) <= p['r'] for o in e.alive(f, owner=own(seat)) if o['tag'] not in tg and outside(o)):
                    bad += 1
    if not deps:
        return 'na', 0
    return ('pass' if bad == 0 else 'fail'), bad


def a_dist(run, seat, p, ctx):
    """Distance statistic of `tag` units to `to` (a tag, a cell, or 'start1'/'start2'); stat min|mean|final|max over
    samples in [after, until]; pass on min/max bounds."""
    e = ext(run)
    vals = []
    for f in e.frames:
        rel = f - run.setup
        if rel < p.get('after', 0) or rel > p.get('until', 1 << 30):
            continue
        to = p.get('to')
        if p.get('to_types'):
            pts = [xy(r) for r in e.alive(f, owner=own(seat), types=p['to_types'])]
        elif isinstance(to, str) and to.startswith('start'):
            pts = [run.starts.get(int(to[5:]))]
        elif isinstance(to, (tuple, list)) and len(to) == 2 and isinstance(to[0], int):
            pts = [tuple(to)]
        else:
            pts = [xy(r) for r in e.alive(f, tags_of(p, 'to'))]
        pts = [q for q in pts if q]
        if not pts:
            continue
        for u in e.alive(f, tags_of(p, 'tag')):
            if outside(u):
                vals.append(min(dist(xy(u), q) for q in pts))
    if not vals:
        return 'na', None
    st = p.get('stat', 'min')
    v = {'min': min(vals), 'max': max(vals), 'mean': sum(vals) / len(vals), 'final': vals[-1]}[st]
    v = round(v, 1)
    return cmp(v, p), v


def a_first_hit(run, seat, p, ctx):
    """Which enemy tag lost hp first (of `tags`); pass if it is `want` (a tag or a list)."""
    e = ext(run)
    want = tags_of(p, 'want')
    hp0 = {}
    for f in e.frames:
        for i, r in e.at[f].items():
            if r['tag'] not in p['tags']:
                continue
            h = int(r['hp'] or 0)
            if i not in hp0:
                hp0[i] = h
            elif h < hp0[i]:
                return ('pass' if r['tag'] in want else 'fail'), r['tag']
        for ev in run.events:
            pass
    deaths = [(int(ev['frame']), ev['tag']) for ev in run.events if ev['event'] == 'death' and ev['tag'] in p['tags']]
    if deaths:
        t = min(deaths)[1]
        return ('pass' if t in want else 'fail'), t
    return 'na', None


def a_idle_share(run, seat, p, ctx):
    """Share (percent) of unit-samples after `after` where a `tag` unit moved < 1 cell since the last sample while no
    enemy (owner != own) stood within r: the fleet / army doing nothing useful."""
    e = ext(run)
    prev = {}
    idle = tot = 0
    for f in e.frames:
        cur = {i: xy(r) for i, r in e.at[f].items() if r['tag'] in tags_of(p, 'tag') and outside(r)}
        if f - run.setup >= p.get('after', 0):
            enemies = [xy(r) for r in e.at[f].values() if r['owner'] not in (own(seat),) and r['owner'].startswith('Computer')]
            for i, c in cur.items():
                if i in prev:
                    tot += 1
                    if dist(c, prev[i]) < 1 and not any(dist(c, q) <= p['r'] for q in enemies):
                        idle += 1
        prev = cur
    if not tot:
        return 'na', None
    v = round(100 * idle / tot)
    return ('pass' if v <= p['max_share'] else 'fail'), v


def a_on_cells(run, seat, p, ctx):
    """Share (percent) of unit-samples where a `tag` unit stands on a forbidden land type (`chars`, e.g. land for
    ships: '.=%B$,I+T'; bridge deck 'D') per the map's landmap; pass if <= max_share. `count` = frames instead."""
    e = ext(run)
    land = e.land()
    if not land:
        return 'na', None
    bad = tot = 0
    for f in e.frames:
        for r in e.alive(f, tags_of(p, 'tag')):
            if not outside(r):
                continue
            tot += 1
            bad += land.get(xy(r), ' ') in p['chars']
    if not tot:
        return 'na', None
    v = round(100 * bad / tot) if not p.get('count') else bad
    return ('pass' if v <= p['max_share'] else 'fail'), v


def a_in_box_frames(run, seat, p, ctx):
    """Mean frames per `tag` unit spent inside cell set `cells` (list of [x, y]) — dwell in a choke or on a bridge."""
    e = ext(run)
    cells = {tuple(c) for c in p['cells']}
    per = Counter()
    step = (e.frames[1] - e.frames[0]) if len(e.frames) > 1 else 1
    ids = set()
    for f in e.frames:
        for i, r in e.at[f].items():
            if r['tag'] in tags_of(p, 'tag') and outside(r):
                ids.add(i)
                if xy(r) in cells:
                    per[i] += step
    if not ids:
        return 'na', None
    v = round(sum(per.values()) / len(ids))
    return cmp(v, p), v


def a_spread_at_contact(run, seat, p, ctx):
    """Column depth (cells along the D->A axis between the 10th and 90th percentile unit) of `tag` at first contact
    (an enemy `enemy` within r of any tag unit). pass if <= max."""
    e = ext(run)
    a, b = run.starts.get(1), run.starts.get(2)
    if not a or not b:
        return 'na', None
    L = dist(a, b) or 1
    u = ((b[0] - a[0]) / L, (b[1] - a[1]) / L)
    for f in e.frames:
        us = [xy(r) for r in e.alive(f, tags_of(p, 'tag')) if outside(r)]
        en = [xy(r) for r in e.alive(f, tags_of(p, 'enemy'))]
        if us and en and any(dist(x, q) <= p['r'] for x in us for q in en):
            pr = sorted(x[0] * u[0] + x[1] * u[1] for x in us)
            lo, hi = pr[int(0.1 * (len(pr) - 1))], pr[int(0.9 * (len(pr) - 1))]
            v = round(hi - lo, 1)
            return cmp(v, p), v
    return 'na', None


def a_layer_order(run, seat, p, ctx):
    """At first contact: mean distance to the nearest enemy of the `back` units minus that of the `front` units;
    layered (screens ahead) when >= min."""
    e = ext(run)
    for f in e.frames:
        fr = [xy(r) for r in e.alive(f, tags_of(p, 'front')) if outside(r)]
        bk = [xy(r) for r in e.alive(f, tags_of(p, 'back')) if outside(r)]
        en = [xy(r) for r in e.alive(f, tags_of(p, 'enemy'))]
        if fr and bk and en and any(dist(x, q) <= p['r'] for x in fr + bk for q in en):
            d = lambda xs: sum(min(dist(x, q) for q in en) for x in xs) / len(xs)
            v = round(d(bk) - d(fr), 1)
            return cmp(v, p), v
    return 'na', None


def a_in_range_share(run, seat, p, ctx):
    """Value share (percent) of `tag` units within `range` of an enemy `enemy`, `window` frames after first contact
    (an enemy within range of any unit). Units deploying in a line put most of their value in range."""
    e = ext(run)
    t0 = None
    for f in e.frames:
        us = e.alive(f, tags_of(p, 'tag'))
        en = [xy(r) for r in e.alive(f, tags_of(p, 'enemy'))]
        if t0 is None and en and any(dist(xy(x), q) <= p['range'] for x in us for q in en):
            t0 = f
        if t0 is not None and f >= t0 + p.get('window', 150):
            tot = sum(COST.get(r['type'], 500) for r in us) or 1
            inr = sum(COST.get(r['type'], 500) for r in us if any(dist(xy(r), q) <= p['range'] for q in en))
            v = round(100 * inr / tot)
            return cmp(v, p), v
    return 'na', None


def a_loiter(run, seat, p, ctx):
    """Frames the army's centroid spends farther than r from home (start1) and from every `targets` object while it
    barely moves (< 2 cells per sample): the army neither attacks nor defends (X-23)."""
    e = ext(run)
    home = run.starts.get(seat)
    prev, n = None, 0
    step = (e.frames[1] - e.frames[0]) if len(e.frames) > 1 else 1
    for f in e.frames:
        us = [xy(r) for r in e.alive(f, tags_of(p, 'tag')) if outside(r)]
        if not us:
            prev = None
            continue
        c = (sum(x for x, _ in us) / len(us), sum(y for _, y in us) / len(us))
        tg = [xy(r) for r in e.alive(f, tags_of(p, 'targets'))]
        far = dist(c, home) > p['r'] and all(dist(c, q) > p['r'] for q in tg)
        if prev is not None and far and dist(c, prev) < 2:
            n += step
        prev = c
    return cmp(n, p), n


def a_log_count(run, seat, p, ctx):
    """Bot.log lines of this seat matching regex `pat` (on the record body); min/max bounds."""
    rx = re.compile(p['pat'])
    n = sum(1 for _, _, _, body in ext(run).log(seat) if rx.search(body))
    return cmp(n, p), n


def operation_counts(run, seat):
    c = Counter()
    for _, tag, kv, _ in ext(run).log(seat):
        if (tag == 'cd' and kv.get('sel') == '1') or tag == 'oo':
            if kv.get('fam') and not kv['fam'].startswith('prod_'):
                c[kv['fam']] += 1
    return c


def a_ops_entropy(run, seat, p, ctx):
    """Require both the minimum distinct families and the minimum entropy in bits."""
    c = operation_counts(run, seat)
    if not c:
        return 'na', 0
    tot = sum(c.values())
    h = -sum(v / tot * math.log2(v / tot) for v in c.values())
    ok = len(c) >= p.get('min_kinds', 2) and h >= p.get('min', 0)
    return ('pass' if ok else 'fail'), round(h, 2)


def a_no_fam(run, seat, p, ctx):
    """None of `fam` (list) chosen (cd sel=1 / oo) nor explored (xp)."""
    fams = tags_of(p, 'fam')
    n = sum(1 for _, tag, kv, _ in ext(run).log(seat)
            if tag in ('cd', 'oo', 'xp') and kv.get('fam') in fams and (tag != 'cd' or kv.get('sel') == '1'))
    return ('pass' if n == 0 else 'fail'), n


def a_cargo_types(run, seat, p, ctx):
    """Riders of `types` inside a `carrier` tag unit at any sample (e.g. GI in an IFV); pass if <= max."""
    e = ext(run)
    car = set().union(*(e.tag_ids(t) for t in tags_of(p, 'carrier')))
    n = 0
    seen = set()
    for f in e.frames:
        for i, r in e.at[f].items():
            if r['type'] in p['types'] and r['inside'] in car and i not in seen:
                seen.add(i)
                n += 1
    return ('pass' if n <= p.get('max', 0) else 'fail'), n


def a_empty_share(run, seat, p, ctx):
    """At the last sample: share (percent) of live `carrier` units with no cargo; pass if >= min (when more than
    `when_over` carriers)."""
    e = ext(run)
    f = e.frames[-1]
    cs = e.alive(f, tags_of(p, 'carrier'))
    if len(cs) <= p.get('when_over', 0):
        return 'na', len(cs)
    v = round(100 * sum(1 for r in cs if r['cargo'] in ('0', '', '-')) / len(cs))
    return cmp(v, p), v


def a_birth_first(run, seat, p, ctx):
    """The first object born to this seat among `among` types; pass if its type is in `want`."""
    for ev in run.events:
        if ev['event'] == 'birth' and ev['owner'] == own(seat) and ev['type'] in p['among']:
            return ('pass' if ev['type'] in p['want'] else 'fail'), ev['type']
    return 'na', None


def a_spend_share(run, seat, p, ctx):
    """Share (percent) of the value born to this seat (units, by COST) that is of `types` (default naval)."""
    types = set(p.get('types') or NAVAL)
    tot = part = 0
    for ev in run.events:
        if ev['event'] == 'birth' and ev['owner'] == own(seat) and ev['type'] in COST:
            c = COST[ev['type']]
            tot += c
            part += c * (ev['type'] in types)
    if not tot:
        return 'na', 0
    v = round(100 * part / tot)
    return cmp(v, p), v


def a_hp_gain(run, seat, p, ctx):
    """Mean hp gained (percent of start hp... in raw hp points) by surviving `tag` units from the first to the last
    sample; pass if >= min."""
    e = ext(run)
    f0, f1 = e.frames[0], e.frames[-1]
    gains = []
    for i in e.tag_ids(p['tag']):
        a, b = e.at[f0].get(i), e.at[f1].get(i)
        if a and b:
            gains.append(int(b['hp']) - int(a['hp']))
    if not gains:
        return 'na', None
    v = round(sum(gains) / len(gains))
    return cmp(v, p), v


def a_profile(run, seat, p, ctx):
    """The tactic profile the seat logged at scenario start (explore line `profile=`); pass if == want (or, with
    want None, if any was logged)."""
    for _, tag, kv, body in ext(run).log(seat):
        m = re.search(r'\bprofile=(-?\d+)', body)
        if m:
            v = int(m.group(1))
            return ('pass' if p.get('want') is None or v == p['want'] else 'fail'), v
    return 'fail', None


def a_money_gain(run, seat, p, ctx):
    """Credits at the end minus at the setup sample (refunds, sales, grinder)."""
    rows = [r for r in run.houses if r['seat'] == str(seat)]
    if not rows:
        return 'na', None
    v = int(float(rows[-1]['money'])) - int(float(rows[0]['money']))
    return cmp(v, p), v


def a_deck_state(run, seat, p, ctx):
    """Bridge deck cells of `name` at `by` frames (default the end) against the start: want down|up|same."""
    seq = ext(run).decks.get(p['name'], [])
    if not seq:
        return 'na', None
    n0 = seq[0][1]
    by = p.get('by')
    n1 = [n for f, n in seq if by is None or f - run.setup <= by][-1]
    ok = {'down': n1 < n0, 'up': n1 > n0, 'same': n1 == n0}[p['want']]
    return ('pass' if ok else 'fail'), n1 - n0


def a_survive_at(run, seat, p, ctx):
    """Share (percent) of `tag` objects alive `frames` after event `after` (default setup); pass if >= min."""
    e = ext(run)
    f0 = ev_frame(run, seat, p['after']) if p.get('after') else 0
    if f0 is None:
        return 'na', None
    n = len(e.tag_ids(p['tag']))
    if not n:
        return 'na', None
    t = run.setup + f0 + p['frames']
    if run.final < t:
        return 'na', None
    lost = sum(1 for f in run.lost[p['tag']] if f <= t)
    v = round(100 * (n - lost) / n)
    return cmp(v, p), v


def a_count_alive(run, seat, p, ctx):
    """Live objects of `types` owned by this seat (or `tag`) at the end, optionally only those standing on a ground
    component other than the start's (`other_island`)."""
    e = ext(run)
    f = e.frames[-1]
    rs = e.alive(f, tags_of(p, 'tag') or None, owner=own(seat), types=p.get('types'))
    if p.get('far_from_start'):
        h = run.starts.get(seat)
        rs = [r for r in rs if dist(xy(r), h) >= p['far_from_start']]
    return cmp(len(rs), p), len(rs)


ASSERTS = {
    'event_delay': a_event_delay, 'event_count': a_event_count, 'min_gap': a_min_gap, 'near_own': a_near_own,
    'blast_ff': a_blast_ff, 'in_blast': a_in_blast, 'deploy_clear': a_deploy_clear, 'dist': a_dist,
    'first_hit': a_first_hit, 'idle_share': a_idle_share, 'on_cells': a_on_cells, 'in_box_frames': a_in_box_frames,
    'spread_at_contact': a_spread_at_contact, 'layer_order': a_layer_order, 'in_range_share': a_in_range_share,
    'loiter': a_loiter, 'zt_log_count': a_log_count, 'ops_entropy': a_ops_entropy, 'no_fam': a_no_fam,
    'cargo_types': a_cargo_types, 'empty_share': a_empty_share, 'birth_first': a_birth_first,
    'spend_share': a_spend_share, 'zt_hp_gain': a_hp_gain, 'profile': a_profile, 'money_gain': a_money_gain,
    'deck_state': a_deck_state, 'survive_at': a_survive_at, 'count_alive': a_count_alive,
}


# ------------------------------------------------------------------------------------------------ reward terms
def t_money(run, seat, tag):
    """Credits gained over the run / scale (tag = scale, default 2000), clipped to [-1, 1]."""
    v = a_money_gain(run, seat, {}, {})[1]
    if v is None:
        return None
    return max(-1.0, min(1.0, v / float(tag or 2000)))


def t_hp(run, seat, tag):
    """Mean remaining hp fraction of `tag` objects (dead count 0) at the end, against their start hp."""
    e = ext(run)
    f0, f1 = e.frames[0], e.frames[-1]
    ids = e.tag_ids(tag)
    if not ids:
        return None
    vals = []
    for i in ids:
        a, b = e.at[f0].get(i), e.at[f1].get(i)
        vals.append(0.0 if not b else min(1.5, int(b['hp']) / max(1, int(a['hp']) if a else 1)))
    return sum(vals) / len(vals)


def t_deck(run, seat, tag):
    """`down:NAME` 1 if the bridge's deck cells ended below the start, `up:NAME` if above."""
    want, _, name = tag.partition(':')
    st, _ = a_deck_state(run, seat, {'name': name, 'want': want}, {})
    return None if st == 'na' else float(st == 'pass')


def t_late(run, seat, tag):
    """`TAG@TARGET:R` = how late the first `TAG` unit came within R of TARGET (a tag or startN): frame / ticks (1 = it
    never came)."""
    who, _, rest = tag.partition('@')
    to, _, r = rest.partition(':')
    to_ = run.starts.get(int(to[5:])) if to.startswith('start') else to
    f = ev_frame(run, seat, ('near', who, to_, float(r)))
    ticks = run.meta.get('ticks') or (run.final - run.setup) or 1
    return 1.0 if f is None else min(1.0, f / ticks)


def t_alive(run, seat, tag):
    """`TYPES:N` live own objects of the comma list TYPES at the end, / N, capped at 1 (e.g. a new yard on an island)."""
    types, _, n = tag.partition(':')
    e = ext(run)
    k = len(e.alive(e.frames[-1], owner=own(seat), types=set(types.split(','))))
    return min(1.0, k / float(n or 1))


TERMS = {'money': t_money, 'hp': t_hp, 'deck': t_deck, 'late': t_late, 'alive': t_alive}


def a_rebomb(run, seat, p, ctx):
    """Require a drop, recovery, and a second drop in this order."""
    seq = ext(run).decks.get(p['span'], [])
    if not seq:
        return 'na', None
    down = repaired = None
    for (_, old), (frame, new) in zip(seq, seq[1:]):
        if new < old:
            if repaired is not None:
                dt = frame - repaired
                return cmp(dt, p), dt
            down = frame
        elif new > old and down is not None and repaired is None:
            repaired = frame
    return ('na' if repaired is None else 'fail'), None


def a_fate_kept(run, seat, p, ctx):
    e = ext(run)
    observed = 0
    for ev in run.events:
        if ev['event'] != 'owner' or ev['tag'] != p['tag'] or ev['owner'] != own(seat):
            continue
        missions = [
            r['mission']
            for f, r in e.rows[ev['id']]
            if f >= int(ev['frame']) and r['owner'] == own(seat) and r['state'] == 'alive' and outside(r)
        ]
        if missions and missions[0] == 'Enter':
            observed += 1
            if any(m != 'Enter' for m in missions):
                return 'fail', ev['id']
    return ('pass' if observed else 'na'), observed


def a_exit(run, seat, p, ctx):
    e = ext(run)
    exits = [ev for ev in run.events if ev['event'] == 'exit' and ev['tag'] in tags_of(p, 'tag')]
    if not exits:
        return 'na', None
    frames = [int(ev['frame']) for ev in exits]
    if 'to' not in p:
        v = max(frames) - min(frames)
    else:
        ds = []
        for ev, f in zip(exits, frames):
            if ',' not in ev['cell']:
                continue
            c = tuple(map(int, ev['cell'].split(',')))
            prior = max((g for g in e.frames if g <= f), default=None)
            ds.extend(dist(c, xy(r)) for r in e.alive(prior, p['to']))
        v = round(min(ds), 1) if ds else None
    return cmp(v, p), v


def a_birth_water(run, seat, p, ctx):
    from zt_maps import water_body

    if p.get('placed'):
        e = ext(run)
        yards = e.alive(e.frames[0], p['placed'])
        if not yards or not e.land():
            return 'na', None
        c = xy(yards[0])
        return ('pass' if c in water_body(e.land(), tuple(p['seed'])) else 'fail'), c
    for ev in run.events:
        if ev['event'] == 'birth' and ev['owner'] == own(seat) and ev['type'] in ('GAYARD', 'NAYARD', 'YAYARD'):
            if ',' not in ev['cell'] or not ext(run).land():
                return 'na', None
            c = tuple(map(int, ev['cell'].split(',')))
            return ('pass' if c in water_body(ext(run).land(), tuple(p['seed'])) else 'fail'), c
    return 'na', None


def a_mode_flips(run, seat, p, ctx):
    modes = [
        kv['fam'] in ('defend', 'emerg')
        for _, tag, kv, _ in ext(run).log(seat)
        if tag == 'oo' and kv.get('fam') in ('main', 'push', 'harass', 'defend', 'emerg')
    ]
    n = sum(x != y for x, y in zip(modes, modes[1:]))
    return (cmp(n, p) if modes else 'na'), n


def a_event_first(run, seat, p, ctx):
    for ev in run.events:
        if ev['event'] == p['event'] and ev['tag'] in p['tags']:
            return ('pass' if ev['tag'] == p['want'] else 'fail'), ev['tag']
    return 'na', None


ASSERTS.update(
    rebomb=a_rebomb,
    fate_kept=a_fate_kept,
    exit_dist=a_exit,
    exit_span=a_exit,
    birth_water=a_birth_water,
    mode_flips=a_mode_flips,
    event_first=a_event_first,
    profile_seat=lambda run, seat, p, ctx: a_profile(run, p['seat'], p, ctx),
)
