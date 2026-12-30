"""Content-validated Rust dependency, vendor, and workspace-library cache helper for GitHub Actions.

Supports two immutable cache namespaces controlled by `CACHE_FORMAT_VERSION`:
- Workspace-library mode (`--cache-workspace-libs`, default in composite actions):
  4-level key (`<ver>-dep-<job>-<os>-<arch>-<env>-<dep>-<vendor>-<ws12>`) with 3-tier
  `restore-keys` cascade. Retains external, vendored, and content-validated workspace
  library/build-script units while pruning test, binary, example, and bench executables.
  Inspects Cargo binary `dep-*` and `run-build-script-*.json` metadata to hash and
  validate cross-directory `extra_files`, watched `extra_dirs` (including directory
  membership), and `absent_paths`, failing closed (`uncacheable` + reverse-dep closure)
  on `.git` references, external host paths, symlinks/junctions, or malformed metadata.
- Vendor-only mode (without `--cache-workspace-libs`):
  3-level key (`<ver>v-dep-<job>-<os>-<arch>-<env>-<dep>-<vendor>`) with 2-tier
  `restore-keys` cascade. Retains external and content-validated vendored crates while
  pruning all workspace project crates.

Both modes verify exact source SHA-256, external dependency inventories, and retained
artifact SHA-256 against `.nvf-vendor-manifest.json` before normalizing file/directory
mtimes and compatible `Precalculated` build-script witnesses. Any mismatch or unsafe
path conservatively invalidates the affected crate(s) and their reverse-dependency
closure.

Attribution & license notice:
Several heuristics in this script are modelled on `Swatinem/rust-cache` v2.9.3
(commit `d1527c8f67ef9af357290475d4af4b0fab8f12e0`, licensed under LGPL-3.0,
compatible with NVForever's GPL-3.0-or-later license):
- Environment variable prefixes hashed into the compatibility key (`CARGO`, `CC`,
  `CFLAGS`, `CXX`, `CMAKE`, `RUST`; `src/config.ts`).
- Normalizing local package and path-dependency versions to `"0.0.0"` and path
  dependency `path` fields to `""` before hashing manifests (`src/config.ts`).
- Keeping only `-sys` unpacked sources under `CARGO_HOME/registry/src` and
  referenced `.crate` files under `CARGO_HOME/registry/cache` (`src/cleanup.ts`).
- Matching legacy Cargo target artifact stems by the prefix before the last `-`
  (`src/cleanup.ts`).

Standard library only (Python 3.11+, Linux and Windows).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import platform
import re
import shutil
import stat
import struct
import subprocess
import sys
import time
import tomllib
from collections import deque
from pathlib import Path
from typing import Any

MANIFEST_NAME = ".nvf-vendor-manifest.json"
MANIFEST_VERSION = 3
# Single rotation constant controlling BOTH namespaces:
# - workspace-lib mode: `<CACHE_FORMAT_VERSION>-dep-...`
# - vendor-only mode:   `<CACHE_FORMAT_VERSION>v-dep-...`
CACHE_FORMAT_VERSION = "v3"
DEFAULT_MIN_SAVE_INTERVAL_HOURS = 12
MAX_CLOCK_SKEW_SEC = 300

SAVE_TARGET_KINDS = {"lib", "cdylib", "dylib", "rlib", "staticlib", "proc-macro"}
LIB_FINGERPRINT_KEEP_PREFIXES = (
    "lib-",
    "build-script-",
    "run-build-script-",
    "dep-lib-",
    "dep-build-script-",
)
LIB_FINGERPRINT_PRUNE_PREFIXES = (
    "test-",
    "bin-",
    "example-",
    "bench-",
    "dep-test-",
    "dep-bin-",
    "dep-example-",
    "dep-bench-",
)
LEGACY_LIB_DEPS_SUFFIXES = {".rlib", ".rmeta", ".so", ".dll", ".dylib", ".a", ".lib", ".d"}
HEX16_RE = re.compile(r"^[0-9a-fA-F]{16}$")
JOB_TAG_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
ENV_PREFIXES = ("CARGO", "CC", "CFLAGS", "CLIPPY", "CXX", "CMAKE", "RUST")
IGNORED_ENV_KEYS = {
    "CARGO_HOME",
    "CARGO_INCREMENTAL",
    "CARGO_TARGET_DIR",
    "CARGO_TERM_COLOR",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
}
SKIP_DIR_NAMES = {".git", "target"}
PRECALC_RE = re.compile(r"^\d+\.\d+s \((.+)\)$")


class UnsafeVendorTreeError(Exception):
    """Raised when a vendor or artifact directory contains symlinks, junctions, or unreadable entries."""


class UnsafeTargetPathError(Exception):
    """Raised when a configured workspace or target path escapes containment or traverses a link."""


class UncacheableCrateError(Exception):
    """Raised when a workspace crate has inputs that cannot be safely content-validated."""


def normalize_rel_posix(path: Path, root: Path) -> str:
    return path.resolve().relative_to(root.resolve()).as_posix()


def is_reparse_or_symlink_stat(st: os.stat_result) -> bool:
    if stat.S_ISLNK(st.st_mode):
        return True
    file_attrs = getattr(st, "st_file_attributes", 0) or 0
    reparse_flag = getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0) or 0
    if reparse_flag and (file_attrs & reparse_flag):
        return True
    return False


def is_reparse_or_symlink(path: Path) -> bool:
    return is_reparse_or_symlink_stat(os.lstat(path))


def _path_exists_or_link(path: Path) -> bool:
    try:
        os.lstat(path)
        return True
    except (FileNotFoundError, NotADirectoryError):
        return False


def _assert_no_link_components(base: Path, descendant: Path) -> None:
    """Reject any existing symlink or Windows junction along `base -> ... -> descendant`."""
    rel = descendant.relative_to(base)
    cur = base
    for part in rel.parts:
        cur = cur / part
        if _path_exists_or_link(cur) and is_reparse_or_symlink(cur):
            raise UnsafeTargetPathError(f"path traverses symlink/reparse point: {cur}")


def validate_workspace_target(
    ws_spec: str, tgt_spec: str, repo_root: Path
) -> tuple[Path, Path]:
    """Validate lexical and resolved workspace/target paths before restore, prune, or delete.

    Restricts target mappings to the canonical `<workspace>/target` directory used by all
    CI jobs, rejecting source directories (e.g. `. -> engine`, `. -> crates`), symlinks or
    junctions along the workspace/target path, workspace/repo roots, ancestors, and escaping
    or Cargo-manifest-bearing directories.
    """
    repo_resolved = repo_root.resolve()
    ws_raw = ws_spec.strip()
    tgt_raw = tgt_spec.strip()
    if not ws_raw or not tgt_raw:
        raise UnsafeTargetPathError(f"empty workspace/target spec: {ws_spec!r} -> {tgt_spec!r}")
    if Path(ws_raw).is_absolute():
        raise UnsafeTargetPathError(f"absolute workspace path not allowed: {ws_raw!r}")
    if Path(tgt_raw).is_absolute():
        raise UnsafeTargetPathError(f"absolute target path not allowed: {tgt_raw!r}")

    tgt_norm = os.path.normpath(tgt_raw)
    if tgt_norm != "target":
        raise UnsafeTargetPathError(
            f"only canonical '<workspace> -> target' is supported (got {tgt_spec!r})"
        )

    ws_lex = Path(os.path.normpath(os.path.join(str(repo_resolved), ws_raw)))
    if not ws_lex.is_relative_to(repo_resolved):
        raise UnsafeTargetPathError(f"workspace escapes repo root: {ws_lex}")
    _assert_no_link_components(repo_resolved, ws_lex)
    ws_resolved = ws_lex.resolve()
    if not ws_resolved.is_relative_to(repo_resolved):
        raise UnsafeTargetPathError(f"resolved workspace escapes repo root: {ws_resolved}")

    tgt_lex = ws_resolved / "target"
    if (
        tgt_lex == ws_resolved
        or tgt_lex == repo_resolved
        or not tgt_lex.is_relative_to(ws_resolved)
        or ws_resolved.is_relative_to(tgt_lex)
        or repo_resolved.is_relative_to(tgt_lex)
    ):
        raise UnsafeTargetPathError(
            f"target path must be strictly inside workspace {ws_resolved}: {tgt_lex}"
        )
    _assert_no_link_components(ws_resolved, tgt_lex)
    tgt_resolved = tgt_lex.resolve()
    if (
        tgt_resolved == ws_resolved
        or tgt_resolved == repo_resolved
        or not tgt_resolved.is_relative_to(ws_resolved)
        or ws_resolved.is_relative_to(tgt_resolved)
        or repo_resolved.is_relative_to(tgt_resolved)
    ):
        raise UnsafeTargetPathError(
            f"resolved target path must be strictly inside workspace {ws_resolved}: {tgt_resolved}"
        )
    if _path_exists_or_link(tgt_resolved / "Cargo.toml") or _path_exists_or_link(tgt_resolved / ".git"):
        raise UnsafeTargetPathError(
            f"refusing target directory containing Cargo.toml or .git: {tgt_resolved}"
        )
    return ws_resolved, tgt_resolved


def parse_workspaces(spec: str, repo_root: Path) -> list[tuple[Path, Path]]:
    workspaces: list[tuple[Path, Path]] = []
    for raw in spec.replace(";", "\n").splitlines():
        line = raw.strip()
        if not line:
            continue
        if "->" in line:
            ws_part, tgt_part = line.split("->", 1)
            workspaces.append(validate_workspace_target(ws_part, tgt_part, repo_root))
        else:
            workspaces.append(validate_workspace_target(line, "target", repo_root))
    if not workspaces:
        workspaces.append(validate_workspace_target(".", "target", repo_root))

    # Reject any target directory that overlaps another configured workspace root.
    ws_roots = [ws for ws, _ in workspaces]
    for _, tgt in workspaces:
        for other_ws in ws_roots:
            if tgt == other_ws or other_ws.is_relative_to(tgt):
                raise UnsafeTargetPathError(
                    f"target directory {tgt} overlaps workspace root {other_ws}"
                )
    return workspaces


def parse_vendor_roots(spec: str, repo_root: Path) -> list[Path]:
    """Return lexical vendor root paths (NOT resolved) so symlink/junction roots stay detectable."""
    roots: list[Path] = []
    base = repo_root.resolve()
    for part in spec.replace("\n", ",").split(","):
        part = part.strip()
        if not part:
            continue
        roots.append(Path(os.path.normpath(os.path.join(str(base), part))))
    return roots


def _cargo_home_raw() -> Path:
    env_home = os.environ.get("CARGO_HOME")
    if env_home:
        return Path(env_home).expanduser()
    return Path.home() / ".cargo"


def cargo_home() -> Path:
    return _cargo_home_raw().resolve()


def run_cargo_metadata(
    ws_root: Path, no_deps: bool = False, locked: bool = True
) -> dict[str, Any]:
    cmd = ["cargo", "metadata", "--all-features", "--format-version", "1"]
    if no_deps:
        cmd.append("--no-deps")
    elif locked:
        # Never allow cache maintenance to rewrite or recreate a stale/deleted Cargo.lock.
        cmd.append("--locked")
    env = dict(os.environ)
    env["CARGO_ENCODED_RUSTFLAGS"] = ""
    res = subprocess.run(
        cmd,
        cwd=ws_root,
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=True,
    )
    return json.loads(res.stdout)


def vendor_unit_dir(manifest_path: Path, vendor_roots: list[Path]) -> Path | None:
    """Return lexical `<vendor_root>/<top_subdir>` if `manifest_path` lies inside a vendor root.

    Returns the un-resolved lexical path so symlinked vendor roots or top-level vendor units
    retain their link identity for `hash_directory_tree`'s fail-closed reparse check.
    """
    resolved = manifest_path.resolve()
    for vroot in vendor_roots:
        if not vroot.exists() and not vroot.is_symlink():
            continue
        vroot_resolved = vroot.resolve()
        try:
            rel = resolved.relative_to(vroot_resolved)
        except ValueError:
            continue
        if is_reparse_or_symlink(vroot):
            return vroot
        if len(rel.parts) >= 2:
            return vroot / rel.parts[0]
        return vroot
    return None


def _raise_walk_error(exc: OSError) -> None:
    raise UnsafeVendorTreeError(f"unreadable vendor path: {exc}") from exc


def _should_skip_vendor_dir(dp: Path, root_resolved: Path, dname: str) -> bool:
    """Skip `.git` anywhere and `target` only at the top level of a vendor unit.

    Nested source directories named `target` (e.g. `src/target/mod.rs`) remain hashed
    and timestamp-normalized so real Rust modules can never escape digest validation.
    """
    return dname == ".git" or (dname == "target" and dp == root_resolved)


def hash_directory_tree(root_dir: Path) -> str:
    """Deterministic SHA-256 of relative POSIX paths, file modes, and contents.

    Fails closed (`UnsafeVendorTreeError`) on symlinks, Windows reparse points/junctions,
    or unreadable subtrees so stale referents can never silently slip past cache validation.
    """
    if not root_dir.exists() and not root_dir.is_symlink():
        raise UnsafeVendorTreeError(f"vendor directory missing: {root_dir}")
    if is_reparse_or_symlink(root_dir):
        raise UnsafeVendorTreeError(f"vendor root is symlink/reparse point: {root_dir}")

    root_resolved = root_dir.resolve()
    hasher = hashlib.sha256()
    entries: list[tuple[str, Path]] = []

    for dirpath, dirnames, filenames in os.walk(
        root_resolved, followlinks=False, onerror=_raise_walk_error
    ):
        dp = Path(dirpath)
        kept_dirs: list[str] = []
        for dname in sorted(dirnames):
            if _should_skip_vendor_dir(dp, root_resolved, dname):
                continue
            dpath = dp / dname
            if is_reparse_or_symlink(dpath):
                raise UnsafeVendorTreeError(f"symlink/junction directory in vendor tree: {dpath}")
            kept_dirs.append(dname)
        dirnames[:] = kept_dirs

        for fname in sorted(filenames):
            fpath = dp / fname
            if is_reparse_or_symlink(fpath):
                raise UnsafeVendorTreeError(f"symlink/reparse file in vendor tree: {fpath}")
            rel = fpath.relative_to(root_resolved).as_posix()
            entries.append((rel, fpath))

    entries.sort(key=lambda item: item[0])
    for rel, fpath in entries:
        st = os.lstat(fpath)
        if not stat.S_ISREG(st.st_mode):
            raise UnsafeVendorTreeError(f"non-regular file in vendor tree: {fpath}")
        hasher.update(b"F\0")
        hasher.update(rel.encode("utf-8"))
        hasher.update(b"\0")
        is_exec = bool(st.st_mode & 0o111) if os.name != "nt" else False
        hasher.update(b"X\0" if is_exec else b"R\0")
        with fpath.open("rb") as fh:
            while True:
                chunk = fh.read(65536)
                if not chunk:
                    break
                hasher.update(chunk)
        hasher.update(b"\0")
    return hasher.hexdigest()


WINDOWS_RESERVED_DEVICE_NAMES = {
    "CON",
    "CONIN$",
    "CONOUT$",
    "PRN",
    "AUX",
    "NUL",
    "COM0",
    "COM1",
    "COM2",
    "COM3",
    "COM4",
    "COM5",
    "COM6",
    "COM7",
    "COM8",
    "COM9",
    "COM\u00b9",
    "COM\u00b2",
    "COM\u00b3",
    "LPT0",
    "LPT1",
    "LPT2",
    "LPT3",
    "LPT4",
    "LPT5",
    "LPT6",
    "LPT7",
    "LPT8",
    "LPT9",
    "LPT\u00b9",
    "LPT\u00b2",
    "LPT\u00b3",
}


def _is_windows_reserved_device_name(name: str) -> bool:
    """True for Windows DOS reserved device names, extension variants (e.g. `NUL.txt`), and superscripts."""
    stem = name.split(".", 1)[0].rstrip(" ").upper()
    return stem in WINDOWS_RESERVED_DEVICE_NAMES


def _is_git_component(name: str) -> bool:
    """True for `.git` and Windows trailing-dot/space aliases (e.g. `.GIT`, `.git.`, `.git `)."""
    return name.rstrip(". ").lower() == ".git"


def _is_unsafe_path_component(name: str) -> bool:
    """Reject empty, traversal, NUL, colon/ADS, trailing dot/space, Git aliases, or DOS device names."""
    if not name or name in (".", "..") or "\0" in name or ":" in name:
        return True
    if name.rstrip(". ") != name:
        return True
    if _is_git_component(name):
        return True
    if os.name == "nt" and _is_windows_reserved_device_name(name):
        return True
    return False


def _has_windows_drive_or_root_prefix(raw: str) -> bool:
    if not raw or "\0" in raw:
        return True
    if raw.startswith(("/", "\\")):
        return True
    if len(raw) >= 2 and raw[1] == ":":
        return True
    return False


def hash_watched_directory_tree(root_dir: Path) -> str:
    """Deterministic SHA-256 of an explicitly watched directory (`cargo:rerun-if-changed=<dir>`).

    Unlike `hash_directory_tree`, does NOT skip `target/` and explicitly hashes directory
    membership (including empty directories) so adding, removing, or renaming any file or
    subdirectory invalidates the cache. Fails closed on `.git`, symlinks, junctions, or
    unreadable/non-regular entries.
    """
    if not _path_exists_or_link(root_dir):
        raise FileNotFoundError(f"watched directory missing: {root_dir}")
    if is_reparse_or_symlink(root_dir):
        raise UnsafeVendorTreeError(f"watched directory is symlink/reparse point: {root_dir}")
    root_st = os.lstat(root_dir)
    if stat.S_ISREG(root_st.st_mode):
        raise NotADirectoryError(f"watched path is a regular file, not a directory: {root_dir}")
    if not stat.S_ISDIR(root_st.st_mode):
        raise UnsafeVendorTreeError(f"watched path is not a directory: {root_dir}")

    root_resolved = root_dir.resolve()
    hasher = hashlib.sha256()
    dir_entries: list[str] = []
    file_entries: list[tuple[str, Path]] = []

    for dirpath, dirnames, filenames in os.walk(
        root_resolved, followlinks=False, onerror=_raise_walk_error
    ):
        dp = Path(dirpath)
        kept_dirs: list[str] = []
        for dname in sorted(dirnames):
            if _is_git_component(dname):
                raise UnsafeVendorTreeError(f"watched directory contains .git: {dp / dname}")
            dpath = dp / dname
            if is_reparse_or_symlink(dpath):
                raise UnsafeVendorTreeError(f"symlink/junction directory in watched tree: {dpath}")
            rel_d = dpath.relative_to(root_resolved).as_posix()
            dir_entries.append(rel_d)
            kept_dirs.append(dname)
        dirnames[:] = kept_dirs

        for fname in sorted(filenames):
            if _is_git_component(fname):
                raise UnsafeVendorTreeError(f"watched directory contains .git entry: {dp / fname}")
            fpath = dp / fname
            if is_reparse_or_symlink(fpath):
                raise UnsafeVendorTreeError(f"symlink/reparse file in watched tree: {fpath}")
            rel_f = fpath.relative_to(root_resolved).as_posix()
            file_entries.append((rel_f, fpath))

    dir_entries.sort()
    for rel_d in dir_entries:
        hasher.update(b"D\0")
        hasher.update(rel_d.encode("utf-8"))
        hasher.update(b"\0")

    file_entries.sort(key=lambda item: item[0])
    for rel_f, fpath in file_entries:
        st = os.lstat(fpath)
        if not stat.S_ISREG(st.st_mode):
            raise UnsafeVendorTreeError(f"non-regular file in watched tree: {fpath}")
        hasher.update(b"F\0")
        hasher.update(rel_f.encode("utf-8"))
        hasher.update(b"\0")
        is_exec = bool(st.st_mode & 0o111) if os.name != "nt" else False
        hasher.update(b"X\0" if is_exec else b"R\0")
        with fpath.open("rb") as fh:
            while True:
                chunk = fh.read(65536)
                if not chunk:
                    break
                hasher.update(chunk)
        hasher.update(b"\0")
    return hasher.hexdigest()


def hash_regular_file(fpath: Path) -> str:
    """Deterministic SHA-256 of a single regular, non-link file (mode bit + bytes)."""
    if not _path_exists_or_link(fpath):
        raise FileNotFoundError(f"file missing: {fpath}")
    if is_reparse_or_symlink(fpath):
        raise UnsafeVendorTreeError(f"file is symlink/reparse point: {fpath}")
    st = os.lstat(fpath)
    if stat.S_ISDIR(st.st_mode):
        raise IsADirectoryError(f"expected regular file, got directory: {fpath}")
    if not stat.S_ISREG(st.st_mode):
        raise UnsafeVendorTreeError(f"non-regular file: {fpath}")
    hasher = hashlib.sha256()
    is_exec = bool(st.st_mode & 0o111) if os.name != "nt" else False
    hasher.update(b"X\0" if is_exec else b"R\0")
    with fpath.open("rb") as fh:
        while True:
            chunk = fh.read(65536)
            if not chunk:
                break
            hasher.update(chunk)
    return hasher.hexdigest()


def parse_cargo_dep_info(path: Path) -> list[tuple[int, str]]:
    """Parse Cargo's binary `dep-*` file (version 1) and return `(path_type, path_str)` entries.

    Fails closed (`UncacheableCrateError`) on unknown versions, unexpected header bytes,
    checksum-enabled entries, unknown path types, non-UTF-8 paths or env strings, or
    trailing garbage.
    """
    _assert_not_link(path, "dep-info file")
    data = path.read_bytes()
    if len(data) < 10:
        raise UncacheableCrateError(f"truncated dep-info file: {path}")
    off = 0
    version = struct.unpack_from("<I", data, off)[0]
    off += 4
    if version != 1 or data[off] != 0xFF or data[off + 1] != 1:
        raise UncacheableCrateError(
            f"unsupported dep-info header in {path}: version={version} magic={data[off:off+2]!r}"
        )
    off += 2
    path_count = struct.unpack_from("<I", data, off)[0]
    off += 4
    paths: list[tuple[int, str]] = []
    for _ in range(path_count):
        if off + 5 > len(data):
            raise UncacheableCrateError(f"truncated dep-info path header in {path}")
        ptype = data[off]
        off += 1
        if ptype not in (0, 1, 2):
            raise UncacheableCrateError(f"unknown dep-info path type {ptype} in {path}")
        plen = struct.unpack_from("<I", data, off)[0]
        off += 4
        if off + plen + 1 > len(data):
            raise UncacheableCrateError(f"truncated dep-info path payload in {path}")
        try:
            pstr = data[off : off + plen].decode("utf-8")
        except UnicodeDecodeError as exc:
            raise UncacheableCrateError(f"non-UTF-8 dep-info path in {path}") from exc
        off += plen
        has_checksum = data[off]
        off += 1
        if has_checksum != 0:
            raise UncacheableCrateError(f"unsupported dep-info checksum entry in {path}")
        paths.append((ptype, pstr))

    if off + 4 > len(data):
        raise UncacheableCrateError(f"truncated dep-info env count in {path}")
    env_count = struct.unpack_from("<I", data, off)[0]
    off += 4
    for _ in range(env_count):
        if off + 4 > len(data):
            raise UncacheableCrateError(f"truncated dep-info env key len in {path}")
        klen = struct.unpack_from("<I", data, off)[0]
        off += 4
        if off + klen + 1 > len(data):
            raise UncacheableCrateError(f"truncated dep-info env key in {path}")
        try:
            data[off : off + klen].decode("utf-8")
        except UnicodeDecodeError as exc:
            raise UncacheableCrateError(f"non-UTF-8 dep-info env key in {path}") from exc
        off += klen
        has_val = data[off]
        off += 1
        if has_val not in (0, 1):
            raise UncacheableCrateError(f"invalid dep-info env has_val={has_val} in {path}")
        if has_val == 1:
            if off + 4 > len(data):
                raise UncacheableCrateError(f"truncated dep-info env val len in {path}")
            vlen = struct.unpack_from("<I", data, off)[0]
            off += 4
            if off + vlen > len(data):
                raise UncacheableCrateError(f"truncated dep-info env val in {path}")
            try:
                data[off : off + vlen].decode("utf-8")
            except UnicodeDecodeError as exc:
                raise UncacheableCrateError(f"non-UTF-8 dep-info env val in {path}") from exc
            off += vlen

    if off != len(data):
        raise UncacheableCrateError(f"unexpected trailing bytes ({len(data) - off}) in {path}")
    return paths


def is_cacheable_lib_fingerprint_dir(fp_dir: Path) -> bool:
    """True if a fingerprint directory represents ONLY library or build-script units (no test/bin).

    Requires at least one concrete unit marker (`lib-*`, `build-script-*`, or `run-build-script-*`);
    a bare orphan `dep-*` file without its unit marker is rejected.
    """
    _assert_not_link(fp_dir, "fingerprint directory")
    if not fp_dir.is_dir():
        return False
    has_unit_marker = False
    for f in fp_dir.iterdir():
        _assert_not_link(f, "fingerprint file")
        if not f.is_file():
            continue
        name = f.name
        if any(name.startswith(pref) for pref in LIB_FINGERPRINT_PRUNE_PREFIXES):
            return False
        if (
            name.startswith(("lib-", "build-script-", "run-build-script-"))
            and not name.endswith((".json", ".timestamp"))
        ):
            has_unit_marker = True
    return has_unit_marker


def is_cacheable_lib_hash_dir(hash_dir: Path) -> bool:
    """True if a Cargo 1.101 `build/<pkg>/<hash>` dir is a cacheable library/build-script unit."""
    _assert_not_link(hash_dir, "build hash dir")
    if not hash_dir.is_dir():
        return False
    return is_cacheable_lib_fingerprint_dir(hash_dir / "fingerprint")


def _extract_legacy_hash16(name: str) -> tuple[str, str] | None:
    """Split `<stem>-<16-hex-chars>[.ext]` into `(stem, hash16)` or return `None`."""
    base = name.split(".", 1)[0]
    if "-" not in base:
        return None
    stem, tail = base.rsplit("-", 1)
    if not stem or not HEX16_RE.match(tail):
        return None
    return stem, tail.lower()


def _extract_legacy_retained_lib_units(fp_dir: Path) -> set[tuple[str, str, str]]:
    """Extract positively identified `(unit_kind, norm_target, hash16)` tuples from a legacy `.fingerprint/<pkg>-<hash>` dir."""
    parsed = _extract_legacy_hash16(fp_dir.name)
    if parsed is None:
        return set()
    _, hash16 = parsed
    if not is_cacheable_lib_fingerprint_dir(fp_dir):
        return set()
    units: set[tuple[str, str, str]] = set()
    for f in fp_dir.iterdir():
        _assert_not_link(f, "fingerprint file")
        if not f.is_file():
            continue
        fname = f.name
        if fname.endswith(".json") or fname.endswith(".timestamp"):
            continue
        if fname.startswith("lib-"):
            tname = fname[len("lib-") :].replace("-", "_")
            if tname:
                units.add(("lib", tname, hash16))
        elif fname.startswith("build-script-"):
            tname = fname[len("build-script-") :].replace("-", "_")
            if tname:
                units.add(("build-script", tname, hash16))
    return units


def is_cacheable_lib_deps_file(
    entry: Path, retained_lib_units: set[tuple[str, str, str]]
) -> bool:
    """True if a legacy `deps/` file matches a positively identified retained lib/build-script hash."""
    parsed = _extract_legacy_hash16(entry.name)
    if parsed is None:
        return False
    stem, hash16 = parsed
    suffix = entry.suffix.lower()

    # Build-script binaries and metadata (`build_script_build-<hash>[.exe|.pdb|.d]`).
    for kind, tname, h in retained_lib_units:
        if h != hash16:
            continue
        if kind == "build-script" and stem == tname:
            return True
        if kind == "lib" and suffix in LEGACY_LIB_DEPS_SUFFIXES:
            # Standard Rust libs (`lib<tname>-<hash>.rlib/.rmeta/.d/.so/.dylib/.a`) and
            # Windows proc-macro/cdylib artifacts (`<tname>-<hash>.dll/.d/.lib`).
            if stem == f"lib{tname}":
                return True
            if stem == tname and suffix in {".dll", ".so", ".dylib", ".d", ".lib"}:
                return True
    return False


def _resolve_repo_rel_path(repo_resolved: Path, rel_posix: str) -> Path | None:
    """Validate and resolve a canonical repo-relative path without drives, `..`, Git aliases, or links."""
    if _has_windows_drive_or_root_prefix(rel_posix):
        return None
    if Path(rel_posix).is_absolute() or Path(rel_posix).drive or Path(rel_posix).root:
        return None
    raw_parts = re.split(r"[/\\]", rel_posix)
    if not raw_parts or any(_is_unsafe_path_component(p) for p in raw_parts):
        return None
    cand = repo_resolved
    for part in raw_parts:
        cand = cand / part
        if _path_exists_or_link(cand) and is_reparse_or_symlink(cand):
            return None
    if not cand.is_relative_to(repo_resolved) or cand == repo_resolved:
        return None
    try:
        if _path_exists_or_link(cand):
            resolved = cand.resolve()
            if not resolved.is_relative_to(repo_resolved) or resolved == repo_resolved:
                return None
            if any(_is_unsafe_path_component(p) for p in resolved.relative_to(repo_resolved).parts):
                return None
    except OSError:
        return None
    return cand


def _unwrap_windows_verbatim_drive_path(raw_pstr: str) -> tuple[Path, list[str]] | None:
    """Safely unwrap a Windows canonical `\\\\?\\<Drive>:\\...` verbatim path emitted by `fs::canonicalize`.

    Only active on Windows (`os.name == "nt"`). Strictly requires an ASCII drive letter,
    backslash-only canonical segments with no `.`, `..`, empty segments, trailing slash,
    embedded colons, trailing dots/spaces, or Git aliases. All other namespace prefixes
    (`\\\\.\\`, `\\\\?\\UNC\\`, `\\\\?\\Volume{...}`, `//?/`, etc.) return `None` so
    the caller rejects them fail-closed.
    """
    if os.name != "nt" or not raw_pstr.startswith("\\\\?\\"):
        return None
    if len(raw_pstr) <= 7:
        return None
    drive = raw_pstr[4]
    if not (drive.isascii() and drive.isalpha()) or raw_pstr[5:7] != ":\\":
        return None
    rest = raw_pstr[7:]
    if "/" in raw_pstr or rest.endswith("\\") or "\\\\" in rest:
        return None
    parts = rest.split("\\")
    if not parts or any(_is_unsafe_path_component(part) for part in parts):
        return None
    return Path(f"{drive}:\\"), parts


def _resolve_dep_path_no_link_traversal(base: Path, raw_pstr: str) -> Path:
    """Walk raw path components before collapsing `..` so `symlink/..` and Git aliases cannot hide.

    Rejects NUL bytes, Windows drive-relative paths (`C:foo`), Windows device/UNC namespace
    prefixes (`\\\\.\\`, `\\\\?\\UNC\\`, `//?/`, and non-canonical `\\\\?\\` forms), NTFS
    alternate data streams / embedded colons, trailing dots or spaces (e.g. `.git.`, `.git `),
    case-insensitive `.git` components, and any existing symlink or NTFS junction encountered
    along the un-normalized path. On Windows, canonical `\\\\?\\<Drive>:\\...` paths emitted
    by Rust's `fs::canonicalize()` (e.g. `wasmtime::component::bindgen!` WIT inputs) are
    safely unwrapped and component-verified before containment checks.
    """
    if not raw_pstr or "\0" in raw_pstr:
        raise UncacheableCrateError(f"empty or invalid dependency path: {raw_pstr!r}")
    if raw_pstr.startswith(("\\\\?\\", "\\\\.\\", "//?/", "//./")):
        unwrapped = _unwrap_windows_verbatim_drive_path(raw_pstr)
        if unwrapped is None:
            raise UncacheableCrateError(f"unsupported device/namespace path: {raw_pstr!r}")
        cur, parts = unwrapped
        for part in parts:
            cur = cur / part
            if _path_exists_or_link(cur) and is_reparse_or_symlink(cur):
                raise UncacheableCrateError(f"dependency traverses symlink/reparse point: {cur}")
        return cur

    # Detect Windows drive-relative paths such as `C:foo` (drive without root separator).
    if len(raw_pstr) >= 2 and raw_pstr[1] == ":" and (len(raw_pstr) == 2 or raw_pstr[2] not in ("/", "\\")):
        raise UncacheableCrateError(f"drive-relative path not allowed: {raw_pstr!r}")

    p = Path(raw_pstr)
    if p.is_absolute():
        cur = Path(p.anchor)
        parts = p.parts[1:]
    else:
        if p.drive or p.root:
            raise UncacheableCrateError(f"non-canonical rooted/drive path: {raw_pstr!r}")
        cur = base
        parts = re.split(r"[/\\]", raw_pstr)

    for part in parts:
        if part in ("", "."):
            continue
        if part == "..":
            if _path_exists_or_link(cur) and is_reparse_or_symlink(cur):
                raise UncacheableCrateError(f"dependency traverses symlink before '..': {cur}")
            parent = cur.parent
            if parent == cur:
                raise UncacheableCrateError(f"dependency escapes filesystem root: {raw_pstr!r}")
            cur = parent
            continue
        if _is_unsafe_path_component(part):
            raise UncacheableCrateError(f"unsafe or Git-alias dependency path component {part!r} in {raw_pstr!r}")
        cur = cur / part
        if _path_exists_or_link(cur) and is_reparse_or_symlink(cur):
            raise UncacheableCrateError(f"dependency traverses symlink/reparse point: {cur}")
    return cur


def _verified_target_out_owner(
    cand_lex: Path,
    target_resolved: Path,
    own_pkg_name: str,
    allow_dir: bool,
) -> str:
    """Verify `cand_lex` is a same-package build-script `out/` artifact inside `target_resolved`.

    Conservatively matches ONLY the exact Cargo package name (`pkg["name"]`, never custom
    `[lib] name` target aliases) for `build/<pkg>/<hash>/out/...` (e.g. `nvf-coop`'s
    `build/nvf-coop/<hash>/out/features.rs`), preventing a custom library alias from
    impersonating another package's generated `OUT_DIR` owner.
    """
    try:
        _assert_no_link_components(target_resolved, cand_lex)
    except UnsafeTargetPathError as exc:
        raise UncacheableCrateError(str(exc)) from exc
    if not _path_exists_or_link(cand_lex) or is_reparse_or_symlink(cand_lex):
        raise UncacheableCrateError(f"target dependency missing or link: {cand_lex}")
    st = os.lstat(cand_lex)
    if not (stat.S_ISREG(st.st_mode) or (allow_dir and stat.S_ISDIR(st.st_mode))):
        raise UncacheableCrateError(f"unsupported target dependency kind: {cand_lex}")

    rel = cand_lex.relative_to(target_resolved).parts
    # Expected: `<profile>/build/<pkg>/<hash16>/out/...` or `<triple>/<profile>/build/<pkg>/<hash16>/out/...`
    # or legacy `<profile>/build/<pkg>-<hash16>/out/...`.
    bidx: int | None = None
    for idx in (1, 2):
        if len(rel) > idx and rel[idx] == "build":
            bidx = idx
            break
    if bidx is None or len(rel) <= bidx + 2:
        raise UncacheableCrateError(f"unowned target dependency outside build/*/out: {cand_lex}")

    owner: str | None = None
    # Cargo 1.101 layout: build/<pkg>/<hash16>/out/...
    if len(rel) >= bidx + 4 and HEX16_RE.match(rel[bidx + 2]) and rel[bidx + 3] == "out":
        owner = rel[bidx + 1]
    else:
        # Legacy layout: build/<pkg>-<hash16>/out/...
        parsed = _extract_legacy_hash16(rel[bidx + 1])
        if parsed is not None and rel[bidx + 2] == "out":
            owner = parsed[0]

    if not owner:
        raise UncacheableCrateError(f"target dependency is not a build-script OUT_DIR file: {cand_lex}")
    if owner != own_pkg_name:
        raise UncacheableCrateError(
            f"target OUT_DIR dependency owned by different package {owner!r} (expected {own_pkg_name!r}): {cand_lex}"
        )
    return owner


def collect_pkg_external_deps(
    target_dir: Path,
    pkg: dict[str, Any],
    ws_root: Path,
    repo_root: Path,
) -> tuple[dict[str, str], dict[str, str], list[str]]:
    """Inspect a retained workspace crate's `dep-*` and `run-build-script-*.json` files.

    Returns `(extra_files, extra_dirs, absent_paths)` for any repo-contained inputs outside
    `pkg_root` (`#[path]`, `include_str!`, `cargo:rerun-if-changed=...`) as well as any
    explicitly watched directories (`cargo:rerun-if-changed=<dir>`, including directories
    inside `pkg_root` so empty-directory membership changes invalidate cleanly).
    Raises `UncacheableCrateError` (fail-closed) on missing companion metadata, orphan
    `dep-*` files, malformed JSON/dep-info, `.git` aliases, cross-package or unowned
    target/CARGO_HOME files, host paths outside `repo_root`, or symlink/junction traversal.
    """
    manifest_raw = pkg.get("manifest_path")
    if not manifest_raw:
        raise UncacheableCrateError("package missing manifest_path")
    pkg_root = Path(manifest_raw).parent.resolve()
    ws_resolved = ws_root.resolve()
    repo_resolved = repo_root.resolve()
    target_resolved = target_dir.resolve()
    chome_raw = _cargo_home_raw()
    chome_safe = (
        not (_path_exists_or_link(chome_raw) and is_reparse_or_symlink(chome_raw))
        and not chome_raw.resolve().is_relative_to(repo_resolved)
        and not repo_resolved.is_relative_to(chome_raw.resolve())
    )
    chome_resolved = chome_raw.resolve()
    chome_immutable_roots = (
        chome_resolved / "registry" / "src",
        chome_resolved / "git" / "checkouts",
    )

    own_pkg_name = str(pkg["name"])
    stems, _ = build_pkg_stems([pkg])
    extra_files: dict[str, str] = {}
    extra_dirs: dict[str, str] = {}
    absent_paths: set[str] = set()

    def classify_path(base: Path, raw_pstr: str, allow_dir: bool, allow_absent: bool) -> None:
        cand_lex = _resolve_dep_path_no_link_traversal(base, raw_pstr)

        if cand_lex.is_relative_to(target_resolved):
            _verified_target_out_owner(cand_lex, target_resolved, own_pkg_name, allow_dir=allow_dir)
            return

        if chome_safe and any(cand_lex.is_relative_to(r) for r in chome_immutable_roots):
            try:
                _assert_no_link_components(chome_resolved, cand_lex)
            except UnsafeTargetPathError as exc:
                raise UncacheableCrateError(str(exc)) from exc
            if not _path_exists_or_link(cand_lex) or is_reparse_or_symlink(cand_lex):
                raise UncacheableCrateError(f"CARGO_HOME dependency missing or link: {cand_lex}")
            return

        if not cand_lex.is_relative_to(repo_resolved):
            raise UncacheableCrateError(f"dependency outside repo root: {cand_lex}")
        rel_repo = cand_lex.relative_to(repo_resolved)
        if any(_is_unsafe_path_component(p) for p in rel_repo.parts):
            raise UncacheableCrateError(f"dependency has unsafe/Git path component: {cand_lex}")
        try:
            _assert_no_link_components(repo_resolved, cand_lex)
        except UnsafeTargetPathError as exc:
            raise UncacheableCrateError(str(exc)) from exc

        if not _path_exists_or_link(cand_lex):
            if allow_absent:
                absent_paths.add(rel_repo.as_posix())
                return
            raise UncacheableCrateError(f"referenced dependency file missing: {cand_lex}")

        if is_reparse_or_symlink(cand_lex):
            raise UncacheableCrateError(f"referenced dependency is symlink/junction: {cand_lex}")

        # Re-check resolved relative components to catch any OS-normalized alias (e.g. Windows `.git.`).
        resolved = cand_lex.resolve()
        if not resolved.is_relative_to(repo_resolved) or resolved == repo_resolved:
            raise UncacheableCrateError(f"resolved dependency escapes repo root: {cand_lex}")
        if any(_is_unsafe_path_component(p) for p in resolved.relative_to(repo_resolved).parts):
            raise UncacheableCrateError(f"resolved dependency hits unsafe/Git component: {resolved}")

        st = os.lstat(cand_lex)
        if not (stat.S_ISREG(st.st_mode) or (allow_dir and stat.S_ISDIR(st.st_mode))):
            raise UncacheableCrateError(f"unsupported dependency path kind: {cand_lex}")
        if cand_lex.is_relative_to(pkg_root):
            rel_pkg = cand_lex.relative_to(pkg_root)
            if rel_pkg.parts and rel_pkg.parts[0] == "target":
                raise UncacheableCrateError(f"dependency under unhashed package target/: {cand_lex}")
            # Explicit in-package watched directories (e.g. `cargo:rerun-if-changed=features`)
            # MUST still be hashed with `hash_watched_directory_tree` so directory membership
            # changes (such as adding/removing an empty subdirectory) invalidate cleanly (M4).
            if not (allow_dir and stat.S_ISDIR(st.st_mode)):
                return

        rel_posix = rel_repo.as_posix()
        if stat.S_ISREG(st.st_mode):
            if rel_posix not in extra_files:
                try:
                    extra_files[rel_posix] = hash_regular_file(cand_lex)
                except (UnsafeVendorTreeError, OSError) as exc:
                    raise UncacheableCrateError(f"unreadable extra file {cand_lex}: {exc}") from exc
        elif stat.S_ISDIR(st.st_mode) and allow_dir:
            if rel_posix not in extra_dirs:
                try:
                    extra_dirs[rel_posix] = hash_watched_directory_tree(cand_lex)
                except (UnsafeVendorTreeError, OSError) as exc:
                    raise UncacheableCrateError(f"unreadable extra dir {cand_lex}: {exc}") from exc
        else:
            raise UncacheableCrateError(f"unsupported dependency path kind: {cand_lex}")

    def inspect_fp_dir(fp_dir: Path) -> None:
        _assert_not_link(fp_dir, "fingerprint directory")
        if not fp_dir.is_dir():
            return
        files = sorted(fp_dir.iterdir())
        file_names: set[str] = set()
        compile_markers: list[str] = []
        run_script_markers: list[str] = []
        run_script_jsons: list[Path] = []
        dep_files: list[Path] = []

        for f in files:
            _assert_not_link(f, "fingerprint file")
            if not f.is_file():
                continue
            fname = f.name
            file_names.add(fname)
            if any(fname.startswith(pref) for pref in LIB_FINGERPRINT_PRUNE_PREFIXES):
                raise UncacheableCrateError(f"unexpected non-lib unit in {fp_dir}: {fname}")
            if fname.startswith("dep-"):
                dep_files.append(f)
            elif fname.startswith("run-build-script-") and fname.endswith(".json"):
                run_script_jsons.append(f)
            elif fname.startswith("run-build-script-") and not fname.endswith(".timestamp"):
                run_script_markers.append(fname)
            elif (fname.startswith("lib-") or fname.startswith("build-script-")) and not fname.endswith(
                (".json", ".timestamp")
            ):
                compile_markers.append(fname)

        if not compile_markers and not run_script_markers and not run_script_jsons and not dep_files:
            raise UncacheableCrateError(f"empty or unrecognized fingerprint dir: {fp_dir}")

        # Bidirectional companion checks: markers -> (.json + dep-*), dep-* -> (marker + .json),
        # and run-build-script-* <-> run-build-script-*.json.
        for marker in compile_markers:
            if f"{marker}.json" not in file_names:
                raise UncacheableCrateError(f"missing {marker}.json companion in {fp_dir}")
            if f"dep-{marker}" not in file_names:
                raise UncacheableCrateError(f"missing dep-{marker} companion in {fp_dir}")

        for df in dep_files:
            unit_marker = df.name[len("dep-") :]
            if not unit_marker.startswith(("lib-", "build-script-")):
                raise UncacheableCrateError(f"unsupported dep-info unit {df.name!r} in {fp_dir}")
            if unit_marker not in file_names:
                raise UncacheableCrateError(f"orphan dep-info {df.name!r} missing {unit_marker} marker in {fp_dir}")
            if f"{unit_marker}.json" not in file_names:
                raise UncacheableCrateError(
                    f"orphan dep-info {df.name!r} missing {unit_marker}.json companion in {fp_dir}"
                )

        for rmarker in run_script_markers:
            if f"{rmarker}.json" not in file_names:
                raise UncacheableCrateError(f"missing {rmarker}.json companion in {fp_dir}")
        for rjf in run_script_jsons:
            stem_marker = rjf.name[: -len(".json")]
            if stem_marker not in file_names:
                raise UncacheableCrateError(f"missing {stem_marker} marker for {rjf}")

        for f in dep_files:
            for ptype, pstr in parse_cargo_dep_info(f):
                if ptype == 0:
                    classify_path(pkg_root, pstr, allow_dir=False, allow_absent=False)
                elif ptype == 1:
                    classify_path(target_resolved, pstr, allow_dir=False, allow_absent=False)
                else:  # ptype == 2 (WorkspaceRootRelative)
                    classify_path(ws_resolved, pstr, allow_dir=False, allow_absent=False)

        for f in run_script_jsons:
            try:
                jdata = json.loads(f.read_text(encoding="utf-8"))
            except Exception as exc:
                raise UncacheableCrateError(f"corrupt build-script json {f}: {exc}") from exc
            if not isinstance(jdata, dict) or "local" not in jdata or not isinstance(jdata["local"], list):
                raise UncacheableCrateError(f"malformed build-script json schema in {f}")
            for item in jdata["local"]:
                if not isinstance(item, dict) or len(item) != 1:
                    raise UncacheableCrateError(f"unexpected local entry in {f}: {item!r}")
                k, val = next(iter(item.items()))
                if k == "RerunIfChanged":
                    if not isinstance(val, dict) or not isinstance(val.get("paths"), list):
                        raise UncacheableCrateError(f"malformed RerunIfChanged in {f}")
                    for pstr in val["paths"]:
                        if not isinstance(pstr, str):
                            raise UncacheableCrateError(f"non-string RerunIfChanged path in {f}")
                        classify_path(pkg_root, pstr, allow_dir=True, allow_absent=True)
                elif k == "RerunIfEnvChanged":
                    if (
                        not isinstance(val, dict)
                        or not isinstance(val.get("var"), str)
                        or (val.get("val") is not None and not isinstance(val.get("val"), str))
                    ):
                        raise UncacheableCrateError(f"malformed RerunIfEnvChanged in {f}")
                elif k == "Precalculated":
                    if not isinstance(val, str):
                        raise UncacheableCrateError(f"malformed Precalculated in {f}")
                else:
                    raise UncacheableCrateError(f"unsupported build-script local key {k!r} in {f}")

    for prof in iter_profile_dirs(target_dir):
        build_dir = prof / "build"
        if build_dir.is_dir():
            for child in sorted(build_dir.iterdir()):
                if is_cargo_1_101_pkg_dir(child) and child.name in stems:
                    for hash_dir in sorted(child.iterdir()):
                        _assert_not_link(hash_dir, "build hash dir")
                        if hash_dir.is_dir():
                            inspect_fp_dir(hash_dir / "fingerprint")

        fp_root = prof / ".fingerprint"
        if fp_root.is_dir():
            for child in sorted(fp_root.iterdir()):
                _assert_not_link(child, ".fingerprint entry")
                if child.is_dir() and legacy_entry_stem(child.name) in stems:
                    inspect_fp_dir(child)

    return extra_files, extra_dirs, sorted(absent_paths)


EXT_INCLUDE_RE = re.compile(
    r'(?:include_str!|include_bytes!|include!)\s*\(\s*"(/?\.\.(?:/[^"\r\n]+)+)"'
)
EXT_ATTR_PATH_RE = re.compile(r'#\[\s*path\s*=\s*"(\.\.(?:/[^"\r\n]+)+)"\s*\]')
EXT_BINDGEN_PATH_RE = re.compile(r'\bpath\s*:\s*"(\.\.(?:/[^"\r\n]+)+)"')
EXT_BUILD_REL_RE = re.compile(r'"(?:cargo:rerun-if-changed=)?(/?\.\.(?:/[^"\r\n]+)+)"')


def _pkg_has_cacheable_lib_or_build(
    pkg: dict[str, Any] | None, pdir: Path, parsed_toml: dict[str, Any] | None
) -> bool:
    if pkg is not None:
        for tgt in pkg.get("targets", []):
            kinds = set(tgt.get("kind", []))
            if kinds & (SAVE_TARGET_KINDS | {"custom-build"}):
                return True
        return False
    build_disabled = False
    if parsed_toml is not None:
        if "lib" in parsed_toml:
            return True
        pkg_sec = parsed_toml.get("package")
        if isinstance(pkg_sec, dict):
            build_val = pkg_sec.get("build")
            if build_val is False:
                build_disabled = True
            elif build_val is not None:
                return True
    if _path_exists_or_link(pdir / "src" / "lib.rs"):
        return True
    if not build_disabled and _path_exists_or_link(pdir / "build.rs"):
        return True
    return False


def _collect_toml_path_deps(
    manifest_dir: Path,
    parsed_toml: dict[str, Any],
    ws_dep_paths: dict[str, Path],
    *,
    include_dev: bool,
) -> list[Path]:
    found: list[Path] = []
    dep_keys = ("dependencies", "build-dependencies", "dev-dependencies") if include_dev else (
        "dependencies",
        "build-dependencies",
    )
    dep_tables: list[dict[str, Any]] = []
    for key in dep_keys:
        tbl = parsed_toml.get(key)
        if isinstance(tbl, dict):
            dep_tables.append(tbl)
    targets_tbl = parsed_toml.get("target")
    if isinstance(targets_tbl, dict):
        for tspec in targets_tbl.values():
            if not isinstance(tspec, dict):
                continue
            for key in dep_keys:
                tbl = tspec.get(key)
                if isinstance(tbl, dict):
                    dep_tables.append(tbl)
    for tbl in dep_tables:
        for dep_name, dep_val in tbl.items():
            if not isinstance(dep_val, dict):
                continue
            raw_path = dep_val.get("path")
            if isinstance(raw_path, str) and raw_path:
                found.append(Path(os.path.normpath(os.path.join(str(manifest_dir), raw_path))))
            elif dep_val.get("workspace") is True and dep_name in ws_dep_paths:
                found.append(ws_dep_paths[dep_name])
    return found


def _load_workspace_dep_tables(
    workspaces: list[tuple[Path, Path]], repo_root: Path
) -> dict[Path, dict[str, Path]]:
    repo_resolved = repo_root.resolve()
    ws_candidates = sorted(
        {repo_resolved, *(ws_root.resolve() for ws_root, _ in workspaces)},
        key=lambda p: p.as_posix(),
    )
    tables: dict[Path, dict[str, Path]] = {}
    for ws_dir in ws_candidates:
        ws_toml = ws_dir / "Cargo.toml"
        if not _path_exists_or_link(ws_toml) or is_reparse_or_symlink(ws_toml) or not ws_toml.is_file():
            continue
        try:
            ws_parsed = tomllib.loads(ws_toml.read_text(encoding="utf-8"))
        except Exception:
            continue
        wdeps = (ws_parsed.get("workspace") or {}).get("dependencies")
        if isinstance(wdeps, dict):
            dep_map: dict[str, Path] = {}
            for dname, dval in sorted(wdeps.items()):
                if isinstance(dval, dict) and isinstance(dval.get("path"), str) and dval["path"]:
                    dep_map[dname] = Path(
                        os.path.normpath(os.path.join(str(ws_dir), dval["path"]))
                    )
            tables[ws_dir] = dep_map
    return tables


def _owner_workspace_deps(
    pdir: Path, repo_resolved: Path, ws_dep_tables: dict[Path, dict[str, Path]]
) -> dict[str, Path]:
    cur = pdir
    while True:
        if cur in ws_dep_tables:
            return ws_dep_tables[cur]
        if cur == repo_resolved or cur.parent == cur:
            break
        cur = cur.parent
    return ws_dep_tables.get(repo_resolved, {})


def _discover_workspace_lib_dirs(
    workspaces: list[tuple[Path, Path]],
    repo_root: Path,
    vendor_roots: list[Path],
) -> tuple[list[Path], set[str]]:
    """Offline discovery of non-vendor workspace library & build-script crate dirs.

    Follows direct workspace members (including their dev-dependencies) and transitive
    cross-workspace path dependencies (excluding transitive dev-dependencies), checking
    lexical paths for symlinks/junctions before resolving and scoping `[workspace.dependencies]`
    strictly per owning workspace.
    """
    repo_resolved = repo_root.resolve()
    ws_dep_tables = _load_workspace_dep_tables(workspaces, repo_root)

    pkg_by_dir: dict[Path, dict[str, Any]] = {}
    direct_members: set[Path] = set()
    unsafe_rels: set[str] = set()
    queue: deque[tuple[Path, bool]] = deque()

    def _enqueue_lexical(raw_dir: Path, is_direct: bool) -> None:
        lex_dir = Path(os.path.normpath(str(raw_dir)))
        if not lex_dir.is_relative_to(repo_resolved):
            return
        try:
            _assert_no_link_components(repo_resolved, lex_dir)
        except UnsafeTargetPathError:
            unsafe_rels.add(lex_dir.relative_to(repo_resolved).as_posix())
            return
        queue.append((lex_dir, is_direct))

    for ws_root, _ in workspaces:
        try:
            ws_meta = run_cargo_metadata(ws_root, no_deps=True)
        except (OSError, subprocess.CalledProcessError):
            continue
        for p in sorted(ws_meta.get("packages", []), key=lambda x: x.get("manifest_path", "")):
            mpath = Path(p["manifest_path"])
            if vendor_unit_dir(mpath, vendor_roots) is not None:
                continue
            pdir_lex = Path(os.path.normpath(str(mpath.parent)))
            if not pdir_lex.is_relative_to(repo_resolved):
                continue
            try:
                _assert_no_link_components(repo_resolved, pdir_lex)
            except UnsafeTargetPathError:
                unsafe_rels.add(pdir_lex.relative_to(repo_resolved).as_posix())
                continue
            pdir = pdir_lex.resolve()
            if not pdir.is_relative_to(repo_resolved):
                continue
            pkg_by_dir[pdir] = p
            direct_members.add(pdir)
            queue.append((pdir, True))
            for dep in p.get("dependencies", []):
                dpath_raw = dep.get("path")
                if isinstance(dpath_raw, str) and dpath_raw:
                    _enqueue_lexical(Path(dpath_raw), False)

    visited: set[Path] = set()
    lib_dirs: list[Path] = []
    while queue:
        cand_dir, is_direct = queue.popleft()
        if not cand_dir.is_relative_to(repo_resolved):
            continue
        try:
            _assert_no_link_components(repo_resolved, cand_dir)
        except UnsafeTargetPathError:
            unsafe_rels.add(cand_dir.relative_to(repo_resolved).as_posix())
            continue
        if not _path_exists_or_link(cand_dir) or not cand_dir.is_dir():
            continue
        pdir = cand_dir.resolve()
        if not pdir.is_relative_to(repo_resolved):
            continue
        if pdir in visited:
            continue
        visited.add(pdir)
        mpath = pdir / "Cargo.toml"
        if not _path_exists_or_link(mpath):
            continue
        if is_reparse_or_symlink(mpath) or not mpath.is_file():
            unsafe_rels.add(pdir.relative_to(repo_resolved).as_posix())
            continue
        if vendor_unit_dir(mpath, vendor_roots) is not None:
            continue
        parsed_toml: dict[str, Any] | None = None
        try:
            parsed_toml = tomllib.loads(mpath.read_text(encoding="utf-8"))
        except Exception:
            parsed_toml = None
        if parsed_toml is not None:
            owner_ws_deps = _owner_workspace_deps(pdir, repo_resolved, ws_dep_tables)
            for dep_dir in _collect_toml_path_deps(
                pdir, parsed_toml, owner_ws_deps, include_dev=(is_direct or pdir in direct_members)
            ):
                _enqueue_lexical(dep_dir, False)
        if _pkg_has_cacheable_lib_or_build(pkg_by_dir.get(pdir), pdir, parsed_toml):
            lib_dirs.append(pdir)

    sorted_libs = sorted(set(lib_dirs), key=lambda p: p.relative_to(repo_resolved).as_posix())
    return sorted_libs, unsafe_rels


def _collect_external_compile_inputs(
    lib_dirs: list[Path],
    repo_root: Path,
    vendor_roots: list[Path],
) -> tuple[list[Path], list[Path], set[str]]:
    """Discover repo-contained files/dirs outside `lib_dirs`/`vendor_roots` referenced at compile time.

    Scans non-test `.rs` sources in `lib_dirs` for `include_str!`/`include_bytes!`/`include!`,
    `#[path = ...]`, `bindgen!` `path:`, and `build.rs` relative `../` paths so edits to external
    inputs (such as `schemas/**` or embedded docs) rotate `ws_hash` instead of hitting an immutable
    exact cache key.
    """
    repo_resolved = repo_root.resolve()
    vendor_resolved = [v.resolve() for v in vendor_roots if _path_exists_or_link(v) and not is_reparse_or_symlink(v)]
    ext_files: set[Path] = set()
    ext_dirs: set[Path] = set()
    ext_unsafe: set[str] = set()

    def _record_candidate(base: Path, raw_rel: str) -> None:
        cleaned = raw_rel.lstrip("/")
        lex = Path(os.path.normpath(os.path.join(str(base), cleaned)))
        if lex == repo_resolved or not lex.is_relative_to(repo_resolved):
            return
        rel_parts = lex.relative_to(repo_resolved).parts
        if any(_is_git_component(part) for part in rel_parts):
            return
        try:
            _assert_no_link_components(repo_resolved, lex)
        except UnsafeTargetPathError:
            ext_unsafe.add(lex.relative_to(repo_resolved).as_posix())
            return
        if not _path_exists_or_link(lex):
            return
        resolved = lex.resolve()
        if resolved == repo_resolved or not resolved.is_relative_to(repo_resolved):
            return
        if any(resolved == ld or resolved.is_relative_to(ld) for ld in lib_dirs):
            return
        if any(resolved == vr or resolved.is_relative_to(vr) for vr in vendor_resolved):
            return
        st = os.lstat(resolved)
        if stat.S_ISDIR(st.st_mode):
            ext_dirs.add(resolved)
        elif stat.S_ISREG(st.st_mode):
            ext_files.add(resolved)
        else:
            ext_unsafe.add(resolved.relative_to(repo_resolved).as_posix())

    skip_subdirs = {"target", "tests", "examples", "benches"}
    for pdir in lib_dirs:
        if not _path_exists_or_link(pdir) or is_reparse_or_symlink(pdir) or not pdir.is_dir():
            continue
        for dirpath, dirnames, filenames in os.walk(pdir, followlinks=False):
            dp = Path(dirpath)
            kept: list[str] = []
            for d in sorted(dirnames):
                if _is_git_component(d) or d in skip_subdirs:
                    continue
                if not is_reparse_or_symlink(dp / d):
                    kept.append(d)
            dirnames[:] = kept
            for fname in sorted(filenames):
                if not fname.endswith(".rs"):
                    continue
                fpath = dp / fname
                if is_reparse_or_symlink(fpath) or not fpath.is_file():
                    continue
                try:
                    text = fpath.read_text(encoding="utf-8", errors="ignore")
                except OSError:
                    continue
                is_build = fname == "build.rs" and dp == pdir
                for rx, default_base in (
                    (EXT_INCLUDE_RE, dp),
                    (EXT_ATTR_PATH_RE, dp),
                    (EXT_BINDGEN_PATH_RE, pdir),
                ):
                    for m in rx.finditer(text):
                        raw_rel = m.group(1)
                        base = pdir if raw_rel.startswith("/") else default_base
                        _record_candidate(base, raw_rel)
                if is_build:
                    for m in EXT_BUILD_REL_RE.finditer(text):
                        _record_candidate(pdir, m.group(1))

    sorted_files = sorted(ext_files, key=lambda p: p.relative_to(repo_resolved).as_posix())
    sorted_dirs = sorted(ext_dirs, key=lambda p: p.relative_to(repo_resolved).as_posix())
    return sorted_files, sorted_dirs, ext_unsafe


def compute_workspace_lib_hash(
    workspaces: list[tuple[Path, Path]],
    repo_root: Path,
    vendor_roots: list[Path],
    discovered: tuple[list[Path], set[str]] | None = None,
) -> str:
    """Compute Level-4 cache key suffix from workspace library & build-script sources.

    Hashes non-vendor workspace crates (including local cross-workspace path dependencies
    discovered offline) plus repo-contained compile-time external inputs referenced by
    those crates (e.g. `schemas/**`, embedded docs), instead of `HEAD`, so commits touching
    unrelated docs, smoke scenarios, tooling, or other workspaces achieve an exact cache
    hit and skip redundant saves.
    """
    repo_resolved = repo_root.resolve()
    lib_dirs, unsafe_rels = (
        discovered
        if discovered is not None
        else _discover_workspace_lib_dirs(workspaces, repo_root, vendor_roots)
    )

    hasher = hashlib.sha256()
    for rel_u in sorted(unsafe_rels):
        hasher.update(f"WS:{rel_u}:UNSAFE\0".encode("utf-8"))
    for pdir in lib_dirs:
        rel = pdir.relative_to(repo_resolved).as_posix()
        try:
            hasher.update(f"WS:{rel}:{hash_directory_tree(pdir)}\0".encode("utf-8"))
        except (UnsafeVendorTreeError, OSError):
            hasher.update(f"WS:{rel}:UNSAFE\0".encode("utf-8"))

    ext_files, ext_dirs, ext_unsafe = _collect_external_compile_inputs(lib_dirs, repo_root, vendor_roots)
    for rel_u in sorted(ext_unsafe):
        hasher.update(f"EXT:{rel_u}:UNSAFE\0".encode("utf-8"))
    for fpath in ext_files:
        rel = fpath.relative_to(repo_resolved).as_posix()
        try:
            hasher.update(f"EXT_FILE:{rel}:{hash_regular_file(fpath)}\0".encode("utf-8"))
        except (UnsafeVendorTreeError, OSError):
            hasher.update(f"EXT_FILE:{rel}:UNSAFE\0".encode("utf-8"))
    for dpath in ext_dirs:
        rel = dpath.relative_to(repo_resolved).as_posix()
        try:
            hasher.update(f"EXT_DIR:{rel}:{hash_watched_directory_tree(dpath)}\0".encode("utf-8"))
        except (UnsafeVendorTreeError, OSError):
            hasher.update(f"EXT_DIR:{rel}:UNSAFE\0".encode("utf-8"))

    return hasher.hexdigest()[:12]


def classify_workspace(
    ws_root: Path, repo_root: Path, vendor_roots: list[Path], locked: bool = True
) -> dict[str, Any]:
    meta = run_cargo_metadata(ws_root, no_deps=False, locked=locked)
    external: list[dict[str, Any]] = []
    vendor: list[dict[str, Any]] = []
    project: list[dict[str, Any]] = []
    pkg_by_id: dict[str, dict[str, Any]] = {}

    for pkg in meta.get("packages", []):
        pkg_by_id[pkg["id"]] = pkg
        if pkg.get("source") is not None:
            external.append(pkg)
            continue
        mpath = Path(pkg["manifest_path"])
        vdir = vendor_unit_dir(mpath, vendor_roots)
        if vdir is not None:
            pkg_copy = dict(pkg)
            pkg_copy["_vendor_dir"] = vdir
            try:
                rel_v = vdir.relative_to(repo_root.resolve()).as_posix()
            except ValueError:
                rel_v = normalize_rel_posix(vdir, repo_root)
            pkg_copy["_vendor_rel"] = rel_v
            vendor.append(pkg_copy)
        else:
            project.append(pkg)

    rev_deps: dict[str, set[str]] = {}
    resolve = meta.get("resolve") or {}
    for node in resolve.get("nodes", []):
        node_id = node["id"]
        for dep_id in node.get("dependencies", []):
            rev_deps.setdefault(dep_id, set()).add(node_id)

    return {
        "meta": meta,
        "pkg_by_id": pkg_by_id,
        "external": external,
        "vendor": vendor,
        "project": project,
        "rev_deps": rev_deps,
    }


def reverse_dep_closure_pkgs(
    dirty_ids: set[str], rev_deps: dict[str, set[str]], pkg_by_id: dict[str, dict[str, Any]]
) -> list[dict[str, Any]]:
    """Return full package dicts for `dirty_ids` plus every transitive dependent package."""
    visited = set(dirty_ids)
    queue = deque(dirty_ids)
    while queue:
        cur = queue.popleft()
        for parent in rev_deps.get(cur, ()):
            if parent not in visited:
                visited.add(parent)
                queue.append(parent)
    return [pkg_by_id[pid] for pid in sorted(visited) if pid in pkg_by_id]


def _hash_clippy_configs_in_dir(cdir: Path, label_prefix: str, hasher: hashlib._Hash) -> None:
    for cfg_name in (".clippy.toml", "clippy.toml"):
        cfg_path = cdir / cfg_name
        rel_cfg = cfg_name if label_prefix == "." else f"{label_prefix}/{cfg_name}"
        try:
            if not _path_exists_or_link(cfg_path):
                hasher.update(f"CLIPPY_CFG:{rel_cfg}:ABSENT\0".encode("utf-8"))
            elif is_reparse_or_symlink(cfg_path) or not cfg_path.is_file():
                hasher.update(f"CLIPPY_CFG:{rel_cfg}:UNSAFE\0".encode("utf-8"))
            else:
                hasher.update(f"CLIPPY_CFG:{rel_cfg}:PRESENT\0".encode("utf-8"))
                hasher.update(cfg_path.read_bytes())
                hasher.update(b"\0")
        except OSError:
            hasher.update(f"CLIPPY_CFG:{rel_cfg}:UNSAFE\0".encode("utf-8"))


def compute_env_hash(
    workspaces: list[tuple[Path, Path]] | None = None,
    repo_root: Path | None = None,
    vendor_roots: list[Path] | None = None,
    lib_dirs: list[Path] | None = None,
) -> str:
    hasher = hashlib.sha256()
    for cmd in (["rustc", "-vV"], ["cargo", "-V"]):
        out = subprocess.check_output(cmd, text=True, encoding="utf-8")
        hasher.update(out.encode("utf-8"))
        hasher.update(b"\0")
    for k in sorted(os.environ):
        if k in IGNORED_ENV_KEYS:
            continue
        if any(k.startswith(prefix) for prefix in ENV_PREFIXES):
            v = os.environ.get(k, "")
            if v:
                hasher.update(f"{k}={v}\0".encode("utf-8"))
    clippy_conf_dir = os.environ.get("CLIPPY_CONF_DIR", "").strip()
    if clippy_conf_dir:
        cdir_path = Path(clippy_conf_dir)
        try:
            if _path_exists_or_link(cdir_path) and not is_reparse_or_symlink(cdir_path) and cdir_path.is_dir():
                _hash_clippy_configs_in_dir(cdir_path, "$CLIPPY_CONF_DIR", hasher)
            else:
                hasher.update(b"CLIPPY_CONF_DIR:UNSAFE\0")
        except OSError:
            hasher.update(b"CLIPPY_CONF_DIR:UNSAFE\0")
    if repo_root is not None:
        repo_resolved = repo_root.resolve()
        candidate_dirs: set[Path] = {repo_resolved}

        def _add_ancestors(start_dir: Path) -> None:
            cur = start_dir
            while True:
                if cur.is_relative_to(repo_resolved):
                    candidate_dirs.add(cur)
                if cur == repo_resolved or cur.parent == cur:
                    break
                cur = cur.parent

        for ws_root, _ in workspaces or []:
            _add_ancestors(ws_root.resolve())

        discovered_libs = lib_dirs
        if discovered_libs is None and workspaces:
            discovered_libs, _ = _discover_workspace_lib_dirs(
                workspaces, repo_root, vendor_roots or []
            )
        for pdir in discovered_libs or []:
            if pdir.parent != pdir:
                _add_ancestors(pdir.parent.resolve())

        for cdir in sorted(candidate_dirs, key=lambda p: p.relative_to(repo_resolved).as_posix()):
            rel_dir = cdir.relative_to(repo_resolved).as_posix()
            _hash_clippy_configs_in_dir(cdir, rel_dir, hasher)
    return hasher.hexdigest()[:8]


def hash_manifest_normalized(manifest: Path, hasher: hashlib._Hash) -> None:
    raw = manifest.read_text(encoding="utf-8")
    try:
        parsed = tomllib.loads(raw)
    except Exception:
        hasher.update(raw.encode("utf-8"))
        return

    pkg = parsed.get("package")
    if isinstance(pkg, dict) and "version" in pkg:
        pkg["version"] = "0.0.0"

    for section in ("dependencies", "build-dependencies", "dev-dependencies"):
        deps = parsed.get(section)
        if not isinstance(deps, dict):
            continue
        for dep in deps.values():
            if isinstance(dep, dict) and "path" in dep:
                dep["version"] = "0.0.0"
                dep["path"] = ""

    hasher.update(json.dumps(parsed, sort_keys=True).encode("utf-8"))


def hash_lockfile_external(lockfile: Path, hasher: hashlib._Hash) -> None:
    raw = lockfile.read_text(encoding="utf-8")
    try:
        parsed = tomllib.loads(raw)
        pkgs = parsed.get("package")
        if isinstance(pkgs, list):
            ext = [p for p in pkgs if "source" in p or "checksum" in p]
            hasher.update(json.dumps(ext, sort_keys=True).encode("utf-8"))
            return
    except Exception:
        pass
    hasher.update(raw.encode("utf-8"))


def compute_dep_hash(workspaces: list[tuple[Path, Path]], repo_root: Path) -> str:
    hasher = hashlib.sha256()

    # Explicitly include virtual workspace manifests for the selected workspaces (and root
    # `Cargo.toml` since `../crates/*` inherit workspace deps from root `Cargo.toml`).
    static_files = [
        repo_root / "Cargo.toml",
        repo_root / ".cargo" / "config.toml",
        repo_root / "rust-toolchain",
        repo_root / "rust-toolchain.toml",
    ]
    for ws_root, _ in workspaces:
        static_files.extend(
            [
                ws_root / "Cargo.toml",
                ws_root / ".cargo" / "config.toml",
                ws_root / "rust-toolchain",
                ws_root / "rust-toolchain.toml",
            ]
        )

    seen_files: set[Path] = set()
    for p in sorted({f.resolve() for f in static_files if f.is_file()}):
        seen_files.add(p)
        rel = normalize_rel_posix(p, repo_root)
        hasher.update(f"STATIC:{rel}\0".encode("utf-8"))
        if p.name == "Cargo.toml":
            hash_manifest_normalized(p, hasher)
        else:
            hasher.update(p.read_bytes())
        hasher.update(b"\0")

    for ws_root, _ in workspaces:
        lockfile = ws_root / "Cargo.lock"
        if lockfile.is_file():
            rel = normalize_rel_posix(lockfile, repo_root)
            hasher.update(f"LOCK:{rel}\0".encode("utf-8"))
            hash_lockfile_external(lockfile, hasher)
            hasher.update(b"\0")

        ws_meta = run_cargo_metadata(ws_root, no_deps=True)
        member_manifests = sorted(
            {Path(p["manifest_path"]).resolve() for p in ws_meta.get("packages", [])}
        )
        for mp in member_manifests:
            if mp in seen_files or not mp.is_file():
                continue
            rel = normalize_rel_posix(mp, repo_root)
            hasher.update(f"MEMBER:{rel}\0".encode("utf-8"))
            hash_manifest_normalized(mp, hasher)
            hasher.update(b"\0")

    return hasher.hexdigest()[:12]


def compute_vendor_hashes(
    workspaces: list[tuple[Path, Path]], repo_root: Path, vendor_roots: list[Path]
) -> tuple[str, dict[str, str]]:
    """Compute offline content SHA-256 across all configured vendor roots.

    Runs BEFORE `actions/cache/restore`, so it MUST NOT invoke `cargo metadata`
    with dependencies (which would fetch crates.io into an empty `~/.cargo/registry`).
    """
    _ = workspaces
    dir_hashes: dict[str, str] = {}
    repo_resolved = repo_root.resolve()
    seen_roots: list[Path] = []
    for r in vendor_roots:
        if r not in seen_roots and (r.is_dir() or r.is_symlink()):
            seen_roots.append(r)
    for vroot in sorted(seen_roots, key=lambda p: p.as_posix()):
        rel_root = vroot.relative_to(repo_resolved).as_posix() if vroot.is_relative_to(repo_resolved) else vroot.as_posix()
        if is_reparse_or_symlink(vroot):
            dir_hashes[rel_root] = "UNSAFE_ROOT"
            continue
        for child in sorted(vroot.iterdir()):
            if child.name in SKIP_DIR_NAMES:
                continue
            if child.is_dir() or child.is_symlink():
                rel = f"{rel_root}/{child.name}"
                try:
                    dir_hashes[rel] = hash_directory_tree(child)
                except (UnsafeVendorTreeError, OSError) as exc:
                    dir_hashes[rel] = f"UNSAFE:{type(exc).__name__}"

    hasher = hashlib.sha256()
    for rel in sorted(dir_hashes):
        hasher.update(f"{rel}:{dir_hashes[rel]}\0".encode("utf-8"))
    return hasher.hexdigest()[:12], dir_hashes


def iter_profile_dirs(target_dir: Path) -> list[Path]:
    """Find profile directories (`release`, `debug`, `<triple>/release`, etc.).

    Rejects symlinks and Windows junctions on `target_dir`, any profile/target-triple
    directory, and any `build`, `.fingerprint`, or `deps` container before descending.
    """
    if not _path_exists_or_link(target_dir):
        return []
    if is_reparse_or_symlink(target_dir):
        raise UnsafeTargetPathError(f"target directory is symlink/reparse point: {target_dir}")
    if not target_dir.is_dir():
        return []
    profiles: list[Path] = []

    def walk(cur: Path, depth: int) -> None:
        if depth > 2:
            return
        for child in sorted(cur.iterdir()):
            if child.name in ("doc", "tmp", "package", "cargo-timings"):
                continue
            if is_reparse_or_symlink(child):
                raise UnsafeTargetPathError(
                    f"profile/target-triple entry is symlink/reparse point: {child}"
                )
            if not child.is_dir():
                continue
            has_markers = False
            for marker in ("build", ".fingerprint", "deps"):
                mpath = child / marker
                if _path_exists_or_link(mpath):
                    if is_reparse_or_symlink(mpath):
                        raise UnsafeTargetPathError(
                            f"artifact container is symlink/reparse point: {mpath}"
                        )
                    if mpath.is_dir():
                        has_markers = True
            if has_markers:
                profiles.append(child)
            elif depth < 2:
                walk(child, depth + 1)

    walk(target_dir, 0)
    return profiles


def is_cargo_1_101_pkg_dir(entry: Path) -> bool:
    """True if `build/<entry>` follows Cargo's per-package `<hash>/{fingerprint,out}` layout."""
    if is_reparse_or_symlink(entry):
        raise UnsafeTargetPathError(f"build entry is symlink/reparse point: {entry}")
    if not entry.is_dir():
        return False
    found = False
    for sub in sorted(entry.iterdir()):
        if is_reparse_or_symlink(sub):
            raise UnsafeTargetPathError(f"build hash dir is symlink/reparse point: {sub}")
        if sub.is_dir():
            for marker in ("fingerprint", "out"):
                mpath = sub / marker
                if _path_exists_or_link(mpath) and is_reparse_or_symlink(mpath):
                    raise UnsafeTargetPathError(
                        f"build subdir is symlink/reparse point: {mpath}"
                    )
            if (sub / "fingerprint").is_dir() or (sub / "out").is_dir():
                found = True
    return found


