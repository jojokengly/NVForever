"""`python tools/smoke data-tests --data <Data>`: the Rust tests that need game data (#7913).

The tests and their commands are the table of docs/game-data-tests.md (between its
`game-data-tests:begin` and `:end` markers; `crates/nvf-test-data/tests/list.rs` keeps it
the same as the files that call the helper), read here, so there is one list. Rows that
run the same test binary (the same `cargo test` arguments but the test-name filter) run
together, one `cargo test` each, with every row's filter; one line is printed per binary:

    PASS fnv-game --test integration (28 files): 412 passed
    FAIL fnv-game --test integration (28 files): 3 failed: radio_data::a_station_plays, ...

- `NVF_REQUIRE_GAME_DATA` is `1` for the run, so a test that finds no data fails instead of
  passing as a skip. A value set in the environment is kept (`NVF_REQUIRE_GAME_DATA=0` lets
  them skip); the skips are then counted on the binary's line.
- The Data folder: `--data`, else `NVF_DATA` or `FNVLAB_DATA_DIR`; it is passed to the tests
  as `FNVLAB_DATA_DIR`.
- Nothing is written to a file: cargo's output stays in memory, and only test names and
  counts are printed (a test's panic message can hold game text or values; `--verbose`
  prints the output of a failing binary to the terminal, never to a file).
- Exit code 0 when every binary passed, 1 when one failed, 2 when the table or the Data
  folder is missing.
"""
from __future__ import annotations

import os
import re
import shlex
import subprocess
from dataclasses import dataclass, field
from pathlib import Path

TABLE = Path("docs") / "game-data-tests.md"
BEGIN = "<!-- game-data-tests:begin"
END = "<!-- game-data-tests:end"
REQUIRE_VAR = "NVF_REQUIRE_GAME_DATA"
SKIP_LINE = "game-data test skipped:"
ROW = re.compile(r"^\|\s*`(?P<file>[^`]+)`\s*\|\s*`(?P<cmd>[^`]+)`\s*\|\s*$")
TEST_LINE = re.compile(r"^test (?P<name>\S+) \.\.\. (?P<verdict>ok|FAILED|ignored)")
RESULT = re.compile(r"^test result: \w+\. (?P<passed>\d+) passed; (?P<failed>\d+) failed")


@dataclass
class Binary:
    """One test binary: `cargo test` arguments without the filters, the filters of its
    rows (none: the whole binary), the arguments after `--` and the files listed."""
    args: list[str]
    after: list[str]
    filters: list[str] = field(default_factory=list)
    files: list[str] = field(default_factory=list)

    def command(self) -> list[str]:
        tail = self.filters + self.after
        return ["test", *self.args, *(["--", *tail] if tail else [])]

    def name(self) -> str:
        """`fnv-game --test integration`: the package and the target."""
        out, args = [], self.args
        for k, a in enumerate(args):
            if a in ("-p", "--package") and k + 1 < len(args):
                out.append(args[k + 1])
            elif a == "--lib":
                out.append(a)
            elif a in ("--test", "--bin") and k + 1 < len(args):
                out += [a, args[k + 1]]
        return " ".join(out) or " ".join(args)


def read_table(text: str) -> list[tuple[str, str]]:
    """The (file, command) rows between the markers. ValueError without them."""
    try:
        start = text.index(BEGIN)
        end = text.index(END, start)
    except ValueError:
        raise ValueError(f"{TABLE}: no table between {BEGIN!r} and {END!r}") from None
    rows = [(m["file"], m["cmd"]) for line in text[start:end].splitlines() if (m := ROW.match(line.strip()))]
    if not rows:
        raise ValueError(f"{TABLE}: the table has no rows")
    return rows


def split_command(cmd: str) -> tuple[list[str], str | None, list[str]]:
    """`cargo test ARGS [FILTER] [-- AFTER]` as (ARGS, FILTER, AFTER). A filter is a word
    after the target that is no option; ValueError for anything but a `cargo test`."""
    words = shlex.split(cmd)
    if words[:2] != ["cargo", "test"]:
        raise ValueError(f"not a cargo test command: {cmd}")
    words = words[2:]
    after: list[str] = []
    if "--" in words:
        k = words.index("--")
        words, after = words[:k], words[k + 1:]
    args, filt = [], None
    takes_value = {"-p", "--package", "--test", "--bin", "--features", "--profile", "-j", "--target"}
    k = 0
    while k < len(words):
        w = words[k]
        if w in takes_value and k + 1 < len(words):
            args += [w, words[k + 1]]
            k += 2
            continue
        if w.startswith("-"):
            args.append(w)
        elif filt is None:
            filt = w
        else:
            raise ValueError(f"two test-name filters in: {cmd}")
        k += 1
    # A filter after `--` (libtest's own) counts the same.
    if filt is None:
        rest = [a for a in after if not a.startswith("-")]
        if len(rest) == 1:
            filt = rest[0]
            after = [a for a in after if a != filt]
    return args, filt, after


