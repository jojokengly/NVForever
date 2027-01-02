# Physical Sound Falloff and Propagation Delay (Code-Mod Bridge)

NVForever exposes an opt-in physical outdoor sound attenuation and acoustic propagation
delay model (`crates/fnv-util/src/sound_falloff.rs`), stored per session on
`TraitState` (`crates/fnv-game/src/ext_state/nvse_traits.rs`), synced into `SOUN`
records by `sync_script_sounds` (`engine/nvf-play/src/world_sounds.rs`), and evaluated
during playback in `engine/nvf-play/src/sfx.rs`.

When no code mod registers an override, `Sound::physical_falloff` is `None`,
`delayed` remains empty, and vanilla playback behaviour is unchanged.
[design] The nine falloff calls require both `game.write` and `audio.control`. One instance owns the model until it clears all overrides or is purged. Class names are limited to 128 bytes and the model accepts at most 256 classes.


## 1. Unit Scale and Reference Geometry

- `[documented: GECK wiki, "Units"]` `128` game units equal `6 ft` (`1.8288 m`), giving
  `DEFAULT_UNITS_PER_METER = 128.0 / 1.8288` (~`69.99125` units/m).
- `[design]` Overrides accept a caller-supplied `units_per_meter` (falling back to
  `DEFAULT_UNITS_PER_METER` if non-finite or `<= 0`).
- `[design]` `ref_distance` (`r0`, clamped to `>= 1.0` game units) is the full-volume
  reference radius; for `distance <= ref_distance`, gain is `1.0` and propagation delay
  is `0.0`. A preserved positive cutoff takes precedence over full gain.
- `[design]` Non-finite distances return gain `0.0` and delay `0.0`.

## 2. Attenuation Model

`PhysicalFalloff::gain(distance_units)` multiplies four linear pressure factors and
clamps the result to `[0.0, 1.0]`:

1. **Geometric spreading** `[documented: ISO 9613-2:1996, §7.1 (geometric divergence)]`:
   - `spread = (r0 / r)^spread_exponent`, where `r0 = ref_distance / units_per_meter`
     and `r = distance_units / units_per_meter`.
   - At `spread_exponent = 1.0` (the default), this is exact spherical divergence
     (`-6.0206 dB` per doubling of distance).
   - `[design]` `spread_exponent` is clamped to `0.0..=4.0` at the bridge (defaulting to
     `1.0` if non-finite or negative).

2. **Multi-band atmospheric absorption** `[documented: ISO 9613-1:1993, §6.2; ISO 9613-2:1996, §7.2]`:
   - Uses the 8 standard 1/1-octave band center frequencies `[63, 125, 250, 500, 1000,
     2000, 4000, 8000]` Hz (`OCTAVE_BANDS_HZ`).
   - Callers supply normalized energy weights `w_k` (`PhysicalFalloff::normalize_weights`,
     falling back to unit weight at `1 kHz` when all weights are zero or non-finite
     `[design]`) and pure-tone attenuation coefficients `alpha_k` in `dB/m` computed
     externally per ISO 9613-1:1993.
   - Across `dr = max(0, r - r0)` meters, energy decays per band as
     `10^(-alpha_k * dr / 10)` and is recombined as
     `atm = sqrt(sum(w_k * 10^(-alpha_k * dr / 10)) / sum(w_k))`.

3. **Optional excess ground attenuation** `[design]`:
   - `ground = 10^(-ground_db_per_decade * max(0, log10(r / r0)) / 20)`.
   - Disabled (`1.0`) when `ground_db_per_decade <= 0` or non-finite. This is a compact
     monotonic approximation rather than the full ISO 9613-2 §7.3 geometry-dependent
     ground factor (`A_gr`).

4. **Cutoff and raised-cosine tail fade** `[design]`:
   - When `max_distance > ref_distance`, gain is `0.0` for `distance >= max_distance`.
   - Over the final `tail_fade_fraction` (default `DEFAULT_TAIL_FADE_FRACTION = 0.10`,
     clamped to `0.0..=0.5`) of `[ref_distance, max_distance]`, gain is multiplied by
     `0.5 * (1.0 + cos(pi * u))` where `u` progresses linearly from `0.0` to `1.0`.
   - This avoids audible clicks at hard outer cutoffs.

**Not modeled** `[design]`: meteorological refraction (wind/temperature gradients),
terrain/barrier diffraction (`ISO 9613-2 §7.4`), vegetation/housing screening, and
ground-reflection comb filtering.

