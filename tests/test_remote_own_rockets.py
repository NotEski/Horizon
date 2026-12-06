"""A rocket boosting a server client's own player, run through the live methods.

Vanilla reference: FireworkRocketEntity.tick after the player's tick in ClientLevel.tickEntities;
Entity.getHandHoldingItemAngle.
"""
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
GAME = ROOT / "crates/horizon-client/src/game"


def lift(path, start, end):
    source = path.read_text()
    a = source.index(start)
    return source[a : source.index(end, a)].replace("pub(super) ", "")


if __name__ == "__main__":
    unittest.main()
