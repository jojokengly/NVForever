# Which commands do the unnamed kNVSE and xNVSE opcodes radical! calls register, and when does RadicalInit run?

Priority: P3

Needs: the original game with xNVSE 6.4.9, kNVSE 37 and radical! 2.2 (Nexus 99854:
`Radical.esp`, `Radical.bsa`, `NVSE\Plugins\Radical.dll`, `Radical.ini`) installed;
unattended; `nvse.log`; any save (`nvfstrip`).

Spec: #5922; the answer goes into `schemas/script/command_opcodes.json` (its `source`
line) and the module comment of `crates/fnv-game/src/radical.rs`.

radical!'s 82 compiled scripts (no source text) call opcodes that no `nvse.log` read so
far names [observed: the owner's install logs kNVSE only to 0x3928, and xNVSE logs no
core commands]:

- kNVSE: 0x392B (17 calls), 0x3930 (10), 0x3932 (79), 0x3933 (25), 0x3934 (165), 0x3936
  (21), 0x3937 (6), 0x393B (23), 0x3949 (7), 0x394E. Mostly in the clip and pose scripts
  (`RadicalCoastState`, `RadicalRestPose`, `RadicalOllie`, `RadicalAirEntryLoop`).
- xNVSE: 0x1605 (12 calls), 0x1606 (11).
- 0x7F00-0x7F0F (about 70 calls, e.g. 0x7F07 23, 0x7F04 18, 0x7F0B 10), past every range
  the table knows; whoever registers them, `nvse.log`'s RegisterCommand lines should
  name them.

NVForever now [observed in the code]: the scripts run from their bytes (route 1,
extender-compat.md §5.2), but these opcodes have no name, so each of their calls is
skipped and gives 0.

NVForever also calls `RadicalInit` (while `Radical.esp` is loaded) after a new game
starts and after each load, and reports `GetPluginVersion "Radical"` at 9999 [hypothesis: `RadicalInit` registers its loop
with SetGameMainLoopCallback flag 8, "removed on load", so something must start it again
after every load; it returns under version 20].

In the original:

1. Run `GetCommandOpcode` on candidate names (kNVSE's and xNVSE's pages list the commands
   added after kNVSE 37 and xNVSE 6.4.9's GetBit), or dump the command table by opcode
   with the capture plugin, for 0x1605, 0x1606, 0x392B-0x393B, 0x3949, 0x394E and 0x7F00-0x7F0F.
   Report each
   opcode's name, alias and plugin, and the plugin versions.
2. `GetPluginVersion "Radical"`: report the number, and the `nvse.log` line for
   radical! (registered name, version, any RegisterCommand lines). Only the log: the DLL
   itself is not read.
3. With `RadicalInit`'s first statement watched (a JIP `SetOnScriptEvent`-style probe, or
   `*_SkateTestCoastPhaseValid` read by `AuxVarGetFlt` on the player each frame), report
   whether it runs at the main menu, after a new game, after each load, or only when the
   toggle key (G) is pressed.
4. In first person, with the player's third-person skeleton playing a sequence started by
   `player.ActivateAnim "<path>" 0` (radical!'s
   `Radical\Skate_Enter_Idle_Runtime.kf`, or any KF), report `player.IsAnimSequencePlaying
   "<path>"` and `player.GetAnimCurrentTime "<path>"` for two seconds: do the lookups
   without a view read the third-person skeleton, the current view's, or nothing?
   NVForever reads the current model, else the other one when only it played the path
   [hypothesis: radical! asks right after starting its entry clip this way and stops
   when the answer is 0, so the mod would not start in first person otherwise].

## Answer, part 1 (2026-12-05): the kNVSE and xNVSE names

Run in the original without radical! installed (xNVSE 6.4.9, kNVSE 37 by `nvse.log`'s
plugin load lines), on `nvfstrip`, by the capture runner with the console line
`DumpDocs 0 5632` ("Docs are dumped to nvse.log" [documented: GECK wiki, DumpDocs]).

