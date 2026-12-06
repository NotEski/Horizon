import contextlib
import datetime as dt
import os
import subprocess
import sys
import textwrap
import tomllib
from pathlib import Path
import tempfile
import unittest
from unittest import mock

from tools import release_train as train



def owning_workspace(folder):
    """The manifest of the workspace a package belongs to: the nearest Cargo.toml at or above it with [workspace]."""
    for candidate in (folder, *folder.parents):
        manifest = candidate / "Cargo.toml"
        if manifest.exists() and "workspace" in tomllib.loads(manifest.read_text(encoding="utf-8")):
            return manifest
    return None


def path_closure(start):
    """The package folders `start` reaches through `path`: every dependency kind of `start` (its tests build there
    too), then normal and build dependencies (what Cargo builds of a dependency). An entry with `workspace = true`
    takes its `path` from the owning workspace's [workspace.dependencies], relative to that manifest."""
    start = start.resolve()
    seen, todo = set(), [start]
    while todo:
        folder = todo.pop()
        if folder in seen:
            continue
        seen.add(folder)
        manifest = tomllib.loads((folder / "Cargo.toml").read_text(encoding="utf-8"))
        kinds = ["dependencies", "build-dependencies"] + (["dev-dependencies"] if folder == start else [])
        tables = [manifest.get(kind, {}) for kind in kinds]
        tables += [target.get(kind, {}) for target in manifest.get("target", {}).values() for kind in kinds]
        for table in tables:
            for name, spec in table.items():
                if not isinstance(spec, dict):
                    continue
                if spec.get("workspace") is True:
                    workspace = owning_workspace(folder)
                    inherited = tomllib.loads(workspace.read_text(encoding="utf-8")).get("workspace", {})
                    spec = inherited.get("dependencies", {}).get(name)
                    if isinstance(spec, dict) and "path" in spec:
                        todo.append((workspace.parent / spec["path"]).resolve())
                elif "path" in spec:
                    todo.append((folder / spec["path"]).resolve())
    return seen


def launcher_path_crates():
    """The crates/ folders the launcher's manifest reaches through `path`."""
    folders = {folder.relative_to(train.ROOT.resolve()).as_posix() + "/" for folder in path_closure(train.ROOT / "launcher")}
    outside = {folder for folder in folders if not folder.startswith(("crates/", "launcher/"))}
    assert not outside, f"the launcher builds path crates outside crates/: {sorted(outside)}"
    return {folder for folder in folders if folder.startswith("crates/")}


NOW = dt.datetime(2026, 10, 15, 12, 0, tzinfo=dt.timezone.utc)


def pr(number, title="Fix a thing", labels=(), paths=("crates/horizon-client/src/game.rs",), issues=(), author="ludovic111",
       merged=dt.timedelta(hours=9)):
    return {"number": number, "title": title, "labels": list(labels), "paths": list(paths), "issues": list(issues),
            "author": author, "url": f"https://gitlab.com/horizon-rust/horizon/-/merge_requests/{number}", "merged_at": NOW - merged}


def merged_mr(number, commit, description=""):
    """A merged merge request as GitLab's REST API lists it, landed on main as `commit` (squashed)."""
    return {"iid": number, "sha": f"head-{number}", "merge_commit_sha": None, "squash_commit_sha": commit,
            "title": " Fix a thing ", "web_url": f"https://gitlab.com/horizon-rust/horizon/-/merge_requests/{number}",
            "merged_at": (NOW - dt.timedelta(hours=9)).isoformat().replace("+00:00", "Z"),
            "author": {"username": "contributor"}, "labels": [], "description": description}


def listing(records):
    """gitlab_api.pages over `records`, answering each `iids[]` query with the records it names; records each call."""
    calls = []

    def pages(path, **params):
        calls.append((path, params))
        return [record for record in records if record["iid"] in params["iids[]"]]
    return calls, mock.patch.object(train.gitlab_api, "pages", pages)


