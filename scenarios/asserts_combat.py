"""Behaviour assertions of the attack/defence scenario families (families_combat.py; lanes A S I D C G H + 4e.1).
Registered into post_scn.ASSERTS (append-only). Signature as in post_scn: (run, seat, p, ctx) -> (status, value).

Common parameters:
  tag / tags   one tag or a list of tags (units are pooled)
  anchor       a tag (its alive objects), 'home1' / 'home2' (scenario seat start), or [x, y]
  from / to    frame window relative to the setup frame
All thresholds are provisional lines that expose problems, not targets for the bot.
"""
import math, re
from collections import defaultdict


def _d(a, b):
    return math.hypot(a[0] - b[0], a[1] - b[1])


def _tags(p, key='tag'):
    v = p.get(key + 's', p.get(key))
    return set(v) if isinstance(v, (list, tuple)) else {v}


def _alive(run, f, tags, owner=None):
    return [(x, y) for (t, x, y, _, o) in run.pos.get(f, {}).values() if t in tags and (owner is None or o == owner)]


def _anchor(run, f, a):
    if isinstance(a, (list, tuple)) and len(a) == 2 and all(isinstance(v, (int, float)) for v in a):
        return [tuple(a)]
    if isinstance(a, str) and a.startswith('home'):
        st = run.starts.get(int(a[4:]))
        return [st] if st else []
    return _alive(run, f, _tags({'a': a}, 'a'))


def _win(run, p):
    lo = run.setup + p.get('from', 0)
    hi = run.setup + p['to'] if 'to' in p else run.final
    return [f for f in run.samples if lo <= f <= hi]


def _owner(seat):
    return f'Computer{seat}'


def _ev(run, p):
    """Events matching p: event (str or list), tag(s), type(s) (or type_re), owner seat, detail_re; window."""
    evs = p['event'] if isinstance(p['event'], (list, tuple)) else [p['event']]
    tags = _tags(p) if ('tag' in p or 'tags' in p) else None
    types = _tags(p, 'type') if ('type' in p or 'types' in p) else None
    tre = re.compile(p['type_re']) if 'type_re' in p else None
    dre = re.compile(p['detail_re']) if 'detail_re' in p else None
    lo = run.setup + p.get('from', 0)
    hi = run.setup + p['to'] if 'to' in p else run.final
    if 'until_loss' in p:
        fl = [run.first_loss(t) for t in _tags(p, 'until_loss') if run.first_loss(t) is not None]
        if fl:
            hi = min(hi, min(fl) - 1)
    out = []
    for e in run.events:
        f = int(e['frame'])
        if e['event'] not in evs or not lo <= f <= hi:
            continue
        if tags is not None and e['tag'] not in tags:
            continue
        if types is not None and e['type'] not in types:
            continue
        if tre is not None and not tre.search(e['type']):
            continue
        if 'owner' in p and e['owner'] != _owner(p['owner']):
            continue
        if dre is not None and not dre.search(e['detail']):
            continue
        out.append(e)
    return out


def _cmp(v, p):
    ok = True
    if 'min' in p:
        ok &= v >= p['min']
    if 'max' in p:
        ok &= v <= p['max']
    return 'pass' if ok else 'fail'


# ------------------------------------------------------------------------------------------------ generic
def a_events(run, seat, p, ctx):
    """Count of matching events within [min, max]."""
    n = len(_ev(run, p))
    if p.get('na_if_zero') and n == 0:
        return 'na', 0
    return _cmp(n, p), n


def a_event_order(run, seat, p, ctx):
    """First matching event of `a` before the first of `b` (b missing = pass if a happened); `within` limits a-b."""
    ea, eb = _ev(run, p['a']), _ev(run, p['b'])
    fa = min((int(e['frame']) for e in ea), default=None)
    fb = min((int(e['frame']) for e in eb), default=None)
    if fa is None and fb is None:
        return 'na', None
    if fa is None:
        return 'fail', None
    if fb is None:
        return ('pass' if not p.get('need_b') else 'na'), fa - run.setup
    gap = fa - fb
    if 'within' in p:
        return ('pass' if abs(gap) <= p['within'] else 'fail'), gap
    return ('pass' if fa <= fb else 'fail'), gap


