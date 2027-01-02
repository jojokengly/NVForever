# GetLevelUpMenuUnspentPoints

[observed: 2026-12-29, Fallout: New Vegas 1.4.0.525, xNVSE 6.4.9,
JIP LN NVSE 57.30, JohnnyGuitarNVSE 5.28, ShowOffNVSE Plugin 1.84, ten official masters in catalog order]
Isolated game-loop callback with a compiled function. The capture used a file
sink for the catalog's console line. Unprefixed calls inherit callback context.
Read selectors zero and one while closed, record open success and menu mode, then read selectors zero through two immediately.

```text
PROBE|level|0,0,1,1027,0,0,0|
```

[observed] Opening the menu succeeded (1, menu mode 1027) without a
positive read from selectors zero through two.
[hypothesis] These observations do not establish the selector contract.
[design] Keep the function a stub and do not substitute the requested
budget or SkillSheet.remaining() until a positive original-game
observation during allocation establishes which page and selector to
expose.
