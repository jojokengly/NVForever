# Mojave Dispatch

Press **Y** or **Middle Mouse** to mark the crosshair. **U** cycles
HOSTILE, LOOT and MOVE. Each player has one marker. A new mark replaces
the last. With no direct hit, placement needs terrain ahead. Markers
expire after 18 seconds by default.

## F7 terminal

- **Notices** shows four jobs. Select a notice to read the terms, take
  the job or collect payment. Switching jobs saves the previous tally.
  Returning an active job discards its tally. A paid job can be taken again.
- **Ledger** lists verified kills, settled contracts and caps by callsign.
  Use Check payment to re-read an uncertain balance without adding caps.
- **Radio** changes your handle, channel, marker lifetime and HUD visibility.
  Recall marker removes your beacon. Use a distinct handle for each player.
  Callsigns use up to 16 ASCII letters, digits, periods, underscores or
  hyphens. Set persistent preferences in config.toml.

Contract issuers and notices are original flavor. Credit is not limited
to a map region. The local player must be the killer. The victim must be
a dead actor with evidence of hostility toward the player. The three
specialist notices also require membership in a listed faction. Missing
evidence gives no credit. Friendly victims, duplicate death notifications
and unverified peer requests do not advance the tally.

## Squad play and settlement

Use matching versions on all peers. Pings travel by reliable broadcast.
The host maintains replicated markers and the shared contract ledger.
A peer reports individual deaths. The host must also be able to verify
the victim and hostility in its world, so out-of-scope kills can be missed.
Solo play keeps the book in the save.

The host verifies payment first and issues a grant to connected peers.
Each player records the starting balance and contract receipt before
adding caps. Only an exact increase confirms payment. If the result is
uncertain, the slip survives reload and prevents another add. Changes
to the balance from other sources can leave it unresolved. Older slips
without a starting balance stay on hold. Joining after settlement does
not award past payouts.

## Console and verification

`TacticalPing_Drop danger`, `TacticalPing_Drop loot` and
`TacticalPing_Drop move` mark a position. `TacticalPing_Cycle` changes
channel. `TacticalPing_Board` toggles F7. `TacticalPing_Demo` previews
a mark and opens Notices without awarding kills or caps.

Run `fnvtool codemod check .` from the package directory. For a live
check, replace and recall a guest ping, join with an active marker, and
open F7 while a notice is fading. Test a neutral death, a matching hostile
and a mismatched faction. Compare each player's cap balance before and
after a claim, then reload and check for repeat payment.
