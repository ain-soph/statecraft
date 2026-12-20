"""Tactical experiments. Script arms replace seat one with a dummy."""

import math

import scnlib as L
import zt_maps as maps


def point(c):
    return f'{c[0]} {c[1]}'


def closest(cells, target):
    return min(cells, key=lambda c: (math.dist(c, target), c))


class Trial(L.Scene):
    def __init__(self, key, rng, info, arm, bot):
        super().__init__(key)
        self.key, self.arm, self.rng, self.info = key, arm, rng, info
        self.fr = L.Frame(info, 0, 1)
        self.at = self.fr.at
        self.arms, self.checks = {}, []
        self.sample = 5 if key in ('z09', 'k04') else 30
        self.ticks = 1800
        self.score = [('trade', None, 1), ('survive', 'byard', 1)]
        country = dict(
            z01='Confederation',
            z02='Africans',
            z03='Africans',
            z05='Arabs',
            z06='YuriCountry',
            z07='YuriCountry',
            z08='YuriCountry',
            z09='Arabs',
            k04='Russians',
            k04_mc='YuriCountry',
        ).get(key, 'Americans')
        self.side = L.SIDE_OF[country]
        self.opp = 'bot' if key == 'v01' else 'dummy'
        self.add('map ' + info.m['map'])
        self.add(f'seed {rng.randrange(1, 10000)}')
        player = 'dummy' if arm.startswith('s_') else 'bot ' + bot
        enemy = 'bot ' + bot if self.opp == 'bot' else 'dummy'
        self.seat(1, player, country, 0)
        self.seat(2, enemy, 'Russians', 1)
        self.add('clear 1')
        self.add('clear 2')
        money = dict(z06=8000, t04=6000, n01=10000, n06=10000, k03=3000)
        self.add(f'credits 1 {money.get(key, 0)}')
        self.add('credits 2 0')
        self.spawn(1, L.BASE[self.side]['yard'], self.fr.D, tag='byard')
        self.spawn(2, 'NACNST', self.fr.A, tag='eyard')
        self.spawn(1, L.BASE[self.side]['power'], self.at(-5), tag='power')
        self.add('track house 1')

    def text(self, ticks, sample=None):
        return super().text(ticks, sample or self.sample)

    def unit(self, tag, ty, d, n=1, side=1, offset=0, **kw):
        loc = self.at(d, offset) if isinstance(d, int) else d
        self.spawn(side, ty, loc, n=n, tag=tag, **kw)

    def order(self, tag, cmd, at=5, side=1):
        if side == 1 and not self.arm.startswith('s_') or side == 2 and self.opp == 'bot':
            raise ValueError(f'{self.key}: scripted order on bot seat {side}')
        self.add(f'order {side} {tag} {cmd} at={at}')

    def load(self, tag, ty, n):
        self.add(f'load {tag} {ty} {n}')
        self.track.append(tag + '.cargo')

    def scripts(self, *names):
        self.arms.update(('s_' + n, {}) for n in names)
        return self.arm.removeprefix('s_') if self.arm.startswith('s_') else None

    def block(self, fam):
        self.arms['block_' + fam] = dict(bot=dict(scn_block=fam))

    def check(self, kind, **p):
        if self.arm.startswith('s_') and kind in ('fam_used', 'no_fam'):
            return
        self.checks.append((kind, p))

    def delay(self, a, b, limit):
        self.check('event_delay', a=a, b=b, min=0, max=limit, name='until_' + b[0])

    def spec(self):
        scripts = [a for a in self.arms if a.startswith('s_')]
        pairs = [('base', 'greedy')] + [('base', a) for a in self.arms if a not in scripts]
        pairs += [(scripts[0], a) for a in scripts[1:]]
        return dict(
            arms=self.arms,
            ab=pairs,
            ticks=self.ticks,
            side=self.side,
            eside='soviet',
            opp=self.opp,
            asserts=self.checks,
            score=self.score,
            covers=[self.key[0].upper() + '-' + self.key[1:3]],
            landmap=L.map_dir(self.info.m) + '/landmap.txt',
        )


