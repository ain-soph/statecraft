"""Contract 2 QAT in integer units. Fixed power-of-two scales, STE rounding.

Rows contain projected i8 tokens followed by one validity flag per token.
Float64 keeps even the AV products exact. Only the backward pass uses the
smooth softmax and normalization derivatives.
"""
import numpy as np
import torch
from torch import nn

import intref as I


def ste(x, exact):
    return exact.detach() + (x - x.detach())


def narrow(x):
    return ste(x, (x + .5).floor()).clamp(-127, 127)


class Gather(nn.Module):
    def __init__(self, indices):
        super().__init__()
        self.register_buffer("indices", torch.as_tensor(indices, dtype=torch.long))

    def forward(self, x):
        return x.index_select(1, self.indices)

    def export(self, src, dst):
        return I.GatherOp(src, dst, self.indices.cpu().numpy().copy())


class GroupLinear(nn.Module):
    def __init__(self, groups, k, c):
        super().__init__()
        self.groups = groups
        self.weight = nn.Parameter(torch.randn(c, k, dtype=torch.float64) * (16 / k**.5))
        self.bias = nn.Parameter(torch.zeros(c, dtype=torch.float64))

    def forward(self, x):
        x = x.reshape(len(x), self.groups, -1)
        y = nn.functional.linear(x, narrow(self.weight), narrow(self.bias))
        return narrow(y / 16).flatten(1)

    def export(self, src, dst):
        w, b = [narrow(p.detach()).long().cpu().numpy() for p in (self.weight, self.bias)]
        return I.GroupLinearOp(src, dst, w, b, np.full(len(b), 32768), np.full(len(b), 19),
                               8, 8, w_scales=np.full(len(b), 1/16), groups=self.groups)


class GroupLayerNorm(nn.Module):
    def __init__(self, groups, width):
        super().__init__()
        self.groups = groups
        self.gamma = nn.Parameter(torch.full((width,), 8., dtype=torch.float64))
        self.beta = nn.Parameter(torch.zeros_like(self.gamma))

    def forward(self, x):
        a = x.reshape(len(x), self.groups, -1)
        mean = a.mean(-1, keepdim=True)
        c = a - ste(mean, mean.trunc())
        sigma = (1 + c.square().mean(-1, keepdim=True)).sqrt()
        z = c * narrow(self.gamma) / ste(sigma, sigma.floor())
        return narrow(ste(z, z.trunc()) + narrow(self.beta)).flatten(1)

    def export(self, src, dst):
        g, b = [narrow(p.detach()).long().cpu().numpy() for p in (self.gamma, self.beta)]
        return I.GroupLayerNormOp(src, dst, g, b, 32768, 15, 8, groups=self.groups)


class BatchMatMul(nn.Module):
    def __init__(self, batch, rows, inner, cols, shift):
        super().__init__()
        self.shape = batch, rows, inner, cols
        self.shift = shift

    def forward(self, a, b):
        h, r, k, c = self.shape
        dot = a.reshape(-1, h, r, k) @ b.reshape(-1, h, k, c)
        return narrow(dot.flatten(1) / (1 << self.shift))

    def export(self, a, b, dst):
        return I.BatchMatMulOp(a, b, dst, *self.shape, 32768, 15 + self.shift, 8)


class MaskedSoftmax(nn.Module):
    def __init__(self, groups):
        super().__init__()
        self.groups = groups
        self.register_buffer("lut", (65535 * torch.exp(-torch.arange(256, dtype=torch.float64) / 8)).round().long())

    def forward(self, x, mask):
        scores = x.reshape(len(x), self.groups, -1)
        valid = mask.reshape(len(x), -1, scores.size(-1)) != 0
        peak = scores.masked_fill(~valid, -128).amax(-1, keepdim=True)
        delta = (peak - scores).clamp(0, 255)
        weights = self.lut[delta.long()].double() * valid
        exact = (weights * 32767 / weights.sum(-1, keepdim=True).clamp_min(1)).floor()
        smooth = torch.exp(-delta / 8) * valid
        prob = smooth * 32767 / smooth.sum(-1, keepdim=True).clamp_min(1)
        return ste(prob, exact).flatten(1)

    def export(self, src, mask, dst):
        return I.MaskedSoftmaxOp(src, dst, self.lut.cpu().numpy().copy(), 0, 8, groups=self.groups, mask=mask)


class Residual(nn.Module):
    def forward(self, a, b):
        return narrow(a + b)

    def export(self, a, b, dst):
        return I.ResAddOp(a, b, dst, 8)


class EntityEncoder(nn.Module):
    """Single-head blocks. Output tokens and the last block's attention matrix."""
    def __init__(self, tokens=4, width=64, layers=2):
        super().__init__()
        if min(tokens, width, layers) < 1:
            raise ValueError("positive encoder dimensions required")
        size = tokens * width
        self.input_width = size + tokens
        self.steps = nn.ModuleList()
        self.sources = []
        self.widths = []

        def add(module, length, *inputs):
            self.steps.append(module)
            self.sources.append(inputs)
            self.widths.append(length)
            return len(self.steps)

        x = add(Gather(range(size)), size, 0)
        mask = add(Gather(range(size, size + tokens)), tokens, 0)
        transpose = torch.arange(size).reshape(tokens, width).T.flatten()
        for _ in range(layers):
            q, k, v = [add(GroupLinear(tokens, width, width), size, x) for _ in range(3)]
            kt = add(Gather(transpose), size, k)
            scores = add(BatchMatMul(1, tokens, width, tokens, 6), tokens**2, q, kt)
            prob = add(MaskedSoftmax(tokens), tokens**2, scores, mask)
            av = add(BatchMatMul(1, tokens, tokens, width, 15), size, prob, v)
            y = add(GroupLinear(tokens, width, width), size, av)
            x = add(GroupLayerNorm(tokens, width), size, add(Residual(), size, x, y))
            hidden = add(GroupLinear(tokens, width, 2*width), 2*size, x)
            hidden = add(nn.ReLU(), 2*size, hidden)
            y = add(GroupLinear(tokens, 2*width, width), size, hidden)
            x = add(GroupLayerNorm(tokens, width), size, add(Residual(), size, x, y))
        self.outputs = [x, prob]

    def forward(self, rows):
        vals = [rows.double()]
        for layer, inputs in zip(self.steps, self.sources, strict=True):
            vals.append(layer(*(vals[i] for i in inputs)))
        return torch.cat([vals[i] for i in self.outputs], dim=1)
