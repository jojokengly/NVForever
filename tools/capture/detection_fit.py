#!/usr/bin/env python3
"""Compares the detection captures (`det_*.steps.json`, jobs/make_detection_jobs.py) with the
detection formula, reading by reading (#9907).

  python tools/capture/detection_fit.py report <out.jsonl>... [--all] [--tolerance 1]
  python tools/capture/detection_fit.py watch  <out.jsonl>...

`report`: for every trial the value the original gave, the one the formula gives for the
distance, light, movement and skills recorded with it, and the difference; only trials that
differ by more than the tolerance unless --all. `watch`: for the trials that ask what the
detector does, the time of the first detection and of the first fight, and when each ended.

The formula is the one of docs/spec-notes/actor-behaviour.md section 2.1 (with what the
runs of #9907 corrected: Sneak counts to 100, the run mode, the cloak), written out here
from that note and not from the engine, so a slip in one does not hide in the other. Exit
code 1 when a trial differs: that is a finding to explain, never a reason to widen the
tolerance.
"""
import argparse
import math
import os
import statistics
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "jobs"))

import capture_steps as cs  # noqa: E402
from make_detection_jobs import CONDITIONS, FIELDS  # noqa: E402

# The settings of section 2.1 with their defaults [documented: GECK wiki Category:Detection].
DEFAULTS = {
    "fSneakBaseValue": -35, "fSneakSkillMult": 0.5, "fSneakMaxDistance": 2500, "fSneakExteriorDistanceMult": 2,
    "fSneakDistanceAttenuationExponent": 2, "fSneakSoundLosMult": 0.1, "fSneakBootWeightBase": 12, "fSneakBootWeightMult": 0.5,
    "fSneakRunningMult": 1.5, "fSneakActionMult": 2, "fSneakSoundsMult": 1.6, "fSneakLightMoveMult": 0.01,
    "fSneakLightRunMult": 0.2, "fDetectionSneakLightMod": 0, "fSneakLightMult": 1.4,
    "fDetectionNightEyeBonus": 3, "fSneakPerceptionSkillMin": 10, "fSneakPerceptionSkillMax": 90, "fSneakAlertMod": 0.2,
    "fSneakSleepBonus": -0.2, "fSneakCombatMod": -0.4, "iSneakLevelBonus": 5, "iSneakStartBonus": 50,
    "iSneakStartBonusLevelPenatly": 10, "iMediumArmorStealthPenalty": 10, "iHeavyArmorStealthPenalty": 20,
}


def predict(r, settings=None):
    """The formula's value for one reading: a dict of FIELDS and CONDITIONS, plus `interior`,
    `armour` ("light", "medium", "heavy"), `armour_weight`, `action`. Not rounded.

    The original reads line of sight and field of view together (GetLineOfSight), so out of
    view and behind a wall cannot be told apart by it: `wall` says which."""
    g = dict(DEFAULTS, **(settings or {}))
    get = lambda k, d=0.0: float(r.get(k, d))  # noqa: E731
    reach = g["fSneakMaxDistance"] * (1 if r.get("interior") else g["fSneakExteriorDistanceMult"])
    a = max(0.0, (reach - get("distance")) / reach) ** g["fSneakDistanceAttenuationExponent"]
    # IsRunning tells the run mode, standing still too; the light bonus follows it, the sound
    # needs movement [observed: #9907, det_13].
    moving, running = get("moving") > 0, get("running") > 0
    step = 0.0
    if moving:
        step = (g["fSneakBootWeightBase"] + g["fSneakBootWeightMult"] * get("armour_weight")) * (g["fSneakRunningMult"] if running else 1)
    sound = a * (g["fSneakSoundLosMult"] if r.get("wall") else 1) * g["fSneakSoundsMult"] * (step + get("action") * g["fSneakActionMult"])
    level = get("light")
    if get("night_eye"):
        level = min(100.0, level * g["fDetectionNightEyeBonus"])
    motion = 1 + g["fSneakLightMoveMult"] * moving + g["fSneakLightRunMult"] * running
    # A cloak takes the whole visual term, whatever fSneakStealthboyMult says [observed: #9907,
    # det_08 and det_10].
    cloak = 0 if get("chameleon") >= 1 or get("invisibility") >= 1 else 1
    visual = a * (get("los") > 0) * (g["fDetectionSneakLightMod"] + level) * g["fSneakLightMult"] * motion * cloak
    skill = g["fSneakPerceptionSkillMin"] + (g["fSneakPerceptionSkillMax"] - g["fSneakPerceptionSkillMin"]) * get("perception") / 10
    fighting = get("in_combat") > 0
    state = 1 + g["fSneakAlertMod"] * fighting + g["fSneakCombatMod"] * (fighting and not get("on_target") > 0)
    hidden = 0.0
    if get("sneaking") > 0:
        lt, ld = get("target_level", 1), get("detector_level", 1)
        # Sneak counts to 100 at most [observed: #9907, det_04].
        hidden = (min(get("sneak"), 100) + g["iSneakLevelBonus"] * (lt - ld)
                  + max(g["iSneakStartBonus"] - g["iSneakStartBonusLevelPenatly"] * lt, 0)
                  - {"medium": g["iMediumArmorStealthPenalty"], "heavy": g["iHeavyArmorStealthPenalty"]}.get(r.get("armour"), 0))
    return g["fSneakBaseValue"] + sound + visual + g["fSneakSkillMult"] * (a * skill * state - hidden)