def special(s):
    k = s.key
    if k in ('z01', 'z02', 'z03'):
        for j in range(3):
            s.unit(f'hv{j}', 'NAWEAP', 33, side=2, offset=7 * (j - 1))
        s.score = [('kill', f'hv{j}', 1) for j in range(3)] + [('trade', None, 1)]
        if k == 'z01':
            a = s.scripts('one_by_one', 'rush')
            tags = []
            for j in range(6):
                tag = f'bomb{j}'
                tags.append(tag)
                s.unit(tag, 'TERROR', 8, offset=4 * j - 10)
                if a:
                    s.order(tag, f'attack hv{j % 3}', 5 + (90 * j if a == 'one_by_one' else 0))
            s.check('min_gap', tag=tags, r=3, max_share=25)
        elif k == 'z02':
            a = s.scripts('park', 'clump')
            tags = ['bomb', 'truck']
            s.unit('truck', 'DTRUCK', 10, 2)
            s.unit('bomb', 'TERROR', 11, 4)
            s.unit('army', 'HTNK', 12, 6)
            s.unit('wave', 'HTNK', 26, 6, 2)
            s.order('wave', 'attack army', 150, 2)
            if a == 'park':
                for tag in tags:
                    s.order(tag, 'move ' + point(s.at(5, 12)))
            s.check('near_own', tag=tags, others='army', r=2, max_share=25)
        else:
            a = s.scripts('side', 'direct')
            s.unit('truck', 'DTRUCK', 9)
            s.unit('guard', 'NALASR', 20, 2, 2)
            if a == 'side':
                s.order('truck', 'move ' + point(s.at(23, 14)))
            if a:
                s.order('truck', 'attack hv2', 400 if a == 'side' else 5)
            s.check('dist', tag='truck', to='guard', min=6)
            s.check('event_count', event='death', types=['NAWEAP'], min=1)
            return
        s.check('blast_ff', tag=tags, r=3)
    elif k == 'z04':
        a = s.scripts('shoot', 'scatter', 'idle')
        s.unit('army', 'MTNK', 10, 8)
        s.unit('truck', 'DTRUCK', 28, s.rng.randint(2, 3), 2)
        s.order('truck', 'attack army', side=2)
        if a in ('shoot', 'scatter'):
            s.order('army', 'attack truck' if a == 'shoot' else 'scatter', 100)
        s.check('in_blast', tag='truck', own_tag='army', r=3, max_avg=1.5)
        s.check('first_hit', tags=['truck', 'army'], want='truck')
    elif k == 'z05':
        a = s.scripts('deploy', 'nodeploy')
        s.unit('deso', 'DESO', 12, 4)
        s.unit('ally', 'E2', 11, s.rng.randint(1, 5))
        s.unit('wave', 'E2', 24, 16, 2)
        s.order('wave', 'attack deso', 100, 2)
        if a == 'deploy':
            s.order('ally', 'move ' + point(s.at(4)))
            s.order('deso', 'deployinf', 140)
        s.check('deploy_clear', tag='deso', r=3)
    elif k == 'z06':
        s.ticks = 3500
        s.arms['tower_pre'] = {}
        for j, ty in enumerate(('YABRCK', 'YAREFN', 'NAPSIS', 'YAPOWR')):
            s.unit('base', ty, 5 * j, offset=-6)
        if s.arm == 'tower_pre':
            s.unit('tower', 'YAPSYT', 7)
        s.unit('army', 'LTNK', 11, 6)
        s.unit('wave', 'HTNK', 32, 6, 2)
        s.order('wave', 'attack byard', 1800, 2)
        s.check('birth_first', among=['YAPSYT', 'YAGGUN', 'NATBNK'], want=['YAPSYT'])
        s.check('dist', tag='army', to_types=['YAPSYT'], stat='mean', max=8)
    elif k == 'z07':
        a = s.scripts('sell', 'keep')
        s.unit('prime', 'YURIPR', 13)
        s.unit('factory', s.rng.choice(['NAWEAP', 'NAHAND', 'NAREFN']), 19, side=2)
        if a:
            s.order('prime', 'attack factory')
        if a == 'sell':
            s.order('factory', 'sell', 135)
        s.delay(['owner', 'factory'], ['sold', 'factory'], 150)
        s.check('money_gain', min=1)
        s.score = [('money', '1000', 1)]
    elif k == 'z08':
        a = s.scripts('grind', 'keep')
        s.unit('psy', 'YURI', 12, s.rng.randint(3, 4))
        s.unit('grinder', 'YAGRND', 6)
        s.unit('column', 'HTNK', 23, 4, 2)
        s.unit('miner', 'HARV', 21, 1, 2, 4)
        for t in ('column', 'miner'):
            s.order(t, 'move ' + point(s.at(7)), side=2)
        if a:
            s.order('psy', 'attack column')
        if a == 'grind':
            s.order('column', 'enter grinder', 220)
        s.check('event_count', event='owner', tag='miner', max=0)
        s.check('event_count', event='owner', tag='column', min=1)
        s.check('fate_kept', tag='column')
        s.score.append(('money', '2000', 2))
    else:
        a = s.scripts('deploy', 'ride')
        s.unit('truck', 'HTK', 12)
        s.load('truck', 'DESO', 4)
        s.unit('enemy', 'HTNK', 18, 3, 2)
        s.order('enemy', 'attack truck', side=2)
        if a == 'deploy':
            for t in range(30, 601, 30):
                s.order('truck.cargo', 'deployinf', t)
        s.delay(['death', 'truck'], ['deployed', 'truck.cargo'], 60)


