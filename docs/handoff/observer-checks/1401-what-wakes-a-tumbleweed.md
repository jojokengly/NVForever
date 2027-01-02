# What wakes a tumbleweed at rest without a load, and does a still weather roll them?

Priority: P3
Needs: the original with xNVSE (GetCurrentWeather); unattended
Spec: #1401, [wind.md](../../spec-notes/wind.md) §4

Ours [design]: a tumbleweed rolls at 200 units a second in any windy weather (#4924); the
wind's speed above zero makes no difference [observed: o32_tumble, 2026-11-25, observer
check 94]. They settle about 60 s after a load and, very rarely, wake without one: once in
a game hour three at once, ~106 s after the load, with no actor within 3,000 units
[observed: o32_tumble]. What woke them, and whether a wind speed of 0 rolls them at all,
is not yet known ([wind.md](../../spec-notes/wind.md) §4).

Watch the same ten `TumbleweedNV` references as o27_tumble and o32_tumble, the same way
(TimeScale 30, a position every ~0.2 s), but over 3–4 game hours without reloading the
cell. At each sample log `GetCurrentWeather`, and whether a weather change or a cell load
happened since the last sample. Let all ten settle (about 60 s after the load), then note
every wake: the time, which refs moved and how far, and what coincided with it.

This tests the guess from o32_tumble (three refs woke at the same moment, ~106 s after the
load): a weather change, a gust on a timer, or a cell update. Repeat across weathers:
NVWastelandClear (50), HVDustStorm (127), and a still weather (WTHR DATA wind speed 0):
(a) loaded under the still weather, do they roll at all; (b) loaded under wind and then
changed to the still one, do the wake-ups stop; (c) does a change of weather wake the
resting ones. If wakes follow no weather or cell event, record the interval between them
over the watch.
