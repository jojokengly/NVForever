"""Write the in-game scripts of the casino Luck measurement (docs/spec-notes/casino-luck.md §2).

Usage: python make_scripts.py PLAN.json OUTDIR     (the plans: plans.py)

OUTDIR receives Data/NVSE/..., to copy into a DISPOSABLE copy of the original game with xNVSE
and JIP LN. The scripts use documented script functions only and press the menus' own
buttons, by the ids of menus/*.xml. They read and patch no game program.

Raw log (append only, in the copy's root), fields split by "|":
  RUN|session s|plan name|xNVSE|JIP version
  BLK|frame|session s|block|game|casino|luck asked|luck read|policy|speed|chips|click every N frames|frame clamp|traits and perks held
  SP|frame|block|holds Early Bird|base Luck|Luck|base Charisma|Charisma|game hour   (Early Bird plan only)
  OBS|frame|session s|block|chips held|chips shown|bet|won here|status|status visible|b3|b4|table total
  CLK|frame|session s|block|button id          (only when the plan sets log_clicks)
  MSG|frame|session s|block|menu code          (a box or menu that was not expected)
  END|frame|session s|block|reason
A block is one stretch at one table with one Luck; every change on screen is one OBS line. It
ends after a fixed number of finished rounds (END ...|rounds|N) or a time limit (END ...|time|N).
NAME_state.log holds the next block: a game started again goes on from there, and a block that a
crash cut off is played again. Only blocks with a "rounds" END count.
"""
import json
import sys
from pathlib import Path

CASINO = {"tops": ("144C3F", "144C3B", 75), "ultraluxe": ("144C40", "144C3C", 75),
          "vikki": ("144C41", "144C3D", 25), "wrangler": ("144C42", "144C3E", 40),
          "gomorrah": ("140521", "139FE0", 60)}
GAMES = {"slots": 1, "blackjack": 2, "roulette": 3}
POLICY = {"spin": 1, "double": 2, "stay": 3, "hit": 4, "none": 5, "hit1": 6}

START = """Player.AuxVarSetFlt "*lk_st" 0
Player.AuxVarSetFlt "*lk_ph" 0
Player.AuxVarSetFlt "*lk_b" 0
Player.AuxVarSetFlt "*lk_s" 0
Player.AuxVarSetFlt "*lk_v0" 0
Player.AuxVarSetFlt "*lk_wait" 0
Player.AuxVarSetFlt "*lk_vn" 0
Player.AuxVarSetFlt "*lk_one" 0
Player.AuxVarSetFlt "*lk_hv" 0
Player.AuxVarSetFlt "*lk_h0" 0
@PRE0@SetGameMainLoopCallback (CompileScript "lk_loop.gek") 1 1 3
"""

# Early Bird plan only: before a block the trait is taken off, Luck and the hour are set, then
# (60 frames later) the trait is given back where the cell asks for it.
PREP = r'''   int pre = Player.AuxVarGetFlt "*lk_pre"
   if pre < (b * 2 + 2) && (mm == 0 || mm == 1023 || mm == 1002 || mm == 1028)
     if pre < (b * 2 + 1)
       let rFn := CompileScript "lk_prepa.gek"
       Player.AuxVarSetFlt "*lk_pre" (b * 2 + 1)
     else
       let rFn := CompileScript "lk_prepb.gek"
       Player.AuxVarSetFlt "*lk_pre" (b * 2 + 2)
     endif
     if rFn
       Call rFn
     endif
     Player.AuxVarSetFlt "*lk_f0" st
     return
   endif
'''

