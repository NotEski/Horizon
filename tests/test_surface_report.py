"""The surface report step: which base it compares, when it passes, when it fails."""
import contextlib
import importlib.util
import io
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location("surface_report", ROOT / "tools/ci/surface_report.py")
surface_report = importlib.util.module_from_spec(spec)
spec.loader.exec_module(surface_report)

# The bash that runs the stub tool. A bare "bash" from System32 or WindowsApps is WSL's, which has none of the
# host's paths (as tests/test_pr_ready.py tells them apart); Git Bash on PATH runs it as on Linux.
BASH = shutil.which("bash")
POSIX_BASH = BASH is not None and not (
    os.name == "nt" and os.path.basename(os.path.dirname(os.path.normcase(BASH))) in ("system32", "windowsapps"))

MERGE = "tree t\nparent aaaa\nparent bbbb\nauthor x\n\nMerge bbbb into aaaa\n"
SINGLE = "tree t\nparent aaaa\nauthor x\n\nA commit\n"


class BaseCommitTests(unittest.TestCase):
    def test_the_named_base_wins(self):
        self.assertEqual(surface_report.base_commit("merge_request_event", "dddd", None), ("dddd", ""))

    def test_a_merge_request_compares_against_its_merged_results_first_parent(self):
        sha, _ = surface_report.base_commit("merge_request_event", "", lambda *a: MERGE)
        self.assertEqual(sha, "aaaa")
        sha, why = surface_report.base_commit("merge_request_event", "", lambda *a: SINGLE)
        self.assertIsNone(sha)
        self.assertIn("not a merge request's merged result", why)

    def test_a_push_has_no_base(self):
        sha, why = surface_report.base_commit("push", "", None)
        self.assertIsNone(sha)
        self.assertEqual(why, "no base for a push run")


class GateTests(unittest.TestCase):
    def test_the_tracked_switch_is_read_and_must_be_a_boolean(self):
        self.assertIs(surface_report.gate(ROOT / "tools/ci/surface.toml"), True)
        with tempfile.TemporaryDirectory() as directory:
            config = Path(directory, "surface.toml")
            config.write_text("[surface]\ngate = true\n")
            self.assertIs(surface_report.gate(config), True)
            config.write_text("[surface]\ngate = \"yes\"\n")
            with self.assertRaises(SystemExit):
                surface_report.gate(config)


