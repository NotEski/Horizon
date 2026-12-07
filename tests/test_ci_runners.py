"""The runner trust rules of docs/ci-runners.md, checked against the GitLab CI configuration as GitLab reads it
(tests/gitlab_ci.py): which machine takes which job, which jobs may hold a secret, and which pipelines can reach them.

- Only the Mac mini holds secrets: every job that names a secret environment runs on one of its tags, and its runner
  is registered protected, so it takes protected branches and tags only.
- A merge request's pipeline (a fork's too, when a maintainer runs it here) and a try run of an unprotected branch never
  reach the Mac, the release runners of the VPS, the Windows box at all, or a secret environment.
- What players download is built on those protected runners only, so no merge request's code ran where it is built.
- Main's and the other protected refs' checks run on runners of their own (vps-main, windows-main), never sharing a
  runner, its cache or its checkouts with a merge request's jobs: main's verdicts decide releases.
- playhorizon (the partner's server) and the light pool never hold a secret and never decide or publish a release.
"""
import itertools
import os
import re
import subprocess
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gitlab_ci  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]

MAC = {"horizon-macos", "horizon-release", "horizon-parity-main", "horizon-nightly"}
PROTECTED_RUNNERS = MAC | {"horizon-release-linux", "horizon-windows-release", "horizon-checks-main",
                           "horizon-windows-main"}
PARTNER_REACHABLE = {"horizon-game", "horizon-light"}
# Runners that keep state between jobs (caches, checkouts) and take merge requests' jobs.
# No Windows runner takes them: a shell job could read its runner's token (tools/ci/gitlab-runner-windows.ps1).
MERGE_REQUEST_POOLS = {"horizon-checks", "horizon-game"}
RUNNERS = PROTECTED_RUNNERS | PARTNER_REACHABLE | MERGE_REQUEST_POOLS

# Environments whose protected variables are secrets: signing keys, the GitHub release token, GitLab write tokens.
SECRET_ENVIRONMENTS = {"release", "publish", "gitlab-write", "crowdin"}
# The CurseForge key ships inside every launcher binary, so the launcher's release builds take it on any release
# runner; it is still protected, so only protected refs see it.
LAUNCHER_BUILD = "launcher-build"
LAUNCHER_BUILDS = {"launcher-linux", "launcher-macos", "launcher-macos-x64", "launcher-windows",
                   "launcher-windows-arm64"}
SECRET_NAMES = {"RELEASE_SIGNING_KEY", "RELEASE_SIGNING_KEY_NEXT", "GITHUB_RELEASE_TOKEN", "GH_TOKEN", "GITLAB_TOKEN",
                "CROWDIN_PERSONAL_TOKEN", "CROWDIN_PROJECT_ID", "HORIZON_CURSEFORGE_API_KEY"}
# What decides a release or reads main's verdicts for one.
RELEASE_DECISIONS = {"release-decide", "launcher-decide", "nightly-pick", "sdk-source", "parity-main",
                     "nightly-audit"}
# Scripts that sign, publish or decide: never on a machine the partner can reach.
RELEASE_SCRIPTS = ("release.sh", "nightly.sh", "launcher.sh", "sdk.sh", "sign_release.sh", "release_train.py",
                   "nightly.py", "cargo-horizon-mod.sh publish", "crowdin.sh", "mojang_republish.py", "gh release")

PIPELINE_KINDS = ["", "release", "nightly-build", "prebuilt-game", "launcher", "parity-main", "nightly-audit",
                  "mojang-republish", "crowdin", "parity-fuzz", "pack-bench"]


def tag(job: dict, variables: dict = None) -> str:
    """The job's runner tag, its variables expanded as in that pipeline (the file's defaults without one)."""
    variables = variables if variables is not None else gitlab_ci.pipeline({"CI_PIPELINE_SOURCE": "merge_request_event"})
    return re.sub(r"\$(\w+)", lambda m: str(variables.get(m[1], "")), job["tags"][0])


def environment(job: dict):
    env = job.get("environment")
    return env.get("name") if isinstance(env, dict) else env


def script_text(job: dict) -> str:
    return "\n".join(str(line) for key in ("before_script", "script", "after_script") for line in job.get(key, []))