def legacy_entry_stem(name: str) -> str:
    """Extract crate/target stem before the trailing `-<hash>` in legacy Cargo target layouts."""
    base = name.split(".", 1)[0]
    if "-" in base:
        return base.rsplit("-", 1)[0]
    return base


def build_pkg_stems(packages: list[dict[str, Any]]) -> tuple[set[str], set[str]]:
    """Build `(pkg_and_target_stems, deps_file_stems)` from Cargo package metadata."""
    names: set[str] = set()
    dep_stems: set[str] = set()
    for p in packages:
        pname = p["name"]
        norm = pname.replace("-", "_")
        names.add(pname)
        names.add(norm)
        dep_stems.add(norm)
        dep_stems.add(f"lib{norm}")
        for t in p.get("targets", []):
            if any(k in SAVE_TARGET_KINDS for k in t.get("kind", [])):
                tname = t["name"].replace("-", "_")
                names.add(tname)
                dep_stems.add(tname)
                dep_stems.add(f"lib{tname}")
    return names, dep_stems


def rmtree_safe(path: Path) -> None:
    if not _path_exists_or_link(path):
        return
    if is_reparse_or_symlink(path):
        if path.is_symlink():
            path.unlink(missing_ok=True)
        else:
            # Windows NTFS directory junction: remove link itself without recursing into referent.
            os.rmdir(path)
        return
    if path.is_file():
        path.unlink(missing_ok=True)
    elif path.is_dir():
        shutil.rmtree(path, ignore_errors=False)


