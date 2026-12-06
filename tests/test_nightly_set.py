import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from tools.ci import gitlab_api
from tools.ci import nightly_set as ns

ROOT = Path(__file__).resolve().parents[1]
PATTERNS = ns.guarded_patterns((ROOT / ".gitlab/CODEOWNERS").read_text())


def pr(n, head="h", state="open", files=("crates/horizon-world/src/lib.rs",), base="main"):
    return ns.PullRequest(n, state, f"{head}{n}", f"Fix {n}", f"dev{n}", base, list(files))


class CheckTests(unittest.TestCase):
    """Ludovic, 2026-10-30, at the Team's request: a Nightly takes any open merge request to main, reviewed or not,
    as long as it leaves what CODEOWNERS guards alone."""

    def test_an_open_merge_request_to_main_is_accepted(self):
        self.assertIsNone(ns.check(pr(1), 1, PATTERNS))

    def test_a_guarded_file_is_refused(self):
        why = ns.check(pr(1, files=["crates/horizon-world/src/lib.rs", ".gitlab/CODEOWNERS"]), 1, PATTERNS)
        self.assertIn("only the council merges", why)

    def test_the_other_guards_stay(self):
        self.assertIn("not main", ns.check(pr(1, base="release"), 1, PATTERNS))
        self.assertIn("is closed", ns.check(pr(1, state="closed"), 1, PATTERNS))
        self.assertIn("isn't a merge request", ns.check(None, 1, PATTERNS))

    def test_lookup_reads_gitlab_and_a_cut_listing_is_refused(self):
        mr = {"state": "opened", "sha": "a" * 40, "title": "paths", "author": {"username": "dev"},
              "target_branch": "main"}
        for complete, refused in ((True, False), (False, True)):
            with mock.patch.object(gitlab_api, "merge_request", return_value=mr), \
                    mock.patch.object(gitlab_api, "merge_request_files",
                                      return_value=(["unowned/a.txt"], complete)):
                candidate = ns.lookup()(123)
            self.assertEqual((candidate.state, candidate.head, candidate.author), ("open", "a" * 40, "dev"))
            self.assertEqual("can't be checked" in (ns.check(candidate, 123, PATTERNS) or ""), refused)


