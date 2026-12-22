"""Project state, parametric model execution, versioning, and mesh loading."""

from __future__ import annotations

import hashlib
import os
import shutil
import tempfile
import traceback
from pathlib import Path
from typing import Any

import numpy as np

from .materials import (
    PRINT,
    PROCESSES,
    estimate_print,
    resolve_material,
    resolve_printer,
)
from .templates import get_template
from .util import (
    ProjectError,
    hex_to_rgb,
    now_iso,
    palette_color,
    read_json,
    safe_name,
    write_json,
)

SCHEMA = "claude3d/1"
BUILD_FILE = "build.json"
MODEL_FILE = "model.py"
VERSIONS_DIR = "versions"
OUT_DIR = "out"

DEFAULT_TOLERANCE = 0.05
DEFAULT_ANGULAR_TOLERANCE = 0.2


# --------------------------------------------------------------------------- paths / state

def find_project(start: os.PathLike | str | None = None) -> Path:
    p = Path(start or os.getcwd()).expanduser().resolve()
    if p.is_file():
        p = p.parent
    for cand in (p, *p.parents):
        if (cand / BUILD_FILE).is_file():
            return cand
    raise ProjectError(
        f"No {BUILD_FILE} found in {p} or its parents. Run `claude3d init <name>` first, or pass -C <dir>."
    )


def load_state(project: os.PathLike | str) -> dict[str, Any]:
    state = read_json(Path(project) / BUILD_FILE)
    if not isinstance(state, dict) or state.get("schema") != SCHEMA:
        raise ProjectError(f"{BUILD_FILE} has an unknown schema. Expected {SCHEMA}.")
    state.setdefault("versions", [])
    state.setdefault("tests", [])
    state.setdefault("params", {})
    state.setdefault("colors", {})
    state.setdefault("parts", [])
    state.setdefault("shopping_list", [])
    state.setdefault("steps", [])
    state.setdefault("notes", "")
    state.setdefault("print", dict(PRINT))
    state.setdefault("material_properties", {})
    state.setdefault("version", 0)
    return state


def save_state(project: os.PathLike | str, state: dict[str, Any]) -> None:
    state["updated"] = now_iso()
    write_json(Path(project) / BUILD_FILE, state)


def version_dir(project: os.PathLike | str, version: int) -> Path:
    return Path(project) / VERSIONS_DIR / f"v{int(version)}"


def version_meta(project: os.PathLike | str, version: int) -> dict[str, Any]:
    meta_path = version_dir(project, version) / "meta.json"
    if not meta_path.is_file():
        raise ProjectError(f"Version v{version} does not exist.")
    return read_json(meta_path)


def current_version(state: dict[str, Any]) -> int:
    return int(state.get("version") or 0)


def current_meta(project: os.PathLike | str, state: dict[str, Any] | None = None) -> dict[str, Any]:
    state = state or load_state(project)
    v = current_version(state)
    if v < 1:
        raise ProjectError("No build exists yet. Run `claude3d build` first.")
    return version_meta(project, v)


def init_project(
    directory: os.PathLike | str,
    name: str,
    description: str = "",
    process: str = "fdm",
    material: str = "PLA",
    printer: str = "generic",
    bed: list[float] | None = None,
    nozzle: float | None = None,
    template: str = "minimal",
    force: bool = False,
    template_explicit: bool = False,
) -> dict[str, Any]:
    root = Path(directory).expanduser().resolve()
    root.mkdir(parents=True, exist_ok=True)
    if process not in PROCESSES:
        raise ProjectError(f"Unknown process {process!r}. Choose one of: {', '.join(PROCESSES)}.")
    if not str(name).strip():
        raise ProjectError("A project name is required.")

    existing = (root / BUILD_FILE).is_file()
    if existing and not force:
        raise ProjectError(
            f"{root / BUILD_FILE} already exists. Use --force to reset build.json (this resets versions and tests)."
        )

    model_path = root / MODEL_FILE
    if template_explicit or (not model_path.exists()):
        model_source = get_template(template)
        if template_explicit or not existing:
            model_path.write_text(model_source, encoding="utf-8")

    # Validate material and printer early for clear feedback.
    mat = resolve_material(material)
    prn = resolve_printer(printer, bed=bed, nozzle=nozzle)

    # Default infill/walls follow the process.
    printing = dict(PRINT)
    if process in ("laser", "wood", "cardboard", "general"):
        printing["supports"] = "not needed"

    state: dict[str, Any] = {
        "schema": SCHEMA,
        "name": str(name).strip(),
        "description": str(description or "").strip(),
        "process": process,
        "material": mat["name"],
        "material_properties": {},
        "printer": prn,
        "print": printing,
        "params": {},
        "colors": {},
        "version": 0,
        "versions": [],
        "parts": [],
        "totals": {},
        "tests": [],
        "shopping_list": [],
        "steps": [],
        "notes": "",
        "created": now_iso(),
        "updated": now_iso(),
    }
    save_state(root, state)
    return {"project": str(root), "state": state, "model": str(model_path)}


