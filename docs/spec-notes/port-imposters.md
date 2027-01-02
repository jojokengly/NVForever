# Imposter reference scripts

[design] Pass the engine's currently drawn imposter references (`engine/nvforever/src/imposters.rs`) to `fnv_game::Game::imposter_refs` (not saved), and include non-deleted scripted entries from that set in `Game::active_refs` (sorted, deduplicated against loaded cells) without modifying the `placed_scripted` cache.

[hypothesis] The original engine runs an object script while its reference's 3D is loaded, including drawn imposters. [hypothesis] Lucky 38 Exterior Remastered swaps its day and night tower imposters via their own `GameMode` blocks; without running them, both drew in place and z-fought.

Ported from [Forever-Sunset ed71ccb3d](https://github.com/FadedLight/Forever-Sunset/commit/ed71ccb3deb845b5e99f32c6fcf11d2cb15b85b8) (unchanged in `0485daf0ab`). DCO certified by FadedLight in #9368.

[observed: FalloutNV.esm, Steam base game, 2026-12-28] A read-only Python
record scan intersected the REGN imposter lists (RDAT type 8, RDID) with
REFR records marked as imposters (XSRF bit 1), followed NAME to each base
and checked for a nonzero SCRI link. There were 74 such references across
33 scripted bases, including `Lucky38Lights`, `Lucky38SignGlow`,
`Vault21SignLights`, `TheTopsSignLights` and `GomorrahLights`. These
scripts can therefore run from afar while their references are drawn.
This count does not test which references are enabled or what the scripts do.
