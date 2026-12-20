"""E/J lanes (economy, production, building, placement) of the M2 scenario curriculum: extra reward terms, behaviour
assertions and A/B metrics, registered into post_scn.py (TERMS, ASSERTS) and run after it (`ab_metrics`).

    python3 post_econ.py <batch>       rewrite ab_metrics.tsv of a batch post_scn.py already processed

Family specs (families_econ.py) carry `metrics`: [(name, kind, params)], one number per run, compared arm - base in
ab_metrics.tsv; `asserts` use the kinds below. Frames in params are offsets from the setup frame.
Types are classified from the retail rules specified by RULES_INI.
"""
import csv, json, math, os, re, statistics, sys
from collections import defaultdict

R = os.path.dirname(os.path.abspath(__file__))
RULES = os.getenv('RULES_INI', 'rulesmd.ini')
DEAD = {'death', 'gone', 'sold'}


def _rules():
    secs, sec = {}, None
    for line in open(RULES, encoding='latin1'):
        line = line.split(';')[0].strip()
        m = re.match(r'\[(.+)\]', line)
        if m:
            sec = m.group(1)
            secs.setdefault(sec, {})
        elif '=' in line and sec:
            k, v = line.split('=', 1)
            secs[sec][k.strip()] = v.strip()
    return secs


_R = _rules()
CAT = {}
for _kind, _sec in (('building', 'BuildingTypes'), ('vehicle', 'VehicleTypes'), ('infantry', 'InfantryTypes'),
                    ('aircraft', 'AircraftTypes')):
    for _t in _R.get(_sec, {}).values():
        CAT.setdefault(_t, _kind)


def cost(t):
    try:
        return int(_R.get(t, {}).get('Cost', '0'))
    except ValueError:
        return 0


def power(t):
    try:
        return int(_R.get(t, {}).get('Power', '0'))
    except ValueError:
        return 0


def is_wall(t):
    return _R.get(t, {}).get('Wall', 'no').lower().startswith('y')


def naval(t):
    return _R.get(t, {}).get('Naval', 'no').lower().startswith('y')


# Role groups the assertions name (all three sides).
GROUPS = {
    'power': {'GAPOWR', 'NAPOWR', 'YAPOWR', 'NANRCT'},
    'refinery': {'GAREFN', 'NAREFN', 'YAREFN'},
    'barracks': {'GAPILE', 'NAHAND', 'YABRCK'},
    'warfactory': {'GAWEAP', 'NAWEAP', 'YAWEAP'},
    'yard': {'GACNST', 'NACNST', 'YACNST'},
    'mcv': {'AMCV', 'SMCV', 'PCV'},
    'navalyard': {'GAYARD', 'NAYARD', 'YAYARD'},
    'depot': {'GADEPT', 'NADEPT'},
    'lab': {'GATECH', 'NATECH', 'YATECH'},
    'radar': {'GAAIRC', 'NARADR', 'NAPSIS'},
    'tech': {'GATECH', 'NATECH', 'YATECH', 'GAAIRC', 'NARADR', 'NAPSIS', 'NANRCT', 'NAMISL', 'GAWEAT', 'NAIRON',
             'GACSPH', 'YAGNTC', 'YAPPET'},
    'key': {'GACNST', 'NACNST', 'YACNST', 'GAWEAP', 'NAWEAP', 'YAWEAP', 'GAREFN', 'NAREFN', 'YAREFN', 'GATECH',
            'NATECH', 'YATECH', 'NANRCT', 'GAPILE', 'NAHAND', 'YABRCK'},
    'harvester': {'CMIN', 'HARV', 'SMIN'},
    'aa_only': {'HTK', 'HYD', 'FLAKT', 'NAFLAK', 'NASAM', 'AEGIS'},
    'gap': {'GAGAP'},
    'ship': {t for t, k in CAT.items() if k == 'vehicle' and naval(t)},
    'gi': {'GGI'},
    'cheap_inf': {'E1', 'E2', 'DOG', 'ADOG', 'INIT'},
}


def types_of(spec):
    """A type list: role group names and/or type names."""
    if spec is None:
        return None
    out = set()
    for x in ([spec] if isinstance(spec, str) else spec):
        out |= GROUPS.get(x, {x})
    return out


