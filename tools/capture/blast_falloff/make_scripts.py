"""Write the in-game scripts that measure how a blast's damage falls off with distance.

Usage: python make_scripts.py OUTDIR [try|falloff|own] [moveto]      (run_original.py plays them; moveto: for NVForever only)
Jobs: try, six blasts on the player, to see that the setup works; falloff, the measurement, on the player, an NCR trooper and a giant
radscorpion; own, on the same three, the frag grenade and the frag mine at their own damage and radius only, from the
center to past the edge: for both games, because NVForever's blasts don't take SetExplosionTraitNumeric's values. The way to the Searchlight Airport runway, the main loop and the log's first lines are ../creature_dt/make_scripts.py's.
Only documented script functions are used, and nothing reads or patches a game binary.

An invisible marker is moved to an offset from the target's feet, and 0.7 s later an explosion is placed on it with PlaceAtMe. The
explosion is the frag grenade's or the frag mine's. Where a sweep says so, SetExplosionTraitNumeric first gives it a damage and a radius
of our own, for that session only; its push is always 0, so that the target stays where it is. The target stands still with nothing worn.
Log, fields split by "|", beside the RUN, GO, WAY, DID, JIP, FAIL and DONE of creature_dt:
  CHECK|time|case|ok|x|y|target there and alive|its distance|its DR|DT|Health|difficulty|player's Health
  CASE|time|case|name
  OWN|case|explosion (0 grenade, 1 mine)|damage|radius|force      as the game has them; keep this line private (CONTRIBUTING rule 8)
  SIZE|case|x|y|z|scale                                            the target's bounds
  BLAST|time|case|sweep|number|damage|radius|target's x|y|z|marker's x|y|z|explosion's x|y|z      damage and radius as read back
  HIT|time|case|sweep|number|DR|DT|Health lost
  MORE|critical|JIP's damage of the hit|its base damage|body part|by an explosion                   belongs to the HIT above it
  END|time|case
"""
import importlib.util
import json
import sys
from pathlib import Path

spec = importlib.util.spec_from_file_location("creature_dt_make_scripts", Path(__file__).resolve().parent.parent / "creature_dt/make_scripts.py")
ms = importlib.util.module_from_spec(spec)
spec.loader.exec_module(ms)

s, g, udf, log, call, did, NV = ms.s, ms.g, ms.udf, ms.log, ms.call, ms.did, ms.NV
PLAYER, TROOPER, SCORPION = None, "FE239", "14F401"   # the last two: base forms
GRENADE, MINE = "179DA", "7078B"   # GrenadeFragExplosion, MineFragExplosion
UP = 60   # height of a level sweep above the feet: clear of the ground, about the middle of a standing person
# name, explosion, damage and radius (0: the explosion's own), first offset from the target's feet (x east, y north, z up), step, blasts
EAST = ("east", 0, 100, 400, (0, 0, UP), (40, 0, 0), 14)
ABOVE = ("above", 0, 100, 400, (0, 0, 0), (0, 0, 40), 14)
AROUND = [("north", 0, 100, 400, (0, 80, UP), (0, 120, 0), 3), ("west", 0, 100, 400, (-80, 0, UP), (-120, 0, 0), 3),
          ("northeast", 0, 100, 400, (80, 80, UP), (80, 80, 0), 3), ("east, low", 0, 100, 400, (80, 0, 10), (120, 0, 0), 3)]
SCALE = [("east, radius 200", 0, 100, 200, (0, 0, UP), (20, 0, 0), 13), ("east, radius 800", 0, 100, 800, (0, 0, UP), (120, 0, 0), 9),
         ("east, damage 50", 0, 50, 400, (80, 0, UP), (120, 0, 0), 3)]
OWN = [("frag grenade", 0, 0, 0, (75, 0, UP), (75, 0, 0), 7), ("frag mine", 1, 0, 0, (30, 0, UP), (30, 0, 0), 8)]
# The same two from the center to past the edge, close to the ground, as #11176 asks.
ACROSS = [("frag grenade", 0, 0, 0, (0, 0, 10), (160, 0, 0), 7), ("frag mine", 1, 0, 0, (0, 0, 10), (40, 0, 0), 6)]
SHAPE = [EAST, ABOVE, *AROUND]
CASES = {"try": [("Player", PLAYER, [("east", 0, 100, 400, (0, 0, UP), (100, 0, 0), 3), ("frag mine", 1, 0, 0, (30, 0, UP), (60, 0, 0), 3)])],
         "falloff": [("Player", PLAYER, [*SHAPE, *SCALE, *OWN]), ("NCR trooper", TROOPER, SHAPE), ("Giant radscorpion", SCORPION, SHAPE)],
         "own": [("Player", PLAYER, ACROSS), ("NCR trooper", TROOPER, ACROSS), ("Giant radscorpion", SCORPION, ACROSS)]}
