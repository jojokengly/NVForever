# vheyes-nvse's functions (2026-11-01, #1016)

The 21 vheyes-nvse functions, built in `crates/fnv-extender/src/nvse_vheyes.rs`. Sources:
the GECK wiki export [documented: the page named], plus clean-room black-box observations
against `vheyes-nvse.dll` 2.2 (registered version `22`) alongside `jip_nvse.dll` 57.30
(`5730`) and `nvse_stewie_tweaks.dll` 10.00 (`1005`) on Fallout: New Vegas 1.4.0.525
(`040020D0`) + xNVSE 6.4.9 with the 10 canonical base masters.

## 1. The moon

| Function | NVForever |
|---|---|
| SetMoonFull, SetMoonDoom, SetMoonDoomSet `enabled` | flags kept [documented]; texture precedence when full: doom > doom set > vanilla [documented] |
| GetMoonDoomState | 2 doom, else 1 doom set, else 0 [documented] |
| SetMoonScale `scale` | a multiplier above 0; 0 or below hands the size back [documented] |
| SetMoonGrowth `base perDay max anchor` | the scale `base × perDay^(days − anchor)`, at most `max`, never below `base` [documented] |
| SetMoonShadowMult `mult [always]` | kept [documented] |
| SetMoonFade `duration doomSet doomTex full` | the three flags change at the midpoint; a call while one runs is ignored [documented]; real seconds, menus included [hypothesis] |
| GetMoonAngle | what the engine's sky tells (`Game::set_moon_angle`), 0 before [documented: 0 with no sky; follow-up: the sky does not tell yet] |

The engine's sky reads the look through `Game::moon_look(days)` (flags, scale, the fade's
alpha) — follow-up: not wired yet.

## 2. Reference 3D refresh

NVForever tracks pending VHeyes `QueueRef3D` clone requests in `vheyes.clone_queue`
alongside `vheyes.rebuild` (keeping ordinary `Update3D` refreshes separate), drained each
frame by `Game::take_rebuild_3d` (`nvf-play` `script_draw::collect_refreshes`):
`GetRefCloneQueueCount` returns `vheyes.clone_queue.len()` and `IsRefMidClone` returns `1`
when the calling reference is currently in `vheyes.clone_queue` (else `0`) [observed:
2026-12-29, `tools/capture/nvse/catalogs/vheyes_clone_queue_20261229.json`,
`vh_cq_01_queue_and_midclone`]. While a reference is mid-clone, `DetachRef3D` and
`DeferRefUpdate3D` return `0`, duplicate `QueueRef3D` returns `1` without incrementing the
count, and a second reference increments the count to `2` [observed]. Holding a mid-clone
reference's `DeferRefUpdate3D` flush in `vheyes_tick` until its own `clone_queue` entry
clears at `Game::take_rebuild_3d` — rather than waiting for `GetRefCloneQueueCount == 0`
as documented — is a known `[design]` difference (NVForever has no clone thread to race
with); exact multi-tick timing and asynchronous rebuild completion remain unverified.

```text
PROBE|vh_cq_01_queue_and_midclone|q0=0|mid=0,0,0|pre=1,1,0,0|q3d=1,1,1
PROBE|vh_cq_01b_midclone_guards|det=0,def=0|dup=1,q=1|doc=1,q=2,mdoc=1
PROBE|vh_cq_01c_settled|q=0|mdr=0,mdoc=0|det=1
```

Known `[design]` differences for mod authors: `DeferRefUpdate3D` waits per-reference
instead of waiting until `GetRefCloneQueueCount == 0` globally; and `GetRefCloneQueueCount`
/ `IsRefMidClone` only reflect `QueueRef3D` entries, so `Update3D`, rebuilds started by
`DeferRefUpdate3D`, loads, and cell changes still answer `0`.

| Function | NVForever |
|---|---|
| GetRefCloneQueueCount | `vheyes.clone_queue.len()` (0 when settled [observed]; `Update3D`, `DeferRefUpdate3D` rebuilds, loads, and cell changes still answer 0 [design]) |
| IsRefMidClone | 1 while the calling reference is in `vheyes.clone_queue`, else 0 [observed]; `Update3D`, `DeferRefUpdate3D` rebuilds, loads, and cell changes still answer 0 [design] |
| DetachRef3D | 1 for a placed reference other than the player when not mid-clone: its scene mirror forgotten; else 0 [documented; mid-clone 0 observed] |
| QueueRef3D | 1: the reference enters `vheyes.clone_queue` and `vheyes.rebuild` (deduplicated; drained by `Game::take_rebuild_3d`); 0 for the player or no reference [documented; dedup and count observed] |
| StampRef | the reference's stamp is its base's model path now; 1, or 0 with no model path [documented] |
| QueueRefClone | 0 when the stamp matches, 1 when the path changed; first touch stamps and gives 0 [documented]; a reference with no model path 0 [hypothesis] |
| QueueRefCloneHard | as QueueRefClone, but an unstamped reference gives 1 and is not stamped [documented] |
| DeferRefUpdate3D `[stampFlag]` | 1 registered (0 for the player, no reference, mid-clone [observed], or a full list of 4096 [hypothesis: the size]); per-reference gating holds a deferred entry only while that reference is pending in `vheyes.clone_queue` rather than waiting for `GetRefCloneQueueCount == 0` globally, flushing non-mid-clone entries into `vheyes.rebuild` on `vheyes_tick` and, with the flag, stamping them [documented; per-reference wait is a known design difference] |
| ClearRefStamps | every stamp and the waiting list wiped; 1 [documented] |
| ArmQueuedConsoleCommand `[delayTicks]` | 1; `delayTicks` (2) frames later the lines (up to 8) of `Data\Config\vheyes-nvse\QueuedCommand.txt` run as console lines, once [documented]; the file is read when they run, NVForever's layer first (`crate::mod_files`) |

