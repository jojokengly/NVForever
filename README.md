# Original-game quest self-cast observer

The two runs in `timing-values.json` use Fallout: New Vegas 1.4.0.525, xNVSE 6.4.9, JIP LN 57.30, and capture plugin version 11. The active plugin list contained FalloutNV.esm and the authored observer fixture. The starting cell was GSDocMitchellHouse (00103DF9).

The three GEK script inputs and `build_probe.rs` generate the synthetic observer ESP. Build the generator as an example of the NVForever `fnv-script` crate with the crate’s normal dependencies. Run the generator with this directory and the checkout's `schemas/script/functions.json` as its two arguments. The generated ESP belongs in the isolated test installation only.

Load a private vanilla test save in the starting cell with NVFQuestTiming.esp active. Use the supplied capture job in the running game after load. It sets the observation sentinels before arming the quest, samples the two casts, holds the message box open for 120 capture loops, dismisses the box, and samples again. An unchanged -1 sentinel in the second GameMode block indicates that its assignment did not execute during the tested path.

The timing image is rendered from the recorded values. The scene image is the original game's save thumbnail taken after dismissal, in the second run.

## NVForever comparison on #5557

The comparison used PR head `b1a78081b2fa67a68f5cabe28c96cd5bcf0de61f`, the same authored observer ESP as the original runs, and its original-game starting cell and position in Doc Mitchell's house. The observer's readouts agree for the inline GameMode count, the marker seen by the effect, and the next quest tick. NVForever also writes `2` to the second-block readout, which stayed at its `-1` sentinel in the original runs. While the message box was open, NVForever had already started the MenuMode effect once and it saw marker `3`. Original Fallout: New Vegas started the effect after the box closed and it saw marker `4`.

A separate NVForever run used B42 Quickthrow 3.1b, a 9mm pistol, five frag grenades, and a single G hold queued for 0.65 s. It started the first-person animation, drew one frag grenade in flight, recorded its explosion, reduced inventory to four and kept the pistol equipped. The original game loaded the same mod and inventory. Its game-script input attempt did not register G and left all five grenades, so the gameplay run has no original-game timing comparison.

- [Recorded values and timestamped NVForever events](nvforever-comparison-values.json)
- [NVForever frag grenade in flight below the crosshair](nvforever-quickthrow-in-flight.png)
- [NVForever message box open during the timing measurement](nvforever-message-box-held.png)
