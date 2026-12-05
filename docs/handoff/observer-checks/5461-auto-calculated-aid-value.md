# What is an auto-calculated ingestible (Sunset Sarsaparilla) worth?

Priority: P3
Needs: any save; the console; a person at the keyboard (the Pip-Boy and a barter menu)
Spec: #5461 (docs/spec-notes/aid-items.md §1, `crates/fnv-sim/src/forms.rs` `aid_value`)

Ours since #5461: an ingestible whose `ENIT` No Auto-Calc bit is clear is worth the number
of its effects, as the GECK wiki's Ingestible page says of the Auto-Calculate box.
Sunset Sarsaparilla (`SSBottleFull` 0x00103B1E, value field 0, 3 effects) is worth 3,
Irradiated Sunset Sarsaparilla (0x00143FEB) 4, Tremble (0x00167477) 5. Before, they showed
`--` (value 0). [documented: GECK wiki Ingestible; hypothesis: that the box is the cleared
bit, and that the effect count is what the original shows and pays]

In the original, `player.AddItem 00103B1E 1`, `player.AddItem 00143FEB 1` and
`player.AddItem 00167477 1`, then open the Pip-Boy's Aid list. Report:

- the VAL each shows (and the Barter skill the player has, `player.GetAV Barter`);
- with a script extender installed, its value function on each base form (0x00103B1E,
  0x00143FEB, 0x00167477), noting which function was used: the GECK wiki's Ingestible page
  says the extender's `GetValue` gives no value for ingestibles, so a blank there is
  expected;
- what a merchant (Chet in Goodsprings) offers and asks for one Sunset Sarsaparilla.