@unittest.skipUnless(POSIX_BASH, "needs a POSIX bash for the stub tool")
class ReportTests(unittest.TestCase):
    """report() against a stub horizon-stage whose behaviour each test sets."""

    def run_report(self, base_export=0, diff_exit=0, gate_on=False, head_export=0, diff_err="", layouts=None):
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            stub = work / "horizon-stage"
            # LF endings and a forward-slash path: bash reads a CR as part of each line, and a backslash as an escape.
            stub.write_text(f"""#!/bin/bash
echo "$@" >> {shlex.quote(work.as_posix() + "/calls")}
if [ "$1" = surface ]; then
  case "$2" in *base) [ {base_export} = 0 ] || {{ echo 'unclassified: x' >&2; echo 'horizon-stage surface: unknown key `access`' >&2; exit 1; }};; esac
  case "$2" in *head) [ {head_export} = 0 ] || {{ echo 'horizon-stage surface: a.rs: parse error' >&2; exit 1; }};; esac
  echo '{{}}' > "$3"; [ -n "$5" ] && echo '{{}}' > "$5"; exit 0
fi
echo "Surface: report"; [ -z "{diff_err}" ] && [ {diff_exit} != 0 ] && echo "breaking change without a change note: fn:a" >&2
[ -n "{diff_err}" ] && echo "horizon-stage: $2: {diff_err}" >&2
exit {diff_exit}
""", newline="\n")
            stub.chmod(0o755)
            tool = stub
            if os.name == "nt":
                # Windows starts programs and batch files, not a script with a shebang: a batch file hands the stub
                # to the bash on PATH, as the real horizon-stage would be started.
                tool = work / "horizon-stage.bat"
                tool.write_text(f'@"{BASH}" "{stub}" %*\n')
            (work / "base").mkdir()
            code, text = surface_report.report(str(tool), work / "base", work / "head", work, gate_on, layouts)
            return code, text, (work / "calls").read_text()

    def test_a_base_the_head_tool_cannot_read_passes_with_one_line_and_fails_the_gate(self):
        code, text, calls = self.run_report(base_export=1)
        self.assertEqual(code, 0)
        self.assertEqual(text, "No surface report: the head's horizon-stage cannot read the base tree "
                               "(horizon-stage surface: unknown key `access`).\n")
        self.assertNotIn("surface-diff", calls)
        code, text, _ = self.run_report(base_export=1, gate_on=True)
        self.assertEqual(code, 1)
        self.assertEqual(text, "No surface comparison: the head's horizon-stage cannot read the base tree "
                               "(horizon-stage surface: unknown key `access`). The gate fails without one.\n")

    def test_a_base_surface_of_another_schema_passes_with_one_line_and_fails_the_gate(self):
        code, text, _ = self.run_report(diff_exit=2, diff_err="surface schema 1, this tool reads 2")
        self.assertEqual(code, 0)
        self.assertTrue(text.startswith("No surface report: the head's horizon-stage cannot read the base surface "), text)
        self.assertIn("surface schema 1, this tool reads 2", text)
        code, text, _ = self.run_report(diff_exit=2, diff_err="surface schema 1, this tool reads 2", gate_on=True)
        self.assertEqual(code, 1)
        self.assertTrue(text.startswith("No surface comparison: "), text)

    def test_this_tree_failing_to_export_fails_the_step(self):
        for base_export in (0, 1):
            code, text, calls = self.run_report(head_export=1, base_export=base_export)
            self.assertEqual(code, 1)
            self.assertEqual(text, "The surface export of this tree failed: horizon-stage surface: a.rs: parse error.\n")
            self.assertNotIn("surface-diff", calls)

    def test_the_diff_decides_and_the_gate_is_passed_on(self):
        code, text, calls = self.run_report()
        self.assertEqual((code, text), (0, "Surface: report\n"))
        self.assertNotIn("--gate", calls)
        self.assertIn(f"--notes ", calls)
        # Both exports write their calls, and the diff compares them.
        self.assertIn("--calls ", calls.splitlines()[0])
        # `.+?`, not `\S+`: a temporary folder's path can hold spaces (a Windows profile such as `C:\Users\Ann Lee`).
        self.assertRegex(calls, r"surface-diff .+?base\.json .+?head\.json --calls .+?base-calls\.json .+?head-calls\.json ")
        code, text, calls = self.run_report(diff_exit=1, gate_on=True)
        self.assertEqual(code, 1)
        self.assertIn("fn:a", text)
        self.assertIn("--gate", calls)
        # An unreadable note (exit 2) fails too.
        code, _, _ = self.run_report(diff_exit=2)
        self.assertEqual(code, 1)

    def test_compiled_layouts_are_passed_after_the_calls(self):
        _, _, calls = self.run_report()
        self.assertNotIn("--layouts", calls)
        _, text, calls = self.run_report(layouts=lambda: (True, "The base's compiled layouts: stored.\n"))
        self.assertTrue(text.startswith("The base's compiled layouts: stored.\nSurface: report\n"), text)
        self.assertRegex(calls, r"--calls .+?base-calls\.json .+?head-calls\.json "
                                r"--layouts .+?base-layouts\.json .+?head-layouts\.json --notes ")

    def test_a_base_without_the_example_is_compared_by_source_with_a_warning(self):
        warning = "Warning: the base has no wire_layouts example, so only the source is compared.\n"
        code, text, calls = self.run_report(gate_on=True, layouts=lambda: (False, warning))
        self.assertEqual(code, 0)
        self.assertTrue(text.startswith(warning), text)
        self.assertNotIn("--layouts", calls)

    def test_compiled_layouts_that_cannot_be_built_fail_the_gate(self):
        def broken():
            raise subprocess.CalledProcessError(101, "cargo build")
        code, text, calls = self.run_report(gate_on=True, layouts=broken)
        self.assertEqual(code, 1)
        self.assertEqual(text, "No surface comparison: the compiled layouts could not be built (Command 'cargo build' "
                               "returned non-zero exit status 101.). The gate fails without one.\n")
        self.assertNotIn("surface-diff", calls)
        code, text, calls = self.run_report(layouts=broken)
        self.assertEqual(code, 0)
        self.assertTrue(text.startswith("No compiled layouts (Command 'cargo build' returned non-zero exit status "
                                        "101.).\nSurface: report\n"), text)
        self.assertNotIn("--layouts", calls)


