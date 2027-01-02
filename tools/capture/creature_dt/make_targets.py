"""Write the in-game scripts that measure DR and DT for blasts, and for shots at an NPC (issue 10893).

Jobs: aim, the player shoots an NCR trooper with a 10mm Pistol; blasts, an explosion placed on an NCR trooper and on the player.
Usage: python make_targets.py OUTDIR [aim|blasts] [moveto]      (run_original.py plays them; moveto: for NVForever only)
The way to the Searchlight Airport runway, the main loop and the log's first lines are make_scripts.py's. The same rules hold: only
documented script functions, and nothing reads or patches a game binary. The player stands still with nothing worn; a target has
everything taken away, 20000 Health and the DR and DT of each step. Shots are Player.FireWeapon with no spread, as in
tools/capture/damage_parity.py; blasts are an explosion placed with PlaceAtMe, so they have no weapon and nobody's skills.
Log, fields split by "|", beside make_scripts.py's RUN, GO, WAY, DID, JIP, FAIL and DONE:
  CHECK|time|case|ok|x|y|target there and alive|its distance|its DR|DT|Health|difficulty|player's Health
  CASE|time|case|name
  STEP|time|case|step|DR wanted (-1: left as it is)|DT wanted|DR read|DT read
  SHOT|time|case|step|shot|distance|target's x|y|z
  HIT|time|case|step|DR read|DT read|Health lost
  MORE|critical|JIP's damage of the hit|its base damage|its limb damage|body part|by an explosion     belongs to the HIT above it
  END|time|case
"""
import json
import sys
from pathlib import Path

import make_scripts as ms

s, g, udf, log, call, did = ms.s, ms.g, ms.udf, ms.log, ms.call, ms.did
NV = ms.NV
TROOPER, PLAYER = ("FE239", 85), None   # base, height of the torso above the feet (damage_parity.matrix.json)
PISTOL = ("434F", "4241")   # weapon, ammunition
GRENADE, MINE = "179DA", "7078B"   # GrenadeFragExplosion, MineFragExplosion
BLAST = [(0, 0), (50, 0), (0, 20), (50, 20), (0, 200), (50, 200)]
# name, target, weapon and ammunition or an explosion, steps (DR, DT), shots per step
CASES = {
    "aim": [("Trooper, 10mm", TROOPER, PISTOL, [(0, 0), (30, 5)], 4)],
    "blasts": [("Trooper, frag grenade blast", TROOPER, GRENADE, BLAST, 4),
               ("Player, frag grenade blast", PLAYER, GRENADE, BLAST, 4),
               ("Player, frag mine blast", PLAYER, MINE, BLAST, 4)]}
JOBS = tuple(CASES)
GAP, BLAST_GAP, BACK = 1.5, 6, 4   # seconds between shots, between blasts, and from a blast to putting everyone back
EYE = 120   # the height a standing player's shots leave from
SECONDS = dict(aim=200, blasts=900)


def parts(job):
    """One start of the game for each case: a crash then costs one case."""
    return [[c] for c in CASES[job]]


def chain(var, items):
    """if/elseif on var, one block of lines per item."""
    out = []
    for i, lines in enumerate(items):
        out += [f"{'if' if i == 0 else 'elseif'} {var} == {i}", *["  " + x for x in lines]]
    return out + ["endif"]


