# Reverse-engineering notes: Claude 3D Builds → this plugin

This document records what the public record says about Claude 3D Builds, what we
inferred from it, and how each part is recreated here. It is a clean-room
reimplementation from public documentation and observable product behavior.

- No Anthropic source code, binaries, model weights, prompts, or assets were used.
- This project is not affiliated with, endorsed by, or connected to Anthropic.
- "Claude" is a trademark of Anthropic.

## 1. Public sources

- Claude Help Center, "Claude 3D Builds" — https://support.claude.com/en/articles/19151300
- Anthropic product page, "Claude 3D Builds" — https://claude.com/resources/articles/claude-3d-builds
- Anthropic changelog, "Design 3D parts in Claude" — https://claude.com/changelog/design-3d-parts-in-claude
- Anthropic model announcement (Claude Opus 5.6 and Sonnet 5.6) — https://anthropic.com/claude-opus-5-6-and-sonnet-5-6

## 2. What the public record describes

| Area | Reported behavior |
|---|---|
| Availability | Claude 3D Builds entered beta on December 21, 2026, in the Claude apps for Pro, Max and Ultra plans. It works as an artifact and needs the "Create and edit files" capability enabled. |
| Core loop | Three stages: **Design it**, **Try it**, **Build it**. The user describes the part in chat; Claude designs it, tests it, and turns it into a making plan. |
| How models are made | Claude writes code that defines the part. The code runs in Claude's cloud environment and produces an interactive 3D preview the user can orbit. |
| Design it | Iterative shape changes by conversation: dimensions, features, colors, and whole-part redesigns. |
| Try it | The part is tested before making. A **stress test** shows a colored heat map with a MPa scale, a safety factor, deflection, and an estimated failure load. Stability and fit questions ("does it tip?", "do parts clear?") are part of the try-it stage. Results are described as quick checks, not certified engineering analysis. |
| Build it | The design is prepared for making: printable files and print guidance for 3D printing; cut lists and cutting templates for sheet processes (laser, cardboard, wood). |
| Exports | STL, 3MF and STEP for 3D printing and CAD. Templates for sheet builds. |
| Benchmark | BenchCAD 2.1 Core scores reported at launch: Claude Opus 5.6 — 91.4%, Claude Sonnet 5.6 — 82.0%. |
| Not public | Geometry kernel, physics solver, cloud sandbox, prompt design, internal file formats, API access. |

## 3. Inferences and how they are implemented

The public description defines **behavior**, not implementation. Each row is an
inference from that behavior and the matching piece of this repository.

This version is a native Rust rewrite. An earlier Python prototype used build123d
and OpenCASCADE; the Rust port replaces it with its own mesh CSG kernel and an
embedded Rhai script engine, so the tool is one static binary with no Python
runtime and no CAD library install.

| Observed capability | Inference | Implementation |
|---|---|---|
| The part is defined by code that runs in a sandbox | A text-to-CAD loop: the agent writes parametric code, executes it with a geometry kernel, and inspects the result | `model.rhai` contract (`let params`, `let colors`, `fn build(p)`) evaluated by embedded Rhai in `src/model.rs`, with a pure-Rust mesh CSG kernel in `src/mesh.rs` (box, cylinder, sphere, cone, rounded plate, extruded polygons, union/cut/intersect) |
| Iteration changes the part over time | Each meaningful change is saved, so the user can compare and go back | `versions/vN/` snapshots (`model.rhai`, `params.json`, `meta.json`, `parts/*.stl`); `versions`, `restore`, `--compare` renders |
| Named size changes are cheap | Dimensions live in a parameter block, not hard-coded constants | `params` map + `claude3d set key=value` stores overrides in `build.json` and rebuilds |
| Interactive 3D preview in the app | The agent needs pictures it can inspect without a GUI | Software z-buffer rasterizer in `src/render.rs` (pure Rust, `png` output): iso/front/right/top sheets, section cuts, exploded views, wireframe, version overlay, stress heat map, try-it scene with grid and arrow; live desktop viewer in `src/viewer.rs` (`minifb`) |
| Stress test: heat map, MPa scale, safety factor, deflection, estimated failure load | A linear structural model on the solid plus a color map on the surface | `src/stress.rs`: cross-sections along the beam axis → area, centroid, second moment `I`, extreme fibre `c`; `σ(s) = M(s)·c/I`; `δ = ∫ M(L−s)/(EI) ds`; safety factor against material strength (creep factor for sustained loads); per-slice utilization mapped to the faces in `render_stress` |
| Material-aware results | Material strength, modulus, density, creep are inputs | `src/materials.rs`: PLA, PLA-CF, PETG, PETG-CF, ABS, ASA, TPU, Nylon, Nylon-CF, Resin, Plywood, Wood, MDF, Acrylic, Cardboard, Aluminum, Steel |
| Try-it stability and fit checks | Simple rigid-body statics and collision checks | `src/physics.rs`: tipping/sliding (`F_tip = W·r/h`, `F_slide = μW`, support convex hull, centre of mass), clearance (sampled surface distance), slide-in (stepwise collision along a path) |
| Build guidance for 3D printing | Printer limits, walls, infill, supports, orientation, rough time and material | Printer profiles, print settings in `build.json`, shell+infill estimate in `materials::estimate_print` |
| Build guidance for sheet materials | Flat parts need 1:1 outlines and templates | `src/export.rs`: boundary loops from flat faces → 1:1 SVG paths, DXF (LINE entities) and A4 PDF with a 50 mm check bar |
| STL, 3MF, STEP exports | Standard formats with different trade-offs | STL from the mesh kernel; hand-written 3MF core-spec package with colors, bed layout and metadata; STEP written as a faceted mesh B-rep (no analytic surfaces, no feature history), with names and colors |
| Works as an artifact alongside chat | File-based state that tools can read and write | `build.json`, `model.rhai`, `versions/`, `out/`, `BUILD.md` |
| Usable inside Claude and by other agents | The workflow should not depend on one host | `SKILL.md` (Agent Skills), stdio MCP server (`claude3d mcp`), CLI (`claude3d`), Rust library crate `claude3d` |

