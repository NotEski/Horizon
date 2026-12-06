"""The launcher and wasm mod builders share an exact Rust release."""

import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


if __name__ == "__main__":
    unittest.main()
