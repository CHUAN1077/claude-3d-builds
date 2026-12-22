"""Command line interface for claude3d."""

from __future__ import annotations

import argparse
import json
import os
import sys
from pathlib import Path
from typing import Any

from . import __version__, actions, mcp as mcp_mod, project as proj, viewer as viewer_mod
from .materials import MATERIALS, PRINTERS, PROCESSES
from .measure import format_measure_text
from .render import VIEWS
from .templates import TEMPLATES
from .util import ProjectError, fmt, parse_assignments


# --------------------------------------------------------------------------- output helpers

def _print_json(data: Any) -> None:
    print(json.dumps(data, indent=2, ensure_ascii=False))


def _root(args: argparse.Namespace) -> Path:
    start = getattr(args, "project", None) or os.environ.get("CLAUDE3D_PROJECT")
    return proj.find_project(start)


def _print_build(res: dict[str, Any]) -> None:
    head = f"Built v{res['version']}"
    if res.get("message"):
        head += f": {res['message']}"
    print(head)
    for p in res["parts"]:
        b = p["bbox_mm"]
        print(
            f"  {p['name']}: {fmt(b[0], 1)} x {fmt(b[1], 1)} x {fmt(b[2], 1)} mm, "
            f"{fmt(p['volume_mm3'], 0)} mm^3, {fmt(p['mass_g'], 1)} g, {p.get('triangles', 0)} tris, "
            f"{'valid' if p.get('is_valid') else 'INVALID'}"
        )
    t = res["totals"]
    print(f"  Total: {t['part_count']} part(s), {fmt(t['mass_g'], 1)} g solid mass")
    for w in res.get("warnings", []):
        print(f"  Warning: {w}")
    if res.get("stale_tests"):
        print(f"  Note: {len(res['stale_tests'])} earlier check(s) belong to an older version. Run them again for v{res['version']}.")
    print("Next: `claude3d render`, `claude3d measure`, `claude3d stress --part <name> --load 20N`, `claude3d export`.")


def _print_test(test: dict[str, Any]) -> None:
    r = test["result"]
    print(f"Saved check {test['id']} on v{test['version']}: {test['name']}")
    print(f"  {test['summary']}")
    kind = r.get("kind")
    if kind == "stress":
        peak = r["peak"]
        print(
            f"  Peak stress {fmt(r['max_stress_mpa'], 2)} MPa at {fmt(peak['axis_coord_mm'], 1)} mm along {r['axis']} "
            f"(allowable {fmt(r['allowable_mpa'], 1)} MPa)"
        )
        print(
            f"  Deflection {fmt(r['max_deflection_mm'], 3)} mm at the free end | safety factor "
            f"{fmt(r['safety_factor'], 2)} (target {fmt(r['target_safety_factor'], 2)})"
        )
        print(
            f"  Estimated failure load {fmt(r['estimated_failure_load_N'], 1)} N "
            f"({fmt(r['estimated_failure_load_kg'], 2)} kg)"
        )
        print(f"  Verdict: {r['verdict_text']}")
        print("  Beam-theory estimate only. It is not a full FEA and not a verified result. Test real parts.")
    elif kind == "tip":
        print(f"  Mass {fmt(r['mass_g'], 1)} g, push at {fmt(r['height_mm'], 1)} mm along {r.get('push_direction')}")
        if r.get("verdict") == "stable":
            print(
                f"  Tips at {fmt(r['tip_force_N'], 2)} N ({fmt(r['tip_load_kg'], 2)} kg) | "
                f"slides at {fmt(r['slide_force_N'], 2)} N ({fmt(r['slide_load_kg'], 2)} kg) | "
                f"first failure: {r['first_failure']} | tipping angle {fmt(r['tipping_angle_deg'], 1)} deg"
            )
            for v in r.get("verdicts", []):
                print(f"  Test load {v['load']} ({fmt(v['force_N'], 2)} N): {v['outcome']}")
        else:
            print(f"  {r.get('note', 'Unstable.')}")
        print("  Static rigid-body estimate. Real friction and uneven floors change the result.")
    elif kind == "clearance":
        print(
            f"  Overlap volume: {r.get('overlap_volume_mm3')} mm^3 | "
            f"sampled minimum distance: {r.get('sampled_min_distance_mm')} mm"
        )
    elif kind == "insert":
        print(
            f"  Direction {r.get('direction')}, travel {fmt(r.get('distance_mm', 0), 1)} mm, "
            f"step {fmt(r.get('step_mm', 0), 2)} mm, jams at {r.get('jams_at_mm')} mm"
        )
    if test.get("render_path"):
        print(f"  Scene image: {test['render_path']}")
    print("  Full result: `claude3d info --json`; build document: `claude3d plan`.")


