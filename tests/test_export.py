from __future__ import annotations

import json
import re
import zipfile
from pathlib import Path
from xml.etree import ElementTree as ET

import numpy as np
import pytest

from claude3d import ProjectError
from claude3d.export import export_all, layout_on_bed, write_3mf
from claude3d.project import load_meshes

NS = {"m": "http://schemas.microsoft.com/3dmanufacturing/core/2015/02"}


def _3mf(path: Path) -> tuple[zipfile.ZipFile, set[str], ET.Element]:
    z = zipfile.ZipFile(path)
    names = set(z.namelist())
    root = ET.fromstring(z.read("3D/3dmodel.model"))
    return z, names, root


def test_export_all_flat_parts(laser_project: Path) -> None:
    res = export_all(laser_project, "all")
    assert res["version"] == 1
    assert res["warnings"] == []
    rel = set(res["files"])
    for f in rel:
        assert (laser_project / f).is_file(), f
    assert "out/print.json" in rel
    assert "out/3mf/Laser_desk_organizer.3mf" in rel
    assert "out/stl/Laser_desk_organizer_all.stl" in rel
    assert "out/step/Laser_desk_organizer.step" in rel
    for name in ("base", "divider_a", "divider_b"):
        assert f"out/stl/{name}.stl" in rel
        assert f"out/step/{name}.step" in rel
    assert "out/templates/Laser_desk_organizer_outlines.svg" in rel
    assert "out/templates/Laser_desk_organizer_outlines.dxf" in rel
    assert "out/templates/Laser_desk_organizer_templates.pdf" in rel
    assert res["estimate"]["mass_g"] > 0


def test_3mf_structure_and_layout(laser_project: Path) -> None:
    export_all(laser_project, "3mf")
    path = laser_project / "out" / "3mf" / "Laser_desk_organizer.3mf"
    z, names, root = _3mf(path)
    assert {"[Content_Types].xml", "_rels/.rels", "3D/3dmodel.model", "Metadata/claude3d.json"} <= names

    objs = root.findall(".//m:object", NS)
    bases = root.findall(".//m:base", NS)
    items = root.findall(".//m:item", NS)
    assert len(objs) == 3 and len(bases) == 3 and len(items) == 3
    assert [o.get("name") for o in objs] == ["base", "divider_a", "divider_b"]
    assert [o.get("id") for o in objs] == ["2", "3", "4"]
    assert [b.get("name") for b in bases] == ["base", "divider_a", "divider_b"]
    for b in bases:
        assert re.fullmatch(r"#[0-9A-F]{6}FF", b.get("displaycolor") or "")

    parts = load_meshes(laser_project, 1)
    rects: list[tuple[float, float, float, float]] = []
    for obj, item, part in zip(objs, items, parts):
        assert int(item.get("objectid")) == int(obj.get("id"))
        verts = obj.findall(".//m:vertex", NS)
        tris = obj.findall(".//m:triangle", NS)
        assert len(verts) == len(part["mesh"].vertices)
        assert len(tris) == len(part["mesh"].faces)
        n = len(verts)
        for t in tris:
            for key in ("v1", "v2", "v3"):
                assert 0 <= int(t.get(key)) < n
        tf = [float(x) for x in (item.get("transform") or "").split()]
        assert len(tf) == 12
        assert tf[:9] == [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]
        tx, ty, tz = tf[9:12]
        placed = np.asarray(part["mesh"].vertices, dtype=float) + [tx, ty, tz]
        assert placed[:, 0].min() >= -1e-3 and placed[:, 0].max() <= 220.0 + 1e-3
        assert placed[:, 1].min() >= -1e-3 and placed[:, 1].max() <= 220.0 + 1e-3
        assert abs(placed[:, 2].min()) < 1e-3  # sits on the bed
        rects.append((float(placed[:, 0].min()), float(placed[:, 1].min()), float(placed[:, 0].max()), float(placed[:, 1].max())))
    # Shelf-packed parts must not overlap.
    for i in range(len(rects)):
        for j in range(i + 1, len(rects)):
            a, b = rects[i], rects[j]
            ox = min(a[2], b[2]) - max(a[0], b[0])
            oy = min(a[3], b[3]) - max(a[1], b[1])
            assert ox < 1e-3 or oy < 1e-3

    meta = json.loads(z.read("Metadata/claude3d.json"))
    assert meta["version"] == 1
    assert meta["material"] == "Plywood"
    assert meta["print_settings"]["supports"] == "not needed"
    assert meta["print_estimate"]["mass_g"] > 0
    assert "not slicer project settings" in meta["note"]


