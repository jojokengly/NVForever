# Mojave-mon: Catch, Fly & Battle in the Mojave

A 100% **Zero-ESP** Code Mods `0.2` Luau showcase mod with original procedural PBR `.glb` creatures and procedural `.wav` sound effects — no `.esp`, no `.esm` edits, and zero native DLLs.

## Features

1. **Wild `Sparkgecko` Encounter & Capture (`[G]`):**
   - Spawns a wild golden-yellow `Sparkgecko Lv.12 [Electric]` in Goodsprings with cyan electric spark particles and a live world-to-screen nameplate + HP bar.
   - Press **`G`** to throw a **`Mojave Ball`**, trigger a sparkle capture burst + chime, add `Sparkgecko` to your Party HUD, and advance the Zero-ESP Pip-Boy quest **`Mojave-mon: Mojave League`**.
2. **Flyable `Ignisaur` Flame Drake (`[F]` / `[B]`):**
   - Spawns an articulated Charizard-inspired flame drake (`VtolAircraft` vehicle) with flapping teal-lined `left_wing` & `right_wing` nodes (`vehicles.set_part_transform`), a flickering tail-flame particle emitter, and warm orange dynamic light.
   - Press **`F`** to mount `Ignisaur` and soar over Goodsprings (`W/A/S/D` fly, `Space` climb, `C` descend, `B` launch a Fireball, `F` dismount) with a live 2D Flight HUD (`ALT` & `SPD`).
3. **NPC Trainer Battle vs `Ace Trainer Rex` & `Cactosaur` (`[T]` or `[E]`):**
   - Spawns Zero-ESP NPC **`Ace Trainer Rex`** with a floating `"!"` Trainer badge and his spiked emerald desert dino **`Cactosaur Lv.14 [Grass]`**.
   - Talk to Rex (`[E]`) or press **`T`** to enter a live 4-move 2D **Mojave-mon Trainer Battle** (`[1] Flamethrower`, `[2] Thunderbolt`, `[3] Wing Slash`, `[4] Mojave Ball`) with super-effective fire beam VFX, live HP bars, and the **Goodsprings Ember Badge** buff.
4. **Mojave-mon PC Box (`[P]`):**
   - Opens a RobCo Terminal showing your caught party roster, earned badges, and a full party heal option.
5. **Clean Hot-Reload:**
   - Running `codemod reload mojave-mon` in the console cleanly tears down every creature, vehicle, NPC, particle emitter, light, camera layer, and HUD element.

## Controls & Console Commands

| Key / Command | Action |
| --- | --- |
| `F6` / `Mmon_Setup` | Summon wild `Sparkgecko`, `Ignisaur`, and `Ace Trainer Rex` in Goodsprings |
| `G` / `Mmon_Catch` | Throw a `Mojave Ball` to catch wild `Sparkgecko` |
| `F` / `Mmon_Fly` | Mount / dismount flyable `Ignisaur` (`W/A/S/D`, `Space` climb, `C` descend) |
| `B` / `Mmon_Fireball` | Launch a glowing Fireball while flying `Ignisaur` |
| `T` / `Mmon_Battle` | Start / exit Trainer Battle vs `Ace Trainer Rex` & `Cactosaur` |
| `1`–`4` / `Mmon_Attack1` | Execute battle moves (`[1] Flamethrower` is 2× Super Effective!) |
| `P` / `Mmon_PcBox` | Open the RobCo `Mojave-mon PC Box` terminal |
| `codemod reload mojave-mon` | Cleanly unload and reload the mod |

## Running

```text
nvforever --data "<Fallout New Vegas Data>" --plugins FalloutNV.esm --play --cell Goodsprings --codemod examples/codemods/mojave-mon
```
