#!/usr/bin/env python3
"""Writes the detection capture jobs (`det_*.steps.json`) into a folder: every input of
the detection formula, alone and combined, calm and in a fight, with the player and with an
NPC as the target (#9907). `../detection_fit.py` compares their output with the formula.

  python tools/capture/jobs/make_detection_jobs.py -o C:/fnv-private/capture/detection
  python tools/capture/capture_run.py --game "<FNV folder>" --save nvfairport C:/fnv-private/capture/detection/<job>.steps.json -o C:/fnv-private/capture/run.json

All have been run in the original three times (2026-12-25): they are kept as the probes that
the [observed: #9907, det_NN] claims name, and need no further run. What each one showed:
docs/spec-notes/actor-behaviour.md section 2.1b. The scripts and waits here are the ones that
ran. Since then only labels changed, so that det_03, det_05 and det_13 do not give two
conditions the same one, and det_03 reads the conditions once for each way of moving.

The jobs are not committed (19 files, some megabytes in all): write them again when needed.
They follow docs/spec-notes/xnvse-capture.md section 5 and need JIP LN NVSE. All start
from the save `nvfairport` and run unattended, one a launch; nothing is saved. No game data is stored
here: only script text, FormIDs and places already used by the captures cited in
docs/design/detection.md (the Searchlight Airport runway, Doc Mitchell's house and the
Goodsprings cave of the wave 7 probes).

A sample is two records: `s`, what changes (FIELDS), and `c`, what the trial set
(CONDITIONS). A label is `<trial>|<key>=<value>;...|<sample number>`: the keys are what the
records cannot show (detection_fit.py reads them).
"""
import argparse
import json
import math
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))

import capture_steps as cs  # noqa: E402

CTX = (cs.MASTERS, None)
PREFIX = "det_"
SAVE = "nvfairport"

NEUTRAL = "0x00104F07"      # base of the wave 7 probes' detector
HOSTILE = "0x0016BA69"      # the Powder Ganger of captures p52e and p53d
PLAYER_FACTION = "0x0001B2A4"
RUNWAY = "0x0013E74E"       # marker by the runway (wave 7 probes)
CAVE = "0x00156A98"         # marker in the Goodsprings cave (wave 7 probes)
HOUSE_CELL, HOUSE_CELL_ID = "GSDocMitchellHouse", "0x00103DF9"
HOUSE_WALL = "0x00103E6B"   # the player's spot behind a solid wall (wave 7 probes)
STEALTH_BOY = "0x00043E94"
PISTOL, PISTOL_AMMO = "0x000E3778", "0x0008ED03"        # 9mm Pistol
SHOTGUN, SHOTGUN_AMMO = "0x0008ED0B", "0x0008ECF5"      # Hunting Shotgun
ARMOR = {"light": "0x00020423", "medium": "0x00020420", "heavy": "0x0003307F"}

# The runway: the player here, detectors along this heading [observed: wave 7 probes, a
# clear line out to 5,200 units].
SPOT, HEADING = (33182.0, -118183.0, 6065.0), 75.0

FIELDS = ("value detected level los distance bearing light sneaking moving running in_combat on_target "
          "alerted pc_state x y").split()
CONDITIONS = "sneak target_level perception detector_level night_eye chameleon invisibility hour".split()

SETTLE = 90     # game loops after a change, several detection passes
LEFT, RIGHT, ATTACK, READY, ALWAYS_RUN = 2, 3, 4, 7, 10     # control codes [documented: GECK wiki TapControl]


# --------------------------------------------------------------------------- scripts

ROLES = {"A": "*detA", "B": "*detB", "C": "*detC"}


def body(lines, forms=()):
    """(declarations, statements): {0}, {1} the forms, {A} {B} {C} the placed actors. The
    variables' names are long on purpose: scripts with `rA`, `rN` and `rO` did not compile in
    the original [observed: #9907]."""
    n = cs.Names(*CTX)
    ops = [n.operand(f) for f in forms]
    text = "\n".join(lines)
    decls, setup = list(n.decls), list(n.setup)
    names = {}
    for role, key in ROLES.items():
        if "{" + role + "}" in text:
            names[role] = f"refAct{role}"
            decls.append(f"ref refAct{role}")
            setup.append(f'let refAct{role} := player.AuxVarGetRef "{key}"')
    return decls, setup + [x.format(*ops, **names) for x in lines]


def act(*lines, forms=(), decls=()):
    d, b = body(lines, forms)
    return {"script": cs.function(d + list(decls), b, returns_value=False)}


