"""`plain_data`: a scenario that counts what loose files add runs on a view of Data without
them (#7901). Made-up files; no game assets."""
import argparse
import errno
import json
import os
import re
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))
from smoke import cli, dataview, runner  # noqa: E402
from smoke.plan import plan  # noqa: E402
from smoke.scenarios import ScenarioError, load, load_text  # noqa: E402

REPO = Path(__file__).resolve().parents[3]
MASTERS = ["FalloutNV.esm", "DeadMoney.esm"]
GAME_FILES = ["falloutnv.ESM", "DeadMoney.esm", "Fallout - Meshes.bsa", "Update.bsa", "DeadMoney - Main.bsa"]
MOD_FILES = ["Mod.esp", "Mod - Main.bsa", "Mod2.bsa", "Model.bsa", "FalloutNV - Hud.bsa", "Other.esp", "notes.txt"]
LOOSE = ["menus/prefabs/JXX/JXX.xml", "MCM/a.json", "MCM/sub/b.json", "Music/song.mp3"]


def scenario(name="tiles", extra="plain_data = true", args='["--play"]'):
    return "\n".join(["[[scenario]]", f'name = "{name}"', 'paths = ["tools/smoke/"]', f"args = {args}",
                      "run_seconds = 1", extra])


def held(view):
    return sorted(p.relative_to(view).as_posix() for p in Path(view).rglob("*") if p.is_file())


class ViewCase(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="nvf plain data ")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.data = self.root / "game" / "Data"
        for f in GAME_FILES + MOD_FILES + LOOSE:
            p = self.data / f
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(f"made up: {f}", encoding="utf-8")
        self.out = self.root / "out"
        self.out.mkdir()
        self.before = self.snapshot()
        environ = {k: v for k, v in os.environ.items() if k != dataview.VIEWS_ENV}
        patch = mock.patch.dict(os.environ, environ, clear=True)
        patch.start()
        self.addCleanup(patch.stop)

    def snapshot(self):
        return {p.relative_to(self.data).as_posix(): (p.read_bytes(), p.stat().st_mtime_ns, p.stat().st_mode)
                for p in self.data.rglob("*") if p.is_file()}

    def build(self, *extra):
        return dataview.build(self.data, self.out, MASTERS, list(extra))


