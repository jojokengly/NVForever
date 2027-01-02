"""Tests for the AppImage (tools/release/appimage.sh, tools/release/appimage/, #6630,
docs/design/linux-appimage.md).

- AppRun's choice of program, run in a fake tree with stub programs (Linux, no network);
- the desktop file and metainfo agree on the id;
- with NVF_APPIMAGE_BUILD=1 (ci.yml's appimage job): a whole AppImage built by appimage.sh
  from a stub tarball, started unpacked (no FUSE); with NVF_APPIMAGE_MOUNT=1 too, started
  mounted (needs FUSE and a setuid fusermount3).
"""

import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
HERE = ROOT / "tools" / "release" / "appimage"
ID = "io.github.lootjunkieazza.NVForever"
PROGRAMS = ["nvforever", "nvforever-launcher", "nvf-viewer", "fnvtool"]
LINUX = sys.platform.startswith("linux") and shutil.which("sh") is not None


def stub_programs(folder: Path) -> None:
    """Each program prints its name and arguments; the wrappers are the real ones."""
    folder.mkdir(parents=True, exist_ok=True)
    for p in PROGRAMS:
        f = folder / p
        f.write_text(f'#!/bin/sh\necho "{p} $*"\n')
        f.chmod(0o755)
    for w in ["nvforever.sh", "nvf-viewer.sh"]:
        shutil.copy(ROOT / "tools" / "release" / w, folder / w)
        (folder / w).chmod(0o755)


