"""Export builds as STL, 3MF, STEP, and flat cutting / paper templates."""

from __future__ import annotations

import io
import math
import shutil
import zipfile
from pathlib import Path
from typing import Any
from xml.sax.saxutils import escape

import numpy as np

from .project import (
    OUT_DIR,
    current_version,
    load_meshes,
    load_shapes,
    load_state,
    print_estimate_for_state,
)
from .util import ProjectError, fmt, hex_to_rgb, safe_name

APP_NAME = "claude3d 1.0"


# --------------------------------------------------------------------------- helpers

def _num(v: float) -> str:
    s = f"{float(v):.4f}".rstrip("0").rstrip(".")
    return s if s not in ("", "-0") else "0"


def _attr(text: str) -> str:
    return escape(str(text), {'"': "&quot;"})


def _color_3mf(color: str) -> str:
    r, g, b = hex_to_rgb(color)
    return f"#{int(round(r * 255)):02X}{int(round(g * 255)):02X}{int(round(b * 255)):02X}FF"


# --------------------------------------------------------------------------- STL / STEP

def export_stl(project: Path, out_dir: Path, version: int, parts: list[dict[str, Any]]) -> list[str]:
    import trimesh

    stl_dir = out_dir / "stl"
    stl_dir.mkdir(parents=True, exist_ok=True)
    files: list[str] = []
    for p in parts:
        target = stl_dir / f"{safe_name(p['name'])}.stl"
        shutil.copyfile(p["mesh_path"], target)
        files.append(str(target))
    combined = trimesh.util.concatenate([p["mesh"] for p in parts])
    all_path = stl_dir / f"{safe_name(load_state(project).get('name', 'model'))}_all.stl"
    combined.export(str(all_path))
    files.append(str(all_path))
    return files


def export_step(project: Path, out_dir: Path, state: dict[str, Any]) -> list[str]:
    from build123d import Compound, export_step

    step_dir = out_dir / "step"
    step_dir.mkdir(parents=True, exist_ok=True)
    parts = load_shapes(project, state)
    files: list[str] = []
    for key, (shape, _color) in parts.items():
        target = step_dir / f"{safe_name(key)}.step"
        ok = export_step(shape, str(target))
        if ok is False or not target.is_file():
            raise ProjectError(f"STEP export failed for part {key!r}.")
        files.append(str(target))
    combined = Compound(children=[shape for shape, _c in parts.values()])
    all_path = step_dir / f"{safe_name(state.get('name', 'model'))}.step"
    ok = export_step(combined, str(all_path))
    if ok is False or not all_path.is_file():
        raise ProjectError("STEP export failed for the combined assembly.")
    files.append(str(all_path))
    return files


# --------------------------------------------------------------------------- 3MF