# --------------------------------------------------------------------------- commands

def _cmd_init(args: argparse.Namespace) -> int:
    directory = Path(args.project).expanduser() if args.project else Path.cwd()
    template = args.template or "minimal"
    res = actions.action_init(
        directory, args.name, description=args.description, process=args.process,
        material=args.material, printer=args.printer, bed=args.bed, nozzle=args.nozzle,
        template=template, force=args.force, template_explicit=args.template is not None,
    )
    if args.json:
        _print_json(res)
        return 0
    state = res["state"]
    print(f"Created project '{state['name']}' in {res['project']}")
    print(f"  Model: {res['model']}")
    print(f"  Process: {PROCESSES.get(state['process'], state['process'])} | Material: {state['material']} | Printer: {state['printer']['name']}")
    print("Next: edit model.py, then run:")
    print("  claude3d build")
    print("  claude3d render")
    print("  claude3d measure")
    return 0


def _cmd_build(args: argparse.Namespace) -> int:
    root = _root(args)
    res = actions.action_build(root, message=args.message, params=parse_assignments(args.set) or None)
    if args.json:
        _print_json(res)
    else:
        _print_build(res)
    return 0


def _cmd_set(args: argparse.Namespace) -> int:
    root = _root(args)
    changes = parse_assignments(args.changes)
    res = actions.action_set(root, changes, message=args.message)
    if args.json:
        _print_json(res)
    else:
        _print_build(res)
    return 0


def _cmd_params(args: argparse.Namespace) -> int:
    root = _root(args)
    defaults = proj.model_defaults(root)
    state = proj.load_state(root)
    overrides = state.get("params") or {}
    rows = []
    for name, default in defaults.items():
        rows.append({"name": name, "default": default, "override": overrides.get(name), "value": overrides.get(name, default)})
    extra = [k for k in overrides if k not in defaults]
    if args.json:
        _print_json({"defaults": defaults, "overrides": overrides, "unknown_overrides": extra})
        return 0
    if not rows and not extra:
        print("PARAMS is empty in model.py.")
    for row in rows:
        mark = " *" if row["override"] is not None else ""
        print(f"  {row['name']:<20} default {row['default']!r:<12} current {row['value']!r}{mark}")
    for key in extra:
        print(f"  {key:<20} override {overrides[key]!r} (not in PARAMS)")
    if overrides:
        print("  (* = changed from the model default)")
    return 0


def _cmd_parts(args: argparse.Namespace) -> int:
    root = _root(args)
    state = proj.load_state(root)
    v = int(args.version) if args.version is not None else proj.current_version(state)
    if v < 1:
        raise ProjectError("No build exists yet. Run `claude3d build` first.")
    meta = proj.version_meta(root, v)
    if args.json:
        _print_json({"version": v, "parts": meta.get("parts", []), "totals": meta.get("totals", {})})
        return 0
    print(f"Version v{v} parts:")
    for p in meta.get("parts", []):
        b = p["bbox_mm"]
        print(
            f"  {p['name']}: {fmt(b[0], 1)} x {fmt(b[1], 1)} x {fmt(b[2], 1)} mm, "
            f"{fmt(p['volume_mm3'], 0)} mm^3, {fmt(p['mass_g'], 1)} g, "
            f"{'valid' if p['is_valid'] else 'INVALID'}, {'watertight' if p.get('watertight') else 'NOT watertight'}, "
            f"color {p['color']}"
        )
    return 0