@unittest.skipUnless(LINUX, "AppRun is a Linux shell script")
class AppRunTest(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp())
        self.tree = self.tmp / "tree"
        stub_programs(self.tree / "usr" / "lib" / "nvforever")
        shutil.copy(HERE / "AppRun", self.tree / "AppRun")
        (self.tree / "AppRun").chmod(0o755)
        self.home = self.tmp / "home"
        # Only the tools AppRun uses: no notify-send, zenity or kdialog, so a test never pops
        # a notice on the desktop it runs on.
        self.bin = self.tmp / "bin"
        self.bin.mkdir()
        for tool in ["sh", "dirname", "basename", "sed", "sort", "head", "getconf", "ldd", "tr", "date", "mkdir", "cat", "readlink"]:
            found = shutil.which(tool)
            if found:
                (self.bin / tool).symlink_to(found)

    def tearDown(self) -> None:
        shutil.rmtree(self.tmp, ignore_errors=True)

    def run_apprun(self, *args: str, argv0: str | None = None, appimage: str | None = None, appdir: bool | str = True,
                   script: Path | None = None, **extra: str | None):
        """AppRun with the runtime's variables as given; `extra` sets (or, as None, removes)
        more. The log goes to an absolute XDG_STATE_HOME in the temp folder, never the
        developer's own (self.log)."""
        env = {k: v for k, v in os.environ.items() if k not in ("APPDIR", "APPIMAGE", "ARGV0")}
        env["NVFOREVER_HOME"] = str(self.home)
        env["XDG_STATE_HOME"] = str(self.tmp / "state")
        env["PATH"] = str(self.bin)
        if appdir is True:
            env["APPDIR"] = str(self.tree)
        elif appdir:
            env["APPDIR"] = appdir
        if appimage is not None:
            env["APPIMAGE"] = appimage
        if argv0 is not None:
            env["ARGV0"] = argv0
        for k, v in extra.items():
            if v is None:
                env.pop(k, None)
            else:
                env[k] = v
        return subprocess.run([str(script or self.tree / "AppRun"), *args], env=env, capture_output=True, text=True,
                              stdin=subprocess.DEVNULL, cwd=self.tmp)

    @property
    def log(self) -> Path:
        return self.tmp / "state" / "nvforever" / "apprun.log"

    def first_word(self, r) -> str:
        self.assertEqual(r.returncode, 0, r.stderr)
        return r.stdout.split()[0]

    def test_the_file_itself_opens_the_launcher_whatever_its_name(self):
        for name in ["NVForever-x86_64.AppImage", "NVForever-x86_64(1).AppImage", "nvf.AppImage"]:
            r = self.run_apprun(argv0=f"/home/p/Apps/{name}", appimage=f"/home/p/Apps/{name}")
            self.assertEqual(self.first_word(r), "nvforever-launcher", name)

    def test_symlink_names_open_their_program(self):
        file = "/home/p/Apps/NVForever-x86_64.AppImage"
        for link, prog in [("nvforever-launcher", "nvforever-launcher"), ("nvforever-game", "nvforever"),
                           ("nvf-viewer", "nvf-viewer"), ("fnvtool", "fnvtool")]:
            r = self.run_apprun("x", argv0=f"/home/p/bin/{link}", appimage=file)
            self.assertEqual(self.first_word(r), prog, link)

    def test_the_game_and_viewer_get_the_shipped_schemas(self):
        r = self.run_apprun("--game", "--play", appimage="/a/NVForever-x86_64.AppImage", argv0="/a/NVForever-x86_64.AppImage")
        lib = self.tree / "usr" / "lib" / "nvforever"
        self.assertEqual(r.stdout.strip(), f"nvforever --esm-schema {lib}/schemas/fnv --nif-schema {lib}/schemas/nif --play")
        r = self.run_apprun("--viewer", "m.nif", appimage="/a/x.AppImage", argv0="/a/x.AppImage")
        self.assertEqual(r.stdout.strip(), f"nvf-viewer --schema {lib}/schemas/nif m.nif")

    def test_flags_choose_the_program_and_are_dropped(self):
        for flag, prog in [("--launcher", "nvforever-launcher"), ("--game", "nvforever"), ("--viewer", "nvf-viewer"), ("--fnvtool", "fnvtool")]:
            # Under AppImageLauncher ARGV0 is the file even through a symlink: the flag decides.
            r = self.run_apprun(flag, "--help", argv0="/a/NVForever-x86_64.AppImage", appimage="/a/NVForever-x86_64.AppImage")
            self.assertEqual(self.first_word(r), prog, flag)
            self.assertNotIn(flag, r.stdout.split()[1:])

    def test_an_unknown_link_name_says_so_and_starts_nothing(self):
        r = self.run_apprun(argv0="/home/p/bin/nvforever", appimage="/a/NVForever-x86_64.AppImage")
        self.assertEqual(r.returncode, 2)
        self.assertEqual(r.stdout, "")
        self.assertIn('Unknown name "nvforever"', r.stderr)
        self.assertIn('Unknown name "nvforever"', self.log.read_text())
        # Never in NVFOREVER_HOME, which no separation check has looked at yet (C5).
        self.assertFalse(self.home.exists())

    def test_no_notice_while_the_updater_tries_the_file_out(self):
        # The launcher starts a downloaded AppImage before it takes the old one's place
        # (update/appimage.rs) and shows what AppRun said itself.
        shown = self.tmp / "shown"
        (self.bin / "notify-send").write_text(f"#!/bin/sh\necho shown >'{shown}'\n")
        (self.bin / "notify-send").chmod(0o755)
        bad = dict(argv0="/b/bad", appimage="/b/x.AppImage")
        r = self.run_apprun(**bad, NVFOREVER_NO_NOTICE="1")
        self.assertEqual((r.returncode, shown.exists()), (2, False))
        self.assertIn("Unknown name", r.stderr)
        self.run_apprun(**bad)
        self.assertTrue(shown.exists())

    def test_the_log_falls_back_to_home_and_is_skipped_without_one(self):
        fake_home = self.tmp / "player"
        r = self.run_apprun(argv0="/b/nvforever", appimage="/b/x.AppImage", XDG_STATE_HOME=None, HOME=str(fake_home))
        self.assertEqual(r.returncode, 2)
        self.assertIn("Unknown name", (fake_home / ".local" / "state" / "nvforever" / "apprun.log").read_text())
        # A relative XDG_STATE_HOME is ignored (the spec's rule) for HOME's folder.
        shutil.rmtree(fake_home)
        r = self.run_apprun(argv0="/b/nvforever", appimage="/b/x.AppImage", XDG_STATE_HOME="rel", HOME=str(fake_home))
        self.assertTrue((fake_home / ".local" / "state" / "nvforever" / "apprun.log").is_file())
        self.assertFalse((self.tmp / "rel").exists())
        # No HOME and no XDG_STATE_HOME: the message, and no file anywhere (C4).
        r = self.run_apprun(argv0="/b/nvforever", appimage="/b/x.AppImage", XDG_STATE_HOME=None, HOME=None)
        self.assertEqual(r.returncode, 2)
        self.assertIn("Unknown name", r.stderr)
        self.assertEqual(sorted(p.name for p in self.tmp.iterdir()), ["bin", "player", "tree"])

    def test_no_log_in_the_portable_home(self):
        # The runtime's <file>.home as HOME may lie in the game folder: no log there (F8).
        file = self.tmp / "game" / "NVForever-x86_64.AppImage"
        portable = Path(f"{file}.home")
        r = self.run_apprun(argv0="/x/bad", appimage=str(file), XDG_STATE_HOME=None, HOME=str(portable))
        self.assertEqual(r.returncode, 2)
        self.assertFalse(portable.exists())
        # Trailing slash on HOME still matches the portable home.
        r = self.run_apprun(argv0="/x/bad", appimage=str(file), XDG_STATE_HOME=None, HOME=f"{portable}/")
        self.assertEqual(r.returncode, 2)
        self.assertFalse(portable.exists())

    def test_unpacked_tree_without_appdir_opens_the_launcher(self):
        # squashfs-root/AppRun after --appimage-extract: no APPDIR, APPIMAGE or ARGV0.
        r = self.run_apprun("a", appdir=False)
        self.assertEqual(r.stdout.strip(), "nvforever-launcher a")
        r = self.run_apprun("--fnvtool", "b", appdir=False)
        self.assertEqual(r.stdout.strip(), "fnvtool b")

    def test_links_into_an_unpacked_tree_open_their_program(self):
        # No APPIMAGE in an unpacked tree: a link's own name still chooses (F1).
        links = self.tmp / "links"
        links.mkdir()
        for link, prog in [("fnvtool", "fnvtool"), ("nvforever-game", "nvforever"), ("AppRun", "nvforever-launcher")]:
            (links / link).symlink_to(self.tree / "AppRun")
            r = self.run_apprun("x", appdir=False, script=links / link)
            self.assertEqual(self.first_word(r), prog, link)
        (links / "other").symlink_to(self.tree / "AppRun")
        self.assertEqual(self.run_apprun(appdir=False, script=links / "other").returncode, 2)

    def test_inherited_runtime_variables_are_dropped(self):
        # A shell started inside another AppImage passes its APPDIR, APPIMAGE and ARGV0 on: this
        # tree's AppRun still runs its own launcher, and the programs see APPDIR as this tree,
        # with no APPIMAGE (C2).
        other = self.tmp / "other"
        stub_programs(other / "usr" / "lib" / "nvforever")
        lib = self.tree / "usr" / "lib" / "nvforever"
        (lib / "nvforever-launcher").write_text('#!/bin/sh\necho "nvforever-launcher APPDIR=$APPDIR APPIMAGE=${APPIMAGE-unset} ARGV0=${ARGV0-unset}"\n')
        r = self.run_apprun(appdir=str(other), appimage="/o/Other.AppImage", argv0="/o/bin/fnvtool")
        self.assertEqual(r.stdout.strip(), f"nvforever-launcher APPDIR={self.tree.resolve()} APPIMAGE=unset ARGV0=unset", r.stderr)
        # This tree's own APPDIR, given through a symlinked path, is kept and exported resolved.
        link = self.tmp / "via"
        link.symlink_to(self.tree)
        r = self.run_apprun(appdir=str(link), appimage="/a/NVForever-x86_64.AppImage", argv0="/a/NVForever-x86_64.AppImage")
        self.assertEqual(r.stdout.strip(), f"nvforever-launcher APPDIR={self.tree.resolve()} APPIMAGE=/a/NVForever-x86_64.AppImage ARGV0=/a/NVForever-x86_64.AppImage")

    def test_an_exported_wrapper_is_ignored(self):
        # `wrapper` from the environment never replaces the program run (C1).
        r = self.run_apprun("--fnvtool", "z", appdir=False, wrapper=str(self.bin / "cat"))
        self.assertEqual(r.stdout.strip(), "fnvtool z")

    def test_a_missing_program_stops_with_a_message(self):
        (self.tree / "usr" / "lib" / "nvforever" / "fnvtool").unlink()
        r = self.run_apprun("--fnvtool", appdir=False)
        self.assertEqual(r.returncode, 1)
        self.assertEqual(r.stdout, "")
        self.assertIn("fnvtool is missing", r.stderr)

    def test_a_missing_wrapper_stops_with_a_message(self):
        # The game and the viewer start through their wrapper: without it the shell's own error
        # would reach nobody who started from a menu.
        for flag, name in [("--game", "nvforever.sh"), ("--viewer", "nvf-viewer.sh")]:
            wrapper = self.tree / "usr" / "lib" / "nvforever" / name
            wrapper.chmod(0o644)
            r = self.run_apprun(flag, appdir=False)
            self.assertEqual((r.returncode, r.stdout), (1, ""), name)
            self.assertIn(f"{name} is missing", r.stderr)
            self.assertIn(f"{name} is missing", self.log.read_text())

    def test_a_link_from_the_browser_reaches_the_launcher(self):
        # The launcher registers the AppImage file with these arguments (nvf-launcher's
        # protocol.rs, `desktop`).
        file = "/home/p/Apps/NVForever-x86_64.AppImage"
        r = self.run_apprun("--add-source", "nvforever://add-source?github=a/b", argv0=file, appimage=file)
        self.assertEqual(r.stdout.strip(), "nvforever-launcher --add-source nvforever://add-source?github=a/b")