def layout_on_bed(
    parts: list[dict[str, Any]],
    bed: list[float] | None = None,
    gap: float = 6.0,
    margin: float = 5.0,
) -> tuple[list[dict[str, Any]], list[str]]:
    """Shelf-pack parts on a rectangular bed. Returns placements and warnings."""
    bed = [float(v) for v in (bed or [220.0, 220.0, 250.0])]
    bed_x, bed_y, bed_z = bed
    warnings: list[str] = []
    placements: list[dict[str, Any]] = []

    if len(parts) == 1:
        p = parts[0]
        mn, mx = np.asarray(p["mesh"].bounds[0], float), np.asarray(p["mesh"].bounds[1], float)
        w, d, h = mx - mn
        fits = (w <= bed_x - 2 * margin + 1e-6) and (d <= bed_y - 2 * margin + 1e-6) and (h <= bed_z + 1e-6)
        if w > bed_x - 2 * margin + 1e-6 or d > bed_y - 2 * margin + 1e-6:
            warnings.append(f"Part {p['name']!r} ({fmt(w, 1)} x {fmt(d, 1)} mm) is larger than the bed ({fmt(bed_x, 0)} x {fmt(bed_y, 0)} mm).")
        if h > bed_z + 1e-6:
            warnings.append(f"Part {p['name']!r} is {fmt(h, 1)} mm tall; the bed height is {fmt(bed_z, 0)} mm.")
        t = [bed_x / 2.0 - (mn[0] + mx[0]) / 2.0, bed_y / 2.0 - (mn[1] + mx[1]) / 2.0, -mn[2]]
        placements.append({"name": p["name"], "translation": [round(float(v), 4) for v in t], "x": round(float(mn[0] + t[0]), 2), "y": round(float(mn[1] + t[1]), 2), "fits": bool(fits)})
        return placements, warnings

    x_cursor = margin
    y_cursor = margin
    row_depth = 0.0
    for p in parts:
        mn, mx = np.asarray(p["mesh"].bounds[0], float), np.asarray(p["mesh"].bounds[1], float)
        w, d, h = mx - mn
        fits = True
        if w > bed_x - 2 * margin + 1e-6 or d > bed_y - 2 * margin + 1e-6:
            fits = False
            warnings.append(f"Part {p['name']!r} ({fmt(w, 1)} x {fmt(d, 1)} mm) is larger than the bed ({fmt(bed_x, 0)} x {fmt(bed_y, 0)} mm).")
        if h > bed_z + 1e-6:
            fits = False
            warnings.append(f"Part {p['name']!r} is {fmt(h, 1)} mm tall; the bed height is {fmt(bed_z, 0)} mm.")
        if x_cursor + w > bed_x - margin + 1e-6 and x_cursor > margin + 1e-6:
            x_cursor = margin
            y_cursor += row_depth + gap
            row_depth = 0.0
        if y_cursor + d > bed_y - margin + 1e-6:
            fits = False
            warnings.append(f"No bed space left for part {p['name']!r}; it is placed outside the plate. Export it alone.")
            x_cursor, y_cursor = margin, margin
        t = [x_cursor - mn[0], y_cursor - mn[1], -mn[2]]
        placements.append({
            "name": p["name"],
            "translation": [round(float(v), 4) for v in t],
            "x": round(float(x_cursor), 2),
            "y": round(float(y_cursor), 2),
            "fits": bool(fits),
        })
        x_cursor += w + gap
        row_depth = max(row_depth, d)
    return placements, warnings


def write_3mf(
    parts: list[dict[str, Any]],
    path: Path | str,
    bed: list[float] | None = None,
    title: str = "model",
    layout: bool = True,
    metadata: dict[str, Any] | None = None,
) -> dict[str, Any]:
    """Write a valid multi-object 3MF file with colors and a bed layout."""
    import json

    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    if not parts:
        raise ProjectError("No parts to write to 3MF.")
    warnings: list[str] = []
    if layout:
        placements, layout_warnings = layout_on_bed(parts, bed=bed)
        warnings.extend(layout_warnings)
    else:
        placements = []
        for p in parts:
            mn = np.asarray(p["mesh"].bounds[0], float)
            placements.append({"name": p["name"], "translation": [round(float(-v), 4) for v in mn], "x": 0.0, "y": 0.0, "fits": True})

    model = io.StringIO()
    model.write('<?xml version="1.0" encoding="UTF-8"?>\n')
    model.write('<model unit="millimeter" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">\n')
    model.write(f'  <metadata name="Title">{escape(title)}</metadata>\n')
    model.write(f'  <metadata name="Application">{APP_NAME}</metadata>\n')
    model.write('  <resources>\n')
    model.write('    <basematerials id="1">\n')
    for i, p in enumerate(parts):
        model.write(f'      <base name="{_attr(p["name"])}" displaycolor="{_color_3mf(p.get("color", "#8a94a6"))}"/>\n')
    model.write('    </basematerials>\n')
    for i, p in enumerate(parts):
        mesh = p["mesh"]
        verts = np.asarray(mesh.vertices, dtype=float)
        faces = np.asarray(mesh.faces, dtype=int)
        obj_id = 2 + i
        model.write(f'    <object id="{obj_id}" type="model" name="{_attr(p["name"])}" pid="1" pindex="{i}">\n')
        model.write('      <mesh>\n        <vertices>\n')
        for x, y, z in verts:
            model.write(f'          <vertex x="{_num(x)}" y="{_num(y)}" z="{_num(z)}"/>\n')
        model.write('        </vertices>\n        <triangles>\n')
        for a, b, c in faces:
            model.write(f'          <triangle v1="{int(a)}" v2="{int(b)}" v3="{int(c)}"/>\n')
        model.write('        </triangles>\n      </mesh>\n    </object>\n')
    model.write('  </resources>\n  <build>\n')
    for i, pl in enumerate(placements):
        tx, ty, tz = pl["translation"]
        model.write(f'    <item objectid="{2 + i}" transform="1 0 0 0 1 0 0 0 1 {_num(tx)} {_num(ty)} {_num(tz)}"/>\n')
    model.write('  </build>\n</model>\n')

    content_types = (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">\n'
        '  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>\n'
        '  <Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/>\n'
        '</Types>\n'
    )
    rels = (
        '<?xml version="1.0" encoding="UTF-8"?>\n'
        '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">\n'
        '  <Relationship Target="/3D/3dmodel.model" Id="rel0" '
        'Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>\n'
        '</Relationships>\n'
    )
    with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as zf:
        zf.writestr("[Content_Types].xml", content_types)
        zf.writestr("_rels/.rels", rels)
        zf.writestr("3D/3dmodel.model", model.getvalue())
        if metadata is not None:
            zf.writestr("Metadata/claude3d.json", json.dumps(metadata, indent=2))
    return {"path": str(path), "placements": placements, "warnings": warnings}


