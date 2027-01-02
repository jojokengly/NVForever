# GetSoldItemInvRef

[design] Check the inactive sale context around an ordinary inventory change. Only a real accepted trade may supply the event reference.

[observed: 2026-12-28, FNV 1.4.0.525, xNVSE 6.4.9, JIP LN 57.30]
Isolated staging with the ten official masters in catalog order. Emit
[the catalog](../../tools/capture/nvse/catalogs/rm_get_sold_item_inv_ref.json) with
`harness.py emit`, enter GSDocMitchellHouse from the main menu and run
the emitted steps with console logging. The console reached `PROBE_DONE`.

```text
PROBE|rm_get_sold_item_inv_ref|before=00000000|added=00000000|removed=00000000
```

The console returned null outside barter, including around a normal inventory change. The process exited with an access violation after the console marker.

[design] The existing menu model records both directions of an accepted exchange. The menu calls Game::sold, which scopes the temporary reference to each OnSell dispatch and restores the previous context. No second dispatch is required.

[hypothesis] The destination inventory and base item identify the line. Mixed-condition stacks and a native sale callback still need a live barter fixture.
