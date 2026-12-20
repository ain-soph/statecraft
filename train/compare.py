"""Compare raw little-endian integer inference outputs. Report the first differing element."""
import argparse
import hashlib
from pathlib import Path


def compare(expected: bytes, actual: bytes, bits: int) -> str | None:
    size = bits // 8
    if bits not in (8, 16, 32) or len(expected) % size or len(actual) % size:
        raise ValueError("expected whole i8, i16 or i32 elements")
    if expected == actual:
        return None
    pos = next((i for i, (a, b) in enumerate(zip(expected, actual)) if a != b),
               min(len(expected), len(actual))) // size

    def value(data):
        chunk = data[pos * size:(pos + 1) * size]
        return int.from_bytes(chunk, "little", signed=True) if chunk else "EOF"

    return f"element {pos}: expected {value(expected)}, got {value(actual)}"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("expected", type=Path)
    parser.add_argument("actual", type=Path)
    parser.add_argument("--bits", type=int, choices=(8, 16, 32), default=16)
    args = parser.parse_args()
    a, b = args.expected.read_bytes(), args.actual.read_bytes()
    for data, path in [(a, args.expected), (b, args.actual)]:
        print(hashlib.sha256(data).hexdigest(), path)
    error = compare(a, b, args.bits)
    if error:
        raise SystemExit(error)
