# How long is the silence between two responses of one dialogue line?

Priority: P2
Needs: a person at the keyboard, audio recording (or video with sound); a save near Primm's
NCR camp (Lt. Hayes) or any NPC with a multi-response line
Spec: #9017, [voice.md](../../spec-notes/voice.md) §8 "The pause between responses"

What NVForever does now: after each response of a line but the last it waits 0.5 s before
the next response's sound and subtitle begin; no pause follows the last response
[hypothesis: a player's estimate of the original, player report R-A3UAR43W]. Before #9017
the next response began the instant the sound before it ended [observed: the player's log].

In the original, talk to Lt. Hayes (PrimmHayesREF) and pick the line of topic
`LtHayesPrisonAttack` (INFO 0x000E528F, three responses), without clicking. Record the
game's audio. Then do the same for two or three other multi-response lines of other
speakers (a long line of Doc Mitchell or Sunny Smiles), and one SayTo line said in the world
if one with several responses is at hand.

Report, for each step from one response to the next:

- the silence between the end of one voice file and the start of the next (the audio
  track, to 0.05 s), and whether it is the same for every step and every speaker;
- when the subtitle changes: at the end of the first sound, or with the next sound;
- whether the last response is followed by a pause before the choices (or the line's end)
  appear;
- whether a click during the silence starts the next response at once.

A fixed length the same everywhere is likely a game setting; write it with the evidence
into voice.md §8 and change `RESPONSE_PAUSE_SECONDS` (or read the setting, if one is found
in the load order's GMST records).
