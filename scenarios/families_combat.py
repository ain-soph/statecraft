"""Attack / defence scenario families (lanes A S I D C G H).
Same contract as families.py (`build(rng, info, arm, bot) -> (Scene, spec)`); registered into families.FAMILIES
(append-only) as FAMILIES_COMBAT. Assertions: asserts_combat.py (+ post_scn's own). Paired A/B readout:
post_combat.py (spec['ab'] = [(arm_a, arm_b)], spec['metrics']).

A/B kinds used here:
  - scripted arms `s_*`: seat 1 is a dummy whose units get fixed `order`s (the tactic on / off as a player would
    do it). They measure whether the tactic pays in the engine, independent of the bot.
  - scene arms `no_*`: the enabling element removed (no depot, no dogs, no forward barracks ...).
  - parameter arms (`scn` keys, params.rs) and family arms (`bot` scn_force / scn_block).
`base` is the log bot as it plays; its asserts are the behaviour checks (②). Scripted arms carry no behaviour asserts.
"""
import math
import scnlib as L


class F:
    """The helpers of families.py (copied: importing families here would be circular, families.py imports us)."""

    @staticmethod
    def base(scene, seat, side, c, tag_prefix, rng, extra=()):
        b = L.BASE[side]
        scene.spawn(seat, b['yard'], c, tag=f'{tag_prefix}yard', role='yard')
        offs = [(5, 0), (5, 4), (-5, 0), (0, 5), (0, -6), (-5, 5)]
        for (dx, dy), r in zip(offs, ['power'] + list(extra)):
            scene.spawn(seat, b[r], (c[0] + dx, c[1] + dy), tag=f'{tag_prefix}bld', role='bld')

    @staticmethod
    def mix(rng, pool, n):
        out = {}
        for _ in range(n):
            t = rng.choice(pool)
            out[t] = out.get(t, 0) + 1
        return out

    @staticmethod
    def side_country(rng, side):
        return rng.choice(L.COUNTRIES[side])

    @staticmethod
    def pick_opp(rng, weights):
        r = rng.random() * sum(weights.values())
        for k, w in weights.items():
            r -= w
            if r < 0:
                return k
        return k

SIDES = ['allied', 'soviet', 'yuri']
COUNTRY = F.side_country


def off(c, dx, dy):
    return (int(round(c[0] + dx)), int(round(c[1] + dy)))


def head(title, info, rng, bot, opp, c1, c2, pos1, pos2, scripted=False, cred=(0, 0)):
    s = L.Scene(title)
    s.add(f"map {info.m['map']}")
    s.add(f'seed {rng.randrange(1, 9999)}')
    s.add(f'seat 1 dummy {c1} pos={pos1}' if scripted else f'seat 1 bot {bot} {c1} pos={pos1}')
    if opp == 'bot':
        s.add(f'seat 2 bot {bot} {c2} pos={pos2}')
    else:
        s.add(f'seat 2 {opp} {c2} pos={pos2}')
        if opp in ('vera', 'brutal'):
            s.add('fair')
    s.add('clear 1')
    s.add('clear 2')
    s.add(f'credits 1 {cred[0]}')
    s.add(f'credits 2 {cred[1]}')
    return s


def ld(s, line):
    """A `load` line; the crew spawned for it is tagged `<tag>.cargo` by the engine: track it too."""
    s.add(line)
    tg = line.split()[1] + '.cargo'
    if tg not in s.track:
        s.track.append(tg)


def garrison(s, seat, tg, cell, inf, k, order=True):
    """Put k infantry of `seat` into a neutral house: the engine's `load` panics on a Neutral carrier
    (seat_of_house), so spawn them beside it (tag <tg>.in) and order Enter (dummy seats only: bot units cannot be
    ordered; for a bot seat they just stand there)."""
    s.spawn(seat, inf, off(cell, 2, 2), n=k, tag=f'{tg}.in', role='force')
    if order:
        s.add(f'order {seat} {tg}.in enter {tg} at=1')


def geo(rng, info):
    pos_d, pos_a = rng.sample(sorted(info.starts), 2)
    return L.Frame(info, pos_d, pos_a), pos_d, pos_a


def mkspec(ticks, opp, side, eside, score, asserts, arms, entries, ab=(), metrics=(), time_obj=None, **kw):
    return dict(ticks=ticks, opp=opp, side=side, eside=eside, score=score, time_obj=time_obj, asserts=asserts,
                arms=arms, entries=list(entries), ab=[list(x) for x in ab], cmetrics=[list(m) for m in metrics], **kw)


def scripted(arm):
    return arm.startswith('s_')


# Metrics reused by many families (post_combat reads them; value of the named assertion).
# Ignore ownership changes from the map's automatic distribution of neutral buildings.
CAPTURE = {'event': 'owner', 'owner': 1, 'tags': ['eyard', 'eweap', 'elab', 'ebld', 'edef'],
           'detail_re': '^from=Computer2$'}
M_CAPT = ('captured', 'events', CAPTURE)


# ================================================================================================ A air
def f_air_route(rng, info, arm, bot):
    """A-01: strike past a dense AA cluster on an isolated target; bot routes vs a straight scripted strike."""
    fr, pd, pa = geo(rng, info)
    eside = rng.choice(['soviet', 'allied'])
    s = head('A-01 air_route: strike an isolated target behind a dense AA cluster', info, rng, bot, 'dummy',
             COUNTRY(rng, 'allied'), COUNTRY(rng, eside), pa, pd, scripted(arm), (5000, 0))
    F.base(s, 1, 'allied', fr.A, 'b', rng)
    s.spawn(1, 'GAAIRC', off(fr.A, 0, -6), tag='pad', role='bld')
    nj = rng.randint(3, 4)
    s.spawn(1, 'ORCA', off(fr.A, 4, -6), n=nj, tag='jets', role='air')
    F.base(s, 2, eside, fr.D, 'e', rng)
    dense = fr.at(fr.dist * rng.uniform(0.45, 0.55), rng.randint(-2, 2))
    s.spawn(2, L.DEF_AA[eside] if eside != 'yuri' else 'NAFLAK', dense, n=rng.randint(2, 3), tag='dense', role='aa')
    s.spawn(2, L.MOBILE_AA[eside][0], off(dense, 2, 2), n=2, tag='dense', role='aa')
    lone = fr.at(fr.dist * rng.uniform(0.2, 0.3), rng.randint(-4, 4))
    s.spawn(2, rng.choice(['HTK', 'FV', 'HTNK', 'MTNK']), lone, tag='lone', role='tgt')
    if scripted(arm):
        s.add('order 1 jets attack lone at=10')
    asserts = [] if scripted(arm) else [
        ('keep_away', {'tag': 'jets', 'from': 'dense', 'r': 9, 'max_share': 15, 'name': 'route_off_aa'}),
        ('before', {'a': ('first_loss', 'lone'), 'b': ('first_loss', 'jets'), 'name': 'lone_before_jet_loss'}),
        ('log_count', {'re': r'SC air launch', 'min': 1, 'name': 'air_launch'})]
    return s, mkspec(3000, 'dummy', 'allied', eside,
                     [('kill', 'lone', 0.4), ('trade', None, 0.4), ('exch', None, 0.2)], asserts,
                     {'s_direct': {}}, ['A-01'], ab=[('base', 's_direct')],
                     metrics=[('jets_alive', 'survive', {'tag': 'jets', 'min': 0})], time_obj='lone')


def f_air_gap(rng, info, arm, bot):
    """X-01: strike through an AA dead zone; arm `covered` closes the gap, `s_now` strikes the covered side."""
    fr, pd, pa = geo(rng, info)
    eside = rng.choice(['soviet', 'allied'])
    s = head('X-01 air_gap: mobile AA covers one flank of the base; strike the dead zone', info, rng, bot, 'dummy',
             COUNTRY(rng, 'allied'), COUNTRY(rng, eside), pa, pd, scripted(arm), (5000, 0))
    F.base(s, 1, 'allied', fr.A, 'b', rng)
    s.spawn(1, 'GAAIRC', off(fr.A, 0, -6), tag='pad', role='bld')
    s.spawn(1, rng.choice(['ORCA', 'BEAG']), off(fr.A, 4, -6), n=rng.randint(3, 5), tag='jets', role='air')
    b = L.BASE[eside]
    s.spawn(2, b['yard'], fr.D, tag='eyard', role='yard')
    side = rng.choice([-1, 1])
    for k, ty in enumerate([b['power'], b['ref']]):
        s.spawn(2, ty, fr.at(-3 + 4 * k, side * 10), tag='covb', role='bld')
    for k, ty in enumerate([b['power'], b['bar']]):
        s.spawn(2, ty, fr.at(-3 + 4 * k, -side * 10), tag='gapb', role='bld')
    aa = L.MOBILE_AA[eside][0] if eside != 'allied' else 'FV'
    s.spawn(2, aa, fr.at(2, side * 7), n=rng.randint(3, 4), tag='eaa', role='aa')
    if arm == 'covered':
        s.spawn(2, aa, fr.at(2, -side * 7), n=3, tag='eaa2', role='aa')
    shift = rng.random() < 0.4
    if shift and arm != 'covered':
        g = fr.at(2, -side * 7)
        s.add(f'order 2 eaa move {g[0]} {g[1]} at={rng.randint(250, 600)}')
    if arm == 's_now':
        s.add('order 1 jets attack covb at=10')
    asserts = []
    if not scripted(arm):
        asserts = [('exch_ratio', {'min': 1.0, 'name': 'exchange_ge_1'}),
                   ('keep_away', {'tags': ['jets'], 'from': ['eaa', 'eaa2'], 'r': 8, 'max_share': 15, 'name': 'off_aa'})]
        if arm == 'base' and not shift:
            asserts.append(('before', {'a': ('first_loss', 'gapb'), 'b': ('first_loss', 'covb'), 'name': 'gap_first'}))
    return s, mkspec(3000, 'dummy', 'allied', eside,
                     [('kill', 'gapb', 0.3), ('kill', 'covb', 0.2), ('trade', None, 0.3), ('exch', None, 0.2)],
                     asserts, {'covered': {}, 's_now': {}}, ['X-01', 'A-01'],
                     ab=[('base', 's_now'), ('covered', 'base')], shift=shift,
                     metrics=[('jets_alive', 'survive', {'tag': 'jets', 'min': 0})])


def f_air_batch(rng, info, arm, bot):
    """A-02: airfield batches: group sortie vs one-by-one (scripted), bot's own take-off spread."""
    fr, pd, pa = geo(rng, info)
    eside = rng.choice(SIDES)
    s = head('A-02 air_batch: a full airfield of jets vs a lightly covered base', info, rng, bot, 'dummy',
             COUNTRY(rng, 'allied'), COUNTRY(rng, eside), pa, pd, scripted(arm), (3000, 0))
    F.base(s, 1, 'allied', fr.A, 'b', rng)
    npad = rng.randint(1, 2)
    for k in range(npad):
        s.spawn(1, 'GAAIRC', off(fr.A, -6 + 12 * k, -7), tag='pad', role='bld')
    nj = 4 * npad
    groups = 4
    for g in range(groups):
        s.spawn(1, rng.choice(['ORCA', 'ORCA', 'BEAG']), off(fr.A, 3 + g, -10), n=nj // groups,
                tag=f'j{g}', role='air')
    F.base(s, 2, eside, fr.D, 'e', rng, extra=['ref', 'fac'])
    for t, k in F.mix(rng, L.TANKS[eside], rng.randint(3, 6)).items():
        s.spawn(2, t, fr.at(rng.randint(4, 8), rng.randint(-5, 5)), n=k, tag='etgt', role='mob')
    if rng.random() < 0.6:
        s.spawn(2, L.MOBILE_AA[eside][0], fr.at(3, rng.randint(-4, 4)), n=rng.randint(1, 2), tag='eaa', role='aa')
    for g in range(groups):
        if arm == 's_group':
            s.add(f'order 1 j{g} attack etgt at=10')
        elif arm == 's_trickle':
            s.add(f'order 1 j{g} attack etgt at={10 + 240 * g}')
    jets = [f'j{g}' for g in range(groups)]
    asserts = [] if scripted(arm) else [
        ('launch_spread', {'tags': jets, 'r': 4, 'q': 75, 'max': 90, 'name': 'group_takeoff'}),
        ('log_count', {'re': r'SC air launch', 'min': 1, 'name': 'air_launch'})]
    return s, mkspec(3000, 'dummy', 'allied', eside,
                     [('kill', 'etgt', 0.5), ('exch', None, 0.5)], asserts, {'s_group': {}, 's_trickle': {}},
                     ['A-02'], ab=[('s_group', 's_trickle'), ('base', 's_group')],
                     metrics=[('jets_alive', 'survive', {'tags': jets, 'min': 0})])


def f_air_power(rng, info, arm, bot):
    """A-03: fortified base: hit the power plants first (towers go dark) vs hit the towers."""
    fr, pd, pa = geo(rng, info)
    eside = rng.choice(['soviet', 'allied'])
    s = head('A-03 air_power: power plants feeding defences and AA', info, rng, bot, 'dummy',
             COUNTRY(rng, 'allied'), COUNTRY(rng, eside), pa, pd, scripted(arm), (3000, 0))
    F.base(s, 1, 'allied', fr.A, 'b', rng)
    s.spawn(1, 'GAAIRC', off(fr.A, 0, -7), tag='pad', role='bld')
    s.spawn(1, 'ORCA', off(fr.A, 4, -7), n=rng.randint(4, 6), tag='jets', role='air')
    s.spawn(1, 'BEAG', off(fr.A, 4, -10), n=rng.randint(0, 2), tag='jets', role='air')
    b = L.BASE[eside]
    s.spawn(2, b['yard'], fr.D, tag='eyard', role='yard')
    npow = rng.randint(2, 3)
    for k in range(npow):
        s.spawn(2, b['power'], fr.at(-5, -6 + 6 * k), tag='epow', role='bld')
    tower = 'TESLA' if eside == 'soviet' else 'ATESLA'
    for k in range(npow + 1):
        s.spawn(2, tower, fr.at(6, -8 + 16 * k / max(1, npow)), tag='edef', role='def')
    s.spawn(2, L.DEF_AA[eside], fr.at(3, rng.randint(-3, 3)), tag='edef', role='aa')
    if arm == 's_power':
        s.add('order 1 jets attack epow at=10')
    elif arm == 's_tower':
        s.add('order 1 jets attack edef at=10')
    asserts = [] if scripted(arm) else [
        ('before', {'a': ('first_loss', 'epow'), 'b': ('first_loss', 'edef'), 'name': 'power_first'}),
        ('log_count', {'re': r'SC air launch', 'min': 1, 'name': 'air_launch'})]
    return s, mkspec(3000, 'dummy', 'allied', eside,
                     [('kill', 'epow', 0.3), ('kill', 'edef', 0.2), ('trade', None, 0.3), ('exch', None, 0.2)],
                     asserts, {'s_power': {}, 's_tower': {}}, ['A-03'], ab=[('s_power', 's_tower'), ('base', 's_power')],
                     metrics=[('jets_alive', 'survive', {'tag': 'jets', 'min': 0})])


def f_air_repair(rng, info, arm, bot):
    """A-04: damaged jets and a service depot; arm no_depot removes the depot."""
    fr, pd, pa = geo(rng, info)
    eside = rng.choice(SIDES)
    s = head('A-04 air_repair: half-dead jets beside a service depot', info, rng, bot, 'dummy',
             COUNTRY(rng, 'allied'), COUNTRY(rng, eside), pa, pd, False, (3000, 0))
    F.base(s, 1, 'allied', fr.A, 'b', rng)
    s.spawn(1, 'GAAIRC', off(fr.A, 0, -7), tag='pad', role='bld')
    if arm != 'no_depot':
        s.spawn(1, 'GADEPT', off(fr.A, -6, -6), tag='depot', role='bld')
    s.spawn(1, 'ORCA', off(fr.A, 4, -9), n=rng.randint(2, 4), tag='hurt', role='air', hp=rng.choice([30, 40, 50]))
    s.spawn(1, 'ORCA', off(fr.A, 4, -12), n=2, tag='ok', role='air')
    F.base(s, 2, eside, fr.D, 'e', rng, extra=['ref'])
    for t, k in F.mix(rng, L.TANKS[eside], rng.randint(2, 5)).items():
        s.spawn(2, t, fr.at(rng.randint(5, 9), rng.randint(-5, 5)), n=k, tag='etgt', role='mob')
    s.spawn(2, L.MOBILE_AA[eside][0], fr.at(4, 0), n=1, tag='eaa', role='aa')
    asserts = [('hp_gain', {'tag': 'hurt', 'gain': 30, 'min': 1, 'name': 'hurt_repaired'})] if arm == 'base' else []
    return s, mkspec(4000, 'dummy', 'allied', eside,
                     [('trade', None, 0.4), ('kill', 'etgt', 0.3), ('exch', None, 0.3)], asserts,
                     {'no_depot': {}}, ['A-04'], ab=[('base', 'no_depot')],
                     metrics=[('repaired', 'hp_gain', {'tag': 'hurt', 'gain': 30, 'min': 0})])


