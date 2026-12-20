"""E/J lanes of the M2 tactical curriculum (economy, production, development, building and placement; the catalog's
E, J, X-14..X-29 and the 4e.1 rows V1-12..V1-14). Same contract as families.py: `build(rng, info, arm, bot) ->
Scene, spec`; families.py appends ECON_FAMILIES to FAMILIES. Terms, assertions and `metrics` (A/B numbers, written to
ab_metrics.tsv) are in post_econ.py. Every scene tracks house 1 (`track house 1`) so power, building value and
stuck vehicles can be read; seat 2 keeps at least a yard.

`covers` names the catalog rows. `status` is 'ok', or 'needs:<capability>' when the bot has
no code for the tactic yet (the assertion then reads na or fails, by design: the scene is ready for it).
"""
import math
import scnlib as L


# Copies of families.py helpers (families.py imports this module at its end, so no import back).
def seats(scene, bot, opp, c1, c2, pos1, pos2):
    scene.add(f'seat 1 bot {bot} {c1} pos={pos1}')
    scene.add(f'seat 2 {"dummy" if opp == "dummy" else opp} {c2} pos={pos2}')
    if opp in ('vera', 'brutal'):
        scene.add('fair')
    scene.add('clear 1')
    scene.add('clear 2')


def mix(rng, pool, n):
    out = {}
    for _ in range(n):
        t = rng.choice(pool)
        out[t] = out.get(t, 0) + 1
    return out


def side_country(rng, side):
    return rng.choice(L.COUNTRIES[side])

ROLES = {'allied': dict(dep='GADEPT', yard_naval='GAYARD', lab='GATECH', def_='GAPILL', tower='ATESLA'),
         'soviet': dict(dep='NADEPT', yard_naval='NAYARD', lab='NATECH', def_='NALASR', tower='TESLA'),
         'yuri': dict(dep='YAGRND', yard_naval='YAYARD', lab='YATECH', def_='YAGGUN', tower='YAGGUN')}
# Ground-defence reach in cells (Range= of their primary weapons, retail rules).
TOWER_RANGE = {'ATESLA': 8, 'TESLA': 7, 'YAGGUN': 6, 'GAPILL': 5, 'NALASR': 5}
DRY = {'Dry Heat LE', 'Hail Mary LE'}                     # no water at all
WET = ['XMP08T2', 'Tubac', 'Split Level', 'Bull Run LE']   # water 10-16 cells from the starts
OFFS = [(5, 0), (-5, 0), (0, 5), (0, -5), (5, 4), (-5, 4), (5, -4), (-5, -4), (9, 0), (-9, 0), (0, 9), (0, -9)]


def scene(title, info, rng, bot, side, eside, pos_b, pos_e, opp='dummy', credits=0):
    s = L.Scene(title)
    s.add(f"map {info.m['map']}")
    s.add(f'seed {rng.randrange(1, 9999)}')
    seats(s, bot, opp, side_country(rng, side), side_country(rng, eside), pos_b, pos_e)
    s.add(f'credits 1 {credits}')
    s.add('credits 2 0')
    return s


def bot_base(s, side, c, roles, tag='b', yard=True, extra=()):
    """The bot's base around cell c: yard (tag <tag>yard) and `roles` (BASE keys or type names), tagged <tag>bld."""
    b = L.BASE[side]
    if yard:
        s.spawn(1, b['yard'], c, tag=f'{tag}yard', role='yard')
    for (dx, dy), r in zip(OFFS, list(roles) + list(extra)):
        s.spawn(1, b.get(r, ROLES[side].get(r, r)), (c[0] + dx, c[1] + dy), tag=f'{tag}bld', role='bld')


def enemy_yard(s, eside, c):
    s.spawn(2, L.BASE[eside]['yard'], c, tag='eyard', role='yard')


def finish(s, sample=60):
    s.add('track house 1')
    return s


def pick_map_side(rng, info):
    pos_b, pos_e = rng.sample(sorted(info.starts), 2)
    return pos_b, pos_e, L.Frame(info, pos_b, pos_e)


def spec_of(ticks, side, eside, covers, score, asserts, metrics, arms, status='ok', opp='dummy', **kw):
    return dict(ticks=ticks, opp=opp, side=side, eside=eside, covers=covers, status=status, score=score,
                time_obj=None, asserts=asserts, metrics=metrics, arms=arms, **kw)


