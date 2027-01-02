# UpdateCrosshairPrompt

[design] Each frame, `activate::find_target` selects the target and `reticle::draw` recomputes the prompt. A changed name or action makes the prompt unequal and redraws the text. An unchanged prompt keeps its text entities.

[observed: 2026-12-28, FNV 1.4.0.525, xNVSE 6.4.9, JIP LN 57.30 and JohnnyGuitar 5.28]
Isolated staging with the ten official masters in catalog order. Emit
[the catalog](../../tools/capture/nvse/catalogs/rm_update_crosshair_prompt.json) with
`harness.py emit`, enter GSDocMitchellHouse from the main menu and run
the emitted steps with console logging. The console reached `PROBE_DONE`.

```text
PROBE|rm_update_crosshair_prompt|first=0|second=0|before=00000000|after=00000000
```

[design] UpdateCrosshairPrompt increments the existing refresh counter and returns zero. The reticle needs no extra invalidation. An absent target stays absent. The probe measures return values with no target. It cannot establish visible redraw timing. The process exited with an access violation after the console marker.