## 3. Speed-of-Sound Propagation Delay

- `[design]` When `speed_of_sound_m_s > 0`, `PhysicalFalloff::delay_secs(distance_units)`
  returns `((distance_units - r0) / units_per_meter / speed_of_sound_m_s)` clamped to
  `[0.0, MAX_PROPAGATION_DELAY_SECS]`, where `MAX_PROPAGATION_DELAY_SECS = 6.0` s
  (~2 km at 344 m/s) prevents bad coordinates from stalling queued sounds indefinitely.
- `[design]` Only placed, non-UI, non-looping, non-2D one-shots (`gain >= 0.001`) with
  `delay >= 0.005` s (5 ms, ~1.7 m) enter `Sfx::delayed`.
- `[design]` `Sfx::delayed` is capped at `MAX_DELAYED_ONE_SHOTS = 128` in-flight
  entries. A full queue refuses the incoming shot through the normal decision path.
  Travel time uses the nearer listener and wall-clock seconds, including during slow motion.
  Flight pauses in menus and queued shots are cancelled when the world instance, worldspace
  or interior changes. Crossing an exterior grid border preserves queued shots.
- `[design]` Gain, panning, and sneak `sound_cover` are evaluated when the wavefront
  arrives in `start_delayed`, not at emission.
- `[design]` `StopSound` cancels matching script sounds still in `Sfx::delayed` in both
  `play` and `late_start`, using the same `stopped_before` id-wrap rule used for
  `waiting` and `pending`.
- `[design]` When a delayed sound arrives and encounters the per-`SOUN` voice limit
  (`MAX_SAME`), its `Replacement::asked` timestamp is initialized from arrival time
  (`now`) rather than the original emission time so sounds traveling longer than
  `MAX_ONE_SHOT_WAIT` (150 ms) are not immediately discarded during sustained firefights.

## 4. `max_distance` Preservation and Override Precedence

- `[design]` Direct per-`FormId` overrides (`TraitState::falloffs`) take precedence over
  class overrides (`TraitState::falloff_classes`).
- `[design]` When `preserve_max_distance` is `true`, `sync_script_sounds` leaves the
  authored `SOUN` `max_distance` unchanged (preserving weapon `shoot_3d` -> `shoot_dist`
  handoff radii) while still installing the `PhysicalFalloff` evaluator on the `Sound`.
- `[design]` Calling `NVFClearSoundFalloff`, `NVFClearSoundClassFalloff`, or
  `NVFClearAllSoundFalloffs` removes the session override and bumps both
  `falloff_revision` and `sound_revision`, restoring authored `SOUN` values on the next
  sync.

## 5. Acoustic Class Matching (`classify_sound_edid`)

- `[design]` `classify_sound_edid(edid, is_2d, is_loop)` returns `None` for 2D or
  looping records, and skips case-insensitive prefixes `ui`, `fst`, `amb` or substrings
  `2d`, `lpm`, `loop`, `dryfire`, `reload`, `equip`, `cache`, `incoming`, `noammo`,
  `jam`, `click`, `idle`, `block`, `holster`.
- `[design]` Records containing `explosion` map in order to:
  - `explosion_nuke` (`nuke`)
  - `explosion_artillery` (`artillery`, `helios`, `thermite`)
  - `explosion_missile` (`missile`)
  - `explosion_grenade` (`grenade`, `mine`, `collar`, `molotov`, `geck`)
  - `explosion_robot` (`robot`)
  - `explosion_small` (fallback)
- `[design]` Records containing `fire3d` or `shot3d` map in order to:
  - `gunshot_distant` (`dist`)
  - `gunshot_suppressed` (`sil`, `sup`)
  - `gunshot_energy` (`laser`, `plasma`, `gauss`, `tesla`, `holo`, `alien`, `sonic`,
    `multiplas`, `tribeam`, `arc`)
  - `gunshot_shotgun` (`shotgun`, `caravan`)
  - `gunshot_smg` (`smg`, `minigun`, `lmg`, `auto`, `gatling`)
  - `gunshot_rifle` (`rifle`, `sniper`, `carbine`, `repeat`, `hunting`, `amr`, `brush`,
    `varmint`, `service`, `marksman`, `cowboy`, `trail`, `ranger`)
  - `gunshot_pistol` (fallback)

