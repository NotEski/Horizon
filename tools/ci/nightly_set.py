#!/usr/bin/env python3
"""The merge requests a Nightly holds beside main (docs/release-flow.md "Nightly channel"), for tools/ci/nightly.py.

The set (set.json on the nightly-state branch) keeps each merge request at the head it had when it was picked; a
Nightly builds main plus them at those heads, merged in order, and the scheduled one drops the merged and closed ones
(nightly.py pick). builds.jsonl there records every build's set. A dry run can name its own set instead
(NIGHTLY_PRS, `2640@<head> 2642@<head>`). On horizon-rust/horizon a Nightly is main's commit alone (its SDK is built
for that commit), so the set only serves forks. The `/nightly` comment that edited the set went with GitHub's bots;
the branch is edited by hand now.

Nothing here runs a merge request's code: its commits are fetched and merged with `git merge-tree --write-tree`,
which writes git objects and never a working tree, so no file of theirs reaches the disk and no hook, filter or script
of theirs runs. Pushes (the build branch, the state branch) use GITLAB_TOKEN, a project token of the gitlab-write
environment.
"""
from __future__ import annotations

import datetime as dt
import json
import os
import re
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path
from typing import Callable

CODEOWNERS = ".gitlab/CODEOWNERS"
# What CODEOWNERS guards today, refused even if the file moved: what builds, signs and checks releases.
ALWAYS_GUARDED = ["/.github/", "/.gitlab/", "/.gitlab-ci.yml", "/tools/ci/", "/crates/horizon-release-sign/", "/crates/horizon-server/src/update.rs",
                  "/launcher/src/backend.rs", "/launcher/links.json", "/launcher/src/backend/release_selection.rs",
                  "/launcher/src/update_handoff.rs", "/launcher/src/native_mods/sdk_cache.rs",
                  "/crates/cargo-horizon-mod/src/sdk_fetch.rs", "/xtask/", "/.cargo/"]
STATE_BRANCH = "nightly-state"
BUILD_PREFIX = "nightly/build-"
MAX_BUILDS_PER_DAY = 12
BOT = ("Horizon CI", "ci@playhorizon.dev")
# Git never runs anything of the merged commits; these make sure nothing of the runner's either.
SAFE_GIT = ["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false", "-c", "merge.renormalize=false"]


def safe(word: str) -> str:
    """A word of a comment, fit to quote back: no markdown, no mentions."""
    return re.sub(r"[^\w#:.-]", "", word)[:40] or "?"


def guarded_patterns(codeowners: str) -> list[str]:
    """The paths CODEOWNERS guards (the council reviews them), plus ALWAYS_GUARDED."""
    found = [words[0] for line in codeowners.splitlines()
             if (words := line.split()) and not words[0].startswith("#")]
    return sorted(set(found + ALWAYS_GUARDED))


def _pattern_regex(pattern: str, *, folder: bool = False) -> re.Pattern:
    """CODEOWNERS' shell-style pattern: `*` and `?` stay inside one segment, `**/` spans zero or more.

    `**/` must match zero folders too (`/packages/**/x.rs` guards `packages/x.rs`), and a folder
    pattern must match any path under the named directory.
    """
    parts, i = [], 0
    while i < len(pattern):
        if pattern.startswith('**/', i):
            parts.append('(?:.*/)?')
            i += 3
        elif pattern.startswith('**', i):
            parts.append('.*')
            i += 2
        elif pattern[i] == '*':
            parts.append('[^/]*')
            i += 1
        elif pattern[i] == '?':
            parts.append('[^/]')
            i += 1
        else:
            parts.append(re.escape(pattern[i]))
            i += 1
    return re.compile('^' + ''.join(parts) + ('/' if folder else r'\Z'), re.DOTALL)


