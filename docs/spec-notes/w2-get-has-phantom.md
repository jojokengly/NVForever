# GetHasPhantom

[observed: 2026-12-29, Fallout: New Vegas 1.4.0.525, xNVSE 6.4.9,
JIP LN NVSE 57.30, JohnnyGuitarNVSE 5.28, ShowOffNVSE Plugin 1.84, ten official masters in catalog order]
Isolated game-loop callback with a compiled function. The capture used a file
sink for the catalog's console line. Unprefixed calls inherit callback context.
Check box type and phantom status, two loaded characters, then presence and status of a static reference.

```text
PROBE|shapes|1,0,1,1,1,0|
```

[documented: GECK wiki GetHasPhantom] Always returns 1 when called on an actor.
[observed] The box alone was insufficient. Both loaded actors (`Player` and
`DocMitchellRef`) were positive, agreeing with the 2026-11-25 run (`ph=1,1`)
against the earlier 2026-11-09 run that read 0 for Doc Mitchell. A separate
uninitialized reference call stopped with a null reference script error before
printing. It established no numeric result.
[decision] Return 1 whenever `is_actor(g, r)` holds in `nvse_jip13`, and
otherwise fall back to `view.phantom` from the engine physics view.
[hypothesis] Behavior on an unloaded actor was not probed and returns 1 via
`is_actor`. Non-character model phantoms remain unverified; do not infer them
from a trigger flag or from a reference's base record type.
