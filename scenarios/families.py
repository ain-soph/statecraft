"""Scenario families of the M2 tactical curriculum. Each family is a function
`build(rng, info, arm) -> Scene, spec` over a probed map; the same (family, seed) gives the same scene in every arm
except the arm's own toggle. `spec` carries the scoring terms, the behaviour assertions and the arms' bot keys.

Seats: the bot is always seat 1; seat 2 is the opponent (dummy / vera / brutal, `fair` for native AIs) or a second
bot (self-play). Geometry: Frame(info, pos_d, pos_a) anchors at the defender's start D, toward the other start A.
"""
import math
import scnlib as L

# Arms every family has: `base` = the log bot as it plays (S0 exploration on), `greedy` = no exploration (the rule).
COMMON_ARMS = {'base': {}, 'greedy': {'bot': {'explore_eps': 0}}}


def pick_opp(rng, weights):
    r = rng.random() * sum(weights.values())
    for k, w in weights.items():
        r -= w
        if r < 0:
            return k
    return k


def seats(scene, bot, opp, c1, c2, pos1, pos2):
    scene.add(f'seat 1 bot {bot} {c1} pos={pos1}')
    if opp == 'bot':
        scene.add(f'seat 2 bot {bot} {c2} pos={pos2}')
    else:
        scene.add(f'seat 2 {"dummy" if opp == "dummy" else opp} {c2} pos={pos2}')
        if opp in ('vera', 'brutal'):
            scene.add('fair')
    scene.add('clear 1')
    scene.add('clear 2')


def base(scene, seat, side, c, tag_prefix, rng, extra=()):
    """A small base around cell c: yard (tag <p>yard), power, and `extra` roles; buildings tagged <p>bld."""
    b = L.BASE[side]
    scene.spawn(seat, b['yard'], c, tag=f'{tag_prefix}yard', role='yard')
    offs = [(5, 0), (5, 4), (-5, 0), (0, 5), (0, -6), (-5, 5)]
    roles = ['power'] + list(extra)
    for (dx, dy), r in zip(offs, roles):
        scene.spawn(seat, b[r], (c[0] + dx, c[1] + dy), tag=f'{tag_prefix}bld', role='bld')


def mix(rng, pool, n):
    out = {}
    for _ in range(n):
        t = rng.choice(pool)
        out[t] = out.get(t, 0) + 1
    return out


def side_country(rng, side):
    return rng.choice(L.COUNTRIES[side])


# ---------------------------------------------------------------------------------------------------------------
def f_breach(rng, info, arm, bot):
    """F01 坦克队突破防线 (offense; X-09): bot tanks vs a defended line in front of the enemy yard."""
    pos_d, pos_a = rng.sample(sorted(info.starts), 2)
    fr = L.Frame(info, pos_d, pos_a)
    side = rng.choice(['allied', 'soviet', 'yuri'])
    eside = L.other_side(side, rng)
    opp = pick_opp(rng, {'dummy': 2, 'vera': 1, 'brutal': 1})
    s = L.Scene('F01 breach: bot tank group vs a defended line (X-09)')
    s.add(f"map {info.m['map']}")
    s.add(f'seed {rng.randrange(1, 9999)}')
    seats(s, bot, opp, side_country(rng, side), side_country(rng, eside), pos_a, pos_d)
    s.add('credits 1 0'); s.add('credits 2 0')
    base(s, 1, side, fr.A, 'b', rng)
    base(s, 2, eside, fr.D, 'e', rng, extra=['power'])
    d_line = rng.randint(9, 14)
    ndef = rng.randint(2, 4)
    for i in range(ndef):
        sdev = (i - (ndef - 1) / 2) * rng.randint(4, 7)
        s.spawn(2, rng.choice(L.DEF_GROUND[eside]), fr.at(d_line, sdev), tag='def', role='def')
    nmob = rng.randint(0, 6)
    if nmob:
        for t, n in mix(rng, [L.MBT[eside]] + L.INF[eside], nmob).items():
            s.spawn(2, t, fr.at(d_line - 3, rng.randint(-4, 4)), n=n, tag='emob', role='mob')
    d_force = min(fr.dist - 10, rng.randint(32, 44))
    n = rng.randint(8, 14)
    for t, k in mix(rng, L.TANKS[side], n).items():
        s.spawn(1, t, fr.at(d_force, rng.randint(-3, 3)), n=k, tag='tank', role='force')
    naa = rng.randint(0, 2)
    if naa:
        s.spawn(1, L.MOBILE_AA[side][0], fr.at(d_force + 3, 0), n=naa, tag='aa', role='force')
    spec = dict(ticks=5000, opp=opp, side=side, eside=eside,
                score=[('kill', 'eyard', 0.45), ('kill', 'def', 0.2), ('exch', None, 0.35)],
                time_obj='eyard',
                asserts=[('fam_used', {'fam': 'main'}),
                         ('no_dither', {'tag': 'tank', 'window': 900, 'max_rev': 2}),
                         ('concentrate', {'tag': 'tank', 'near': 'def', 'r': 10, 'min_share': 50})],
                arms={'force_main': {'bot': {'scn_force': 'main'}}, 'block_main': {'bot': {'scn_block': 'main'}}})
    return s, spec


