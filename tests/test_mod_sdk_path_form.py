"""The fixture mods name the SDK the way a mod author's project does: by the path `cargo horizon-mod`
fetches the pinned SDK into, never by git (design §5). They are found, not listed: every folder of
`tools/ci/fn-replace-check/` with a `horizon-mod.toml` and a `Cargo.toml`. (The book's examples and
the in-tree tool fixtures build inside this workspace, against its crates.)"""
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SDK_PACKAGES = ("horizon-mod-api", "horizon-mod-points")


FIXTURES = ROOT / "tools/ci/fn-replace-check"


def mod_projects() -> list[Path]:
    return sorted(folder for folder in FIXTURES.iterdir()
                  if (folder / "horizon-mod.toml").is_file() and (folder / "Cargo.toml").is_file())


if __name__ == "__main__":
    unittest.main()