# ------------------------------------------------------------------------------------------------ run views
def cut(run, seat=1):
    """The last frame the seat's bot ran (absolute): its last log line when its module stopped (log bot over the
    operation budget, native AI took over), else the final frame. E/J readings stop there."""
    c = getattr(run, '_econ_cut', None)
    if c is None:
        c = run.final
        if any(m[0] == f'Bot({seat})' and m[1] != 'running' for m in run.modules):
            key = f'(seat {seat + 1}):'
            for line in open(f'{run.out}/bot.log'):
                if key in line:
                    c = int(line.split('tick=')[1].split()[0])
        run._econ_cut = c
    return c


def owner(seat):
    return f'Computer{seat}'


def births(run, seat, types=None, kind=None):
    """[(frame_rel, type, (x, y), id)] of new objects of the seat (walls excluded)."""
    out = []
    for e in run.events:
        if e['event'] != 'birth' or e['owner'] != owner(seat) or is_wall(e['type']) or int(e['frame']) > cut(run, seat):
            continue
        if types is not None and e['type'] not in types:
            continue
        if kind is not None and CAT.get(e['type']) != kind:
            continue
        x, y = (int(v) for v in e['cell'].split(',')) if ',' in e['cell'] else (None, None)
        out.append((int(e['frame']) - run.setup, e['type'], (x, y), e['id']))
    return out


def events_of(run, seat, ev, types=None):
    return [(int(e['frame']) - run.setup, e['type'], e['id']) for e in run.events
            if e['event'] == ev and e['owner'] == owner(seat) and (types is None or e['type'] in types)
            and int(e['frame']) <= cut(run, seat)]


def alive_at(run, frame, seat=None, types=None):
    """[(type, x, y, id)] alive at sample `frame` (absolute), from track (needs `track house N`)."""
    out = []
    for i, (t, x, y, ty, o) in run.pos.get(frame, {}).items():
        if (seat is None or o == owner(seat)) and (types is None or ty in types):
            out.append((ty, x, y, i))
    return out


def house_rows(run, seat):
    return [r for r in run.houses if r['seat'] == str(seat) and int(r['frame']) <= cut(run, seat)]


def last_sample(run, seat=1):
    return max([f for f in run.samples if f <= cut(run, seat)] or run.samples[:1] or [0])


def low_power_frames(run, seat):
    """Frames (sampled) with the seat's building power sum below 0 (output not scaled by health)."""
    n, last = 0, None
    for f in [f for f in run.samples if f <= cut(run, seat)]:
        tot = sum(power(t) for (t, _, _, _) in alive_at(run, f, seat) if CAT.get(t) == 'building')
        if last is not None and tot < 0:
            n += f - last
        last = f
    return n


def decisions(run, seat):
    path = f'{run.out}/decisions.jsonl'
    if not os.path.exists(path):
        return []
    key = f'L{seat + 1}'
    return [d for d in map(json.loads, open(path)) if d.get('seat') == key]


def picks(run, seat, fam):
    """[(t_rel, act)] of the seat's decisions in `fam` whose selected candidate is not save/hold."""
    out = []
    for d in decisions(run, seat):
        for c in d.get('cands', []):
            if c.get('fam') == fam and c.get('sel') == 1:
                act = (c.get('cx') or {}).get('act')
                if act not in (None, 'save', 'hold'):
                    out.append((d['t'] - run.setup, act))
    return out


def cand_acts(run, seat, fam):
    acts = set()
    for d in decisions(run, seat):
        for c in d.get('cands', []):
            if c.get('fam') == fam:
                acts.add((c.get('cx') or {}).get('act'))
    return acts


def dist(a, b):
    return math.hypot(a[0] - b[0], a[1] - b[1])


def tag_cells(run, tag):
    """First-sample cells of a tag's objects."""
    f = run.samples[0] if run.samples else 0
    return [(x, y) for i, (t, x, y, _, _) in run.pos.get(f, {}).items() if t == tag]


