"""Try-it checks: tipping / sliding, part clearance, and slide-in fit.

These are fast rigid-body estimates. They do not replace a full physics
simulation, but they answer the questions most desk objects fail on:
"Does it tip when I push it?", "Do the parts collide?", and "Does the lid
slide on without jamming?"
"""

from __future__ import annotations

import math
from pathlib import Path
from typing import Any

import numpy as np

from . import render
from .materials import resolve_material
from .project import OUT_DIR, current_version, load_meshes, load_state, record_test
from .util import (
    ProjectError,
    fmt,
    parse_load_kg,
    parse_vector,
    unit,
)

G = 9.80665


# --------------------------------------------------------------------------- helpers

def _find_part(parts: list[dict[str, Any]], name: str) -> dict[str, Any]:
    for p in parts:
        if p["name"] == name:
            return p
    names = ", ".join(p["name"] for p in parts) or "(none)"
    raise ProjectError(f"No part named {name!r}. Parts: {names}.")


def _mass_properties(parts: list[dict[str, Any]], material: dict[str, Any]) -> tuple[float, np.ndarray, list[dict[str, Any]]]:
    """Return (total mass g, combined centre of mass mm, per-part list)."""
    density = float(material.get("density", 1.0))
    total_g = 0.0
    weighted = np.zeros(3)
    per: list[dict[str, Any]] = []
    for p in parts:
        mesh = p["mesh"]
        volume = float(p.get("volume_mm3") or 0.0)
        if volume <= 0:
            volume = abs(float(mesh.volume))
        mn, mx = np.asarray(mesh.bounds[0], float), np.asarray(mesh.bounds[1], float)
        try:
            centre = np.asarray(mesh.center_mass, float) if mesh.is_watertight else (mn + mx) / 2.0
            if not np.all(np.isfinite(centre)):
                centre = (mn + mx) / 2.0
        except Exception:
            centre = (mn + mx) / 2.0
        mass_g = volume / 1000.0 * density
        total_g += mass_g
        weighted += mass_g * centre
        per.append({
            "name": p["name"],
            "volume_mm3": round(volume, 1),
            "mass_g": round(mass_g, 2),
            "center_of_mass_mm": [round(float(v), 2) for v in centre],
        })
    com = weighted / max(total_g, 1e-9)
    return total_g, com, per


def _overlap_volume(mesh_a: Any, mesh_b: Any) -> float | None:
    """Boolean intersection volume in mm^3, or None if the boolean fails."""
    import trimesh

    try:
        inter = trimesh.boolean.intersection([mesh_a, mesh_b], engine="manifold")
        if inter is None or len(inter.faces) == 0:
            return 0.0
        return abs(float(inter.volume))
    except Exception:
        return None


def _bbox_overlap(a: np.ndarray, b: np.ndarray, pad: float = 0.0) -> bool:
    return bool(np.all(a[0] - pad <= b[1]) and np.all(b[0] - pad <= a[1]))


# --------------------------------------------------------------------------- tip check

