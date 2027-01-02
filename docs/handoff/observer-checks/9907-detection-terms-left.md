# Which parts of the detection formula has nobody measured yet?

Priority: P3
Needs: the save `nvfairport`, xNVSE and JIP LN NVSE, the vanilla load order, unattended
Spec: #9907, [actor-behaviour.md](../../spec-notes/actor-behaviour.md) §2.1b (what is measured)

The jobs of `tools/capture/jobs/make_detection_jobs.py` settled the rest: do not run them again.
Copy one trial of them for each question below, on the same runway, three runs each.

1. **fSneakSeenMin.** Ours: the value above which a target is detected [hypothesis: the
   setting's name, #7365]. A target that reads about 60, the setting at 80 and back: does
   `GetDetected` go to 0 while it is raised? (det_10 set it to 60, which was not above the value.)
2. **fSneakNoticedMin.** Ours: the value above which a target is noticed [documented: GECK
   wiki]. A target that reads about −15 behind the detector's back, the setting at −20 and
   at −10: does JIP LN's `GetPCDetectionState` change?
3. **Asleep.** Ours: the detector's skill × 0.8 [documented: GECK wiki, fSneakSleepBonus]. An
   NPC lying in bed (it needs one that is in the save) against the same one awake.
4. **The perk entry point "Ignore Running During Detection".** Ours: running then sounds like
   walking [documented: GECK wiki]. The running trials of det_06 with a perk that has it.
5. **An NPC target beyond the reach.** It read −50 at 5,200 units, ours −35. At 5,000, 5,200
   and 6,000 units, a new NPC for each: is it the distance?
6. **Creatures as detectors and as targets.** Ours: their sound level scales the movement
   sound [hypothesis: detection.md §3].

Report for each the values before, while and after, with distance and line of sight.