def a_log_count(run, seat, p, ctx):
    """Lines of the bot seat (scenario seat N = game seat N+1) in bot.log matching `re`."""
    rx = re.compile(p['re'])
    key = f'(seat {seat + 1})'
    n = 0
    try:
        for line in open(f'{run.out}/bot.log', errors='replace'):
            if key in line and rx.search(line):
                n += 1
    except FileNotFoundError:
        return 'na', None
    return _cmp(n, p), n


def a_log_kv(run, seat, p, ctx):
    """The last status line `prefix` of the seat: value of `key` (counters are cumulative)."""
    key = f'(seat {seat + 1})'
    val = None
    try:
        for line in open(f'{run.out}/bot.log', errors='replace'):
            if key in line and p['prefix'] in line:
                m = re.search(r'\b' + re.escape(p['key']) + r'=(-?\d+)', line)
                if m:
                    val = int(m.group(1))
    except FileNotFoundError:
        return 'na', None
    if val is None:
        return 'na', None
    return _cmp(val, p), val


def a_stays_near(run, seat, p, ctx):
    """Share of (sample x unit) of `tag` within r of `anchor`; with `when` = [enemy tag, R] only samples where an
    enemy of that tag is within R of the anchor count."""
    tags = _tags(p)
    near = tot = 0
    for f in _win(run, p):
        anc = _anchor(run, f, p['anchor'])
        if not anc:
            continue
        if 'when' in p:
            en = _alive(run, f, _tags({'t': p['when'][0]}, 't'))
            if not any(_d(e, a) <= p['when'][1] for e in en for a in anc):
                continue
        for u in _alive(run, f, tags, _owner(seat) if p.get('own', True) else None):
            tot += 1
            near += any(_d(u, a) <= p['r'] for a in anc)
    if not tot:
        return 'na', None
    share = 100 * near / tot
    return ('pass' if share >= p['min_share'] else 'fail'), round(share)


def a_keep_away(run, seat, p, ctx):
    """keep_off over several tags: share of (sample x unit) of `tag(s)` within r of alive `from` objects, in the
    window (optionally until `until_kill` [tag, pct])."""
    tags = _tags(p)
    src = _tags(p, 'from')
    until = run.final
    if 'until_kill' in p:
        until = run.frame_kill(*p['until_kill']) or run.final
    near = tot = 0
    for f in _win(run, {k: v for k, v in p.items() if k != 'from'}):
        if f > until:
            break
        en = _alive(run, f, src)
        for u in _alive(run, f, tags):
            tot += 1
            near += any(_d(u, e) <= p['r'] for e in en)
    if not tot:
        return 'na', None
    share = 100 * near / tot
    return ('pass' if share <= p['max_share'] else 'fail'), round(share)


def a_occupy(run, seat, p, ctx):
    """Buildings of `tag(s)` holding the seat's units: col 'cargo' (garrison, bunker crews) or 'bunker' (tank
    bunker link). mode 'count': distinct buildings occupied by the seat at some sample in the window >= min;
    mode 'share': percent of (sample x building) occupied >= min_share."""
    tags = _tags(p)
    col = p.get('col', 'cargo')
    lo = run.setup + p.get('from', 0)
    hi = run.setup + p['to'] if 'to' in p else run.final
    occ, tot, ids = 0, 0, set()
    for r in run.track:
        f = int(r['frame'])
        if r['tag'] not in tags or r['state'] != 'alive' or not lo <= f <= hi:
            continue
        tot += 1
        busy = (r[col] not in ('', '-', '0')) and (r['owner'] == _owner(seat) or p.get('any_owner'))
        if busy:
            occ += 1
            ids.add(r['id'])
    if not tot:
        return 'na', None
    if p.get('mode', 'count') == 'count':
        return _cmp(len(ids), p), len(ids)
    share = 100 * occ / tot
    return ('pass' if share >= p['min_share'] else 'fail'), round(share)


def a_bunker_types(run, seat, p, ctx):
    """Every own unit linked into a tank bunker (track `bunker` column) is one of `allowed`; value = bad types."""
    bad, n = set(), 0
    for r in run.track:
        if r['owner'] == _owner(seat) and r['bunker'] not in ('', '-') and r['type'] not in ('NATBNK',):
            n += 1
            if r['type'] not in p['allowed']:
                bad.add(r['type'])
    if not n:
        return 'na', 0
    return ('pass' if not bad else 'fail'), ','.join(sorted(bad)) or 0


def exchange_ratio(own, enemy):
    """Value traded, with a 500-credit prior on each side. No losses give no evidence."""
    if not (own or enemy):
        return None
    return (enemy + 500) / (own + 500)