class ViewTests(ViewCase):
    def test_holds_the_masters_and_their_archives_and_nothing_loose(self):
        view = self.build()
        self.assertEqual(view.name, "Data")
        self.assertTrue(view.is_relative_to(self.out))
        self.assertEqual(held(view), sorted(GAME_FILES))
        for f in GAME_FILES:
            self.assertTrue(os.path.samefile(view / f, self.data / f), f"{f}: a link, not a copy")
        self.assertEqual(self.snapshot(), self.before, "the game folder is as it was")

    def test_holds_what_the_scenario_names(self):
        self.assertEqual(held(self.build("mod.ESP", "mcm")),
                         sorted([*GAME_FILES, "Mod.esp", "Mod - Main.bsa", "Mod2.bsa", "MCM/a.json", "MCM/sub/b.json"]))
        self.assertEqual(held(self.build("MCM\\sub/B.json")), sorted([*GAME_FILES, "MCM/sub/b.json"]))
        self.assertEqual(held(self.build()), sorted(GAME_FILES), "another set of files is another view")

    def test_a_name_that_is_not_in_data_or_leads_out_of_it_is_refused(self):
        (self.root / "game" / "secret.txt").write_text("x", encoding="utf-8")
        for name in ("Gone.esp", "../secret.txt", "MCM/../../secret.txt", ""):
            with self.subTest(name=name), self.assertRaises(dataview.ViewError):
                self.build(name)

    def test_a_view_is_brought_up_to_date(self):
        view = self.build("MCM")
        kept = (view / "DeadMoney.esm").lstat().st_ino
        # The game was updated (a new file in the old one's place), a mod file went, and
        # something was left in the view.
        (self.data / "Update.bsa").unlink()
        (self.data / "Update.bsa").write_text("newer", encoding="utf-8")
        (self.data / "MCM" / "sub" / "b.json").unlink()
        (view / "menus").mkdir()
        (view / "menus" / "left.xml").write_text("left", encoding="utf-8")
        now = self.snapshot()
        self.assertEqual(self.build("MCM"), view)
        self.assertEqual(held(view), sorted([*GAME_FILES, "MCM/a.json"]))
        self.assertEqual((view / "Update.bsa").read_text(encoding="utf-8"), "newer")
        self.assertEqual((view / "DeadMoney.esm").lstat().st_ino, kept, "a right link is left alone")
        self.assertFalse((view / "menus").exists())
        self.assertEqual(self.snapshot(), now, "removing links leaves the game's files")

    def test_a_folder_link_in_a_view_is_removed_without_what_it_leads_to(self):
        view = self.build()
        try:
            os.symlink(self.data / "MCM", view / "MCM", target_is_directory=True)
        except OSError as e:
            self.skipTest(f"no symbolic links here: {e}")
        self.build()
        self.assertFalse(os.path.lexists(view / "MCM"))
        self.assertEqual(self.snapshot(), self.before)

    def test_without_hard_links_it_uses_symbolic_ones(self):
        try:
            os.symlink(self.data / "Update.bsa", self.root / "probe")
        except OSError as e:
            self.skipTest(f"no symbolic links here: {e}")
        with mock.patch.object(dataview.os, "link", side_effect=OSError(errno.EXDEV, "another drive")):
            view = self.build()
        self.assertEqual(held(view), sorted(GAME_FILES))
        self.assertTrue((view / "Update.bsa").is_symlink())
        self.assertEqual(self.snapshot(), self.before)

    def test_without_either_link_it_says_why_and_copies_nothing(self):
        with mock.patch.object(dataview.os, "link", side_effect=OSError(errno.EXDEV, "another drive")), \
             mock.patch.object(dataview.os, "symlink", side_effect=OSError(errno.EPERM, "no privilege")), \
             self.assertRaises(dataview.ViewError) as e:
            self.build()
        for said in ("another drive", "no privilege", dataview.VIEWS_ENV):
            self.assertIn(said, str(e.exception))
        self.assertEqual([p for p in self.out.rglob("*") if p.is_file()], [])

    def test_the_views_go_where_the_variable_says_but_never_in_the_game_folder(self):
        with mock.patch.dict(os.environ, {dataview.VIEWS_ENV: str(self.root / "views")}):
            self.assertTrue(self.build().is_relative_to(self.root / "views"))
        for inside in (self.root / "game" / "views", self.data):
            with self.subTest(inside=inside), mock.patch.dict(os.environ, {dataview.VIEWS_ENV: str(inside)}), \
                 self.assertRaises(dataview.ViewError):
                self.build()
        with self.assertRaises(dataview.ViewError):
            dataview.build(self.data, self.root / "game" / "out", MASTERS)
        self.assertEqual(sorted(p.name for p in (self.root / "game").iterdir()), ["Data"])
        self.assertEqual(self.snapshot(), self.before)

    def test_no_data_folder_is_a_reason(self):
        with self.assertRaises(dataview.ViewError):
            dataview.build(self.root / "gone" / "Data", self.out, MASTERS)

    def test_the_base_archives_are_the_engines(self):
        text = (REPO / "crates" / "fnv-vfs" / "src" / "lib.rs").read_text(encoding="utf-8")
        listed = re.search(r"DEFAULT_ARCHIVE_LIST[^=]*=\s*\[(.*?)\];", text, re.S)
        self.assertEqual([*re.findall(r'"([^"]+)"', listed[1]), "Update.bsa"], list(dataview.BASE_ARCHIVES))


