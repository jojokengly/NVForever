"""Content-validated Rust dependency & vendored-crate cache helper for GitHub Actions.

Fixes three gaps in stock Swatinem/rust-cache for NVForever's dual-workspace layout:
1. Keeps patched/vendored crates under `vendor/` and `engine/vendor/` (instead of
   deleting `engine/vendor/*` because their manifests sit under `engine/`), while
   pruning project crates (`engine/nvf-*`, `engine/nvforever`, `crates/fnv-*`, `tools/*`).
2. Uses a 3-level cache key (`compat -> dep -> vendor`) that hashes BOTH virtual
   workspace manifests (`Cargo.toml`, `engine/Cargo.toml`) and per-crate vendor
   contents so vendor edits fall back cleanly to independent registry dependencies
   instead of triggering a cold cache miss or skipping saves.
3. Restores file mtimes on vendored crates ONLY after verifying BOTH their exact
   source content SHA-256 AND their retained artifact content SHA-256 (`.rlib`,
   `.rmeta`, `OUT_DIR`, fingerprints) against `.nvf-vendor-manifest.json`; any
   changed, reverted, backdated, swapped, symlinked, or unmanifested vendor crate
   and its reverse-dependency closure are conservatively pruned from `target/` so
   Cargo rebuilds them cleanly.

Standard library only (Python 3.11+, Linux and Windows).
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import stat
import subprocess
import sys
import tomllib
from collections import deque
from pathlib import Path
from typing import Any

MANIFEST_NAME = ".nvf-vendor-manifest.json"
MANIFEST_VERSION = 2
CACHE_FORMAT_VERSION = "v2"

SAVE_TARGET_KINDS = {"lib", "cdylib", "dylib", "rlib", "staticlib", "proc-macro"}
ENV_PREFIXES = ("CARGO", "CC", "CFLAGS", "CXX", "CMAKE", "RUST")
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


def normalize_rel_posix(path: Path, root: Path) -> str:
    return path.resolve().relative_to(root.resolve()).as_posix()


def is_reparse_or_symlink(path: Path) -> bool:
    st = os.lstat(path)
    if stat.S_ISLNK(st.st_mode):
        return True
    file_attrs = getattr(st, "st_file_attributes", 0)
    reparse_flag = getattr(stat, "FILE_ATTRIBUTE_REPARSE_POINT", 0)
    if reparse_flag and (file_attrs & reparse_flag):
        return True
    return False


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


def cargo_home() -> Path:
    env_home = os.environ.get("CARGO_HOME")
    if env_home:
        return Path(env_home).expanduser().resolve()
    return (Path.home() / ".cargo").resolve()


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
            if dname in SKIP_DIR_NAMES:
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


def compute_env_hash() -> str:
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


def _resolve_witness_file(pkg_root: Path, rel_str: str) -> Path | None:
    """Validate and resolve a Cargo `Precalculated` relative witness path strictly inside `pkg_root`."""
    if not rel_str or Path(rel_str).is_absolute():
        return None
    pkg_resolved = pkg_root.resolve()
    cand_lex = Path(os.path.normpath(os.path.join(str(pkg_resolved), rel_str)))
    if not cand_lex.is_relative_to(pkg_resolved) or cand_lex == pkg_resolved:
        return None
    _assert_no_link_components(pkg_resolved, cand_lex)
    if not _path_exists_or_link(cand_lex) or is_reparse_or_symlink(cand_lex):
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
    witness_file = _resolve_witness_file(pkg_root, rel)
    if witness_file is None:
        return None
    return {"rel": rel, "mtime_ns": os.lstat(witness_file).st_mtime_ns}


def set_dir_mtime(root_dir: Path, mtime_sec: int) -> int:
    count = 0
    for dirpath, dirnames, filenames in os.walk(
        root_dir, followlinks=False, onerror=_raise_walk_error
    ):
        dirnames[:] = [
            d for d in dirnames if d not in SKIP_DIR_NAMES and not is_reparse_or_symlink(Path(dirpath) / d)
        ]
        for fname in filenames:
            fpath = Path(dirpath) / fname
            if not is_reparse_or_symlink(fpath) and fpath.is_file():
                os.utime(fpath, (mtime_sec, mtime_sec))
                count += 1
    return count


def clean_target_dir(target_dir: Path, keep_pkgs: list[dict[str, Any]]) -> tuple[int, int]:
    """Prune non-retained artifacts from `target_dir`. Returns `(kept_dirs, removed_entries)`."""
    if not _path_exists_or_link(target_dir):
        return (0, 0)
    _assert_not_link(target_dir, "target directory")
    if not target_dir.is_dir():
        return (0, 0)
    keep_names, keep_deps = build_pkg_stems(keep_pkgs)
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

        build_dir = prof / "build"
        _assert_not_link(build_dir, "build directory")
        if build_dir.is_dir():
            for child in list(build_dir.iterdir()):
                if is_reparse_or_symlink(child):
                    raise UnsafeTargetPathError(f"build entry is symlink/reparse point: {child}")
                if is_cargo_1_101_pkg_dir(child):
                    if child.name in keep_names:
                        kept += 1
                    else:
                        rmtree_safe(child)
                        removed += 1
                else:
                    if legacy_entry_stem(child.name) in keep_names:
                        kept += 1
                    else:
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
                if legacy_entry_stem(child.name) in keep_names:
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
                if legacy_entry_stem(child.name) in keep_deps:
                    kept += 1
                else:
                    rmtree_safe(child)
                    removed += 1

    return (kept, removed)


def clean_cargo_home(external_pkgs: list[dict[str, Any]]) -> None:
    chome = cargo_home()
    crate_files = {f"{p['name']}-{p['version']}.crate" for p in external_pkgs}
    sys_dirs = {
        f"{p['name']}-{p['version']}"
        for p in external_pkgs
        if p["name"].endswith("-sys")
    }

    reg_src = chome / "registry" / "src"
    if reg_src.is_dir():
        for idx_dir in reg_src.iterdir():
            if not idx_dir.is_dir():
                continue
            for pkg_dir in list(idx_dir.iterdir()):
                if pkg_dir.is_dir() and pkg_dir.name not in sys_dirs:
                    rmtree_safe(pkg_dir)

    reg_cache = chome / "registry" / "cache"
    if reg_cache.is_dir():
        for idx_dir in reg_cache.iterdir():
            if not idx_dir.is_dir():
                continue
            for crate_file in list(idx_dir.iterdir()):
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
            if "\n" in v:
                delim = "__NVF_EOF__"
                fh.write(f"{k}<<{delim}\n{v}\n{delim}\n")
            else:
                fh.write(f"{k}={v}\n")


def cmd_keys(args: argparse.Namespace) -> int:
    repo_root = Path(args.repo_root).resolve()
    workspaces = parse_workspaces(args.workspaces, repo_root)
    vendor_roots = parse_vendor_roots(args.vendor_roots, repo_root)

    os_tag = platform.system()
    arch_tag = platform.machine()
    job_tag = args.job or os.environ.get("GITHUB_JOB", "job")
    env_hash = compute_env_hash()
    dep_hash = compute_dep_hash(workspaces, repo_root)
    vendor_hash, _ = compute_vendor_hashes(workspaces, repo_root, vendor_roots)

    compat_prefix = f"{CACHE_FORMAT_VERSION}-dep-{job_tag}-{os_tag}-{arch_tag}-{env_hash}"
    primary_key = f"{compat_prefix}-{dep_hash}-{vendor_hash}"
    restore_keys = f"{compat_prefix}-{dep_hash}-\n{compat_prefix}-"

    chome = cargo_home()
    paths = [str(chome / "registry"), str(chome / "git")]
    for _, tgt in workspaces:
        paths.append(str(tgt))

    print(f"[rust-dep-cache] key={primary_key}")
    print(f"[rust-dep-cache] restore_prefix={compat_prefix}-{dep_hash}-")
    write_github_outputs(
        {
            "key": primary_key,
            "restore-keys": restore_keys,
            "cache-paths": "\n".join(paths),
            "compat-prefix": compat_prefix,
            "dep-hash": dep_hash,
            "vendor-hash": vendor_hash,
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


def cmd_restore(args: argparse.Namespace) -> int:
    repo_root = Path(args.repo_root).resolve()
    workspaces = parse_workspaces(args.workspaces, repo_root)
    vendor_roots = parse_vendor_roots(args.vendor_roots, repo_root)

    # Track minimum safe mtime per shared vendor directory across ALL workspaces
    # (e.g. `windows-clippy` builds `. -> target` and `engine -> target` sharing `vendor/rapier3d`;
    # setting the second workspace's newer mtime would invalidate the first workspace's fingerprint).
    pending_mtimes: dict[Path, int] = {}
    pending_witnesses: dict[Path, int | None] = {}
    all_valid = True

    for ws_root, target_dir in workspaces:
        assert_safe_target_for_mutation(ws_root, target_dir, repo_root)
        if not target_dir.is_dir():
            print(f"[rust-dep-cache] cold target dir (no restore needed): {target_dir}")
            all_valid = False
            continue

        try:
            info = classify_workspace(ws_root, repo_root, vendor_roots, locked=True)
        except subprocess.CalledProcessError as exc:
            # Never mutate Cargo.lock or turn cache validation into a misleading failure:
            # discard validated cached target so the job's own `--locked` Cargo command runs cleanly.
            print(
                f"[rust-dep-cache] locked metadata failed in {ws_root} (rc={exc.returncode}); "
                f"discarding cached {target_dir} so Cargo handles validation cleanly"
            )
            assert_safe_target_for_mutation(ws_root, target_dir, repo_root)
            rmtree_safe(target_dir)
            all_valid = False
            continue

        vendor_pkgs = info["vendor"]
        manifest_path = target_dir / MANIFEST_NAME
        _assert_not_link(manifest_path, "manifest path")

        manifest_crates: dict[str, Any] | None = None
        manifest_unbuilt: set[str] = set()
        if manifest_path.is_file():
            try:
                loaded = json.loads(manifest_path.read_text(encoding="utf-8"))
                if (
                    isinstance(loaded, dict)
                    and loaded.get("version") == MANIFEST_VERSION
                    and isinstance(loaded.get("crates"), dict)
                    and isinstance(loaded.get("unbuilt", []), list)
                    and all(isinstance(u, str) for u in loaded.get("unbuilt", []))
                ):
                    manifest_crates = loaded["crates"]
                    manifest_unbuilt = set(loaded.get("unbuilt", []))
            except Exception as exc:
                print(f"[rust-dep-cache] corrupt manifest {manifest_path}: {exc}")

        if manifest_crates is None:
            dirty_ids = {p["id"] for p in vendor_pkgs}
            if dirty_ids:
                to_wipe = reverse_dep_closure_pkgs(dirty_ids, info["rev_deps"], info["pkg_by_id"])
                removed = remove_packages_from_target(target_dir, to_wipe)
                print(
                    f"[rust-dep-cache] missing/invalid manifest in {target_dir}; "
                    f"conservatively invalidated {len(to_wipe)} pkg(s) ({removed} entries)"
                )
            manifest_path.unlink(missing_ok=True)
            all_valid = False
            continue

        dir_hashes: dict[Path, str | None] = {}
        dir_errors: dict[Path, str] = {}
        by_vdir: dict[Path, list[dict[str, Any]]] = {}
        for vpkg in vendor_pkgs:
            vdir: Path = vpkg["_vendor_dir"]
            if vdir not in dir_hashes:
                try:
                    dir_hashes[vdir] = hash_directory_tree(vdir)
                except (UnsafeVendorTreeError, OSError) as exc:
                    dir_hashes[vdir] = None
                    dir_errors[vdir] = str(exc)
            by_vdir.setdefault(vdir, []).append(vpkg)

        dirty_ids: set[str] = set()
        hits: list[str] = []
        skipped_unbuilt: list[str] = []
        misses: list[str] = []

        for vdir, pkgs_in_dir in sorted(by_vdir.items(), key=lambda x: str(x[0])):
            cur_sha = dir_hashes[vdir]
            if cur_sha is None:
                reason = dir_errors.get(vdir, "unsafe-tree")
                for vpkg in pkgs_in_dir:
                    dirty_ids.add(vpkg["id"])
                    misses.append(f"{vpkg['name']}(unsafe:{reason})")
                continue

            dir_mtimes: list[int] = []
            dir_witnesses: list[tuple[Path, int]] = []
            dir_ok = True
            verified_in_dir: list[dict[str, Any]] = []
            for vpkg in pkgs_in_dir:
                name = vpkg["name"]
                if name in manifest_unbuilt and name not in manifest_crates:
                    # Package was genuinely not compiled by this targeted job when cached;
                    # verify no stray artifacts exist in target/ before accepting absence.
                    try:
                        stray_files = collect_pkg_artifact_files(target_dir, vpkg)
                    except (UnsafeVendorTreeError, OSError):
                        stray_files = [Path("<unsafe>")]
                    stray_fp = find_pkg_fingerprint_min_mtime(target_dir, vpkg)
                    if stray_files or stray_fp is not None:
                        dir_ok = False
                        misses.append(f"{name}(unexpected-artifacts)")
                    else:
                        skipped_unbuilt.append(name)
                    continue

                entry = manifest_crates.get(name)
                if not isinstance(entry, dict):
                    dir_ok = False
                    misses.append(f"{name}(not-in-manifest)")
                    continue
                if entry.get("rel_dir") != vpkg["_vendor_rel"] or entry.get("sha256") != cur_sha:
                    dir_ok = False
                    misses.append(f"{name}(source-changed)")
                    continue
                saved_mt = entry.get("mtime_sec")
                saved_art_sha = entry.get("artifacts_sha256")
                fp_mt_ns = find_pkg_fingerprint_min_mtime_ns(target_dir, vpkg)
                fp_mt = max(1, (fp_mt_ns // 1_000_000_000) - 2) if fp_mt_ns is not None else None
                try:
                    cur_art_sha = hash_pkg_artifacts(target_dir, vpkg)
                except (UnsafeVendorTreeError, OSError):
                    cur_art_sha = None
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
                        and vpkg.get("manifest_path")
                    ):
                        wfile = _resolve_witness_file(Path(vpkg["manifest_path"]).parent, pw_rel)
                        if wfile is not None:
                            # Keep every other file strictly older than the Precalculated witness.
                            cand_mt = min(cand_mt, max(1, (pw_ns // 1_000_000_000) - 2))
                            dir_witnesses.append((wfile, pw_ns))
                dir_mtimes.append(cand_mt)
                verified_in_dir.append(vpkg)

            if dir_ok:
                if dir_mtimes:
                    safe_mt = min(dir_mtimes)
                    prev_mt = pending_mtimes.get(vdir)
                    pending_mtimes[vdir] = safe_mt if prev_mt is None else min(prev_mt, safe_mt)
                    for vpkg in verified_in_dir:
                        hits.append(f"{vpkg['name']}(@{pending_mtimes[vdir]})")
                    for wfile, pw_ns in dir_witnesses:
                        if wfile not in pending_witnesses:
                            pending_witnesses[wfile] = pw_ns
                        elif pending_witnesses[wfile] != pw_ns:
                            pending_witnesses[wfile] = None
            else:
                for vpkg in pkgs_in_dir:
                    dirty_ids.add(vpkg["id"])

        if dirty_ids:
            to_wipe = reverse_dep_closure_pkgs(dirty_ids, info["rev_deps"], info["pkg_by_id"])
            removed = remove_packages_from_target(target_dir, to_wipe)
            manifest_path.unlink(missing_ok=True)
            all_valid = False
            print(
                f"[rust-dep-cache] {target_dir}: {len(hits)} vendor hit(s), "
                f"{len(misses)} miss(es) [{', '.join(misses)}] -> invalidated "
                f"{len(to_wipe)} pkg(s) ({removed} entries). "
                f"(If an exact Actions cache key is persistently rejected, bump CACHE_FORMAT_VERSION.)"
            )
        else:
            unbuilt_note = f", {len(skipped_unbuilt)} unbuilt-for-job" if skipped_unbuilt else ""
            print(
                f"[rust-dep-cache] {target_dir}: ALL {len(hits)} built vendor crate(s) "
                f"source+artifact verified HIT{unbuilt_note}"
            )

    for vdir, safe_mt in sorted(pending_mtimes.items(), key=lambda x: str(x[0])):
        set_dir_mtime(vdir, safe_mt)

    for wfile, w_ns in sorted(pending_witnesses.items(), key=lambda x: str(x[0])):
        if w_ns is not None and wfile.is_file() and not is_reparse_or_symlink(wfile):
            os.utime(wfile, ns=(w_ns, w_ns))

    write_github_outputs({"cache-valid": "true" if all_valid else "false"})
    return 0


def cmd_prune(args: argparse.Namespace) -> int:
    """Prune project artifacts and write vendor manifest.

    Always fails safely on validation, metadata, or filesystem errors (emitting
    `cacheable=false` and exiting 0) so optional cache maintenance never fails an
    otherwise successful CI job and never uploads a partially pruned target.
    """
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

            # Exclude any vendor crate whose source tree contains symlinks/junctions/unreadable entries.
            dir_hashes: dict[Path, str | None] = {}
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
                    skipped_unsafe.append(vpkg["name"])

            keep_pkgs = external_pkgs + eligible_vendor
            kept, removed = clean_target_dir(target_dir, keep_pkgs)

            manifest_crates: dict[str, dict[str, Any]] = {}
            manifest_unbuilt: list[str] = []
            for vpkg in eligible_vendor:
                name = vpkg["name"]
                vdir = vpkg["_vendor_dir"]
                fp_mt = find_pkg_fingerprint_min_mtime(target_dir, vpkg)
                try:
                    art_files = collect_pkg_artifact_files(target_dir, vpkg)
                    art_sha = hash_pkg_artifacts(target_dir, vpkg) if art_files else None
                except (UnsafeVendorTreeError, OSError):
                    # Unsafe artifact tree (e.g. symlink inside target): drop package artifacts & omit from manifest.
                    remove_packages_from_target(target_dir, [vpkg])
                    skipped_unsafe.append(name)
                    continue
                if fp_mt is not None and art_sha is not None:
                    entry: dict[str, Any] = {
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
                    # Partial artifact/fingerprint state: remove leftovers so restore stays clean.
                    remove_packages_from_target(target_dir, [vpkg])
                    manifest_unbuilt.append(name)

            manifest_path = target_dir / MANIFEST_NAME
            _assert_not_link(manifest_path, "manifest path")
            manifest_path.write_text(
                json.dumps(
                    {
                        "version": MANIFEST_VERSION,
                        "crates": manifest_crates,
                        "unbuilt": sorted(manifest_unbuilt),
                    },
                    indent=2,
                    sort_keys=True,
                )
                + "\n",
                encoding="utf-8",
            )
            all_external.extend(external_pkgs)
            processed_targets += 1
            size_mb = dir_size_bytes(target_dir) / (1024 * 1024)
            extra = f" skipped_unsafe={skipped_unsafe}" if skipped_unsafe else ""
            print(
                f"[rust-dep-cache] pruned {target_dir}: kept={kept} removed={removed} "
                f"vendor_manifest={len(manifest_crates)}/{len(vendor_pkgs)} "
                f"(unbuilt={len(manifest_unbuilt)}) size={size_mb:.1f} MiB{extra}"
            )
        except (
            subprocess.CalledProcessError,
            UnsafeVendorTreeError,
            UnsafeTargetPathError,
            OSError,
            ValueError,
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

    p_keys = sub.add_parser("keys", help="Compute 3-level cache keys and paths")
    add_common(p_keys)
    p_keys.add_argument("--job", default="", help="Job identifier (defaults to GITHUB_JOB)")

    p_restore = sub.add_parser("restore", help="Validate restored vendor manifest & mtimes")
    add_common(p_restore)

    p_prune = sub.add_parser("prune", help="Prune project artifacts & write vendor manifest before save")
    add_common(p_prune)
    p_prune.add_argument(
        "--clean-cargo-home",
        action="store_true",
        help="Prune unneeded entries from CARGO_HOME/registry (intended for disposable CI runners only)",
    )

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
