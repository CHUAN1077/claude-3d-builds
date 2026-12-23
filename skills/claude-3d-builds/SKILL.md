---
name: claude-3d-builds
description: Design, test and build 3D parts with any agent. Recreates the Claude 3D Builds workflow (Design it, Try it, Build it) with parametric Rhai models, rendered previews, physics checks, stress estimates, version history, and STL/3MF/STEP plus cutting-template exports. Use when the user asks for a 3D model, a printable part, a CAD design, a design change, or a making plan.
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

- If it is missing, build it from the repo: `cargo build --release`, then put
  `target/release/claude3d` on PATH (or run `cargo install --path .` from a clone).
- If `claude3d` is on PATH but the MCP tools are also listed (claude3d_*), you may use
  either the CLI or the MCP tools. They do the same work.

## Project layout

```
my-project/
  model.rhai      parametric Rhai model (you edit this)
  build.json      state: process, material, printer, params, tests, steps, shopping list
  versions/v1/    snapshot: model.rhai, params.json, meta.json, parts/*.stl
  out/            renders, test images, exports, print.json
  BUILD.md        making plan (written by `claude3d plan`)
```

Keep every file the tool creates. Do not delete `versions/` or `build.json`.

## The model contract

`model.rhai` is a Rhai script. It must define `params`, optional `colors`, and `fn build(p)`:

```rhai
let params = #{
    width: 60.0,
    height: 20.0,
    thick: 6.0,
};                                   // named, in mm
let colors = #{ body: "#4f8ef7" };   // optional hex colors

fn build(p) {
    let part = box(p.width, p.height, p.thick);
    return #{ body: part };          // name -> solid (a single solid or a map of solids)
}
```

Rules:

- `build(p)` returns a `Shape`, or a map `#{part_name: Shape}`.
  A map entry may also be `#{ shape: Shape, color: "#rrggbb" }`.
- Shapes come from `box(w, d, h)`, `cylinder(r, h)`, `sphere(r)`, `cone(r1, r2, h)`,
  `rounded_rect_extrude(w, d, r, h)`, `extrude_polygon(points, h)`,
  `extrude_xz(points, width)`, and `translate(shape, x, y, z)`.
- Import meshes with `import_stl(path)`, `import_3mf(path)` (all parts combined) or
  `import_3mf_parts(path)` (map of `name -> Shape`). Paths are relative to the project
  folder or absolute.
- Edit shapes with `scale(shape, sx, sy, sz)` or `scale(shape, factor)` (about the origin),
  `rotate(shape, "x"|"y"|"z", degrees)`, `rotate_x/y/z(shape, degrees)`, and
  `bounds(shape)`, which returns `#{min:[x,y,z], max:[x,y,z], size:[x,y,z]}`.
- Use `+` to union, `-` to cut, `*` to intersect. Fuse touching shapes so each part
  is one closed solid with positive volume.
- Use `params` for every size the user may want to change. Use `set` to change
  them, not hand edits to numbers inside `build(p)`.
- Use `colors` for part colors. The user can override colors in `build.json`.
- Keep the model deterministic and fast. No network reads. Read project files only
  through `import_stl` / `import_3mf` / `import_3mf_parts`.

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
   To start from an existing mesh, run `claude3d import FILE.stl` or `claude3d import FILE.3mf`.
   It copies the file into `imports/`, writes `model.rhai` with editable params
   (`scale_x`, `scale_y`, `scale_z`, `rotation_z`, `offset_x`, `offset_y`, `offset_z`)
   and builds v1. Multi-part 3MF files give one part per object. Use `--force` to
   replace an existing `model.rhai`; an edited project is not overwritten without it.
3. Edit `model.rhai` (or write it from scratch) and list the key parameters in `params`.
4. Build: `claude3d build -m "first version"`.

### 2. Look and iterate

- `claude3d render` writes `out/views_vN.png` (iso, front, right, top). **Open the image**
  when your agent can view images. Use `--views`, `--section z=12`, `--explode 1`,
  `--grid`, `--wireframe`, and `--compare VERSION` (red = old, green = new).
- On a desktop, a live viewer window opens automatically and re-renders after every
  build, `set` or `restore`. Do not wait for it or try to control it; it does not block
  commands. Keys: `X` section cut, `Z` axis, `[`/`]` offset, `E` explode, `C` compare
  with the previous version, click to select a part. Set `CLAUDE3D_NO_VIEWER=1` to turn it off.
- `claude3d measure --thickness` reports size, mass, validity, watertightness and
  wall-thickness percentiles. Look for thin walls (below about 0.8 mm) and invalid solids.
- Change a named size with `claude3d set width=70 -m "wider"` (or `claude3d build --set width=70`).
- Change geometry or logic by editing `model.rhai`, then `claude3d build -m "why"`.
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
| Does it fit the bed, or have thin walls / overhangs? | `claude3d check --printer bambu-a1-mini --overhang 45` |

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
   - `out/step/` STEP files use analytic planar faces and cylinders when the B-rep
     sidecar rebuilds cleanly (editable sketches in CAD tools), with a faceted mesh
     fallback; names and colors are included, but there is no feature history.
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
claude3d import FILE.stl|FILE.3mf [--force]
claude3d build [-m TEXT] [--set key=value ...]
claude3d set key=value [key=value ...] [-m TEXT]
claude3d params | parts | info | versions
claude3d measure [--thickness] [--samples N]
claude3d render [--views iso,front,right,top] [--section z=12] [--explode 1] [--compare N]
claude3d viewer [--view iso|front|right|top] [--wireframe] [--grid]
claude3d try tip|clearance|insert [options]
claude3d check [--printer NAME] [--overhang 45] [--part NAME]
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
`claude3d_template`, `claude3d_import`, `claude3d_build`, `claude3d_set`, `claude3d_measure`,
`claude3d_render`, `claude3d_try`, `claude3d_stress`, `claude3d_export`,
`claude3d_check`, `claude3d_versions`, `claude3d_restore`, `claude3d_plan`, `claude3d_meta`, `claude3d_info`.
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
  slicer-specific project settings. STEP files use analytic faces when available and a
  faceted mesh fallback otherwise; they carry no feature history.

## Troubleshooting

| Error | Fix |
|---|---|
| `No build.json found` | Run `claude3d init NAME` in the project folder or pass `-C DIR`. |
| `build(p) failed` / `model.rhai failed to load` | Read the Rhai error, fix `model.rhai`, run `claude3d build` again. |
| `model.py` migration error | Old Python model. Rewrite it as `model.rhai` (`let params`, `let colors`, `fn build(p)`). |
| `not a solid` or `INVALID` | Check boolean operations; fuse touching parts with volume overlap; avoid zero-thickness faces. |
| `Part ... is larger than the bed` | Shrink it, split it, or change the printer/`--bed`. |
| `No flat XY parts` | Templates need flat plates along Z; rotate the design or skip templates. |
| `Load direction runs along the beam axis` | Pick a direction across the axis, e.g. `--dir -x` with `--axis z`. |
| Stale checks | Re-run the check after the rebuild; old checks stay in `build.json` marked stale. |
