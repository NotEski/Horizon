"""The hosting panel setups for horizon-server (docs/hosting.md, "Hosting panels"), the Pterodactyl egg and the AMP
template, name only things the server has: its HORIZON_* variables, its start script, its ready line and the `port`
key of server.toml."""
import json
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SERVER = ROOT / "packaging/server"
EGG = SERVER / "pterodactyl-egg.json"
START = SERVER / "panel-start.sh"
AMP = SERVER / "amp"
INIT_RS = (ROOT / "crates/horizon-server/src/init.rs").read_text()
CONFIG_RS = (ROOT / "crates/horizon-server-launch/src/config.rs").read_text()
DEDICATED_RS = (next(ROOT.glob('crates/horizon-client/src/game/*/dedicated/mod.rs'))).read_text()
# The leave lines are logged by the shared leave path (native_hooks/player_leave.rs).
LAN_RS = (ROOT / "crates/horizon-client/src/game/network/lan/mod.rs").read_text() + (
    ROOT / "crates/horizon-client/src/game/native_hooks/player_leave.rs"
).read_text()

# Read at install only, so init.rs does not know them.
INSTALL_ONLY = {"HORIZON_VERSION"}
# The panel allocates the port: the start script passes SERVER_PORT, so no variable for it.
PANEL_OWNED = {"HORIZON_PORT"}


def init_variables():
    """The HORIZON_* names the answers read from the environment: every `var("HORIZON_X")` or `flag("HORIZON_X")` in
    `impl Answers`, whatever the functions there are called."""
    body = INIT_RS.split("impl Answers {", 1)[1].split("\n}\n", 1)[0]
    return set(re.findall(r'(?:var|flag)\("(HORIZON_[A-Z]+)"\)', body))


class EggTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.egg = json.loads(EGG.read_text())


    def test_scripts_parse(self):
        shell = shutil.which("sh")
        if not shell:
            self.skipTest("no sh")
        install = self.egg["scripts"]["installation"]["script"]
        with tempfile.TemporaryDirectory() as tmp:
            for name, text in (("install.sh", install), ("start.sh", START.read_text())):
                path = Path(tmp) / name
                path.write_text(text)
                interpreter = shutil.which("bash") if name == "install.sh" else shell
                result = subprocess.run([interpreter, "-n", str(path)], capture_output=True, text=True)
                self.assertEqual(result.returncode, 0, result.stderr)

    def test_the_install_script_rejects_a_version_that_is_not_a_release_tag(self):
        bash = shutil.which("bash")
        if not bash:
            self.skipTest("no bash")
        script = self.egg["scripts"]["installation"]["script"]
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp)
            (tmp / "install.sh").write_text(script)
            fake = tmp / "bin"
            fake.mkdir()
            # A curl that only records the address it was asked for, then fails: no network, no download.
            (fake / "curl").write_text('#!/bin/sh\nfor a; do last=$a; done\necho "$last" >> "$CURL_LOG"\nexit 22\n')
            (fake / "curl").chmod(0o755)
            (fake / "sha256sum").write_text("#!/bin/sh\nexit 0\n")  # macOS has none; never reached for a good tag
            (fake / "sha256sum").chmod(0o755)

            def run(version):
                log = tmp / "curl.log"
                log.unlink(missing_ok=True)
                env = {"PATH": f"{fake}:/usr/bin:/bin", "CURL_LOG": str(log), "HORIZON_INSTALL_DIR": str(tmp / "srv"), "HORIZON_VERSION": version}
                done = subprocess.run([bash, str(tmp / "install.sh")], capture_output=True, text=True, env=env)
                return done, log.read_text() if log.exists() else ""

            for bad in ("v1';touch pwned;'", "../latest", "-x", "v1/../nightly", "a" * 65, "v 1"):
                done, asked = run(bad)
                self.assertNotEqual(done.returncode, 0, bad)
                self.assertIn("must be a release tag" if len(bad) <= 64 else "longer than a release tag", done.stderr, bad)
                self.assertEqual(asked, "", bad)  # nothing was requested for it
            for good in ("nightly", "v2026.10.12", "nightly-2026-11-03-0c02067"):
                done, asked = run(good)
                self.assertIn(f"releases/tags/{good}", asked, good)  # it got as far as asking GitHub for it


def read_kvp(path):
    """AMP's `Key=Value` lines (the value may itself hold `=`)."""
    pairs = {}
    for line in path.read_text().splitlines():
        if line.strip():
            key, value = line.split("=", 1)
            pairs[key] = value
    return pairs


class AmpTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.kvp = read_kvp(AMP / "horizon.kvp")
        cls.config = json.loads((AMP / "horizonconfig.json").read_text())
        cls.updates = json.loads((AMP / "horizonupdates.json").read_text())
        cls.ports = json.loads((AMP / "horizonports.json").read_text())
        cls.egg = json.loads(EGG.read_text())


if __name__ == "__main__":
    unittest.main()
