"""QAT training loop (P0 skeleton): runs on random data on the Studio CPU or under the Surface job wrapper.

    cd train && .venv/bin/python -m pipeline.loop --config configs/smoke.toml [--set steps=50 --set ckpt_dir='"..."'] [--fresh]
    (Surface: python <repo>\\train\\run_train.py --config ... inside a wrapper job; see README.md)

Phases: float training until `fake_quant_from` (observers already watch the activations), fake-quant QAT after it,
activation scales frozen at `freeze_observers_at`; at the end the export check runs the exporter and compares the
integer reference with the fake-quant float model on the validation rows (DESIGN v1.1 §4.4 export gate (a), the
threshold is TODO(G0)).

sctrain conventions (SURFACE.md §2): everything from setup to the final save sits in one try/except
KeyboardInterrupt; optimizer.step() is a throttle point, gpu_tick() runs per micro-batch under accumulation and per
eval batch; a STOP saves the unsaved progress and exits 75; a restart resumes from the newest checkpoint and, because
batches depend only on (seed, step), continues exactly where the stopped run was.
"""
from __future__ import annotations

import argparse
import json
import sys
import time

import numpy as np
import torch
import torch.nn.functional as F

from . import ckpt as ck
from . import data as dt
from .config import TrainConfig, parse_override


def _device(spec: str) -> torch.device:
    if spec == "auto":
        return torch.device("cuda" if torch.cuda.is_available() else "cpu")
    return torch.device(spec)


def _loss(cfg: TrainConfig, out: torch.Tensor, y: torch.Tensor) -> torch.Tensor:
    return F.cross_entropy(out, y) if cfg.task == "classify" else F.mse_loss(out, y)


def evaluate(cfg: TrainConfig, model, ds: dt.Dataset) -> dict:
    model.eval()
    tot, correct, n = 0.0, 0, 0
    with torch.no_grad():
        for i in range(0, len(ds), cfg.batch):
            if i // cfg.batch >= cfg.eval_batches:
                break
            x, y = ds.x[i:i + cfg.batch], ds.y[i:i + cfg.batch]
            out = model(x)
            tot += float(_loss(cfg, out, y)) * len(x)
            if cfg.task == "classify":
                correct += int((out.argmax(dim=1) == y).sum())
            n += len(x)
            ck.gpu_tick()
    model.train()
    r = {"loss": tot / max(n, 1), "rows": n}
    if cfg.task == "classify":
        r["acc"] = correct / max(n, 1)
    return r


def export_check(cfg: TrainConfig, model, ds: dt.Dataset) -> dict:
    """Exporter + integer reference vs fake-quant float graph on up to eval_batches * batch validation rows."""
    import bounds
    import export
    import intref
    from qat.layers import freeze_observers

    freeze_observers(model)
    m = model.to("cpu").eval()
    rows = ds.x[: cfg.batch * cfg.eval_batches].cpu()
    try:
        graph, proofs = export.export_sequential(m)
    except bounds.BoundError as e:
        return {"export": "refused", "reason": str(e)}
    xq = export.quantize_input(m, rows)
    yi = intref.run_rows(graph, xq)
    yf = export.fakequant_int_output(m, xq)
    diff = np.abs(yi - yf)
    layers = export.layer_agreement(m, graph, xq)
    r = {"export": "ok", "rows": int(len(xq)), "equal_frac": float((diff == 0).mean()), "max_lsb": int(diff.max()),
         "layer_equal_frac": min(x["equal_frac"] for x in layers), "layer_max_lsb": max(x["max_lsb"] for x in layers),
         "tiers": [p.tier for p in proofs if p.kind == "linear"],
         "dot_bound_max": max((v for p in proofs for k, v, _ in p.items if k in ("dot_max", "wide_max")), default=0)}
    if cfg.task == "classify":
        y = ds.y[: len(xq)].numpy()
        r["acc_int"] = float((yi.argmax(axis=1) == y).mean())
        r["acc_fq"] = float((yf.argmax(axis=1) == y).mean())
    return r