def record(parts, label, field):
    d, b = body([f"let fVal{i} := {p}" for i, p in enumerate(parts)])
    d += [f"float fVal{i}" for i in range(len(parts))]
    joined = ' + " " + '.join(f"($ fVal{i})" for i in range(len(parts)))
    return cs.query(cs.function(d, b + [f"SetFunctionValue ({joined})"]), label, field)


def wait(n):
    return {"frames": n}


def target_name(t):
    return "player" if t == "player" else "{" + t + "}"


def sample(label, target, detector="A"):
    a, t = "{" + detector + "}", target_name(target)
    return record([f"{a}.GetDetectionValue {t}", f"{a}.GetDetected {t}", f"{a}.GetDetectionLevel {t}",
                   f"{a}.GetLineOfSight {t}", f"{a}.GetDistance {t}", f"{a}.GetHeadingAngle {t}",
                   f"{t}.GetActorLightAmount", f"{t}.IsSneaking", f"{t}.IsMoving", f"{t}.IsRunning",
                   f"{a}.IsInCombat", f"{a}.IsCombatTarget {t}", f"{a}.GetIsAlerted", "GetPCDetectionState",
                   f"{t}.GetPos X", f"{t}.GetPos Y"], label, "s")


def conditions(label, target, detector="A"):
    a, t = "{" + detector + "}", target_name(target)
    return record([f"{t}.GetAV Sneak", f"{t}.GetLevel", f"{a}.GetAV Perception", f"{a}.GetLevel",
                   f"{a}.GetAV NightEye", f"{t}.GetAV Chameleon", f"{t}.GetAV Invisibility", "GameHour"], label, "c")


def label(trial, **keys):
    return f"{trial}|" + ";".join(f"{k}={v}" for k, v in sorted(keys.items()))


def worn(name, target):
    """The weight of the body armour (slot 2), a record of its own so that a failure costs
    no other reading; none worn leaves 0."""
    t = target_name(target)
    d, b = body([f"let refObj := {t}.GetEquippedObject 2", "if refObj", "  let fVal := GetWeight refObj", "endif", "SetFunctionValue fVal"])
    return cs.query(cs.function(d + ["ref refObj", "float fVal"], b), name, "w")


def read(trial, target="player", n=3, every=10, first=0, **keys):
    """The conditions once, then `n` samples, `every` game loops apart, numbered from `first`."""
    name = label(trial, target=target, **keys)
    out = [conditions(name + "|0", target), worn(name + "|0", target)] if first == 0 else []
    for i in range(first, first + n):
        out += [sample(f"{name}|{i:03d}", target), wait(every)]
    return out


# --------------------------------------------------------------------------- the stage

def spot(d, side=0.0):
    """`d` units along the runway from the player, `side` units to the right of the line."""
    h = math.radians(HEADING)
    return (round(SPOT[0] + d * math.sin(h) + side * math.cos(h), 2),
            round(SPOT[1] + d * math.cos(h) - side * math.sin(h), 2), SPOT[2])


def put(who, at, facing):
    o = "player" if who == "player" else "{" + who + "}"
    return act(*[f"{o}.SetPos {axis} {cs.number(v)}" for axis, v in zip("XYZ", at)],
               f"{o}.SetAngle Z {cs.number(facing % 360)}")


def place(role, base, at, facing, restrained=True, aggression=0, perception=5, level=1, ai=True, clock=12):
    """A new actor. Its factions go, so nobody helps or attacks it unasked; plenty of health.
    B, the NPC target, also loses its outfit, as the player does (`bare`). `clock`: the hour
    is set again, as a long job would otherwise run into the evening."""
    o = "{" + role + "}"
    extra = ["{B}.RemoveAllItems"] if role == "B" else []
    return ([] if clock is None else [act(f"SetGameHour {cs.number(clock)}")]) + [act("let refNew := player.PlaceAtMe {0} 1", f'player.AuxVarSetRef "{ROLES[role]}" refNew', forms=[base], decls=["ref refNew"]),
            wait(30),
            act(f"{o}.SetLevel {level}", *extra, f"{o}.RemoveFromAllFactions", f"{o}.SetAV Perception {perception}", f"{o}.SetAV Aggression {aggression}",
                f"{o}.SetAV Assistance 0", f"{o}.SetAV Confidence 4", f"{o}.SetAV Health 5000",
                f"{o}.SetRestrained {int(restrained)}", f"{o}.SetActorsAI {int(ai)}"),
            put(role, at, facing), wait(30)]


def remove(*roles):
    return [act(*[x for r in roles for x in ("{" + r + "}.StopCombat", "{" + r + "}.Disable", "{" + r + "}.MarkForDelete")]),
            wait(30)]