LOOP = r'''begin Function {}
 string_var sOut = ""
 ref rFn = Player
 int st = Player.AuxVarGetFlt "*lk_st"
 int ph = Player.AuxVarGetFlt "*lk_ph"
 int b = Player.AuxVarGetFlt "*lk_b"
 int s = Player.AuxVarGetFlt "*lk_s"
 int f0 = Player.AuxVarGetFlt "*lk_f0"
 int mm = GetActiveMenuMode
 Player.AuxVarSetFlt "*lk_st" (st + 1)
 if ph > 1
   return
 endif
 float t = GetSessionTime
 if ph == 0
   if mm == 1013
     if (st % 600) == 45
       CenterOnCell @CELL@
     endif
   elseif mm == 0 || mm == 1023 || mm == 1002 || mm == 1028
     SetInChargen 0
     EnablePlayerControls 1 1 1 1 1 1 1
     Player.AuxVarSetFlt "*lk_ph" 1
     let sOut := sv_Construct "RUN|%.3f|@NAME@|%g|%g" t (GetNVSEVersionFull) (GetPluginVersion "JIP LN NVSE")
     WriteStringToFile "@LOG@" 1 "%z%r" sOut
     let rFn := CompileScript "lk_resume.gek"
     if rFn
       Call rFn
     endif
   elseif (st % 30) == 0
     CloseActiveMenu
     ClickMenuButton "MessageMenu#1" 1
   endif
   return
 endif
 if s == 0
   if b >= @N@
     let sOut := sv_Construct "END|%g|%.3f|%g|plan done" st t b
     WriteStringToFile "@LOG@" 1 "%z%r" sOut
     Player.AuxVarSetFlt "*lk_ph" 2
     con_QuitGame
     return
   endif
   if (st - f0) < 60
     return
   endif
@PREP@   if mm == 0 || mm == 1023 || mm == 1002 || mm == 1028
     let rFn := CompileScript "lk_block.gek"
     Call rFn
     Player.AuxVarSetFlt "*lk_f0" st
     Player.AuxVarSetFlt "*lk_s" 1
   elseif (st % 10) == 0
     CloseActiveMenu
     ClickMenuButton "MessageMenu#1" 1
   endif
   return
 endif
 if mm != 1080 && mm != 1081 && mm != 1082
   if s == 3 && (Player.AuxVarGetFlt "*lk_g") >= 3 && b < (@N@ - 1)
     Player.AuxVarSetFlt "*lk_ph" 2
     con_QuitGame
     return
   endif
   if s == 3
     Player.AuxVarSetFlt "*lk_f0" st
     Player.AuxVarSetFlt "*lk_b" (b + 1)
     Player.AuxVarSetFlt "*lk_s" 0
   elseif mm != 0 && mm != 1023 && mm != 1002 && mm != 1028
     if (st % 5) == 0
       let sOut := sv_Construct "MSG|%g|%.3f|%g|%g" st t b mm
       WriteStringToFile "@LOG@" 1 "%z%r" sOut
       ClickMenuButton "MessageMenu#1" 1
       CloseActiveMenu
     endif
   elseif s == 2 || (st - f0) > 1500
     let sOut := sv_Construct "END|%g|%.3f|%g|menu not open" st t b
     WriteStringToFile "@LOG@" 1 "%z%r" sOut
     Player.AuxVarSetFlt "*lk_f0" st
     Player.AuxVarSetFlt "*lk_b" (b + 1)
     Player.AuxVarSetFlt "*lk_s" 0
   endif
   return
 endif
 if s == 1
   Player.AuxVarSetFlt "*lk_s" 2
   Player.AuxVarSetFlt "*lk_f0" st
   Player.AuxVarSetFlt "*lk_time0" t
   Player.AuxVarSetFlt "*lk_n" 0
   Player.AuxVarSetFlt "*lk_vn" 0
   Player.AuxVarSetFlt "*lk_one" 0
   Player.AuxVarSetFlt "*lk_pv" 1
   Player.AuxVarSetFlt "*lk_p5" -1
   return
 endif
 if s == 2
   let rFn := CompileScript "lk_play.gek"
   if rFn
     Call rFn
   else
     let sOut := sv_Construct "END|%g|%.3f|%g|play script does not compile" st t b
     WriteStringToFile "@LOG@" 1 "%z%r" sOut
     Player.AuxVarSetFlt "*lk_ph" 2
     con_QuitGame
     return
   endif
@PIC@   let rFn := CompileScript "lk_click.gek"
   if rFn
     Call rFn
   endif
   float lim = Player.AuxVarGetFlt "*lk_lim"
   float t0 = Player.AuxVarGetFlt "*lk_time0"
   int n = Player.AuxVarGetFlt "*lk_n"
   int want = Player.AuxVarGetFlt "*lk_want"
   if (n >= want && (Player.AuxVarGetFlt "*lk_wait") == 0) || (t - t0) > lim
     if n >= want
       let sOut := sv_Construct "END|%g|%.3f|%g|rounds|%g" st t b n
     else
       let sOut := sv_Construct "END|%g|%.3f|%g|time|%g" st t b n
     endif
     WriteStringToFile "@LOG@" 1 "%z%r" sOut
     let sOut := sv_Construct "%g" (b + 1)
     WriteStringToFile "@STATE@" 0 "%z" sOut
     Player.AuxVarSetFlt "*lk_s" 3
     Player.AuxVarSetFlt "*lk_f0" st
   endif
   return
 endif
 if (st % 6) == 0
   if mm == 1080
     ClickMenuButton "SlotMachineMenu#8" 1
   elseif mm == 1081
     ClickMenuButton "BlackJackMenu#8" 1
   else
     ClickMenuButton "RouletteMenu#8" 1
   endif
 endif
 if (st - f0) > 900
   CloseActiveMenu
 endif
end
'''

