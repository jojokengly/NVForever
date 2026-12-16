# Tactical Grapple

Hold **G** to cast at a surface inside the amber brackets. Release to coast.
**X** changes the next cast between Zip-Pull and Swing. **C** vaults a nearby
ledge with room on top. Press **Space** during a swing to kick off along the
direction of travel. **F8** opens the rig settings.

## Reading the sight

A lock closes around the crosshair and shows the range in metres. The sight
goes quiet on a miss. Swing needs a point above eye level. Aim along a roof's
edge, with room to pass beside it. A running jump gives the line a tangent
to carry through the arc. Movement keys steer while airborne.

The thin line below the sight shows tension while attached and drains over
the landing cushion after release. The shorter orange line is the recast
delay. Defaults are 3.5 seconds of protection and 0.75 seconds to recast.
Protection applies only to the player's fall damage. F8 changes are live for
this session. Set startup values in config.toml.

## Goodsprings route

Start in the street south of the Prospector Saloon and General Store with
the buildings loaded. Run `Grapple_Demo` and close the console. The first
cast searches for a high collision near the storefronts, then eases onto
the lip. After touchdown it searches again for a swing across the gap.
Use `Grapple_Demo spring` or `Grapple_Demo pendulum` to run one leg.
Press G to cancel. The route uses the player's actual position and collision
geometry. If no eligible surface is visible, that leg is skipped. The
showcase can search out to 3,400 units even with a shorter manual range.

`Grapple_Fire` toggles a cast at the crosshair. `Grapple_Mode spring` and
`Grapple_Mode pendulum` select a mode. `Grapple_Panel 1` opens settings and
`Grapple_Panel 0` closes them.

## Package

Code Mods API 0.3, Luau. No ESP required. Run `python make_audio.py` to
regenerate the five original mono cues, including the looping wind bed.
Check this folder with `fnvtool codemod check .`. For a gameplay check,
try a sky miss, a low vault, both demo legs, manual release and an F8
cancel. Verify that the camera, wind, cable and fall protection all clear.
