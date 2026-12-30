"""The push checks are listed in five places that must agree (#2001): CI's steps
(.github/workflows/ci.yml), the `[[check]]` entries of tools/smoke/suite.toml (what
`python tools/smoke run --checks` runs), and the command blocks of AGENTS.md (CLAUDE.md imports it),
CONTRIBUTING.md and docs/development.md. This test reads each as a list of commands
(cargo test, clippy and deny, and the Python suites), written the same way —
`(cd engine && cargo test --profile ci-test --locked)` for a command run in engine/ — and checks
that the docs and CI give the same commands in the same order, and the `[[check]]` entries
the same set.

CI's Windows jobs run commands of the list again on a Windows runner: `windows-clippy`
(#3143) both clippy commands, and `windows-play-tests` (#7904) runs the Windows-only
subsets of both `nvf-play` and `nvf-codemods` in one combined `-p nvf-play -p nvf-codemods`
command (derived from the Linux `nvf-play` command's profile and `--features`, so Cargo
shares one feature-unified build graph) with exact ordered filter tokens after `--`. They
are no further checks to list: the jobs are read apart, and must match the listed commands
plus that explicit combined-package Windows exception."""

import re
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools" / "smoke"))

from smoke import scenarios  # noqa: E402

DOCS = ["AGENTS.md", "CONTRIBUTING.md", "docs/development.md"]
# A check command: cargo test / clippy / deny, or a Python suite.
CHECK = re.compile(r"^(cargo (test|clippy|deny)\b|python -m unittest discover\b)")


def norm(cmd: str, cwd: str | None = None) -> str:
    cmd = " ".join(cmd.split())
    return f"(cd {cwd} && {cmd})" if cwd else cmd


def from_doc(text: str) -> list[str]:
    """The check commands in a document's fenced code blocks, in order."""
    out, fenced = [], False
    for raw in text.splitlines():
        line = raw.strip()
        if line.startswith("```"):
            fenced = not fenced
            continue
        if not fenced:
            continue
        line = re.sub(r"\s+#.*$", "", line)
        m = re.match(r"^\(cd (\S+) && (.*)\)$", line)
        cmd, cwd = (m.group(2), m.group(1)) if m else (line, None)
        if CHECK.match(cmd):
            out.append(norm(cmd, cwd))
    return out


def unfiltered(cmd: str) -> str:
    """A `cargo test` command without the test names after its `--`: the check it
    narrows. Other commands (clippy's `-- -D warnings`) are returned as they are."""
    m = re.match(r"^(\(cd \S+ && )?(cargo test\b.*?) -- [^-].*?(\)?)$", cmd)
    return f"{m.group(1) or ''}{m.group(2)}{m.group(3)}" if m else cmd


def from_ci(text: str, windows: bool = False) -> list[str]:
    """The check commands of ci.yml's steps, in order: `run:` lines (with their
    `working-directory`, the Python suites' `-v` and cargo's `--timings` dropped) and the cargo-deny action's
    `command` (with its `manifest-path`). The jobs whose name starts with `windows` are
    left out, or with `windows` are the only ones read."""
    steps: list[dict[str, str]] = []
    job = ""
    for raw in text.splitlines():
        line = raw.strip()
        named = re.match(r"^ {2}([A-Za-z][\w-]*):\s*$", raw)
        if named:
            job = named.group(1)
        if raw.lstrip().startswith("- ") and re.match(r"^ {6}- ", raw):
            steps.append({"job": job})
            line = line[2:]
        if not steps:
            continue
        m = re.match(r"^(uses|run|working-directory|command|manifest-path):\s*(.*)$", line)
        if m:
            steps[-1][m.group(1)] = m.group(2)
    out = []
    for s in steps:
        if s["job"].startswith("windows") != windows:
            continue
        if "cargo-deny-action" in s.get("uses", ""):
            mp = s.get("manifest-path")
            out.append(norm(f"cargo deny {'--manifest-path ' + mp + ' ' if mp else ''}{s.get('command', 'check')}"))
        elif CHECK.match(s.get("run", "")):
            # `-v` (the Python suites) and `--timings` (cargo's build report, kept as an
            # artifact) change what is printed, not what is checked.
            cmd = re.sub(r"\s(-v|--timings)(?=\s|$)", "", s["run"])
            out.append(norm(cmd, s.get("working-directory")))
    return out