PLAY = r'''begin Function {}
 int lqSt = Player.AuxVarGetFlt "*lk_st"
 int lqB = Player.AuxVarGetFlt "*lk_b"
 int lqF0 = Player.AuxVarGetFlt "*lk_f0"
 int lqG = Player.AuxVarGetFlt "*lk_g"
 ref lqChip = Player.AuxVarGetRef "*lk_chip"
 int lqHeld = Player.GetItemCount lqChip
 float lqT = GetSessionTime
 float lqVis = 0
 float lqB3 = 0
 string_var lqOut = ""
 string_var lqC = ""
 string_var lqBet = ""
 string_var lqE = ""
 string_var lqS = ""
 string_var lqB4 = ""
 string_var lqTot = ""
 if lqG == 1
@SLOTS@
 elseif lqG == 2
@BLACK@
 else
@ROUL@
 endif
 float lqN1 = ToNumber lqC
 float lqN2 = ToNumber lqBet
 float lqN3 = 0
 if lqG >= 3
   let lqN3 := ToNumber lqTot
 endif
 float lqN4 = sv_Length lqS
 int lqDiff = 0
 if lqN1 != (Player.AuxVarGetFlt "*lk_p1") || lqN2 != (Player.AuxVarGetFlt "*lk_p2")
   let lqDiff := 1
 endif
 if lqN3 != (Player.AuxVarGetFlt "*lk_p3") || lqN4 != (Player.AuxVarGetFlt "*lk_p4")
   let lqDiff := 1
 endif
 if lqVis != (Player.AuxVarGetFlt "*lk_p5") || lqB3 != (Player.AuxVarGetFlt "*lk_p6")
   let lqDiff := 1
 endif
 if lqDiff
   Player.AuxVarSetFlt "*lk_p1" lqN1
   Player.AuxVarSetFlt "*lk_p2" lqN2
   Player.AuxVarSetFlt "*lk_p3" lqN3
   Player.AuxVarSetFlt "*lk_p4" lqN4
   Player.AuxVarSetFlt "*lk_p5" lqVis
   Player.AuxVarSetFlt "*lk_p6" lqB3
   let lqOut := sv_Construct "OBS|%g|%.3f|%g|%g|%z|%z|%z|%z|%g|%g|%z|%z" lqSt lqT lqB lqHeld lqC lqBet lqE lqS lqVis lqB3 lqB4 lqTot
   WriteStringToFile "@LOG@" 1 "%z%r" lqOut
 endif
 int lqShow = lqVis
 int lqWas = Player.AuxVarGetFlt "*lk_pv"
 if lqShow && lqWas == 0
   int lqCnt = Player.AuxVarGetFlt "*lk_n"
   Player.AuxVarSetFlt "*lk_n" (lqCnt + 1)
 endif
 Player.AuxVarSetFlt "*lk_pv" lqShow
 sv_Destruct lqC lqBet lqE
 sv_Destruct lqS lqB4 lqTot
 sv_Destruct lqOut
end
'''