def friend_of_player(role="A"):
    """The attacker of an NPC joins the player's faction, so that it leaves the player alone."""
    return act("{" + role + "}.AddToFaction {0} 0", forms=[PLAYER_FACTION])


def npc_target():
    """The NPC target B in the player's place."""
    return place("B", NEUTRAL, SPOT, HEADING, clock=None) + [act("{B}.SetAV Sneak 50")]


def fresh(target):
    """A new NPC target for the next trial: after several SetForceSneak changes one stopped
    taking them [observed: #9907]. Nothing for the player."""
    return [] if target == "player" else remove("B") + npc_target()


def hour(h, weather="NVWastelandClear"):
    return [{"console": f"ForceWeather {weather} 1"}, act(f"SetGameHour {cs.number(h)}"), wait(30)]


def player_sneaks(on):
    return act(f"TogglePlayerSneaking {int(on)}")


def sneaks(target, on):
    return player_sneaks(on) if target == "player" else act(f"{target_name(target)}.SetForceSneak {int(on)}")


def bare():
    """The player's body armour off, so that its weight and class count for nothing."""
    return act("let refObj := player.GetEquippedObject 2", "if refObj", "  player.UnequipItem refObj 0 1", "endif", decls=["ref refObj"])


def aside():
    """The player out of it, for the trials between NPCs: 2,000 units over the spot without
    collision (tcl), near enough to keep the actors loaded. Not `tdetect`: it stops the
    NPCs detecting each other too [observed: #9907]."""
    return [player_sneaks(False), {"console": "tcl"}, wait(10),
            put("player", (SPOT[0], SPOT[1], SPOT[2] + 2000), HEADING), wait(120)]


def back():
    return [put("player", SPOT, HEADING), wait(10), {"console": "tcl"}, wait(120)]


def close_popup():
    """Closes the message the save opens with, which would stop the game's clock."""
    return [{"console": "CloseAllMenus"}, wait(60), act("if MenuMode 1001", "  con_CloseAllMenus", "endif"), wait(30)]


def runway(weather="NVWastelandClear", h=12):
    """God mode, the player at the spot, noon, nobody else about."""
    return (close_popup() + [{"console": "tgm"}, act("player.MoveTo {0}", forms=[RUNWAY]), wait(600), {"console": "CloseAllMenus"}, wait(60),
             {"console": "killall"}, wait(60)] + hour(h, weather) +
            [put("player", SPOT, HEADING), player_sneaks(False), bare(), act("player.SetAV Sneak 50", "TogglePipBoyLight 0"), wait(120)])


def finish():
    return [player_sneaks(False), act("TogglePipBoyLight 0", "player.SetAV Chameleon 0", "player.SetAV Invisibility 0"),
            {"console": "tgm"}]


def key(control, down):
    return act(f"let iK := GetControl {control}", f"{'HoldKey' if down else 'ReleaseKey'} iK", decls=["int iK"])


def always_run(on):
    """Switches the walk/run mode when IsRunning says that it is the other one (it reads the
    mode standing still too [documented: catalogue notes, IsRunning]). The run key held is
    not used: in p53d it did not make the player walk."""
    return act(f"if player.IsRunning != {int(on)}", f"  TapControl {ALWAYS_RUN}", "endif")


def moving_reads(trial, running, target="player", n=14, every=6, **keys):
    """The player to one side and back, sampled on the way."""
    out = [always_run(running), wait(20)]
    for control, side in ((LEFT, "left"), (RIGHT, "right")):
        out += [key(control, True), wait(30)] + read(trial, target, n, every, side=side, **keys) + [key(control, False), wait(30)]
    return out + [put("player", SPOT, HEADING), wait(30)]


def job(name, title, steps):
    j = cs.job(PREFIX + name, f"{SAVE}: the player goes to the Searchlight Airport runway by script. "
               f"Never saved; unattended (capture_run.py --save {SAVE}).", steps, cs.MASTERS)
    # One step a game loop (xnvse-capture.md), at 60 a second.
    minutes = sum(s.get("frames", 1) for s in j["steps"]) / 3600
    j["title"] = f"{title} (about {math.ceil(minutes)} min)"
    return j


# --------------------------------------------------------------------------- the jobs

DISTANCES = (50, 150, 300, 600, 1000, 1500, 2000, 2500, 3500, 4900, 5200)
TARGETS = ("player", "B")


def both_targets(per_target):
    """The same steps with the player as the target, then with the NPC B in the player's
    place and the player out of it (`aside`)."""
    out = per_target("player")
    out += aside() + place("B", NEUTRAL, SPOT, HEADING) + [act("{B}.SetAV Sneak 50")]
    return out + per_target("B") + remove("B") + back()


