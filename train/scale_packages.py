"""Generate the separate large T18 and four T19 CPU fixtures. Only hashes are tracked."""
import argparse
import hashlib
from pathlib import Path

import numpy as np

import intref
import package
import t18


def generate(directory: Path, seed=t18.DEFAULT_SEED):
    directory.mkdir(parents=True, exist_ok=True)
    for name, k, c in [('large', 4096, 2441), ('t19-10k', 100, 100), ('t19-100k', 400, 250),
                       ('t19-1m', 1000, 1000), ('t19-10m', 4000, 2500)]:
        rng = np.random.default_rng(seed + k)
        op = t18.linear_op(rng, k, c, 8, 16, 'head')
        graph = intref.chain([op], 8, k, 1/64)
        data = package.write_package(graph)
        loaded, _ = package.read_package(data)
        x = np.full((1, k), -128, dtype=np.int64)
        np.testing.assert_array_equal(loaded.run(x), graph.run(x))
        (directory / (name + '.scim')).write_bytes(data)
        print(f"{hashlib.sha256(data).hexdigest()}  {name}.scim")


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path)
    generate(parser.parse_args().directory)
