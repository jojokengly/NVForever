# SMP physics (NV SMP Physics, native)

NV SMP Physics: the cloth and hair physics of the NV SMP Physics plugin
(an xNVSE DLL built on FSMP and Bullet [documented: its README]), rebuilt in the engine. NVForever loads no DLLs.
Sources: the plugin's README [documented: github.com/Balebandro/NV-SMP-Physics,
README.md, read 2026-11-14; its `src/` was not opened], its shipped INI [observed:
the NV SMP 1.0 download], its Nexus page (newvegas/mods/100482), and the
Vanilla Outfits for Skinned Mesh Physics pack by Zombocrom (newvegas/mods/100489, 80
NIFs, 79 XMLs) [observed]. The DLL and its .pdb were not opened. The code:
`engine/nvforever/src/smp_physics/`, `engine/nvf-assets/src/actor.rs` (`SmpExtra`,
`SmpCandidate`).

## Sources, with their quoted text

Every `[documented]` tag below cites one of these (the README's section titles are the
ones named in the tags; the INI is the one the NV SMP 1.0 download ships, read 2026-11-14):

| Source | Version | What it documents |
|---|---|---|
| NV SMP Physics README, github.com/Balebandro/NV-SMP-Physics (`README.md`) | the repository's main branch, read once | the SMP Bones list, the item's own bones, virtual legs, the ground plane |
| `nvse/plugins/NVSMPPhysics.ini` | NV SMP 1.0 download | the settings and what they do |
| Nexus page newvegas/mods/100482 (NV SMP Physics) and 100489 (Vanilla Outfits for Skinned Mesh Physics, Zombocrom) | as read once | proxies are collisions; which outfits come as SMP |