- kNVSE [observed: `nvse.log` `RegTypedCommand` lines, which the table's earlier additions
  did not read]: 0x392B GetAnimationAttributes (GetAnimAttrs), 0x3930 SetAnimCurrentTime,
  0x3932 IsAnimSequencePlaying, 0x3933 ActivateAnim, 0x3934 DeactivateAnim, 0x3935
  CrossFadeAnims, 0x3936 BlendToAnimFromPose, 0x3937 BlendToAnim, 0x3938 SetAnimWeight,
  0x3939 SetGlobalAnimTime, 0x393A GetGlobalAnimTime, 0x393B GetAnimCurrentTime, 0x3949
  SetAnimAdditive, 0x394E GetActiveAnims. The table also gains the other kNVSE names of
  0x3929-0x3944 it lacked.
- xNVSE [observed: the DumpDocs listing; xNVSE writes no log line for its core
  commands]: 0x1605 GetActorFIKstatus (alias GetFIK), no parameters, a condition function,
  needs a calling reference, "Get an actor Foot IK status"; 0x1606 SetActorFIKstatus
  (alias SetFIK), one int, needs a calling reference, "Set an actor Foot IK status".
  The function catalogue had neither; it gains entries for both with no wiki page.
- 0x7F00-0x7F0F: nothing in this install registers them (the listing has no entry
  there); see part 2.

## Answer, part 2 (2026-12-05): radical!'s own commands and its version

Run in the original through the owner's MO2 profile (radical! 2.2 enabled; MO2 maps the
mods onto the Steam game folder, so the loader there was started through MO2's `run`),
on the profile's `autosave`, with `DumpDocs 0 32512` and a query. Only `nvse.log` and
the query result were read.

- Question 2 [observed]: `GetPluginVersion "Radical"` gives 33; `nvse.log`'s plugin
  line registers the name `Radical`, version 33. The log has no RegisterCommand lines
  for it; its commands are in the DumpDocs listing, origin `Radical`.
- Question 1, 0x7F00-0x7F0F [observed: the listing]: radical! registers all 16. Each
  needs a calling reference and returns a number; the roles are the listing's
  descriptions in short, in our words:

| Opcode | Name | Parameters | Role |
|---|---|---|---|
| 0x7F00 | SkateTestSetFootIKDisabled | int | player: turn foot IK off (1) or give it back (0) |
| 0x7F01 | SkateTestGetFootIK | none | player foot IK state: 0 off, 1 on, -1 no controller |
| 0x7F02 | SkateTestEntryBoard | int, 12 floats | places the drawn board when stepping on; moves no actor, no physics |
| 0x7F03 | SkateTestResolveBoardContact | int, 2 floats | ties the drawn board to its front contact or lifts it |
| 0x7F04 | SkateTestContactPoint | int, int | world position of a contact (reference 0/1, wheel 2-5), one axis 0-2 |
| 0x7F05 | SkateTestSetTravelHeading | int, float | overrides the player's movement heading for a while; camera and actor turn untouched |
| 0x7F06 | SkateTestBalanceRider | 4 floats | tilts the upper body against the balance value, over the animation |
| 0x7F07 | SkateTestCameraSteering | int, 3 floats | soft turn window for the camera and keyboard follow, degrees |
| 0x7F08 | SkateTestOllieBoard | 2 floats, 5 optional floats | board pitch from the kick: time, weight, then pop time, kick, frequency, damping, largest pitch |
| 0x7F09 | SkateTestSlopeFootContact | int | feet on a slope: 0 reset, 1 bind, 2 solve, 3 status |
| 0x7F0A | SkateTestExitBoard | int, int, 3 floats | the board while stepping off: mode 0 reset/1 capture/2 update, kind, clip time, grab key, settle time |
| 0x7F0B | SkateTestGrindBoard | int, float, int, 4 floats | drawn board on a rail: 0 reset, 1 rail entry, 2 follow the feet, 3 air/grab, 4 neutral |
| 0x7F0C | SkateTestGrindProbe | 3 floats | a hidden downward ray from a world point; no actor or physics changes |
| 0x7F0D | SkateTestCameraOrbit | int | old camera command kept for compiled scripts |
| 0x7F0E | SkateTestBoardTrick | int, 7 floats | moves the drawn deck through a trick and its catch; no actor or physics changes |
| 0x7F0F | SkateTestAirEntryBoard | int, 5 floats | the board when getting on in the air: mode 0 reset/1 update, clip time, four phase times |

  Most of them only move what is drawn (the board, the rider's bones, the camera); the
  descriptions say they change no actor or physics state.
- Question 3 (when `RadicalInit` runs): still open.
- Question 4 (which model a lookup without a view reads): open.