def _cmd_measure(args: argparse.Namespace) -> int:
    root = _root(args)
    res = actions.action_measure(root, thickness=args.thickness, samples=args.samples)
    if args.json:
        _print_json(res)
    else:
        print(format_measure_text(res))
    return 0


def _cmd_render(args: argparse.Namespace) -> int:
    root = _root(args)
    views = args.views
    if views is None and args.compare is not None:
        views = "iso,front,right"
    res = actions.action_render(
        root, views=views, section=args.section, explode=args.explode, grid=args.grid,
        wireframe=args.wireframe, compare=args.compare, out=args.out, width=args.width, height=args.height,
    )
    if args.json:
        _print_json(res)
    else:
        for f in res["files"]:
            print(f"Wrote {f} ({', '.join(res['views'])})")
    return 0


def _cmd_try(args: argparse.Namespace) -> int:
    root = _root(args)
    params: dict[str, Any] = {"view": args.view}
    if args.dir is not None:
        params["dir"] = args.dir
    if args.height is not None:
        params["height"] = args.height
    if args.loads:
        params["loads"] = [s.strip() for s in args.loads.split(",") if s.strip()]
    params["friction"] = args.friction
    if args.a is not None:
        params["a"] = args.a
    if args.b is not None:
        params["b"] = args.b
    if args.part is not None:
        params["part"] = args.part
    if args.into is not None:
        params["into"] = args.into
    if args.distance != 30.0:
        params["distance"] = args.distance
    elif args.kind == "insert":
        params["distance"] = args.distance
    if args.step is not None:
        params["step"] = args.step
    res = actions.action_try(root, args.kind, params, do_render=not args.no_render)
    if args.json:
        _print_json(res)
    else:
        _print_test(res)
    return 0


def _cmd_stress(args: argparse.Namespace) -> int:
    root = _root(args)
    res = actions.action_stress(
        root, args.part, args.load,
        direction=args.dir, axis=args.axis, fix=args.fix, sustained=args.sustained,
        material_name=args.material, n_slices=args.slices, target_sf=args.target_sf,
        modulus_mpa=args.modulus, strength_mpa=args.strength, do_render=not args.no_render,
    )
    if args.json:
        _print_json(res)
    else:
        _print_test(res)
    return 0


def _cmd_export(args: argparse.Namespace) -> int:
    root = _root(args)
    res = actions.action_export(root, formats=args.format, out=args.out)
    if args.json:
        _print_json(res)
        return 0
    print(f"Exported v{res['version']} to {res['out_dir']}:")
    for f in res["files"]:
        print(f"  {f}")
    for w in res.get("warnings", []):
        print(f"Warning: {w}")
    for n in res.get("notes", []):
        print(f"Note: {n}")
    return 0


def _cmd_versions(args: argparse.Namespace) -> int:
    root = _root(args)
    res = actions.action_versions(root)
    if args.json:
        _print_json(res)
        return 0
    print(f"{res['name']}: {len(res['versions'])} version(s)")
    for v in res["versions"]:
        mark = " (current)" if v["current"] else ""
        mass = f", {fmt(v['mass_g'], 1)} g" if v.get("mass_g") is not None else ""
        print(f"  v{v['version']}{mark}  {v.get('created', '')}{mass}  {v.get('message', '')}")
    return 0


def _cmd_restore(args: argparse.Namespace) -> int:
    root = _root(args)
    res = actions.action_restore(root, args.version)
    if args.json:
        _print_json(res)
    else:
        _print_build(res)
    return 0