# Picture plans only. The game sweeps the cards away about 9 frames after a result, so its own picture key (Print Screen,
# 183) goes down at the frames "shots" after the result, 2 frames each; no click for "pics" frames. With "deal_shot" also
# that many frames after the Hit button appears, when the first cards lie there; clicks wait until 3 frames later.
# PIC|frame|session s|block|round of the block|chips shown|frames since the result, or 100 + frames since the Hit button
PIC = r'''begin Function {}
 int lqSt = Player.AuxVarGetFlt "*lk_st"
 int lqN = Player.AuxVarGetFlt "*lk_n"
 int lqH = Player.AuxVarGetFlt "*lk_p6"
 int lqShot = -1
 string_var lqOut = ""
 Player.AuxVarSetFlt "*lk_wait" 0
 if lqN != (Player.AuxVarGetFlt "*lk_vn")
   Player.AuxVarSetFlt "*lk_vn" lqN
   Player.AuxVarSetFlt "*lk_v0" lqSt
 endif
 if lqH != (Player.AuxVarGetFlt "*lk_hv")
   Player.AuxVarSetFlt "*lk_hv" lqH
   Player.AuxVarSetFlt "*lk_h0" lqSt
 endif
 int lqAge = lqSt - (Player.AuxVarGetFlt "*lk_v0")
 int lqAgh = lqSt - (Player.AuxVarGetFlt "*lk_h0")
 if lqN > 0 && lqAge < @PICS@
   Player.AuxVarSetFlt "*lk_wait" 1
@ENDS@ elseif lqH && lqAgh < @DEALW@
   Player.AuxVarSetFlt "*lk_wait" 1
   if lqAgh == @DEAL@
     let lqShot := 100 + lqAgh
   elseif lqAgh == (@DEAL@ + 2)
     ReleaseKey 183
   endif
 endif
 if lqShot >= 0
   int lqB = Player.AuxVarGetFlt "*lk_b"
   float lqT = GetSessionTime
   float lqP = Player.AuxVarGetFlt "*lk_p1"
   let lqOut := sv_Construct "PIC|%g|%.3f|%g|%g|%g|%g" lqSt lqT lqB lqN lqP lqShot
   WriteStringToFile "@LOG@" 1 "%z%r" lqOut
   HoldKey 183
 endif
 sv_Destruct lqOut
end
'''


def pic(plan, log):
    rows = []
    for k, a in enumerate(plan["shots"]):
        rows += [f"   {'if' if k == 0 else 'elseif'} lqAge == {a}", "     let lqShot := lqAge", f"   elseif lqAge == {a + 2}", "     ReleaseKey 183"]
    d = plan.get("deal_shot")
    return (PIC.replace("@PICS@", str(plan["pics"])).replace("@LOG@", log).replace("@ENDS@", "\n".join(rows + ["   endif", ""]))
            .replace("@DEALW@", str(d + 3 if d else 0)).replace("@DEAL@", str(d or 99)))


# "hold" plans: the next click waits this many frames from the result on, so that a picture taken from
# outside shows the reels at rest whether the spin won or lost. No key is pressed here.
HOLD = r'''begin Function {}
 int lqSt = Player.AuxVarGetFlt "*lk_st"
 int lqN = Player.AuxVarGetFlt "*lk_n"
 Player.AuxVarSetFlt "*lk_wait" 0
 if lqN != (Player.AuxVarGetFlt "*lk_vn")
   Player.AuxVarSetFlt "*lk_vn" lqN
   Player.AuxVarSetFlt "*lk_v0" lqSt
 endif
 if lqN > 0 && (lqSt - (Player.AuxVarGetFlt "*lk_v0")) < @HOLD@
   Player.AuxVarSetFlt "*lk_wait" 1
 endif
end
'''

