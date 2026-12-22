---
name: claude-3d-builds
description: Design, test and build 3D parts with any agent. Recreates the Claude 3D Builds workflow (Design it, Try it, Build it) with parametric build123d models, rendered previews, physics checks, stress estimates, version history, and STL/3MF/STEP plus cutting-template exports. Use when the user asks for a 3D model, a printable part, a CAD design, a design change, or a making plan.
---

# Claude 3D Builds (agent skill)

You are the design partner for a 3D build. Use the `claude3d` tool to move through
three stages, like Claude 3D Builds:

- **Design it**: understand the job, set the size and material, write a parametric model.
- **Try it**: look at renders, measure the part, run physics checks and a stress estimate.
- **Build it**: export printable files and a clear making plan.

All lengths are **millimeters**. All loads are **newtons** or **kilograms**.

## Setup check

Run `claude3d --version` first.

- If it is missing, install it from the repo:
  `uv tool install "git+https://github.com/firebear732-lang/claude-3d-builds"` or
  `pip install "git+https://github.com/firebear732-lang/claude-3d-builds"` (run from a clone: `uv pip install -e .`).
- If `claude3d` is on PATH but the MCP tools are also listed (claude3d_*), you may use
  either the CLI or the MCP tools. They do the same work.

## Project layout

```
my-project/
  model.py        parametric build123d model (you edit this)
  build.json      state: process, material, printer, params, tests, steps, shopping list
  versions/v1/    snapshot: model.py, params.json, meta.json, parts/*.stl
  out/            renders, test images, exports, print.json
  BUILD.md        making plan (written by `claude3d plan`)
```

Keep every file the tool creates. Do not delete `versions/` or `build.json`.

## The model contract

`model.py` must define:

```python
from build123d import *

PARAMS = {"width": 60.0, "height": 20.0, "thick": 6.0}   # named, in mm
COLORS = {"body": "#4f8ef7"}                              # optional hex colors

def build(p):
    part = Box(p["width"], p["height"], p["thick"])
    return {"body": part}        # name -> solid (a single solid or a dict of solids)
```

Rules:

- `build(p)` returns a `build123d` Shape, or a dict `{part_name: Shape}`.
  A dict entry may also be `{"shape": Shape, "color": "#rrggbb"}`.
- Each part must be one closed solid with positive volume. Fuse touching boxes and
  cylinders so that parts do not split into loose solids.
- Use `PARAMS` for every size the user may want to change. Use `set` to change
  them, not hand edits to numbers inside `build(p)`.
- Use `COLORS` for part colors. The user can override colors in `build.json`.
- Keep the model deterministic and fast. No file or network reads in `model.py`.

## Workflow

### 1. Design it

1. Find out: what is it, how big, what material and process, what printer or sheet
   material, how it will be loaded, and what "done" means. If the user gave no
   material, pick a sensible default (PLA for FDM, plywood for laser, cardboard
   for paper) and say so.
2. Start a project in an empty folder (or use an existing `build.json`):

   ```
   claude3d init "Desk hook" -d "Clamp-style hook for a 28 mm desk" --process fdm --material PLA --printer bambu-a1-mini --template hook
   ```

   Templates: `minimal` (plate), `hook` (clamp headphone hook), `stand` (phone stand),
   `empty` (blank starter). Use `claude3d template --kind hook` to print one.
3. Edit `model.py` (or write it from scratch) and list the key parameters in `PARAMS`.
4. Build: `claude3d build -m "first version"`.

### 2. Look and iterate

- `claude3d render` writes `out/views_vN.png` (iso, front, right, top). **Open the image**
  when your agent can view images. Use `--views`, `--section z=12`, `--explode 1`,
  `--grid`, `--wireframe`, and `--compare VERSION` (red = old, green = new).
- On a desktop, a live viewer window opens automatically and re-renders after every
  build, `set` or `restore`. Do not wait for it or try to control it; it does not block
  commands. Set `CLAUDE3D_NO_VIEWER=1` to turn it off.
- `claude3d measure --thickness` reports size, mass, validity, watertightness and
  wall-thickness percentiles. Look for thin walls (below about 0.8 mm) and invalid solids.
- Change a named size with `claude3d set width=70 -m "wider"` (or `claude3d build --set width=70`).
- Change geometry or logic by editing `model.py`, then `claude3d build -m "why"`.
- Each build is a new version. `claude3d versions` lists them; `claude3d restore N`
  brings an older model back as a new version. Earlier checks become stale after a rebuild:
  run the important ones again on the current version.

### 3. Try it

Run the check that matches the real question:

| Question | Command |
|---|---|
| Does it tip or slide when pushed? | `claude3d try tip --dir +x --height 40 --loads 0.35kg,0.45kg` |
| Do two parts collide or have a gap? | `claude3d try clearance --a base --b lid` |
| Does a part slide in without jamming? | `claude3d try insert --part lid --into body --dir +z --distance 30` |
| Will it bend or break under a load? | `claude3d stress --part arm --load 15N --dir -y` |