def _assert_not_link(path: Path, label: str) -> None:
    if _path_exists_or_link(path) and is_reparse_or_symlink(path):
        raise UnsafeTargetPathError(f"{label} is symlink/reparse point: {path}")


def remove_packages_from_target(target_dir: Path, packages: list[dict[str, Any]]) -> int:
    """Remove all artifacts for `packages` (including custom `[lib] name` targets) from both layouts."""
    if not packages or not _path_exists_or_link(target_dir):
        return 0
    _assert_not_link(target_dir, "target directory")
    if not target_dir.is_dir():
        return 0
    stems, dep_stems = build_pkg_stems(packages)
    removed = 0

    for prof in iter_profile_dirs(target_dir):
        build_dir = prof / "build"
        _assert_not_link(build_dir, "build directory")
        if build_dir.is_dir():
            for child in list(build_dir.iterdir()):
                if is_reparse_or_symlink(child):
                    raise UnsafeTargetPathError(f"build entry is symlink/reparse point: {child}")
                if is_cargo_1_101_pkg_dir(child):
                    if child.name in stems:
                        rmtree_safe(child)
                        removed += 1
                else:
                    if legacy_entry_stem(child.name) in stems:
                        rmtree_safe(child)
                        removed += 1

        fp_dir = prof / ".fingerprint"
        _assert_not_link(fp_dir, ".fingerprint directory")
        if fp_dir.is_dir():
            for child in list(fp_dir.iterdir()):
                if is_reparse_or_symlink(child):
                    raise UnsafeTargetPathError(
                        f".fingerprint entry is symlink/reparse point: {child}"
                    )
                if legacy_entry_stem(child.name) in stems:
                    rmtree_safe(child)
                    removed += 1

        deps_dir = prof / "deps"
        _assert_not_link(deps_dir, "deps directory")
        if deps_dir.is_dir():
            for child in list(deps_dir.iterdir()):
                if is_reparse_or_symlink(child):
                    raise UnsafeTargetPathError(f"deps entry is symlink/reparse point: {child}")
                if legacy_entry_stem(child.name) in dep_stems:
                    rmtree_safe(child)
                    removed += 1

    return removed


