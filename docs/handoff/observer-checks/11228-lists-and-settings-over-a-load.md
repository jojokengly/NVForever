# What of a script's session edits does a load during play keep, and what does an older save do to a list?

Priority: P3
Needs: the original with xNVSE, JIP LN and lStewieAl's or LU's leveled-list functions; the
console; two saves made in one run of the game, unattended; text output is enough.
Spec: #11228, [ext-save.md](../../spec-notes/ext-save.md) §5

NVForever now keeps game settings, leveled lists, form lists and base containers over a load
during play [documented: not savebaked, so kept for the session; not measured over a load within one run]. Each
entry a mod adds under GetGameRestarted is there once [hypothesis]. An edited list follows the
loaded save for the additions that are saved (AddFormToFormList, AddItemToLeveledList) [design].

In one run of the game, never closing it, with a form list, a leveled item list and a game
setting of a test plugin. Print the setting, each list's count and each of its entries after every step:

1. Save A.
2. `AddFormToFormList` form X and `AddItemToLeveledList` item X. Save B.
3. `ListAddForm` form Y, `LeveledListAddForm` item Y, `SetNumericGameSetting`, `BaseAddItem`.
4. Load B, then A, then B again.
5. Remove X from both lists (`ListRemoveForm`, `LeveledListRemoveForm`), then load B.
6. Close the game, start it, load B.

Report:

- Are Y, the setting and the container's item there after each load of step 4, and how many
  times? (NVForever: once, after each; gone after step 6.)
- Is X in the lists after loading A, which was made before it? (NVForever: no.)
- How many X are there after loading B the second time: one or two? (NVForever: one.)
- After step 5, is X back? (NVForever: yes, once.)
- With a script that adds Y under `GetGameRestarted`: how many Y after two loads?
  (NVForever: one.)
- Do `SetNthPerkEntryValue1`, `SetNthEffectTraitNumeric` and `SetPackageFlag`, made before
  step 1, still read back after each load of step 4? (NVForever: yes [hypothesis].)
- Does a keyword (`AssignKeyword`), `SetZoneMinLevel` and `SetContainerRespawns` last over
  the loads of step 4? (NVForever: yes [hypothesis].)

**Partial answer, 2027-01-01** [observed: the original with the extenders, one run and then
a restart; #11228's comment of that day; the game's own lists]. Y, the setting, the
container's item, its respawn flag and the keyword: there once after each load, gone after
step 6. X: not there after loading A, one after loading B. **After step 5 X is back, once in
each list**, and NVForever does the same now. `GetGameRestarted` is true once in a run.

Still open, and all that is left to do (P3):

- `SetZoneMinLevel` over a load: no extender in that copy has it.
- Step 5 for an actor list (`AddCreatureToLeveledList`, then `LeveledListRemoveForm`).