def setup_cells(run, seat, types):
    """Cells of spawned objects from run.txt setup lines (`spawn ComputerN TYPE ... id@x,y`)."""
    out = []
    for line in open(f'{run.out}/run.txt'):
        p = line.rstrip('\n').split('\t')
        if len(p) >= 4 and p[0] == 'setup' and p[2].startswith(f'spawn {owner(seat)} '):
            ty = p[2].split()[2]
            if ty in types:
                for tok in p[3].split():
                    if '@' in tok:
                        x, y = tok.split('@')[1].split(',')
                        out.append((int(x), int(y)))
    return out


# ------------------------------------------------------------------------------------------------ terms
def t_money_gain(run, seat, tag):
    rows = house_rows(run, seat)
    if not rows:
        return None
    gain = float(rows[-1]['money']) - float(rows[0]['money'])
    spent = sum(cost(t) for (_, t, _, _) in births(run, seat) if t not in GROUPS['harvester'])
    return math.tanh((gain + spent) / 5000)


def t_built(run, seat, tag):
    """tag = role group: 1 when one was born (rebuilt / bought)."""
    return 1.0 if births(run, seat, types_of(tag)) else 0.0


def t_power_ok(run, seat, tag):
    span = (last_sample(run, seat) - run.samples[0]) if run.samples else 0
    return 1 - low_power_frames(run, seat) / span if span else None


def t_units_made(run, seat, tag):
    v = sum(cost(t) for (_, t, _, _) in births(run, seat) if CAT.get(t) in ('vehicle', 'infantry', 'aircraft')
            and t not in GROUPS['harvester'] | GROUPS['mcv'])
    return math.tanh(v / 6000)


def t_bld_value(run, seat, tag):
    last = last_sample(run, seat)
    v = sum(cost(t) for (t, _, _, _) in alive_at(run, last, seat) if CAT.get(t) == 'building')
    return math.tanh(v / 15000)


def t_alive(run, seat, tag):
    """Share of the seat's objects of role group `tag` alive at the end (by count at the first sample)."""
    ty = types_of(tag)
    first, last = run.samples[0], last_sample(run, seat)
    n0 = len(alive_at(run, first, seat, ty))
    n1 = len(alive_at(run, last, seat, ty))
    return None if not n0 and not n1 else min(1.0, n1 / max(n0, 1))


TERMS = {'money_gain': t_money_gain, 'built': t_built, 'power_ok': t_power_ok, 'units_made': t_units_made,
         'bld_value': t_bld_value, 'alive': t_alive}


# ------------------------------------------------------------------------------------------------ metrics
def metric(run, seat, kind, p):
    if kind == 'money_end':
        rows = house_rows(run, seat)
        return float(rows[-1]['money']) if rows else None
    if kind == 'money_min':
        rows = house_rows(run, seat)
        return min(float(r['money']) for r in rows) if rows else None
    if kind == 'income':
        rows = house_rows(run, seat)
        if not rows:
            return None
        spent = sum(cost(t) for (_, t, _, _) in births(run, seat) if t not in GROUPS['harvester'])
        return float(rows[-1]['money']) - float(rows[0]['money']) + spent
    if kind == 'lost_own':
        rows = house_rows(run, seat)
        return float(rows[-1]['lost_value']) if rows else None
    if kind == 'lost_enemy':
        rows = house_rows(run, seat)
        return float(rows[-1]['enemy_lost_value']) if rows else None
    if kind == 'born':
        b = births(run, seat, types_of(p.get('types')), p.get('kind'))
        if p.get('within') is not None:
            b = [x for x in b if x[0] <= p['within']]
        return len(b) if not p.get('value') else sum(cost(t) for (_, t, _, _) in b)
    if kind == 'first_born':
        b = births(run, seat, types_of(p.get('types')), p.get('kind'))
        return min(x[0] for x in b) if b else None
    if kind == 'lowpower_frames':
        return low_power_frames(run, seat)
    if kind == 'alive_end':
        last = last_sample(run, seat)
        return len(alive_at(run, last, seat, types_of(p.get('types'))))
    if kind == 'bld_value_end':
        last = last_sample(run, seat)
        return sum(cost(t) for (t, _, _, _) in alive_at(run, last, seat) if CAT.get(t) == 'building')
    if kind == 'sold':
        return len(events_of(run, seat, 'sold', types_of(p.get('types'))))
    if kind == 'deploy_frame':
        d = events_of(run, seat, 'deploy')
        return min(x[0] for x in d) if d else None
    if kind == 'tag_lost':
        return len(run.lost.get(p['tag'], []))
    if kind == 'born_died':
        ids = {i for (_, _, _, i) in births(run, seat, types_of(p.get('types')))}
        return sum(1 for e in run.events if e['id'] in ids and e['event'] == 'death')
    if kind == 'stuck':
        return stuck_vehicles(run, seat, p)[0]
    if kind == 'pick_frame':
        ps = picks(run, seat, p['fam']) or fam_opens(run, seat, p['fam'])
        return ps[0][0] if ps else None
    if kind == 'log_last':
        return log_last(run, seat, p['rec'], p['key'])
    if kind == 'nth_born':
        b = births(run, seat, types_of(p.get('types')))
        return b[p['n'] - 1][0] if len(b) >= p['n'] else None
    if kind == 'min_gap':
        return min_gap(run, seat, types_of(p.get('types', 'key')))
    if kind == 'captured':
        return sum(1 for e in run.events if e['event'] == 'owner' and e['detail'] == owner(seat))
    raise ValueError(kind)


