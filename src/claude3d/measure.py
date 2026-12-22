"""Measure parts and estimate wall thickness from the current version's meshes."""

from __future__ import annotations

import os
from pathlib import Path
from typing import Any

import numpy as np

from .project import current_meta, current_version, load_meshes, load_state
from .util import fmt


def wall_thickness(
    mesh: Any,
    samples: int = 1500,
    seed: int = 7,
) -> dict[str, Any]:
    """Cast rays inward from surface samples and return thickness percentiles (mm)."""
    import trimesh

    n_faces = len(mesh.faces)
    if n_faces < 8:
        return {"ok": False, "reason": "mesh has too few triangles"}
    n = int(max(50, min(samples, n_faces * 4)))
    try:
        points, face_idx = trimesh.sample.sample_surface(mesh, n, seed=seed)
    except Exception as exc:  # pragma: no cover - depends on trimesh internals
        return {"ok": False, "reason": f"surface sampling failed: {exc}"}
    normals = np.asarray(mesh.face_normals)[face_idx]
    eps = 0.005
    origins = points - normals * eps
    try:
        locs, ray_idx, _tri = mesh.ray.intersects_location(origins, -normals, multiple_hits=False)
    except Exception as exc:  # pragma: no cover
        return {"ok": False, "reason": f"ray casting failed: {exc}"}
    if len(ray_idx) == 0:
        return {"ok": False, "reason": "no inward ray hits (mesh may be open)"}
    distances = np.linalg.norm(locs - origins[ray_idx], axis=1) + eps
    distances = distances[np.isfinite(distances)]
    distances = distances[distances > 0.02]
    if distances.size == 0:
        return {"ok": False, "reason": "no usable thickness hits"}
    p05 = float(np.percentile(distances, 5))
    median = float(np.median(distances))
    return {
        "ok": True,
        "samples": int(distances.size),
        "min_mm": round(float(distances.min()), 2),
        "p05_mm": round(p05, 2),
        "median_mm": round(median, 2),
        "mean_mm": round(float(distances.mean()), 2),
        "note": "Ray-sampled estimate; one-sided walls read as thickness. Small features may be missed.",
    }


def measure_project(
    project: os.PathLike | str,
    version: int | None = None,
    thickness: bool = False,
    samples: int = 1200,
    thin_mm: float = 0.8,
) -> dict[str, Any]:
    root = Path(project)
    state = load_state(root)
    v = current_version(state) if version is None else int(version)
    parts = load_meshes(root, v)
    meta = current_meta(root, state) if v == current_version(state) else None
    if meta is None:
        from .project import version_meta

        meta = version_meta(root, v)

    out_parts: list[dict[str, Any]] = []
    warnings: list[str] = []
    for part in parts:
        mesh = part["mesh"]
        info: dict[str, Any] = {
            "name": part["name"],
            "color": part["color"],
            "bbox_mm": part.get("bbox_mm"),
            "bbox_min": part.get("bbox_min"),
            "bbox_max": part.get("bbox_max"),
            "volume_mm3": part.get("volume_mm3"),
            "area_mm2": part.get("area_mm2"),
            "mass_g": part.get("mass_g"),
            "solids": part.get("solids"),
            "triangles": int(len(mesh.faces)),
            "watertight": bool(mesh.is_watertight),
            "is_valid": part.get("is_valid"),
        }
        if thickness:
            wt = wall_thickness(mesh, samples=samples)
            info["thickness"] = wt
            if wt.get("ok"):
                if wt["p05_mm"] < thin_mm:
                    warnings.append(
                        f"Part {part['name']!r}: 5th-percentile wall is {wt['p05_mm']} mm, below {thin_mm} mm. "
                        "Thin walls may fail to print or break."
                    )
                if wt["min_mm"] < 0.4:
                    warnings.append(
                        f"Part {part['name']!r}: minimum sampled wall is {wt['min_mm']} mm. Check for knife edges."
                    )
        if not info["watertight"]:
            warnings.append(f"Part {part['name']!r} mesh is not watertight. Slicers may repair it or refuse it.")
        out_parts.append(info)

    totals = dict(meta.get("totals") or {})
    result = {
        "version": v,
        "name": state.get("name"),
        "material": state.get("material"),
        "parts": out_parts,
        "totals": totals,
        "warnings": warnings,
    }
    return result


def format_measure_text(result: dict[str, Any]) -> str:
    lines = [
        f"{result.get('name')} - version v{result.get('version')} ({result.get('material')})",
        "",
        "Parts:",
    ]
    for p in result["parts"]:
        lines.append(
            f"  {p['name']}: {fmt(p['bbox_mm'][0], 1)} x {fmt(p['bbox_mm'][1], 1)} x {fmt(p['bbox_mm'][2], 1)} mm, "
            f"{fmt(p['volume_mm3'], 0)} mm^3, {fmt(p['mass_g'], 1)} g, "
            f"{'valid' if p['is_valid'] else 'INVALID'}, {'watertight' if p['watertight'] else 'NOT watertight'}, "
            f"{p['triangles']} tris"
        )
        t = p.get("thickness")
        if t:
            if t.get("ok"):
                lines.append(
                    f"    wall thickness: min {t['min_mm']} mm, p05 {t['p05_mm']} mm, median {t['median_mm']} mm"
                )
            else:
                lines.append(f"    wall thickness: not measured ({t.get('reason')})")
    totals = result.get("totals", {})
    lines.append("")
    lines.append(
        f"Total: {totals.get('part_count', len(result['parts']))} part(s), "
        f"{fmt(totals.get('volume_mm3', 0), 0)} mm^3, {fmt(totals.get('mass_g', 0), 1)} g solid mass"
    )
    if result.get("warnings"):
        lines.append("")
        lines.append("Warnings:")
        for w in result["warnings"]:
            lines.append(f"  - {w}")
    return "\n".join(lines)