def predefined(source: str, ref: str, *, protected: bool, tag_name: str = None, **extra) -> dict:
    out = {"CI_PIPELINE_SOURCE": source, "CI_DEFAULT_BRANCH": "main", "CI_COMMIT_REF_NAME": ref,
           "CI_COMMIT_REF_PROTECTED": "true" if protected else "false", **extra}
    if tag_name:
        out["CI_COMMIT_TAG"] = tag_name
    elif source != "merge_request_event":
        out["CI_COMMIT_BRANCH"] = ref
    return out


def untrusted_pipelines():
    """Every pipeline of an unprotected ref: merge requests of each kind and label, try runs, pushes, and every
    pipeline kind someone could start on an unprotected branch."""
    for event, labels in itertools.product(["detached", "merged_result", "merge_train"],
                                           ["", "run-parity", "full-parity,frame-identity"]):
        yield predefined("merge_request_event", "feature", protected=False, CI_MERGE_REQUEST_EVENT_TYPE=event,
                         CI_MERGE_REQUEST_LABELS=labels, CI_MERGE_REQUEST_IID="1"), {}
    try_flags = {"TRY_WINDOWS": "true", "TRY_ARM64": "true", "TRY_JFR": "true"}
    for source in ("web", "api", "push"):
        yield predefined(source, "feature", protected=False), try_flags if source != "push" else {}
    # pack-bench/* is unprotected; launcher and launcher-* are protected, here as if someone forgot to.
    for branch in ("launcher", "pack-bench/x"):
        yield predefined("push", branch, protected=False), {}
    # A release tag someone made where tags aren't protected.
    yield predefined("push", "cargo-horizon-mod-v9.9.9", protected=False, tag_name="cargo-horizon-mod-v9.9.9"), {}
    for source, kind, dry in itertools.product(("web", "api", "schedule", "trigger", "pipeline"), PIPELINE_KINDS,
                                               ("true", "false")):
        yield predefined(source, "feature", protected=False), {"HORIZON_PIPELINE": kind, "DRY_RUN": dry,
                                                               "CROWDIN_ENABLED": "true", **try_flags}


def protected_pipelines():
    """Every protected-ref pipeline: main's pushes, the tag, schedules and runs of each kind, try runs."""
    yield predefined("push", "main", protected=True), {}
    yield predefined("push", "cargo-horizon-mod-v1.2.3", protected=True, tag_name="cargo-horizon-mod-v1.2.3"), {}
    for branch in ("launcher", "launcher-x"):
        yield predefined("push", branch, protected=True), {}
    for source, ref, kind, dry in itertools.product(("web", "api", "schedule", "pipeline"), ("main", "dry-run/x"),
                                                    PIPELINE_KINDS, ("true", "false")):
        yield predefined(source, ref, protected=True), {"HORIZON_PIPELINE": kind, "DRY_RUN": dry,
                                                        "CROWDIN_ENABLED": "true", "TRY_WINDOWS": "true",
                                                        "TRY_ARM64": "true", "TRY_JFR": "true"}


def every_pipeline():
    yield from untrusted_pipelines()
    yield from protected_pipelines()


def jobs_in(pipelines):
    """(variables, name, job) for every job each pipeline holds, with the Windows box up (WINDOWS_RUNNER on)."""
    for given_predefined, given in pipelines:
        variables = gitlab_ci.pipeline(given_predefined, {"WINDOWS_RUNNER": "on", **given})
        if variables is None:
            continue
        for name, job in gitlab_ci.jobs().items():
            if gitlab_ci.runs(job, variables):
                yield variables, name, job