def tip_check(
    parts: list[dict[str, Any]],
    material: dict[str, Any],
    direction: str | list[float] = "+x",
    height_mm: float | None = None,
    loads: list[Any] | None = None,
    friction: float = 0.4,
    contact_tol_mm: float = 0.5,
) -> dict[str, Any]:
    """Static tipping and sliding check for a horizontal push."""
    from shapely.geometry import MultiPoint, Point, Polygon

    if not 0.0 <= float(friction) < 1.0:
        raise ProjectError("Friction must be between 0 and 1 (for example 0.4 for plastic on wood).")

    total_g, com, per_part = _mass_properties(parts, material)
    if total_g <= 0:
        raise ProjectError("Total mass is zero; cannot run a tipping check.")
    mass_kg = total_g / 1000.0
    weight_n = mass_kg * G

    all_v = np.vstack([np.asarray(p["mesh"].vertices, dtype=float) for p in parts])
    mn, mx = all_v.min(axis=0), all_v.max(axis=0)
    ground_z = float(mn[2])
    obj_h = float(mx[2] - ground_z)
    centre_xy = (mn[:2] + mx[:2]) / 2.0
    diag = float(np.linalg.norm(mx - mn)) or 1.0

    d = np.asarray(parse_vector(direction), dtype=float)
    d[2] = 0.0
    if float(np.linalg.norm(d)) < 1e-9:
        raise ProjectError("Push direction must be horizontal, e.g. +x, -y or 'x,y'.")
    d = unit(d, "push direction")

    tol = max(float(contact_tol_mm), 0.004 * obj_h)
    contact = all_v[all_v[:, 2] <= ground_z + tol][:, :2]
    h_force = float(height_mm) if height_mm is not None else round(obj_h, 2)
    if h_force <= 0:
        raise ProjectError("Push height must be above the ground plane (> 0 mm).")

    base: dict[str, Any] = {
        "kind": "tip",
        "mass_g": round(total_g, 1),
        "center_of_mass_mm": [round(float(v), 2) for v in com],
        "parts": per_part,
        "ground_z_mm": round(ground_z, 2),
        "object_height_mm": round(obj_h, 2),
        "height_mm": round(h_force, 2),
        "push_direction": [round(float(v), 3) for v in d],
        "friction": float(friction),
        "assumptions": [
            "Static rigid-body estimate with a horizontal push at the given height.",
            "Friction is a single assumed coefficient; real surfaces vary.",
            "The push acts through the centre of mass in the horizontal plane.",
        ],
    }

    if len(contact) < 3:
        base.update({
            "com_inside_support": False,
            "support": {"contact_points": int(len(contact)), "convex_hull_area_mm2": 0.0},
            "verdict": "unstable",
            "tip_force_N": 0.0,
            "tip_load_kg": 0.0,
            "slide_force_N": round(friction * weight_n, 3),
            "slide_load_kg": round(friction * mass_kg, 3),
            "first_failure": "tips",
            "tipping_angle_deg": 0.0,
            "verdicts": [],
            "note": "Too few bottom contact points to form a support base. The object will fall over.",
        })
        return base

    hull = MultiPoint([tuple(p) for p in contact]).convex_hull
    if hull.geom_type != "Polygon" or float(hull.area) < 1e-6:
        base.update({
            "com_inside_support": False,
            "support": {"contact_points": int(len(contact)), "convex_hull_area_mm2": round(float(hull.area), 2)},
            "verdict": "unstable",
            "tip_force_N": 0.0,
            "tip_load_kg": 0.0,
            "slide_force_N": round(friction * weight_n, 3),
            "slide_load_kg": round(friction * mass_kg, 3),
            "first_failure": "tips",
            "tipping_angle_deg": 0.0,
            "verdicts": [],
            "note": "The bottom contact points are in a line. The object will fall over.",
        })
        return base

    hull_poly = Polygon(hull.exterior.coords)
    inside = bool(hull_poly.buffer(1e-6).covers(Point(float(com[0]), float(com[1]))))
    hull_pts = np.asarray(hull.exterior.coords)[:, :2]
    d2 = d[:2]
    r = float(com[:2] @ d2 - (hull_pts @ d2).min())  # restoring arm (mm)
    r = max(0.0, r)
    com_height = max(0.0, float(com[2] - ground_z))
    tip_force = weight_n * r / h_force
    slide_force = friction * weight_n
    first_mode = "tips" if tip_force <= slide_force else "slides"
    first_force = min(tip_force, slide_force)
    tipping_angle = math.degrees(math.atan2(r, com_height)) if com_height > 1e-9 else 90.0
    if not inside:
        # The centre of mass is already outside the support base, so the object
        # falls over without any push.
        tip_force = 0.0
        first_mode = "tips"
        first_force = 0.0
        tipping_angle = 0.0

    verdicts: list[dict[str, Any]] = []
    for item in loads or []:
        if isinstance(item, dict):
            label = str(item.get("label", item.get("load", "")))
            load_kg = float(item.get("kg", parse_load_kg(item.get("load", 0))))
        else:
            label = str(item)
            load_kg = parse_load_kg(item)
        if load_kg < 0:
            raise ProjectError("Test loads cannot be negative.")
        force_n = load_kg * G
        if not inside:
            outcome = "unstable"
        elif force_n > first_force:
            outcome = first_mode
        else:
            outcome = "holds"
        verdicts.append({
            "load": label,
            "load_kg": round(load_kg, 3),
            "force_N": round(force_n, 3),
            "outcome": outcome,
        })

    base.update({
        "com_inside_support": inside,
        "support": {
            "contact_points": int(len(contact)),
            "convex_hull_area_mm2": round(float(hull.area), 1),
            "stability_margin_mm": round(r, 2),
        },
        "verdict": "stable" if inside else "unstable",
        "tip_force_N": round(tip_force, 3),
        "tip_load_kg": round(tip_force / G, 3),
        "slide_force_N": round(slide_force, 3),
        "slide_load_kg": round(slide_force / G, 3),
        "first_failure": first_mode,
        "first_failure_force_N": round(first_force, 3),
        "tipping_angle_deg": round(tipping_angle, 1),
        "verdicts": verdicts,
    })
    if not inside:
        base["note"] = "The centre of mass sits outside the support base. The object falls over without a push."
    return base


