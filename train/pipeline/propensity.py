"""Weights for selected rows from eval.features.policy_samples."""
import math


def log_weight(sample, advantage, temperature, target_logp=None):
    """AWR log weight with optional IPS correction. Keep the logged milli-nats
    intact until this step. Callers choose normalization and clipping."""
    if temperature <= 0 or sample['lp'] > 0:
        raise ValueError("invalid temperature or behavior log probability")
    weight = advantage / temperature
    if target_logp is not None:
        if target_logp > 0:
            raise ValueError("positive target log probability")
        weight += target_logp - sample['lp'] / 1000
    if not math.isfinite(weight):
        raise ValueError("non-finite log weight")
    return weight
