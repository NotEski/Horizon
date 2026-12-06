"""Run actual drag tracking, dispatch and cursor update with a fake mod."""
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

from native_hook_sources import native_hook_sources

from test_world_input_capture import method

ROOT = Path(__file__).resolve().parents[1]