## 3. Stored ammunition

`GetStoredAmmoRounds` (alias `GetStoredClip`) and `GetStoredAmmoType` (live-observed
short alias `GetStoredAmmo`, plus wiki alias `GetStoredAmmoForm`) read Stewie's Tweaks
`bRememberWeaponAmmos` stored clip rounds and ammo form on a player weapon inventory
reference, returning `-1` and `0` when disabled, on unprefixed `SetGameMainLoopCallback`
(`PlayerREF`) calls, on explicit `Player`/NPC/door references, on NPC weapon inventory
references, or before a weapon has been equipped [observed: 2026-12-29,
`tools/capture/nvse/catalogs/vheyes_stored_ammo_20261229.json`,
`vh_sa_01_stored_ammo_lifecycle`; true absent-subject (`GetSelf == 0`) behavior remains
unverified]. Per the GECK wiki and Stewie's Tweaks 10.00 `Stewie Tweaks Readme.txt`,
`GetStoredAmmoRounds` / `GetStoredClip` require both `[Tweaks] bRememberWeaponAmmos`
and `[Remember Weapon Ammos] bIncludeCount`; the 2026-12-29 probe toggled only
`[Tweaks] bRememberWeaponAmmos` (`1` vs `0`) without overriding `[Remember Weapon Ammos]
bIncludeCount`, so Stewie's Tweaks' default `bIncludeCount = 1` was active in the `= 1`
run (no separate `bIncludeCount = 0` probe run was executed).

In NVForever, `nvf-play` publishes `TweakSettings::keep_chosen_ammo`
(`bRememberWeaponAmmos`, respecting modular `Tweaks\INIs\*.ini` overrides and Settings /
`NVForever.ini`, while base `nvse_stewie_tweaks.ini` alone leaves the tweak off),
`TweakSettings::keep_chosen_ammo_include_count` (`[Remember Weapon Ammos] bIncludeCount`,
off by default, settable via modular `Tweaks\INIs\*.ini`), and `Combat::chosen_ammo` into
`Game::vheyes`. `Combat::chosen_ammo` records the initial loaded ammo on first player
equip and updates on ammo swap, Pip-Boy Ammo tab selection, weapon-wheel swap, and reload
swap, surviving weapon switches, unequips, drops, and save/load via
`EngineSnapshot::chosen_ammo` (including load-order FormID remapping). `GetStoredAmmoType`
/ `GetStoredAmmoForm` / `GetStoredAmmo` read that live, saved `Combat::chosen_ammo` map
when `keep_chosen_ammo` is on. `GetStoredAmmoRounds` / `GetStoredClip` are gated on both
`keep_chosen_ammo` and `keep_chosen_ammo_include_count` and currently return `-1` ("no
data") because `Combat` does not yet persist per-weapon partial magazine counts across
unequip/switch or in saves (`EngineSnapshot`) [design].

With `bRememberWeaponAmmos = 1` (and Stewie's Tweaks default `bIncludeCount = 1`):

```text
PROBE|vh_sa_01_stored_ammo_lifecycle|bare=-1,-1,z=1,1|non=-1,-1,-1|pre=-1,z=1
PROBE|vh_sa_01b_equipped|ir=12,12,z=0,0,id=00004241,00004241|doc=-1,z=1
PROBE|vh_sa_01c_unequipped|ir=12,12,z=0,0,id=00004241,00004241|pl=-1,z=1
```

With `bRememberWeaponAmmos = 0`:

```text
PROBE|vh_sa_01_stored_ammo_lifecycle|bare=-1,-1,z=1,1|non=-1,-1,-1|pre=-1,z=1
PROBE|vh_sa_01b_equipped|ir=-1,-1,z=1,1,id=00000014,00000014|doc=-1,z=1
PROBE|vh_sa_01c_unequipped|ir=-1,-1,z=1,1,id=00000014,00000014|pl=-1,z=1
```

The sky does not yet read `moon_look` or tell the angle. The renderer drains
`take_rebuild_3d` (see [reference model refresh](update3d.md)). Each frame,
nvf-play's combat takes `take_allow_attack` and its script frame takes
`take_clamp_requests` (#9198). The three engine
queues of these batches (`take_rebuild_3d`, `take_clamp_requests`, `take_allow_attack`)
hold a reference once however often it is asked for, and at most `QUEUE_LIMIT` (1,024),
the oldest going first, so a script asking every frame cannot grow them
(`nvse_vheyes::queue_once`) [decision].

The moon fade's clock is the same real-seconds clock as CacheUI's typewriter (frame
lengths added up, `Game::time_real`); a zero fade changes the looks at once without
running the rest of the frame's work (the deferred 3D flush, the queued console lines)
[decision].
