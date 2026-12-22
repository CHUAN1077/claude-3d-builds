from __future__ import annotations

from pathlib import Path

import pytest
from PIL import Image

from claude3d import ProjectError, actions
from claude3d.render import parse_section, parse_views


def _assert_has_content(path: Path, min_colors: int = 8) -> None:
    img = Image.open(path).convert("RGB")
    colors = img.getcolors(maxcolors=1_000_000)
    assert colors is not None and len(colors) >= min_colors
    assert img.size[0] > 300 and img.size[1] > 300


def test_measure_plate(plate_project: Path) -> None:
    res = actions.action_measure(plate_project, thickness=True, samples=800)
    assert res["version"] == 1
    assert res["material"] == "PLA"
    part = res["parts"][0]
    assert part["name"] == "body"
    assert part["bbox_mm"] == pytest.approx([60.0, 40.0, 10.0], abs=0.05)
    assert part["is_valid"] is True
    assert part["watertight"] is True
    assert part["mass_g"] == pytest.approx(22948.0 / 1000.0 * 1.24, rel=0.02)
    th = part["thickness"]
    assert th["ok"] is True
    assert 3.0 <= th["min_mm"] <= th["median_mm"] + 1e-6
    assert 6.0 <= th["median_mm"] <= 11.0
    assert res["warnings"] == []


def test_measure_hook_has_no_warnings(hook_project: Path) -> None:
    res = actions.action_measure(hook_project, thickness=False)
    assert res["warnings"] == []
    assert res["parts"][0]["triangles"] > 10
    assert res["parts"][0]["watertight"] is True


def test_render_default_sheet(plate_project: Path) -> None:
    res = actions.action_render(plate_project)
    assert res["views"] == ["iso", "front", "right", "top"]
    assert res["files"] == ["out/views_v1.png"]
    path = plate_project / "out" / "views_v1.png"
    assert path.is_file()
    assert path.stat().st_size > 8000
    _assert_has_content(path)
    img = Image.open(path)
    assert img.size[0] > 1400 and img.size[1] > 1000


def test_render_single_view_and_options(plate_project: Path) -> None:
    res = actions.action_render(plate_project, views="iso", grid=True, wireframe=True)
    assert res["files"] == ["out/views_v1_iso.png"]
    path = Path(res["path"])
    assert path.is_file()
    _assert_has_content(path)

    res2 = actions.action_render(plate_project, views="iso,front", section="z=5", explode=0.5)
    assert Path(res2["path"]).is_file()
    assert res2["section"] == {"axis": "z", "offset": 5.0, "keep": "min"}

    out = plate_project / "out" / "custom.png"
    res3 = actions.action_render(plate_project, views="top", out="out/custom.png", width=500, height=420)
    assert out.is_file()
    assert res3["files"] == ["out/custom.png"]
    assert Image.open(out).size == (500, 420)


def test_render_compare(plate_project: Path) -> None:
    actions.action_set(plate_project, {"width": 80.0}, message="wider")
    res = actions.action_render(plate_project, compare=1, views="iso,front")
    assert res["compare"] == 1
    assert res["version"] == 2
    assert res["files"] == ["out/compare_v1_v2.png"]
    assert Path(res["path"]).is_file()
    assert Path(res["path"]).stat().st_size > 8000

    with pytest.raises(ProjectError):
        actions.action_render(plate_project, compare=2)
    with pytest.raises(ProjectError):
        actions.action_render(plate_project, compare=99)


def test_render_requires_build(tmp_path: Path) -> None:
    from claude3d.project import init_project

    root = tmp_path / "empty"
    init_project(root, "Empty", template="minimal", template_explicit=True)
    with pytest.raises(ProjectError):
        actions.action_render(root)
    with pytest.raises(ProjectError):
        actions.action_measure(root)


def test_parse_views_and_section() -> None:
    assert parse_views(None) == ["iso", "front", "right", "top"]
    assert parse_views("iso, top") == ["iso", "top"]
    with pytest.raises(ProjectError):
        parse_views("iso, sideways")

    assert parse_section(None) is None
    assert parse_section("z=12") == {"axis": "z", "offset": 12.0, "keep": "min"}
    assert parse_section("x=-3,max") == {"axis": "x", "offset": -3.0, "keep": "max"}
    with pytest.raises(ProjectError):
        parse_section("w=3")
    with pytest.raises(ProjectError):
        parse_section("z=abc")


def test_render_two_parts(two_part_project: Path) -> None:
    res = actions.action_render(two_part_project, views="iso,front")
    assert Path(res["path"]).is_file()
    _assert_has_content(Path(res["path"]))