class RunTests(ViewCase):
    """The runner with a stand-in for the game, which prints what it was given."""

    def setUp(self):
        super().setUp()
        child = self.root / "child.py"
        child.write_text("import json, os, sys\nfrom pathlib import Path\n"
                         "data = Path(sys.argv[sys.argv.index('--data') + 1])\n"
                         "ini = Path(os.environ['NVFOREVER_HOME'], 'NVForever.ini').read_text(encoding='utf-8')\n"
                         "print('receipt ' + json.dumps({'data': str(data), 'argv': sys.argv[1:], 'ini': ini,"
                         " 'held': sorted(p.name for p in data.iterdir())}))\nprint('run finished')\n", encoding="utf-8")
        if os.name == "nt":
            self.exe = self.root / "child.cmd"
            self.exe.write_text(f'@"{sys.executable}" "{child}" %*\n', encoding="utf-8")
        else:
            self.exe = self.root / "child.sh"
            self.exe.write_text(f'#!/bin/sh\nexec "{sys.executable}" "{child}" "$@"\n', encoding="utf-8")
            self.exe.chmod(0o755)

    def run_scenes(self, text):
        suite = load_text(text)
        env = runner.Env(repo=self.root, out=self.out, exe=self.exe, data=str(self.data), fnvtool=None,
                         say=lambda _: None, masters=MASTERS)
        return cli.run_launches(plan(suite, suite.scenarios), env, None, 1, argparse.Namespace(context=3), lambda _: None)

    def receipt(self, name):
        lines = (self.out / f"{name}.log").read_text(encoding="utf-8").splitlines()
        return json.loads(next(x for x in lines if x.startswith("receipt "))[len("receipt "):])

    def test_only_the_scenario_that_asks_gets_the_view(self):
        verdicts = self.run_scenes(scenario() + "\n" + scenario("whole", ""))
        self.assertEqual([v.status for v in verdicts], ["PASS", "PASS"])
        plain, whole = self.receipt("tiles"), self.receipt("whole")
        self.assertEqual(plain["held"], sorted(GAME_FILES))
        self.assertEqual(plain["argv"].count("--data"), 1, "the run passes --data still, which keeps reports off")
        self.assertIn(f"Path={Path(plain['data']).parent}", plain["ini"], "the home's INI names the same folder")
        self.assertEqual(whole["data"], str(self.data))

    def test_where_no_view_can_be_made_it_skips_and_launches_nothing(self):
        with mock.patch.object(dataview.os, "link", side_effect=OSError(errno.EXDEV, "another drive")), \
             mock.patch.object(dataview.os, "symlink", side_effect=OSError(errno.EPERM, "no privilege")), \
             mock.patch.object(runner.subprocess, "Popen", side_effect=AssertionError("launched")) as start:
            verdicts = self.run_scenes(scenario())
        start.assert_not_called()
        self.assertEqual([v.status for v in verdicts], ["SKIP"])
        self.assertIn("another drive", verdicts[0].reason)


class ScenarioTests(unittest.TestCase):
    def test_parsed_and_refused(self):
        self.assertTrue(load_text(scenario()).scenarios[0].plain_data)
        self.assertFalse(load_text(scenario(extra="")).scenarios[0].plain_data)
        with self.assertRaises(ScenarioError):
            load_text(scenario(extra='plain_data = "yes"'))
        with self.assertRaises(ScenarioError):
            load_text(scenario(extra='plain_data = true\nrequires = ["X"]', args='["--data", "{env:X}"]'))
        with self.assertRaises(ScenarioError):
            load_text('[[scenario]]\nname = "t"\nkind = "tool"\npaths = ["a"]\ncommands = [["x"]]\nplain_data = true')

    def test_a_shared_launch_has_one_data_folder(self):
        def two(a, b):
            return load_text(scenario("a", f'launch = "both"\n{a}') + "\n" + scenario("b", f'launch = "both"\n{b}'))

        suite = two("plain_data = true", "plain_data = true")
        self.assertTrue(plan(suite, suite.scenarios)[0].plain_data)
        with self.assertRaises(ScenarioError):
            two("plain_data = true", "")
        with self.assertRaises(ScenarioError):
            two("plain_data = true", 'plain_data = true\ndata_files = ["MCM"]')

    def test_the_scenes_that_count_loose_files_ask_for_it(self):
        scenes = load(REPO / "tools" / "smoke" / "scenarios").by_name()
        for name in ("ui-mod-tile-drawn", "ui-typewriter-tile-script", "ui-texoffset-alphamap", "native-mcm-pages", "native-mcm-pages-load"):
            with self.subTest(name=name):
                self.assertTrue(scenes[name].plain_data)
                self.assertEqual([e.label for e in scenes[name].all_expectations() if e.known_failing], [])


if __name__ == "__main__":
    unittest.main()
