# Screen splatter (TriggerScreenSplatter, SetScreenSplatterFade, ClearScreenSplatter)

Built 2026-10-18 (branch claude/screen-video; outstanding.md §1 row 18); the hurt
blood and the flare 2026-10-20 (queue item 16, branch claude/q16-hurt-splatter, §4); the hurt
blood's amount and every splat's size, strength and fade set to the original's 2026-12-30 (§6). Code:
`crates/fnv-game/src/functions/misc.rs`, `functions/ui.rs` (`SplatterRequests`),
`engine/nvf-play/src/screen_splatter.rs`.

## 1. Callers [observed: decoded scripts of the ten masters]

Only the opening's cut cemetery scene (`QUST 0x00102037`, VCG00; bink-films.md §1):

| Stage | Calls |
|---|---|
| 36 | `SetScreenSplatterFade 0.5 1`, `TriggerScreenSplatter 50 25 2 2` |
| 37 | `TriggerScreenSplatter 50 21 2 2` |
| 38 | `TriggerScreenSplatter 100 17 2 2` |
| 39 | `TriggerScreenSplatter 100 12 3 2` |
| 50 | `SetScreenSplatterFade 0.5 1`, `TriggerScreenSplatter 100 20 2 2`, `50 16 2 2`, `100 13 2.5 2`, `50 9 2 2` |
| 100 | `ClearScreenSplatter` |

The stages are 4 s apart (each sets a 4 s timer) and the durations fall by 4 (25, 21,
17), so the splats of stages 36–38 would end together [observed: the stage scripts].

## 2. Parameters

The vanilla wiki pages are empty. The JohnnyGuitar NVSE extension documents
`TriggerScreenSplatterEx splatterCount splatterDuration sizeMultiplier opacityMultiplier
alphaTexture colorTexture flareTexture fade` [documented: GECK wiki, owner export]: the
alpha texture an atlas of splat shapes, the colour texture an atlas of their colours,
the flare texture "the lens flare when vision is blocked/blurred by the splatter".
Taken here as the vanilla call's first four parameters [hypothesis]; the original's
pictures (§5) agree: the darkening grows with the count, about as the square of the size
factor and with the opacity factor.

