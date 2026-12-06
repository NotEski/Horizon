#!/usr/bin/env python3
"""The GitLab API, for CI's own tools (docs/ci-runners.md): merge requests, pipelines, jobs and issues of the project.

    python3 tools/ci/gitlab_api.py merge-train-passed SHA   # exit 0 when a merge train pipeline of SHA passed
    python3 tools/ci/gitlab_api.py trigger KEY=VALUE...     # start a pipeline on main with these variables
    python3 tools/ci/gitlab_api.py delete-branch NAME       # delete a branch (GITLAB_TOKEN)

The token: GITLAB_TOKEN (a project access token of the gitlab-write environment, sent as PRIVATE-TOKEN), else none:
this public project's pipelines, jobs, merge requests and issues read without one (a job's own CI_JOB_TOKEN reaches
only a few endpoints, so it is used only to trigger a pipeline). The project: CI_PROJECT_ID, else CI_PROJECT_PATH, else
horizon-rust/horizon. Standard library only.

GitHub Releases, where players' launchers still download from, are not here: those jobs keep `gh` with the protected
GITHUB_RELEASE_TOKEN (docs/release-flow.md).
"""
from __future__ import annotations

import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request

PROJECT_PATH = "horizon-rust/horizon"
API = "https://gitlab.com/api/v4"
PAGE = 100


class Error(RuntimeError):
    """An API call that failed: its status and the first part of the answer."""


def api_url(env=os.environ) -> str:
    return env.get("CI_API_V4_URL") or API


def project(env=os.environ) -> str:
    """The project's id or its path, quoted for a URL."""
    return urllib.parse.quote(env.get("CI_PROJECT_ID") or env.get("CI_PROJECT_PATH") or PROJECT_PATH, safe="")


def headers(env=os.environ) -> dict[str, str]:
    if env.get("GITLAB_TOKEN"):
        return {"PRIVATE-TOKEN": env["GITLAB_TOKEN"]}
    return {}


def request(method: str, path: str, params: dict | None = None, data: dict | None = None,
            env=os.environ) -> tuple[object, dict]:
    """One call; `path` is below the project (`merge_requests/12`) or absolute (`/projects/...`)."""
    base = api_url(env) + (path if path.startswith("/") else f"/projects/{project(env)}/{path}")
    query = urllib.parse.urlencode(params or {}, doseq=True)
    body = json.dumps(data).encode() if data is not None else None
    req = urllib.request.Request(f"{base}?{query}" if query else base, data=body, method=method,
                                 headers={**headers(env), "Content-Type": "application/json",
                                          "User-Agent": "horizon-ci"})
    try:
        with urllib.request.urlopen(req, timeout=60) as response:
            raw = response.read()
            return (json.loads(raw) if raw.strip() else None), dict(response.headers)
    except urllib.error.HTTPError as error:
        raise Error(f"{method} {path}: HTTP {error.code}: {error.read()[:300]!r}") from None


def get(path: str, env=os.environ, **params):
    return request("GET", path, params, env=env)[0]


def post(path: str, data: dict, env=os.environ):
    return request("POST", path, data=data, env=env)[0]


def put(path: str, data: dict, env=os.environ):
    return request("PUT", path, data=data, env=env)[0]


def delete(path: str, env=os.environ):
    return request("DELETE", path, env=env)[0]


def pages(path: str, limit: int | None = None, env=os.environ, **params) -> list:
    """Every item of a listing, page by page (at most `limit`)."""
    items: list = []
    page = 1
    while True:
        chunk, head = request("GET", path, {**params, "per_page": PAGE, "page": page}, env=env)
        items += chunk or []
        if limit is not None and len(items) >= limit:
            return items[:limit]
        following = {key.lower(): value for key, value in head.items()}.get("x-next-page", "")
        if not chunk or not following.strip():
            return items
        page = int(following)


def exists(path: str, env=os.environ) -> bool:
    """Whether GET `path` answers (False on 404; other failures raise)."""
    try:
        get(path, env=env)
        return True
    except Error as error:
        if "HTTP 404" in str(error):
            return False
        raise


# --- what CI asks ---------------------------------------------------------------------------------------------


def merge_request(iid: int, env=os.environ) -> dict | None:
    try:
        return get(f"merge_requests/{iid}", env=env)
    except Error as error:
        if "HTTP 404" in str(error):
            return None
        raise


def merge_request_files(iid: int, env=os.environ) -> tuple[list[str], bool]:
    """The paths a merge request changes (old and new names) and whether the listing is whole."""
    diffs = pages(f"merge_requests/{iid}/diffs", env=env)
    paths = [path for diff in diffs for path in {diff["old_path"], diff["new_path"]}]
    info = merge_request(iid, env) or {}
    # changes_count is a string, "1000+" when GitLab stopped counting: then the listing can't be whole.
    count = str(info.get("changes_count") or "")
    return paths, count.isdigit() and int(count) <= len(diffs)


def open_issues(label: str, env=os.environ) -> list[dict]:
    return pages("issues", env=env, labels=label, state="opened")


