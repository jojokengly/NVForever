# Still zero-ONAM cloud panoramas under CloudUpgrade.ini

[design] Leave weather cloud layers with `ONAM` speed `0` stationary when `CloudUpgrade.ini` is active, matching vanilla behavior without the INI (removing `FALLBACK_BASE_SCROLL`).

[observed: NVForever with the Nuclear Sunset mod list, 2026-12-03] Desert Natural Weathers places whole-sky panoramas on `ONAM == 0` layer 0 (`FalloutWeather8`, `NVColoradoRiverWeather`); scrolling them caused the panorama rim to appear as a seam overhead after roughly 15 minutes.

Ported from [Forever-Sunset f24e824cf](https://github.com/FadedLight/Forever-Sunset/commit/f24e824cf33d2203ba34cc9cffc8e892a9afd788) (still-panoramas hunk only; unchanged in `0485daf0ab`). DCO certified by FadedLight in #9368.
