"""Beam-theory stress and deflection estimate for a single part.

The part is cut into cross-sections across the beam axis. For each section we
compute area, centroid, second moment of area (I) and the extreme-fibre
distance (c). A cantilever load at the free end gives the bending moment
M(s) = F * (L - s), so

    stress(s)   = M(s) * c(s) / I(s)        [MPa]
    deflection  = integral M(s) * (L - s) / (E * I(s)) ds   [mm]

This is a fast, linear-elastic, single-part estimate. It ignores stress
concentrations, shear, buckling, layer adhesion, creep (except the optional
sustained-load knock-down), fatigue and multi-part joints. It is not a full
finite-element analysis. Always test real load-bearing parts.
"""

from __future__ import annotations

import math
from pathlib import Path
from typing import Any

import numpy as np
from shapely.geometry import Polygon
from shapely.geometry.polygon import orient

from . import render
from .materials import resolve_material
from .project import OUT_DIR, current_version, load_meshes, load_state, record_test
from .util import ProjectError, fmt, parse_vector, unit

G = 9.80665


# --------------------------------------------------------------------------- section geometry

def _loops_to_polygons(loops: list[np.ndarray], u_idx: int, v_idx: int) -> list[Polygon]:
    """Turn closed 3D section loops into 2D shapely polygons, nesting inner loops as holes."""
    raw: list[Polygon] = []
    for loop in loops:
        pts = np.asarray(loop, dtype=float)[:, [u_idx, v_idx]]
        if len(pts) < 3:
            continue
        if not np.allclose(pts[0], pts[-1]):
            pts = np.vstack([pts, pts[0]])
        if len(pts) < 4:
            continue
        poly = Polygon(pts)
        if not poly.is_valid:
            poly = poly.buffer(0)
        if poly.is_empty:
            continue
        geoms = [poly] if poly.geom_type == "Polygon" else [g for g in getattr(poly, "geoms", []) if g.geom_type == "Polygon"]
        raw.extend(g for g in geoms if not g.is_empty and g.area > 1e-9)
    raw.sort(key=lambda g: g.area, reverse=True)
    sections: list[Polygon] = []
    for poly in raw:
        pt = poly.representative_point()
        placed = False
        for i, existing in enumerate(sections):
            if existing.contains(pt):
                diff = existing.difference(poly)
                pieces: list[Polygon] = []
                if diff.geom_type == "Polygon":
                    pieces = [diff]
                elif hasattr(diff, "geoms"):
                    pieces = [g for g in diff.geoms if g.geom_type == "Polygon"]
                sections[i:i + 1] = [g for g in pieces if not g.is_empty and g.area > 1e-9]
                placed = True
                break
        if not placed:
            sections.append(poly)
    return sections


def _section_properties(polys: list[Polygon]) -> dict[str, float] | None:
    """Area, load-direction centroid, second moment about that centroid, and extreme fibre.

    Polygon coordinates are (u, v): u along the load direction, v along the
    neutral axis. I = integral (u - cu)^2 dA is the bending second moment.
    """
    area = 0.0
    first_u = 0.0
    i_origin = 0.0
    all_u: list[np.ndarray] = []
    for poly in polys:
        if poly.is_empty:
            continue
        oriented = orient(poly, 1.0)
        rings = [oriented.exterior, *list(oriented.interiors)]
        for ring in rings:
            c = np.asarray(ring.coords, dtype=float)
            if len(c) < 4:
                continue
            x = c[:, 0]
            y = c[:, 1]
            cross = x[:-1] * y[1:] - x[1:] * y[:-1]
            area += 0.5 * float(cross.sum())
            first_u += (1.0 / 6.0) * float(((x[:-1] + x[1:]) * cross).sum())
            i_origin += (1.0 / 12.0) * float(((x[:-1] ** 2 + x[:-1] * x[1:] + x[1:] ** 2) * cross).sum())
            all_u.append(x)
    if area <= 1e-9 or not all_u:
        return None
    cu = first_u / area
    inertia = i_origin - area * cu * cu
    if inertia <= 1e-9:
        return None
    u_all = np.concatenate(all_u)
    c_max = float(np.max(np.abs(u_all - cu)))
    if c_max <= 1e-9:
        return None
    return {"area": area, "cu": cu, "I": inertia, "c": c_max}


# --------------------------------------------------------------------------- analysis

