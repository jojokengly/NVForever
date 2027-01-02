# Does a Nightkin whose record names no voice type speak?

Priority: P3
Needs: any save outdoors, sound on, a person listening (or a recording of the sound)
Spec: #10438, [voice.md](../../spec-notes/voice.md) §7

The Nightkin sniper on Black Mountain (reference 0x000E79D0, base 0x000E794E) has no voice
type; 11 more Nightkin records have none either. Their alert, combat and death lines are
recorded, in the super mutant voice's folder. NVForever says them silent, with the subtitle
[hypothesis: no field of the record leads to that folder].

`player.moveto 000E79D0`, walk off some 20 m, let him notice you, and fight him
(`tgm` on). With general subtitles on, write down each line shown and whether it was heard,
and in which voice. Then the same with a Nightkin whose record names a voice, as a check
that such lines can be heard there at all.

If he is heard, note whether every line is in the same voice: the fallback could follow the
creature type or the line's recordings.