SetScreenSplatterFade's `0.5 1`: the share of a splat's time after which it fades, and
the fade switch [hypothesis: from the setting `fBloodSplatterFadeStart` and the Ex
variant's int `fade`]. Its real effect cannot be observed: the call quits the original
(§5). Without a call, splats stay as they are for `fBloodSplatterFadeStart` of their time (§6)
[observed].

## 3. Game data [observed: FalloutNV.esm GMST, Fallout - Textures2.bsa, Fallout_default.ini]

The values are the load order's (GMST records by these names, `fnvtool`).

| Setting | Use here |
|---|---|
| fBloodSplatterMinSize / MaxSize | twice this is a splat's side as a share of the screen **height**, × size factor [observed at 4:3, §6; fitted at 16:9] |
| fBloodSplatterMinOpacity / MaxOpacity | opacity range [observed, §6], × opacity factor with no cap at 1 [fitted, §5] |
| fBloodSplatterOpacityChance | chance of the second range [hypothesis; the opacities seen fit it, §6] |
| fBloodSplatterMinOpacity2 / MaxOpacity2 | the second opacity range [hypothesis; as above] |
| fBloodSplatterDuration | seconds of the game's clock: the hurt blood's time [observed, §6]; when a call gives none [hypothesis]; a call's own duration [observed, §5] |
| fBloodSplatterFadeStart | the share of its time a splat stays as it is before it fades [observed, §6] |
| iBloodSplatterMaxCount | not a cap on a call: 100 darkens far more than 25 would [observed, §5]; the most splats hits put on the screen [observed, §6] |
| fBloodSplatterFlareSize / FlareMult / FlareOffsetScale | not used: no flare was seen (§4, §6) |

`[ScreenSplatter] bScreenSplatterEnabled=1` is the INI's only splatter key.

Textures under `textures\gore\`: `screenbloodalpha01opt.dds` (256², DXT5, four soft blob
shapes in its alpha, 2×2) and `screenbloodcolor01opt.dds` (256², DXT1, four red blobs,
2×2); single-splat versions `screenbloodalpha01`–`03.dds` and `screenbloodcolor01.dds`
(128²); `screenblooddot01.dds` (DXT5) and `screenblooddot02.dds` (DXT1), single round
dots, use not known. A splat here is one atlas cell: the colour cell's RGB with the
shape cell's alpha, turned by half a turn [observed for the "opt" shape atlas, §6; hypothesis
for the color atlas].

Placement: uniform over the screen [hypothesis]; no rotation but the half turn [observed, §6]. The splats lie under the
HUD and every menu [hypothesis].

## 4. Blood when the player is hurt (built 2026-10-20, queue item 16)

What is known [documented: GECK wiki, owner export]: ClearScreenBlood (console only)
"clears all blood present on the screen after taking damage", so the original does put
blood there when the player is hurt; Fallout 3's TriggerScreenBlood shows "the blood
effect on screen which will slowly fade away", its count 1 to 100; ApplyImageSpaceModifier's
page says the BloodISFX modifier is unused, renamed, and that TriggerScreenBlood plays "the
actual blood effect". No game setting names the hurt blood: the masters' settings with
`blood` or `splat` in their names are the `fBloodSplatter*`/`iBloodSplatterMaxCount` of
§3 and `sBloodParticleDefault` (an impact model) [observed: GMST dump of the ten
masters 2026-10-20]; the INI has only `bScreenSplatterEnabled` (and `bUseThreadedBlood`).
So the hurt blood was taken to be the same splats, and `player.DamageActorValue Health 40`
putting none there [observed, §5] made it a hit's, not a Health loss's. §6 confirms both.

The rule, measured in §6 (until 2026-12-30: `ceil(lost / maximum Health ×
iBloodSplatterMaxCount)` splats, a guess):

- **When**: a hit that takes Health from the player: a creature's blow, a shot, an explosion,
  in third person too [observed]; not DamageActorValue, not falls [observed]; not god mode
  (no Health lost) [design].
- **How much**: `lost / 10` plus a random number from 1 to 3, the fraction of the sum dropped;
  the maximum Health does not matter. A loss under 5 counts as 5, so even the smallest hit gives 1 to 3
  splats, 2 on average [observed from 0.6 Health lost up, tested on fresh hits, §6; that the line is
  at 5 is fitted, 6 fits as well]. A flamer or automatic fire can so fill the screen to the cap with
  little Health lost; whether hits that follow each other quickly each count in full was not
  measured [hypothesis]. They are a call's with the factors 1 and the duration `fBloodSplatterDuration`.
- **Cap**: hits add splats only while the screen holds fewer than `iBloodSplatterMaxCount`,
  up to it (25 measured) [observed]. The scripts' calls are not capped by it (§5); whether their
  splats count toward it is not known: here they do [design].
- **Clearing**: ClearScreenSplatter takes only the scripts' splats and leaves a hit's [observed,
  §6]; the console's ClearScreenBlood takes both here [documented: above; one trial hit's blood
  stayed after `csb` in the original, not looked into].
- ClearScreenBlood and TriggerScreenBlood have no opcode in the function table and no shipped
  script calls them [observed: the catalogue has no opcode or calls].

**No flare.** The JohnnyGuitar page's flare texture is "the lens flare when vision is
blocked/blurred by the splatter" (§2), and §5's pictures showed bright red-white glints at the
cores with the opacity factor 2. Until 2026-12-30 each splat carried a glowing dot for that, a
guess. The original's splats have no light of their own (§6), so it is gone, and
`fBloodSplatterFlareSize`, `FlareMult` and `FlareOffsetScale` are not used; what they do is not
known.

Log: `screen splatter: <n> splats on the screen (hurt: <lost> of <max> health)`. Smoke
`screen-splatter-hurt`: the hit aid hurts the player for 30 and 8 of the starting 105
(or whatever the save has) Health, then both clearing commands.

### Not built or not checked

- The short blur of the picture at a hit (seen in the trial run; perhaps the modifier `GetHit`,
  IMAD 0x00000162 [hypothesis]).
- Blood on the screen from other actors bleeding close by: three geckos blown apart 80 units
  away left none that could be told from the gore in the world, but the kill camera had moved
  the view.

## 5. Checks

Unit tests: `nvf_play::screen_splatter` (ranges, no cap, fade, alpha gain, settings, atlas cells),
`fnv-game` `functions.rs` `films_splatter_and_cell_image_space`; hurt counts and the
red's tint. Smokes `screen-splatter`, `screen-splatter-hurt`. Capture job `tools/capture/jobs/fx_screen_splatter_look.steps.json`
(save nvfstrip), one call per step with a picture after each: counts 1 and 10, stage
36's call (50 25 2 2), count 100, stage 50's call (100 20 2 2) through its 20 s, the size
and opacity factors, ClearScreenSplatter, the screen after `player.DamageActorValue
Health 40`, and last SetScreenSplatterFade: once with splats already on the screen,
then with the fade switch off.

**The original's pictures** (run 2026-10-18 from nvfstrip, Freeside's north gate at
night, 1920×1080; output `C:\fnv-private\capture\out\fx_screen_splatter_look.1792356085.jsonl`,
pictures `C:\fnv-private\capture\shots\fx_screen_splatter_look.*.png`) [observed]. Each
picture against the clean one, darkening = 1 − brightness ratio averaged over the screen
(the scene's own change between clean pictures is about 0.013):

| Call | Darkening | Seen |
|---|---|---|
| 1 20 1 1 | 0.00 | nothing |
| 10 20 1 1 | 0.02 | four or five soft dark blobs where the scene is bright, about a quarter of the screen height across |
| 100 1 1 1 | 0.13 | many soft blobs all over |
| 10 20 3 1 | 0.23 | larger blobs |
| 10 20 1 2 | 0.07 | the same blobs, darker, with bright red-white glints at the cores |
| 10 20 2 2 | 0.19 | |
| 50 25 2 2 | 0.61 | most of the screen dark |
| 100 20 2 2 at 0.5 / 5.5 / 10.5 / 15.5 / 21 s | 0.87 / 0.82 / 0.72 / 0.49 / 0.06 (means of the screen) | nearly black, lighter at each step, gone at 21 s |

What follows [fitted]: the splats darken what is under them (black-red over-paint, dark
soft blobs with a red core, the textures' look); the count is the number of splats
(10 shows several blobs; 100 darkens about seven times as much as 10 and 50 about five
times as much, with overlap taken out as −ln(1 − darkening), where a cap of 25 would
give 2.5), so iBloodSplatterMaxCount does not cap it; the size factor works about as
its square (3 → 12.7× the darkening of 1) and the opacity factor about linearly with
no cap at 1 (2 → 2.5–3.6×), so a texel's alpha is the shape's alpha times the opacity,
at most 1. The splat's side and the fade were first read wrongly from these pictures (a share
of the width; a fade from the start): §6's model gives this table's numbers without either. ClearScreenSplatter leaves the
screen clean of a script's splats.

**SetScreenSplatterFade quits the original** [observed, three runs]: the first run ended
inside a step that began with `SetScreenSplatterFade 0.5 1`; twice more the split job's
step with `SetScreenSplatterFade 0.5 1` alone never returned, once as the first
splatter call of the session, once with ten splats on the screen. The game ended with
nothing logged. So the call's effect cannot be observed from scripts, and the values
here stay a hypothesis. No player meets it: the opening stages that call it are never
reached (§1).

Our SetScreenSplatterFade only records its two values and is safe with any input
(`misc::set_screen_splatter_fade`).

Bounds here [engineering choice]: count at least 0 and at most iBloodSplatterMaxCount
on the screen (that setting itself at most 1,000), duration at most an hour, the size
and opacity factors 0 to 10, a value that is not a number taken as missing.

## 6. The original's hurt blood, measured (2026-12-30)

**How.** The unmodified Steam `FalloutNV.exe` with xNVSE 6.4.8 and JIP LN NVSE 57.30 (every
JIP game patch off), only the game's own masters loaded, 800×600, a new game. The scripts of
`tools/capture/hurt_blood/make_scripts.py` take the player to the Searchlight Airport runway
(WastelandNV 37000, -117160) at 9:00 in clear weather, looking up into empty sky with the HUD
hidden, put a creature (or another cause) beside the player, log each Health loss, and a tool
outside the game takes the window's picture at set times after it. Each picture is compared
with the last one before the hit (`measure.py`, `fit_splats.py`; printed outputs in
`tools/capture/hurt_blood/counts/`). Splats on top of each other or with their middle off the
screen are missed, so a count can be too low, not too high.

**How many** [observed]. Counts 0.5 s after the hit, four hits each:

| Health lost | Maximum Health | Counts | The rule below can give |
|---|---|---|---|
| 6 (gecko, DT 29) | 300 | 1, 1, 3, 3 | 1 to 3 |
| 12 (radscorpion, DT 50) | 300 | 3, 3, 4, 3 | 2 to 4 |
| 30 (gecko) | 300 | 4, 4, 5, 4 | 4, 5 |
| 30 (gecko) | 50,000 | 4, 4, 4, 4 | 4, 5 |
| 30 (deathclaw, DT 95) | 300 | 5, 4, 4, 4 | 4, 5 |
| 60 (radscorpion) | 300 | 8, 7, 7, 8 | 7, 8 |
| 60 (radscorpion) | 1,500 | 7, 8, 7, 8 | 7, 8 |
| 60 (deathclaw, DT 65) | 300 | 8, 8, 8, 8 | 7, 8 |
| 125 (deathclaw) | 300 | 12, 12, 18, 13 | 13 to 15 |
| 125 (deathclaw) | 50,000 | 14, 13, 15, 13 | 13 to 15 |
| 250 (deathclaw, critical) | 1,500 | 24, 23, 23, 21 | 25 (the cap) |

(The 18 has the sun in the view at 0.5 s; the same hit's picture at 0.11 s gives 12.) So the
number follows the Health lost, after DT, and not its share of the maximum.

These counts first led to `2 + lost / 10`, rounded up. Its predictions for six other losses were
fixed before those were run (job `fresh`, ten hits each in two starts), **and it failed**: 22 lost
gave 3 or 4 splats, never 5. The counting is not the reason: TriggerScreenSplatter 5, 10, 15 and 25
in the same runs were counted as 4.9, 10.0, 14.7 and 22.9 on average. Counts of all jobs together
(`rule.py`, `counts/rule.txt`):

| Health lost | Hits | Counts | Mean | The rule can give |
|---|---|---|---|---|
| 22 | 10 | 3 to 4 | 3.7 | 3 to 5 |
| 45 | 10 | 5 to 7 | 6.1 | 5 to 7 |
| 75 | 10 | 8 to 10 | 9.0 | 8 to 10 |
| 105 | 10 | 10 to 13 | 11.7 | 11 to 13 |
| 150 | 10 | 15 to 17 | 16.1 | 16, 17 |
| 200 | 10 | 19 to 22 | 20.2 | 21, 22 |

**The rule**: `lost / 10` plus a random number spread evenly from 1 to 3, the fraction of the sum
dropped, at most 25 on the screen. Of nine short rules tried it fits all these counts best
(log-likelihood -123.5; the next -138.6, the first rule -203.1), with about n × 0.35% of the splats
missed when n are there. It was made from these counts, so its predictions for four more losses were
fixed before they were run (job `fresh2`, 24 hits each in two starts; `counts/rule-fresh2.txt`). It
failed if a count was above the most the rule can give, or a mean off by more than 0.4. **It passed**:

| Health lost | Counts | The rule can give | Mean seen | Mean predicted |
|---|---|---|---|---|
| 8 | 1 to 3 | 1 to 3 | 2.50 | 2.28 |
| 35 | 4 to 6 | 4 to 6 | 4.83 | 4.91 |
| 50 | 5 to 7 | 6, 7 | 6.29 | 6.32 |
| 90 | 9 to 11 | 10, 11 | 10.17 | 10.12 |

(The 5s and 9s, two each, are missed splats: the predicted shares had 5% and 15% of them.)

**Small hits** [observed] (January 1, 2027, 12:28 and 1:13 AM US Eastern, job `low`, same place and
setup). The smallest loss above is 6. For less, a gecko's bite at DT 29 was made smaller by Very Easy's
factor on damage to the player, set by the script; the log gives the real losses. 48 hits in each of two
starts, `counts/rule-low.txt`. The rule's predictions were fixed first, **and it failed**: the mean
of all hits may be off by 0.2 and a row's by 0.4. After the first start a second rule was written
down, a loss under 5 counts as 5, and the second start was its test. **It passed**: on those 48 hits its
log-likelihood is -48.8, the first rule's -60.1 (a lead of 2 was asked for).
By the first limits that start alone just misses: its mean is 2.21 against 1.98 (off by 0.23, limit
0.2), and the row at 4.5 lost 2.42 against 1.98 (off by 0.44, limit 0.4). Both starts together are well
inside (2.06 against 1.98), but the first of them made the rule.

| Health lost | 1 / 2 / 3 splats, both starts | Mean seen | In the second start | Without the least of 5 | With it |
|---|---|---|---|---|---|
| 0.6 | 5 / 12 / 7 | 2.08 | 2.17 | 1.55 | 1.98 |
| 1.5 | 5 / 16 / 3 | 1.92 | 2.00 | 1.64 | 1.98 |
| 3 | 6 / 9 / 9 | 2.12 | 2.25 | 1.79 | 1.98 |
| 4.5 | 3 / 15 / 6 | 2.12 | 2.42 | 1.93 | 1.98 |
| all | 19 / 52 / 25 | 2.06 | 2.21 | 1.73 | 1.98 |

Where the line is, is not settled: with 6 instead of 5 the counts of all jobs fit as well (`counts/rule-all.txt`; log-likelihood
-311.7 and -312.3), with 3 or 8 worse (-317.4 both).

**Clearing** [observed, twice each in two starts]. ClearScreenSplatter 4 s after
TriggerScreenSplatter 10 leaves none of the 10; after a radscorpion's blow it leaves all the blood.

**The cap** [observed]. A deathclaw striking for 40 s (125 a blow): the first blow gives 14 or
15, the second brings the screen to 23 or 24 counted, and further blows add nothing until the
first splats are gone. That fits a cap of 25, `iBloodSplatterMaxCount`.

**Causes** [observed, three times each]. 10mm pistol (16.06 lost: 3, 3, 3), fragmentation
explosion (125: 13 to 14 once its smoke is gone) and a blow in third person give blood; a fall
(573 lost) and `DamageAV Health 100` give none.

**Size, shape, opacity** [observed]. 62 splats stood alone in the amount job's pictures. 53 of
them fit one of the four shapes of `screenbloodalpha01opt.dds`, turned by half a turn (never
as stored or mirrored), with an error under 0.8% of the brightness: sides 0.250 to 0.369 of the
picture's height, opacities 0.33 to 0.96, all four shapes about equally often. The sides
are twice the size settings' range, and the opacities lie in the opacity settings'. The other 9 lie on a missed splat.

**Strength** [observed at this place]. A splat leaves `(1 - a)²` of the shown green and blue value,
not `1 - a` (a: the shape's alpha times the opacity, at most 1). Why the square is not known.

**The red** [observed at this place]. Of the shown red a splat leaves `0.58 (x + y) a c` more: c is
the red of `screenbloodcolor01opt.dds` at that point (0 to 1), x and y the splat's middle, from 0 at
the screen's left and top to 1. So a splat's core is dark at the top left and nearly keeps the red
behind it at the bottom right, and it never glows: with size and opacity factors up to 2 no pixel's
red, green or blue rose by more than 2 of 255, the sky's own noise, and `100 20 2 2` left the picture
0.85 and 0.89 darker (job `flare`). The glints of §5 were then bright scenery kept in red
[hypothesis]. Why the place counts is not known.

The rule was made from splats of the jobs `amount` and `flare` (65 with a looser limit for the fit;
`red.py` as committed takes 37 of them, factors 0.58 and 0.56). Then 0.58 was fixed, and the
limits for a test on the pictures of `fresh2`: what is left under 5 of 255, and seen over rule
between 0.9 and 1.15 on average. It passed on 105 splats: 4.3 and 1.09 (`red.py`,
`counts/original-red.txt`; without the place 10.9 is left).

The interface here blends in linear light, so the shader takes both shares to the power 2.2, and its
blend multiplies the picture under it instead of adding a color [engineering choice].

**Fade** [observed]. Steady for 8 s, then evenly down to nothing at 20 s **of the game's clock**,
for a hit's blood and for `TriggerScreenSplatter 10 20 1 1` alike:

| Case | Frames a second | Game's clock to real time | Still full | Gone |
|---|---|---|---|---|
| TriggerScreenSplatter | 103 | 1.42 | 7.1 s | 21.3 s (0.05 left at 19.9 s) |
| TriggerScreenSplatter | 60 | 1.01 | 8.0 s | 20.2 s |
| radscorpion, 60 lost | 60 | 1.01 | 8.1 s | 20.3 s |
| TriggerScreenSplatter | 30 | 0.99 | 8.0 s | 19.9 s |

(Pictures a second apart.) At about 100 frames a second the original's game clock runs fast, so
the blood is gone after about 15 s of real time there; at 60 and 30 it is 20 s.

**Check on other pictures** (`darkening.py`). The same model, put on a 16:9 screen, against §5's
table, which was made at 1920×1080 in another place and was not used for it:

| Call | Seen | Model, side from the height | Side from the width |
|---|---|---|---|
| 10 20 1 1 | 0.02 | 0.02 | 0.04 |
| 100 1 1 1 | 0.13 | 0.22 | 0.36 |
| 10 20 3 1 | 0.23 | 0.19 | 0.29 |
| 10 20 1 2 | 0.07 | 0.05 | 0.08 |
| 10 20 2 2 | 0.19 | 0.17 | 0.25 |
| 50 25 2 2 | 0.61 | 0.60 | 0.78 |
| 100 20 2 2 | 0.87 | 0.83 | 0.94 |

| 100 20 2 2 after | Seen | Model, steady for 8 s | Model, fading from the start |
|---|---|---|---|
| 5.5 s | 0.82 | 0.82 | 0.74 |
| 10.5 s | 0.72 | 0.78 | 0.61 |
| 15.5 s | 0.49 | 0.52 | 0.35 |
| 21 s | 0.06 | 0.00 | 0.00 |

A side taken from the width instead (1.5 × the setting, the same thing at 4:3) darkens too much
in most rows, and a fade from the start is too light at 5.5 to 15.5 s. 100 splats at the factors 1
darken more in the model than in the original's picture (0.22 against 0.13): that call lasted 1 s
only, so its splats were probably fading when the picture was taken [hypothesis].

**NVForever beside it** (2026-12-31, build 9033b2220, 1000×750, no mods, the same place, hour and
view, jobs `view` and `flare`; `counts/nvforever.txt`) [observed]:

| | The original | NVForever |
|---|---|---|
| radscorpion, 60 lost | 7 or 8 splats | 8 and 7 |
| gecko, 30 lost | 4 or 5 | 5 |
| still full, gone (game's clock) | 8 s, 20 s | 8 s, 20 s |
| lone splats that fit the model | sides 0.250 to 0.369 of the height, half a turn | 0.242 to 0.324, half a turn (4) |
| `10 20 2 2` darkens by | 0.21, 0.32 | 0.22 |
| `100 20 2 2` darkens by | 0.85, 0.89 | 0.91, 0.93 |
| the same after 10 s | 0.67, 0.71 (14 s of the game's clock) | 0.90, 0.88 (10 s) |

The splats fall at random places, so the last three rows differ from call to call. The sky is not the
same: NVForever's sun glow at the top right is wider and more orange. In NVForever the earlier `flare`
cases run into each other (the job waits for the splats to fade at ten times the
game's speed, and NVForever's session clock runs at that speed too), so only the last three are used.

**Seen in one setting only**: every picture of this section is at 4:3 against a bright daytime sky.
That darkness, red and fade are the same at night, indoors or over bright scenery is
[hypothesis]; only the darkness at 16:9 has the older night pictures of §5 as a check (above).

**Not measured**: hits that follow each other quickly (a flamer, automatic
fire), other resolutions of this build of the scripts (the 16:9 size rests on the
table above), night or indoor backgrounds, brighter scenery, what
the flare settings do, co-op (each player's own game draws its own screen).
