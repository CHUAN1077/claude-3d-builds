"""Minimal stdio MCP server exposing the claude3d actions as tools.

Run with:  claude3d mcp   (or: python -m claude3d mcp)

The server speaks newline-delimited JSON-RPC 2.0, the MCP stdio transport.
It needs no extra packages and keeps tool output off stdout so the protocol
stream stays clean.
"""

from __future__ import annotations

import contextlib
import io
import json
import os
import sys
import traceback
from pathlib import Path
from typing import Any

from . import __version__, actions
from .project import find_project
from .util import ProjectError

DEFAULT_PROTOCOL = "2025-06-18"
SERVER_INSTRUCTIONS = (
    "claude3d recreates the Claude 3D Builds workflow for any agent. "
    "Use claude3d_init to start a project, write or edit model.py with build123d "
    "(PARAMS, COLORS, def build(p) returning named solids), claude3d_build to create a version, "
    "claude3d_render and claude3d_measure to inspect it, claude3d_try / claude3d_stress to test it, "
    "and claude3d_export / claude3d_plan to build it. A live viewer window opens automatically "
    "on the desktop and re-renders after every build. All dimensions are millimeters."
)


def _schema(props: dict[str, Any], required: list[str] | None = None) -> dict[str, Any]:
    return {"type": "object", "properties": props, "required": required or []}


_PROJECT = {"type": "string", "description": "Project folder. Defaults to the server's working directory or the nearest parent with build.json."}
_PROJECT_OPT = {"type": "string", "description": "Project folder (default: nearest build.json from the working directory)."}

