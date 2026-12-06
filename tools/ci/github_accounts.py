#!/usr/bin/env python3
"""Who may act in the GitHub bots (`/claim`, `/triage`, `/merge`), kept with the dormant GitHub CI.

GitHub CI is not active: GitLab CI runs Horizon (docs/ci-runners.md). These rules are the ones the GitHub bots used
until the move, taken out of nightly_set.py so the bots still run if the GitHub workflows are turned back on.
Accounts are matched by their numeric GitHub ID, never by login (docs/release-flow.md "Trusted reviewers").
"""
from __future__ import annotations

import os
import re
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from nightly_set import guarded, guarded_patterns, safe  # noqa: F401  (the bots' shared helpers)

OWNER = "ludovic111"  # for messages only: who is Ludovic is decided by OWNER_ID
# ludovic111's numeric GitHub ID (`gh api users/ludovic111 --jq .id`). None fails closed: nobody is the owner until
# tools/ci/resolve_reviewer_ids.py has filled it in.
OWNER_ID: int | None = 136255825
REVIEWERS = ".github/trusted-reviewers.txt"
# The council (GOVERNANCE.md, section 11 step 2): every member has the owner's powers here (`/nightly clear` and
# `remove` that stick, commands while the reviewers are paused, no triage limit). Same `<id> <login>` lines as the
# reviewers' file, read from main's copy beside this script; a missing file or a line in another form grants nothing.
COUNCIL = ".github/council.txt"
CODEOWNERS = ".github/CODEOWNERS"
LOGIN = re.compile(r"^[A-Za-z0-9](?:[A-Za-z0-9-]{0,38})$")
USER_ID = re.compile(r"^[1-9][0-9]{0,11}$")


class Refused(Exception):
    """A command that changes nothing; its text is the answer."""


@dataclass(frozen=True)
class Actor:
    """Who wrote a comment: the login (for messages and logs) and the numeric ID (for every decision)."""
    login: str
    id: int


def actor_from_env(env=os.environ) -> Actor:
    """The comment's author from the workflow's AUTHOR and AUTHOR_ID. Without a numeric ID nobody is anyone."""
    login, raw = env.get("AUTHOR", ""), env.get("AUTHOR_ID", "")
    if not USER_ID.match(raw.strip()):
        raise Refused("The workflow didn't say who wrote this comment (AUTHOR_ID), so nothing was done.")
    return Actor(login, int(raw))


@dataclass
class Reviewers:
    members: dict[int, str]  # numeric ID -> login as listed (for messages)
    paused: bool
    skipped: list[str] = field(default_factory=list)  # lines not understood, ignored (fail closed)

    def listed(self, user_id: int) -> bool:
        return user_id in self.members

    @property
    def logins(self) -> set[str]:
        """The listed logins, lowercase: for messages and tests only, never to decide who may act."""
        return {login.lower() for login in self.members.values()}


def read_reviewers(text: str) -> Reviewers:
    """The list file, shared by /nightly, the triage commands and /claim: `<id> <login>` per line, `#` comments,
    and a `paused` line that stops every reviewer. Any other line (a bare login from the old format included) is
    ignored and reported on stderr: it grants nothing rather than being half-read."""
    members: dict[int, str] = {}
    paused, skipped = False, []
    for n, raw in enumerate(text.splitlines(), 1):
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        words = line.split()
        if words == ["paused"] or (len(words) == 1 and words[0].lower() == "paused"):
            paused = True
        elif len(words) == 2 and USER_ID.match(words[0]) and LOGIN.match(words[1]):
            members[int(words[0])] = words[1]
        else:
            skipped.append(f"line {n}: {line[:60]!r}")
    if skipped:
        print(f"{REVIEWERS}: ignored (not `<id> <login>` or `paused`): " + "; ".join(skipped), file=sys.stderr)
    return Reviewers(members, paused, skipped)


def read_council(text: str) -> frozenset[int]:
    """The council file's numeric IDs (`<id> <login>` per line, `#` comments); anything else grants nothing."""
    ids = set()
    for raw in text.splitlines():
        words = raw.split("#", 1)[0].split()
        if len(words) == 2 and USER_ID.match(words[0]) and LOGIN.match(words[1]):
            ids.add(int(words[0]))
    return frozenset(ids)


_COUNCIL_PATH = Path(__file__).resolve().parents[2] / COUNCIL
COUNCIL_IDS: frozenset[int] = read_council(_COUNCIL_PATH.read_text()) if _COUNCIL_PATH.exists() else frozenset()


def is_owner_id(user_id: int | None) -> bool:
    """The founder (OWNER_ID) or a council member: the same powers, by numeric ID."""
    return user_id is not None and ((OWNER_ID is not None and user_id == OWNER_ID) or user_id in COUNCIL_IDS)


def is_owner(actor: Actor) -> bool:
    return is_owner_id(actor.id)


def gh(*args: str, check: bool = True) -> str:
    r = subprocess.run(["gh", *args], capture_output=True, text=True)
    if check and r.returncode != 0:
        raise RuntimeError(f"gh {args[0]} {args[1] if len(args) > 1 else ''}: {r.stderr.strip()[:300]}")
    return r.stdout.strip() if r.returncode == 0 else ""

