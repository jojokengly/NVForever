# Whose voice says a line recorded only for the record's own voice type?

Priority: P3
Needs: a save in which Orris's escort in Freeside has not begun, sound on
Spec: #10439, [voice.md](../../spec-notes/voice.md) §7

The Freeside gambler 0x001194E5 (base 0x001194D7) takes his Traits from a list whose picks
have other voices than his record's MaleAdult01Default. His greeting 0x001194C7 is recorded
in that voice only; his other lines are recorded in every voice the list can pick.
NVForever plays the picked voice where it has a file, else the record's own [hypothesis].

`player.moveto 001194E5` and talk to him. Write down whether the greeting is heard and,
with JIP LN, `GetActorVoiceType` on him. Reload from before he was first loaded a few times:
the pick can change. If the greeting is silent for a pick without the file, NVForever's
stand-in goes; if it is heard, compare the voice with his other lines'.