class RefusalTests(unittest.TestCase):
    def test_what_codeowners_guards_is_refused(self):
        for path in (".gitlab/ci/x.yml", ".gitlab-ci.yml", "tools/ci/nightly.py", "crates/horizon-release-sign/src/lib.rs",
                     "crates/horizon-server/src/update.rs", "launcher/src/backend.rs", "launcher/links.json",
                     "launcher/src/signed.rs", "tools/release_train.py"):
            self.assertTrue(ns.guarded(path, PATTERNS), path)
        for path in ("crates/horizon-client/src/game.rs", "launcher/src/main.rs", "tools/ci.py", "docs/x.md",
                     "crates/horizon-server/src/main.rs"):
            self.assertFalse(ns.guarded(path, PATTERNS), path)
        self.assertTrue(ns.guarded("tools/ci/x.py", ns.guarded_patterns("")))  # even without CODEOWNERS

    def test_the_sdk_and_self_update_code_and_the_build_setup_are_guarded(self):
        # Siblings of the single files CODEOWNERS named first: they verify SDKs, install the launcher's own
        # update, resolve what is downloaded, or set how the release archives are built.
        for path in ("launcher/src/backend/release_selection.rs", "launcher/src/update_handoff.rs",
                     "launcher/src/native_mods/sdk_cache.rs", "crates/cargo-horizon-mod/src/sdk_fetch.rs",
                     "xtask/src/main.rs", ".cargo/config.toml"):
            self.assertTrue(ns.guarded(path, ns.guarded_patterns("")), path)  # even if CODEOWNERS lost it
            # The real CODEOWNERS names the council for it: read here, apart from the fallback list.
            owned = [line.split() for line in (ROOT / ".gitlab/CODEOWNERS").read_text().splitlines()
                     if line.strip() and not line.lstrip().startswith("#")]
            self.assertTrue(any(owners[1:] == ["@horizon-rust/council"] and (
                path == owners[0].lstrip("/") or (owners[0].endswith("/") and path.startswith(owners[0].lstrip("/"))))
                for owners in owned), f"CODEOWNERS gives {path} no council rule")
        for path in ("launcher/src/backend/settings.rs", "launcher/src/nightly.rs"):
            self.assertFalse(ns.guarded(path, PATTERNS), path)

    def test_wildcard_and_slashless_directory_patterns_guard_descendants(self):
        patterns = ns.guarded_patterns('/packages/** @council\n/council-only @council\n/scripts/*.py @council\n')
        self.assertTrue(ns.guarded('packages/x/y.rs', patterns))
        self.assertTrue(ns.guarded('council-only/notes/x.md', patterns))
        self.assertTrue(ns.guarded('scripts/task.py', patterns))
        self.assertFalse(ns.guarded('scripts/task.txt', patterns))
        self.assertFalse(ns.guarded('scripts/task.py\n', patterns))
        self.assertFalse(ns.guarded('packages-dev/x.rs', patterns))
        self.assertFalse(ns.guarded('council-only-other/x.md', patterns))

    def test_wildcard_folder_patterns_guard_every_file_under_them(self):
        patterns = ns.guarded_patterns('/packages/*/ @council\n/packages/**/x.rs @council\n')
        self.assertTrue(ns.guarded('packages/x/a.rs', patterns))
        self.assertTrue(ns.guarded('packages/x.rs', patterns))  # **/ matches zero folders
        self.assertTrue(ns.guarded('packages/a/b/x.rs', patterns))
        self.assertTrue(ns.guarded('packages/line\nname/x.rs', patterns))
        self.assertFalse(ns.guarded('other/x/a.rs', patterns))  # negative control
        self.assertFalse(ns.guarded('other/x/y/a.rs', patterns))  # the folder must be under packages/

    def test_terminal_star_differs_from_an_explicit_directory_rule(self):
        patterns = ns.guarded_patterns('docs/* @council\n')
        self.assertTrue(ns.guarded('docs/getting-started.md', patterns))
        self.assertFalse(ns.guarded('docs/build-app/troubleshooting.md', patterns))
        self.assertTrue(ns.guarded('docs/build-app/troubleshooting.md',
                                   ns.guarded_patterns('docs/*/ @council\n')))
        self.assertTrue(ns.guarded('nested/logs/today.txt',
                                   ns.guarded_patterns('**/logs @council\n')))
        self.assertTrue(ns.guarded('nested/line\nname/logs/today.txt',
                                   ns.guarded_patterns('**/logs @council\n')))

    def test_unrooted_codeowners_rules_guard_at_their_path_scope(self):
        cases = (
            ('owned', ('owned', 'owned/a.txt', 'nested/owned/a.txt'),
             ('owned-other/a.txt', 'nested/owned-other/a.txt')),
            ('owned/', ('owned/a.txt', 'nested/owned/a.txt'),
             ('owned', 'owned-other/a.txt')),
            ('*.rs', ('a.rs', 'nested/a.rs', 'nested/a.rs/notes.txt'),
             ('a.rs.bak', 'nested/a.txt')),
            ('packages/*/', ('packages/a/x.txt', 'packages/a/nested/x.txt'),
             ('nested/packages/a/x.txt', 'packages-other/a/x.txt')),
            ('shared/owned', ('shared/owned', 'shared/owned/a.txt'),
             ('nested/shared/owned/a.txt', 'shared/owned-other/a.txt')),
            ('/owned', ('owned', 'owned/a.txt'),
             ('nested/owned/a.txt', 'owned-other/a.txt')),
        )
        for rule, guarded, unguarded in cases:
            with self.subTest(rule=rule):
                patterns = ns.guarded_patterns(f'# ignored @council\n\n  {rule} @council\n')
                for path in guarded:
                    self.assertTrue(ns.guarded(path, patterns), path)
                for path in unguarded:
                    self.assertFalse(ns.guarded(path, patterns), path)
                self.assertFalse(ns.guarded('#/notes.txt', patterns))