def _cmd_plan(args: argparse.Namespace) -> int:
    root = _root(args)
    res = actions.action_plan(root)
    if args.json:
        _print_json(res)
    else:
        print(f"Wrote {res['path']} ({res['lines']} lines)")
    return 0


def _cmd_info(args: argparse.Namespace) -> int:
    root = _root(args)
    res = actions.action_info(root)
    if args.json:
        _print_json(res)
        return 0
    print(f"{res['name']} - v{res['version']} of {res['version_count']} version(s) in {res['project']}")
    if res.get("description"):
        print(f"  {res['description']}")
    print(f"  Process: {PROCESSES.get(res['process'], res['process'])} | Material: {res['material']} | Printer: {(res.get('printer') or {}).get('name')}")
    for p in res.get("parts", []):
        b = p.get("bbox_mm") or [0, 0, 0]
        print(f"  Part {p['name']}: {fmt(b[0], 1)} x {fmt(b[1], 1)} x {fmt(b[2], 1)} mm, {fmt(p.get('mass_g', 0), 1)} g")
    if res.get("estimate"):
        e = res["estimate"]
        print(f"  Print estimate: about {fmt(e['mass_g'], 1)} g, {fmt(e['filament_m'], 2)} m, {fmt(e['time_min'], 0)} min (rough)")
    if res.get("params"):
        print("  Overrides: " + ", ".join(f"{k}={v}" for k, v in res["params"].items()))
    for t in res.get("tests", []):
        stale = " [stale]" if t.get("stale") else ""
        print(f"  Check {t['id']} (v{t['version']}){stale}: {t['summary']}")
    return 0


def _cmd_meta(args: argparse.Namespace) -> int:
    root = _root(args)
    changes = parse_assignments(args.changes)
    res = actions.action_set_meta(root, changes)
    if args.json:
        _print_json(res)
    else:
        print("Updated: " + ", ".join(res["updated"]))
    return 0


def _cmd_catalog(args: argparse.Namespace) -> int:
    data = {
        "materials": MATERIALS,
        "printers": PRINTERS,
        "processes": PROCESSES,
        "templates": list(TEMPLATES),
    }
    if args.json:
        _print_json(data)
        return 0
    print("Materials:")
    print(f"  {'name':<12} {'density':>8} {'modulus MPa':>12} {'strength MPa':>13}  note")
    for name, m in MATERIALS.items():
        print(
            f"  {name:<12} {m['density']:>8} {m['modulus_mpa']:>12} {m['strength_mpa']:>13}  {m.get('note', '')}"
        )
    print("\nPrinters:")
    for name, p in PRINTERS.items():
        bed = p["bed_mm"]
        print(f"  {name:<16} bed {fmt(bed[0], 0)} x {fmt(bed[1], 0)} x {fmt(bed[2], 0)} mm, nozzle {p['nozzle_mm']} mm")
    print("\nProcesses: " + ", ".join(PROCESSES))
    print("Templates: " + ", ".join(TEMPLATES))
    return 0


def _cmd_template(args: argparse.Namespace) -> int:
    sys.stdout.write(actions.action_template(args.kind))
    if not actions.action_template(args.kind).endswith("\n"):
        sys.stdout.write("\n")
    return 0


def _cmd_viewer(args: argparse.Namespace) -> int:
    root = _root(args)
    return viewer_mod.run_viewer(root, view=args.view, wireframe=args.wireframe, grid=args.grid)


def _cmd_mcp(args: argparse.Namespace) -> int:
    mcp_mod.serve()
    return 0


# --------------------------------------------------------------------------- parser