def distance():
    def per(t):
        out = place("A", NEUTRAL, spot(300), HEADING + 180)
        for d in DISTANCES:
            for facing, view in ((180, "front"), (0, "back")):
                for s in (0, 1):
                    out += [put("A", spot(d), HEADING + facing), sneaks(t, s), wait(SETTLE)] + read(f"d{d}", t, view=view)
        return out + [sneaks(t, 0)] + remove("A")
    return job("01_distance", "Detection by distance, in view and with the back turned, standing and sneaking; "
               "the player and an NPC as the target", runway() + both_targets(per) + finish())


def view_cone():
    out = place("A", NEUTRAL, spot(300), HEADING + 180)
    for off in (0, 45, 80, 85, 90, 93, 95, 97, 100, 110, 135, 180, -45, -85, -90, -93, -95, -97, -100, -135):
        for s in (0, 1):
            out += [put("A", spot(300), HEADING + 180 + off), player_sneaks(s), wait(SETTLE)]
            if off in (0, 180):
                out += [{"screenshot": f"det02_off{off}_s{s}"}]
            out += read("cone", off=off)
    return job("02_view_cone", "The edge of the detector's field of view, both sides",
               runway() + out + remove("A") + finish())


def interior():
    at = (1200.0, 1600.0, 7360.0)
    out = [{"console": "tgm"}, {"console": f"coc {HOUSE_CELL}"},
           {"until": cs.in_cell_until(HOUSE_CELL_ID, CTX), "max_frames": cs.DOOR_LOOPS}, wait(cs.AFTER_DOOR_FRAMES),
           {"console": "CloseAllMenus"}, wait(60), act("player.SetAV Sneak 50", "TogglePipBoyLight 0"), bare(), put("player", at, 90)]
    out += place("A", NEUTRAL, (1350.0, 1600.0, 7360.0), 270)
    for d in (150, 250, 400):
        for facing, view in ((270, "front"), (90, "back")):
            for s in (0, 1):
                out += [put("A", (at[0] + d, at[1], at[2]), facing), player_sneaks(s), wait(SETTLE)]
                out += read(f"d{d}", interior=1, view=view)
    out += [player_sneaks(0), act("player.MoveTo {0}", forms=[HOUSE_WALL]), wait(120), put("A", (2257.0, 1950.0, 7360.0), 0)]
    for skill in (0, 15, 50, 85, 100):
        out += [act(f"player.SetAV Sneak {skill}")]
        for s in (0, 1):
            out += [player_sneaks(s), wait(SETTLE)] + read(f"wall_sneak{skill}", interior=1, view="wall")
    out += [act("player.SetAV Sneak 50"), player_sneaks(0)]
    out += moving_wall_reads()
    return job("03_interior_wall", "Indoors: distance, back turned, and behind a wall by Sneak and by movement",
               out + remove("A") + finish())


def moving_wall_reads():
    """Heard through a wall: running and walking a short way to and fro."""
    out = []
    for run in (1, 0):
        out += [always_run(run), wait(20)]
        for leg, control in enumerate((LEFT, RIGHT, LEFT, RIGHT)):
            out += [key(control, True), wait(12)]
            out += read("wall_moving", n=4, every=6, first=4 * leg, interior=1, run=run, view="wall")
            out += [key(control, False), wait(20)]
    return out


