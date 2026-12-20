"""Late production on the seed-1 self-play Proving and Jungle fixtures."""
import sys
from collections import Counter

import botlog


def check(path):
    run = botlog.read_run(path)
    seat = run["seats"][2]
    rows = [d for d in botlog.decisions(run) if d["seat"] == 2 and d["kind"] == "prod"]
    late = [d for d in rows if d["t"] >= 30000]
    orders = [d for d in late if d["pick"]]
    families = Counter(d["cands"][0]["fam"] for d in orders)
    print(path, "late", len(late), "orders", len(orders), families)
    if not orders or not families["prod_veh"]:
        raise ValueError("no vehicle production after frame 30000")
    if any(not d.get("submit") or not d["submit"]["ok"] for d in orders):
        raise ValueError("missing or refused late submission")
    if any(len(batch) != 1 for batch in seat.submits.values()):
        raise ValueError("repeated submission id")
    if seat.bad or run["end"]["bots"]["2"]["stopped"] != "no":
        raise ValueError("invalid records or stopped seat")


if __name__ == "__main__":
    for name in sys.argv[1:]:
        check(name)
