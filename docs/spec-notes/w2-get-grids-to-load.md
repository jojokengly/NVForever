# GetGridsToLoad

[observed: 2026-12-29, Fallout: New Vegas 1.4.0.525, xNVSE 6.4.9,
JIP LN NVSE 57.30, JohnnyGuitarNVSE 5.28, ShowOffNVSE Plugin 1.84, ten official masters in catalog order]
Isolated game-loop callback with a compiled function. The capture used a file
sink for the catalog's console line. Unprefixed calls inherit callback context.
Read the grid count before a session change, record setter success, compare both getters and restore the original count.

```text
PROBE|gridchange|5,1,7,7,5|
```

[decision] Read General/uGridsToLoad from the same session map as the INI
commands. Later loaded files win. The previous constant missed both loaded
overrides and writes. This query does not resize the streaming window.
[hypothesis] Fall back to the standard count of five for absent or malformed
unsigned settings. The live probe covers valid integer settings only.