class BuildTests(unittest.TestCase):
    def test_builds_are_numbered_per_day(self):
        self.assertEqual(ns.next_build("2026-10-28", []), "nightly/build-2026-10-28-1")
        self.assertEqual(ns.next_build("2026-10-28", ["nightly/build-2026-10-28-1", "nightly/build-2026-10-28-4"]),
                         "nightly/build-2026-10-28-5")


def sh(repo, *args, env=None):
    return subprocess.run(["git", *args], cwd=repo, check=True, capture_output=True, text=True,
                          env={**os.environ, **(env or {})}).stdout.strip()


class AssemblyTests(unittest.TestCase):
    """A fixture repository: main and three merge requests, two of them touching the same line."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.repo = self.tmp.name
        ident = {"GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t", "GIT_COMMITTER_NAME": "t",
                 "GIT_COMMITTER_EMAIL": "t@t", "GIT_AUTHOR_DATE": "2026-10-28T10:00:00Z",
                 "GIT_COMMITTER_DATE": "2026-10-28T10:00:00Z"}
        self.env = ident
        sh(self.repo, "init", "-q", "-b", "main")
        self.write({"a.txt": "a\n", "b.txt": "b\n", "c.txt": "c\n"})
        self.main = self.commit("main")
        self.p1 = self.branch("p1", {"a.txt": "a from p1\n"})
        self.p2 = self.branch("p2", {"b.txt": "b from p2\n", ".gitattributes": "* filter=evil\n"})
        self.p3 = self.branch("p3", {"a.txt": "a from p3\n"})
        sh(self.repo, "checkout", "-q", "main")

    def tearDown(self):
        self.tmp.cleanup()

    def write(self, files):
        for name, text in files.items():
            Path(self.repo, name).write_text(text)

    def commit(self, message):
        sh(self.repo, "add", "-A")
        sh(self.repo, "commit", "-q", "-m", message, env=self.env)
        return sh(self.repo, "rev-parse", "HEAD")

    def branch(self, name, files):
        sh(self.repo, "checkout", "-q", "-b", name, self.main)
        self.write(files)
        return self.commit(name)

    def test_clean_merges_in_order_and_the_same_inputs_give_the_same_commit(self):
        built = ns.assemble(self.main, [(1, self.p1), (2, self.p2)], cwd=self.repo)
        self.assertEqual(sh(self.repo, "show", f"{built}:a.txt"), "a from p1")
        self.assertEqual(sh(self.repo, "show", f"{built}:b.txt"), "b from p2")
        self.assertEqual(sh(self.repo, "rev-list", "--count", f"{self.main}..{built}", "--first-parent"), "2")
        self.assertEqual(ns.assemble(self.main, [(1, self.p1), (2, self.p2)], cwd=self.repo), built)
        # nothing was checked out: the working tree is still main's
        self.assertEqual(Path(self.repo, "a.txt").read_text(), "a\n")
        self.assertFalse(Path(self.repo, ".gitattributes").exists())

    def test_two_pull_requests_that_conflict_are_named(self):
        with self.assertRaises(ns.Conflict) as e:
            ns.assemble(self.main, [(1, self.p1), (2, self.p2), (3, self.p3)], cwd=self.repo)
        self.assertEqual((e.exception.number, e.exception.other, e.exception.files), (3, 1, ["a.txt"]))
        self.assertIn("!1 and !3 conflict in `a.txt`", e.exception.text())

    def test_a_conflict_with_main_says_so(self):
        sh(self.repo, "checkout", "-q", "main")
        self.write({"a.txt": "a from main\n"})
        main = self.commit("main moves")
        with self.assertRaises(ns.Conflict) as e:
            ns.assemble(main, [(1, self.p1)], cwd=self.repo)
        self.assertIsNone(e.exception.other)
        self.assertIn("conflicts with main", e.exception.text())

    def test_changed_files_finds_guarded_paths(self):
        self.assertEqual(sorted(ns.changed_files(self.main, self.p2, cwd=self.repo)), [".gitattributes", "b.txt"])

    def test_changed_files_preserves_repository_paths_for_the_guard(self):
        # Git's display quoting and text/newline decoding must not change the paths
        # the guard sees. Include an unrelated file to control the guard's scope.
        paths = ("packages/café.rs", "packages/ space .rs", "unowned/café.rs")
        if os.name != "nt":
            paths += ("packages/tab\tname.rs", "packages/line\nname.rs", "packages/carriage\rname.rs",
                      os.fsdecode(b"packages/invalid-\xff.rs"))
        for path in paths:
            target = Path(self.repo, path)
            target.parent.mkdir(parents=True, exist_ok=True)
            try:
                target.write_text("new\n")
            except OSError as error:
                if error.errno != errno.EILSEQ:
                    raise
                self.skipTest("this file system refuses a file name that isn't UTF-8 (macOS's APFS)")
        head = self.commit("paths Git would quote")
        changed = ns.changed_files(self.main, head, cwd=self.repo)
        self.assertCountEqual(changed, paths)
        patterns = ns.guarded_patterns("/packages/*.rs @council\n")
        for path in changed:
            self.assertEqual(ns.guarded(path, patterns), path.startswith("packages/"), path)


class StateTests(unittest.TestCase):
    """The nightly-state branch on a local bare repository standing in for origin."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.origin, self.repo = Path(self.tmp.name, "origin.git"), Path(self.tmp.name, "work")
        # Pushes go to CI_SERVER_URL/CI_PROJECT_PATH.git: here, the bare repository.
        env = mock.patch.dict(os.environ, {"CI_SERVER_URL": f"file://{self.tmp.name}", "CI_PROJECT_PATH": "origin"})
        env.start()
        self.addCleanup(env.stop)
        subprocess.run(["git", "init", "-q", "--bare", str(self.origin)], check=True)
        subprocess.run(["git", "init", "-q", str(self.repo)], check=True)
        sh(self.repo, "remote", "add", "origin", str(self.origin))

    def tearDown(self):
        self.tmp.cleanup()

    def test_first_save_then_load(self):
        self.assertEqual(ns.load_state(str(self.repo)), ({}, "", None))
        ns.update_state(lambda st, b: ({"prs": [1]}, b + "{}\n", "first"), "t", cwd=str(self.repo))
        state, builds, head = ns.load_state(str(self.repo))
        self.assertEqual((state, builds), ({"prs": [1]}, "{}\n"))
        self.assertIn("first", sh(self.repo, "log", "-1", "--format=%s", head))

    def test_a_run_that_pushed_first_is_kept(self):
        ns.update_state(lambda st, b: ({"prs": [1]}, b, "one"), "t", cwd=str(self.repo))
        other = Path(self.tmp.name, "other")
        subprocess.run(["git", "init", "-q", str(other)], check=True)
        sh(other, "remote", "add", "origin", str(self.origin))
        seen = []

        def add_two(st, b):
            seen.append(list(st.get("prs", [])))
            if len(seen) == 1:  # meanwhile another run saves first
                ns.update_state(lambda s2, b2: ({"prs": s2["prs"] + [3]}, b2, "other"), "t", cwd=str(other))
            return {"prs": st["prs"] + [2]}, b, "two"
        final = ns.update_state(add_two, "t", cwd=str(self.repo))
        self.assertEqual(seen, [[1], [1, 3]])
        self.assertEqual(final["prs"], [1, 3, 2])
        self.assertEqual(ns.load_state(str(self.repo))[0]["prs"], [1, 3, 2])

    def test_builds_today_lists_the_days_branches(self):
        sh(self.repo, "commit", "-q", "--allow-empty", "-m", "x", env={
            "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t", "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@t"})
        head = sh(self.repo, "rev-parse", "HEAD")
        for name in ("nightly/build-2026-10-28-1", "nightly/build-2026-10-28-2", "nightly/build-2026-10-27-1"):
            self.assertTrue(ns.push(head, name, "t", cwd=str(self.repo)))
        self.assertEqual(sorted(ns.builds_today("2026-10-28", cwd=str(self.repo))),
                         ["nightly/build-2026-10-28-1", "nightly/build-2026-10-28-2"])


if __name__ == "__main__":
    unittest.main()
