#!/usr/bin/env python3
"""Clean-room original-game mod behavior & frame capture helper (`tools/capture/mod_capture.py`).

Generates `fnv.capture.steps/1` + `fnv.capture.auto/1` jobs for running original
`FalloutNV.exe` (1.4.0.525) with `xNVSE` and `nvf_capture.dll`, captures outputs into a
strictly private `--out` directory (never inside a git checkout), enforces §10 isolated
staging-copy + isolated profile rules, restores any temporarily patched config files
byte-for-byte with verification, and compares original-game `PROBE|<id>|<payload>` /
JSONL observations against NVForever candidate runs.

Standard library only (Python 3.11+). Zero game assets or mod files committed here.
"""
from __future__ import annotations

import argparse
import datetime as dt
import json
import math
import os
import re
import shutil
import stat
import subprocess
import sys
import time
import tomllib
from pathlib import Path
from typing import Any

STEPS_FORMAT = "fnv.capture.steps/1"
AUTO_FORMAT = "fnv.capture.auto/1"
DIFF_FORMAT = "fnv.capture.mod_diff/1"
GAME_EXE = "FalloutNV.exe"
STAGING_MARKER = ".nvf_staging_copy"
PROBE_RE = re.compile(r"PROBE\|([^|]+)\|(.*)$")
ANSI_RE = re.compile(r"\x1b\[[0-9;]*m")
JOB_NAME_RE = re.compile(r"^[A-Za-z0-9_.-]+$")


def _parse_console_entry(entry: str) -> tuple[float, str]:
    """Parse `<seconds>:<command>` or bare `<command>` from a modcompat TOML console list."""
    m = re.match(r"^\s*(\d+(?:\.\d+)?)\s*:\s*(.+)$", entry)
    if m:
        return float(m.group(1)), m.group(2).strip()
    return 0.0, entry.strip()


def build_job_from_scenario(
    scenario_toml: Path,
    *,
    scenario_id: str | None = None,
    screenshot_prefix: str | None = None,
    fps: int = 60,
) -> dict[str, Any]:
    """Convert a declarative `tools/smoke/modcompat` TOML scenario into a `fnv.capture.steps/1` job."""
    data = tomllib.loads(scenario_toml.read_text(encoding="utf-8"))
    rows = data.get("scenario")
    if isinstance(rows, dict):
        rows = [rows]
    if not isinstance(rows, list) or not rows:
        raise ValueError(f"{scenario_toml}: no [[scenario]] entries found")

    chosen = rows[0]
    if scenario_id:
        matches = [r for r in rows if r.get("id") == scenario_id]
        if not matches:
            raise ValueError(f"{scenario_toml}: scenario id {scenario_id!r} not found")
        chosen = matches[0]

    sid = str(chosen["id"])
    cell = str(chosen.get("cell", "GSDocMitchellHouse"))
    hour = str(chosen.get("hour", "12"))
    steps: list[dict[str, Any]] = [
        {"frames": 30},
        {"label": "meta", "field": "nvse_ver", "query": "GetNVSEVersion"},
        {"label": "meta", "field": "nvse_rev", "query": "GetNVSERevision"},
        {"label": "meta", "field": "nvse_beta", "query": "GetNVSEBeta"},
        {"script": f"coc {cell}"},
        {"frames": 90},
        {"script": f"set GameHour to {hour}"},
        {"frames": 30},
    ]

    last_t = 0.0
    for idx, raw_cmd in enumerate(chosen.get("console") or []):
        t, cmd = _parse_console_entry(str(raw_cmd))
        delta_frames = max(15, int(round(max(0.0, t - last_t) * fps)))
        last_t = max(last_t, t)
        steps.append({"frames": delta_frames})
        steps.append({"label": f"console_{idx:02d}", "script": cmd})

    if screenshot_prefix:
        steps.append({"frames": 30})
        steps.append({"screenshot": f"{screenshot_prefix}_{sid}_live"})
        steps.append({"frames": 20})

    return {
        "format": STEPS_FORMAT,
        "name": f"modcompat_{sid}",
        "title": f"Original-game clean-room capture recipe for {chosen.get('name', sid)}",
        "start": f"Isolated original FNV 1.4.0.525 + xNVSE in {cell} at hour {hour}",
        "steps": steps,
    }


def validate_job_file(path: Path) -> dict[str, Any]:
    """Validate a `fnv.capture.steps/1` file and enforce `name == stem`."""
    try:
        doc = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as err:
        raise ValueError(f"{path}: failed to read capture job JSON: {err}") from err
    if not isinstance(doc, dict) or doc.get("format") != STEPS_FORMAT:
        raise ValueError(f"{path}: not a {STEPS_FORMAT} job")
    name = doc.get("name")
    if not isinstance(name, str) or not name or not JOB_NAME_RE.match(name):
        raise ValueError(f"{path}: job name {name!r} must match [A-Za-z0-9_.-]+")
    expected = f"{name}.steps.json"
    if path.name != expected:
        raise ValueError(
            f"{path}: job name {name!r} does not match filename {path.name!r} "
            f"(the capture plugin moves finished jobs by name, so the file must be named {expected})"
        )
    steps = doc.get("steps")
    if not isinstance(steps, list) or not steps:
        raise ValueError(f"{path}: capture job must contain a non-empty steps list")
    for step in steps:
        if not isinstance(step, dict):
            raise ValueError(f"{path}: expected a step object")
        if "screenshot" in step and not isinstance(step["screenshot"], str):
            raise ValueError(f"{path}: expected a screenshot label")
    return doc


def build_auto_manifest(
    *,
    load_save: str,
    ttl_seconds: int = 600,
    menu_frames: int = 180,
    start_frames: int = 120,
    quit_frames: int = 30,
) -> dict[str, Any]:
    """Build a `fnv.capture.auto/1` automation manifest for `nvf_capture.dll`."""
    save = load_save.strip()
    if not save:
        raise ValueError("load_save must be non-empty (nvf_capture only starts jobs after a save loads)")
    load_cmd = f'load "{save}"' if any(c.isspace() for c in save) else f"load {save}"
    return {
        "format": AUTO_FORMAT,
        "expires": int(time.time()) + ttl_seconds,
        "menu_frames": menu_frames,
        "menu_console": [load_cmd],
        "start_frames": start_frames,
        "quit_frames": quit_frames,
        "quit_console": ["qqq"],
    }


