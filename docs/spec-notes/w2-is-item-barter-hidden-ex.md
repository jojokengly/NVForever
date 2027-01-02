# IsItemBarterHiddenEx

[observed: 2026-12-29, Fallout: New Vegas 1.4.0.525, xNVSE 6.4.9,
JIP LN NVSE 57.30, JohnnyGuitarNVSE 5.28, ShowOffNVSE Plugin 1.84, ten official masters in catalog order]
Isolated game-loop callback with a compiled function. The capture used a file
sink for the catalog's console line. Unprefixed calls inherit callback context.
Sample the initial, global, vendor-specific and alternate vendor reads. Open barter and repeat before and after removing both flags.

```text
PROBE|hide|0,0,0,0,1053,0|
PROBE|during|1053,0,0,0,0|
```

[observed] The last two fields of the first line are the active menu
and vendor read. The next callback records the menu, global and vendor
reads, the vendor read after removal, and an invalid item-kind control.
No positive getter was observed even in the barter menu.
[hypothesis] The probe does not prove visual hiding or success of the
setter, and exposing the flags stored by the existing setter as the
getter would contradict these reads.
[design] Keep the function a stub and verify a visibly hidden tradable
item before generalizing.
