# Physics world reach during covered startup prewarm

[design] Call `with_script_world(rt, &mut sim, WorldReach::new(Some(&mut phys), Some(place)), ...)` instead of `with_world` during the loading-screen settle prewarm in `engine/nvf-play/src/script.rs`, so `LoadGame` and `PostLoadGame` handlers running under the loading cover can perform ray casts and line-of-sight / spatial queries the same way as on the uncovered path.

Ported from [Forever-Sunset bac273240](https://github.com/FadedLight/Forever-Sunset/commit/bac273240ad1fcb247afb266385c757d68b79818) (`script.rs` hunk only; the earlier `f2728cbee` loading change from #9418 is already replaced on `main`). Signed off by FadedLight in `bac273240` and noted in #9368.