def guarded(path: str, patterns: list[str]) -> bool:
    p = "/" + path.lstrip("/")
    for pat in patterns:
        if not pat.startswith("/"):
            # A single name (including a trailing directory slash) applies at
            # any depth; a path containing an internal slash is root-relative.
            pat = "/" + ("**/" if "/" not in pat.rstrip("/") else "") + pat
        if pat.endswith("/"):
            if "*" in pat or "?" in pat:
                if _pattern_regex(pat.rstrip("/"), folder=True).match(p):
                    return True  # a wildcard folder guards every file below it
            elif p.startswith(pat):
                return True
        elif "*" in pat or "?" in pat:
            pattern = _pattern_regex(pat)
            # GitHub's `docs/*` example owns direct files, not their descendants.
            # Explicit folders and literal terminal names such as **/logs still
            # own descendants; a terminal * needs an explicit trailing slash.
            if pattern.match(p) or (not pat.endswith("/*") and
                                    any(pattern.match(p[:end]) for end, char in enumerate(p) if char == "/")):
                return True  # a wildcard that names a directory guards everything under it
        elif p == pat or p.startswith(pat + "/"):
            return True  # CODEOWNERS also applies a directory path written without its trailing slash
    return False


@dataclass
class PullRequest:
    number: int
    state: str  # open, closed, merged
    head: str
    title: str
    author: str
    base: str
    files: list[str]
    complete: bool = True  # False when GitLab's file listing is cut short, so a guarded file may be missing


def check(pr: PullRequest | None, number: int, patterns: list[str]) -> str | None:
    """Why `pr` can't go in a Nightly, or None. No review is needed (Ludovic, 2026-10-30, at the Team's request; it
    needed an approving review at its head from 2026-10-28): a trusted reviewer or Ludovic picks any open pull
    request to main, unreviewed or not, as long as it leaves the files CODEOWNERS guards alone."""
    if pr is None:
        return f"!{number} isn't a merge request here"
    if pr.state != "open":
        return f"!{number} is {pr.state}"
    if pr.base != "main":
        return f"!{number} targets `{safe(pr.base)}`, not main"
    if not pr.complete:
        return f"!{number}: GitLab listed only part of its changed files, so the guarded paths can't be checked"
    bad = [f for f in pr.files if guarded(f, patterns)]
    if bad:
        more = f" and {len(bad) - 1} more" if len(bad) > 1 else ""
        return f"!{number} changes `{bad[0]}`{more}, which only the council merges (CODEOWNERS)"
    return None


# --- git -------------------------------------------------------------------------------------------------------


def plain(text: str) -> str:
    """A title fit for the notes: no mention, no markdown that spans lines."""
    return text.replace("@", "@\u200b").replace("\n", " ").strip()[:200]


def git(*args: str, cwd: str | None = None, env: dict | None = None, check: bool = True,
        input: str | None = None) -> subprocess.CompletedProcess:
    return subprocess.run(["git", *SAFE_GIT, *args], cwd=cwd, env={**os.environ, **(env or {})}, check=check,
                          capture_output=True, text=True, input=input)


def out(*args: str, cwd: str | None = None, env: dict | None = None) -> str:
    return git(*args, cwd=cwd, env=env).stdout.strip()


def identity(date: str) -> dict:
    """The bot's name, and a fixed date so the same inputs give the same commit."""
    name, email = BOT
    return {"GIT_AUTHOR_NAME": name, "GIT_AUTHOR_EMAIL": email, "GIT_COMMITTER_NAME": name,
            "GIT_COMMITTER_EMAIL": email, "GIT_AUTHOR_DATE": date, "GIT_COMMITTER_DATE": date}


# `git merge-tree --write-tree` (the trial merge, in the object database) only exists since git 2.38.
MIN_GIT_VERSION = (2, 38)


def git_version() -> tuple[int, ...]:
    """The local git's version as numbers, e.g. (2, 38, 1); empty when it cannot be read."""
    try:
        result = subprocess.run(["git", "--version"], capture_output=True, text=True)
    except OSError:
        return ()
    match = re.search(r"(\d+)\.(\d+)(?:\.(\d+))?", result.stdout)
    return tuple(int(part) for part in match.groups(default="0")) if match else ()


def require_git_version() -> tuple[int, ...]:
    """The local git's version, or a plain failure when it is too old for the trial merge."""
    version = git_version()
    if version < MIN_GIT_VERSION:
        found = ".".join(str(part) for part in version) if version else None
        detail = f"this git is {found}." if found else "this git's version could not be read."
        raise RuntimeError(
            f"git {'.'.join(str(part) for part in MIN_GIT_VERSION)} or newer is required: this tool trial-merges "
            f"the pull requests with `git merge-tree --write-tree`, which only exists since git 2.38; {detail}")
    return version


