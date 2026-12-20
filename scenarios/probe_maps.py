#!/usr/bin/env python3
"""Probe the scenario map pool once: start cells per position and the land map, cached under maps/<stem>/.

    python3 probe_maps.py            # every map of POOL in scnlib.py that has no cache yet
Runs one 1-frame scenario per pair of start positions through the SCN_SH launcher using SCN_BIN.
"""
import os, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import scnlib

def probe(m):
    d = scnlib.map_dir(m)
    if os.path.exists(f'{d}/starts.tsv'):
        return m['name'], 'cached'
    os.makedirs(d, exist_ok=True)
    if m.get('retail') and not os.path.exists(m['map']):
        raise FileNotFoundError(m["map"])
    starts = {}
    pairs = [(0, 1)] if m['starts'] == 2 else [(0, 1), (2, 3)]
    for a, b in pairs:
        scn = f'{d}/probe-{a}{b}.scn'
        with open(scn, 'w') as f:
            f.write(f"map {m['map']}\nseed 1\nseat 1 dummy Russia pos={a}\nseat 2 dummy Americans pos={b}\n"
                    "clear 1\nclear 2\nspawn 1 NACNST @1 0 0\nspawn 2 GACNST @2 0 0\n"
                    + ("landmap 0 0 255 255\n" if a == 0 else '') + "ticks 1\nsample 1\n")
        out = f'{d}/out-{a}{b}'
        r = subprocess.run([scnlib.SCN_SH, scn, out], env=scnlib.scn_env(), capture_output=True, text=True)
        if r.returncode:
            return m['name'], 'FAILED ' + r.stderr[-300:]
        for line in open(f'{out}/run.txt'):
            p = line.rstrip('\n').split('\t')
            if p[0] in ('seat1', 'seat2') and p[-1].startswith('start='):
                pos = a if p[0] == 'seat1' else b
                x, y = p[-1][6:].split(',')
                starts[pos] = (int(x), int(y))
        if a == 0:
            os.replace(f'{out}/landmap.txt', f'{d}/landmap.txt')
    with open(f'{d}/starts.tsv', 'w') as f:
        f.write('pos\tx\ty\n')
        for pos in sorted(starts):
            f.write(f'{pos}\t{starts[pos][0]}\t{starts[pos][1]}\n')
    return m['name'], f'{len(starts)} starts'

if __name__ == '__main__':
    with ThreadPoolExecutor(8) as ex:
        for name, res in ex.map(probe, scnlib.POOL + scnlib.NAVAL_POOL):
            print(f'{name}\t{res}')