def comment(kind: str, iid: int, body: str, env=os.environ) -> None:
    """A note on an issue (`issues`) or a merge request (`merge_requests`)."""
    post(f"{kind}/{iid}/notes", {"body": body}, env=env)


def pipelines(env=os.environ, **params) -> list[dict]:
    return pages("pipelines", limit=params.pop("limit", PAGE), env=env, **params)


def jobs(pipeline: int, env=os.environ) -> list[dict]:
    return pages(f"pipelines/{pipeline}/jobs", env=env, include_retried="false")


def job_passed(name: str, sha: str, env=os.environ) -> bool:
    """Whether the newest finished job `name` of a main pipeline on `sha` passed (a superseded run that exited
    with an allowed failure is no pass)."""
    for pipeline in pipelines(env, ref="main", sha=sha, limit=20):
        for job in jobs(pipeline["id"], env):
            if job["name"] == name and job["status"] in ("success", "failed", "canceled"):
                return job["status"] == "success"
    return False


def checks_passed(sha: str, env=os.environ) -> bool:
    """Whether main's newest finished push pipeline on `sha` passed every `verify` job: GitLab's form of the old
    `checks` workflow. A cancelled pipeline counts as not passed."""
    for pipeline in pipelines(env, ref="main", sha=sha, source="push", limit=20):
        if pipeline["status"] in ("running", "pending", "created", "waiting_for_resource", "preparing"):
            continue
        verify = [job for job in jobs(pipeline["id"], env) if job["stage"] == "verify"]
        return bool(verify) and all(job["status"] in ("success", "skipped", "manual") for job in verify) and any(
            job["status"] == "success" for job in verify)
    return False


def green_commits(job: str, limit: int = 50, env=os.environ):
    """The commits of main, newest first, on which job `job` passed: main's newest `limit` pipelines, read one at a
    time (a generator: a caller that finds what it needs early reads no more)."""
    seen: set[str] = set()
    for pipeline in pipelines(env, ref="main", limit=limit):
        if pipeline["sha"] in seen:
            continue
        if any(entry["name"] == job and entry["status"] == "success" for entry in jobs(pipeline["id"], env)):
            seen.add(pipeline["sha"])
            yield pipeline["sha"]


def newest_finished_checks(limit: int = 50, env=os.environ) -> tuple[str, bool] | None:
    """main's newest push pipeline that finished (not cancelled): (its commit, whether its verify jobs passed)."""
    for pipeline in pipelines(env, ref="main", source="push", limit=limit):
        if pipeline["status"] in ("success", "failed"):
            return pipeline["sha"], checks_passed(pipeline["sha"], env)
    return None


ACTIVE = ("created", "waiting_for_resource", "preparing", "pending", "running")


def active_jobs(prefix: str, env=os.environ) -> list[dict]:
    """The jobs whose name starts with `prefix` that wait or run, in the pipelines that do."""
    found = []
    for status in ACTIVE:
        for pipeline in pipelines(env, status=status):
            found += [job for job in jobs(pipeline["id"], env) if job["name"].startswith(prefix) and job["status"] in ACTIVE]
    return found


def merge_train_passed(sha: str, env=os.environ) -> bool:
    """Whether a merge train pipeline of `sha` passed, so main's push of it needn't verify again."""
    for pipeline in pipelines(env, sha=sha, source="merge_request_event", status="success", limit=20):
        if "/train" in pipeline.get("ref", ""):
            return True
    return False


def trigger(variables: dict[str, str], ref: str = "main", env=os.environ) -> dict:
    """A new pipeline on `ref` with these variables, through the trigger API and the job's own token."""
    form = {"token": env["CI_JOB_TOKEN"], "ref": ref, **{f"variables[{k}]": v for k, v in variables.items()}}
    data = urllib.parse.urlencode(form).encode()
    url = f"{api_url(env)}/projects/{project(env)}/trigger/pipeline"
    try:
        with urllib.request.urlopen(urllib.request.Request(url, data=data, method="POST"), timeout=60) as response:
            return json.loads(response.read())
    except urllib.error.HTTPError as error:
        raise Error(f"trigger: HTTP {error.code}: {error.read()[:300]!r}") from None


def main(argv: list[str]) -> int:
    if len(argv) == 2 and argv[0] == "merge-train-passed":
        try:
            return 0 if merge_train_passed(argv[1]) else 1
        except (Error, OSError) as error:
            print(f"merge train unknown, verifying in full: {error}", file=sys.stderr)
            return 1
    if len(argv) == 2 and argv[0] == "delete-branch":
        try:
            delete(f"repository/branches/{urllib.parse.quote(argv[1], safe='')}")
            print(f"deleted {argv[1]}")
        except Error as error:
            print(f"{argv[1]}: {error} (already gone?)")
        return 0
    if argv and argv[0] == "trigger" and all("=" in word for word in argv[1:]):
        print(trigger(dict(word.split("=", 1) for word in argv[1:]))["web_url"])
        return 0
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
