"""Fake-quant (QAT) modules: see fakequant.py and layers.py."""
from .fakequant import (ActQuant, QMAX, fake_quant, fake_quant_bias, fake_quant_weight, quant_bias, quant_weight,
                        quantize, round_half_up, weight_scale)
from .layers import QLinear, act_quants, build_mlp, freeze_observers, set_fake_quant

__all__ = ["ActQuant", "QMAX", "fake_quant", "fake_quant_bias", "fake_quant_weight", "quant_bias", "quant_weight",
           "quantize", "round_half_up", "weight_scale", "QLinear", "act_quants", "build_mlp", "freeze_observers",
           "set_fake_quant"]
