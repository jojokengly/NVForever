# RobCo Recon-Link | Pip-Boy 3000

Version 0.4.1 uses the Code Mods expansion with api = "0.3.1" and runtime = "luau".
Enable the full 3D wrist device for this mod. The feed has no flat HUD fallback.

## First flight

Face open space and press F6. The drone holds in front of your eyes for 1.5
seconds, then climbs into Orbit. Four counter-rotating fans, a spatial motor
loop and a warm searchlight follow the chassis. A daylight sensor based on
GameHour fades the lamp up through dusk. The engine can decline shadows when
its shadow budget is full.

Press Tab to raise the device. While deployed, opening Items, Stats or Data
connects the drone to pipboyscreen:0. The camera requests 512 by 384 at 60 Hz
by default. Tab or Escape lowers the arm and disconnects the camera. The drone
keeps flying. Backspace recalls it and gives the open page back to the game.

A second F6 or ReconDrone_PipBoy requests the same arm raise through
script.call("TogglePipBoy", nil, { 1003 }). The receiver slot is required.
Some builds only install script.call for API 0.2. In those builds use Tab
after deployment. ReconDrone_PipBoy returns 0 when the request is unavailable.

## Wrist controls

- Q / Page Up and R / Page Down cycle flight modes in either direction.
- Enter, E or Space cycles Optical (OPT), Amber CRT (CRT) and Thermal (THM).
- W / S or Up / Down changes Orbit radius, Follow distance or Pilot travel.
- A / D or Left / Right changes Orbit angle, Follow offset or Pilot bearing.
- Scroll up or down to climb or descend.
- Backspace recalls. Tab and Escape always belong to the engine.

The top left indicator shows ORB, FOL or PLT. The right shows the visor.
The lower scale shows remaining battery in ten steps. Thermal uses scene
brightness and available depth for false color. It does not measure body heat.
Pilot input is incremental. Each press sets a new waypoint or turns 12 degrees.
The pilot path checks terrain, forward clearance and a range limit. Orbit and
Follow are designed for open air.

## Capture commands

- ReconDrone_Deploy launches once and returns 1 if deployed.
- ReconDrone_PipBoy requests Stats or links an already open wrist page.
- ReconDrone_Mode [1|2|3] selects Orbit, Follow or Pilot. Omit to cycle.
- ReconDrone_Vision [1|2|3] selects Optical, Amber CRT or Thermal. Omit to cycle.
- ReconDrone_Recall removes the drone, link, lamp and rotor loop.
- ReconDrone_Demo selects Orbit and Amber CRT, then deploys.

Use the console from gameplay with the console closed between commands.
The optional auto_demo_deploy setting defaults to false. A new deployment
starts in Orbit after recall. The last visor selection persists until load.

## Development

Run python make_assets.py to regenerate both original GLBs and all four WAVs.
Run fnvtool codemod check . from this directory. For a live check, deploy
at midday and dusk, open the 3D wrist, cycle all three modes and filters,
and watch the landscape outside the arm for any tint. Lower with Tab and
Escape on separate runs. Recall and reopen Stats to verify vanilla navigation.