JOBS = tuple(CASES)
SETTLE, NEXT = .7, 1.5   # seconds from moving the marker to the blast, and to the next move
AWAY = 1000   # the target's distance from the player: past the largest radius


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
    b, now, targ = f"int b = {g('b')}", "float t = GetSessionTime", 'ref rTar = Player.AuxVarGetRef "*lk_c"'
    k, j = f"int k = {g('k')}", f"int j = {g('j')}"
    form = lambda var, fid: f'let {var} := GetFormFromMod "{NV}" "{fid}"'
    bombs = ["ref rGre = Player", "ref rMin = Player", form("rGre", GRENADE), form("rMin", MINE)]
    put = [b, now, 'string_var sOut = ""', "ref rBase = Player", "ref rTar = Player", "ref rMark = Player",
           *chain("b", [[form("rBase", c[1]), f"let rTar := Player.PlaceAtMe rBase 1 {AWAY} 0"] if c[1] else ["let rTar := Player"] for c in cases]),
           'Player.AuxVarSetRef "*lk_c" rTar', form("rBase", "3B"), "let rMark := Player.PlaceAtMe rBase 1 0 0", 'Player.AuxVarSetRef "*lk_m" rMark',
           s("k", 0), s("j", 0), s("mv", 0), *did("placed"), "sv_Destruct sOut", "Player.SetAngle Z 0"]
    # Runs 1.2 s after put: the target is loaded by then.
    check = [b, targ, "if rTar != Player", "  rTar.StopCombat", "  rTar.SetAV Aggression 0", "  rTar.SetRestrained 1", "  rTar.RemoveAllItems", "  rTar.SetAV Health 20000",
             f"  rTar.MoveTo Player 0 {AWAY} 0", "  rTar.SetAngle Z 0", "endif",
             now, "int inside = Player.IsInInterior", "float px = Player.GetPos X", "float py = Player.GetPos Y", "int there = 1", "if rTar.GetDead", "  let there := 0", "endif",
             "float far = rTar.GetDistance Player", "float dr = rTar.GetAV DamageResist", "float dt = rTar.GetAV DamageThreshold", "float hp = rTar.GetAV Health", "float own = Player.GetAV Health",
             "int dnow = GetGameDifficulty", "int good = 1",
             f"if inside || px < {ms.X - 250} || px > {ms.X + 250} || py < {ms.Y - 250} || py > {ms.Y + 250} || there == 0 || far > 1500 || dnow != 2 || own < 20000", "  let good := 0", "endif",
             s("ok", "good"), 'string_var sOut = sv_Construct "CHECK|%.3f|%g|%g|%.1f|%.1f|%g|%.1f|%g|%g|%g|%g|%g" t b good px py there far dr dt hp dnow own', log(), "sv_Destruct sOut"]
    own = []
    for i, v in enumerate(("rGre", "rMin")):
        own += [f"float da{i} = GetExplosionTraitNumeric {v} 1", f"float ra{i} = GetExplosionTraitNumeric {v} 2", f"float fo{i} = GetExplosionTraitNumeric {v} 0",
                s(f"da{i}", f"da{i}"), s(f"ra{i}", f"ra{i}"), f'let sOut := sv_Construct "OWN|%g|{i}|%g|%g|%g" b da{i} ra{i} fo{i}', log(), f"SetExplosionTraitNumeric {v} 0 0"]
    start = ["ref rFn = Player", b, now, 'string_var sN = ""', *chain("b", [[f'let sN := "{c[0]}"'] for c in cases]),
             'string_var sOut = sv_Construct "CASE|%.3f|%g|%z" t b sN', log(), *bombs, *own, "sv_Destruct sOut sN", targ, "float hp = rTar.GetAV Health", s("hp", "hp"), s("tk", "t"), *call("lk_size")]
    # A script of its own: if a function fails, only its line is missing.
    size = [b, targ, "float sx = rTar.GetObjectDimensions X", "float sy = rTar.GetObjectDimensions Y", "float sz = rTar.GetObjectDimensions Z", "float sc = rTar.GetScale",
            'string_var sOut = sv_Construct "SIZE|%g|%g|%g|%g|%g" b sx sy sz sc', log(), "sv_Destruct sOut"]
    num = lambda v: f"({v})" if v < 0 else v
    move = [b, k, j, targ, 'ref rMark = Player.AuxVarGetRef "*lk_m"', "float ox = 0", "float oy = 0", "float oz = 0",
            *chain("b", [chain("k", [[f"let {o} := {num(w[4][i])} + {num(w[5][i])} * j" for i, o in enumerate(("ox", "oy", "oz"))] for w in c[2]]) for c in cases]),
            # A loaded reference moves at once with SetPosEx; MoveTo would also turn it.
            "float tx = rTar.GetPos X + ox", "float ty = rTar.GetPos Y + oy", "float tz = rTar.GetPos Z + oz", "rMark.SetPosEx tx ty tz"]
    fire = [b, k, j, now, targ, 'ref rMark = Player.AuxVarGetRef "*lk_m"', *bombs, "ref rUse = rGre", "float da = 0", "float ra = 0", "int mi = 0",
            *chain("b", [chain("k", [[f"let mi := {w[1]}", f"let da := {w[2]}", f"let ra := {w[3]}"] for w in c[2]]) for c in cases]),
            "if mi", "  let rUse := rMin", "endif",
            "if ra == 0", f"  let da := {g('da0')}", f"  let ra := {g('ra0')}", "  if mi", f"    let da := {g('da1')}", f"    let ra := {g('ra1')}", "  endif", "endif",
            "SetExplosionTraitNumeric rUse 1 da", "SetExplosionTraitNumeric rUse 2 ra", "let da := GetExplosionTraitNumeric rUse 1", "let ra := GetExplosionTraitNumeric rUse 2",
            "float tx = rTar.GetPos X", "float ty = rTar.GetPos Y", "float tz = rTar.GetPos Z", "float mx = rMark.GetPos X", "float my = rMark.GetPos Y", "float mz = rMark.GetPos Z",
            "ref rBoom = rMark.PlaceAtMe rUse 1 0 0", "float ex = 0", "float ey = 0", "float ez = 0", "if rBoom", "  let ex := rBoom.GetPos X", "  let ey := rBoom.GetPos Y", "  let ez := rBoom.GetPos Z", "endif",
            'string_var sOut = sv_Construct "BLAST|%.3f|%g|%g|%g|%g|%g|%.2f|%.2f|%.2f" t b k j da ra tx ty tz', 'string_var sMore = sv_Construct "|%.2f|%.2f|%.2f|%.2f|%.2f|%.2f" mx my mz ex ey ez',
            "let sOut := sOut + sMore", log(), "sv_Destruct sOut sMore"]
    more = [targ, "int cr = rTar.GetHitExtendedFlag 1", "float jd = rTar.GetHitHealthDamage", "float bd = rTar.GetHitBaseWeaponDamage", "int part = rTar.GetHitLocation", "int ex = rTar.GetHitExtendedFlag 8",
            'string_var sOut = sv_Construct "MORE|%g|%.3f|%.3f|%g|%g" cr jd bd part ex', log(), "sv_Destruct sOut"]
    frame = ["ref rFn = Player", b, k, j, f"int mv = {g('mv')}", f"float hp = {g('hp')}", f"float tLast = {g('tk')}", now, targ, "float h = rTar.GetAV Health",
             "if h < (hp - 0.001)", "  float lost = hp - h", "  float dr = rTar.GetAV DamageResist", "  float dt = rTar.GetAV DamageThreshold", '  string_var sOut = sv_Construct "HIT|%.3f|%g|%g|%g|%g|%g|%.3f" t b k j dr dt lost', "  " + log(), "  sv_Destruct sOut", *call("lk_more", "  "), "endif", s("hp", "h"),
             "float since = t - tLast",
             "if mv == 0", f"  {s('mv', 1)}", f"  {s('tk', 't')}", *call("lk_move", "  "),
             f"elseif mv == 1 && since > {SETTLE}", f"  {s('mv', 2)}", *call("lk_fire", "  "),
             f"elseif mv == 2 && since > {NEXT}", f"  {s('mv', 0)}", "  int need = 0", "  int sweeps = 0",
             *["  " + x for x in chain("b", [[f"let sweeps := {len(c[2])}", *chain("k", [[f"let need := {w[6]}"] for w in c[2]])] for c in cases])],
             "  if (j + 1) < need", f"    {s('j', '(j + 1)')}", "  elseif (k + 1) < sweeps", f"    {s('j', 0)}", f"    {s('k', '(k + 1)')}",
             "  else", '    string_var sEnd = sv_Construct "END|%.3f|%g" t b', "    " + log("sEnd"), "    sv_Destruct sEnd", f"    {s('t0', 't')}", f"    {s('s', 3)}", "  endif", "endif"]
    clear = [targ, "if rTar != Player", "  rTar.Disable", "  rTar.MarkForDelete", "endif", "Player.RemoveAllItems"]
    return dict(lk_put=put, lk_check=check, lk_start=start, lk_size=size, lk_move=move, lk_fire=fire, lk_more=more, lk_frame=frame, lk_clear=clear)


def seconds(cases):
    return round(60 + sum(30 + 1.2 * NEXT * sum(w[6] for w in c[2]) for c in cases))


def main(outdir, job="falloff", first="", cases=None):
    cases = cases or CASES[job]
    # creature_dt writes the way, the main loop and the case's start; its cases here only say: Normal, DR and DT 0, nothing worn.
    ms.main(outdir, "guns", first, [(c[0], NV, TROOPER, 0, 2, [0], 1, 1, 0, 100) for c in cases])
    for name, lines in scripts(cases).items():
        (Path(outdir) / f"Data/NVSE/user_defined_functions/{name}.gek").write_bytes(udf(*lines).replace("\n", "\r\n").encode("ascii"))
    (Path(outdir) / "run.json").write_text(json.dumps({"log": ms.NAME + ".log", "max_seconds": seconds(cases), "fps_clamp": 0}))


if __name__ == "__main__":
    main(*sys.argv[1:4])
