# How fast does the player move with a weapon out where #5027's capture did not look?

Priority: P2
Needs: the `nvfdoc` save (a new character in Doc Mitchell's house); unattended, as the
capture job `mv_weapon_speeds`; about 3 minutes
Spec: #5027 (docs/spec-notes/physics.md §6.1 and §6.3; `engine/nvf-play/src/player.rs`
`WeaponPace`, `weapon_back_share`, `WEAPON_BACK_RUN_SHARE`, `direction_speed_share`;
`engine/nvf-play/src/combat.rs` `weapon_pace`)

Ours since #5027: with a weapon out, forward at 1 / `fMoveNoWeaponMult`, and 0.9 of that
for a two-handed weapon, walking and running; walking back at the stance's own share;
sideways at 0.72 of the speed with nothing out [observed fit: forward walking and running,
walking back and walking sideways with the 9mm Pistol, the Varmint Rifle and the fists,
physics.md §6.3]. Not measured in the original [hypothesis]:

- running back with a weapon out (ours: 0.91 of the forward run, the running clips' ratio;
  284.6 with the pistol out) and running sideways (ours: 0.72, 247.7);
- any diagonal (ours: between its two directions by how much of each it is);
- the other weapon types, `1hm`, `2hm`, `2ha`, `2hh`, `2hl` and `1gt` (ours: walking back
  as the measured stance with the same walking clips, `weapon_back_share`);
- sneaking with a weapon out (ours: the standing speed × 0.575);
- a crippled leg with nothing out (ours: 0.85 of the speed), and why the original's walk
  with a crippled leg and the pistol out (86.6) is faster than the pistol's own walk (ours:
  73.8).

Add these stretches to `weapon_speeds()` in `tools/capture/jobs/make_movement_jobs.py`,
write the job file again with that script, and run it as #5027 says
(`python tools/capture/capture_run.py --game <Fallout New Vegas> --save nvfdoc
tools/capture/jobs/mv_weapon_speeds.steps.json -o <private>/run.json`):

- running back and running right, with nothing out, the 9mm Pistol, the Varmint Rifle and
  the fists;
- walking forward-right and back-right, with nothing out and with the pistol;
- walking and running forward with nothing out and the left leg crippled;
- walking forward, back and right and running forward with one weapon of each other
  animation type (WEAP DNAM Animation Type);
- sneaking forward with the pistol out.

Report each stretch's speed in units a second, as physics.md §6.3's table has them.
