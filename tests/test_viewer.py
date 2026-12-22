from __future__ import annotations

import os
from pathlib import Path
from typing import Any

import numpy as np
import pytest
from PIL import Image

from claude3d import actions, viewer
from claude3d.cli import build_parser
from claude3d.project import init_project
from claude3d.render import VIEWS


def _color_count(img: Image.Image) -> int:
    colors = img.convert("RGB").getcolors(maxcolors=1_000_000)
    return len(colors or [])


def test_render_live_frame_shows_built_model(plate_project: Path) -> None:
    img, info = viewer.render_live_frame(plate_project, width=640, height=480, view=(1.0, -1.0, 0.8))
    assert isinstance(img, Image.Image)
    assert img.size == (640, 480)
    assert info["name"] == "Plate"
    assert info["version"] == 1
    assert info["parts"] == 1
    assert info["bbox_mm"] == pytest.approx([60.0, 40.0, 10.0], abs=0.1)
    assert info["model_changed"] is False
    assert _color_count(img) >= 8

    img2, _ = viewer.render_live_frame(plate_project, width=500, height=400, view="front", grid=True, wireframe=True)
    assert img2.size == (500, 400)
    assert _color_count(img2) >= 8

    img3, _ = viewer.render_live_frame(plate_project, width=500, height=400, zoom=1.8)
    assert img3.size == (500, 400)
    assert _color_count(img3) >= 8


def test_render_live_frame_before_first_build(tmp_path: Path) -> None:
    root = tmp_path / "empty"
    init_project(root, "Empty demo", template="minimal", template_explicit=True)
    img, info = viewer.render_live_frame(root, width=600, height=420)
    assert img.size == (600, 420)
    assert info["name"] == "Empty demo"
    assert info["version"] == 0
    assert _color_count(img) >= 3


def test_render_live_frame_flags_unbuilt_model_edit(plate_project: Path) -> None:
    model = plate_project / "model.py"
    text = model.read_text(encoding="utf-8")
    model.write_text(text + "\n# tweak\n", encoding="utf-8")
    st = model.stat()
    os.utime(model, ns=(st.st_atime_ns, st.st_mtime_ns + 5_000_000_000))
    _img, info = viewer.render_live_frame(plate_project, width=400, height=300)
    assert info["version"] == 1
    assert info["model_changed"] is True


def test_viewer_angles_roundtrip() -> None:
    for name in ("iso", "front", "right", "top"):
        az, el = viewer.direction_to_angles(VIEWS[name])
        got = np.asarray(viewer.angles_to_direction(az, el))
        want = np.asarray(VIEWS[name], dtype=float)
        want = want / np.linalg.norm(want)
        assert np.allclose(got, want, atol=1e-6)


def test_viewer_state_roundtrip_and_geometry(tmp_path: Path) -> None:
    root = tmp_path / "p"
    root.mkdir()
    state = {"pid": 0, "geometry": "960x700+120+60", "view": "front", "zoom": 1.25}
    viewer.write_viewer_state(root, state)
    assert viewer.state_path(root) == root / "out" / "viewer.json"
    assert viewer.read_viewer_state(root) == state

    assert viewer._clean_geometry("960x700+120+60") == "960x700+120+60"
    assert viewer._clean_geometry("960x700-50+40") == "960x700-50+40"
    assert viewer._clean_geometry("960x700") == "960x700"
    assert viewer._clean_geometry("50x50+0+0") is None
    assert viewer._clean_geometry("nonsense") is None
    assert viewer._clean_geometry("960x700+99999+10") == "960x700"


def test_ensure_viewer_disabled_headless_and_no_project(
    tmp_path: Path, plate_project: Path, monkeypatch
) -> None:
    monkeypatch.setenv("CLAUDE3D_NO_VIEWER", "1")
    assert viewer.ensure_viewer(plate_project) == {"status": "disabled"}

    monkeypatch.delenv("CLAUDE3D_NO_VIEWER", raising=False)
    monkeypatch.setattr(viewer, "has_display", lambda: False)
    assert viewer.ensure_viewer(plate_project) == {"status": "no-display"}
    assert not viewer.state_path(plate_project).exists()

    monkeypatch.setattr(viewer, "has_display", lambda: True)
    assert viewer.ensure_viewer(tmp_path / "missing") == {"status": "no-project"}


def test_ensure_viewer_spawns_once_and_reopens(plate_project: Path, monkeypatch) -> None:
    monkeypatch.delenv("CLAUDE3D_NO_VIEWER", raising=False)
    monkeypatch.setattr(viewer, "has_display", lambda: True)
    calls: list[Any] = []

    class FakeProc:
        def __init__(self, cmd, **kwargs):
            self.pid = 430000 + len(calls)
            self.cmd = cmd
            self.kwargs = kwargs
            self.returncode = None
            calls.append(self)

        def poll(self):
            return self.returncode

    monkeypatch.setattr(viewer.subprocess, "Popen", FakeProc)
    viewer._CHILDREN.clear()
    try:
        first = viewer.ensure_viewer(plate_project)
        assert first == {"status": "started", "pid": 430000}
        assert len(calls) == 1
        cmd = calls[0].cmd
        assert cmd[:5] == [viewer.sys.executable, "-m", "claude3d", "viewer", "-C"]
        assert cmd[5] == str(plate_project.resolve())
        assert calls[0].kwargs["cwd"] == str(plate_project.resolve())
        if os.name != "nt":
            assert calls[0].kwargs["start_new_session"] is True
        assert viewer.read_viewer_state(plate_project)["pid"] == 430000

        second = viewer.ensure_viewer(plate_project)
        assert second == {"status": "running", "pid": 430000}
        assert len(calls) == 1

        calls[0].returncode = 0  # window closed
        third = viewer.ensure_viewer(plate_project, view="front", wireframe=True, grid=True)
        assert third == {"status": "started", "pid": 430001}
        assert len(calls) == 2
        assert "--view" in calls[1].cmd and "front" in calls[1].cmd
        assert "--wireframe" in calls[1].cmd and "--grid" in calls[1].cmd
    finally:
        viewer._CHILDREN.clear()


def test_actions_wake_viewer(plate_project: Path, monkeypatch) -> None:
    seen: list[str] = []

    def fake_ensure(project: Any, **kwargs: Any) -> dict[str, str]:
        seen.append(str(Path(project).resolve()))
        return {"status": "disabled"}

    monkeypatch.setattr(viewer, "ensure_viewer", fake_ensure)
    actions.action_build(plate_project, "second")
    assert seen == [str(plate_project.resolve())]


def test_viewer_cli_parser() -> None:
    parser = build_parser()
    args = parser.parse_args(["viewer", "-C", "somewhere", "--view", "front", "--wireframe", "--grid"])
    assert args.command == "viewer"
    assert args.view == "front"
    assert args.wireframe is True
    assert args.grid is True

    defaults = parser.parse_args(["viewer"])
    assert defaults.view is None
    assert defaults.wireframe is None
    assert defaults.grid is None