def a_exch_ratio(run, seat, p, ctx):
    me, op = run.house_last(seat), run.house_last(2 if seat == 1 else 1)
    r = exchange_ratio(float(me['lost_value']), float(op['lost_value']))
    if r is None:
        return 'na', None
    return ('pass' if r >= p['min'] else 'fail'), round(r, 2)


def a_survive(run, seat, p, ctx):
    tags = _tags(p)
    n = sum(run.n(t) for t in tags)
    if not n:
        return 'na', None
    lost = sum(len(run.lost[t]) for t in tags)
    v = 1 - min(1.0, lost / n)
    return ('pass' if v >= p['min'] else 'fail'), round(v, 2)


def a_kill_by(run, seat, p, ctx):
    """frac percent of `tag` lost by `by` frames after setup."""
    f = run.frame_kill(p['tag'], p.get('frac', 100))
    if run.n(p['tag']) == 0:
        return 'na', None
    if f is None:
        return 'fail', None
    return ('pass' if f - run.setup <= p['by'] else 'fail'), f - run.setup


def _first_within(run, tags, anchor, r, owner=None, frames=None):
    for f in frames if frames is not None else run.samples:
        anc = _anchor(run, f, anchor)
        if anc and any(_d(u, a) <= r for u in _alive(run, f, tags, owner) for a in anc):
            return f
    return None


def a_first_near(run, seat, p, ctx):
    """`tag(s)` reach within r of `a` before they reach `b`."""
    tags = _tags(p)
    fa = _first_within(run, tags, p['a'], p['r'], frames=_win(run, p))
    fb = _first_within(run, tags, p['b'], p.get('rb', p['r']), frames=_win(run, p))
    if fa is None and fb is None:
        return 'na', None
    if fa is None:
        return 'fail', None
    return ('pass' if fb is None or fa <= fb else 'fail'), (fa - fb) if fb is not None else fa - run.setup


def a_arrive_spread(run, seat, p, ctx):
    """Per unit of `tag`, the first sample within r of `target`; the spread (frames) between the first arrival and
    the arrival of q percent of the units <= max."""
    tags = _tags(p)
    first = {}
    for f in run.samples:
        anc = _anchor(run, f, p['target'])
        if not anc:
            continue
        for i, (t, x, y, _, _) in run.pos.get(f, {}).items():
            if t in tags and i not in first and any(_d((x, y), a) <= p['r'] for a in anc):
                first[i] = f
    n = sum(run.n(t) for t in tags)
    if not first or not n:
        return 'na', None
    fs = sorted(first.values())
    k = math.ceil(n * p.get('q', 80) / 100)
    if len(fs) < k:
        return 'fail', f'{len(fs)}/{n}'
    spread = fs[k - 1] - fs[0]
    return ('pass' if spread <= p['max'] else 'fail'), spread


def a_arrive_gap(run, seat, p, ctx):
    """First arrival of tag `a` and of tag `b` within r of target: |gap| <= max."""
    fa = _first_within(run, _tags({'t': p['a']}, 't'), p['target'], p['r'])
    fb = _first_within(run, _tags({'t': p['b']}, 't'), p['target'], p.get('rb', p['r']))
    if fa is None or fb is None:
        return 'na', None if fa is None and fb is None else ('a' if fa is None else 'b') + '_never'
    return ('pass' if abs(fa - fb) <= p['max'] else 'fail'), fa - fb


def a_launch_spread(run, seat, p, ctx):
    """Per unit of `tag`: first sample it is more than r cells from where it started; spread between the first and
    the q-percent launch <= max (group take-off)."""
    tags = _tags(p)
    start, gone = {}, {}
    for f in run.samples:
        for i, (t, x, y, _, _) in run.pos.get(f, {}).items():
            if t not in tags:
                continue
            if i not in start:
                start[i] = (x, y)
            elif i not in gone and _d((x, y), start[i]) > p['r']:
                gone[i] = f
    if not gone:
        return 'na', None
    fs = sorted(gone.values())
    k = min(len(start), math.ceil(len(start) * p.get('q', 75) / 100))
    if len(fs) < k:
        return 'fail', f'{len(fs)}/{len(start)}'
    spread = fs[k - 1] - fs[0]
    return ('pass' if spread <= p['max'] else 'fail'), spread