class RunnerTests(unittest.TestCase):
    def test_every_job_names_one_of_our_runners(self):
        for name, job in gitlab_ci.jobs().items():
            with self.subTest(job=name):
                self.assertEqual(len(job.get("tags", [])), 1, "one runner template per job")
        for variables, name, job in jobs_in(every_pipeline()):
            with self.subTest(job=name, ref=variables["CI_COMMIT_REF_NAME"]):
                self.assertIn(tag(job, variables), RUNNERS)

    def test_secret_environments_run_only_on_the_mac(self):
        for variables, name, job in jobs_in(every_pipeline()):
            if environment(job) in SECRET_ENVIRONMENTS:
                with self.subTest(job=name):
                    self.assertIn(tag(job, variables), MAC)

    def test_release_scripts_run_only_on_protected_runners(self):
        # Found by what a job runs, not by a list of names: a new or widened job is checked too.
        for variables, name, job in jobs_in(every_pipeline()):
            text = script_text(job)
            if any(script in text for script in RELEASE_SCRIPTS):
                with self.subTest(job=name, ref=variables["CI_COMMIT_REF_NAME"]):
                    self.assertIn(tag(job, variables), PROTECTED_RUNNERS)
                    self.assertEqual(variables["CI_COMMIT_REF_PROTECTED"], "true")

    def test_only_the_launcher_release_builds_take_the_launcher_build_environment(self):
        holders = {name for name, job in gitlab_ci.jobs().items() if environment(job) == LAUNCHER_BUILD}
        self.assertEqual(holders, LAUNCHER_BUILDS)
        for name in holders:
            self.assertIn(tag(gitlab_ci.jobs()[name]), PROTECTED_RUNNERS, name)
            self.assertEqual(gitlab_ci.jobs()[name].get("image", "ubuntu:22.04"), "ubuntu:22.04", name)

    def test_no_environment_and_no_release_script_where_the_partner_can_reach(self):
        for variables, name, job in jobs_in(every_pipeline()):
            if tag(job, variables) in PARTNER_REACHABLE:
                with self.subTest(job=name):
                    self.assertIsNone(environment(job))
                    text = script_text(job)
                    for script in RELEASE_SCRIPTS:
                        self.assertNotIn(script, text)

    def test_release_decisions_are_the_macs(self):
        jobs = gitlab_ci.jobs()
        for name in RELEASE_DECISIONS:
            with self.subTest(job=name):
                self.assertIn(tag(jobs[name]), MAC)

    def test_no_secret_in_the_files_variables(self):
        for name, job in {"(global)": gitlab_ci.config(), **gitlab_ci.jobs()}.items():
            with self.subTest(job=name):
                self.assertFalse(SECRET_NAMES & set(job.get("variables") or {}))

    def test_the_verify_parts_run_on_the_checks_runners_of_their_pipeline(self):
        parts = [name for name in gitlab_ci.jobs() if name.startswith("verify-") and name != "verify-windows-wasm-cache"]
        self.assertGreater(len(parts), 5)
        merge_request = gitlab_ci.pipeline(predefined("merge_request_event", "feature", protected=False))
        main = gitlab_ci.pipeline(predefined("push", "main", protected=True))
        for name in parts:
            with self.subTest(job=name):
                self.assertEqual(tag(gitlab_ci.jobs()[name], merge_request), "horizon-checks")
                self.assertEqual(tag(gitlab_ci.jobs()[name], main), "horizon-checks-main")


class PipelineTests(unittest.TestCase):
    def test_untrusted_pipelines_reach_no_protected_runner_and_no_environment(self):
        seen = set()
        for variables, name, job in jobs_in(untrusted_pipelines()):
            seen.add(name)
            with self.subTest(job=name, source=variables["CI_PIPELINE_SOURCE"]):
                self.assertNotIn(tag(job, variables), PROTECTED_RUNNERS)
                self.assertIsNone(environment(job))
        # The simulation did see the merge request's own jobs.
        self.assertIn("verify-test", seen)
        self.assertIn("parity", seen)

    def test_protected_refs_share_no_runner_with_merge_requests(self):
        # What main and the protected refs run decides releases (main's verdicts, parity-main, the builds): none of it
        # runs where a merge request's job left a cache, a checkout or a config. The light pool keeps nothing.
        seen = set()
        for variables, name, job in jobs_in(protected_pipelines()):
            seen.add(tag(job, variables))
            with self.subTest(job=name, kind=variables.get("HORIZON_PIPELINE"), ref=variables["CI_COMMIT_REF_NAME"]):
                if tag(job, variables) == "horizon-game":
                    # The partner's game runner: the fuzzer's and the JFR analysis' reports only, nothing after them.
                    self.assertTrue(name.startswith(("parity-fuzz", "try-jfr")), name)
                else:
                    self.assertNotIn(tag(job, variables), MERGE_REQUEST_POOLS)
        self.assertIn("horizon-checks-main", seen)

    def test_signing_and_publishing_happen_only_on_main_or_a_release_tag(self):
        checked = set()
        for variables, name, job in jobs_in(every_pipeline()):
            if environment(job) in {"release", "publish"}:
                checked.add(name)
                with self.subTest(job=name, ref=variables["CI_COMMIT_REF_NAME"]):
                    on_main = variables["CI_COMMIT_REF_NAME"] == "main"
                    on_tag = variables.get("CI_COMMIT_TAG", "").startswith("cargo-horizon-mod-v")
                    self.assertTrue(on_main or on_tag)
        self.assertTrue({"nightly-sign", "nightly-publish", "sdk-publish", "launcher-publish",
                         "cargo-horizon-mod-publish"} <= checked)

    def test_release_pipelines_run_only_on_the_release_runners(self):
        release_kinds = {"release", "nightly-build", "prebuilt-game", "launcher"}
        checked = set()
        for variables, name, job in jobs_in(every_pipeline()):
            if variables.get("HORIZON_PIPELINE") in release_kinds or variables.get("CI_COMMIT_TAG"):
                checked.add(name)
                with self.subTest(job=name, kind=variables.get("HORIZON_PIPELINE")):
                    self.assertIn(tag(job, variables), PROTECTED_RUNNERS)
                    self.assertNotIn("/cache", str(job.get("variables", {})))
        self.assertTrue({"nightly-linux", "nightly-linux-musl", "launcher-linux", "sdk-leg-linux",
                         "cargo-horizon-mod-x86_64-unknown-linux-gnu"} <= checked)

    def test_a_dry_run_signs_with_no_key_and_publishes_nothing(self):
        for variables, name, job in jobs_in(every_pipeline()):
            if variables.get("DRY_RUN") == "true" and variables.get("HORIZON_PIPELINE") not in ("", None):
                with self.subTest(job=name, kind=variables["HORIZON_PIPELINE"]):
                    self.assertNotIn(environment(job), {"release", "publish"})


