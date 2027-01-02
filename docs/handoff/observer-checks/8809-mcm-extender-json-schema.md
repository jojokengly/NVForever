# What are MCM Extender's Data/MCM JSON discovery path and schema keys?

Priority: P3
Needs: a staging install or mod archive of MCM Extender plus one JSON-configured mod
(e.g. a mod shipping a menu under `Data\MCM\`); read-only inspection of its text files
and public documentation (no extender DLL source)
Spec: #8809, [mcm.md](../../spec-notes/mcm.md) (§7.2)

`docs/spec-notes/mcm.md` §2.5 records `$token` translation files under
`MCM\Translations\<mod>.ini` as `[observed]`. NVForever's opt-in Native MCM Extender host
(`fnv_game::mcm_json`) currently treats the JSON discovery path and schema contract as
`[hypothesis]`:

- Discovery path: `Data/MCM/*.json` paired by filename stem with
  `Data/MCM/Translations/<mod>.ini`.
- Top-level keys: `modName`, `displayName`, `description`, `saveFile`, `requirements`,
  `submenus`.
- `requirements[]` entries: `type` (`dll`, `file`, `plugin`, `nvse`), `file`/`name`,
  `version`.
- `submenus.<id>` keys: `listTitle`, `pageTitle`, `columns`, `enable`, `active` (truthy
  initial/default-selection flag, `[hypothesis]`), `options`.
- `options.<id>` keys: `title`, `mouse`, `type` (including `6` Action / custom toggle,
  `7` Text, `8` MultiScale, `9` Color inferred by analogy with MCM 1.5 §2.3–§2.4),
  `enable` (including `2` visible-disabled), `indent`, `suffix`, `scale` (`valueMin`,
  `valueMax`, `valueIncrement`, `valueDecimal`), `scales` / `scale1`–`scale3`
  (conjectured multi-channel scale descriptors), `strings`, `string` (static display
  value string, e.g. for info-only `type == 7` rows, `[hypothesis]`), `image` (string
  filename shorthand or object `{ filename | path, width, height, offsetX, offsetY }`,
  `[hypothesis]`), `vars` (`form`, `auxVar`,
  `key`, `configINI`, `iniPath`, `global`, `uiTrait`, `numVar`, `default`), `call`
  (`type`: `udf`/`file`, `value`).
- Relative-path rules: whether `saveFile`, `iniPath`, and `requirements[].file` allow
  subfolders under their base directory and reject `..`, absolute paths, or drive
  prefixes, and whether `saveFile` accepts the sibling plugin INI path rule
  `../NVSE/Plugins/<name>.ini` (`[hypothesis]` for the external mod convention).
  NVForever enforces fail-closed confinement under `mod_files::on_disk`, permitting
  `../NVSE/Plugins/<name>.ini` only as a single `.ini` filename segment with a
  non-empty stem and symlink refusal + `guard_write` on writes (`[design]`).

In a public MCM Extender readme/wiki/release archive and a real JSON-configured mod
(without reading any DLL source), inspect the directory layout and JSON keys used across
one or more menus.

Report: the exact MCM Extender version, the JSON directory pattern, any key names or
types that differ from or extend the list above, whether `requirements[].file` /
`saveFile` / `iniPath` permit subfolders or parent traversal in practice, and whether a
public schema document exists to cite.
