# What does Mr. House's penthouse screen show when it is hit?

Priority: P3
Needs: a save in the Lucky 38 penthouse with a gun and a melee weapon, screenshots or video, audio
Spec: #10555, docs/spec-notes/actor-flags.md §11

NVForever shows the weapon's glass impact, with its sound and no blood [design: the owner
asked for sparks or broken glass]. The screens' records give an organic impact material, so
the original may show blood [hypothesis].

1. Shoot the screen (Lucky38MrHouseREF, 0x001264C5) and hit it with a melee weapon.
2. Do the same to Yes Man's screen (YesManMainframeREF, 0x0016A21E) once it is there.
3. If the save allows it, hit Mr. House in his opened chamber (NVCRMrHouse01REF).

Report for each: blood, sparks, glass or nothing at the point hit; the sound; and whether
the wall behind is stained.

**Partly answered** [observed: `p167_monitor_hits_10555`, `p167b_monitor_shots_10555`,
2026-12-29, first person, still pictures]:

- **Melee, both screens: no blood, no sparks, no broken glass**, and no stain, in the
  pictures after each blow. A combat knife and a super sledge, three blows each per screen, from
  85 to 130 units. All twelve counted as a hit on the screen, and its health stayed at 50 of
  50. In the pictures looked at closely, the face went off Yes Man's screen about when the blow
  landed, with either weapon, and stayed on Mr. House's; why is not known.
- **9mm pistol: a shot does not count as a hit on the screen.** Eight shots at each, from 146
  and 244 units with the screen under the crosshair, each used one round: no hit was
  registered and the health did not change. The same shots at a person hit four times of four.
- Not known: what a shot shows where it lands (the pictures were taken about 7 s after it), the
  sound of either, and step 3.
