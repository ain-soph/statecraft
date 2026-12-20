"""Montana DMZ LE seed 1, fair VERA, bot 1. Check the Kirov escape and frame gate."""
import re
import sys


def check(lines):
    packed = escaped = end = None
    for line in lines:
        if "SC evade pack " in line and "why=kirov " in line and packed is None:
            packed = int(re.search(r"tick=(\d+)", line)[1])
        if packed and "SC evade out " in line and "why=kirov " in line and escaped is None:
            escaped = int(re.search(r"tick=(\d+)", line)[1])
        if line.startswith("bot seat=1 "):
            end = line.strip()
    if not end or "stopped=no " not in end or "reason=-" not in end:
        raise ValueError(f"missing or stopped bot: {end}")
    if not packed or not escaped:
        raise ValueError("Kirov pack and escape branch did not complete")
    peak = int(re.search(r"ops_max=(\d+)", end)[1])
    print(f"pack_tick={packed} out_tick={escaped} peak={peak}")
    if peak > 350000:
        raise ValueError("frame peak exceeded 350000")


if __name__ == "__main__":
    with open(sys.argv[1], encoding="utf-8") as stream:
        check(stream)
