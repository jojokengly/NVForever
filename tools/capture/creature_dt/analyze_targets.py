"""Read the logs of make_targets.py and print every hit beside both orders of DR and DT.

Usage: python analyze_targets.py LOG [LOG ...]

D is the mean Health lost at DR 0 and DT 0 in the same case, no critical, on the body part shot at most. The orders:
  DR first  max(D x (1 - DR) - DT, 0.2 x D)            DT first  max((D - DT) x (1 - DR), 0.2 x D)
A blast has a third: DT first with DR cutting the minimum too, NVForever's choice before this was measured. A blast's D could vary
with where the target lies, so its orders are given as a range: D is worked back from every hit with at most one of the two and above
the minimum, where the orders agree, and widened by 5 %.
"""
import statistics as st
import sys
from pathlib import Path

import make_targets as mt

CASE = {c[0]: c for cs in mt.CASES.values() for c in cs}
KEEP = ("RUN", "JIP", "CHECK", "FAIL", "DONE")


def orders(name, d, dr, dt):
    """The loss by each order, for the damage d with neither."""
    low, r = 0.2 * d, 1 - dr / 100
    out = {"DR first": max(d * r - dt, low), "DT first": max((d - dt) * r, low)}
    if isinstance(CASE[name][2], str):
        out["DT first, DR cuts the minimum"] = max(d - dt, low) * r
    return out


def read(path):
    cases, shown, last = {}, [], None
    for line in Path(path).read_text(encoding="latin-1").splitlines():
        k, *p = line.strip().split("|")
        if k in KEEP:
            shown.append(" ".join([k, *p]))
        elif k == "CASE":
            cases[int(p[1])] = dict(name=p[2], steps={}, ended=False)
        elif k == "STEP":
            cases[int(p[1])]["steps"][int(p[2])] = dict(dr=float(p[5]), dt=float(p[6]), shots=0, hits=[])
        elif k == "SHOT":
            cases[int(p[1])]["steps"][int(p[2])]["shots"] += 1
        elif k == "HIT":
            last = dict(dr=float(p[3]), dt=float(p[4]), lost=float(p[5]), crit=0, part=0, limb=0.0)
            cases[int(p[1])]["steps"][int(p[2])]["hits"].append(last)
        elif k == "MORE" and last:
            last.update(crit=int(float(p[0])), jip=float(p[1]), base=float(p[2]), limb=float(p[3]), part=int(float(p[4])), blast=int(float(p[5])))
        elif k == "END":
            cases[int(p[1])]["ended"] = True
    return cases, shown


def plain(case, step, part=None):
    """The step's hits that count: no critical, on the part most hits of the case landed on, 0.5 Health or more."""
    every = [h for s in case["steps"].values() for h in s["hits"] if not h["crit"] and h["lost"] >= .5]
    if not every:
        return []
    most = st.mode(h["part"] for h in every)
    return [h for h in step["hits"] if not h["crit"] and h["part"] == most and h["lost"] >= .5]


def neither(case):
    return [h["lost"] for s in case["steps"].values() if s["dr"] == 0 and s["dt"] == 0 for h in plain(case, s)]


def blast_damage(case):
    """Smallest and largest D of a blast, from the hits on which the orders agree."""
    ds = neither(case)
    if not ds:
        return ds
    low = 0.3 * st.mean(ds)   # clear of the minimum
    for s in case["steps"].values():
        if bool(s["dr"]) != bool(s["dt"]):
            ds = ds + [h["lost"] / (1 - s["dr"] / 100) if s["dr"] else h["lost"] + s["dt"] for h in plain(case, s) if h["lost"] > low]
    return [min(ds) * .95, max(ds) * 1.05]


def not_valid(case):
    if not case["ended"]:
        return "not finished"
    if not neither(case):
        return "no hit at DR 0 and DT 0"
    empty = [f"DR {s['dr']:g} DT {s['dt']:g}" for s in case["steps"].values() if not plain(case, s)]
    if empty:
        return "no hit at " + ", ".join(empty)
    return None


def verdict(log):
    cases, _ = read(log)
    bad = [f"{c['name']} ({why})" for c in cases.values() if (why := not_valid(c))]
    return f"{len(cases) - len(bad)} cases valid, {len(bad)} NOT VALID" + (": " + "; ".join(bad) if bad else "")


def report(case):
    print(f"\n{case['name']}")
    why = not_valid(case)
    if why:
        print(f"  NOT VALID: {why}")
    blast = isinstance(CASE[case["name"]][2], str)
    ds = blast_damage(case) if blast else neither(case)
    for s in case["steps"].values():
        got, left_out = plain(case, s), [h for h in s["hits"]]
        left_out = [h for h in left_out if h not in got]
        line = f"  DR {s['dr']:g} DT {s['dt']:g}: {s['shots']} shots, lost {[round(h['lost'], 2) for h in got]}"
        if ds and (s["dr"] or s["dt"]) and got:
            lo, hi, mid = orders(case["name"], min(ds), s["dr"], s["dt"]), orders(case["name"], max(ds), s["dr"], s["dt"]), orders(case["name"], st.mean(ds), s["dr"], s["dt"])
            fits = [k for k in lo if all(lo[k] - .06 <= h["lost"] <= hi[k] + .06 for h in got)]
            line += " | " + ", ".join(f"{k} {lo[k]:.2f} to {hi[k]:.2f}" if blast else f"{k} {mid[k]:.2f}" for k in lo) + " | fits: " + (", ".join(fits) or "NONE")
        print(line)
        for h in left_out:
            print(f"      left out: lost {h['lost']:.2f} on part {h['part']}{', critical' if h['crit'] else ''}")


def main(paths):
    for path in paths:
        cases, shown = read(path)
        print("==", Path(path).name)
        print("\n".join(shown))
        for c in cases.values():
            report(c)


if __name__ == "__main__":
    main(sys.argv[1:] or sys.exit(__doc__))