# --------------------------------------------------------------------------- flat templates

def _flat_outline(mesh: Any, name: str) -> Any:
    """Union of horizontal (top/bottom) triangles projected to XY, as shapely geometry."""
    from shapely.geometry import Polygon
    from shapely.ops import unary_union

    fn = np.asarray(mesh.face_normals, dtype=float)
    tris = np.asarray(mesh.triangles, dtype=float)
    mask = np.abs(fn[:, 2]) > 0.999
    if int(mask.sum()) == 0:
        raise ValueError("no horizontal faces")
    polys = []
    for tri in tris[mask]:
        poly = Polygon(tri[:, :2])
        if poly.is_valid and poly.area > 1e-7:
            polys.append(poly)
    if not polys:
        raise ValueError("no usable horizontal faces")
    merged = unary_union(polys)
    if merged.is_empty:
        raise ValueError("empty outline")
    return merged


def _polygons(geom: Any) -> list[Any]:
    if geom.is_empty:
        return []
    if geom.geom_type == "Polygon":
        return [geom]
    out: list[Any] = []
    for g in getattr(geom, "geoms", []):
        out.extend(_polygons(g))
    return out


def _flat_parts(parts: list[dict[str, Any]]) -> tuple[list[dict[str, Any]], list[str]]:
    items: list[dict[str, Any]] = []
    warnings: list[str] = []
    for p in parts:
        mesh = p["mesh"]
        mn, mx = np.asarray(mesh.bounds[0], float), np.asarray(mesh.bounds[1], float)
        w, d, h = mx - mn
        if h > 0.5 * min(w, d) or h <= 0:
            warnings.append(f"Part {p['name']!r} is not a flat plate along XY (Z={fmt(h, 1)} mm). Skipped for templates.")
            continue
        try:
            geom = _flat_outline(mesh, p["name"])
        except Exception as exc:
            warnings.append(f"Part {p['name']!r}: outline failed ({exc}). Skipped.")
            continue
        polys = _polygons(geom)
        if not polys:
            warnings.append(f"Part {p['name']!r}: no outline found. Skipped.")
            continue
        minx, miny, maxx, maxy = geom.bounds
        norm = []
        for poly in polys:
            ext = np.asarray(poly.exterior.coords, dtype=float) - [minx, miny]
            rings = [ext] + [np.asarray(r.coords, dtype=float) - [minx, miny] for r in poly.interiors]
            norm.append(rings)
        items.append({"name": p["name"], "polygons": norm, "width": maxx - minx, "height": maxy - miny})
    return items, warnings