Quoted from the INI: "Wind strength at the windiest weather, compared with 9.8 for
gravity (FSMP's wind strength)." (`fWindStrength`); "Actors farther than this keep their
physics but without collision (the expensive part). The player always collides."
(`fCollisionDistance`); "Most actors with collision at once, nearest first; the others
keep their physics without collision." (`iMaxActors`); "Turning faster than fResetAngle
per second starts the physics over in its rest pose, as a teleport does." (`bUnclampedResets`). NVForever applies this reset always and does not read the `bUnclampedResets` key [design].

## 1. What an SMP item carries

- A string extra data `HDT Skinned Mesh Physics Object` naming its physics XML, a
  Data path (`Meshes\armor\legion\legionveteran_smp.xml`) [documented: README "How it
  works" 1; observed: on every shape of the pack's 80 NIFs]. Read from the shape, else
  from the file's root node [hypothesis: Skyrim items carry it on the root].
- A string extra data `SMP Bones` on each skinned shape: `name|parent;name|parent;...`
  in skin-instance order; the parent is empty for a bone the skeleton has
  [documented: README "The item's own bones"]. Long lists go on in `SMP Bones 2`,
  `SMP Bones 3` [observed: 20 and 1 of the pack's NIFs]; they are read in order and
  joined.
- The item's bones as nodes in the file, skin slots pointing at them [observed: 306
  `SMP ...` nodes in the pack]. The original game points slots the skeleton lacks at
  the skeleton root and drops the nodes [documented: README], so the plugin makes the
  bones itself at their bind pose against the body, carried on their parent. NVForever
  does the same [design]: each made bone rests where the inverse of its skin bind pose puts it,
  on its `SMP Bones` parent (a skin slot, else the skeleton node of that name, else the
  root).
- `SMP Proxy:<shape>` shapes: collision proxies [documented: Nexus page, "proxies,
  which are collisions"; observed: their names in the pack]. They are not drawn.

## 2. The XML

FSMP's format [observed: the pack]: `<system>` holding `<bone name template>` (a bone
with no template and no mass is animation driven), `<bone-default name [extends]>`
templates (mass, inertia, linearDamping, angularDamping, friction, restitution,
wind-factor), `<generic-constraint bodyA bodyB template>` (inside `<constraint-group>`
or not) with `<generic-constraint-default>` templates (frameInA/frameInB,
linear/angular lower and upper limits, stiffness, damping, non-Hookean stiffness and
damping), `<per-vertex-shape>` and `<per-triangle-shape>` (margin, penetration, tag,
no-collide-with-tag, weight-threshold bone), and NV SMP's `<nv-virtual-legs fit scale>`
[documented: README "Virtual legs"]. Names match case-insensitively [documented:
README]. Unknown elements are counted and logged.

## 3. The solver [design]

Not FSMP's Bullet rigid bodies: a position-based solver of our own on the same data.

- A bone with mass is a simulated point; one without follows its parent at rest
  (anchors), and skeleton bones follow the animation.
- Per step: speed kept `(1 - linearDamping)` per second [documented: Bullet's linear
  damping, its public API docs], gravity 9.81 m/s² at 70 units per metre times
  `fGravityScale`, wind; springs; then `iSolverIterations` passes of the constraints and
  collisions.
- A constraint with no linear freedom (warp, link: lower = upper = 0) holds `bodyA` at
  its rest distance from `bodyB`, its direction within the widest x/y angular limit of
  its rest direction in `bodyB`'s frame, and pulls it back with the mean angular
  stiffness. For a simulated `bodyB` the frame is `bodyB` unswung (its parent's turn
  times its rest turn), so the stiffness and limits act as the swing of the joint above.
- A constraint with linear freedom (weft) keeps the bodies within the widest linear
  limit of their rest distance, pulled toward it with the mean linear stiffness.
- A link's pull per unit of offset is `4 × stiffness ÷ the moving bone's mass` per second squared (`SPRING_SCALE` in `solver.rs`) [tuned by eye]. A bone's turn is
  its rest direction to its first child turned onto the current one.
- A frame takes `ceil(dt × iMinFps)` steps, at most `iMaxSubSteps`; a longer frame's
  rest is dropped [documented: INI comments]. The driven bones move smoothly between
  the last frame's pose and this one's over the steps.
- A system whose point gets farther than 6 rest lengths from its parent, or not finite,
  starts over at rest.
- Only actors within `fCollisionDistance` of the camera whose sphere (64 units above the
  root, radius 100, times the actor's scale) is in the view are simulated. The others'
  cloth holds its last pose on the actor, as in photo mode, and goes on from there when
  they come back [design: for the cost of a Strip crowd; NV
  SMP's INI keeps physics without collision beyond that range, so a far actor's cloth
  may differ from the original's, which is not checked against the original game. Here
  `fCollisionDistance` is also this range, so 0 holds all cloth; `iMaxActors` 0 leaves
  no actor colliding, the player included, which the INI's "The player always collides"
  does not say [design]].
- The systems step in parallel, one task each; what a step reads (the driven pose, the
  body capsules, the garments under a poncho) is gathered first and the bones are
  written back after, so the result is the same as stepping them one by one.

## 4. Collision

- Body: capsules on the skeleton (pelvis to neck, neck, thighs, calves, upper and lower
  arms) and a sphere for the skull [design: radii fitted by eye to the vanilla body]. A bone resting closer to a capsule than its size is held no
  closer than it rests, and the others get the whole capsule, so the rest pose starts
  clear [design]. `nv-virtual-legs`' scale scales the leg capsules
  [documented: README; the README fits the radii to a named shape, here fixed]. The
  XML's per-triangle proxies are not used. A bone collides with the body unless its
  per-vertex shape has `no-collide-with-tag body`; its radius is that shape's margin
  (1 when none names it).
- Ground: a plane at the actor's feet (its root's height) [documented: README
  "Ground": flat at the feet, approximate on slopes]; off with `bGround=0` or a shape's
  `no-collide-with-tag ground`.
- Only the `iMaxActors` actors nearest the camera within `fCollisionDistance` collide;
  the others keep their physics without collision [documented: INI comments]; here those
  past the range hold still (§3). The player is nearest the camera.
- Not built: cloth against cloth, impact sounds (`<impact-sound>`), the jitter filter.

## 5. Settings: `NVSMPPhysics.ini`

Read from the load order's `nvse\plugins\NVSMPPhysics.ini`, else the shipped values:
`bEnabled`, `fCollisionDistance` 1500, `iMaxActors` 10, `iMinFps` 100, `iMaxSubSteps` 4,
`iSolverIterations` 10, `fGravityScale` 1, `fResetAngle` 120, `bWind` 1, `fWindStrength`
0.08, `bWindInInteriors` 0, `bCollisions`, `bGround` [observed: the shipped INI].

- Wind: the weather's wind as the trees get it (`tree::wind_vector`: WTHR wind speed,
  none indoors) times `fWindStrength / 9.8` of gravity [documented: INI "compared with
  9.8 for gravity"], with a slow gust [design], times each bone's `wind-factor` divided
  by its mass (at least 0.05) [hypothesis: FSMP runs on Bullet, which takes forces per
  body; neither NV SMP's README nor FSMP's wiki says]. At the shipped 0.08 a weather's
  wind barely moves cloth (a clear windy weather, wind speed 50 of 255 [hypothesis: remembered from the weather record, not rechecked]; a 0.25-mass
  duster bone gets about 1/150 of gravity there); a stronger wind is the INI's (or the
  plugin's F7 menu's) to set. With no `fWindStrength` in the load order NVForever uses
  1, a design choice over the plugin's documented 0.08 [design]; an INI
  that sets it still wins.
  `bWindInInteriors` is not built (indoors is calm).
- Resets: an actor whose root moves more than 150 units in a frame (a teleport) or
  turns faster than `fResetAngle` degrees a second starts over in its rest pose
  [documented: INI comment; the distance is design].
- Not built: the F7 menu, the collision threads.

## 6. The generator (items with no SMP data)

Design decision: CKR's hair and Qwib's accessories come with no
physics bones [observed: the CKR hair NIFs are rigid NiTriShapes with no skin; Qwib's
poncho is skinned to the body's bones only], so their chains are generated at load time
from the player's own meshes; nothing derived is kept or shipped. No SMP tool's code is
used.

- CKR's hair (rigid hair-shader shapes under `meshes\bale\hair\` [observed: `fnvtool
  bsa list` of CharacterKitRemake-Hair.bsa]; the vanilla hair has no SMP data and stays
  rigid, as with the plugin): vertices more than 5 units below the
  head bone's bind height swing; the crown keeps its shape. 10 sectors around the
  hair's vertical axis; each reaching at least 6 units down gets a chain (links every
  ~4 units, at most 6), the shape is skinned to it with a 4-unit fade, and the links of
  neighbouring sectors are tied by springs [tuned by eye].
- Qwib's poncho (`meshes\qwib\poncho\`): the lower 55% of its height swings from
  `Bip01 Spine2`, apart from what is weighted to the arms, neck and head; 12 sectors,
  links every ~5 units. The bandana, bags and hats keep their shape [design].

## 7. Co-op

Every machine simulates the actors it draws; nothing of the physics is sent. A guest's
copy of the host's player and of NPCs moves by the replicated animation and its cloth
follows locally [design: the README's plugin is per game too].