def analyze_stress(
    part: dict[str, Any],
    material: dict[str, Any],
    load_n: float,
    direction: str | list[float] = "-x",
    axis: str | None = None,
    fix: str = "min",
    sustained: bool = False,
    n_slices: int = 48,
    target_sf: float = 2.0,
) -> dict[str, Any]:
    """Estimate bending stress, deflection and safety factor for a cantilevered part."""
    mesh = part["mesh"]
    if float(load_n) <= 0:
        raise ProjectError("Load must be greater than 0 N.")
    fix = str(fix).lower()
    if fix not in ("min", "max"):
        raise ProjectError("fix must be 'min' or 'max' (the end that is held).")
    if not 6 <= int(n_slices) <= 200:
        raise ProjectError("slices must be between 6 and 200.")

    d_raw = np.asarray(parse_vector(direction), dtype=float)
    if float(np.linalg.norm(d_raw)) < 1e-9:
        raise ProjectError("Load direction has zero length.")
    d = unit(d_raw, "load direction")
    mn, mx = np.asarray(mesh.bounds[0], float), np.asarray(mesh.bounds[1], float)
    sizes = mx - mn
    axis_names = ["x", "y", "z"]
    if axis is None:
        axis_idx = int(np.argmax(sizes))
    else:
        a = str(axis).lower()
        if a not in axis_names:
            raise ProjectError("axis must be x, y or z.")
        axis_idx = axis_names.index(a)
    axis_name = axis_names[axis_idx]

    if abs(float(d[axis_idx])) > 0.15:
        others = [i for i in range(3) if i != axis_idx]
        example = "x" if axis_idx != 0 else "y"
        raise ProjectError(
            f"The load direction {direction} runs along the beam axis {axis_name}. "
            f"Use a direction across the beam, e.g. '+{example}' or '-{example}'."
        )
    non_axis = [i for i in range(3) if i != axis_idx]
    u_idx = max(non_axis, key=lambda i: abs(float(d[i])))
    v_idx = [i for i in non_axis if i != u_idx][0]
    u_name, v_name = axis_names[u_idx], axis_names[v_idx]
    projected = abs(float(d[u_idx]))
    if projected < 0.5:
        raise ProjectError(
            f"Load direction {direction} is mostly along the {v_name} axis. "
            f"Use a load across the beam: along {u_name} for a {axis_name.upper()} beam."
        )

    a_lo, a_hi = float(mn[axis_idx]), float(mx[axis_idx])
    length = a_hi - a_lo
    if length <= 1e-6:
        raise ProjectError("The part has zero length along the beam axis.")
    flipped = fix == "max"
    t_lo, t_hi = (-a_hi, -a_lo) if flipped else (a_lo, a_hi)
    n = int(n_slices)
    slice_ts = [t_lo + (i + 0.5) * (t_hi - t_lo) / n for i in range(n)]

    raw: list[dict[str, Any]] = []
    for t in slice_ts:
        coord = -t if flipped else t
        origin = [0.0, 0.0, 0.0]
        origin[axis_idx] = coord
        normal = [0.0, 0.0, 0.0]
        normal[axis_idx] = 1.0
        try:
            sec = mesh.section(plane_origin=origin, plane_normal=normal)
        except Exception:
            sec = None
        if sec is None:
            continue
        try:
            loops = sec.discrete
        except Exception:
            continue
        if not loops:
            continue
        polys = _loops_to_polygons(loops, u_idx, v_idx)
        if not polys:
            continue
        props = _section_properties(polys)
        if props is None:
            continue
        raw.append({"t": float(t), "coord": float(coord), **props})

    if len(raw) < 3:
        raise ProjectError(
            "Could not find enough cross-sections. Check that the part is a closed solid and that the axis is right."
        )
    max_area = max(r["area"] for r in raw)
    valid = [r for r in raw if r["area"] >= 0.01 * max_area]
    if len(valid) < 3:
        raise ProjectError("Cross-sections are too small to analyse. The part may be shell-like along this axis.")
    valid.sort(key=lambda r: r["t"])

    modulus = float(material["modulus_mpa"])
    strength = float(material["strength_mpa"])
    creep_factor = float(material.get("creep_factor", 1.0))
    allowable = strength * (creep_factor if sustained else 1.0)
    force = float(load_n)

    slices_out: list[dict[str, Any]] = []
    max_stress = -1.0
    peak: dict[str, Any] | None = None
    for r in valid:
        moment = force * max(t_hi - r["t"], 0.0)  # N*mm
        stress = moment * r["c"] / r["I"]  # MPa
        entry = {
            "position": round(r["t"], 3),
            "axis_coord_mm": round(r["coord"], 3),
            "area_mm2": round(r["area"], 2),
            "inertia_mm4": round(r["I"], 2),
            "c_mm": round(r["c"], 3),
            "moment_Nmm": round(moment, 1),
            "stress_mpa": round(stress, 3),
        }
        slices_out.append(entry)
        if stress > max_stress:
            max_stress = stress
            peak = entry
    assert peak is not None
    if max_stress <= 0:
        raise ProjectError("Peak stress came out as zero. The load may not bend this part along the chosen axis.")

    # Virtual work deflection at the free end. Samples sit at slice midpoints,
    # so add both beam ends: full moment at the fixed end, zero at the free end.
    t_arr = np.array([r["t"] for r in valid])
    integrand = np.array([
        (force * max(t_hi - r["t"], 0.0)) * (t_hi - r["t"]) / (modulus * r["I"])
        for r in valid
    ])
    beam_span = max(t_hi - t_lo, 1e-9)
    fixed_end = force * beam_span * beam_span / (modulus * valid[0]["I"])
    x_arr = np.concatenate(([t_lo], t_arr, [t_hi]))
    y_arr = np.concatenate(([fixed_end], integrand, [0.0]))
    trapezoid = getattr(np, "trapezoid", None) or np.trapz
    deflection = float(trapezoid(y_arr, x_arr))
    deflection = max(0.0, deflection)

    safety_factor = allowable / max_stress
    failure_load = force * safety_factor
    if safety_factor < 1.0:
        verdict = "fails"
        verdict_text = "Fails below the applied load (safety factor < 1)."
    elif safety_factor < target_sf:
        verdict = "marginal"
        verdict_text = f"Marginally safe: safety factor {fmt(safety_factor, 2)} is below the target {fmt(target_sf, 2)}."
    else:
        verdict = "passes"
        verdict_text = f"Passes the target safety factor of {fmt(target_sf, 2)}."

    peak_fraction = (peak["position"] - t_lo) / (t_hi - t_lo)
    result: dict[str, Any] = {
        "kind": "stress",
        "part": part.get("name", "part"),
        "material": {
            "name": material.get("name", "custom"),
            "modulus_mpa": modulus,
            "strength_mpa": strength,
            "creep_factor": creep_factor,
            "allowable_mpa": round(allowable, 3),
            "basis": "strength x creep factor (sustained load)" if sustained else "short-term tensile strength",
        },
        "load_N": round(force, 3),
        "load_kg_equivalent": round(force / G, 3),
        "direction": [round(float(x), 3) for x in d],
        "axis": axis_name,
        "load_axis": u_name,
        "neutral_axis": v_name,
        "fix": fix,
        "flipped": flipped,
        "sustained": bool(sustained),
        "strength_mpa": round(strength, 3),
        "modulus_mpa": modulus,
        "beam_length_mm": round(length, 2),
        "slices_used": len(slices_out),
        "max_stress_mpa": round(max_stress, 3),
        "peak": {**peak, "fraction_from_fixed_end": round(float(peak_fraction), 3)},
        "max_deflection_mm": round(deflection, 3),
        "safety_factor": round(safety_factor, 2),
        "allowable_mpa": round(allowable, 2),
        "target_safety_factor": float(target_sf),
        "estimated_failure_load_N": round(failure_load, 2),
        "estimated_failure_load_kg": round(failure_load / G, 2),
        "verdict": verdict,
        "verdict_text": verdict_text,
        "slices": slices_out,
        "assumptions": [
            "Cantilever beam: one end fixed, load applied at the far end, perpendicular to the beam axis.",
            "Linear-elastic bending only. No stress concentrations, shear, buckling, fatigue or layer adhesion.",
            "For sustained loads, strength is reduced by the material creep factor (rough).",
            "This is an unverified early estimate. Test real parts before trusting a load.",
        ],
    }
    return result


