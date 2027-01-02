# GetVATSTargets

[observed: 2026-12-29, Fallout: New Vegas 1.4.0.525, xNVSE 6.4.9,
JIP LN NVSE 57.30, JohnnyGuitarNVSE 5.28, ten official masters in catalog order]
Isolated game-loop callback with a compiled function. The capture used a file
sink for the catalog's console line. Unprefixed calls inherit callback context.
Check VATS mode and the size of the target array outside selection.

```text
PROBE|vats|0,-1|
```

[documented: GECK wiki GetVATSTargets] Returns an array of all targetable references in the current VATS mode.
[observed] The inactive result is a null array.
[decision] During classic target selection publish the existing ordered
candidate list to scripts. Only actors and objects have reference IDs.
Drop projectile handles and clear the list outside classic selection.
[hypothesis] Selection order and phase boundaries are engine policy.
The positive case is tested in NVForever, unverified in the original.
