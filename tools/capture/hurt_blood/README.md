# Blood on the screen when the player is hurt

How much blood a hit leaves on the screen, how it looks and how long it stays, in the original.
What came out is in [screen-splatter.md](../../../docs/spec-notes/screen-splatter.md) §6; the
printed output behind it is in [counts/](counts/).

| File | What it is |
|---|---|
| `make_scripts.py` | writes the in-game scripts of a job; its header explains the jobs and every log line |
| `measure.py` | counts the splats in the pictures of a job, or follows their fade |
| `fit_splats.py` | fits the game's own splat shapes to the splats that stand alone |
| `red.py` | the red the splats keep, and whether any of them glows |
| `rule.py` | sets rules for the number of splats beside the counts of all runs |
| `darkening.py` | checks the model against the older pictures of screen-splatter.md §5 |
| `framegen.py` | compares NVForever's generated frames with the real ones: the blood's red and the HUD |
| `counts/` | what they printed for each run |

The scripts use script functions only. They read and patch no game program, nor its memory. The
pictures come from a tool outside the game that takes the window's own picture as each `PIC` line
appears in the log. Pictures and raw logs are not here; the shape textures come from the reader's
own copy (`fnvtool bsa`).

## The runs

December 30, 2026, 4:45 to 5:40 PM US Eastern, one Windows 11 PC. Fallout: New Vegas (Steam,
unmodified), xNVSE 6.4.8, JIP LN NVSE 57.30 with every game patch off, only the game's own
masters, window 1002×783 (game 800×600), about 100 frames a second except where a job says
otherwise. Difficulty Normal, level 1, nothing worn.

| Job | Cases | Output in `counts/` | Remarks |
|---|---|---|---|
| `amount` | 44 | `original-amount.txt`, `original-amount-fit.txt` | |
| `kinds` | 18 | `original-kinds.txt` | the counts of the third person cases (4, 10, 16: the moving arm) and of the actor blown apart (5, 11, 17: a moving view) mean nothing; those pictures were judged by eye |
| `stream` | 2 | `original-stream.txt` | case 0 has a wall in the view from about 10 s on: only its first pictures count |
| `fresh` | 49 | `original-fresh-1.txt`, `original-fresh-2.txt` | two starts; the test that the first rule for the amount failed |
| `fresh2` | 48 | `original-fresh2-1.txt`, `original-fresh2-2.txt`, `rule-fresh2.txt` | two starts (7:15 to 7:35 PM); the test that the rule with chance in it passed. A third finished run isn't used: another program was open in its last seconds |
| `low` | 48 | `original-low-1.txt`, `original-low-2.txt`, `rule-low.txt` | January 1, 2027, 12:28 and 1:13 AM, two starts: losses of 0.6 to 4.5 Health. The rule so far failed; a loss under 5 counting as 5 came from the first start and passed on the second |
| `flare` | 24 | `original-red.txt` (`red.py`, with `amount` and `fresh2`) | 7:37 PM; TriggerScreenSplatter with size and opacity factors up to 2 |
| `view`, `flare` in NVForever | 5, 24 | `nvforever.txt` | December 31, build 9033b2220, 1000x750 (`make_scripts.py` with `moveto`); the look up and the hidden HUD came from its own test aids |
| generated frames in NVForever | 16 pairs, three runs | `nvforever-framegen.txt` (`framegen.py`) | January 1, 2027, builds e5dbeaff8 and b4f258593, Goodsprings at 12:00, 1280x720, FSR Quality with `--frame-generation`, two hits of 60 (`NVF_PLAY_TEST_HIT`) and TriggerScreenSplatter 20 20 2 2, saved with `NVF_FRAME_GEN_CAPTURE_DIR`; the view is still in pairs 000 to 013 and moves in the last two |
| `clock` | 4 | `original-clock-fade.txt` (`measure.py ... fade`) | |

`rule.txt` is `rule.py`'s output for the jobs before `fresh2`, `rule-all.txt` the one for all jobs, and `model-darkening.txt` is `darkening.py`'s; they need no run of
the game.

Before these, two trial runs and the `view` job set up the place and the view; some starts of the
original ended before the first case (nothing is measured before it) and were started again.
