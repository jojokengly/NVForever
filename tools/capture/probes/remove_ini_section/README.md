# Isolated `RemoveINISection` Probe

Original Fallout: New Vegas 1.4.0.525 (`040020D0`), xNVSE 6.4.9, JIP LN NVSE 57.30 (`5730`), 10 official base masters only, isolated disposable staging copy in `GSDocMitchellHouse` (`0x00103DF9`). Kept outside `tools/capture/nvse/catalogs/` because `harness.py` forbids file-writing commands in read-only catalogs.

## Procedure

In an isolated disposable staging copy:
1. Create `Data/Config/nvf_remsec_probe.ini` with `[KeepSec]` (`keepKey=1`) and `[TargetSec]` (`foo=bar`, `baz=2`), and ensure `Data/Config/nvf_remsec_absent_file.ini` does not exist.
2. Stage `remove_ini_section_probe.gek` under `Data/NVSE/user_defined_functions/` and invoke it once via a temporary `Data/NVSE/Plugins/Scripts/` game-ready runner using `SetGameMainLoopCallback`.
3. Launch with `coc GSDocMitchellHouse` and console output capture, then delete all staged scripts and disposable INI files afterward. Do not save.

Recorded live observations are documented in `docs/spec-notes/ext-lutana.md`.
