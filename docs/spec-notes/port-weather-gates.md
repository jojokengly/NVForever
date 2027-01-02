# Batched weather gating global updates

[design] Read all weather gating globals into a batch first and call `SkyState::set_live_globals` only when at least one value changed, calling `follow_climate` once after applying all updates.

[hypothesis] Desert Natural Weathers zeroes roughly fifty gating globals and re-enables its own in a single handler; calling `follow_climate` per global rolled and showed roughly forty weathers in one frame.

Ported from [Forever-Sunset 16c9b9d46](https://github.com/FadedLight/Forever-Sunset/commit/16c9b9d465a5654e67d10593a260d9219dc671cd) (unchanged in `0485daf0ab`). DCO certified by FadedLight in #9368.
