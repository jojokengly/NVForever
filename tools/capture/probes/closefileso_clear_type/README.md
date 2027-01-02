# Isolated `ClearFileCacheShowOff` / `CloseFileSO` `toClearType` Probe

Original Fallout: New Vegas 1.4.0.525 (`040020D0`), xNVSE 6.4.9, JIP LN NVSE 57.30 (`5730`), JohnnyGuitarNVSE 5.28 (`528`), ShowOffNVSE 1.84 (`184`), 10 official base masters only, isolated disposable staging copy. Kept outside `tools/capture/nvse/catalogs/` because `tools/capture/nvse/harness.py` forbids file-writing/closing commands (`WriteToJSON`, `CloseFileSO`) in read-only catalogs; the harness-compatible `ClearFileCacheShowOff`-only catalog lives in `tools/capture/nvse/catalogs/w4_closefileso_clear_type_20261229.json`.

## Procedure

In an isolated disposable staging copy:
1. Create `Data/Config/nvseprobe_so.ini` (empty) and `Data/nvseprobe_so.json` containing `{"k": 22}`.
2. Run the two probe blocks in `closefileso_clear_type_probe.gek` (`w4_closefileso_t12` and `w4_closefileso_t0`) from the console in the isolated staging copy without saving, then delete the disposable INI/JSON files.

Recorded live observations are documented in `docs/spec-notes/ext-showoff.md`.
