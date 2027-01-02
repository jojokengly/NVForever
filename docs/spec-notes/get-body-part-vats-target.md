# GetBodyPartVATSTarget

[design] Read VATS target names from the calling actor by body-part type. Check missing parts, out-of-range indices and a placed non-actor.

[observed: 2026-12-28, FNV 1.4.0.525, xNVSE 6.4.9, JIP LN 57.30]
Isolated staging with the ten official masters in catalog order. Emit
[the catalog](../../tools/capture/nvse/catalogs/rm_get_body_part_vats_target.json) with
`harness.py emit`, enter GSDocMitchellHouse from the main menu and run
the emitted steps with console logging. The console reached `PROBE_DONE`.

```text
PROBE|rm_get_body_part_vats_target|zero=Bip01 Spine2|head=Bip01 Head|two=|arm=Bip01 L Forearm
PROBE|rm_get_body_part_vats_target|prop=|negative=|large=
```

[design] The input is a part type on the calling actor. Use the winning BPNT target, distinct from the part node BPNN. A missing target yields empty text. The process exited with an access violation after the console marker.

[design] Resolve the actor behind a leveled reference before checking its kind. Reject non-actors. Follow creature PNAM, otherwise match the NPC skeleton. As in CombatData::body_parts_for, reserve the player body data (engine form 0x1C) for the player.

[hypothesis] The lowest eligible matching record supplies the target. The live probe does not distinguish shared skeletons, leveled actors or creature overrides.
