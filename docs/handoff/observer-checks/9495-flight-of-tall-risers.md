# How does the original walk up the Rivet City lab stairs and past the rotunda's pillars?

Priority: P3
Needs: Tale of Two Wastelands in the original engine; a person at the keyboard or a scripted
walk; `tcl` off; the debug position every few frames
Spec: #9495, [physics.md](../../spec-notes/physics.md) §6.9.8

NVForever climbs risers of up to 34 in a flight, also as its first riser, and steps up from the
gap between a pillar and a ledge no higher than 30 [design]. The heights at both places are
measured, the original's walk there is not.

1. Rivet City lab, the stairs at 0x0A053E87: walk, run and sprint up them, straight on. Report
   where the feet stop and for how long, if they do, and the feet's height on three treads.
2. Project Purity's rotunda, around (3040, -3) and (3041, -184): walk into the gap between the
   pillar and the low ledge from both sides. Report whether the player stops, slides round or
   steps up onto the ledge.
3. The gift shop's rubble 0x0A09C060: walk over it from (2462, -2704), heading 143. Report the
   path and whether it stops.
