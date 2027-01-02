"""Write the in-game scripts that show the blood on the screen when the player is hurt.

Usage: python make_scripts.py OUTDIR [view|trial|amount|kinds|stream|fresh|fresh2|low|flare|clock] [moveto|noclock]
  view    is the picture empty sky without the HUD, does the camera stay, does the blood fade ten times as fast at ten times the game's speed
  trial   does it appear, how does it fade, does ClearScreenSplatter or the console's csb take it away, and how it looks beside TriggerScreenSplatter
  amount  the same creatures at different Health and DT: does the amount follow the Health lost, its share of the maximum, or neither
  kinds   a gun, an explosion, a fall, DamageActorValue, third person, an actor blown apart close by
  stream  one creature striking for 40 s: does the blood pile up, and is there a limit
  fresh   Health losses the rule from the amount job wasn't fitted to, and TriggerScreenSplatter with known numbers to see how many splats the count misses
  fresh2  four more Health losses, twelve hits each, for the rule with chance in it that the fresh job led to
  low     losses under 6 Health, the least of the other jobs: a gecko's bite at its smallest (DT 29), made smaller still by the difficulty's factor
  flare   TriggerScreenSplatter with the size and opacity factors other than 1: are there glints, how large and how bright
  clock   the fade at the frame rate the game has by itself, at 60 and at 30 a second (a loop in the script takes up the rest of each frame): does the game's
          clock keep real time, and which of the two does the blood follow
  moveto  for NVForever only: MoveTo the marker comes first (as in ../creature_dt)
  noclock leaves the hour and the time scale as the new game has them
The same scripts run in the original (xNVSE and JIP LN NVSE) and in NVForever. Script functions only: nothing reads or patches a game program.
Place: the Searchlight Airport runway (WastelandNV 37000, -117160), clear weather, 9:00, the player looking up into the empty sky to the north,
 menus and HUD off. A picture tool outside the game takes the window's picture at each PIC line.
Log, fields split by "|":
  RUN|time|job|xNVSE|JIP
  TRY|time|command      DID|time|command      before and after each command of BEFORE and AFTER and each step of a case; a crash leaves a TRY without its DID
  GO|time|case|try|interior|x|y|z|at the spot
  CASE|time|case|name|maximum Health|Health|DT|difficulty|game hour|time scale
  PIC|time|case|picture|seconds since the hit (-1: before it)|Health|pitch|game clock, s (it does not run as fast as real time)
  HIT|time|case|Health lost   (a MORE line before it: critical|hit location)
  ACT|time|case|what                     the clearing command
  FPS|time|case|frames a second|game clock, s|turns of the loop   once a second, clock job only
  NOHIT|time|case                        no Health lost within 25 s
  END|time|case    FAIL|time|case|why    DONE|time|cases
"""
import json
import sys
from pathlib import Path

NV, NAME = "FalloutNV.esm", "hurtblood"
X, Y, Z = 37000, -117160, 6096
RAD, CLAW, GECKO, TROOPER = "14F401", "14F42C", "14F3FD", "9A24F"
FRAG = "179DA"  # GrenadeFragExplosion
WEATHER = "5CF9C"  # gWastelandClear01: clouds near the horizon only, and none that move (WTHR DNAM, ONAM)
FADE = [0.1, 0.5, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 14, 16, 18, 20, 22, 24]
QUICK = [0.1, 0.5, 1, 2]
# name: source, form, maximum Health, DT, times of the pictures, clearing command (at 3 s), third person, pitch
#   source: creature, gun, blast, fall, damageav, gib, trigger N [size opacity]
def case(name, source="creature", form=RAD, health=300, dt=0, times=QUICK, clear="", third=0, pitch=-75, crit=0, rate=0, factor=0):
    return dict(rate=rate, factor=factor, name=name, source=source, form=form, health=health, dt=dt, times=times, clear=clear, third=third, pitch=pitch, crit=crit)