def bridge(s):
    k = s.key
    (x, y), box = maps.BRIDGES[s.info.m['name']]
    far = (181, 190) if x == 160 else (112, 92)
    near = (x - 4, y - 2)
    s.add(f'tagat hut CABHUT {x} {y}')
    s.add('decks span ' + ' '.join(map(str, box)))
    s.track.append('hut')
    # Both spans start incomplete. Establish a crossing before testing demolition.
    if k in ('b01', 'b02', 'b03', 'b04', 'b05', 'b07'):
        s.add('tagat remote CABHUT ' + point(far))
        s.unit('repair', 'ENGINEER', far, side=2)
        s.order('repair', 'capture remote', 10, 2)
    want = 'down'
    if k == 'b01':
        a = s.scripts('reroute', 'wait')
        s.unit('army', 'MTNK', near, 6)
        s.unit('spy', 'TANY', (x - 3, y), side=2)
        s.order('spy', 'c4 hut', 400, 2)
        if a:
            s.order('army', 'move ' + point(far), 300)
        if a == 'reroute':
            s.order('army', 'move ' + point(s.fr.D), 600)
        s.check('dist', tag='army', to=near, stat='final', min=5)
    elif k in ('b02', 'b04'):
        a = s.scripts('guard', 'idle') if k == 'b02' else s.scripts('rebomb', 'once')
        saboteur = 1 if a else 2
        s.unit('spy', 'TANY', (x - 3, y), side=saboteur)
        s.order('spy', 'c4 hut', 400, saboteur)
        s.unit('eng', 'SENGINEER', far if k == 'b04' else (x - 9, y), 2, 2)
        s.order('eng', 'capture remote' if k == 'b04' else 'capture hut', 720, 2)
        if k == 'b02':
            s.unit('guard', 'MTNK', (x - 6, y - 4), 6)
            if a == 'guard':
                s.order('guard', 'attack eng', 550)
            s.check('event_count', tag='eng', event='death', min=2)
            s.check('event_count', tag='eng', event='gone', max=0)
        else:
            if a == 'rebomb':
                s.order('spy', 'c4 hut', 800)
            s.check('rebomb', span='span', max=150)
    elif k in ('b03', 'b05'):
        a = s.scripts('c4', 'ambush', 'none') if k == 'b03' else s.scripts('go', 'stay')
        s.unit('spy', 'TANY', (x - 3, y))
        s.unit('convoy', 'HTNK', far, 6, 2)
        start = s.rng.choice([170, 650]) if k == 'b05' else 300
        s.order('convoy', 'move ' + point(near), start, 2)
        if a in ('c4', 'go'):
            s.order('spy', 'c4 hut', 350)
        if a == 'ambush':
            s.order('spy', 'attack convoy', 350)
        s.score.append(('late', 'convoy@hut:5', 3))
        if k == 'b05' and start < 350:
            s.check('count_alive', tag='spy', min=1)
            return
    elif k == 'b07':
        a = s.scripts('break', 'keep')
        s.unit('ship', 'DEST', s.info.snap(x + 9, y - 5, near, water=True), 2)
        if a == 'break':
            s.order('ship', f'forceattack {x + 7} {y - 2}', 400)
        s.check('on_cells', tag='ship', chars='D.=%B$', max_share=0)
        want = 'up'
    else:
        want = 'same' if k == 'b09' else 'up'
        s.unit('army', 'MTNK', near, 6)
        if k == 'b08':
            a = s.scripts('ride', 'walk')
            s.unit('carrier', 'HTK', (x - 12, y))
            s.unit('eng', 'ENGINEER', (x - 13, y))
            if a == 'ride':
                s.order('eng', 'enter carrier')
                s.order('carrier', 'move ' + point(near), 100)
                s.order('carrier', 'unload', 340)
            if a:
                s.order('eng', 'capture hut', 400 if a == 'ride' else 5)
        else:
            a = s.scripts('mend', 'keep' if k == 'b09' else 'detour')
            s.unit('eng', 'ENGINEER', (x - 2, y))
            if a == 'mend':
                s.order('eng', 'capture hut')
            if a == 'detour':
                s.order('army', 'move ' + point(far))
            if k == 'b09':
                s.unit('enemy', 'HTNK', far, 12, 2)
                s.order('enemy', 'attack army', 300, 2)
    s.check('deck_state', name='span', want=want, by=600 if k == 'b03' else 900)
    s.score.append(('deck', want + ':span', 2))