### Sound Mod Naming Provenance

No game or mod audio/record field values are copied into NVForever. The EditorID naming
patterns supported by `classify_sound_edid` were checked with
`fnvtool esm inventory` (2026-12-26) against local installs of:

- `[observed: 2026-12-26, fnvtool esm inventory]` **JSRS Sound Mod 2.0** v2.21
  (Nexus Mods 81585, `https://www.nexusmods.com/newvegas/mods/81585`, author `MesserAR`),
  `JSRS.esp`: `685` `SOUN` records, `432` containing `Fire3D`, `194` containing `DIST`,
  `0` containing `Shot3D` or `Explosion` (examples: `JSRS2wpnBrowningHPFire3D`,
  `JSRS2wpnBrowningHPFire3DDIST`, `JSRS2wpn10mmsilFire3D`).
  - `[hypothesis]` Note: `19` non-interior `Fire3D` records contain the substring `sil`
    — `17` silenced weapon records plus `JSRS2wpnMissileLauncherFire3D` and
    `JSRS2wpnMissileLauncherFire3DDIST`, which are excluded from `gunshot_suppressed`
    despite the substring in `missile`.
- `[observed: 2026-12-26, fnvtool esm inventory]` **MNTL's Energy Weapons Sound Pack**
  v1.3 (Nexus Mods 52684, `https://www.nexusmods.com/newvegas/mods/52684`, author `MNTL`):
  - `MNTL-EWSP.esp`: `21` `SOUN` records (`11` containing `Fire3D`, `1` containing
    `DIST`), overriding vanilla `WPN*` EditorIDs (examples: `WPNPlasmaCasterFire3D`,
    `WPNRifleLaserFire3D`, `WPNTeslaCannonUniqueFire3DDIST`).
  - `MNTL-EWSP-GRA.esp`: `2` `SOUN` records (`1` containing `Fire3D`:
    `WPNRifleTriBeamLaserGRAFire3D`).

## 6. Code-Mod Bridge Functions (`script.call`)

Pending maintainer decision on #10036, `codemod_sound_call` in
`crates/fnv-extender/src/nvse_traits.rs` exposes 2 existing sound-trait functions
(`GetSoundTraitNumeric`, `SetSoundTraitNumeric`) and 9 `NVF*` functions
(`NVFSetSoundFalloff`, `NVFSetSoundFalloffBands`, `NVFSetSoundFalloffAlpha`,
`NVFClearSoundFalloff`, `NVFSetSoundClassFalloff`, `NVFSetSoundClassFalloffBands`,
`NVFSetSoundClassFalloffAlpha`, `NVFClearSoundClassFalloff`,
`NVFClearAllSoundFalloffs`) through `Game::invoke_gameplay_extender`.

The nine calls below require both `game.write` and `audio.control`. Arguments are
listed in call order, starting at index 0. A sound is a SOUN FormID and a class
is a string. Distances are in game units. Both primary setters take the same
arguments through index 5. At index 6 the sound setter takes static attenuation
in dB and the class setter takes speed in m/s.

| Function | Arguments in order |
| --- | --- |
| `NVFSetSoundFalloff` | sound, ref_distance, max_distance, units_per_meter, spread_exponent, ground_db_per_decade, static_attenuation_db, speed_of_sound_m_s, preserve_max_distance |
| `NVFSetSoundClassFalloff` | class, ref_distance, max_distance, units_per_meter, spread_exponent, ground_db_per_decade, speed_of_sound_m_s, preserve_max_distance |
| `NVFSetSoundFalloffBands` | sound, eight band weights |
| `NVFSetSoundClassFalloffBands` | class, eight band weights |
| `NVFSetSoundFalloffAlpha` | sound, eight absorption coefficients in dB/m |
| `NVFSetSoundClassFalloffAlpha` | class, eight absorption coefficients in dB/m |
| `NVFClearSoundFalloff` | sound |
| `NVFClearSoundClassFalloff` | class |
| `NVFClearAllSoundFalloffs` | none |

Pass the eight band values as separate numbers in ascending frequency order
(63, 125, 250, 500, 1000, 2000, 4000, 8000 Hz). Missing band values count as zero.
The primary setters retain omitted trailing values, using defaults for new entries.
A nonzero `preserve_max_distance` keeps the record's positive cutoff even inside
the reference radius. Repeating an unchanged setting leaves the sync revisions alone.