def _shelf_pack(items: list[dict[str, Any]], avail_w: float, avail_h: float, gap: float) -> tuple[list[list[dict[str, Any]]], list[dict[str, Any]]]:
    """Pack rectangles (width, height) into pages. Returns (pages of placed items, skipped)."""
    order = sorted(items, key=lambda it: (-it["height"], -it["width"]))
    pages: list[list[dict[str, Any]]] = []
    skipped: list[dict[str, Any]] = []
    current: list[dict[str, Any]] = []
    x = 0.0
    y = 0.0
    row_h = 0.0
    for it in order:
        w, h = it["width"], it["height"]
        if w > avail_w + 1e-6 or h > avail_h + 1e-6:
            skipped.append(it)
            continue
        if x + w > avail_w + 1e-6 and current:
            x = 0.0
            y += row_h + gap
            row_h = 0.0
        if y + h > avail_h + 1e-6:
            pages.append(current)
            current = []
            x = 0.0
            y = 0.0
            row_h = 0.0
        current.append({**it, "px": x, "py": y})
        x += w + gap
        row_h = max(row_h, h)
    if current:
        pages.append(current)
    return pages, skipped


def _svg_path_for(rings: list[np.ndarray], dx: float, dy: float) -> str:
    segs = []
    for ring in rings:
        pts = ring + [dx, dy]
        if len(pts) < 3:
            continue
        segs.append("M " + " L ".join(f"{_num(x)} {_num(y)}" for x, y in pts) + " Z")
    return " ".join(segs)