def layouts_text(calls=2, schema=1, count=None):
    entries = ",".join(f'{{"key": "K{i}", "layout": "{i:016x}", "export": false}}' for i in range(calls))
    count = calls if count is None else count
    return f'{{"schema": {schema}, "core": "c0", "count": {count}, "calls": [{entries}]}}\n'


LAYOUTS = layouts_text()


class LayoutsTests(unittest.TestCase):
    """Both builds' compiled layouts: the base's stored or built in place with its own example, the head's built."""

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.dir = Path(directory.name)
        self.work = self.dir / "work"
        self.work.mkdir()
        self.store = self.dir / "store"
        self.store.mkdir()
        self.git_calls = []

    def git(self, status="", example=True):
        def run(*args):
            self.git_calls.append(args)
            if args[0] == "status":
                return status
            if args[0] == "rev-parse":
                return "head\n"
            if args[0] == "ls-tree":
                return surface_report.LAYOUTS_EXAMPLE + "\n" if example else ""
            return ""
        return run

    def checkouts(self):
        return [args for args in self.git_calls if args[0] == "checkout"]

    def test_a_stored_base_is_read_and_nothing_is_checked_out(self):
        (self.store / "base.json").write_text(LAYOUTS.replace("c0", "c1"))
        done = surface_report.compiled_layouts("base", self.work, self.store, build=lambda: LAYOUTS,
                                               run_git=self.git())
        self.assertEqual(done, (True, "The base's compiled layouts: stored.\n"))
        self.assertEqual(self.checkouts(), [])
        self.assertIn("c1", (self.work / "base-layouts.json").read_text())
        self.assertEqual((self.work / "head-layouts.json").read_text(), LAYOUTS)

    def test_an_unreadable_stored_base_is_a_miss(self):
        (self.store / "base.json").write_text(LAYOUTS)
        self.assertEqual(surface_report.stored_layouts(self.store, "base"), LAYOUTS)
        # Fewer calls than its producer wrote down (a cut copy), none at all, another schema, no file, no store.
        (self.store / "cut.json").write_text(layouts_text(calls=2, count=3))
        self.assertIsNone(surface_report.stored_layouts(self.store, "cut"))
        (self.store / "empty.json").write_text(layouts_text(calls=0))
        self.assertIsNone(surface_report.stored_layouts(self.store, "empty"))
        (self.store / "old.json").write_text(layouts_text(schema=2))
        self.assertIsNone(surface_report.stored_layouts(self.store, "old"))
        self.assertIsNone(surface_report.stored_layouts(self.store, "other"))
        self.assertIsNone(surface_report.stored_layouts(None, "base"))

    @unittest.skipIf(os.name == "nt", "symlinks need privileges on Windows")
    def test_a_symlinked_store_or_entry_is_a_miss(self):
        (self.store / "real.json").write_text(LAYOUTS)
        (self.store / "base.json").symlink_to(self.store / "real.json")
        self.assertIsNone(surface_report.stored_layouts(self.store, "base"))
        linked = self.dir / "linked"
        linked.symlink_to(self.store)
        self.assertIsNone(surface_report.stored_layouts(linked, "real"))

    def test_a_genuine_stored_base_passes_whatever_the_heads_generator_reads(self):
        # The reviewer's case: the head's generator emits one more call for an existing method, so its reading of
        # the base tree lists 2316 calls; the base's own dump lists 2315. It is used as stored, and the compiled
        # diff, not this check, says what the extra call is (additive).
        base, head = layouts_text(calls=2315), layouts_text(calls=2316)
        (self.store / "base.json").write_text(base)
        done = surface_report.compiled_layouts("base", self.work, self.store, build=lambda: head, run_git=self.git())
        self.assertEqual(done, (True, "The base's compiled layouts: stored.\n"))
        self.assertEqual(self.checkouts(), [])
        self.assertEqual((self.work / "base-layouts.json").read_text(), base)
        self.assertEqual((self.work / "head-layouts.json").read_text(), head)

    def test_a_missing_base_is_built_with_its_own_example_and_the_head_checked_out_again(self):
        (self.store / "base.json").write_text(layouts_text(calls=2, count=1))
        done = surface_report.compiled_layouts("base", self.work, self.store, build=lambda: LAYOUTS,
                                               run_git=self.git())
        self.assertEqual(done, (True, "The base's compiled layouts: built.\n"))
        self.assertEqual(self.checkouts(), [("checkout", "-q", "--detach", "base"),
                                            ("checkout", "-q", "-f", "--detach", "head")])

    def test_a_base_without_the_example_is_compared_by_source(self):
        done = surface_report.compiled_layouts("base", self.work, None, build=lambda: LAYOUTS,
                                               run_git=self.git(example=False))
        self.assertFalse(done[0])
        self.assertTrue(done[1].startswith("Warning: the base has no wire_layouts example"), done[1])
        self.assertEqual(self.checkouts(), [])
        self.assertFalse((self.work / "base-layouts.json").exists())

    def test_a_base_whose_own_example_prints_nothing_readable_fails(self):
        builds = iter([LAYOUTS, layouts_text(calls=0)])
        with self.assertRaisesRegex(ValueError, "the base's wire_layouts printed no readable layouts"):
            surface_report.compiled_layouts("base", self.work, None, build=lambda: next(builds), run_git=self.git())

    def test_the_head_is_checked_out_again_when_the_base_fails_to_build(self):
        builds = iter([LAYOUTS])

        def build():
            try:
                return next(builds)
            except StopIteration:
                raise subprocess.CalledProcessError(101, "cargo build") from None
        with self.assertRaises(subprocess.CalledProcessError):
            surface_report.compiled_layouts("base", self.work, None, build=build, run_git=self.git())
        self.assertEqual(self.git_calls[-1], ("checkout", "-q", "-f", "--detach", "head"))

    def test_a_tree_with_changes_is_not_checked_out(self):
        with self.assertRaisesRegex(ValueError, "has changes"):
            surface_report.built_base_layouts("base", build=lambda: LAYOUTS, run_git=self.git(status=" M a.rs\n"))
        self.assertEqual(self.checkouts(), [])

    def test_unreadable_head_layouts_are_refused(self):
        with self.assertRaisesRegex(ValueError, "no readable layouts"):
            surface_report.compiled_layouts("base", self.work, None, build=lambda: "error\n", run_git=self.git())

    def test_only_a_push_to_main_stores_and_the_newest_are_kept(self):
        store = self.dir / "kept"
        for event in ({}, {"CI_PIPELINE_SOURCE": "merge_request_event"},
                      {"CI_PIPELINE_SOURCE": "push", "CI_COMMIT_BRANCH": "feature"}):
            with mock.patch.dict(os.environ, event, clear=True), self.assertRaises(SystemExit):
                surface_report.store_layouts(store, build=lambda: LAYOUTS, run_git=lambda *args: "a\n")
        self.assertFalse(store.exists())
        main = {"CI_PIPELINE_SOURCE": "push", "CI_COMMIT_BRANCH": "main"}
        with mock.patch.dict(os.environ, main), mock.patch.object(surface_report, "LAYOUTS_KEPT", 2):
            for sha in ("a", "b", "c"):
                surface_report.store_layouts(store, build=lambda: LAYOUTS, run_git=lambda *args: f"{sha}\n")
                os.utime(store / f"{sha}.json", (ord(sha), ord(sha)))
            surface_report.store_layouts(store, build=lambda: LAYOUTS, run_git=lambda *args: "d\n")
        self.assertEqual(sorted(path.name for path in store.iterdir()), ["c.json", "d.json"])