def merge_tree(a: str, b: str, cwd: str | None = None) -> tuple[str | None, list[str]]:
    """The merged tree of commits a and b, or None and the conflicted paths. Objects only, no working tree."""
    require_git_version()
    r = git("merge-tree", "--write-tree", "--name-only", "--no-messages", a, b, cwd=cwd, check=False)
    if r.returncode == 0:
        return r.stdout.split()[0], []
    if r.returncode == 1:
        return None, [line for line in r.stdout.splitlines()[1:] if line.strip()]
    raise RuntimeError(f"git merge-tree {a[:9]} {b[:9]}: {r.stderr.strip()}")


def commit_tree(tree: str, parents: list[str], message: str, date: str, cwd: str | None = None) -> str:
    args = ["commit-tree", tree]
    for p in parents:
        args += ["-p", p]
    return out(*args, "-m", message, cwd=cwd, env=identity(date))


@dataclass
class Conflict(Exception):
    number: int
    other: int | None  # the earlier pull request it conflicts with; None: main; 0: only with several together
    files: list[str]

    def text(self) -> str:
        where = ", ".join(f"`{f}`" for f in self.files[:8]) + (" and more" if len(self.files) > 8 else "")
        if self.other is None:
            return (f"!{self.number} conflicts with main in {where}: it needs main merged into it first.")
        if self.other == 0:
            return (f"!{self.number} conflicts with the pull requests before it, taken together, in {where}.")
        return (f"!{self.other} and !{self.number} conflict in {where}. Make an integration merge request that "
                "combines them (in your fork) and pick that one instead.")


def changed_files(base: str, head: str, cwd: str | None = None) -> list[str]:
    """What `head` changes since it left `base`, renames' old paths included."""
    since = out("merge-base", base, head, cwd=cwd)
    # NUL-delimited status/path pairs are repository bytes, not Git's quoted
    # display names. Text decoding would also normalize newlines in a path.
    names = subprocess.run(["git", *SAFE_GIT, "diff", "--name-status", "-z", "--no-renames", since, head],
                           cwd=cwd, check=True, capture_output=True).stdout.split(b"\0")
    return [os.fsdecode(path) for path in names[1::2]]


def culprit(main: str, earlier: list[tuple[int, str]], head: str, date: str, cwd: str | None) -> int | None:
    if merge_tree(main, head, cwd)[0] is None:
        return None
    for n, h in earlier:
        tree, _ = merge_tree(main, h, cwd)
        if tree is None:
            continue
        if merge_tree(commit_tree(tree, [main, h], "probe", date, cwd), head, cwd)[0] is None:
            return n
    return 0


def assemble(main: str, heads: list[tuple[int, str]], cwd: str | None = None) -> str:
    """main, then each pull request's head merged in order: the commit a Nightly builds. Raises Conflict."""
    date = out("show", "-s", "--format=%cI", main, cwd=cwd)
    current = main
    for i, (n, head) in enumerate(heads):
        tree, files = merge_tree(current, head, cwd)
        if tree is None:
            raise Conflict(n, culprit(main, heads[:i], head, date, cwd), files)
        current = commit_tree(tree, [current, head], f"Nightly: merge #{n} at {head[:12]}", date, cwd)
    return current


def fetch_heads(heads: list[tuple[int, str]], cwd: str | None = None) -> list[int]:
    """Fetches each head from origin; returns the numbers whose head is gone (force-pushed away and collected)."""
    shas = [h for _, h in heads]
    if shas and git("fetch", "--quiet", "--no-tags", "origin", *shas, cwd=cwd, check=False).returncode == 0:
        return []
    gone = []
    for n, h in heads:
        if git("cat-file", "-e", f"{h}^{{commit}}", cwd=cwd, check=False).returncode == 0:
            continue
        git("fetch", "--quiet", "--no-tags", "origin", h, cwd=cwd, check=False)
        if git("cat-file", "-e", f"{h}^{{commit}}", cwd=cwd, check=False).returncode != 0:
            gone.append(n)
    return gone


def builds_today(today: str, cwd: str | None = None) -> list[str]:
    listed = out("ls-remote", "origin", f"refs/heads/{BUILD_PREFIX}{today}-*", cwd=cwd)
    return [line.split("refs/heads/", 1)[1] for line in listed.splitlines() if "refs/heads/" in line]


