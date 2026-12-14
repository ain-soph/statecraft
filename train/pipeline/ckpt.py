"""Checkpoints, throttle points and STOP handling with the Surface `sctrain` conventions
(~/workspace/new-ai/runs/q0/SURFACE.md §2).

On the Surface the job wrapper puts `bin\\pycaps` on PYTHONPATH, so `import sctrain` gets the real helpers (C: floor,
STOP-safe saves, GPU duty cycle). Anywhere else (Studio, tests) this module falls back to local equivalents with the
same API and file naming: atomic rolling `ckpt-<step:09d>.pt`, gpu_tick() and init() as no-ops, never a STOP.
"""
from __future__ import annotations

import glob
import os
import re

try:                                              # Surface wrapper job
    import sctrain as _sc                         # type: ignore
except ImportError:                               # Studio / tests
    _sc = None

EXIT_STOPPED = 75
ON_SURFACE = _sc is not None


def init() -> None:
    if _sc is not None:
        _sc.init()


def gpu_tick() -> None:
    """Throttle point: once per eval/inference batch and per micro-batch under gradient accumulation."""
    if _sc is not None:
        _sc.gpu_tick()


def stop_requested() -> bool:
    return bool(_sc.stop_requested()) if _sc is not None else False


def _ckpts(d: str) -> list[tuple[int, str]]:
    out = []
    for p in glob.glob(os.path.join(d, "ckpt-*.pt")):
        m = re.fullmatch(r"ckpt-(\d+)\.pt", os.path.basename(p))
        if m:
            out.append((int(m.group(1)), p))
    return sorted(out)


def save_ckpt(d: str, step: int, state: dict, keep: int = 3) -> str:
    if _sc is not None:
        return _sc.save_ckpt(d, step, state, keep=keep)
    import torch
    os.makedirs(d, exist_ok=True)
    path = os.path.join(d, f"ckpt-{step:09d}.pt")
    tmp = path + ".tmp"
    torch.save(state, tmp)
    os.replace(tmp, path)
    c = _ckpts(d)
    for _, p in (c[:-keep] if keep > 0 else []):
        os.remove(p)
    return path


def load_latest(d: str, map_location="cpu"):
    if _sc is not None:
        return _sc.load_latest(d, map_location=map_location)
    import torch
    c = _ckpts(d) if d and os.path.isdir(d) else []
    return torch.load(c[-1][1], map_location=map_location, weights_only=False) if c else None
