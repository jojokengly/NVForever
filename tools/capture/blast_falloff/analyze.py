"""Read the logs of the blast falloff runs and print every blast: where it was, and the share of its damage the target lost.

Usage: python analyze.py [--public] LOG [LOG ...]
Offsets are the explosion's place less the target's feet, both as logged. "feet" is the straight distance between the two.
The share is the Health lost over the explosion's damage; "base" is the same for JIP's damage before armor. A dash: no hit.
The last line of a target sets every blast beside the rule, 1 - (feet / radius)^2, and nothing from the radius on.
--public leaves out what would give a game record's values away (CONTRIBUTING rule 8): a target's DT and size, its loss after that DT, and
for the grenade and the mine at their own damage and radius every length: those blasts show only their distance as a part of the radius.
"old" is NVForever's rule before #11176 at the same distance, if it measured from the feet too: a line from 1 to a quarter at the radius.
"""
import math
import sys
from pathlib import Path

OWN = 9   # the first sweep at an explosion's own damage and radius (make_scripts.py's OWN, after SHAPE and SCALE)
STILL = 10   # units a target may shift from one blast to the next (1.5 s) and count as standing
KEEP = ("RUN", "JIP", "CHECK", "FAIL", "SIZE", "DONE")


def read(path):
    """The cases by number, each with its blasts in order, and the lines worth showing."""
    cases, shown, last = {}, [], None
    for line in Path(path).read_text(encoding="latin-1").splitlines():
        k, *p = line.strip().split("|")
        if k in KEEP:
            shown.append(" ".join([k, *p]))
        elif k == "CASE":
            cases[int(p[1])] = dict(name=p[2], blasts={}, ended=False)
        elif k == "BLAST":
            v = [float(x) for x in p[4:]]
            # Without a reference back from PlaceAtMe the explosion's place is the marker's.
            at = v[8:11] if any(v[8:11]) else v[5:8]
            cases[int(p[1])]["blasts"][int(p[2]), int(p[3])] = dict(moving=False, damage=v[0], radius=v[1], off=[a - b for a, b in zip(at, v[2:5])], lost=0.0, base=0.0, hits=0,
                                                                   slip=math.dist(at, v[5:8]), feet=v[2:5])
        elif k == "HIT":
            last = cases[int(p[1])]["blasts"].get((int(p[2]), int(p[3])))
            if last:
                last["lost"] += float(p[6])
                last["hits"] += 1
        elif k == "MORE" and last:
            last["base"], last["crit"] = float(p[2]), int(float(p[0]))
        elif k == "END":
            cases[int(p[1])]["ended"] = True
    for case in cases.values():
        blasts = list(case["blasts"].values())
        for one, after in zip(blasts, blasts[1:]):
            # The hit comes a frame after the place is logged, so a target on the move was somewhere else by then.
            one["moving"] = math.dist(one["feet"], after["feet"]) > STILL
    return cases, shown


def not_valid(case):
    if not case["ended"]:
        return "not finished"
    if not any(b["hits"] for b in case["blasts"].values()):
        return "no blast hit"
    return None


def verdict(log):
    cases, shown = read(log)
    bad = [f"{c['name']} ({why})" for c in cases.values() if (why := not_valid(c))]
    failed = sum(x.startswith("FAIL ") for x in shown)
    return f"{len(cases) - len(bad)} cases valid, {failed} left out by a failed check, {len(bad)} NOT VALID" + (": " + "; ".join(bad) if bad else "")


def rule(b):
    return max(0.0, 1 - (math.hypot(*b["off"]) / b["radius"]) ** 2)


def fit(case):
    """How far the blasts are from the rule: over the hits, the largest gap in the share before armor; and hits and misses on the wrong side of the radius."""
    blasts = [b for b in case["blasts"].values() if not b["moving"]]
    hits = [b for b in blasts if b["hits"]]
    wrong = sum(bool(b["hits"]) != (rule(b) > 0) for b in blasts)
    gap = max((abs(b["base"] / b["damage"] - rule(b)) for b in hits), default=0)
    moved = len(case["blasts"]) - len(blasts)
    return f"{len(hits)} hits, {len(blasts) - len(hits)} misses; largest gap from the rule {gap:.5f}; {wrong} on the wrong side of the radius" + (f"; {moved} left out, the target was moving" if moved else "")


def report(case, public=False):
    print(f"\n{case['name']}" + (f"   NOT VALID: {why}" if (why := not_valid(case)) else ""))
    sweep, own = None, max(k for k, _ in case["blasts"]) < 2   # the job own
    for (k, _), b in case["blasts"].items():
        if public and (own or k >= OWN):
            if k != sweep:
                sweep = k
                print("  sweep " + ("frag grenade" if k in (0, OWN) else "frag mine") + "\n        feet / radius |   base |   rule |    old")
            q = math.hypot(*b["off"]) / b["radius"]
            base = f"{b['base'] / b['damage']:.4f}" if b["hits"] else "     -"
            print(f"  {k:5} {q:13.3f} | {base} | {rule(b):.4f} | {1 - .75 * q if q <= 1 else 0:.4f}" + " | the target was moving" * b["moving"])
            continue
        if k != sweep:
            sweep = k
            print("  sweep radius damage   east  north     up |   feet | " + ("  base" if public else " share   base") + " | remarks")
        notes = [f"{b['hits']} losses"] * (b["hits"] > 1) + [f"explosion {b['slip']:.1f} from the marker"] * (b["slip"] > 1) + ["critical"] * bool(b.get("crit")) + ["the target was moving"] * b["moving"]
        lost, base = (f"{b[x] / b['damage']:.4f}" if b["hits"] else "     -" for x in ("lost", "base"))
        got = base if public else f"{lost} {base}"
        print(f"  {k:5} {b['radius']:6g} {b['damage']:6g} {b['off'][0]:6.1f} {b['off'][1]:6.1f} {b['off'][2]:6.1f} | {math.hypot(*b['off']):6.1f} | {got} | {', '.join(notes)}".rstrip())
    print("  " + fit(case))


def main(args):
    public = "--public" in args
    for path in [a for a in args if a != "--public"]:
        cases, shown = read(path)
        print("==", Path(path).name)
        print("\n".join(x for x in shown if not (public and x.startswith(("CHECK", "SIZE")))))
        for c in cases.values():
            report(c, public)


if __name__ == "__main__":
    main(sys.argv[1:] or sys.exit(__doc__))
