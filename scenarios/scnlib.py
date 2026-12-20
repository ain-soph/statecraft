"""Shared helpers of the M2 tactical scenario curriculum: map pool, start cells and land
cache, placement geometry, unit rosters, scenario text writer."""
import csv, math, os, random
from collections import deque

R = os.path.abspath(os.getenv('OUT_DIR', 'out'))
MAPS = os.getenv('MAPS_DIR', f'{R}/maps')
SCN_SH = os.getenv('SCN_SH', 'scn.sh')
SCN_BIN = os.getenv('SCN_BIN', 'scn-test')
LADDER = os.getenv('LADDER_DIR', f'{R}/ladder')
HOLDOUT = os.getenv('HOLDOUT_TSV', f'{R}/holdout.tsv')
SCN_BOT = os.getenv('BOT_WASM', 'out/sc-fast-log.wasm')


def scn_env():
    e = dict(os.environ)
    e['SCN_BIN'] = SCN_BIN
    e.setdefault('VERA20K_SIM_REMOTE', '0')
    e.setdefault('VERA20K_SIM_PRIO', '3')
    return e


# ------------------------------------------------------------------------------------------------ map pool
# Land maps for the scenario curriculum: the retail XMP08T2 (all F4 lane scenes) and 2/4-start development maps of
# the external ladder pool. Holdout maps listed in HOLDOUT_TSV are excluded.
LADDER_DEV = ['Arabian Oasis', 'Bull Run LE', 'Dry Heat LE', 'Hail Mary LE', 'Montana DMZ LE', 'Proving Grounds LE',
              'Split Level', 'Tubac', 'Jungle of Vietnam LE', 'Coldest Peak']


def _pool():
    # XMP08T2 is supplied separately so A/B arms can append ini sections to a copy.
    pool = [{'name': 'XMP08T2', 'map': f'{MAPS}/XMP08T2/XMP08T2.map', 'starts': 2, 'stem': 'XMP08T2',
             'retail': 'XMP08T2.MAP'}]
    hold = {}
    if os.path.exists(HOLDOUT):
        hold = {r['name']: r['pool'] for r in csv.DictReader(
            (l for l in open(HOLDOUT) if not l.startswith('#')), delimiter='\t')}
    tsv = f'{LADDER}/maps.tsv'
    if os.path.exists(tsv):
        for r in csv.DictReader(open(tsv), delimiter='\t'):
            if r['name'] in LADDER_DEV + NAVAL_DEV:
                assert hold.get(r['name']) == 'dev', f"{r['name']} is not a development map"
                pool.append({'name': r['name'], 'map': os.path.join(LADDER, r['file']), 'starts': int(r['starts']),
                             'stem': os.path.basename(r['file'])[:-4]})
    return pool


# Keep seeded ground scenarios stable. Naval scenarios select this pool explicitly.
NAVAL_DEV = ['Tsunami (No Yuri)']
_ALL = _pool()
POOL = [m for m in _ALL if m['name'] not in NAVAL_DEV]
NAVAL_POOL = [m for m in _ALL if m['name'] in NAVAL_DEV]


def map_dir(m):
    return f"{MAPS}/{m['stem']}"


PASSABLE = set('.=$B%I+T,D')    # land types a ground unit can stand on (landmap legend)


class MapInfo:
    """Start cells and land of one probed map; ground components by 4-neighbour flood fill over passable cells."""

    def __init__(self, m):
        self.m = m
        d = map_dir(m)
        self.starts = {int(r['pos']): (int(r['x']), int(r['y']))
                       for r in csv.DictReader(open(f'{d}/starts.tsv'), delimiter='\t')}
        self.land = {}
        for line in open(f'{d}/landmap.txt'):
            if line[:1] == '#' or line.startswith('box') or line.startswith('     '):
                continue
            y = int(line[:4])
            for x, ch in enumerate(line[5:].rstrip('\n')):
                if ch != ' ':
                    self.land[(x, y)] = ch
        self.comp = {}
        cid = 0
        for c, ch in self.land.items():
            if ch in PASSABLE and c not in self.comp:
                q = deque([c]); self.comp[c] = cid
                while q:
                    x, y = q.popleft()
                    for n in ((x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)):
                        if n not in self.comp and self.land.get(n, ' ') in PASSABLE:
                            self.comp[n] = cid; q.append(n)
                cid += 1

    def snap(self, x, y, near, water=False):
        """Nearest cell to (x, y) that is ground-connected to `near` (or water if water=True)."""
        x, y = int(round(x)), int(round(y))
        want = None if water else self.comp.get(self.snap_any(*near))
        for r in range(0, 30):
            best = None
            for dx in range(-r, r + 1):
                for dy in (-r, r) if abs(dx) != r else range(-r, r + 1):
                    c = (x + dx, y + dy)
                    ok = self.land.get(c) == 'W' if water else self.comp.get(c) == want
                    if ok and (best is None or dx * dx + dy * dy < best[0]):
                        best = (dx * dx + dy * dy, c)
            if best:
                return best[1]
        return (x, y)

    def snap_any(self, x, y):
        for r in range(0, 10):
            for dx in range(-r, r + 1):
                for dy in range(-r, r + 1):
                    if (x + dx, y + dy) in self.comp:
                        return (x + dx, y + dy)
        return (x, y)