class ReleaseTrainTests(unittest.TestCase):
    def test_project_merge_identity_before_metadata(self):
        # !27 is a number no merge request of this project landed as that commit; !28's subject is also on another
        # commit. Only (28, own) is this project's.
        calls, patch = listing([merged_mr(28, "own")])
        with patch, mock.patch.object(train, "run", return_value="root"), \
                mock.patch.object(train, "merged_pull_requests", return_value=[
                    (27, "imported"), (28, "collision"), (28, "own")]), \
                mock.patch.object(train, "changed_paths", return_value=["launcher/src/main.rs"]):
            last, prs = train.gather("launcher", "head", releases=[])
        self.assertIsNone(last)
        self.assertEqual([p["number"] for p in prs], [28])
        self.assertEqual(len(calls), 1)
        self.assertEqual(calls[0][1]["iids[]"], [27, 28])
        self.assertEqual(calls[0][1]["state"], "merged")
        self.assertTrue(train.decision("launcher", prs, NOW)[0])
        _, body = train.notes("launcher", "launcher@0.2.0", prs, [])
        self.assertIn("!28", body)
        self.assertNotIn("!27", body)

    def test_first_release_with_only_imported_history(self):
        _, patch = listing([])
        with patch, mock.patch.object(train, "run", return_value="root"), \
                mock.patch.object(train, "merged_pull_requests", return_value=[(27, "imported")]):
            last, prs = train.gather("launcher", "head", releases=[])
        self.assertIsNone(last)
        self.assertEqual(prs, [])
        self.assertEqual(train.next_launcher_tag([], False, (0, 2)), "launcher@0.2.0")
        self.assertTrue(train.decision("launcher", prs, NOW, new_line="0.2")[0])
        self.assertFalse(train.decision("launcher", prs, NOW)[0])

    def test_release_metadata_errors_are_not_imports(self):
        with mock.patch.object(train, "merged_pull_requests", return_value=[(28, "own")]), \
                mock.patch.object(train.gitlab_api, "pages", side_effect=train.gitlab_api.Error("API unavailable")):
            with self.assertRaisesRegex(train.gitlab_api.Error, "API unavailable"):
                train.merged_between("launcher", "base", "head")
        broken = merged_mr(28, "own")
        broken["merged_at"] = "invalid date"
        _, patch = listing([broken])
        with patch, mock.patch.object(train, "merged_pull_requests", return_value=[(28, "own")]):
            with self.assertRaises(ValueError):
                train.merged_between("launcher", "base", "head")

    def test_a_large_history_reads_a_hundred_merge_requests_a_call(self):
        records = [merged_mr(n, f"sha-{n}") for n in range(1, 301)]
        records[0].update(author=None, labels=["bug"], description="Fixes #9, #3.\n\nSee #4 for the background.")
        records[1].update(squash_commit_sha=None, merge_commit_sha="sha-2")  # merged with a merge commit
        calls, patch = listing(records)
        with patch, mock.patch.object(train, "merged_pull_requests", return_value=[
                    (n, f"sha-{n}") for n in range(1, 301)]), \
                mock.patch.object(train, "changed_paths", return_value=["launcher/src/main.rs"]):
            prs = train.merged_between("launcher", "base", "head")
        self.assertEqual(len(prs), 300)
        self.assertEqual(len(calls), 3)
        self.assertEqual(prs[0]["title"], "Fix a thing")
        self.assertEqual(prs[0]["issues"], [3, 9])
        self.assertEqual(prs[0]["labels"], ["bug"])
        self.assertEqual(prs[0]["author"], "")
        self.assertEqual(prs[1]["number"], 2)
        self.assertEqual(prs[-1]["merged_at"], NOW - dt.timedelta(hours=9))

    def test_merges_are_found_by_their_subjects(self):
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(train, "ROOT", Path(tmp)):
            git = lambda *arguments: subprocess.run(["git", *arguments], cwd=tmp, check=True, capture_output=True)
            git("init", "-q")
            for subject in ("Root", "Merge pull request #3 from a/b", "Old squash (#4)", "New squash (!5)",
                            "A commit pushed straight to main"):
                git("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", subject)
            root = train.run("git", "rev-list", "--max-parents=0", "HEAD").strip()
            self.assertEqual([number for number, _ in train.merged_pull_requests(root, "HEAD")], [3, 4, 5])

    def test_the_launcher_paths_are_every_crate_the_launcher_builds_in(self):
        listed = {path for path in train.LAUNCHER_PATHS if path.startswith("crates/")}
        self.assertEqual(listed, launcher_path_crates(),
                         "LAUNCHER_PATHS in tools/release_train.py must list launcher/Cargo.toml's path crates")

    def test_the_launcher_release_paths_are_a_deliberate_choice(self):
        # Changing what counts toward a launcher release is a decision, not a sync with LAUNCHER_PATHS (see its comment).
        self.assertEqual(train.LAUNCHER_RELEASE_PATHS, [
            "launcher/",
            "crates/horizon-bench/",
            "crates/horizon-friends/",
            "crates/horizon-mcp/",
            "crates/horizon-mod-api-gen/",
            "crates/horizon-mod-package/",
            "crates/horizon-port-pack/",
            "crates/horizon-prepare/",
            "crates/horizon-release-sign/",
            "crates/horizon-system/",
            "crates/horizon-theme/",
            "packaging/icons/",
            "packaging/linux/",
            "packaging/macos/",
        ])
        self.assertFalse(train.player_facing("crates/horizon-world/src/lib.rs", "launcher"))

    def test_every_launcher_release_path_runs_the_launcher_checks(self):
        self.assertLessEqual(set(train.LAUNCHER_RELEASE_PATHS), set(train.LAUNCHER_PATHS))

    def test_the_closure_follows_inline_and_workspace_inherited_paths(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()

            def write(folder, text):
                (root / folder).mkdir(parents=True, exist_ok=True)
                (root / folder / "Cargo.toml").write_text(textwrap.dedent(text))

            write(".", """
                [workspace]
                members = ["crates/*"]
                [workspace.dependencies]
                inherited = { path = "crates/inherited" }
            """)
            write("app", """
                [package]
                name = "app"
                [workspace]
                [dependencies]
                middle = { path = "../crates/middle" }
                [dev-dependencies]
                test-only = { path = "../crates/test-only" }
            """)
            write("crates/middle", """
                [package]
                name = "middle"
                [dependencies]
                inherited = { workspace = true }
                [dev-dependencies]
                not-built = { path = "../not-built" }
            """)
            for name in ("inherited", "test-only", "not-built"):
                write(f"crates/{name}", f'[package]\nname = "{name}"\n')
            self.assertEqual({folder.relative_to(root).as_posix() for folder in path_closure(root / "app")},
                             {"app", "crates/middle", "crates/inherited", "crates/test-only"})

    def test_the_launcher_pipeline_runs_for_every_launcher_path(self):
        from tests import gitlab_ci
        self.assertEqual(set(gitlab_ci.config()[".launcher-paths"]),
                         {path + "**/*" for path in train.LAUNCHER_PATHS}
                         | {".gitlab/ci/launcher.yml", "tools/ci/gitlab/launcher*.sh"},
                         "launcher.yml's .launcher-paths must be tools/release_train.py's LAUNCHER_PATHS")

    def test_player_facing_paths(self):
        exporters = {"mods/horizon/src/test/java/dev/horizonlab/parity/VanillaMobDataExporter.java"}
        self.assertTrue(train.player_facing("crates/horizon-client/src/game.rs", "game"))
        self.assertTrue(train.player_facing("Cargo.lock", "game"))
        self.assertTrue(train.player_facing("xtask/src/main.rs", "game"))
        self.assertTrue(train.player_facing(next(iter(exporters)), "game", exporters))
        self.assertFalse(train.player_facing("mods/horizon/src/test/java/dev/horizonlab/parity/VanillaFoodOracle.java", "game", exporters))
        self.assertFalse(train.player_facing("crates/horizon-world/examples/probe.rs", "game"))
        self.assertFalse(train.player_facing("crates/horizon-client/README.md", "game"))
        self.assertFalse(train.player_facing("tools/test_food_parity.py", "game"))
        self.assertFalse(train.player_facing("launcher/src/main.rs", "game"))
        self.assertTrue(train.player_facing("launcher/src/main.rs", "launcher"))
        self.assertTrue(train.player_facing("crates/horizon-prepare/src/lib.rs", "launcher"))
        self.assertFalse(train.player_facing("launcher/links.json", "launcher"))
        self.assertFalse(train.player_facing("crates/horizon-client/src/game.rs", "launcher"))
        self.assertFalse(train.player_facing("crates/horizon-mod-api-gen/dispatch-tests/src/fixtures/api/DragonPhase.rs", "launcher"))
        self.assertFalse(train.player_facing("crates/horizon-mod-api-gen/dispatch-tests/src/fixtures/api/DragonPhase.rs", "game"))
        self.assertTrue(train.player_facing("crates/horizon-mod-api-gen/src/build.rs", "launcher"))

    def test_the_exporters_are_those_horizon_prepare_names(self):
        found = train.exporters()
        self.assertIn(train.EXPORTERS + "VanillaMobDataExporter.java", found)
        self.assertTrue(all(path.endswith(".java") for path in found))

    def test_game_tags_count_up_within_a_day(self):
        today = dt.date(2026, 10, 15)
        self.assertEqual(train.next_game_tag(["v2026.10.14", "launcher-v0.1.4"], today), "v2026.10.15")
        self.assertEqual(train.next_game_tag(["v2026.10.15"], today), "v2026.10.15.01")
        self.assertEqual(train.next_game_tag(["v2026.10.15", "v2026.10.15.01", "v2026.10.15.02"], today), "v2026.10.15.03")
        # Unpadded tags from before the change still count, and the next one sorts after them as text too.
        self.assertEqual(train.next_game_tag(["v2026.10.15", "v2026.10.15.9", "v2026.10.15.20"], today), "v2026.10.15.21")
        self.assertEqual(train.next_game_tag(["v2026.10.15", "v2026.10.15.08"], today), "v2026.10.15.09")
        tags = ["v2026.10.15.09", "v2026.10.15.10", "v2026.10.15"]
        self.assertEqual(sorted(tags), sorted(tags, key=train.tag_key))

    def test_launcher_tags_bump_the_patch_or_the_minor(self):
        tags = ["launcher-v0.1.3", "launcher-v0.1.10", "v2026.10.15", "launcher-v0.1.4"]
        self.assertEqual(train.next_launcher_tag(tags, minor=False), "launcher-v0.1.11")
        self.assertEqual(train.next_launcher_tag(tags, minor=True), "launcher-v0.2.0")

    def test_0_2_tags_follow_every_tag_from_before(self):
        order = ["launcher-v0.1.9", "launcher-v0.16.0", "v2026.10.19.15", "v2026.10.21", "v0.2.0-beta.1", "v0.2.0",
                 "v0.2.1-beta", "v0.2.1-beta.1", "v0.2.1-beta.2", "v0.2.1-beta.11", "v0.2.1-rc.1", "v0.2.1", "v0.2.9",
                 "v0.2.10", "v0.3.0-1", "v0.3.0-alpha", "v0.3.0", "v1.0.0"]
        self.assertEqual(sorted(reversed(order), key=train.tag_key), order)
        self.assertGreater(train.tag_key("launcher@0.2.0"), train.tag_key("launcher-v0.16.0"))
        self.assertEqual(train.tag_key("v2026.10.19"), train.tag_key("v2026.10.19.0"))
        for tag in ["v0.2.0", "v0.3.0-rc.1", "v2026.10.21", "v2026.10.19.15"]:
            self.assertTrue(train.is_game_tag(tag), tag)
        for tag in ["launcher@0.2.0", "launcher-v0.2.0", "v0.2", "vnext", "v2026.10.21-x", "v0.2.0-"]:
            self.assertFalse(train.is_game_tag(tag), tag)
        self.assertTrue(train.is_launcher_tag("launcher@0.2.0") and train.is_launcher_tag("launcher-v0.16.0"))
        self.assertFalse(train.is_launcher_tag("v0.2.0"))

    def test_tags_on_a_release_line(self):
        line = (0, 2)
        before = ["v2026.10.19.15", "v2026.10.21", "launcher-v0.16.0", "launcher-v0.2.0", "launcher-v0.2.1"]
        today = dt.date(2026, 10, 23)
        self.assertEqual(train.next_game_tag(before, today, line), "v0.2.0")
        self.assertEqual(train.next_launcher_tag(before, minor=True, line=line), "launcher@0.2.0")
        self.assertTrue(train.first_on_line(before, "v", line))
        after = before + ["v0.2.0", "v0.2.1", "launcher@0.2.0", "v0.3.0-rc.1"]
        self.assertEqual(train.next_game_tag(after, today, line), "v0.2.2")
        # A feature doesn't move the line; only .gitlab/release-line.txt does.
        self.assertEqual(train.next_launcher_tag(after, minor=True, line=line), "launcher@0.2.1")
        self.assertFalse(train.first_on_line(after, "v", line))
        self.assertTrue(train.first_on_line(after, "v", (0, 3)), "a pre-release isn't the line's first release")
        self.assertEqual(train.next_game_tag(after, today, (0, 3)), "v0.3.0")
        with self.assertRaises(SystemExit):
            train.next_game_tag(after + ["v0.3.0"], today, line)
        # Without a line, the tags from before 0.2, whatever 0.2 tags exist.
        self.assertEqual(train.next_game_tag(before, today), "v2026.10.23")
        self.assertEqual(train.next_launcher_tag(after, minor=False), "launcher-v0.16.1")

    def test_the_release_line_file(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "release-line.txt"
            self.assertIsNone(train.release_line(path))
            path.write_text("0.2\n")
            self.assertEqual(train.release_line(path), (0, 2))
            path.write_text("0.2.0\n")
            with self.assertRaises(SystemExit):
                train.release_line(path)
        # Not set on main until the switch to 0.2 (docs/versioning.md).
        self.assertIsNone(train.release_line()) if not train.LINE_FILE.exists() else self.assertIsNotNone(train.release_line())

    def test_a_new_line_releases_at_once_unless_paused(self):
        self.assertEqual(train.decision("game", [], NOW, new_line="0.2"), (True, "the first release of 0.2"))
        self.assertFalse(train.decision("game", [], NOW, paused=True, new_line="0.2")[0])
        self.assertFalse(train.decision("game", [], NOW)[0])

    def test_the_first_release_of_0_2_says_what_changed(self):
        title, body = train.notes("game", "v0.2.0", [pr(1)], [], previous="v2026.10.21")
        self.assertTrue(title.startswith("Horizon 0.2.0: "), title)
        body = body.removeprefix(train.PLAYERS + "\n\n")
        self.assertTrue(body.startswith("Horizon is numbered from now on: this is Horizon 0.2.0, the release after 2026.10.21."))
        self.assertIn("`horizon-server update --version v0.2.0`", body)
        title, body = train.notes("launcher", "launcher@0.2.0", [], [], previous="launcher-v0.17.0")
        self.assertEqual(title, "Horizon launcher 0.2.0")
        self.assertIn("the release after launcher 0.17.0", body)
        self.assertIn("Rebuilt from the latest main.", body)
        body = train.notes("game", "v0.3.0", [pr(1)], [], previous="v0.2.14")[1]
        self.assertTrue(body.startswith(train.PLAYERS + "\n\nThe first release of Horizon 0.3."))
        for version, previous in [("v0.2.1", "v0.2.0"), ("v0.3.0-rc.1", "v0.2.9"), ("v2026.10.23", "v2026.10.21")]:
            body = train.notes("game", version, [pr(1)], [], previous=previous)[1]
            self.assertTrue(body.startswith(train.PLAYERS + "\n\n### Fixed"), (version, body))

    def test_decision(self):
        minute = dt.timedelta(minutes=1)
        decide = lambda prs, **kw: train.decision("game", prs, NOW, **kw)[0]
        hour = 60 * minute
        five = lambda newest: [pr(n, merged=newest + n * minute) for n in range(5)]
        self.assertTrue(decide(five(6 * minute)), "a batch, settled for the debounce")
        self.assertFalse(decide(five(2 * minute)), "a batch still merging")
        self.assertFalse(decide(five(6 * minute)[:4]), "not yet a batch")
        self.assertFalse(decide([pr(1, merged=5 * hour)]), "a lone fix waits for others")
        self.assertTrue(decide([pr(1, merged=6 * hour)]), "until the oldest has waited 6 hours")
        self.assertTrue(decide([pr(1, merged=7 * hour), pr(2, merged=minute)]), "merges that never pause still ship")
        self.assertFalse(decide([pr(n, merged=6 * minute) for n in range(4)] + [pr(9, labels=["skip-release"])]),
                         "work players don't see doesn't fill a batch")
        self.assertTrue(decide([pr(1, labels=["release-now"], merged=minute)]))
        self.assertFalse(decide([pr(1, paths=[])]), "nothing players run")
        self.assertFalse(decide([pr(1, labels=["skip-release"])]))
        self.assertFalse(decide([pr(1, labels=["release-now", "skip-release"])]))
        self.assertFalse(decide([pr(1)], paused=True))
        self.assertTrue(decide([], paused=True, force=True))
        launcher = lambda prs: train.decision("launcher", prs, NOW)[0]
        self.assertFalse(launcher([pr(1, merged=50 * minute)]), "a lone launcher fix waits for others a while")
        self.assertTrue(launcher([pr(1, merged=hour)]), "but only an hour")
        self.assertFalse(launcher(five(2 * minute)), "a launcher batch still merging waits too")

    def test_an_open_release_blocker_holds_every_release_even_forced(self):
        release, why = train.decision("game", [pr(1, labels=["release-now"])], NOW, blockers=[7, 9])
        self.assertFalse(release)
        self.assertEqual(why, "held by release-blocker #7, release-blocker #9")
        self.assertFalse(train.decision("game", [], NOW, force=True, blockers=[7])[0])
        self.assertFalse(train.decision("game", [], NOW, new_line="0.3", blockers=[7])[0])
        self.assertTrue(train.decision("game", [pr(1)], NOW, blockers=[])[0])

    def test_game_releases_ship_only_what_parity_main_passed(self):
        def main(parity, checks, newest=None):
            """parity: the commits parity-main passed on, newest first; checks: those whose checks passed; newest:
            main's newest finished checks, (commit, passed)."""
            stack = contextlib.ExitStack()
            stack.enter_context(mock.patch.object(train.gitlab_api, "green_commits", lambda job, limit: iter(parity)))
            stack.enter_context(mock.patch.object(train.gitlab_api, "checks_passed", lambda sha: sha in checks))
            stack.enter_context(mock.patch.object(train.gitlab_api, "newest_finished_checks",
                                                  lambda limit: newest))
            return stack
        with main(["a"], {"a", "b"}, ("b", True)):
            self.assertEqual(train.green_main_head(), "b", "checks alone: the newest green checks")
            self.assertEqual(train.green_main_head(parity=True), "a", "only a commit parity-main passed")
        with main(["c", "a"], {"a", "b"}):
            self.assertEqual(train.green_main_head(parity=True), "a", "the newest green commit whose checks passed")
        with main(["c"], {"a", "b"}):
            self.assertIsNone(train.green_main_head(parity=True), "its checks must pass too")
        with main([], {"a"}):
            self.assertIsNone(train.green_main_head(parity=True), "nothing parity-main passed")
        with main([], set(), ("c", False)):
            self.assertIsNone(train.green_main_head(), "checks alone: main's newest finished checks must pass")
        with main([], set(), None):
            self.assertIsNone(train.green_main_head(), "no finished checks yet")

    def test_a_release_is_published_only_after_its_smoke_test_and_with_no_blocker(self):
        drew = {"error": None, "frames": 12710, "chunks": 81, "meshed_sections": 550, "player": [160.5, 71.0, 156.5]}
        self.assertIsNone(train.gate(drew, []))
        self.assertEqual(train.gate(drew, [4]), "release-blocker #4 is open")
        self.assertEqual(train.gate(None, []), "no smoke-test.json: the release smoke test did not run")
        self.assertEqual(train.gate(None, [4]),
                         "no smoke-test.json: the release smoke test did not run; release-blocker #4 is open")
        self.assertEqual(train.smoke_problem({**drew, "error": "device lost"}), "the smoke run failed: device lost")
        for broken in ({**drew, "frames": 1499}, {**drew, "chunks": 0}, {**drew, "meshed_sections": 0},
                       {**drew, "player": None}, {}):
            self.assertEqual(train.smoke_problem(broken), "the smoke run did not draw a world", broken)

    def test_notes_never_call_a_release_alpha_or_beta(self):
        _, body = train.notes("game", "v0.2.12", [pr(1)], [])
        self.assertNotIn("alpha", body.lower())
        self.assertNotIn("beta", body.lower())
        self.assertNotIn("Stable", body)

    def test_notes(self):
        prs = [pr(5, "Nether portals: vanilla timing and linking (fixes #94)", issues=[94]),
               pr(6, "Controllers: gilrs input layer and gameplay", labels=["feature"], author="cosmic"),
               pr(7, "Release folder in Rust", labels=["skip-release"]),
               pr(8, "Website footer", paths=[])]
        title, body = train.notes("game", "v2026.10.15.1", prs, ["- Sound cuts out after an hour."])
        self.assertEqual(title, "Horizon 2026.10.15.1: Controllers, nether portals")
        self.assertIn("### New\n- Controllers: gilrs input layer and gameplay (!6)", body)
        self.assertIn("### Fixed\n- Nether portals: vanilla timing and linking (!5, fixes #94)", body)
        self.assertIn("### Known issues\n- Sound cuts out after an hour.", body)
        self.assertNotIn("#7", body)
        self.assertNotIn("#8", body)
        self.assertIn("### Contributors\nThanks to @cosmic.", body)
        self.assertTrue(body.endswith("---\n" + train.DISCLAIMER + "\n"), body)
        self.assertLess(body.index("### New"), body.index("### Fixed"))
        title, _ = train.notes("game", "v2026.10.15.2", [pr(9, "Horizon's mark", labels=["feature"]),
                                                         pr(10, "Game menus", labels=["feature"])], [])
        self.assertEqual(title, "Horizon 2026.10.15.2: Game menus, Horizon's mark", "proper nouns keep their capital")

    def test_a_long_release_is_named_after_its_first_titles(self):
        prs = [pr(n, f"Change number {n} with a fairly long title") for n in range(1, 10)]
        title, _ = train.notes("game", "v2026.10.15", prs, [])
        self.assertTrue(title.startswith("Horizon 2026.10.15: Change number 9"), title)
        self.assertTrue(title.endswith("more fixes"), title)
        self.assertLess(len(title), 100)

    def test_a_feature_split_over_several_pull_requests_is_named_once(self):
        prs = [pr(1, "Controllers: rumble", labels=["feature"]), pr(2, "Controllers: menus", labels=["feature"]),
               pr(3, "Maces: smash attacks"), pr(4, "Fix stuck keys when opening Options")]
        title, _ = train.notes("game", "v2026.10.15", prs, [])
        self.assertEqual(title, "Horizon 2026.10.15: Controllers, stuck keys when opening Options, maces")
        self.assertEqual(train.summary([], [pr(n, f"Change number {n} with a fairly long title") for n in range(4)]),
                         "Change number 3 with a fairly long title and 3 more fixes")

    def test_launcher_notes(self):
        title, body = train.notes("launcher", "launcher-v0.2.0", [pr(3, "Launcher: say the self-update succeeded")], [])
        self.assertEqual(title, "Horizon launcher 0.2.0")
        self.assertIn("### Fixed\n- Launcher: say the self-update succeeded (!3)", body)
        self.assertNotIn("Known issues", body)
        self.assertNotIn(train.PLAYERS, body)
        self.assertNotIn(train.PLAYERS_FOOTER, body)
        self.assertIn("Your launcher updates itself.", body)

    def test_a_game_release_opens_with_the_way_to_the_launcher(self):
        # GitHub's latest is a game release: whoever lands on it is sent to the launcher first (#1647).
        _, body = train.notes("game", "v0.2.50", [pr(1)], ["- Sound cuts out after an hour."])
        self.assertTrue(body.startswith(train.PLAYERS + "\n\n"))
        self.assertTrue(body.endswith("\n\n" + train.PLAYERS_FOOTER + "\n\n---\n" + train.DISCLAIMER + "\n"), body)
        self.assertNotIn("\n", train.PLAYERS, "one line: one HTML block, which ends at the blank line after it")
        self.assertEqual(body.count("playhorizon.dev"), 2, "said at the top and the bottom")
        _, body = train.notes("game", "v0.2.51", [], [])
        self.assertTrue(body.startswith(train.PLAYERS + "\n\nRebuilt from the latest main."))

    def test_known_issues_are_the_bullets_of_the_file(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp, "known-issues.md")
            path.write_text("# Known issues\n\nSome text.\n\n- One.\n- Two, with **bold**.  \n"
                            "  continued with `code`\n\tand a [link](https://example.com).  \n- Three.\n")
            self.assertEqual(train.known_issues(path),
                             ["- One.", "- Two, with **bold**. continued with `code` and a [link](https://example.com).",
                              "- Three."])
            self.assertEqual(train.known_issues(Path(temp, "missing.md")), [])

    def test_known_issues_do_not_include_unrelated_text(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp, "known-issues.md")
            for separator in ["\n", "  \n", "# Heading\n", "Some text.\n"]:
                with self.subTest(separator=separator):
                    path.write_text("  Intro.\n- One.\n  continued.\n" + separator + "  Not an issue.\n- Two.\n")
                    self.assertEqual(train.known_issues(path), ["- One. continued.", "- Two."])
            path.write_text("# Known issues\n\nNo issues.\n")
            self.assertEqual(train.known_issues(path), [])
            path.write_text("")
            self.assertEqual(train.known_issues(path), [])

    def test_notes_keep_the_wrapped_shaderpacks_issue(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp, "known-issues.md")
            path.write_text("- Shader packs have been removed for now. Packs in your\n"
                            "  `shaderpacks` folder are left where they are.\n")
            _, body = train.notes("game", "v0.2.70", [pr(1)], train.known_issues(path))
            self.assertIn("### Known issues\n- Shader packs have been removed for now. Packs in your "
                          "`shaderpacks` folder are left where they are.\n", body)




class NightlyTrainTests(unittest.TestCase):
    """Since 2026-10-28 the train decides when a Nightly goes out (the release pipeline starts the nightly-build one)."""

    PRS = [{"number": 1, "labels": [], "paths": ["crates/x.rs"]}]

    def test_one_build_at_a_time_and_twelve_a_day(self):
        self.assertEqual(train.nightly_decision(True, "5 pull requests", self.PRS, None, 3)[:2], (True, "5 pull requests"))
        release, reason, _ = train.nightly_decision(True, "5", self.PRS, 4242, 3)
        self.assertFalse(release)
        self.assertIn("pipeline 4242", reason)
        release, reason, urgent = train.nightly_decision(True, "5", self.PRS, None, 12)
        self.assertFalse(release)
        self.assertFalse(urgent)
        self.assertIn("12 Nightlies today", reason)
        self.assertEqual(train.nightly_decision(False, "waiting", self.PRS, None, 0)[:2], (False, "waiting"))

    def test_release_now_and_force_pass_the_cap_but_not_a_running_build(self):
        urgent = [{"number": 2, "labels": ["release-now"], "paths": ["crates/x.rs"]}]
        self.assertEqual(train.nightly_decision(True, "release-now: #2", urgent, None, 12), (True, "release-now: #2", True))
        self.assertTrue(train.nightly_decision(True, "forced", self.PRS, None, 30, force=True)[0])
        self.assertFalse(train.nightly_decision(True, "forced", self.PRS, 7, 0, force=True)[0])

    def test_a_waiting_or_running_nightly_job_holds_the_train(self):
        job = {"name": "nightly-macos", "status": "pending", "pipeline": {"id": 42}}
        with mock.patch.object(train.gitlab_api, "active_jobs", return_value=[job]) as active:
            self.assertEqual(train.nightly_building(NOW), 42)
        active.assert_called_once_with("nightly-")
        with mock.patch.object(train.gitlab_api, "active_jobs", return_value=[]):
            self.assertIsNone(train.nightly_building(NOW))
        self.assertFalse(train.nightly_decision(True, "5", self.PRS, 42, 0)[0])

    def test_a_failed_listing_is_an_error_not_an_idle_train(self):
        with mock.patch.object(train.gitlab_api, "active_jobs", side_effect=train.gitlab_api.Error("HTTP 502")):
            with self.assertRaises(SystemExit):
                train.nightly_building(NOW)

    def test_the_cap_is_the_nightly_sets(self):
        from tools.ci import nightly_set
        self.assertEqual(train.NIGHTLY_CAP, nightly_set.MAX_BUILDS_PER_DAY)


if __name__ == "__main__":
    unittest.main()