def collect_pkg_artifact_files(target_dir: Path, pkg: dict[str, Any]) -> list[Path]:
    """Collect every retained artifact/fingerprint/OUT_DIR file belonging to `pkg`.

    Fails closed (`UnsafeVendorTreeError`) if any symlink, junction, or non-regular file
    is encountered inside the package's artifact subtree.
    """
    stems, dep_stems = build_pkg_stems([pkg])
    files: list[Path] = []

    def add_tree(root: Path) -> None:
        if is_reparse_or_symlink(root):
            raise UnsafeVendorTreeError(f"symlink/reparse entry in artifact tree: {root}")
        st = os.lstat(root)
        if stat.S_ISREG(st.st_mode):
            files.append(root)
        elif stat.S_ISDIR(st.st_mode):
            for dp, dnames, fnames in os.walk(root, followlinks=False, onerror=_raise_walk_error):
                dpath = Path(dp)
                kept_dirs: list[str] = []
                for dname in sorted(dnames):
                    sub = dpath / dname
                    if is_reparse_or_symlink(sub):
                        raise UnsafeVendorTreeError(f"symlink/junction dir in artifact tree: {sub}")
                    kept_dirs.append(dname)
                dnames[:] = kept_dirs
                for fn in sorted(fnames):
                    fp = dpath / fn
                    if is_reparse_or_symlink(fp):
                        raise UnsafeVendorTreeError(f"symlink/reparse file in artifact tree: {fp}")
                    fst = os.lstat(fp)
                    if not stat.S_ISREG(fst.st_mode):
                        raise UnsafeVendorTreeError(f"non-regular file in artifact tree: {fp}")
                    files.append(fp)
        else:
            raise UnsafeVendorTreeError(f"non-regular entry in artifact tree: {root}")

    for prof in iter_profile_dirs(target_dir):
        build_dir = prof / "build"
        if build_dir.is_dir():
            for child in sorted(build_dir.iterdir()):
                if is_cargo_1_101_pkg_dir(child):
                    if child.name in stems:
                        add_tree(child)
                elif legacy_entry_stem(child.name) in stems:
                    add_tree(child)

        fp_dir = prof / ".fingerprint"
        if fp_dir.is_dir():
            for child in sorted(fp_dir.iterdir()):
                if legacy_entry_stem(child.name) in stems:
                    add_tree(child)

        deps_dir = prof / "deps"
        if deps_dir.is_dir():
            for child in sorted(deps_dir.iterdir()):
                if legacy_entry_stem(child.name) in dep_stems:
                    add_tree(child)

    files.sort(key=lambda p: p.relative_to(target_dir).as_posix())
    return files


