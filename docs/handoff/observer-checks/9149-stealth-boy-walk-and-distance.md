# Is a player who walks with a Stealth Boy on detected, and what does a hostile do after a shot?

Priority: P3
Needs: a save outdoors in daylight with one hostile NPC and nobody else about (one Powder
Ganger, as in the captures of 2026-12-24), a Stealth Boy, a gun, unattended
Spec: #9149, #9881, #10085, [actor-behaviour.md](../../spec-notes/actor-behaviour.md) §2.3

Known [observed, #10085]: a real enemy fights a cloaked player who stands within 1,000 units, and
one put on in a fight does not end it. The captures of 2026-12-24 (one hostile, its standing to
the player not recorded) saw no fight with one running, standing still, sneaking or shooting past
it. The trials meant as a walk moved at the running speed. The tables:
[detection.md](../../design/detection.md) §9.

Ours [design, `fnv_game::awareness`, `cloaked_in_the_open`]: noticed in plain view and not
sneaking, it is fought at any speed. **Record first that the hostile is the player's enemy**
(`GetShouldAttack player`).

In the original, reading GetDetected, GetDetectionValue, IsInCombat, GetCombatTarget and
GetPCDetectionState four times a second, not sneaking, the Stealth Boy put on out of the
hostile's sight:

1. **Walk** (the measured speed is the walk's) sideways at 600, 300 and 150 units, 10 s each.
2. **One shot past it** from 600 units, standing still, 60 s, twice: does it draw its weapon,
   does it walk to where the shot was fired or where it hit, and when does it go back?
3. **One shot that hits it** and does not kill it, from 600 units, standing still, 40 s.

Report for each trial the distance, the first sample with GetDetected 1, the first with
IsInCombat 1 and the values of GetPCDetectionState in between.
