"""Fake-quant primitives for QAT (DESIGN v1.1 §4.4 point 2, §4.5).

- Weights: int8, symmetric per output channel, zero point 0, scale = absmax / 127 of the channel.
- Activations: int8 or int16 (sensitive layers), symmetric per tensor, zero point 0; scale from an observer
  (EMA or running absmax) or learned (LSQ). Observers can be frozen; after freezing the scale is fixed and is the
  one the exporter writes into the package.
- Rounding: half toward +infinity, floor(x + 0.5): the same rounding the integer requant applies
  (intref.round_shift adds 2^(n-1) and floors), so the training graph sees the error the integer path makes.
  TODO(G0): the requant rounding (and with it this one) is frozen by G0; the input quantizer in `core` must match.
- Gradients: straight-through estimator, zero outside the clip range for activations (clipped STE); LSQ gradient
  for learned scales.

The integer value of a quantized tensor is produced by the *same* functions the exporter calls (`quant_weight`,
`quant_bias`, `ActQuant.int_scale`), so the package holds exactly the integers training saw.
"""
from __future__ import annotations

import math

import torch
import torch.nn as nn

# symmetric narrow range = intref.sat_lim (`sat-narrow-symmetric`, G0 3:0); the integer path still accepts full-range
# inputs (`amax-dtype-full`): this is the output / training range only
QMAX = {8: 127, 16: 32767}


def round_half_up(t: torch.Tensor) -> torch.Tensor:
    return torch.floor(t + 0.5)


def qmax_of(bits: int) -> int:
    if bits not in QMAX:
        raise ValueError(f"activation width int{bits} is not in the spec (8 or 16)")
    return QMAX[bits]


class _FakeQuantSTE(torch.autograd.Function):
    """x -> clamp(round_half_up(x / s), -Q, Q) * s; gradient to x inside [-Q s, Q s], none to s."""

    @staticmethod
    def forward(ctx, x, scale, q):
        v = x / scale
        ctx.save_for_backward(v)
        ctx.q = q
        return torch.clamp(round_half_up(v), -q, q) * scale

    @staticmethod
    def backward(ctx, g):
        (v,) = ctx.saved_tensors
        return g * ((v >= -ctx.q) & (v <= ctx.q)).to(g.dtype), None, None


class _FakeQuantLSQ(torch.autograd.Function):
    """Learned step size (Esser et al. 2020): same forward; gradient to the scale
    (round(v) - v inside, +-Q outside) * grad_scale, with grad_scale = 1 / sqrt(numel * Q)."""

    @staticmethod
    def forward(ctx, x, scale, q):
        v = x / scale
        ctx.save_for_backward(v)
        ctx.q = q
        return torch.clamp(round_half_up(v), -q, q) * scale

    @staticmethod
    def backward(ctx, g):
        (v,) = ctx.saved_tensors
        q = ctx.q
        inside = (v >= -q) & (v <= q)
        gx = g * inside.to(g.dtype)
        ds = torch.where(inside, round_half_up(v) - v, torch.sign(v) * q)
        gs = (g * ds).sum() / math.sqrt(v.numel() * q)
        return gx, gs.reshape(()), None


def fake_quant(x: torch.Tensor, scale: torch.Tensor, bits: int, learn_scale: bool = False) -> torch.Tensor:
    q = qmax_of(bits)
    return (_FakeQuantLSQ if learn_scale else _FakeQuantSTE).apply(x, scale, q)


def quantize(x: torch.Tensor, scale: torch.Tensor, bits: int) -> torch.Tensor:
    """Integer values (as int64) of x under `scale`: what the bot's quantizer / the exporter produce."""
    q = qmax_of(bits)
    return torch.clamp(round_half_up(x / scale), -q, q).to(torch.int64)


# ---------------------------------------------------------------------------------------------------------
# weights and biases (shared with export.py)

def weight_scale(w: torch.Tensor) -> torch.Tensor:
    """Per output channel: absmax / 127 (float32). An all-zero channel gets scale 1/127: any scale is exact for it,
    and a tiny one would blow up the bias integer and the requant shift."""
    a = w.detach().abs().amax(dim=1)
    a = torch.where(a > 0, a, torch.ones_like(a))
    return (a / QMAX[8]).to(torch.float32)


def quant_weight(w: torch.Tensor) -> tuple[torch.Tensor, torch.Tensor]:
    """(int8 values as int64 [C, K], per-channel scale float32 [C])."""
    s = weight_scale(w)
    return quantize(w.detach().to(torch.float32), s[:, None], 8), s


