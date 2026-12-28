"""Tests for .github/scripts/rust_dep_cache.py: content-validated vendor dependency caching."""

from __future__ import annotations

import importlib.util
import json
import os
import re
import shutil
import subprocess
import tarfile
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

ROOT = Path(__file__).resolve().parents[3]
SCRIPT = ROOT / ".github" / "scripts" / "rust_dep_cache.py"

spec = importlib.util.spec_from_file_location("rust_dep_cache", SCRIPT)
assert spec and spec.loader
rdc = importlib.util.module_from_spec(spec)
spec.loader.exec_module(rdc)

ANSI_RE = re.compile(r"\x1b\[[0-9;]*[A-Za-z]")


def write_file(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8", newline="\n")


def make_fixture_repo(base: Path) -> Path:
    """Create a small dual-workspace repo mirroring NVForever's layout:
    - crates/shared_proj: cross-workspace project crate outside engine/ (must be pruned)
    - vendor/ext_vendor: root vendored crate (used by BOTH root & engine)
    - engine/vendor/patched_a: engine vendored crate with build.rs + data/table.txt
    - engine/vendor/patched_b: engine vendored crate with renamed `[lib] name = "custom_b_lib"`
    - engine/vendor/multi/sub_one & sub_two: multi-crate vendor unit (like engine/vendor/wgpu-ffx)
    - engine/app: workspace member depending on shared_proj, ext_vendor, patched_b, sub_one, sub_two
    """
    write_file(
        base / "Cargo.toml",
        '[workspace]\nresolver = "2"\nmembers = ["crates/shared_proj"]\n'
        'exclude = ["vendor/ext_vendor", "engine"]\n',
    )
    write_file(
        base / "crates" / "shared_proj" / "Cargo.toml",
        '[package]\nname = "shared_proj"\nversion = "0.1.0"\nedition = "2021"\n\n'
        '[dependencies]\next_vendor = { path = "../../vendor/ext_vendor" }\n',
    )
    write_file(
        base / "crates" / "shared_proj" / "src" / "lib.rs",
        "pub fn shared_val() -> u32 { 7 + ext_vendor::ext_val() - ext_vendor::ext_val() }\n",
    )

    write_file(
        base / "vendor" / "ext_vendor" / "Cargo.toml",
        '[package]\nname = "ext_vendor"\nversion = "0.1.0"\nedition = "2021"\n',
    )
    write_file(
        base / "vendor" / "ext_vendor" / "src" / "lib.rs",
        "pub fn ext_val() -> u32 { 11 }\n",
    )

    write_file(
        base / "engine" / "vendor" / "patched_a" / "Cargo.toml",
        '[package]\nname = "patched_a"\nversion = "0.1.0"\nedition = "2021"\n',
    )
    write_file(
        base / "engine" / "vendor" / "patched_a" / "data" / "table.txt",
        "ALPHA_V1",
    )
    write_file(
        base / "engine" / "vendor" / "patched_a" / "data" / "extra.txt",
        "EXTRA_PRESENT",
    )
    write_file(
        base / "engine" / "vendor" / "patched_a" / "build.rs",
        'use std::{env, fs, path::Path};\n'
        'fn main() {\n'
        '    println!("cargo:rerun-if-changed=data/table.txt");\n'
        '    println!("cargo:rerun-if-changed=data/extra.txt");\n'
        '    let data = fs::read_to_string("data/table.txt").unwrap();\n'
        '    let extra = fs::read_to_string("data/extra.txt").unwrap_or_else(|_| "MISSING".into());\n'
        '    let out = Path::new(&env::var("OUT_DIR").unwrap()).join("gen.rs");\n'
        '    fs::write(out, format!("pub const TABLE: &str = {data:?};\\npub const EXTRA: &str = {extra:?};\\n")).unwrap();\n'
        '}\n',
    )
    write_file(
        base / "engine" / "vendor" / "patched_a" / "src" / "lib.rs",
        'include!(concat!(env!("OUT_DIR"), "/gen.rs"));\n'
        'pub fn code_ver() -> &\'static str { "RS_V1" }\n',
    )

    write_file(
        base / "engine" / "vendor" / "patched_b" / "Cargo.toml",
        '[package]\nname = "patched_b"\nversion = "0.1.0"\nedition = "2021"\n\n'
        '[lib]\nname = "custom_b_lib"\n\n'
        '[dependencies]\npatched_a = { path = "../patched_a" }\n',
    )
    write_file(
        base / "engine" / "vendor" / "patched_b" / "src" / "lib.rs",
        'pub fn combined() -> String { format!("{}:{}:{}", patched_a::code_ver(), patched_a::TABLE, patched_a::EXTRA) }\n',
    )

    write_file(
        base / "engine" / "vendor" / "multi" / "sub_one" / "Cargo.toml",
        '[package]\nname = "sub_one"\nversion = "0.1.0"\nedition = "2021"\n',
    )
    write_file(
        base / "engine" / "vendor" / "multi" / "sub_one" / "src" / "lib.rs",
        "pub fn one() -> u32 { 1 }\n",
    )
    write_file(
        base / "engine" / "vendor" / "multi" / "sub_two" / "Cargo.toml",
        '[package]\nname = "sub_two"\nversion = "0.1.0"\nedition = "2021"\n',
    )
    write_file(
        base / "engine" / "vendor" / "multi" / "sub_two" / "src" / "lib.rs",
        "pub fn two() -> u32 { 2 }\n",
    )

    write_file(
        base / "engine" / "Cargo.toml",
        '[workspace]\nresolver = "2"\nmembers = ["app"]\n'
        'exclude = ["vendor/patched_a", "vendor/patched_b", "vendor/multi/sub_one", "vendor/multi/sub_two"]\n\n'
        '[workspace.dependencies]\n'
        'shared_proj = { path = "../crates/shared_proj" }\n',
    )
    write_file(
        base / "engine" / "app" / "Cargo.toml",
        '[package]\nname = "app"\nversion = "0.1.0"\nedition = "2021"\n\n'
        '[dependencies]\n'
        'shared_proj.workspace = true\n'
        'ext_vendor = { path = "../../vendor/ext_vendor" }\n'
        'patched_b = { path = "../vendor/patched_b" }\n'
        'sub_one = { path = "../vendor/multi/sub_one" }\n'
        'sub_two = { path = "../vendor/multi/sub_two" }\n',
    )
    write_file(
        base / "engine" / "app" / "src" / "lib.rs",
        'pub fn summary() -> String {\n'
        '    format!("{}:{}:{}:{}", shared_proj::shared_val(), ext_vendor::ext_val(), custom_b_lib::combined(), sub_one::one() + sub_two::two())\n'
        '}\n'
        '#[cfg(test)]\nmod tests {\n'
        '    #[test]\n    fn prints_summary() {\n'
        '        println!("SUMMARY={}", super::summary());\n'
        '    }\n'
        '}\n',
    )
    return base


def pack_tar(src_dir: Path, tar_path: Path) -> None:
    with tarfile.open(tar_path, "w") as tf:
        tf.add(src_dir, arcname=src_dir.name)


def unpack_tar(tar_path: Path, parent_dir: Path) -> None:
    with tarfile.open(tar_path, "r") as tf:
        tf.extractall(parent_dir, filter="data")


def bump_all_source_mtimes(repo: Path, ts: int) -> None:
    for root, dirs, files in os.walk(repo):
        dirs[:] = [d for d in dirs if d != "target" and d != ".git"]
        for f in files:
            os.utime(os.path.join(root, f), (ts, ts))


def run_cargo_test(
    ws_dir: Path, locked: bool = False, package: str | None = None
) -> tuple[str, str]:
    env = dict(os.environ)
    env["CARGO_INCREMENTAL"] = "0"
    env["CARGO_TERM_COLOR"] = "never"
    env.pop("CARGO_TARGET_DIR", None)
    cmd = ["cargo", "test", "--color=never"]
    if package:
        cmd.extend(["-p", package])
    cmd.append("--lib")
    if locked:
        cmd.append("--locked")
    cmd.extend(["--", "--nocapture"])
    res = subprocess.run(
        cmd,
        cwd=ws_dir,
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
    )
    if res.returncode != 0:
        raise AssertionError(f"cargo test failed ({res.returncode}):\n{res.stdout}\n{res.stderr}")
    return res.stdout, res.stderr


def compiled_crates(stderr: str) -> set[str]:
    out = set()
    for line in stderr.splitlines():
        clean = ANSI_RE.sub("", line).strip()
        if clean.startswith("Compiling "):
            parts = clean.split()
            if len(parts) >= 2:
                out.add(parts[1])
    return out


class UnitChecks(unittest.TestCase):
    def test_compiled_crates_parses_ansi_colored_output(self):
        colored = (
            "\x1b[1m\x1b[92m   Compiling\x1b[0m bevy_pbr v0.20.1 (/repo/engine/vendor/bevy_pbr)\n"
            "\x1b[1m\x1b[92m   Compiling\x1b[0m fnv-game v0.10.1 (/repo/crates/fnv-game)\n"
            "\x1b[1m\x1b[92m    Finished\x1b[0m `release` profile in 1.2s\n"
        )
        self.assertEqual(compiled_crates(colored), {"bevy_pbr", "fnv-game"})

    def test_legacy_deps_and_fingerprint_layout_pruning_and_removal(self):
        with tempfile.TemporaryDirectory() as tmp:
            target = Path(tmp) / "target"
            rel = target / "release"
            for d in (
                rel / "build" / "patched_b-abcdef1234567890",
                rel / "build" / "app-1111111111111111",
                rel / ".fingerprint" / "patched_b-abcdef1234567890",
                rel / ".fingerprint" / "app-1111111111111111",
                rel / "deps",
            ):
                d.mkdir(parents=True, exist_ok=True)
            write_file(rel / ".fingerprint" / "patched_b-abcdef1234567890" / "lib-custom_b_lib", "fp")
            write_file(rel / "deps" / "libcustom_b_lib-abcdef1234567890.rlib", "rlib-b")
            write_file(rel / "deps" / "libapp-1111111111111111.rlib", "rlib-app")

            pkg_b = {
                "name": "patched_b",
                "targets": [{"name": "custom_b_lib", "kind": ["lib"]}],
            }
            kept, removed = rdc.clean_target_dir(target, [pkg_b])
            self.assertGreaterEqual(kept, 3)
            self.assertGreaterEqual(removed, 3)
            self.assertTrue((rel / "deps" / "libcustom_b_lib-abcdef1234567890.rlib").is_file())
            self.assertFalse((rel / "deps" / "libapp-1111111111111111.rlib").exists())

            # Removal must also remove custom `[lib] name = "custom_b_lib"` deps file.
            n_rem = rdc.remove_packages_from_target(target, [pkg_b])
            self.assertEqual(n_rem, 3)
            self.assertFalse((rel / "deps" / "libcustom_b_lib-abcdef1234567890.rlib").exists())

    def test_symlink_or_junction_rejected_fail_closed(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            outside = root / "outside"
            write_file(outside / "secret.rs", "pub const X: u32 = 1;\n")
            vdir = root / "vendor_pkg"
            write_file(vdir / "Cargo.toml", '[package]\nname = "v"\nversion = "0.1.0"\n')

            link_path = vdir / "linked_dir"
            created = False
            try:
                os.symlink(outside, link_path, target_is_directory=True)
                created = True
            except OSError:
                if os.name == "nt":
                    res = subprocess.run(
                        ["cmd", "/c", "mklink", "/J", str(link_path), str(outside)],
                        capture_output=True,
                        text=True,
                    )
                    created = res.returncode == 0
            if not created:
                self.skipTest("platform does not permit creating symlinks or junctions")

            with self.assertRaises(rdc.UnsafeVendorTreeError):
                rdc.hash_directory_tree(vdir)

            # Also verify a configured vendor ROOT that is itself a symlink/junction is rejected before canonicalization.
            repo_root = root / "repo_root"
            repo_root.mkdir()
            linked_root = repo_root / "vendor"
            root_created = False
            try:
                os.symlink(outside, linked_root, target_is_directory=True)
                root_created = True
            except OSError:
                if os.name == "nt":
                    res = subprocess.run(
                        ["cmd", "/c", "mklink", "/J", str(linked_root), str(outside)],
                        capture_output=True,
                        text=True,
                    )
                    root_created = res.returncode == 0
            if root_created:
                vroots = rdc.parse_vendor_roots("vendor", repo_root)
                self.assertEqual(vroots, [linked_root])
                _, hashes = rdc.compute_vendor_hashes([], repo_root, vroots)
                self.assertEqual(hashes.get("vendor"), "UNSAFE_ROOT")
                with self.assertRaises(rdc.UnsafeVendorTreeError):
                    rdc.hash_directory_tree(vroots[0])

    def test_symlink_inside_artifact_tree_rejected_fail_closed(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            outside = root / "outside"
            write_file(outside / "poison.rlib", "poison")
            target = root / "target"
            pkg_dir = target / "release" / "build" / "patched_a" / "abc123" / "out"
            write_file(pkg_dir / "gen.rs", "pub const X: u32 = 1;\n")
            write_file(target / "release" / "build" / "patched_a" / "abc123" / "fingerprint" / "invoked", "1")
            link_path = pkg_dir / "linked_out"
            created = False
            try:
                os.symlink(outside, link_path, target_is_directory=True)
                created = True
            except OSError:
                if os.name == "nt":
                    res = subprocess.run(
                        ["cmd", "/c", "mklink", "/J", str(link_path), str(outside)],
                        capture_output=True,
                        text=True,
                    )
                    created = res.returncode == 0
            if not created:
                self.skipTest("platform does not permit creating symlinks or junctions")

            pkg = {"name": "patched_a", "targets": [{"name": "patched_a", "kind": ["lib"]}]}
            with self.assertRaises(rdc.UnsafeVendorTreeError):
                rdc.collect_pkg_artifact_files(target, pkg)
            with self.assertRaises(rdc.UnsafeVendorTreeError):
                rdc.hash_pkg_artifacts(target, pkg)

    def test_unsafe_target_paths_rejected_without_deletion(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo = root / "repo"
            sentinel = repo / "KEEP_ME.txt"
            write_file(sentinel, "do not delete")
            eng_sentinel = repo / "engine" / "KEEP_ENG.txt"
            write_file(eng_sentinel, "do not delete")
            crates_sentinel = repo / "crates" / "KEEP_CRATES.txt"
            write_file(crates_sentinel, "do not delete")
            gh_sentinel = repo / ".github" / "KEEP_GH.txt"
            write_file(gh_sentinel, "do not delete")
            outside = root / "outside"
            outside_sentinel = outside / "KEEP_OUT.txt"
            write_file(outside_sentinel, "do not delete")

            for bad_spec in (
                "engine -> .",
                "engine -> ..",
                "engine -> ../..",
                f"engine -> {outside}",
                ". -> .",
                ". -> ..",
                ". -> engine",
                ". -> crates",
                ". -> .github",
                "engine -> src",
                ". -> target\ntarget -> target",
            ):
                with self.subTest(spec=bad_spec):
                    with self.assertRaises(rdc.UnsafeTargetPathError):
                        rdc.main(["restore", "--repo-root", str(repo), "--workspaces", bad_spec])
                    self.assertTrue(sentinel.is_file())
                    self.assertTrue(eng_sentinel.is_file())
                    self.assertTrue(crates_sentinel.is_file())
                    self.assertTrue(gh_sentinel.is_file())
                    self.assertTrue(outside_sentinel.is_file())

            # A canonical target directory that contains Cargo.toml must also be rejected.
            bad_target_manifest = repo / "engine" / "target" / "Cargo.toml"
            write_file(bad_target_manifest, '[package]\nname = "oops"\n')
            with self.assertRaises(rdc.UnsafeTargetPathError):
                rdc.main(["restore", "--repo-root", str(repo), "--workspaces", "engine -> target"])
            self.assertTrue(bad_target_manifest.is_file())
            shutil.rmtree(repo / "engine" / "target")

            # Symlink/junction target directory pointing outside must also be rejected without deletion.
            link_target = repo / "engine" / "target"
            created = False
            try:
                os.symlink(outside, link_target, target_is_directory=True)
                created = True
            except OSError:
                if os.name == "nt":
                    res = subprocess.run(
                        ["cmd", "/c", "mklink", "/J", str(link_target), str(outside)],
                        capture_output=True,
                        text=True,
                    )
                    created = res.returncode == 0
            if created:
                with self.assertRaises(rdc.UnsafeTargetPathError):
                    rdc.main(["restore", "--repo-root", str(repo), "--workspaces", "engine -> target"])
                self.assertTrue(outside_sentinel.is_file())

    def test_linked_profile_containers_and_manifest_rejected_without_mutation(self):
        def make_dir_link(dst: Path, src: Path) -> bool:
            try:
                os.symlink(src, dst, target_is_directory=True)
                return True
            except OSError:
                if os.name == "nt":
                    res = subprocess.run(
                        ["cmd", "/c", "mklink", "/J", str(dst), str(src)],
                        capture_output=True,
                        text=True,
                    )
                    return res.returncode == 0
                return False

        pkg = {"name": "app", "targets": [{"name": "app", "kind": ["lib"]}]}
        for kind in ("profile", "build", "deps", ".fingerprint"):
            with self.subTest(linked=kind), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                outside = root / "outside"
                sentinel = outside / "libapp-1111111111111111.rlib"
                write_file(sentinel, "external sentinel")
                target = root / "target"
                if kind == "profile":
                    target.mkdir()
                    link_path = target / "release"
                else:
                    (target / "release").mkdir(parents=True)
                    link_path = target / "release" / kind
                if not make_dir_link(link_path, outside):
                    self.skipTest("platform does not permit creating directory links")

                with self.assertRaises(rdc.UnsafeTargetPathError):
                    rdc.clean_target_dir(target, [])
                with self.assertRaises(rdc.UnsafeTargetPathError):
                    rdc.remove_packages_from_target(target, [pkg])
                self.assertTrue(sentinel.is_file(), f"linked {kind} allowed deleting external sentinel")

        # Linked manifest file must be rejected before read (restore) and before write (prune).
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo = root / "repo"
            target = repo / "engine" / "target"
            target.mkdir(parents=True)
            outside = root / "outside"
            ext_manifest = outside / "secret.json"
            write_file(ext_manifest, '{"version": 2, "crates": {}}\n')
            manifest_link = target / rdc.MANIFEST_NAME
            linked = False
            try:
                os.symlink(ext_manifest, manifest_link)
                linked = True
            except OSError:
                linked = False
            if linked:
                fake_info = {"external": [], "vendor": [], "project": [], "rev_deps": {}, "pkg_by_id": {}}
                with mock.patch.object(rdc, "classify_workspace", return_value=fake_info):
                    with self.assertRaises(rdc.UnsafeTargetPathError):
                        rdc.main(["restore", "--repo-root", str(repo), "--workspaces", "engine -> target"])
                    gh_out = root / "prune_out.txt"
                    with mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(gh_out)}):
                        rc = rdc.main(["prune", "--repo-root", str(repo), "--workspaces", "engine -> target"])
                    self.assertEqual(rc, 0)
                    self.assertIn("cacheable=false", gh_out.read_text(encoding="utf-8"))
                self.assertEqual(ext_manifest.read_text(encoding="utf-8"), '{"version": 2, "crates": {}}\n')

    def test_prune_oserror_during_validation_fails_safely_with_cacheable_false(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo = root / "repo"
            (repo / "engine" / "target").mkdir(parents=True)
            gh_out = root / "github_output.txt"
            with (
                mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(gh_out)}),
                mock.patch.object(rdc, "parse_workspaces", side_effect=PermissionError("denied")),
                mock.patch.object(rdc, "clean_cargo_home") as mock_clean,
            ):
                rc = rdc.main(
                    [
                        "prune",
                        "--repo-root",
                        str(repo),
                        "--workspaces",
                        "engine -> target",
                        "--clean-cargo-home",
                    ]
                )
            self.assertEqual(rc, 0)
            self.assertIn("cacheable=false", gh_out.read_text(encoding="utf-8"))
            mock_clean.assert_not_called()

    def test_permission_error_checking_target_markers_fails_closed(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo = root / "repo"
            target = repo / "engine" / "target"
            target.mkdir(parents=True)
            real_lstat = os.lstat

            def denied_git_lstat(path, *args, **kwargs):
                if Path(path).name == ".git" and Path(path).parent == target.resolve():
                    raise PermissionError("access denied to target/.git")
                return real_lstat(path, *args, **kwargs)

            with mock.patch.object(os, "lstat", side_effect=denied_git_lstat):
                with self.assertRaises(PermissionError):
                    rdc.validate_workspace_target("engine", "target", repo)

                gh_out = root / "prune_denied.txt"
                with (
                    mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(gh_out)}),
                    mock.patch.object(rdc, "clean_cargo_home") as mock_clean,
                ):
                    rc = rdc.main(
                        [
                            "prune",
                            "--repo-root",
                            str(repo),
                            "--workspaces",
                            "engine -> target",
                            "--clean-cargo-home",
                        ]
                    )
            self.assertEqual(rc, 0)
            self.assertIn("cacheable=false", gh_out.read_text(encoding="utf-8"))
            mock_clean.assert_not_called()

    def test_second_hash_dir_linked_fingerprint_rejected_before_traversal(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            outside = root / "outside"
            write_file(outside / "secret_fp", "secret")
            target = root / "target"
            pkg_root = target / "release" / "build" / "patched_a"
            write_file(pkg_root / "aaa_hash1" / "fingerprint" / "invoked", "1")
            second_hash = pkg_root / "zzz_hash2"
            second_hash.mkdir(parents=True)
            linked_fp = second_hash / "fingerprint"
            created = False
            try:
                os.symlink(outside, linked_fp, target_is_directory=True)
                created = True
            except OSError:
                if os.name == "nt":
                    res = subprocess.run(
                        ["cmd", "/c", "mklink", "/J", str(linked_fp), str(outside)],
                        capture_output=True,
                        text=True,
                    )
                    created = res.returncode == 0
            if not created:
                self.skipTest("platform does not permit creating directory links")

            pkg = {"name": "patched_a", "targets": [{"name": "patched_a", "kind": ["lib"]}]}
            with self.assertRaises(rdc.UnsafeTargetPathError):
                rdc.is_cargo_1_101_pkg_dir(pkg_root)
            with self.assertRaises(rdc.UnsafeTargetPathError):
                rdc.find_pkg_fingerprint_min_mtime(target, pkg)

    def test_prune_metadata_failure_fails_safely_with_cacheable_false(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo = root / "repo"
            (repo / "engine" / "target").mkdir(parents=True)
            gh_out = root / "github_output.txt"
            with (
                mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(gh_out)}),
                mock.patch.object(
                    rdc,
                    "classify_workspace",
                    side_effect=subprocess.CalledProcessError(101, ["cargo", "metadata"]),
                ),
                mock.patch.object(rdc, "clean_cargo_home") as mock_clean,
            ):
                rc = rdc.main(
                    [
                        "prune",
                        "--repo-root",
                        str(repo),
                        "--workspaces",
                        "engine -> target",
                        "--clean-cargo-home",
                    ]
                )
            self.assertEqual(rc, 0)
            self.assertIn("cacheable=false", gh_out.read_text(encoding="utf-8"))
            mock_clean.assert_not_called()

    def test_clean_cargo_home_skipped_when_no_targets_or_flag_omitted(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            repo = root / "repo"
            (repo / "engine").mkdir(parents=True)
            gh_out = root / "github_output.txt"

            # No target dir exists -> even with --clean-cargo-home, clean_cargo_home must NOT run.
            with (
                mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(gh_out)}),
                mock.patch.object(rdc, "clean_cargo_home") as mock_clean,
            ):
                rc = rdc.main(
                    [
                        "prune",
                        "--repo-root",
                        str(repo),
                        "--workspaces",
                        "engine -> target",
                        "--clean-cargo-home",
                    ]
                )
            self.assertEqual(rc, 0)
            self.assertIn("cacheable=false", gh_out.read_text(encoding="utf-8"))
            mock_clean.assert_not_called()

            # Target exists, prune succeeds, but --clean-cargo-home omitted -> clean_cargo_home must NOT run.
            (repo / "engine" / "target").mkdir(parents=True)
            fake_info = {
                "external": [{"name": "serde", "version": "1.0.0", "targets": []}],
                "vendor": [],
                "project": [],
                "rev_deps": {},
                "pkg_by_id": {},
            }
            with (
                mock.patch.object(rdc, "classify_workspace", return_value=fake_info),
                mock.patch.object(rdc, "clean_cargo_home") as mock_clean,
            ):
                rc = rdc.main(["prune", "--repo-root", str(repo), "--workspaces", "engine -> target"])
            self.assertEqual(rc, 0)
            mock_clean.assert_not_called()