WORKFLOW_TEXT = "#!/usr/bin/env bash\ntrue\npython3 tools/ci/surface_report.py\n"


class GateChangedTests(unittest.TestCase):
    def changed(self, paths, head_workflow=WORKFLOW_TEXT):
        def git(*args):
            if args[0] == "diff":
                return "".join(f"{path}\n" for path in paths)
            return WORKFLOW_TEXT if args[1].startswith("base:") else head_workflow
        return surface_report.gate_changed("base", run_git=git)

    def test_a_change_to_the_gates_code_is_flagged(self):
        self.assertEqual(self.changed(["crates/horizon-world/src/a.rs", "tools/ci/gitlab/verify-mod-api.sh"]), "")
        for path in ["tools/ci/surface_report.py", "crates/horizon-mod-surface/src/boundary.rs",
                     "crates/horizon-mod-api/examples/wire_layouts.rs", "tools/ci/surface.toml"]:
            with self.subTest(path=path):
                line = self.changed(["README.md", path])
                self.assertTrue(line.startswith(f"Warning: this merge request changes the gate's own code ({path}), "),
                                line)

    def test_a_change_to_the_gates_step_is_flagged_and_another_steps_is_not(self):
        other = WORKFLOW_TEXT.replace("true", "false")
        self.assertEqual(self.changed(["tools/ci/gitlab/verify-mod-api.sh"], other), "")
        step = WORKFLOW_TEXT.replace("surface_report.py\n", "surface_report.py || true\n")
        self.assertIn("tools/ci/gitlab/verify-mod-api.sh (the surface report's steps)",
                      self.changed(["tools/ci/gitlab/verify-mod-api.sh"], step))