# --------------------------------------------------------------------------- model execution

def _exec_model(project: Path) -> dict[str, Any]:
    model_path = project / MODEL_FILE
    if not model_path.is_file():
        raise ProjectError(f"Missing {MODEL_FILE} in {project}. Create it from `claude3d template`.")
    source = model_path.read_text(encoding="utf-8")
    ns: dict[str, Any] = {
        "__name__": "claude3d_model",
        "__file__": str(model_path),
        "__builtins__": __builtins__,
    }
    try:
        exec(compile(source, str(model_path), "exec"), ns)
    except Exception as exc:
        tb = "".join(traceback.format_exception_only(type(exc), exc)).strip()
        raise ProjectError(f"{MODEL_FILE} failed to load: {tb}") from exc
    return ns


def model_defaults(project: os.PathLike | str) -> dict[str, Any]:
    ns = _exec_model(Path(project))
    defaults = ns.get("PARAMS")
    if defaults is None:
        defaults = ns.get("params", {})
    if not isinstance(defaults, dict):
        raise ProjectError(f"{MODEL_FILE}: PARAMS must be a dict of named values.")
    return dict(defaults)


def _normalize_parts(
    result: Any,
    model_colors: dict[str, Any],
    state_colors: dict[str, Any],
    fallback_name: str = "part",
) -> dict[str, tuple[Any, str]]:
    from build123d import Shape

    if isinstance(result, dict):
        items = list(result.items())
    elif isinstance(result, (list, tuple)):
        items = [(f"part{i + 1}", v) for i, v in enumerate(result)]
    else:
        items = [(safe_name(fallback_name, "part"), result)]
    if not items:
        raise ProjectError("build(params) returned no parts. Return a Shape or a {name: Shape} dict.")

    parts: dict[str, tuple[Any, str]] = {}
    for idx, (name, value) in enumerate(items):
        if not isinstance(name, str) or not name.strip():
            raise ProjectError("Each part needs a non-empty string name.")
        color = None
        shape = value
        if isinstance(value, dict) and "shape" in value:
            shape = value["shape"]
            color = value.get("color")
        if not isinstance(shape, Shape):
            raise ProjectError(
                f"Part {name!r} is a {type(shape).__name__}, not a build123d Shape. "
                "build(params) must return solids from build123d."
            )
        key = safe_name(name, f"part{idx + 1}")
        if key in parts:
            raise ProjectError(f"Duplicate part name {key!r}.")
        chosen = state_colors.get(name) or state_colors.get(key) or model_colors.get(name) or model_colors.get(key) or color or palette_color(idx)
        parts[key] = (shape, str(chosen))
    return parts