TOOLS: list[dict[str, Any]] = [
    {
        "name": "claude3d_init",
        "description": "Start a new 3D build project in a folder. Creates build.json and a starter model.py. Call this before other tools when the folder has no build.json yet.",
        "inputSchema": _schema({
            "name": {"type": "string", "description": "Short project name."},
            "project": {"type": "string", "description": "Folder for the project. Defaults to the server's working directory."},
            "description": {"type": "string"},
            "process": {"type": "string", "enum": ["fdm", "sla", "laser", "wood", "cardboard", "general"]},
            "material": {"type": "string", "description": "Material name such as PLA, PETG, ABS, Plywood, Cardboard."},
            "printer": {"type": "string", "description": "Printer profile name such as generic, bambu-a1-mini, bambu-p1s, prusa-mk4s."},
            "template": {"type": "string", "enum": ["minimal", "hook", "stand", "empty"]},
        }, ["name"]),
    },
    {
        "name": "claude3d_template",
        "description": "Return a starter model.py template that shows the PARAMS / COLORS / build(p) contract.",
        "inputSchema": _schema({"kind": {"type": "string", "enum": ["minimal", "hook", "stand", "empty"]}}),
    },
    {
        "name": "claude3d_build",
        "description": "Run model.py, validate the solids, snapshot a new version, export part STLs, and update build.json. Optionally pass named parameter overrides with set.",
        "inputSchema": _schema({
            "project": _PROJECT_OPT,
            "message": {"type": "string", "description": "Short note for this version."},
            "set": {"type": "object", "description": "Named parameter overrides, e.g. {\"desk_thickness\": 35}."},
        }),
    },
    {
        "name": "claude3d_set",
        "description": "Change one or more named PARAMS values and rebuild as the next version.",
        "inputSchema": _schema({
            "project": _PROJECT_OPT,
            "changes": {"type": "object", "description": "Parameter changes, e.g. {\"width\": 80}."},
            "message": {"type": "string"},
        }, ["changes"]),
    },
    {
        "name": "claude3d_measure",
        "description": "Measure the current version: sizes, volume, mass, validity, watertightness, and optional wall-thickness estimates.",
        "inputSchema": _schema({
            "project": _PROJECT_OPT,
            "thickness": {"type": "boolean", "description": "Also estimate wall thickness by inward ray sampling."},
            "samples": {"type": "integer", "minimum": 100, "maximum": 8000},
        }),
    },
    {
        "name": "claude3d_render",
        "description": "Render shaded preview PNGs (iso, front, right, top). Supports section cuts, exploded views, wireframe, grid and version compare. Look at the PNG when your agent can view images.",
        "inputSchema": _schema({
            "project": _PROJECT_OPT,
            "views": {"type": "string", "description": "Comma list: iso, front, back, right, left, top, bottom, iso-back, iso-left."},
            "section": {"type": "string", "description": "Cut plane such as z=10 or x=5,max."},
            "explode": {"type": "number", "description": "Explode factor, e.g. 1.0 (0 = off)."},
            "grid": {"type": "boolean"},
            "wireframe": {"type": "boolean"},
            "compare": {"type": "integer", "description": "Render a red/green overlay against this older version."},
            "out": {"type": "string", "description": "Output PNG path (relative to project or absolute)."},
            "width": {"type": "integer"}, "height": {"type": "integer"},
        }),
    },
    {
        "name": "claude3d_try",
        "description": "Try-it physics estimates: tip (tipping/sliding under a horizontal push), clearance (gap or overlap between two parts), insert (does a part slide in without jamming). Saves results and a scene PNG.",
        "inputSchema": _schema({
            "project": _PROJECT_OPT,
            "kind": {"type": "string", "enum": ["tip", "clearance", "insert"]},
            "dir": {"type": "string", "description": "Push or move direction: +x, -x, +y, -y, +z, -z."},
            "height": {"type": "number", "description": "Push height above the ground in mm (tip check)."},
            "loads": {"type": "array", "items": {"type": "string"}, "description": "Test loads such as [\"0.35kg\", \"0.45kg\"]."},
            "friction": {"type": "number", "description": "Friction coefficient, default 0.4."},
            "a": {"type": "string", "description": "First part (clearance)."},
            "b": {"type": "string", "description": "Second part (clearance)."},
            "part": {"type": "string", "description": "Moving part (insert)."},
            "into": {"type": "string", "description": "Fixed part (insert)."},
            "distance": {"type": "number", "description": "Travel distance in mm (insert)."},
            "step": {"type": "number"},
            "view": {"type": "string"},
            "render": {"type": "boolean"},
        }, ["kind"]),
    },
    {
        "name": "claude3d_stress",
        "description": "Beam-theory stress estimate for one part: max stress, deflection, peak location, safety factor and estimated failure load, with a heat-map PNG. Unverified estimate; not full FEA.",
        "inputSchema": _schema({
            "project": _PROJECT_OPT,
            "part": {"type": "string"},
            "load": {"type": "string", "description": "Load such as '20N', '2kg' or '1.5kg'."},
            "dir": {"type": "string", "description": "Load direction across the beam axis, e.g. -x, +y, +z."},
            "axis": {"type": "string", "enum": ["x", "y", "z"], "description": "Beam axis (default: longest axis)."},
            "fix": {"type": "string", "enum": ["min", "max"], "description": "Fixed end of the beam axis (default min)."},
            "sustained": {"type": "boolean", "description": "Apply a creep knock-down for long-term loads."},
            "material": {"type": "string", "description": "Override the project material for this test."},
            "target_sf": {"type": "number", "description": "Target safety factor, default 2.0."},
            "slices": {"type": "integer"},
            "modulus_mpa": {"type": "number"},
            "strength_mpa": {"type": "number"},
            "render": {"type": "boolean"},
        }, ["part", "load"]),
    },
    {
        "name": "claude3d_export",
        "description": "Export the current version: stl, 3mf (colors + bed layout), step (B-rep, no history), and for flat parts svg/dxf/pdf cutting templates. Use 'all' for every format.",
        "inputSchema": _schema({
            "project": _PROJECT_OPT,
            "formats": {"type": "string", "description": "Comma list of stl,3mf,step,svg,dxf,pdf or all. Default stl,3mf,step."},
        }),
    },
    {
        "name": "claude3d_versions",
        "description": "List saved versions and show which one is current.",
        "inputSchema": _schema({"project": _PROJECT_OPT}),
    },
    {
        "name": "claude3d_restore",
        "description": "Restore model.py and parameter overrides from an older version and rebuild it as a new current version.",
        "inputSchema": _schema({"project": _PROJECT_OPT, "version": {"type": "integer"}}, ["version"]),
    },
    {
        "name": "claude3d_plan",
        "description": "Write BUILD.md with parts, print plan, estimates, shopping list, steps, check results and limits.",
        "inputSchema": _schema({"project": _PROJECT_OPT}),
    },
    {
        "name": "claude3d_meta",
        "description": "Update non-geometry project fields: steps, shopping_list, notes, description, process, material, printer, print (walls/infill_pct/supports/orientation), colors.",
        "inputSchema": _schema({
            "project": _PROJECT_OPT,
            "changes": {"type": "object"},
        }, ["changes"]),
    },
    {
        "name": "claude3d_info",
        "description": "Show project summary: current version, parts, totals, print estimate, tests and parameters.",
        "inputSchema": _schema({"project": _PROJECT_OPT}),
    },
]