def a_hp_gain(run, seat, p, ctx):
    """Units of `tag` whose hp rose by >= gain percent of their first-sample hp at some later sample: count >= min."""
    first, best = {}, {}
    for r in run.track:
        if r['tag'] not in _tags(p) or r['state'] != 'alive' or r['hp'] in ('', '-'):
            continue
        hp = int(r['hp'])
        first.setdefault(r['id'], hp)
        best[r['id']] = max(best.get(r['id'], hp), hp)
    if not first:
        return 'na', None
    n = sum(1 for i in first if best[i] >= first[i] * (100 + p.get('gain', 20)) / 100)
    return _cmp(n, p), n


def a_no_hit_before(run, seat, p, ctx):
    """`tag` keeps its first-sample hp until `until` frames after setup (not attacked while it did nothing)."""
    lim = run.setup + p['until']
    first, hit = {}, 0
    for r in run.track:
        if r['tag'] != p['tag'] or r['hp'] in ('', '-'):
            continue
        f = int(r['frame'])
        first.setdefault(r['id'], int(r['hp']))
        if f <= lim and (int(r['hp']) < first[r['id']] or r['state'] != 'alive'):
            hit += 1
    if not first:
        return 'na', None
    return ('pass' if hit == 0 else 'fail'), hit


def a_dmg_first(run, seat, p, ctx):
    """The first hp drop among tag `a` comes no later than the first among tag `b`."""
    def first_drop(tag):
        start = {}
        for r in run.track:
            if r['tag'] != tag or r['hp'] in ('', '-'):
                continue
            hp = int(r['hp'])
            start.setdefault(r['id'], hp)
            if hp < start[r['id']] or r['state'] != 'alive':
                return int(r['frame'])
        return None
    fa, fb = first_drop(p['a']), first_drop(p['b'])
    if fa is None and fb is None:
        return 'na', None
    if fa is None:
        return 'fail', None
    return ('pass' if fb is None or fa <= fb else 'fail'), (fa - fb) if fb is not None else 0


def a_ttk_near(run, seat, p, ctx):
    """For units of `tag`: frames from first coming within r of `anchor` to death; the worst <= max."""
    ids = set().union(*(run.ids.get(t, set()) for t in _tags(p)))
    death = {e['id']: int(e['frame']) for e in run.events if e['id'] in ids and e['event'] == 'death'}
    near = {}
    for f in run.samples:
        anc = _anchor(run, f, p['anchor'])
        for i, (t, x, y, _, _) in run.pos.get(f, {}).items():
            if i in ids and i not in near and any(_d((x, y), a) <= p['r'] for a in anc):
                near[i] = f
    if not near:
        return 'na', None
    worst = 0
    for i, f in near.items():
        worst = max(worst, (death[i] - f) if i in death else run.final - f + 1)
    return ('pass' if worst <= p['max'] else 'fail'), worst


def a_recall(run, seat, p, ctx):
    """When `trigger` (enemy tag) first comes within R of home: the mean distance of `tag` to home drops by >= drop
    cells within `window` frames (the army comes back)."""
    home = run.starts.get(seat)
    if not home:
        return 'na', None
    trig = _first_within(run, _tags({'t': p['trigger']}, 't'), f'home{seat}', p['R'])
    if trig is None:
        return 'na', None
    def mean_d(f):
        us = _alive(run, f, _tags(p), _owner(seat))
        return sum(_d(u, home) for u in us) / len(us) if us else None
    d0 = mean_d(trig)
    if d0 is None or d0 <= p.get('far', 20):
        return 'na', round(d0) if d0 else None
    best = d0
    for f in run.samples:
        if trig < f <= trig + p['window']:
            v = mean_d(f)
            if v is not None:
                best = min(best, v)
    return ('pass' if d0 - best >= p['drop'] else 'fail'), round(d0 - best)


def a_pull_back(run, seat, p, ctx):
    """Units of `tag` that, after first coming within r of an alive `enemy`, are later (within window) at least
    `back` cells farther from the nearest enemy: share >= min_share."""
    ids = set().union(*(run.ids.get(t, set()) for t in _tags(p)))
    en_tags = _tags(p, 'enemy')
    contact = {}
    backed = set()
    for f in run.samples:
        en = _alive(run, f, en_tags)
        if not en:
            continue
        for i, (t, x, y, _, _) in run.pos.get(f, {}).items():
            if i not in ids:
                continue
            dm = min(_d((x, y), e) for e in en)
            if i not in contact:
                if dm <= p['r']:
                    contact[i] = (f, dm)
            elif f - contact[i][0] <= p['window'] and dm >= contact[i][1] + p['back']:
                backed.add(i)
    if not contact:
        return 'na', None
    share = 100 * len(backed) / len(contact)
    return ('pass' if share >= p['min_share'] else 'fail'), round(share)