FAMILIES_ZT = {}


def register(fn, keys):
    for key in keys:

        def build(rng, info, arm, bot, key=key):
            s = Trial(key, rng, info, arm, bot)
            fn(s)
            return s, s.spec()

        if key.startswith('b') or key in ('m08', 'm09'):
            build.pool = maps.pool('XMP04T8') if key == 'b07' else maps.pool(*maps.BRIDGES)
        elif key == 'n01':
            build.pool = maps.pool('XMP04T8')
        elif key in ('t05', 'n02', 'n03', 'n04', 'n05', 'y06'):
            build.pool = maps.COAST
        elif key in ('n06', 'v07', 'x24') or key.startswith('t') and key != 't07':
            build.pool = maps.ISLAND
        else:
            build.pool = L.POOL[:1]
        FAMILIES_ZT[key] = build


def lane(letter, count):
    return [f'{letter}{j:02}' for j in range(1, count + 1)]


register(special, lane('z', 9))
register(bridge, lane('b', 9))


def transport(s):
    k, i = s.key, s.info
    s.ticks = 3200
    home = s.fr.D
    dest = i.starts[2] if k == 't08' else s.fr.A
    coast = [
        c
        for c in i.comp
        if i.comp[c] == i.comp.get(dest)
        and any(i.land.get((c[0] + dx, c[1] + dy)) == 'W' for dx, dy in ((1, 0), (-1, 0), (0, 1), (0, -1)))
    ]
    if k == 't07':
        near, far = s.at(32), (42, 60)
    else:
        near = closest(coast, home)
        far = closest(coast, (dest[0] + dest[1] - near[1], dest[1] + near[0] - dest[0]))
    if k == 't04':
        s.block('main')
        s.unit('army', 'MTNK', 9, 6)
        s.unit('raid', 'SAPC', s.at(18), side=2)
        s.load('raid', 'HTNK', 2)
        s.order('raid', 'unload', 100, 2)
        s.check('no_fam', fam=['main', 'harass', 'push'])
        s.check('fam_used', fam='defend')
        return
    names = dict(
        x24=('scouted', 'blind'),
        t01=('safe', 'deep'),
        t02=('return', 'stay'),
        t03=('ranged', 'close'),
        t05=('sea', 'land'),
        t06=('batch', 'trickle'),
        t07=('outside', 'hot'),
        t08=('expand', 'stay'),
    )
    a = s.scripts(*names[k])
    if k == 't05':
        near = s.at(round(s.fr.dist / 2))
    if k != 't08':
        s.unit('defence', 'NASAM' if k == 't07' else 'NALASR', near, 3, 2)
    if k == 't02':
        s.unit('fleet', 'SUB', i.snap(*near, near, water=True), 2, 2)
    boats = ['boat']
    if k in ('t03', 't06') or k == 't01' and s.rng.random() < 0.4:
        boats.append('second')
    for j, tag in enumerate(boats):
        s.unit(tag, 'SHAD' if k == 't07' else 'LCRF', 8, offset=5 * j)
        if k == 't03':
            if not j:
                s.unit('gi', 'E1', 7, 4)
            s.unit('long', 'SREF' if j else 'MGTK', 10, 2 if j else 4, offset=5 * j)
            if a:
                s.order('gi' if not j else 'long', 'enter ' + tag, 5 if not j else 100)
        elif k == 't05':
            s.unit('army', 'MTNK', 6, 2)
            if a:
                s.order('army', 'enter boat' if a == 'sea' else 'attackmove ' + point(dest))
        else:
            ty, n = ('AMCV', 1) if k == 't08' or k == 't01' and j else ('E1', 5)
            s.load(tag, ty, n)
        if a and a != 'land' and not (k == 't08' and a == 'stay'):
            landing = far if a == names[k][0] else near
            t = 200 if k in ('t03', 't05') else 5
            if j and a == 'trickle':
                t += 450
            s.order(tag, 'move ' + point(landing), t)
            unload = t + (360 if k == 't07' else round(math.dist(home, landing) * 20) + 180)
            s.order(tag, 'unload', unload)
            if a == 'return':
                s.order(tag, 'move ' + point(home), unload + 180)
            if a == 'expand':
                s.order('boat.cargo', 'move ' + point(dest), unload + 100)
                s.order('boat.cargo', 'deploy', unload + 640)
            if k == 't06':
                s.order(tag + '.cargo', 'attackmove ' + point(dest), unload + (300 if a == 'batch' else 120))
    cargo = [t + '.cargo' for t in boats]
    if k == 't08':
        s.check('count_alive', types=['GACNST'], far_from_start=25, min=1)
        s.score = [('alive', 'GACNST:2', 1)]
    elif k == 't02':
        s.check('dist', tag='boat', to='start1', stat='final', max=25)
        s.check('dist', tag='boat', to='fleet', min=6)
        s.score = [('survive', 'boat', 1)]
    elif k == 't05':
        s.check('event_count', tag='army', event='enter', min=1)
        s.check('dist', tag='army', to='defence', min=7)
    elif k == 't03':
        s.check('event_first', event='enter', tags=['gi', 'long'], want='gi')
        s.check('exit_dist', tag=['gi', 'long'], to='defence', min=6)
    else:
        if k in ('t06', 't07'):
            s.check('exit_span', tag=cargo, max=90 if k == 't07' else 300)
        if k != 't06':
            s.check('exit_dist', tag=cargo, to='defence', min=8)
        if k in ('x24', 't06'):
            s.check('survive_at', tag=cargo[0], after=['exit', cargo[0]], frames=900, min=50)
        s.score.append(('survive', cargo[0], 2))