def _root(value: str | None) -> Path:
    return find_project(value if value else os.getcwd())


def _tool_call(name: str, raw: dict[str, Any]) -> Any:
    args = dict(raw or {})

    def opt(key: str, default: Any = None) -> Any:
        v = args.get(key, default)
        return default if v is None else v

    if name == "claude3d_init":
        directory = args.get("project") or os.getcwd()
        return actions.action_init(
            directory, str(args["name"]),
            description=str(opt("description", "")),
            process=str(opt("process", "fdm")),
            material=str(opt("material", "PLA")),
            printer=str(opt("printer", "generic")),
            template=str(opt("template", "minimal")),
            template_explicit="template" in args,
        )
    if name == "claude3d_template":
        return {"kind": opt("kind", "minimal"), "source": actions.action_template(str(opt("kind", "minimal")))}
    project = _root(args.get("project"))
    if name == "claude3d_build":
        return actions.action_build(project, message=str(opt("message", "")), params=opt("set"))
    if name == "claude3d_set":
        return actions.action_set(project, dict(opt("changes", {})), message=opt("message"))
    if name == "claude3d_measure":
        return actions.action_measure(project, thickness=bool(opt("thickness", False)), samples=int(opt("samples", 1200)))
    if name == "claude3d_render":
        return actions.action_render(
            project, views=opt("views"), section=opt("section"), explode=float(opt("explode", 0.0)),
            grid=bool(opt("grid", False)), wireframe=bool(opt("wireframe", False)),
            compare=opt("compare"), out=opt("out"), width=int(opt("width", 860)), height=int(opt("height", 660)),
        )
    if name == "claude3d_try":
        kind = str(args.get("kind", ""))
        params: dict[str, Any] = {}
        for key in ("dir", "height", "friction", "a", "b", "part", "into", "distance", "step", "view"):
            if args.get(key) is not None:
                params[key] = args[key]
        loads = args.get("loads")
        if isinstance(loads, str):
            loads = [s.strip() for s in loads.split(",") if s.strip()]
        if loads:
            params["loads"] = loads
        return actions.action_try(project, kind, params, do_render=bool(opt("render", True)))
    if name == "claude3d_stress":
        kwargs: dict[str, Any] = {}
        mapping = {
            "dir": "direction", "axis": "axis", "fix": "fix", "sustained": "sustained",
            "material": "material_name", "target_sf": "target_sf", "slices": "n_slices",
            "modulus_mpa": "modulus_mpa", "strength_mpa": "strength_mpa",
        }
        for src, dst in mapping.items():
            if args.get(src) is not None:
                kwargs[dst] = args[src]
        if "sustained" in kwargs:
            kwargs["sustained"] = bool(kwargs["sustained"])
        if "target_sf" in kwargs:
            kwargs["target_sf"] = float(kwargs["target_sf"])
        if "n_slices" in kwargs:
            kwargs["n_slices"] = int(kwargs["n_slices"])
        kwargs["do_render"] = bool(opt("render", True))
        return actions.action_stress(project, str(args["part"]), args["load"], **kwargs)
    if name == "claude3d_export":
        return actions.action_export(project, formats=str(opt("formats", "stl,3mf,step")))
    if name == "claude3d_versions":
        return actions.action_versions(project)
    if name == "claude3d_restore":
        return actions.action_restore(project, int(args["version"]))
    if name == "claude3d_plan":
        return actions.action_plan(project)
    if name == "claude3d_meta":
        return actions.action_set_meta(project, dict(opt("changes", {})))
    if name == "claude3d_info":
        return actions.action_info(project)
    raise ProjectError(f"Unknown tool: {name}")


