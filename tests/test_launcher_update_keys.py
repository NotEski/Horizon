"""Official launcher updates trust a subset of the release keys, never a key release-keys.txt doesn't list.

PURPOSE: crates/horizon-release-sign/launcher-update-keys.txt names the release keys an official launcher update
may be signed with (a launcher installs its own update unasked). A key listed there but not in release-keys.txt is
dropped by the launcher, so a rotation that updated only one file would leave launchers unable to update themselves
until a release failed; and an empty list refuses every launcher update.
REFS: crates/horizon-release-sign/src/lib.rs (launcher_update_keys_for, parse_keys), docs/release-flow.md
("Launcher updates' keys"). No network.
"""

import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
KEYS = ROOT / "crates/horizon-release-sign"


def listed(name):
    text = (KEYS / name).read_text(encoding="utf-8")
    return [line.strip() for line in text.splitlines() if line.strip() and not line.strip().startswith("#")]


class LauncherUpdateKeys(unittest.TestCase):
    def test_the_list_has_keys(self):
        self.assertTrue(listed("launcher-update-keys.txt"), "launcher-update-keys.txt lists no key")

    def test_every_launcher_update_key_is_a_release_key(self):
        release = set(listed("release-keys.txt"))
        for key in listed("launcher-update-keys.txt"):
            self.assertIn(key, release, f"{key} is in launcher-update-keys.txt but not in release-keys.txt")


if __name__ == "__main__":
    unittest.main()