def evaluate_model(
    project: os.PathLike | str,
    state: dict[str, Any],
    overrides: dict[str, Any] | None = None,
) -> tuple[dict[str, Any], dict[str, tuple[Any, str]]]:
    """Run model.py and return (merged params, {part_key: (shape, hex_color)})."""
    root = Path(project)
    ns = _exec_model(root)
    defaults = ns.get("PARAMS")
    if defaults is None:
        defaults = ns.get("params", {})
    if not isinstance(defaults, dict):
        raise ProjectError(f"{MODEL_FILE}: PARAMS must be a dict of named values.")
    params: dict[str, Any] = dict(defaults)
    params.update(state.get("params") or {})
    if overrides:
        params.update(overrides)
    build_fn = ns.get("build")
    if not callable(build_fn):
        raise ProjectError(f"{MODEL_FILE} must define `def build(params): ...` that returns build123d solids.")
    try:
        result = build_fn(params)
    except Exception as exc:
        lines = traceback.format_exc(limit=4).strip().splitlines()
        detail = "\n".join(lines[-6:])
        raise ProjectError(f"build(params) failed:\n{detail}") from exc
    model_colors = ns.get("COLORS") or {}
    if not isinstance(model_colors, dict):
        raise ProjectError(f"{MODEL_FILE}: COLORS must be a dict of part name -> hex color.")
    parts = _normalize_parts(result, model_colors, state.get("colors") or {}, state.get("name", "part"))
    return params, parts


# --------------------------------------------------------------------------- measurement

def _shape_valid(shape: Any) -> bool:
    try:
        v = shape.is_valid
        return bool(v() if callable(v) else v)
    except Exception:
        return False


def measure_shape(shape: Any, name: str, color: str, mat: dict[str, Any]) -> dict[str, Any]:
    bb = shape.bounding_box()
    mn = [float(bb.min.X), float(bb.min.Y), float(bb.min.Z)]
    mx = [float(bb.max.X), float(bb.max.Y), float(bb.max.Z)]
    size = [mx[i] - mn[i] for i in range(3)]
    try:
        volume = float(shape.volume)
    except Exception:
        volume = 0.0
    try:
        area = float(shape.area)
    except Exception:
        area = 0.0
    try:
        solids = len(shape.solids())
    except Exception:
        solids = 0
    return {
        "name": name,
        "color": color,
        "bbox_mm": [round(v, 3) for v in size],
        "bbox_min": [round(v, 3) for v in mn],
        "bbox_max": [round(v, 3) for v in mx],
        "volume_mm3": round(volume, 2),
        "area_mm2": round(area, 2),
        "mass_g": round(volume / 1000.0 * float(mat.get("density", 1.0)), 2),
        "solids": solids,
        "is_valid": _shape_valid(shape),
    }


def _export_shape_stl(shape: Any, path: Path, tolerance: float, angular_tolerance: float) -> None:
    from build123d import export_stl

    path.parent.mkdir(parents=True, exist_ok=True)
    ok = export_stl(shape, str(path), tolerance=tolerance, angular_tolerance=angular_tolerance)
    if ok is False or not path.is_file():
        raise ProjectError(f"STL export failed for {path.name}.")


def _mesh_info(path: Path) -> dict[str, Any]:
    import trimesh

    mesh = trimesh.load(str(path), force="mesh")
    return {
        "triangles": int(len(mesh.faces)),
        "watertight": bool(mesh.is_watertight),
    }


