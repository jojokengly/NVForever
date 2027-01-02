"""`python tools/smoke known-failing` (#7916): the known_failing marks whose issues are all
closed, for the monthly sweep. The states come from `--states` or a fake `gh`."""

import json
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))

from smoke import sweep  # noqa: E402
from smoke.scenarios import load_text  # noqa: E402

SAMPLE = """
[[scenario]]
name = "a"
source = "s"
areas = ["x"]
run_seconds = 3
exit_known_failing = "#5, crashes at exit"
known_exit = 3
expect = [
  { text = "one", known_failing = "#12, why" },
  { text = "two", known_failing = "#12 and #34" },
  { text = "three", known_failing = { linux = "#56: on Linux" } },
  { text = "four" },
]
"""

# A fake gh: `api graphql` answers from graphql.json (or fails with the cloud session's
# refusal when it is missing); `api repos/.../issues/N` answers from rest.json.
FAKE_GH = textwrap.dedent("""\
    import json, os, re, sys
    here = os.path.dirname(os.path.abspath(__file__))
    with open(os.path.join(here, "calls.txt"), "a") as f:
        f.write(" ".join(sys.argv[1:3]) + "\\n")
    if sys.argv[2] == "graphql":
        p = os.path.join(here, "graphql.json")
        if not os.path.exists(p):
            sys.stderr.write("gh: GitHub GraphQL is not available\\n"); sys.exit(1)
        states = json.load(open(p))
        q = sys.argv[4]
        nums = re.findall(r"i(\\d+): issueOrPullRequest", q)
        repo = {f"i{n}": ({"state": states[n]} if n in states else None) for n in nums}
        print(json.dumps({"data": {"repository": repo}})); sys.exit(0)
    n = sys.argv[2].rsplit("/", 1)[1]
    states = json.load(open(os.path.join(here, "rest.json")))
    if n not in states:
        sys.stderr.write("HTTP 404\\n"); sys.exit(1)
    print(states[n])
""")


class Sweep(unittest.TestCase):
    def setUp(self):
        self.suite = load_text(SAMPLE)
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = Path(self.tmp.name)
        (self.dir / "gh.py").write_text(FAKE_GH, encoding="utf-8")
        self.gh = (sys.executable, str(self.dir / "gh.py"))

    def tearDown(self):
        self.tmp.cleanup()

    def test_every_mark_is_read_with_its_issues(self):
        ms = sweep.marks(self.suite)
        self.assertEqual([(m.label, m.issues()) for m in ms],
                         [("exit code", [5]), ("one", [12]), ("two", [12, 34]), ("three", [56])])

    def test_a_mark_is_listed_only_when_all_its_issues_are_closed(self):
        lines = []
        code = sweep.run(self.suite, {5: "OPEN", 12: "CLOSED", 34: "OPEN", 56: "CLOSED"}, lines.append)
        self.assertEqual(code, 1)
        self.assertEqual(lines[:-1], ['a: "one" (#12 closed): #12, why', 'a: "three" (#56 closed): #56: on Linux'])
        self.assertEqual(lines[-1], "known-failing: 4 marks naming 4 issues; 2 whose issues are all closed")

    def test_none_closed_is_exit_0_and_all_lists_every_mark(self):
        lines = []
        self.assertEqual(sweep.run(self.suite, {5: "OPEN", 12: "OPEN", 34: "OPEN", 56: "OPEN"}, lines.append, everything=True), 0)
        self.assertEqual(len(lines), 5)
        self.assertIn('a: "two" (#12 open, #34 open): #12 and #34', lines)

    def test_one_graphql_call_for_all_the_issues(self):
        (self.dir / "graphql.json").write_text(json.dumps({"5": "OPEN", "12": "CLOSED", "34": "CLOSED", "56": "OPEN"}))
        lines = []
        self.assertEqual(sweep.run(self.suite, None, lines.append, gh=self.gh), 1)
        self.assertEqual((self.dir / "calls.txt").read_text().splitlines(), ["api graphql"])
        self.assertIn('a: "two" (#12 closed, #34 closed): #12 and #34', lines)

    def test_where_graphql_is_refused_one_rest_call_per_issue(self):
        (self.dir / "rest.json").write_text(json.dumps({"5": "closed", "12": "open", "34": "open"}))
        lines = []
        self.assertEqual(sweep.run(self.suite, None, lines.append, gh=self.gh), 1)
        calls = (self.dir / "calls.txt").read_text().splitlines()
        self.assertEqual(calls[0], "api graphql")
        self.assertEqual(len(calls), 1 + 4)
        # #56 is unknown to GitHub (404): not closed, and said so.
        self.assertEqual(lines[0], 'a: "exit code" (#5 closed): #5, crashes at exit')
        self.assertEqual(sweep.line(sweep.marks(self.suite)[3], sweep.states_by_rest([56], self.gh)),
                         'a: "three" (#56 unknown): #56: on Linux')

    def test_a_states_file_and_the_cli(self):
        p = self.dir / "s.json"
        p.write_text(json.dumps({"#12": "closed", "5": "open"}))
        self.assertEqual(sweep.read_states(p), {12: "CLOSED", 5: "OPEN"})
        from smoke import cli
        a = cli.parser().parse_args(["known-failing", "--states", str(p), "--all"])
        self.assertEqual((a.cmd, a.all, a.states), ("known-failing", True, p))

    def test_one_query_names_each_issue(self):
        q = sweep.query([12, 34])
        self.assertIn('repository(owner: "LootJunkieAzza", name: "NVForever")', q)
        self.assertIn("i12: issueOrPullRequest(number: 12)", q)
        self.assertIn("i34: issueOrPullRequest(number: 34)", q)


if __name__ == "__main__":
    unittest.main()
