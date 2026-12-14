"""Data interfaces for training.

A dataset is rows of float features `x` [N, D], targets `y` [N] (class ids) or [N, out] (regression), and a group
key per row. Splits are by group (DESIGN v1.1 §4.4 "切分": by original game and map; sibling forks of one game never
cross sets), decided by a hash of the group key so that adding games never moves an old game to another set.

Sources:
- random-teacher: random features, labels from a fixed random linear teacher (P0: the pipeline runs without data);
- npy:<dir>: x.npy, y.npy and optional groups.npy (the Q0 smoke layout; data synced to the Surface);
- botlog:<path>: engagement-predictor labels from eval/botlog.py exports. TODO(P1): feature encoding of the SC1
  `ft` groups and the label columns; the integer feature layout the bot sends is fixed with G0's package header.

Batches are drawn by `BatchSampler` from (seed, step) alone, so a run resumed from a checkpoint draws exactly the
batches the uninterrupted run would have drawn.
"""
from __future__ import annotations

import hashlib
import os
from dataclasses import dataclass

import numpy as np
import torch


@dataclass
class Dataset:
    x: torch.Tensor                    # float32 [N, D]
    y: torch.Tensor                    # int64 [N] or float32 [N, out]
    groups: np.ndarray                 # [N] str: group key (game / map) of each row

    def __len__(self) -> int:
        return int(self.x.shape[0])

    def subset(self, idx: np.ndarray) -> "Dataset":
        t = torch.from_numpy(np.asarray(idx, dtype=np.int64))
        return Dataset(self.x[t], self.y[t], self.groups[np.asarray(idx)])

    def to(self, device) -> "Dataset":
        return Dataset(self.x.to(device), self.y.to(device), self.groups)


def random_teacher(n: int, in_dim: int, out_dim: int, seed: int, task: str = "classify", groups: int = 64) -> Dataset:
    """Deterministic random data: x ~ N(0, 1), y from a random two-layer teacher; rows spread over `groups` fake games."""
    rng = np.random.Generator(np.random.PCG64(seed))
    x = rng.standard_normal((n, in_dim)).astype(np.float32)
    w1 = rng.standard_normal((in_dim, 2 * out_dim)).astype(np.float32) / np.sqrt(in_dim)
    w2 = rng.standard_normal((2 * out_dim, out_dim)).astype(np.float32)
    t = np.maximum(x @ w1, 0) @ w2
    g = np.array([f"g{i % groups:04d}" for i in range(n)])
    if task == "classify":
        y = torch.from_numpy(t.argmax(axis=1).astype(np.int64))
    elif task == "regress":
        y = torch.from_numpy(t.astype(np.float32))
    else:
        raise ValueError(f"unknown task {task!r}")
    return Dataset(torch.from_numpy(x), y, g)


def load_npy(d: str, task: str) -> Dataset:
    x = torch.from_numpy(np.load(os.path.join(d, "x.npy")).astype(np.float32))
    yn = np.load(os.path.join(d, "y.npy"))
    y = torch.from_numpy(yn.astype(np.int64) if task == "classify" else yn.astype(np.float32))
    gp = os.path.join(d, "groups.npy")
    g = np.load(gp).astype(str) if os.path.exists(gp) else np.array([f"r{i}" for i in range(len(x))])
    return Dataset(x, y, g)


def load(spec: str, cfg) -> Dataset:
    if spec == "random-teacher":
        return random_teacher(cfg.n_rows, cfg.in_dim, cfg.out_dim, cfg.seed, cfg.task)
    if spec.startswith("npy:"):
        return load_npy(spec[4:], cfg.task)
    if spec.startswith("botlog:"):
        raise NotImplementedError("TODO(P1): botlog label export -> features/targets")
    raise ValueError(f"unknown data source {spec!r}")


def group_bucket(key: str, salt: str = "statecraft-split-v1") -> float:
    """Position of a group in [0, 1) from sha256(salt/key): stable across runs and machines."""
    h = hashlib.sha256(f"{salt}/{key}".encode()).digest()
    return int.from_bytes(h[:8], "big") / 2**64


def split_by_group(groups: np.ndarray, fractions=(0.8, 0.1, 0.1), salt: str = "statecraft-split-v1") -> list[np.ndarray]:
    """Row indices of each set; every group lands in exactly one set."""
    if abs(sum(fractions) - 1) > 1e-9 or any(f < 0 for f in fractions):
        raise ValueError(f"fractions {fractions} must be >= 0 and sum to 1")
    edges = np.cumsum(fractions)
    cache: dict[str, int] = {}
    which = np.empty(len(groups), dtype=np.int64)
    for i, g in enumerate(groups):
        if g not in cache:
            cache[g] = min(int(np.searchsorted(edges, group_bucket(str(g), salt), side="right")), len(fractions) - 1)
        which[i] = cache[g]
    return [np.nonzero(which == k)[0] for k in range(len(fractions))]


class BatchSampler:
    """Index batches that depend only on (seed, step, micro-batch): resume-exact without saving RNG state."""

    def __init__(self, n: int, batch: int, seed: int):
        if n <= 0:
            raise ValueError("empty training set")
        self.n, self.batch, self.seed = n, batch, seed

    def indices(self, step: int, micro: int = 0) -> torch.Tensor:
        g = torch.Generator().manual_seed((self.seed * 1_000_003 + step * 1_009 + micro) % 2**63)
        return torch.randint(0, self.n, (self.batch,), generator=g)
