"""tools/capture/blast_falloff: the in-game scripts' shape, the runner's jobs and the reading of a log."""
import importlib.util
import re
import tempfile
import unittest
from pathlib import Path

FOLDER = Path(__file__).resolve().parent.parent / "blast_falloff"


def load(name):
    # By file: other capture folders have modules of the same names, and the suite runs in one process.
    spec = importlib.util.spec_from_file_location(f"blast_falloff_test_{name}", FOLDER / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


analyze, make_scripts, run_original = load("analyze"), load("make_scripts"), load("run_original")


def scripts(job, cases=None):
    with tempfile.TemporaryDirectory() as d:
        make_scripts.main(d, job, "", cases)
        return {p.name: p.read_text("ascii") for p in Path(d).rglob("*") if p.suffix in (".gek", ".txt")}


class Scripts(unittest.TestCase):
    def test_every_script_is_whole(self):
        for job in make_scripts.JOBS:
            for cases in (None, *make_scripts.parts(job)):
                files = scripts(job, cases)
                for name, text in files.items():
                    depth = 0
                    for line in map(str.strip, text.splitlines()):
                        depth += line.startswith("if ") - (line == "endif")
                        self.assertGreaterEqual(depth, 0, name)
                        log = re.search(r'sv_Construct "([^"]*)"(.*)', line)
                        if log:
                            fields, values = re.findall(r"%[.\d]*[gfzin]", log[1]), re.findall(r"\([^)]*\)|\S+", log[2])
                            self.assertEqual(len(fields), len(values), (name, line))
                    self.assertEqual(depth, 0, name)
                    for wanted in re.findall(r'CompileScript "([^"]+)"', text):
                        self.assertIn(wanted, files, name)

    def test_the_runner_plays_each_target_in_a_start_of_its_own(self):
        self.assertEqual(run_original.runner.JOBS, ("try", "falloff", "own"))
        self.assertEqual([len(p) for p in run_original.runner.make_scripts.parts("falloff")], [1, 1, 1])


class Reading(unittest.TestCase):
    def test_a_blast_is_paired_with_its_loss(self):
        log = ["CASE|1|0|Player",
               "BLAST|2|0|0|0|100|400|10|20|30|10|20|90|10|20|90", "HIT|2|0|0|0|0|0|75.5", "MORE|0|75.5|75.5|-1|1",
               "BLAST|4|0|0|1|50|400|10|20|30|410|20|90|0|0|0", "END|6|0"]
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "x.log"
            path.write_text("\n".join(log))
            case = analyze.read(path)[0][0]
            self.assertTrue(analyze.verdict(path).startswith("1 cases valid"))
        near, far = case["blasts"].values()
        self.assertEqual((near["off"], near["lost"], near["base"], near["hits"]), ([0, 0, 60], 75.5, 75.5, 1))
        self.assertEqual((far["off"], far["hits"]), ([400, 0, 60], 0))
        # 60 of 400 away the rule gives 0.9775.
        self.assertIn("1 hits, 1 misses; largest gap from the rule 0.22250; 0 on the wrong side", analyze.fit(case))

    def test_the_saved_output_holds_no_values_of_the_games_records(self):
        text = (FOLDER / "counts/original-1.txt").read_text("ascii")
        self.assertNotRegex(text, r"CHECK|SIZE|OWN")
        # With lengths, the sweeps at values of our own; the others as parts of the radius.
        self.assertEqual({int(m) for m in re.findall(r"^ +(\d+) +\d+ +\d+ +-?\d", text, re.M)}, set(range(analyze.OWN)))
        self.assertEqual({int(m) for m in re.findall(r"^ +(\d+) +\d\.\d{3} \|", text, re.M)}, {analyze.OWN, analyze.OWN + 1})
        first_own = next(i for i, w in enumerate(make_scripts.CASES["falloff"][0][2]) if not w[3])
        self.assertEqual(analyze.OWN, first_own)
        # The job own has nothing but those explosions, so no length at all.
        own = [p for p in (FOLDER / "counts").glob("*.txt") if p.name != "original-1.txt"]
        self.assertEqual(len(own), 1)
        for path in own:
            text = path.read_text("ascii")
            self.assertNotRegex(text, r"CHECK|SIZE|OWN|sweep radius damage", path.name)
            self.assertEqual(len(re.findall(r"^ +[01] +\d\.\d{3} \|", text, re.M)), 39, path.name)


if __name__ == "__main__":
    unittest.main()