def build_project(
    project: os.PathLike | str,
    message: str = "",
    overrides: dict[str, Any] | None = None,
    tolerance: float = DEFAULT_TOLERANCE,
    angular_tolerance: float = DEFAULT_ANGULAR_TOLERANCE,
) -> dict[str, Any]:
    """Run model.py, snapshot it as the next version, and update build.json."""
    root = Path(project)
    state = load_state(root)
    if overrides:
        state["params"] = {**(state.get("params") or {}), **overrides}
    mat = resolve_material(state.get("material", "PLA"), state.get("material_properties") or {})
    params, parts = evaluate_model(root, state)

    warnings: list[str] = []
    parts_summary: list[dict[str, Any]] = []
    for key, (shape, color) in parts.items():
        info = measure_shape(shape, key, color, mat)
        if info["volume_mm3"] <= 0 or info["solids"] < 1:
            raise ProjectError(
                f"Part {key!r} is not a solid (volume={info['volume_mm3']} mm^3, solids={info['solids']}). "
                "Check the boolean operations in model.py."
            )
        if not info["is_valid"]:
            warnings.append(f"Part {key!r} fails the CAD validity check. Check the geometry before printing.")
        parts_summary.append(info)

    existing = [int(v.get("version", 0)) for v in state.get("versions", [])]
    existing += [int(p.name[1:]) for p in (root / VERSIONS_DIR).glob("v*") if p.name[1:].isdigit()] if (root / VERSIONS_DIR).is_dir() else []
    version = max(existing + [int(state.get("version") or 0)]) + 1
    vdir = version_dir(root, version)
    if vdir.exists():
        shutil.rmtree(vdir)
    (vdir / "parts").mkdir(parents=True, exist_ok=True)

    model_source = (root / MODEL_FILE).read_text(encoding="utf-8")
    (vdir / MODEL_FILE).write_text(model_source, encoding="utf-8")
    write_json(vdir / "params.json", params)

    for info in parts_summary:
        key = info["name"]
        shape, _color = parts[key]
        stl_path = vdir / "parts" / f"{key}.stl"
        _export_shape_stl(shape, stl_path, tolerance, angular_tolerance)
        info["file"] = f"parts/{key}.stl"
        info.update(_mesh_info(stl_path))

    totals = {
        "part_count": len(parts_summary),
        "volume_mm3": round(sum(p["volume_mm3"] for p in parts_summary), 1),
        "area_mm2": round(sum(p["area_mm2"] for p in parts_summary), 1),
        "mass_g": round(sum(p["mass_g"] for p in parts_summary), 1),
        "triangles": sum(int(p.get("triangles", 0)) for p in parts_summary),
    }
    all_min = [min(p["bbox_min"][i] for p in parts_summary) for i in range(3)]
    all_max = [max(p["bbox_max"][i] for p in parts_summary) for i in range(3)]
    totals["bbox_mm"] = [round(all_max[i] - all_min[i], 3) for i in range(3)]
    totals["bbox_min"] = [round(v, 3) for v in all_min]
    totals["bbox_max"] = [round(v, 3) for v in all_max]

    meta = {
        "version": version,
        "created": now_iso(),
        "message": message or "",
        "params": params,
        "overrides": dict(state.get("params") or {}),
        "parts": parts_summary,
        "totals": totals,
        "model_sha256": hashlib.sha256(model_source.encode("utf-8")).hexdigest(),
        "mesh_settings": {"tolerance_mm": tolerance, "angular_tolerance_rad": angular_tolerance},
        "warnings": warnings,
    }
    write_json(vdir / "meta.json", meta)

    state["version"] = version
    state["parts"] = parts_summary
    state["totals"] = totals
    state["versions"].append({
        "version": version,
        "created": meta["created"],
        "message": meta["message"],
        "overrides": meta["overrides"],
        "totals": totals,
        "model_sha256": meta["model_sha256"],
    })
    save_state(root, state)
    return {
        "version": version,
        "message": meta["message"],
        "params": params,
        "parts": parts_summary,
        "totals": totals,
        "warnings": warnings,
        "warnings_note": "",
        "stale_tests": [t["id"] for t in state.get("tests", []) if t.get("version") != version],
    }


def set_params(project: os.PathLike | str, changes: dict[str, Any], message: str | None = None) -> dict[str, Any]:
    root = Path(project)
    state = load_state(root)
    if not changes:
        raise ProjectError("No parameter changes given. Use key=value.")
    defaults = model_defaults(root)
    unknown = [k for k in changes if k not in defaults]
    state["params"] = {**(state.get("params") or {}), **changes}
    msg = message or ("Set " + ", ".join(f"{k}={v}" for k, v in changes.items()))
    save_state(root, state)
    result = build_project(root, msg)
    if unknown:
        result["warnings"].append(
            "These keys are not in PARAMS: " + ", ".join(unknown) + ". build(params) received them anyway."
        )
    return result


