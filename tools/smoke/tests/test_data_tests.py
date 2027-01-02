"""`python tools/smoke data-tests` (#7913): it reads docs/game-data-tests.md's table, runs
one `cargo test` per test binary with NVF_REQUIRE_GAME_DATA=1 and prints one PASS/FAIL
line each, with the failing tests' names. A fake cargo (a Python script) stands in for
cargo: it records how it was called and prints what a test binary would."""

import json
import os
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools" / "smoke"))

from smoke import datatests  # noqa: E402

TABLE = """\
# Tests that need game data

<!-- game-data-tests:begin (crates/nvf-test-data/tests/list.rs checks this table) -->
| File | Runs with |
|---|---|
| `crates/a/tests/real_data.rs` | `cargo test --release --locked -p a --test real_data` |
| `crates/g/src/abilities.rs` | `cargo test --release --locked -p g --lib abilities:: -- --include-ignored` |
| `crates/g/tests/radio_data.rs` | `cargo test --release --locked -p g --test integration radio_data::` |
| `crates/g/tests/dialogue_data.rs` | `cargo test --release --locked -p g --test integration dialogue_data::` |
<!-- game-data-tests:end -->
"""

# The fake cargo: appends its arguments and the two variables to calls.jsonl, then prints
# what the script `behaviour.json` gives for its `-p` package (default: one test passing).
FAKE = textwrap.dedent("""\
    import json, os, sys
    here = os.path.dirname(os.path.abspath(__file__))
    args = sys.argv[1:]
    with open(os.path.join(here, "calls.jsonl"), "a") as f:
        f.write(json.dumps({"args": args, "require": os.environ.get("NVF_REQUIRE_GAME_DATA"),
                            "data": os.environ.get("FNVLAB_DATA_DIR")}) + "\\n")
    with open(os.path.join(here, "behaviour.json")) as f:
        behaviour = json.load(f)
    pkg = args[args.index("-p") + 1]
    target = "lib" if "--lib" in args else args[args.index("--test") + 1]
    b = behaviour.get(pkg + ":" + target, {"out": "test x ... ok\\ntest result: ok. 1 passed; 0 failed; 0 ignored", "code": 0})
    sys.stdout.write(b["out"] + "\\n")
    sys.exit(b["code"])
""")


class DataTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.repo = Path(self.tmp.name) / "repo"
        (self.repo / "docs").mkdir(parents=True)
        (self.repo / "docs" / "game-data-tests.md").write_text(TABLE, encoding="utf-8")
        self.bin = Path(self.tmp.name) / "fake"
        self.bin.mkdir()
        (self.bin / "cargo.py").write_text(FAKE, encoding="utf-8")
        self.behave({})

    def tearDown(self):
        self.tmp.cleanup()

    def behave(self, b):
        (self.bin / "behaviour.json").write_text(json.dumps(b), encoding="utf-8")

    def run_it(self, environ=None):
        lines = []
        code = datatests.run(self.repo, "/data/Data", [sys.executable, str(self.bin / "cargo.py")],
                             environ if environ is not None else {"PATH": os.environ.get("PATH", "")}, lines.append)
        calls = [json.loads(x) for x in (self.bin / "calls.jsonl").read_text().splitlines()]
        return code, lines, calls

    def test_one_cargo_test_per_binary_with_every_rows_filter(self):
        code, lines, calls = self.run_it()
        self.assertEqual(code, 0, lines)
        self.assertEqual([c["args"] for c in calls], [
            ["test", "--release", "--locked", "-p", "a", "--test", "real_data"],
            ["test", "--release", "--locked", "-p", "g", "--lib", "--", "abilities::", "--include-ignored"],
            ["test", "--release", "--locked", "-p", "g", "--test", "integration", "--", "radio_data::", "dialogue_data::"],
        ])
        self.assertEqual(lines[1:4], [
            "PASS a --test real_data (1 file): 1 passed",
            "PASS g --lib (1 file): 1 passed",
            "PASS g --test integration (2 files): 1 passed",
        ])
        self.assertEqual(lines[-1], "data-tests: 3 of 3 binaries passed")

    def test_a_skip_fails_the_data_folder_is_passed(self):
        _, lines, calls = self.run_it()
        self.assertTrue(all(c["require"] == "1" and c["data"] == "/data/Data" for c in calls))
        self.assertIn("NVF_REQUIRE_GAME_DATA=1", lines[0])

    def test_a_require_value_already_set_is_kept_and_skips_are_counted(self):
        self.behave({"a:real_data": {"out": "game-data test skipped: t: no Data\ntest t ... ok\n"
                                            "test result: ok. 1 passed; 0 failed; 0 ignored", "code": 0}})
        code, lines, calls = self.run_it({"PATH": os.environ.get("PATH", ""), "NVF_REQUIRE_GAME_DATA": "0"})
        self.assertEqual(code, 0)
        self.assertTrue(all(c["require"] == "0" for c in calls))
        self.assertEqual(lines[1], "PASS a --test real_data (1 file): 1 passed; 1 skipped for want of data")

    def test_a_failing_test_is_named_and_the_exit_code_is_1(self):
        out = ("test radio_data::plays ... FAILED\ntest dialogue_data::says ... ok\n"
               "thread 'radio_data::plays' panicked at some game text\n"
               "failures:\n    radio_data::plays\n"
               "test result: FAILED. 1 passed; 1 failed; 0 ignored")
        self.behave({"g:integration": {"out": out, "code": 101}})
        code, lines, _ = self.run_it()
        self.assertEqual(code, 1)
        self.assertIn("FAIL g --test integration (2 files): 1 failed: radio_data::plays", lines)
        # The panic message (which can hold game text) is not printed without --verbose.
        self.assertFalse(any("game text" in x for x in lines))
        self.assertEqual(lines[-1], "data-tests: 2 of 3 binaries passed")

    def test_a_binary_that_does_not_build_fails(self):
        self.behave({"a:real_data": {"out": "error[E0425]: cannot find value", "code": 101}})
        code, lines, _ = self.run_it()
        self.assertEqual(code, 1)
        self.assertIn("FAIL a --test real_data (1 file): cargo exited 101 before any test failed (did it build?)", lines)

    def test_filters_that_match_nothing_fail(self):
        self.behave({"a:real_data": {"out": "", "code": 0}})
        code, lines, _ = self.run_it()
        self.assertEqual(code, 1)
        self.assertIn("FAIL a --test real_data (1 file): no test ran: the filters match nothing", lines)

    def test_a_result_line_with_0_passed_fails(self):
        # What cargo prints when the filters match nothing: a result line, all filtered out.
        self.behave({"g:integration": {"out": "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; "
                                               "0 measured; 412 filtered out; finished in 0.00s", "code": 0}})
        code, lines, _ = self.run_it()
        self.assertEqual(code, 1)
        self.assertIn("FAIL g --test integration (2 files): no test ran: the filters match nothing", lines)

    def test_nothing_is_written_into_the_repo(self):
        before = sorted(p for p in self.repo.rglob("*"))
        self.run_it()
        self.assertEqual(sorted(p for p in self.repo.rglob("*")), before)

    def test_a_table_without_markers_stops_the_run(self):
        (self.repo / "docs" / "game-data-tests.md").write_text("# nothing\n", encoding="utf-8")
        lines = []
        self.assertEqual(datatests.run(self.repo, "/d", ["cargo"], {}, lines.append), 2)
        self.assertIn("no table", lines[0])

    def test_a_row_without_a_filter_runs_its_whole_binary(self):
        rows = [("x.rs", "cargo test -p g --test integration radio::"), ("y.rs", "cargo test -p g --test integration")]
        [b] = datatests.binaries(rows)
        self.assertEqual(b.command(), ["test", "-p", "g", "--test", "integration"])

    def test_the_repos_own_table_reads(self):
        rows = datatests.read_table((ROOT / "docs" / "game-data-tests.md").read_text(encoding="utf-8"))
        groups = datatests.binaries(rows)
        self.assertGreater(len(rows), 20)
        self.assertEqual(sum(len(b.files) for b in groups), len(rows))
        self.assertTrue(all(b.command()[0] == "test" and "-p" in b.command() for b in groups))

    def test_the_cli_knows_the_command(self):
        from smoke import cli
        a = cli.parser().parse_args(["data-tests", "--data", "D", "--cargo", "c"])
        self.assertEqual((a.cmd, a.data, a.cargo), ("data-tests", "D", "c"))

    def test_without_a_data_folder_the_exit_code_is_2(self):
        self.assertIsNone(datatests.data_folder(None, {}))
        self.assertEqual(datatests.data_folder(None, {"FNVLAB_DATA_DIR": "F"}), "F")
        self.assertEqual(datatests.data_folder("G", {"NVF_DATA": "N"}), "G")


if __name__ == "__main__":
    unittest.main()