def _swarm(rng, info, arm, bot, kind):
    fr, pd, pa = geo(rng, info)
    side, ty, title, entry = {
        'heli': ('soviet', 'SCHP', 'A-05 air_heli: siege choppers massed vs piecemeal', 'A-05'),
        'jump': ('allied', 'JUMPJET', 'A-06 air_swarm: rocketeers massed vs piecemeal', 'A-06'),
        'disk': ('yuri', 'DISK', 'A-06 air_swarm: saucers massed vs piecemeal', 'A-06')}[kind]
    eside = L.other_side(side, rng)
    s = head(title, info, rng, bot, 'dummy', COUNTRY(rng, side), COUNTRY(rng, eside), pa, pd, scripted(arm), (0, 0))
    F.base(s, 1, side, fr.A, 'b', rng)
    n = rng.randint(6, 10) if kind != 'disk' else rng.randint(4, 6)
    groups = 3
    d0 = min(fr.dist - 8, fr.dist * 0.7)
    for g in range(groups):
        s.spawn(1, ty, fr.at(d0, (g - 1) * 3), n=max(1, n // groups), tag=f'g{g}', role='air')
    F.base(s, 2, eside, fr.D, 'e', rng, extra=['bar', 'ref'])
    for t, k in F.mix(rng, L.TANKS[eside] + L.INF[eside], rng.randint(5, 9)).items():
        s.spawn(2, t, fr.at(rng.randint(3, 8), rng.randint(-5, 5)), n=k, tag='emob', role='mob')
    s.spawn(2, L.MOBILE_AA[eside][0], fr.at(4, rng.randint(-3, 3)), n=rng.randint(1, 2), tag='eaa', role='aa')
    tgt = fr.at(3, 0)
    for g in range(groups):
        if arm == 's_mass':
            s.add(f'order 1 g{g} attackmove {tgt[0]} {tgt[1]} at=10')
        elif arm == 's_trickle':
            s.add(f'order 1 g{g} attackmove {tgt[0]} {tgt[1]} at={10 + 300 * g}')
    gs = [f'g{g}' for g in range(groups)]
    asserts = [] if scripted(arm) else [
        ('arrive_spread', {'tags': gs, 'target': 'home2', 'r': 14, 'q': 80, 'max': 300, 'name': 'arrive_together'}),
        ('fam_used', {'fam': 'air', 'name': 'fam_air'})]
    return s, mkspec(3500, 'dummy', side, eside,
                     [('kill', 'emob', 0.3), ('kill', 'ebld', 0.2), ('exch', None, 0.5)], asserts,
                     {'s_mass': {}, 's_trickle': {}}, [entry], ab=[('s_mass', 's_trickle'), ('base', 's_mass')],
                     metrics=[('air_alive', 'survive', {'tags': gs, 'min': 0})], kind=kind)


def f_air_heli(rng, info, arm, bot):
    return _swarm(rng, info, arm, bot, 'heli')


def f_air_swarm(rng, info, arm, bot):
    return _swarm(rng, info, arm, bot, rng.choice(['jump', 'disk']))


def f_air_kirov(rng, info, arm, bot):
    """A-07: kirov raid on a base whose AA sits on one flank; route around it vs straight in."""
    fr, pd, pa = geo(rng, info)
    eside = rng.choice(['allied', 'soviet', 'yuri'])
    s = head('A-07 air_kirov: kirovs vs a base with AA on one flank', info, rng, bot, 'dummy',
             COUNTRY(rng, 'soviet'), COUNTRY(rng, eside), pa, pd, scripted(arm), (0, 0))
    F.base(s, 1, 'soviet', fr.A, 'b', rng)
    nk = rng.randint(2, 3)
    s.spawn(1, 'ZEP', fr.at(min(fr.dist - 8, 40), 0), n=nk, tag='kirov', role='air')
    b = L.BASE[eside]
    s.spawn(2, b['yard'], fr.D, tag='eyard', role='yard')
    for k, r in enumerate(['power', 'ref', 'fac', 'bar']):
        s.spawn(2, b[r], fr.at(-6 + 4 * (k % 2), -8 + 16 * (k // 2)), tag='ebld', role='bld')
    side = rng.choice([-1, 1])
    aa = L.DEF_AA[eside] if eside != 'yuri' else 'YAGGUN'
    s.spawn(2, aa, fr.at(8, side * 3), n=2, tag='eaa', role='aa')
    s.spawn(2, L.MOBILE_AA[eside][0], fr.at(10, side * 5), n=rng.randint(1, 3), tag='eaa', role='aa')
    if arm == 's_direct':
        s.add('order 1 kirov attack eyard at=10')
    elif arm == 's_flank':
        w = fr.at(4, -side * 16)
        s.add(f'order 1 kirov move {w[0]} {w[1]} at=10')
        s.add(f'order 1 kirov attack eyard at={10 + int(math.hypot(*(fr.at(min(fr.dist - 8, 40), 0)[i] - w[i] for i in (0, 1))) * 14)}')
    asserts = [] if scripted(arm) else [
        ('keep_away', {'tag': 'kirov', 'from': 'eaa', 'r': 10, 'max_share': 30, 'name': 'flank_route'}),
        ('fam_used', {'fam': 'air', 'name': 'fam_air'})]
    return s, mkspec(4500, 'dummy', 'soviet', eside,
                     [('kill', 'eyard', 0.3), ('kill', 'ebld', 0.3), ('trade', None, 0.2), ('exch', None, 0.2)],
                     asserts, {'s_direct': {}, 's_flank': {}}, ['A-07'], ab=[('s_flank', 's_direct'), ('base', 's_flank')],
                     metrics=[('kirov_alive', 'survive', {'tag': 'kirov', 'min': 0})])


def f_air_disk(rng, info, arm, bot):
    """A-08: saucers vs a powered defence: drain the power plants first vs attack the towers."""
    fr, pd, pa = geo(rng, info)
    eside = rng.choice(['allied', 'soviet'])
    s = head('A-08 air_disk: saucers vs power plants feeding towers', info, rng, bot, 'dummy',
             COUNTRY(rng, 'yuri'), COUNTRY(rng, eside), pa, pd, scripted(arm), (0, 0))
    F.base(s, 1, 'yuri', fr.A, 'b', rng)
    s.spawn(1, 'DISK', fr.at(min(fr.dist - 8, 36), 0), n=rng.randint(3, 5), tag='disk', role='air')
    b = L.BASE[eside]
    s.spawn(2, b['yard'], fr.D, tag='eyard', role='yard')
    for k in range(2):
        s.spawn(2, b['power'], fr.at(-5, -5 + 10 * k), tag='epow', role='bld')
    tower = 'TESLA' if eside == 'soviet' else 'ATESLA'
    for k in range(3):
        s.spawn(2, tower, fr.at(6, -6 + 6 * k), tag='edef', role='def')
    s.spawn(2, L.DEF_AA[eside], fr.at(2, rng.randint(-3, 3)), tag='edef', role='aa')
    if arm == 's_drain':
        s.add('order 1 disk attack epow at=10')
    elif arm == 's_direct':
        s.add('order 1 disk attack edef at=10')
    asserts = [] if scripted(arm) else [
        ('first_near', {'tag': 'disk', 'a': 'epow', 'b': 'edef', 'r': 2, 'name': 'power_first'}),
        ('log_kv', {'prefix': 'SC target2', 'key': 'disk_orders', 'min': 1, 'name': 'disk_orders'})]
    return s, mkspec(3500, 'dummy', 'yuri', eside,
                     [('kill', 'edef', 0.3), ('trade', None, 0.4), ('exch', None, 0.3)], asserts,
                     {'s_drain': {}, 's_direct': {}}, ['A-08'], ab=[('s_drain', 's_direct'), ('base', 's_drain')],
                     metrics=[('disk_alive', 'survive', {'tag': 'disk', 'min': 0})])


def f_air_sync(rng, info, arm, bot):
    """A-09: air strike timed with the ground attack (scripted synced vs air first) + bot's own arrival gap."""
    fr, pd, pa = geo(rng, info)
    eside = rng.choice(['soviet', 'yuri'])
    s = head('A-09 air_sync: jets + ground army vs a base with AA and ground defences', info, rng, bot, 'dummy',
             COUNTRY(rng, 'allied'), COUNTRY(rng, eside), pa, pd, scripted(arm), (3000, 0))
    F.base(s, 1, 'allied', fr.A, 'b', rng)
    s.spawn(1, 'GAAIRC', off(fr.A, 0, -7), tag='pad', role='bld')
    s.spawn(1, 'ORCA', off(fr.A, 4, -7), n=4, tag='jets', role='air')
    dg = min(fr.dist - 10, rng.randint(28, 36))
    for t, k in F.mix(rng, ['MTNK', 'MTNK', 'FV', 'TNKD'], rng.randint(7, 10)).items():
        s.spawn(1, t, fr.at(dg, rng.randint(-3, 3)), n=k, tag='army', role='force')
    F.base(s, 2, eside, fr.D, 'e', rng, extra=['bar', 'ref'])
    s.spawn(2, 'NAFLAK' if eside == 'soviet' else 'YAGGUN', fr.at(5, rng.randint(-4, 4)), tag='eaa', role='aa')
    s.spawn(2, L.MOBILE_AA[eside][0], fr.at(7, rng.randint(-4, 4)), n=2, tag='eaa', role='aa')
    for i in range(2):
        s.spawn(2, L.DEF_GROUND[eside][-1], fr.at(9, -5 + 10 * i), tag='edef', role='def')
    tgt = fr.at(4, 0)
    if scripted(arm):
        s.add(f'order 1 army attackmove {tgt[0]} {tgt[1]} at=10')
        eta = int((dg - 6) * 1000 / (20 * 7))
        s.add(f'order 1 jets attack edef at={max(10, eta - 120) if arm == "s_sync" else 10}')
    asserts = [] if scripted(arm) else [
        ('arrive_gap', {'a': 'jets', 'b': 'army', 'target': 'edef', 'r': 12, 'max': 300, 'name': 'air_ground_sync'})]
    return s, mkspec(4000, 'dummy', 'allied', eside,
                     [('kill', 'edef', 0.25), ('kill', 'eyard', 0.25), ('trade', None, 0.25), ('exch', None, 0.25)],
                     asserts, {'s_sync': {}, 's_apart': {}}, ['A-09'], ab=[('s_sync', 's_apart'), ('base', 's_sync')],
                     metrics=[('army_alive', 'survive', {'tag': 'army', 'min': 0})], time_obj='eyard')


# ================================================================================================ S superweapons
SW_BLD = {'NUKE': 'NAMISL', 'WEATHER': 'GAWEAT', 'IRON': 'NAIRON', 'CHRONO': 'GACSPH'}


def _powered_base(s, seat, side, c, rng, n_power=4, tag='b'):
    F.base(s, seat, side, c, tag, rng)
    for k in range(n_power):
        s.spawn(seat, L.BASE[side]['power'], off(c, -10, -6 + 4 * k), tag=f'{tag}bld', role='bld')


def f_sw_pick(rng, info, arm, bot):
    """S-01: a charged damage superweapon: bot's own aim vs the nearest enemy building (scripted); poor targets hold."""
    fr, pd, pa = geo(rng, info)
    sw = rng.choice(['NUKE', 'WEATHER'])
    side = 'soviet' if sw == 'NUKE' else 'allied'
    eside = rng.choice(SIDES)
    poor = rng.random() < 0.3
    s = head('S-01 sw_pick: charged superweapon; where does it land', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, eside), pa, pd, scripted(arm), (0, 0))
    _powered_base(s, 1, side, fr.A, rng)
    s.spawn(1, SW_BLD[sw], off(fr.A, 6, 6), tag='sw', role='bld')
    b = L.BASE[eside]
    s.spawn(2, b['yard'], fr.D, tag='eyard', role='yard')
    if not poor:
        for k, r in enumerate(['power', 'power', 'fac', 'ref', 'bar']):
            s.spawn(2, b[r], off(fr.D, -4 + 4 * (k % 3), 4 + 4 * (k // 3)), tag='ecore', role='bld')
    near = fr.at(rng.randint(12, 18), rng.randint(-8, 8))
    s.spawn(2, rng.choice(L.DEF_GROUND[eside]), near, tag='eout', role='def')
    for i in range(rng.randint(1, 3)):
        s.spawn(2, rng.choice(L.DEF_GROUND[eside]), fr.at(rng.randint(10, 22), rng.randint(-14, 14)), tag='eout', role='def')
    s.add(f'charge 1 {sw}')
    if arm == 's_nearest':
        s.add(f'order 1 - launch {sw} {near[0]} {near[1]} at=5')
    asserts = []
    if not scripted(arm):
        if poor:
            asserts = [('events', {'event': 'sw_launch', 'owner': 1, 'max': 0, 'name': 'hold_on_poor_target'})]
        else:
            asserts = [('events', {'event': 'sw_launch', 'owner': 1, 'min': 1, 'name': 'launched'}),
                       ('kill_by', {'tag': 'ecore', 'frac': 20, 'by': 1500, 'name': 'hit_core'})]
    return s, mkspec(1500, 'dummy', side, eside, [('kill', 'ecore', 0.5), ('kill', 'eyard', 0.2), ('exch', None, 0.3)]
                     if not poor else [('exch', None, 1.0)], asserts, {'s_nearest': {}}, ['S-01'],
                     ab=[('base', 's_nearest')], sw=sw, poor=poor,
                     metrics=[('launches', 'events', {'event': 'sw_launch', 'owner': 1})])


def f_sw_alarm(rng, info, arm, bot):
    """S-02: an enemy nuke is charged; arm `fake` never launches. No selling, no army flight on a false alarm."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(SIDES)
    s = head('S-02 sw_alarm: enemy nuke charged (real launch vs false alarm)', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, 'soviet'), pd, pa, False, (3000, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'ref', 'fac', 'bar'])
    for t, k in F.mix(rng, [L.MBT[side]] * 2 + L.INF[side], rng.randint(6, 10)).items():
        s.spawn(1, t, fr.side_dir(rng.randint(-120, 120), rng.randint(5, 8)), n=k, tag='home', role='force')
    _powered_base(s, 2, 'soviet', fr.A, rng, tag='e')
    s.spawn(2, 'NAMISL', off(fr.A, 6, 6), tag='esw', role='bld')
    s.add('charge 2 NUKE')
    if arm != 'fake':
        c = fr.side_dir(rng.randint(-40, 40), 5)
        s.add(f'order 2 - launch NUKE {c[0]} {c[1]} at={rng.randint(300, 700)}')
    asserts = [('events', {'event': 'sold', 'owner': 1, 'max': 0, 'name': 'no_panic_sell'})]
    if arm == 'fake':
        asserts.append(('stays_near', {'tag': 'home', 'anchor': 'home1', 'r': 14, 'min_share': 70, 'name': 'army_stays'}))
    return s, mkspec(1800, 'dummy', side, 'soviet', [('survive', 'bbld', 0.4), ('survive', 'byard', 0.3),
                     ('survive', 'home', 0.3)], asserts, {'fake': {}}, ['S-02'], ab=[('base', 'fake')])


def f_sw_combo(rng, info, arm, bot):
    """S-03: chronosphere + iron curtain package on a tank group; arm no_iron has only the chronosphere."""
    fr, pd, pa = geo(rng, info)
    eside = rng.choice(SIDES)
    s = head('S-03 sw_combo: iron curtain then chronosphere on a tank group', info, rng, bot, 'dummy',
             COUNTRY(rng, 'soviet'), COUNTRY(rng, eside), pa, pd, False, (0, 0))
    _powered_base(s, 1, 'soviet', fr.A, rng, n_power=5)
    s.spawn(1, 'GACSPH', off(fr.A, 6, 6), tag='sw', role='bld')
    if arm != 'no_iron':
        s.spawn(1, 'NAIRON', off(fr.A, 6, -6), tag='sw', role='bld')
    s.spawn(1, 'HTNK', off(fr.A, 3, 10), n=rng.randint(6, 9), tag='t', role='force')
    F.base(s, 2, eside, fr.D, 'e', rng, extra=['power', 'fac', 'ref', 'bar'])
    for i in range(rng.randint(2, 3)):
        s.spawn(2, rng.choice(L.DEF_GROUND[eside]), fr.at(rng.randint(3, 7), rng.randint(-6, 6)), tag='edef', role='def')
    s.add('charge 1 CHRONO')
    if arm != 'no_iron':
        s.add('charge 1 IRON')
    asserts = [('events', {'event': 'sw_launch', 'owner': 1, 'type_re': 'Chrono', 'min': 1, 'name': 'chrono_used'})]
    if arm == 'base':
        asserts.append(('event_order', {'a': {'event': 'sw_launch', 'owner': 1, 'type_re': 'Iron'},
                                        'b': {'event': 'sw_launch', 'owner': 1, 'type_re': 'Chrono'},
                                        'within': 150, 'need_b': True, 'name': 'iron_with_chrono'}))
    return s, mkspec(2000, 'dummy', 'soviet', eside,
                     [('kill', 'ebld', 0.3), ('kill', 'eyard', 0.2), ('trade', None, 0.3), ('exch', None, 0.2)],
                     asserts, {'no_iron': {}}, ['S-03'], ab=[('base', 'no_iron')],
                     metrics=[('tanks_alive', 'survive', {'tag': 't', 'min': 0})])


def f_sw_sync(rng, info, arm, bot):
    """X-03: superweapon timed with the main attack; arm no_sw has no superweapon."""
    fr, pd, pa = geo(rng, info)
    sw = rng.choice(['NUKE', 'IRON'])
    eside = rng.choice(SIDES)
    s = head('X-03 sw_sync: main attack + charged superweapon', info, rng, bot, 'dummy',
             COUNTRY(rng, 'soviet'), COUNTRY(rng, eside), pa, pd, False, (0, 0))
    _powered_base(s, 1, 'soviet', fr.A, rng)
    if arm != 'no_sw':
        s.spawn(1, SW_BLD[sw], off(fr.A, 6, 6), tag='sw', role='bld')
    dg = min(fr.dist - 10, rng.randint(26, 36))
    for t, k in F.mix(rng, ['HTNK', 'HTNK', 'APOC', 'HTK'], rng.randint(8, 12)).items():
        s.spawn(1, t, fr.at(dg, rng.randint(-3, 3)), n=k, tag='army', role='force')
    F.base(s, 2, eside, fr.D, 'e', rng, extra=['power', 'fac', 'bar'])
    for i in range(rng.randint(2, 4)):
        s.spawn(2, rng.choice(L.DEF_GROUND[eside]), fr.at(rng.randint(7, 11), rng.randint(-7, 7)), tag='edef', role='def')
    for t, k in F.mix(rng, L.TANKS[eside], rng.randint(2, 5)).items():
        s.spawn(2, t, fr.at(4, rng.randint(-4, 4)), n=k, tag='emob', role='mob')
    if arm != 'no_sw':
        s.add(f'charge 1 {sw}')
    asserts = []
    if arm == 'base':
        asserts = [('events', {'event': 'sw_launch', 'owner': 1, 'min': 1, 'name': 'launched'}),
                   ('sw_contact', {'army': 'army', 'target': 'edef', 'r': 12, 'within': 300, 'name': 'launch_at_contact'})]
    return s, mkspec(4000, 'dummy', 'soviet', eside,
                     [('kill', 'eyard', 0.3), ('kill', 'edef', 0.2), ('trade', None, 0.2), ('exch', None, 0.3)],
                     asserts, {'no_sw': {}}, ['X-03'], ab=[('base', 'no_sw')], time_obj='eyard', sw=sw,
                     metrics=[('army_alive', 'survive', {'tag': 'army', 'min': 0})])


# ================================================================================================ I specials
def f_ivan_raid(rng, info, arm, bot):
    """I-01: Ivans (+ flak tracks to ride) vs an outpost; arm no_ivan removes them."""
    fr, pd, pa = geo(rng, info)
    eside = rng.choice(['allied', 'yuri'])
    s = head('I-01 ivan_raid: Ivans and carriers vs an outpost', info, rng, bot, 'dummy',
             COUNTRY(rng, 'soviet'), COUNTRY(rng, eside), pa, pd, False, (0, 0))
    F.base(s, 1, 'soviet', fr.A, 'b', rng, extra=['bar'])
    d0 = min(fr.dist - 10, fr.dist * 0.6)
    if arm != 'no_ivan':
        s.spawn(1, 'IVAN', fr.at(d0, 2), n=rng.randint(2, 4), tag='iv', role='force')
    s.spawn(1, 'HTK', fr.at(d0, -2), n=rng.randint(2, 3), tag='htk', role='force')
    F.base(s, 2, eside, fr.D, 'e', rng)
    po = fr.at(d0 - rng.randint(16, 24), rng.randint(-6, 6))
    for k, r in enumerate(['power', 'bar', 'ref']):
        s.spawn(2, L.BASE[eside][r], off(po, 4 * k - 4, 0), tag='eout', role='bld')
    s.spawn(2, rng.choice(L.DEF_GROUND[eside]), off(po, 0, 5), tag='edef', role='def')
    asserts = [('log_count', {'re': r'SC ivan bomb', 'min': 1, 'name': 'bomb_set'}),
               ('lonely_deaths', {'r': 6, 'max': 0, 'name': 'no_friendly_kill'})] if arm == 'base' else []
    return s, mkspec(3000, 'dummy', 'soviet', eside, [('kill', 'eout', 0.6), ('exch', None, 0.4)], asserts,
                     {'no_ivan': {}}, ['I-01'], ab=[('base', 'no_ivan')])


def f_steal_raid(rng, info, arm, bot):
    """I-02: IFVs carrying engineers/spy rush the enemy base around the defences; s_walk = engineers walk straight."""
    fr, pd, pa = geo(rng, info)
    s = head('I-02 steal_raid: engineer IFVs vs a defended base', info, rng, bot, 'dummy',
             COUNTRY(rng, 'allied'), COUNTRY(rng, 'soviet'), pa, pd, scripted(arm), (0, 0))
    F.base(s, 1, 'allied', fr.A, 'b', rng)
    d0 = min(fr.dist - 8, fr.dist * 0.65)
    n = rng.randint(1, 3)
    tags = []
    for i in range(n):
        if scripted(arm):
            s.spawn(1, 'ENGINEER', fr.at(d0, (i - 1) * 2), tag=f'fv{i}', role='force')
            s.add(f'order 1 fv{i} capture {["eyard", "eweap", "elab"][i % 3]} at=10')
        else:
            s.spawn(1, 'FV', fr.at(d0, (i - 1) * 2), tag=f'fv{i}', role='force')
            ld(s, f'load fv{i} {"SPY" if i == 2 else "ENGINEER"} 1')
        tags.append(f'fv{i}')
    s.spawn(2, 'NACNST', fr.D, tag='eyard', role='yard')
    s.spawn(2, 'NAWEAP', off(fr.D, -6, 2), tag='eweap', role='bld')
    s.spawn(2, 'NATECH', off(fr.D, 2, -6), tag='elab', role='bld')
    s.spawn(2, 'NAPOWR', off(fr.D, 5, 1), tag='ebld', role='bld')
    s.spawn(2, 'NAPOWR', off(fr.D, 5, 5), tag='ebld', role='bld')
    for i in range(rng.randint(1, 2)):
        s.spawn(2, 'TESLA', fr.at(rng.randint(9, 13), rng.randint(-2, 2)), tag='edef', role='def')
    s.spawn(2, 'NAFLAK', fr.at(8, rng.randint(-4, 4)), tag='edef', role='def')
    if rng.random() < 0.5:
        s.spawn(2, 'DOG', off(fr.D, 4, -4), tag='dog', role='mob')
    asserts = [] if scripted(arm) else [
        ('keep_away', {'tags': tags, 'from': 'edef', 'r': 7, 'max_share': 20, 'name': 'route_off_defence'}),
        ('events', {**CAPTURE, 'min': 1, 'name': 'captured'})]
    return s, mkspec(3500, 'dummy', 'allied', 'soviet',
                     [('kill', 'eyard', 0.3), ('kill', 'eweap', 0.2), ('kill', 'elab', 0.2), ('exch', None, 0.3)],
                     asserts, {'s_walk': {}}, ['I-02'], ab=[('base', 's_walk')], metrics=[M_CAPT])


def f_steal_fwd(rng, info, arm, bot):
    """I-03: after a steal, a prepared building is placed beside the captured one; arm no_cash has no money."""
    fr, pd, pa = geo(rng, info)
    s = head('I-03 steal_fwd: steal then drop a prepared building', info, rng, bot, 'dummy',
             COUNTRY(rng, 'allied'), COUNTRY(rng, 'soviet'), pa, pd, False, (0 if arm == 'no_cash' else 15000, 0))
    F.base(s, 1, 'allied', fr.A, 'b', rng, extra=['power', 'bar', 'fac', 'ref'])
    d0 = 8
    for i in range(2):
        s.spawn(1, 'FV', fr.at(d0, (i - 1) * 3), tag=f'fv{i}', role='force')
        ld(s, f'load fv{i} ENGINEER 1')
    s.spawn(2, 'NACNST', fr.D, tag='eyard', role='yard')
    s.spawn(2, 'NAWEAP', off(fr.D, -6, 2), tag='eweap', role='bld')
    s.spawn(2, 'NAPOWR', off(fr.D, 5, 1), tag='ebld', role='bld')
    for t, k in F.mix(rng, ['HTNK', 'E2', 'E2'], rng.randint(3, 6)).items():
        s.spawn(2, t, off(fr.D, rng.randint(-8, 8), rng.randint(6, 10)), n=k, tag='emob', role='mob')
    asserts = []
    if arm == 'base':
        asserts = [('events', {**CAPTURE, 'min': 1, 'name': 'captured'}),
                   ('log_count', {'re': r'SC fwd (prep|place)', 'min': 1, 'name': 'fwd_prepared'}),
                   ('events', {'event': 'birth', 'owner': 1, 'type_re': '^(GA|NA|YA)', 'min': 1, 'name': 'placed_building'})]
    return s, mkspec(5000, 'dummy', 'allied', 'soviet', [('kill', 'eyard', 0.3), ('kill', 'emob', 0.3), ('exch', None, 0.4)],
                     asserts, {'no_cash': {}}, ['I-03'], ab=[('base', 'no_cash')],
                     metrics=[M_CAPT, ('placed', 'events', {'event': 'birth', 'owner': 1, 'type_re': '^(GA|NA|YA)'})])


def f_eng_tech(rng, info, arm, bot):
    """I-04: engineers near neutral oil derricks / tech buildings; arm no_eng has none."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(SIDES)
    s = head('I-04 eng_tech: engineers and neutral tech buildings', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, L.other_side(side, rng)), pd, pa, False, (1000, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['bar'])
    count = rng.randint(2, 3)
    if arm != 'no_eng':
        s.spawn(1, 'ENGINEER', fr.at(6), n=count, tag='eng', role='force')
    for i in range(rng.randint(1, 3)):
        s.spawn('Neutral', 'CAOILD', fr.at(10, (i - 1) * 5), tag='oil', role='tech')
    if rng.random() < 0.5:
        s.spawn('Neutral', rng.choice(['CAPOWR', 'CAAIRP']), fr.side_dir(rng.randint(-120, 120), rng.randint(12, 22)),
                tag='tech', role='tech')
    s.spawn(2, L.BASE['soviet']['yard'], fr.A, tag='eyard', role='yard')
    asserts = [('events', {'event': 'owner', 'owner': 1, 'tags': ['oil', 'tech'], 'type_re': '^CA', 'min': 1, 'name': 'tech_taken'})] \
        if arm == 'base' else []
    return s, mkspec(3000, 'dummy', side, 'soviet', [('exch', None, 1.0)], asserts, {'no_eng': {}}, ['I-04'],
                     ab=[('base', 'no_eng')], metrics=[('tech_taken', 'events', {'event': 'owner', 'owner': 1, 'tags': ['oil', 'tech'], 'type_re': '^CA'}),
                                                       ('money_end', 'money', {'seat': 1})])


def f_spy_walk(rng, info, arm, bot):
    """I-05: walking spies: target order barracks > factory > refinery > lab, no repeats, avoid dogs."""
    fr, pd, pa = geo(rng, info)
    s = head('I-05 spy_walk: spies on foot vs a base with dogs', info, rng, bot, 'dummy',
             COUNTRY(rng, 'allied'), COUNTRY(rng, 'soviet'), pa, pd, scripted(arm), (0, 0))
    F.base(s, 1, 'allied', fr.A, 'b', rng)
    d0 = min(fr.dist - 8, rng.randint(22, 30))
    s.spawn(1, 'SPY', fr.at(d0, 0), n=rng.randint(2, 3), tag='spy', role='force')
    s.spawn(2, 'NACNST', fr.D, tag='eyard', role='yard')
    s.spawn(2, 'NAHAND', off(fr.D, -6, -4), tag='ebar', role='bld')
    s.spawn(2, 'NAWEAP', off(fr.D, -6, 3), tag='eweap', role='bld')
    s.spawn(2, 'NAREFN', off(fr.D, 5, 4), tag='eref', role='bld')
    s.spawn(2, 'NATECH', off(fr.D, 5, -5), tag='elab', role='bld')
    s.spawn(2, 'NAPOWR', off(fr.D, 0, 6), tag='ebld', role='bld')
    s.spawn(2, 'DOG', off(fr.D, 6, -8), n=rng.randint(1, 2), tag='dog', role='mob')
    if arm == 's_lab':
        s.add('order 1 spy enter elab at=10')
    asserts = [] if scripted(arm) else [
        ('infil_order', {'type': 'SPY', 'order': ['ebar', 'eweap', 'eref', 'elab'], 'name': 'target_order'}),
        ('exch_ratio', {'min': 1.0, 'name': 'exchange_ge_1'})]
    return s, mkspec(3000, 'dummy', 'allied', 'soviet', [('trade', None, 0.5), ('exch', None, 0.5)], asserts,
                     {'s_lab': {}}, ['I-05'], ab=[('base', 's_lab')],
                     metrics=[('infiltrations', 'events', {'event': 'gone', 'owner': 1, 'type': 'SPY'})])


def f_heli_drop(rng, info, arm, bot):
    """I-06: a Nighthawk with engineers and Tanya in an IFV vs a base; arm walk puts the engineers on foot."""
    fr, pd, pa = geo(rng, info)
    eside = rng.choice(['soviet', 'yuri'])
    s = head('I-06 heli_drop: engineers by transport, Tanya by IFV', info, rng, bot, 'dummy',
             COUNTRY(rng, 'allied'), COUNTRY(rng, eside), pa, pd, False, (0, 0))
    F.base(s, 1, 'allied', fr.A, 'b', rng)
    d0 = min(fr.dist - 8, fr.dist * 0.6)
    if arm == 'walk':
        s.spawn(1, 'ENGINEER', fr.at(d0, 0), n=2, tag='eng', role='force')
    else:
        s.spawn(1, 'SHAD', fr.at(d0, 0), tag='hawk', role='force')
        ld(s, 'load hawk ENGINEER 2')
    s.spawn(1, 'FV', fr.at(d0, 3), tag='tfv', role='force')
    ld(s, 'load tfv TANY 1')
    F.base(s, 2, eside, fr.D, 'e', rng, extra=['fac', 'ref', 'bar'])
    s.spawn(2, rng.choice(L.DEF_GROUND[eside]), fr.at(rng.randint(8, 12), 0), tag='edef', role='def')
    asserts = [('events', {**CAPTURE, 'min': 1, 'name': 'captured'}),
               ('log_count', {'re': r'SC steal', 'min': 1, 'name': 'steal_lane'})] if arm == 'base' else []
    return s, mkspec(3000, 'dummy', 'allied', eside, [('kill', 'ebld', 0.4), ('kill', 'eyard', 0.3), ('exch', None, 0.3)],
                     asserts, {'walk': {}}, ['I-06'], ab=[('base', 'walk')], metrics=[M_CAPT])


def f_ivan_cluster(rng, info, arm, bot):
    """I-07: one Ivan near a tight building cluster and a tank pair: bomb the cluster vs bomb a tank (scripted)."""
    fr, pd, pa = geo(rng, info)
    eside = rng.choice(['allied', 'yuri'])
    s = head('I-07 ivan_cluster: lone Ivan vs a building cluster', info, rng, bot, 'dummy',
             COUNTRY(rng, 'soviet'), COUNTRY(rng, eside), pa, pd, scripted(arm), (0, 0))
    F.base(s, 1, 'soviet', fr.A, 'b', rng)
    b = L.BASE[eside]
    s.spawn(2, b['yard'], fr.D, tag='eyard', role='yard')
    cl = fr.at(rng.randint(14, 20), rng.randint(-6, 6))
    for k in range(rng.randint(3, 4)):
        s.spawn(2, b['power'], off(cl, 3 * (k % 2), 3 * (k // 2)), tag='ecl', role='bld')
    s.spawn(2, L.MBT[eside], off(cl, -6, 6), n=2, tag='etank', role='mob')
    s.spawn(1, 'IVAN', off(cl, 8, -2), tag='iv', role='force')
    if arm == 's_bld':
        s.add('order 1 iv attack ecl at=10')
    elif arm == 's_unit':
        s.add('order 1 iv attack etank at=10')
    asserts = [] if scripted(arm) else [('log_count', {'re': r'SC ivan bomb', 'min': 1, 'name': 'bomb_set'})]
    return s, mkspec(1500, 'dummy', 'soviet', eside, [('kill', 'ecl', 0.6), ('exch', None, 0.4)], asserts,
                     {'s_bld': {}, 's_unit': {}}, ['I-07'], ab=[('s_bld', 's_unit'), ('base', 's_bld')])


def f_commando(rng, info, arm, bot):
    """I-08: Tanya / SEAL single raid on an outpost with infantry; arm no_commando removes them."""
    fr, pd, pa = geo(rng, info)
    eside = rng.choice(['soviet', 'yuri'])
    ty = rng.choice(['TANY', 'GHOST'])
    s = head('I-08 commando: a commando vs an infantry outpost', info, rng, bot, 'dummy',
             COUNTRY(rng, 'allied'), COUNTRY(rng, eside), pa, pd, False, (0, 0))
    F.base(s, 1, 'allied', fr.A, 'b', rng)
    d0 = min(fr.dist - 8, fr.dist * 0.55)
    if arm != 'no_commando':
        s.spawn(1, ty, fr.at(d0, 0), n=rng.randint(1, 2), tag='cmd', role='force')
    s.spawn(1, 'E1', fr.at(d0 + 4, 0), n=3, tag='gi', role='force')
    F.base(s, 2, eside, fr.D, 'e', rng)
    po = fr.at(d0 - rng.randint(12, 18), rng.randint(-5, 5))
    s.spawn(2, L.BASE[eside]['ref'], po, tag='eout', role='bld')
    s.spawn(2, L.BASE[eside]['power'], off(po, 5, 0), tag='eout', role='bld')
    for t, k in F.mix(rng, L.INF[eside], rng.randint(6, 10)).items():
        s.spawn(2, t, off(po, rng.randint(-3, 3), 4), n=k, tag='einf', role='inf')
    asserts = [('kill_by', {'tag': 'einf', 'frac': 50, 'by': 2000, 'name': 'inf_cleared'}),
               ('exch_ratio', {'min': 1.0, 'name': 'exchange_ge_1'})] if arm == 'base' else []
    return s, mkspec(2500, 'dummy', 'allied', eside, [('kill', 'einf', 0.4), ('kill', 'eout', 0.3), ('exch', None, 0.3)],
                     asserts, {'no_commando': {}}, ['I-08'], ab=[('base', 'no_commando')])


def f_fwd_barracks(rng, info, arm, bot):
    """I-09: a forward barracks near the front; arm no_fwd has only the home one. Where are infantry born?"""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(SIDES)
    eside = L.other_side(side, rng)
    s = head('I-09 fwd_barracks: forward barracks relay', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, eside), pa, pd, False, (4000, 0))
    F.base(s, 1, side, fr.A, 'b', rng, extra=['bar', 'ref', 'power'])
    fwd = fr.at(fr.dist * 0.45, rng.randint(-5, 5))
    if arm != 'no_fwd':
        s.spawn(1, L.BASE[side]['bar'], fwd, tag='fwdbar', role='bld')
        s.spawn(1, L.BASE[side]['power'], off(fwd, 4, 0), tag='bbld', role='bld')
    s.spawn(1, L.MBT[side], fr.at(fr.dist * 0.4, 0), n=4, tag='front', role='force')
    F.base(s, 2, eside, fr.D, 'e', rng, extra=['bar'])
    for t, k in F.mix(rng, L.INF[eside] + L.TANKS[eside], rng.randint(4, 8)).items():
        s.spawn(2, t, fr.at(fr.dist * 0.3, rng.randint(-4, 4)), n=k, tag='emob', role='mob')
    f = fr.at(fr.dist * 0.4, 0)
    asserts = [('birth_near', {'types': L.INF[side] + ['E1', 'E2', 'INIT', 'GGI', 'FLAKT', 'BRUTE', 'DOG', 'ENGINEER'],
                               'anchor': 'fwdbar', 'r': 6, 'min_share': 50, 'name': 'born_forward'})] if arm == 'base' else []
    return s, mkspec(4000, 'dummy', side, eside, [('kill', 'emob', 0.5), ('exch', None, 0.5)], asserts,
                     {'no_fwd': {}}, ['I-09'], ab=[('base', 'no_fwd')],
                     metrics=[('front_units', 'stays_near', {'tags': ['-', 'front'], 'anchor': list(f), 'r': 12, 'min_share': 0})])


# ================================================================================================ D defence
def f_dfire(rng, info, arm, bot):
    """D-01: prism towers vs a heavy tank behind cheap infantry; s_auto = towers on auto (seat 1 dummy)."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(['allied', 'soviet'])
    tower = 'ATESLA' if side == 'allied' else 'TESLA'
    s = head('D-01 dfire: defensive towers vs a heavy behind a screen', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, 'soviet'), pd, pa, scripted(arm), (0, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'power'])
    for k in range(rng.randint(2, 3)):
        s.spawn(1, tower, fr.at(6, -4 + 4 * k), tag='tw', role='def')
    s.spawn(2, 'NACNST', fr.A, tag='eyard', role='yard')
    s.spawn(2, rng.choice(['APOC', 'HTNK', 'APOC']), fr.at(rng.randint(24, 30), 0), n=rng.randint(1, 2), tag='heavy', role='mob')
    s.spawn(2, 'E2', fr.at(rng.randint(16, 20), 0), n=rng.randint(3, 6), tag='cheap', role='inf')
    s.add(f'order 2 heavy attackmove {fr.D[0]} {fr.D[1]} at=10')
    s.add(f'order 2 cheap attackmove {fr.D[0]} {fr.D[1]} at=10')
    asserts = [] if scripted(arm) else [
        ('ttk_near', {'tag': 'heavy', 'anchor': 'tw', 'r': 9, 'max': 150, 'name': 'heavy_killed_fast'}),
        ('log_count', {'re': r'SC dfire', 'min': 1, 'name': 'dfire_orders'})]
    return s, mkspec(1500, 'dummy', side, 'soviet', [('survive', 'tw', 0.3), ('survive', 'bbld', 0.2),
                     ('kill', 'heavy', 0.3), ('exch', None, 0.2)], asserts, {'s_auto': {}}, ['D-01'],
                     ab=[('base', 's_auto')], metrics=[('heavy_ttk', 'ttk_near', {'tag': 'heavy', 'anchor': 'tw', 'r': 9, 'max': 99999})])


def f_tbunk(rng, info, arm, bot):
    """D-02: Yuri tank bunkers: filled with gattling tanks vs empty (scripted); bot never leaves one empty."""
    fr, pd, pa = geo(rng, info)
    eside = rng.choice(['allied', 'soviet'])
    s = head('D-02 tbunk: tank bunkers vs an attack wave', info, rng, bot, 'dummy',
             COUNTRY(rng, 'yuri'), COUNTRY(rng, eside), pd, pa, scripted(arm), (0, 0))
    F.base(s, 1, 'yuri', fr.D, 'b', rng, extra=['power', 'fac'])
    nb = rng.randint(2, 3)
    bunks = []
    for k in range(nb):
        s.spawn(1, 'NATBNK', fr.at(8, -5 + 5 * k), tag=f'tb{k}', role='def')
        bunks.append(f'tb{k}')
    s.spawn(1, 'YTNK', fr.at(4, 0), n=nb, tag='yt', role='force')
    s.spawn(1, 'LTNK', fr.at(3, 3), n=rng.randint(1, 3), tag='lt', role='force')
    if arm == 's_filled':
        for k in range(nb):
            ld(s, f'load tb{k} YTNK 1')
    s.spawn(2, L.BASE[eside]['yard'], fr.A, tag='eyard', role='yard')
    for t, k in F.mix(rng, L.TANKS[eside] + L.INF[eside], rng.randint(8, 14)).items():
        s.spawn(2, t, fr.at(rng.randint(28, 34), rng.randint(-4, 4)), n=k, tag='wave', role='mob')
    s.add(f'order 2 wave attackmove {fr.D[0]} {fr.D[1]} at={rng.randint(500, 900)}')
    asserts = [] if scripted(arm) else [
        ('occupy', {'tags': bunks, 'col': 'bunker', 'mode': 'share', 'from': 450, 'min_share': 70, 'name': 'bunkers_manned'}),
        ('bunker_types', {'allowed': ['YTNK'], 'name': 'gattling_only'})]
    return s, mkspec(3000, 'dummy', 'yuri', eside, [('survive', 'bbld', 0.3), ('kill', 'wave', 0.3), ('exch', None, 0.4)],
                     asserts, {'s_filled': {}, 's_empty': {}}, ['D-02'], ab=[('s_filled', 's_empty'), ('base', 's_filled')])


def f_bbunk(rng, info, arm, bot):
    """D-03: battle bunker with its own conscripts: full vs empty (scripted); bot keeps crews put."""
    fr, pd, pa = geo(rng, info)
    eside = rng.choice(['allied', 'yuri'])
    s = head('D-03 bbunk: battle bunkers + dedicated conscripts', info, rng, bot, 'dummy',
             COUNTRY(rng, 'soviet'), COUNTRY(rng, eside), pd, pa, scripted(arm), (0, 0))
    F.base(s, 1, 'soviet', fr.D, 'b', rng, extra=['bar'])
    nb = rng.randint(1, 2)
    for k in range(nb):
        c = fr.at(8, -4 + 8 * k)
        s.spawn(1, 'NABNKR', c, tag=f'bb{k}', role='def')
        if arm == 's_full':
            ld(s, f'load bb{k} E2 5')
        else:
            s.spawn(1, 'E2', off(c, 2, 2), n=5, tag='crew', role='force')
    s.spawn(1, 'HTNK', fr.at(3, 0), n=rng.randint(0, 3), tag='home', role='force')
    s.spawn(2, L.BASE[eside]['yard'], fr.A, tag='eyard', role='yard')
    for t, k in F.mix(rng, L.TANKS[eside] + L.INF[eside] * 2, rng.randint(8, 14)).items():
        s.spawn(2, t, fr.at(rng.randint(28, 34), rng.randint(-4, 4)), n=k, tag='wave', role='mob')
    s.add(f'order 2 wave attackmove {fr.D[0]} {fr.D[1]} at={rng.randint(600, 1000)}')
    bb = [f'bb{k}' for k in range(nb)]
    asserts = [] if scripted(arm) else [
        ('occupy', {'tags': bb, 'mode': 'share', 'from': 450, 'min_share': 70, 'name': 'bunker_manned'}),
        ('events', {'event': 'enter', 'owner': 1, 'type': 'E2', 'min': 3, 'name': 'crew_entered'}),
        ('events', {'event': 'exit', 'owner': 1, 'type': 'E2', 'until_loss': bb, 'max': 0, 'name': 'crew_not_pulled'})]
    return s, mkspec(3000, 'dummy', 'soviet', eside, [('survive', 'bbld', 0.3), ('kill', 'wave', 0.3), ('exch', None, 0.4)],
                     asserts, {'s_full': {}, 's_empty': {}}, ['D-03'], ab=[('s_full', 's_empty'), ('base', 's_full')])


def f_reactor(rng, info, arm, bot):
    """D-04: Yuri bio reactors with initiates standing by: do 5 go in and stay? (① power not in houses.tsv)"""
    fr, pd, pa = geo(rng, info)
    s = head('D-04 reactor: bio reactor + initiates', info, rng, bot, 'dummy',
             COUNTRY(rng, 'yuri'), COUNTRY(rng, 'allied'), pd, pa, False, (0, 0))
    F.base(s, 1, 'yuri', fr.D, 'b', rng, extra=['bar'])
    nr = rng.randint(1, 2)
    for k in range(nr):
        s.spawn(1, 'YAPOWR', off(fr.D, -8, -4 + 8 * k), tag=f'rx{k}', role='bld')
    s.spawn(1, 'INIT', off(fr.D, -3, 7), n=5 * nr, tag='init', role='force')
    s.spawn(2, 'GACNST', fr.A, tag='eyard', role='yard')
    rx = [f'rx{k}' for k in range(nr)]
    asserts = [('occupy', {'tags': rx, 'mode': 'count', 'from': 300, 'min': nr, 'name': 'reactors_manned'}),
               ('events', {'event': 'exit', 'owner': 1, 'type': 'INIT', 'until_loss': rx, 'max': 0, 'name': 'never_leave'})]
    return s, mkspec(1500, 'dummy', 'yuri', 'allied', [('survive', 'init', 1.0)], asserts, {}, ['D-04'])


def f_guard_mirage(rng, info, arm, bot):
    """D-05: prism + mirage push on the base while the army could be out; arm home0 keeps no home guard."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(['soviet', 'allied', 'yuri'])
    s = head('D-05 guard_mirage: prism/mirage push on the base', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, 'allied'), pd, pa, False, (0, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'ref', 'fac', 'bar'])
    mbt = L.MBT[side]
    s.spawn(1, mbt, fr.side_dir(rng.randint(-90, 90), 6), n=rng.randint(4, 6), tag='mbt', role='force')
    for t, k in F.mix(rng, L.TANKS[side] + L.INF[side], rng.randint(6, 10)).items():
        s.spawn(1, t, fr.side_dir(rng.randint(-60, 60), 9), n=k, tag='army', role='force')
    F.base(s, 2, 'allied', fr.A, 'e', rng, extra=['power', 'fac'])
    w = fr.side_dir(rng.randint(-60, 60), max(30, min(fr.dist - 10, rng.randint(36, 44))))
    s.spawn(2, 'SREF', w, n=rng.randint(2, 4), tag='wave', role='mob')
    s.spawn(2, 'MGTK', w, n=rng.randint(2, 3), tag='wave', role='mob')
    s.add(f'order 2 wave attackmove {fr.D[0]} {fr.D[1]} at={rng.randint(1200, 2200)}')
    asserts = [('mbt_home', {'trigger': 'wave', 'R': 22, 'types': [mbt, 'MTNK', 'HTNK', 'LTNK', 'APOC', 'TNKD'],
                             'r': 16, 'min': 2, 'name': 'mbt_at_home'}),
               ('no_dither', {'tag': 'mbt', 'window': 900, 'max_rev': 2, 'name': 'no_dither'})] if arm == 'base' else []
    return s, mkspec(4500, 'dummy', side, 'allied', [('survive', 'bbld', 0.3), ('survive', 'byard', 0.2),
                     ('kill', 'wave', 0.2), ('exch', None, 0.3)], asserts,
                     {'home0': {'scn': {'home_min_pct': 0, 'home_max_pct': 0, 'raid_cover_pct': 0}}}, ['D-05', 'V1-03'],
                     ab=[('base', 'home0')])


def f_disguise(rng, info, arm, bot):
    """D-06: parked mirage tanks near the base: not attacked before they act; killed soon after they open fire."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(['soviet', 'yuri'])
    t1 = rng.randint(800, 1200)
    s = head('D-06 disguise: mirage tanks parked near the base, open fire later', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, 'allied'), pd, pa, False, (0, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'ref'])
    for t, k in F.mix(rng, L.TANKS[side], rng.randint(4, 6)).items():
        s.spawn(1, t, fr.side_dir(180 + rng.randint(-30, 30), 6), n=k, tag='home', role='force')
    s.spawn(2, 'GACNST', fr.A, tag='eyard', role='yard')
    ang = rng.randint(-50, 50)
    s.spawn(2, 'MGTK', fr.side_dir(ang, rng.randint(13, 16)), n=rng.randint(2, 3), tag='mir', role='mob')
    s.add(f'order 2 mir attack bbld at={t1}')
    asserts = [('no_hit_before', {'tag': 'mir', 'until': t1, 'name': 'not_seen_through_early'}),
               ('kill_by', {'tag': 'mir', 'frac': 50, 'by': t1 + 600, 'name': 'found_after_fire'})]
    return s, mkspec(t1 + 1200, 'dummy', side, 'allied', [('kill', 'mir', 0.5), ('survive', 'bbld', 0.5)], asserts,
                     {}, ['D-06'], t1=t1)


def f_dogs(rng, info, arm, bot):
    """D-07: enemy spies walk in; dog posts vs none."""
    fr, pd, pa = geo(rng, info)
    s = head('D-07 dogs: enemy spies vs dog posts', info, rng, bot, 'dummy',
             COUNTRY(rng, 'soviet'), COUNTRY(rng, 'allied'), pd, pa, False, (0, 0))
    F.base(s, 1, 'soviet', fr.D, 'b', rng, extra=['power', 'fac', 'bar'])
    s.spawn(1, 'NATECH', fr.at(-6, 6), tag='blab', role='bld')
    count = rng.randint(2, 3)
    if arm != 'no_dogs':
        s.spawn(1, 'DOG', fr.at(4), n=count, tag='dogs', role='force')
    s.spawn(2, 'GACNST', fr.A, tag='eyard', role='yard')
    s.spawn(2, 'SPY', fr.at(9), n=rng.randint(2, 3), tag='spy', role='inf')
    x, y = fr.at(3)
    s.add(f'order 2 spy move {x} {y} at=10')
    s.add('order 2 spy enter blab at=120')
    asserts = [('events', {'event': 'gone', 'owner': 2, 'type': 'SPY', 'max': 0, 'name': 'no_infiltration'})] \
        if arm == 'base' else []
    return s, mkspec(2000, 'dummy', 'soviet', 'allied', [('kill', 'spy', 0.7), ('exch', None, 0.3)], asserts,
                     {'no_dogs': {}}, ['D-07'], ab=[('base', 'no_dogs')],
                     metrics=[('infiltrations', 'events', {'event': 'gone', 'owner': 2, 'type': 'SPY'})])


def f_home_choice(rng, info, arm, bot):
    """D-08: an enemy harvester near the base (not a raid) / a superior force parked outside (stay home)."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(SIDES)
    kind = rng.choice(['harv', 'strong'])
    s = head(f'D-08 home_choice: {kind}', info, rng, bot, 'dummy', COUNTRY(rng, side), COUNTRY(rng, 'soviet'),
             pd, pa, False, (0, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'ref'])
    s.spawn(1, L.MBT[side], fr.side_dir(rng.randint(-60, 60), 6), n=rng.randint(4, 6), tag='home', role='force')
    s.spawn(2, 'NACNST', fr.A, tag='eyard', role='yard')
    s.spawn(2, 'NAREFN', off(fr.A, 5, 0), tag='eref', role='bld')
    if kind == 'harv':
        s.spawn(2, 'HARV', fr.side_dir(rng.randint(-50, 50), rng.randint(15, 19)), tag='eharv', role='harv')
        asserts = [('keep_away', {'tag': 'home', 'from': 'eharv', 'r': 6, 'max_share': 10, 'name': 'ignore_harvester'})]
    else:
        for t, k in F.mix(rng, ['HTNK', 'HTNK', 'APOC', 'E2'], rng.randint(12, 16)).items():
            s.spawn(2, t, fr.side_dir(rng.randint(-40, 40), rng.randint(20, 24)), n=k, tag='strong', role='mob')
        asserts = [('stays_near', {'tag': 'home', 'anchor': 'home1', 'r': 14, 'min_share': 80, 'name': 'stay_home_vs_superior'})]
    return s, mkspec(2500, 'dummy', side, 'soviet', [('survive', 'home', 0.5), ('exch', None, 0.5)],
                     asserts if arm == 'base' else [], {}, ['D-08'], kind=kind)


def f_gcannon(rng, info, arm, bot):
    """D-09: grand cannon vs a building whose centre is out of range but a corner is in; s_auto = cannon on auto."""
    fr, pd, pa = geo(rng, info)
    s = head('D-09 gcannon: grand cannon cell attack past nominal range', info, rng, bot, 'dummy',
             'French', COUNTRY(rng, 'soviet'), pd, pa, scripted(arm), (0, 0))
    F.base(s, 1, 'allied', fr.D, 'b', rng, extra=['power', 'power'])
    g = fr.at(6, 0)
    s.spawn(1, 'GTGCAN', g, tag='gcan', role='def')
    s.spawn(2, 'NACNST', fr.A, tag='eyard', role='yard')
    t = fr.at(6 + 16 + rng.randint(0, 1), rng.randint(-2, 2))
    s.spawn(2, rng.choice(['NAWEAP', 'NAREFN', 'NARADR']), t, tag='etgt', role='bld')
    asserts = [] if scripted(arm) else [('kill_by', {'tag': 'etgt', 'frac': 100, 'by': 2000, 'name': 'reached_and_killed'})]
    return s, mkspec(2000, 'dummy', 'allied', 'soviet', [('kill', 'etgt', 1.0)], asserts, {'s_auto': {}}, ['D-09'],
                     ab=[('base', 's_auto')], time_obj='etgt')


def f_eng_repair(rng, info, arm, bot):
    """D-10: the construction yard is being shot; an engineer nearby should run in (full repair)."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(SIDES)
    s = head('D-10 eng_repair: engineer saves the yard', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, 'soviet'), pd, pa, False, (0, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'bar'])
    if arm != 'no_eng':
        s.spawn(1, 'ENGINEER', fr.side_dir(180, 6), n=rng.randint(1, 2), tag='eng', role='force')
    s.spawn(2, 'NACNST', fr.A, tag='eyard', role='yard')
    s.spawn(2, 'V3', fr.at(rng.randint(15, 17), 0), n=rng.randint(2, 3), tag='arty', role='mob')
    s.add('order 2 arty attack byard at=10')
    asserts = [('event_order', {'a': {'event': 'gone', 'owner': 1, 'type': 'ENGINEER'},
                                'b': {'event': ['death'], 'tag': 'byard'}, 'name': 'engineer_in_before_yard_dies'})] \
        if arm == 'base' else []
    return s, mkspec(2500, 'dummy', side, 'soviet', [('survive', 'byard', 0.7), ('survive', 'bbld', 0.3)], asserts,
                     {'no_eng': {}}, ['D-10'], ab=[('base', 'no_eng')],
                     metrics=[('yard_dead_at', 'kill_by', {'tag': 'byard', 'frac': 100, 'by': 99999})])


def f_anti_creep(rng, info, arm, bot):
    """D-11: the enemy puts a tower whose fire covers a building of ours; s_auto = our units only auto-fire."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(SIDES)
    eside = L.other_side(side, rng)
    s = head('D-11 anti_creep: enemy tower creeping on the base', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, eside), pd, pa, scripted(arm), (0, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'ref', 'bar'])
    for t, k in F.mix(rng, L.TANKS[side] + L.INF[side], rng.randint(6, 9)).items():
        s.spawn(1, t, fr.side_dir(180 + rng.randint(-40, 40), 7), n=k, tag='home', role='force')
    s.spawn(2, L.BASE[eside]['yard'], fr.A, tag='eyard', role='yard')
    tw = fr.at(rng.randint(11, 13), rng.randint(-3, 3))
    s.spawn(2, rng.choice(L.DEF_GROUND[eside]), tw, tag='etw', role='def')
    s.spawn(2, L.BASE[eside]['power'], off(tw, 0, 4), tag='epow', role='bld')
    asserts = [] if scripted(arm) else [('kill_by', {'tag': 'etw', 'frac': 100, 'by': 1500, 'name': 'tower_removed'})]
    return s, mkspec(2500, 'dummy', side, eside, [('kill', 'etw', 0.4), ('survive', 'bbld', 0.3), ('exch', None, 0.3)],
                     asserts, {'s_auto': {}}, ['D-11'], ab=[('base', 's_auto')], time_obj='etw')


def f_yuri_loop(rng, info, arm, bot):
    """D-12 (proxy): Yuri home guard vs two small raids from two sides in turn. The waypoint loop itself is an order
    detail not visible in track.tsv; checked: both raids cleared, no dithering."""
    fr, pd, pa = geo(rng, info)
    s = head('D-12 yuri_loop: alternating raids on a Yuri base', info, rng, bot, 'dummy',
             COUNTRY(rng, 'yuri'), COUNTRY(rng, 'soviet'), pd, pa, scripted(arm), (0, 0))
    F.base(s, 1, 'yuri', fr.D, 'b', rng, extra=['power', 'bar'])
    for t, k in F.mix(rng, ['INIT', 'INIT', 'LTNK', 'YTNK'], rng.randint(6, 9)).items():
        s.spawn(1, t, fr.side_dir(rng.randint(-30, 30), 5), n=k, tag='home', role='force')
    s.spawn(2, 'NACNST', fr.A, tag='eyard', role='yard')
    a1, a2 = rng.randint(50, 80), -rng.randint(50, 80)
    s.spawn(2, 'HTNK', fr.side_dir(a1, 24), n=2, tag='r1', role='mob')
    s.spawn(2, 'E2', fr.side_dir(a1, 24), n=3, tag='r1', role='mob')
    s.spawn(2, 'HTNK', fr.side_dir(a2, 24), n=2, tag='r2', role='mob')
    s.spawn(2, 'E2', fr.side_dir(a2, 24), n=3, tag='r2', role='mob')
    s.add(f'order 2 r1 attackmove {fr.D[0]} {fr.D[1]} at=200')
    s.add(f'order 2 r2 attackmove {fr.D[0]} {fr.D[1]} at={rng.randint(1300, 1700)}')
    asserts = [] if scripted(arm) else [
        ('kill_by', {'tag': 'r1', 'frac': 100, 'by': 2400, 'name': 'raid1_cleared'}),
        ('kill_by', {'tag': 'r2', 'frac': 100, 'by': 3200, 'name': 'raid2_cleared'}),
        ('no_dither', {'tag': 'home', 'window': 900, 'max_rev': 2, 'name': 'no_dither'})]
    return s, mkspec(3400, 'dummy', 'yuri', 'soviet', [('kill', 'r1', 0.25), ('kill', 'r2', 0.25), ('exch', None, 0.5)],
                     asserts, {'s_auto': {}}, ['D-12'], ab=[('base', 's_auto')])


def f_dither_bait(rng, info, arm, bot):
    """X-05: an enemy group swings between two points outside the base; home units should not swing with it.
    Arm no_hyst switches the home-defence hysteresis off (defend_hold / defend_margin / emergency dwell, calm)."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(SIDES)
    s = head('X-05 dither_bait: an enemy group swinging outside the base', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, 'soviet'), pd, pa, False, (0, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'ref', 'bar'])
    for t, k in F.mix(rng, [L.MBT[side]] * 2 + L.INF[side], rng.randint(6, 10)).items():
        s.spawn(1, t, fr.side_dir(rng.randint(-60, 60), 6), n=k, tag='home', role='force')
    s.spawn(2, 'NACNST', fr.A, tag='eyard', role='yard')
    p1, p2 = fr.at(rng.randint(14, 17), -12), fr.at(rng.randint(24, 28), 10)
    s.spawn(2, 'HTNK', p2, n=rng.randint(3, 5), tag='bait', role='mob')
    t, period = 100, rng.randint(350, 500)
    k = 0
    while t < 3400:
        p = p1 if k % 2 == 0 else p2
        s.add(f'order 2 bait move {p[0]} {p[1]} at={t}')
        t += period
        k += 1
    asserts = [('no_dither', {'tag': 'home', 'window': 900, 'max_rev': 1, 'name': 'no_dither'}),
               ('exch_ratio', {'min': 1.0, 'name': 'exch_ge_1'})]
    return s, mkspec(3600, 'dummy', side, 'soviet', [('survive', 'home', 0.4), ('kill', 'bait', 0.3), ('exch', None, 0.3)],
                     asserts, {'no_hyst': {'scn': {'defend_hold': 0, 'defend_margin': 0, 'emergency_dwell': 0,
                                                   'emergency_calm': 0}}}, ['X-05', 'V1-06'], ab=[('base', 'no_hyst')],
                     metrics=[('max_rev', 'no_dither_v', {'tag': 'home', 'window': 900})])


def _hold_scene(rng, info, arm, bot, title, opp, money, entries, extra_arms, ticks, ratio):
    fr, pd, pa = geo(rng, info)
    eside = rng.choice(['allied', 'yuri'])
    s = head(title, info, rng, bot, opp, COUNTRY(rng, 'soviet'), COUNTRY(rng, eside), pd, pa, False, (money, money))
    F.base(s, 1, 'soviet', fr.D, 'b', rng, extra=['power', 'bar', 'ref'])
    if arm != 'no_def':
        for k in range(rng.randint(1, 2)):
            s.spawn(1, 'TESLA', fr.at(7, -4 + 8 * k), tag='bdef', role='def')
        s.spawn(1, 'NABNKR', fr.at(9, 0), tag='bbk', role='def')
        ld(s, 'load bbk E2 5')
    for t, k in F.mix(rng, ['E2', 'E2', 'DOG', 'HTNK'], rng.randint(6, 9)).items():
        s.spawn(1, t, fr.at(4, rng.randint(-4, 4)), n=k, tag='home', role='force')
    F.base(s, 2, eside, fr.A, 'e', rng, extra=['bar', 'fac', 'ref'])
    n = int(rng.randint(9, 13) * ratio)
    for t, k in F.mix(rng, L.TANKS[eside] + L.INF[eside], n).items():
        s.spawn(2, t, fr.at(min(fr.dist - 10, rng.randint(26, 32)), rng.randint(-4, 4)), n=k, tag='wave', role='mob')
    if opp == 'dummy':
        s.add(f'order 2 wave attackmove {fr.D[0]} {fr.D[1]} at={rng.randint(400, 800)}')
    asserts = []
    if arm in ('base', 'turtle_on') and arm != 'no_def':
        asserts = [('stays_near', {'tag': 'home', 'anchor': 'bdef', 'r': 9, 'when': ['wave', 14], 'min_share': 70,
                                   'name': 'fight_under_towers'}),
                   ('exch_ratio', {'min': 1.5, 'name': 'exch_ge_1_5'})]
    return s, mkspec(ticks, opp, 'soviet', eside, [('survive', 'bbld', 0.25), ('survive', 'byard', 0.15),
                     ('kill', 'wave', 0.2), ('exch', None, 0.4)], asserts, dict(extra_arms, no_def={}), entries,
                     ab=[('base', 'no_def')] + [('base', a) for a in extra_arms])


def f_turtle(rng, info, arm, bot):
    """X-06: vs a richer opponent: cheap infantry + battle bunker + tesla coils, fight under cover. Arms turtle_on
    (TURTLE posture on from frame 0) and no_def (no coils / bunker)."""
    opp = F.pick_opp(rng, {'brutal': 2, 'vera': 1})
    return _hold_scene(rng, info, arm, bot, 'X-06 turtle: hold vs an economy-rich opponent', opp, 3000, ['X-06'],
                       {'turtle_on': {'scn': {'turtle': 1, 'turtle_from': 0}}}, 6000, 1.5)


def f_tesla_hold(rng, info, arm, bot):
    """X-07: coils + battle bunker vs a wave: fight in range of the coils, don't chase. Arm chase widens the defence
    zone (defend_radius_most / defend_margin); no_def removes the coils."""
    return _hold_scene(rng, info, arm, bot, 'X-07 tesla_hold: low-loss defence under coils', 'dummy', 0, ['X-07'],
                       {'chase': {'scn': {'defend_radius_most': 60, 'defend_margin': 20}}}, 3500, 1.2)


# ================================================================================================ C engagement
def _clash(rng, info, arm, bot, title, own, enemy, entries, asserts, extra_arms=None, ticks=3000, eside=None,
           side=None, advance=False, edefs=(), score=None, ab=None, tags=('grp', 'emob'), metrics=()):
    """Generic clash: the bot's group at 55% of the way, an enemy group (and defences) at 30%; s_amove = the same
    group scripted to attack-move into the enemy (no micro)."""
    fr, pd, pa = geo(rng, info)
    side = side or rng.choice(SIDES)
    eside = eside or L.other_side(side, rng)
    s = head(title, info, rng, bot, 'dummy', COUNTRY(rng, side), COUNTRY(rng, eside), pa, pd, scripted(arm), (0, 0))
    F.base(s, 1, side, fr.A, 'b', rng)
    F.base(s, 2, eside, fr.D, 'e', rng)
    dme, den = fr.dist * 0.55, fr.dist * 0.3
    if advance:
        den = dme - 8
    own_tags = []
    for t, k, hp in own(rng, side):
        tg = hp[1] if isinstance(hp, tuple) else tags[0]
        if tg not in own_tags:
            own_tags.append(tg)
        s.spawn(1, t, fr.at(dme, rng.randint(-3, 3)), n=k, tag=hp[1] if isinstance(hp, tuple) else tags[0],
                role='force', hp=hp[0] if isinstance(hp, tuple) else hp)
    for t, k, hp in enemy(rng, eside):
        s.spawn(2, t, fr.at(den, rng.randint(-4, 4)), n=k, tag=hp[1] if isinstance(hp, tuple) else tags[1],
                role='mob', hp=hp[0] if isinstance(hp, tuple) else hp)
    if advance:
        x, y = fr.at(dme + 3)
        s.add(f'order 2 {tags[1]} attackmove {x} {y} at=10')
    for ty, d, sd, tg in edefs:
        s.spawn(2, ty, fr.at(den + d, sd), tag=tg, role='def')
    if arm == 's_amove':
        tgt = fr.at(den - 4, 0)
        for tg in own_tags:
            s.add(f'order 1 {tg} attackmove {tgt[0]} {tgt[1]} at=10')
    arms = {'s_amove': {}}
    arms.update(extra_arms or {})
    return s, mkspec(ticks, 'dummy', side, eside, score or [('kill', tags[1], 0.4), ('trade', None, 0.3),
                     ('exch', None, 0.3)], [] if scripted(arm) else asserts, arms, entries,
                     ab=ab or [('base', 's_amove')], metrics=metrics)


def f_guardrail(rng, info, arm, bot):
    """C-01: terror drones inside our tanks (refused attacks) + a damaged tank at the factory exit; retries capped."""
    fr, pd, pa = geo(rng, info)
    side = 'soviet'
    s = head('C-01 guardrail: drones in our tanks, refused orders', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, 'soviet'), pd, pa, False, (5000, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'ref', 'fac'])
    s.spawn(1, 'NADEPT', off(fr.D, -6, -6), tag='depot', role='bld')
    s.spawn(1, 'HTNK', fr.side_dir(rng.randint(-50, 50), 8), n=rng.randint(4, 7), tag='t', role='force')
    s.spawn(2, 'NACNST', fr.A, tag='eyard', role='yard')
    s.spawn(2, 'DRON', fr.side_dir(rng.randint(-50, 50), 16), n=rng.randint(4, 6), tag='dron', role='mob')
    s.add('order 2 dron attack t at=5')
    asserts = [('log_kv', {'prefix': 'SC guard f=', 'key': 'refuse_skips', 'min': 0, 'name': 'refuse_logged'}),
               ('log_kv', {'prefix': 'SC guard f=', 'key': 'bad_targets', 'max': 2, 'name': 'bad_targets_held'}),
               ('lonely_deaths', {'r': 3, 'max': 0, 'name': 'no_friendly_kill'})]
    return s, mkspec(1800, 'dummy', side, 'soviet', [('trade', None, 0.6), ('kill', 'dron', 0.4)],
                     asserts if arm == 'base' else [], {}, ['C-01'])


def f_friendly(rng, info, arm, bot):
    """C-02: enemy infantry walks into our splash-weapon group (V3/flak tracks/apocalypse); no own unit may die with
    no enemy near it (friendly fire)."""
    def own(r, side):
        return [('V3', 2, None), ('HTK', 2, None), ('APOC', 1, None), ('E2', 4, None)]

    def enemy(r, eside):
        return [(L.INF[eside][0], r.randint(6, 10), None)]
    return _clash(rng, info, arm, bot, 'C-02 friendly: splash weapons with enemies among our units', own, enemy, ['C-02'],
                  [('lonely_deaths', {'r': 4, 'max': 0, 'name': 'no_friendly_kill'}),
                   ('log_kv', {'prefix': 'SC guard f=', 'key': 'ff_allowed', 'max': 0, 'name': 'ff_allowed_0'})],
                  side='soviet', ticks=2000)


def f_focus(rng, info, arm, bot):
    """C-03: even tank fight with enemy hp mixed: focus fire (bot) vs scripted attack-move."""
    def own(r, side):
        return [(L.MBT[side], r.randint(6, 8), None)]

    def enemy(r, eside):
        return [(L.MBT[eside], 2, 30), (L.MBT[eside], 2, 60), (L.MBT[eside], r.randint(2, 4), None)]
    return _clash(rng, info, arm, bot, 'C-03 focus: focus fire vs attack-move', own, enemy, ['C-03'],
                  [('exch_ratio', {'min': 1.2, 'name': 'exch_ge_1_2'}),
                   ('before', {'a': ('first_loss', 'emob'), 'b': ('first_loss', 'grp'), 'name': 'first_kill_first'}),
                   ('log_kv', {'prefix': 'SC target f=', 'key': 'dead_skipped', 'min': 0, 'name': 'dead_skips_logged'})])


def f_retreat(rng, info, arm, bot):
    """C-04 / V1-06: our group meets a stronger force + a tower: retreat and don't swing back and forth.
    Arm no_retreat sets the retreat/rout odds to 0."""
    def own(r, side):
        return [(L.MBT[side], r.randint(5, 7), None)]

    def enemy(r, eside):
        return [(t, k, None) for t, k in F.mix(r, L.TANKS[eside], r.randint(9, 12)).items()]
    return _clash(rng, info, arm, bot, 'C-04 retreat: outnumbered group', own, enemy, ['C-04', 'V1-06', 'X-11', 'V1-15'],
                  [('no_dither', {'tag': 'grp', 'window': 900, 'max_rev': 1, 'name': 'no_dither'}),
                   ('exch_ratio', {'min': 1.0, 'name': 'exchange_ge_1'})],
                  extra_arms={'no_retreat': {'scn': {'retreat_pct': 0, 'rout_pct': 0, 'home_retreat_pct': 0,
                                                     'home_rout_pct': 0}}},
                  ab=[('base', 'no_retreat'), ('base', 's_amove')],
                  score=[('trade', None, 0.6), ('exch', None, 0.4)])


def f_pullback(rng, info, arm, bot):
    """C-05: half-dead members (40-45% hp, above the repair line) step back in an even fight."""
    def own(r, side):
        return [(L.MBT[side], r.randint(4, 6), None), (L.MBT[side], r.randint(2, 3), (44, 'weak'))]

    def enemy(r, eside):
        return [(L.MBT[eside], r.randint(5, 7), None)]
    return _clash(rng, info, arm, bot, 'C-05 pullback: low-health members in an even fight', own, enemy, ['C-05'],
                  [('pull_back', {'tag': 'weak', 'enemy': 'emob', 'r': 8, 'window': 300, 'back': 3, 'min_share': 50,
                                  'name': 'weak_step_back'}),
                   ('log_kv', {'prefix': 'SC target f=', 'key': 'pullbacks', 'min': 1, 'name': 'pullbacks_logged'})],
                  score=[('trade', None, 0.4), ('kill', 'emob', 0.3), ('exch', None, 0.3)],
                  metrics=[('weak_alive', 'survive', {'tag': 'weak', 'min': 0})])


def f_disk_first(rng, info, arm, bot):
    """C-06b: saucers + a kirov on the base; mobile AA should shoot the saucers first (keep power)."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(['allied', 'soviet'])
    s = head('C-06 disk_first: saucers and a kirov on the base', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, 'yuri'), pd, pa, scripted(arm), (0, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'ref', 'fac'])
    s.spawn(1, L.MOBILE_AA[side][0], fr.side_dir(rng.randint(-60, 60), 5), n=rng.randint(3, 5), tag='aa', role='aa')
    s.spawn(2, 'YACNST', fr.A, tag='eyard', role='yard')
    s.spawn(2, 'DISK', fr.side_dir(rng.randint(-40, 40), 26), n=rng.randint(2, 3), tag='disk', role='air')
    s.spawn(2, 'ZEP', fr.side_dir(rng.randint(-40, 40), 22), n=1, tag='zep', role='air')
    s.add('order 2 disk attack bbld at=10')
    s.add('order 2 zep attack byard at=10')
    asserts = [] if scripted(arm) else [
        ('dmg_first', {'a': 'disk', 'b': 'zep', 'name': 'disk_hit_first'}),
        ('log_kv', {'prefix': 'SC target2', 'key': 'disk_first', 'min': 1, 'name': 'disk_first_logged'})]
    return s, mkspec(2500, 'dummy', side, 'yuri', [('kill', 'disk', 0.3), ('survive', 'bbld', 0.3), ('kill', 'zep', 0.2),
                     ('exch', None, 0.2)], asserts, {'s_auto': {}}, ['C-06'], ab=[('base', 's_auto')])


def f_siege(rng, info, arm, bot):
    """C-08: a weak group vs a repaired defence (give up) / a strong group (kill it)."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(['allied', 'soviet'])
    strong = rng.random() < 0.4
    s = head('C-08 siege: knock down a building being repaired', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, 'soviet'), pa, pd, False, (0, 8000))
    F.base(s, 1, side, fr.A, 'b', rng)
    s.spawn(2, 'NACNST', fr.D, tag='eyard', role='yard')
    s.spawn(2, 'NAPOWR', off(fr.D, 5, 0), tag='ebld', role='bld')
    tb = fr.at(rng.randint(14, 20), rng.randint(-4, 4))
    s.spawn(2, rng.choice(['NABNKR', 'NAPOWR', 'NAREFN']), tb, tag='etgt', role='bld')
    s.add('order 2 etgt repair at=5')
    if strong:
        s.spawn(1, L.MBT[side], off(tb, 9, 0), n=rng.randint(6, 8), tag='grp', role='force')
    else:
        s.spawn(1, L.INF[side][0], off(tb, 9, 0), n=rng.randint(2, 3), tag='grp', role='force')
    asserts = [('kill_by', {'tag': 'etgt', 'frac': 100, 'by': 2500, 'name': 'strong_kills'})] if strong else \
        [('gives_up', {'tag': 'grp', 'target': 'etgt', 'r': 7, 'tail': 30, 'max_share': 30, 'name': 'weak_gives_up'})]
    return s, mkspec(3000, 'dummy', side, 'soviet', [('kill', 'etgt', 0.5), ('trade', None, 0.5)],
                     asserts if arm == 'base' else [], {}, ['C-08'], strong=strong)


def f_ungarrison(rng, info, arm, bot):
    """C-09: an occupied civilian building on the way; shoot it from outside its reach vs attack-move past it."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(['soviet', 'allied'])
    eside = rng.choice(['allied', 'soviet'])
    s = head('C-09 ungarrison: a garrisoned building on the road', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, eside), pa, pd, scripted(arm), (0, 0))
    F.base(s, 1, side, fr.A, 'b', rng)
    F.base(s, 2, eside, fr.D, 'e', rng)
    g = fr.at(fr.dist * 0.4, rng.randint(-2, 2))
    s.spawn('Neutral', rng.choice(['CACITY01', 'CACITY02', 'CACITY03']), g, tag='garr', role='civ')
    s.spawn(2, L.INF[eside][0], off(g, 0, 3), n=rng.randint(4, 6), tag='occ', role='inf')
    s.add(f'order 2 occ enter garr at=1')
    long = 'V3' if side == 'soviet' else 'SREF'
    dme = fr.dist * 0.4 + rng.randint(16, 20)
    s.spawn(1, L.MBT[side], fr.at(dme, 0), n=rng.randint(4, 6), tag='grp', role='force')
    s.spawn(1, long, fr.at(dme + 2, 0), n=2, tag='long', role='force')
    if arm == 's_amove':
        tgt = fr.at(8, 0)
        s.add(f'order 1 grp attackmove {tgt[0]} {tgt[1]} at=10')
        s.add(f'order 1 long attackmove {tgt[0]} {tgt[1]} at=10')
    asserts = [] if scripted(arm) else [
        ('keep_away', {'tags': ['grp'], 'from': 'garr', 'r': 7, 'max_share': 30, 'until_kill': ('occ', 100), 'name': 'outside_reach'}),
        ('log_kv', {'prefix': 'SC target3', 'key': 'ug_out', 'min': 1, 'name': 'ug_logged'})]
    return s, mkspec(3500, 'dummy', side, eside, [('kill', 'occ', 0.4), ('trade', None, 0.3), ('exch', None, 0.3)],
                     asserts, {'s_amove': {}}, ['C-09', 'G-05'], ab=[('base', 's_amove')])


def f_prism_push(rng, info, arm, bot):
    """C-10: prism + mirage push on a Yuri base with a psychic sensor: stop to fire, keep off infantry and the sensor."""
    fr, pd, pa = geo(rng, info)
    s = head('C-10 prism_push: prism/mirage vs a Yuri base with a psychic sensor', info, rng, bot, 'dummy',
             COUNTRY(rng, 'allied'), COUNTRY(rng, 'yuri'), pa, pd, scripted(arm), (0, 0))
    F.base(s, 1, 'allied', fr.A, 'b', rng)
    dme = min(fr.dist - 10, rng.randint(30, 38))
    s.spawn(1, 'SREF', fr.at(dme + 2, 0), n=rng.randint(2, 4), tag='prism', role='force')
    s.spawn(1, 'MGTK', fr.at(dme, 2), n=rng.randint(2, 4), tag='mirage', role='force')
    F.base(s, 2, 'yuri', fr.D, 'e', rng, extra=['bar', 'ref'])
    s.spawn(2, 'NAPSIS', fr.at(4, rng.randint(-5, 5)), tag='psis', role='bld')
    for i in range(2):
        s.spawn(2, 'YAGGUN', fr.at(8, -5 + 10 * i), tag='edef', role='def')
    s.spawn(2, 'INIT', fr.at(10, 0), n=rng.randint(3, 6), tag='einf', role='inf')
    if arm == 's_amove':
        s.add(f'order 1 prism attackmove {fr.D[0]} {fr.D[1]} at=10')
        s.add(f'order 1 mirage attackmove {fr.D[0]} {fr.D[1]} at=10')
    asserts = [] if scripted(arm) else [
        ('keep_away', {'tag': 'mirage', 'from': 'psis', 'r': 15, 'max_share': 10, 'name': 'mirage_off_sensor'}),
        ('keep_away', {'tag': 'prism', 'from': 'einf', 'r': 3, 'max_share': 15, 'name': 'prism_off_infantry'})]
    return s, mkspec(4000, 'dummy', 'allied', 'yuri', [('kill', 'edef', 0.3), ('kill', 'eyard', 0.2),
                     ('trade', None, 0.2), ('exch', None, 0.3)], asserts, {'s_amove': {}}, ['C-10'],
                     ab=[('base', 's_amove')])


def f_chrono_leg(rng, info, arm, bot):
    """C-11: chrono legionnaires with IFVs around vs a Yuri tank bunker: no bunker targets, never in an IFV."""
    fr, pd, pa = geo(rng, info)
    s = head('C-11 chrono_leg: chrono legionnaires vs a tank bunker', info, rng, bot, 'dummy',
             COUNTRY(rng, 'allied'), COUNTRY(rng, 'yuri'), pa, pd, False, (0, 0))
    F.base(s, 1, 'allied', fr.A, 'b', rng)
    dme = min(fr.dist - 10, fr.dist * 0.55)
    s.spawn(1, 'CLEG', fr.at(dme, 0), n=rng.randint(2, 4), tag='cleg', role='force')
    s.spawn(1, 'FV', fr.at(dme, 3), n=2, tag='ifv', role='force')
    s.spawn(1, 'MTNK', fr.at(dme + 2, -2), n=2, tag='grp', role='force')
    F.base(s, 2, 'yuri', fr.D, 'e', rng)
    tb = fr.at(fr.dist * 0.3, 0)
    s.spawn(2, 'NATBNK', tb, tag='tbnk', role='def')
    ld(s, 'load tbnk YTNK 1')
    s.spawn(2, 'INIT', off(tb, 3, 3), n=3, tag='einf', role='inf')
    asserts = [('events', {'event': 'enter', 'owner': 1, 'type': 'CLEG', 'max': 0, 'name': 'no_cleg_in_ifv'}),
               ('log_kv', {'prefix': 'SC target3', 'key': 'cleg_bunker', 'max': 0, 'name': 'no_bunker_target'})]
    return s, mkspec(3000, 'dummy', 'allied', 'yuri', [('kill', 'einf', 0.5), ('exch', None, 0.5)],
                     asserts if arm == 'base' else [], {}, ['C-11'])


def f_yard_cell(rng, info, arm, bot):
    """C-12: army vs the enemy yard: cell attack on the yard's upper cell (bot) vs scripted plain attack."""
    def own(r, side):
        return [(L.MBT[side], r.randint(6, 9), None)]

    def enemy(r, eside):
        return [(L.INF[eside][0], 2, None)]
    s, spec = _clash(rng, info, arm, bot, 'C-12 yard_cell: knock down the construction yard', own, enemy, ['C-12'],
                     [('kill_by', {'tag': 'eyard', 'frac': 100, 'by': 2500, 'name': 'yard_down'}),
                      ('log_kv', {'prefix': 'SC target3', 'key': 'yard_force', 'min': 1, 'name': 'yard_force_logged'})],
                     score=[('kill', 'eyard', 0.6), ('exch', None, 0.4)])
    spec['time_obj'] = 'eyard'
    return s, spec


def f_v3_volley(rng, info, arm, bot):
    """C-13: V3 salvo vs patriots: all launchers at once vs one by one (scripted); escort holds out of range."""
    fr, pd, pa = geo(rng, info)
    s = head('C-13 v3_volley: V3 salvo vs patriots', info, rng, bot, 'dummy',
             COUNTRY(rng, 'soviet'), COUNTRY(rng, 'allied'), pa, pd, scripted(arm), (0, 0))
    F.base(s, 1, 'soviet', fr.A, 'b', rng)
    dme = min(fr.dist - 10, rng.randint(28, 34))
    nv = 4
    for i in range(nv):
        s.spawn(1, 'V3', fr.at(dme + 2, -3 + 2 * i), tag=f'v{i}', role='force')
    s.spawn(1, 'HTNK', fr.at(dme, 0), n=rng.randint(3, 5), tag='esc', role='force')
    F.base(s, 2, 'allied', fr.D, 'e', rng, extra=['power'])
    for i in range(rng.randint(1, 2)):
        s.spawn(2, 'NASAM', fr.at(7, -3 + 6 * i), tag='eaa', role='aa')
    s.spawn(2, 'ATESLA', fr.at(9, 0), tag='edef', role='def')
    for i in range(nv):
        if arm == 's_volley':
            s.add(f'order 1 v{i} attack eaa at=10')
        elif arm == 's_trickle':
            s.add(f'order 1 v{i} attack eaa at={10 + 300 * i}')
    vs = [f'v{i}' for i in range(nv)]
    asserts = [] if scripted(arm) else [
        ('keep_away', {'tag': 'esc', 'from': ['edef', 'eaa'], 'r': 9, 'max_share': 25, 'until_kill': ('edef', 100),
                       'name': 'escort_out_of_range'}),
        ('log_kv', {'prefix': 'SC target3', 'key': 'v3_salvos', 'min': 1, 'name': 'salvo_logged'})]
    return s, mkspec(3500, 'dummy', 'soviet', 'allied', [('kill', 'eaa', 0.4), ('kill', 'edef', 0.2), ('exch', None, 0.4)],
                     asserts, {'s_volley': {}, 's_trickle': {}}, ['C-13', 'V1-07'], time_obj='eaa',
                     ab=[('s_volley', 's_trickle'), ('base', 's_volley')],
                     metrics=[('v3_alive', 'survive', {'tags': vs, 'min': 0})])


def f_roles(rng, info, arm, bot):
    """C-14: mixed army vs mixed army: role-scored targets vs attack-move."""
    def own(r, side):
        return [(L.MBT[side], r.randint(3, 5), None), ({'allied': 'GGI', 'soviet': 'FLAKT', 'yuri': 'YTNK'}[side], 3, None),
                (L.INF[side][0], r.randint(3, 5), None)]

    def enemy(r, eside):
        return [(t, k, None) for t, k in F.mix(r, L.TANKS[eside] + L.INF[eside], r.randint(9, 13)).items()]
    return _clash(rng, info, arm, bot, 'C-14 roles: mixed vs mixed', own, enemy, ['C-14', 'V1-01'],
                  [('exch_ratio', {'min': 1.0, 'name': 'exch_ge_1'})], advance=True)


def f_dog_kite(rng, info, arm, bot):
    """C-15: rhinos + dogs vs infantry + a few tanks: kiting (bot) vs scripted attack-move."""
    def own(r, side):
        return [('HTNK', r.randint(3, 5), None), ('DOG', r.randint(3, 5), None)]

    def enemy(r, eside):
        return [('E1', r.randint(6, 9), None), ('MTNK', r.randint(1, 3), None)]
    return _clash(rng, info, arm, bot, 'C-15 dog_kite: tanks mixed with dogs', own, enemy, ['C-15'],
                  [('exch_ratio', {'min': 1.0, 'name': 'exch_ge_1'})], advance=True, side='soviet', eside='allied')


def f_crush(rng, info, arm, bot):
    """C-16: tanks vs infantry without anti-tank: crush (bot) vs scripted attack-move (fire only)."""
    def own(r, side):
        return [(L.MBT[side], r.randint(3, 5), None)]

    def enemy(r, eside):
        return [(L.INF[eside][0], r.randint(8, 12), None)]
    s, spec = _clash(rng, info, arm, bot, 'C-16 crush: tanks vs a crowd', own, enemy, ['C-16'],
                     [('kill_by', {'tag': 'emob', 'frac': 80, 'by': 1500, 'name': 'crowd_gone'})],
                     score=[('kill', 'emob', 0.5), ('trade', None, 0.2), ('exch', None, 0.3)], ticks=2000)
    spec['time_obj'] = 'emob'
    return s, spec


def f_cleanup(rng, info, arm, bot):
    """C-17: end game: a handful of scattered enemy buildings left; clear them all."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(SIDES)
    eside = L.other_side(side, rng)
    s = head('C-17 cleanup: the last scattered buildings', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, eside), pa, pd, False, (0, 0))
    F.base(s, 1, side, fr.A, 'b', rng)
    s.spawn(1, L.MBT[side], fr.at(fr.dist * 0.6, 0), n=rng.randint(5, 7), tag='grp', role='force')
    b = L.BASE[eside]
    s.spawn(2, b['power'], fr.D, tag='left', role='bld')
    for i in range(rng.randint(2, 4)):
        s.spawn(2, rng.choice([b['power'], b['bar'], b['ref']]), fr.side_dir(rng.randint(-120, 120), rng.randint(8, 25)),
                tag='left', role='bld')
    asserts = [('kill_by', {'tag': 'left', 'frac': 100, 'by': 4000, 'name': 'all_cleared'})]
    return s, mkspec(4500, 'dummy', side, eside, [('kill', 'left', 1.0)], asserts if arm == 'base' else [], {},
                     ['C-17'], time_obj='left')


def f_drone_bite(rng, info, arm, bot):
    """X-13 (defence side): terror drones bite our tanks; bitten tanks go to the depot. Arm no_depot."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(['allied', 'soviet'])
    s = head('X-13 drone_bite: terror drones on our tanks', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, 'soviet'), pd, pa, False, (2000, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'fac'])
    if arm != 'no_depot':
        s.spawn(1, 'GADEPT' if side == 'allied' else 'NADEPT', fr.side_dir(180, 7), tag='depot', role='bld')
    s.spawn(1, L.MBT[side], fr.side_dir(rng.randint(-40, 40), 9), n=rng.randint(4, 6), tag='t', role='force')
    s.spawn(2, 'NACNST', fr.A, tag='eyard', role='yard')
    s.spawn(2, 'DRON', fr.side_dir(rng.randint(-40, 40), 20), n=rng.randint(2, 4), tag='dron', role='mob')
    s.add('order 2 dron attack t at=5')
    asserts = [('first_near', {'tag': 't', 'a': 'depot', 'b': [0, 0], 'r': 3, 'name': 'bitten_to_depot'}),
               ('exch_ratio', {'min': 1.0, 'name': 'exchange_ge_1'})] if arm == 'base' else []
    return s, mkspec(2000, 'dummy', side, 'soviet', [('trade', None, 0.7), ('kill', 'dron', 0.3)], asserts,
                     {'no_depot': {}}, ['X-13'], ab=[('base', 'no_depot')])


# ================================================================================================ G garrison
CIVS = ['CACITY01', 'CACITY02', 'CACITY03']


def _civs(s, rng, fr, n, dmin, dmax, ang=(-150, 150), tag='civ'):
    out = []
    for i in range(n):
        c = fr.side_dir(rng.randint(*ang), rng.randint(dmin, dmax))
        tg = f'{tag}{i}'
        s.spawn('Neutral', rng.choice(CIVS), c, tag=tg, role='civ')
        out.append((tg, c))
    return out


def f_garrison_spread(rng, info, arm, bot):
    """G-01: civilian buildings within 21 cells and spare infantry; one per building first (bot), scripted
    garrison vs none for the usefulness."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(SIDES)
    eside = L.other_side(side, rng)
    s = head('G-01 garrison_spread: houses around the base', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, eside), pd, pa, scripted(arm), (0, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'bar'])
    civ = _civs(s, rng, fr, rng.randint(3, 5), 9, 20, ang=(-70, 70))
    inf = {'allied': 'E1', 'soviet': 'E2', 'yuri': 'INIT'}[side]
    if arm == 's_garrison':
        for tg, c in civ:
            garrison(s, 1, tg, c, inf, 2)
    s.spawn(1, inf, fr.side_dir(180, 5), n=8 if arm != 's_garrison' else max(0, 8 - 2 * len(civ)) or 1, tag='inf',
            role='force')
    s.spawn(2, L.BASE[eside]['yard'], fr.A, tag='eyard', role='yard')
    for t, k in F.mix(rng, L.INF[eside] + L.TANKS[eside], rng.randint(8, 12)).items():
        s.spawn(2, t, fr.at(min(fr.dist - 8, 32), rng.randint(-4, 4)), n=k, tag='wave', role='mob')
    s.add(f'order 2 wave attackmove {fr.D[0]} {fr.D[1]} at={rng.randint(1200, 1600)}')
    tags = [tg for tg, _ in civ]
    asserts = [] if scripted(arm) else [
        ('occupy', {'tags': tags, 'mode': 'count', 'to': 1200, 'min': min(3, len(tags)), 'name': 'spread_one_each'}),
        ('occupy', {'tags': tags, 'mode': 'count', 'min': 1, 'name': 'any_garrison'})]
    return s, mkspec(3500, 'dummy', side, eside, [('survive', 'bbld', 0.3), ('kill', 'wave', 0.3), ('exch', None, 0.4)],
                     asserts, {'s_garrison': {}, 's_none': {}}, ['G-01'], ab=[('s_garrison', 's_none'), ('base', 's_none')],
                     metrics=[('occupied', 'occupy', {'tags': tags, 'mode': 'count', 'min': 0})])


def f_garrison_flex(rng, info, arm, bot):
    """G-02: a full garrison under heavy fire: occupants leave at red hp (keep 1), re-enter later."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(['allied', 'soviet'])
    s = head('G-02 garrison_flex: garrisoned house under fire', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, 'soviet'), pd, pa, False, (0, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'bar'])
    (tg, c), = _civs(s, rng, fr, 1, 9, 12, ang=(-30, 30))
    inf = 'E1' if side == 'allied' else 'E2'
    garrison(s, 1, tg, c, inf, 6, order=False)    # bot seat: it must garrison them itself
    s.spawn(2, 'NACNST', fr.A, tag='eyard', role='yard')
    a = fr.at(min(fr.dist - 8, 28), 0)
    s.spawn(2, 'V3', a, n=2, tag='arty', role='mob')
    s.add(f'order 2 arty attack {tg} at=50')
    asserts = [('events', {'event': 'exit', 'owner': 1, 'min': 3, 'name': 'left_before_collapse'}),
               ('occupy', {'tags': [tg], 'mode': 'share', 'from': 300, 'min_share': 60, 'any_owner': False,
                           'name': 'kept_occupied'})]
    return s, mkspec(3000, 'dummy', side, 'soviet', [('survive', f'{tg}.in', 1.0)],
                     asserts if arm == 'base' else [], {}, ['G-02'])


def f_garrison_value(rng, info, arm, bot):
    """G-03: houses at different spots; an attack comes from a known direction: occupy the ones on its road first."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(SIDES)
    s = head('G-03 garrison_value: which house first', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, 'soviet'), pd, pa, False, (0, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'bar'])
    road = [('civr', fr.at(rng.randint(11, 15), rng.randint(-2, 2)))]
    back = [('civb', fr.side_dir(180 + rng.randint(-30, 30), rng.randint(10, 14)))]
    for tg, c in road + back:
        s.spawn('Neutral', rng.choice(CIVS), c, tag=tg, role='civ')
    inf = {'allied': 'E1', 'soviet': 'E2', 'yuri': 'INIT'}[side]
    s.spawn(1, inf, fr.side_dir(90, 6), n=4, tag='inf', role='force')
    s.spawn(2, 'NACNST', fr.A, tag='eyard', role='yard')
    s.spawn(2, 'HTNK', fr.at(min(fr.dist - 8, 34), 0), n=rng.randint(3, 5), tag='wave', role='mob')
    s.add(f'order 2 wave attackmove {fr.D[0]} {fr.D[1]} at={rng.randint(900, 1300)}')
    asserts = [('occupy', {'tags': ['civr', 'civb'], 'mode': 'count', 'min': 1, 'name': 'any_garrison'}),
               ('occupy_order', {'a': 'civr', 'b': 'civb', 'name': 'road_house_first'})]
    return s, mkspec(2500, 'dummy', side, 'soviet', [('survive', 'bbld', 0.5), ('exch', None, 0.5)],
                     asserts if arm == 'base' else [], {}, ['G-03'])


def f_garrison_outer(rng, info, arm, bot):
    """G-04: houses only in the 21-35 cell ring: are any of them taken?"""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(SIDES)
    s = head('G-04 garrison_outer: houses in the outer ring', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, 'soviet'), pd, pa, False, (0, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'bar'])
    civ = _civs(s, rng, fr, rng.randint(2, 3), 22, 33, ang=(-60, 60))
    inf = {'allied': 'E1', 'soviet': 'E2', 'yuri': 'INIT'}[side]
    s.spawn(1, inf, fr.side_dir(0, 6), n=6, tag='inf', role='force')
    s.spawn(2, 'NACNST', fr.A, tag='eyard', role='yard')
    tags = [tg for tg, _ in civ]
    asserts = [('occupy', {'tags': tags, 'mode': 'count', 'min': 1, 'name': 'outer_taken'})]
    return s, mkspec(2500, 'dummy', side, 'soviet', [('survive', 'inf', 1.0)], asserts if arm == 'base' else [], {},
                     ['G-04'], metrics=[('occupied', 'occupy', {'tags': tags, 'mode': 'count', 'min': 0})])


def f_garrison_choke(rng, info, arm, bot):
    """G-05 (defence side): a house at the choke toward the enemy; a few men in it vs none, enemy attack-moves through."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(['allied', 'soviet'])
    s = head('G-05 garrison_choke: a house on the attack road', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, 'soviet'), pd, pa, scripted(arm), (0, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'bar'])
    c = fr.at(rng.randint(14, 18), 0)
    s.spawn('Neutral', rng.choice(CIVS), c, tag='civ', role='civ')
    inf = 'E1' if side == 'allied' else 'E2'
    if arm == 's_garrison':
        garrison(s, 1, 'civ', c, inf, 4)
    else:
        s.spawn(1, inf, fr.at(6, 0), n=4, tag='inf', role='force')
    s.spawn(2, 'NACNST', fr.A, tag='eyard', role='yard')
    for t, k in F.mix(rng, ['E2', 'E2', 'HTNK'], rng.randint(6, 9)).items():
        s.spawn(2, t, fr.at(min(fr.dist - 8, 34), 0), n=k, tag='wave', role='mob')
    s.add(f'order 2 wave attackmove {fr.D[0]} {fr.D[1]} at={rng.randint(900, 1200)}')
    asserts = [] if scripted(arm) else [('occupy', {'tags': ['civ'], 'mode': 'count', 'to': 900, 'min': 1,
                                                    'name': 'choke_house_taken'})]
    return s, mkspec(3000, 'dummy', side, 'soviet', [('survive', 'bbld', 0.4), ('kill', 'wave', 0.3), ('exch', None, 0.3)],
                     asserts, {'s_garrison': {}, 's_none': {}}, ['G-05'], ab=[('s_garrison', 's_none'), ('base', 's_none')])


# ================================================================================================ H harass
HARASS_ON = {'harass_start': 0}


def _ore_cell(info, near, rmin, rmax, avoid=None):
    best = None
    for c, ch in info.land.items():
        if ch != '$':
            continue
        d = math.hypot(c[0] - near[0], c[1] - near[1])
        if rmin <= d <= rmax and (avoid is None or math.hypot(c[0] - avoid[0], c[1] - avoid[1]) > d):
            if best is None or d < best[0]:
                best = (d, c)
    return best[1] if best else None


def _harass_scene(rng, info, arm, bot, title, entries, remote, ticks=4500):
    fr, pd, pa = geo(rng, info)
    side = rng.choice(['allied', 'soviet', 'yuri'])
    eside = L.other_side(side, rng)
    s = head(title, info, rng, bot, 'dummy', COUNTRY(rng, side), COUNTRY(rng, eside), pa, pd, scripted(arm), (0, 0))
    F.base(s, 1, side, fr.A, 'b', rng, extra=['power', 'ref', 'fac'])
    raid = {'allied': ['FV', 'FV', 'MTNK'], 'soviet': ['DRON', 'DRON', 'HTK'], 'yuri': ['LTNK', 'LTNK', 'YTNK']}[side]
    for t, k in F.mix(rng, raid, rng.randint(3, 5)).items():
        s.spawn(1, t, off(fr.A, rng.randint(-4, 4), 8), n=k, tag='raid', role='force')
    s.spawn(1, L.MBT[side], off(fr.A, 6, 6), n=rng.randint(4, 6), tag='home', role='force')
    b = L.BASE[eside]
    s.spawn(2, b['yard'], fr.D, tag='eyard', role='yard')
    s.spawn(2, b['power'], off(fr.D, 5, 0), tag='ebld', role='bld')
    for t, k in F.mix(rng, L.TANKS[eside], rng.randint(3, 5)).items():
        s.spawn(2, t, off(fr.D, 0, 6), n=k, tag='eguard', role='mob')
    field = _ore_cell(info, fr.D, 14, 40, avoid=fr.A if not remote else None) if not remote else \
        _ore_cell(info, fr.D, 22, 60)
    if field is None:
        field = fr.at(18 if not remote else 30, rng.choice([-10, 10]))
    rc = info.snap(field[0] + 3, field[1] + 3, fr.D)
    s.spawn(2, b['ref'], rc, tag='eref', role='bld')
    harv = {'allied': 'CMIN', 'soviet': 'HARV', 'yuri': 'SMIN'}[eside]
    s.spawn(2, harv, field, n=rng.randint(2, 3), tag='harv', role='harv')
    s.add('credits 2 0')
    if arm == 's_raid':
        s.add('order 1 raid attack harv at=10')
    return s, fr, side, eside


def f_harass_harv(rng, info, arm, bot):
    """H-01: raiders vs enemy harvesters: harass on (harass_start 0) vs off (harass_start never); scripted raid."""
    s, fr, side, eside = _harass_scene(rng, info, arm, bot, 'H-01 harass_harv: raiders vs harvesters', ['H-01'], False)
    asserts = [] if arm != 'base' else [
        ('fam_used', {'fam': 'harass', 'name': 'fam_harass'}),
        ('exch_ratio', {'min': 1.0, 'name': 'trade_gt_1'})]
    return s, mkspec(4500, 'dummy', side, eside, [('kill', 'harv', 0.5), ('trade', None, 0.2), ('exch', None, 0.3)],
                     asserts, {'base': {'scn': HARASS_ON}, 'greedy': {'scn': HARASS_ON, 'bot': {'explore_eps': 0}},
                               'no_harass': {'scn': {'harass_start': 999999}}, 's_raid': {}},
                     ['H-01'], ab=[('base', 'no_harass'), ('s_raid', 'no_harass')],
                     metrics=[('enemy_money', 'money', {'seat': 2}), ('harv_lost', 'events', {'event': 'death', 'tag': 'harv'})])


def f_harass_pick(rng, info, arm, bot):
    """H-02: a mixed raid group and several target kinds: which units go where (harassment bookkeeping)."""
    s, fr, side, eside = _harass_scene(rng, info, arm, bot, 'H-02 harass_pick: raid group vs varied targets', ['H-02'], False)
    oil = fr.at(rng.randint(15, 22), rng.choice([-12, 12]))
    s.spawn(2, 'CAOILD', oil, tag='eoil', role='bld')
    s.spawn(2, L.INF[eside][0], fr.at(rng.randint(12, 18), 0), n=3, tag='einf', role='inf')
    asserts = [] if arm != 'base' else [
        ('fam_used', {'fam': 'harass', 'name': 'fam_harass'}),
        ('log_count', {'re': r'harass', 'min': 1, 'name': 'harass_logged'}),
        ('first_near', {'tag': 'raid', 'a': 'harv', 'b': 'eguard', 'r': 4, 'name': 'raid_reaches_soft_target_first'})]
    return s, mkspec(4500, 'dummy', side, eside, [('kill', 'harv', 0.4), ('kill', 'eoil', 0.2), ('trade', None, 0.2),
                     ('exch', None, 0.2)], asserts, {'base': {'scn': HARASS_ON}, 'greedy': {'scn': HARASS_ON, 'bot': {'explore_eps': 0}}},
                     ['H-02'])


def f_harass_loop(rng, info, arm, bot):
    """H-03: repeated raids: after a raid the group comes back and goes again (two separate visits to the field)."""
    s, fr, side, eside = _harass_scene(rng, info, arm, bot, 'H-03 harass_loop: repeated raids', ['H-03'], False, 6000)
    asserts = [] if arm != 'base' else [('visits', {'tag': 'raid', 'target': 'eref', 'r': 10, 'gap': 450, 'min': 2,
                                                    'name': 'two_visits'})]
    return s, mkspec(6000, 'dummy', side, eside, [('kill', 'harv', 0.5), ('trade', None, 0.2), ('exch', None, 0.3)],
                     asserts, {'base': {'scn': dict(HARASS_ON, harass_cooldown=600)},
                               'greedy': {'scn': dict(HARASS_ON, harass_cooldown=600), 'bot': {'explore_eps': 0}}},
                     ['H-03'], metrics=[('visits', 'visits', {'tag': 'raid', 'target': 'eref', 'r': 10, 'gap': 450, 'min': 0})])


def f_harass_deny(rng, info, arm, bot):
    """H-04: a remote enemy ore field with its own refinery: deny it (enemy income) vs no harassment."""
    s, fr, side, eside = _harass_scene(rng, info, arm, bot, 'H-04 harass_deny: remote ore field', ['H-04'], True, 5000)
    asserts = [] if arm != 'base' else [('fam_used', {'fam': 'harass', 'name': 'fam_harass'}),
                                        ('kill_by', {'tag': 'harv', 'frac': 50, 'by': 4500, 'name': 'field_denied'})]
    return s, mkspec(5000, 'dummy', side, eside, [('kill', 'harv', 0.5), ('kill', 'eref', 0.2), ('exch', None, 0.3)],
                     asserts, {'base': {'scn': HARASS_ON}, 'greedy': {'scn': HARASS_ON, 'bot': {'explore_eps': 0}},
                               'no_harass': {'scn': {'harass_start': 999999}}},
                     ['H-04'], ab=[('base', 'no_harass')], metrics=[('enemy_money', 'money', {'seat': 2})])


# ================================================================================================ 4e.1
def f_mix_inf(rng, info, arm, bot):
    """V1-01: tanks + anti-infantry by enemy infantry share vs the same value in pure tanks (scene arm)."""
    def own(r, side):
        if arm == 'pure_tanks':
            return [(L.MBT[side], 7, None)]
        return [(L.MBT[side], 4, None), ({'allied': 'FV', 'soviet': 'FLAKT', 'yuri': 'YTNK'}[side], 4, None)]

    def enemy(r, eside):
        return [(L.INF[eside][0], r.randint(10, 14), None), (L.MBT[eside], 2, None)]
    s, spec = _clash(rng, info, arm, bot, 'V1-01 mix_inf: anti-infantry mix vs pure tanks', own, enemy, ['V1-01'],
                     [('exch_ratio', {'min': 1.0, 'name': 'exch_ge_1'})] if arm == 'base' else [],
                     advance=True, extra_arms={'pure_tanks': {}}, ab=[('base', 'pure_tanks')])
    return s, spec


def f_htk_air(rng, info, arm, bot):
    """V1-02: Soviet base with money under repeated air raids: does production add flak tracks?"""
    fr, pd, pa = geo(rng, info)
    s = head('V1-02 htk_air: air raids on a Soviet base with money', info, rng, bot, 'dummy',
             COUNTRY(rng, 'soviet'), COUNTRY(rng, 'allied'), pd, pa, False, (6000, 0))
    F.base(s, 1, 'soviet', fr.D, 'b', rng, extra=['power', 'ref', 'fac', 'bar'])
    s.spawn(1, 'HTNK', fr.side_dir(0, 6), n=3, tag='home', role='force')
    s.spawn(2, 'GACNST', fr.A, tag='eyard', role='yard')
    s.spawn(2, 'GAAIRC', off(fr.A, 5, 0), tag='ebld', role='bld')
    for w in range(3):
        s.spawn(2, 'ORCA', fr.at(min(fr.dist - 6, 36), -4 + 4 * w), n=2, tag=f'j{w}', role='air')
        s.add(f'order 2 j{w} attack bbld at={300 + 900 * w}')
    asserts = [('events', {'event': 'birth', 'owner': 1, 'type': 'HTK', 'min': 1, 'name': 'htk_built'})] \
        if arm == 'base' else []
    return s, mkspec(3500, 'dummy', 'soviet', 'allied', [('survive', 'bbld', 0.6), ('exch', None, 0.4)], asserts, {},
                     ['V1-02', 'V1-08'], metrics=[('htk_built', 'events', {'event': 'birth', 'owner': 1, 'type': 'HTK'})])


def f_nearest_first(rng, info, arm, bot):
    """V1-04: a raid on the base; two own groups (near / far): the near one arrives first."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(SIDES)
    s = head('V1-04 nearest_first: two groups answer a raid', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, 'soviet'), pd, pa, False, (0, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'ref'])
    ang = rng.randint(-60, 60)
    s.spawn(1, L.MBT[side], fr.side_dir(ang + 20, 8), n=3, tag='near', role='force')
    s.spawn(1, L.MBT[side], fr.side_dir(ang + 180, 14), n=3, tag='far', role='force')
    s.spawn(2, 'NACNST', fr.A, tag='eyard', role='yard')
    s.spawn(2, 'HTNK', fr.side_dir(ang, 24), n=2, tag='raid', role='mob')
    s.spawn(2, 'E2', fr.side_dir(ang, 24), n=3, tag='raid', role='mob')
    s.add(f'order 2 raid attackmove {fr.D[0]} {fr.D[1]} at=100')
    asserts = [('arrive_gap', {'a': 'near', 'b': 'far', 'target': 'raid', 'r': 8, 'max': 99999, 'name': 'engaged'}),
               ('first_near_pair', {'a': 'near', 'b': 'far', 'target': 'raid', 'r': 8, 'name': 'near_group_first'})]
    return s, mkspec(2500, 'dummy', side, 'soviet', [('kill', 'raid', 0.5), ('survive', 'bbld', 0.3), ('exch', None, 0.2)],
                     asserts if arm == 'base' else [], {}, ['V1-04'])


def f_emerg_pull(rng, info, arm, bot):
    """V1-05: the army is out near the enemy base when a big raid hits home: pull it back. Arm no_recall raises
    the critical/emergency thresholds so nothing is recalled."""
    fr, pd, pa = geo(rng, info)
    side = rng.choice(SIDES)
    s = head('V1-05 emerg_pull: base raided while the army is away', info, rng, bot, 'dummy',
             COUNTRY(rng, side), COUNTRY(rng, 'soviet'), pd, pa, False, (0, 0))
    F.base(s, 1, side, fr.D, 'b', rng, extra=['power', 'ref', 'fac', 'bar'])
    for t, k in F.mix(rng, L.TANKS[side], rng.randint(8, 10)).items():
        s.spawn(1, t, fr.at(fr.dist * 0.6, rng.randint(-3, 3)), n=k, tag='army', role='force')
    F.base(s, 2, 'soviet', fr.A, 'e', rng, extra=['power', 'bar'])
    for i in range(2):
        s.spawn(2, 'TESLA', fr.at(fr.dist - 8, -4 + 8 * i), tag='edef', role='def')
    ang = 180 + rng.randint(-50, 50)
    for t, k in F.mix(rng, ['HTNK', 'HTNK', 'E2', 'APOC'], rng.randint(8, 12)).items():
        s.spawn(2, t, fr.side_dir(ang, 22), n=k, tag='raid', role='mob')
    s.add(f'order 2 raid attackmove {fr.D[0]} {fr.D[1]} at={rng.randint(300, 600)}')
    asserts = [('recall', {'tag': 'army', 'trigger': 'raid', 'R': 14, 'window': 600, 'drop': 8, 'far': 20,
                           'name': 'army_recalled'})] if arm == 'base' else []
    return s, mkspec(3500, 'dummy', side, 'soviet', [('survive', 'bbld', 0.4), ('survive', 'byard', 0.2), ('kill', 'raid', 0.2),
                     ('exch', None, 0.2)], asserts,
                     {'no_recall': {'scn': {'critical_enter_pct': 100000, 'existential_enter_pct': 100000,
                                            'threatened_enter_pct': 100000}}}, ['V1-05'], ab=[('base', 'no_recall')])


def f_gi_deploy(rng, info, arm, bot):
    """V1-10: GIs / guardian GIs at home when an attack comes: deploy them (mission Unload/deployed)."""
    fr, pd, pa = geo(rng, info)
    s = head('V1-10 gi_deploy: GIs at home vs an attack', info, rng, bot, 'dummy',
             COUNTRY(rng, 'allied'), COUNTRY(rng, 'soviet'), pd, pa, False, (0, 0))
    F.base(s, 1, 'allied', fr.D, 'b', rng, extra=['power', 'bar'])
    s.spawn(1, 'E1', fr.at(6, 0), n=rng.randint(4, 6), tag='gi', role='force')
    s.spawn(1, 'GGI', fr.at(5, 2), n=rng.randint(2, 3), tag='gi', role='force')
    s.spawn(2, 'NACNST', fr.A, tag='eyard', role='yard')
    for t, k in F.mix(rng, ['E2', 'E2', 'HTNK'], rng.randint(6, 9)).items():
        s.spawn(2, t, fr.at(min(fr.dist - 8, 28), 0), n=k, tag='wave', role='mob')
    s.add(f'order 2 wave attackmove {fr.D[0]} {fr.D[1]} at={rng.randint(300, 600)}')
    asserts = [('deployed', {'tag': 'gi', 'min': 2, 'name': 'gis_deployed'}),
               ('exch_ratio', {'min': 1.0, 'name': 'exch_ge_1'})] if arm == 'base' else []
    return s, mkspec(2500, 'dummy', 'allied', 'soviet', [('kill', 'wave', 0.4), ('survive', 'gi', 0.3), ('exch', None, 0.3)],
                     asserts, {}, ['V1-10'])


FAMILIES_COMBAT = {
    # A air
    'air_route': f_air_route, 'air_gap': f_air_gap, 'air_batch': f_air_batch, 'air_power': f_air_power,
    'air_repair': f_air_repair, 'air_heli': f_air_heli, 'air_swarm': f_air_swarm, 'air_kirov': f_air_kirov,
    'air_disk': f_air_disk, 'air_sync': f_air_sync,
    # S superweapons
    'sw_pick': f_sw_pick, 'sw_alarm': f_sw_alarm, 'sw_combo': f_sw_combo, 'sw_sync': f_sw_sync,
    # I specials
    'ivan_raid': f_ivan_raid, 'steal_raid': f_steal_raid, 'steal_fwd': f_steal_fwd, 'eng_tech': f_eng_tech,
    'spy_walk': f_spy_walk, 'heli_drop': f_heli_drop, 'ivan_cluster': f_ivan_cluster, 'commando': f_commando,
    'fwd_barracks': f_fwd_barracks,
    # D defence
    'dfire': f_dfire, 'tbunk': f_tbunk, 'bbunk': f_bbunk, 'reactor': f_reactor, 'guard_mirage': f_guard_mirage,
    'disguise': f_disguise, 'dogs': f_dogs, 'home_choice': f_home_choice, 'gcannon': f_gcannon,
    'eng_repair': f_eng_repair, 'anti_creep': f_anti_creep, 'yuri_loop': f_yuri_loop, 'dither_bait': f_dither_bait,
    'turtle': f_turtle, 'tesla_hold': f_tesla_hold,
    # C engagement
    'guardrail': f_guardrail, 'friendly': f_friendly, 'focus': f_focus, 'retreat': f_retreat, 'pullback': f_pullback,
    'disk_first': f_disk_first, 'siege': f_siege, 'ungarrison': f_ungarrison, 'prism_push': f_prism_push,
    'chrono_leg': f_chrono_leg, 'yard_cell': f_yard_cell, 'v3_volley': f_v3_volley, 'roles': f_roles,
    'dog_kite': f_dog_kite, 'crush': f_crush, 'cleanup': f_cleanup, 'drone_bite': f_drone_bite,
    # G garrison
    'garrison_spread': f_garrison_spread, 'garrison_flex': f_garrison_flex, 'garrison_value': f_garrison_value,
    'garrison_outer': f_garrison_outer, 'garrison_choke': f_garrison_choke,
    # H harass
    'harass_harv': f_harass_harv, 'harass_pick': f_harass_pick, 'harass_loop': f_harass_loop,
    'harass_deny': f_harass_deny,
    # 4e.1
    'mix_inf': f_mix_inf, 'htk_air': f_htk_air, 'nearest_first': f_nearest_first, 'emerg_pull': f_emerg_pull,
    'gi_deploy': f_gi_deploy,
}
