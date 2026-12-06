"""parity-fuzz.yml handles the vanilla data by parity-hosted.yml's rules: the step that holds a secret is that file's,
line for line, and what it leaves out stays out (no other trigger, no cache read or written, no Cargo build beside the
data, no secret or data in the build job)."""
import os
import re
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# Use the same offline parser as the repository guard, not a runner package.
sys.path.insert(0, str(ROOT / "tools/ci/vendor/pyyaml-6.0.3.zip"))
import yaml

FUZZ = ROOT / ".github/workflows/parity-fuzz.yml"
HOSTED = ROOT / ".github/workflows/parity-hosted.yml"
SECRET = re.compile(r"secrets\.[A-Z_]+")
GIT_BASH = Path("C:/Program Files/Git/bin/bash.exe")
BASH = str(GIT_BASH) if os.name == "nt" and GIT_BASH.exists() else "bash"


def steps(workflow, job):
    return workflow["jobs"][job]["steps"]


def named(workflow, job, name):
    found = [step for step in steps(workflow, job) if step.get("name") == name]
    assert len(found) == 1, (job, name, len(found))
    return found[0]


class ParityFuzzWorkflowTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.text = FUZZ.read_text(encoding="utf-8")
        cls.fuzz = yaml.safe_load(cls.text)
        cls.hosted = yaml.safe_load(HOSTED.read_text(encoding="utf-8"))


    def test_the_plan_fails_without_the_data_and_every_other_job_needs_it(self):
        plan = steps(self.fuzz, "plan")
        names = [step.get("name") for step in plan]
        gate = names.index("No run without the data")
        self.assertEqual(gate, names.index("Access to the vanilla data") + 1)
        self.assertNotIn("if", plan[gate])
        for data, code in (("true", 0), ("false", 1), ("", 1)):
            result = subprocess.run([BASH, "-c", plan[gate]["run"]], env={**os.environ, "DATA": data},
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode, code, (data, result.stdout, result.stderr))
        for job in ("build", "fuzz", "summary"):
            needs = self.fuzz["jobs"][job]["needs"]
            self.assertIn("plan", [needs] if isinstance(needs, str) else needs)


    def test_the_summary_fails_for_a_download_that_failed_or_a_planned_slice_without_a_result(self):
        self.assertEqual(self.fuzz["jobs"]["plan"]["outputs"]["slices"], "${{ steps.slices.outputs.slices }}")
        summary = steps(self.fuzz, "summary")
        download = [step for step in summary if "download-artifact" in str(step.get("uses", ""))]
        self.assertEqual([(step.get("id"), step.get("continue-on-error")) for step in download], [("download", True)])
        merge = named(self.fuzz, "summary", "The slices' groups as one")
        self.assertEqual(merge["env"], {"FUZZ": "${{ needs.fuzz.result }}", "DOWNLOAD": "${{ steps.download.outcome }}",
                                        "PLANNED": "${{ needs.plan.outputs.slices }}"})
        # The count is the merge's, of results it could count, not of files named found.json.
        self.assertIn('merge "${expect[@]}" "${found[@]}"', merge["run"])
        self.assertNotIn('"${#found[@]}" -eq "$PLANNED"', merge["run"])
        verdict = merge["run"][merge["run"].index("bad=0"):]

        def ended(merged=0, **given):
            """The step from the merge on, with a merge that ends `merged` (3: not as many whole results as planned)."""
            with tempfile.TemporaryDirectory() as folder:
                (Path(folder) / "merged").mkdir()
                script = ('python3() { echo "$*" > "$RUNNER_TEMP/asked"; echo table; return "$MERGED"; }\n'
                          'found=(a/found.json b/found.json)\n' + verdict)
                env = {**os.environ, "FUZZ": "success", "DOWNLOAD": "success", "PLANNED": "16", "MERGED": str(merged),
                       "RUNNER_TEMP": Path(folder).as_posix(), "GITHUB_STEP_SUMMARY": (Path(folder) / "summary").as_posix(),
                       **given}
                code = subprocess.run([BASH, "-c", "set -euo pipefail\n" + script], env=env, capture_output=True,
                                      text=True).returncode
                return code, (Path(folder) / "asked").read_text(encoding="utf-8").strip(), \
                    (Path(folder) / "summary").read_text(encoding="utf-8").count("table")

        asked = "tools/parity_fuzz_probe.py merge --expect 16 a/found.json b/found.json"
        self.assertEqual(ended(), (0, asked, 1))
        self.assertEqual(ended(merged=3), (1, asked, 1))  # a planned slice without a whole result: shown, and failed
        self.assertEqual(ended(DOWNLOAD="failure"), (1, asked, 1))
        self.assertEqual(ended(FUZZ="failure"), (1, asked, 1))
        for planned in ("", "0", "x"):
            self.assertEqual(ended(PLANNED=planned), (1, "tools/parity_fuzz_probe.py merge a/found.json b/found.json", 1))


    def test_the_plan_takes_inputs_only_in_their_shapes_and_a_seed_once(self):
        run = named(self.fuzz, "plan", "The slices, by runner")["run"]
        base = {"FAMILY": "commands", "SEED": "08", "COUNT": "200", "RUNNERS": "2", "SEEDS": "", "SHRINK": "0"}

        def planned(**changed):
            with tempfile.TemporaryDirectory() as folder:
                output = Path(folder) / "output"
                output.touch()
                result = subprocess.run([BASH, "-c", run], capture_output=True, text=True, env={
                    **os.environ, **base, **changed, "GITHUB_OUTPUT": output.as_posix(),
                    "GITHUB_STEP_SUMMARY": (Path(folder) / "summary").as_posix()})
                return result.returncode, output.read_text(encoding="utf-8")

        code, output = planned()
        self.assertEqual(code, 0)
        self.assertIn('{"runner":2,"of":2,"first":1608,"seeds":""}', output)
        self.assertIn("\nslices=16\n", output)
        code, output = planned(SEEDS="7,010,9,1,2,3,4,5,6")
        self.assertEqual(code, 0)
        self.assertIn('"seeds":"7,10,9,1,2,3,4,5"},{"runner":2,"of":2,"first":0,"seeds":"6"}', output)
        self.assertIn("\nslices=9\n", output)
        # With seeds given, seed, count and runners do not count, whatever they hold.
        code, output = planned(SEEDS="3", SEED="x", COUNT="9999", RUNNERS="")
        self.assertEqual(code, 0)
        self.assertIn('"seeds":"3"}', output)
        self.assertEqual(planned(SEEDS="3", SHRINK="7"), (1, ""))
        self.assertEqual(planned(SEEDS="3", FAMILY="x"), (1, ""))
        for bad in ({"SEEDS": "1,01"}, {"SEEDS": "5,7,5"}, {"SEEDS": "1,2;x"}, {"FAMILY": "commands; id"},
                    {"COUNT": "401"}, {"COUNT": "0"}, {"RUNNERS": "9"}, {"SHRINK": "7"}, {"SEED": "-1"}):
            code, output = planned(**bad)
            self.assertEqual((code, output), (1, ""), bad)


if __name__ == "__main__":
    unittest.main()
