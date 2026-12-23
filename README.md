# Claude 3D Builds — open plugin for any agent

**Design it. Try it. Build it.**

A clean-room, agent-agnostic reimplementation of the Claude 3D Builds workflow.
It gives any coding agent a full 3D design loop: parametric CAD written in Rhai,
rendered previews it can look at, physics and stress estimates, version history,
and STL / 3MF / STEP and cutting-template exports.

This is the native **Rust 2.0** version. It builds to one binary with no Python
runtime and no CAD library install.

> Not affiliated with, endorsed by, or connected to Anthropic. "Claude" is a
> trademark of Anthropic. This project only reimplements the published workflow
> in the open, using its own geometry code. See
> [docs/REVERSE-ENGINEERING.md](docs/REVERSE-ENGINEERING.md).

## What you get

| Stage | What the agent can do |
|---|---|
| **Design it** | Start a project with a process, material and printer profile. Write `model.rhai` with an embedded [Rhai](https://rhai.rs) script: `params`, `colors`, and `fn build(p)` returning solids. Fastener helpers: `screw_hole`, `screw_boss`, `heat_set_insert`, `snap_hook` and `screw_clearance_diameter`. Import `.stl` and `.3mf` meshes with `claude3d import FILE` or `import_stl` / `import_3mf` / `import_3mf_parts`, then edit with `scale`, `rotate` / `rotate_x/y/z`, `translate`, `bounds` and booleans. Change sizes by name; every build is a new version. |
| **Try it** | Render sheets (iso, front, right, top, section cuts, exploded views, version compare, wireframe). Measure size, volume, mass, validity, watertightness, wall thickness. Print check with printer profiles (bed fit, thin walls, overhangs). Tipping / sliding, clearance / overlap, and slide-in jam checks. Beam-theory stress with heat map, deflection, safety factor and failure load. |
| **Build it** | STL (per part + combined), 3MF (colors, bed layout, print metadata), STEP (analytic planar faces and cylinders with editable sketches, faceted fallback, names and colors), 1:1 SVG/DXF outlines and A4 PDF templates for flat parts, rough print estimate, `BUILD.md` with shopping list, steps and check results. |
| **Live viewer** | A viewer window opens automatically while you work and re-renders after every build, parameter change, restore or render. Drag to rotate, scroll to zoom, switch views, grid, wireframe, section cut, explode, compare the previous version, and click a part to read its name and size. |

It ships in four forms at once:

1. **A skill** (`SKILL.md`, Agent Skills format) that teaches an agent the workflow. Works in Claude Code, Codex, Cursor, Gemini CLI, OpenCode, and any agent that reads skill files.
2. **An MCP server** (`claude3d mcp`) with 16 tools over stdio JSON-RPC.
3. **A CLI** (`claude3d init|import|build|set|render|measure|try|stress|export|plan|...`).
4. **A Rust library** (crate `claude3d`: `actions`, `project`, `render`, `physics`, `stress`, `export`, `viewer`, ...).

## Quick start

Requires Rust 1.85+ (tested with rustc 1.100.1).

```bash
git clone git@github.com:firebear732-lang/claude-3d-builds.git && cd claude-3d-builds
cargo build --release
export PATH="$PWD/target/release:$PATH"
```

Then build the included example (a clamp-style headphone hook):

```bash
claude3d init "Desk hook" --template hook --process fdm --material PLA --printer bambu-a1-mini -d "Clamp hook for a 28 mm desk"
claude3d build
claude3d render                       # out/views_v1.png
claude3d measure --thickness
claude3d set arm=70 -m "longer arm"   # v2
claude3d try tip --dir +x --height 55 --loads 0.35kg,0.45kg
claude3d stress --part body --load 10N --dir -y --axis z
claude3d export --format all
claude3d plan                         # BUILD.md
```

Or try the scripted walkthrough: `scripts/demo.sh`.

## Import STL and 3MF models

Start a project, then import a mesh and edit it as a normal parametric project:

```bash
claude3d init "Bracket" --template empty
claude3d import ~/Models/bracket.stl          # copies to imports/bracket.stl, writes model.rhai, builds v1
claude3d set scale_x=1.2                      # builds v2
claude3d build -m "edits"                     # after editing model.rhai
```

`import` copies the file into `imports/`, writes `model.rhai` with editable params
(`scale_x`, `scale_y`, `scale_z`, `rotation_z`, `offset_x`, `offset_y`, `offset_z`)
and builds v1. A multi-part 3MF file gives one part per object. `--force` replaces an
existing `model.rhai`; without it, an edited project is left alone.

In `model.rhai`:

- `import_stl("imports/part.stl")` returns a Shape. `import_3mf(path)` returns all parts
  combined; `import_3mf_parts(path)` returns a map of `name -> Shape`.
- `scale(s, sx, sy, sz)` or `scale(s, factor)` scales about the origin.
- `rotate(s, "x"|"y"|"z", degrees)` and `rotate_x/y/z(s, degrees)` rotate about an axis.
- `translate(s, x, y, z)` moves a shape. `bounds(s)` returns `#{min:[x,y,z], max:[x,y,z], size:[x,y,z]}`.
- Booleans (`+`, `-`, `*`, `union`, `cut`, `intersect`) and the fastener helpers work on
  imported meshes, so you can add holes, bosses and cut the mesh into new parts.

3MF import handles millimeter, centimeter, inch, foot, meter and micron units, build and
component transforms, nested components, and external production `.model` parts.

## Live viewer

On a desktop machine, the tool opens a viewer window automatically the first time you use it on a project. It shows the current 3D model and re-renders by itself when a build creates a new version: `claude3d build`, `claude3d set`, `claude3d restore`, or an edit passed through an agent's MCP tool call.

- Drag in the window to rotate; scroll to zoom. Use the buttons for standard views; toggle Grid and Wireframe; Reset returns to the iso view.
- Keys: `X` section cut, `Z` section axis, `[` / `]` section offset, `E` explode, `C` compare with the previous version (red = old, green = new), `1`–`4` standard views. Click a part to select it and read its name and size.
- Viewer state (view, angles, section, explode, compare) is saved in `out/viewer.json`.
- Close the window at any time. The next tool call opens it again.
- `claude3d viewer` opens it by hand (`--view front`, `--wireframe`, `--grid`).
- Headless machines skip it automatically. Set `CLAUDE3D_NO_VIEWER=1` to turn it off everywhere.
- If you edit `model.rhai` without building, the window shows a hint until the next `claude3d build`.

## Examples

Ready-to-build projects are in `examples/`:

- `examples/hook` — clamp-on headphone hook (FDM, PLA).
- `examples/stand` — phone stand (FDM, PETG).
- `examples/laser-organizer` — slot-together desk organizer cut from 3 mm plywood; exports 1:1 SVG/DXF outlines and an A4 PDF template.

Copy one, then build and export it:

```bash
cp -r examples/laser-organizer my-organizer && cd my-organizer
claude3d build
claude3d export --format all
```

## Install in your agent

### Claude Code (plugin)

```text
/plugin marketplace add firebear732-lang/claude-3d-builds
/plugin install claude-3d-builds@claude-3d-builds
```

The plugin loads the skill and starts the MCP server through `bin/claude3d-mcp`.
That launcher uses an installed `claude3d`, a local `target/release/claude3d`, a
local debug build, or `cargo run` from the repository.

### Any Agent Skills agent (Codex, Cursor, Gemini CLI, OpenCode, ...)

```bash
npx skills add firebear732-lang/claude-3d-builds --skill claude-3d-builds
```

Or copy `skills/claude-3d-builds/` into your agent's skills folder, or simply point
the agent at `SKILL.md`. The CLI must be installed (`cargo install --path .` from a clone,
or put the release binary on PATH).

### Any MCP agent

Add this to your MCP config (Claude Desktop, Cursor, Windsurf, Codex, ...):

```json
{
  "mcpServers": {
    "claude3d": {
      "command": "claude3d",
      "args": ["mcp"]
    }
  }
}
```

If the CLI is not on PATH, use the full path to the release binary.
If the MCP server is launched from the folder of your project, tools use it by default;
otherwise pass `project` (or set the working directory there).

## CLI reference

| Command | Purpose |
|---|---|
| `init NAME` | Create `build.json` + starter `model.rhai` (`--template minimal\|hook\|stand\|empty`, `--process`, `--material`, `--printer`, `--bed X Y Z`, `--nozzle`, `--force`). |
| `build` | Run `model.rhai`, check solids, snapshot `versions/vN/`, export part STLs, update state. `--set key=value`, `-m "note"`. |
| `set key=value ...` | Change named `params` values and rebuild as a new version. |
| `params`, `parts`, `info`, `versions` | Inspect the project and saved versions. |
| `measure` | Size, volume, mass, validity, watertightness, `--thickness` wall estimate. |
| `render` | Multi-view PNG sheet. `--views`, `--section z=12`, `--explode 1`, `--grid`, `--wireframe`, `--compare N`, `--width`, `--height`, `--out FILE`. |
| `try tip` | Static tipping / sliding: `--dir +x`, `--height MM`, `--loads 0.35kg,0.45kg`, `--friction 0.4`. |
| `try clearance` | Gap or overlap between two parts: `--a base --b lid`. |
| `try insert` | Slide one part along a path: `--part lid --into body --dir +z --distance 30`. |
| `stress` | Beam-theory estimate: `--part body --load 20N --dir -x [--axis z] [--fix min\|max] [--sustained] [--material PETG]`. |
| `check` | Print check with a printer profile: `--printer bambu-a1-mini`, `--overhang 45`, `--part NAME`. Reports bed fit, thin walls and overhangs. |
| `export` | `--format stl,3mf,step,svg,dxf,pdf` (or `all`), `--out DIR`. STEP uses analytic faces when the B-rep sidecar is available. |
| `plan` | Write `BUILD.md` (parts, print plan, shopping list, steps, checks, limits). |
| `viewer` | Open the live model window. It refreshes on every build. `--view iso\|front\|right\|top`, `--wireframe`, `--grid`. |
| `meta` | Set `steps`, `shopping_list`, `notes`, `print`, `description`, `material`, `process`, `printer`, `colors`, `material_properties`. |
| `restore N` | Restore an older version's `model.rhai` and overrides, rebuilt as a new version. |
| `catalog` | List materials, printers, processes and templates. |
| `template` | Print a starter model. |
| `mcp` | Run the stdio MCP server. |

Global options on most commands: `-C DIR` (project folder), `--json` (machine-readable output).

## The model file

```rhai
let params = #{
    length: 90.0,
    width: 24.0,
    thick: 6.0,
};
let colors = #{ body: "#4f8ef7" };

fn build(p) {
    let body = box(p.length, p.width, p.thick);
    return #{ body: body };
}
```

- `build(p)` returns a `Shape` (named `part`) or a map `#{name: Shape}`.
- Map values may be `#{ shape: solid, color: "#rrggbb" }`.
- Shapes come from `box`, `cylinder`, `sphere`, `cone`, `rounded_rect_extrude`,
  `extrude_polygon`, `extrude_xz`, `translate`, and `+` (union), `-` (cut),
  `*` (intersect).
- Fastener helpers: `screw_hole(part, x, y, diameter, depth)` (depth 0 = through),
  `screw_boss(outer_d, bore_d, height)` and `screw_boss(part, x, y, outer_d, bore_d, height)`,
  `heat_set_insert(part, x, y, diameter, depth)`, `snap_hook(length, width, thickness, tooth_height)`
  (alias `snap_fit`), and `screw_clearance_diameter(nominal)`.
- Parts are checked for positive volume and a watertight mesh.
- `params` keys are the public API of the model: agents change them with `set`, and
  every snapshot saves `params.json`.
- Old projects with `model.py` get a clear migration error; rewrite the model as
  `model.rhai`.

## Checks: how they work and what they do not do

| Check | Model | Good for | Not for |
|---|---|---|---|
| `try tip` | Rigid-body statics: support convex hull of bottom contact points, centre of mass from mesh volume, `F_tip = W·r/h`, `F_slide = μW`, tipping angle. | "Does my lamp tip when pushed at screen height?" | Dynamic impacts, soft feet, sloped floors. |
| `try clearance` | Overlap volume plus sampled minimum surface distance. | Gaps, overlaps, fit checks between printed parts. | Print tolerance is not included; add 0.2–0.4 mm per side. |
| `try insert` | Moves the part in steps along a straight path and reports the first colliding step. | "Does the lid slide on without hitting a rib?" | Rotation, flexible snap fits, assembly sequence. |
| `check` | Print check against a printer profile: bed fit, minimum wall thickness and overhang angle. | "Will it fit the bed and print without supports?" | Slicer simulation, bridges, warping, strength. |
| `stress` | Cantilever beam theory on cross-sections cut along the beam axis: area, centroid, second moment `I`, extreme fibre `c`; `σ = M·c/I`, `δ = ∫M(L−s)/(EI) ds`; safety factor against material strength (with creep factor for sustained loads). | First-order "is this arm in the right ballpark?" check with a heat map. | Stress concentrations, shear, buckling, layer adhesion, fatigue, joints, nonlinear or multi-part loads. **Not FEA, not verified.** |

Material values (`claude3d catalog`) are typical handbook / datasheet figures for
generic grades, not specific filament or resin brands. Override them per project with
`material_properties` or per test with `--modulus` / `--strength`.

> Stress and try-it results are early estimates. Test real load-bearing and
> safety-critical parts before you trust a load.

## Exports

| Format | Contents | Notes |
|---|---|---|
| STL | `out/stl/<part>.stl` and `<name>_all.stl` | Shape only; no units, no colors. |
| 3MF | `out/3mf/<name>.3mf` | Multi-object 3MF core spec with per-part colors, shelf-packed bed layout, and print metadata in `Metadata/claude3d.json`. Print settings are hints, not slicer projects. |
| STEP | `out/step/<part>.step` and `<name>.step` | Analytic planar faces and cylinders when the B-rep sidecar rebuilds cleanly (editable sketches in CAD tools); faceted mesh fallback otherwise. Names and colors included. No feature history. |
| SVG / DXF | `out/templates/<name>_outlines.svg/.dxf` | 1:1 outlines of flat XY parts with holes. |
| PDF | `out/templates/<name>_templates.pdf` | A4 pages with 50 mm check bar, for paper or cardboard templates. |
| JSON | `out/print.json` | Material, printer, print settings, rough estimate, file notes. |

Templates only include parts that are flat along Z (thickness ≤ 0.5 × the smaller
XY size). Other parts are skipped with a warning.

## Repository layout

```
.claude-plugin/plugin.json     Claude Code plugin manifest
.claude-plugin/marketplace.json
.mcp.json                      MCP server config for the plugin
bin/claude3d-mcp               launcher: installed CLI, local builds, or cargo run
skills/claude-3d-builds/SKILL.md   skill for Agent Skills agents (copy of SKILL.md)
SKILL.md                       same skill at the repo root
Cargo.toml                     crate claude-3d-builds, binary + library claude3d
src/
  lib.rs       module list
  main.rs      binary entry
  cli.rs       clap CLI
  mcp.rs       stdio JSON-RPC MCP server
  project.rs   state, model snapshots, meshes, build/set/restore
  model.rs     Rhai engine and model contract
  mesh.rs      mesh primitives, CSG, validation
  templates.rs starter models
  materials.rs materials, printers, print estimate
  measure.rs   sizes + wall thickness
  render.rs    software rasterizer (pure Rust, PNG output)
  physics.rs   tip / clearance / insert
  stress.rs    beam-theory stress + deflection
  brep.rs      analytic B-rep sidecar and STEP writer
  printcheck.rs printer-profile print check
  export.rs    STL, 3MF, STEP, SVG/DXF/PDF templates, print.json
  plan.rs      BUILD.md
  viewer.rs    live minifb model window + auto-launch
  util.rs      shared helpers
examples/      hook, phone stand, laser-cut desk organizer
scripts/demo.sh
docs/REVERSE-ENGINEERING.md
tests/
```

## Development

```bash
cargo test
cargo build --release
```

## License

MIT. See [LICENSE](LICENSE). Not affiliated with Anthropic.