class SafeConfigBackup:
    """Context manager that backs up config files byte-for-byte, tracks mutations before
    writing, gates restoration on confirmed safe exit, and surfaces any cleanup failure."""

    def __init__(self, target_files: dict[str, Path], backup_dir: Path) -> None:
        self.target_files = target_files
        self.backup_dir = backup_dir
        self.saved: dict[str, bytes | None] = {}
        self.staged: list[Path] = []
        self.moved: list[tuple[Path, Path, bytes]] = []
        self.restore_allowed: bool = True
        self.skip_restore_reason: str | None = None

    def defer_restore(self, reason: str) -> None:
        """Disable automatic destructive restoration until safe game exit is confirmed."""
        self.restore_allowed = False
        self.skip_restore_reason = reason

    def allow_restore(self) -> None:
        """Re-enable restoration after staging game exit has been confirmed."""
        self.restore_allowed = True
        self.skip_restore_reason = None

    def __enter__(self) -> "SafeConfigBackup":
        self.backup_dir.mkdir(parents=True, exist_ok=True)
        for key, path in self.target_files.items():
            if path.is_file():
                raw = path.read_bytes()
                self.saved[key] = raw
                (self.backup_dir / f"{key}_{path.name}").write_bytes(raw)
            else:
                self.saved[key] = None
        return self

    def _prepare_target(self, dst: Path) -> None:
        dst.parent.mkdir(parents=True, exist_ok=True)
        if dst.exists():
            orig_bytes = dst.read_bytes()
            idx = 0
            while True:
                suffix = ".nvfcap_bak" if idx == 0 else f".nvfcap_bak.{idx}"
                bak = dst.with_name(dst.name + suffix)
                if not bak.exists():
                    break
                idx += 1
            dst.rename(bak)
            self.moved.append((bak, dst, orig_bytes))
        # Record staged path BEFORE writing so partial writes are always cleaned up.
        self.staged.append(dst)

    def stage_copy(self, src: Path, dst: Path) -> None:
        self._prepare_target(dst)
        shutil.copy2(src, dst)

    def stage_text(self, dst: Path, text: str) -> None:
        self._prepare_target(dst)
        dst.write_text(text, encoding="utf-8")

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        if not self.restore_allowed:
            reason = self.skip_restore_reason or "staging game exit was not confirmed"
            msg = (
                f"SafeConfigBackup skipped destructive restoration ({reason}); "
                f"recovery backups preserved in {self.backup_dir}"
            )
            if exc is not None:
                raise RuntimeError(msg) from exc
            raise RuntimeError(msg)

        errors: list[str] = []
        for p in reversed(self.staged):
            if p.exists():
                try:
                    p.unlink()
                except OSError as err:
                    errors.append(f"failed to remove staged file {p}: {err}")
        for bak, orig, expected_bytes in reversed(self.moved):
            if not bak.exists():
                errors.append(f"backup disappeared before restoration: {bak} (original {orig} cannot be restored)")
                continue
            if orig.exists():
                errors.append(f"cannot restore backup {bak}: target {orig} still exists")
                continue
            try:
                bak.rename(orig)
                actual = orig.read_bytes()
                if actual != expected_bytes:
                    errors.append(f"restored backup byte mismatch for {orig}")
            except OSError as err:
                errors.append(f"failed to restore backup {bak} -> {orig}: {err}")
        for key, path in self.target_files.items():
            raw = self.saved.get(key)
            if raw is None:
                if path.exists():
                    try:
                        path.unlink()
                    except OSError as err:
                        errors.append(f"failed to remove created config {path}: {err}")
            else:
                try:
                    path.parent.mkdir(parents=True, exist_ok=True)
                    path.write_bytes(raw)
                    actual = path.read_bytes()
                    if actual != raw:
                        errors.append(f"restored config mismatch for {path}")
                except OSError as err:
                    errors.append(f"failed to restore config {path}: {err}")

        if errors:
            msg = "SafeConfigBackup restoration failed: " + "; ".join(errors)
            if exc is not None:
                raise RuntimeError(msg) from exc
            raise RuntimeError(msg)


def _inside_git_repo(path: Path) -> bool:
    cur = path.resolve()
    for anc in (cur, *cur.parents):
        if (anc / ".git").exists():
            return True
    return False


def _require_outside_git_repo(path: Path, label: str) -> str | None:
    if _inside_git_repo(path):
        return f"refusing to write {label} inside a git repository: {path.resolve()}"
    return None


def _paths_overlap(a: Path, b: Path) -> bool:
    ra = a.resolve()
    rb = b.resolve()
    return ra == rb or ra in rb.parents or rb in ra.parents


def _real_user_fnv_dirs() -> list[Path]:
    dirs: list[Path] = []
    local_app = os.environ.get("LOCALAPPDATA")
    if local_app:
        dirs.append(Path(local_app) / "FalloutNV")
    user_prof = os.environ.get("USERPROFILE")
    if user_prof:
        dirs.append(Path(user_prof) / "Documents" / "My Games" / "FalloutNV")
    home = Path.home()
    dirs.append(home / "Documents" / "My Games" / "FalloutNV")
    return dirs


def _check_target(root: Path, target: Path) -> None:
    """Check for links and hardlinks before creating directories."""
    # The caller supplies a resolved root. A hardlink inside it could still
    # share a writable file with another copy.
    current = root
    for part in target.relative_to(root).parts:
        if part == "..":
            raise ValueError(f"path leaves {root}: {target}")
        current /= part
        try:
            info = current.lstat()
        except FileNotFoundError:
            return  # the remaining descendants do not exist yet
        resolved = Path(os.path.normcase(current.resolve(strict=True)))
        if not resolved.is_relative_to(Path(os.path.normcase(root))):
            raise ValueError(f"{current} resolves outside {root}")
        if (stat.S_ISLNK(info.st_mode)
                or getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
                or (stat.S_ISREG(info.st_mode) and info.st_nlink > 1)):
            raise ValueError(f"refusing linked capture target: {current}")