AFTER = [0.1, 0.5, 1, 2, 2.8, 3.3, 4, 6]
TRIAL = [case("radscorpion, fade", times=FADE), case("radscorpion, ClearScreenSplatter", times=AFTER, clear="splatter"), case("radscorpion, csb", times=AFTER, clear="csb"),
         case("TriggerScreenSplatter 10 20 1 1", "trigger 10", times=QUICK), case("TriggerScreenSplatter 1 20 1 1", "trigger 1", times=QUICK)]
VIEW = [case("radscorpion, fade", times=FADE), case("gecko 50000", form=GECKO, health=50000), case("deathclaw 300", form=CLAW), case("TriggerScreenSplatter 10 20 1 1, fade", "trigger 10", times=FADE),
        case("radscorpion again")]
# The Health a hit takes: gecko 30, radscorpion 60, deathclaw 125 (../creature_dt), less the DT, at least a fifth; a critical doubles it.
AMOUNT = [case(f"{n} {h} DT {d}" + " critical" * c, form=f, health=h, dt=d, crit=100 * c) for n, f, h, d, c in
          [("gecko", GECKO, 300, 0, 0), ("gecko", GECKO, 50000, 0, 0), ("radscorpion", RAD, 300, 0, 0), ("radscorpion", RAD, 1500, 0, 0), ("deathclaw", CLAW, 300, 0, 0), ("deathclaw", CLAW, 50000, 0, 0),
           ("deathclaw", CLAW, 300, 65, 0), ("deathclaw", CLAW, 300, 95, 0), ("radscorpion", RAD, 300, 50, 0), ("gecko", GECKO, 300, 29, 0), ("deathclaw", CLAW, 1500, 0, 1)]] * 4
FRESH = [*[case(f"{n} DT {d}" + " critical" * c, form=f, health=1500, dt=d, crit=100 * c, times=[0.5]) for n, f, d, c in
           [("deathclaw", CLAW, 20, 0), ("deathclaw", CLAW, 50, 0), ("deathclaw", CLAW, 80, 0), ("radscorpion", RAD, 38, 0), ("deathclaw", CLAW, 50, 1), ("deathclaw", CLAW, 100, 1)]],
         *[case(f"TriggerScreenSplatter {n} 20 1 1", f"trigger {n}", times=[0.5]) for n in (5, 15, 25)]] * 5 + [case("TriggerScreenSplatter 10 20 1 1, ClearScreenSplatter", "trigger 10", times=[0.5, 4.5], clear="splatter"),
         case("radscorpion, ClearScreenSplatter", times=[0.5, 4.5], clear="splatter")] * 2
FRESH2 = [case(f"{n} DT {d}", form=f, health=1500, dt=d, times=[0.5]) for n, f, d in [("gecko", GECKO, 22), ("deathclaw", CLAW, 90), ("deathclaw", CLAW, 75), ("deathclaw", CLAW, 35)]] * 12
# Very Easy's factor on damage the player takes, by script for this run only; the log's HIT lines say what was really lost.
LOW = [case(f"gecko DT 29, factor {f}", form=GECKO, health=1500, dt=29, times=[0.5], factor=f) for f in (.75, .5, .25, .1)] * 12
FLARE = [case(f"TriggerScreenSplatter {a.split()[0]} 20 {a.split(' ', 1)[1]}", f"trigger {a}", times=t) for a, t in [*[("4 1 2", [0.5]), ("4 2 2", [0.5]), ("4 1 1.5", [0.5]), ("4 2 1", [0.5]), ("4 1 1", [0.5])] * 4,
         *[("10 2 2", [0.5, 5, 10, 14, 18]), ("100 2 2", [0.5, 5, 10, 14, 18])] * 2]]