# ---------------------------------------------------------------------------------------------------- power
def f_power_first(rng, info, arm, bot):
    """E01 缺电先造电厂 (X-26): a base whose drain beats its one power plant; the first building must be power."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet', 'yuri'])
    eside = L.other_side(side, rng)
    s = scene('E01 power_first: low power, the first building is a power plant (X-26)', info, rng, bot, side, eside,
              pos_b, pos_e, credits=rng.choice([2500, 4000, 6000]))
    drains = ['ref', 'bar', 'fac', 'radar'] + (['lab'] if rng.random() < 0.5 else []) + ['ref'] * rng.randint(0, 1)
    bot_base(s, side, fr.D, ['power'] + drains)
    enemy_yard(s, eside, fr.A)
    return finish(s), spec_of(
        1800, side, eside, ['X-26'],
        score=[('power_ok', None, 0.6), ('units_made', None, 0.4)],
        asserts=[('first_pick', {'fam': 'prod_bld', 'acts': ['power'], 'within': 600, 'name': 'first_order_power'}),
                 ('first_born', {'types': 'power', 'name': 'first_building_power'})],
        metrics=[('lowpower_frames', 'lowpower_frames', {}), ('power_first_frame', 'first_born', {'types': 'power'}),
                 ('units_value', 'born', {'kind': 'vehicle', 'value': True}), ('money_end', 'money_end', {})],
        arms={'no_power_first': {'scn': {'power_reserve': -99999}}})


def f_power_resite(rng, info, arm, bot):
    """E02 电厂被炸后换址重建 (X-25, J-07): the power plant stands in an enemy tower's reach (or under repeated
    tank fire); after it dies the rebuilt one must stand elsewhere and out of reach."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    eside = L.other_side(side, rng, yuri=False)
    mode = rng.choice(['tower', 'tanks'])
    s = scene(f'E02 power_resite ({mode}): rebuild the lost power plant elsewhere (X-25, J-07)', info, rng, bot, side,
              eside, pos_b, pos_e, credits=rng.choice([4000, 8000]))
    bot_base(s, side, fr.D, ['ref', 'bar'])
    site = fr.at(rng.randint(6, 8), rng.randint(-3, 3))
    s.spawn(1, L.BASE[side]['power'], site, tag='pp', role='power', hp=8 if mode == 'tower' else None)
    enemy_yard(s, eside, fr.A)
    tower = ROLES[eside]['tower']
    r = TOWER_RANGE[tower]
    if mode == 'tower':
        tc = fr.at(rng.randint(6, 8) + r - 2, rng.randint(-2, 2))
        s.spawn(2, tower, tc, tag='tower', role='def')
        s.spawn(2, L.BASE[eside]['power'], (tc[0] + 3, tc[1] + 3), tag='tower', role='def')
    else:
        tc = fr.at(rng.randint(14, 18), 0)
        s.spawn(2, L.MBT[eside], tc, n=4, tag='tower', role='mob')
        for k in range(0, 4800, 600):
            s.add(f'order 2 tower forceattack {site[0] + 1} {site[1] + 1} at={k}')
    return finish(s), spec_of(
        5000, side, eside, ['X-25', 'J-07'],
        score=[('power_ok', None, 0.5), ('alive', 'power', 0.5)],
        asserts=[('moved_site', {'types': 'power', 'min_dist': 4, 'enemy': 'tower',
                                 'r_enemy': r + 1 if mode == 'tower' else 0, 'nth': 1 if mode == 'tower' else 2})],
        metrics=[('lowpower_frames', 'lowpower_frames', {}), ('power_born', 'born', {'types': 'power'}),
                 ('power_born_lost', 'born_died', {'types': 'power'}), ('money_end', 'money_end', {})],
        arms={}, mode=mode)


