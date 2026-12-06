"""Exercise the hand renderer's actual dispatch (`render_hand`) with a fake mod."""
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]


