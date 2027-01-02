"""The blackjack rule of docs/spec-notes/casino-luck.md §6 against raw logs of the original.

Usage: python blackjack_rule.py LOG...        (luck_bjfinal1.log to luck_bjfinal3.log are its test)
       python blackjack_rule.py --predict     (plays the rule and writes counts/blackjack-rule.json)

Prints the results of each Luck level and way to play beside the rule's shares, and chi-squared
over all of them. Bet 2, so that a natural (3), a hand (2) and a doubled one (4) are told apart.
Only blocks that ended after their full number of hands count.
"""
import json
import random
import sys
from collections import Counter
from multiprocessing import Pool
from pathlib import Path

import analyze
from slots_rule import chance

SHARES = Path(__file__).with_name("counts") / "blackjack-rule.json"
WAYS = ("stay", "double", "hit1")
KINDS = ("natural", "won", "won, lucky", "push", "lost", "lost, unlucky", "dealer's natural")
DECKS, SHARE, HANDS = 4, .35, 18  # The Tops' record (blackjack.md §2); a block's hands


def add(total, soft, card):
    """A hand's total and whether an ace counts 11 in it, after a card of 1 (ace) to 10."""
    if card == 1 and total + 11 <= 21:
        return total + 11, True
    total += card
    return (total - 10, False) if total > 21 and soft else (total, soft)


def worth(total, soft, card):
    """How good a card is for a hand: 21, 20, 19, 18, 11, 10, 17, a hard 16, the rest, over 21."""
    ace = card == 1 and total + 11 <= 21
    after = total + (11 if ace else card)
    if after > 21:
        return -1
    if after >= 18:
        return after
    if after == 16 and (soft or ace):
        return 0
    return {11: 15, 10: 14, 17: 12, 16: 11}.get(after, 0)


class Shoe:
    def __init__(self, rng):
        self.rng, self.cards = rng, [min(r, 10) for r in range(1, 14)] * 4 * DECKS
        self.shuffle()

    def shuffle(self):
        self.rng.shuffle(self.cards)
        self.at = 0

    def draw(self, total, soft, looks):
        """The best of `looks` cards of those left; whether that is one the game speaks of."""
        cards, at = self.cards, self.at
        best = at
        said = False
        if looks > 1 and total >= 4:
            first = high = worth(total, soft, cards[at])
            for _ in range(looks - 1):
                i = at + int(self.rng.random() * (len(cards) - at))
                w = worth(total, soft, cards[i])
                if w > high:
                    high, best = w, i
            said = high > first and total < 10 and high >= 14
        cards[at], cards[best] = cards[best], cards[at]
        self.at += 1
        return cards[at], said


def hand(shoe, luck, way):
    """One hand; its place in KINDS."""
    looks = max(1, abs(luck - 5))
    player, dealer = (looks, 1) if luck > 5 else (1, looks)
    p, d, said = (0, False), (0, False), False
    for k in range(2):
        card, a = shoe.draw(*p, player if k else 1)
        p = add(*p, card)
        card, b = shoe.draw(*d, dealer if k else 1)
        d = add(*d, card)
        said |= a or b
    if 21 in (p[0], d[0]):
        return 6 if p[0] != 21 else 3 if d[0] == 21 else 0
    if way != "stay":
        card, a = shoe.draw(*p, player)
        p = add(*p, card)
        said |= a
    while p[0] <= 21 and d[0] < 17:
        card, a = shoe.draw(*d, dealer)
        d = add(*d, card)
        said |= a
    if p[0] > 21 or p[0] < d[0] <= 21:
        return 5 if said and luck < 5 else 4
    return 3 if p[0] == d[0] else 2 if said and luck > 5 else 1


def play(job):
    """The rule's shares of KINDS for a Luck, a way to play and a number of blocks."""
    luck, way, blocks = job
    seen, shoe = Counter(), Shoe(random.Random(f"{luck} {way}"))
    for _ in range(blocks):
        shoe.shuffle()
        for _ in range(HANDS):
            if shoe.at >= SHARE * len(shoe.cards):
                shoe.shuffle()
            seen[hand(shoe, luck, way)] += 1
    return [seen[k] / (blocks * HANDS) for k in range(len(KINDS))]


def count(blocks):
    """Hands of each kind by Luck and way to play, from analyze.read's blocks."""
    out = {}
    for b in blocks:
        if b["end"] != "rounds" or b["game"] != "blackjack":
            continue
        seen = out.setdefault((b["read"], b["play"]), [0] * len(KINDS))
        for net, _, line in b["rounds"]:
            if net in (0, 3):
                kind = 3 if net == 0 else 0
            elif net > 0:
                kind = 2 if "feel lucky" in line else 1
            elif b["play"] == "double" and net == -2:
                kind = 6
            else:
                kind = 5 if "unlucky" in line else 4
            seen[kind] += 1
    return out


def compare(seen, shares, way):
    """Chi-squared and its degrees of freedom; kinds with fewer than 5 expected go together."""
    n, shares = sum(seen), list(shares)
    if way != "double":  # a dealer's natural costs the same as any other loss
        shares[4], shares[6] = shares[4] + shares[6], 0
    rows = [(o, n * p) for o, p in zip(seen, shares) if o or p]
    small = [r for r in rows if r[1] < 5]
    rows = [r for r in rows if r[1] >= 5]
    if small:
        o, e = map(sum, zip(*small))
        if e < 1:
            least = min(rows, key=lambda r: r[1])
            rows.remove(least)
            o, e = o + least[0], e + least[1]
        rows.append((o, e))
    return sum((o - e) ** 2 / e for o, e in rows), len(rows) - 1, shares


def main(paths):
    if paths == ["--predict"]:
        jobs = [(luck, way, 100_000) for luck in range(1, 11) for way in WAYS]
        with Pool() as pool:
            rows = [f'"{luck} {way}": {json.dumps([round(x, 6) for x in r])}' for (luck, way, _), r in zip(jobs, pool.map(play, jobs, 1))]
        SHARES.write_text("{\n" + ",\n".join(rows) + "\n}\n", encoding="utf-8")
        return
    rule = json.loads(SHARES.read_text(encoding="utf-8"))
    x = df = 0
    for (luck, way), seen in sorted(count(analyze.read(paths)).items()):
        a, b, shares = compare(seen, rule[f"{luck} {way}"], way)
        x, df, n = x + a, df + b, sum(seen)
        print(f"Luck {luck:2}, {way}: {n} hands, chi-squared {a:.1f} with {b}, p {chance(a, b):.2g}")
        print("   ", ", ".join(f"{k} {o / n:.1%} (rule {p:.1%})" for k, o, p in zip(KINDS, seen, shares) if p or o))
    print(f"all: chi-squared {x:.1f} with {df} degrees of freedom, p {chance(x, df):.2g}")


if __name__ == "__main__":
    main(sys.argv[1:])