def a_gives_up(run, seat, p, ctx):
    """In the last `tail` percent of samples, the share of `tag` within r of `target` <= max_share (left a hopeless
    siege). na when the target died."""
    if run.n(p['target']) and run.kill_frac(p['target']) == 1:
        return 'na', 'killed'
    fs = run.samples[int(len(run.samples) * (1 - p.get('tail', 30) / 100)):]
    near = tot = 0
    for f in fs:
        anc = _anchor(run, f, p['target'])
        for u in _alive(run, f, _tags(p)):
            tot += 1
            near += any(_d(u, a) <= p['r'] for a in anc)
    if not tot:
        return 'na', None
    share = 100 * near / tot
    return ('pass' if share <= p['max_share'] else 'fail'), round(share)


def a_birth_near(run, seat, p, ctx):
    """Own births of `types` (or all units): share born within r of anchor >= min_share (forward production)."""
    types = set(p['types']) if 'types' in p else None
    n = k = 0
    for e in run.events:
        if e['event'] != 'birth' or e['owner'] != _owner(seat) or (types and e['type'] not in types):
            continue
        if e['cell'] in ('', '-'):
            continue
        x, y = map(int, e['cell'].split(','))
        f = int(e['frame'])
        anc = _anchor(run, max([s for s in run.samples if s <= f] or [run.samples[0]]), p['anchor'])
        n += 1
        k += any(_d((x, y), a) <= p['r'] for a in anc)
    if not n:
        return 'na', 0
    share = 100 * k / n
    return ('pass' if share >= p['min_share'] else 'fail'), round(share)


def a_lonely_deaths(run, seat, p, ctx):
    """Own deaths with no enemy-owned object within r at the previous sample (friendly fire suspects) <= max."""
    me = _owner(seat)
    n = 0
    for e in run.events:
        if e['event'] != 'death' or e['owner'] != me or e['cell'] in ('', '-'):
            continue
        x, y = map(int, e['cell'].split(','))
        f = int(e['frame'])
        prev = max([s for s in run.samples if s <= f] or [run.samples[0]])
        en = [(ex, ey) for (_, ex, ey, _, o) in run.pos.get(prev, {}).values() if o != me]
        if not any(_d((x, y), q) <= p['r'] for q in en):
            n += 1
    return _cmp(n, p), n


def a_infil_order(run, seat, p, ctx):
    """Infiltrations (`gone` of the seat's `type` units): the building tag nearest to where each one vanished; the
    first must be the highest-priority tag present in `order`, and no tag twice. value = the sequence."""
    seq = []
    me = _owner(seat)
    for e in run.events:
        if e['event'] != 'gone' or e['owner'] != me or e['type'] != p['type']:
            continue
        x, y = map(int, e['cell'].split(','))
        f = int(e['frame'])
        prev = max([s for s in run.samples if s <= f] or [run.samples[0]])
        best = None
        for (t, bx, by, _, _) in run.pos.get(prev, {}).values():
            if t in p['order'] and (best is None or _d((x, y), (bx, by)) < best[0]):
                best = (_d((x, y), (bx, by)), t)
        if best and best[0] <= 4:
            seq.append(best[1])
    if not seq:
        return 'na', ''
    present = [t for t in p['order'] if run.n(t)]
    ok = seq[0] == present[0] and len(seq) == len(set(seq))
    return ('pass' if ok else 'fail'), '>'.join(seq)


def a_mbt_home(run, seat, p, ctx):
    """When `trigger` first comes within R of home: count of own `types` within r of home >= min."""
    trig = _first_within(run, _tags({'t': p['trigger']}, 't'), f'home{seat}', p['R'])
    if trig is None:
        return 'na', None
    home = run.starts.get(seat)
    n = sum(1 for (t, x, y, ty, o) in run.pos.get(trig, {}).values()
            if o == _owner(seat) and ty in p['types'] and _d((x, y), home) <= p['r'])
    return _cmp(n, p), n