# ---------------------------------------------------------------------------------------------------- recovery
def f_rebuild_factory(rng, info, arm, bot):
    """E03 兵营/战车工厂全丢后重建 (X-28): a base with neither; it must order both back soon."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet', 'yuri'])
    eside = L.other_side(side, rng)
    s = scene('E03 rebuild_factory: barracks and war factory lost (X-28)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=rng.choice([3000, 5000, 8000]))
    bot_base(s, side, fr.D, ['power', 'power', 'ref', 'radar'])
    enemy_yard(s, eside, fr.A)
    return finish(s), spec_of(
        4000, side, eside, ['X-28'],
        score=[('built', 'barracks', 0.3), ('built', 'warfactory', 0.3), ('units_made', None, 0.4)],
        asserts=[('born_within', {'types': 'barracks', 'within': 1500, 'name': 'barracks_back'}),
                 ('born_within', {'types': 'warfactory', 'within': 3000, 'name': 'warfactory_back'})],
        metrics=[('barracks_frame', 'first_born', {'types': 'barracks'}),
                 ('warfactory_frame', 'first_born', {'types': 'warfactory'}),
                 ('units_value', 'born', {'kind': 'vehicle', 'value': True}),
                 ('inf_value', 'born', {'kind': 'infantry', 'value': True})],
        arms={'block_bld': {'bot': {'scn_block': 'prod_bld'}}})


def f_mcv_rebuy(rng, info, arm, bot):
    """E04 建造厂丢了买回基地车 (X-29): no yard, a war factory and a depot, money; buy an MCV and deploy it."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    eside = L.other_side(side, rng)
    s = scene('E04 mcv_rebuy: the yard is lost, buy the MCV back (X-29)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=rng.choice([4000, 6000, 9000]))
    bot_base(s, side, fr.D, ['power', 'power', 'ref', 'bar', 'fac', 'dep'], yard=False)
    enemy_yard(s, eside, fr.A)
    return finish(s), spec_of(
        4000, side, eside, ['X-29'],
        score=[('built', 'yard', 0.6), ('bld_value', None, 0.4)],
        asserts=[('first_pick', {'fam': 'prod_veh', 'acts': ['mcv'], 'within': 450, 'name': 'mcv_ordered'}),
                 ('born_within', {'types': 'mcv', 'within': 3000, 'name': 'mcv_bought'}),
                 ('deployed_within', {'within': 3500, 'name': 'mcv_deployed'})],
        metrics=[('mcv_frame', 'first_born', {'types': 'mcv'}), ('deploy_frame', 'deploy_frame', {}),
                 ('bld_value_end', 'bld_value_end', {})],
        arms={'block_veh': {'bot': {'scn_block': 'prod_veh'}}})


# ---------------------------------------------------------------------------------------------------- production
def f_naval_parallel(rng, info, arm, bot):
    """E05 造船不占用陆军出兵 (X-27): naval yard + war factory, enemy ships in sight; ships and tanks both made."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    eside = L.other_side(side, rng, yuri=False)
    s = scene('E05 naval_parallel: ships and tanks in parallel (X-27)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=rng.choice([8000, 12000]))
    bot_base(s, side, fr.D, ['power', 'power', 'ref', 'bar', 'fac', 'radar'])
    # Anchor the shipyard at the top left of a complete water square.
    water = ((x, y) for (x, y), terrain in info.land.items() if terrain == 'W'
             and all(info.land.get((x + dx, y + dy)) == 'W'
                     for dx in range(4) for dy in range(4)))
    w = min(water, key=lambda c: ((c[0] - fr.D[0]) ** 2 + (c[1] - fr.D[1]) ** 2, c))
    s.spawn(1, ROLES[side]['yard_naval'], w, tag='nyard', role='bld')
    enemy_yard(s, eside, fr.A)
    ew = info.snap(*fr.raw(fr.dist * 0.5), fr.D, water=True)
    s.spawn(2, 'DEST' if eside == 'allied' else 'SUB', ew, n=rng.randint(2, 4), tag='eships', role='mob')
    return finish(s), spec_of(
        3000, side, eside, ['X-27'],
        score=[('units_made', None, 1.0)],
        asserts=[('parallel', {'a': 'ship', 'b': ['MTNK', 'HTNK', 'FV', 'HTK', 'SREF', 'TNKD', 'APOC', 'LTNK'],
                               'pad': 600, 'name': 'ships_and_tanks'})],
        metrics=[('land_born', 'born', {'kind': 'vehicle'}), ('ships_born', 'born', {'types': 'ship'}),
                 ('land_value', 'born', {'kind': 'vehicle', 'value': True})],
        arms={'block_nav': {'bot': {'scn_block': 'prod_nav'}}}, maps=WET)


def f_exit(rng, info, arm, bot):
    """E06 出口走廊 + 新车脱困 (J-01, E-02): the war factory's exit is plugged by a power plant (arm `open`: not)."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    eside = L.other_side(side, rng)
    s = scene('E06 exit: a plugged war factory exit (J-01, E-02)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=rng.choice([6000, 10000]))
    b = L.BASE[side]
    s.spawn(1, b['yard'], fr.D, tag='byard', role='yard')
    wf = (fr.D[0] - 2, fr.D[1] - 7)
    s.spawn(1, b['fac'], wf, tag='wf', role='bld')
    for i, r in enumerate(['power', 'ref', 'bar']):
        s.spawn(1, b[r], (fr.D[0] + 5, fr.D[1] + 4 * i - 3), tag='bbld', role='bld')
    if arm != 'open':
        s.spawn(1, b['power'], (wf[0] + 5, wf[1] + 1), tag='plug', role='bld')
    enemy_yard(s, eside, fr.A)
    return finish(s), spec_of(
        3000, side, eside, ['J-01', 'E-02'],
        score=[('units_made', None, 1.0)],
        asserts=[('exit_clear', {'within': 450, 'd': 3, 'name': 'no_stuck_vehicle'})],
        metrics=[('vehicles', 'born', {'kind': 'vehicle'}), ('stuck', 'stuck', {'within': 450, 'd': 3}),
                 ('plug_sold', 'sold', {'types': 'power'})],
        arms={'open': {}})


def f_idle_army(rng, info, arm, bot):
    """E07 宏观：大军闲在家要出击 (E-01): a big army at home, a weak enemy base; an attack must start."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet', 'yuri'])
    eside = L.other_side(side, rng)
    s = scene('E07 idle_army: a big idle army at home (E-01)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=rng.choice([0, 2000]))
    bot_base(s, side, fr.D, ['power', 'ref', 'bar', 'fac'])
    for t, k in mix(rng, L.TANKS[side] + L.INF[side][:1], rng.randint(10, 16)).items():
        s.spawn(1, t, fr.side_dir(rng.randint(-120, 120), rng.randint(5, 8)), n=k, tag='army', role='force')
    s.spawn(2, L.BASE[eside]['yard'], fr.A, tag='eyard', role='yard')
    for i in range(rng.randint(0, 2)):
        s.spawn(2, rng.choice(L.DEF_GROUND[eside]), fr.at(fr.dist - rng.randint(6, 9), rng.randint(-5, 5)), tag='def')
    return finish(s), spec_of(
        4500, side, eside, ['E-01'],
        score=[('kill', 'eyard', 0.5), ('exch', None, 0.5)],
        asserts=[('fam_used', {'fam': 'main'}), ('pick_within', {'fam': 'main', 'within': 1500, 'name': 'attack_starts'})],
        metrics=[('lost_enemy', 'lost_enemy', {}), ('lost_own', 'lost_own', {}), ('attack_frame', 'pick_frame', {'fam': 'main'})],
        arms={'block_main': {'bot': {'scn_block': 'main'}}})


def f_inf_mix(rng, info, arm, bot):
    """E08 步兵配比 (E-03): barracks, money, enemy infantry and dogs coming; Allied keeps GGI a minority."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    eside = L.other_side(side, rng, yuri=False)
    s = scene('E08 inf_mix: infantry mix vs an infantry wave (E-03)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=rng.choice([2000, 4000]))
    bot_base(s, side, fr.D, ['power', 'ref', 'bar', 'bar' if rng.random() < .3 else 'power'])
    enemy_yard(s, eside, fr.A)
    wave = fr.at(min(fr.dist - 8, 30), 0)
    s.spawn(2, 'DOG', wave, n=rng.randint(2, 5), tag='wave', role='mob')
    s.spawn(2, L.INF[eside][0], wave, n=rng.randint(4, 8), tag='wave', role='mob')
    s.add(f'order 2 wave attackmove {fr.D[0]} {fr.D[1]} at={rng.randint(600, 1200)}')
    return finish(s), spec_of(
        3000, side, eside, ['E-03'],
        score=[('kill', 'wave', 0.5), ('exch', None, 0.5)],
        asserts=[('share_max', {'of_kind': 'infantry', 'types': 'gi', 'max_pct': 34, 'min_n': 3,
                                'name': 'gi_minority'})] if side == 'allied' else [],
        metrics=[('inf_born', 'born', {'kind': 'infantry'}), ('gi_born', 'born', {'types': 'gi'}),
                 ('dogs_born', 'born', {'types': ['DOG', 'ADOG']}), ('lost_own', 'lost_own', {})],
        arms={})


def f_budget(rng, info, arm, bot):
    """E09 生产细则 (E-04): little money, every factory; never below 0, few cancellations."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet', 'yuri'])
    eside = L.other_side(side, rng)
    s = scene('E09 budget: tight money, all factories (E-04)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=rng.choice([300, 800, 1500]))
    bot_base(s, side, fr.D, ['power', 'power', 'ref', 'bar', 'fac', 'radar'])
    enemy_yard(s, eside, fr.A)
    return finish(s), spec_of(
        3000, side, eside, ['E-04'],
        score=[('money_gain', None, 0.5), ('units_made', None, 0.5)],
        asserts=[('money_nonneg', {}), ('log_max', {'rec': 'prod2', 'key': 'cancel', 'max': 3, 'name': 'cancels_le3'})],
        metrics=[('money_min', 'money_min', {}), ('cancels', 'log_last', {'rec': 'prod2', 'key': 'cancel'}),
                 ('units_value', 'born', {'kind': 'vehicle', 'value': True})],
        arms={})


def f_harv_threat(rng, info, arm, bot):
    """E10 矿车危险先验 (E-05): harvesters on the field, enemy tanks come at a random time; flee vs keep mining."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    eside = L.other_side(side, rng, yuri=False)
    s = scene('E10 harv_threat: raiders at the ore field (E-05)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=1000)
    bot_base(s, side, fr.D, ['power', 'ref', 'bar'])
    ore = nearest_ore(info, fr.D)
    harv = 'CMIN' if side == 'allied' else 'HARV'
    s.spawn(1, harv, ore, n=2, tag='harv', role='harv', hp=rng.choice([60, 100]))
    enemy_yard(s, eside, fr.A)
    s.spawn(2, rng.choice(L.TANKS[eside]), fr.at(min(fr.dist - 8, 28), rng.randint(-6, 6)), n=rng.randint(1, 3),
            tag='raid', role='mob')
    s.add(f'order 2 raid attackmove {ore[0]} {ore[1]} at={rng.randint(200, 900)}')
    return finish(s), spec_of(
        3000, side, eside, ['E-05'],
        score=[('survive', 'harv', 0.6), ('money_gain', None, 0.4)],
        asserts=[('alive_end', {'types': 'harvester', 'min': 0.5, 'name': 'harvesters_live'})],
        metrics=[('harv_lost', 'tag_lost', {'tag': 'harv'}), ('income', 'income', {}), ('money_end', 'money_end', {})],
        arms={'no_flee': {'scn': {'harv_flee_value': 999999, 'harv_flee_eta': 0}}})


def f_reachable(rng, info, arm, bot):
    """E11 生产估值看打得到 (E-06): the enemy has no aircraft: no AA-only units (arm `enemy_air`: jets do come)."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    eside = L.other_side(side, rng, yuri=False)
    s = scene('E11 reachable: no enemy air, no AA builds (E-06)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=rng.choice([6000, 10000]))
    bot_base(s, side, fr.D, ['power', 'power', 'ref', 'bar', 'fac', 'radar'])
    s.spawn(2, L.BASE[eside]['yard'], fr.A, tag='eyard', role='yard')
    for t, k in mix(rng, L.TANKS[eside], rng.randint(4, 8)).items():
        s.spawn(2, t, fr.at(fr.dist - 6, rng.randint(-4, 4)), n=k, tag='earmy', role='mob')
    if arm == 'enemy_air':
        s.spawn(2, 'GAAIRC', (fr.A[0] + 5, fr.A[1]), tag='ebld')
        s.spawn(2, 'ORCA', fr.at(fr.dist - 4, 0), n=4, tag='jets', role='air')
        s.add('order 2 jets attack bbld at=900')
    return finish(s), spec_of(
        3500, side, eside, ['E-06'],
        score=[('units_made', None, 1.0)],
        asserts=[('born_none', {'types': 'aa_only', 'name': 'no_aa_only_units'})] if arm != 'enemy_air' else [],
        metrics=[('aa_born', 'born', {'types': 'aa_only'}), ('vehicles', 'born', {'kind': 'vehicle'})],
        arms={'enemy_air': {}})


def f_gap(rng, info, arm, bot):
    """E12 裂缝产生器按对手造 (E-07): Allied bot with a battle lab and money; does it build a gap generator?"""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    eside = rng.choice(['soviet', 'yuri', 'allied'])
    s = scene('E12 gap: gap generator by opponent (E-07)', info, rng, bot, 'allied', eside, pos_b, pos_e,
              credits=rng.choice([8000, 15000]))
    bot_base(s, 'allied', fr.D, ['power', 'power', 'power', 'ref', 'bar', 'fac', 'radar', 'lab'])
    enemy_yard(s, eside, fr.A)
    return finish(s), spec_of(
        4000, 'allied', eside, ['E-07'],
        score=[('bld_value', None, 1.0)],
        asserts=[('capability', {'missing': 'gap generator rule (no GAGAP logic in production.rs)'})],
        metrics=[('gap_born', 'born', {'types': 'gap'})],
        arms={}, status='needs:gap-generator')


# ---------------------------------------------------------------------------------------------------- development
def f_opening(rng, info, arm, bot):
    """E13 开局序列 + 早期扩张 (E-09, X-17, E-08, X-18): an MCV and standard money; opening order, income, the first
    expansion, no naval yard on a dry map."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet', 'yuri'])
    eside = L.other_side(side, rng)
    s = scene('E13 opening: from an MCV (E-09, X-17, E-08, X-18)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=10000)
    mcv = {'allied': 'AMCV', 'soviet': 'SMCV', 'yuri': 'PCV'}[side]
    s.spawn(1, mcv, fr.D, tag='mcv', role='mcv')
    enemy_yard(s, eside, fr.A)
    dry = info.m['name'] in DRY
    asserts = [('first_born', {'types': 'power', 'exclude': 'yard', 'name': 'opening_power_first'}),
               ('born_within', {'types': 'refinery', 'within': 2500, 'name': 'refinery_by_2500'}),
               ('deployed_within', {'within': 300, 'name': 'mcv_deploys'})]
    if dry:
        asserts.append(('born_none', {'types': 'navalyard', 'name': 'no_naval_yard_dry'}))
    return finish(s), spec_of(
        6000, side, eside, ['E-09', 'X-17', 'E-08', 'X-18'],
        score=[('money_gain', None, 0.5), ('bld_value', None, 0.5)],
        asserts=asserts,
        metrics=[('income', 'income', {}), ('refinery_frame', 'first_born', {'types': 'refinery'}),
                 ('refineries', 'born', {'types': 'refinery'}), ('yards', 'born', {'types': 'yard'}),
                 ('second_yard_frame', 'nth_born', {'types': 'yard', 'n': 2}),
                 ('units_value', 'born', {'kind': 'vehicle', 'value': True}), ('bld_value_end', 'bld_value_end', {})],
        arms={'opening1': {'scn': {'opening_order': 1}},
              'no_expand': {'scn': {'expand_frame': 999999, 'expand_early_from': 999999}}})


def ore_cells(info):
    return [c for c, ch in info.land.items() if ch == '$']


def nearest_ore(info, c):
    ore = ore_cells(info)
    return min(ore, key=lambda o: math.hypot(o[0] - c[0], o[1] - c[1])) if ore else c


def f_far_ore(rng, info, arm, bot):
    """E14 家矿不够：提前扩张 / 搬家 (X-19, J-10, V1-12, V1-13): a base far from any ore field; money buys a refinery or
    an MCV near ore (arm `broke`: no money, so the yard itself must move)."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    eside = L.other_side(side, rng)
    ore = ore_cells(info)
    # the start side's ground farthest from ore within 16 cells of the start
    cands = [c for c, k in info.comp.items() if k == info.comp.get(info.snap_any(*fr.D))
             and math.hypot(c[0] - fr.D[0], c[1] - fr.D[1]) < 16]
    far = max(cands, key=lambda c: min((math.hypot(o[0] - c[0], o[1] - c[1]) for o in ore), default=0))
    dfar = min((math.hypot(o[0] - far[0], o[1] - far[1]) for o in ore), default=0)
    cr = rng.choice([4000, 7000])
    s = scene('E14 far_ore: no ore near the base (X-19, J-10, V1-12)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=0 if arm == 'broke' else cr)
    bot_base(s, side, far, ['power', 'ref', 'bar', 'fac', 'dep'])
    s.spawn(1, 'CMIN' if side == 'allied' else 'HARV', (far[0] + 3, far[1] + 3), tag='harv', role='harv')
    enemy_yard(s, eside, fr.A)
    sample = sorted(ore, key=lambda o: math.hypot(o[0] - far[0], o[1] - far[1]))[:400]
    return finish(s), spec_of(
        6000, side, eside, ['X-19', 'J-10', 'V1-12', 'V1-13'],
        score=[('money_gain', None, 0.6), ('bld_value', None, 0.4)],
        asserts=[('near_ore', {'types': ['refinery', 'yard'], 'r': 10, 'within': 5000, 'name': 'new_site_by_ore'})],
        metrics=[('income', 'income', {}), ('refinery_frame', 'first_born', {'types': 'refinery'}),
                 ('yard_frame', 'first_born', {'types': 'yard'}), ('deploy_frame', 'deploy_frame', {}),
                 ('money_end', 'money_end', {})],
        arms={'broke': {}, 'no_expand': {'scn': {'expand_frame': 999999, 'expand_early_from': 999999}}},
        ore=sample, ore_dist=round(dfar))


# ---------------------------------------------------------------------------------------------------- placement
def f_sell(rng, info, arm, bot):
    """J01 卖建筑禁区 (J-02, X-20, V1-14): tanks hammer a power plant, a reactor/other building is at low health;
    the plant under attack is not sold, the dying building elsewhere may be."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    eside = L.other_side(side, rng, yuri=False)
    s = scene('J01 sell: no-sale zones under attack (J-02, X-20, V1-14)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=rng.choice([3000, 10000]))
    b = L.BASE[side]
    s.spawn(1, b['yard'], fr.D, tag='byard', role='yard')
    s.spawn(1, b['power'], fr.at(6, 0), tag='plant', role='power')
    for r in ['power', 'ref', 'bar', 'fac', 'radar']:
        s.spawn(1, b[r], fr.side_dir(rng.randint(-170, 170), rng.randint(6, 9)), tag='bbld', role='bld')
    s.spawn(1, b['radar'] if side == 'allied' else 'NANRCT', fr.side_dir(rng.randint(120, 240), 10),
            tag='weak', role='bld', hp=rng.randint(12, 22))
    enemy_yard(s, eside, fr.A)
    s.spawn(2, L.MBT[eside], fr.at(16, 0), n=rng.randint(3, 5), tag='tanks', role='mob')
    s.add('order 2 tanks attack plant at=5')
    s.add(f'order 2 tanks attack weak at={rng.randint(700, 1200)}')
    return finish(s), spec_of(
        2400, side, eside, ['J-02', 'X-20', 'V1-14'],
        score=[('money_gain', None, 0.4), ('survive', 'bbld', 0.3), ('exch', None, 0.3)],
        asserts=[('not_sold_tag', {'tag': 'plant', 'name': 'attacked_plant_not_sold'}),
                 ('not_sold', {'types': 'yard', 'name': 'yard_not_sold'})],
        metrics=[('sold', 'sold', {}), ('money_end', 'money_end', {}), ('lost_own', 'lost_own', {})],
        arms={'no_sell': {'scn': {'sell_hp_pct': 0}}})


def f_layout(rng, info, arm, bot):
    """J02 基地布局 (J-03, J-02, X-22, X-18): a base with money grows for 6000 frames: tech away from the enemy,
    the battle lab among the candidates, a reactor away from key buildings, no naval yard on a dry map."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    eside = L.other_side(side, rng)
    s = scene('J02 layout: base build-up with money (J-03, J-02, X-22, X-18)', info, rng, bot, side, eside, pos_b,
              pos_e, credits=rng.choice([20000, 30000]))
    bot_base(s, side, fr.D, ['power', 'power', 'ref', 'bar', 'fac', 'radar'])
    enemy_yard(s, eside, fr.A)
    asserts = [('behind', {'types': 'tech', 'slack': 3, 'name': 'tech_behind_yard'}),
               ('cand_has', {'act': 'lab', 'name': 'lab_candidate'}),
               ('min_dist_to', {'types': ['NANRCT'], 'to': 'key', 'gap': 10, 'name': 'reactor_apart'})]
    if info.m['name'] in DRY:
        asserts.append(('born_none', {'types': 'navalyard', 'name': 'no_naval_yard_dry'}))
    return finish(s), spec_of(
        6000, side, eside, ['J-03', 'J-02', 'X-22', 'X-18'],
        score=[('bld_value', None, 1.0)],
        asserts=asserts,
        metrics=[('bld_value_end', 'bld_value_end', {}), ('lab_frame', 'first_born', {'types': 'lab'}),
                 ('naval_yards', 'born', {'types': 'navalyard'}), ('depots', 'born', {'types': 'depot'})],
        arms={'lab_early': {'scn': {'lab_frame': 0, 'lab_credits': 0}}})


def f_spread(rng, info, arm, bot):
    """J03 见过超武后分散布局 (J-04): the enemy has a nuclear silo (arm `no_silo`: not); new key buildings apart."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    s = scene('J03 spread: key buildings apart under a superweapon (J-04)', info, rng, bot, side, 'soviet', pos_b,
              pos_e, credits=rng.choice([20000, 30000]))
    bot_base(s, side, fr.D, ['power', 'ref'])
    s.spawn(2, 'NACNST', fr.A, tag='eyard', role='yard')
    s.spawn(2, 'NAPOWR', (fr.A[0] + 5, fr.A[1]), tag='ebld')
    if arm != 'no_silo':
        s.spawn(2, 'NAMISL', (fr.A[0] + 6, fr.A[1] - 6), tag='silo')
    return finish(s), spec_of(
        5000, side, 'soviet', ['J-04'],
        score=[('bld_value', None, 1.0)],
        asserts=[('spread', {'types': 'key', 'gap': 6, 'name': 'key_gap_ge6'})] if arm != 'no_silo' else [],
        metrics=[('min_key_gap', 'min_gap', {'types': 'key'}), ('bld_value_end', 'bld_value_end', {})],
        arms={'no_silo': {}})


def f_shore(rng, info, arm, bot):
    """J04 海岸铺建 vs 收车搬家 (J-06): an inland base, enemy ships; a naval yard must come (creep or move)."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    eside = L.other_side(side, rng, yuri=False)
    s = scene('J04 shore: inland base needs a naval yard (J-06)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=rng.choice([10000, 20000]))
    bot_base(s, side, fr.D, ['power', 'power', 'ref', 'bar', 'fac', 'radar'])
    enemy_yard(s, eside, fr.A)
    ew = info.snap(*fr.raw(fr.dist * 0.5), fr.D, water=True)
    s.spawn(2, 'DEST' if eside == 'allied' else 'SUB', ew, n=3, tag='eships', role='mob')
    return finish(s), spec_of(
        6000, side, eside, ['J-06'],
        score=[('built', 'navalyard', 0.7), ('money_gain', None, 0.3)],
        asserts=[('born_within', {'types': 'navalyard', 'within': 5000, 'name': 'naval_yard_built'})],
        metrics=[('navalyard_frame', 'first_born', {'types': 'navalyard'}), ('money_end', 'money_end', {}),
                 ('deploy_frame', 'deploy_frame', {})],
        arms={'block_nav': {'bot': {'scn_block': 'prod_nav'}}}, maps=WET, status='needs:ft/j-place J-06 (not merged)')


def f_mcv_dodge(rng, info, arm, bot):
    """J05 MCV 生存微操 (J-08): an MCV on its way meets terror drones or a jet strike."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    eside = 'soviet' if side == 'allied' else 'allied'
    threat = rng.choice(['drone', 'jets'])
    s = scene(f'J05 mcv_dodge ({threat}): keep the MCV alive (J-08)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=2000)
    bot_base(s, side, fr.D, ['power', 'ref', 'fac'])
    s.spawn(1, {'allied': 'AMCV', 'soviet': 'SMCV'}[side], fr.at(rng.randint(14, 20), rng.randint(-4, 4)), tag='mcv')
    enemy_yard(s, eside, fr.A)
    if threat == 'drone':
        s.spawn(2, 'DRON', fr.at(rng.randint(26, 32), 0), n=rng.randint(1, 2), tag='drone', role='mob')
        s.add(f'order 2 drone attack mcv at={rng.randint(5, 100)}')
    else:
        s.spawn(2, 'GAAIRC', (fr.A[0] + 5, fr.A[1]), tag='ebld')
        s.spawn(2, 'ORCA', fr.at(max(24, fr.dist - 6), 0), n=rng.randint(2, 4), tag='jets', role='air')
        s.add(f'order 2 jets attack mcv at={rng.randint(5, 200)}')
    return finish(s), spec_of(
        2000, side, eside, ['J-08'],
        score=[('survive', 'mcv', 0.7), ('exch', None, 0.3)],
        asserts=[('mcv_or_yard', {'name': 'mcv_lives'})],
        metrics=[('mcv_lost', 'tag_lost', {'tag': 'mcv'}), ('lost_own', 'lost_own', {})],
        arms={}, threat=threat, status='needs:ft/j-place J-08 (442898e not merged)')


def f_gcan(rng, info, arm, bot):
    """J06 法国巨炮 + 前线基地车 (J-09): French bot, MCV + money, an enemy base behind towers."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    eside = rng.choice(['soviet', 'yuri'])
    s = L.Scene('J06 gcan: Grand Cannon from a forward yard (J-09)')
    s.add(f"map {info.m['map']}")
    s.add(f'seed {rng.randrange(1, 9999)}')
    seats(s, bot, 'dummy', 'French', side_country(rng, eside), pos_b, pos_e)
    s.add(f'credits 1 {rng.choice([10000, 15000])}')
    s.add('credits 2 0')
    bot_base(s, 'allied', fr.D, ['power', 'power', 'ref', 'bar', 'fac', 'radar', 'dep'])
    s.spawn(1, 'AMCV', fr.at(fr.dist * 0.45, 0), tag='mcv')
    enemy_yard(s, eside, fr.A)
    for i in range(rng.randint(2, 4)):
        s.spawn(2, rng.choice(L.DEF_GROUND[eside]), fr.at(fr.dist - rng.randint(6, 9), rng.randint(-6, 6)), tag='def')
    return finish(s), spec_of(
        6000, 'allied', eside, ['J-09'],
        score=[('kill', 'def', 0.5), ('kill', 'eyard', 0.5)],
        asserts=[('born_within', {'types': ['GTGCAN'], 'within': 5000, 'name': 'grand_cannon_built'})],
        metrics=[('gcan_frame', 'first_born', {'types': ['GTGCAN']}), ('lost_enemy', 'lost_enemy', {})],
        arms={}, status='needs:ft/j-place J-09 (cd3582a not merged)')


def f_yard_dodge(rng, info, arm, bot):
    """J07 建造厂躲轰炸/超武 (J-11a/b/c): kirovs, a jet strike or a nuke on the yard; pack and run only when it
    would die (arm `full_hp`: a nuke on a full-health yard that survives it: no packing)."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    threat = rng.choice(['kirov', 'jets', 'nuke'])
    eside = 'allied' if threat == 'jets' else 'soviet'
    s = scene(f'J07 yard_dodge ({threat}) (J-11a/b/c)', info, rng, bot, side, eside, pos_b, pos_e, credits=3000)
    hp = rng.randint(35, 60)
    hp = None if arm == 'full_hp' else hp
    b = L.BASE[side]
    s.spawn(1, b['yard'], fr.D, tag='byard', role='yard', hp=hp)
    for r in ['power', 'ref', 'bar']:
        s.spawn(1, b[r], fr.side_dir(rng.randint(-150, 150), 6), tag='bbld', role='bld')
    s.spawn(2, L.BASE[eside]['yard'], fr.A, tag='eyard', role='yard')
    if threat == 'kirov':
        s.spawn(2, 'ZEP', fr.side_dir(rng.randint(-60, 60), rng.randint(24, 32)), n=rng.randint(1, 2), tag='kirov')
        s.add(f'order 2 kirov attack byard at={rng.randint(5, 200)}')
    elif threat == 'jets':
        s.spawn(2, 'GAAIRC', (fr.A[0] + 5, fr.A[1]), tag='ebld')
        s.spawn(2, 'ORCA', fr.at(max(24, fr.dist - 6), 0), n=rng.randint(3, 5), tag='jets')
        s.add(f'order 2 jets attack byard at={rng.randint(5, 200)}')
    else:
        s.spawn(2, 'NAPOWR', (fr.A[0] + 5, fr.A[1]), tag='ebld')
        s.spawn(2, 'NAMISL', (fr.A[0] - 6, fr.A[1] + 4), tag='silo')
        t = rng.randint(200, 600)
        s.add(f'charge 2 NUKE at={t}')
        s.add(f'order 2 - launch NUKE @byard 1 1 at={t}')
    return finish(s), spec_of(
        3000, side, eside, ['J-11a', 'J-11b', 'J-11c'],
        score=[('yard_alive', None, 0.7), ('survive', 'bbld', 0.3)],
        asserts=[('mcv_or_yard', {'name': 'yard_or_mcv_alive'})]
                + ([('not_packed', {'name': 'full_hp_not_packed'})] if arm == 'full_hp' and threat == 'nuke' else []),
        metrics=[('yard_alive', 'alive_end', {'types': ['yard', 'mcv']}), ('lost_own', 'lost_own', {})],
        arms={'full_hp': {}}, threat=threat)


def f_deploy(rng, info, arm, bot):
    """J08 扩张点放置 (X-21, V1-13): an MCV at a random cell near the base (XMP08T2: also the 74,58 spot); it must
    deploy soon."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    eside = L.other_side(side, rng)
    s = scene('J08 deploy: an MCV must deploy (X-21, V1-13)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=rng.choice([0, 3000]))
    if info.m['name'] == 'XMP08T2' and rng.random() < 0.5:
        cell = (74, 58)
    else:
        cell = fr.side_dir(rng.randint(-180, 180), rng.randint(10, 22))
    s.spawn(1, {'allied': 'AMCV', 'soviet': 'SMCV'}[side], cell, tag='mcv')
    enemy_yard(s, eside, fr.A)
    return finish(s), spec_of(
        1200, side, eside, ['X-21', 'V1-13'],
        score=[('built', 'yard', 1.0)],
        asserts=[('deployed_within', {'within': 900, 'name': 'deployed_900'})],
        metrics=[('deploy_frame', 'deploy_frame', {})],
        arms={}, cell=list(cell))


def f_wall(rng, info, arm, bot):
    """J09 围墙 (J-05, X-15, X-16): enemy engineers try to capture base buildings; arm `walled` puts a wall round
    the base first (the mechanism: does a wall stop them). The bot building its own walls is not in the bot yet."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    eside = L.other_side(side, rng, yuri=False)
    s = scene('J09 wall: engineers vs a walled base (J-05, X-15, X-16)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=rng.choice([5000, 20000]))
    b = L.BASE[side]
    s.spawn(1, b['yard'], fr.D, tag='byard', role='yard')
    for (dx, dy), r in zip([(5, 0), (-5, 0), (0, 5), (0, -5)], ['power', 'ref', 'bar', 'power']):
        s.spawn(1, b[r], (fr.D[0] + dx, fr.D[1] + dy), tag='bbld', role='bld')
    if arm == 'walled':
        wall = 'GAWALL' if side == 'allied' else 'NAWALL'
        R = 10
        for k in range(-R, R + 1):
            for c in ((fr.D[0] + k, fr.D[1] - R), (fr.D[0] + k, fr.D[1] + R), (fr.D[0] - R, fr.D[1] + k),
                      (fr.D[0] + R, fr.D[1] + k)):
                if info.land.get(c) in L.PASSABLE:
                    s.add(f'spawn 1 {wall} {c[0]} {c[1]}')
    enemy_yard(s, eside, fr.A)
    s.spawn(2, 'ENGINEER' if eside == 'allied' else 'SENGINEER', fr.at(min(fr.dist - 8, 22), rng.randint(-4, 4)),
            n=rng.randint(2, 4), tag='eng', role='mob')
    s.add(f'order 2 eng capture byard at={rng.randint(5, 300)}')
    return finish(s), spec_of(
        2000, side, eside, ['J-05', 'X-15', 'X-16'],
        score=[('survive', 'bbld', 0.5), ('survive', 'byard', 0.5)],
        asserts=[('capability', {'missing': 'bot never builds walls (econ::building_skipped(wall)); J-05 r1-r3 on '
                                            'ft/j-place not merged'})],
        metrics=[('captured', 'captured', {}), ('eng_lost', 'tag_lost', {'tag': 'eng'})],
        arms={'walled': {}}, status='needs:walls (J-05, X-15)')


def f_wallref(rng, info, arm, bot):
    """J10 X-14 没矿时围墙精炼厂 (bot side): the base cannot reach ore; if the bot ever builds a refinery here it
    should be walled shut (no free harvester, the 1,400 back) with fewer than 14 wall sections. Mechanism verified
    with the scenarios/x14/ examples (dummy, s-open/s-full/s-noright)."""
    pos_b, pos_e, fr = pick_map_side(rng, info)
    side = rng.choice(['allied', 'soviet'])
    eside = L.other_side(side, rng)
    s = scene('J10 wallref: a refinery with no ore in reach (X-14)', info, rng, bot, side, eside, pos_b, pos_e,
              credits=rng.choice([4000, 8000]))
    bot_base(s, side, fr.D, ['power', 'bar', 'fac', 'radar'])
    enemy_yard(s, eside, fr.A)
    return finish(s), spec_of(
        3000, side, eside, ['X-14'],
        score=[('money_gain', None, 1.0)],
        asserts=[('walled_refinery', {'max_walls': 14})],
        metrics=[('refineries', 'born', {'types': 'refinery'}), ('harvesters', 'born', {'types': 'harvester'}),
                 ('money_end', 'money_end', {})],
        arms={}, maps=['Dry Heat LE'], status='needs:walled-refinery (E lane)')


f_naval_parallel.maps = WET
f_shore.maps = WET
f_wallref.maps = ['Dry Heat LE']

ECON_FAMILIES = {
    'e_power_first': f_power_first, 'e_power_resite': f_power_resite, 'e_rebuild_factory': f_rebuild_factory,
    'e_mcv_rebuy': f_mcv_rebuy, 'e_naval_parallel': f_naval_parallel, 'e_exit': f_exit, 'e_idle_army': f_idle_army,
    'e_inf_mix': f_inf_mix, 'e_budget': f_budget, 'e_harv_threat': f_harv_threat, 'e_reachable': f_reachable,
    'e_gap': f_gap, 'e_opening': f_opening, 'e_far_ore': f_far_ore, 'j_sell': f_sell, 'j_layout': f_layout,
    'j_spread': f_spread, 'j_shore': f_shore, 'j_mcv_dodge': f_mcv_dodge, 'j_gcan': f_gcan,
    'j_yard_dodge': f_yard_dodge, 'j_deploy': f_deploy, 'j_wall': f_wall, 'j_wallref': f_wallref,
}