def hash_pkg_artifacts(target_dir: Path, pkg: dict[str, Any]) -> str | None:
    """Compute SHA-256 over all retained artifacts, OUT_DIR outputs, and fingerprints of `pkg`."""
    files = collect_pkg_artifact_files(target_dir, pkg)
    if not files:
        return None
    hasher = hashlib.sha256()
    for fp in files:
        rel = fp.relative_to(target_dir).as_posix()
        hasher.update(f"A:{rel}\0".encode("utf-8"))
        with fp.open("rb") as fh:
            while True:
                chunk = fh.read(65536)
                if not chunk:
                    break
                hasher.update(chunk)
        hasher.update(b"\0")
    return hasher.hexdigest()


def find_pkg_fingerprint_min_mtime_ns(target_dir: Path, pkg: dict[str, Any]) -> int | None:
    """Find minimum mtime (in nanoseconds) across all fingerprint files for `pkg`."""
    min_mtime_ns: int | None = None
    stems, _ = build_pkg_stems([pkg])

    for prof in iter_profile_dirs(target_dir):
        build_dir = prof / "build"
        if build_dir.is_dir():
            for child in sorted(build_dir.iterdir()):
                if is_cargo_1_101_pkg_dir(child) and child.name in stems:
                    for hash_dir in sorted(child.iterdir()):
                        _assert_not_link(hash_dir, "build hash dir")
                        fp = hash_dir / "fingerprint"
                        _assert_not_link(fp, "fingerprint directory")
                        if fp.is_dir():
                            for f in fp.iterdir():
                                _assert_not_link(f, "fingerprint file")
                                if f.is_file():
                                    mt_ns = f.stat().st_mtime_ns
                                    if min_mtime_ns is None or mt_ns < min_mtime_ns:
                                        min_mtime_ns = mt_ns

        fp_root = prof / ".fingerprint"
        if fp_root.is_dir():
            for child in fp_root.iterdir():
                _assert_not_link(child, ".fingerprint entry")
                if child.is_dir() and legacy_entry_stem(child.name) in stems:
                    for f in child.iterdir():
                        _assert_not_link(f, ".fingerprint file")
                        if f.is_file():
                            mt_ns = f.stat().st_mtime_ns
                            if min_mtime_ns is None or mt_ns < min_mtime_ns:
                                min_mtime_ns = mt_ns

    return min_mtime_ns


