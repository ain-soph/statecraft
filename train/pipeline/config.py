"""Training config: one flat dataclass, loaded from TOML; unknown keys are an error."""
from __future__ import annotations

import dataclasses
import tomllib
from dataclasses import dataclass, field


@dataclass
class TrainConfig:
    run: str = "smoke"
    seed: int = 20261214
    device: str = "auto"                  # auto | cpu | cuda | mps
    threads: int = 0                      # torch CPU threads; 0 = leave torch's default

    # data (pipeline/data.py)
    data: str = "random-teacher"          # random-teacher | npy:<dir> | botlog:<path> (P1)
    n_rows: int = 8192                    # random-teacher only
    task: str = "classify"                # classify | regress
    split: tuple = (0.8, 0.1, 0.1)        # train / val / holdout by group hash

    # model (qat/layers.py build_mlp)
    in_dim: int = 64
    hidden: list = field(default_factory=lambda: [128, 128])
    out_dim: int = 8
    in_bits: int = 8
    hidden_bits: int = 8
    out_in_bits: int = 16                 # the output layer is the sensitive layer: W8A16
    out_bits: int = 16
    observer: str = "ema"                 # ema | max | lsq
    momentum: float = 0.99

    # schedule
    steps: int = 200
    batch: int = 256
    micro_batches: int = 1                # gradient accumulation: one optimizer step per this many micro-batches
    lr: float = 3e-3
    weight_decay: float = 0.0
    fake_quant_from: int = 0              # steps before this train in float (observers still run)
    freeze_observers_at: int = 150        # step at which activation scales are frozen (QAT fine-tune afterwards)

    # checkpoints / eval
    ckpt_dir: str = ""                    # empty: no checkpoints
    ckpt_every: int = 100                 # steps
    keep: int = 3
    eval_every: int = 100
    eval_batches: int = 4
    export_check: bool = True             # at the end: export + intref vs fake-quant on the val rows

    @classmethod
    def from_dict(cls, d: dict) -> "TrainConfig":
        names = {f.name for f in dataclasses.fields(cls)}
        bad = sorted(set(d) - names)
        if bad:
            raise ValueError(f"unknown config keys: {', '.join(bad)}")
        d = dict(d)
        if "split" in d:
            d["split"] = tuple(d["split"])
        return cls(**d)

    @classmethod
    def load(cls, path: str, overrides: dict | None = None) -> "TrainConfig":
        with open(path, "rb") as f:
            d = tomllib.load(f)
        d.update(overrides or {})
        return cls.from_dict(d)

    def as_dict(self) -> dict:
        return dataclasses.asdict(self)


def parse_override(s: str) -> tuple[str, object]:
    """`key=value` with a TOML value (`steps=50`, `ckpt_dir="x"`, `hidden=[64]`); bare words become strings."""
    k, _, v = s.partition("=")
    if not _:
        raise ValueError(f"override {s!r} is not key=value")
    try:
        return k.strip(), tomllib.loads(f"v = {v}")["v"]
    except tomllib.TOMLDecodeError:
        return k.strip(), v