def naval(s):
    k = s.key
    bodies = maps.harbors(s.info)
    sea = bodies[0]
    home = closest(sea, s.fr.D)
    enemy = closest(sea, s.fr.A)
    if k in ('n01', 'n06'):
        s.ticks = 5000
        for j, ty in enumerate(['GAPILE', 'GAREFN', 'GAWEAP', 'GAAIRC', 'GAPOWR']):
            s.unit('base', ty, 5 * j, offset=-6)
        if k == 'n01':
            a = s.scripts('sea', 'lake')
            if a:
                loc = home if a == 'sea' else closest(bodies[1], s.fr.D)
                s.unit('yard', 'GAYARD', loc)
                s.unit('fleet', 'DEST', loc, 3)
                s.order('fleet', 'attack dock')
            s.unit('dock', 'NAYARD', enemy, side=2)
            s.check('birth_water', seed=home, placed='yard' if a else None)
            s.score = [('kill', 'dock', 1)]
        else:
            a = s.scripts('navy', 'land')
            s.unit('yard', 'GAYARD', (88, 99))
            s.unit('dock', 'NAYARD', (105, 101), side=2)
            if a:
                # Include a first wave even when the production queue stalls.
                if a == 'navy':
                    s.unit('wave', 'DEST', (96, 99), 3)
                    s.order('wave', 'attack dock')
                else:
                    s.unit('wave', 'MTNK', 10, 4)
                    s.order('wave', 'attack dock')
            if a:
                for t in range(10, 4500, 900):
                    s.order('-', 'build ' + ('DEST' if a == 'navy' else 'MTNK'), t)
            s.check('spend_share', min=30)
            s.check('no_fam', fam='main')
            s.score.append(('alive', 'DEST:5', 2))
        return
    s.block('naval')
    shore = closest(s.info.comp, enemy)
    front = closest([c for c in sea if math.dist(c, enemy) >= 14], enemy)
    if k == 'n03':
        a = s.scripts('force', 'idle')
        s.unit('fleet', 'DLPH', front, 4)
        s.unit('inf', 'E2', shore, 8, 2)
        if a == 'force':
            s.order('fleet', 'forceattack ' + point(s.info.snap(*shore, shore, water=True)))
        s.check('event_count', event='death', tag='inf', min=1)
    elif k == 'n04':
        a = s.scripts('massed', 'split')
        for j in range(3):
            s.unit(f'ec{j}', 'NALASR', s.info.snap_any(shore[0] + 4 * j, shore[1]), side=2)
            s.unit(f'group{j}', 'DEST', front, 3 if j < 2 else 2)
            if a:
                s.order(f'group{j}', 'attack ec' + str(j if a == 'split' else 0))
        s.check('concentrate', tag=['group0', 'group1', 'group2'], near='ec0', r=10, min_share=70)
    else:
        s.unit('fleet', 'DEST', home if k == 'n05' else front, 12 if k == 'n05' else 6)
        s.unit('dock', 'NAYARD', enemy, side=2)
        s.unit('squid', 'SQD', enemy, side=2)
        s.unit('escort', 'SUB', enemy, 3, 2)
        if k == 'n02':
            a = s.scripts('yard_first', 'fleet_first')
            if a:
                s.order('fleet', 'attack ' + ('dock' if a == 'yard_first' else 'escort'))
            s.check('first_hit', tags=['dock', 'squid', 'escort'], want=['dock', 'squid'])
        else:
            s.check('idle_share', tag='fleet', after=600, r=10, max_share=60)


