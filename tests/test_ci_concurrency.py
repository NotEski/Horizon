"""Horizon's CI queue policy: a new push replaces a merge request's running pipeline, never main's."""
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import gitlab_ci  # noqa: E402


class ConcurrencyTests(unittest.TestCase):
    def test_checks_replace_merge_requests_but_finish_the_running_main_check(self):
        workflow = gitlab_ci.config()["workflow"]
        self.assertEqual(workflow["auto_cancel"]["on_new_commit"], "interruptible")
        main = next(rule for rule in workflow["rules"] if gitlab_ci.matches(rule["if"], {
            "CI_PIPELINE_SOURCE": "push", "CI_COMMIT_BRANCH": "main", "CI_DEFAULT_BRANCH": "main"}))
        self.assertEqual(main["auto_cancel"]["on_new_commit"], "none")
        self.assertTrue(gitlab_ci.jobs()["verify-test"]["interruptible"])


if __name__ == "__main__":
    unittest.main()
