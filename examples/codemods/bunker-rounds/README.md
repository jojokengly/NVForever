# Bunker Rounds

A round-based zombie survival mode, written as a Luau code mod. It builds its own small
bunker at run time from the game's Utility kit and runs rounds of feral ghouls there.
It needs no plugin and ships no game data: every model, creature and weapon it uses comes
from `FalloutNV.esm` in your own install.

```
nvforever --data <Data> --play --codemod examples/codemods/bunker-rounds
```

Then open the console and type `Rounds_Start`.

## Playing

- **The bunker.** Four rooms: the Pump Room, where you start, then the Radio Room, the
  Barracks and the Workshop. Doorways between them are boarded up. Stand by a doorway and
  press **E** to clear it for its price (750 or 1000 points).
- **Windows.** Each room has boarded windows. Zombies appear outside and tear the boards
  off one by one, then climb in and fan out round you. Stand at a window and **hold E**
  to nail boards back. Each board pays 10 points, up to 100 a round. You cannot climb
  out, boards or not.
- **Points.** 500 to start, 10 per hit and 60 per kill. Zombies drop nothing.
- **Two weapons.** You carry two. Press **1** or **2** for a slot, **X** to swap; the
  swap puts the weapon in hand away first. Buying a third replaces the one in hand.
  During a run the Pip-Boy and the game's hotkeys are shut.
- **Health.** Four seconds without a hit and your health comes back fast.
- **Power-ups.** Now and then a zombie you kill leaves one where it fell, glowing; walk
  over it to take it. **Full Ammo** refills both weapons. **One-Hit Kills** (30 s): every
  hit kills. **Double Points** (30 s). **Cleanse** kills every zombie that is up and pays
  400. **Rebuild** nails every board back and pays 200. About one kill in twelve drops one, in a shuffled cycle, at
  most four a round, and vanish after 25 seconds. The ones running show under your points.
- **Quick melee.** Press **C** to bash whatever is in front of you: a pistol whip with a
  pistol in hand, a stock jab with anything longer. 50 damage, enough to drop a zombie
  in one blow in the first two rounds.
- **Wall weapons.** Each room has two weapons on its walls, under a lamp. Press **E** to
  buy one. Buying again when you have it buys ammo at half the price.
- **The crate.** 950 points for a random weapon from a bigger pool. It shuffles for a
  few seconds, then offers one; press **E** to take it. After a few spins it may come up
  empty. Then you get your points back and the crate moves to another room.
- **Rounds.** Each round sends more zombies with more health, with a short pause between
  rounds. They shamble at first and get faster each round, at full speed from round 10.
  Glowing ones and reavers join later. The blow that would kill you ends the game
  instead: the zombies go, your health comes back, and `Rounds_Start` goes again.
- **Co-op.** Only the host can start a run. The zombies are the host's, so guests see
  them, but they go only for the host, and points and weapons are the host's alone.

The HUD shows the round (bottom left), your points (right) and what E does where you
stand.

## Console

| Function | What it does |
|---|---|
| `Rounds_Start` | Enter the bunker and start a run (again: restart) |
| `Rounds_Stop` | End the run, take everything down, leave the bunker |
| `Rounds_Status` | Round, points, zombies up and to come |
| `Rounds_Points <n>` | Add points (testing) |
| `Rounds_Use <key>` / `Rounds_Warp <key>` | Use or stand by a door, wall weapon, window or `crate`, by its key in `layout.luau` (testing) |
| `Rounds_KillAll` | Kill the zombies that are up, as if you had (testing) |
| `Rounds_Bash` | Make the quick melee blow (testing) |
| `Rounds_Drop <kind>` | Drop a power-up at your feet: `ammo`, `insta`, `double`, `cleanse`, `rebuild` (testing) |

## How it is built

- `layout.luau` is data: the tile grid, rooms, doorways, windows, wall weapons, crate
  spots, weapons, zombie kinds and prices. Change the map there.
- `main.luau` builds and runs it:
  - The map is `content.spawn_world_ref` references of the Utility kit's room pieces (a
    256-unit grid), in a Zero-ESP interior (`world_builder.define_interior_cell`).
  - A navmesh is baked per room (`world_builder.bake_navmesh_region`). A doorway gets its
    own when it is bought.
  - Zombies are spawned creatures, sent to their window with `ai.order_move_to` and at the
    player with `ai.order_attack`, each order's handle given back before the next.
    `ai.set_approach` spreads them round the player instead of a single file. Boards are
    planks the mod releases one by one. Each window also has a wall only the player is
    stopped by (`player_barrier.set_wall`). A dead zombie's inventory is emptied
    (`inventory.items`, `inventory.remove`).
  - The loadout swaps with `player_weapons.swap_to` (the hotkeys' own holster and draw).
    `input.set_control_blocked` holds Menu Mode and the hotkeys shut while a run is on.
  - Health regeneration watches the player's Health and restores it (`actors.restore_av`).
  - A power-up drops where the zombie fell (`refs.position`), a static with a coloured
    light. One-Hit Kills is a `combat.on_pre_damage` hook.
  - The building is spread over frames (a coroutine), as a call has a fuel budget.
  - Everything you use works by standing near it and pressing the game's own Activate
    control (`input.control_state("Activate")`, E unless you rebound it): the player's
    position from `movement-tick` and a HUD prompt (`hud_overlay`). No activator form is
    needed.
  - The quick melee is a mod action on C (`input.register_action`, rebindable). It plays a
    keyframed motion on the first-person weapon (`viewmodel.play_motion`, the keys in
    `layout.luau`: `BASH_RIFLE`, `BASH_PISTOL`), and asks the engine for one blow of the
    player's own melee swing timed to its peak (`combat.melee_strike` with `delay`), with
    a swing sound and a camera kick on impact.

Engine fixes made for it:

- spawned-reference ids in `actors`, `inventory`, `refs` and `script.call` (#8461)
- references drawn and solid in a Zero-ESP interior (#8463)
- HUD text `align` (#8467)
- created statics no longer fall (#8470)
- released references take their collision with them (#8647)

API added for it (0.3.1):

- `game-controls.state` (Luau `input.control_state`): a game control through the
  player's bindings (#8650)
- `player-melee.strike` (Luau `combat.melee_strike`): one melee blow from the player
  through the engine's swing (#8651)
- `viewmodel.play-motion` (Luau `viewmodel.play_motion`): a keyframed motion on the
  first-person weapon and arms (#8654)
- `ai-pursuit.set-approach` (Luau `ai.set_approach`): attackers spread round their
  target (#8668)
- `game-controls.set-blocked` (Luau `input.set_control_blocked`): a game control held
  shut until let go (#8669)
- `player-barrier` (Luau `player_barrier.set_wall`): walls only the player is stopped by
  (#8670)
- `player-weapons.swap-to` (Luau `player_weapons.swap_to`): the hotkeys' weapon swap
  (#8671)
- Luau `refs` (the 0.1 WIT interface, never bound for Luau before): where a reference
  stands (#8681)
