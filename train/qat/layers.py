"""QAT layers (DESIGN v1.1 §4.4 point 2): training-graph versions of the integer ops of §4.5.

QLinear = input activation quantizer (int8, or int16 for sensitive layers) -> per-channel int8 weights -> int32 bias
-> float matmul. Its integer twin is intref.LinearOp; the requant of layer i is modelled by the input quantizer of
layer i+1 (or by `out_quant` on the last layer), ReLU commutes with it (quantize is monotone and maps 0 to 0).
"""
from __future__ import annotations

import torch
import torch.nn as nn
import torch.nn.functional as F

from .fakequant import ActQuant, fake_quant_bias, fake_quant_weight, weight_scale


class QLinear(nn.Linear):
    """Linear layer with W8A8 (in_bits=8) or W8A16 (in_bits=16) fake quant.

    out_bits: give the last layer of a model an output quantizer (its requant target, int8 or int16)."""

    def __init__(self, in_features: int, out_features: int, in_bits: int = 8, out_bits: int | None = None,
                 observer: str = "ema", momentum: float = 0.99, bias: bool = True):
        super().__init__(in_features, out_features, bias=bias)
        self.in_bits = in_bits
        self.in_quant = ActQuant(in_bits, observer, momentum)
        self.out_quant = ActQuant(out_bits, observer, momentum) if out_bits else None
        self.register_buffer("wq_enabled", torch.ones((), dtype=torch.bool))

    def forward(self, x: torch.Tensor) -> torch.Tensor:
        x = self.in_quant(x)
        if bool(self.wq_enabled) and bool(self.in_quant.enabled):
            s_in = self.in_quant.scale().detach()
            s_w = weight_scale(self.weight)
            w = fake_quant_weight(self.weight)
            b = fake_quant_bias(self.bias, s_in, s_w) if self.bias is not None else None
        else:
            w, b = self.weight, self.bias
        y = F.linear(x, w, b)
        return self.out_quant(y) if self.out_quant is not None else y


def act_quants(model: nn.Module):
    return [m for m in model.modules() if isinstance(m, ActQuant)]


def freeze_observers(model: nn.Module) -> None:
    """Fix every activation scale (QAT fine-tuning phase and export)."""
    for q in act_quants(model):
        q.freeze()


def set_fake_quant(model: nn.Module, enabled: bool) -> None:
    """Float pre-training (enabled=False: observers still run) vs QAT (True)."""
    for q in act_quants(model):
        q.enabled.fill_(enabled)
    for m in model.modules():
        if isinstance(m, QLinear):
            m.wq_enabled.fill_(enabled)


def build_mlp(in_dim: int, hidden: list[int], out_dim: int, in_bits: int = 8, hidden_bits: int = 8,
              out_in_bits: int = 16, out_bits: int = 16, observer: str = "ema", momentum: float = 0.99) -> nn.Sequential:
    """QLinear/ReLU stack. The output layer is the sensitive layer (W8A16 by default, DESIGN §4.5).
    TODO(G0): the threshold that marks other layers sensitive (export gate (a)); then they get in_bits=16."""
    dims = [in_dim] + list(hidden)
    layers: list[nn.Module] = []
    for i in range(len(hidden)):
        layers += [QLinear(dims[i], dims[i + 1], in_bits=in_bits if i == 0 else hidden_bits,
                           observer=observer, momentum=momentum), nn.ReLU()]
    layers.append(QLinear(dims[-1], out_dim, in_bits=in_bits if not hidden else out_in_bits, out_bits=out_bits,
                          observer=observer, momentum=momentum))
    return nn.Sequential(*layers)


# training-graph versions of the nonlinear integer approximations (forward = the integer approximation, backward =
# straight-through). Their form is G0's.

class IntGELU(nn.Module):
    def __init__(self, *a, **k):
        super().__init__()
        raise NotImplementedError("TODO(G0): integer GELU (int8 table / int16 i-GELU) not frozen")


class IntSoftmax(nn.Module):
    def __init__(self, *a, **k):
        super().__init__()
        raise NotImplementedError("TODO(G0): integer softmax not frozen")


class IntLayerNorm(nn.Module):
    def __init__(self, *a, **k):
        super().__init__()
        raise NotImplementedError("TODO(G0): integer normalisation (isqrt iterations, eps vs sigma >= 1) not frozen")