Read the saved PNG and the numbers. Say what is an estimate and what was tested.
If a check fails, change the model (thicker, shorter, lower centre of mass, more
clearance) and rebuild. Then run the check again.

### 4. Stress estimate (beam theory)

`claude3d stress --part NAME --load 20N [--dir -x] [--axis z] [--fix min|max] [--sustained] [--material PETG]`

- The part is treated as a cantilever beam along the axis you choose (default: longest axis).
  The load must point across that axis (default `-x`; use `+y` or `+z` as needed).
- It reports peak stress (MPa), deflection (mm), peak location, safety factor and an
  estimated failure load, plus a heat-map PNG.
- `--sustained` applies a rough creep knock-down for long-term loads.
- **This is an unverified early estimate, not a full FEA.** It ignores stress
  concentrations, shear, buckling, layer adhesion, fatigue and joints. Never call it
  "verified". Tell the user to test real load-bearing parts.

### 5. Build it

1. `claude3d export --format all` (or `stl,3mf,step`, plus `svg,dxf,pdf` for flat parts).
   - `out/stl/` per-part STL and combined STL.
   - `out/3mf/<name>.3mf` with colors and a bed layout (check bed fit warnings).
   - `out/step/` exact B-rep files. STEP has no feature history; do not promise privacy.
   - `out/templates/` 1:1 SVG/DXF outlines and A4 PDF templates for flat XY parts
     (laser, wood, cardboard). Print at 100% and check the 50 mm bar.
   - `out/print.json` material, printer, settings and estimate.
2. Add making details, then write the plan:

   ```
   claude3d meta print='{"walls": 4, "infill_pct": 30, "supports": "none"}' \
     steps='["Insert the M3 heat-set inserts", "Bolt the clamp to the desk", "Hang the headphones"]' \
     shopping_list='[{"item": "M3 heat-set insert", "qty": 2}, {"item": "M3 x 12 screw", "qty": 2}]'
   claude3d plan
   ```

   `claude3d meta` accepts: `steps`, `shopping_list`, `notes`, `description`, `process`,
   `material`, `printer`, `print`, `colors`, `material_properties`, `name`.
3. Finish with: files, sizes, mass, check results, estimated print time and cost drivers,
   and clear limits (what was not tested).

## CLI cheat sheet

```
claude3d init NAME [-d TEXT] [--process fdm|sla|laser|wood|cardboard|general]
              [--material PLA] [--printer bambu-a1-mini] [--bed X Y Z] [--template hook]
claude3d build [-m TEXT] [--set key=value ...]
claude3d set key=value [key=value ...] [-m TEXT]
claude3d params | parts | info | versions
claude3d measure [--thickness] [--samples N]
claude3d render [--views iso,front,right,top] [--section z=12] [--explode 1] [--compare N]
claude3d viewer [--view iso|front|right|top] [--wireframe] [--grid]
claude3d try tip|clearance|insert [options]
claude3d stress --part NAME --load 20N [--dir -x] [--axis z] [--fix min] [--sustained]
claude3d export [--format all|stl,3mf,step,svg,dxf,pdf] [--out DIR]
claude3d restore N
claude3d plan
claude3d meta key=value ...
claude3d catalog
claude3d mcp
```

Every command accepts `-C <project folder>` and `--json` (where data is returned).
Run `claude3d <command> --help` for details.

## MCP tools

When the claude3d MCP server is connected, the tools are `claude3d_init`,
`claude3d_template`, `claude3d_build`, `claude3d_set`, `claude3d_measure`,
`claude3d_render`, `claude3d_try`, `claude3d_stress`, `claude3d_export`,
`claude3d_versions`, `claude3d_restore`, `claude3d_plan`, `claude3d_meta`, `claude3d_info`.
Each takes an optional `project` folder; by default they use the server's working folder
or the nearest parent with `build.json`. Tool results include file paths under `out/`.
A live viewer window opens automatically on a desktop and re-renders after every build.

## Honesty rules

- Never invent render, test or measurement numbers. Run the command and report what it says.
- Call stress and try-it results **estimates** and name the model (beam theory, static
  rigid-body). They are not verified results and not a full simulation.
- If you did not open a render, do not claim you looked at the part.
- If a tool fails, report the error and the fix you tried.
- 3MF print settings are hints in `Metadata/claude3d.json` and `print.json`; they are not
  slicer-specific project settings.

## Troubleshooting

| Error | Fix |
|---|---|
| `No build.json found` | Run `claude3d init NAME` in the project folder or pass `-C DIR`. |
| `build(params) failed` / `model.py failed to load` | Read the traceback, fix `model.py`, run `claude3d build` again. |
| `not a solid` or `INVALID` | Check boolean operations; fuse touching parts with volume overlap; avoid zero-thickness faces. |
| `Part ... is larger than the bed` | Shrink it, split it, or change the printer/`--bed`. |
| `No flat XY parts` | Templates need flat plates along Z; rotate the design or skip templates. |
| `Load direction runs along the beam axis` | Pick a direction across the axis, e.g. `--dir -x` with `--axis z`. |
| Stale checks | Re-run the check after the rebuild; old checks stay in `build.json` marked stale. |
