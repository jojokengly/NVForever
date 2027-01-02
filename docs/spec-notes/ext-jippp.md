# JIP PP LN's functions (2026-11-01, #1019)

The ten JIP PP LN functions, built in `crates/fnv-extender/src/nvse_jippp.rs`. Sources: the
GECK wiki export [documented: the page named], and probe set `jipppln` of
`tools/capture/jip_probes.py`, captured in the game (§3) [observed: jipppln, golden
`jip/jipppln.json`, private]. Rows not tagged `observed` are the wiki's, or NVForever's
own choice where the wiki says nothing.

## 1. Runtime node lists

JIP PP LN keeps, for each base form or reference, the list of its InsertNode and
AttachModel calls ("RuntimeNodes") [documented: HasRuntimeNode, CopyRuntimeNodes].
NVForever keeps the same list (`Game::jippp.nodes`): every InsertNode and AttachModel
call (`crate::nif_blocks`) adds its `"Target|Name"` spec, and removes it with modes 0 and
2 [documented: AttachFormModel's addOrRemove table; InsertNode's], with the plugin whose
script called. A spec without `|` is refused (0) and not kept. The scene mirror adds the
node with modes 1 and 3. Mode 2 takes the node out of the drawn models at once
(`Game::remove_runtime_insert`): what it stood above goes back under its parent, and a
node another entry still asks for, or one of the model's own, stays [design]. Mode 0
leaves the drawn models as they are until the 3D loads again.
A reference's InsertNode entries go into each of its drawn models that has the target
and lacks the node, each frame (`Game::insert_runtime_nodes`): a model drawn after the
call (a Script Runner file runs at a load before the player's 3D is told) and one drawn
anew (the player's body rebuilt) get them, once per drawn model [hypothesis: the list's
nodes are part of the 3D whenever it is built]. The frame's pass goes over the forms
whose 3D the mirror holds (and the player's equipped weapon), not over every list: a load
order can keep lists for thousands of forms, few of them drawn. Every form with a list is
watched from the frame after it gets one, so the engine tells its 3D when it is drawn
and the pass finds it then [design]. On the player one call goes into both
models, third and first person [hypothesis: B42 True Leaning inserts under `Camera1st`,
a node of the first-person skeleton only, and names no model; observed: its
`ln_B42Leaning.txt`].
A node a script takes out of a drawn model stays out of that model, though its entry
stays in the list: RemoveNifBlock's block with what is under it [hypothesis: what is
under it goes with it, and the list does not undo the removal], and the old name of
RenameNifBlock's [documented: RenameNifBlock changes the block's name,
nif-script-root-renames.md; hypothesis: the list does not undo the rename]. It goes in
again when that model is drawn anew (another identity, or its 3D forgotten) or
InsertNode is called for it again [hypothesis: the list is applied when the 3D is built
and by the call, not over a script's later change]. A model told without an identity
counts as the same one until its 3D is forgotten [design: nothing else tells the two
apart].

| Function | NVForever |
|---|---|
| HasRuntimeNode `object query [mode]` | 2 an AttachModel entry, 1 an InsertNode entry, of exactly that spec (case-sensitive); explicit 0 matches an inserted node's exact name (RHS after `\|`, stripping optional `^`, case-sensitive, not substrings, LHS, sparse target paths, or AttachModel); omitting `mode` or passing other values returns 0. Note: this differs from the GECK wiki's prose for mode 0 ("nodes that contain this path"), whose example queries part of the target path on `Player` after `InsertNode` mode 3; live JIP PP LN 57.54 returned 0 for target-path/substring queries on a base form (`m0` / `sp`) and also returned 0 when querying the new node's name on placed references (`Player` with `InsertNode` mode 1 and mode 3, plus a placed weapon ref: `pl=1/0/0`, `pl3=1/0/0`, `pr=0/0/0`), reconciling the 2026-11-01 `jipppln` capture, while NVForever answers from its per-`FormId` list [design: preserves existing NVForever per-FormId lookup] [documented; observed: 2026-12-28 JIP PP LN 57.54, probe `jippp_01_has_and_get_runtime_nodes` in `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`] |
| CopyRuntimeNodes `to from [mode]` | 0 replaces `to`'s list with a copy of `from`'s (safely removing replaced inserted nodes on drawn targets), 1 appends it, replaying copied inserted nodes onto drawn targets and equipped weapons; 1 when `to` is a form or reference [documented; hypothesis: an empty source succeeds]. A script of no plugin (the console, a runtime-compiled script) copies nothing and gives 0 [observed: jipppln] |
| ClearRuntimeNodes `object` | the calling plugin's entries dropped, the others kept; the number dropped [documented: "Nodes created by other mods are left intact", the `> 0` example]. A script of no plugin clears nothing and gives 0, even right after its own InsertNode [observed: jipppln]. Inserted nodes (including `^` parent helpers unwrapped safely via `SceneEdit::RemoveInserted` [design]) go from drawn references and equipped weapons at once; attached-model entries drop from the list without enrolling the per-reference `nif_attachments` producer |
| AttachFormModel `target form mode "node\|suffix"` | `form`'s model (MODL) stored canonically with its `[*suffix*]` prefix under `node` (the root without one), and `form`'s own entries copied after it with nested suffixes composed cleanly [design]; modes 1/3 add, 0/2 remove; mode 3 on a drawn reference emits legacy `SceneEdit::Attach` without enrolling the per-reference `nif_attachments` producer; 1 on success [documented]. Success is the form having a model; a remove gives 1 whether or not the entry was there [observed: jipppln, a second remove gives 1 again] |

The reference AttachModel producer applies suffixes to its own source nodes and
implements modes 0/1/2/3 with exact instance ownership
([nif-attachments](nif-attachments.md)). When `InsertNode` is recorded on the
base form of the player's currently equipped weapon, NVForever also replays that
base form's `InsertNode` entries onto the player's drawn models (`PLAYER_REF`,
both third and first person) immediately and on `Game::insert_runtime_nodes`
[design]. General base-form-wide replay (for non-equipped weapons or other base
forms), CopyRuntimeNodes/ClearRuntimeNodes attachment ownership, and
AttachFormModel removal/replay remain follow-ups; list operations alone do not
qualify drawing.

## 2. The rest

| Function | NVForever |
|---|---|
| GetActiveEffectsInfo `[filter] [temp]` | a list of string maps, one per active effect on the actor: Form, BaseEffect, Caster, MetaData (the effect's id), Magnitude, TimeLeft, Duration, Flags [documented]. Filter 1 enchantments, 2 spells, 3 ingestibles, or a base effect / magic item form; temp 0 permanent only (abilities, worn enchantments), 1 temporary only, 2 both (default) [documented]. `Flags` reads `ActiveEffect::flags` (reading `0` on the same tick immediately after `Player.CIOS` applied the aid effect and round-tripping `0->6` through `SetActiveEffectsInfo` [observed: 2026-12-28 JIP PP LN 57.54, probe `jippp_02_active_effects_info_flags` in `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`]; engine-computed bitfield semantics on later ticks remain undocumented/experimental [design], and `.fos` `FosActiveEffect::flags` is preserved on save import [design: save-format field preservation]); a permanent effect's TimeLeft and Duration read 0. With nothing to list, no array (`ar_Size` −1), not an empty one [observed: jipppln & `jippp_02_active_effects_info_flags`] |
| SetActiveEffectsInfo `array` | each map's Magnitude, TimeLeft (clamped to Duration), Duration, and Flags written to the effect of that MetaData [documented; observed: 2026-12-28 JIP PP LN 57.54, probe `jippp_02_active_effects_info_flags` in `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`]; a per-second value change scales with the magnitude, while an already-applied modifier keeps its applied amount |
| GetCalculatedWeaponDegradation `[weapon] [ammo]` | health points lost per shot: the WEAP override (DNAM flags2 bit 7) else fDamageToWeaponValue, then the ammunition's Weapon Condition Mod effects in order (combat-rules.md §17). Without arguments (or when a non-WEAP form is passed) uses the actor's equipped weapon; with an explicit weapon and omitted or non-AMMO second argument uses the weapon's own (NAM0); explicit null ammo (`0`) returns 0. In JIP PP LN 57.54, `CompileScript` rejects 0-arg `GetCalculatedWeaponDegradation` and accepts 1-arg (`deg=00000000/FF00109C`), while 0-arg is provided by `GetCalculatedWeaponDegradationCOND` [documented; observed: 2026-12-28 JIP PP LN 57.54, probes `jippp_04_sync_position_alt_and_degradation_cond` & `jippp_06_compile_arity_matrix` in `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`] |
| GetControlCodeByID `control type` | type 0 the key, 255 for a control with no key [observed: jipppln, Attack]; 1 the mouse button as GetControl gives it (256 + n), −1 for none [documented: the types; observed: jipppln, −1; hypothesis: the mouse code's form]; 2 and 3 −1 [decision: NVForever binds no controller or joystick to the controls]. The game gives the controller's map for type 2 (0, 0, 4096 and 16384 for controls 0, 4, 5 and 7) [observed: jipppln], so those four lab rows differ by this decision |
| ClampToGround | on a reference, waits for the engine, which knows the ground (`Game::take_clamp_requests`) [documented: the page]; 0. The engine takes the requests right after the scripts ran (nvf-play `script::apply_clamps`, #9198) and puts the reference's origin on the first collision straight below it, from 2 units above the origin, its own collision, character and hit volumes left out (`PhysState::clamp_ground`), moved as SetPos moves it, so its collision and model follow [hypothesis: the origin, not its model's bottom, goes to the ground; observer check 9198-clamp-to-ground]. Outside the place physics holds, in a cell not loaded, or with nothing below within 100,000 units, the reference stays where it is and the request is dropped, not kept for later [design]. A base form as the calling object stops the script, as a function called on no reference does (`VmError::NoReference`, which non-strict runs do not skip either) [observed: jipppln, "script call failed"] |
| RefreshInventoryWeight | nothing [decision: NVForever reckons the carried weight at each read, `World::carried_weight`] |

## 3. The capture

[observed: jipppln, 2026-11-01] The probe game's `jip_nvse.dll` is JIP LN's and names
none of these functions, so for the run only, with both game locks held, JIP PP LN was put
in its place and JohnnyGuitar's `bJIPFixes` set to 0 (JohnnyGuitar's version check
otherwise stops the game with a message box). Afterwards JIP LN was put back and checked
by its hash, and the ini line restored. `bJIPFixes` changes JohnnyGuitar's fixes to JIP
LN's functions; it names none of these ten [hypothesis]. Every writing step clears what it
added in the same step, but ClearRuntimeNodes from the probe's own script cleared
nothing (§1), so the probe's entries stayed in that game session; nothing was saved.
31 rows came back, and one script error (ClampToGround on a base form).

Lab `L5.ext.jipppln` (other machine, 2026-11-01, before the ClampToGround fix): 27 of 31
rows equal; the four GetControlCodeByID type 2 rows differ by NVForever's decision (§2),
and NVForever gave `jpp.clamp.base` a value. Since the fix `fnvtool ext queries` lists
that step as an error, as the golden does, and the other 31 rows are as before
[observed: 2026-11-06, full data; the golden is not on this machine, so the lab was not
run again].

## 4. JIP PP LN 57.54 full opcode & extension audit (2026-12-28)

[observed: 2026-12-28, Fallout: New Vegas 1.4.0.525 (`040020D0`) + xNVSE 6.4.9 + JIP PP LN 57.54 (`jip_nvse.dll`), isolated staging copy, catalog `tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json`; zero DLL, PDB, header, or source consulted]

- **Sparse node paths & `SetNifBlockTranslation` mode arg:** `ModelHasBlock`, `GetNifBlockTranslation` (standard array return), and `SetNifBlockTranslation` match literal node names first (preserving nodes whose own name contains `\`) and fall back to JIP PP LN sparse paths (`"Bip01\\Bip01 Head"` matches `"Bip01 Head"` under ancestor `"Bip01"`, `"NoSuchParent\\Bip01 Head"` returns 0), and `SetNifBlockTranslation` 6th `mode` arg applies `0` local set / `1` additive local / `2` world-to-local (verified exact to `0.00` units on a placed weapon's non-animated `"ProjectileNode"` block) [documented: GECK Wiki `SetNifBlockTranslation`; observed: probe `jippp_03_sparse_nif_paths_and_translation_modes`]. Both are wired across `crates/fnv-game/src/nif_blocks.rs` and `engine/nvforever/src/nif_mirror.rs` (`find` and `find_ref`).
- **All 18 JIP PP LN 57.54 opcodes (`0x2943`–`0x2954` / `10563`–`10580`) wired & registered in `schemas/script/command_opcodes.json` and `schemas/script/functions.json` (aliases from `nvse.log` `RegisterCommand` and argument arities from `jippp_06_compile_arity_matrix`):**
  - `GetRuntimeNodes` (`0x2947`): returns `ar_Null` (`-1`) when empty, else a `StringMap` mapping `"\\<target><what>"` to `3` (`InsertNode`) or `2` (`AttachModel`) [observed: probe `jippp_01_has_and_get_runtime_nodes`].
  - `SynchronizePositionAlt` / `SyncPosAlt` (`0x294B`): `child.SyncPosAlt [mode] [targetRef] [nodeName] [extra]` (0..=4 args accepted, 5 rejected); `0` args or `mode == 0` detaches and returns `1` if `child` was synced else `0`; non-zero `mode` with null target returns `0` without detaching an existing sync; with a valid target, `mode == 4` snaps `child` immediately to `target`'s root position on the same tick (preserving `child`'s angle `33.0`), and modes `2`, `3`, and `4` were observed moving a child from a different position to `nodeName` (3rd-person `Bip01 Head` to `0.1`u) on the next tick (falling back to `target`'s root when `nodeName` is omitted, unresolved `"NoSuchNodeXYZ"`, or an array, preserving `child`'s angle `33.0`, returning `1`); modes `1`, `5`, `6`, `7`, and `8` kept `IsSynchronized == 1`, `Bip01 Head` position, and `az=33.0` when set on a child already at the head with a stationary player, and `arg4` values `0`/`1`/`10`/`50` showed `dZ=0.0`, `dA=0.0` [observed: probes `jippp_04_sync_position_alt_and_degradation_cond`, `jippp_05_sync_modes_rotation_and_arg4`, & `jippp_06_compile_arity_matrix`; hypothesis: same-tick snap and active movement for modes `1`/`5`/`6`/`7`/`8`, any per-mode differences on unloaded/cross-cell refs, and any non-zero `arg4` semantics remain unobserved]. (Note on earlier revisions: an earlier probe read a single tick before movement settled and a subsequent run used Havok-simulated weapon props whose yaw drifted on spawn/collision, resolved by switching `jippp_05` to static `XMarker` refs; an earlier `mode == 0` capture returned `0` only because the child had already been detached before the call, whereas `jippp_04` tests both synced (`1`) and detached (`0`) calls; and an earlier `UpdatePlayerScopeModel` 1-arg rejection note was corrected by the self-contained `jippp_06` helper script showing `ups=FF0010A9/FF0010AA`.) Classic `SynchronizePosition` keeps `Sync::fallback_root = false` so `main`'s existing no-fallback behavior when a model/node is absent is unchanged.
  - `ModSynchronizedPosition` / `ModSyncedPos` (`0x294C`): `child.ModSyncedPos x y z [mode]` (3..=4 args accepted, 0..=2 and 5 rejected); detaches active sync (`IsSynchronized -> 0`) and returns `0`; for omitted/`0`/`2` `mode` (`!= 1`), immediately moves `child` to `target_node_world_pos + (x, y, z)` in world axes (verified exact to `0.0`u relative to 3rd-person `Bip01 Head`, replacing any prior classic `z` offset `+5 -> +25` = `+20.0`, and preserving rotation `dA=0.0`); for `mode == 1`, detaches with `0.0` position and `0.0` rotation change [observed: probes `jippp_04_sync_position_alt_and_degradation_cond`, `jippp_05_sync_modes_rotation_and_arg4`, & `jippp_06_compile_arity_matrix`].
  - `IsSynchronized` / `IsSynced` (`0x294D`): 0 args; returns `1` while synced, else `0` [observed: probe `jippp_04_sync_position_alt_and_degradation_cond`].
  - `GetSynchronizedChildren` / `GetSyncedChildren` (`0x294E`): 0-arg numeric-returning command (1 arg and `array_var`/`string_var` assignment fail to compile in xNVSE); returned `0` on parent, child, bare, and classic `SynchronizePosition` calls (`gsc=0/0/0/0`) [observed: probes `jippp_04_sync_position_alt_and_degradation_cond` & `jippp_06_compile_arity_matrix`].
  - `UpdateNifBlock` / `ReloadNifBlock` (`0x2951`): 1..=3 args (`blockName [pcModel] [flags]`, 0 and 4 rejected); partial — checks `blockName` (including sparse paths and `pcModel`) on the caller's published tree and replays pending runtime nodes, returning `0` (observed not to revert modified NIF scale `1.50` or translation `12.00`) [observed: probes `jippp_03_sparse_nif_paths_and_translation_modes` & `jippp_06_compile_arity_matrix`; hypothesis: `pcModel` follows JIP 1=3rd/2=1st convention and `flags` semantics remain unobserved]; full per-block NIF mesh reload remains a follow-up.
  - `UpdatePlayerScopeModel` / `UpdatePCScope` (`0x2952`): compiles at 0 args (xNVSE did not reject a trailing arg in 57.54: `ups=FF0010A9/FF0010AA`); partial — replays pending runtime nodes on player models and returns `0` [observed: probes `jippp_03_sparse_nif_paths_and_translation_modes` & `jippp_06_compile_arity_matrix`]; dedicated scope-overlay model reload remains a follow-up.
  - `GetCalculatedWeaponDegradationCOND` (`0x2954`): 0 args (1..=2 args rejected); returns equipped weapon degradation on the calling actor (`0.20000`) [observed: probes `jippp_04_sync_position_alt_and_degradation_cond` & `jippp_06_compile_arity_matrix`; hypothesis: ESM condition-slot evaluation follows the command name and 0-arg signature and was not directly probed in an ESM condition].
  - `EraseRuntimeNode` (mentioned on the GECK Wiki `RuntimeNodes` page) is not registered in 57.54 (`ern=00000000` in `jippp_06_compile_arity_matrix`).

### Recorded probe output (2026-12-28, verbatim `harness.py emit`)

Captured verbatim via `python tools/capture/nvse/harness.py emit --catalog tools/capture/nvse/catalogs/jippp_5754_opcodes_observed.json` on Fallout: New Vegas 1.4.0.525 + xNVSE 6.4.9 + JIP PP LN 57.54 (`FalloutNV.esm`, isolated staging):

```text
PROBE|jippp_01_has_and_get_runtime_nodes|empty=-1|pop=3|v=3/3/2|def=0/0
PROBE|jippp_01_has_and_get_runtime_nodes|m1=1/0|m2=1|m0=1/1/0/0/0/0/0/0
PROBE|jippp_01_has_and_get_runtime_nodes|sp=0/1/0/0/0/1|pl=1/0/0|pl3=1/0/0
PROBE|jippp_01_has_and_get_runtime_nodes|pr=0/0/0
PROBE|jippp_02_active_effects_info_flags|f1=-1|f2=-1|f3=2|t0=-1|t1=2|bySrc=2|byMgef=1
PROBE|jippp_02_active_effects_info_flags|mag=15.00->8.00|flags=0->6|dur=50.00|left=50.00
PROBE|jippp_03_sparse_nif_paths_and_translation_modes|mhb=1/1/0|headX=5.59|ups=0
PROBE|jippp_03_sparse_nif_paths_and_translation_modes|unb=0|sc=1.50|x=12.00
PROBE|jippp_03_sparse_nif_paths_and_translation_modes|m0=10.00,20.00,30.00|m1=15.00,15.00,40.00|dw=10.00,20.00,30.00
PROBE|jippp_04_sync_position_alt_and_degradation_cond|deg=0.20000/0.20000/0.20000/0.20000/0.00000|gsc=0/0/0/0
PROBE|jippp_04_sync_position_alt_and_degradation_cond|sync=0/1/0/0/1|ret=1/1/0/1/0/0
PROBE|jippp_04_sync_position_alt_and_degradation_cond|msp0=r0,is0,h=100.0,20.0,30.0,dA=0.0|msp1=r0,is0,d=0.0,-0.0,0.0,dA=0.0
PROBE|jippp_05_sync_modes_rotation_and_arg4|setup|p=2352.0,1603.6,7360.5,az=270.0
PROBE|jippp_05_sync_modes_rotation_and_arg4|same_ref|p=2352.0,1603.6,7360.5,az=75.0|h3=2356.2,1605.5,7471.9|r=1/1/1/1
PROBE|jippp_05_sync_modes_rotation_and_arg4|same_c12|c1=2352.0,1603.6,7360.5,az=33.0|c2=2352.0,1603.6,7360.5,az=33.0
PROBE|jippp_05_sync_modes_rotation_and_arg4|same_c34|c3=2352.0,1603.6,7360.5,az=33.0|c4=2352.0,1603.6,7360.5,az=33.0
PROBE|jippp_05_sync_modes_rotation_and_arg4|next_ref|p=2352.0,1603.6,7360.5,az=75.0|h3=2356.3,1605.8,7471.9
PROBE|jippp_05_sync_modes_rotation_and_arg4|next_c12|c1=is1,2356.3,1605.7,7471.9,az=33.0|c2=is1,2352.0,1603.6,7360.5,az=33.0
PROBE|jippp_05_sync_modes_rotation_and_arg4|next_c34|c3=is1,2352.0,1603.6,7360.5,az=33.0|c4=is1,2352.0,1603.6,7360.5,az=33.0
PROBE|jippp_05_sync_modes_rotation_and_arg4|m123|m1=is1,dz111.4,az33.0|m2=is1,dz111.4,az33.0|m3=is1,dz111.4,az33.0
PROBE|jippp_05_sync_modes_rotation_and_arg4|m567|m5=is1,dz111.4,az33.0|m6=is1,dz111.4,az33.0|m7=is1,dz111.4,az33.0
PROBE|jippp_05_sync_modes_rotation_and_arg4|arg4a|a1_dZ=0.0,dA=0.0|a10_dZ=0.0,dA=0.0
PROBE|jippp_05_sync_modes_rotation_and_arg4|final|m8=is1,dz111.5,az33.0|a50=dZ0.0,dA0.0|dyM2=50.0,is=0|dzCl=20.0
PROBE|jippp_06_compile_arity_matrix|ctrl=FF00109B|gsc=FF00109E/00000000/00000000/00000000/00000000/00000000|unb=00000000/FF0010A6/FF0010A7/FF0010A8/00000000
PROBE|jippp_06_compile_arity_matrix|ups=FF0010A9/FF0010AA|msp=00000000/00000000/00000000/FF00109F/FF0010A0/00000000|deg=00000000/FF00109C
PROBE|jippp_06_compile_arity_matrix|spa=FF0010A1/FF0010A2/FF0010A3/FF0010A4/FF0010A5/00000000|degc=FF00109D/00000000/00000000|ern=00000000
```