def build_parser() -> argparse.ArgumentParser:
    common = argparse.ArgumentParser(add_help=False)
    common.add_argument(
        "-C", "--project", default=None,
        help="Project folder (default: nearest build.json from the current folder, or $CLAUDE3D_PROJECT).",
    )
    common.add_argument("--json", action="store_true", help="Print machine-readable JSON.")

    parser = argparse.ArgumentParser(
        prog="claude3d",
        description="Claude 3D Builds style workflow for any agent: design, try, and build 3D parts with code.",
    )
    parser.add_argument("--version", action="version", version=f"claude3d {__version__}")
    sub = parser.add_subparsers(dest="command", required=True)

    p = sub.add_parser("init", parents=[common], help="Start a new project in this folder.")
    p.add_argument("name")
    p.add_argument("-d", "--description", default="")
    p.add_argument("--process", default="fdm", choices=list(PROCESSES))
    p.add_argument("--material", default="PLA")
    p.add_argument("--printer", default="generic")
    p.add_argument("--bed", nargs=3, type=float, metavar=("X", "Y", "Z"))
    p.add_argument("--nozzle", type=float)
    p.add_argument("--template", default=None, choices=list(TEMPLATES))
    p.add_argument("--force", action="store_true", help="Reset build.json, versions and checks.")

    p = sub.add_parser("build", parents=[common], help="Build a new version from model.py.")
    p.add_argument("-m", "--message", default="")
    p.add_argument("--set", action="append", default=[], metavar="KEY=VALUE", help="Parameter override (repeatable).")

    p = sub.add_parser("set", parents=[common], help="Change PARAMS values and rebuild.")
    p.add_argument("changes", nargs="+", metavar="KEY=VALUE")
    p.add_argument("-m", "--message", default=None)

    sub.add_parser("params", parents=[common], help="Show model parameters and overrides.")

    p = sub.add_parser("parts", parents=[common], help="List parts of a version.")
    p.add_argument("--version", type=int, default=None)

    p = sub.add_parser("measure", parents=[common], help="Measure sizes, mass, validity and wall thickness.")
    p.add_argument("--thickness", action="store_true", help="Estimate wall thickness by ray sampling.")
    p.add_argument("--samples", type=int, default=1200)

    p = sub.add_parser("render", parents=[common], help="Render preview images.")
    p.add_argument("--views", "-v", default=None, help="Comma list: iso,front,back,right,left,top,bottom,iso-back,iso-left")
    p.add_argument("--out", "-o", default=None)
    p.add_argument("--section", default=None, help="Cut plane, e.g. z=12 or x=5,max")
    p.add_argument("--explode", type=float, default=0.0)
    p.add_argument("--grid", action="store_true")
    p.add_argument("--wireframe", action="store_true")
    p.add_argument("--compare", type=int, default=None, metavar="VERSION", help="Overlay against an older version (red old, green new).")
    p.add_argument("--width", type=int, default=860)
    p.add_argument("--height", type=int, default=660)

    p = sub.add_parser("try", parents=[common], help="Try-it checks: tip, clearance, insert.")
    p.add_argument("kind", choices=["tip", "clearance", "insert"])
    p.add_argument("--dir", default=None, help="Push or move direction, e.g. +x or -y")
    p.add_argument("--height", type=float, default=None, help="Push height above the ground in mm (tip).")
    p.add_argument("--loads", default=None, help="Comma list of test loads, e.g. 0.35kg,0.45kg (tip).")
    p.add_argument("--friction", type=float, default=0.4)
    p.add_argument("--a", default=None, help="First part (clearance).")
    p.add_argument("--b", default=None, help="Second part (clearance).")
    p.add_argument("--part", default=None, help="Moving part (insert).")
    p.add_argument("--into", default=None, help="Fixed part (insert).")
    p.add_argument("--distance", type=float, default=30.0, help="Travel distance in mm (insert).")
    p.add_argument("--step", type=float, default=None)
    p.add_argument("--view", default="iso")
    p.add_argument("--no-render", action="store_true")

    p = sub.add_parser("stress", parents=[common], help="Beam-theory stress estimate for one part.")
    p.add_argument("--part", required=True)
    p.add_argument("--load", required=True, help="Load, e.g. 20N or 2kg.")
    p.add_argument("--dir", default="-x", help="Load direction across the beam axis.")
    p.add_argument("--axis", default=None, choices=["x", "y", "z"], help="Beam axis (default: longest).")
    p.add_argument("--fix", default="min", choices=["min", "max"], help="Fixed end of the beam axis.")
    p.add_argument("--sustained", action="store_true", help="Apply a creep knock-down for long-term loads.")
    p.add_argument("--material", default=None)
    p.add_argument("--slices", type=int, default=48)
    p.add_argument("--target-sf", type=float, default=2.0)
    p.add_argument("--modulus", type=float, default=None, help="Young's modulus override in MPa.")
    p.add_argument("--strength", type=float, default=None, help="Strength override in MPa.")
    p.add_argument("--no-render", action="store_true")

    p = sub.add_parser("export", parents=[common], help="Export STL, 3MF, STEP and SVG/DXF/PDF templates.")
    p.add_argument("--format", "-f", default="stl,3mf,step", help="Comma list of stl,3mf,step,svg,dxf,pdf or all.")
    p.add_argument("--out", "-o", default=None)

    sub.add_parser("versions", parents=[common], help="List saved versions.")

    p = sub.add_parser("restore", parents=[common], help="Restore an older version as a new version.")
    p.add_argument("version", type=int)

    sub.add_parser("plan", parents=[common], help="Write BUILD.md.")

    sub.add_parser("info", parents=[common], help="Show project summary.")

    p = sub.add_parser("meta", parents=[common], help="Update non-geometry fields: steps, shopping_list, notes, print...")
    p.add_argument("changes", nargs="+", metavar="KEY=VALUE")

    p = sub.add_parser("template", help="Print a starter model.py template.")
    p.add_argument("--kind", default="minimal", choices=list(TEMPLATES))

    sub.add_parser("catalog", parents=[common], help="List materials, printers, processes and templates.")

    p = sub.add_parser("viewer", parents=[common], help="Open the live 3D viewer window that refreshes on every build.")
    p.add_argument("--view", choices=list(VIEWS), default=None, help="Start in this standard view.")
    p.add_argument("--wireframe", action="store_true", default=None, help="Start with the wireframe overlay.")
    p.add_argument("--grid", action="store_true", default=None, help="Start with the floor grid.")

    sub.add_parser("mcp", help="Run the stdio MCP server for agent integration.")
    return parser


