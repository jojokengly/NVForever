# The steelyard trog and his brother: how long the scene takes, and what a shot changes

Priority: P3
Needs: Tale of Two Wastelands with The Pitt's steelyard reachable; unattended
Spec: #5333, [packages.md](../../spec-notes/packages.md) §3

That a finished Must Complete Travel is followed at once is answered [observed: job `p536`,
on a guard of the base game's add-on]. The scene itself has not been seen in the original:
the slave `DLC01FF007SlaveRef` and the trog `DLC01FF007TrogRef` go through a chain of such
packages, one per value of `DLC01FF.ff007stage`.

Enter the trigger (ThePitt.esm REFR, file FormID 0x0800B167, near (2863, 430) in
`DLC01SteelMillExterior`) and stay about 460 units off, in sight. From the trigger on, twice
a second or more, log `DLC01FF.ff007stage`, and for both actors `GetCurrentAIPackage`,
`GetCurrentAIProcedure`, `IsTalking`, `GetPos` and `GetDead`, until one of them is dead or 150 s
have passed.

Report:
1. The seconds from the trigger to each new value of `ff007stage`, to the first hit and to
   the slave's death.
2. Once more with the trog shot, not killed, at stage 3: whom does it attack, the player or
   the slave? (Ours: the slave, who kills it.)