## 4. Notes on the stress model

The public screenshots and descriptions show a heat map, an MPa scale, a safety
factor, a deflection value and an estimated failure load. That is consistent with
a linear-elastic structural estimate. We chose the simplest transparent model that
produces all four outputs:

1. Cut the part into ~48 slices perpendicular to the beam axis.
2. For each slice, compute area, centroid, second moment of area and extreme
   fibre distance from the cut polygon loops (holes handled).
3. Cantilever moment `M(s) = F·(L − s)` for a load at the free end.
4. Peak stress `σ = M·c / I`; deflection by virtual work `δ = ∫ M(L−s)/(EI) ds`.
5. Safety factor `allowable / peak stress`; estimated failure load `F·SF`.
6. Heat map: interpolate slice stress along the beam axis; normalize by strength
   (blue = 0, red = strength).

Known limits, stated in the tool output and docs: no stress concentrations, no
shear, no buckling, no layer adhesion, no fatigue, no joints or multi-part load
paths; creep is a single rough knock-down factor; geometry must be roughly
beam-like and the load must be perpendicular to the chosen axis. It is a
screening estimate, not a verified result and not FEA.

## 5. Fidelity matrix

| Capability | Claude 3D Builds (public description) | This plugin |
|---|---|---|
| Parametric design by code | Yes, code runs in Claude's cloud | Yes, Rhai (`model.rhai`) runs locally in the embedded engine |
| Conversational iteration | Yes | Yes, by the host agent; each build makes a version |
| Interactive 3D preview | Yes, in the artifact | Live desktop window (`claude3d viewer`) that orbits, zooms, switches views and refreshes after every build; plus static multi-view PNGs, sections, exploded views and compare for the agent |
| Stress heat map + MPa + safety factor + deflection + failure load | Yes | Yes, beam-theory estimate, labeled unverified |
| Stability / fit checks | Described as part of Try it | Tipping/sliding, clearance, slide-in checks |
| STL / 3MF / STEP | Yes | Yes (3MF includes colors, bed layout, print metadata; STEP is a faceted mesh B-rep with names and colors, not analytic surfaces) |
| Print plan | Yes | Print settings, rough mass/filament/time estimate, `BUILD.md` |
| Sheet templates (laser, cardboard, wood) | Yes | 1:1 SVG/DXF outlines, A4 PDF templates with 50 mm check bar |
| Solver quality | Undisclosed; vendor-reported bench scores | Not benchmarked; beam theory only |
| Cloud sandbox / artifact sync / UI | Yes (proprietary) | No cloud sync; local files, your own agent and a local live viewer window |
| API | None public at launch | Local MCP server and CLI |

## 6. Unknowns

- The real geometry kernel, mesher, and stress solver are not disclosed; we cannot
  claim numerical equivalence with Claude 3D Builds.
- The real prompt and tool design are not disclosed; `SKILL.md` is our own
  instruction set, tuned for honesty and a tight design loop.
- BenchCAD 2.1 Core results apply to Anthropic's system, not to this plugin.
- Details of plan pricing, region availability, artifact limits and UI specifics
  are outside this document and can change; check the public sources above.