# --------------------------------------------------------------------------- clearance / insert

def clearance_check(parts: list[dict[str, Any]], a: str, b: str, samples: int = 1200) -> dict[str, Any]:
    """Sampled minimum distance and boolean overlap between two parts."""
    import trimesh
    from trimesh.proximity import closest_point

    pa, pb = _find_part(parts, a), _find_part(parts, b)
    ma, mb = pa["mesh"], pb["mesh"]
    overlap = _overlap_volume(ma, mb)
    n = int(max(100, min(samples, 8000)))
    pts, _fidx = trimesh.sample.sample_surface(ma, n)
    try:
        _closest, dist, _tri = closest_point(mb, pts)
        min_d = float(np.min(dist)) if len(dist) else float("inf")
    except Exception:
        min_d = float("inf")
    colliding = bool(overlap is not None and overlap > 1e-3)
    if colliding:
        verdict = f"collides: overlap {fmt(overlap, 1)} mm^3"
    elif min_d == float("inf"):
        verdict = "distance not measured"
    elif min_d < 0.05:
        verdict = "touching: 0 mm gap"
    else:
        verdict = f"clear by {fmt(min_d, 2)} mm"
    return {
        "kind": "clearance",
        "a": a,
        "b": b,
        "colliding": colliding,
        "overlap_volume_mm3": None if overlap is None else round(overlap, 3),
        "sampled_min_distance_mm": None if min_d == float("inf") else round(min_d, 3),
        "verdict": verdict,
        "note": "Distance is sampled on part A's surface. Boolean overlap is exact for closed meshes.",
    }


def insert_check(
    parts: list[dict[str, Any]],
    movable: str,
    fixed: str,
    direction: str | list[float] = "+z",
    distance_mm: float = 30.0,
    step_mm: float | None = None,
) -> dict[str, Any]:
    """Move one part along a straight path and report the first collision."""
    pm, pf = _find_part(parts, movable), _find_part(parts, fixed)
    mm, mf = pm["mesh"], pf["mesh"]
    d = unit(parse_vector(direction), "insert direction")
    dist = float(distance_mm)
    if dist <= 0:
        raise ProjectError("Insert distance must be > 0 mm.")
    if step_mm is not None and step_mm > 0:
        n = int(min(200, max(2, math.ceil(dist / float(step_mm)))))
    else:
        n = int(min(80, max(12, round(dist))))
    steps = np.linspace(0.0, dist, n + 1)
    first: float | None = None
    tested = 0
    for s in steps:
        moved = mm.copy()
        moved.apply_translation(d * float(s))
        if not _bbox_overlap(np.asarray(moved.bounds), np.asarray(mf.bounds)):
            continue
        tested += 1
        vol = _overlap_volume(moved, mf)
        if vol is not None and vol > 1e-3:
            first = float(s)
            break
    if first is None:
        verdict = f"slides freely for {fmt(dist, 1)} mm"
    elif first <= 1e-6:
        verdict = "collides at the start position"
    else:
        verdict = f"jams after {fmt(first, 1)} mm of {fmt(dist, 1)} mm travel"
    return {
        "kind": "insert",
        "movable": movable,
        "fixed": fixed,
        "direction": [round(float(v), 3) for v in d],
        "distance_mm": round(dist, 2),
        "step_mm": round(dist / n, 3),
        "jams_at_mm": None if first is None else round(first, 2),
        "collides_at_start": bool(first is not None and first <= 1e-6),
        "slides_freely": first is None,
        "verdict": verdict,
        "note": "Rigid translation only. Real parts need clearance for printing tolerance (about 0.2-0.4 mm per side).",
    }


# --------------------------------------------------------------------------- entry point

def _resolve_point(parts: list[dict[str, Any]], material: dict[str, Any]) -> tuple[np.ndarray, float, np.ndarray]:
    total_g, com, _per = _mass_properties(parts, material)
    all_v = np.vstack([np.asarray(p["mesh"].vertices, dtype=float) for p in parts])
    return com, float(all_v[:, 2].min()), all_v.max(axis=0) - all_v.min(axis=0)