def stuck_vehicles(run, seat, p):
    stuck, n = 0, 0
    for (t, ty, cell, i) in births(run, seat, kind='vehicle'):
        if cell[0] is None or ty in GROUPS['harvester'] | GROUPS['mcv']:
            continue
        if t + run.setup + p.get('within', 450) > run.final:
            continue
        n += 1
        moved = False
        for f in run.samples:
            if t + run.setup < f <= t + run.setup + p.get('within', 450):
                pos = run.pos.get(f, {}).get(i)
                if pos and dist((pos[1], pos[2]), cell) >= p.get('d', 3):
                    moved = True
                    break
        stuck += not moved
    return stuck, n


def fam_opens(run, seat, fam):
    """[(t_rel, fam)] of the seat's `oo` (operation opened) log records of `fam`."""
    out = []
    key = f'(seat {seat + 1}): SC1 oo '
    for line in open(f'{run.out}/bot.log'):
        if key in line and f' fam={fam} ' in line + ' ':
            t = int(line.split('tick=')[1].split()[0])
            out.append((t - run.setup, fam))
    return out


def log_last(run, seat, rec, k):
    """The last `SC <rec> ... <k>=<v>` value of the seat (status lines every 900 frames)."""
    v = None
    key = f'(seat {seat + 1}): SC {rec} '
    for line in open(f'{run.out}/bot.log'):
        if key in line:
            for tok in line.split():
                if tok.startswith(k + '='):
                    try:
                        v = int(tok.split('=', 1)[1])
                    except ValueError:
                        pass
    return v


# artmd.ini Foundation for GROUPS['key']. Coordinates are the top-left tile.
FOUNDATION = {
    'GACNST': (4, 4), 'NACNST': (4, 4), 'YACNST': (4, 4), 'NANRCT': (4, 4),
    'GAWEAP': (5, 3), 'NAWEAP': (5, 3), 'YAWEAP': (5, 3),
    'GAREFN': (4, 3), 'NAREFN': (4, 3), 'YAREFN': (2, 2),
    'GATECH': (3, 2), 'NATECH': (3, 3), 'YATECH': (3, 2),
    'GAPILE': (3, 2), 'NAHAND': (2, 2), 'YABRCK': (2, 3),
}


def edge_gap(a, b):
    ta, x, y = a
    tb, u, v = b
    w, h = FOUNDATION[ta]
    r, s = FOUNDATION[tb]
    return math.hypot(max(0, u - x - w, x - u - r), max(0, v - y - h, y - v - s))


def min_gap(run, seat, ty):
    gaps = []
    for t, name, cell, i in births(run, seat, ty, kind='building'):
        if cell[0] is None:
            continue
        f = max([s for s in run.samples if s <= min(t + run.setup + 60, cut(run, seat))]
                or [run.samples[0]])
        gaps.extend(edge_gap((name, *cell), (tt, x, y))
                    for tt, x, y, j in alive_at(run, f, seat, ty) if j != i)
    return round(min(gaps), 1) if gaps else None


