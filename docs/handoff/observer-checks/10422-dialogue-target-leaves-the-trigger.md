# Does a Dialogue package's actor talk to a player who left its trigger location on the way?

Priority: P2

Status: answered for parts 1 and 3 (captures p153b, p153c, p153d); part 2 is being
repeated (the original crashed).

Needs: a save at Hidden Valley before VMS55 starts (Paladin Ramos not met), the
bunker's entry room and Ramos's office; console only; no screenshots.

Spec: #10422, `docs/spec-notes/packages.md` §2 (Dialogue packages, the trigger location).

Ours [observed: the answer below]: Ramos (HVRamosEntryDialogPackage, trigger location
HVRamosTargetDialogTriggerREF 0x000A46CC) sets off once the player is in the box. If the
player walks out of the box into the office before he gets there, he does not talk there:
he goes back to his wait location and waits for the player to step into the box again.
The player report R-7F4XTH23 had him talk in the office, and the controls never came back.

In the original:

1. Step into the box, wait until Ramos is on his way, then walk into his office (out of
   the box) and stand there. Does he come to the office and talk there? Does he wait in
   the doorway, or go back to his place? Note the distance at which he speaks, if he
   does.
2. If he talks in the office, agree to see the Elder. Do the controls come back, and are
   the player and Ramos moved (to HiddenValley02)? If not, does stepping back into the
   box give the controls back?
3. If he does not talk there, step back into the box. Does he come up again and talk
   there?

Report: what Ramos does in each case, with times, and whether the controls came back.

## Answer [observed: base game, captures p153b, p153c, p153d]

- With the player out of the box (his office twice, the north hall once), Ramos came
  within 40 units, turned round, walked back to his place and said nothing. There was no
  second try in 80 s with the player outside.
- When the player walked back towards him, the talk opened with him 216 units away.
- Whether the controls come back afterwards is not known yet: the original crashed, and
  the run is being repeated.