def bias_scale(s_in: torch.Tensor, s_w: torch.Tensor) -> torch.Tensor:
    return (s_in.detach().to(torch.float32) * s_w.detach().to(torch.float32)).to(torch.float32)


def quant_bias(b: torch.Tensor, s_in: torch.Tensor, s_w: torch.Tensor) -> torch.Tensor:
    """int32 bias (as int64) with scale s_in * s_w per channel; no clamp: the exporter checks the int32 range."""
    return round_half_up(b.detach().to(torch.float32) / bias_scale(s_in, s_w)).to(torch.int64)


class _WeightSTE(torch.autograd.Function):
    @staticmethod
    def forward(ctx, w, wq_float):
        return wq_float

    @staticmethod
    def backward(ctx, g):
        return g, None


def fake_quant_weight(w: torch.Tensor) -> torch.Tensor:
    q, s = quant_weight(w)
    return _WeightSTE.apply(w, (q.to(w.dtype) * s[:, None].to(w.dtype)))


def fake_quant_bias(b: torch.Tensor, s_in: torch.Tensor, s_w: torch.Tensor) -> torch.Tensor:
    q = quant_bias(b, s_in, s_w)
    return _WeightSTE.apply(b, q.to(b.dtype) * bias_scale(s_in, s_w).to(b.dtype))


# ---------------------------------------------------------------------------------------------------------
# activations: observer + quantizer

class ActQuant(nn.Module):
    """Per-tensor symmetric activation quantizer with an observer (TODO(G0): per tensor or per channel).

    observer: "ema" (absmax moving average, `momentum`), "max" (running absmax) or "lsq" (scale initialised from the
    first batch's absmax, then learned). `freeze()` stops observing (and learning, for lsq). `enabled=False` passes
    values through unquantized while still observing (float pre-training before QAT)."""

    def __init__(self, bits: int = 8, observer: str = "ema", momentum: float = 0.99):
        super().__init__()
        qmax_of(bits)
        if observer not in ("ema", "max", "lsq"):
            raise ValueError(f"unknown observer {observer!r}")
        self.bits, self.observer, self.momentum = bits, observer, momentum
        self.register_buffer("absmax", torch.zeros((), dtype=torch.float32))
        self.register_buffer("initialized", torch.zeros((), dtype=torch.bool))
        self.register_buffer("frozen", torch.zeros((), dtype=torch.bool))
        self.register_buffer("enabled", torch.ones((), dtype=torch.bool))
        if observer == "lsq":
            self.log_scale = nn.Parameter(torch.zeros((), dtype=torch.float32))   # set at the first batch
        else:
            self.log_scale = None

    def extra_repr(self) -> str:
        return f"bits={self.bits}, observer={self.observer}"

    @torch.no_grad()
    def observe(self, x: torch.Tensor) -> None:
        a = x.detach().abs().amax().to(torch.float32)
        if not bool(self.initialized):
            self.absmax.copy_(a)
            self.initialized.fill_(True)
            if self.log_scale is not None:
                self.log_scale.copy_(torch.log(torch.clamp(a, min=1e-8) / QMAX[self.bits]))
        elif self.observer == "ema":
            self.absmax.mul_(self.momentum).add_((1 - self.momentum) * a)
        else:
            self.absmax.copy_(torch.maximum(self.absmax, a))

    def scale(self) -> torch.Tensor:
        """Current scale (float32 scalar tensor; differentiable for lsq)."""
        # always computed in float32 (also when the module was cast to float64): the package stores float32 scales
        if self.log_scale is not None:
            return torch.exp(self.log_scale.to(torch.float32))
        return torch.clamp(self.absmax.to(torch.float32), min=1e-8) / QMAX[self.bits]

    def int_scale(self) -> torch.Tensor:
        """The exported scale: a detached float32 scalar. Only meaningful once frozen."""
        return self.scale().detach().to(torch.float32)

    def freeze(self) -> None:
        self.frozen.fill_(True)
        if self.log_scale is not None:
            self.log_scale.requires_grad_(False)

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        if self.training and not bool(self.frozen):
            self.observe(x)
        if not bool(self.enabled):
            return x
        if not bool(self.initialized):
            raise RuntimeError("ActQuant used before observing any batch")
        s = self.scale()
        learn = self.log_scale is not None and self.log_scale.requires_grad and self.training
        return fake_quant(x, s.to(x.dtype) if learn else s.detach().to(x.dtype), self.bits, learn_scale=learn)