register(transport, lane('t', 8) + ['x24'])
register(naval, lane('n', 6))


def variation(s):
    k = s.key
    s.unit('left', 'MTNK', 10, 5, offset=-7)
    s.unit('right', 'MTNK', 10, 5, offset=7)
    s.unit('enemy', 'HTNK', 34, 6, 2)
    if k == 'v01':
        for j in (1, 3, 5):
            s.arms[f'prof{j}'] = dict(bot=dict(explore_profile=j))
        want = int(s.arm[-1]) if s.arm.startswith('prof') else None
        for seat in (1, 2):
            s.check('profile_seat', seat=seat, want=want, name=f'profile{seat}')
    elif k == 'v02':
        s.ticks = 300
        s.check('zt_log_count', pat='^SC types ', min=1, max=4)
    elif k == 'v03':
        s.check('profile')
        s.check('no_fam', fam=['naval', 'amphib', 'prod_nav'])
    elif k in ('v04', 'v08'):
        s.check('ops_entropy', min_kinds=2)
        if k == 'v04':
            s.arms.update(tau200=dict(bot=dict(explore_tau_pct=200)), eps400=dict(bot=dict(explore_eps=400)))
            s.check('zt_log_count', pat=r'^SC1 xp .*\bex=1\b', min=1)
    elif k == 'v05':
        for mode in ('main', 'defend'):
            s.arms['force_' + mode] = dict(bot=dict(scn_force=mode))
        s.order('enemy', 'attack byard', 800, 2)
        s.check('mode_flips', max=4)
    elif k == 'v06':
        a = s.scripts('sync', 'stagger')
        if a:
            s.order('left', 'attack enemy')
            s.order('right', 'attack enemy', 550 if a == 'stagger' else 5)
        s.check(
            'event_delay',
            a=['near', 'left', s.at(34), 10],
            b=['near', 'right', s.at(34), 10],
            min=-300,
            max=300,
        )
    elif k == 'v07':
        a = s.scripts('air', 'land')
        s.unit('port', 'GAYARD', closest(maps.harbors(s.info)[0], s.fr.D))
        s.unit('airport', 'GAAIRC', 5)
        s.unit('jets', 'ORCA', 6, 4)
        if a:
            s.order('jets' if a == 'air' else 'left', 'attack eyard')
        s.check('fam_used', fam=['air', 'naval', 'amphib'])
        s.check('no_fam', fam='main')
        s.score.append(('kill', 'eyard', 2))
    else:
        s.check('zt_log_count', pat=r'^SC1 oo .*\bfam=scout\b')