class CheckLists(unittest.TestCase):
    def setUp(self):
        self.ci = from_ci((ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8"))

    def test_ci_has_the_checks(self):
        self.assertIn("(cd engine && cargo test --profile ci-test --locked)", self.ci)
        self.assertIn("cargo deny --manifest-path engine/Cargo.toml check licenses advisories bans sources", self.ci)
        self.assertEqual(len(self.ci), len(set(self.ci)), self.ci)

    def test_the_windows_jobs_run_the_lists_commands(self):
        windows = from_ci((ROOT / ".github" / "workflows" / "ci.yml").read_text(encoding="utf-8"), windows=True)
        # Linux runs nvf-codemods in the workspace suite; Windows unifies nvf-play
        # and nvf-codemods into one cargo test invocation derived directly from the
        # Linux nvf-play command so Cargo shares one feature-unified build graph.
        self.assertEqual(len(windows), 3, windows)
        linux_play = [c for c in self.ci if " -p nvf-play --lib " in c]
        self.assertEqual(len(linux_play), 1, linux_play)
        expected_win_play = linux_play[0].replace(
            " -p nvf-play --lib ", " -p nvf-play -p nvf-codemods --lib ", 1
        )
        self.assertEqual([unfiltered(c) for c in windows], [
            "cargo clippy --workspace --all-targets --profile ci-test --locked -- -D warnings",
            "(cd engine && cargo clippy --profile ci-test --locked --all-targets -- -D warnings)",
            expected_win_play,
        ])
        expected_filters = [
            "script_cursor",
            "script_input::mcm_page_tests",
            "script_switches",
            "os_key_layout",
            "mem_status",
            "clipboard",
            "cjk_font",
            "full_screen_key",
            "pause::fos_import",
            "stewie_profile_controls",
            "codemods::m3b_tests::codemod_ui_xml",
        ]
        win_test_cmd = windows[2].removesuffix(")")
        prefix, sep, raw_filters = win_test_cmd.partition(" -- ")
        self.assertEqual(sep, " -- ", f"expected explicit Windows test filters in {windows[2]}")
        self.assertEqual(raw_filters.split(), expected_filters)
        self.assertIn("-p nvf-codemods", prefix)
        for cmd in windows[:2]:
            self.assertIn(unfiltered(cmd), self.ci)
        for cmd in windows:
            # A plain YAML value with ": " in it (a test path ending in `::`) is read as
            # a mapping, and GitHub refuses the whole workflow.
            self.assertNotIn(": ", cmd)

    def test_engine_ci_test_overrides_cover_all_cross_workspace_crates(self):
        """Every root `crates/*` package linked into `engine/` must have an explicit
        `opt-level = 1` override under `[profile.ci-test.package.<name>]` in
        `engine/Cargo.toml` so `[profile.ci-test.package."*"] opt-level = 3` does not
        silently compile cross-workspace project crates at opt-level 3."""
        import tomllib

        root_manifest = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
        root_crates = set()
        for member in root_manifest["workspace"]["members"]:
            if member.startswith("crates/"):
                pkg = tomllib.loads((ROOT / member / "Cargo.toml").read_text(encoding="utf-8"))
                root_crates.add(pkg["package"]["name"])

        engine_lock = tomllib.loads((ROOT / "engine" / "Cargo.lock").read_text(encoding="utf-8"))
        locked_cross_crates = {
            pkg["name"]
            for pkg in engine_lock.get("package", [])
            if "source" not in pkg and pkg["name"] in root_crates
        }
        self.assertTrue(locked_cross_crates, "expected cross-workspace crates in engine/Cargo.lock")

        engine_manifest = tomllib.loads((ROOT / "engine" / "Cargo.toml").read_text(encoding="utf-8"))
        overrides = engine_manifest.get("profile", {}).get("ci-test", {}).get("package", {})
        overridden_named = {k: v for k, v in overrides.items() if k != "*"}
        self.assertEqual(
            set(overridden_named),
            locked_cross_crates,
            f"missing={sorted(locked_cross_crates - set(overridden_named))}, "
            f"extra={sorted(set(overridden_named) - locked_cross_crates)}",
        )
        for name, cfg in overridden_named.items():
            self.assertEqual(cfg.get("opt-level"), 1, f"{name} should override opt-level = 1")

    def test_the_docs_list_what_ci_runs_in_its_order(self):
        for doc in DOCS:
            with self.subTest(doc=doc):
                self.assertEqual(from_doc((ROOT / doc).read_text(encoding="utf-8")), self.ci)

    def test_the_push_checks_run_what_ci_runs(self):
        suite = scenarios.load(ROOT / "tools" / "smoke" / "scenarios")
        checks = sorted(norm(" ".join(c.cmd), None if c.cwd in ("", ".", None) else c.cwd) for c in suite.checks)
        self.assertEqual(checks, sorted(self.ci))

    def test_a_library_left_out_of_the_engine_tests_has_a_check_of_its_own(self):
        """An engine library with `test = false` (#6725) is left out of the plain
        `cargo test` in engine/ and runs as `cargo test ... -p NAME --lib` instead. Selected
        alone, it would lose the features other members' manifests turn on for it and its
        workspace dependencies in the whole workspace's build, so the check names them with
        `--features` and the same tests compile."""
        import tomllib
        engine = ROOT / "engine"
        members = {}
        for path in tomllib.loads((engine / "Cargo.toml").read_text(encoding="utf-8"))["workspace"]["members"]:
            manifest = tomllib.loads((engine / path / "Cargo.toml").read_text(encoding="utf-8"))
            members[manifest["package"]["name"]] = manifest

        def deps(manifest, *tables):
            for table in tables:
                for name, spec in manifest.get(table, {}).items():
                    yield name, spec.get("features", []) if isinstance(spec, dict) else []

        left_out = [n for n, m in members.items() if m.get("lib", {}).get("test") is False]
        self.assertIn("nvforever", left_out)
        self.assertIn("nvf-play", left_out)
        for name in left_out:
            with self.subTest(library=name):
                own = {name} | {d for d, _ in deps(members[name], "dependencies") if d in members}
                # Cargo unifies repeated requests for a feature. A package's own
                # dependencies and dev-dependencies are active in its isolated test too.
                def requested(manifest):
                    return {
                        f"{dep}/{feature}"
                        for dep, features in deps(manifest, "dependencies", "dev-dependencies") if dep in own
                        for feature in features
                    }

                workspace = set().union(*(requested(m) for m in members.values()))
                wanted = sorted(workspace - requested(members[name]))
                cmd = f"(cd engine && cargo test --profile ci-test --locked -p {name} --lib"
                cmd += f" --features {','.join(wanted)})" if wanted else ")"
                found = [c for c in self.ci if c.startswith(f"(cd engine && cargo test --profile ci-test --locked -p {name} --lib")]
                self.assertEqual(len(found), 1, found)
                self.assertEqual(sorted(found[0].removesuffix(")").partition(" --features ")[2].split(",")) if " --features " in found[0] else [],
                                 wanted, f"the check should be {cmd}")

    def test_the_readers(self):
        doc = "text\n```bash\ncargo test --release --locked   # a note\n(cd engine && cargo clippy -- -D warnings)\ncargo build --release\npython tools/smoke run\n```\n`cargo test` outside a block\n"
        self.assertEqual(from_doc(doc), ["cargo test --release --locked", "(cd engine && cargo clippy -- -D warnings)"])
        ci = (
            "jobs:\n  ci:\n    steps:\n"
            "      - uses: actions/checkout@v7\n"
            "      - name: Deny\n        uses: EmbarkStudios/cargo-deny-action@abc # v2\n        with:\n          manifest-path: engine/Cargo.toml\n          command: check licenses\n"
            "      - name: Lab\n        run: python -m unittest discover -s parity-lab/tests -v\n"
            "      - name: Engine tests\n        run: cargo test --release --locked\n        working-directory: engine\n"
            "      - name: Other\n        run: sudo apt-get install x\n"
            "  windows-clippy:\n    steps:\n"
            "      - name: Lint\n        run: cargo clippy --release --locked\n        working-directory: engine\n"
        )
        self.assertEqual(from_ci(ci, windows=True), ["(cd engine && cargo clippy --release --locked)"])
        self.assertEqual(unfiltered("(cd engine && cargo test --release -p x --lib -- a:: b)"), "(cd engine && cargo test --release -p x --lib)")
        self.assertEqual(unfiltered("cargo test --release -- a"), "cargo test --release")
        self.assertEqual(unfiltered("cargo clippy --release -- -D warnings"), "cargo clippy --release -- -D warnings")
        self.assertEqual(from_ci(ci), [
            "cargo deny --manifest-path engine/Cargo.toml check licenses",
            "python -m unittest discover -s parity-lab/tests",
            "(cd engine && cargo test --release --locked)",
        ])


if __name__ == "__main__":
    unittest.main()