def restore_version(project: os.PathLike | str, version: int) -> dict[str, Any]:
    root = Path(project)
    state = load_state(root)
    vdir = version_dir(root, version)
    meta = version_meta(root, version)
    if not (vdir / MODEL_FILE).is_file():
        raise ProjectError(f"Version v{version} has no {MODEL_FILE}.")
    shutil.copyfile(vdir / MODEL_FILE, root / MODEL_FILE)
    state["params"] = dict(meta.get("overrides") or {})
    save_state(root, state)
    return build_project(root, f"Restored v{version}")


def list_versions(project: os.PathLike | str) -> list[dict[str, Any]]:
    state = load_state(project)
    out = []
    for entry in state.get("versions", []):
        v = entry.get("version")
        if v is not None and (version_dir(project, v) / "meta.json").is_file():
            out.append(entry)
    return out


# --------------------------------------------------------------------------- tests

def record_test(
    project: os.PathLike | str,
    kind: str,
    name: str,
    result: dict[str, Any],
    summary: str,
    render: str | None = None,
) -> dict[str, Any]:
    root = Path(project)
    state = load_state(root)
    test = {
        "id": f"t{len(state['tests']) + 1}",
        "kind": kind,
        "name": name,
        "version": current_version(state),
        "created": now_iso(),
        "summary": summary,
        "result": result,
        "render": render,
    }
    state["tests"].append(test)
    save_state(root, state)
    return test


def test_is_stale(test: dict[str, Any], state: dict[str, Any]) -> bool:
    return int(test.get("version") or 0) != current_version(state)


# --------------------------------------------------------------------------- meshes

def load_meshes(project: os.PathLike | str, version: int | None = None) -> list[dict[str, Any]]:
    """Load the STL meshes and part info for a version (default: current)."""
    import trimesh

    root = Path(project)
    state = load_state(root)
    v = current_version(state) if version is None else int(version)
    if v < 1:
        raise ProjectError("No build exists yet. Run `claude3d build` first.")
    meta = version_meta(root, v)
    vdir = version_dir(root, v)
    parts: list[dict[str, Any]] = []
    for info in meta.get("parts", []):
        stl = vdir / info["file"]
        if not stl.is_file():
            raise ProjectError(f"Missing mesh file for part {info['name']!r}: {stl}")
        mesh = trimesh.load(str(stl), force="mesh")
        parts.append({**info, "mesh": mesh, "mesh_path": str(stl), "version": v})
    return parts


def load_shapes(project: os.PathLike | str, state: dict[str, Any] | None = None) -> dict[str, tuple[Any, str]]:
    root = Path(project)
    state = state or load_state(root)
    _params, parts = evaluate_model(root, state)
    return parts


def project_info(project: os.PathLike | str) -> dict[str, Any]:
    root = Path(project)
    state = load_state(root)
    v = current_version(state)
    info: dict[str, Any] = {
        "project": str(root),
        "name": state.get("name"),
        "description": state.get("description"),
        "process": state.get("process"),
        "material": state.get("material"),
        "printer": state.get("printer"),
        "print": state.get("print"),
        "version": v,
        "version_count": len(state.get("versions", [])),
        "params": state.get("params"),
        "tests": [
            {**{k: t.get(k) for k in ("id", "kind", "name", "version", "summary")}, "stale": test_is_stale(t, state)}
            for t in state.get("tests", [])
        ],
        "has_steps": bool(state.get("steps")),
        "shopping_items": len(state.get("shopping_list", [])),
    }
    if v >= 1:
        meta = version_meta(root, v)
        info["model_sha256"] = meta.get("model_sha256")
        info["versions"] = list_versions(root)
    return info


def print_estimate_for_state(state: dict[str, Any], totals: dict[str, Any]) -> dict[str, Any]:
    mat = resolve_material(state.get("material", "PLA"), state.get("material_properties") or {})
    printing = state.get("print") or {}
    printer = state.get("printer") or {}
    return estimate_print(
        totals.get("volume_mm3", 0.0),
        totals.get("area_mm2", 0.0),
        mat,
        walls=int(printing.get("walls", 3)),
        infill_pct=float(printing.get("infill_pct", 20)),
        nozzle_mm=float(printer.get("nozzle_mm", 0.4)),
    )