CLOCK = [case(f"{n}, {r or 'own'} frames a second", s, times=list(range(0, 25)), rate=r) for n, s, r in
         [("TriggerScreenSplatter 10", "trigger 10", 0), ("TriggerScreenSplatter 10", "trigger 10", 60), ("radscorpion", "creature", 60), ("TriggerScreenSplatter 10", "trigger 10", 30)]]
KINDS = [case("10mm gun", "gun", TROOPER), case("frag explosion", "blast", FRAG, 1500), case("fall", "fall", health=1500), case("DamageActorValue 100", "damageav"),
         case("radscorpion, third person", third=1), case("actor blown apart 80 away", "gib", GECKO, pitch=0)] * 3
STREAM = [case("deathclaw, 50000", form=CLAW, health=50000, times=list(range(0, 42))), case("deathclaw, 5000", form=CLAW, health=5000, times=list(range(0, 42)))]
JOBS = dict(view=VIEW, trial=TRIAL, amount=AMOUNT, kinds=KINDS, stream=STREAM, fresh=FRESH, fresh2=FRESH2, low=LOW, flare=FLARE, clock=CLOCK)
FAR = [f"Player.MoveToCell rWorld {X} {Y} {Z}", 'Console "cow WastelandNV 9 -29"', "CenterOnWorld WastelandNV 9 -29"]
NEAR = ["Player.MoveTo rSpot 851 228 40", f"Player.SetPosEx {X} {Y} {Z}"]
# One command a second, each in a script of its own. The clock indoors, before the way to the runway: set gamehour outdoors crashed the original in earlier tests.
# Both console lines in the first frame of the new game were followed by a crash, twice; whether they caused it is not known.
BEFORE = [("GameHour 9", ["set GameHour to 9"]), ("TimeScale 1", ["set TimeScale to 1"])]
AFTER_GO = [("KillAllActors", ["KillAllActors"]), ("ForceWeather", [f'ref rSky = GetFormFromMod "{NV}" "{WEATHER}"', "ForceWeather rSky 1"]), ("tm", ['Console "tm"'])]
# The view job tries each way to hide the HUD, with a picture (case -1) after each.
HIDE = ("HUDMainMenu visible 0", [f'Player.AuxVarSetFlt "*lk_hide" 1'])
STATE = "st ph b s t0 th k hp go wt i".split()


def g(k):
    return f'Player.AuxVarGetFlt "*lk_{k}"'


def s(k, v):
    return f'Player.AuxVarSetFlt "*lk_{k}" {v}'


def call(name, pad=""):
    return [f'{pad}let rFn := CompileScript "{name}.gek"', f"{pad}if rFn", f"{pad}  Call rFn", f"{pad}endif"]


def log(fmt, *args, pad=""):
    return [f'{pad}let sOut := sv_Construct "{fmt}" {" ".join(args)}', f'{pad}WriteStringToFile "{NAME}.log" 1 "%z%r" sOut']


def udf(lines):
    return "\r\n".join(["begin Function {}", *[" " + x for x in lines], "end", ""])


def by_case(cases, f):
    """Lines for each case, in one if/elseif chain on b; equal neighbors are not merged, cases without lines are left out."""
    out = []
    for i, c in enumerate(cases):
        lines = f(c)
        if lines:
            out += [f"{'elseif' if out else 'if'} b == {i}", *["  " + x for x in lines]]
    return out + ["endif"] if out else []


