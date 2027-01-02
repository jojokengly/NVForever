"""`python tools/smoke known-failing`: the known_failing marks whose issue is closed, for the
monthly sweep (#7916).

Every mark names an issue (`known_failing = "#1234, why"`; tools/smoke/tests/
test_known_failing.py holds that). A mark whose issues are all closed is either fixed (the
next run says "now passes" and the mark goes) or still failing for a reason the closed issue
no longer follows (it needs a new issue). This lists them, one line each:

    scenario-name: "label" (#1234 closed): the mark's reason

- The issues' states come from GitHub in one `gh api graphql` call per 100 issues (no
  polling: AGENTS.md "GitHub API"). Where GraphQL is refused (a cloud session's `gh`), one
  REST call per issue instead, about 40 for the marks of today, and none past
  `REST_LIMIT`. Or from `--states FILE`, a JSON object of issue number to "OPEN"/"CLOSED"
  (for a machine without `gh`, and for the tests).
- `--all` lists every mark with its issues' states instead.
- Exit code 0 when no mark's issues are all closed, 1 when one is, 2 when the scenarios or
  the states cannot be read.
"""
from __future__ import annotations

import json
import re
import subprocess
from dataclasses import dataclass
from pathlib import Path

OWNER, REPO_NAME = "LootJunkieAzza", "NVForever"
# `#1234` as GitHub links it, not the end of a word or a path (as test_known_failing.py).
ISSUE = re.compile(r"(?<![\w/&])#([1-9]\d*)\b")
EXIT = "exit code"
BATCH = 100
# The most REST calls the fallback makes (AGENTS.md: check the rate limit before a run of
# more than about 100 GitHub calls).
REST_LIMIT = 100


@dataclass
class Mark:
    scenario: str
    label: str
    reasons: list[str]

    def issues(self) -> list[int]:
        return list(dict.fromkeys(int(n) for r in self.reasons for n in ISSUE.findall(r)))


def marks(suite) -> list[Mark]:
    """Every known_failing and exit_known_failing mark, in the suite's order."""
    out = []

    def reasons(m):
        return [m] if isinstance(m, str) else list(m.values())

    for s in suite.scenarios:
        if s.exit_known_failing is not None:
            out.append(Mark(s.name, EXIT, reasons(s.exit_known_failing)))
        for e in s.all_expectations():
            if e.known_failing is not None:
                out.append(Mark(s.name, e.label, reasons(e.known_failing)))
    return out


def query(numbers: list[int]) -> str:
    """One GraphQL query for the states of these issues (or pull requests)."""
    fields = " ".join(f"i{n}: issueOrPullRequest(number: {n}) {{ ... on Issue {{ state }} ... on PullRequest {{ state }} }}"
                      for n in numbers)
    return f'{{ repository(owner: "{OWNER}", name: "{REPO_NAME}") {{ {fields} }} }}'


def states_from_github(numbers: list[int], gh=("gh",)) -> dict[int, str]:
    """The states of these issues, `BATCH` to a GraphQL call, else (GraphQL refused) one REST
    call each. An issue GitHub does not know is left out. RuntimeError when `gh` fails."""
    try:
        return states_by_graphql(numbers, gh)
    except RuntimeError as e:
        if "graphql" not in str(e).lower():
            raise
        if len(numbers) > REST_LIMIT:
            raise RuntimeError(f"GraphQL refused, and {len(numbers)} issues are more REST calls than {REST_LIMIT}") from None
        return states_by_rest(numbers, gh)


def states_by_rest(numbers: list[int], gh=("gh",)) -> dict[int, str]:
    out: dict[int, str] = {}
    for n in numbers:
        p = subprocess.run([*gh, "api", f"repos/{OWNER}/{REPO_NAME}/issues/{n}", "--jq", ".state"],
                           capture_output=True, text=True, encoding="utf-8", errors="replace")
        if p.returncode == 0 and p.stdout.strip():
            out[n] = p.stdout.strip().upper()
        elif "404" not in (p.stderr + p.stdout):
            raise RuntimeError(f"gh api issues/{n} failed: {(p.stderr or p.stdout).strip()[:300]}")
    return out


def states_by_graphql(numbers: list[int], gh=("gh",)) -> dict[int, str]:
    out: dict[int, str] = {}
    for k in range(0, len(numbers), BATCH):
        part = numbers[k:k + BATCH]
        p = subprocess.run([*gh, "api", "graphql", "-f", f"query={query(part)}"], capture_output=True, text=True,
                           encoding="utf-8", errors="replace")
        if p.returncode != 0:
            raise RuntimeError(f"gh api graphql failed: {(p.stderr or p.stdout).strip()[:300]}")
        repo = (json.loads(p.stdout).get("data") or {}).get("repository") or {}
        for n in part:
            state = (repo.get(f"i{n}") or {}).get("state")
            if state:
                out[n] = state
    return out


def closed_marks(ms: list[Mark], states: dict[int, str]) -> list[Mark]:
    """The marks whose issues are all closed (merged pull requests count as closed)."""
    return [m for m in ms if m.issues() and all(states.get(n) in ("CLOSED", "MERGED") for n in m.issues())]


def line(m: Mark, states: dict[int, str]) -> str:
    issues = ", ".join(f"#{n} {states.get(n, 'unknown').lower()}" for n in m.issues()) or "no issue"
    reason = " | ".join(m.reasons)
    return f'{m.scenario}: "{m.label}" ({issues}): {reason[:160]}'


def run(suite, states: dict[int, str] | None, say, everything: bool = False, gh=("gh",)) -> int:
    ms = marks(suite)
    numbers = sorted({n for m in ms for n in m.issues()})
    if states is None:
        try:
            states = states_from_github(numbers, gh)
        except (RuntimeError, OSError, ValueError) as e:
            say(f"known-failing: {e}")
            return 2
    closed = closed_marks(ms, states)
    for m in (ms if everything else closed):
        say(line(m, states))
    say(f"known-failing: {len(ms)} marks naming {len(numbers)} issues; "
        f"{len(closed)} whose issues are all closed")
    return 1 if closed else 0


def read_states(path: Path) -> dict[int, str]:
    return {int(k.lstrip("#")): str(v).upper() for k, v in json.loads(path.read_text(encoding="utf-8")).items()}


def main(a, say) -> int:
    from .scenarios import load
    try:
        suite = load(a.scenarios)
        states = read_states(a.states) if a.states else None
    except (ValueError, OSError) as e:
        say(f"known-failing: {e}")
        return 2
    return run(suite, states, say, a.all)
