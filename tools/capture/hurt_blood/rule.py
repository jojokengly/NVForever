"""Set rules for the number of splats beside the counts of the runs.

Usage: python rule.py            the counts by Health lost, how many splats the count misses, and how well each rule fits
       python rule.py before     without fresh2 and low, whose hits are the rule's own tests
       python rule.py JOB        only the runs of that job (amount, kinds, fresh, fresh2, low; low-2 for its second start alone), and the shares of the rule beside what was seen
Reads counts/original-*.txt; a case's cause and maximum Health come from make_scripts.py. The picture 0.5 s after the hit counts (for case 26 of `amount`, with
the sun in the view by then, the one at 0.11 s). Third person cases and the actor blown apart are left out: something else moves in those pictures.
A splat is missed with a chance that grows with their number (MISS, from the TriggerScreenSplatter rows, whose number is known).
"""
import sys
from collections import defaultdict
from math import ceil, comb, floor, log
from pathlib import Path

from make_scripts import JOBS

MISS, CAP, STEPS = .0035, 25, 2000
HERE = Path(__file__).parent / "counts"


def chance(f, low, high):
    """Shares of each number for f(tenth of the loss + a random number from low to high)."""
    def shares(d):
        out = defaultdict(float)
        for i in range(STEPS):
            out[min(CAP, f(d / 10 + low + (high - low) * (i + .5) / STEPS + 1e-9))] += 1 / STEPS
        return out
    return shares


def fixed(f):
    return lambda d: {min(CAP, n): p for n, p in f(d).items()}


near = lambda x: floor(x + .5)
RULES = {
    "2 + d/10, rounded up (the first rule)": fixed(lambda d: {ceil(2 + d / 10): 1}),
    "d/10 + 1 to 3, fraction dropped": chance(floor, 1, 3),
    "d/10 + 1 to 2.5, fraction dropped": chance(floor, 1, 2.5),
    "d/10 + 1 to 2, fraction dropped": chance(floor, 1, 2),
    "d/10 + 0.5 to 3.5, fraction dropped": chance(floor, .5, 3.5),
    "d/10 + 1 to 2, to the nearest": chance(near, 1, 2),
    "d/10 to the nearest, + 1 or 2": fixed(lambda d: {near(d / 10) + 1: .5, near(d / 10) + 2: .5}),
    "d/10 rounded up, + 1 or 2": fixed(lambda d: {ceil(d / 10) + 1: .5, ceil(d / 10) + 2: .5}),
    "d/10 rounded down, + 1, 2 or 3": fixed(lambda d: {floor(d / 10) + k: 1 / 3 for k in (1, 2, 3)}),
}
NEW = RULES["d/10 + 1 to 3, fraction dropped"]
# What the first start of `low` led to: small losses count as 5. For 5 and more it is the same rule, so only `low` can tell the two apart.
LEAST = lambda d: NEW(max(d, 5))
for least in (5, 3, 6, 8):  # 5 was the one set down before the second start; the others show how sharp it is
    RULES[f"the same, a loss under {least} counts as {least}"] = lambda d, least=least: NEW(max(d, least))


def counted(shares):
    """The shares once some splats are missed."""
    out = defaultdict(float)
    for n, p in shares.items():
        for k in range(n + 1):
            out[k] += p * comb(n, k) * (1 - MISS * n) ** k * (MISS * n) ** (n - k)
    return out


def load(only=""):
    hits, known = defaultdict(list), defaultdict(list)
    for p in sorted(HERE.glob("original-*.txt")):
        job = p.stem.split("-")[1]
        if job not in ("amount", "kinds", "fresh", "fresh2", "low") or p.stem.endswith("fit") or only == "before" and job in ("fresh2", "low") or only not in ("", "before", job, p.stem.split("-", 1)[1]):
            continue
        rows = {(int(f[0]), int(f[1])): f for f in map(str.split, p.read_text().splitlines()[1:])}
        for b, c in enumerate(JOBS[job]):
            f = rows.get((b, 0 if len(c["times"]) < 4 or (job, b) == ("amount", 26) else 1))
            if f is None or c["third"] or c["source"] in ("gib", "fall", "damageav", "blast"):
                continue
            if c["source"].startswith("trigger"):
                known[int(c["source"].split()[1])].append(int(f[4]))
            else:
                hits[round(c["health"] - float(f[3]), 2)].append(int(f[4]))
    return hits, known


def main(only=""):
    hits, known = load(only)
    for n, seen in sorted(known.items()):
        print(f"TriggerScreenSplatter {n}: counted {sum(seen) / len(seen):.1f}, {sorted(seen)}")
    one = only.split("-")[0] in JOBS
    print("lost hits mean | counts" + (" | seen and by the rule" if one else "") + (", then with a loss under 5 as 5" if one and only.startswith("low") else ""))
    for d, seen in sorted(hits.items()):
        line = f"{d:6} {len(seen):3} {sum(seen) / len(seen):5.2f} | {sorted(seen)}"
        for rule in [NEW, LEAST][:2 if only.startswith("low") else 1] if one else []:
            by = counted(rule(d))
            line += " | " + ", ".join(f"{k}: {seen.count(k) / len(seen):.2f} {p:.2f}" for k, p in sorted(by.items()) if p > .015 or k in seen) + f"; mean {sum(k * p for k, p in by.items()):.2f}"
        print(line)
    print("rule: log-likelihood of all counts (higher is better; a count a rule can't give costs 9.2), hits it can't give")
    for name, rule in RULES.items():
        ps = [counted(rule(d)).get(k, 0) for d, seen in hits.items() for k in seen]
        print(f"{name:40} {sum(log(max(p, 1e-4)) for p in ps):7.1f} {sum(p < 1e-3 for p in ps):3}")


if __name__ == "__main__":
    main(*sys.argv[1:2])
