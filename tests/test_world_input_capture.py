"""Exercise the client's capture methods without opening or focusing an OS window.

Capture fixtures substitute winit; the raw-motion fixture uses the real mouse
accumulator and rotation math. Method bodies come from the client, so assertions
observe capture and camera outcomes. Native OS routing is checked separately by
`tools/splitscreen_e2e.py --only native_pointer` on macOS. Vanilla 26.3 reference:
LevelLoadingScreen.tick/onClose, Gui.setScreen, MouseHandler.grabMouse/releaseMouse.
"""
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]


def method(source, name):
    # A method moved out of game.rs is `pub(super)` in its own file; the fixtures paste it as a
    # private one.
    plain, moved = f"    fn {name}(", f"    pub(super) fn {name}("
    start = source.index(plain if plain in source else moved)
    opening = source.index("{", start)
    depth = 1
    end = opening + 1
    while depth:
        depth += (source[end] == "{") - (source[end] == "}")
        end += 1
    return source[start:end].replace("pub(super) fn", "fn", 1)


def function(source, name):
    start = source.index(f"pub fn {name}(")
    opening = source.index("{", start)
    depth = 1
    end = opening + 1
    while depth:
        depth += (source[end] == "{") - (source[end] == "}")
        end += 1
    return source[start:end]


class WorldInputCaptureTests(unittest.TestCase):


    def run_fixture(self, fixture, name):
        with tempfile.TemporaryDirectory(prefix="horizon-input-") as folder:
            folder = Path(folder)
            rust = folder / f"{name}.rs"
            binary = folder / (name + (".exe" if os.name == "nt" else ""))
            rust.write_text(fixture, encoding="utf-8")
            built = subprocess.run(["rustc", "--edition=2024", str(rust), "-o", str(binary)],
                                   capture_output=True, text=True, timeout=60)
            self.assertEqual(built.returncode, 0, built.stderr)
            ran = subprocess.run([str(binary)], capture_output=True, text=True, timeout=10)
            self.assertEqual(ran.returncode, 0, ran.stderr)

if __name__ == "__main__":
    unittest.main()