CLICK = r'''begin Function {}
 int lqSt = Player.AuxVarGetFlt "*lk_st"
 int lqB = Player.AuxVarGetFlt "*lk_b"
 int lqF0 = Player.AuxVarGetFlt "*lk_f0"
 int lqG = Player.AuxVarGetFlt "*lk_g"
 int lqPol = Player.AuxVarGetFlt "*lk_pol"
 int lqEv = Player.AuxVarGetFlt "*lk_k"
 float lqT = GetSessionTime
 int lqBtn = 3
 string_var lqOut = ""
 if (Player.AuxVarGetFlt "*lk_n") >= (Player.AuxVarGetFlt "*lk_want")
   return
 endif
@WAIT@ if (lqSt - lqF0) < 11 || (lqSt % lqEv) != 0
   return
 endif
 int lqHit = Player.AuxVarGetFlt "*lk_p6"
 float lqTot = Player.AuxVarGetFlt "*lk_p3"
 int lqOne = Player.AuxVarGetFlt "*lk_one"
 if lqHit == 0
   Player.AuxVarSetFlt "*lk_one" 0
 endif
 if lqG == 1
   ClickMenuButton "SlotMachineMenu#3" 1
 elseif lqG == 2
   if lqPol == 2 || lqHit == 0
     let lqBtn := 4
     ClickMenuButton "BlackJackMenu#4" 1
   elseif lqPol == 3
     let lqBtn := 8
     ClickMenuButton "BlackJackMenu#8" 1
   elseif lqPol == 6
     if lqOne == 0
       Player.AuxVarSetFlt "*lk_one" lqSt
       ClickMenuButton "BlackJackMenu#3" 1
     elseif (lqSt - lqOne) > 11
       let lqBtn := 8
       ClickMenuButton "BlackJackMenu#8" 1
     else
       let lqBtn := 0
     endif
   else
     ClickMenuButton "BlackJackMenu#3" 1
   endif
 elseif lqTot > 0
   let lqBtn := 5
   ClickMenuButton "RouletteMenu#5" 1
 else
   ClickMenuButton "RouletteMenu#3" 1
 endif
@CLK@ sv_Destruct lqOut
end
'''

CLK = ''' let lqOut := sv_Construct "CLK|%g|%.3f|%g|%g" lqSt lqT lqB lqBtn
 WriteStringToFile "@LOG@" 1 "%z%r" lqOut
'''


def reads(menu, p, chips, bet, status, b3, b4, total=None):
    root = f"{menu}\\NOGLOW_BRANCH\\{p}_MainRect\\"
    info = root + f"{p}_InfoRect\\"
    rows = [("lqC", info + f"{p}_ChipsDisplay\\{chips}"), ("lqBet", info + f"{p}_CurrentBetDisplay\\{bet}"),
            ("lqE", info + f"{p}_CasinoNameDisplay\\{p}_TotalEarningsValue"), ("lqS", root + status),
            ("lqB4", root + f"{p}_ButtonRect\\{b4}")]
    if total:
        rows.append(("lqTot", info + f"{p}_TotalBetDisplay\\{total}"))
    out = [f'   let {v} := GetUIString "{x}\\string"' for v, x in rows]
    out += [f'   let lqVis := GetUIFloatAlt "{root}{status}\\visible"', f'   let lqB3 := GetUIFloatAlt "{root}{p}_ButtonRect\\{b3}\\visible"']
    return "\n".join(out)


