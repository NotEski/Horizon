"""The parity fuzzer's job (tools/ci/gitlab/parity-fuzz.sh): inputs from "Run pipeline" reach it as variables and
are refused before anything builds unless they have their shape."""
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BASH = shutil.which("bash")
GOOD = {"FUZZ_FAMILY": "commands", "FUZZ_SHRINK_ROUNDS": "2", "FUZZ_SEED": "7", "FUZZ_COUNT": "40",
        "FUZZ_SLICES": "4", "FUZZ_ORDINARY": "false", "FUZZ_SEEDS": ""}


@unittest.skipUnless(BASH and os.name == "posix", "the job's bash")
class ParityFuzzInputTests(unittest.TestCase):
    def run_job(self, **changed):
        with tempfile.TemporaryDirectory() as folder:
            # The build is where valid inputs go next: a python3 that says so instead of building.
            stub = Path(folder) / "python3"
            stub.write_text("#!/bin/sh\necho reached-the-build >&2\nexit 9\n")
            stub.chmod(0o755)
            env = {**os.environ, **GOOD, **changed, "PATH": f"{folder}{os.pathsep}{os.environ['PATH']}"}
            return subprocess.run([BASH, str(ROOT / "tools/ci/gitlab/parity-fuzz.sh")], cwd=folder, env=env,
                                  capture_output=True, text=True)

    def test_inputs_in_their_shapes_reach_the_build(self):
        for changed in ({}, {"FUZZ_SEEDS": "1,2,3"}, {"FUZZ_COUNT": "400", "FUZZ_SLICES": "8"}):
            with self.subTest(**changed):
                self.assertIn("reached-the-build", self.run_job(**changed).stderr)

    def test_anything_else_stops_before_the_build(self):
        for changed in ({"FUZZ_FAMILY": "commands; touch x"}, {"FUZZ_SHRINK_ROUNDS": "7"},
                        {"FUZZ_SEEDS": "1,$(id)"}, {"FUZZ_SEEDS": ",".join(["1"] * 65)}, {"FUZZ_SEED": "-1"},
                        {"FUZZ_COUNT": "401"}, {"FUZZ_COUNT": "0"}, {"FUZZ_SLICES": "9"}):
            with self.subTest(**changed):
                result = self.run_job(**changed)
                self.assertEqual(result.returncode, 1, result.stderr)
                self.assertNotIn("reached-the-build", result.stderr)
                self.assertTrue(result.stderr.startswith("error: "), result.stderr)


if __name__ == "__main__":
    unittest.main()
