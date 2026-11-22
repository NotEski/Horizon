"""A failed cargo command in a harness shows the end of its log, so the parity run's artifact holds the cause."""
import contextlib
import importlib
import io
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

harness = importlib.import_module('tools.oracle_harness')


class RunLoggedTest(unittest.TestCase):
    def run_failing(self, script, name='compile-rust', program='cargo'):
        """run_logged over a fake program named `program` that runs `script`."""
        with tempfile.TemporaryDirectory() as temporary:
            build = Path(temporary)
            fake = build / program
            fake.write_text(script, encoding='utf-8')
            real = subprocess.run
            stderr = io.StringIO()
            with contextlib.redirect_stderr(stderr), self.assertRaises(subprocess.CalledProcessError), \
                    mock.patch.object(harness.subprocess, 'run',
                                      lambda command, **kwargs: real([sys.executable, str(fake)], **kwargs)):
                harness.run_logged([str(fake), 'test'], build, name)
            return stderr.getvalue(), (build / (name + '.log')).read_text(encoding='utf-8')

    def test_a_failed_cargo_commands_log_tail_is_printed(self):
        printed, log = self.run_failing("import sys\nfor i in range(60): print('line', i)\nsys.exit(101)")
        self.assertIn('line 59', log)
        self.assertIn('--- last 40 lines of compile-rust.log ---', printed)
        self.assertIn('line 59', printed)
        self.assertNotIn('line 19\n', printed)

    def test_cargo_json_messages_print_as_cargo_would_show_errors(self):
        error = {'reason': 'compiler-message', 'message': {'level': 'error', 'rendered': 'error[E0425]: cannot find value'}}
        warning = {'reason': 'compiler-message', 'message': {'level': 'warning', 'rendered': 'warning: unused'}}
        artifact = {'reason': 'compiler-artifact', 'filenames': ['/x']}
        lines = [json.dumps(warning), json.dumps(artifact), json.dumps(error)]
        script = ("import sys\n" + "".join(f"print({line!r})\n" for line in lines)
                  + "print('error: could not compile `horizon-client`', file=sys.stderr)\nsys.exit(101)")
        printed, _ = self.run_failing(script)
        self.assertIn('error[E0425]: cannot find value', printed)
        self.assertIn('error: could not compile `horizon-client`', printed)
        self.assertNotIn('warning: unused', printed)
        self.assertNotIn('compiler-artifact', printed)

    def test_a_failed_java_log_is_never_printed(self):
        # An oracle's output can hold vanilla game data: it stays in the runner's log file.
        printed, log = self.run_failing("import sys\nprint('vanilla data')\nsys.exit(1)", name='oracle', program='java')
        self.assertIn('vanilla data', log)
        self.assertEqual(printed, '')

    def test_a_command_that_passes_prints_nothing(self):
        with tempfile.TemporaryDirectory() as temporary:
            stderr = io.StringIO()
            with contextlib.redirect_stderr(stderr):
                harness.run_logged([sys.executable, '-c', "print('ok')"], Path(temporary), 'quiet')
        self.assertEqual(stderr.getvalue(), '')


if __name__ == '__main__':
    unittest.main()
