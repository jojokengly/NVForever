# Spec note: a launcher profile

The launcher's own profile, written from the Mods page. This is not a description
of another program's files. Those, and the public sources they were read from,
are already in
[mod-organizer-profile.md](https://github.com/LootJunkieAzza/NVForever/blob/main/docs/spec-notes/mod-organizer-profile.md).
No code was copied. Nothing here was taken from the original game.

## Where it is written

These are the launcher's own choices, written up before the code in
[launcher-mods.md](../design/launcher-mods.md).

- The folder is `<home>/profiles/<name>/`. `<home>` is the launcher home. `<name>`
  is the name the player typed: one folder name, not a path.
- A dropped folder is read only. The save does not write there.
- The game folder and `Documents\My Games\FalloutNV` are not written
  [documented: docs/design/install-layout.md on NVForever main].

## The profile's files

The launcher's own text files, not a format read out of the original game:

- `modlist.txt`: one mod folder per line, in Mod Organizer 2's form so MO2 can
  read it [design]. `+` is on, `-` is off, and a separator is
  `-<name>_separator`. Lines that are empty or start with `#` are skipped, and so
  are MO2's `*` lines (its foreign mods) when an MO2 profile is read. The winning
  folder is the first line. The page stores that folder last, and reverses the
  file when it reads it [documented: docs/spec-notes/mod-organizer-profile.md,
  `modlist.txt`; `fnv_install::mod_order`]. A list written in the earlier form,
  with `=` before a locked row and `% name` for a separator, is still read.
- `locks.txt`: the locked mods, one name a line. MO2's list has no lock mark
  [design]. It is written with the three lists, copied by Duplicate, and kept
  by Save backup and Load backup. After the names come the separators whose
  colour or fold is not the page's own, one line each:
  `sep:<name><TAB><#RRGGBB or -><TAB><0 or 1>`, the colour and then whether the
  group is folded (`-` is the page's gold). A file from before this holds only
  names and reads as it did; a `sep:` line with both fields is never read as a
  lock on a mod.
- `plugins.txt`: plugins that are on, one per line. A leading `*` marks one on
  and is not part of the file name.
- `loadorder.txt`: every plugin on the page, one per line, the first loaded
  first. A leading `*` is ignored if it is present.
- `note.txt`: the note on the profile [design].
- `archives.txt`: archive names stored with the profile, one per line.
  `[design]` On non-`--mo2` starts with `--profile <name>`, the engine reads this
  file in order (skipping blank/`#`/`;` lines, deduplicating case-insensitively)
  with precedence `NVF_ARCHIVE_ORDER` > non-empty `archives.txt` > `NVForever.ini`
  `SArchiveList` > shipped default (maintainer decision on #7235, 2026-12-29).
  *(The current launcher writer still sorts lines; preserving order and passing
  `--profile` from the launcher follow after `#10610`.)*

A save writes all six (code: `App::write_profile_lists`,
`App::write_profile_side`). Saving the same name again replaces these six
files. Any other file in the folder is left in place. **Save backup** writes
only the four lists, into `plugin-backups/lists-<stamp>/`, with
`plugins-<stamp>.txt` beside it (code: `App::save_dated_backup`).

## Optional opt-in overrides (`settings.ini`)

`[design]` On non-`--mo2`, non-benchmark starts with `--profile <name>`, the
engine also reads an optional `<home>/profiles/<name>/settings.ini` (maintainer
decision on #7235, 2026-12-29):

- Opt-in is explicit only under `[General]`: `LocalSaves=true` and
  `LocalSettings=true` (accepting `true`/`1`/`yes`, case-insensitive). Missing
  keys default to `false` (no implicit directory or file fallback).
- When `LocalSaves=true`, both `SaveConfig` and `--load` use channel-scoped
  `<profile>/saves` (Stable), `<profile>/saves/Nightly` (Nightly), or
  `<profile>/saves/Profiler` (Profiler), created lazily on first save with no
  auto-copy from global saves.
- When `LocalSettings=true`, the engine reads game/script INIs from the profile
  folder in lowest-to-highest precedence order: `Fallout.ini`,
  `FalloutPrefs.ini`, `FalloutCustom.ini`, `initweaks.ini` (via
  `nvf_play::script::set_ini_texts`), stripping a leading UTF-8 BOM from each.
  All four files (including `initweaks.ini`) require `LocalSettings=true`.
  `NVForever.ini` stays shared until launcher Settings is profile-aware.
- Missing `<home>/profiles/<name>` is not created by the engine; it logs a
  warning on stderr and runs with NVForever's own saves and settings.
- Top-level `<home>/profiles/<name>` validation stays fail-closed (`#10795`).
  A refused or unreadable `settings.ini`, or a refused `saves` /
  `saves/<Channel>` folder when `LocalSaves=true` (for example a symlink
  escape, dangling symlink, regular file at `saves`, or `guard_write` refusal),
  stops startup with the reason instead of silently falling back to shared
  saves. Individual game INIs that escape `<profile>` or cannot be read still
  warn on stderr and are skipped.
- Deleting a profile in the launcher reports the count of saves under `saves/`,
  `saves/Nightly/`, and `saves/Profiler/`. When that count is above 0, or the
  profile's `saves` folder exists and is not known to be empty (for example it
  holds only a `.fos` save or a `.nvfsave.bak` backup, or it cannot be read),
  it moves the folder directly to `<home>/recycle/profiles` without asking the
  Recycle Bin / Trash (`[observed: Windows 10, trash 5.4.0]`: on a UNC path with no
  bin, `trash::delete` permanently deleted the folder and returned `Ok`).
  Profiles with no such `saves` folder move to the Recycle Bin / Trash, falling
  back to `<home>/recycle/profiles` if the bin refuses.