def as_shown(value):
    """GetDetectionValue is a whole number; the original drops the fraction [observed: #9907,
    det_02, det_03, det_04 and det_08; actor-behaviour.md section 2.1b]."""
    return math.trunc(value)


def parse_label(text):
    """"trial|k=v;k=v|007" -> (trial, {k: v}, 7)."""
    trial, keys, number = text.split("|")
    return trial, dict(k.split("=", 1) for k in keys.split(";") if k), int(number)


def numbers(text, names):
    values = str(text).split()
    if len(values) != len(names):
        raise cs.InputError(f"{len(values)} values for {len(names)} fields: {text!r}")
    return dict(zip(names, map(float, values)))


def readings(lines):
    """[(trial, keys, sample number, reading)] of one output, and the failed steps' labels."""
    _, results = cs.read_output(lines)
    out, failed, current = [], [], {}
    for rec in results:
        if "|" not in rec.get("label", ""):
            continue
        trial, keys, n = parse_label(rec["label"])
        if rec.get("error"):
            failed.append(f"{rec['label']} {rec.get('field')}: {rec['error']}")
            if rec.get("field") in ("c", "w"):
                current = {} if rec["field"] == "c" else current
            continue
        if rec["field"] == "c":
            current = numbers(rec["value"], CONDITIONS)
        elif rec["field"] == "w":
            current = dict(current, armour_weight=float(rec["value"]))
        elif rec["field"] == "s":
            r = dict(current, **numbers(rec["value"], FIELDS))
            r["interior"], r["armour"], r["wall"] = keys.get("interior") == "1", keys.get("armour"), keys.get("view") == "wall"
            if current:
                out.append((trial, keys, n, r))
            else:
                failed.append(f"{rec['label']}: no conditions recorded")
    return out, failed


def predicted(keys, r):
    changed = {}
    if "setting" in keys:
        name, value = keys["setting"].rsplit(":", 1)
        changed[name] = float(value)
    return as_shown(predict(r, changed))


def loud(trial, keys):
    """Noise events and shots pass in a moment: they are read as a course, not a value."""
    return "event" in keys or "shot" in keys


def group(rows):
    out = {}
    for trial, keys, n, r in rows:
        name = f"{trial} [{' '.join(f'{k}={v}' for k, v in sorted(keys.items()))}{' sneaking' if r['sneaking'] else ''}]"
        out.setdefault(name, []).append((trial, keys, n, r))
    return out


def report(rows, tolerance, show_all):
    """Lines of the comparison and how many trials differ."""
    lines, differ = [], 0
    for name, items in group(rows).items():
        # -100 is "not measured" [documented: catalogue notes, GetDetectionValue].
        items = [i for i in items if i[3]["value"] > -100]
        if not items:
            lines.append(f"NOT MEASURED  {name}")
            differ += 1
            continue
        trial, keys, _, _ = items[0]
        if loud(trial, keys):
            peak = max(i[3]["value"] for i in items)
            quiet = statistics.median(predicted(i[1], i[3]) for i in items)
            lines.append(f"course        {name}: peak {peak:g}, silent the formula gives {quiet:g}")
            continue
        errors = [i[3]["value"] - predicted(i[1], i[3]) for i in items]
        off = statistics.median(errors)
        bad = abs(off) > tolerance
        differ += bad
        if bad or show_all:
            seen = statistics.median(i[3]["value"] for i in items)
            lines.append(f"{'DIFFERS' if bad else 'agrees '}       {name}: original {seen:g}, formula {seen - off:g}, "
                         f"off by {off:+g} (n {len(items)}, from {min(errors):+g} to {max(errors):+g})")
    return lines, differ


def watch(rows):
    """When the detector first detected and first fought, in samples of the trial."""
    lines = []
    for name, items in group([r for r in rows if r[1].get("watch") == "1" or "state" in r[1]]).items():
        def span(field):
            at = [i[2] for i in items if i[3][field] > 0]
            return f"{min(at)}-{max(at)} ({len(at)} of {len(items)})" if at else "never"
        lines.append(f"{name}: detected {span('detected')}, in combat {span('in_combat')}, the target its foe {span('on_target')}, "
                     f"highest value {max(i[3]['value'] for i in items):g}")
    return lines


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("command", choices=("report", "watch"))
    p.add_argument("outputs", nargs="+")
    p.add_argument("--all", action="store_true", help="the trials that agree too")
    p.add_argument("--tolerance", type=float, default=1.0)
    args = p.parse_args(argv)
    code = 0
    for path in args.outputs:
        with open(path, encoding="utf-8") as f:
            rows, failed = readings(f)
        print(f"== {os.path.basename(path)}: {len(rows)} samples, {len(failed)} failed steps")
        for x in failed[:20]:
            print("failed        " + x)
        if args.command == "watch":
            print("\n".join(watch(rows)))
        else:
            lines, differ = report(rows, args.tolerance, args.all)
            if rows and not any(r["sneaking"] for _, _, _, r in rows):
                print("no sample has its target sneaking: the sneak switch did not take, the sneaking trials say nothing")
            print("\n".join(lines))
            print(f"{differ} of {len(group(rows))} trials differ by more than {args.tolerance:g}")
            code = code or int(differ > 0)
        code = code or (2 if failed else 0)
    return code


if __name__ == "__main__":
    sys.exit(main())
