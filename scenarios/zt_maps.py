"""Map pools of the ZTNBV lane families (families_zt.py): water / island maps (T, N lanes) and bridge maps (B lane).
Retail maps are supplied separately (starts.tsv, landmap.txt under maps/<stem>/);
huts.tsv (bridge repair huts, CABHUT) is probed by `python3 zt_maps.py`.
Holdout maps are never used."""
import csv, os, subprocess, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import scnlib as L

def _retail(stem, starts):
    return {'name': stem, 'map': f'{L.MAPS}/{stem}/{stem}.map', 'starts': starts, 'stem': stem, 'retail': f'{stem}.MAP'}

def _ladder(name):
    with open(L.HOLDOUT) as f:
        if not any(r['name'] == name and r['pool'] == 'dev' for r in
                   csv.DictReader((line for line in f if not line.startswith('#')), delimiter='\t')):
            raise KeyError(name)
    with open(f'{L.LADDER}/maps.tsv') as f:
        rows = list(csv.DictReader(f, delimiter='\t'))
    for r in rows:
        if r['name'] == name:
            return {'name': name, 'map': os.path.join(L.LADDER, r['file']), 'starts': int(r['starts']),
                    'stem': os.path.basename(r['file'])[:-4]}
    raise KeyError(name)

# Candidate maps; `water`/`bridge` pools below keep the ones the probe found usable.
CANDIDATES = [_retail('XTSUNAMI', 4), _retail('XMP04T8', 8), _retail('XMP07T4', 4), _retail('XMP02T2', 2),
              _retail('XMP17T6', 6), _retail('XMP20T6', 6), _retail('XMP27T8', 8), _retail('XMP23T4', 4),
              _retail('XMP19T4', 4), _retail('XMP25T6', 6), _retail('XMP01T4', 4), _retail('XMP05T4', 4)]
for n in ('River Divide', 'Sen River', 'Tsunami (No Yuri)'):
    try:
        CANDIDATES.append(_ladder(n))
    except (KeyError, FileNotFoundError):
        pass


def huts(m):
    p = f'{L.map_dir(m)}/huts.tsv'
    if not os.path.exists(p):
        return []
    return [(int(r['x']), int(r['y'])) for r in csv.DictReader(open(p), delimiter='\t')]


def probe_huts(m):
    d = L.map_dir(m)
    scn = f'{d}/probe-huts.scn'
    with open(scn, 'w') as f:
        f.write(f"map {m['map']}\nseed 1\nseat 1 dummy Russia pos=0\nseat 2 dummy Americans pos=1\n"
                "clear 1\nclear 2\nspawn 1 NACNST @1 0 0\nspawn 2 GACNST @2 0 0\ntrack type CABHUT\nticks 1\nsample 1\n")
    out = f'{d}/out-huts'
    r = subprocess.run([L.SCN_SH, scn, out], env=L.scn_env(), capture_output=True, text=True)
    if r.returncode:
        return 'FAILED'
    seen = set()
    with open(f'{d}/huts.tsv', 'w') as f:
        f.write('x\ty\n')
        for row in csv.DictReader(open(f'{out}/track.tsv'), delimiter='\t'):
            if row['type'] == 'CABHUT' and (row['x'], row['y']) not in seen:
                seen.add((row['x'], row['y']))
                f.write(f"{row['x']}\t{row['y']}\n")
    return f'{len(seen)} huts'


if __name__ == '__main__':
    import probe_maps
    for m in CANDIDATES:
        res = probe_maps.probe(m)[1]
        if 'FAILED' not in res:
            res += ' / ' + probe_huts(m)
        print(m['name'], res, flush=True)


def pool(*names):
    by_name = {m['name']: m for m in CANDIDATES}
    return [by_name[n] for n in names]


ISLAND = pool('XTSUNAMI')
COAST = pool('XMP01T4', 'XMP02T2', 'XMP27T8')
# Hut and inclusive deck rectangle verified by repair followed by demolition.
BRIDGES = {'XMP02T2': ((99, 96), (94, 90, 124, 101)),
           'XMP04T8': ((160, 194), (155, 188, 185, 199))}


def water_body(land, seed):
    seen = set()
    todo = [seed]
    while todo:
        x, y = c = todo.pop()
        if c not in seen and land.get(c) == 'W':
            seen.add(c)
            todo.extend(((x-1, y), (x+1, y), (x, y-1), (x, y+1)))
    return seen


def harbors(info):
    water = {c for c, t in info.land.items() if t == 'W'}
    bodies = []
    while water:
        body = water_body(info.land, next(iter(water)))
        water -= body
        sites = sorted((x, y) for x, y in body if all(
            (x+i, y+j) in body for i in range(4) for j in range(4)))
        if sites:
            bodies.append((len(body), sites))
    return [sites for _, sites in sorted(bodies, reverse=True)]