def binaries(rows: list[tuple[str, str]]) -> list[Binary]:
    """The rows grouped by test binary, in the table's order. A row with no filter runs
    its whole binary, so the binary takes no filter at all."""
    out: dict[tuple, Binary] = {}
    whole: set[tuple] = set()
    for file, cmd in rows:
        args, filt, after = split_command(cmd)
        key = (tuple(args), tuple(after))
        b = out.setdefault(key, Binary(args=args, after=after))
        b.files.append(file)
        if filt is None:
            whole.add(key)
        elif filt not in b.filters:
            b.filters.append(filt)
    for key in whole:
        out[key].filters = []
    return list(out.values())


@dataclass
class Outcome:
    binary: Binary
    ok: bool
    passed: int = 0
    failed: list[str] = field(default_factory=list)
    skipped: int = 0
    note: str = ""
    output: str = ""

    def line(self) -> str:
        files = len(self.binary.files)
        head = f"{'PASS' if self.ok else 'FAIL'} {self.binary.name()} ({files} file{'s' if files != 1 else ''})"
        if self.note:
            body = self.note
        elif self.failed:
            body = f"{len(self.failed)} failed: {', '.join(self.failed)}"
        else:
            body = f"{self.passed} passed"
        if self.skipped:
            body += f"; {self.skipped} skipped for want of data"
        return f"{head}: {body}"


def judge(binary: Binary, code: int, output: str) -> Outcome:
    """A binary's verdict from cargo's exit code and its output (stdout and stderr)."""
    lines = output.splitlines()
    failed = [m["name"] for line in lines if (m := TEST_LINE.match(line)) and m["verdict"] == "FAILED"]
    failed = list(dict.fromkeys(failed))
    results = [m for line in lines if (m := RESULT.match(line))]
    passed = sum(int(m["passed"]) for m in results)
    skipped = sum(SKIP_LINE in line for line in lines)
    o = Outcome(binary, ok=code == 0 and not failed, passed=passed, failed=failed, skipped=skipped, output=output)
    if not o.ok and not failed:
        o.note = f"cargo exited {code} before any test failed (did it build?)" if not results else f"cargo exited {code}"
    elif o.ok and passed == 0:
        # No result line, or "test result: ok. 0 passed; …; N filtered out": a renamed test
        # module must not pass unnoticed.
        o.ok, o.note = False, "no test ran: the filters match nothing"
    return o


def data_folder(given: str | None, environ: dict) -> str | None:
    return given or environ.get("NVF_DATA") or environ.get("FNVLAB_DATA_DIR") or None


def run(repo: Path, data: str, cargo: list[str], environ: dict, say, verbose: bool = False) -> int:
    try:
        rows = read_table((repo / TABLE).read_text(encoding="utf-8"))
        groups = binaries(rows)
    except (OSError, ValueError) as e:
        say(f"data-tests: {e}")
        return 2
    env = dict(environ)
    env["FNVLAB_DATA_DIR"] = data
    env.setdefault(REQUIRE_VAR, "1")
    say(f"data-tests: {len(rows)} files in {len(groups)} test binaries, Data {data}, {REQUIRE_VAR}={env[REQUIRE_VAR]}")
    bad = 0
    for b in groups:
        p = subprocess.run([*cargo, *b.command()], cwd=repo, env=env, stdout=subprocess.PIPE,
                           stderr=subprocess.STDOUT, text=True, encoding="utf-8", errors="replace")
        o = judge(b, p.returncode, p.stdout)
        say(o.line())
        if not o.ok:
            bad += 1
            if verbose:
                say(o.output)
    say(f"data-tests: {len(groups) - bad} of {len(groups)} binaries passed")
    return 1 if bad else 0


def main(a, say) -> int:
    data = data_folder(a.data, os.environ)
    if not data:
        say("data-tests: no Data folder: pass --data, or set NVF_DATA or FNVLAB_DATA_DIR")
        return 2
    cargo = [a.cargo] if a.cargo else ["cargo"]
    return run(a.repo, data, cargo, dict(os.environ), say, a.verbose)
