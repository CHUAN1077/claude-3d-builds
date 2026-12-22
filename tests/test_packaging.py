from __future__ import annotations

import json
import os
import re
import shutil
from pathlib import Path

import pytest

import claude3d
from claude3d.project import build_project

ROOT = Path(__file__).resolve().parents[1]


def test_version_is_consistent() -> None:
    pyproject = (ROOT / "pyproject.toml").read_text(encoding="utf-8")
    plugin = json.loads((ROOT / ".claude-plugin" / "plugin.json").read_text(encoding="utf-8"))
    market = json.loads((ROOT / ".claude-plugin" / "marketplace.json").read_text(encoding="utf-8"))
    version = claude3d.__version__
    assert re.search(r'^version = "([^"]+)"', pyproject, re.M).group(1) == version
    assert plugin["version"] == version
    assert market["plugins"][0]["version"] == version


def test_skill_is_synced_and_complete() -> None:
    root = (ROOT / "SKILL.md").read_text(encoding="utf-8")
    copy = (ROOT / "skills" / "claude-3d-builds" / "SKILL.md").read_text(encoding="utf-8")
    assert root == copy, "SKILL.md and skills/claude-3d-builds/SKILL.md must stay identical"
    assert root.startswith("---\n")
    front = root.split("---\n", 2)[1]
    assert re.search(r"^name:\s*claude-3d-builds\s*$", front, re.M)
    assert re.search(r"^description:\s*\S", front, re.M)
    assert len(front) > 120
    for phrase in ("Design it", "Try it", "Build it", "claude3d build", "claude3d stress", "claude3d export", "model.py"):
        assert phrase in root


def test_plugin_manifests() -> None:
    plugin = json.loads((ROOT / ".claude-plugin" / "plugin.json").read_text(encoding="utf-8"))
    market = json.loads((ROOT / ".claude-plugin" / "marketplace.json").read_text(encoding="utf-8"))
    mcp = json.loads((ROOT / ".mcp.json").read_text(encoding="utf-8"))

    assert plugin["name"] == "claude-3d-builds"
    assert plugin["license"] == "MIT"
    assert plugin["skills"] == "./skills"
    assert (ROOT / plugin["skills"] / "claude-3d-builds" / "SKILL.md").is_file()

    assert market["name"] == "claude-3d-builds"
    assert len(market["plugins"]) == 1
    entry = market["plugins"][0]
    assert entry["name"] == "claude-3d-builds"
    source = (ROOT / entry["source"]).resolve()
    assert (source / ".claude-plugin" / "plugin.json").is_file()

    server = mcp["mcpServers"]["claude3d"]
    assert "CLAUDE_PLUGIN_ROOT" in " ".join(server["args"])
    launcher = ROOT / "bin" / "claude3d-mcp"
    assert launcher.is_file()
    assert os.access(launcher, os.X_OK), "bin/claude3d-mcp must be executable"
    text = launcher.read_text(encoding="utf-8")
    assert text.startswith("#!/bin/sh")
    assert "mcp" in text


def test_readme_and_docs() -> None:
    readme = (ROOT / "README.md").read_text(encoding="utf-8")
    license_text = (ROOT / "LICENSE").read_text(encoding="utf-8")
    assert "Not affiliated with" in readme
    assert "MIT License" in license_text
    assert "not affiliated" in license_text.lower()
    for ref in (
        "docs/REVERSE-ENGINEERING.md",
        "scripts/demo.sh",
        "examples/hook",
        "examples/stand",
        "examples/laser-organizer",
        "skills/claude-3d-builds/SKILL.md",
    ):
        assert ref in readme, f"README must mention {ref}"
        assert (ROOT / ref).exists(), f"{ref} is missing"

    notes = (ROOT / "docs" / "REVERSE-ENGINEERING.md").read_text(encoding="utf-8")
    for section in ("Public sources", "What the public record describes", "Fidelity matrix", "Unknowns"):
        assert section in notes
    assert "not affiliated" in notes.lower()
    assert "build123d" in notes

    demo = ROOT / "scripts" / "demo.sh"
    assert os.access(demo, os.X_OK), "scripts/demo.sh must be executable"
    assert "claude3d" in demo.read_text(encoding="utf-8")


@pytest.mark.parametrize(
    ("name", "part_count", "first_part"),
    [("hook", 1, "body"), ("stand", 1, "body"), ("laser-organizer", 3, "base")],
)
def test_examples_build(tmp_path: Path, name: str, part_count: int, first_part: str) -> None:
    dst = tmp_path / name
    shutil.copytree(ROOT / "examples" / name, dst)
    res = build_project(dst, "example build")
    assert res["version"] == 1
    assert len(res["parts"]) == part_count
    assert res["parts"][0]["name"] == first_part
    assert res["warnings"] == []
    for part in res["parts"]:
        assert part["solids"] == 1
        assert part["is_valid"] is True
        assert part["watertight"] is True
        assert part["volume_mm3"] > 0