def sneak_and_levels():
    out = place("A", NEUTRAL, spot(600), HEADING) + [player_sneaks(1)]
    for skill in (0, 10, 15, 25, 50, 75, 80, 85, 90, 95, 100):
        out += [act(f"player.SetAV Sneak {skill}"), wait(SETTLE)] + read(f"skill{skill}", view="back")
    # Over 100, as a Stealth Boy's bonus makes it: does the formula cap the skill?
    for bonus in (25, 100):
        out += [act("player.SetAV Sneak 100", f"player.ModAV Sneak {bonus}"), wait(SETTLE)] + read(f"skill100_plus{bonus}", view="back")
        out += [act(f"player.ModAV Sneak -{bonus}")]
    out += [act("player.SetAV Sneak 50")]
    for level in (1, 3, 5, 10, 20, 50):
        out += [act("{A}.SetLevel " + str(level)), wait(SETTLE)] + read(f"detector_level{level}", view="back")
    out += [act("{A}.SetLevel 1")]
    for per in (1, 3, 5, 7, 10):
        for s in (0, 1):
            out += [act("{A}.SetAV Perception " + str(per)), player_sneaks(s), wait(SETTLE)] + read(f"perception{per}", view="back")
    out += [act("{A}.SetAV Perception 5"), player_sneaks(1)]
    for name, form in ARMOR.items():
        out += [act("player.AddItem {0} 1 1", "player.EquipItem {0} 0 1", forms=[form]), wait(SETTLE)]
        out += read(f"armour_{name}", view="back", armour=name)
        out += [act("player.UnequipItem {0} 0 1", "player.RemoveItem {0} 1 1", forms=[form]), wait(30)]
    # The target's own level, on an NPC (the player's level is left alone).
    out += aside() + place("B", NEUTRAL, SPOT, HEADING)
    out += [act("{B}.SetForceSneak 1")]
    for level in (1, 3, 5, 10, 20, 50):
        out += [act("{B}.SetLevel " + str(level), "{B}.SetAV Sneak 50"), wait(SETTLE)] + read(f"target_level{level}", "B", view="back")
    return job("04_sneak_levels", "Sneak 0 to 100 and over, both levels, Perception, armour class; the detector's back "
               "turned, so only the skills count", runway() + out + remove("A", "B") + back() + finish())


LIGHTS = (("noon_clear", 12, "NVWastelandClear"), ("night_clear", 0, "NVWastelandClear"),
          ("night_hazy", 0, "NVWastelandHazy"), ("dusk_clear", 20.5, "NVWastelandClear"), ("storm", 12, "HVDustStorm"))


def light():
    def per(t):
        out = place("A", NEUTRAL, spot(300), HEADING + 180)
        for name, h, weather in LIGHTS:
            out += hour(h, weather) + [wait(300)]
            for d in (300, 1000, 2000):
                for s in (0, 1):
                    out += [put("A", spot(d), HEADING + 180), sneaks(t, s), wait(SETTLE)] + read(f"{name}_d{d}", t, view="front")
            out += [sneaks(t, 0), put("A", spot(1000), HEADING + 180), act("{A}.SetAV NightEye 1"), wait(SETTLE)]
            out += read(f"{name}_night_eye", t, view="front") + [act("{A}.SetAV NightEye 0")]
            if t == "player":
                for d in (300, 1000):
                    out += [act("TogglePipBoyLight 1"), put("A", spot(d), HEADING + 180), wait(SETTLE)]
                    out += read(f"{name}_pipboy_d{d}", t, view="front", pipboy=1)
                out += [act("TogglePipBoyLight 0")]
        return out + remove("A") + hour(12)
    cave = [act("player.MoveTo {0}", forms=[CAVE]), wait(600)]
    cave += [act('let refNew := player.PlaceAtMe {0} 1', 'player.AuxVarSetRef "*detA" refNew', forms=[NEUTRAL], decls=["ref refNew"]), wait(30),
             act("{A}.SetLevel 1", "{A}.SetAV Perception 5", "{A}.SetAV Aggression 0", "{A}.SetRestrained 1", "{A}.RemoveFromAllFactions"),
             put("A", (1251.0, 7927.0, 306.0), 180)]
    for eye in (0, 1):
        for pip in (0, 1):
            for s in (0, 1):
                cave += [act("{A}.SetAV NightEye " + str(eye), f"TogglePipBoyLight {pip}"), player_sneaks(s), wait(SETTLE)]
                cave += read("cave", eye=eye, interior=1, pipboy=pip)
    return job("05_light", "Five outdoor light levels and a dark cave, the Pip-Boy light, Night Eye; the player and an NPC "
               "as the target", runway() + both_targets(per) + cave + remove("A") + finish())


def movement():
    out = place("A", NEUTRAL, spot(600), HEADING + 180)
    for armour in ("none", "heavy"):
        if armour != "none":
            out += [act("player.AddItem {0} 1 1", "player.EquipItem {0} 0 1", forms=[ARMOR[armour]]), wait(60)]
        for view, facing in (("front", 180), ("back", 0)):
            for s in (0, 1):
                out += [put("A", spot(600), HEADING + facing), player_sneaks(s), wait(SETTLE)]
                out += read("still", view=view, armour=armour)
                for run in (0, 1):
                    out += moving_reads("run" if run else "walk", run, view=view, armour=armour)
        if armour != "none":
            out += [act("player.UnequipItem {0} 0 1", "player.RemoveItem {0} 1 1", forms=[ARMOR[armour]])]
    # An NPC target that walks: set free, it goes about its own package.
    out += aside() + place("B", NEUTRAL, SPOT, HEADING + 90, restrained=False)
    out += [act("{B}.EvaluatePackage")]
    out += [put("A", spot(600), HEADING)] + read("npc_moves", "B", n=80, every=15, view="back")
    return job("06_movement", "Still, walking and running, standing and sneaking, bare and in heavy armour, seen and only "
               "heard; an NPC walking", runway() + out + remove("A", "B") + back() + finish())