PLAY = (PLAY.replace("@SLOTS@", reads("SlotMachineMenu", "SMM", "SMM_ChipCountValue", "SMM_SkillValue", "SMM_StatusText", "SMM_Spin", "SMM_Spin"))
        .replace("@BLACK@", reads("BlackJackMenu", "BJM", "BJM_ChipCountValue", "BJM_SkillValue", "BJM_StatusText", "BJM_Hit", "BJM_Double_Deal"))
        .replace("@ROUL@", reads("RouletteMenu", "ROM", "ROM_ChipCountValue", "ROM_CurrentBetValue", "ROM_StatusText", "ROM_FinishBet", "ROM_FinishBet", "ROM_TotalBetValue")))


def udf(*lines):
    return "\n".join(["begin Function {}"] + [" " + x for x in lines] + ["end", ""])


# "extra": "traits" holds every trait of the base game and Old World Blues, Finesse and Just Lucky I'm Alive at once.
TRAITS = [("FalloutNV.esm", x) for x in "164ED1 137B02 137AFE 135F05 135EC8 135EC7 135EC6 135EC5 135EC4 0ED568 094EC1".split()] + \
         [("OldWorldBlues.esm", x) for x in "0133AE 012B86 01276E 01276D 01276B 012767".split()] + [("LonesomeRoad.esm", "00C24F")]


def perks(add):
    out = ["int n = 0"]
    for k, (m, f) in enumerate(TRAITS):
        out += [f'ref r{k}x = GetFormFromMod "{m}" "{f}"', f"if r{k}x", f"  if (Player.HasPerk r{k}x) == {0 if add else 1}", f"    Player.{'Add' if add else 'Remove'}Perk r{k}x", "  endif",
                f"  let n := n + (Player.HasPerk r{k}x)", "endif"]
    return out + ['Player.AuxVarSetFlt "*lk_perks" n']


# The Early Bird trait (OldWorldBlues.esm PERK 0x012767): more of every S.P.E.C.I.A.L. from 6 to 12 o'clock.
EB = 'ref rEB = GetFormFromMod "OldWorldBlues.esm" "012767"'
SHOW = {"slots": "ShowSlotMachineMenuParams", "blackjack": "ShowBlackJackMenuParams", "roulette": "ShowRouletteMenuParams"}
EDID = {"tops": "TheTopsCasinoData", "ultraluxe": "UltraLuxeCasinoData", "vikki": "VikkiVanceCasinoData",
        "wrangler": "AtomicWranglerCasinoData", "gomorrah": "GomorrahCasinoData"}


def is_early(plan):
    """Whether the plan compares the player with and without the Early Bird trait."""
    return any(x.get("extra") == "earlybird" for x in plan["cells"])