class MetadataTest(unittest.TestCase):
    def test_desktop_file_and_metainfo_share_the_id(self):
        desktop = (HERE / f"{ID}.desktop").read_text()
        meta = (HERE / f"{ID}.appdata.xml").read_text()
        self.assertIn(f"<id>{ID}</id>", meta)
        self.assertIn(f'<launchable type="desktop-id">{ID}.desktop</launchable>', meta)
        self.assertIn(f"Icon={ID}\n", desktop)
        self.assertIn(f"StartupWMClass={ID}\n", desktop)
        # The launcher's window names the same id (crates/nvf-launcher/src/main.rs).
        self.assertIn(f'.with_app_id("{ID}")', (ROOT / "crates" / "nvf-launcher" / "src" / "main.rs").read_text())

    def test_the_pins_are_full_sha256(self):
        script = (ROOT / "tools" / "release" / "appimage.sh").read_text()
        pins = re.findall(r"^(APPIMAGETOOL|RUNTIME)_SHA256=([0-9a-f]+)$", script, re.M)
        self.assertEqual(len(pins), 2)
        for name, pin in pins:
            self.assertEqual(len(pin), 64, name)

    def test_the_tag_rule_takes_every_release_tag_and_nothing_else(self):
        # The tag goes into sed and appimagetool's VERSION (D3): the repo's tags v0.1.0..v0.10.2
        # pass, anything with sed or shell syntax does not. Bash's =~ is POSIX ERE, which this
        # pattern writes the same way as Python's re.
        script = (ROOT / "tools" / "release" / "appimage.sh").read_text()
        rule = re.search(r"^TAG_RE='(.*)'$", script, re.M).group(1)
        good = ["v0.1.0", "v0.2.0", "v0.3.0", "v0.4.0", "v0.5.0", "v0.5.1", "v0.6.0", "v0.7.0", "v0.8.0",
                "v0.8.1", "v0.9.0", "v0.9.1", "v0.9.2", "v0.10.0", "v0.10.1", "v0.10.2", "v1.0.0-rc.1", "0.0.1"]
        for tag in good:
            self.assertRegex(tag, rule)
        for tag in ["v1/e", "v1.0;id", "v1.0.0/x/e", "v1 0", "", "v1.0-", "vx"]:
            self.assertNotRegex(tag, rule)

    @unittest.skipUnless(LINUX and shutil.which("bash"), "appimage.sh is a bash script")
    def test_a_bad_tag_stops_the_build_first(self):
        with tempfile.TemporaryDirectory() as t:
            tarball = Path(t) / "x.tar.gz"
            tarball.write_bytes(b"")
            r = subprocess.run([str(ROOT / "tools" / "release" / "appimage.sh"), str(tarball), str(Path(t) / "out"), "v1.0/e"],
                               capture_output=True, text=True)
            self.assertEqual(r.returncode, 1)
            self.assertIn("is not a release tag", r.stderr)
            self.assertEqual(list((Path(t) / "out").iterdir()), [])

    def test_runtime_licence_texts_are_bundled(self):
        lic_dir = ROOT / "tools" / "release" / "licenses" / "appimage-runtime"
        expected = [
            "type2-runtime-LICENSE.txt",
            "libfuse-LGPL2.txt",
            "squashfuse-LICENSE.txt",
            "zstd-LICENSE.txt",
            "zlib-LICENSE.txt",
            "mimalloc-LICENSE.txt",
            "musl-COPYRIGHT.txt",
        ]
        for name in expected:
            path = lic_dir / name
            self.assertTrue(path.is_file(), name)
            self.assertGreater(path.stat().st_size, 0, name)

    def test_release_appimage_job_and_curl_have_timeouts(self):
        release_yml = (ROOT / ".github" / "workflows" / "release.yml").read_text(encoding="utf-8")
        appimage_job = release_yml.split("\n  appimage:\n", 1)[1].split("\n  publish:\n", 1)[0]
        self.assertRegex(appimage_job, r"(?m)^    timeout-minutes: \d+$")
        script = (ROOT / "tools" / "release" / "appimage.sh").read_text(encoding="utf-8")
        self.assertIn("--connect-timeout", script)
        self.assertIn("--max-time", script)


