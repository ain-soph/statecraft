"""QAT layers (DESIGN v1.1 §4.4 point 2): training-graph versions of the integer ops of §4.5.

Once observers freeze, use the package multiplier and rounding in the forward pass.
The fake-quant floating path supplies gradients through the discrete operations.
"""
from __future__ import annotations

from fractions import Fraction

import bounds
import torch
import torch.nn as nn
import torch.nn.functional as F

from .fakequant import ActQuant, fake_quant_bias, fake_quant_weight, quant_bias, quant_weight, weight_scale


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

    def forward(self, x: torch.Tensor, target: ActQuant | None = None) -> torch.Tensor:
        x = self.in_quant(x)
        if bool(self.wq_enabled) and bool(self.in_quant.enabled):
            s_in = self.in_quant.scale().detach()
            s_w = weight_scale(self.weight)
            w = fake_quant_weight(self.weight)
            b = fake_quant_bias(self.bias, s_in, s_w) if self.bias is not None else None
        else:
            w, b = self.weight, self.bias
        y = F.linear(x, w, b)
        surrogate = self.out_quant(y) if self.out_quant is not None else y
        target = self.out_quant if target is None else target
        if (target is None or not bool(self.wq_enabled) or not bool(self.in_quant.enabled)
                or not bool(target.enabled) or not bool(target.frozen) or not bool(self.in_quant.frozen)):
            return surrogate
        exact = self._requant(x, target)
        return exact + (surrogate - surrogate.detach())

    @torch.no_grad()
    def _requant(self, x, target):
        # CPU int64 accumulation also covers segmented layers. Keep the checked
        # rounding expression independent of the NumPy reference kernel.
        si, so = self.in_quant.int_scale(), target.int_scale()
        w, sw = quant_weight(self.weight)
        a = torch.round(x / si).long().cpu() @ w.cpu().T
        if self.bias is not None:
            a += quant_bias(self.bias, si, sw).cpu()
        if (a.abs() >= 1 << 46).any():
            raise bounds.BoundError("accumulator exceeds safe requant range")
        ratio = Fraction(float(si)) / Fraction(float(so))
        pairs = [bounds.quantize_multiplier(ratio * Fraction(v)) for v in sw.tolist()]
        m, n = torch.tensor(pairs, dtype=torch.int64, device="cpu").T
        q = (a * m + (1 << (n - 1))) >> n
        limit = (1 << (target.bits - 1)) - 1
        return q.clamp(-limit, limit).to(x) * so


class QSequential(nn.Sequential):
    """Pass the next input scale to each hidden affine layer without registering it twice."""

    def forward(self, x):
        for i, layer in enumerate(self):
            if isinstance(layer, QLinear) and i + 1 < len(self):
                j = i + 1 + int(isinstance(self[i + 1], nn.ReLU))
                if j < len(self) and isinstance(self[j], QLinear):
                    x = layer(x, self[j].in_quant)
                    continue
            x = layer(x)
        return x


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
    return QSequential(*layers)


class _IntegerLayer(nn.Module):
    """CPU reference QAT in quantized units. Export via integer_op() and intref.chain."""

    def forward(self, x):
        q = torch.floor(x.detach().double() + 0.5).long().cpu().numpy()
        exact = torch.as_tensor(self.integer_op()([q]), device=x.device, dtype=x.dtype)
        proxy = self.surrogate(x)
        return exact + (proxy - proxy.detach())


class IntGELU(_IntegerLayer):
    """GELU on an i8 grid with equal input and output scales."""

    def __init__(self, scale=1/32):
        super().__init__()
        if not 0 < scale < float("inf"):
            raise ValueError("invalid GELU scale")
        self.scale = scale
        x = torch.arange(-128, 128, dtype=torch.float64)
        self.register_buffer("table", torch.floor(self.surrogate(x) + 0.5).clamp(-127, 127).long())

    def surrogate(self, x):
        return F.gelu(x * self.scale, approximate="tanh") / self.scale

    def integer_op(self):
        import intref
        return intref.LutOp(0, 1, self.table.cpu().numpy())


class IntSoftmax(_IntegerLayer):
    """Scaled logits in integer units, probabilities in units of 1/32767."""

    def __init__(self, scale=1/32, in_bits=8, ds=0):
        super().__init__()
        if not 0 < scale < float("inf") or in_bits not in (8, 16) or not 0 <= ds <= (8 if in_bits == 16 else 0):
            raise ValueError("invalid softmax grid")
        self.scale, self.in_bits, self.ds = scale, in_bits, ds
        x = torch.arange(256, dtype=torch.float64) * (1 << ds)
        self.register_buffer("lut", torch.floor(65535 * torch.exp(-x * scale) + 0.5).long())

    def surrogate(self, x):
        return F.softmax(x * self.scale, dim=-1) * 32767

    def integer_op(self):
        import intref
        return intref.SoftmaxOp(0, 1, self.lut.cpu().numpy(), self.ds, self.in_bits)


class IntLayerNorm(_IntegerLayer):
    """i8 input, trainable gamma and beta in pre-requant integer units."""

    def __init__(self, width, M=32768, n=20, out_bits=8):
        super().__init__()
        self.gamma = nn.Parameter(torch.full((width,), 1024.0))
        self.beta = nn.Parameter(torch.zeros(width))
        self.M, self.n, self.out_bits = M, n, out_bits

    def surrogate(self, x):
        return F.layer_norm(x, self.gamma.shape, self.gamma, self.beta, eps=1.) * (self.M / (1 << self.n))

    def integer_op(self):
        import intref
        def integer(p):
            return torch.floor(p.detach().double() + 0.5).long().cpu().numpy()
        return intref.LayerNormOp(0, 1, integer(self.gamma), integer(self.beta), self.M, self.n, self.out_bits)