def _check_profile(profile: Path, local: Path, docs: Path) -> None:
    for name in ("plugins.txt", "loadorder.txt"):
        _check_target(profile, local / name)
    for name in ("Fallout.ini", "FalloutPrefs.ini", "FalloutCustom.ini", "Saves"):
        _check_target(profile, docs / name)


def _validate_isolated_staging(staging_game_dir: Path, profile_dir: Path) -> str | None:
    if not staging_game_dir.is_dir():
        return f"staging game directory does not exist: {staging_game_dir}"
    if not (staging_game_dir / STAGING_MARKER).is_file():
        return (
            f"refusing to mutate unverified game directory {staging_game_dir}: "
            f"per tools/capture/README.md §10, create an isolated staging copy with a {STAGING_MARKER} marker file"
        )
    if _inside_git_repo(staging_game_dir):
        return f"refusing to mutate staging game directory inside a git repository: {staging_game_dir}"
    if _inside_git_repo(profile_dir):
        return f"refusing to mutate profile directory inside a git repository: {profile_dir}"
    for forbidden in _real_user_fnv_dirs():
        if _paths_overlap(profile_dir, forbidden):
            return (
                f"refusing to mutate real FalloutNV user directory ({forbidden}): "
                "pass an isolated --profile-dir outside Documents/My Games/FalloutNV and LOCALAPPDATA/FalloutNV"
            )
    if _paths_overlap(profile_dir, staging_game_dir):
        return f"isolated --profile-dir ({profile_dir}) must not overlap --staging-game-dir ({staging_game_dir})"
    return None


def build_isolated_child_env(profile_dir: Path, base_env: dict[str, str] | None = None) -> tuple[dict[str, str], Path, Path]:
    """Build an isolated child environment redirecting user/AppData profile paths."""
    # Returns (child_env, local_fnv_dir, docs_fnv_dir).
    prof = profile_dir.resolve()
    local_root = prof / "AppData" / "Local"
    roaming_root = prof / "AppData" / "Roaming"
    local_fnv = local_root / "FalloutNV"
    docs_fnv = prof / "Documents" / "My Games" / "FalloutNV"
    env = dict(os.environ if base_env is None else base_env)
    env["LOCALAPPDATA"] = str(local_root)
    env["APPDATA"] = str(roaming_root)
    env["USERPROFILE"] = str(prof)
    env["HOME"] = str(prof)
    env["XDG_CONFIG_HOME"] = str(prof / ".config")
    env["XDG_DATA_HOME"] = str(prof / ".local" / "share")
    return env, local_fnv, docs_fnv


_KNOWN_FOLDER_PROBE_SCRIPT = (
    "import ctypes, json, uuid\n"
    "from ctypes import wintypes\n"
    "class GUID(ctypes.Structure):\n"
    "    _fields_ = [('Data1', wintypes.DWORD), ('Data2', wintypes.WORD), "
    "('Data3', wintypes.WORD), ('Data4', ctypes.c_ubyte * 8)]\n"
    "shell32 = ctypes.windll.shell32\n"
    "shell32.SHGetKnownFolderPath.argtypes = ["
    "ctypes.POINTER(GUID), wintypes.DWORD, wintypes.HANDLE, ctypes.POINTER(ctypes.c_void_p)]\n"
    "shell32.SHGetKnownFolderPath.restype = ctypes.c_long\n"
    "ole32 = ctypes.windll.ole32\n"
    "ole32.CoTaskMemFree.argtypes = [ctypes.c_void_p]\n"
    "KF_FLAG_DONT_VERIFY = 0x00004000\n"
    "out = {}\n"
    "for name, gid in [\n"
    "    ('Documents', '{FDD39AD0-238F-46AF-ADB4-6C85480369C7}'),\n"
    "    ('LocalAppData', '{F1B32785-6FBA-4FCF-9D55-7B8E7F157091}'),\n"
    "]:\n"
    "    g = GUID.from_buffer_copy(uuid.UUID(gid).bytes_le)\n"
    "    ptr = ctypes.c_void_p()\n"
    "    hr = shell32.SHGetKnownFolderPath(ctypes.byref(g), KF_FLAG_DONT_VERIFY, None, ctypes.byref(ptr))\n"
    "    if hr != 0 or not ptr.value:\n"
    "        raise SystemExit(f'SHGetKnownFolderPath({name}) failed: hr=0x{hr & 0xFFFFFFFF:08X}')\n"
    "    try:\n"
    "        out[name] = ctypes.wstring_at(ptr.value)\n"
    "    finally:\n"
    "        ole32.CoTaskMemFree(ptr)\n"
    "print(json.dumps(out))\n"
)


def _probe_windows_known_folders(child_env: dict[str, str]) -> dict[str, str]:
    """Query Windows SHGetKnownFolderPath in a child process using `child_env`."""
    try:
        proc = subprocess.run(
            [sys.executable, "-c", _KNOWN_FOLDER_PROBE_SCRIPT],
            env=child_env,
            capture_output=True,
            text=True,
            timeout=15,
            check=False,
        )
    except (OSError, subprocess.SubprocessError) as err:
        raise RuntimeError(f"Windows Known Folder preflight probe failed to run: {err}") from err
    if proc.returncode != 0:
        detail = (proc.stderr or proc.stdout).strip() or f"exit {proc.returncode}"
        raise RuntimeError(f"Windows Known Folder preflight probe failed: {detail}")
    try:
        data = json.loads(proc.stdout)
    except json.JSONDecodeError as err:
        raise RuntimeError(f"Windows Known Folder preflight probe returned invalid JSON: {err}") from err
    if not isinstance(data, dict):
        raise RuntimeError("Windows Known Folder preflight probe returned non-object JSON")
    out: dict[str, str] = {}
    for name in ("Documents", "LocalAppData"):
        val = data.get(name)
        if not isinstance(val, str) or not val.strip():
            raise RuntimeError(f"Windows Known Folder preflight probe omitted {name}")
        out[name] = val
    return out


def _is_windows() -> bool:
    return os.name == "nt"


