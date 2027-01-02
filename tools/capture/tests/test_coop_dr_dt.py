"""Tests for tools/capture/coop_dr_dt/check.py: log lines written by hand, no game data."""
import contextlib
import importlib.util
import io
import os
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
SPEC = importlib.util.spec_from_file_location("coop_dr_dt_check", os.path.join(os.path.dirname(HERE), "coop_dr_dt", "check.py"))
check = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(check)


def hit(sent, lost, blast=False):
    lines = [f"co-op: 0x1 hit this player for {sent} in the host's world", f"combat: X hits the player for {lost}, health 1/1"]
    return lines + (["combat: blast Y (another game's) on 0x2: z"] if blast else [])


class CoopDrDt(unittest.TestCase):
    def run_on(self, shot, blast):
        lines = ["console: DRCOOP DR 0", *hit(50, 40), "console: DRCOOP DR 30", *hit(50, shot), *hit(100, blast, True)]
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "p2.log")
            with open(path, "w", encoding="utf-8") as f:
                f.write("\n".join(lines))
            with contextlib.redirect_stdout(io.StringIO()):
                return check.main(path)

    def test_a_shot_and_a_blast_take_dr_first(self):
        self.assertEqual(self.run_on(25, 60), 0)

    def test_the_other_order_fails(self):
        self.assertEqual(self.run_on(28, 60), 1)
        self.assertEqual(self.run_on(25, 63), 1)

    def test_a_head_shot_is_doubled_after_the_armor(self):
        def verdict(lost):
            sent, loss = hit(100, lost)
            lines = ["console: DRCOOP DR 0", *hit(50, 40), "console: DRCOOP DR 30", *hit(50, 25), *hit(100, 60, True)]
            lines += [sent, "combat: the player's head takes 0.1, condition 99.9", loss]
            with tempfile.TemporaryDirectory() as d:
                path = os.path.join(d, "p2.log")
                with open(path, "w", encoding="utf-8") as f:
                    f.write("\n".join(lines))
                with contextlib.redirect_stdout(io.StringIO()):
                    return check.main(path)
        self.assertEqual(verdict(50), 0, "(50 x 0.7 - 10) x 2")
        self.assertEqual(verdict(60), 1, "armor taken off the doubled damage")


if __name__ == "__main__":
    unittest.main()