def sounds():
    out = []
    for owner in ("player", "B"):
        if owner == "B":
            out += aside() + place("B", NEUTRAL, SPOT, HEADING)
        for view, facing in (("front", 180), ("back", 0)):
            for d in (500, 1500, 3000):
                for level in (10, 50, 100):
                    out += place("A", HOSTILE, spot(d), HEADING + facing, aggression=2)
                    out += [friend_of_player()] if owner == "B" else []
                    out += [sneaks(owner, 1), wait(SETTLE)]
                    o = target_name(owner)
                    out += [act(f"{o}.CreateDetectionEvent {o} {level} 0")]
                    out += read(f"event{level}_d{d}", owner, n=16, every=6, view=view, event=level) + remove("A")
        out += [sneaks(owner, 0)]
    out += remove("B") + back() + shots()
    return job("07_sounds", "Noise events at three levels made by the player and by an NPC, and real shots, seen and only heard",
               runway() + out + finish())


def shots():
    """Real shots past a detector whose back is turned, the player sneaking."""
    out = []
    for gun, ammo, name in ((PISTOL, PISTOL_AMMO, "pistol"), (SHOTGUN, SHOTGUN_AMMO, "shotgun")):
        out += [act("player.AddItem {0} 1 1", "player.AddItem {1} 50 1", "player.EquipItem {0} 0 1", forms=[gun, ammo]), wait(120),
                act("if player.IsWeaponOut == 0", f"  TapControl {READY}", "endif"), wait(120)]
        for d in (500, 1500, 3000):
            out += place("A", HOSTILE, spot(d, side=200), HEADING, aggression=2) + [player_sneaks(1), wait(SETTLE)]
            out += [act(f"TapControl {ATTACK}")] + read(f"shot_{name}_d{d}", n=30, every=4, view="back", shot=name) + remove("A")
        out += [act("player.UnequipItem {0} 0 1", "player.RemoveItem {0} 1 1", forms=[gun]), wait(60)]
    return out


def shots_alone():
    return job("07b_shots", "The real shots of det_07_sounds alone", runway() + shots() + finish())


CLOAKS = (("chameleon1", "Chameleon", 1), ("chameleon50", "Chameleon", 50), ("invisibility1", "Invisibility", 1))


def cloak():
    def cloaked(t, d, name):
        out = []
        for s in (0, 1):
            out += [sneaks(t, s), wait(SETTLE)] + read(f"{name}_d{d}", t, view="front")
        return out + [sneaks(t, 0)]

    def per(t):
        o = target_name(t)
        out = place("A", NEUTRAL, spot(300), HEADING + 180)
        for d in (100, 300, 600, 1200):
            out += [put("A", spot(d), HEADING + 180)] + cloaked(t, d, "bare")
            for name, av, v in CLOAKS:
                out += [act(f"{o}.SetAV {av} {v}")] + cloaked(t, d, name) + [act(f"{o}.SetAV {av} 0")]
        out += [act(f"{o}.AddItem {{0}} 1 1", f"{o}.EquipItem {{0}} 0 1", forms=[STEALTH_BOY]), wait(120)]
        for d in (100, 300, 600, 1200):
            out += [put("A", spot(d), HEADING + 180)] + cloaked(t, d, "stealth_boy")
        if t == "player":
            out += [put("A", spot(600), HEADING + 180)]
            for s in (0, 1):
                out += [player_sneaks(s), wait(30)]
                for run in (0, 1):
                    out += moving_reads("stealth_boy_" + ("run" if run else "walk"), run, view="front")
        return out + [sneaks(t, 0), act(f"{o}.DispelAllSpells")] + remove("A")
    return job("08_cloak", "Chameleon, Invisibility and a real Stealth Boy: standing, sneaking, walking, running; the player and "
               "an NPC as the target", runway() + both_targets(per) + finish())


STATES = ("calm", "own", "other", "alerted")


