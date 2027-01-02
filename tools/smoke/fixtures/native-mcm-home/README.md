# Opt-in Native MCM smoke fixture (#10522)

An `NVFOREVER_HOME` for the `native-mcm-pages` smoke scenario (`NVF_PLAY_NATIVE_MCM=1`):
one synthetic legacy MCM mod (`NVFNativeMcmMod.esp.toml`) using the synthetic MCM shim
and virtual 19-child `StartMenu/MCM` tree (no external `MCM.xml`), plus one synthetic
MCM Extender JSON mod (`MCM/SmokeNativeJson.json`) backed by an installed fallback INI
(`Config/SmokeNativeJson.ini`). Everything here is written for the test [design]; nothing
is copied from the game or a mod.

| File in `mods/NVFNativeMcm/` | What it is |
|---|---|
| `NVFNativeMcmMod.esp.toml` | Legacy MCM mod registering via `IsModLoaded`/`GetFormFromMod` against the synthetic MCM shim and answering `_Reset`/`_NewValue` |
| `MCM/SmokeNativeJson.json` | Synthetic MCM Extender JSON mod with toggle and scale options |
| `Config/SmokeNativeJson.ini` | Installed fallback INI with an edited key and an untouched sibling key |