def verify_isolated_known_folders(profile_dir: Path, child_env: dict[str, str]) -> dict[str, Path]:
    """Verify Windows Known Folders stay strictly inside `profile_dir` (fail closed)."""
    if not _is_windows():
        return {}
    raw = _probe_windows_known_folders(child_env)
    prof = profile_dir.resolve()
    resolved: dict[str, Path] = {}
    for name in ("Documents", "LocalAppData"):
        folder = Path(raw[name])
        target = folder.resolve()
        if not target.is_relative_to(prof):
            raise RuntimeError(
                f"refusing to launch: Windows Known Folder {name} resolved outside --profile-dir "
                f"({target} is not inside {prof}); this host redirects {name} (e.g., OneDrive or "
                "custom Shell Folder redirection) so USERPROFILE/LOCALAPPDATA alone cannot isolate FalloutNV"
            )
        if folder.is_relative_to(prof):
            _check_target(prof, folder)
        resolved[name] = target
    return resolved


def _allocate_run_dir(out_dir: Path) -> Path:
    out_dir.mkdir(parents=True, exist_ok=True)
    stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    pid = os.getpid()
    for seq in range(1000):
        suffix = f"run-{stamp}-{pid}" if seq == 0 else f"run-{stamp}-{pid}-{seq}"
        cand = out_dir / suffix
        try:
            cand.mkdir(parents=False, exist_ok=False)
            return cand
        except FileExistsError:
            continue
    raise RuntimeError(f"could not allocate unique capture run directory under {out_dir}")


class ProcessObservationError(RuntimeError):
    """Raised when staging game process status cannot be reliably observed or controlled."""


class StagingProcessHandle:
    """Verified OS handle to a specific staging `FalloutNV.exe` instance (no PID-reuse race)."""

    def __init__(self, pid: int, handle: int, kernel32: Any) -> None:
        self.pid = pid
        self._handle = handle
        self._k32 = kernel32
        self._closed = False

    def is_alive(self) -> bool:
        if self._closed:
            return False
        res = int(self._k32.WaitForSingleObject(self._handle, 0))
        if res == 0:  # WAIT_OBJECT_0
            return False
        if res == 0x00000102:  # WAIT_TIMEOUT
            return True
        raise ProcessObservationError(f"WaitForSingleObject failed for PID {self.pid}: 0x{res & 0xFFFFFFFF:08X}")

    def wait(self, timeout_s: float) -> bool:
        """Wait up to `timeout_s` for exit; return True only on confirmed exit."""
        if self._closed:
            return True
        ms = max(0, int(round(timeout_s * 1000.0)))
        res = int(self._k32.WaitForSingleObject(self._handle, ms))
        if res == 0:  # WAIT_OBJECT_0
            return True
        if res == 0x00000102:  # WAIT_TIMEOUT
            return False
        raise ProcessObservationError(f"WaitForSingleObject failed for PID {self.pid}: 0x{res & 0xFFFFFFFF:08X}")

    def terminate(self) -> None:
        """Terminate this verified handle via Win32 TerminateProcess (no PID-reuse race)."""
        if self._closed:
            return
        ok = self._k32.TerminateProcess(self._handle, 1)
        if not ok and self.is_alive():
            import ctypes

            err = ctypes.get_last_error()
            raise ProcessObservationError(f"TerminateProcess failed for PID {self.pid}: winerr={err}")

    def close(self) -> None:
        if not self._closed:
            self._closed = True
            self._k32.CloseHandle(self._handle)


def _open_staging_game_handles(
    game_dir: Path,
    known_pids: set[int] | None = None,
) -> list[StagingProcessHandle]:
    """Open verified handles for running `FalloutNV.exe` instances from `game_dir`."""
    if not _is_windows():
        return []
    import ctypes
    from ctypes import wintypes

    if not hasattr(ctypes, "WinDLL"):
        raise ProcessObservationError("ctypes.WinDLL is unavailable on Windows")

    th32cs_snapprocess = 0x00000002
    process_terminate = 0x0001
    process_query_limited = 0x1000
    synchronize = 0x00100000
    desired_access = process_query_limited | synchronize | process_terminate
    error_no_more_files = 18
    error_invalid_parameter = 87
    invalid_handle = ctypes.c_void_p(-1).value

    class _ProcessEntry32W(ctypes.Structure):
        _fields_ = [
            ("dwSize", wintypes.DWORD),
            ("cntUsage", wintypes.DWORD),
            ("th32ProcessID", wintypes.DWORD),
            ("th32DefaultHeapID", ctypes.c_void_p),
            ("th32ModuleID", wintypes.DWORD),
            ("cntThreads", wintypes.DWORD),
            ("th32ParentProcessID", wintypes.DWORD),
            ("pcPriClassBase", wintypes.LONG),
            ("dwFlags", wintypes.DWORD),
            ("szExeFile", wintypes.WCHAR * 260),
        ]

    k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    k32.CreateToolhelp32Snapshot.argtypes = [wintypes.DWORD, wintypes.DWORD]
    k32.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
    k32.Process32FirstW.argtypes = [wintypes.HANDLE, ctypes.POINTER(_ProcessEntry32W)]
    k32.Process32FirstW.restype = wintypes.BOOL
    k32.Process32NextW.argtypes = [wintypes.HANDLE, ctypes.POINTER(_ProcessEntry32W)]
    k32.Process32NextW.restype = wintypes.BOOL
    k32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    k32.OpenProcess.restype = wintypes.HANDLE
    k32.QueryFullProcessImageNameW.argtypes = [
        wintypes.HANDLE,
        wintypes.DWORD,
        wintypes.LPWSTR,
        ctypes.POINTER(wintypes.DWORD),
    ]
    k32.QueryFullProcessImageNameW.restype = wintypes.BOOL
    k32.WaitForSingleObject.argtypes = [wintypes.HANDLE, wintypes.DWORD]
    k32.WaitForSingleObject.restype = wintypes.DWORD
    k32.TerminateProcess.argtypes = [wintypes.HANDLE, wintypes.UINT]
    k32.TerminateProcess.restype = wintypes.BOOL
    k32.CloseHandle.argtypes = [wintypes.HANDLE]
    k32.CloseHandle.restype = wintypes.BOOL

    target_exe = (game_dir / GAME_EXE).resolve()
    want_path = os.path.normcase(str(target_exe))
    want_name = GAME_EXE.lower()
    skip = known_pids or set()
    snap = k32.CreateToolhelp32Snapshot(th32cs_snapprocess, 0)
    if not snap or snap == invalid_handle:
        err = ctypes.get_last_error()
        raise ProcessObservationError(f"CreateToolhelp32Snapshot failed: winerr={err}")

    opened: list[StagingProcessHandle] = []
    try:
        pe = _ProcessEntry32W()
        pe.dwSize = ctypes.sizeof(_ProcessEntry32W)
        ok = k32.Process32FirstW(snap, ctypes.byref(pe))
        if not ok:
            err = ctypes.get_last_error()
            raise ProcessObservationError(f"Process32FirstW failed: winerr={err}")
        while ok:
            pid = int(pe.th32ProcessID)
            if pe.szExeFile.lower() == want_name and pid not in skip:
                handle = k32.OpenProcess(desired_access, False, pid)
                if not handle:
                    err = ctypes.get_last_error()
                    if err != error_invalid_parameter:
                        raise ProcessObservationError(f"OpenProcess failed for {GAME_EXE} PID {pid}: winerr={err}")
                else:
                    kept = False
                    try:
                        buf = ctypes.create_unicode_buffer(1024)
                        size = wintypes.DWORD(len(buf))
                        if not k32.QueryFullProcessImageNameW(handle, 0, buf, ctypes.byref(size)):
                            err = ctypes.get_last_error()
                            exited = int(k32.WaitForSingleObject(handle, 0)) == 0
                            if not exited:
                                raise ProcessObservationError(
                                    f"QueryFullProcessImageNameW failed for {GAME_EXE} PID {pid}: winerr={err}"
                                )
                        elif os.path.normcase(str(Path(buf.value).resolve())) == want_path:
                            opened.append(StagingProcessHandle(pid, int(handle), k32))
                            kept = True
                    finally:
                        if not kept:
                            k32.CloseHandle(handle)
            ok = k32.Process32NextW(snap, ctypes.byref(pe))
            if not ok:
                err = ctypes.get_last_error()
                if err != error_no_more_files:
                    raise ProcessObservationError(f"Process32NextW failed: winerr={err}")
    except BaseException:
        for h in opened:
            h.close()
        raise
    finally:
        k32.CloseHandle(snap)
    return opened


