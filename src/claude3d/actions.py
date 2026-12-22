"""High-level actions shared by the CLI and the MCP server."""

from __future__ import annotations

import os
from pathlib import Path
from typing import Any

from . import export as export_mod
from . import measure as measure_mod
from . import physics, plan as plan_mod, project as proj, render as render_mod, stress as stress_mod
from . import viewer as viewer_mod
from .materials import PROCESSES
from .project import OUT_DIR, current_version, load_meshes, load_state
from .templates import get_template
from .util import ProjectError, fmt_size, safe_name


def _rel(root: Path, path: Path | str) -> str:
    p = Path(path)
    try:
        return str(p.resolve().relative_to(root.resolve()))
    except ValueError:
        return str(p)


def _with_viewer(project: Path | str, result: Any) -> Any:
    """Open (or keep) the live viewer window, then return the action result."""
    try:
        viewer_mod.ensure_viewer(project)
    except Exception:
        pass
    return result


def action_init(
    directory: Path | str,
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
    res = proj.init_project(
        directory, name, description=description, process=process, material=material,
        printer=printer, bed=bed, nozzle=nozzle, template=template,
        force=force, template_explicit=template_explicit,
    )
    return _with_viewer(res["project"], res)


def action_build(project: Path | str, message: str = "", params: dict[str, Any] | None = None) -> dict[str, Any]:
    return _with_viewer(project, proj.build_project(project, message=message, overrides=params or None))


def action_set(project: Path | str, changes: dict[str, Any], message: str | None = None) -> dict[str, Any]:
    return _with_viewer(project, proj.set_params(project, changes, message=message))


def action_measure(project: Path | str, thickness: bool = False, samples: int = 1200) -> dict[str, Any]:
    return _with_viewer(project, measure_mod.measure_project(project, thickness=thickness, samples=samples))


def action_render(
    project: Path | str,
    views: str | list[str] | None = None,
    section: str | dict[str, Any] | None = None,
    explode: float = 0.0,
    grid: bool = False,
    wireframe: bool = False,
    compare: int | None = None,
    out: str | None = None,
    width: int = 860,
    height: int = 660,
    supersample: int = 2,
) -> dict[str, Any]:
    root = Path(project)
    state = load_state(root)
    v = current_version(state)
    if v < 1:
        raise ProjectError("No build exists yet. Run `claude3d build` first.")
    parts = load_meshes(root, v)
    views_list = render_mod.parse_views(views if not isinstance(views, list) else ",".join(views))
    sec = render_mod.parse_section(section) if isinstance(section, str) else section
    out_dir = root / OUT_DIR
    out_dir.mkdir(parents=True, exist_ok=True)
    meta = proj.version_meta(root, v)
    totals = meta.get("totals") or {}
    process = state.get("process", "general")
    subtitle = f"{fmt_size(totals.get('bbox_mm', [0, 0, 0]))} mm | {state.get('material')} | {PROCESSES.get(process, process)}"

    if compare is not None:
        old_v = int(compare)
        if old_v < 1 or old_v == v:
            raise ProjectError(f"Pick a different existing version to compare with (current is v{v}).")
        old_parts = load_meshes(root, old_v)
        target = Path(out) if out else out_dir / f"compare_v{old_v}_v{v}.png"
        if not target.is_absolute():
            target = root / target
        render_mod.render_compare(
            old_parts, parts, target, views=views_list, width=width, height=height,
            title="Version compare", subtitle=f"red = v{old_v} only | green = v{v} only",
            old_label=f"v{old_v}", new_label=f"v{v}",
        )
        return _with_viewer(root, {
            "version": v, "compare": old_v, "views": views_list, "files": [_rel(root, target)],
            "path": str(target),
        })

    target = Path(out) if out else out_dir / (
        f"views_v{v}_{'_'.join(views_list)}.png" if len(views_list) == 1 else f"views_v{v}.png"
    )
    if not target.is_absolute():
        target = root / target
    if len(views_list) == 1:
        from PIL import Image

        img = render_mod.render_view(
            parts, view=views_list[0], width=width, height=height, section=sec,
            explode=float(explode), grid=grid, wireframe=wireframe, supersample=supersample,
            title=f"{state.get('name')} - v{v}", subtitle=None, footer=subtitle,
        )
        target.parent.mkdir(parents=True, exist_ok=True)
        img.save(target, optimize=True)
    else:
        render_mod.render_sheet(
            parts, target, views=views_list, width=width, height=height, section=sec,
            explode=float(explode), grid=grid, wireframe=wireframe,
            title=f"{state.get('name')} - v{v}", subtitle=subtitle, supersample=supersample,
        )
    return _with_viewer(root, {
        "version": v, "views": views_list, "files": [_rel(root, target)], "path": str(target),
        "section": sec, "explode": float(explode), "grid": bool(grid), "wireframe": bool(wireframe),
    })


def action_try(project: Path | str, kind: str, params: dict[str, Any] | None = None, do_render: bool = True) -> dict[str, Any]:
    return _with_viewer(project, physics.try_test(project, kind, params or {}, do_render=do_render))


def action_stress(project: Path | str, part: str, load: float | str, **kwargs: Any) -> dict[str, Any]:
    from .util import parse_force

    return _with_viewer(project, stress_mod.stress_test(project, part, parse_force(load), **kwargs))


def action_versions(project: Path | str) -> dict[str, Any]:
    state = load_state(project)
    versions = []
    for entry in proj.list_versions(project):
        versions.append({
            "version": entry.get("version"),
            "created": entry.get("created"),
            "message": entry.get("message", ""),
            "current": int(entry.get("version", -1)) == current_version(state),
            "mass_g": (entry.get("totals") or {}).get("mass_g"),
            "bbox_mm": (entry.get("totals") or {}).get("bbox_mm"),
        })
    return _with_viewer(project, {"current": current_version(state), "name": state.get("name"), "versions": versions})


def action_restore(project: Path | str, version: int) -> dict[str, Any]:
    return _with_viewer(project, proj.restore_version(project, int(version)))


def action_export(project: Path | str, formats: str = "stl,3mf,step", out: str | None = None) -> dict[str, Any]:
    return _with_viewer(project, export_mod.export_all(project, formats=formats, out=out))


def action_plan(project: Path | str) -> dict[str, Any]:
    return _with_viewer(project, plan_mod.write_plan(project))


def action_info(project: Path | str) -> dict[str, Any]:
    info = proj.project_info(project)
    state = load_state(project)
    v = current_version(state)
    if v >= 1:
        meta = proj.version_meta(project, v)
        info["totals"] = meta.get("totals")
        info["estimate"] = proj.print_estimate_for_state(state, meta.get("totals") or {})
        info["parts"] = [{"name": p["name"], "bbox_mm": p["bbox_mm"], "mass_g": p["mass_g"]} for p in meta.get("parts", [])]
    return _with_viewer(project, info)


def action_template(kind: str = "minimal") -> str:
    return get_template(kind)


def action_set_meta(project: Path | str, changes: dict[str, Any]) -> dict[str, Any]:
    """Update non-geometry fields: steps, shopping_list, notes, print, etc."""
    root = Path(project)
    state = load_state(root)
    allowed = {"steps", "shopping_list", "notes", "description", "process", "material", "printer", "print", "name", "colors", "material_properties"}
    unknown = [k for k in changes if k not in allowed]
    if unknown:
        raise ProjectError(f"Cannot set field(s): {', '.join(unknown)}. Allowed: {', '.join(sorted(allowed))}.")
    for k, v in changes.items():
        if k == "print":
            if not isinstance(v, dict):
                raise ProjectError("print must be an object like {\"walls\": 3, \"infill_pct\": 20}.")
            state["print"] = {**(state.get("print") or {}), **v}
        elif k == "material":
            from .materials import resolve_material
            state["material"] = resolve_material(str(v))["name"]
        elif k == "process":
            from .materials import PROCESSES
            if str(v) not in PROCESSES:
                raise ProjectError(f"Unknown process {v!r}. Choose from: {', '.join(PROCESSES)}.")
            state["process"] = str(v)
        elif k == "printer":
            from .materials import resolve_printer
            if isinstance(v, dict):
                state["printer"] = resolve_printer(v.get("name", "generic"), bed=v.get("bed_mm"), nozzle=v.get("nozzle_mm"))
            else:
                state["printer"] = resolve_printer(str(v))
        else:
            state[k] = v
    proj.save_state(root, state)
    return {"updated": list(changes.keys()), "info": action_info(root)}