class Frame:
    """Placement frame of a scene: home D (defender start), the other start A; `at(d, s)` = the cell d cells from D
    toward A and s cells to its side (snapped to ground connected to D)."""

    def __init__(self, info, pos_d, pos_a):
        self.info = info
        self.D, self.A = info.starts[pos_d], info.starts[pos_a]
        dx, dy = self.A[0] - self.D[0], self.A[1] - self.D[1]
        self.dist = math.hypot(dx, dy) or 1.0
        self.u = (dx / self.dist, dy / self.dist)
        self.n = (-self.u[1], self.u[0])

    def raw(self, d, s=0.0):
        return (self.D[0] + self.u[0] * d + self.n[0] * s, self.D[1] + self.u[1] * d + self.n[1] * s)

    def at(self, d, s=0.0):
        x, y = self.raw(d, s)
        return self.info.snap(x, y, self.D)

    def side_dir(self, ang_deg, d):
        """A point d cells from D at ang degrees off the D->A axis (0 = toward A)."""
        a = math.radians(ang_deg)
        ux = self.u[0] * math.cos(a) - self.u[1] * math.sin(a)
        uy = self.u[0] * math.sin(a) + self.u[1] * math.cos(a)
        return self.info.snap(self.D[0] + ux * d, self.D[1] + uy * d, self.D)


def load_info(m):
    return MapInfo(m)


# ------------------------------------------------------------------------------------------------ rosters
COUNTRIES = {'allied': ['Americans', 'British', 'French', 'Germans', 'Alliance'],
             'soviet': ['Russians', 'Confederation', 'Africans', 'Arabs'],
             'yuri': ['YuriCountry']}
BASE = {'allied': dict(yard='GACNST', power='GAPOWR', ref='GAREFN', bar='GAPILE', fac='GAWEAP', air='GAAIRC',
                       radar='GAAIRC', lab='GATECH'),
        'soviet': dict(yard='NACNST', power='NAPOWR', ref='NAREFN', bar='NAHAND', fac='NAWEAP', air='NARADR',
                       radar='NARADR', lab='NATECH'),
        'yuri': dict(yard='YACNST', power='YAPOWR', ref='YAREFN', bar='YABRCK', fac='YAWEAP', air='NAPSIS',
                     radar='NAPSIS', lab='YATECH')}
TANKS = {'allied': ['MTNK', 'MTNK', 'SREF', 'TNKD'], 'soviet': ['HTNK', 'HTNK', 'APOC'], 'yuri': ['LTNK', 'YTNK']}
MBT = {'allied': 'MTNK', 'soviet': 'HTNK', 'yuri': 'LTNK'}
MOBILE_AA = {'allied': ['FV', 'FV', 'JUMPJET'], 'soviet': ['HTK'], 'yuri': ['YTNK']}
INF = {'allied': ['E1', 'E1', 'GGI'], 'soviet': ['E2', 'E2', 'FLAKT', 'SHK'], 'yuri': ['INIT', 'INIT', 'BRUTE']}
DEF_GROUND = {'allied': ['GAPILL', 'ATESLA'], 'soviet': ['NALASR', 'TESLA'], 'yuri': ['YAGGUN']}
DEF_AA = {'allied': 'NASAM', 'soviet': 'NAFLAK', 'yuri': 'YAGGUN'}
JETS = ['ORCA', 'ORCA', 'BEAG']
SIDE_OF = {c: s for s, cs in COUNTRIES.items() for c in cs}


def other_side(side, rng, yuri=True):
    opts = [s for s in ('allied', 'soviet', 'yuri') if s != side and (yuri or s != 'yuri')]
    return rng.choice(opts)


# ------------------------------------------------------------------------------------------------ writer
class Scene:
    """Collects scenario lines; cells are absolute (generator-side geometry), with tags for tracking/scoring."""

    def __init__(self, title):
        self.lines = [f'# {title}']
        self.tags = {}       # tag -> {'seat', 'type', 'n', 'role'}
        self.track = []

    def add(self, line):
        self.lines.append(line)

    def seat(self, number, player, country, pos, team=None):
        """Player is dummy, a native difficulty, or bot followed by its file."""
        if team is not None and not 0 <= team <= 15:
            raise ValueError('team must be in 0..15')
        alliance = '' if team is None else f' team={team}'
        self.add(f'seat {number} {player} {country}{alliance} pos={pos}')

    def spawn(self, seat, ty, cell, n=1, tag=None, role=None, hp=None, facing=None):
        opt = ''
        if n > 1:
            opt += f' n={n}'
        if hp is not None:
            opt += f' hp={hp}%'
        if facing is not None:
            opt += f' facing={facing}'
        if tag:
            opt += f' tag={tag}'
            t = self.tags.setdefault(tag, {'seat': seat, 'types': {}, 'n': 0, 'role': role})
            t['types'][ty] = t['types'].get(ty, 0) + n
            t['n'] += n
            if tag not in self.track:
                self.track.append(tag)
        place = ' '.join(map(str, cell))  # x y or @tag dx dy
        self.add(f'spawn {seat} {ty} {place}{opt}')

    def text(self, ticks, sample=60):
        out = self.lines + [f'ticks {ticks}', f'sample {sample}']
        if self.track:
            out.append('track ' + ' '.join(self.track))
        return '\n'.join(out) + '\n'