@unittest.skipUnless(LINUX and shutil.which("bash"), "appimage.sh is a bash script")
class ScriptTest(unittest.TestCase):
    """The functions of appimage.sh, which only defines them when it is sourced."""

    def call(self, function: str, argument: str) -> subprocess.CompletedProcess:
        script = str(ROOT / "tools" / "release" / "appimage.sh")
        return subprocess.run(["bash", "-c", 'source "$1"; "$2" "$3"', "-", script, function, argument],
                              capture_output=True, text=True)

    def test_run_paths_that_leave_the_tree_are_refused(self):
        for good in ["$ORIGIN", "$ORIGIN/lib", "${ORIGIN}", "${ORIGIN}/lib", "$ORIGIN:$ORIGIN/lib", "$ORIGIN/..lib"]:
            self.assertEqual(self.call("own_paths", good).returncode, 0, good)
        # An empty entry is the folder the program is started from, and ".." leaves the tree.
        for bad in ["", ":", "$ORIGIN:", ":$ORIGIN", "$ORIGIN::$ORIGIN/lib", "$ORIGIN/..", "$ORIGIN/../lib",
                    "$ORIGIN/lib/../../x", "$ORIGIN:$ORIGIN/..", "$ORIGINAL", "/usr/lib", "$ORIGIN:/usr/lib", "lib", "."]:
            r = self.call("own_paths", bad)
            self.assertEqual((r.returncode, r.stderr), (1, ""), bad)

    def test_the_tag_comes_from_the_tarballs_name(self):
        end = "-x86_64-unknown-linux-gnu.tar.gz"
        for tag in ["v0.10.2", "v1.0.0-rc.1", "v1.0.0-x.1", "v1.0.0-beta-x2"]:
            r = self.call("tag_of", f"NVForever-{tag}{end}")
            self.assertEqual((r.returncode, r.stdout.strip()), (0, tag), r.stderr)
        for other in ["x.tar.gz", f"NVForever-20261224.1{end}", f"Other-v1.0.0{end}", "NVForever-v1.0.0-x86_64-pc-windows-msvc.zip"]:
            r = self.call("tag_of", other)
            self.assertEqual((r.returncode, r.stdout), (0, ""), other)


