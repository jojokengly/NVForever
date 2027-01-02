# SpawnTracingProjectile

[observed: 2026-12-29, Fallout: New Vegas 1.4.0.525, xNVSE 6.4.9,
JIP LN NVSE 57.30, JohnnyGuitarNVSE 5.28, ShowOffNVSE Plugin 1.84, ten official masters in catalog order]
Isolated game-loop callback with a compiled function. The capture used a file
sink for the catalog's console line. Unprefixed calls inherit callback context.
Capture the returned reference for a non-projectile caller and invalid base kind with both optional flags off.

```text
PROBE|proj|00000000|
```

[documented: schemas/script/functions.json] The caller is a projectile
reference. Arguments are the base to spawn, an optional gravity switch
and an optional copy-data switch.
[observed] This combined invalid control returned null.
[hypothesis] This control cannot isolate the cause or establish valid
projectile motion, and weapon fire is not a bare projectile spawn.
[design] Keep the function a stub until a live source projectile and
valid base can be paired, the returned reference tracked, and copy and
gravity effects measured independently.