def try_test(
    project: Path | str,
    kind: str,
    params: dict[str, Any],
    do_render: bool = True,
) -> dict[str, Any]:
    """Run a try-it check on the current version, save it, and render a scene image."""
    root = Path(project)
    state = load_state(root)
    v = current_version(state)
    if v < 1:
        raise ProjectError("No build exists yet. Run `claude3d build` first.")
    parts = load_meshes(root, v)
    material = resolve_material(state.get("material", "PLA"), state.get("material_properties") or {})
    kind = str(kind).lower()
    out_dir = root / OUT_DIR
    out_dir.mkdir(parents=True, exist_ok=True)
    render_rel: str | None = None

    if kind == "tip":
        loads = params.get("loads") or []
        result = tip_check(
            parts,
            material,
            direction=params.get("dir", "+x"),
            height_mm=params.get("height"),
            loads=loads,
            friction=float(params.get("friction", 0.4)),
        )
        com = np.asarray(result["center_of_mass_mm"], dtype=float)
        ground_z = float(result["ground_z_mm"])
        h_force = float(result["height_mm"])
        dir_v = np.asarray(result["push_direction"], dtype=float)
        all_v = np.vstack([np.asarray(p["mesh"].vertices, dtype=float) for p in parts])
        diag = float(np.linalg.norm(all_v.max(axis=0) - all_v.min(axis=0))) or 1.0
        arrow = {
            "origin": [float(com[0]), float(com[1]), ground_z + h_force],
            "vector": (dir_v * 0.35 * diag).tolist(),
            "label": f"push at {fmt(h_force, 0)} mm",
        }
        if result["verdict"] == "stable":
            summary = (
                f"Stable. Tips at {fmt(result['tip_force_N'], 2)} N ({fmt(result['tip_load_kg'], 2)} kg) "
                f"at {fmt(h_force, 0)} mm height; slides at {fmt(result['slide_force_N'], 2)} N "
                f"(friction {fmt(result['friction'], 2)}). First failure: {result['first_failure']}."
            )
            for vres in result.get("verdicts", []):
                summary += f" {vres['load']}: {vres['outcome']}."
        else:
            summary = "Unstable: the centre of mass sits outside the support base."
        name = "Tip test"
        title = "Try it: push test"
        subtitle = summary
        if do_render:
            path = render.render_try_scene(
                parts, out_dir / f"try_tip_v{v}.png", title=title, subtitle=subtitle,
                view=str(params.get("view", "iso")), arrow=arrow,
            )
            render_rel = str(Path(path).relative_to(root))
        test = record_test(root, "try", name, result, summary, render_rel)

    elif kind == "clearance":
        a, b = params.get("a"), params.get("b")
        if not a or not b:
            raise ProjectError("clearance needs --a <part> --b <part>.")
        result = clearance_check(parts, str(a), str(b), samples=int(params.get("samples", 1200)))
        summary = f"{a} vs {b}: {result['verdict']}."
        if do_render:
            path = render.render_try_scene(
                parts, out_dir / f"try_clearance_v{v}.png", title="Try it: clearance check",
                subtitle=summary, view=str(params.get("view", "iso")),
            )
            render_rel = str(Path(path).relative_to(root))
        test = record_test(root, "try", "Clearance check", result, summary, render_rel)

    elif kind == "insert":
        movable, fixed = params.get("part"), params.get("into")
        if not movable or not fixed:
            raise ProjectError("insert needs --part <movable> --into <fixed>.")
        result = insert_check(
            parts, str(movable), str(fixed),
            direction=params.get("dir", "+z"),
            distance_mm=float(params.get("distance", 30.0)),
            step_mm=params.get("step"),
        )
        summary = f"{movable} into {fixed}: {result['verdict']}."
        if do_render:
            pm = _find_part(parts, str(movable))
            all_v = np.vstack([np.asarray(p["mesh"].vertices, dtype=float) for p in parts])
            diag = float(np.linalg.norm(all_v.max(axis=0) - all_v.min(axis=0))) or 1.0
            centre = np.asarray(pm["mesh"].bounds[0] + pm["mesh"].bounds[1]) / 2.0
            dvec = np.asarray(result["direction"], dtype=float)
            arrow = {
                "origin": centre.tolist(),
                "vector": (dvec * 0.3 * diag).tolist(),
                "label": f"move {fmt(result['distance_mm'], 0)} mm",
            }
            path = render.render_try_scene(
                parts, out_dir / f"try_insert_v{v}.png", title="Try it: slide-in check",
                subtitle=summary, view=str(params.get("view", "iso")), arrow=arrow,
            )
            render_rel = str(Path(path).relative_to(root))
        test = record_test(root, "try", "Slide-in check", result, summary, render_rel)

    else:
        raise ProjectError(f"Unknown try-it check {kind!r}. Choose tip, clearance or insert.")

    test["render_path"] = str(root / test["render"]) if test.get("render") else None
    return test
