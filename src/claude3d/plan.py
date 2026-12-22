"""Generate BUILD.md: parts, print plan, shopping list, steps, checks and limits."""

from __future__ import annotations

from pathlib import Path
from typing import Any

from .materials import PROCESSES, resolve_material
from .project import (
    OUT_DIR,
    current_meta,
    current_version,
    load_state,
    print_estimate_for_state,
    test_is_stale,
)
from .util import fmt, now_iso


def _list_lines(items: list[Any], numbered: bool = False) -> list[str]:
    lines: list[str] = []
    for i, item in enumerate(items or [], start=1):
        prefix = f"{i}." if numbered else "-"
        if isinstance(item, dict):
            if "item" in item:
                text = str(item["item"])
                qty = item.get("qty") or item.get("quantity")
                note = item.get("note")
                if qty:
                    text = f"{qty} x {text}"
                if note:
                    text = f"{text} ({note})"
            elif "step" in item:
                text = str(item["step"])
            else:
                text = ", ".join(f"{k}: {v}" for k, v in item.items())
        else:
            text = str(item)
        lines.append(f"{prefix} {text}")
    return lines


def render_plan(project: Path | str) -> str:
    state = load_state(project)
    root = Path(project)
    v = current_version(state)
    material = resolve_material(state.get("material", "PLA"), state.get("material_properties") or {})
    printer = state.get("printer") or {}
    printing = state.get("print") or {}
    process = state.get("process", "general")
    lines: list[str] = []
    lines.append(f"# Build plan: {state.get('name', 'unnamed')}")
    lines.append("")
    lines.append(f"Version v{v} | Process: {PROCESSES.get(process, process)} | Material: {material.get('name')} | Generated {now_iso()}")
    lines.append("")
    if state.get("description"):
        lines.append(str(state["description"]).strip())
        lines.append("")

    if v < 1:
        lines.append("No build exists yet. Run `claude3d build` first.")
        return "\n".join(lines) + "\n"

    meta = current_meta(root, state)
    totals = meta.get("totals") or {}
    estimate = print_estimate_for_state(state, totals)

    lines.append("## Parts")
    lines.append("")
    lines.append("| Part | Size X x Y x Z (mm) | Volume (cm^3) | Solid mass (g) | Color |")
    lines.append("|---|---|---|---|---|")
    for p in meta.get("parts", []):
        size = p.get("bbox_mm") or [0, 0, 0]
        lines.append(
            f"| {p['name']} | {fmt(size[0], 1)} x {fmt(size[1], 1)} x {fmt(size[2], 1)} | "
            f"{fmt(float(p.get('volume_mm3', 0)) / 1000.0, 1)} | {fmt(p.get('mass_g', 0), 1)} | `{p.get('color')}` |"
        )
    lines.append("")
    lines.append(
        f"Total solid volume {fmt(float(totals.get('volume_mm3', 0)) / 1000.0, 1)} cm^3, "
        f"solid mass {fmt(totals.get('mass_g', 0), 1)} g, overall size {fmt(totals.get('bbox_mm', [0, 0, 0])[0], 1)} x "
        f"{fmt(totals.get('bbox_mm', [0, 0, 0])[1], 1)} x {fmt(totals.get('bbox_mm', [0, 0, 0])[2], 1)} mm."
    )
    lines.append("")

    lines.append("## Print / making plan")
    lines.append("")
    if process in ("fdm", "sla"):
        lines.append(f"- Printer: {printer.get('name', 'generic')} with a {fmt(printer.get('bed_mm', [0, 0, 0])[0], 0)} x {fmt(printer.get('bed_mm', [0, 0, 0])[1], 0)} x {fmt(printer.get('bed_mm', [0, 0, 0])[2], 0)} mm bed and a {fmt(printer.get('nozzle_mm', 0.4), 2)} mm nozzle.")
        lines.append(f"- Material: {material.get('name')} - {material.get('note', '')}")
        lines.append(f"- Walls: {printing.get('walls', 3)} | Infill: {fmt(printing.get('infill_pct', 20), 0)}% | Supports: {printing.get('supports', 'auto')}")
        if printing.get("orientation"):
            lines.append(f"- Orientation: {printing.get('orientation')}")
        lines.append(
            f"- Rough estimate: {fmt(estimate['mass_g'], 1)} g of filament ({fmt(estimate['filament_m'], 2)} m), "
            f"about {fmt(estimate['time_min'], 0)} min. The estimate ignores supports, purge and travel."
        )
    else:
        lines.append(f"- Process: {PROCESSES.get(process, process)}")
        lines.append(f"- Material: {material.get('name')} - {material.get('note', '')}")
        if printing.get("orientation"):
            lines.append(f"- Notes: {printing.get('orientation')}")
        lines.append("- Flat parts can be exported as 1:1 SVG/DXF outlines and A4 PDF templates: `claude3d export --format pdf,svg,dxf`.")
    lines.append("")

    lines.append("## Shopping list")
    lines.append("")
    shop = state.get("shopping_list") or []
    if shop:
        lines.extend(_list_lines(shop))
    else:
        lines.append("No shopping list yet. Add items to `shopping_list` in build.json (or via `claude3d meta shopping_list '[...]'`).")
    lines.append("")

    lines.append("## Steps")
    lines.append("")
    steps = state.get("steps") or []
    if steps:
        lines.extend(_list_lines(steps, numbered=True))
    else:
        lines.append("No steps yet. Add assembly or making steps to `steps` in build.json.")
    lines.append("")

    lines.append("## Checks")
    lines.append("")
    tests = state.get("tests") or []
    if tests:
        lines.append("| Check | Version | Status | Result |")
        lines.append("|---|---|---|---|")
        for t in tests:
            status = "stale (rebuild check)" if test_is_stale(t, state) else "current"
            lines.append(f"| {t.get('name', t.get('kind'))} | v{t.get('version')} | {status} | {str(t.get('summary', '')).replace('|', '/')} |")
    else:
        lines.append("No checks run yet. Run a try-it check (`claude3d try tip`) or a stress estimate (`claude3d stress --part ... --load ...`).")
    lines.append("")
    lines.append("> Stress and tipping results are early estimates. They use beam theory and simple rigid-body statics.")
    lines.append("> They ignore layer adhesion, stress concentrations, creep (except a rough factor), fatigue and real-world misuse.")
    lines.append("> Test real load-bearing and safety-critical parts before you trust a load.")
    lines.append("")

    if state.get("notes"):
        lines.append("## Notes")
        lines.append("")
        lines.append(str(state["notes"]).strip())
        lines.append("")

    lines.append("## Files")
    lines.append("")
    lines.append(f"- Model source: `{Path(project) / 'model.py'}`")
    lines.append(f"- Version snapshot: `versions/v{v}/`")
    out_dir = root / OUT_DIR
    if out_dir.is_dir():
        exported = sorted(p for p in out_dir.rglob("*") if p.is_file() and p.suffix.lower() in (".stl", ".3mf", ".step", ".svg", ".dxf", ".pdf", ".png"))
        for p in exported[:40]:
            lines.append(f"- `{p.relative_to(root)}`")
        if len(exported) > 40:
            lines.append(f"- ... and {len(exported) - 40} more in `{OUT_DIR}/`")
    else:
        lines.append("- No exports yet. Run `claude3d export --format all`.")
    lines.append("")
    return "\n".join(lines)


def write_plan(project: Path | str) -> dict[str, Any]:
    root = Path(project)
    text = render_plan(root)
    target = root / "BUILD.md"
    target.write_text(text, encoding="utf-8")
    return {"path": str(target), "relative": "BUILD.md", "lines": len(text.splitlines())}