def block_files(plan, log):
    """One small script per action, so that one the game refuses to compile is named in nvse.log and the rest still run."""
    # plan["cells"] are the different settings, plan["order"] says which cell each block plays.
    cells, order = plan["cells"], plan["order"]
    early = is_early(plan)
    files, pick = {}, []
    for i, x in enumerate(cells):
        calls = []
        cas, game, luck, sp = x.get("casino", "tops"), x["game"], x["luck"], x.get("speed", 1)
        c, chip, mx = CASINO[cas]
        mx = mx if game == "slots" else 200
        form = f'ref rCas = GetFormFromMod "FalloutNV.esm" "{c}"'
        chipf = f'ref rChip = GetFormFromMod "FalloutNV.esm" "{chip}"'
        spn = str(sp).replace(".", "p")
        mn = x.get("min", 1)
        key = f"{cas}_{SHOW[game][4:9].lower()}" + (f"_{mn}" if mn > 1 else "")
        ex = x.get("extra", "none")
        if early:
            first = {"lk_held": udf(EB, "int h = 0", "if rEB", "  let h := Player.HasPerk rEB", "endif", 'Player.AuxVarSetFlt "*lk_perks" h')}
        else:
            first = {f"lk_extra_{ex}": udf(*perks(ex == "traits")), f"lk_luck{luck}": udf(f"Player.SetAV Luck {luck}")}
        steps = {**first,
                 f"lk_chipref_{cas}": udf(chipf, 'Player.AuxVarSetRef "*lk_chip" rChip'),
                 f"lk_chips_{cas}": udf(chipf, "int n = Player.GetItemCount rChip", "if n < 5000", "  Player.AddItem rChip 20000 1", "endif"),
                 f"lk_max_{cas}": udf(form, "SetCasinoMaxWinnings rCas 1000000000"),
                 f"lk_speed{spn}": udf(f"SetGlobalTimeMultiplier {sp}"),
                 "lk_clamp": udf('float cl = GetNumericINISetting "iFPSClamp:General"', 'Player.AuxVarSetFlt "*lk_cl" cl'),
                 f"lk_cfg{i}": udf(*[f'Player.AuxVarSetFlt "*lk_{k}" {v}' for k, v in
                                     (("g", GAMES[game]), ("pol", POLICY[x["policy"]]), ("k", x["every"]), ("lim", x.get("seconds", 90)), ("want", x.get("rounds", 9999)),
                                      ("cas", list(CASINO).index(cas)), ("lk", luck), ("sp", sp))]),
                 "lk_head": udf('string_var sOut = ""', *[f'float v{k} = Player.AuxVarGetFlt "*lk_{k}"' for k in ("st", "b", "g", "cas", "lk", "pol", "sp", "k", "cl", "perks")],
                                'ref rChip = Player.AuxVarGetRef "*lk_chip"', "float vt = GetSessionTime", "int rd = Player.GetAV Luck",
                                "int ch = Player.GetItemCount rChip",
                                'let sOut := sv_Construct "BLK|%g|%.3f|%g|%g|%g|%g|%g|%g|%g|%g|%g|%g|%g" vst vt vb vg vcas vlk rd vpol vsp ch vk vcl vperks',
                                f'WriteStringToFile "{log}" 1 "%z%r" sOut')}
        if early:
            steps["lk_special"] = udf('string_var sOut = ""', 'float st = Player.AuxVarGetFlt "*lk_st"', 'float b = Player.AuxVarGetFlt "*lk_b"', 'float h = Player.AuxVarGetFlt "*lk_perks"',
                                      "float bl = Player.GetBaseActorValue Luck", "float cl = Player.GetActorValue Luck", "float bc = Player.GetBaseActorValue Charisma", "float cc = Player.GetActorValue Charisma",
                                      "float hr = GetCurrentTime", 'let sOut := sv_Construct "SP|%g|%g|%g|%g|%g|%g|%g|%.3f" st b h bl cl bc cc hr', f'WriteStringToFile "{log}" 1 "%z%r" sOut')
            files[f"lk_pa{i}"] = udf(EB, "if rEB", "  if Player.HasPerk rEB", "    Player.RemovePerk rEB", "  endif", "endif", f"Player.SetAV Luck {luck}", "set GameHour to 9")
            files[f"lk_pb{i}"] = udf(EB, "if rEB", "  Player.AddPerk rEB", "endif", "set GameHour to 9") if ex == "earlybird" else udf("set GameHour to 9")
        opens = {f"lk_open_{key}_a": udf(form, f"{SHOW[game]} rCas {mn} {mx} 0"),
                 f"lk_open_{key}_b": udf(f"{SHOW[game]} {EDID[cas]} {mn} {mx} 0"),
                 f"lk_open_{key}_c": udf(f'Console "{SHOW[game]} {c} {mn} {mx} 0"')}
        files.update(steps)
        files.update(opens)
        for n in steps:
            calls += [f'  let rFn := CompileScript "{n}.gek"', "  if rFn", "    Call rFn", "  endif"]
        a, b2, c2 = opens
        calls += [f'  let rFn := CompileScript "{a}.gek"', "  if rFn", "    Call rFn", "  else",
                  f'    let rFn := CompileScript "{b2}.gek"', "    if rFn", "      Call rFn", "    else",
                  f'      let rFn := CompileScript "{c2}.gek"', "      if rFn", "        Call rFn", "      endif", "    endif", "  endif"]
        files[f"lk_cell{i}"] = udf("ref rFn = Player", *[c[2:] for c in calls])
        pick += [f"{'if' if i == 0 else 'elseif'} c == {i}", f'  let rFn := CompileScript "lk_cell{i}.gek"']
    pick += ["endif", "if rFn", "  Call rFn", "endif"]
    size, page = 100, []
    for k in range(0, len(order), size):
        rows = []
        for j, c in enumerate(order[k:k + size]):
            rows += [f"{'if' if j == 0 else 'elseif'} b == {k + j}", f'  Player.AuxVarSetFlt "*lk_c" {c}']
        files[f"lk_ord{k // size}"] = udf('int b = Player.AuxVarGetFlt "*lk_b"', *rows, "endif")
        page += [f"{'if' if k == 0 else 'elseif'} b < {k + size}", f'  let rFn := CompileScript "lk_ord{k // size}.gek"']
    files["lk_resume"] = udf(f'string_var lqTxt = ReadStringFromFile "{plan["name"]}_state.log"', "int lqGo = ToNumber lqTxt",
                             'Player.AuxVarSetFlt "*lk_b" lqGo', "sv_Destruct lqTxt")
    files["lk_block"] = udf('int b = Player.AuxVarGetFlt "*lk_b"', "ref rFn = Player", *page, "endif", "if rFn", "  Call rFn", "endif",
                            'int c = Player.AuxVarGetFlt "*lk_c"', "let rFn := Player", *pick)
    for which in "ab" if early else "":
        files[f"lk_prep{which}"] = udf('int b = Player.AuxVarGetFlt "*lk_b"', "ref rFn = Player", *page, "endif", "if rFn", "  Call rFn", "endif", 'int c = Player.AuxVarGetFlt "*lk_c"', "let rFn := Player",
                                       *[x.replace("lk_cell", f"lk_p{which}") for x in pick])
    return {k + ".gek": v for k, v in files.items()}