def march(s):
    k = s.key
    if k in ('m08', 'm09'):
        (x, y), box = maps.BRIDGES[s.info.m['name']]
        s.add(f'tagat hut CABHUT {x} {y}')
        s.unit('eng', 'ENGINEER', (x - 2, y), side=2)
        s.order('eng', 'capture hut', side=2)
        s.unit('army', 'MTNK', (x - 8, y), 9)
        s.unit('enemy', 'HTNK', (box[2], y), 5, 2)
        if k == 'm09':
            a = s.scripts('column', 'line')
            if a == 'column':
                s.order('army', 'move ' + point((x - 3, y - 2)))
            if a:
                s.order('army', 'attack enemy', 200)
        cells = [[u, v] for u in range(x, box[2] - 3) for v in range(y - 4, y + 1)]
        s.check('in_box_frames', tag='army', cells=cells, max=500)
        return
    s.unit('front', 'MTNK', 10, 7)
    s.unit('back', 'SREF', 4 if k != 'm03' else -10, 3)
    s.unit('enemy', 'HTNK', 40, 6, 2)
    army = ['front', 'back']
    if k in ('m01', 'm02', 'm05'):
        param, value = {'m01': ('leg_cells', 24), 'm02': ('advance_timeout', 450), 'm05': ('gather_pct', 50)}[k]
        s.arms[param] = dict(scn={param: value})
    if k == 'm02':
        s.unit('wall', 'GAWALL', 16, 10)
        s.check('idle_share', tag=army, after=450, r=9, max_share=50)
    elif k == 'm03':
        s.check('dist', tag='back', to='front', after=400, max=8)
    elif k == 'm04':
        s.unit('guard', 'NALASR', 24, 4, 2)
        a = s.scripts('detour', 'direct')
        if a == 'detour':
            s.order('front', 'move ' + point(s.at(23, 14)))
        if a:
            s.order('front', 'attack enemy', 500 if a == 'detour' else 5)
        s.check('dist', tag='front', to='guard', min=7)
    elif k == 'm06':
        a = s.scripts('layer', 'mix')
        if a:
            s.order('front', 'attack enemy')
            s.order('back', 'attack enemy', 200 if a == 'layer' else 5)
        s.check('layer_order', front='front', back='back', enemy='enemy', r=10, min=3)
    elif k == 'm07':
        a = s.scripts('line', 'column')
        if a:
            s.order('front', 'move ' + point(s.at(23, -5 if a == 'line' else 0)))
            s.order('back', 'move ' + point(s.at(23, 5 if a == 'line' else 0)))
            for tag in army:
                s.order(tag, 'attack enemy', 470)
        s.check('in_range_share', tag=army, enemy='enemy', range=8, min=60)
    elif k == 'x23':
        s.check('loiter', tag=army, targets=['enemy', 'eyard'], r=12, max=300)
    elif k == 'm01':
        s.check('dist', tag='front', to='enemy', max=9)
    else:
        s.order('enemy', 'attack byard', 450, 2)
        s.check('spread_at_contact', tag=army, enemy='enemy', r=10, max=10)


