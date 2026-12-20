"""Regression for Dry Heat LE, seed 1, fair Brutal vs bot 2, 60k frames.

Use engine ticks, since a resumed placement keeps its original decision frame.
Require a multi-tick run of blocked posts to avoid passing a quiet scenario.
"""
import collections
import re
import sys


def check(lines):
    blocked = collections.Counter()
    ticks = collections.defaultdict(set)
    completed = False
    for line in lines:
        if line.startswith("bot seat=2 "):
            completed = "stopped=no " in line and "frames=60000 " in line
        match = re.match(r"module_log tick=(\d+) .* SC place wall_sub f=(\d+) ", line)
        if match:
            tick, frame = map(int, match.groups())
            blocked[tick] += 1
            ticks[frame].add(tick)
    if not completed:
        raise ValueError("expected bot 2 to finish 60000 frames")
    peak = max(blocked.values(), default=0)
    if peak > 4:
        raise ValueError(f"wall slice exceeded four blocked posts in one tick: {peak}")
    resumed = sum(len(group) > 1 for group in ticks.values())
    if not resumed:
        raise ValueError("no blocked wall resumed across ticks")
    print(f"blocked={sum(blocked.values())} peak={peak} resumed={resumed}")


if __name__ == "__main__":
    with open(sys.argv[1], encoding="utf-8") as stream:
        check(stream)
