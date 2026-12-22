"""Shared pytest fixtures and paths."""

from __future__ import annotations

import os
import shutil
import sys
from pathlib import Path

import pytest

# Never open desktop viewer windows during tests.
os.environ["CLAUDE3D_NO_VIEWER"] = "1"

ROOT = Path(__file__).resolve().parents[1]
SRC = ROOT / "src"
if str(SRC) not in sys.path:
    sys.path.insert(0, str(SRC))

from claude3d.project import build_project, init_project  # noqa: E402


@pytest.fixture
def hook_project(tmp_path: Path) -> Path:
    root = tmp_path / "hook"
    init_project(
        root, "Desk hook", template="hook", template_explicit=True,
        process="fdm", material="PLA", printer="bambu-a1-mini",
    )
    build_project(root, "first")
    return root


@pytest.fixture
def plate_project(tmp_path: Path) -> Path:
    root = tmp_path / "plate"
    init_project(root, "Plate", template="minimal", template_explicit=True, material="PLA")
    build_project(root, "first")
    return root


@pytest.fixture
def laser_project(tmp_path: Path) -> Path:
    root = tmp_path / "laser"
    shutil.copytree(ROOT / "examples" / "laser-organizer", root)
    build_project(root, "first")
    return root


TWO_BOX_MODEL = '''from build123d import *

PARAMS = {"gap": 20.0}
COLORS = {"base": "#4f8ef7", "lid": "#f97316"}


def build(p):
    base = Box(40, 40, 10)
    lid = Pos(0, 0, 10 + p["gap"]) * Box(40, 40, 10)
    return {"base": base, "lid": lid}
'''


@pytest.fixture
def two_part_project(tmp_path: Path) -> Path:
    root = tmp_path / "two"
    init_project(root, "Two boxes", template="minimal", material="PLA")
    (root / "model.py").write_text(TWO_BOX_MODEL, encoding="utf-8")
    build_project(root, "first")
    return root