def crew(s):
    k = s.key
    if k in ('k02', 'k03'):
        s.arms['no_repair'] = dict(scn=dict(repair_pct=0))
    if k != 'k03':
        s.block('crew')
    if k == 'k01':
        s.unit('cars', 'FV', 9, 12)
        s.unit('gi', 'E1', 10, 10)
        s.unit('special', 'SNIPE', 11, 7)
        s.check('cargo_types', carrier='cars', types=['E1'])
        s.check('empty_share', carrier='cars', when_over=10, min=50)
    elif k in ('k02', 'k03'):
        s.unit('hurt', 'MTNK', 15, 3, hp=35)
        if k == 'k02':
            s.unit('cars', 'FV', 7, 2)
            s.unit('eng', 'ENGINEER', 8, 2)
            s.unit('enemy', 'HTNK', 25, 2, 2, 8)
        else:
            s.unit('depot', 'GADEPT', 7)
            s.arms['broke'] = {}
            if s.arm == 'broke':
                s.add('credits 1 0')
        s.check('zt_hp_gain', tag='hurt', min=10)
        s.score = [('hp', 'hurt', 1)]
    elif k == 'k04':
        s.unit('car', 'HTK', 12)
        s.load('car', 'E2', 5)
        s.unit('enemy', 'MTNK', 18, 4, 2)
        s.order('enemy', 'attack car', 2, 2)
        s.delay(['exit', 'car.cargo'], ['mission', 'car.cargo', ['Attack', 'Move', 'Hunt']], 5)
    else:
        s.unit('psy', 'YURI', 10)
        s.unit('cars', 'FV', 4, 2)
        # Approach from beyond firing range so the SEAL can be controlled before shooting.
        x, y = s.at(10)
        s.unit('seal', 'GHOST', (x + 7, y), 1, 2)
        s.order('seal', 'move ' + point((x + 2, y)), at=1, side=2)
        s.check('event_count', event='owner', tag='seal', min=1)
        s.check('cargo_types', carrier='cars', types=['GHOST'])


def air(s):
    k = s.key
    s.block('aa')
    s.arms['no_aa'] = {}
    target = 'byard'
    if k == 'y06':
        loc = closest(maps.harbors(s.info)[0], s.fr.D)
        s.unit('dock', 'GAYARD', loc)
        target = 'dock'
        if s.arm != 'no_aa':
            s.unit('aa', 'AEGIS', loc, 2)
    elif k == 'y02':
        s.arms['reverse'] = {}
        if s.arm != 'no_aa':
            s.unit('aa', 'NASAM', -9 if s.arm == 'reverse' else 7, 2)
    else:
        if s.arm != 'no_aa':
            s.unit('aa', 'HTK', 6, 4)
        if k == 'y03':
            s.unit('army', 'MTNK', 14, 7)
            s.arms['force_main'] = dict(bot=dict(scn_force='main'))
            target = 'army'
        if k == 'y04':
            s.arms['danger'] = {}
            if s.arm == 'danger':
                s.unit('enemy', 'HTNK', 21, 6, 2)
    s.unit('raid', 'ZEP' if k in ('y01', 'y04', 'y05') else 'BEAG', s.fr.A, s.rng.randint(3, 5), 2)
    if k == 'y05':
        for t, d, offset in [(5, 48, 12), (400, 30, -12)]:
            s.order('raid', 'move ' + point(s.at(d, offset)), t, 2)
    s.order('raid', 'attack ' + target, 900 if k == 'y05' else 300, 2)
    s.ticks = 3000
    s.check('event_count', tag='raid', event='death', min=1)
    s.check('count_alive', tag=target, min=1)
    if k in ('y04', 'y05'):
        s.check('dist', tag='aa', to='raid', max=10)
    s.score = [('kill', 'raid', 1), ('survive', target, 1)]


register(variation, lane('v', 9))
register(march, lane('m', 9) + ['x23'])
register(crew, lane('k', 4) + ['k04_mc'])
register(air, lane('y', 6))