def _close_handles(handles: Any) -> None:
    for h in handles:
        try:
            h.close()
        except Exception:
            pass


def wait_for_staging_game(
    proc: subprocess.Popen[Any],
    game_dir: Path,
    *,
    direct_game: bool,
    timeout: int,
    startup_grace: float = 30.0,
    kill_wait_s: float = 5.0,
    poll_interval: float = 0.5,
    clock: Any = None,
    sleep: Any = None,
) -> tuple[int, str | None, bool]:
    """Wait until staging `FalloutNV.exe` exit is confirmed. Returns `(rc, err, confirmed_exit)`."""
    clock_fn = time.monotonic if clock is None else clock
    sleep_fn = time.sleep if sleep is None else sleep
    start = clock_fn()
    loader_done_at: float | None = None
    seen_game = direct_game
    tracked: dict[int, Any] = {}
    exited_handles: dict[int, Any] = {}

    try:
        while True:
            now = clock_fn()
            elapsed = now - start
            loader_rc = proc.poll()

            # Check already-tracked verified handles first; keep exited handles open
            # until wait_for_staging_game returns so Windows cannot reuse those PIDs
            # and later scans skip them instead of re-opening a dying process.
            for pid in list(tracked.keys()):
                if not tracked[pid].is_alive():
                    exited_handles[pid] = tracked.pop(pid)

            # Discover any newly spawned staging FalloutNV.exe instances.
            known_pids = set(tracked.keys()) | set(exited_handles.keys())
            for handle in _open_staging_game_handles(game_dir, known_pids=known_pids):
                tracked[handle.pid] = handle
                seen_game = True

            if direct_game:
                if loader_rc is not None and not tracked:
                    return int(loader_rc), None, True
            else:
                if loader_rc is not None and loader_done_at is None:
                    loader_done_at = now
                if seen_game and not tracked:
                    if loader_rc is None:
                        try:
                            loader_rc = proc.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            proc.terminate()
                            try:
                                loader_rc = proc.wait(timeout=5)
                            except subprocess.TimeoutExpired:
                                proc.kill()
                                try:
                                    loader_rc = proc.wait(timeout=5)
                                except subprocess.TimeoutExpired:
                                    return 1, "loader did not exit after staging game closed", False
                    # Rescan after loader exit in case the loader spawned a replacement game instance.
                    known_pids = set(tracked.keys()) | set(exited_handles.keys())
                    replacements = _open_staging_game_handles(game_dir, known_pids=known_pids)
                    if replacements:
                        for handle in replacements:
                            tracked[handle.pid] = handle
                        continue
                    return (int(loader_rc) if loader_rc else 0), None, True
                if not seen_game and loader_done_at is not None and (now - loader_done_at) >= startup_grace:
                    if loader_rc not in (None, 0):
                        return (
                            int(loader_rc),
                            f"loader exited with code {loader_rc} and staging {GAME_EXE} did not start within {startup_grace:.0f}s",
                            True,
                        )
                    return (
                        1,
                        f"staging {GAME_EXE} did not start within {startup_grace:.0f}s after loader exited",
                        True,
                    )

            if elapsed >= timeout:
                reported_rc = int(loader_rc) if loader_rc not in (None, 0) else 1
                startup_incomplete = (
                    not direct_game
                    and not seen_game
                    and (loader_done_at is None or (now - loader_done_at) < startup_grace)
                )
                term_errors: list[str] = []
                for handle in list(tracked.values()):
                    try:
                        handle.terminate()
                    except ProcessObservationError as err:
                        term_errors.append(str(err))
                if proc.poll() is None:
                    proc.terminate()
                    try:
                        proc.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        proc.kill()
                        try:
                            proc.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            term_errors.append("loader process did not exit after kill")
                else:
                    final_loader_rc = proc.poll()
                    if final_loader_rc not in (None, 0):
                        reported_rc = int(final_loader_rc)

                still_alive = False
                for pid in list(tracked.keys()):
                    try:
                        if tracked[pid].wait(kill_wait_s):
                            exited_handles[pid] = tracked.pop(pid)
                        else:
                            still_alive = True
                    except ProcessObservationError as err:
                        term_errors.append(str(err))
                        still_alive = True

                if not still_alive and not term_errors and proc.poll() is None:
                    still_alive = True

                if not still_alive and not term_errors:
                    try:
                        known_pids = set(tracked.keys()) | set(exited_handles.keys())
                        stragglers = _open_staging_game_handles(game_dir, known_pids=known_pids)
                        if stragglers:
                            still_alive = True
                            _close_handles(stragglers)
                    except ProcessObservationError as err:
                        term_errors.append(str(err))
                        still_alive = True

                if still_alive or term_errors or startup_incomplete:
                    if term_errors:
                        detail = "; ".join(term_errors)
                    elif still_alive:
                        detail = f"staging {GAME_EXE} remained alive after terminate"
                    else:
                        detail = f"startup observation window ({startup_grace:.0f}s) did not complete before timeout"
                    return (
                        reported_rc,
                        f"timed out after {timeout}s and could not confirm {GAME_EXE} exited ({detail}); "
                        "skipping config restore to avoid mutating files under a live process",
                        False,
                    )
                return reported_rc, f"timed out after {timeout}s; confirmed staging {GAME_EXE} terminated and restored configs", True

            sleep_fn(poll_interval)
    except ProcessObservationError as err:
        return 1, f"staging {GAME_EXE} observation failed ({err}); skipping config restore", False
    finally:
        _close_handles(tracked.values())
        tracked.clear()
        _close_handles(exited_handles.values())
        exited_handles.clear()


