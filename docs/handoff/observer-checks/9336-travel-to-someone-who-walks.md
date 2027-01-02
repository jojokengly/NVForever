# Does a walk to a person follow them when they walk on?

Priority: P2
Needs: the AI observer or a script log; no one at the keyboard
Spec: #9336, [packages.md](../../spec-notes/packages.md)

A Travel package whose location is an actor ("near reference"): does the walker go to where
that actor stood when the package began, or to where the actor is now?

Ours: to where the actor is now, through doors too; once within the package's radius it has
arrived, chooses its next package as after any Travel, and sets off again if the actor walks on while the
package is still the one chosen [hypothesis].

Find a Travel package with a person as its location (Fallout 3's MS08, 0x0A063BEA in TTW, has
Harkness go up to Zimmer). Start it, move the person 2,000 units off while the walker is on
the way, and log the walker's position, procedure and destination every second. Then, once it
has arrived, move the person away again and see whether it sets off after them. Last, have
the person go through a load door, on the way and after the arrival, and do that with the
player as the person too.
