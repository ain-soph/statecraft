"""Compare the actual log vocabulary and i8 packer against the training reader."""
import json
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "eval"))
import botlog
import features


def test_schema_v2(tmp_path):
    src = ROOT / "fasttrack" / "src"
    main = tmp_path / "compare.rs"
    main.write_text(f'''
#![allow(dead_code)]
#[path = "{src / 'feat_logic.rs'}"] mod feat;
#[path = "{src / 'botlog.rs'}"] mod botlog;
use feat::*;
fn main() {{
    println!("{{:?}}", botlog::Fam::VOCAB.words);
    println!("{{:?}}", botlog::Act::VOCAB.words);
    let ctx = core::array::from_fn(|i| (i as i64 - 13) * 97);
    for fam in 0..48 {{
        let row = Vals {{
            fam, act: fam % 31, n: 12, val: 23456, bud: 70000, pri: -120,
            eta: (fam % 2 == 0).then_some(345), def: 1601, en: 9999,
            rule: -250, ps: 333, lo: 4567,
        }};
        let mut out = [0; CAND_LEN];
        pack(&row, &ctx, &mut out);
        println!("{{:?}}", out);
    }}
}}
''')
    exe = tmp_path / "compare"
    subprocess.run(["rustc", "--edition=2024", main, "-o", exe], check=True)
    fams, acts, *rows = map(json.loads, subprocess.check_output([exe], text=True).splitlines())
    assert fams == botlog.SCHEMA.vocabs["fam"]
    assert acts == botlog.SCHEMA.vocabs["act"]
    assert len(rows) == 48
    for fam, expected in enumerate(rows):
        v = dict(fam=fam, act=fam % 31, n=12, val=23456, bud=70000, pri=-120,
                 eta=None if fam % 2 else 345, en=9999, rule=-250, ps=333, lo=4567)
        v["def"] = 1601
        assert features.pack(v, [(i - 13) * 97 for i in range(32)]) == expected


def test_policy_log_weight_uses_lp_beyond_displayed_prefix():
    from pipeline.propensity import log_weight

    x = dict(k=9, n=9, p=[10000] * 8, lp=-1609, ex=True, fam="prod_veh")
    cs = [dict(k=i, fam=x["fam"], cx={"act": "tank", "n": 1, "val": 500, "bud": 500,
                                       "pri": 1, "eta": None, "def": 10, "en": 20},
               sel=i == 9, rej=None if i == 9 else "low", net=2, ps=500, lo=0) for i in range(1, 10)]
    d = dict(xp=x, kind="prod", cands=cs, cand=9, pick=1, file="game", seat=1, th=3,
             ctx={g: [0] * 8 for g in features.CTX_GROUPS})
    sample, = features.policy_samples([d])
    assert log_weight(sample, 2, 4) == 0.5
    assert log_weight(sample, 2, 4, -1.609) == 0.5
    x.update(k=1, lp=-1)
    assert botlog.propensity_errors(x) == ["lp differs from p"]
