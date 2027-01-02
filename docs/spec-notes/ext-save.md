# Spec note: extender data in saves

Covers what of the extender's state outlives a save and load: string and array variables,
event registrations, queued calls, and the other changes the pages call "savebaked" or
not. The original keeps the extender's part in a co-save file beside the save
[observed: owner-review.md, `capture_run.py` backs up the save's `.nvse` file;
documented: Introduction to NVSE arrays, "saved in an NVSE cosave"].

Filled for task G4 of the extender plan ([extender-core-tasks.md](../handoff/extender-core-tasks.md))
from the GECK wiki export. Everything the pages state is tagged `[documented: <page>]`;
what they leave out is **open (to observe)**. The co-save's file format is not
documented anywhere in the export and is out of scope here: NVForever saves its own way
(§5).

Behaviour is our own wording of the GECK wiki export (`C:\fnv-private\geckwiki\`,
private); no extender source, no opcode numbers or argument encodings (those come only
from a cited document or from compiling our own test scripts with xNVSE,
[extender-compat.md](../design/extender-compat.md) §4.1).

## 1. Words

- **Savebaked**: a change that, once made, is part of the save and comes back when the
  save is loaded. Script variables are savebaked the same way [documented: Category:
  Savebaked Functions].
- **Session**: from launching the game to closing it. A change that is not savebaked
  lasts until the session ends, through any number of loads [documented: Category:
  Savebaked Functions; GetGameRestarted].
- **GetGameRestarted**: true once per session per script (the first call in that script
  after launch), not again on loading or on a new game in the same session
  [documented: GetGameRestarted].
- **GetGameLoaded**: true once per script after each load: from the main menu, after
  death, from the pause menu; **not** after entering the game with CenterOnCell from the
  main menu. A second GetGameLoaded in the same script returns false [documented:
  GetGameLoaded]. Same "first call per script" rule for GetGameRestarted.

Mods re-create their session state in these two tests (handlers in GetGameRestarted,
timers in GetGameLoaded) [documented: SetEventHandler; Category: Savebaked Functions;
CallAfterSeconds], so NVForever's versions of both must be exact for extender mods to
work at all.

## 2. Saved: variables

- **Number and ref variables**: saved as in the base game (save-files.md, Layer 7).
- **array_var contents are savebaked**, in the co-save [documented: Introduction to NVSE
  arrays].
- **string_var contents**: the export has no String Variable page. By the array page's
  wording and the bloat warnings below, they are saved too [hypothesis]. Open (to
  observe): a capture that saves and reloads a set string.
- **Keys and values saved with an array**: everything an array holds (numbers, strings,
  forms, nested arrays) [documented: Introduction to NVSE arrays, "the contents"]. How a
  form inside an array is kept across a load-order change: open.

## 3. Freed or not: string and array lifetimes

What decides whether an unused string or array still sits in the save ("savebloat"):

- **Arrays, xNVSE 6 and later**: counted by references; an array no variable holds any
  more is destroyed, so assigning a new array to a variable frees the old one and
  Ar_Null is only needed for old NVSE versions [documented: Introduction to NVSE
  arrays].
- **Arrays, older NVSE**: arrays made in a user-defined function were freed when it
  ended (NVSE 4.6.2), arrays held by other scripts were not, and Ar_Null was needed to
  free them [documented: Ar Null]. The Ar Null page still says so; the newer page wins
  for xNVSE 6 [documented: both; the reconciliation is ours].
- **Strings**: not reliably freed with the script that made them, so they can bloat the
  save; all strings a mod made are freed when that mod is unloaded [documented: Sv
  Destruct]. In handlers and user-defined functions, xNVSE 6.0 and later clear strings
  and arrays at the end of the call; Sv_Destruct and Ar_Null are only needed for older
  versions [documented: SetEventHandler]. Whether xNVSE 6 frees strings elsewhere (an
  object script's string after the object unloads): open.
- **"Unloaded mod"** means a plugin no longer in the load order when a save is loaded
  [hypothesis: the page does not define it].

For NVForever this is mostly a size question: saved strings and arrays that nothing
refers to should not be written, which the xNVSE 6 rules already give.

## 4. Not saved

| State | Lifetime | Evidence |
|---|---|---|
| SetEventHandler registrations | the session; never saved | [documented: SetEventHandler] |
| SetEventHandlerAlt registrations | until the next load ("flushed on load") | [documented: SetEventHandlerAlt] |
| Queued calls: CallAfterSeconds, CallForSeconds, CallAfterFrames, CallWhile, CallWhen, CallWhilePerSeconds | dropped on every load | [documented: each page] |
| DisablePlayerControlsAlt / …AltEx | cleared on every load (unlike the base game's DisablePlayerControls) | [documented: DisablePlayerControlsAlt; DisablePlayerControlsAltEx] |
| SetModelPath, SetModelPathEx | not savebaked | [documented: each page] |
| SetDoorTeleport | the session | [documented: SetDoorTeleport] |
| ListAddForm, ListAddReference | not saved (AddFormToFormList is); `ListAddReference` appends on `-2` returning `old_len.saturating_sub(1)` (`m2=0` on a 1-element list), accepts `0` on empty / `0..len`, and rejects `-1`, `-3`, `999`, and duplicates (with `checkForDupes`) with `-1` without mutating; rejecting non-`FLST` targets with `-1` (accepting `TempCloneForm` clones of `FLST`) is [hypothesis] by analogy with `ListAddForm` (`w6d11_01` `bad=-1`) | [documented: ListAddForm; ListAddReference; observed: 2026-11-25, `GSDocMitchellHouse` (`0x00103DF9`), Fallout: New Vegas 1.4.0.525 + xNVSE 6.4.9 + JIP LN NVSE 57.30 (5730), 10 official base masters, read-only `PrintToConsole` probe `w6d11_02_listaddref_and_addformtoformlist_order` (`tools/capture/nvse/catalogs/wave6d11_lists_arrays_strings_aux_math.json`): `addRef(r0=0,m2=0,m1=-1,m3=-1,big=-1,dup=-1)|n1=2,base=2`; no DLL or source consulted] |
| TempCloneForm | the clone is not saved, but a ref variable holding it is, and points at nothing after a load | [documented: TempCloneForm] |

Savebaked, by contrast (Category: Savebaked Functions lists them): SetPermanent,
SetQuestItem, AddItemOwnership, AddItemHealthPercentOwner, ClearHotkey [documented:
each page's category]. The category is marked incomplete; a function not listed in
either way: open.

Event-related timing on load: OnStartCombat is not fired again for combat already
running in the save [documented: NVSE Event Handling]; LoadGame runs an extra time for
the missing-plugins warning [documented: NVSE Event Handling]; ext-events.md §2.

## 5. What NVForever does with this

- NVForever never writes into the game's save folder (`crates/fnv-install`,
  docs/design/install-layout.md); extender state goes into NVForever's own save, beside
  the base-game state (docs/design/save-load.md). The original `.nvse` co-save is not
  read [decision: install-layout.md; its format is undocumented in the export].
- The lifetimes in §4 are parity rules: handlers kept for the session, Alt handlers and
  queued calls dropped on load, and GetGameLoaded / GetGameRestarted firing exactly as
  §1 says.
- **Edits of the plugins' forms over a load** (#11202). A load during play, and the way back
  to the main menu, start a new process. What scripts changed in the plugins' forms goes with
  it, so it lasts until the game is closed, as in the original [documented: §1, "through any
  number of loads"]: the fields of weapons, ammo, armor, projectiles and the other forms
  (`Game::field_overrides`), ammo effect lists, and the actor, power armor and playable
  flags. It is not in the save, and a game started afresh does not have it. Left out, as at
  a load within one process: forms made while the game runs, arrays, and combat styles
  (combat-style-session.md). With other plugins than before nothing is taken over [design].
  `fnv_game::form_edits`, `nvf_play::session_edits`.
- **GetGameRestarted is true again in that new process.** The original loads a save in the
  game that is running, so the changed fields stay and GetGameRestarted does not come true
  again [documented: §1]. Here a load starts a new process, and that is the only reason a
  mod's block under GetGameRestarted runs a second time. It has to, because the mods' event
  handlers are not handed over. But a block that changes a field relative to its value
  (damage times 1.5) would make it grow with every load. Keeping the handed-over value
  through that run gives the original's result: the block ran once, at the launch
  [hypothesis: follows from the two documented rules, not measured with such a mod].
- So for a field that was handed over, a script run in which GetGameRestarted came true
  leaves the value from before that run; so do the Script Runner's restart files and the
  start menu's frames. Other fields take what the mod sets [design].
- **Only for a script that had its turn before the load** (#11256). The scripts
  GetGameRestarted was true for go to the new process with the edits. One that was not among
  them (a quest that starts later, an object's script reached only now) runs its block for
  the first time, so what it sets or adds stays, and is held from the next load on [design].
- **The session's other edits go the same way** (#11228, `fnv_game::run_edits`): game
  settings; leveled item and actor lists with their flags; form lists; base containers and
  container respawn flags; encounter zone edits; keywords; and the values scripts set on
  placed references and terminals (required faction rank, radius, radiation, password
  note). None of these functions is savebaked, so what they change lasts for the session
  (§1) [documented: Category: Savebaked Functions]. A game setting, ListAddForm's and
  LeveledListAddForm's entries, an item added to a base container, its respawn flag and a
  keyword are there, once each, after each of three loads in one run, and gone after the
  game is closed [observed 2027-01-01: the original, #11228]; the others are [hypothesis].
- **A list is handed over whole**, and the rule for fields above holds for each list: a run
  in which GetGameRestarted came true leaves it as it was. So a mod that adds an entry there
  has one entry after any number of loads, as in the original, where GetGameRestarted is
  true once in a run [observed 2027-01-01: #11228, false after 39 later loads]. An addition the mod makes
  later than that run (a queued call, a later frame) is not covered and comes twice.
- **Additions that are in the save stay the save's.** AddFormToFormList,
  AddItemToLeveledList, AddNPCToLeveledList and AddCreatureToLeveledList are saved
  (actor-list-additions.md for the last two); an edited list holds them too. The new
  process takes out those of the save the list was edited in and puts in those of the save
  that is loaded [observed 2027-01-01: the original, [#11228](https://github.com/Forever-Engine/NVForever/issues/11228):
  an addition is gone after loading a save from before it, and there once after loading its
  own save]. **One a script removed (ListRemoveForm, LeveledListRemoveForm) is back, once,
  when a save that holds it is loaded** [observed: the same run, a form list and a leveled
  item list]; the actor lists go the same way [hypothesis]. Without a load it stays out.
- A list that holds a form made while the game runs (TempCloneForm) is not handed over:
  that form is gone, and the mod's block makes both again [design].
- **Perks, magic items' effects and packages** (#11228, `fnv_game::record_edits`): a perk's
  level, flags and entry values (SetPerkLevel, SetPerkFlag, SetNthPerkEntryValue1 and 2), an
  effect's values and base effect (SetNthEffectTraitNumeric, SetNthEffectBase), a package's
  flags and target (SetPackageFlag, SetPackageTargetReference). Each record goes over whole,
  by the same rule as a list. These are the functions of that kind the two scanned mod lists
  use [observed: docs/handoff/modlist-function-counts.json]; that the original keeps them
  over a load during play is [hypothesis: not savebaked, not measured].
- **GetGameLoaded ends that** [design]. After a load it is true in the original too [documented:
  §1], and in the new process it comes true in the same run as GetGameRestarted. From there on
  the run sets fields and lists for good, as a mod does that sets a weapon's damage from a saved
  variable. An entry a mod adds to a list under it is added at every load, as in the original, where
  the block runs after every load too [hypothesis: follows from §1].
  What the run set before it, under GetGameRestarted, is put back first. Both in one
  statement (`if GetGameLoaded || GetGameRestarted`) count as GetGameLoaded, in either order.
  A limit: a run that asks GetGameLoaded, then GetGameRestarted in a later statement, and only
  after that sets a field for the load (both answers kept in variables first, or one block inside the
  other) still loses it.
- **Measured** in the original, one run and a restart (issue #11228, 2027-01-01) [observed]: list
  entries, a game setting, a container's item and respawn flag and a keyword that scripts changed stayed
  through every load, were gone once the game was closed and were in no save. GetGameRestarted was
  true at the first call and false after the 39 loads that followed. Weapon and ammo fields and
  a mod that multiplies a value were not in that run.
- **Co-op** [design]: no edits cross between a guest's own game and the host's world. A guest that
  joins through a load starts without those of its own game, and one that leaves, or loads
  a save, takes none of the host's world with it. Its own do not come back either. A join from
  inside a running game starts no process, so the guest's game keeps them while it is there.
- **The settings page's restart** (`pause::restart_prompt`) is a load or the way to the main menu,
  so the edits go with it too, though NVForever was started again on the player's word [design].
- **Game settings out of INI files** (`Tweaks\GameSettings`, `fnv_game::stewie_inis`) are handed
  over like those a script set: a file edited while the game runs counts once the game was
  closed, as in the original, which reads them at its start [hypothesis: not measured].
- **A limit**: actors already loaded in the save that have no leveled pick in it pick during the
  restore, before the lists are handed over, so from the plugins' own lists [design].
- **Still lost at a load during play** (#11228), none of it used in those two lists: entries
  added to or taken from a perk or an effect list (a perk with one is left out whole), a
  perk entry's form, function and text, a package's location, dialogue
  records, destruction data. The recipes scripts changed (crafting.md §1) are lost there too;
  one of the two lists sets a recipe's subcategory once [observed:
  docs/handoff/modlist-function-counts.json]. All of these are kept at a load within one
  process.

## 6. Open (to observe), collected

string_var contents across a save and load; forms inside saved arrays after a load-order
change; whether xNVSE 6 frees strings outside handlers and functions; what "unloaded
mod" means; functions in neither list of §4.

## 7. Observed across a save and load (2026-10-26)

The peer's save-set and save-read sets, one save made and loaded in the original game
(xNVSE 6.4.9, JIP 57.3, ShowOff 184) [observed]:

- Auxiliary variables and RefMaps with plain and `_` names keep their values; `*` names
  come back empty. The save was made at the end of one run of the game and read in the
  next (`tools/capture/jip_probes.py`, the comment over save-set: the run ends with the
  save, save-read runs on it), so this shows that `*` names are not in the save, and
  nothing of a load within one run. The original keeps them over that, see
  jip-variable-stores.md §1 [observed: p80b_temp_vars_after_load_9324]: NVForever keeps
  `*` names (`ExtStore::jip_temp`, never saved) over a load in the same session (#9324).
- A quest's script variable is kept (an ordinary save).
- DisablePlayerControlsAlt's locks are cleared by the load; vanilla DisablePlayerControls
  is kept. NVForever: the Alt locks are session state (`OtherState`), the vanilla ones
  saved.
- SetGameMainLoopCallback: runtime-compiled lambdas did not run after the load, flag 8 or
  not. NVForever keeps a function script's callback without flag 8 over a load
  (`Game::take_session`) [documented: flag 8 "auto-remove on load game"] and drops
  lambdas. A SetEventHandler registration is another matter: a loaded script's lambda is
  kept with it (ext-events.md §3, #10828).
- AssignKeyword's keywords on loaded plugin forms are kept over a load in the same session
  (`Session::keywords`) and are not in the save; a runtime clone's go [hypothesis, from how
  mods use it: Titans of the New West tags its armour once a run, in a MenuMode block under
  GetGameRestarted, and reads the tags all game]. Not observed in the original yet.
- Session setters are not in the save: SetSoundTraitNumeric, LU LeveledListAddForm and
  LeveledListRemoveForm, ShowOff RemoveFormFromLeveledList (though its page says
  savebaked), LNSetName, SetBaseKarma. The save was read in the next run of the game (see
  above), so this shows nothing of a load within one run. NVForever: a game started afresh
  has none of them; a load during play keeps them as §5 says.
