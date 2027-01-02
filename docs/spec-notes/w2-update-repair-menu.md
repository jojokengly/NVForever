# UpdateRepairMenu

[observed: 2026-12-29, Fallout: New Vegas 1.4.0.525, xNVSE 6.4.9,
JIP LN NVSE 57.30, JohnnyGuitarNVSE 5.28, ten official masters in catalog order]
Isolated game-loop callback with a compiled function. The capture used a file
sink for the catalog's console line. Unprefixed calls inherit callback context.
Record the active menu and return value of a refresh with the repair menu closed.

```text
PROBE|repair|0,0|
```

[observed] The closed-menu call returned zero. No open-menu effect
was established in the original game.
[decision] PipRepair caches an offer. Re-evaluate it before handling input
when the script refresh count changes. Keep the same selected inventory
unit and refresh its donors, skill and settings. Close on loss of the
target or last eligible donor. Do not open a menu on a refresh.
[hypothesis] These invalidation rules are NVForever policy pending a
controlled open-menu comparison.
