"""Check player 2's log of the two-game run: a relayed shot and a relayed blast take DR off before DT.
Usage: python check.py <player 2's log>
Reads what the host sent (D) and what player 2 lost (X). The armor's DT comes from the shots at DR 0: D - X.
A head shot is sent doubled. Armor takes its part of the single damage and the rest is doubled (damage-armour.md §1), since #10386 in
co-op too. A log from before that has armor taken off the doubled damage, and its head shots fit neither order."""
import re
import sys

SENT = re.compile(r"co-op: .* hit this player for ([\d.]+) in the host's world")
LOST = re.compile(r"combat: .* hits the player for ([\d.]+), health")
HEAD, PART = re.compile(r"combat: the player's head takes "), 2
BLAST = re.compile(r"combat: blast \S+ \(another game's\) on ")
SETDR = re.compile(r"(?:NVF_PLAY_TEST_CONSOLE: player\.setav DamageResist|DRCOOP DR) (\d+)", re.I)


def read(lines):
    """[kind, D, X, DR] for each hit, in order."""
    dr, sent, out, head = 0.0, [], [], False
    for line in lines:
        if m := SETDR.search(line):
            dr = float(m[1])
        elif m := SENT.search(line):
            sent.append(float(m[1]))
            head = False
        elif HEAD.search(line):
            head = True
        elif (m := LOST.search(line)) and sent:
            out.append(["head shot" if head else "shot", sent.pop(0), float(m[1]), dr])
            head = False
        elif BLAST.search(line) and out:
            out[-1][0] = "blast"
    return out, len(sent)


def dr_first(d, dt, dr):
    return max(d * (1 - dr / 100) - dt, 0.2 * d)


def dt_first(d, dt, dr):
    return max(d - dt, 0.2 * d) * (1 - dr / 100)


def main(path):
    hits, unpaired = read(open(path, encoding="utf-8", errors="replace"))
    dts = sorted(d - x for kind, d, x, dr in hits if kind == "shot" and dr == 0 and x > 0.21 * d)
    print(f"{len(hits)} hits, {unpaired} sent without a loss in the log")
    if not dts:
        print("NOT VALID: no shot above the minimum at DR 0, so the armor's DT isn't known")
        return 2
    dt = dts[len(dts) // 2]
    print(f"the armor's DT, from {len(dts)} shots at DR 0: {dt:.2f} (from {dts[0]:.2f} to {dts[-1]:.2f})")
    score = {}
    for kind, d, x, dr in hits:
        part = PART if kind == "head shot" else 1
        a, b = dr_first(d / part, dt, dr) * part, dt_first(d / part, dt, dr) * part
        fits = "both" if abs(a - x) < 0.2 and abs(b - x) < 0.2 else "DR first" if abs(a - x) < 0.2 else "DT first" if abs(b - x) < 0.2 else "NEITHER"
        print(f"{kind}, DR {dr:g}: sent {d:.1f}, lost {x:.1f} | DR first {a:.2f}, DT first {b:.2f} | {fits}")
        if dr:
            score.setdefault("blast" if kind == "blast" else "shot", []).append(fits)
    ok = all("NEITHER" not in v for v in score.values())
    want = "DR first"
    for kind in ("shot", "blast"):
        got = score.get(kind, [])
        good = got.count(want) and all(f in (want, "both") for f in got)
        ok = ok and bool(good)
        print(f"{kind}s with DR: {len(got)}, {got.count(want)} fit only '{want}': {'PASS' if good else 'FAIL or too few'}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
