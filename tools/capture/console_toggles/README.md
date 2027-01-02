# How long the original's console toggles last

Whether a console toggle, and a loaded save's Hardcore mode, outlive a load, the main menu and
a restart. What came out is in
[console-toggles.md](../../../docs/spec-notes/console-toggles.md).

| File | What it is |
|---|---|
| `console_toggles.py` | runs the original once per job and prints what its console wrote; its header explains how a toggle is read |
| `hardcore_carry_over.py` | the same for Hardcore mode, read in new games and loaded saves |
| `output/` | the printed output of each, with the game and extender versions |

December 30 and 31, 2026, on one Windows 11 PC, with a test copy of the unmodified Steam game.
A small xNVSE plugin of our own types the script's lines into the console: its source and what
it does in the game are in [luck_driver](../luck_driver/README.md) (the fast-timer version).
The scripts read and patch no game program, nor its memory.

`tm` and `ToggleLODLand` were judged by pictures instead, since their words don't tell the
state: before the toggle, after it, after a plain load, and after a save and a restart. The
pictures are not here.
