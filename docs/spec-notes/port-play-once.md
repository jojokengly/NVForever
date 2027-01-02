# Play-once animation clip clamping

[design] Clamp finite times of play-once (Gamebryo CLAMP, `cycle == 2`) script sequences to `(end - begin) / frequency` (`play_once_end`) when `frequency > 0.0` and `end > begin`. [observed: NVForever with the Nuclear Sunset mod list, 2026-12-03] Realtime Pip-Boy Map checks `GetAnimCurrentTime "RealtimePipBoy\Check.kf" == 2` to lower the Pip-Boy, which never triggered when the clock ran past the clip's end.

Auto-finish compares the sequence time directly against `play_once_end(info)` rather than `t * frequency >= end - begin`, so clips whose `(end - begin) / frequency * frequency` rounds just below `end - begin` still finish.

Ported from [Forever-Sunset f24e824cf](https://github.com/FadedLight/Forever-Sunset/commit/f24e824cf33d2203ba34cc9cffc8e892a9afd788) (clip-timing hunk only), [bac273240](https://github.com/FadedLight/Forever-Sunset/commit/bac273240ad1fcb247afb266385c757d68b79818) (rounding fix from #9424 review) and [b0738361c](https://github.com/FadedLight/Forever-Sunset/commit/b0738361cfb9a2bd1b9cd00168e18554ac6a1dc3) (`then_some`/`map_or` clippy update). DCO certified by FadedLight in #9368.