class MainTests(unittest.TestCase):
    """main(): the base it fetches and what it prints."""

    def run_main(self, event="merge_request_event", **patches):
        with tempfile.TemporaryDirectory() as directory:
            env = {"HORIZON_STAGE_TOOL": "/no/tool", "CI_PIPELINE_SOURCE": event, "SURFACE_BASE": "",
                   "RUNNER_TEMP": directory}
            with mock.patch.dict(os.environ, env), contextlib.redirect_stdout(io.StringIO()) as out, \
                    contextlib.ExitStack() as stack:
                for name, value in patches.items():
                    stack.enter_context(mock.patch.object(surface_report, name, value))
                code = surface_report.main()
            return code, out.getvalue()

    def test_an_unfetchable_base_fails_the_gate_and_passes_without_it(self):
        def git(*args):
            raise subprocess.CalledProcessError(128, ["git", *args])

        code, out = self.run_main(git=git, gate=lambda _: False)
        self.assertEqual(code, 0)
        self.assertTrue(out.startswith("No surface report: the base could not be fetched: "), out)
        code, out = self.run_main(git=git, gate=lambda _: True)
        self.assertEqual(code, 1)
        self.assertTrue(out.startswith("No surface comparison: the base could not be fetched: "), out)
        self.assertIn(". The gate fails without one.\n", out)

    def test_no_base_commit_fails_the_gate(self):
        code, out = self.run_main(base_commit=lambda *a: (None, "the checkout is not a merge commit"),
                                  gate=lambda _: True)
        self.assertEqual(code, 1)
        self.assertTrue(out.startswith("No surface comparison: the checkout is not a merge commit. "
                                       "The gate fails without one.\n"), out)

    def test_a_report_is_printed_and_its_code_returned(self):
        fetched, asked = [], []

        def report(tool, base, head, work, gate_on, layouts):
            asked.append(layouts())
            return 1, "Surface: breaking\n"

        def compiled(sha, work, store):
            return True, f"The base's compiled layouts: stored ({sha}).\n"
        code, out = self.run_main(
            base_commit=lambda *a: ("abcd", ""),
            unpack=lambda sha, into: fetched.append(sha),
            compiled_layouts=compiled,
            gate_changed=lambda sha: "",
            report=report)
        self.assertEqual((code, fetched), (1, ["abcd"]))
        self.assertEqual(asked, [(True, "The base's compiled layouts: stored (abcd).\n")])
        self.assertRegex(out, r"^Surface: breaking\nBase abcd; fetch \d+\.\ds, compiled layouts \d+\.\ds, "
                              r"total \d+\.\ds\n$")

    def test_a_warning_leads_the_report(self):
        code, out = self.run_main(
            base_commit=lambda *a: ("abcd", ""),
            unpack=lambda sha, into: None,
            gate_changed=lambda sha: "Warning: this merge request changes the gate's own code (x).\n",
            report=lambda *a: (0, "Surface: identical\n"))
        self.assertEqual(code, 0)
        self.assertTrue(out.startswith("Warning: this merge request changes the gate's own code (x).\n"
                                       "Surface: identical\n"), out)

if __name__ == "__main__":
    unittest.main()