def next_build(today: str, existing: list[str]) -> str:
    taken = [int(m.group(1)) for b in existing if (m := re.search(r"-(\d+)$", b))]
    return f"{BUILD_PREFIX}{today}-{max(taken, default=0) + 1}"


# --- the state branch ------------------------------------------------------------------------------------------


def load_state(cwd: str | None = None) -> tuple[dict, str, str | None]:
    """set.json, builds.jsonl and the branch's head (None before the first command)."""
    if git("fetch", "--quiet", "--no-tags", "origin", f"+refs/heads/{STATE_BRANCH}:refs/nightly/state", cwd=cwd,
           check=False).returncode != 0:
        return {}, "", None
    head = out("rev-parse", "refs/nightly/state", cwd=cwd)
    state = json.loads(git("show", f"{head}:set.json", cwd=cwd, check=False).stdout or "{}")
    builds = git("show", f"{head}:builds.jsonl", cwd=cwd, check=False).stdout
    return state, builds, head


def write_state(state: dict, builds: str, parent: str | None, message: str, cwd: str | None = None) -> str:
    """A commit of the state branch, made in a private index: the checkout isn't touched."""
    with tempfile.TemporaryDirectory() as tmp:
        env = {"GIT_INDEX_FILE": str(Path(tmp) / "index")}
        for name, text in (("set.json", json.dumps(state, indent=2) + "\n"), ("builds.jsonl", builds),
                           ("README.md", STATE_README)):
            blob = git("hash-object", "-w", "--stdin", cwd=cwd, input=text).stdout.strip()
            git("update-index", "--add", "--cacheinfo", f"100644,{blob},{name}", cwd=cwd, env=env)
        tree = out("write-tree", cwd=cwd, env=env)
    now = dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds")
    return commit_tree(tree, [parent] if parent else [], message, now, cwd)


STATE_README = """# nightly-state

Written by tools/ci/nightly_set.py and tools/ci/nightly.py, never by hand. `set.json`: the pull requests the trusted
reviewers picked for the Nightly (docs/release-flow.md "Nightly channel"), each at the head it was asked at.
`builds.jsonl`: one line per Nightly build with its set.
"""


def update_state(change: Callable[[dict, str], tuple[dict, str, str] | None], token: str,
                 cwd: str | None = None, tries: int = 5):
    """Applies change(state, builds) -> (state, builds, message), or None for no change, and pushes it; when another
    run pushed first, reads the branch again and applies it again. Returns the last state."""
    for _ in range(tries):
        state, builds, head = load_state(cwd)
        changed = change(state, builds)
        if changed is None:
            return state
        new, new_builds, message = changed
        if push(write_state(new, new_builds, head, message, cwd), STATE_BRANCH, token, cwd):
            return new
        time.sleep(2)
    raise RuntimeError(f"could not update {STATE_BRANCH} after {tries} tries")


# --- GitLab ----------------------------------------------------------------------------------------------------


def push(sha: str, ref: str, token: str, cwd: str | None = None, force: bool = False) -> bool:
    """Pushes `sha` as the branch `ref` of this project with `token`, sent as a header: never in a URL, a file or a log."""
    import base64
    basic = base64.b64encode(f"oauth2:{token}".encode()).decode()
    server = os.environ.get("CI_SERVER_URL", "https://gitlab.com")
    url = f"{server}/{os.environ.get('CI_PROJECT_PATH', 'horizon-rust/horizon')}.git"
    spec = f"{'+' if force else ''}{sha}:refs/heads/{ref}"
    return git("-c", f"http.{server}/.extraheader=AUTHORIZATION: basic {basic}", "push", "--quiet", "--no-verify", url,
               spec, cwd=cwd, env={"GIT_TERMINAL_PROMPT": "0"}, check=False).returncode == 0


def lookup() -> Callable[[int], PullRequest | None]:
    """A merge request of this project by number, with the paths it changes (tools/ci/gitlab_api.py)."""
    if __package__:
        from . import gitlab_api
    else:
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import gitlab_api

    def get(n: int) -> PullRequest | None:
        mr = gitlab_api.merge_request(n)
        if mr is None:
            return None
        files, complete = gitlab_api.merge_request_files(n)
        state = {"opened": "open", "locked": "open"}.get(mr["state"], mr["state"])
        return PullRequest(n, state, mr["sha"], mr["title"], (mr.get("author") or {}).get("username", ""),
                           mr["target_branch"], files, complete)
    return get