def scripts(plan):
    """Every in-game script of the plan, by its path under Data/NVSE."""
    log, early = plan["name"] + ".log", is_early(plan)
    loop = (LOOP.replace("@PIC@", '   let rFn := CompileScript "lk_pic.gek"\n   if rFn\n     Call rFn\n   endif\n' if plan.get("pics") or plan.get("hold") else "").replace("@PREP@", PREP if early else "").replace("@LOG@", log).replace("@N@", str(len(plan["order"])))
            .replace("@NAME@", plan["name"]).replace("@CELL@", plan["cell"]).replace("@STATE@", plan["name"] + "_state.log"))
    udfs = {"lk_loop.gek": loop, "lk_play.gek": PLAY.replace("@LOG@", log),
            "lk_click.gek": CLICK.replace("@WAIT@", ' if (Player.AuxVarGetFlt "*lk_wait")\n   return\n endif\n' if plan.get("pics") or plan.get("hold") else "").replace("@CLK@", CLK if plan.get("log_clicks") else "").replace("@LOG@", log), **block_files(plan, log)}
    if plan.get("hold"):
        udfs["lk_pic.gek"] = HOLD.replace("@HOLD@", str(plan["hold"]))
    if plan.get("pics"):
        udfs["lk_pic.gek"] = pic(plan, log)
    start = START.replace("@PRE0@", 'Player.AuxVarSetFlt "*lk_pre" 0\n' if early else "")
    return {"Plugins/Scripts/gr_casino_luck.txt": start, **{"user_defined_functions/" + k: v for k, v in udfs.items()}}


def write(plan, outdir):
    for rel, text in scripts(plan).items():
        p = Path(outdir) / "Data/NVSE" / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(text.replace("\n", "\r\n").encode("ascii"))


if __name__ == "__main__":
    write(json.loads(Path(sys.argv[1]).read_text(encoding="utf-8")), sys.argv[2])