def _job_records(path: Path) -> list[dict[str, Any]]:
    """Apply capture_run.job_status after exit, when no partial lines are expected."""
    records = []
    with path.open(encoding="utf-8") as stream:
        for number, line in enumerate(stream, 1):
            if not line.strip():
                continue
            try:
                record = json.loads(line)
            except json.JSONDecodeError as err:
                raise ValueError(f"{path}:{number}: malformed JSON: {err}") from err
            if not isinstance(record, dict) or not isinstance(record.get("kind"), str):
                raise ValueError(f"{path}:{number}: invalid job record")
            if records and records[-1]["kind"] == "end":
                raise ValueError(f"{path}:{number}: data after job end")
            if record["kind"] in ("error", "aborted") or "error" in record:
                raise ValueError(f"{path}:{number}: {record['kind']} at step {record.get('step')}")
            records.append(record)
    if not records or records[-1]["kind"] != "end":
        raise ValueError(f"{path}: unfinished job (missing end record)")
    return records


def _verify_capture(root: Path, path: Path, job: dict[str, Any]) -> None:
    _check_target(root, path)
    expected = [step["screenshot"] for step in job["steps"] if "screenshot" in step]
    labels = []
    files = set()
    for record in _job_records(path):
        if record["kind"] != "screenshot":
            continue
        if not record.get("foreground"):
            raise ValueError(f"{path}: possibly covered window (foreground false or missing)")
        file = record.get("file")
        if not isinstance(file, str):
            raise ValueError(f"{path}: missing screenshot filename")
        relative = Path(file.replace("\\", "/"))
        if relative.parent != Path("shots") or relative.suffix.lower() != ".png":
            raise ValueError(f"{path}: invalid screenshot path {file!r}")
        picture = root / relative
        _check_target(root, picture)
        if picture in files or not picture.is_file() or not picture.stat().st_size:
            raise ValueError(f"{path}: missing, empty or duplicate screenshot {file!r}")
        # Observe sessions can take additional pictures at numbered samples.
        if "n" not in record:
            labels.append(record.get("label"))
        files.add(picture)
    if labels != expected:
        raise ValueError(f"{path}: screenshot labels {labels} do not match {expected}")


def parse_probe_records(path: Path) -> dict[str, list[Any]]:
    """Compare plugin results or plain PROBE lines, preserving repeated keys."""
    out: dict[str, list[Any]] = {}
    if path.suffix.lower() == ".jsonl":
        for obj in _job_records(path):
            if obj["kind"] != "result":
                continue
            key = ".".join(str(x) for x in (obj.get("label"), obj.get("field")) if x)
            if "value" not in obj:
                raise ValueError(f"{path}: result without value for {key}")
            if key:
                out.setdefault(key, []).append(obj["value"])
        return out

    text = ANSI_RE.sub("", path.read_text(encoding="utf-8", errors="replace"))
    for line in text.splitlines():
        m = PROBE_RE.search(line)
        if m:
            out.setdefault(m.group(1).strip(), []).append(m.group(2).strip())
    return out


def _values_match(orig: Any, cand: Any, tol: float) -> bool:
    if orig == cand:
        return True
    try:
        a = float(orig)
        b = float(cand)
        if math.isfinite(a) and math.isfinite(b):
            return abs(a - b) <= tol
    except (TypeError, ValueError):
        pass
    # Compare comma-separated numeric tuples (common in PROBE|id|v1,v2,v3 payloads)
    if isinstance(orig, str) and isinstance(cand, str) and "," in orig and "," in cand:
        pa = [x.strip() for x in orig.split(",")]
        pb = [x.strip() for x in cand.split(",")]
        if len(pa) == len(pb):
            return all(_values_match(x, y, tol) for x, y in zip(pa, pb))
    return str(orig).strip() == str(cand).strip()