_DISPATCH = {
    "init": _cmd_init,
    "build": _cmd_build,
    "set": _cmd_set,
    "params": _cmd_params,
    "parts": _cmd_parts,
    "measure": _cmd_measure,
    "render": _cmd_render,
    "try": _cmd_try,
    "stress": _cmd_stress,
    "export": _cmd_export,
    "versions": _cmd_versions,
    "restore": _cmd_restore,
    "plan": _cmd_plan,
    "info": _cmd_info,
    "meta": _cmd_meta,
    "catalog": _cmd_catalog,
    "template": _cmd_template,
    "viewer": _cmd_viewer,
    "mcp": _cmd_mcp,
}


def _normalize_argv(argv: list[str]) -> list[str]:
    """Let options take values that start with a dash, such as `--dir -y`."""
    out: list[str] = []
    i = 0
    while i < len(argv):
        tok = argv[i]
        if tok == "--dir" and i + 1 < len(argv) and argv[i + 1].startswith("-") and argv[i + 1] not in ("-", "--"):
            out.append(f"{tok}={argv[i + 1]}")
            i += 2
            continue
        out.append(tok)
        i += 1
    return out


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    raw = list(sys.argv[1:] if argv is None else argv)
    args = parser.parse_args(_normalize_argv(raw))
    try:
        return int(_DISPATCH[args.command](args) or 0)
    except ProjectError as exc:
        print(f"Error: {exc}", file=sys.stderr)
        return 1
    except BrokenPipeError:
        return 0
    except KeyboardInterrupt:
        print("Stopped.", file=sys.stderr)
        return 130


if __name__ == "__main__":  # pragma: no cover
    sys.exit(main())
