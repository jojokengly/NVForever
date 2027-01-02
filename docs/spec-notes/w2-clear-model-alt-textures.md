# ClearModelAltTextures

[observed: 2026-12-29, Fallout: New Vegas 1.4.0.525, xNVSE 6.4.9,
JIP LN NVSE 57.30, JohnnyGuitarNVSE 5.28, ShowOffNVSE Plugin 1.84, ten official masters in catalog order]
Isolated game-loop callback with a compiled function. The capture used a file
sink for the catalog's console line. Unprefixed calls inherit callback context.
Install a weapon texture override, measure the list, try model clear, measure again, then try indexed removal and another model clear.

```text
PROBE|modelclear|1,1,0,1,1,0|
```

[observed] The list survived model clear and indexed removal succeeded.
No positive general-model fixture was established.
[hypothesis] Clearing the existing weapon override map in the generic
command would destroy state the original retained.
[design] Keep the function a stub and probe a non-weapon model with an
independently observable alternate texture before choosing a model slot.
