"""pipeline: config, data splits, sampler, checkpoints, the training loop (STOP -> checkpoint -> exact resume)."""
import os

import numpy as np
import pytest
import torch

from pipeline import ckpt, data, loop
from pipeline.config import TrainConfig, parse_override

HERE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def small_cfg(**k):
    d = dict(n_rows=2048, in_dim=16, hidden=[32], out_dim=4, steps=40, batch=64, fake_quant_from=10,
             freeze_observers_at=25, eval_every=20, eval_batches=2, device="cpu", threads=1)
    d.update(k)
    return TrainConfig.from_dict(d)


def test_config_load_and_overrides():
    cfg = TrainConfig.load(os.path.join(HERE, "configs", "smoke.toml"), dict([parse_override("steps=5"),
                                                                              parse_override("hidden=[8, 8]")]))
    assert cfg.steps == 5 and cfg.hidden == [8, 8] and cfg.split == (0.8, 0.1, 0.1)
    assert parse_override("ckpt_dir=C:/x") == ("ckpt_dir", "C:/x")
    with pytest.raises(ValueError):
        TrainConfig.from_dict({"stpes": 3})
    with pytest.raises(ValueError):
        parse_override("steps")


def test_split_by_group_keeps_groups_together_and_is_stable():
    groups = np.array([f"map{i % 37}/seed{i % 5}" for i in range(5000)])
    parts = data.split_by_group(groups, (0.6, 0.2, 0.2))
    assert sum(len(p) for p in parts) == len(groups)
    sets = [set(groups[p]) for p in parts]
    assert not (sets[0] & sets[1]) and not (sets[0] & sets[2]) and not (sets[1] & sets[2])
    again = data.split_by_group(groups[::-1].copy(), (0.6, 0.2, 0.2))
    assert [set(groups[::-1][p]) for p in again] == sets                 # depends on the key, not the row order
    with pytest.raises(ValueError):
        data.split_by_group(groups, (0.5, 0.2))


def test_random_teacher_and_sampler_are_deterministic():
    a = data.random_teacher(100, 8, 3, seed=9)
    b = data.random_teacher(100, 8, 3, seed=9)
    assert torch.equal(a.x, b.x) and torch.equal(a.y, b.y)
    s = data.BatchSampler(100, 16, seed=1)
    assert torch.equal(s.indices(7, 1), data.BatchSampler(100, 16, seed=1).indices(7, 1))
    assert not torch.equal(s.indices(7, 0), s.indices(8, 0))


def test_npy_source(tmp_path):
    np.save(tmp_path / "x.npy", np.random.default_rng(0).standard_normal((10, 4)).astype(np.float32))
    np.save(tmp_path / "y.npy", np.arange(10) % 3)
    ds = data.load(f"npy:{tmp_path}", small_cfg())
    assert len(ds) == 10 and ds.y.dtype == torch.int64 and len(set(ds.groups)) == 10
    with pytest.raises(NotImplementedError):
        data.load("botlog:x", small_cfg())


def test_local_checkpoints_roll(tmp_path):
    for s in range(5):
        ckpt.save_ckpt(str(tmp_path), s, {"step": s}, keep=2)
    assert sorted(os.listdir(tmp_path)) == ["ckpt-000000003.pt", "ckpt-000000004.pt"]
    assert ckpt.load_latest(str(tmp_path))["step"] == 4
    assert ckpt.load_latest(str(tmp_path / "none")) is None


def test_training_runs_and_exports():
    res = loop.run(small_cfg(), log=lambda d: None)
    assert res["status"] == "done" and res["step"] == 40
    assert res["export"]["export"] == "ok"
    # per layer (teacher-forced) only the u16 multiplier's rounding can differ; end to end those flips propagate
    assert res["export"]["layer_max_lsb"] <= 1 and res["export"]["layer_equal_frac"] >= 0.9


@pytest.mark.parametrize("accum", [1, 2])
def test_stop_then_resume_is_exact(tmp_path, accum):
    ref_dir, dir_ = str(tmp_path / "ref"), str(tmp_path / "run")
    cfg_ref = small_cfg(ckpt_dir=ref_dir, ckpt_every=0, micro_batches=accum, export_check=False)
    assert loop.run(cfg_ref, log=lambda d: None)["status"] == "done"

    def stop_at_17(step):
        if step == 17:
            raise KeyboardInterrupt                                    # what a STOP file delivers on the Surface

    cfg = small_cfg(ckpt_dir=dir_, ckpt_every=0, micro_batches=accum, export_check=False)
    r1 = loop.run(cfg, on_step=stop_at_17, log=lambda d: None)
    assert r1 == {"status": "stopped", "step": 17}
    assert ckpt.load_latest(dir_)["step"] == 17                        # unsaved progress written at the stop
    logs = []
    r2 = loop.run(cfg, log=logs.append)
    assert r2["status"] == "done" and {"resumed": 17} in logs
    a, b = ckpt.load_latest(ref_dir), ckpt.load_latest(dir_)
    assert a["step"] == b["step"] == 40
    for k in a["model"]:
        assert torch.equal(a["model"][k], b["model"][k]), k


def test_main_exit_codes(tmp_path):
    cfgp = os.path.join(HERE, "configs", "smoke.toml")
    assert loop.main(["--config", cfgp, "--set", "steps=3", "--set", "export_check=false", "--set", "eval_every=0",
                      "--set", "device='cpu'"]) == 0
