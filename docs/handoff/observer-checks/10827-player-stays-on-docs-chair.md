# What does an actor do when the player sits on the chair its package sends it to?

Priority: P3

Needs: a new game taken to Doc Mitchell's Vigor Tester; a person at the keyboard; a video or
screenshots; no add-on.

Spec: #10827, `docs/spec-notes/furniture.md` §7 ("A seat taken before the actor comes").

Ours [design]: the actor walks to the chair, stands by it while somebody else is on it, looks
again every 5 s and sits down once it is free (`fnv_ai::Ai::look_for_freed_seat`).

In the original:

1. Use the Vigor Tester and close it. When Doc Mitchell sets off for his chair
   (`DocMitchellChairREF`, `001055B8`), sit on that chair before he gets there.
2. Stay on it for a minute. Report whether he stands beside it, goes elsewhere, asks the
   player to move or sits down on it all the same.
3. Get up. Report whether he sits down, and after how many seconds.
4. Do it again, but get up only after he has come, then sit on the couch at once. Report
   whether he sits and the word test starts.