def _handle(message: dict[str, Any]) -> dict[str, Any] | None:
    method = message.get("method")
    msg_id = message.get("id")
    is_notification = "id" not in message
    if method == "initialize":
        params = message.get("params") or {}
        version = params.get("protocolVersion") or DEFAULT_PROTOCOL
        result = {
            "protocolVersion": version,
            "capabilities": {"tools": {"listChanged": False}},
            "serverInfo": {"name": "claude3d", "version": __version__},
            "instructions": SERVER_INSTRUCTIONS,
        }
    elif method == "ping":
        result = {}
    elif method == "tools/list":
        result = {"tools": TOOLS}
    elif method == "tools/call":
        params = message.get("params") or {}
        name = params.get("name", "")
        try:
            with contextlib.redirect_stdout(io.StringIO()):
                payload = _tool_call(name, params.get("arguments") or {})
            text = json.dumps(payload, ensure_ascii=False, indent=2)
            result = {"content": [{"type": "text", "text": text}], "isError": False}
        except ProjectError as exc:
            result = {"content": [{"type": "text", "text": f"Error: {exc}"}], "isError": True}
        except Exception as exc:  # keep the server alive on unexpected failures
            detail = traceback.format_exc(limit=3)
            result = {"content": [{"type": "text", "text": f"Error: {type(exc).__name__}: {exc}\n{detail}"}], "isError": True}
    elif method in ("notifications/initialized", "notifications/cancelled", "notifications/progress"):
        return None
    elif method in ("resources/list", "prompts/list"):
        result = {"resources": []} if method == "resources/list" else {"prompts": []}
    else:
        if is_notification:
            return None
        return {"jsonrpc": "2.0", "id": msg_id, "error": {"code": -32601, "message": f"Method not found: {method}"}}
    if is_notification:
        return None
    return {"jsonrpc": "2.0", "id": msg_id, "result": result}


def serve(stdin: Any = None, stdout: Any = None) -> None:
    """Run the MCP stdio loop until stdin closes."""
    src = stdin or sys.stdin
    dst = stdout or sys.stdout
    for line in src:
        line = line.strip()
        if not line:
            continue
        try:
            message = json.loads(line)
        except json.JSONDecodeError:
            if dst is sys.stdout:
                sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": None, "error": {"code": -32700, "message": "Parse error"}}) + "\n")
                sys.stdout.flush()
            continue
        if not isinstance(message, dict):
            continue
        try:
            response = _handle(message)
        except Exception as exc:  # last-resort guard
            response = {"jsonrpc": "2.0", "id": message.get("id"), "error": {"code": -32603, "message": str(exc)}}
        if response is not None:
            dst.write(json.dumps(response, ensure_ascii=False) + "\n")
            dst.flush()


if __name__ == "__main__":  # pragma: no cover
    serve()
