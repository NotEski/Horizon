"""A verify part (.gitlab/ci/checks.yml) skips only on part.sh's "nothing to do" answer: any other failure of its first
line fails the job, so a part never passes without running."""
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from tests.gitlab_ci import ROOT, jobs


def first_lines() -> dict[str, str]:
    """Each bash verify part's part.sh line, by job (the Windows parts' lines are PowerShell)."""
    return {name: line for name, job in jobs().items() for line in job.get("script", [])
            if isinstance(line, str) and line.startswith("bash tools/ci/gitlab/part.sh") and "$LASTEXITCODE" not in line}


class PartTests(unittest.TestCase):
    def run_part(self, line: str, env: dict, with_script: bool = True) -> subprocess.CompletedProcess:
        with tempfile.TemporaryDirectory(dir=ROOT / "target" if (ROOT / "target").is_dir() else ROOT) as root:
            if with_script:
                (Path(root) / "tools/ci/gitlab").mkdir(parents=True)
                shutil.copy(ROOT / "tools/ci/gitlab/part.sh", Path(root) / "tools/ci/gitlab/part.sh")
            return subprocess.run(["bash", "-ec", f"{line}\necho ran"], cwd=root, capture_output=True, text=True,
                                  env={"PATH": os.environ["PATH"], **env})

    def test_every_part_skips_only_when_scope_says_false(self):
        lines = first_lines()
        self.assertGreaterEqual(len(lines), 5)
        for name, line in lines.items():
            answer = line.split()[2]
            with self.subTest(name):
                skipped = self.run_part(line, {answer: "false"})
                self.assertEqual((skipped.returncode, skipped.stdout.count("ran")), (0, 0))
                ran = self.run_part(line, {})
                self.assertEqual((ran.returncode, ran.stdout.strip().splitlines()[-1]), (0, "ran"))
                broken = self.run_part(line, {answer: "false"}, with_script=False)
                self.assertNotEqual(broken.returncode, 0)
                self.assertNotIn("ran", broken.stdout)


if __name__ == "__main__":
    unittest.main()