def scripts(kind, option=""):
    cases, moveto = JOBS[kind], option == "moveto"
    before = [] if option == "noclock" else BEFORE
    todo = before + AFTER_GO[:2] + [HIDE]
    if kind == "view":
        look = ("picture", ['WriteStringToFile "hurtblood.log" 1 "PIC|0|-1|-1|-1|0|0%r"'])
        todo = before + AFTER_GO[:2] + [look, AFTER_GO[2], look, ("tm again", ['Console "tm"']), look, HIDE, look]
    stream, wash = kind == "stream", 4
    far = [NEAR[0], *FAR] if moveto else FAR
    head = ["ref rFn = Player", 'string_var sOut = ""', f"int b = {g('b')}", "float t = GetSessionTime"]
    tail = ["sv_Destruct sOut"]
    play = "mm == 0 || mm == 1023 || mm == 1002 || mm == 1028"
    loop = [*head, *[f"int {k} = {g(k)}" for k in ("st", "ph", "s", "i")], f"float t0 = {g('t0')}", f"float wt = {g('wt')}", "float d = t - t0", "int mm = GetActiveMenuMode", s("st", "(st + 1)"),
            "if ph > 1", "  return", "endif",
            "if ph == 0", "  if mm == 1013", "    if (st % 600) == 45", "      CenterOnCell GSDocMitchellHouse", "    endif",
            f"  elseif {play}", *["    " + x for x in [s("ph", 1), s("t0", "(t + 4.5)"), s("wt", 3), "SetInChargen 0", "EnablePlayerControls 1 1 1 1 1 1 1", 'SetNumericGameSetting "fVanityModeAutoDelay" 100000']],
            *log(f"RUN|%.3f|{kind}|%g|%g", "t", "(GetNVSEVersionFull)", '(GetPluginVersion "JIP LN NVSE")', pad="    "),
            "  elseif (st % 30) == 0", "    CloseActiveMenu", '    ClickMenuButton "MessageMenu#1" 1', "  endif", "  return", "endif",
            "int inplay = 0", f"if {play}", "  let inplay := 1", "endif",
            "if inplay == 0", "  if (st % 10) == 0", "    CloseActiveMenu", '    ClickMenuButton "MessageMenu#1" 1', "  endif", "  return", "endif",
            *call("lk_hide"), *(call("lk_rate") if kind == "clock" else []), "if d < 0", "  return", "endif",
            f"if s == 0 && i < {len(before)} && d > 1", f"  {s('t0', 't')}", *call("lk_todo", "  "),
            f"elseif s == 0 && i >= {len(before)} && d > wt", f"  {s('t0', 't')}", *call("lk_go", "  "),
            f"elseif s == 1 && i < {len(todo)} && d > 1", f"  {s('t0', 't')}", *call("lk_todo", "  "),
            f"elseif s == 1 && d > 3", f"  {s('t0', 't')}", f"  {s('s', 2)}", *call("lk_case", "  "),
            "elseif s == 2 && d > 1.5", f"  {s('s', 3)}", f"  {s('t0', 't')}", f"  {s('k', -1)}", *call("lk_pic", "  "),
            "elseif s == 3 && d > 0.3", f"  {s('s', 4)}", f"  {s('t0', 't')}", f"  {s('k', 0)}", "  float now = Player.GetAV Health", f"  {s('hp', 'now')}", *log("TRY|%.3f|hit %g", "t", "b", pad="  "), *call("lk_put", "  "), *log("DID|%.3f|hit %g", "t", "b", pad="  "),
            "elseif s == 4 || s == 5", *call("lk_watch", "  "),
            f"elseif s == 6 && d > {wash}", f"  {s('b', '(b + 1)')}", f"  {s('t0', 't')}",
            f"  if (b + 1) >= {len(cases)}", *log("DONE|%.3f|%g", "t", "(b + 1)", pad="    "), f"    {s('ph', 2)}", "    con_QuitGame", "  else", f"    {s('s', 2)}", *call("lk_case", "    "), "  endif",
            "endif", *tail]
    go = [*head, f"int go = {g('go')}", "int inside = Player.IsInInterior", *[f"float p{a} = Player.GetPos {a}" for a in "xyz"], "int near = 0",
          f"if inside == 0 && px > {X - 9000} && px < {X + 9000} && py > {Y - 9000} && py < {Y + 9000}", "  let near := 1", "endif",
          "int spot = 0", f"if near && px > {X - 150} && px < {X + 150} && py > {Y - 150} && py < {Y + 150}", "  let spot := 1", "endif",
          *log("GO|%.3f|%g|%g|%g|%.1f|%.1f|%.1f|%g", "t", "b", "go", "inside", "px", "py", "pz", "spot"), s("go", "(go + 1)"), s("wt", 3),
          "if spot", f"  {s('s', 1)}", "elseif go > 9", *log("FAIL|%.3f|%g|place", "t", "b", pad="  "), f"  {s('ph', 2)}", "  con_QuitGame"]
    # The way is the last line of a script of its own: a command that fails ends its script.
    go += ["elseif near", *[x for i in range(len(NEAR)) for x in (f"  if (go % {len(NEAR)}) == {i}", *call(f"lk_way{len(far) + i}", "    "), "  endif")],
           "else", *[x for i in range(len(far)) for x in (f"  if (go % {len(far)}) == {i}", *call(f"lk_way{i}", "    "), "  endif")], "endif", *tail]
    ways = {f"lk_way{i}": [*(['ref rWorld = GetFormFromMod "FalloutNV.esm" "DA726"'] if "rWorld" in w else []), *(['ref rSpot = GetFormFromMod "FalloutNV.esm" "13DA13"'] if "rSpot" in w else []), w] for i, w in enumerate(far + NEAR)}
    run = [*head, f"int i = {g('i')}", s("i", "(i + 1)"),
           *[x for j, (name, _) in enumerate(todo) for x in (f"if i == {j}", *log(f"TRY|%.3f|{name}", "t", pad="  "), *call(f"lk_do{j}", "  "), *log(f"DID|%.3f|{name}", "t", pad="  "), "endif")], *tail]
    # What the player is before the hit. RestoreAV, because SetAV keeps the damage taken.
    setup = [*head, "float high = 300", "float armor = 0", "float up = -60", "int third = 0", 'string_var sN = ""',
             *by_case(cases, lambda c: [f"let high := {c['health']}", f"let armor := {c['dt']}", f"let up := {c['pitch']}", f"let third := {c['third']}", f'let sN := "{c["name"]}"']),
             *log("TRY|%.3f|case %g", "t", "b"), "SetGlobalTimeMultiplier 1", "Player.RemoveAllItems", "SetGameDifficulty 2", "Player.SetAV Health high", "Player.RestoreAV Health 60000", *[f"Player.RestoreAV {x}Condition 100" for x in ("Perception", "Endurance", "LeftAttack", "RightAttack", "LeftMobility", "RightMobility")],
             "Player.SetAV DamageThreshold armor", "Player.SetAV PoisonResist 100", f"Player.SetPosEx {X} {Y} {Z}", "Player.SetAngle Z 0", "Player.SetAngle X up",
             "float full = Player.GetBaseActorValue Health", "float now = Player.GetAV Health", "float dt = Player.GetAV DamageThreshold", "int dif = GetGameDifficulty",
             *log("CASE|%.3f|%g|%z|%g|%g|%g|%g|%.2f|%g", "t", "b", "sN", "full", "now", "dt", "dif", "GameHour", "TimeScale"), "sv_Destruct sN",
             *(call("lk_low") if kind == "low" else []), *log("TRY|%.3f|view", "t"), *call("lk_view"), *log("DID|%.3f|view", "t"), *tail]
    # In a script of its own, last: if a version lacks the function, only the third person case is lost.
    view = [f"int b = {g('b')}", "int first = 1", *by_case(cases, lambda c: ["let first := 0"] if c["third"] else []), "ToggleFirstPerson first"]
    low = [f"int b = {g('b')}", "float fMul = 1", *by_case(cases, lambda c: [f"let fMul := {c['factor']}"]), "SetGameDifficulty 0", 'SetNumericGameSetting "fDiffMultHPToPCVE" fMul']
    pic = [*head, f"int k = {g('k')}", f"float th = {g('th')}", "float since = -1", "if k >= 0", "  let since := t - th", "endif", "float now = Player.GetAV Health", "float up = Player.GetAngle X",
           "float gs = GetCurrentTime * 3600 / TimeScale", *log("PIC|%.3f|%g|%g|%.3f|%g|%.1f|%.2f", "t", "b", "k", "since", "now", "up", "gs"), *tail]

    def act(c):
        src = c["source"]
        form = f'let rBase := GetFormFromMod "{NV}" "{c["form"]}"'
        if src in ("creature", "gun", "gib"):
            away = dict(creature=250, gun=500, gib=80)[src]
            out = [form, f"let rC := Player.PlaceAtMe rBase 1 {away} 0", 'Player.AuxVarSetRef "*lk_c" rC']
            if src == "gun":
                out += ['let rGun := GetFormFromMod "FalloutNV.esm" "434F"', 'let rAmm := GetFormFromMod "FalloutNV.esm" "4241"', "rC.RemoveAllItems", "rC.SetAV Confidence 4", "rC.AddItem rAmm 100 1", "rC.AddItem rGun 1 1", "rC.EquipItem rGun 0 1"]
            return out + ([] if src == "gib" else [f"rC.SetAV CritChance {c['crit']}", "rC.SetAV Aggression 3", "rC.StartCombat Player"])
        if src == "blast":
            return [form, "Player.PlaceAtMe rBase 1 0 0"]
        if src == "fall":
            return [f"Player.SetPosEx {X} {Y} {Z + 1000}"]
        if src == "damageav":
            return ["Player.DamageAV Health 100"]
        return [s("th", "t"), s("s", 5), f"TriggerScreenSplatter {src.split()[1]} 20 {' '.join(src.split()[2:]) or '1 1'}"]
    put = [f"int b = {g('b')}", "float t = GetSessionTime", *[f"ref {r} = Player" for r in ("rBase", "rC", "rGun", "rAmm")], *by_case(cases, act)]
    gib = ['ref rC = Player.AuxVarGetRef "*lk_c"', "float t = GetSessionTime", s("th", "t"), s("s", 5), "rC.KillActor Player 1 1"]
    rate = [*head, "float aim = 0", *by_case(cases, lambda c: [f"let aim := {c['rate']}"] if c["rate"] else []), f"int fr = ({g('fr')}) + 1", f"float tf = {g('tf')}", f"int turns = {g('n')}", "float per = 0", "int j = 0",
            "if (t - tf) >= 1", "  let per := fr / (t - tf)", *log("FPS|%.3f|%g|%.1f|%.2f|%g", "t", "b", "per", "(GetCurrentTime * 3600 / TimeScale)", "turns", pad="  "),
            "  if aim == 0", "    let turns := 0", "  elseif turns == 0", "    let turns := 5000", "  else", "    let turns := turns * (per / aim) * (per / aim)", "  endif",
            f"  {s('n', 'turns')}", f"  {s('tf', 't')}", "  let fr := 0", "endif", s("fr", "fr"), "while j < turns", "  let j += 1", "loop", *tail]
    count = by_case(cases, lambda c: [f"let last := {len(c['times'])}", *[x for j, v in enumerate(c["times"]) for x in (f"{'if' if j == 0 else 'elseif'} k == {j}", f"  let due := {v}")], "endif",
                                      *([f"let gib := 1"] if c["source"] == "gib" else []), *([f"let act := {1 if c['clear'] == 'splatter' else 2}"] if c["clear"] else [])])
    watch = [*head, *[f"int {k} = {g(k)}" for k in ("s", "k", "ca")], f"float t0 = {g('t0')}", f"float hp = {g('hp')}", "float now = Player.GetAV Health", "float due = 0", "int last = 0", "int gib = 0", "int act = 0", *count,
             # A loss under 0.5 is not a hit (0.05 in the low job).
             f"if now < (hp - {0.05 if kind == 'low' else 0.5})", "  float lost = hp - now", *call("lk_more", "  "), *log("HIT|%.3f|%g|%.3f", "t", "b", "lost", pad="  "),
             "  if s == 4", f"    {s('th', 't')}", f"    {s('s', 5)}", "    let s := 5", *([] if stream else call("lk_clear", "    ")), "  endif", "endif", s("hp", "now"),
             "if gib && s == 4 && (t - t0) > 0.8", *call("lk_gib", "  "), "  let s := 5", "endif",
             "if s == 4 && (t - t0) > 25", *log("NOHIT|%.3f|%g", "t", "b", pad="  "), f"  {s('th', 't')}", f"  {s('s', 5)}", *call("lk_clear", "  "), "endif",
             "if s == 5", f"  float since = t - ({g('th')})",
             "  if act && ca == 0 && since > 3", f"    {s('ca', 1)}", "    if act == 1", *call("lk_wash", "      "), "    else", *call("lk_csb", "      "), "    endif", *log("ACT|%.3f|%g|%g", "t", "b", "act", pad="    "), "  endif",
             "  if k < last && since >= due", *call("lk_pic", "    "), f"    {s('k', '(k + 1)')}", "  elseif k >= last", *log("END|%.3f|%g", "t", "b", pad="    "), f"    {s('ca', 0)}", f"    {s('s', 6)}", f"    {s('t0', 't')}",
             *call("lk_clear", "    "), *call("lk_fast", "    "), "  endif", "endif", *tail]
    more = ['string_var sOut = ""', "int cr = Player.GetHitExtendedFlag 1", "int part = Player.GetHitLocation", *log("MORE|%g|%g", "cr", "part"), *tail]
    clear = ['ref rC = Player.AuxVarGetRef "*lk_c"', "if rC == 0 || rC == Player", "  return", "endif", "if rC.IsInCombat", "  rC.StopCombat", "endif", "rC.Disable", "rC.MarkForDelete", "Player.StopCombat", 'Player.AuxVarSetRef "*lk_c" Player']
    parts = dict(lk_loop=loop, lk_go=go, lk_todo=run, **{f"lk_do{j}": x for j, (_, x) in enumerate(todo)}, lk_case=setup, lk_view=view, lk_pic=pic, lk_put=put, lk_gib=gib, lk_watch=watch, lk_more=more, lk_clear=clear,
                 lk_hide=[f"int h = {g('hide')}", "if h", '  SetUIFloatAlt "HUDMainMenu\\visible" 0', "endif"], lk_fast=["SetGlobalTimeMultiplier 10"], lk_wash=["ClearScreenSplatter"], lk_csb=['Console "csb"'], **(dict(lk_rate=rate) if kind == "clock" else {}), **(dict(lk_low=low) if kind == "low" else {}), **ways)
    files = {f"user_defined_functions/{k}.gek": udf(v) for k, v in parts.items()}
    # casino_luck's name on purpose: xNVSE starts every such file, and in a copy used for both this one takes the other's place.
    files["Plugins/Scripts/gr_casino_luck.txt"] = "\r\n".join([*[s(k, 0) for k in [*STATE, "ca", "hide", "fr", "tf", "n"]], 'SetGameMainLoopCallback (CompileScript "lk_loop.gek") 1 1 3', ""])
    return files


def write(outdir, kind="trial", first=""):
    for rel, text in scripts(kind, first).items():
        p = Path(outdir) / "Data/NVSE" / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(text.encode("ascii"))
    limit = dict(view=300, trial=420, amount=1200, kinds=900, stream=300, fresh=900, fresh2=900, low=900, flare=600, clock=300)[kind]
    (Path(outdir) / "run.json").write_text(json.dumps({"log": NAME + ".log", "max_seconds": limit, "fps_clamp": 0}))


if __name__ == "__main__":
    write(*sys.argv[1:4])
