"""The slots' rule of docs/spec-notes/casino-luck.md §5 against raw logs of the original.

Usage: python slots_rule.py LOG...     (luck_slots11.log to luck_slots13.log are its test)

Prints the counts of each Luck level beside the rule's shares, and chi-squared over all of them.
Only blocks that ended after their full number of spins count.
"""
import math
import re
import sys

KINDS = ("lost", "one cherry", "one, lucky", "two cherries", "three alike", "three, lucky")
WAYS = 13 ** 3
PLAIN = (1 - (432 + 36 + 7) / WAYS, 432 / WAYS, 0, 36 / WAYS, 7 / WAYS, 0)
DEALT = (.20, .02, .60, .04, .01, .13)


def rule(luck):
    """The shares of KINDS at a Luck of 1 to 10."""
    if luck < 5:
        wins = [(1 - .1 * (5 - luck)) * p for p in PLAIN[1:]]
        return [1 - sum(wins)] + wins
    dealt = list(DEALT)
    if luck == 5:  # nothing is said at 5
        dealt = [dealt[0], dealt[1] + dealt[2], 0, dealt[3], dealt[4] + dealt[5], 0]
    q = ((luck - 4) / 12) ** 2
    return [(1 - q) * p + q * d for p, d in zip(PLAIN, dealt)]


def count(lines, into=None):
    """Spins of each kind by Luck, from the lines of a log."""
    total, luck, block, shown = {} if into is None else into, None, None, None
    for line in lines:
        p = line.strip().split("|")
        if p[0] == "BLK":
            luck, block, shown = int(p[6]), [0] * 6, None
        elif p[0] == "OBS" and len(p) > 9 and block is not None:
            won, lost = re.search(r"win (\d+)", p[8]), "lose " in p[8]
            if p[9] == "1" and shown == "0" and (won or lost):
                times, lucky = int(won[1]) // int(p[6]) if won else 0, "lucky" in p[8]
                block[0 if not times else 1 + lucky if times == 2 else 3 if times == 5 else 4 + lucky] += 1
            shown = p[9]
        elif p[0] == "END" and "rounds" in p and block is not None:
            total[luck] = [a + b for a, b in zip(total.get(luck, [0] * 6), block)]
            block = None
    return total


def chi2(seen, shares):
    n = sum(seen)
    return sum((o - n * p) ** 2 / (n * p) for o, p in zip(seen, shares) if p), sum(p > 0 for p in shares) - 1


def chance(x, df):
    """The chance of a chi-squared of x or more."""
    if df % 2:
        out, term, k = math.erfc(math.sqrt(x / 2)), math.sqrt(2 * x / math.pi) * math.exp(-x / 2), 1
    else:
        out, term, k = 0.0, math.exp(-x / 2), 0
    while k < df:
        out, k = out + term, k + 2
        term *= x / k
    return out


def main(paths):
    total = {}
    for path in paths:
        with open(path, encoding="utf-8") as f:
            count(f, total)
    x = df = 0
    for luck, seen in sorted(total.items()):
        shares, n = rule(luck), sum(seen)
        a, b = chi2(seen, shares)
        x, df = x + a, df + b
        print(f"Luck {luck:2}: {n} spins, won {1 - seen[0] / n:.1%} (rule {1 - shares[0]:.1%}), chi-squared {a:.1f} with {b}, p {chance(a, b):.2g}")
        print("   ", ", ".join(f"{k} {o} (rule {n * p:.0f})" for k, o, p in zip(KINDS, seen, shares) if p or o))
    print(f"all: chi-squared {x:.1f} with {df} degrees of freedom, p {chance(x, df):.2g}")


if __name__ == "__main__":
    main(sys.argv[1:])