def a_first_pick(run, seat, p, ctx):
    """The first selected pick in fam (not save/hold) within `within` frames is one of `acts`."""
    ps = [x for x in picks(run, seat, p.get('fam', 'prod_bld')) if x[0] >= p.get('after', 0)]
    if not ps:
        return 'fail', None
    t, act = ps[0]
    if p.get('within') is not None and t > p['within']:
        return 'fail', f'{act}@{t}'
    return ('pass' if act in p['acts'] else 'fail'), f'{act}@{t}'


def a_first_born(run, seat, p, ctx):
    """The first non-wall building born is in `types`."""
    ex = types_of(p.get('exclude')) or set()
    b = [x for x in births(run, seat, kind=p.get('kind', 'building')) if x[1] not in ex]
    if not b:
        return 'fail', None
    t, ty, _, _ = b[0]
    return ('pass' if ty in types_of(p['types']) else 'fail'), f'{ty}@{t}'


def a_born_within(run, seat, p, ctx):
    b = [x for x in births(run, seat, types_of(p['types'])) if x[0] <= p.get('within', 10 ** 9)]
    n = p.get('n', 1)
    return ('pass' if len(b) >= n else 'fail'), (b[n - 1][0] if len(b) >= n else len(b))


def a_born_none(run, seat, p, ctx):
    b = births(run, seat, types_of(p['types']))
    return ('pass' if not b else 'fail'), len(b)


def a_share_max(run, seat, p, ctx):
    """Of the units born of `of` (or of kind `of_kind`), the share in `types` is at most max_pct."""
    pool = births(run, seat, types_of(p.get('of')), p.get('of_kind'))
    if len(pool) < p.get('min_n', 3):
        return 'na', len(pool)
    k = sum(1 for x in pool if x[1] in types_of(p['types']))
    share = 100 * k / len(pool)
    return ('pass' if share <= p['max_pct'] else 'fail'), round(share)


def a_not_sold(run, seat, p, ctx):
    s = events_of(run, seat, 'sold', types_of(p['types']))
    return ('pass' if not s else 'fail'), len(s)


def a_money_nonneg(run, seat, p, ctx):
    m = min(float(r['money']) for r in house_rows(run, seat))
    return ('pass' if m >= 0 else 'fail'), m


def a_moved_site(run, seat, p, ctx):
    """The first rebuilt `types` building stands >= min_dist from every cell it was lost at, and >= r_enemy from
    every alive enemy object tagged `enemy` (at the sample before its birth)."""
    lost_at = setup_cells(run, seat, types_of(p['types']))
    b = births(run, seat, types_of(p['types']))
    nth = p.get('nth', 1)
    if len(b) < nth:
        return 'fail', f'rebuilt {len(b)}'
    t, ty, cell, _ = b[nth - 1]
    if cell[0] is None:
        return 'na', None
    d0 = min((dist(cell, c) for c in lost_at), default=99)
    f = max([s for s in run.samples if s <= t + run.setup] or [run.samples[0]])
    en = [(x, y) for (tg, x, y, _, _) in run.pos.get(f, {}).values() if tg == p.get('enemy')]
    de = min((dist(cell, e) for e in en), default=99)
    ok = d0 >= p.get('min_dist', 4) and de >= p.get('r_enemy', 0)
    return ('pass' if ok else 'fail'), f'd_orig={d0:.0f},d_enemy={de:.0f}'


def a_deployed_within(run, seat, p, ctx):
    d = [x for x in events_of(run, seat, 'deploy') if x[0] <= p.get('within', 10 ** 9)]
    return ('pass' if d else 'fail'), (d[0][0] if d else None)


def a_parallel(run, seat, p, ctx):
    """While the `a` units (ships) were being born, some `b` units (vehicles) were born too: between the first and
    the last `a` birth (widened by `pad` frames) at least one `b` birth."""
    a = [x[0] for x in births(run, seat, types_of(p['a']))]
    b = [x[0] for x in births(run, seat, types_of(p['b']))]
    if len(a) < 1:
        return 'na', 0
    lo, hi = min(a) - p.get('pad', 600), max(a)
    k = sum(1 for f in b if lo <= f <= hi)
    return ('pass' if k >= 1 else 'fail'), k


