# Original-game quest self-cast observer

The two runs in `timing-values.json` use Fallout: New Vegas 1.4.0.525, xNVSE 6.4.9, JIP LN 57.30, and capture plugin version 11. The active plugin list contained FalloutNV.esm and the authored observer fixture. The starting cell was GSDocMitchellHouse (00103DF9).

The three GEK script inputs and `build_probe.rs` generate the synthetic observer ESP. Build the generator as an example of the NVForever `fnv-script` crate with the crate’s normal dependencies. Run the generator with this directory and the checkout's `schemas/script/functions.json` as its two arguments. The generated ESP belongs in the isolated test installation only.

Load a private vanilla test save in the starting cell with NVFQuestTiming.esp active. Use the supplied capture job in the running game after load. It sets the observation sentinels before arming the quest, samples the two casts, holds the message box open for 120 capture loops, dismisses the box, and samples again. An unchanged -1 sentinel in the second GameMode block indicates that its assignment did not execute during the tested path.

The timing image is rendered from the recorded values. The scene image is the original game's save thumbnail taken after dismissal, in the second run.