def scripts(cases):
    blast = [isinstance(c[2], str) for c in cases]
    b, now = f"int b = {g('b')}", "float t = GetSessionTime"
    form = lambda var, fid: f'let {var} := GetFormFromMod "{NV}" "{fid}"'
    targ = 'ref rTar = Player.AuxVarGetRef "*lk_c"'
    put = [b, now, 'string_var sOut = ""', "ref rBase = Player", "ref rTar = Player", "ref rGun = Player", "ref rAmm = Player",
           *chain("b", [([form("rBase", c[1][0]), f"let rTar := Player.PlaceAtMe rBase 1 {1000 if x else 300} 0"] if c[1] else ["let rTar := Player"])
                        + ([] if x else [form("rGun", c[2][0]), form("rAmm", c[2][1]), "Player.AddItem rAmm 200 1", "Player.AddItem rGun 1 1",
                                        "SetWeaponMinSpread 0 rGun", "SetWeaponSpread 0 rGun"]) for c, x in zip(cases, blast)]),
           'Player.AuxVarSetRef "*lk_c" rTar', s("k", 0), s("n", 0), *did("placed"), "sv_Destruct sOut", "Player.SetAngle Z 0"]
    # Runs 1.2 s after put: the target is loaded by then.
    ready = [b, targ, "ref rGun = Player", "ref rAmm = Player", "if rTar != Player", "  rTar.SetRestrained 1", "  rTar.RemoveAllItems", "  rTar.SetAV Health 20000", "  rTar.SetAngle Z 0", "endif",
             *chain("b", [["let rGun := Player"] if x else [form("rGun", c[2][0]), form("rAmm", c[2][1]), "Player.EquipItem rGun 0 1", "Player.EquipItem rAmm 0 1"] for c, x in zip(cases, blast)]),
             "Player.SetAV CritChance 0"]
    check = [*ready, now, "int inside = Player.IsInInterior", "float px = Player.GetPos X", "float py = Player.GetPos Y", "int there = 1", "if rTar.GetDead", "  let there := 0", "endif",
             "float far = rTar.GetDistance Player", "float dr = rTar.GetAV DamageResist", "float dt = rTar.GetAV DamageThreshold", "float hp = rTar.GetAV Health", "float own = Player.GetAV Health",
             "int dnow = GetGameDifficulty", "int good = 1",
             f"if inside || px < {ms.X - 250} || px > {ms.X + 250} || py < {ms.Y - 250} || py > {ms.Y + 250} || there == 0 || far > 1500 || dnow != 2 || own < 20000", "  let good := 0", "endif",
             s("ok", "good"), 'string_var sOut = sv_Construct "CHECK|%.3f|%g|%g|%.1f|%.1f|%g|%.1f|%g|%g|%g|%g|%g" t b good px py there far dr dt hp dnow own', log(), "sv_Destruct sOut"]
    start = ["ref rFn = Player", b, now, 'string_var sN = ""', *chain("b", [[f'let sN := "{c[0]}"'] for c in cases]),
             'string_var sOut = sv_Construct "CASE|%.3f|%g|%z" t b sN', log(), "sv_Destruct sOut sN", targ, *chain("b", [["let rFn := Player"] for _ in cases]), *call("lk_step"), "Player.SetWeaponOut 1"]
    step = [b, f"int k = {g('k')}", now, targ, "float wr = 0", "float wt = 0",
            *chain("b", [chain("k", [[f"let wr := {r}", f"let wt := {d}"] for r, d in c[3]]) for c in cases]),
            # ModActorValue by the difference: SetAV would only set the base, and what an actor's abilities give comes on top of it.
            "float had = rTar.GetAV DamageResist", "float dif = wr - had", "if wr >= 0", "  rTar.ModAV DamageResist dif", "endif",
            "let had := rTar.GetAV DamageThreshold", "let dif := wt - had", "rTar.ModAV DamageThreshold dif",
            "float dr = rTar.GetAV DamageResist", "float dt = rTar.GetAV DamageThreshold", "float hp = rTar.GetAV Health", s("hp", "hp"), s("sn", 0), s("mv", 0), s("tk", "t"),
            'string_var sOut = sv_Construct "STEP|%.3f|%g|%g|%g|%g|%g|%g" t b k wr wt dr dt', log(), "sv_Destruct sOut"]
    aim = [b, targ, "float up = 0", *chain("b", [[f"let up := {c[1][1] if c[1] else 0}"] for c in cases]),
           "float yaw1 = Player.GetAngle Z + Player.GetHeadingAngle rTar", "Player.SetAngle Z yaw1", "float far = Player.GetDistance rTar",
           f"float rise = rTar.GetPos Z + up - Player.GetPos Z - {EYE}", "if far > 1", "  float tilt = 0 - rise / far * 57.3", "  Player.SetAngle X tilt", "endif"]
    fire = [b, f"int k = {g('k')}", f"int sn = {g('sn')}", now, targ, "float far = rTar.GetDistance Player", "float tx = rTar.GetPos X", "float ty = rTar.GetPos Y", "float tz = rTar.GetPos Z",
            'string_var sOut = sv_Construct "SHOT|%.3f|%g|%g|%g|%.1f|%.1f|%.1f|%.1f" t b k sn far tx ty tz', log(), "sv_Destruct sOut", "ref rGun = Player",
            *chain("b", [[form("rGun", c[2] if x else c[2][0]), *(["rTar.PlaceAtMe rGun 1 0 0"] if x else ["Player.SetWeaponHealthPerc 100", "Player.FireWeapon rGun"])] for c, x in zip(cases, blast)])]
    back = [targ, "if rTar != Player", f"  rTar.MoveTo Player 0 1000 0", "else", f"  Player.SetPosEx {ms.X} {ms.Y} {ms.Z}", "endif"]
    frame = ["ref rFn = Player", b, *[f"int {k} = {g(k)}" for k in ("k", "sn", "mv")], f"float hp = {g('hp')}", f"float tLast = {g('tk')}", now, targ, "float h = rTar.GetAV Health",
             "if h < (hp - 0.001)", "  float lost = hp - h", "  float dr = rTar.GetAV DamageResist", "  float dt = rTar.GetAV DamageThreshold", '  string_var sOut = sv_Construct "HIT|%.3f|%g|%g|%g|%g|%.3f" t b k dr dt lost', "  " + log(), "  sv_Destruct sOut", *call("lk_more", "  "), "endif", s("hp", "h"),
             "int need = 0", "int nstep = 0", "int gun = 0", *chain("b", [[f"let need := {c[4]}", f"let nstep := {len(c[3])}", f"let gun := {0 if x else 1}"] for c, x in zip(cases, blast)]),
             "float since = t - tLast", "if gun", *call("lk_aim", "  "), f"elseif mv == 0 && sn > 0 && since > {BACK}", f"  {s('mv', 1)}", *call("lk_back", "  "), "endif",
             "float gap = " + str(BLAST_GAP), "if gun", f"  let gap := {GAP}", "endif", "if since < gap", "  return", "endif",
             "if sn < need", f"  {s('sn', '(sn + 1)')}", f"  {s('mv', 0)}", f"  {s('tk', 't')}", *call("lk_fire", "  "),
             "elseif (k + 1) < nstep", f"  {s('k', '(k + 1)')}", *call("lk_step", "  "),
             "else", '  string_var sEnd = sv_Construct "END|%.3f|%g" t b', "  " + log("sEnd"), "  sv_Destruct sEnd", f"  {s('t0', 't')}", f"  {s('s', 3)}", "endif"]
    more = [targ, "int cr = rTar.GetHitExtendedFlag 1", "float jd = rTar.GetHitHealthDamage", "float bd = rTar.GetHitBaseWeaponDamage", "float ld = rTar.GetHitLimbDamage", "int part = rTar.GetHitLocation", "int ex = rTar.GetHitExtendedFlag 8",
            'string_var sOut = sv_Construct "MORE|%g|%.3f|%.3f|%.3f|%g|%g" cr jd bd ld part ex', log(), "sv_Destruct sOut"]
    clear = [targ, "if rTar != Player", "  rTar.Disable", "  rTar.MarkForDelete", "endif", "Player.RemoveAllItems"]
    return dict(lk_put=put, lk_check=check, lk_start=start, lk_step=step, lk_aim=aim, lk_fire=fire, lk_back=back, lk_frame=frame, lk_more=more, lk_clear=clear)


def main(outdir, job="blasts", first="", cases=None):
    cases = cases or CASES[job]
    # make_scripts.py writes the way, the main loop and the case's start; its cases here only say: Normal, DR and DT 0, nothing worn.
    ms.main(outdir, "guns", first, [(c[0], NV, TROOPER[0], 0, 2, [0], 1, 1, 0, 100) for c in cases])
    for name, lines in scripts(cases).items():
        (Path(outdir) / f"Data/NVSE/user_defined_functions/{name}.gek").write_bytes(udf(*lines).replace("\n", "\r\n").encode("ascii"))
    (Path(outdir) / "run.json").write_text(json.dumps({"log": ms.NAME + ".log", "max_seconds": SECONDS[job], "fps_clamp": 0}))


if __name__ == "__main__":
    main(*sys.argv[1:4])