def compare_probe_outputs(
    orig_path: Path,
    cand_path: Path,
    *,
    tolerance: float = 0.01,
) -> dict[str, Any]:
    """Compare original-game captured records against NVForever output, preserving repeated keys."""
    orig = parse_probe_records(orig_path)
    cand = parse_probe_records(cand_path)
    rows: list[dict[str, Any]] = []
    matched = diverged = missing = 0

    for key in sorted(orig.keys()):
        orig_vals = orig[key]
        if key not in cand:
            missing += 1
            rows.append({"id": key, "status": "MISSING", "orig": orig_vals, "candidate": []})
            continue
        cand_vals = cand[key]
        if len(orig_vals) == len(cand_vals) and all(_values_match(o, c, tolerance) for o, c in zip(orig_vals, cand_vals)):
            matched += 1
            rows.append({"id": key, "status": "MATCH", "orig": orig_vals, "candidate": cand_vals})
        else:
            diverged += 1
            rows.append({"id": key, "status": "DIVERGENCE", "orig": orig_vals, "candidate": cand_vals})

    return {
        "format": DIFF_FORMAT,
        "tolerance": tolerance,
        "summary": {
            "total": len(orig),
            "observations": sum(len(v) for v in orig.values()),
            "match": matched,
            "divergence": diverged,
            "missing": missing,
        },
        "rows": rows,
    }


def _patch_prefs_windowed(raw: bytes, width: int, height: int) -> bytes:
    txt = raw.decode("latin-1")
    txt = re.sub(r"(?m)^bFull Screen=.*$", "bFull Screen=0", txt)
    txt = re.sub(r"(?m)^iSize W=.*$", f"iSize W={width}", txt)
    txt = re.sub(r"(?m)^iSize H=.*$", f"iSize H={height}", txt)
    return txt.encode("latin-1")


