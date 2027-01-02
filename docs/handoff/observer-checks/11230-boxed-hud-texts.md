# What brightness does a HUD text's box have, and is a trait only named there at 0?

Priority: P2
Needs: unattended; any outdoor save; xNVSE, JIP LN and UIO; The HUD Editor 2.7.3 (Nexus) with
Vanilla UI Plus, and once more without mods; screenshots.
Spec: #11230; docs/spec-notes/hud.md §14.6, docs/spec-notes/menu-xml.md §4.2 "Named but not
written".

NVForever gives a HUD text's box `brightness` 255 when its template gives none, and a trait
that a tile's own operators name (`_x`) the value 0 [hypothesis, both; the reasons are in the
notes].

With the mod, all weapons away and then a pistol drawn, read with `GetUIFloat` (names as in
the mod's `Supported/Vanilla.xml`):

1. `HUDMainMenu/HitPoints/justify_right_text:0/` and `.../TheHUDEditor_JustifyRightText/`:
   `brightness`, `x`, `width`. Does `HitPoints/justify_left_text` exist (any trait but -999)?
2. `HUDMainMenu/HitPoints/meter/TheHUDEditor_TickMeter/`: `_x`, `_y` before the editor was ever
   used (delete its saved layout first); then move the bar in the editor and read them again.
3. `SetStage VMQ01 10`, and while the texts show:
   `HUDMainMenu/QuestReminder/justify_left_text:0/` and `.../TheHUDEditor_JustifyLeftText/`:
   `brightness`, `systemcolor`, `red`, `green`, `blue`.
4. A screenshot of each. Are "HP", the ammo count and the quest texts in the HUD's colour?

Without mods: `HUDMainMenu/HitPoints/justify_right_text:0/`: `x`, `width`, `brightness`.

Report the values, and whether a box reads 255, another number or -999 while its text is
coloured (then the copy of a missing brightness is not 0, and menu-xml.md §4.2 changes).

The issue's own list (A Blue Moon) would also show whether the bar stands beside the label
with its saved layout, as in NVForever now. Hurt the player below half health first: its oHUD
settings hide the bar at full health (`hpOnAlways=0`, `hpOnHealth=50`), so a bar missing there
is the list's own doing.