def run(cfg: TrainConfig, fresh: bool = False, on_step=None, log=None) -> dict:
    """Train; returns {"status": "done"|"stopped", "step", "eval", "export"}. `on_step(step)` is a test hook."""
    from qat.layers import build_mlp, freeze_observers, set_fake_quant

    log = log or (lambda d: print(json.dumps(d), flush=True))
    R = {"model": None, "opt": None, "step": 0, "saved_step": None, "ready": False}

    def save(tag: str) -> None:
        if not cfg.ckpt_dir:
            return
        st = {"model": R["model"].state_dict(), "opt": R["opt"].state_dict(), "step": R["step"], "cfg": cfg.as_dict()}
        p = ck.save_ckpt(cfg.ckpt_dir, R["step"], st, keep=cfg.keep)
        R["saved_step"] = R["step"]
        log({"ckpt": tag, "step": R["step"], "path": p})

    try:
        ck.init()
        if cfg.threads:
            torch.set_num_threads(cfg.threads)
        dev = _device(cfg.device)
        ds = dt.load(cfg.data, cfg)
        tr, va, _ho = (ds.subset(i) for i in dt.split_by_group(ds.groups, cfg.split))
        tr, va = tr.to(dev), va.to(dev)
        torch.manual_seed(cfg.seed)
        model = build_mlp(cfg.in_dim, cfg.hidden, cfg.out_dim, cfg.in_bits, cfg.hidden_bits, cfg.out_in_bits,
                          cfg.out_bits, cfg.observer, cfg.momentum).to(dev)
        opt = torch.optim.AdamW(model.parameters(), lr=cfg.lr, weight_decay=cfg.weight_decay)
        R["model"], R["opt"] = model, opt
        st = None if fresh or not cfg.ckpt_dir else ck.load_latest(cfg.ckpt_dir)
        if st:
            model.load_state_dict(st["model"])
            opt.load_state_dict(st["opt"])
            R["step"] = int(st["step"])
            log({"resumed": R["step"]})
        R["saved_step"] = R["step"]
        R["ready"] = True
        sampler = dt.BatchSampler(len(tr), cfg.batch, cfg.seed)
        t0 = time.time()
        model.train()
        while R["step"] < cfg.steps:
            step = R["step"]
            set_fake_quant(model, step >= cfg.fake_quant_from)
            if step >= cfg.freeze_observers_at:
                freeze_observers(model)
            opt.zero_grad(set_to_none=True)
            for micro in range(cfg.micro_batches):
                idx = sampler.indices(step, micro).to(dev)
                loss = _loss(cfg, model(tr.x[idx]), tr.y[idx]) / cfg.micro_batches
                loss.backward()
                if cfg.micro_batches > 1:
                    ck.gpu_tick()
            opt.step()                                   # throttle point under the Surface wrapper
            R["step"] = step + 1
            if on_step:
                on_step(R["step"])
            if cfg.eval_every and R["step"] % cfg.eval_every == 0:
                log({"step": R["step"], "train_loss": float(loss.detach()) * cfg.micro_batches, "val": evaluate(cfg, model, va),
                     "s": round(time.time() - t0, 2)})
            if cfg.ckpt_dir and cfg.ckpt_every and R["step"] % cfg.ckpt_every == 0:
                save("periodic")
        if R["step"] != R["saved_step"]:
            save("final")
        res = {"status": "done", "step": R["step"], "eval": evaluate(cfg, model, va)}
        if cfg.export_check:
            res["export"] = export_check(cfg, model, va)
        log(res)
        return res
    except KeyboardInterrupt:
        if R["model"] is not None and next(R["model"].parameters()).is_cuda:
            torch.cuda.synchronize()
        if R["ready"] and R["step"] != R["saved_step"]:
            save("stop")
        res = {"status": "stopped", "step": R["step"]}
        log(res)
        return res


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--config", required=True)
    ap.add_argument("--set", action="append", default=[], metavar="KEY=VALUE", help="override a config key (TOML value)")
    ap.add_argument("--fresh", action="store_true", help="ignore existing checkpoints")
    a = ap.parse_args(argv)
    cfg = TrainConfig.load(a.config, dict(parse_override(s) for s in a.set))
    res = run(cfg, fresh=a.fresh)
    return ck.EXIT_STOPPED if res["status"] == "stopped" else 0


if __name__ == "__main__":
    sys.exit(main())