def f_sniper(rng, info, arm, bot):
    """F02 狙击车 + 坦克对大量步兵 (X-08): do the sniper IFVs clear infantry before the tanks go in?"""
    pos_d, pos_a = rng.sample(sorted(info.starts), 2)
    fr = L.Frame(info, pos_d, pos_a)
    eside = rng.choice(['soviet', 'yuri'])
    opp = pick_opp(rng, {'brutal': 2, 'vera': 1, 'dummy': 1})
    s = L.Scene('F02 sniper: sniper IFVs + tanks vs a crowd of infantry (X-08)')
    s.add(f"map {info.m['map']}")
    s.add(f'seed {rng.randrange(1, 9999)}')
    seats(s, bot, opp, side_country(rng, 'allied'), side_country(rng, eside), pos_a, pos_d)
    s.add('credits 1 0'); s.add('credits 2 0')
    base(s, 1, 'allied', fr.A, 'b', rng)
    base(s, 2, eside, fr.D, 'e', rng)
    d_mid = fr.dist * rng.uniform(0.40, 0.55)
    ninf = rng.randint(20, 36)
    clumps = rng.randint(2, 3)
    for c in range(clumps):
        for t, k in mix(rng, L.INF[eside], ninf // clumps).items():
            s.spawn(2, t, fr.at(d_mid + rng.randint(-3, 3), (c - (clumps - 1) / 2) * 6), n=k, tag='inf', role='inf')
    d_force = min(fr.dist - 10, d_mid + rng.randint(16, 24))
    nifv = rng.randint(2, 4)
    snipers = arm != 'no_snipers'
    for i in range(nifv):
        tag = f'ifv{i}'
        s.spawn(1, 'FV', fr.at(d_force + 2, (i - nifv / 2) * 2), tag=tag, role='force')
        if snipers:
            s.add(f'load {tag} SNIPE 1')
    s.spawn(1, 'MTNK', fr.at(d_force, 0), n=rng.randint(4, 6), tag='tank', role='force')
    spec = dict(ticks=4000, opp=opp, side='allied', eside=eside,
                score=[('kill', 'inf', 0.5), ('survive', 'tank', 0.3), ('exch', None, 0.2)],
                time_obj='inf',
                asserts=[('before', {'a': ('kill_frac', 'inf', 50), 'b': ('first_loss', 'tank'), 'name': 'inf_half_before_tank_loss'}),
                         ('keep_off', {'tag': 'tank', 'from': 'inf', 'r': 4, 'until_kill': ('inf', 50), 'max_share': 30})],
                arms={'no_snipers': {}, 'force_main': {'bot': {'scn_force': 'main'}}})
    return s, spec


def f_v3(rng, info, arm, bot):
    """F03 V3 在保护下推进 (X-10): V3s with escorts vs a base with defences and a mobile counter-force."""
    pos_d, pos_a = rng.sample(sorted(info.starts), 2)
    fr = L.Frame(info, pos_d, pos_a)
    eside = rng.choice(['allied', 'yuri'])
    opp = pick_opp(rng, {'vera': 2, 'brutal': 1, 'dummy': 1})
    s = L.Scene('F03 v3: V3 rockets advancing under escort (X-10)')
    s.add(f"map {info.m['map']}")
    s.add(f'seed {rng.randrange(1, 9999)}')
    seats(s, bot, opp, side_country(rng, 'soviet'), side_country(rng, eside), pos_a, pos_d)
    s.add('credits 1 0'); s.add('credits 2 0')
    base(s, 1, 'soviet', fr.A, 'b', rng)
    base(s, 2, eside, fr.D, 'e', rng, extra=['power', 'bar', 'ref'])
    for i in range(rng.randint(2, 4)):
        s.spawn(2, rng.choice(L.DEF_GROUND[eside]), fr.at(rng.randint(7, 11), rng.randint(-8, 8)), tag='def', role='def')
    if eside == 'allied' and rng.random() < 0.6:
        s.spawn(2, 'NASAM', fr.at(6, rng.randint(-4, 4)), tag='def', role='def')
    for t, k in mix(rng, L.TANKS[eside] + L.INF[eside][:1], rng.randint(3, 8)).items():
        s.spawn(2, t, fr.at(rng.randint(3, 6), rng.randint(-5, 5)), n=k, tag='emob', role='mob')
    d_force = min(fr.dist - 10, rng.randint(30, 42))
    s.spawn(1, 'V3', fr.at(d_force + 3, 0), n=rng.randint(3, 5), tag='v3', role='force')
    if arm != 'no_escort':
        for t, k in mix(rng, ['HTNK', 'HTNK', 'HTK', 'APOC'], rng.randint(4, 8)).items():
            s.spawn(1, t, fr.at(d_force, rng.randint(-3, 3)), n=k, tag='esc', role='force')
    spec = dict(ticks=6000, opp=opp, side='soviet', eside=eside,
                score=[('kill', 'ebld', 0.25), ('kill', 'def', 0.2), ('survive', 'v3', 0.25), ('exch', None, 0.3)],
                time_obj='def',
                asserts=[('screened', {'tag': 'v3', 'enemy': 'emob', 'escort': 'esc', 'r_enemy': 8, 'r_escort': 6, 'max_share': 25}),
                         ('fam_used', {'fam': 'push'})],
                arms={'no_escort': {}, 'force_main': {'bot': {'scn_force': 'main'}}})
    return s, spec


def f_aa_raid(rng, info, arm, bot):
    """F04 防空：机动防空拦截空袭 (Y-01/Y-04): a jet raid on the bot's base."""
    pos_d, pos_a = rng.sample(sorted(info.starts), 2)
    fr = L.Frame(info, pos_d, pos_a)
    side = rng.choice(['allied', 'soviet'])
    opp = pick_opp(rng, {'dummy': 3, 'vera': 1})
    s = L.Scene('F04 aa_raid: mobile AA vs a jet raid on the base (Y-01, Y-04)')
    s.add(f"map {info.m['map']}")
    s.add(f'seed {rng.randrange(1, 9999)}')
    seats(s, bot, opp, side_country(rng, side), side_country(rng, 'allied'), pos_d, pos_a)
    s.add(f'credits 1 {rng.choice([0, 0, 2000])}'); s.add('credits 2 0')
    base(s, 1, side, fr.D, 'b', rng, extra=['power', 'ref', 'fac', 'bar'])
    naa = rng.randint(3, 6) if arm != 'no_aa' else 0
    for i in range(naa):
        s.spawn(1, rng.choice(L.MOBILE_AA[side]), fr.side_dir(rng.randint(-90, 90), rng.randint(5, 9)), tag='aa', role='aa')
    for i in range(rng.randint(0, 2)):
        s.spawn(1, L.DEF_AA[side], fr.side_dir(rng.randint(-60, 60), 6), tag='bbld', role='bld')
    s.spawn(2, 'GACNST', fr.A, tag='eyard', role='yard')
    s.spawn(2, 'GAAIRC', (fr.A[0] + 5, fr.A[1]), tag='ebld', role='bld')
    s.spawn(2, 'GAPOWR', (fr.A[0] - 5, fr.A[1]), tag='ebld', role='bld')
    nj = rng.randint(4, 8)
    for t, k in mix(rng, L.JETS, nj).items():
        s.spawn(2, t, fr.at(max(20, fr.dist * rng.uniform(0.5, 0.8)), rng.randint(-6, 6)), n=k, tag='jets', role='air')
    t0 = rng.randint(100, 700)
    s.add(f'order 2 jets attack {rng.choice(["byard", "bbld"])} at={t0}')
    s.add(f'order 2 jets attack byard at={t0 + rng.randint(700, 1100)}')
    spec = dict(ticks=3000, opp=opp, side=side, eside='allied',
                score=[('survive', 'bbld', 0.3), ('survive', 'byard', 0.2), ('kill', 'jets', 0.3), ('exch', None, 0.2)],
                time_obj=None,
                asserts=[('kill_before', {'tag': 'jets', 'frac': 25, 'before': ('first_loss', 'bbld'), 'name': 'jets_hit_before_bombs'}),
                         ('fam_used', {'fam': ['aa', 'defend', 'emerg']})],
                arms={'no_aa': {}})
    return s, spec


def f_kirov(rng, info, arm, bot):
    """F05 基洛夫来袭 (C-06, J-11a): kirovs on the yard; AA, kiting, yard pack-and-run."""
    pos_d, pos_a = rng.sample(sorted(info.starts), 2)
    fr = L.Frame(info, pos_d, pos_a)
    side = rng.choice(['allied', 'soviet', 'yuri'])
    s = L.Scene('F05 kirov: kirovs coming for the yard (C-06, J-11a)')
    s.add(f"map {info.m['map']}")
    s.add(f'seed {rng.randrange(1, 9999)}')
    seats(s, bot, 'dummy', side_country(rng, side), side_country(rng, 'soviet'), pos_d, pos_a)
    s.add(f'credits 1 {rng.choice([0, 3000])}'); s.add('credits 2 0')
    base(s, 1, side, fr.D, 'b', rng, extra=['power', 'ref', 'fac'])
    naa = rng.randint(0, 5) if arm != 'no_aa' else 0
    if naa:
        s.spawn(1, L.MOBILE_AA[side][0], fr.side_dir(rng.randint(-120, 120), 6), n=naa, tag='aa', role='aa')
    nt = rng.randint(0, 6)
    if nt:
        s.spawn(1, L.MBT[side], fr.side_dir(rng.randint(-120, 120), 7), n=nt, tag='home', role='force')
    s.spawn(2, 'NACNST', fr.A, tag='eyard', role='yard')
    nk = rng.randint(1, 3)
    s.spawn(2, 'ZEP', fr.side_dir(rng.randint(-60, 60), rng.randint(24, 34)), n=nk, tag='kirov', role='air')
    s.add(f'order 2 kirov attack byard at={rng.randint(5, 300)}')
    spec = dict(ticks=4500, opp='dummy', side=side, eside='soviet',
                score=[('yard_alive', None, 0.4), ('survive', 'bbld', 0.2), ('kill', 'kirov', 0.25), ('exch', None, 0.15)],
                time_obj=None,
                asserts=[('yard_ok', {'name': 'yard_or_mcv_alive'})],
                arms={'no_aa': {}})
    return s, spec


def f_home_raid(rng, info, arm, bot):
    """F06 守家预判来袭 + 低战损防守 (X-04, X-07, D-05): an attack wave on the bot's base."""
    pos_d, pos_a = rng.sample(sorted(info.starts), 2)
    fr = L.Frame(info, pos_d, pos_a)
    side = rng.choice(['allied', 'soviet', 'yuri'])
    eside = L.other_side(side, rng)
    opp = pick_opp(rng, {'brutal': 2, 'vera': 1, 'dummy': 1})
    s = L.Scene('F06 home_raid: an attack wave on the base (X-04, X-07, D-05)')
    s.add(f"map {info.m['map']}")
    s.add(f'seed {rng.randrange(1, 9999)}')
    seats(s, bot, opp, side_country(rng, side), side_country(rng, eside), pos_d, pos_a)
    s.add(f'credits 1 {rng.choice([2000, 4000, 6000])}'); s.add('credits 2 0')
    base(s, 1, side, fr.D, 'b', rng, extra=['power', 'ref', 'bar', 'fac'])
    for t, k in mix(rng, [L.MBT[side]] * 2 + L.INF[side], rng.randint(6, 14)).items():
        s.spawn(1, t, fr.side_dir(rng.randint(-150, 150), rng.randint(4, 8)), n=k, tag='home', role='force')
    for i in range(rng.randint(0, 2)):
        s.spawn(1, rng.choice(L.DEF_GROUND[side]), fr.side_dir(rng.randint(-60, 60), rng.randint(6, 9)), tag='bbld', role='bld')
    s.spawn(2, L.BASE[eside]['yard'], fr.A, tag='eyard', role='yard')
    ang = rng.randint(-70, 70)
    wave = fr.side_dir(ang, max(30, min(fr.dist - 8, rng.randint(38, 52))))
    for t, k in mix(rng, L.TANKS[eside] + L.INF[eside], rng.randint(8, 16)).items():
        s.spawn(2, t, wave, n=k, tag='wave', role='mob')
    if opp == 'dummy':
        s.add(f'order 2 wave attackmove {fr.D[0]} {fr.D[1]} at={rng.randint(300, 1800)}')
    spec = dict(ticks=5000, opp=opp, side=side, eside=eside,
                score=[('survive', 'bbld', 0.25), ('survive', 'byard', 0.15), ('kill', 'wave', 0.25), ('exch', None, 0.35)],
                time_obj=None,
                asserts=[('no_dither', {'tag': 'home', 'window': 900, 'max_rev': 2}),
                         ('fam_used', {'fam': 'defend'})],
                arms={'block_front': {'bot': {'scn_block': 'front'}}})
    return s, spec


def f_mirror(rng, info, arm, bot):
    """F07 小规模遭遇（自对局）(X-11): both seats our bot, random armies at a random value ratio."""
    pos1, pos2 = rng.sample(sorted(info.starts), 2)
    fr = L.Frame(info, pos1, pos2)
    s1, s2 = rng.choice(['allied', 'soviet', 'yuri']), rng.choice(['allied', 'soviet', 'yuri'])
    s = L.Scene('F07 mirror: self-play skirmish, random armies and value ratio (X-11)')
    s.add(f"map {info.m['map']}")
    s.add(f'seed {rng.randrange(1, 9999)}')
    seats(s, bot, 'bot', side_country(rng, s1), side_country(rng, s2), pos1, pos2)
    s.add('credits 1 0'); s.add('credits 2 0')
    base(s, 1, s1, fr.D, 'b', rng)
    base(s, 2, s2, fr.A, 'e', rng)
    ratio = rng.choice([0.6, 0.8, 1.0, 1.0, 1.25, 1.6])
    n1 = rng.randint(8, 14)
    n2 = max(3, round(n1 * ratio))
    d1 = fr.dist * rng.uniform(0.25, 0.4)
    for t, k in mix(rng, L.TANKS[s1] + L.INF[s1] + L.MOBILE_AA[s1][:1], n1).items():
        s.spawn(1, t, fr.at(d1, rng.randint(-3, 3)), n=k, tag='a1', role='force')
    for t, k in mix(rng, L.TANKS[s2] + L.INF[s2] + L.MOBILE_AA[s2][:1], n2).items():
        s.spawn(2, t, fr.at(fr.dist - d1, rng.randint(-3, 3)), n=k, tag='a2', role='force')
    spec = dict(ticks=5000, opp='bot', side=s1, eside=s2, ratio=ratio,
                score=[('kill', 'eyard', 0.3), ('exch', None, 0.7)],
                score2=[('kill', 'byard', 0.3), ('exch', None, 0.7)],
                time_obj='eyard',
                asserts=[('no_dither', {'tag': 'a1', 'window': 900, 'max_rev': 2})],
                arms={})
    return s, spec


def f_wallref(rng, info, arm, bot):
    """F08 X-14 围墙精炼厂（机制核实，非 bot 行为）: dummy builds a refinery through its queue, walled vs open."""
    raise NotImplementedError('X-14 requires the placement probe. See the examples in scenarios/x14/.')


FAMILIES = {
    'breach': f_breach, 'sniper': f_sniper, 'v3': f_v3, 'aa_raid': f_aa_raid,
    'kirov': f_kirov, 'home_raid': f_home_raid, 'mirror': f_mirror,
}

# E/J lanes (economy, production, building, placement): families_econ.py.
from families_econ import ECON_FAMILIES  # noqa: E402
FAMILIES.update(ECON_FAMILIES)

# A/S/I/D/C/G/H lanes + 4e.1 attack/defence rows: families_combat.py.
from families_combat import FAMILIES_COMBAT  # noqa: E402
FAMILIES.update(FAMILIES_COMBAT)

from families_zt import FAMILIES_ZT  # noqa: E402
FAMILIES.update(FAMILIES_ZT)