def registrations():
    """{tag: (machine, access level)} as the setup scripts create the runners (their `create` output)."""
    found = {}
    lines = []
    for machine in ("vps", "playhorizon", "macmini"):
        out = subprocess.run(["bash", str(ROOT / f"tools/ci/gitlab-runner-{machine}.sh"), "create"],
                             capture_output=True, text=True, check=True).stdout
        lines += [(machine, line) for line in out.splitlines() if line.startswith("glab api")]
    # The Windows script is PowerShell: its runner table.
    windows = (ROOT / "tools/ci/gitlab-runner-windows.ps1").read_text()
    for tags, access in re.findall(r"Tags = '([^']+)'; Access = '([^']+)'", windows):
        lines.append(("windows", f"-f tag_list={tags} -f access_level={access}"))
    for machine, line in lines:
        tags = re.search(r"-f tag_list=(\S+)", line)[1].split(",")
        access = re.search(r"-f access_level=(\S+)", line)[1]
        for name in tags:
            found.setdefault(name, []).append((machine, access))
    return found


class RegistrationTests(unittest.TestCase):
    def test_each_tag_has_one_runner_and_the_trusted_ones_are_protected(self):
        found = registrations()
        self.assertEqual(set(found), RUNNERS)
        for name, where in found.items():
            with self.subTest(tag=name):
                if name in PARTNER_REACHABLE:
                    # The light pool spans the VPS and playhorizon; neither is protected.
                    self.assertEqual({access for _, access in where}, {"not_protected"})
                else:
                    self.assertEqual(len(where), 1, where)
                    self.assertEqual(where[0][1], "ref_protected" if name in PROTECTED_RUNNERS else "not_protected")
        self.assertEqual({machine for name in MAC for machine, _ in found[name]}, {"macmini"})
        self.assertEqual(found["horizon-game"], [("playhorizon", "not_protected")])


class LoadProbeTests(unittest.TestCase):
    def test_every_checks_job_ends_with_a_bounded_load_probe_that_cannot_fail_it(self):
        for name, job in gitlab_ci.jobs().items():
            if tag(job) == "horizon-checks" and job.get("image") == "horizon-ci/checks:1":
                with self.subTest(job=name):
                    probe = job["after_script"][0]
                    self.assertTrue(probe.startswith("timeout "), probe)
                    self.assertIn("load_probe.sh", probe)
                    self.assertIn("|| echo", probe)

    def test_the_load_probe_prints_one_line_and_succeeds(self):
        env = {**os.environ, "CI_JOB_NAME": "verify-test", "CI_JOB_STARTED_AT": "2026-01-01T00:00:00Z"}
        result = subprocess.run(["bash", str(ROOT / "tools/ci/load_probe.sh")], env=env, capture_output=True,
                                text=True, timeout=30)
        self.assertEqual(result.returncode, 0, result.stderr)
        lines = result.stdout.splitlines()
        self.assertEqual(len(lines), 1, result.stdout)
        self.assertTrue(lines[0].startswith("load probe: verify-test on "), lines[0])


if __name__ == "__main__":
    unittest.main()
