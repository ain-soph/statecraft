#!/usr/bin/env python3
"""M2 tactical scenarios: generate the .scn variants (and A/B arms) of one batch.

    python3 gen_scn.py --batch S1 [--families breach,sniper|all] [--variants 10] [--arms all|base,greedy,...]
                       [--bot WASM] [--first 1]

Per family f and variant v (seed = v, rng seeded by "f:v"): a map from the pool, start positions, forces and opponent
are drawn; every arm of the variant rebuilds the same scene from the same seed and differs only in its toggle:
  - bot keys  -> a copy of the map with `[StateCraftBot]` (model_mode, explore_*, scn_force, scn_block; fam words are
                 turned into Fam indices) and `[StateCraftScn]` (any params.rs name) sections appended;
  - scene     -> the family function sees `arm` (e.g. `no_snipers` leaves the IFVs empty);
  - bot file  -> `{'wasm': path}`.
Writes <batch>/<family>/v<NNN>/<arm>.scn + .json (spec, tags, keys) and <batch>/jobs.tsv.
Nothing runs here.
"""
import argparse, hashlib, json, os, random, shutil, sys
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import scnlib as L
import families as F

SCHEMA = os.path.join(os.path.dirname(__file__), '../docs/log-format.schema.tsv')


def fam_index():
    for line in open(SCHEMA):
        p = line.rstrip('\n').split('\t')
        if p[:2] == ['vocab', 'fam']:
            return {w: i for i, w in enumerate(p[2].split())}
    raise SystemExit('no fam vocab in ' + SCHEMA)


FAM = fam_index()


def map_with_keys(root, m, bot_keys, scn_keys):
    """The map file of an arm: the pool map, or a cached copy with the arm's ini sections appended."""
    if not bot_keys and not scn_keys:
        return m['map']
    lines = ['', '; --- M2 scenario A/B arm ---']
    if bot_keys:
        lines.append('[StateCraftBot]')
        for k, v in sorted(bot_keys.items()):
            if k in ('scn_force', 'scn_block') and not isinstance(v, int):
                v = FAM[v]
            lines.append(f'{k}={v}')
    if scn_keys:
        lines.append('[StateCraftScn]')
        lines += [f'{k}={v}' for k, v in sorted(scn_keys.items())]
    tail = ('\r\n'.join(lines) + '\r\n').encode('ascii')
    h = hashlib.sha256(tail).hexdigest()[:10]
    out = f"{root}/maps/{m['stem']}__{h}.map"
    if not os.path.exists(out):
        os.makedirs(os.path.dirname(out), exist_ok=True)
        body = open(m['map'], 'rb').read()
        if not body.endswith(b'\r\n'):
            body += b'\r\n'
        open(out + '.tmp', 'wb').write(body + tail)
        os.replace(out + '.tmp', out)
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--batch', required=True)
    ap.add_argument('--families', default='all')
    ap.add_argument('--variants', type=int, default=10)
    ap.add_argument('--first', type=int, default=1, help='first variant seed')
    ap.add_argument('--arms', default='base', help="'all' or a comma list (each family keeps the ones it has)")
    ap.add_argument('--bot', default=None)
    ap.add_argument('--root', default=os.path.join(L.R, 'batches'))
    a = ap.parse_args()
    bot = a.bot or L.SCN_BOT
    fams = list(F.FAMILIES) if a.families == 'all' else a.families.split(',')
    if a.families == 'ztnbv':
        fams = list(F.FAMILIES_ZT)
    root = f'{a.root}/{a.batch}'
    if os.path.exists(f'{root}/jobs.tsv'):
        sys.exit(f'{root}/jobs.tsv exists: pick a new batch name')
    os.makedirs(f'{root}/bots', exist_ok=True)
    frozen = f'{root}/bots/{os.path.basename(bot)}'
    shutil.copyfile(bot, frozen)
    infos = {}
    jobs = []
    for fam in fams:
        build = F.FAMILIES[fam]
        for v in range(a.first, a.first + a.variants):
            pick = random.Random(f'{fam}:{v}:map')
            # A family may name the maps it needs (`build.maps`: water, no water, no ore); default the whole pool.
            m = pick.choice(getattr(build, 'pool', None) or [x for x in L.POOL if x['name'] in getattr(build, 'maps', ())] or L.POOL)
            info = infos.get(m['stem']) or infos.setdefault(m['stem'], L.MapInfo(m))
            _, spec0 = build(random.Random(f'{fam}:{v}'), info, 'base', frozen)
            arms = dict(F.COMMON_ARMS, **spec0['arms'])
            want = list(arms) if a.arms == 'all' else [x for x in a.arms.split(',') if x in arms]
            for arm in want:
                scene, spec = build(random.Random(f'{fam}:{v}'), info, arm, frozen)
                tog = arms[arm]
                wasm = tog.get('wasm', frozen)
                text = scene.text(spec['ticks'])
                if wasm != frozen:
                    text = text.replace(f' bot {frozen} ', f' bot {wasm} ')
                mp = map_with_keys(root, m, tog.get('bot', {}), tog.get('scn', {}))
                text = text.replace(f"map {m['map']}\n", f'map {mp}\n', 1)
                d = f'{root}/{fam}/v{v:03d}'
                os.makedirs(d, exist_ok=True)
                with open(f'{d}/{arm}.scn', 'w') as f:
                    f.write(text)
                meta = dict(family=fam, variant=v, arm=arm, map=m['name'], map_file=mp, bot=wasm, toggle=tog,
                            tags=scene.tags, **{k: v_ for k, v_ in spec.items() if k != 'arms'})
                with open(f'{d}/{arm}.json', 'w') as f:
                    json.dump(meta, f, indent=1, ensure_ascii=False)
                jobs.append((f'{d}/{arm}.scn', f'{d}/{arm}.out'))
    with open(f'{root}/jobs.tsv', 'w') as f:
        for scn, out in jobs:
            f.write(f'{scn}\t{out}\n')
    with open(f'{root}/bots/SHA256SUMS', 'w') as f:
        f.write(f"{hashlib.sha256(open(frozen, 'rb').read()).hexdigest()}  {os.path.basename(frozen)}\n")
    print(f'{a.batch}: {len(jobs)} runs, families {fams}, bot {bot}')


if __name__ == '__main__':
    main()
