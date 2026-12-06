"""Entity-list whole-pass lifts go through their observable boundary."""
import pathlib
import re
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
FIELDS = (
    "mobs|dropped|orbs|boats|carts|armor_stands|item_frames|paintings|tnts|"
    "falling|rockets|tridents|crystals|creatures\\.projectiles|others|"
    "fangs\\.list|ominous_spawners|breath_clouds"
)
RAW_TAKE = re.compile(
    r"(?:std::)?mem::take\s*\(\s*&mut\s+"
    r"(?:self|game|lists)\.(?:" + FIELDS + r")\s*\)"
    r"|std::mem::take\(&mut self\$\(\.\$list\)\+\)"
    r"|std::mem::take\(\s*projectiles\s*\)"
)