def test_layout_on_bed_small_and_normal(laser_project: Path) -> None:
    parts = load_meshes(laser_project, 1)
    placements, warnings = layout_on_bed(parts, bed=[100.0, 100.0, 100.0])
    assert len(placements) == 3
    assert warnings
    assert not all(p["fits"] for p in placements)

    placements2, warnings2 = layout_on_bed(parts, bed=[220.0, 220.0, 250.0])
    assert len(placements2) == 3
    assert warnings2 == []
    assert all(p["fits"] for p in placements2)


def test_3mf_small_bed_warns(plate_project: Path) -> None:
    parts = load_meshes(plate_project, 1)
    out = plate_project / "out" / "small.3mf"
    res = write_3mf(parts, out, bed=[50.0, 50.0, 50.0])
    assert out.is_file()
    assert any("larger than the bed" in w for w in res["warnings"])
    assert res["placements"][0]["fits"] is False


def test_3mf_no_layout(plate_project: Path) -> None:
    parts = load_meshes(plate_project, 1)
    out = plate_project / "out" / "custom.3mf"
    res = write_3mf(parts, out, title="Custom", layout=False, metadata={"x": 1})
    assert out.is_file()
    assert res["warnings"] == []
    z, _names, root = _3mf(out)
    items = root.findall(".//m:item", NS)
    assert len(items) == 1
    assert json.loads(z.read("Metadata/claude3d.json")) == {"x": 1}


def test_step_files(laser_project: Path) -> None:
    export_all(laser_project, "step")
    step_dir = laser_project / "out" / "step"
    sizes = {}
    for name in ("base", "divider_a", "divider_b", "Laser_desk_organizer"):
        p = step_dir / f"{name}.step"
        assert p.is_file()
        text = p.read_text(encoding="utf-8", errors="ignore")
        assert "ISO-10303-21;" in text[:300]
        assert "END-ISO-10303-21;" in text
        assert p.stat().st_size > 1000
        sizes[name] = p.stat().st_size
    assert sizes["Laser_desk_organizer"] > sizes["base"]


def test_flat_templates_svg_dxf_pdf(laser_project: Path) -> None:
    res = export_all(laser_project, "svg,dxf,pdf")
    assert res["warnings"] == []
    tpl = laser_project / "out" / "templates"

    svg = (tpl / "Laser_desk_organizer_outlines.svg").read_text(encoding="utf-8")
    assert svg.startswith("<?xml")
    assert 'xmlns="http://www.w3.org/2000/svg"' in svg
    assert svg.count("<path ") == 3
    assert "1:1 outlines in mm" in svg
    for name in ("base", "divider_a", "divider_b"):
        assert name in svg
    # The slotted base has two holes, so its path has more than one ring.
    path_d = svg.split("<path ")[1].split('d="', 1)[1].split('"', 1)[0]
    assert path_d.count("M ") >= 3

    dxf = (tpl / "Laser_desk_organizer_outlines.dxf").read_text(encoding="utf-8")
    assert "SECTION" in dxf
    assert "LINE" in dxf
    assert dxf.rstrip().endswith("EOF")
    assert dxf.count("\nLINE\n") >= 50

    pdf = tpl / "Laser_desk_organizer_templates.pdf"
    raw = pdf.read_bytes()
    assert raw.startswith(b"%PDF")
    assert b"/Page" in raw
    assert len(raw) > 5000


def test_export_default_formats(plate_project: Path) -> None:
    res = export_all(plate_project)
    assert res["formats"] == ["stl", "3mf", "step"]
    rel = set(res["files"])
    assert "out/stl/body.stl" in rel
    assert "out/3mf/Plate.3mf" in rel
    assert "out/step/body.step" in rel
    assert "out/step/Plate.step" in rel
    assert not any(f.endswith((".svg", ".dxf", ".pdf")) for f in rel)


def test_export_non_flat_hook(hook_project: Path) -> None:
    res = export_all(hook_project, "all")
    rel = set(res["files"])
    assert any("not a flat plate" in w for w in res["warnings"])
    assert any("No flat XY parts" in w for w in res["warnings"])
    assert not any(f.endswith((".svg", ".dxf", ".pdf")) for f in rel)
    assert "out/3mf/Desk_hook.3mf" in rel
    assert "out/stl/body.stl" in rel
    assert "out/stl/Desk_hook_all.stl" in rel
    assert "out/step/Desk_hook.step" in rel


def test_export_errors(plate_project: Path) -> None:
    with pytest.raises(ProjectError):
        export_all(plate_project, "obj")
    with pytest.raises(ProjectError):
        export_all(plate_project, "")


def test_export_requires_build(tmp_path: Path) -> None:
    from claude3d.project import init_project

    root = tmp_path / "empty"
    init_project(root, "Empty", template="minimal", template_explicit=True)
    with pytest.raises(ProjectError):
        export_all(root)