def a_sw_contact(run, seat, p, ctx):
    """First own superweapon launch within `within` frames of the army's first coming within r of `target`."""
    fl = min((int(e['frame']) for e in run.events if e['event'] == 'sw_launch' and e['owner'] == _owner(seat)), default=None)
    fc = _first_within(run, _tags({'t': p['army']}, 't'), p['target'], p['r'])
    if fl is None or fc is None:
        return 'na', None if fl is None and fc is None else ('no_launch' if fl is None else 'no_contact')
    return ('pass' if abs(fl - fc) <= p['within'] else 'fail'), fl - fc


def a_visits(run, seat, p, ctx):
    """Separate visits of `tag` within r of `target` (a new one after >= gap frames with nobody there) >= min."""
    tags = _tags(p)
    n, last_in = 0, None
    for f in run.samples:
        anc = _anchor(run, f, p['target'])
        inside = bool(anc) and any(_d(u, a) <= p['r'] for u in _alive(run, f, tags) for a in anc)
        if inside:
            if last_in is None or f - last_in >= p['gap']:
                n += 1
            last_in = f
    return _cmp(n, p), n


def a_first_near_pair(run, seat, p, ctx):
    """Tag `a` comes within r of `target` no later than tag `b`."""
    fa = _first_within(run, _tags({'t': p['a']}, 't'), p['target'], p['r'])
    fb = _first_within(run, _tags({'t': p['b']}, 't'), p['target'], p['r'])
    if fa is None and fb is None:
        return 'na', None
    if fa is None:
        return 'fail', None
    return ('pass' if fb is None or fa <= fb else 'fail'), (fa - fb) if fb is not None else 0


def a_deployed(run, seat, p, ctx):
    """Distinct units of `tag` seen in a deploy mission (Unload/Deploy/Sleep after Unload) or changing type."""
    seen, first_type = set(), {}
    for r in run.track:
        if r['tag'] not in _tags(p) or r['state'] != 'alive':
            continue
        first_type.setdefault(r['id'], r['type'])
        if r['mission'] in ('Unload', 'Deploy') or r['type'] != first_type[r['id']]:
            seen.add(r['id'])
    if not first_type:
        return 'na', None
    return _cmp(len(seen), p), len(seen)


def a_occupy_order(run, seat, p, ctx):
    """Building `a` gets the seat's occupants before building `b` (b never = pass)."""
    def first(tag):
        for r in run.track:
            if r['tag'] == tag and r['owner'] == _owner(seat) and r['cargo'] not in ('', '-', '0'):
                return int(r['frame'])
        return None
    fa, fb = first(p['a']), first(p['b'])
    if fa is None and fb is None:
        return 'na', None
    if fa is None:
        return 'fail', None
    return ('pass' if fb is None or fa <= fb else 'fail'), (fa - fb) if fb is not None else 0


def a_money(run, seat, p, ctx):
    """Metric only: the last money of scenario seat p['seat']."""
    h = run.house_last(p['seat'])
    return 'pass', int(float(h['money'])) if h else None


def a_no_dither_v(run, seat, p, ctx):
    """Metric only: the worst back-and-forth count of post_scn's no_dither."""
    import post_scn
    st, v = post_scn.a_no_dither(run, seat, dict(p, max_rev=10 ** 6), ctx)
    return 'pass', v


ASSERTS_COMBAT = {
    'sw_contact': a_sw_contact, 'visits': a_visits, 'first_near_pair': a_first_near_pair, 'deployed': a_deployed,
    'occupy_order': a_occupy_order, 'money': a_money, 'no_dither_v': a_no_dither_v,
    'events': a_events, 'event_order': a_event_order, 'log_count': a_log_count, 'log_kv': a_log_kv,
    'stays_near': a_stays_near, 'keep_away': a_keep_away, 'occupy': a_occupy, 'bunker_types': a_bunker_types,
    'exch_ratio': a_exch_ratio, 'survive': a_survive, 'kill_by': a_kill_by, 'first_near': a_first_near,
    'arrive_spread': a_arrive_spread, 'arrive_gap': a_arrive_gap, 'launch_spread': a_launch_spread,
    'hp_gain': a_hp_gain, 'no_hit_before': a_no_hit_before, 'dmg_first': a_dmg_first, 'ttk_near': a_ttk_near,
    'recall': a_recall, 'pull_back': a_pull_back, 'gives_up': a_gives_up, 'birth_near': a_birth_near,
    'lonely_deaths': a_lonely_deaths, 'infil_order': a_infil_order, 'mbt_home': a_mbt_home,
}
