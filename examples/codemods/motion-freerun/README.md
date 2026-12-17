# Motion Freerun (Code Mods API 0.4 example)

Shows the parts of API 0.4 a mod needs to own the player's movement and body:

- `movement-control.claim-full-movement`: the mod moves the player whole, height too,
  grounded or not; the engine slides the capsule along what it meets and adds no gravity
  or jump of its own (docs/design/code-mods-0.4-animation.md §32).
- `box-queries`: the mod finds the ground under the player with a box sweep (§33).
- `greybox`: a pillar with collision, built ahead of the start (§34).
- `first-person`: the posed body is drawn in first person in place of the arms rig, and
  the camera is at the mod's eye (§35).

What it does: the player walks by the keys; once, on its first second in the world, the
mod lifts them 100 units, holds them in the air for a second, and lowers them to the
ground slowly enough that the fall does them no damage.

Build:

```
cargo build --release --target wasm32-wasip2
copy target\wasm32-wasip2\release\motion_freerun.wasm mod.wasm
```

Then run the game with `--codemod <this folder>` (smoke: `codemod-motion-freerun`).