def states():
    """The same reading with the detector calm, fighting the target, fighting a third actor
    and alerted. A fighter moves, so its samples carry their own distance and sight."""
    def one(t, state, s, name, before=(), after=(), clock=12):
        out = fresh(t) + place("A", NEUTRAL, spot(700), HEADING + 180, restrained=state == "calm", clock=clock)
        out += [sneaks(t, s)] + list(before)
        if state == "other":
            out += place("C", NEUTRAL, spot(700, side=350), HEADING, clock=clock) + [act("{A}.StartCombat {C}")]
        elif state == "own":
            out += [act("{A}.StartCombat " + target_name(t))]
        elif state == "alerted":
            out += [act("{A}.SetAlert 1")]
        out += [wait(60)] + read(name, t, n=24, every=15, state=state)
        return out + list(after) + [sneaks(t, 0)] + remove(*(("A", "C") if state == "other" else ("A",)))

    def per(t):
        o, out = target_name(t), []
        for state in STATES:
            for s in (0, 1):
                out += one(t, state, s, "lit")
                out += one(t, state, s, "cloaked", [act(f"{o}.SetAV Chameleon 75")], [act(f"{o}.SetAV Chameleon 0")])
        out += hour(0, "NVWastelandHazy") + [wait(300)]
        for state in STATES:
            for s in (0, 1):
                out += one(t, state, s, "dark", clock=0)
        return out + hour(12)
    return job("09_states", "The detector calm, alerted, fighting the target and fighting someone else, each lit, dark and "
               "cloaked, standing and sneaking; the player and an NPC as the target",
               runway() + both_targets(per) + finish())


# (setting, the changed value, how the target is read). A setting that the formula uses as we
# think moves the value by what detection_fit.py computes; one it ignores moves nothing.
SETTINGS = (("fSneakBaseValue", -10, "still"), ("fSneakSkillMult", 1, "still"), ("fSneakMaxDistance", 1500, "still"),
            ("fSneakExteriorDistanceMult", 1, "still"), ("fSneakDistanceAttenuationExponent", 1, "still"),
            ("fSneakLightMult", 0.7, "still"), ("fDetectionSneakLightMod", 25, "still"),
            ("fSneakPerceptionSkillMin", 40, "still"), ("fSneakPerceptionSkillMax", 50, "still"),
            ("fDetectionNightEyeBonus", 1, "still"), ("iSneakLevelBonus", 20, "still"), ("iSneakStartBonus", 100, "still"),
            ("iSneakStartBonusLevelPenatly", 40, "still"), ("fSneakNoticedMin", -60, "still"), ("fSneakSeenMin", 60, "still"),
            ("fDetectionViewCone", 90, "side"), ("fSneakStealthboyMult", 0.5, "cloak"),
            ("fSneakBootWeightBase", 40, "run"), ("fSneakBootWeightMult", 3, "run"), ("fSneakRunningMult", 4, "run"),
            ("fSneakSoundsMult", 4, "run"), ("fSneakLightMoveMult", 0.5, "run"), ("fSneakLightRunMult", 1, "run"),
            ("fSneakAlertMod", 1, "own"), ("fSneakCombatMod", -0.9, "other"))


def settings():
    """Each setting changed alone, read before, while changed and after it is put back."""
    out = []
    for name, value, how in SETTINGS:
        side = 60 if how == "side" else 0
        out += place("A", NEUTRAL, spot(600), HEADING + 180 + side, restrained=how not in ("own", "other"))
        out += [{"remember": cs.function(["float fVal"], [f'let fVal := GetNumericGameSetting "{name}"', "SetFunctionValue fVal"]), "as": "old"}]
        if how == "cloak":
            out += [act("player.SetAV Chameleon 75")]
        if how == "own":
            out += [act("{A}.StartCombat player"), wait(60)]
        if how == "other":
            out += place("C", NEUTRAL, spot(600, side=350), HEADING) + [act("{A}.StartCombat {C}"), wait(60)]
        for phase, setting in (("before", None), ("changed", cs.number(value)), ("after", "%{old}")):
            if setting is not None:
                line = f'SetNumericGameSetting "{name}" {setting}'
                out += [{"script": cs.function([], [line], returns_value=False)}, wait(30)]
            keys = {"setting": f"{name}:{cs.number(value)}"} if phase == "changed" else {}
            if how == "run":
                out += moving_reads(f"{name}_{phase}", 1, n=8, **keys)
                continue
            for s in (0, 1):
                out += [player_sneaks(s), wait(SETTLE)] + read(f"{name}_{phase}", state=how if how in ("own", "other") else "calm", **keys)
            out += [player_sneaks(0)]
        out += [act("player.SetAV Chameleon 0")] + remove(*(("A", "C") if how == "other" else ("A",)))
    return job("10_settings", "Each detection game setting changed alone: which term it moves",
               runway() + out + finish())