def cmd_run(args: argparse.Namespace) -> int:
    out_dir: Path = args.out.resolve()
    err = _require_outside_git_repo(out_dir, "private capture outputs")
    if err:
        print(f"ERROR: {err}", file=sys.stderr)
        return 2

    try:
        game_dir = args.staging_game_dir.resolve(strict=True)
    except (OSError, RuntimeError) as err:
        print(f"ERROR: cannot resolve staging directory: {err}", file=sys.stderr)
        return 2
    if args.profile_dir is None:
        print("ERROR: --profile-dir is required so the launched process uses an isolated profile", file=sys.stderr)
        return 2
    profile_dir: Path = args.profile_dir.resolve()

    iso_err = _validate_isolated_staging(game_dir, profile_dir)
    if iso_err:
        print(f"ERROR: {iso_err}", file=sys.stderr)
        return 2

    fnv_exe = game_dir / ("nvse_loader.exe" if args.use_nvse_loader else GAME_EXE)
    if not fnv_exe.is_file():
        print(f"ERROR: game executable not found: {fnv_exe}", file=sys.stderr)
        return 1
    if not args.capture_dll.is_file():
        print(f"ERROR: capture DLL not found: {args.capture_dll}", file=sys.stderr)
        return 1
    if not args.job.is_file():
        print(f"ERROR: capture job JSON not found: {args.job}", file=sys.stderr)
        return 1
    try:
        job = validate_job_file(args.job)
    except ValueError as err:
        print(f"ERROR: {err}", file=sys.stderr)
        return 2
    if not args.load_save or not args.load_save.strip():
        print("ERROR: --load-save is required because nvf_capture only starts jobs after a save loads", file=sys.stderr)
        return 2
    try:
        existing_handles = _open_staging_game_handles(game_dir)
    except ProcessObservationError as err:
        print(f"ERROR: could not verify whether {GAME_EXE} is already running: {err}", file=sys.stderr)
        return 2
    if existing_handles:
        _close_handles(existing_handles)
        print(f"ERROR: {GAME_EXE} is already running from staging copy {game_dir}", file=sys.stderr)
        return 2

    child_env, local_fnv, docs_fnv = build_isolated_child_env(profile_dir)
    plug_dir = game_dir / "Data" / "NVSE" / "Plugins"
    try:
        _check_target(game_dir, game_dir / STAGING_MARKER)
        for name in ("nvf_capture.dll", "nvf_capture.ini"):
            _check_target(game_dir, plug_dir / name)
        _check_profile(profile_dir, local_fnv, docs_fnv)
        verified_kf = verify_isolated_known_folders(profile_dir, child_env)
        if "LocalAppData" in verified_kf:
            local_fnv = verified_kf["LocalAppData"] / "FalloutNV"
        if "Documents" in verified_kf:
            docs_fnv = verified_kf["Documents"] / "My Games" / "FalloutNV"
        _check_profile(profile_dir, local_fnv, docs_fnv)

        run_dir = _allocate_run_dir(out_dir)
        nvfcap_dir = run_dir / "nvfcap"
        job_path = nvfcap_dir / "jobs" / args.job.name
        for target in (job_path, nvfcap_dir / "auto.json", nvfcap_dir / "out", nvfcap_dir / "shots"):
            _check_target(out_dir, target)
        job_path.parent.mkdir(parents=True)
        (nvfcap_dir / "out").mkdir()
    except (OSError, RuntimeError, ValueError) as err:
        print(f"ERROR: {err}", file=sys.stderr)
        return 2
    shutil.copy2(args.job, job_path)
    auto = build_auto_manifest(load_save=args.load_save, ttl_seconds=max(300, args.timeout * 3))
    (nvfcap_dir / "auto.json").write_text(json.dumps(auto, indent=2) + "\n", encoding="utf-8")

    local_fnv.mkdir(parents=True, exist_ok=True)
    docs_fnv.mkdir(parents=True, exist_ok=True)

    targets: dict[str, Path] = {}
    if args.plugins_file:
        targets["plugins"] = local_fnv / "plugins.txt"
        targets["loadorder"] = local_fnv / "loadorder.txt"
    prefs_path = docs_fnv / "FalloutPrefs.ini"
    if prefs_path.is_file():
        targets["prefs"] = prefs_path

    rc = 1
    wait_err: str | None = None
    confirmed_exit = False
    try:
        with SafeConfigBackup(targets, run_dir / "_config_backups") as bk:
            if args.plugins_file and "plugins" in targets:
                lines = [
                    ln.strip().lstrip("*")
                    for ln in args.plugins_file.read_text(encoding="utf-8-sig").splitlines()
                    if ln.strip() and not ln.strip().startswith("#")
                ]
                body = ("\r\n".join(lines) + "\r\n").encode("utf-8")
                targets["plugins"].parent.mkdir(parents=True, exist_ok=True)
                targets["plugins"].write_bytes(body)
                targets["loadorder"].write_bytes(body)

            if "prefs" in targets and bk.saved.get("prefs") is not None:
                targets["prefs"].write_bytes(_patch_prefs_windowed(bk.saved["prefs"], args.width, args.height))

            bk.stage_copy(args.capture_dll, plug_dir / "nvf_capture.dll")
            bk.stage_text(plug_dir / "nvf_capture.ini", f"dir={nvfcap_dir}\n")

            proc = subprocess.Popen([str(fnv_exe)], cwd=str(game_dir), env=child_env)
            bk.defer_restore("staging game exit has not been confirmed")
            rc, wait_err, confirmed_exit = wait_for_staging_game(
                proc,
                game_dir,
                direct_game=not args.use_nvse_loader,
                timeout=args.timeout,
            )
            if confirmed_exit:
                bk.allow_restore()
            elif wait_err:
                bk.defer_restore(wait_err)
    except RuntimeError as err:
        print(f"ERROR: {err} (run dir: {run_dir})", file=sys.stderr)
        return rc if rc != 0 else 1

    if wait_err:
        print(f"ERROR: {wait_err} (run dir: {run_dir})", file=sys.stderr)
        return rc if rc != 0 else 1

    if rc != 0:
        print(f"ERROR: original game exited with non-zero code {rc} (run dir: {run_dir})", file=sys.stderr)
        return rc

    try:
        _check_target(out_dir, nvfcap_dir / "out")
        produced = sorted((nvfcap_dir / "out").glob("*.jsonl"))
        if not produced:
            raise ValueError(f"no JSONL output under {nvfcap_dir / 'out'}")
        for path in produced:
            if not re.fullmatch(re.escape(job["name"]) + r"\.\d+\.jsonl", path.name):
                raise ValueError(f"unexpected job output: {path}")
            _verify_capture(nvfcap_dir, path, job)
    except (OSError, RuntimeError, ValueError) as err:
        print(f"ERROR: {err}", file=sys.stderr)
        return 1

    print(f"Capture succeeded: {len(produced)} JSONL file(s) written under {nvfcap_dir / 'out'}")
    return 0


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description="Clean-room original-game mod behavior & frame capture helper")
    sub = p.add_subparsers(dest="cmd", required=True)

    p_job = sub.add_parser("job", help="Generate fnv.capture.steps/1 job JSON from a modcompat TOML scenario")
    p_job.add_argument("--scenario", type=Path, required=True)
    p_job.add_argument("--id", dest="scenario_id", default=None)
    p_job.add_argument("--screenshot-prefix", default=None)
    p_job.add_argument("-o", "--out", type=Path, required=True, help="Strictly private output JSON path outside git")

    p_run = sub.add_parser("run", help="Run an original-game capture job inside an isolated staging copy")
    p_run.add_argument(
        "--staging-game-dir",
        type=Path,
        required=True,
        help=f"Isolated staging copy of FNV containing a {STAGING_MARKER} marker file (never a live install)",
    )
    p_run.add_argument(
        "--profile-dir",
        type=Path,
        required=True,
        help="Isolated profile root wired into child LOCALAPPDATA/USERPROFILE/HOME (never real user folders)",
    )
    p_run.add_argument("--capture-dll", type=Path, required=True)
    p_run.add_argument("--job", type=Path, required=True)
    p_run.add_argument("--out", type=Path, required=True, help="Strictly private directory outside git")
    p_run.add_argument("--plugins-file", type=Path, default=None)
    p_run.add_argument(
        "--load-save",
        required=True,
        help="Save name loaded from main menu (nvf_capture only starts jobs after a save loads)",
    )
    p_run.add_argument("--use-nvse-loader", action="store_true")
    p_run.add_argument("--width", type=int, default=1280)
    p_run.add_argument("--height", type=int, default=720)
    p_run.add_argument("--timeout", type=int, default=120)

    p_cmp = sub.add_parser("compare", help="Compare original-game probe JSONL/log against NVForever output")
    p_cmp.add_argument("--orig", type=Path, required=True)
    p_cmp.add_argument("--cand", type=Path, required=True)
    p_cmp.add_argument("--tol", type=float, default=0.01)
    p_cmp.add_argument("-o", "--out", type=Path, default=None, help="Optional private diff JSON path outside git")
    return p


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    if args.cmd == "job":
        err = _require_outside_git_repo(args.out, "generated capture job")
        if err:
            print(f"ERROR: {err}", file=sys.stderr)
            return 2
        job = build_job_from_scenario(
            args.scenario,
            scenario_id=args.scenario_id,
            screenshot_prefix=args.screenshot_prefix,
        )
        if args.out.name.endswith(".steps.json"):
            stem = args.out.name[: -len(".steps.json")]
            if JOB_NAME_RE.match(stem):
                job["name"] = stem
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(json.dumps(job, indent=2) + "\n", encoding="utf-8", newline="\n")
        print(f"Wrote {args.out}")
        return 0
    if args.cmd == "run":
        return cmd_run(args)
    if args.cmd == "compare":
        if args.out is not None:
            err = _require_outside_git_repo(args.out, "comparison diff output")
            if err:
                print(f"ERROR: {err}", file=sys.stderr)
                return 2
        try:
            diff = compare_probe_outputs(args.orig, args.cand, tolerance=args.tol)
        except (OSError, ValueError) as err:
            print(f"ERROR: {err}", file=sys.stderr)
            return 2
        payload = json.dumps(diff, indent=2) + "\n"
        if args.out is not None:
            args.out.parent.mkdir(parents=True, exist_ok=True)
            args.out.write_text(payload, encoding="utf-8", newline="\n")
        else:
            print(payload)
        if diff["summary"]["total"] == 0:
            print(f"ERROR: original probe file contained 0 records: {args.orig}", file=sys.stderr)
            return 2
        return 0 if diff["summary"]["divergence"] == 0 and diff["summary"]["missing"] == 0 else 2
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