def stress_test(
    project: Path | str,
    part_name: str,
    load_n: float,
    direction: str | list[float] = "-x",
    axis: str | None = None,
    fix: str = "min",
    sustained: bool = False,
    material_name: str | None = None,
    n_slices: int = 48,
    target_sf: float = 2.0,
    modulus_mpa: float | None = None,
    strength_mpa: float | None = None,
    do_render: bool = True,
) -> dict[str, Any]:
    """Run the stress estimate on one part of the current version, save and render it."""
    root = Path(project)
    state = load_state(root)
    v = current_version(state)
    if v < 1:
        raise ProjectError("No build exists yet. Run `claude3d build` first.")
    parts = load_meshes(root, v)
    part = None
    for p in parts:
        if p["name"] == part_name:
            part = p
            break
    if part is None:
        names = ", ".join(p["name"] for p in parts)
        raise ProjectError(f"No part named {part_name!r}. Parts: {names}.")

    overrides = dict(state.get("material_properties") or {})
    if modulus_mpa is not None:
        overrides["modulus_mpa"] = float(modulus_mpa)
    if strength_mpa is not None:
        overrides["strength_mpa"] = float(strength_mpa)
    material = resolve_material(material_name or state.get("material", "PLA"), overrides)

    result = analyze_stress(
        part, material, load_n, direction=direction, axis=axis, fix=fix,
        sustained=sustained, n_slices=n_slices, target_sf=target_sf,
    )
    summary = (
        f"{part_name}: max stress {fmt(result['max_stress_mpa'], 2)} MPa, "
        f"deflection {fmt(result['max_deflection_mm'], 3)} mm, "
        f"safety factor {fmt(result['safety_factor'], 2)} ({result['verdict']})."
    )
    render_rel: str | None = None
    if do_render:
        out = root / OUT_DIR / f"stress_{part_name}_v{v}.png"
        title = f"Stress estimate: {part_name} (beam theory)"
        subtitle = (
            f"{fmt(result['load_N'], 1)} N at {fmt(result['max_deflection_mm'], 3)} mm deflection | "
            f"safety factor {fmt(result['safety_factor'], 2)} | unverified estimate"
        )
        path = render.render_stress(
            part, result, out, view="iso",
            title=title, subtitle=subtitle,
        )
        render_rel = str(Path(path).relative_to(root))

    test = record_test(root, "stress", f"Stress: {part_name}", result, summary, render_rel)
    test["render_path"] = str(root / test["render"]) if test.get("render") else None
    return test