def a_exit_clear(run, seat, p, ctx):
    """Every vehicle born moves >= d cells from its birth cell within `within` frames (no stuck units)."""
    stuck, n = stuck_vehicles(run, seat, p)
    if not n:
        return 'na', 0
    return ('pass' if stuck == 0 else 'fail'), stuck


def a_spread(run, seat, p, ctx):
    """New `types` buildings stand >= gap cells from every other alive `types` building."""
    ty = types_of(p.get('types', 'key'))
    worst = min_gap(run, seat, ty)
    if worst is None:
        return 'na', None
    return ('pass' if worst >= p['gap'] else 'fail'), worst


def a_behind(run, seat, p, ctx):
    """New `types` buildings are no closer to the enemy start than the yard (projection on the line to it)."""
    me, en = run.starts.get(seat), run.starts.get(2 if seat == 1 else 1)
    if not me or not en:
        return 'na', None
    u = ((en[0] - me[0]) / (dist(me, en) or 1), (en[1] - me[1]) / (dist(me, en) or 1))
    b = births(run, seat, types_of(p.get('types', 'tech')), kind='building')
    if not b:
        return 'na', 0
    worst = max((c[0] - me[0]) * u[0] + (c[1] - me[1]) * u[1] for (_, _, c, _) in b if c[0] is not None)
    return ('pass' if worst <= p.get('slack', 2) else 'fail'), round(worst, 1)


def a_cand_has(run, seat, p, ctx):
    acts = cand_acts(run, seat, p.get('fam', 'prod_bld'))
    return ('pass' if p['act'] in acts else 'fail'), ','.join(sorted(a for a in acts if a))


def a_alive_end(run, seat, p, ctx):
    v = t_alive(run, seat, p['types'])
    return ('na', None) if v is None else (('pass' if v >= p.get('min', 1.0) else 'fail'), round(v, 2))


def a_capability(run, seat, p, ctx):
    """A placeholder for a tactic the bot cannot do yet: na with the missing capability's name."""
    return 'na', p.get('missing')


def a_walled_refinery(run, seat, p, ctx):
    """X-14: when the bot places a refinery where no ore is reachable, the free harvester must not appear (the
    1400 refund) and it must use fewer than `max_walls` wall sections. na while it builds no refinery."""
    refs = births(run, seat, GROUPS['refinery'])
    if not refs:
        return 'na', 'no refinery (capability: walled refinery, E lane)'
    harv = births(run, seat, GROUPS['harvester'])
    walls = sum(1 for e in run.events if e['event'] == 'birth' and e['owner'] == owner(seat) and is_wall(e['type']))
    if harv and not walls:
        return 'na', f'harv={len(harv)}: ore reachable, not a no-ore case'
    ok = not harv and walls < p.get('max_walls', 14)
    return ('pass' if ok else 'fail'), f'harv={len(harv)},walls={walls}'


def a_pick_within(run, seat, p, ctx):
    ps = [x for x in (picks(run, seat, p['fam']) or fam_opens(run, seat, p['fam'])) if x[0] <= p['within']]
    return ('pass' if ps else 'fail'), (ps[0][0] if ps else None)


def a_log_max(run, seat, p, ctx):
    v = log_last(run, seat, p['rec'], p['key'])
    return ('na', None) if v is None else (('pass' if v <= p['max'] else 'fail'), v)


def a_near_ore(run, seat, p, ctx):
    """A new refinery or yard within `within` frames stands within r cells of ore (meta `ore` cells)."""
    ore = [tuple(c) for c in run.meta.get('ore', [])]
    b = [x for x in births(run, seat, types_of(p['types'])) if x[0] <= p['within'] and x[2][0] is not None]
    if not b:
        return 'fail', 'none'
    best = min(min((dist(x[2], o) for o in ore), default=99) for x in b)
    return ('pass' if best <= p['r'] else 'fail'), round(best, 1)


def a_not_sold_tag(run, seat, p, ctx):
    ids = run.ids.get(p['tag'], set())
    n = sum(1 for e in run.events if e['id'] in ids and e['event'] == 'sold')
    return ('pass' if not n else 'fail'), n