class RealRepoOfflineKeys(unittest.TestCase):
    @unittest.skipUnless(shutil.which("cargo"), "needs cargo")
    def test_real_repo_offline_keys_and_vendor_discovery(self):
        # Strictly offline: uses `cargo metadata --no-deps` + on-disk vendor hashing only.
        ws = rdc.parse_workspaces("engine -> target", ROOT)
        vroots = rdc.parse_vendor_roots("vendor,engine/vendor", ROOT)
        dep_hash = rdc.compute_dep_hash(ws, ROOT)
        vendor_hash, dir_hashes = rdc.compute_vendor_hashes(ws, ROOT, vroots)

        self.assertEqual(len(dep_hash), 12)
        self.assertEqual(len(vendor_hash), 12)
        for expected_dir in (
            "vendor/rapier3d",
            "engine/vendor/bevy_pbr",
            "engine/vendor/bevy_render",
            "engine/vendor/naga",
            "engine/vendor/wgpu-hal",
            "engine/vendor/gilrs",
            "engine/vendor/opus-rs",
            "engine/vendor/wgpu-ffx",
        ):
            self.assertIn(expected_dir, dir_hashes, f"{expected_dir} should be hashed offline")
            self.assertEqual(len(dir_hashes[expected_dir]), 64)


@unittest.skipUnless(shutil.which("cargo"), "needs cargo")
class EndToEndCargoCache(unittest.TestCase):
    def test_content_validated_vendor_cache_lifecycle(self):
        # Simulate ci.yml's workflow-level CARGO_TERM_COLOR=always to prove tests stay green in CI.
        prev_color = os.environ.get("CARGO_TERM_COLOR")
        os.environ["CARGO_TERM_COLOR"] = "always"
        try:
            with tempfile.TemporaryDirectory() as tmp:
                tmp_path = Path(tmp)
                repo = make_fixture_repo(tmp_path / "repo")
                engine_dir = repo / "engine"
                target_dir = engine_dir / "target"
                archive = tmp_path / "cache.tar"

                # 1. Cold build + prune + pack cache
                out1, err1 = run_cargo_test(engine_dir)
                self.assertIn("SUMMARY=7:11:RS_V1:ALPHA_V1:EXTRA_PRESENT:3", out1)
                self.assertTrue(
                    {"ext_vendor", "patched_a", "patched_b", "sub_one", "sub_two", "shared_proj", "app"}.issubset(
                        compiled_crates(err1)
                    )
                )

                ws = rdc.parse_workspaces("engine -> target", repo)
                vroots = rdc.parse_vendor_roots("vendor,engine/vendor", repo)
                dep_h1 = rdc.compute_dep_hash(ws, repo)
                ven_h1, _ = rdc.compute_vendor_hashes(ws, repo, vroots)

                rc = rdc.main(["prune", "--repo-root", str(repo), "--workspaces", "engine -> target"])
                self.assertEqual(rc, 0)

                manifest = json.loads((target_dir / rdc.MANIFEST_NAME).read_text(encoding="utf-8"))
                self.assertEqual(
                    set(manifest["crates"].keys()),
                    {"ext_vendor", "patched_a", "patched_b", "sub_one", "sub_two"},
                )
                for entry in manifest["crates"].values():
                    self.assertIn("artifacts_sha256", entry)
                    self.assertEqual(len(entry["artifacts_sha256"]), 64)

                for prof in rdc.iter_profile_dirs(target_dir):
                    bdir = prof / "build"
                    if bdir.is_dir():
                        names = {p.name for p in bdir.iterdir()}
                        self.assertNotIn("app", names)
                        self.assertNotIn("shared_proj", names)

                pack_tar(target_dir, archive)

                # 2. Exact hit after simulated fresh checkout (+120s mtime)
                shutil.rmtree(target_dir)
                bump_all_source_mtimes(repo, int(time.time()) + 120)
                unpack_tar(archive, engine_dir)
                self.assertEqual(rdc.main(["restore", "--repo-root", str(repo), "--workspaces", "engine -> target"]), 0)
                out2, err2 = run_cargo_test(engine_dir, locked=True)
                self.assertIn("SUMMARY=7:11:RS_V1:ALPHA_V1:EXTRA_PRESENT:3", out2)
                rebuilt2 = compiled_crates(err2)
                self.assertTrue(
                    rebuilt2.isdisjoint({"ext_vendor", "patched_a", "patched_b", "sub_one", "sub_two"}),
                    f"unexpected vendor rebuild: {rebuilt2}",
                )
                self.assertTrue({"shared_proj", "app"}.issubset(rebuilt2))

                # 3. Backdated vendor .rs edit (2020-01-01) -> rebuilds patched_a + renamed-lib patched_b; ext_vendor stays cached
                patched_a_rs = repo / "engine" / "vendor" / "patched_a" / "src" / "lib.rs"
                write_file(
                    patched_a_rs,
                    'include!(concat!(env!("OUT_DIR"), "/gen.rs"));\n'
                    'pub fn code_ver() -> &\'static str { "RS_V2" }\n',
                )
                os.utime(patched_a_rs, (1577836800, 1577836800))

                self.assertEqual(dep_h1, rdc.compute_dep_hash(ws, repo))
                self.assertNotEqual(ven_h1, rdc.compute_vendor_hashes(ws, repo, vroots)[0])

                shutil.rmtree(target_dir)
                unpack_tar(archive, engine_dir)
                self.assertEqual(rdc.main(["restore", "--repo-root", str(repo), "--workspaces", "engine -> target"]), 0)
                out3, err3 = run_cargo_test(engine_dir, locked=True)
                self.assertIn("SUMMARY=7:11:RS_V2:ALPHA_V1:EXTRA_PRESENT:3", out3)
                rebuilt3 = compiled_crates(err3)
                self.assertTrue({"patched_a", "patched_b"}.issubset(rebuilt3))
                self.assertNotIn("ext_vendor", rebuilt3)

                # 4. Backdated build.rs data edit + file deletion inside vendor crate
                write_file(
                    patched_a_rs,
                    'include!(concat!(env!("OUT_DIR"), "/gen.rs"));\n'
                    'pub fn code_ver() -> &\'static str { "RS_V1" }\n',
                )
                data_txt = repo / "engine" / "vendor" / "patched_a" / "data" / "table.txt"
                write_file(data_txt, "ALPHA_V2")
                os.utime(data_txt, (1577836800, 1577836800))
                (repo / "engine" / "vendor" / "patched_a" / "data" / "extra.txt").unlink()

                shutil.rmtree(target_dir)
                unpack_tar(archive, engine_dir)
                self.assertEqual(rdc.main(["restore", "--repo-root", str(repo), "--workspaces", "engine -> target"]), 0)
                out4, err4 = run_cargo_test(engine_dir, locked=True)
                self.assertIn("SUMMARY=7:11:RS_V1:ALPHA_V2:MISSING:3", out4)
                self.assertTrue({"patched_a", "patched_b"}.issubset(compiled_crates(err4)))

                # 5. Corrupt manifest -> conservative invalidation of all vendor crates
                write_file(data_txt, "ALPHA_V1")
                write_file(repo / "engine" / "vendor" / "patched_a" / "data" / "extra.txt", "EXTRA_PRESENT")
                shutil.rmtree(target_dir)
                unpack_tar(archive, engine_dir)
                (target_dir / rdc.MANIFEST_NAME).write_text("{corrupt json", encoding="utf-8")
                self.assertEqual(rdc.main(["restore", "--repo-root", str(repo), "--workspaces", "engine -> target"]), 0)
                out5, err5 = run_cargo_test(engine_dir, locked=True)
                self.assertIn("SUMMARY=7:11:RS_V1:ALPHA_V1:EXTRA_PRESENT:3", out5)
                self.assertTrue({"ext_vendor", "patched_a", "patched_b", "sub_one", "sub_two"}.issubset(compiled_crates(err5)))

                # 6. Shared multi-crate vendor dir (`multi/sub_one` + `sub_two`): removing one sibling's
                #    artifacts (layout-agnostic) must invalidate the entire shared vendor dir.
                shutil.rmtree(target_dir)
                unpack_tar(archive, engine_dir)
                sub_two_pkg = {"name": "sub_two", "targets": [{"name": "sub_two", "kind": ["lib"]}]}
                removed_sub = rdc.remove_packages_from_target(target_dir, [sub_two_pkg])
                self.assertGreater(removed_sub, 0, "expected sub_two artifacts to be removed")
                self.assertEqual(rdc.main(["restore", "--repo-root", str(repo), "--workspaces", "engine -> target"]), 0)
                _, err6 = run_cargo_test(engine_dir, locked=True)
                self.assertTrue({"sub_one", "sub_two"}.issubset(compiled_crates(err6)))

                # 7. Virtual engine/Cargo.toml edit rotates Level-2 dep_hash
                eng_toml = repo / "engine" / "Cargo.toml"
                eng_toml.write_text(
                    eng_toml.read_text(encoding="utf-8") + "\n[profile.release]\nopt-level = 2\n",
                    encoding="utf-8",
                )
                self.assertNotEqual(dep_h1, rdc.compute_dep_hash(ws, repo))
        finally:
            if prev_color is None:
                os.environ.pop("CARGO_TERM_COLOR", None)
            else:
                os.environ["CARGO_TERM_COLOR"] = prev_color

    def test_swapped_artifact_detected_even_with_matching_manifest_and_timestamps(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            repo = make_fixture_repo(tmp_path / "repo")
            engine_dir = repo / "engine"
            target_dir = engine_dir / "target"

            # Build V1 and save its target dir
            run_cargo_test(engine_dir)
            self.assertEqual(rdc.main(["prune", "--repo-root", str(repo), "--workspaces", "engine -> target"]), 0)
            v1_archive = tmp_path / "v1.tar"
            pack_tar(target_dir, v1_archive)

            # Build V2 with modified patched_a OUT_DIR output (`ALPHA_POISON`)
            data_txt = repo / "engine" / "vendor" / "patched_a" / "data" / "table.txt"
            write_file(data_txt, "ALPHA_POISON")
            run_cargo_test(engine_dir)
            # Capture the V2 generated `gen.rs` bytes, then restore source back to V1
            v2_gen_files = list(target_dir.rglob("gen.rs"))
            self.assertTrue(v2_gen_files)
            v2_gen_bytes = v2_gen_files[0].read_bytes()
            write_file(data_txt, "ALPHA_V1")

            # Unpack V1 archive (with V1 manifest & timestamps!), but swap V2's gen.rs into V1's target
            shutil.rmtree(target_dir)
            unpack_tar(v1_archive, engine_dir)
            for gen_f in target_dir.rglob("gen.rs"):
                st = gen_f.stat()
                gen_f.write_bytes(v2_gen_bytes)
                os.utime(gen_f, (st.st_atime, st.st_mtime))

            # restore MUST catch the swapped artifact via `artifacts_sha256` and force rebuild!
            self.assertEqual(rdc.main(["restore", "--repo-root", str(repo), "--workspaces", "engine -> target"]), 0)
            out, err = run_cargo_test(engine_dir, locked=True)
            self.assertIn("SUMMARY=7:11:RS_V1:ALPHA_V1:EXTRA_PRESENT:3", out)
            self.assertTrue({"patched_a", "patched_b"}.issubset(compiled_crates(err)))

    def test_stale_cargo_lock_not_mutated_by_restore(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            repo = make_fixture_repo(tmp_path / "repo")
            engine_dir = repo / "engine"
            target_dir = engine_dir / "target"

            # Initial build generates a valid engine/Cargo.lock
            run_cargo_test(engine_dir)
            self.assertEqual(rdc.main(["prune", "--repo-root", str(repo), "--workspaces", "engine -> target"]), 0)
            lock_path = engine_dir / "Cargo.lock"
            original_lock_bytes = lock_path.read_bytes()

            # Make Cargo.lock stale by changing app's version in Cargo.toml without updating Cargo.lock
            app_toml = engine_dir / "app" / "Cargo.toml"
            app_toml.write_text(app_toml.read_text(encoding="utf-8").replace('version = "0.1.0"', 'version = "0.2.0"'), encoding="utf-8")

            # restore MUST NOT mutate Cargo.lock and MUST discard target cleanly
            rc = rdc.main(["restore", "--repo-root", str(repo), "--workspaces", "engine -> target"])
            self.assertEqual(rc, 0)
            self.assertEqual(lock_path.read_bytes(), original_lock_bytes, "restore mutated stale Cargo.lock!")
            self.assertFalse(target_dir.exists(), "stale-lock restore should discard cached target")

            # Subsequent --locked build MUST fail cleanly
            with self.assertRaises(AssertionError):
                run_cargo_test(engine_dir, locked=True)

    def test_deleted_cargo_lock_not_recreated_by_restore(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            repo = make_fixture_repo(tmp_path / "repo")
            engine_dir = repo / "engine"
            target_dir = engine_dir / "target"

            # Initial build generates a valid engine/Cargo.lock and pruned target cache
            run_cargo_test(engine_dir)
            self.assertEqual(rdc.main(["prune", "--repo-root", str(repo), "--workspaces", "engine -> target"]), 0)
            lock_path = engine_dir / "Cargo.lock"
            self.assertTrue(lock_path.is_file())

            # Delete Cargo.lock (simulating a PR that removes a tracked lockfile)
            lock_path.unlink()
            self.assertFalse(lock_path.exists())

            # restore MUST pass --locked unconditionally, NOT recreate Cargo.lock, and discard target
            rc = rdc.main(["restore", "--repo-root", str(repo), "--workspaces", "engine -> target"])
            self.assertEqual(rc, 0)
            self.assertFalse(lock_path.exists(), "restore recreated deleted Cargo.lock!")
            self.assertFalse(target_dir.exists(), "deleted-lock restore should discard cached target")

            # Subsequent --locked build MUST reject the missing lockfile
            with self.assertRaises(AssertionError):
                run_cargo_test(engine_dir, locked=True)

    def test_dual_workspace_restore_and_prune(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            repo = make_fixture_repo(tmp_path / "repo")
            ws_spec = ". -> target\nengine -> target"

            run_cargo_test(repo)
            run_cargo_test(repo / "engine")
            self.assertEqual(rdc.main(["prune", "--repo-root", str(repo), "--workspaces", ws_spec]), 0)

            root_manifest = json.loads((repo / "target" / rdc.MANIFEST_NAME).read_text(encoding="utf-8"))
            eng_manifest = json.loads((repo / "engine" / "target" / rdc.MANIFEST_NAME).read_text(encoding="utf-8"))
            self.assertEqual(set(root_manifest["crates"].keys()), {"ext_vendor"})
            self.assertEqual(
                set(eng_manifest["crates"].keys()),
                {"ext_vendor", "patched_a", "patched_b", "sub_one", "sub_two"},
            )

            # Bump all source mtimes and restore both workspaces at once
            bump_all_source_mtimes(repo, int(time.time()) + 120)
            self.assertEqual(rdc.main(["restore", "--repo-root", str(repo), "--workspaces", ws_spec]), 0)
            _, err_root = run_cargo_test(repo, locked=True)
            _, err_eng = run_cargo_test(repo / "engine", locked=True)
            self.assertNotIn("ext_vendor", compiled_crates(err_root))
            self.assertTrue(
                compiled_crates(err_eng).isdisjoint({"ext_vendor", "patched_a", "patched_b", "sub_one", "sub_two"})
            )

    def test_partial_workspace_job_tracks_unbuilt_vendor_without_false_invalidation(self):
        """Mirrors engine-play-tests building `-p nvf-play` while `nvforever` depends on `wgpu-ffx`."""
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            repo = make_fixture_repo(tmp_path / "repo")
            # Add a second workspace member `other_app` depending on a vendor crate `unused_vendor`
            write_file(
                repo / "engine" / "vendor" / "unused_vendor" / "Cargo.toml",
                '[package]\nname = "unused_vendor"\nversion = "0.1.0"\nedition = "2021"\n',
            )
            write_file(
                repo / "engine" / "vendor" / "unused_vendor" / "src" / "lib.rs",
                "pub fn unused() -> u32 { 99 }\n",
            )
            write_file(
                repo / "engine" / "other_app" / "Cargo.toml",
                '[package]\nname = "other_app"\nversion = "0.1.0"\nedition = "2021"\n\n'
                '[dependencies]\nunused_vendor = { path = "../vendor/unused_vendor" }\n',
            )
            write_file(
                repo / "engine" / "other_app" / "src" / "lib.rs",
                "pub fn other() -> u32 { unused_vendor::unused() }\n",
            )
            eng_toml = repo / "engine" / "Cargo.toml"
            eng_toml.write_text(
                eng_toml.read_text(encoding="utf-8")
                .replace('members = ["app"]', 'members = ["app", "other_app"]')
                .replace(
                    '"vendor/multi/sub_two"]',
                    '"vendor/multi/sub_two", "vendor/unused_vendor"]',
                ),
                encoding="utf-8",
            )

            engine_dir = repo / "engine"
            target_dir = engine_dir / "target"
            archive = tmp_path / "partial.tar"

            # Build ONLY `-p app` (so `unused_vendor` is never compiled)
            run_cargo_test(engine_dir, package="app")
            self.assertEqual(rdc.main(["prune", "--repo-root", str(repo), "--workspaces", "engine -> target"]), 0)
            manifest = json.loads((target_dir / rdc.MANIFEST_NAME).read_text(encoding="utf-8"))
            self.assertNotIn("unused_vendor", manifest["crates"])
            self.assertIn("unused_vendor", manifest["unbuilt"])
            pack_tar(target_dir, archive)

            # Restore after mtime bump -> must report cache-valid=true and rebuild ZERO vendor crates
            shutil.rmtree(target_dir)
            bump_all_source_mtimes(repo, int(time.time()) + 120)
            unpack_tar(archive, engine_dir)
            gh_out = tmp_path / "restore_out.txt"
            with mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(gh_out)}):
                self.assertEqual(rdc.main(["restore", "--repo-root", str(repo), "--workspaces", "engine -> target"]), 0)
            self.assertIn("cache-valid=true", gh_out.read_text(encoding="utf-8"))
            _, err = run_cargo_test(engine_dir, locked=True, package="app")
            self.assertTrue(
                compiled_crates(err).isdisjoint({"ext_vendor", "patched_a", "patched_b", "sub_one", "sub_two", "unused_vendor"}),
                f"unexpected vendor rebuild on partial-workspace restore: {compiled_crates(err)}",
            )

            # Planting stray artifacts for an unbuilt package must fail closed (`cache-valid=false`).
            shutil.rmtree(target_dir)
            unpack_tar(archive, engine_dir)
            profs = rdc.iter_profile_dirs(target_dir)
            self.assertTrue(profs)
            write_file(profs[0] / "deps" / "libunused_vendor-deadbeef.rlib", "stray")
            gh_out2 = tmp_path / "restore_out2.txt"
            with mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(gh_out2)}):
                self.assertEqual(rdc.main(["restore", "--repo-root", str(repo), "--workspaces", "engine -> target"]), 0)
            self.assertIn("cache-valid=false", gh_out2.read_text(encoding="utf-8"))
            self.assertFalse((profs[0] / "deps" / "libunused_vendor-deadbeef.rlib").exists())

    def test_no_rerun_if_changed_build_script_preserves_precalculated_witness(self):
        """Mirrors engine/vendor/naga and wgpu-hal whose build.rs emits no rerun-if-changed."""
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            repo = make_fixture_repo(tmp_path / "repo")
            # Add a vendored crate whose build.rs emits cfg flags WITHOUT cargo:rerun-if-changed.
            write_file(
                repo / "engine" / "vendor" / "no_rerun_cfg" / "Cargo.toml",
                '[package]\nname = "no_rerun_cfg"\nversion = "0.1.0"\nedition = "2021"\n',
            )
            write_file(
                repo / "engine" / "vendor" / "no_rerun_cfg" / "build.rs",
                'fn main() {\n    println!("cargo:rustc-check-cfg=cfg(custom_alias)");\n    println!("cargo:rustc-cfg=custom_alias");\n}\n',
            )
            write_file(
                repo / "engine" / "vendor" / "no_rerun_cfg" / "src" / "lib.rs",
                "#[cfg(custom_alias)]\npub fn alias_val() -> u32 { 42 }\n",
            )
            eng_toml = repo / "engine" / "Cargo.toml"
            eng_toml.write_text(
                eng_toml.read_text(encoding="utf-8").replace(
                    '"vendor/multi/sub_two"]',
                    '"vendor/multi/sub_two", "vendor/no_rerun_cfg"]',
                ),
                encoding="utf-8",
            )
            app_toml = repo / "engine" / "app" / "Cargo.toml"
            app_toml.write_text(
                app_toml.read_text(encoding="utf-8")
                + 'no_rerun_cfg = { path = "../vendor/no_rerun_cfg" }\n',
                encoding="utf-8",
            )
            app_rs = repo / "engine" / "app" / "src" / "lib.rs"
            app_rs.write_text(
                app_rs.read_text(encoding="utf-8").replace(
                    'sub_one::one() + sub_two::two()',
                    'sub_one::one() + sub_two::two() + no_rerun_cfg::alias_val()',
                ),
                encoding="utf-8",
            )

            # Backdate initial checkout files by 5s (just like actions/checkout finishes before cargo compiles).
            bump_all_source_mtimes(repo, int(time.time()) - 5)
            # Give src/lib.rs a distinct sub-second mtime so it becomes Cargo's Precalculated witness.
            witness_src = repo / "engine" / "vendor" / "no_rerun_cfg" / "src" / "lib.rs"
            witness_ns = (int(time.time()) - 4) * 1_000_000_000 + 345_678_900
            os.utime(witness_src, ns=(witness_ns, witness_ns))

            engine_dir = repo / "engine"
            target_dir = engine_dir / "target"
            archive = tmp_path / "precalc.tar"

            out1, _ = run_cargo_test(engine_dir)
            self.assertIn("SUMMARY=7:11:RS_V1:ALPHA_V1:EXTRA_PRESENT:45", out1)
            self.assertEqual(rdc.main(["prune", "--repo-root", str(repo), "--workspaces", "engine -> target"]), 0)

            manifest = json.loads((target_dir / rdc.MANIFEST_NAME).read_text(encoding="utf-8"))
            pw = manifest["crates"]["no_rerun_cfg"].get("precalc_witness")
            self.assertIsInstance(pw, dict)
            self.assertEqual(pw["rel"], "src/lib.rs")
            pack_tar(target_dir, archive)

            # Simulate fresh checkout (+120s mtime) -> restore MUST preserve exact Precalculated witness
            # so Cargo does NOT re-run build.rs or recompile no_rerun_cfg!
            shutil.rmtree(target_dir)
            bump_all_source_mtimes(repo, int(time.time()) + 120)
            unpack_tar(archive, engine_dir)
            self.assertEqual(rdc.main(["restore", "--repo-root", str(repo), "--workspaces", "engine -> target"]), 0)
            out2, err2 = run_cargo_test(engine_dir, locked=True)
            self.assertIn("SUMMARY=7:11:RS_V1:ALPHA_V1:EXTRA_PRESENT:45", out2)
            self.assertNotIn(
                "no_rerun_cfg",
                compiled_crates(err2),
                f"no_rerun_cfg unexpectedly rebuilt despite Precalculated witness: {compiled_crates(err2)}",
            )


if __name__ == "__main__":
    unittest.main()