def write_flat_templates(items: list[dict[str, Any]], out_dir: Path, base: str, formats: set[str]) -> list[str]:
    """Write SVG, DXF and/or an A4 PDF template for flat parts."""
    out_dir.mkdir(parents=True, exist_ok=True)
    files: list[str] = []
    gap = 8.0
    margin = 10.0
    packed, _skipped = _shelf_pack(items, 190.0, 270.0, gap)
    placed = [it for page in packed for it in page]

    if "svg" in formats and placed:
        canvas_w = max((it["px"] + it["width"] for it in placed), default=10) + 2 * margin
        canvas_h = max((it["py"] + it["height"] for it in placed), default=10) + 2 * margin + 8
        chunks = [
            '<?xml version="1.0" encoding="UTF-8"?>\n',
            f'<svg xmlns="http://www.w3.org/2000/svg" width="{_num(canvas_w)}mm" height="{_num(canvas_h)}mm" '
            f'viewBox="0 0 {_num(canvas_w)} {_num(canvas_h)}">\n',
            f'  <rect x="0" y="0" width="{_num(canvas_w)}" height="{_num(canvas_h)}" fill="#ffffff"/>\n',
            f'  <text x="{_num(margin)}" y="{_num(canvas_h - 8)}" font-family="sans-serif" font-size="4" fill="#555555">'
            f'{escape(base)} - 1:1 outlines in mm</text>\n',
        ]
        for it in placed:
            d = _svg_path_for(it["polygons"][0], margin + it["px"], margin + 6 + it["py"])
            for extra in it["polygons"][1:]:
                d += " " + _svg_path_for(extra, margin + it["px"], margin + 6 + it["py"])
            chunks.append(
                f'  <path d="{d}" fill="none" stroke="#111111" stroke-width="0.25" fill-rule="evenodd"/>\n'
            )
            chunks.append(
                f'  <text x="{_num(margin + it["px"])}" y="{_num(margin + 6 + it["py"] + it["height"] + 4.5)}" '
                f'font-family="sans-serif" font-size="3.5" fill="#555555">{escape(it["name"])}</text>\n'
            )
        chunks.append("</svg>\n")
        svg_path = out_dir / f"{safe_name(base)}_outlines.svg"
        svg_path.write_text("".join(chunks), encoding="utf-8")
        files.append(str(svg_path))

    if "dxf" in formats and placed:
        lines: list[str] = [
            "0", "SECTION", "2", "HEADER", "9", "$ACADVER", "1", "AC1009", "9", "$INSUNITS", "70", "4", "0", "ENDSEC",
            "0", "SECTION", "2", "ENTITIES",
        ]
        for it in placed:
            ox = margin + it["px"]
            oy = margin + it["py"]
            for group in it["polygons"]:
                for ring in group:
                    pts = ring + [ox, oy]
                    if len(pts) < 3:
                        continue
                    for i in range(len(pts) - 1):
                        x1, y1 = pts[i]
                        x2, y2 = pts[i + 1]
                        lines.extend([
                            "0", "LINE", "8", "OUTLINE",
                            "10", _num(x1), "20", _num(y1), "30", "0",
                            "11", _num(x2), "21", _num(y2), "31", "0",
                        ])
        lines.extend(["0", "ENDSEC", "0", "EOF"])
        dxf_path = out_dir / f"{safe_name(base)}_outlines.dxf"
        dxf_path.write_text("\n".join(lines) + "\n", encoding="utf-8")
        files.append(str(dxf_path))

    if "pdf" in formats and placed:
        try:
            import matplotlib
            matplotlib.use("Agg")
            import matplotlib.pyplot as plt
            from matplotlib.backends.backend_pdf import PdfPages
            from matplotlib.patches import Rectangle

            page_w, page_h, m = 210.0, 297.0, 12.0
            header = 14.0
            usable_w, usable_h = page_w - 2 * m, page_h - 2 * m - header
            pages, _skipped_pdf = _shelf_pack(items, usable_w, usable_h, gap)
            pdf_path = out_dir / f"{safe_name(base)}_templates.pdf"
            with PdfPages(pdf_path) as pdf:
                total = len(pages)
                for pno, page in enumerate(pages, start=1):
                    fig = plt.figure(figsize=(page_w / 25.4, page_h / 25.4))
                    ax = fig.add_axes([0, 0, 1, 1])
                    ax.set_xlim(0, page_w)
                    ax.set_ylim(0, page_h)
                    ax.set_aspect("equal")
                    ax.axis("off")
                    ax.text(m, page_h - 9, f"{base} - cutting template (1:1 mm)", fontsize=9, color="#222222")
                    ax.text(page_w - m, page_h - 9, f"page {pno} / {total}", fontsize=8, color="#666666", ha="right")
                    ax.plot([page_w - m - 50, page_w - m], [page_h - 4.5, page_h - 4.5], color="#222222", linewidth=0.6)
                    ax.text(page_w - m - 25, page_h - 2.2, "50 mm check", fontsize=5.5, color="#555555", ha="center")
                    # Page border.
                    ax.add_patch(Rectangle((m, m), usable_w, usable_h, fill=False, edgecolor="#cccccc", linewidth=0.3, linestyle="--"))
                    for it in page:
                        ox = m + it["px"]
                        oy = m + it["py"]
                        for group in it["polygons"]:
                            for ring in group:
                                pts = np.asarray(ring, dtype=float)
                                ax.plot(pts[:, 0] + ox, pts[:, 1] + oy, color="#111111", linewidth=0.45)
                        ax.text(ox, oy + it["height"] + 2.0, it["name"], fontsize=6, color="#444444")
                    pdf.savefig(fig)
                    plt.close(fig)
            files.append(str(pdf_path))
        except Exception as exc:  # pragma: no cover - depends on matplotlib
            raise ProjectError(f"PDF template generation failed: {exc}") from exc
    return files


# --------------------------------------------------------------------------- top level