def a_min_dist_to(run, seat, p, ctx):
    b = births(run, seat, types_of(p['types']), kind='building')
    if not b:
        return 'na', 0
    to = types_of(p['to']) - types_of(p['types'])
    worst = 99.0
    for (t, _, cell, i) in b:
        f = max([s for s in run.samples if s <= t + run.setup + 60] or [run.samples[0]])
        others = [(x, y) for (tt, x, y, j) in alive_at(run, f, seat, to)]
        if others and cell[0] is not None:
            worst = min(worst, min(dist(cell, o) for o in others))
    return ('pass' if worst >= p['gap'] else 'fail'), round(worst, 1)


def a_mcv_or_yard(run, seat, p, ctx):
    last = last_sample(run, seat)
    have = alive_at(run, last, seat, GROUPS['yard'] | GROUPS['mcv'])
    return ('pass' if have else 'fail'), len(have)


def a_not_packed(run, seat, p, ctx):
    """The yard never turned into an MCV (no MCV of the seat appears)."""
    m = births(run, seat, GROUPS['mcv'])
    return ('pass' if not m else 'fail'), len(m)


ASSERTS = {'pick_within': a_pick_within, 'log_max': a_log_max, 'near_ore': a_near_ore,
           'not_sold_tag': a_not_sold_tag, 'min_dist_to': a_min_dist_to, 'mcv_or_yard': a_mcv_or_yard,
           'not_packed': a_not_packed,
           'first_pick': a_first_pick, 'first_born': a_first_born, 'born_within': a_born_within,
           'born_none': a_born_none, 'share_max': a_share_max, 'not_sold': a_not_sold, 'money_nonneg': a_money_nonneg,
           'moved_site': a_moved_site, 'deployed_within': a_deployed_within, 'parallel': a_parallel,
           'exit_clear': a_exit_clear, 'spread': a_spread, 'behind': a_behind, 'cand_has': a_cand_has,
           'alive_end': a_alive_end, 'capability': a_capability, 'walled_refinery': a_walled_refinery}


# ------------------------------------------------------------------------------------------------ batch
def run_metrics(run, meta, seat=1):
    out = {'bot_cut': cut(run, seat) - run.setup}
    for name, kind, p in meta.get('metrics', []):
        try:
            v = metric(run, seat, kind, p or {})
        except Exception as e:  # a metric must not stop the batch
            v = f'error:{e}'
        out[name] = v
    return out


def ab_metrics(root, res):
    """ab_metrics.tsv: per family, arm and metric, the paired arm - base mean over variants."""
    by = {}
    for r in res:
        if r.get('exit') == '0' and 'metrics' in r:
            by[(r['meta']['family'], r['meta']['variant'], r['meta']['arm'])] = r['metrics']
    rows = defaultdict(lambda: ([], [], []))
    for (fam, v, arm), m in by.items():
        b = by.get((fam, v, 'base'))
        if b is None:
            continue
        for k, x in m.items():
            y = b.get(k)
            if isinstance(x, (int, float)) and isinstance(y, (int, float)):
                bs, xs, ds = rows[(fam, arm, k)]
                bs.append(y); xs.append(x); ds.append(x - y)
    with open(f'{root}/ab_metrics.tsv', 'w') as f:
        f.write('family\tarm\tmetric\tpairs\tbase_mean\tarm_mean\tdiff_mean\n')
        for (fam, arm, k), (bs, xs, ds) in sorted(rows.items()):
            f.write(f'{fam}\t{arm}\t{k}\t{len(ds)}\t{statistics.fmean(bs):.1f}\t{statistics.fmean(xs):.1f}\t'
                    f'{statistics.fmean(ds):.1f}\n')


if __name__ == '__main__':
    root = os.path.join(os.getenv('OUT_DIR', 'out'), 'batches', sys.argv[1])
    res = [json.load(open(line.split('\t')[0][:-4] + '.out/result.json')) for line in open(f'{root}/jobs.tsv')
           if line.strip() and os.path.exists(line.split('\t')[0][:-4] + '.out/result.json')]
    ab_metrics(root, res)
    print(f'{root}/ab_metrics.tsv')