@unittest.skipUnless(LINUX and os.environ.get("NVF_APPIMAGE_BUILD") == "1", "set NVF_APPIMAGE_BUILD=1 (downloads the pinned tools)")
class BuildTest(unittest.TestCase):
    """A whole AppImage from a stub tarball, as release.yml builds the real one."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.tmp = Path(tempfile.mkdtemp())
        name = "NVForever-v0.0.1-x86_64-unknown-linux-gnu"
        stub_programs(cls.tmp / name)
        (cls.tmp / name / "THIRD-PARTY-LICENSES.txt").write_text("notices\n")
        tarball = cls.tmp / f"{name}.tar.gz"
        with tarfile.open(tarball, "w:gz") as t:
            t.add(cls.tmp / name, arcname=name)
        subprocess.run([str(ROOT / "tools" / "release" / "appimage.sh"), str(tarball), str(cls.tmp / "out")], check=True)
        cls.appimage = cls.tmp / "out" / "NVForever-x86_64.AppImage"

    @classmethod
    def tearDownClass(cls) -> None:
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def start(self, *args: str, mount: bool):
        # The log and the extract-and-run folder stay in the temp folder (a private TMPDIR, not
        # the shared /tmp: docs/linux-appimage.md).
        env = dict(os.environ, NVFOREVER_HOME=str(self.tmp / "home"), NVF_REPORTS="0",
                   XDG_STATE_HOME=str(self.tmp / "state"), TMPDIR=str(self.tmp))
        if not mount:
            env["APPIMAGE_EXTRACT_AND_RUN"] = "1"
        return subprocess.run([str(self.appimage), *args], env=env, capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=120)

    def test_unpacked_run(self):
        r = self.start("--fnvtool", "x", mount=False)
        self.assertEqual(r.stdout.strip(), "fnvtool x", r.stderr)
        r = self.start(mount=False)
        self.assertEqual(r.stdout.strip(), "nvforever-launcher", r.stderr)

    def test_contents(self):
        r = subprocess.run([str(self.appimage), "--appimage-extract"], cwd=self.tmp, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stderr)
        root = self.tmp / "squashfs-root"
        self.assertTrue((root / f"{ID}.desktop").is_file())
        self.assertTrue((root / "usr" / "share" / "applications" / f"{ID}.desktop").is_symlink())
        self.assertIn("X-AppImage-Version=0.0.1", (root / f"{ID}.desktop").read_text())
        meta = (root / "usr" / "share" / "metainfo" / f"{ID}.appdata.xml").read_text()
        self.assertIn('<release version="0.0.1"', meta)
        notices = (root / "usr" / "lib" / "nvforever" / "THIRD-PARTY-LICENSES.txt").read_text(encoding="utf-8")
        for needle in [
            "patches/libfuse/mount.c.diff",
            "probonopd",
            "GNU LESSER GENERAL PUBLIC LICENSE",
            "squashfuse",
            "Meta Platforms",
            "Jean-loup Gailly",
            "Microsoft Corporation",
            "Rich Felker",
        ]:
            self.assertIn(needle, notices)

    @unittest.skipUnless(os.environ.get("NVF_APPIMAGE_MOUNT") == "1", "set NVF_APPIMAGE_MOUNT=1 (needs FUSE)")
    def test_mounted_run(self):
        r = self.start("--fnvtool", "y", mount=True)
        self.assertEqual(r.stdout.strip(), "fnvtool y", r.stderr)


if __name__ == "__main__":
    unittest.main()