def reactions():
    """Six jobs: one of all the trials was too long for one launch.

    What a hostile that knows nothing of its target does about it, for 20 s: seen, or only
    heard with its back turned; cloaked and not. Its AI is off until the target is ready."""
    def one(t, name, view, d, cloak, s, move):
        o = target_name(t)
        out = fresh(t) + place("A", HOSTILE, spot(d), HEADING + (180 if view == "front" else 0), restrained=False, aggression=2, ai=False)
        out += [] if t == "player" else [friend_of_player()]
        out += [act(f"{o}.SetAV Chameleon {cloak}"), sneaks(t, s), wait(60)]
        if move:
            out += [always_run(move == "run"), wait(20)]
        out += [act("{A}.SetActorsAI 1")]
        # 20 s; a moving player goes to and fro, about 800 units each way when running.
        for leg in range(8):
            control = LEFT if leg % 2 == 0 else RIGHT
            out += ([key(control, True)] if move else []) + read(name, t, n=10, every=15, first=10 * leg, view=view, watch=1)
            out += [key(control, False)] if move else []
        return out + [act(f"{o}.SetAV Chameleon 0"), sneaks(t, 0)] + remove("A") + (
            [put("player", SPOT, HEADING), wait(120)] if t == "player" else [])

    def part(letter, t, d, views):
        out = []
        for view in views:
            for cloak_av in (0, 75):
                for s in (0, 1):
                    for move in (None, "walk", "run") if t == "player" else (None,):
                        out += one(t, f"react_{move or 'still'}_d{d}_cloak{cloak_av}", view, d, cloak_av, s, move)
        if t != "player":
            out = aside() + out + remove("B") + back()
        who = "the player" if t == "player" else "an NPC"
        return job(f"11{letter}_reaction", f"Does an unaware hostile search or fight: {who} at {d} units, its {' and '.join(views)} "
                   "turned, cloaked or not, standing and sneaking", runway() + out + finish())

    return [part("a", "player", 300, ("front",)), part("b", "player", 300, ("back",)),
            part("c", "player", 1000, ("front",)), part("d", "player", 1000, ("back",)),
            part("e", "B", 300, ("front", "back")), part("f", "B", 1000, ("front", "back"))]


def cloak_in_a_fight():
    """The target cloaks 8 s into a fight: how long it stays a target, still and moving."""
    def per(t):
        o, out = target_name(t), []
        for d in (300, 1000):
            for s in (0, 1):
                for how in ("bare", "cloak"):
                    out += fresh(t) + place("A", HOSTILE, spot(d), HEADING + 180, restrained=False, aggression=2)
                    out += [] if t == "player" else [friend_of_player()]
                    out += [act("{A}.StartCombat " + o), wait(480)] + [sneaks(t, s)]
                    if how == "cloak":
                        out += [act(f"{o}.SetAV Chameleon 75")]
                    out += read(f"fight_{how}_d{d}", t, n=80, every=20, watch=1)
                    out += [act(f"{o}.SetAV Chameleon 0"), sneaks(t, 0)] + remove("A")
        return out
    return job("12_cloak_in_a_fight", "A target that sneaks or cloaks during a fight: when it is lost",
               runway() + both_targets(per) + finish())


def run_mode():
    """Does the light bonus for running need movement, or only the run mode?"""
    out = place("A", NEUTRAL, spot(300), HEADING + 180)
    for name, h in (("noon", 12), ("night", 0)):
        out += hour(h) + [wait(300)]
        for turn, mode in enumerate((1, 0, 1, 0)):
            out += [always_run(mode), wait(30)]
            for facing, view in ((180, "front"), (0, "back")):
                for s in (0, 1):
                    out += [put("A", spot(300), HEADING + facing), player_sneaks(s), wait(SETTLE)] + read(f"{name}_mode{mode}", view=view, turn=turn // 2)
        out += [always_run(1), player_sneaks(0)]
    return job("13_run_mode", "Standing still in the run and the walk mode, seen and not, noon and night",
               runway() + out + remove("A") + finish())


def all_jobs():
    return [distance(), view_cone(), interior(), sneak_and_levels(), light(), movement(), sounds(), shots_alone(), cloak(),
            states(), settings(), *reactions(), cloak_in_a_fight(), run_mode()]


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("-o", "--out", required=True, help="the folder to write the jobs into (outside the repository)")
    out = p.parse_args(argv).out
    os.makedirs(out, exist_ok=True)
    for j in all_jobs():
        path = os.path.join(out, j["name"] + ".steps.json")
        with open(path, "w", encoding="utf-8", newline="\n") as f:
            json.dump(j, f, indent=1)
            f.write("\n")
        print(f"{path}: {j['title']}")


if __name__ == "__main__":
    main()