def find_pkg_fingerprint_min_mtime(target_dir: Path, pkg: dict[str, Any]) -> int | None:
    """Find minimum mtime (in whole seconds) across all fingerprint files for `pkg`."""
    min_ns = find_pkg_fingerprint_min_mtime_ns(target_dir, pkg)
    if min_ns is None:
        return None
    return max(1, (min_ns // 1_000_000_000) - 2)


def _iter_pkg_run_build_script_jsons(target_dir: Path, pkg: dict[str, Any]) -> list[Path]:
    """Return all `run-build-script-*.json` fingerprint files belonging to `pkg`."""
    stems, _ = build_pkg_stems([pkg])
    found: list[Path] = []
    for prof in iter_profile_dirs(target_dir):
        build_dir = prof / "build"
        if build_dir.is_dir():
            for child in sorted(build_dir.iterdir()):
                if is_cargo_1_101_pkg_dir(child) and child.name in stems:
                    for hash_dir in sorted(child.iterdir()):
                        _assert_not_link(hash_dir, "build hash dir")
                        fp = hash_dir / "fingerprint"
                        _assert_not_link(fp, "fingerprint directory")
                        if fp.is_dir():
                            for f in sorted(fp.iterdir()):
                                _assert_not_link(f, "fingerprint file")
                                if f.is_file() and f.name.startswith("run-build-script-") and f.name.endswith(".json"):
                                    found.append(f)

        fp_root = prof / ".fingerprint"
        if fp_root.is_dir():
            for child in sorted(fp_root.iterdir()):
                _assert_not_link(child, ".fingerprint entry")
                if child.is_dir() and legacy_entry_stem(child.name) in stems:
                    for f in sorted(child.iterdir()):
                        _assert_not_link(f, ".fingerprint file")
                        if f.is_file() and f.name.startswith("run-build-script-") and f.name.endswith(".json"):
                            found.append(f)
    return found


def _resolve_witness_file(
    pkg_root: Path, rel_str: str, vendor_dir: Path | None = None
) -> Path | None:
    """Validate and resolve a Cargo `Precalculated` relative witness path within the hashed source tree."""
    if _has_windows_drive_or_root_prefix(rel_str):
        return None
    if Path(rel_str).is_absolute() or Path(rel_str).drive or Path(rel_str).root:
        return None
    raw_parts = re.split(r"[/\\]", rel_str)
    if not raw_parts or any(_is_unsafe_path_component(p) for p in raw_parts):
        return None
    pkg_resolved = pkg_root.resolve()
    cand_lex = pkg_resolved
    for part in raw_parts:
        cand_lex = cand_lex / part
        if _path_exists_or_link(cand_lex) and is_reparse_or_symlink(cand_lex):
            return None
    if not cand_lex.is_relative_to(pkg_resolved) or cand_lex == pkg_resolved:
        return None
    rel_pkg_parts = cand_lex.relative_to(pkg_resolved).parts
    if any(_is_unsafe_path_component(p) for p in rel_pkg_parts) or rel_pkg_parts[0] == "target":
        return None
    if vendor_dir is not None:
        vroot = vendor_dir.resolve()
        if not cand_lex.is_relative_to(vroot) or cand_lex == vroot:
            return None
        cur = vroot
        for dname in cand_lex.relative_to(vroot).parts[:-1]:
            if _is_unsafe_path_component(dname) or _should_skip_vendor_dir(cur, vroot, dname):
                return None
            cur = cur / dname
    _assert_no_link_components(pkg_resolved, cand_lex)
    if not _path_exists_or_link(cand_lex) or is_reparse_or_symlink(cand_lex):
        return None
    try:
        resolved = cand_lex.resolve()
        if not resolved.is_relative_to(pkg_resolved) or resolved == pkg_resolved:
            return None
        if any(_is_unsafe_path_component(p) for p in resolved.relative_to(pkg_resolved).parts):
            return None
    except OSError:
        return None
    st = os.lstat(cand_lex)
    if not stat.S_ISREG(st.st_mode):
        return None
    return cand_lex


def find_pkg_precalculated_witness(target_dir: Path, pkg: dict[str, Any]) -> dict[str, Any] | None:
    """Extract Cargo's `Precalculated` max-mtime witness for build scripts without `rerun-if-changed`.

    When a path package's `build.rs` emits no `cargo:rerun-if-changed=...`, Cargo records
    `{"Precalculated": "<secs>.<nanos>s (<rel_path>)"}` in `run-build-script-*.json` and
    checks it for exact equality on the next build. Recording the witness file's exact
    nanosecond mtime lets `cmd_restore` reproduce the identical fingerprint after verifying
    full source and artifact SHA-256 digests.
    """
    manifest_raw = pkg.get("manifest_path")
    if not manifest_raw:
        return None
    pkg_root = Path(manifest_raw).parent
    rel_candidates: set[str] = set()
    for jf in _iter_pkg_run_build_script_jsons(target_dir, pkg):
        try:
            data = json.loads(jf.read_text(encoding="utf-8"))
        except Exception:
            continue
        for item in data.get("local", []):
            if isinstance(item, dict) and isinstance(item.get("Precalculated"), str):
                m = PRECALC_RE.match(item["Precalculated"])
                if m:
                    rel_candidates.add(m.group(1).replace("\\", "/"))
    if len(rel_candidates) != 1:
        return None
    rel = next(iter(rel_candidates))
    witness_file = _resolve_witness_file(pkg_root, rel, vendor_dir=pkg.get("_vendor_dir"))
    if witness_file is None:
        return None
    return {"rel": rel, "mtime_ns": os.lstat(witness_file).st_mtime_ns}


def set_dir_mtime(root_dir: Path, mtime_sec: int, skip_build_dirs: bool = True) -> int:
    count = 0
    root_resolved = root_dir.resolve()
    dirs_to_touch: list[Path] = []
    for dirpath, dirnames, filenames in os.walk(
        root_resolved, followlinks=False, onerror=_raise_walk_error
    ):
        dp = Path(dirpath)
        dirs_to_touch.append(dp)
        kept_dirs: list[str] = []
        for d in dirnames:
            if _is_git_component(d):
                continue
            if skip_build_dirs and _should_skip_vendor_dir(dp, root_resolved, d):
                continue
            if not is_reparse_or_symlink(dp / d):
                kept_dirs.append(d)
        dirnames[:] = kept_dirs
        for fname in filenames:
            fpath = dp / fname
            if not is_reparse_or_symlink(fpath) and fpath.is_file():
                os.utime(fpath, (mtime_sec, mtime_sec))
                count += 1
    # Also backdate directories bottom-up so `cargo:rerun-if-changed=<dir>` entries
    # (e.g. `engine/nvf-coop/features`) do not retain fresh checkout mtimes.
    for dp in reversed(dirs_to_touch):
        if not is_reparse_or_symlink(dp) and dp.is_dir():
            os.utime(dp, (mtime_sec, mtime_sec))
    return count


def clean_target_dir(
    target_dir: Path,
    keep_pkgs: list[dict[str, Any]],
    lib_only_pkgs: list[dict[str, Any]] | None = None,
    exclude_stems: set[str] | None = None,
) -> tuple[int, int]:
    """Prune non-retained artifacts from `target_dir`. Returns `(kept_dirs, removed_entries)`.

    For `keep_pkgs` (external + eligible vendor crates), all compiled units are retained.
    For `lib_only_pkgs` (eligible workspace crates in v3 mode), only library and build-script
    units are retained; test, binary, example, and bench executables are pruned, and legacy
    `deps/` retention is strictly bound to positively identified retained fingerprint hashes.
    Any stem in `exclude_stems` or colliding between `keep_pkgs` and `lib_only_pkgs` is
    conservatively pruned from both sets so ambiguous ownership never retains binaries.
    """
    if not _path_exists_or_link(target_dir):
        return (0, 0)
    _assert_not_link(target_dir, "target directory")
    if not target_dir.is_dir():
        return (0, 0)
    keep_names, keep_deps = build_pkg_stems(keep_pkgs)
    lib_names, lib_deps = build_pkg_stems(lib_only_pkgs or [])
    ambiguous_names = (keep_names & lib_names) | set(exclude_stems or ())
    ambiguous_deps = (keep_deps & lib_deps) | {
        s for raw in ambiguous_names for s in (raw, raw.replace("-", "_"), f"lib{raw.replace('-', '_')}")
    }
    keep_names -= ambiguous_names
    keep_deps -= ambiguous_deps
    lib_names -= ambiguous_names
    removed = 0
    kept = 0

    # Validate all profile/container directories up front before deleting anything.
    profiles = iter_profile_dirs(target_dir)

    for child in list(target_dir.iterdir()):
        if child.name == MANIFEST_NAME:
            _assert_not_link(child, "manifest path")
            continue
        if is_reparse_or_symlink(child):
            raise UnsafeTargetPathError(f"target child is symlink/reparse point: {child}")
        if child.is_file() and child.name != "CACHEDIR.TAG":
            rmtree_safe(child)
            removed += 1
        elif child.is_dir() and child.name in ("doc", "tmp", "package", "cargo-timings"):
            rmtree_safe(child)
            removed += 1

    for prof in profiles:
        for child in list(prof.iterdir()):
            if is_reparse_or_symlink(child):
                raise UnsafeTargetPathError(f"profile child is symlink/reparse point: {child}")
            if child.name not in ("build", ".fingerprint", "deps"):
                rmtree_safe(child)
                removed += 1

        # Process `.fingerprint/` BEFORE `deps/` so legacy `deps/` retention binds strictly
        # to positively identified retained library/build-script fingerprint hashes.
        retained_lib_units: set[tuple[str, str, str]] = set()
        fp_dir = prof / ".fingerprint"
        _assert_not_link(fp_dir, ".fingerprint directory")
        if fp_dir.is_dir():
            for child in list(fp_dir.iterdir()):
                if is_reparse_or_symlink(child):
                    raise UnsafeTargetPathError(
                        f".fingerprint entry is symlink/reparse point: {child}"
                    )
                stem = legacy_entry_stem(child.name)
                if stem in keep_names:
                    kept += 1
                elif stem in lib_names and is_cacheable_lib_fingerprint_dir(child):
                    units = _extract_legacy_retained_lib_units(child)
                    if units or any(
                        f.is_file() and f.name.startswith("run-build-script-")
                        for f in child.iterdir()
                    ):
                        retained_lib_units.update(units)
                        kept += 1
                    else:
                        rmtree_safe(child)
                        removed += 1
                else:
                    rmtree_safe(child)
                    removed += 1

        build_dir = prof / "build"
        _assert_not_link(build_dir, "build directory")
        if build_dir.is_dir():
            for child in list(build_dir.iterdir()):
                if is_reparse_or_symlink(child):
                    raise UnsafeTargetPathError(f"build entry is symlink/reparse point: {child}")
                if is_cargo_1_101_pkg_dir(child):
                    if child.name in keep_names:
                        kept += 1
                    elif child.name in lib_names:
                        pkg_kept = 0
                        for hash_dir in list(child.iterdir()):
                            if is_cacheable_lib_hash_dir(hash_dir):
                                pkg_kept += 1
                            else:
                                rmtree_safe(hash_dir)
                                removed += 1
                        if pkg_kept > 0:
                            kept += 1
                        else:
                            rmtree_safe(child)
                            removed += 1
                    else:
                        rmtree_safe(child)
                        removed += 1
                else:
                    stem = legacy_entry_stem(child.name)
                    if stem in keep_names or stem in lib_names:
                        kept += 1
                    else:
                        rmtree_safe(child)
                        removed += 1

        deps_dir = prof / "deps"
        _assert_not_link(deps_dir, "deps directory")
        if deps_dir.is_dir():
            for child in list(deps_dir.iterdir()):
                if is_reparse_or_symlink(child):
                    raise UnsafeTargetPathError(f"deps entry is symlink/reparse point: {child}")
                stem = legacy_entry_stem(child.name)
                if stem in keep_deps:
                    kept += 1
                elif retained_lib_units and is_cacheable_lib_deps_file(child, retained_lib_units):
                    kept += 1
                else:
                    rmtree_safe(child)
                    removed += 1

    return (kept, removed)


def clean_cargo_home(external_pkgs: list[dict[str, Any]]) -> None:
    """Prune stale registry entries from CARGO_HOME while rejecting symlink/junction traversal."""
    chome_raw = _cargo_home_raw()
    if not _path_exists_or_link(chome_raw):
        return
    if is_reparse_or_symlink(chome_raw):
        raise UnsafeTargetPathError(f"CARGO_HOME is symlink/reparse point: {chome_raw}")
    chome = chome_raw.resolve()
    registry = chome / "registry"
    if not _path_exists_or_link(registry):
        return
    if is_reparse_or_symlink(registry):
        raise UnsafeTargetPathError(f"CARGO_HOME/registry is symlink/reparse point: {registry}")
    if not registry.is_dir() or not registry.resolve().is_relative_to(chome):
        raise UnsafeTargetPathError(f"CARGO_HOME/registry escapes CARGO_HOME: {registry}")

    crate_files = {f"{p['name']}-{p['version']}.crate" for p in external_pkgs}
    sys_dirs = {
        f"{p['name']}-{p['version']}"
        for p in external_pkgs
        if p["name"].endswith("-sys")
    }

    reg_src = registry / "src"
    if _path_exists_or_link(reg_src):
        if is_reparse_or_symlink(reg_src):
            raise UnsafeTargetPathError(f"registry/src is symlink/reparse point: {reg_src}")
        if reg_src.is_dir():
            reg_src_resolved = reg_src.resolve()
            if not reg_src_resolved.is_relative_to(chome):
                raise UnsafeTargetPathError(f"registry/src escapes CARGO_HOME: {reg_src}")
            for idx_dir in sorted(reg_src.iterdir()):
                if is_reparse_or_symlink(idx_dir):
                    raise UnsafeTargetPathError(f"registry/src index is symlink/reparse point: {idx_dir}")
                if not idx_dir.is_dir():
                    continue
                if not idx_dir.resolve().is_relative_to(reg_src_resolved):
                    raise UnsafeTargetPathError(f"registry/src index escapes registry/src: {idx_dir}")
                for pkg_dir in list(idx_dir.iterdir()):
                    if is_reparse_or_symlink(pkg_dir):
                        raise UnsafeTargetPathError(f"registry/src entry is symlink/reparse point: {pkg_dir}")
                    if pkg_dir.is_dir() and pkg_dir.name not in sys_dirs:
                        rmtree_safe(pkg_dir)

    reg_cache = registry / "cache"
    if _path_exists_or_link(reg_cache):
        if is_reparse_or_symlink(reg_cache):
            raise UnsafeTargetPathError(f"registry/cache is symlink/reparse point: {reg_cache}")
        if reg_cache.is_dir():
            reg_cache_resolved = reg_cache.resolve()
            if not reg_cache_resolved.is_relative_to(chome):
                raise UnsafeTargetPathError(f"registry/cache escapes CARGO_HOME: {reg_cache}")
            for idx_dir in sorted(reg_cache.iterdir()):
                if is_reparse_or_symlink(idx_dir):
                    raise UnsafeTargetPathError(f"registry/cache index is symlink/reparse point: {idx_dir}")
                if not idx_dir.is_dir():
                    continue
                if not idx_dir.resolve().is_relative_to(reg_cache_resolved):
                    raise UnsafeTargetPathError(f"registry/cache index escapes registry/cache: {idx_dir}")
                for crate_file in list(idx_dir.iterdir()):
                    if is_reparse_or_symlink(crate_file):
                        raise UnsafeTargetPathError(
                            f"registry/cache entry is symlink/reparse point: {crate_file}"
                        )
                    if crate_file.is_file() and crate_file.name not in crate_files:
                        crate_file.unlink(missing_ok=True)


def dir_size_bytes(path: Path) -> int:
    if not path.exists():
        return 0
    total = 0
    for dirpath, _, filenames in os.walk(path):
        for fname in filenames:
            try:
                total += os.path.getsize(os.path.join(dirpath, fname))
            except OSError:
                pass
    return total


def write_github_outputs(outputs: dict[str, str]) -> None:
    gh_out = os.environ.get("GITHUB_OUTPUT")
    if not gh_out:
        print(json.dumps(outputs, indent=2))
        return
    with open(gh_out, "a", encoding="utf-8", newline="\n") as fh:
        for k, v in outputs.items():
            if "\n" in v or "\r" in v:
                delim = "__NVF_EOF__"
                fh.write(f"{k}<<{delim}\n{v}\n{delim}\n")
            else:
                fh.write(f"{k}={v}\n")


def write_github_env(env_vars: dict[str, str]) -> None:
    gh_env = os.environ.get("GITHUB_ENV")
    if not gh_env:
        return
    with open(gh_env, "a", encoding="utf-8", newline="\n") as fh:
        for k, v in env_vars.items():
            if "\n" in v or "\r" in v:
                delim = "__NVF_EOF__"
                fh.write(f"{k}<<{delim}\n{v}\n{delim}\n")
            else:
                fh.write(f"{k}={v}\n")


def cmd_keys(args: argparse.Namespace) -> int:
    repo_root = Path(args.repo_root).resolve()
    workspaces = parse_workspaces(args.workspaces, repo_root)
    vendor_roots = parse_vendor_roots(args.vendor_roots, repo_root)
    cache_ws_libs = bool(getattr(args, "cache_workspace_libs", False))

    os_tag = platform.system()
    arch_tag = platform.machine()
    if args.job is not None and args.job != "":
        job_tag = args.job
    else:
        env_job = os.environ.get("GITHUB_JOB")
        job_tag = env_job if env_job not in (None, "") else "job"
    if not JOB_TAG_RE.fullmatch(job_tag):
        print(
            f"[rust-dep-cache] ERROR: invalid cache job identifier {job_tag!r} "
            "(must match ^[A-Za-z0-9][A-Za-z0-9._-]*$)",
            file=sys.stderr,
        )
        return 2
    discovered_libs = _discover_workspace_lib_dirs(workspaces, repo_root, vendor_roots)
    env_hash = compute_env_hash(
        workspaces, repo_root, vendor_roots=vendor_roots, lib_dirs=discovered_libs[0]
    )
    dep_hash = compute_dep_hash(workspaces, repo_root)
    vendor_hash, _ = compute_vendor_hashes(workspaces, repo_root, vendor_roots)

    fmt_ver = CACHE_FORMAT_VERSION if cache_ws_libs else f"{CACHE_FORMAT_VERSION}v"
    compat_prefix = f"{fmt_ver}-dep-{job_tag}-{os_tag}-{arch_tag}-{env_hash}"
    if cache_ws_libs:
        ws_hash = compute_workspace_lib_hash(
            workspaces, repo_root, vendor_roots, discovered=discovered_libs
        )
        primary_key = f"{compat_prefix}-{dep_hash}-{vendor_hash}-{ws_hash}"
        restore_keys = (
            f"{compat_prefix}-{dep_hash}-{vendor_hash}-\n"
            f"{compat_prefix}-{dep_hash}-\n"
            f"{compat_prefix}-"
        )
    else:
        ws_hash = ""
        primary_key = f"{compat_prefix}-{dep_hash}-{vendor_hash}"
        restore_keys = f"{compat_prefix}-{dep_hash}-\n{compat_prefix}-"

    chome = cargo_home()
    paths = [str(chome / "registry"), str(chome / "git")]
    for _, tgt in workspaces:
        paths.append(str(tgt))

    print(f"[rust-dep-cache] key={primary_key}")
    print(f"[rust-dep-cache] restore_prefix={restore_keys.splitlines()[0]}")
    outputs = {
        "key": primary_key,
        "restore-keys": restore_keys,
        "cache-paths": "\n".join(paths),
        "compat-prefix": compat_prefix,
        "dep-hash": dep_hash,
        "vendor-hash": vendor_hash,
    }
    if ws_hash:
        outputs["workspace-hash"] = ws_hash
    write_github_outputs(outputs)
    write_github_env(
        {
            "NVF_DEP_CACHE_KEY": primary_key,
            "NVF_DEP_CACHE_DEP_HASH": dep_hash,
            "NVF_DEP_CACHE_VENDOR_HASH": vendor_hash,
        }
    )
    return 0


def assert_safe_target_for_mutation(ws_root: Path, target_dir: Path, repo_root: Path) -> None:
    """Re-verify target containment and link safety immediately before any destructive operation."""
    repo_resolved = repo_root.resolve()
    ws_resolved = ws_root.resolve()
    if not ws_resolved.is_relative_to(repo_resolved):
        raise UnsafeTargetPathError(f"workspace escapes repo root: {ws_resolved}")
    if (
        target_dir != ws_resolved / "target"
        or target_dir == ws_resolved
        or target_dir == repo_resolved
        or not target_dir.is_relative_to(ws_resolved)
        or ws_resolved.is_relative_to(target_dir)
        or repo_resolved.is_relative_to(target_dir)
    ):
        raise UnsafeTargetPathError(f"refusing to mutate unsafe target path: {target_dir}")
    _assert_no_link_components(ws_resolved, target_dir)
    if _path_exists_or_link(target_dir / "Cargo.toml") or _path_exists_or_link(target_dir / ".git"):
        raise UnsafeTargetPathError(
            f"refusing to mutate target containing Cargo.toml or .git: {target_dir}"
        )


def _supports_fd_rmtree() -> bool:
    return (
        os.name != "nt"
        and hasattr(os, "O_NOFOLLOW")
        and os.open in os.supports_dir_fd
        and os.stat in os.supports_dir_fd
        and os.stat in os.supports_follow_symlinks
        and os.listdir in os.supports_fd
        and os.unlink in os.supports_dir_fd
        and os.rmdir in os.supports_dir_fd
    )


def _rmtree_entry_fd(parent_fd: int, name: str, *, is_root: bool = False) -> None:
    try:
        st = os.stat(name, dir_fd=parent_fd, follow_symlinks=False)
    except FileNotFoundError:
        return
    if is_reparse_or_symlink_stat(st):
        if is_root:
            raise UnsafeTargetPathError(f"root target substituted with symlink: {name}")
        try:
            os.unlink(name, dir_fd=parent_fd)
        except FileNotFoundError:
            pass
        return
    if not stat.S_ISDIR(st.st_mode):
        try:
            os.unlink(name, dir_fd=parent_fd)
        except FileNotFoundError:
            pass
        return
    flags = os.O_RDONLY | os.O_NOFOLLOW | getattr(os, "O_DIRECTORY", 0)
    try:
        child_fd = os.open(name, flags, dir_fd=parent_fd)
    except FileNotFoundError:
        return
    try:
        fst = os.fstat(child_fd)
        if not stat.S_ISDIR(fst.st_mode) or not os.path.samestat(st, fst):
            raise UnsafeTargetPathError(f"directory substituted during deletion: {name}")
        for child_name in os.listdir(child_fd):
            _rmtree_entry_fd(child_fd, child_name, is_root=False)
    finally:
        os.close(child_fd)
    try:
        cur_st = os.stat(name, dir_fd=parent_fd, follow_symlinks=False)
    except FileNotFoundError:
        return
    if is_reparse_or_symlink_stat(cur_st) or not os.path.samestat(st, cur_st):
        raise UnsafeTargetPathError(f"directory substituted before rmdir: {name}")
    try:
        os.rmdir(name, dir_fd=parent_fd)
    except FileNotFoundError:
        pass


def _rmtree_no_follow_fd(path: Path) -> None:
    parent_flags = os.O_RDONLY | getattr(os, "O_DIRECTORY", 0)
    parent_fd = os.open(str(path.parent), parent_flags)
    try:
        _rmtree_entry_fd(parent_fd, path.name, is_root=True)
    finally:
        os.close(parent_fd)


def _win32_long_path(path: Path) -> str:
    s = os.path.abspath(str(path))
    if s.startswith("\\\\?\\"):
        return s
    if s.startswith("\\\\"):
        return "\\\\?\\UNC\\" + s[2:]
    return "\\\\?\\" + s


_WIN32_RMTREE_API: tuple[Any, Any, Any, int] | None = None


def _get_win32_rmtree_api() -> tuple[Any, Any, Any, int]:
    global _WIN32_RMTREE_API
    if _WIN32_RMTREE_API is not None:
        return _WIN32_RMTREE_API
    import ctypes
    import ctypes.wintypes as wt

    k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    k32.CreateFileW.argtypes = [
        wt.LPCWSTR,
        wt.DWORD,
        wt.DWORD,
        wt.LPVOID,
        wt.DWORD,
        wt.DWORD,
        wt.HANDLE,
    ]
    k32.CreateFileW.restype = wt.HANDLE
    k32.CloseHandle.argtypes = [wt.HANDLE]
    k32.CloseHandle.restype = wt.BOOL
    k32.GetFileInformationByHandleEx.argtypes = [wt.HANDLE, ctypes.c_int, wt.LPVOID, wt.DWORD]
    k32.GetFileInformationByHandleEx.restype = wt.BOOL
    k32.SetFileInformationByHandle.argtypes = [wt.HANDLE, ctypes.c_int, wt.LPVOID, wt.DWORD]
    k32.SetFileInformationByHandle.restype = wt.BOOL

    class _FileBasicInfo(ctypes.Structure):
        _fields_ = [
            ("CreationTime", ctypes.c_longlong),
            ("LastAccessTime", ctypes.c_longlong),
            ("LastWriteTime", ctypes.c_longlong),
            ("ChangeTime", ctypes.c_longlong),
            ("FileAttributes", wt.DWORD),
        ]

    class _FileDispositionInfo(ctypes.Structure):
        _fields_ = [("DeleteFile", wt.BOOLEAN)]

    invalid_handle = wt.HANDLE(-1).value
    _WIN32_RMTREE_API = (k32, _FileBasicInfo, _FileDispositionInfo, invalid_handle)
    return _WIN32_RMTREE_API


def _rmtree_no_follow_win(path: Path, *, is_root: bool = True) -> None:
    """Windows handle-locked deletion that prevents directory substitution during traversal.

    Opens each entry with `FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS` and
    OMITS `FILE_SHARE_DELETE`: while a directory handle is open, the Windows kernel forbids
    renaming, deleting, or replacing that directory with a symlink or junction. Read-only
    attributes and deletion are applied directly to the open handle via
    `SetFileInformationByHandle`, eliminating pathname check-to-use gaps.
    """
    import ctypes

    k32, FileBasicInfo, FileDispositionInfo, invalid_handle = _get_win32_rmtree_api()
    DELETE = 0x00010000
    FILE_READ_ATTRIBUTES = 0x0080
    FILE_WRITE_ATTRIBUTES = 0x0100
    FILE_SHARE_READ = 0x00000001
    FILE_SHARE_WRITE = 0x00000002
    OPEN_EXISTING = 3
    FILE_FLAG_BACKUP_SEMANTICS = 0x02000000
    FILE_FLAG_OPEN_REPARSE_POINT = 0x00200000
    FILE_ATTRIBUTE_READONLY = 0x00000001
    FILE_ATTRIBUTE_DIRECTORY = 0x00000010
    FILE_ATTRIBUTE_NORMAL = 0x00000080
    FILE_ATTRIBUTE_REPARSE_POINT = 0x00000400
    FILE_BASIC_INFO_CLASS = 0
    FILE_DISPOSITION_INFO_CLASS = 4
    ERROR_FILE_NOT_FOUND = 2
    ERROR_PATH_NOT_FOUND = 3

    win_path = _win32_long_path(path)
    handle = k32.CreateFileW(
        win_path,
        DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES,
        FILE_SHARE_READ | FILE_SHARE_WRITE,
        None,
        OPEN_EXISTING,
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
        None,
    )
    if handle == invalid_handle:
        err = ctypes.get_last_error()
        if err in (ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND):
            return
        raise ctypes.WinError(err)

    try:
        info = FileBasicInfo()
        if not k32.GetFileInformationByHandleEx(
            handle, FILE_BASIC_INFO_CLASS, ctypes.byref(info), ctypes.sizeof(info)
        ):
            raise ctypes.WinError(ctypes.get_last_error())
        attrs = info.FileAttributes
        is_reparse = bool(attrs & FILE_ATTRIBUTE_REPARSE_POINT)
        is_dir = bool(attrs & FILE_ATTRIBUTE_DIRECTORY)
        if is_reparse and is_root:
            raise UnsafeTargetPathError(f"root target substituted with reparse point: {path}")
        if is_dir and not is_reparse:
            # Handle stays open without FILE_SHARE_DELETE for the entire child traversal,
            # preventing concurrent rename/substitution of this directory.
            with os.scandir(win_path) as it:
                child_names = [entry.name for entry in it]
            for child_name in child_names:
                _rmtree_no_follow_win(path / child_name, is_root=False)
        if attrs & FILE_ATTRIBUTE_READONLY:
            cleared = FileBasicInfo(
                0, 0, 0, 0, (attrs & ~FILE_ATTRIBUTE_READONLY) or FILE_ATTRIBUTE_NORMAL
            )
            if not k32.SetFileInformationByHandle(
                handle, FILE_BASIC_INFO_CLASS, ctypes.byref(cleared), ctypes.sizeof(cleared)
            ):
                raise ctypes.WinError(ctypes.get_last_error())
        disp = FileDispositionInfo(1)
        if not k32.SetFileInformationByHandle(
            handle, FILE_DISPOSITION_INFO_CLASS, ctypes.byref(disp), ctypes.sizeof(disp)
        ):
            raise ctypes.WinError(ctypes.get_last_error())
    finally:
        k32.CloseHandle(handle)


def rmtree_no_follow(path: Path) -> None:
    """Recursively remove `path` without ever following symlinks or Windows NTFS junctions.

    Uses descriptor-relative `O_NOFOLLOW` operations on POSIX and handle-locked
    (`CreateFileW` without `FILE_SHARE_DELETE` + `SetFileInformationByHandle`) deletion on
    Windows; fails closed if neither safe mechanism is supported.
    """
    if not _path_exists_or_link(path):
        return
    if os.name == "nt":
        _rmtree_no_follow_win(path, is_root=True)
    elif _supports_fd_rmtree():
        _rmtree_no_follow_fd(path)
    else:
        raise UnsafeTargetPathError(
            f"platform lacks safe descriptor-relative symlink-resistant deletion for {path}"
        )


def _emit_exact_hit_warning() -> None:
    print(
        "::warning::[rust-dep-cache] Exact Actions cache hit failed validation "
        "(cache-valid=false). Because Actions cache keys are immutable, bump "
        "CACHE_FORMAT_VERSION in .github/scripts/rust_dep_cache.py to rotate out "
        "of the stale archive."
    )


def _discard_restored_target(ws_root: Path, target_dir: Path, repo_root: Path, reason: str) -> None:
    """Safely discard a validated restored target directory so CI can continue without cache."""
    assert_safe_target_for_mutation(ws_root, target_dir, repo_root)
    rmtree_no_follow(target_dir)
    print(
        f"::warning::[rust-dep-cache] {reason}; "
        f"removed restored {target_dir} to continue without cache"
    )


def _pkg_dir_and_rel(pkg: dict[str, Any], repo_root: Path) -> tuple[Path, str]:
    if "_vendor_dir" in pkg and "_vendor_rel" in pkg:
        return pkg["_vendor_dir"], pkg["_vendor_rel"]
    pdir = Path(pkg["manifest_path"]).parent
    try:
        rel = pdir.resolve().relative_to(repo_root.resolve()).as_posix()
    except ValueError:
        rel = normalize_rel_posix(pdir, repo_root)
    return pdir, rel


def _parse_min_save_interval_hours(raw: Any) -> float:
    """Parse a non-negative finite save interval in hours (empty string defaults to 12h)."""
    if raw is None or (isinstance(raw, str) and raw.strip() == ""):
        return float(DEFAULT_MIN_SAVE_INTERVAL_HOURS)
    if isinstance(raw, bool):
        raise argparse.ArgumentTypeError(f"invalid min-save-interval-hours: {raw!r}")
    try:
        val = float(raw)
    except (TypeError, ValueError) as exc:
        raise argparse.ArgumentTypeError(f"invalid min-save-interval-hours: {raw!r}") from exc
    if not math.isfinite(val) or val < 0:
        raise argparse.ArgumentTypeError(f"min-save-interval-hours must be finite and >= 0: {raw!r}")
    return val


def cmd_restore(args: argparse.Namespace) -> int:
    # Phase 1: destructive-path authorization. Fails closed (without deleting anything) if
    # workspace/target config is invalid, escapes the repo, traverses a link, or cannot be
    # verified safe (e.g. target/.git or target/Cargo.toml check denied).
    repo_root = Path(args.repo_root).resolve()
    workspaces = parse_workspaces(args.workspaces, repo_root)
    for ws_root, target_dir in workspaces:
        assert_safe_target_for_mutation(ws_root, target_dir, repo_root)

    exact_cache_hit = str(getattr(args, "cache_hit", "") or "").strip().lower() == "true"
    cache_ws_libs = bool(getattr(args, "cache_workspace_libs", False))
    expected_dep_hash = str(getattr(args, "dep_hash", "") or "").strip()
    expected_vendor_hash = str(getattr(args, "vendor_hash", "") or "").strip()
    cache_key = str(getattr(args, "key", "") or "").strip()
    min_save_interval_hours = _parse_min_save_interval_hours(
        getattr(args, "min_save_interval_hours", DEFAULT_MIN_SAVE_INTERVAL_HOURS)
    )
    min_save_interval_sec = int(round(min_save_interval_hours * 3600))
    now_sec = int(time.time())

    force_save_reasons: list[str] = []
    ws_invalidated_pkgs: set[str] = set()
    max_cache_age_sec: int | None = None

    def _finish(valid: bool, exit_code: int) -> int:
        if exact_cache_hit and not valid:
            _emit_exact_hit_warning()
        if exit_code != 0 or exact_cache_hit:
            save_rec = False
        elif force_save_reasons:
            save_rec = True
            print(
                f"[rust-dep-cache] save-recommended=true "
                f"({', '.join(sorted(set(force_save_reasons)))})"
            )
        elif cache_ws_libs:
            save_rec = False
            age_note = (
                f"{max(0, max_cache_age_sec) / 3600:.1f}h"
                if max_cache_age_sec is not None
                else "unknown"
            )
            print(
                f"[rust-dep-cache] warm cache within save interval "
                f"(age={age_note} < {min_save_interval_hours:g}h, "
                f"{len(ws_invalidated_pkgs)} workspace lib(s) invalidated, "
                f"deps+vendor unchanged) -> save-recommended=false"
            )
        else:
            save_rec = True
        write_github_outputs(
            {
                "cache-valid": "true" if valid else "false",
                "save-recommended": "true" if save_rec else "false",
            }
        )
        if cache_key:
            write_github_env(
                {
                    "NVF_DEP_CACHE_SAVE_RECOMMENDED_KEY": cache_key,
                    "NVF_DEP_CACHE_SAVE_RECOMMENDED": "true" if save_rec else "false",
                }
            )
        return exit_code

    def _discard_all_targets(reason: str) -> bool:
        for ws_root, target_dir in workspaces:
            try:
                if _path_exists_or_link(target_dir):
                    _discard_restored_target(ws_root, target_dir, repo_root, reason)
            except Exception as rm_exc:
                print(
                    f"::error::[rust-dep-cache] {reason} and "
                    f"removing {target_dir} also failed ({rm_exc}); stopping to avoid stale build"
                )
                return False
        return True

    # Phase 2: cache processing. Any unexpected fault discards restored target(s) safely and
    # lets the job continue cleanly without cache; stop (exit 1) ONLY if target removal fails.
    try:
        vendor_roots = parse_vendor_roots(args.vendor_roots, repo_root)
    except Exception as exc:
        force_save_reasons.append("restore-fault")
        if not _discard_all_targets(f"vendor-root validation failed ({exc})"):
            return _finish(False, 1)
        return _finish(False, 0)

    # Track minimum safe mtime per shared directory/file across ALL workspaces
    # (e.g. `windows-clippy` builds `. -> target` and `engine -> target` sharing `vendor/rapier3d`
    # and `crates/fnv-*`; setting a newer mtime would invalidate the first workspace's fingerprint).
    # `dir_consumers[dir]` records `(owner_id, mt, skip_build_dirs)` so nested directories and
    # `Precalculated` witnesses obey every enclosing consumer's strictest timestamp boundary.
    dir_consumers: dict[Path, list[tuple[str, int, bool]]] = {}
    file_consumers: dict[Path, list[tuple[str, int]]] = {}
    witness_requests: dict[Path, list[tuple[str, int]]] = {}
    all_valid = True

    def record_dir_consumer(dpath: Path, owner_id: str, mt: int, skip_build_dirs: bool = True) -> None:
        key = dpath.resolve()
        dir_consumers.setdefault(key, []).append((owner_id, mt, skip_build_dirs))

    def record_file_consumer(fpath: Path, owner_id: str, mt: int) -> None:
        key = fpath.resolve()
        file_consumers.setdefault(key, []).append((owner_id, mt))

    for ws_root, target_dir in workspaces:
        try:
            assert_safe_target_for_mutation(ws_root, target_dir, repo_root)
            if not _path_exists_or_link(target_dir):
                print(f"[rust-dep-cache] cold target dir (no restore needed): {target_dir}")
                force_save_reasons.append("cold-target")
                all_valid = False
                continue
            if not target_dir.is_dir():
                raise ValueError(f"restored target path is not a directory: {target_dir}")

            info = classify_workspace(ws_root, repo_root, vendor_roots, locked=True)
            vendor_pkgs = info["vendor"]
            project_pkgs = info["project"]
            manifest_path = target_dir / MANIFEST_NAME
            _assert_not_link(manifest_path, "manifest path")

            manifest_crates: dict[str, Any] | None = None
            manifest_unbuilt: set[str] = set()
            manifest_uncacheable: set[str] = set()
            manifest_ws_libs: bool | None = None
            manifest_dep_hash: str | None = None
            manifest_vendor_hash: str | None = None
            manifest_saved_at: int | None = None
            if _path_exists_or_link(manifest_path):
                if not manifest_path.is_file():
                    raise ValueError(f"manifest path is not a regular file: {manifest_path}")
                loaded = json.loads(manifest_path.read_text(encoding="utf-8"))
                if not (
                    isinstance(loaded, dict)
                    and loaded.get("version") == MANIFEST_VERSION
                    and isinstance(loaded.get("cache_workspace_libs"), bool)
                    and isinstance(loaded.get("crates"), dict)
                    and isinstance(loaded.get("unbuilt", []), list)
                    and all(isinstance(u, str) for u in loaded.get("unbuilt", []))
                    and isinstance(loaded.get("uncacheable", []), list)
                    and all(isinstance(u, str) for u in loaded.get("uncacheable", []))
                ):
                    raise ValueError(f"invalid manifest schema or version in {manifest_path}")
                manifest_crates = loaded["crates"]
                manifest_unbuilt = set(loaded.get("unbuilt", []))
                manifest_uncacheable = set(loaded.get("uncacheable", []))
                manifest_ws_libs = loaded["cache_workspace_libs"]
                if isinstance(loaded.get("dep_hash"), str):
                    manifest_dep_hash = loaded["dep_hash"]
                if isinstance(loaded.get("vendor_hash"), str):
                    manifest_vendor_hash = loaded["vendor_hash"]
                raw_saved_at = loaded.get("saved_at")
                if (
                    isinstance(raw_saved_at, int)
                    and not isinstance(raw_saved_at, bool)
                    and raw_saved_at > 0
                ):
                    manifest_saved_at = raw_saved_at

            if manifest_crates is None or manifest_ws_libs is None:
                # Intentional missing-manifest fallback (e.g. older/unmanifested cache):
                # conservatively invalidate vendor + project packages and their reverse dependencies.
                force_save_reasons.append("missing-manifest")
                dirty_ids = {p["id"] for p in vendor_pkgs + project_pkgs}
                if dirty_ids:
                    to_wipe = reverse_dep_closure_pkgs(dirty_ids, info["rev_deps"], info["pkg_by_id"])
                    removed = remove_packages_from_target(target_dir, to_wipe)
                    print(
                        f"[rust-dep-cache] missing manifest in {target_dir}; "
                        f"conservatively invalidated {len(to_wipe)} pkg(s) ({removed} entries)"
                    )
                all_valid = False
                continue

            if expected_dep_hash and manifest_dep_hash != expected_dep_hash:
                force_save_reasons.append("dep-hash-changed")
            if expected_vendor_hash and manifest_vendor_hash != expected_vendor_hash:
                force_save_reasons.append("vendor-hash-changed")
            if cache_ws_libs:
                if min_save_interval_sec <= 0:
                    force_save_reasons.append("save-interval-0h")
                elif manifest_saved_at is None:
                    force_save_reasons.append("missing-saved-at")
                else:
                    age_sec = now_sec - manifest_saved_at
                    max_cache_age_sec = (
                        age_sec
                        if max_cache_age_sec is None
                        else max(max_cache_age_sec, age_sec)
                    )
                    if age_sec < -MAX_CLOCK_SKEW_SEC:
                        force_save_reasons.append("clock-skew")
                    elif age_sec >= min_save_interval_sec:
                        force_save_reasons.append(
                            f"cache-age({age_sec / 3600:.1f}h>={min_save_interval_hours:g}h)"
                        )

            dirty_ids = set()
            misses: list[str] = []

            # Fail closed on ANY mode disagreement between manifest and caller (either direction!),
            # and when vendor-only mode is active verify no stray project artifacts contradict it.
            mode_mismatch = manifest_ws_libs != cache_ws_libs
            if mode_mismatch:
                force_save_reasons.append("mode-mismatch")
                for ppkg in project_pkgs:
                    dirty_ids.add(ppkg["id"])
                misses.append(f"mode-mismatch(manifest={manifest_ws_libs},caller={cache_ws_libs})")
            elif not cache_ws_libs:
                for ppkg in project_pkgs:
                    stray = collect_pkg_artifact_files(target_dir, ppkg)
                    if stray or find_pkg_fingerprint_min_mtime(target_dir, ppkg) is not None:
                        dirty_ids.add(ppkg["id"])
                        misses.append(f"{ppkg['name']}(unexpected-workspace-artifacts)")

            validate_ws = cache_ws_libs and manifest_ws_libs
            tracked_pkgs: list[tuple[str, dict[str, Any]]] = [("vendor", p) for p in vendor_pkgs]
            if validate_ws:
                tracked_pkgs.extend(("workspace", p) for p in project_pkgs)

            dir_hashes: dict[Path, str] = {}
            by_dir: dict[Path, list[tuple[str, dict[str, Any], str]]] = {}
            for kind, pkg in tracked_pkgs:
                pdir, prel = _pkg_dir_and_rel(pkg, repo_root)
                if pdir not in dir_hashes:
                    dir_hashes[pdir] = hash_directory_tree(pdir)
                by_dir.setdefault(pdir, []).append((kind, pkg, prel))

            extra_file_cache: dict[str, str | None] = {}
            extra_dir_cache: dict[str, str | None] = {}

            vendor_hits: list[str] = []
            ws_hits: list[str] = []
            skipped_unbuilt: list[str] = []
            skipped_uncacheable: list[str] = []

            for pdir, items_in_dir in sorted(by_dir.items(), key=lambda x: str(x[0])):
                cur_sha = dir_hashes[pdir]
                dir_mtimes: list[tuple[str, int]] = []
                dir_extra_files: list[tuple[Path, str, int]] = []
                dir_extra_dirs: list[tuple[Path, str, int]] = []
                dir_witnesses: list[tuple[Path, str, int]] = []
                dir_ok = True
                verified_in_dir: list[tuple[str, dict[str, Any]]] = []

                for kind, pkg, prel in items_in_dir:
                    name = pkg["name"]
                    owner_id = f"{target_dir}::{pkg['id']}"
                    if (name in manifest_unbuilt or name in manifest_uncacheable) and name not in manifest_crates:
                        stray_files = collect_pkg_artifact_files(target_dir, pkg)
                        stray_fp = find_pkg_fingerprint_min_mtime(target_dir, pkg)
                        if stray_files or stray_fp is not None:
                            dir_ok = False
                            misses.append(f"{name}(unexpected-artifacts)")
                        else:
                            if name in manifest_uncacheable:
                                skipped_uncacheable.append(name)
                            else:
                                skipped_unbuilt.append(name)
                        continue

                    entry = manifest_crates.get(name)
                    if not isinstance(entry, dict):
                        dir_ok = False
                        misses.append(f"{name}(not-in-manifest)")
                        continue
                    if entry.get("kind") != kind:
                        dir_ok = False
                        misses.append(f"{name}(kind-mismatch)")
                        continue
                    if entry.get("rel_dir") != prel or entry.get("sha256") != cur_sha:
                        dir_ok = False
                        misses.append(f"{name}(source-changed)")
                        continue

                    pkg_extra_file_paths: list[Path] = []
                    pkg_extra_dir_paths: list[Path] = []

                    if kind == "workspace":
                        # Require explicit complete external dependency inventories (never default missing keys to empty).
                        if (
                            "extra_files" not in entry
                            or "extra_dirs" not in entry
                            or "absent_paths" not in entry
                            or not isinstance(entry["extra_files"], dict)
                            or not isinstance(entry["extra_dirs"], dict)
                            or not isinstance(entry["absent_paths"], list)
                        ):
                            dir_ok = False
                            misses.append(f"{name}(missing-extra-inventory)")
                            continue

                        entry_extra_files = entry["extra_files"]
                        entry_extra_dirs = entry["extra_dirs"]
                        entry_absent = entry["absent_paths"]
                        extra_ok = True

                        for rel_f, exp_sha in entry_extra_files.items():
                            if not isinstance(rel_f, str) or not isinstance(exp_sha, str):
                                extra_ok = False
                                break
                            fpath = _resolve_repo_rel_path(repo_root, rel_f)
                            if fpath is None:
                                extra_ok = False
                                break
                            if rel_f not in extra_file_cache:
                                try:
                                    extra_file_cache[rel_f] = hash_regular_file(fpath)
                                except (FileNotFoundError, IsADirectoryError, NotADirectoryError):
                                    extra_file_cache[rel_f] = None
                            if extra_file_cache[rel_f] != exp_sha:
                                extra_ok = False
                                break
                            pkg_extra_file_paths.append(fpath)

                        if extra_ok:
                            for rel_d, exp_sha in entry_extra_dirs.items():
                                if not isinstance(rel_d, str) or not isinstance(exp_sha, str):
                                    extra_ok = False
                                    break
                                dpath = _resolve_repo_rel_path(repo_root, rel_d)
                                if dpath is None:
                                    extra_ok = False
                                    break
                                if rel_d not in extra_dir_cache:
                                    try:
                                        extra_dir_cache[rel_d] = hash_watched_directory_tree(dpath)
                                    except (FileNotFoundError, IsADirectoryError, NotADirectoryError):
                                        extra_dir_cache[rel_d] = None
                                if extra_dir_cache[rel_d] != exp_sha:
                                    extra_ok = False
                                    break
                                pkg_extra_dir_paths.append(dpath)

                        if extra_ok:
                            for rel_a in entry_absent:
                                if not isinstance(rel_a, str):
                                    extra_ok = False
                                    break
                                apath = _resolve_repo_rel_path(repo_root, rel_a)
                                if apath is None or _path_exists_or_link(apath):
                                    extra_ok = False
                                    break

                        if not extra_ok:
                            dir_ok = False
                            misses.append(f"{name}(extra-dep-changed)")
                            continue

                    saved_mt = entry.get("mtime_sec")
                    saved_art_sha = entry.get("artifacts_sha256")
                    fp_mt_ns = find_pkg_fingerprint_min_mtime_ns(target_dir, pkg)
                    fp_mt = max(1, (fp_mt_ns // 1_000_000_000) - 2) if fp_mt_ns is not None else None
                    cur_art_sha = hash_pkg_artifacts(target_dir, pkg)
                    if (
                        not isinstance(saved_mt, int)
                        or saved_mt <= 0
                        or not isinstance(saved_art_sha, str)
                        or fp_mt is None
                        or fp_mt_ns is None
                        or cur_art_sha is None
                    ):
                        dir_ok = False
                        misses.append(f"{name}(artifacts-missing)")
                        continue
                    if cur_art_sha != saved_art_sha:
                        dir_ok = False
                        misses.append(f"{name}(artifacts-corrupt)")
                        continue

                    if kind == "workspace":
                        # Re-verify completeness of the manifest's external dep inventory directly
                        # against the retained fingerprints so omitted deps can never bypass validation.
                        try:
                            cur_ex_f, cur_ex_d, cur_abs = collect_pkg_external_deps(
                                target_dir, pkg, ws_root, repo_root
                            )
                        except UncacheableCrateError:
                            dir_ok = False
                            misses.append(f"{name}(fingerprint-dep-invalid)")
                            continue
                        if (
                            cur_ex_f != entry["extra_files"]
                            or cur_ex_d != entry["extra_dirs"]
                            or cur_abs != entry["absent_paths"]
                        ):
                            dir_ok = False
                            misses.append(f"{name}(extra-inventory-mismatch)")
                            continue

                    cand_mt = min(saved_mt, fp_mt)
                    pw = entry.get("precalc_witness")
                    if isinstance(pw, dict):
                        pw_rel = pw.get("rel")
                        pw_ns = pw.get("mtime_ns")
                        if (
                            isinstance(pw_rel, str)
                            and isinstance(pw_ns, int)
                            and pw_ns > 0
                            and pw_ns <= fp_mt_ns
                            and pkg.get("manifest_path")
                        ):
                            wfile = _resolve_witness_file(
                                Path(pkg["manifest_path"]).parent, pw_rel, vendor_dir=pdir
                            )
                            if wfile is not None:
                                cand_mt = min(cand_mt, max(1, (pw_ns // 1_000_000_000) - 2))
                                dir_witnesses.append((wfile, owner_id, pw_ns))
                    dir_mtimes.append((owner_id, cand_mt))
                    for fp in pkg_extra_file_paths:
                        dir_extra_files.append((fp, owner_id, cand_mt))
                    for dp in pkg_extra_dir_paths:
                        dir_extra_dirs.append((dp, owner_id, cand_mt))
                    verified_in_dir.append((kind, pkg))

                if dir_ok:
                    if dir_mtimes:
                        safe_mt = min(mt for _, mt in dir_mtimes)
                        for owner_id, mt in dir_mtimes:
                            record_dir_consumer(pdir, owner_id, min(safe_mt, mt), skip_build_dirs=True)
                        for fp, owner_id, mt in dir_extra_files:
                            record_file_consumer(fp, owner_id, min(safe_mt, mt))
                        for dp, owner_id, mt in dir_extra_dirs:
                            record_dir_consumer(dp, owner_id, min(safe_mt, mt), skip_build_dirs=False)
                        for kind, pkg in verified_in_dir:
                            tag = f"{pkg['name']}(@{safe_mt})"
                            if kind == "vendor":
                                vendor_hits.append(tag)
                            else:
                                ws_hits.append(tag)
                        for wfile, owner_id, pw_ns in dir_witnesses:
                            witness_requests.setdefault(wfile.resolve(), []).append((owner_id, pw_ns))
                else:
                    for _, pkg, _ in items_in_dir:
                        dirty_ids.add(pkg["id"])

            if dirty_ids:
                vendor_id_set = {p["id"] for p in vendor_pkgs}
                project_id_set = {p["id"] for p in project_pkgs}
                if dirty_ids & vendor_id_set:
                    force_save_reasons.append("vendor-invalidated")
                to_wipe = reverse_dep_closure_pkgs(dirty_ids, info["rev_deps"], info["pkg_by_id"])
                for p in to_wipe:
                    if p["id"] in project_id_set:
                        ws_invalidated_pkgs.add(f"{ws_root}::{p['id']}")
                removed = remove_packages_from_target(target_dir, to_wipe)
                manifest_path.unlink(missing_ok=True)
                all_valid = False
                ws_note = f", {len(ws_hits)} workspace-lib hit(s)" if validate_ws else ""
                print(
                    f"[rust-dep-cache] {target_dir}: {len(vendor_hits)} vendor hit(s){ws_note}, "
                    f"{len(misses)} miss(es) [{', '.join(misses)}] -> invalidated "
                    f"{len(to_wipe)} pkg(s) ({removed} entries). "
                    f"(If an exact Actions cache key is persistently rejected, bump CACHE_FORMAT_VERSION.)"
                )
            else:
                notes: list[str] = []
                if validate_ws:
                    notes.append(f"{len(ws_hits)} workspace-lib hit(s)")
                if skipped_unbuilt:
                    notes.append(f"{len(skipped_unbuilt)} unbuilt-for-job")
                if skipped_uncacheable:
                    notes.append(f"{len(skipped_uncacheable)} uncacheable")
                extra_note = f" ({', '.join(notes)})" if notes else ""
                print(
                    f"[rust-dep-cache] {target_dir}: ALL {len(vendor_hits)} built vendor crate(s) "
                    f"source+artifact verified HIT{extra_note}"
                )
        except Exception as exc:
            # A cache is only an optimization: on restore errors, safely discard the restored
            # target directory (without following links) and let the job build cleanly from
            # scratch. Stop with a non-zero exit ONLY if removing target_dir itself fails.
            force_save_reasons.append("restore-fault")
            try:
                _discard_restored_target(
                    ws_root, target_dir, repo_root, f"restore failed in {ws_root} ({exc})"
                )
            except Exception as rm_exc:
                print(
                    f"::error::[rust-dep-cache] restore failed in {ws_root} ({exc}) and "
                    f"removing {target_dir} also failed ({rm_exc}); stopping to avoid stale build"
                )
                return _finish(False, 1)
            all_valid = False
            continue

    try:
        # Compute effective minimum mtime across ALL enclosing directory requests so a nested
        # child directory can NEVER override a stricter parent consumer's timestamp boundary.
        raw_dir_min: dict[Path, int] = {
            d: min(mt for _, mt, _ in reqs) for d, reqs in dir_consumers.items()
        }
        dir_skip_flags: dict[Path, bool] = {
            # If ANY consumer watches this directory as an `extra_dir`, do not skip `target/` inside it.
            d: all(skip for _, _, skip in reqs)
            for d, reqs in dir_consumers.items()
        }
        eff_dir_mtimes: dict[Path, int] = {}
        for d in raw_dir_min:
            eff_dir_mtimes[d] = min(
                mt for anc, mt in raw_dir_min.items() if d == anc or d.is_relative_to(anc)
            )

        # Apply directory mtimes shallowest-to-deepest so child directories receive min(parent, child).
        for vdir in sorted(eff_dir_mtimes, key=lambda p: (len(p.parts), str(p))):
            set_dir_mtime(vdir, eff_dir_mtimes[vdir], skip_build_dirs=dir_skip_flags[vdir])

        for fpath in sorted(file_consumers, key=str):
            eff_mt = min(mt for _, mt in file_consumers[fpath])
            for dpath, d_mt in eff_dir_mtimes.items():
                if fpath.is_relative_to(dpath):
                    eff_mt = min(eff_mt, d_mt)
            if fpath.is_file() and not is_reparse_or_symlink(fpath):
                os.utime(fpath, (eff_mt, eff_mt))

        for wfile, wreqs in sorted(witness_requests.items(), key=lambda x: str(x[0])):
            unique_ns = {ns for _, ns in wreqs}
            if len(unique_ns) != 1:
                continue
            w_ns = next(iter(unique_ns))
            witness_owners = {oid for oid, _ in wreqs}
            # Only restore the witness if it does NOT violate any OTHER consumer's freshness boundary.
            conflict = False
            for dpath, reqs in dir_consumers.items():
                if wfile.is_relative_to(dpath):
                    for oid, mt, _ in reqs:
                        if oid not in witness_owners and mt * 1_000_000_000 < w_ns:
                            conflict = True
                            break
                if conflict:
                    break
            if not conflict:
                for oid, mt in file_consumers.get(wfile, []):
                    if oid not in witness_owners and mt * 1_000_000_000 < w_ns:
                        conflict = True
                        break
            if not conflict and wfile.is_file() and not is_reparse_or_symlink(wfile):
                os.utime(wfile, ns=(w_ns, w_ns))
    except Exception as exc:
        # Timestamp normalization failed after validation; discard restored targets so Cargo
        # builds cleanly from scratch, stopping ONLY if target removal itself fails.
        force_save_reasons.append("restore-fault")
        if not _discard_all_targets(f"timestamp normalization failed ({exc})"):
            return _finish(False, 1)
        all_valid = False

    return _finish(all_valid, 0)


def cmd_prune(args: argparse.Namespace) -> int:
    """Prune non-retained artifacts and write content-validated manifest.

    Always fails safely on validation, metadata, or filesystem errors (emitting
    `cacheable=false` and exiting 0) so optional cache maintenance never fails an
    otherwise successful CI job and never uploads a partially pruned target.
    """
    cache_ws_libs = bool(getattr(args, "cache_workspace_libs", False))
    try:
        repo_root = Path(args.repo_root).resolve()
        workspaces = parse_workspaces(args.workspaces, repo_root)
        vendor_roots = parse_vendor_roots(args.vendor_roots, repo_root)
    except (UnsafeTargetPathError, UnsafeVendorTreeError, OSError, ValueError) as exc:
        print(f"[rust-dep-cache] WARNING: unsafe/unreadable workspace config ({exc}); skipping cache save")
        write_github_outputs({"cacheable": "false"})
        return 0

    all_external: list[dict[str, Any]] = []
    processed_targets = 0

    for ws_root, target_dir in workspaces:
        try:
            assert_safe_target_for_mutation(ws_root, target_dir, repo_root)
            if not target_dir.is_dir():
                continue

            info = classify_workspace(ws_root, repo_root, vendor_roots, locked=True)
            external_pkgs = info["external"]
            vendor_pkgs = info["vendor"]
            project_pkgs = info["project"]

            # Accumulate ALL source, dependency-discovery, and artifact rejections by package ID
            # so transitive reverse-dependency closures are always pruned before writing manifest.
            dir_hashes: dict[Path, str | None] = {}
            unsafe_vendor_ids: set[str] = set()
            eligible_vendor: list[dict[str, Any]] = []
            skipped_unsafe: list[str] = []
            for vpkg in vendor_pkgs:
                vdir: Path = vpkg["_vendor_dir"]
                if vdir not in dir_hashes:
                    try:
                        dir_hashes[vdir] = hash_directory_tree(vdir)
                    except (UnsafeVendorTreeError, OSError):
                        dir_hashes[vdir] = None
                if dir_hashes[vdir] is not None:
                    eligible_vendor.append(vpkg)
                else:
                    unsafe_vendor_ids.add(vpkg["id"])
                    skipped_unsafe.append(vpkg["name"])

            uncacheable_ids: set[str] = set()
            manifest_uncacheable: set[str] = set()
            eligible_workspace: list[dict[str, Any]] = []
            # Detect stem collisions BOTH across workspace vs external/vendor AND between
            # distinct workspace packages (e.g. `maker` vs `reader` declaring `[lib] name = "maker"`).
            stem_owners: dict[str, set[str]] = {}
            for p in external_pkgs + eligible_vendor + project_pkgs:
                pid = p.get("id") or f"{p['name']}@{p.get('version', '')}"
                p_stems, _ = build_pkg_stems([p])
                for s in p_stems:
                    stem_owners.setdefault(s, set()).add(pid)
            project_ids = {p.get("id") or f"{p['name']}@{p.get('version', '')}" for p in project_pkgs}
            colliding_stems = {
                s
                for s, owners in stem_owners.items()
                if len(owners) > 1 and (owners & project_ids)
            }

            # Conservatively drop colliding external/vendor stems as well as colliding workspace crates
            # so ambiguous artifact ownership can NEVER retain workspace binaries under full-keep rules.
            if colliding_stems:
                for vpkg in list(eligible_vendor):
                    v_stems, _ = build_pkg_stems([vpkg])
                    if v_stems & colliding_stems:
                        unsafe_vendor_ids.add(vpkg["id"])
                        skipped_unsafe.append(vpkg["name"])
                eligible_vendor = [p for p in eligible_vendor if p["id"] not in unsafe_vendor_ids]

            if cache_ws_libs:
                # Any project crate depending on an unsafe/colliding vendor crate must also be excluded.
                if unsafe_vendor_ids:
                    for p in reverse_dep_closure_pkgs(unsafe_vendor_ids, info["rev_deps"], info["pkg_by_id"]):
                        if p["id"] not in unsafe_vendor_ids:
                            uncacheable_ids.add(p["id"])
                for ppkg in project_pkgs:
                    p_stems, _ = build_pkg_stems([ppkg])
                    if p_stems & colliding_stems:
                        uncacheable_ids.add(ppkg["id"])
                        continue
                    pdir, _ = _pkg_dir_and_rel(ppkg, repo_root)
                    if pdir not in dir_hashes:
                        try:
                            dir_hashes[pdir] = hash_directory_tree(pdir)
                        except (UnsafeVendorTreeError, OSError):
                            dir_hashes[pdir] = None
                    if dir_hashes[pdir] is None:
                        uncacheable_ids.add(ppkg["id"])

                if uncacheable_ids:
                    for p in reverse_dep_closure_pkgs(uncacheable_ids, info["rev_deps"], info["pkg_by_id"]):
                        uncacheable_ids.add(p["id"])
                        manifest_uncacheable.add(p["name"])
                eligible_workspace = [p for p in project_pkgs if p["id"] not in uncacheable_ids]

            keep_pkgs = [
                p for p in (external_pkgs + eligible_vendor) if not (build_pkg_stems([p])[0] & colliding_stems)
            ]
            kept, removed = clean_target_dir(
                target_dir,
                keep_pkgs,
                lib_only_pkgs=eligible_workspace if cache_ws_libs else None,
                exclude_stems=colliding_stems,
            )

            # Fixed-point pass: validate retained vendor artifacts, workspace artifacts, and
            # external dependencies, pruning transitive reverse closures whenever ANY vendor
            # or workspace package is rejected late (including partial vendor artifact states).
            ws_extra_deps: dict[str, tuple[dict[str, str], dict[str, str], list[str]]] = {}
            manifest_crates: dict[str, dict[str, Any]] = {}
            manifest_unbuilt: list[str] = []

            while True:
                late_drop_ids: set[str] = set()
                ws_extra_deps.clear()
                manifest_crates.clear()
                manifest_unbuilt.clear()

                for vpkg in list(eligible_vendor):
                    name = vpkg["name"]
                    vdir = vpkg["_vendor_dir"]
                    try:
                        fp_mt = find_pkg_fingerprint_min_mtime(target_dir, vpkg)
                        art_files = collect_pkg_artifact_files(target_dir, vpkg)
                        art_sha = hash_pkg_artifacts(target_dir, vpkg) if art_files else None
                    except (UnsafeVendorTreeError, UnsafeTargetPathError, OSError):
                        late_drop_ids.add(vpkg["id"])
                        skipped_unsafe.append(name)
                        continue
                    if fp_mt is not None and art_sha is not None:
                        entry: dict[str, Any] = {
                            "kind": "vendor",
                            "rel_dir": vpkg["_vendor_rel"],
                            "sha256": dir_hashes[vdir],
                            "artifacts_sha256": art_sha,
                            "mtime_sec": fp_mt,
                        }
                        witness = find_pkg_precalculated_witness(target_dir, vpkg)
                        if witness is not None:
                            entry["precalc_witness"] = witness
                        manifest_crates[name] = entry
                    elif fp_mt is None and not art_files:
                        manifest_unbuilt.append(name)
                    else:
                        # Partial vendor artifact/fingerprint state: drop via transitive reverse closure (M2).
                        late_drop_ids.add(vpkg["id"])
                        skipped_unsafe.append(name)

                if cache_ws_libs:
                    for ppkg in list(eligible_workspace):
                        name = ppkg["name"]
                        pdir, prel = _pkg_dir_and_rel(ppkg, repo_root)
                        try:
                            fp_mt = find_pkg_fingerprint_min_mtime(target_dir, ppkg)
                            art_files = collect_pkg_artifact_files(target_dir, ppkg)
                            art_sha = hash_pkg_artifacts(target_dir, ppkg) if art_files else None
                        except (UnsafeVendorTreeError, UnsafeTargetPathError, OSError):
                            late_drop_ids.add(ppkg["id"])
                            continue
                        if fp_mt is None and not art_files:
                            manifest_unbuilt.append(name)
                            continue
                        if fp_mt is None or art_sha is None:
                            # Partial artifact/fingerprint state: drop via reverse closure.
                            late_drop_ids.add(ppkg["id"])
                            continue
                        try:
                            ex_f, ex_d, ab_p = collect_pkg_external_deps(
                                target_dir,
                                ppkg,
                                ws_root,
                                repo_root,
                            )
                        except (
                            UncacheableCrateError,
                            UnsafeVendorTreeError,
                            UnsafeTargetPathError,
                            OSError,
                        ):
                            late_drop_ids.add(ppkg["id"])
                            continue
                        ws_extra_deps[name] = (ex_f, ex_d, ab_p)
                        entry = {
                            "kind": "workspace",
                            "rel_dir": prel,
                            "sha256": dir_hashes[pdir],
                            "artifacts_sha256": art_sha,
                            "mtime_sec": fp_mt,
                            "extra_files": ex_f,
                            "extra_dirs": ex_d,
                            "absent_paths": ab_p,
                        }
                        witness = find_pkg_precalculated_witness(target_dir, ppkg)
                        if witness is not None:
                            entry["precalc_witness"] = witness
                        manifest_crates[name] = entry

                if not late_drop_ids:
                    break

                to_drop = reverse_dep_closure_pkgs(late_drop_ids, info["rev_deps"], info["pkg_by_id"])
                remove_packages_from_target(target_dir, to_drop)
                dropped_ids = {p["id"] for p in to_drop}
                eligible_vendor = [p for p in eligible_vendor if p["id"] not in dropped_ids]
                if cache_ws_libs:
                    for p in to_drop:
                        if any(pp["id"] == p["id"] for pp in project_pkgs):
                            uncacheable_ids.add(p["id"])
                            manifest_uncacheable.add(p["name"])
                    eligible_workspace = [p for p in eligible_workspace if p["id"] not in dropped_ids]

            manifest_path = target_dir / MANIFEST_NAME
            _assert_not_link(manifest_path, "manifest path")
            manifest_doc: dict[str, Any] = {
                "version": MANIFEST_VERSION,
                "cache_workspace_libs": cache_ws_libs,
                "saved_at": int(time.time()),
                "crates": manifest_crates,
                "unbuilt": sorted(set(manifest_unbuilt)),
            }
            prune_dep_hash = str(getattr(args, "dep_hash", "") or "").strip()
            prune_vendor_hash = str(getattr(args, "vendor_hash", "") or "").strip()
            if prune_dep_hash:
                manifest_doc["dep_hash"] = prune_dep_hash
            if prune_vendor_hash:
                manifest_doc["vendor_hash"] = prune_vendor_hash
            if manifest_uncacheable:
                manifest_doc["uncacheable"] = sorted(manifest_uncacheable)
            manifest_path.write_text(
                json.dumps(manifest_doc, indent=2, sort_keys=True) + "\n",
                encoding="utf-8",
            )
            all_external.extend(external_pkgs)
            processed_targets += 1
            size_mb = dir_size_bytes(target_dir) / (1024 * 1024)
            v_cached = sum(1 for e in manifest_crates.values() if e.get("kind") == "vendor")
            w_cached = sum(1 for e in manifest_crates.values() if e.get("kind") == "workspace")
            extra_parts: list[str] = []
            if cache_ws_libs:
                extra_parts.append(f"workspace_libs={w_cached}/{len(project_pkgs)}")
            if manifest_uncacheable:
                extra_parts.append(f"uncacheable={sorted(manifest_uncacheable)}")
            if skipped_unsafe:
                extra_parts.append(f"skipped_unsafe={skipped_unsafe}")
            extra = (" " + " ".join(extra_parts)) if extra_parts else ""
            print(
                f"[rust-dep-cache] pruned {target_dir}: kept={kept} removed={removed} "
                f"vendor_manifest={v_cached}/{len(vendor_pkgs)} "
                f"(unbuilt={len(manifest_unbuilt)}) size={size_mb:.1f} MiB{extra}"
            )
        except (
            subprocess.CalledProcessError,
            UncacheableCrateError,
            UnsafeVendorTreeError,
            UnsafeTargetPathError,
            OSError,
            ValueError,
            TypeError,
            AttributeError,
            KeyError,
        ) as exc:
            print(
                f"[rust-dep-cache] WARNING: prune failed for {ws_root} ({exc}); "
                f"skipping cache save without failing build"
            )
            write_github_outputs({"cacheable": "false"})
            return 0

    if processed_targets == 0:
        print("[rust-dep-cache] no target directories found to cache; skipping save and registry cleanup")
        write_github_outputs({"cacheable": "false"})
        return 0

    if args.clean_cargo_home and all_external:
        try:
            clean_cargo_home(all_external)
        except UnsafeTargetPathError as exc:
            print(f"[rust-dep-cache] WARNING: unsafe CARGO_HOME layout ({exc}); skipping cache save")
            write_github_outputs({"cacheable": "false"})
            return 0
        except OSError as exc:
            print(f"[rust-dep-cache] WARNING: registry cleanup failed ({exc}); continuing save")

    write_github_outputs({"cacheable": "true"})
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="NVForever content-validated Rust dependency cache")
    sub = parser.add_subparsers(dest="command", required=True)

    def add_common(p: argparse.ArgumentParser) -> None:
        p.add_argument("--repo-root", default=".", help="Repository root directory")
        p.add_argument("--workspaces", default=". -> target", help="Newline-separated `<ws> -> <target>`")
        p.add_argument("--vendor-roots", default="vendor,engine/vendor", help="Comma-separated vendor roots")
        p.add_argument(
            "--cache-workspace-libs",
            action="store_true",
            help="Also cache content-validated workspace library & build-script artifacts (pruning test/bin executables)",
        )

    p_keys = sub.add_parser("keys", help="Compute cache keys and paths")
    add_common(p_keys)
    p_keys.add_argument("--job", default="", help="Job identifier (defaults to GITHUB_JOB)")

    p_restore = sub.add_parser("restore", help="Validate restored manifest & mtimes")
    add_common(p_restore)
    p_restore.add_argument(
        "--cache-hit",
        default="",
        help="Exact cache-hit flag from actions/cache/restore (emits ::warning:: if true and cache-valid=false)",
    )
    p_restore.add_argument("--key", default="", help="Primary cache key computed by keys step")
    p_restore.add_argument("--dep-hash", default="", help="Current Level-2 dependency hash computed by keys step")
    p_restore.add_argument("--vendor-hash", default="", help="Current Level-3 vendor hash computed by keys step")
    p_restore.add_argument(
        "--min-save-interval-hours",
        type=_parse_min_save_interval_hours,
        default=float(DEFAULT_MIN_SAVE_INTERVAL_HOURS),
        help=(
            "Minimum hours between warm workspace-lib cache refreshes when deps+vendor are "
            "unchanged (0 disables time throttling)"
        ),
    )

    p_prune = sub.add_parser("prune", help="Prune non-retained artifacts & write manifest before save")
    add_common(p_prune)
    p_prune.add_argument(
        "--clean-cargo-home",
        action="store_true",
        help="Prune unneeded entries from CARGO_HOME/registry (intended for disposable CI runners only)",
    )
    p_prune.add_argument("--dep-hash", default="", help="Level-2 dependency hash to record in manifest")
    p_prune.add_argument("--vendor-hash", default="", help="Level-3 vendor hash to record in manifest")

    args = parser.parse_args(argv)
    if args.command == "keys":
        return cmd_keys(args)
    if args.command == "restore":
        return cmd_restore(args)
    if args.command == "prune":
        return cmd_prune(args)
    return 2


if __name__ == "__main__":
    sys.exit(main())