def export_all(
    project: Path | str,
    formats: str = "stl,3mf,step",
    out: str | None = None,
) -> dict[str, Any]:
    """Export the current version. formats: comma list of stl,3mf,step,svg,dxf,pdf or 'all'."""
    root = Path(project)
    state = load_state(root)
    v = current_version(state)
    if v < 1:
        raise ProjectError("No build exists yet. Run `claude3d build` first.")
    wanted = [f.strip().lower() for f in str(formats or "").split(",") if f.strip()]
    if "all" in wanted:
        wanted = ["stl", "3mf", "step", "svg", "dxf", "pdf"]
    known = {"stl", "3mf", "step", "svg", "dxf", "pdf"}
    unknown = [f for f in wanted if f not in known]
    if unknown:
        raise ProjectError(f"Unknown export format(s): {', '.join(unknown)}. Choose from: {', '.join(sorted(known))} or all.")
    if not wanted:
        raise ProjectError("Pick at least one export format.")

    out_dir = Path(out).expanduser() if out else root / OUT_DIR
    if not out_dir.is_absolute():
        out_dir = root / out_dir
    out_dir.mkdir(parents=True, exist_ok=True)

    parts = load_meshes(root, v)
    files: list[str] = []
    warnings: list[str] = []
    notes: list[str] = []
    names = [p["name"] for p in parts]
    if not names:
        raise ProjectError("This version has no parts to export.")

    meta = None
    from .project import version_meta

    meta = version_meta(root, v)

    if "stl" in wanted:
        files.extend(export_stl(root, out_dir, v, parts))
        notes.append("STL stores shape only: no units and no colors. Use 3MF or STEP when units and colors matter.")

    if "3mf" in wanted:
        printer = state.get("printer") or {}
        bed = printer.get("bed_mm")
        mat = state.get("material", "PLA")
        printing = state.get("print") or {}
        estimate = print_estimate_for_state(state, meta.get("totals") or {})
        result = write_3mf(
            parts,
            out_dir / "3mf" / f"{safe_name(state.get('name', 'model'))}.3mf",
            bed=bed,
            title=state.get("name", "model"),
            metadata={
                "generator": APP_NAME,
                "version": v,
                "material": mat,
                "printer": printer,
                "print_settings": printing,
                "print_estimate": estimate,
                "note": "Geometry and colors follow the 3MF core spec. Print settings are hints, not slicer project settings.",
            },
        )
        files.append(result["path"])
        warnings.extend(result["warnings"])
        notes.append("3MF colors follow the 3MF core spec. Print settings are saved in Metadata/claude3d.json and the print.json file, not as slicer-specific settings.")

    if "step" in wanted:
        files.extend(export_step(root, out_dir, state))
        notes.append("STEP contains exact B-rep geometry but no feature history. Deleted features can leave traces; share STL or 3MF for confidential designs.")

    flat_formats = {"svg", "dxf", "pdf"} & set(wanted)
    if flat_formats:
        items, flat_warnings = _flat_parts(parts)
        warnings.extend(flat_warnings)
        if items:
            tfiles = write_flat_templates(items, out_dir / "templates", state.get("name", "model"), flat_formats)
            files.extend(tfiles)
            notes.append("Templates are drawn at 1:1 in mm. Print them at 100% and check the 50 mm bar before cutting.")
        else:
            warnings.append("No flat XY parts were found, so no cutting or paper templates were written.")

    estimate = print_estimate_for_state(state, meta.get("totals") or {})
    print_meta = {
        "name": state.get("name"),
        "version": v,
        "process": state.get("process"),
        "material": state.get("material"),
        "printer": state.get("printer"),
        "print": state.get("print"),
        "estimate": estimate,
        "parts": [{"name": p["name"], "bbox_mm": p.get("bbox_mm"), "mass_g": p.get("mass_g"), "color": p.get("color")} for p in parts],
        "notes": notes,
    }
    import json

    print_json = out_dir / "print.json"
    print_json.write_text(json.dumps(print_meta, indent=2) + "\n", encoding="utf-8")
    files.append(str(print_json))

    rel_files = []
    for f in files:
        p = Path(f)
        try:
            rel_files.append(str(p.relative_to(root)))
        except ValueError:
            rel_files.append(str(p))
    return {
        "version": v,
        "out_dir": str(out_dir),
        "formats": wanted,
        "files": rel_files,
        "warnings": warnings,
        "notes": notes,
        "estimate": estimate,
    }
