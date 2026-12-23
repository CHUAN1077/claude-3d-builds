//! Command line interface for claude3d.

use crate::actions;
use crate::mcp;
use crate::materials::{MATERIALS, PRINTERS, PROCESSES};
use crate::measure::format_measure_text;
use crate::printcheck::format_check_text;
use crate::project::{
    current_version, find_project, load_state, model_defaults, version_meta,
};
use crate::render::view_names;
use crate::templates::{get_template, TEMPLATE_NAMES};
use crate::util::{
    err, fmt, fmt_size, fmt_value, parse_assignments, pretty, ProjectError, Result,
};
use crate::viewer::run_viewer;
use clap::{Args, Parser, Subcommand};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(
    name = "claude3d",
    version = "2.0.0",
    about = "Claude 3D Builds style workflow for any agent: design, try, and build 3D parts with code."
)]
struct Cli {
    #[arg(
        short = 'C',
        long = "project",
        global = true,
        help = "Project folder (default: nearest build.json from the current folder, or $CLAUDE3D_PROJECT)."
    )]
    project: Option<String>,
    #[arg(long = "json", global = true, help = "Print machine-readable JSON.")]
    json: bool,
    #[command(subcommand)]
    command: Cmd,
}

fn parse_process(s: &str) -> std::result::Result<String, String> {
    if PROCESSES.iter().any(|(k, _)| *k == s) {
        Ok(s.to_string())
    } else {
        let names: Vec<&str> = PROCESSES.iter().map(|(k, _)| *k).collect();
        Err(format!("possible values: {}", names.join(", ")))
    }
}

fn parse_template(s: &str) -> std::result::Result<String, String> {
    if TEMPLATE_NAMES.contains(&s) {
        Ok(s.to_string())
    } else {
        Err(format!("possible values: {}", TEMPLATE_NAMES.join(", ")))
    }
}

fn parse_axis(s: &str) -> std::result::Result<String, String> {
    match s {
        "x" | "y" | "z" => Ok(s.to_string()),
        _ => Err("possible values: x, y, z".to_string()),
    }
}

fn parse_fix(s: &str) -> std::result::Result<String, String> {
    match s {
        "min" | "max" => Ok(s.to_string()),
        _ => Err("possible values: min, max".to_string()),
    }
}

fn parse_view_name(s: &str) -> std::result::Result<String, String> {
    if view_names().iter().any(|v| *v == s) {
        Ok(s.to_string())
    } else {
        Err(format!("possible values: {}", view_names().join(", ")))
    }
}

fn parse_try_kind(s: &str) -> std::result::Result<String, String> {
    match s {
        "tip" | "clearance" | "insert" => Ok(s.to_string()),
        _ => Err("possible values: tip, clearance, insert".to_string()),
    }
}

#[derive(Args)]
struct InitArgs {
    name: String,
    #[arg(short = 'd', long = "description", default_value = "")]
    description: String,
    #[arg(long = "process", default_value = "fdm", value_parser = parse_process)]
    process: String,
    #[arg(long = "material", default_value = "PLA")]
    material: String,
    #[arg(long = "printer", default_value = "generic")]
    printer: String,
    #[arg(long = "bed", num_args = 3, value_names = ["X", "Y", "Z"])]
    bed: Option<Vec<f64>>,
    #[arg(long = "nozzle")]
    nozzle: Option<f64>,
    #[arg(long = "template", value_parser = parse_template)]
    template: Option<String>,
    #[arg(long = "force", help = "Reset build.json, versions and checks.")]
    force: bool,
}

#[derive(Args)]
struct ImportArgs {
    #[arg(help = "STL or 3MF file to import.")]
    file: String,
    #[arg(long = "force", help = "Replace an existing model.rhai.")]
    force: bool,
}

#[derive(Args)]
struct BuildArgs {
    #[arg(short = 'm', long = "message", default_value = "")]
    message: String,
    #[arg(long = "set", value_name = "KEY=VALUE", help = "Parameter override (repeatable).")]
    set: Vec<String>,
}

#[derive(Args)]
struct SetArgs {
    #[arg(required = true, value_name = "KEY=VALUE")]
    changes: Vec<String>,
    #[arg(short = 'm', long = "message")]
    message: Option<String>,
}

#[derive(Args)]
struct PartsArgs {
    #[arg(long = "version")]
    version: Option<i64>,
}

#[derive(Args)]
struct MeasureArgs {
    #[arg(long = "thickness", help = "Estimate wall thickness by ray sampling.")]
    thickness: bool,
    #[arg(long = "samples", default_value_t = 1200)]
    samples: usize,
}

#[derive(Args)]
struct CheckArgs {
    #[arg(long = "printer", help = "Printer profile to check against (default: project printer).")]
    printer: Option<String>,
    #[arg(long = "overhang", default_value_t = 45.0, help = "Overhang angle limit in degrees.")]
    overhang: f64,
    #[arg(long = "part", help = "Check only this part.")]
    part: Option<String>,
}

#[derive(Args)]
struct RenderArgs {
    #[arg(
        long = "views",
        short = 'v',
        help = "Comma list: iso,front,back,right,left,top,bottom,iso-back,iso-left"
    )]
    views: Option<String>,
    #[arg(long = "out", short = 'o')]
    out: Option<String>,
    #[arg(long = "section", help = "Cut plane, e.g. z=12 or x=5,max")]
    section: Option<String>,
    #[arg(long = "explode", default_value_t = 0.0)]
    explode: f64,
    #[arg(long = "grid")]
    grid: bool,
    #[arg(long = "wireframe")]
    wireframe: bool,
    #[arg(
        long = "compare",
        value_name = "VERSION",
        help = "Overlay against an older version (red old, green new)."
    )]
    compare: Option<i64>,
    #[arg(long = "width", default_value_t = 860)]
    width: usize,
    #[arg(long = "height", default_value_t = 660)]
    height: usize,
}

#[derive(Args)]
struct TryArgs {
    #[arg(value_parser = parse_try_kind)]
    kind: String,
    #[arg(long = "dir", value_name = "DIR", help = "Push or move direction, e.g. +x or -y")]
    dir: Option<String>,
    #[arg(long = "height", help = "Push height above the ground in mm (tip).")]
    height: Option<f64>,
    #[arg(long = "loads", help = "Comma list of test loads, e.g. 0.35kg,0.45kg (tip).")]
    loads: Option<String>,
    #[arg(long = "friction", default_value_t = 0.4)]
    friction: f64,
    #[arg(long = "a", help = "First part (clearance).")]
    a: Option<String>,
    #[arg(long = "b", help = "Second part (clearance).")]
    b: Option<String>,
    #[arg(long = "part", help = "Moving part (insert).")]
    part: Option<String>,
    #[arg(long = "into", help = "Fixed part (insert).")]
    into: Option<String>,
    #[arg(long = "distance", default_value_t = 30.0, help = "Travel distance in mm (insert).")]
    distance: f64,
    #[arg(long = "step")]
    step: Option<f64>,
    #[arg(long = "view", default_value = "iso")]
    view: String,
    #[arg(long = "no-render")]
    no_render: bool,
}

#[derive(Args)]
struct StressArgs {
    #[arg(long = "part", required = true)]
    part: String,
    #[arg(long = "load", required = true, help = "Load, e.g. 20N or 2kg.")]
    load: String,
    #[arg(long = "dir", default_value = "-x", allow_hyphen_values = true, help = "Load direction across the beam axis.")]
    dir: String,
    #[arg(long = "axis", value_parser = parse_axis, help = "Beam axis (default: longest).")]
    axis: Option<String>,
    #[arg(long = "fix", default_value = "min", value_parser = parse_fix, help = "Fixed end of the beam axis.")]
    fix: String,
    #[arg(long = "sustained", help = "Apply a creep knock-down for long-term loads.")]
    sustained: bool,
    #[arg(long = "material")]
    material: Option<String>,
    #[arg(long = "slices", default_value_t = 48)]
    slices: i64,
    #[arg(long = "target-sf", default_value_t = 2.0)]
    target_sf: f64,
    #[arg(long = "modulus", help = "Young's modulus override in MPa.")]
    modulus: Option<f64>,
    #[arg(long = "strength", help = "Strength override in MPa.")]
    strength: Option<f64>,
    #[arg(long = "no-render")]
    no_render: bool,
}

#[derive(Args)]
struct ExportArgs {
    #[arg(long = "format", short = 'f', default_value = "stl,3mf,step", help = "Comma list of stl,3mf,step,svg,dxf,pdf or all.")]
    format: String,
    #[arg(long = "out", short = 'o')]
    out: Option<String>,
}

#[derive(Args)]
struct RestoreArgs {
    version: i64,
}

#[derive(Args)]
struct MetaArgs {
    #[arg(required = true, value_name = "KEY=VALUE")]
    changes: Vec<String>,
}

#[derive(Args)]
struct TemplateArgs {
    #[arg(long = "kind", default_value = "minimal", value_parser = parse_template)]
    kind: String,
}

#[derive(Args)]
struct ViewerArgs {
    #[arg(long = "view", value_parser = parse_view_name, help = "Start in this standard view.")]
    view: Option<String>,
    #[arg(long = "wireframe", help = "Start with the wireframe overlay.")]
    wireframe: bool,
    #[arg(long = "grid", help = "Start with the floor grid.")]
    grid: bool,
}

#[derive(Subcommand)]
enum Cmd {
    #[command(about = "Start a new project in this folder.")]
    Init(InitArgs),
    #[command(about = "Import an STL or 3MF file as an editable model and build it.")]
    Import(ImportArgs),
    #[command(about = "Build a new version from model.rhai.")]
    Build(BuildArgs),
    #[command(about = "Change PARAMS values and rebuild.")]
    Set(SetArgs),
    #[command(about = "Show model parameters and overrides.")]
    Params,
    #[command(about = "List parts of a version.")]
    Parts(PartsArgs),
    #[command(about = "Measure sizes, mass, validity and wall thickness.")]
    Measure(MeasureArgs),
    #[command(about = "Check printability against a printer profile: bed fit, overhangs, walls.")]
    Check(CheckArgs),
    #[command(about = "Render preview images.")]
    Render(RenderArgs),
    #[command(name = "try", about = "Try-it checks: tip, clearance, insert.")]
    TryCmd(TryArgs),
    #[command(about = "Beam-theory stress estimate for one part.")]
    Stress(StressArgs),
    #[command(about = "Export STL, 3MF, STEP and SVG/DXF/PDF templates.")]
    Export(ExportArgs),
    #[command(about = "List saved versions.")]
    Versions,
    #[command(about = "Restore an older version as a new version.")]
    Restore(RestoreArgs),
    #[command(about = "Write BUILD.md.")]
    Plan,
    #[command(about = "Show project summary.")]
    Info,
    #[command(about = "Update non-geometry fields: steps, shopping_list, notes, print...")]
    Meta(MetaArgs),
    #[command(about = "Print a starter model.rhai template.")]
    Template(TemplateArgs),
    #[command(about = "List materials, printers, processes and templates.")]
    Catalog,
    #[command(about = "Open the live 3D viewer window that refreshes on every build.")]
    Viewer(ViewerArgs),
    #[command(about = "Run the stdio MCP server for agent integration.")]
    Mcp,
}

fn root(project: &Option<String>) -> Result<PathBuf> {
    let start = project
        .clone()
        .or_else(|| std::env::var("CLAUDE3D_PROJECT").ok().filter(|s| !s.is_empty()));
    find_project(start.as_deref().map(Path::new))
}

fn print_json(data: &Value) {
    println!("{}", pretty(data));
}

fn print_build(res: &Value) {
    let version = res.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
    let mut head = format!("Built v{version}");
    if let Some(m) = res.get("message").and_then(|v| v.as_str()) {
        if !m.is_empty() {
            head.push_str(&format!(": {m}"));
        }
    }
    println!("{head}");
    if let Some(parts) = res.get("parts").and_then(|v| v.as_array()) {
        for p in parts {
            let b: Vec<f64> = p
                .get("bbox_mm")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_f64()).collect())
                .unwrap_or_else(|| vec![0.0, 0.0, 0.0]);
            let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let vol = p.get("volume_mm3").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let mass = p.get("mass_g").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let tris = p.get("triangles").and_then(|v| v.as_i64()).unwrap_or(0);
            let valid = p.get("is_valid").and_then(|v| v.as_bool()).unwrap_or(false);
            println!(
                "  {name}: {} x {} x {} mm, {} mm^3, {} g, {} tris, {}",
                fmt(b[0], 1),
                fmt(b[1], 1),
                fmt(b[2], 1),
                fmt(vol, 0),
                fmt(mass, 1),
                tris,
                if valid { "valid" } else { "INVALID" }
            );
        }
    }
    if let Some(t) = res.get("totals") {
        let pc = t.get("part_count").and_then(|v| v.as_i64()).unwrap_or(0);
        let mass = t.get("mass_g").and_then(|v| v.as_f64()).unwrap_or(0.0);
        println!("  Total: {pc} part(s), {} g solid mass", fmt(mass, 1));
    }
    if let Some(params) = res.get("params").and_then(|v| v.as_object()) {
        if !params.is_empty() {
            let kv: Vec<String> = params
                .iter()
                .map(|(k, v)| format!("{k}={}", v.as_str().map(|s| s.to_string()).unwrap_or_else(|| v.to_string())))
                .collect();
            println!("  params: {}", kv.join(", "));
        }
    }
    if let Some(ws) = res.get("warnings").and_then(|v| v.as_array()) {
        for w in ws {
            if let Some(s) = w.as_str() {
                println!("  Warning: {s}");
            }
        }
    }
    if let Some(st) = res.get("stale_tests").and_then(|v| v.as_array()) {
        if !st.is_empty() {
            println!(
                "  Note: {} earlier check(s) belong to an older version. Run them again for v{version}.",
                st.len()
            );
        }
    }
    println!("Next: `claude3d render`, `claude3d measure`, `claude3d stress --part <name> --load 20N`, `claude3d export`.");
}

fn print_test(test: &Value) {
    let r = test.get("result").cloned().unwrap_or(Value::Null);
    let id = test.get("id").and_then(|v| v.as_str()).unwrap_or("");
    let version = test.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
    let name = test.get("name").and_then(|v| v.as_str()).unwrap_or("");
    println!("Saved check {id} on v{version}: {name}");
    println!(
        "  {}",
        test.get("summary").and_then(|v| v.as_str()).unwrap_or("")
    );
    let kind = r.get("kind").and_then(|v| v.as_str()).unwrap_or("");
    let num = |key: &str| r.get(key).and_then(|v| v.as_f64()).unwrap_or(0.0);
    match kind {
        "stress" => {
            let peak = r.get("peak").cloned().unwrap_or(Value::Null);
            let axis_coord = peak.get("axis_coord_mm").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let axis = r.get("axis").and_then(|v| v.as_str()).unwrap_or("");
            println!(
                "  Peak stress {} MPa at {} mm along {} (allowable {} MPa)",
                fmt(num("max_stress_mpa"), 2),
                fmt(axis_coord, 1),
                axis,
                fmt(num("allowable_mpa"), 1)
            );
            println!(
                "  Deflection {} mm at the free end | safety factor {} (target {})",
                fmt(num("max_deflection_mm"), 3),
                fmt(num("safety_factor"), 2),
                fmt(num("target_safety_factor"), 2)
            );
            println!(
                "  Estimated failure load {} N ({} kg)",
                fmt(num("estimated_failure_load_N"), 1),
                fmt(num("estimated_failure_load_kg"), 2)
            );
            println!(
                "  Verdict: {}",
                r.get("verdict_text").and_then(|v| v.as_str()).unwrap_or("")
            );
            println!("  Beam-theory estimate only. It is not a full FEA and not a verified result. Test real parts.");
        }
        "tip" => {
            let push = match r.get("push_direction") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Array(a)) => a
                    .iter()
                    .filter_map(|x| x.as_f64())
                    .map(|x| fmt(x, 2))
                    .collect::<Vec<_>>()
                    .join(", "),
                _ => String::new(),
            };
            println!(
                "  Mass {} g, push at {} mm along ({})",
                fmt(num("mass_g"), 1),
                fmt(num("height_mm"), 1),
                push
            );
            if r.get("verdict").and_then(|v| v.as_str()) == Some("stable") {
                println!(
                    "  Tips at {} N ({} kg) | slides at {} N ({} kg) | first failure: {} | tipping angle {} deg",
                    fmt(num("tip_force_N"), 2),
                    fmt(num("tip_load_kg"), 2),
                    fmt(num("slide_force_N"), 2),
                    fmt(num("slide_load_kg"), 2),
                    r.get("first_failure").and_then(|v| v.as_str()).unwrap_or(""),
                    fmt(num("tipping_angle_deg"), 1)
                );
                if let Some(vs) = r.get("verdicts").and_then(|v| v.as_array()) {
                    for v in vs {
                        let load = v.get("load").and_then(|x| x.as_str()).unwrap_or("");
                        let force = v.get("force_N").and_then(|x| x.as_f64()).unwrap_or(0.0);
                        let outcome = v.get("outcome").and_then(|x| x.as_str()).unwrap_or("");
                        println!("  Test load {load} ({} N): {outcome}", fmt(force, 2));
                    }
                }
            } else {
                println!(
                    "  {}",
                    r.get("note").and_then(|v| v.as_str()).unwrap_or("Unstable.")
                );
            }
            println!("  Static rigid-body estimate. Real friction and uneven floors change the result.");
        }
        "clearance" => {
            let overlap = r
                .get("overlap_volume_mm3")
                .map(|v| v.to_string())
                .unwrap_or_else(|| "null".into());
            let dist = r
                .get("sampled_min_distance_mm")
                .map(|v| v.to_string())
                .unwrap_or_else(|| "null".into());
            println!("  Overlap volume: {overlap} mm^3 | sampled minimum distance: {dist} mm");
        }
        "insert" => {
            println!(
                "  Direction {}, travel {} mm, step {} mm, jams at {} mm",
                r.get("direction").and_then(|v| v.as_str()).unwrap_or(""),
                fmt(num("distance_mm"), 1),
                fmt(num("step_mm"), 2),
                r.get("jams_at_mm")
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "null".into())
            );
        }
        _ => {}
    }
    if let Some(rp) = test
        .get("render_path")
        .and_then(|v| v.as_str())
        .or_else(|| test.get("render").and_then(|v| v.as_str()))
    {
        println!("  Scene image: {rp}");
    }
    println!("  Full result: `claude3d info --json`; build document: `claude3d plan`.");
}

fn dispatch(cli: &Cli) -> Result<i32> {
    let json = cli.json;
    match &cli.command {
        Cmd::Init(a) => {
            let directory = match &cli.project {
                Some(p) if !p.is_empty() => PathBuf::from(p),
                _ => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            };
            let template = a.template.clone().unwrap_or_else(|| "minimal".into());
            let res = actions::action_init(
                &directory,
                &a.name,
                &a.description,
                &a.process,
                &a.material,
                &a.printer,
                a.bed.clone(),
                a.nozzle,
                &template,
                a.force,
                a.template.is_some(),
            )?;
            if json {
                print_json(&res);
                return Ok(0);
            }
            let state = res.get("state").cloned().unwrap_or(Value::Null);
            let sname = state.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let project = res.get("project").and_then(|v| v.as_str()).unwrap_or("");
            let model = res.get("model").and_then(|v| v.as_str()).unwrap_or("");
            println!("Created project '{sname}' in {project}");
            println!("  Model: {model}");
            let process = state.get("process").and_then(|v| v.as_str()).unwrap_or("fdm");
            let material = state.get("material").and_then(|v| v.as_str()).unwrap_or("");
            let printer = state
                .get("printer")
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            println!(
                "  Process: {} | Material: {} | Printer: {}",
                crate::materials::process_label(process),
                material,
                printer
            );
            println!("Next: edit model.rhai, then run:");
            println!("  claude3d build");
            println!("  claude3d render");
            println!("  claude3d measure");
            Ok(0)
        }
        Cmd::Import(a) => {
            let root = root(&cli.project)?;
            let res = actions::action_import(&root, &a.file, a.force)?;
            if json {
                print_json(&res);
            } else {
                let file = res.get("file").and_then(|v| v.as_str()).unwrap_or("");
                println!("Imported {file}");
                if let Some(build) = res.get("build") {
                    print_build(build);
                }
                println!("Edit model.rhai or change sizes with: claude3d set scale_x=1.2");
            }
            Ok(0)
        }
        Cmd::Build(a) => {
            let root = root(&cli.project)?;
            let overrides = parse_assignments(&a.set)?;
            let res = actions::action_build(
                &root,
                &a.message,
                if overrides.is_empty() {
                    None
                } else {
                    Some(&overrides)
                },
            )?;
            if json {
                print_json(&res);
            } else {
                print_build(&res);
            }
            Ok(0)
        }
        Cmd::Set(a) => {
            let root = root(&cli.project)?;
            let changes = parse_assignments(&a.changes)?;
            let res = actions::action_set(&root, &changes, a.message.as_deref())?;
            if json {
                print_json(&res);
            } else {
                print_build(&res);
            }
            Ok(0)
        }
        Cmd::Params => {
            let root = root(&cli.project)?;
            let defaults = model_defaults(&root)?;
            let state = load_state(&root)?;
            let overrides = state
                .get("params")
                .and_then(|v| v.as_object())
                .cloned()
                .unwrap_or_default();
            if json {
                let mut res = Map::new();
                res.insert("defaults".into(), Value::Object(defaults.clone()));
                res.insert("overrides".into(), Value::Object(overrides.clone()));
                let extra: Vec<String> = overrides
                    .keys()
                    .filter(|k| !defaults.contains_key(*k))
                    .cloned()
                    .collect();
                res.insert(
                    "unknown_overrides".into(),
                    Value::Array(extra.into_iter().map(Value::String).collect()),
                );
                print_json(&Value::Object(res));
                return Ok(0);
            }
            if defaults.is_empty() && overrides.is_empty() {
                println!("PARAMS is empty in model.rhai.");
            }
            for (name, default) in &defaults {
                let ov = overrides.get(name);
                let current = ov.unwrap_or(default);
                let mark = if ov.is_some() { " *" } else { "" };
                println!(
                    "  {:<20} default {:<12} current {}{}",
                    name,
                    fmt_value(default, 4),
                    fmt_value(current, 4),
                    mark
                );
            }
            for (key, value) in &overrides {
                if !defaults.contains_key(key) {
                    println!(
                        "  {:<20} override {} (not in PARAMS)",
                        key,
                        fmt_value(value, 4)
                    );
                }
            }
            if !overrides.is_empty() {
                println!("  (* = changed from the model default)");
            }
            Ok(0)
        }
        Cmd::Parts(a) => {
            let root = root(&cli.project)?;
            let state = load_state(&root)?;
            let v = a.version.unwrap_or_else(|| current_version(&state));
            if v < 1 {
                return err("No build exists yet. Run `claude3d build` first.");
            }
            let meta = version_meta(&root, v)?;
            if json {
                let mut res = Map::new();
                res.insert("version".into(), Value::from(v));
                res.insert(
                    "parts".into(),
                    meta.get("parts").cloned().unwrap_or(Value::Array(vec![])),
                );
                res.insert(
                    "totals".into(),
                    meta.get("totals").cloned().unwrap_or(Value::Object(Map::new())),
                );
                print_json(&Value::Object(res));
                return Ok(0);
            }
            println!("Version v{v} parts:");
            if let Some(parts) = meta.get("parts").and_then(|p| p.as_array()) {
                for p in parts {
                    let b: Vec<f64> = p
                        .get("bbox_mm")
                        .and_then(|v| v.as_array())
                        .map(|a| a.iter().filter_map(|x| x.as_f64()).collect())
                        .unwrap_or_else(|| vec![0.0, 0.0, 0.0]);
                    let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let vol = p.get("volume_mm3").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let mass = p.get("mass_g").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let valid = p.get("is_valid").and_then(|v| v.as_bool()).unwrap_or(false);
                    let wt = p.get("watertight").and_then(|v| v.as_bool()).unwrap_or(false);
                    let color = p.get("color").and_then(|v| v.as_str()).unwrap_or("");
                    println!(
                        "  {name}: {} x {} x {} mm, {} mm^3, {} g, {}, {}, color {color}",
                        fmt(b[0], 1),
                        fmt(b[1], 1),
                        fmt(b[2], 1),
                        fmt(vol, 0),
                        fmt(mass, 1),
                        if valid { "valid" } else { "INVALID" },
                        if wt { "watertight" } else { "NOT watertight" },
                    );
                }
            }
            Ok(0)
        }
        Cmd::Measure(a) => {
            let root = root(&cli.project)?;
            let res = actions::action_measure(&root, a.thickness, a.samples)?;
            if json {
                print_json(&res);
            } else {
                println!("{}", format_measure_text(&res));
            }
            Ok(0)
        }
        Cmd::Check(a) => {
            let root = root(&cli.project)?;
            let res = actions::action_check(
                &root,
                a.printer.as_deref(),
                a.overhang,
                a.part.as_deref(),
            )?;
            if json {
                print_json(&res);
            } else {
                println!("{}", format_check_text(&res));
            }
            Ok(0)
        }
        Cmd::Render(a) => {
            let root = root(&cli.project)?;
            let views = match (&a.views, a.compare) {
                (None, Some(_)) => Some("iso,front,right".to_string()),
                (v, _) => v.clone(),
            };
            let res = actions::action_render(
                &root,
                views.as_deref(),
                a.section.as_deref(),
                a.explode,
                a.grid,
                a.wireframe,
                a.compare,
                a.out.as_deref(),
                a.width,
                a.height,
                2,
            )?;
            if json {
                print_json(&res);
            } else {
                let views: Vec<String> = res
                    .get("views")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(files) = res.get("files").and_then(|v| v.as_array()) {
                    for f in files {
                        if let Some(s) = f.as_str() {
                            println!("Wrote {s} ({})", views.join(", "));
                        }
                    }
                }
            }
            Ok(0)
        }
        Cmd::TryCmd(a) => {
            let root = root(&cli.project)?;
            let mut params = Map::new();
            params.insert("view".into(), Value::String(a.view.clone()));
            if let Some(d) = &a.dir {
                params.insert("dir".into(), Value::String(d.clone()));
            }
            if let Some(h) = a.height {
                params.insert("height".into(), Value::from(h));
            }
            if let Some(loads) = &a.loads {
                if !loads.trim().is_empty() {
                    params.insert(
                        "loads".into(),
                        Value::Array(
                            loads
                                .split(',')
                                .map(|s| s.trim())
                                .filter(|s| !s.is_empty())
                                .map(|s| Value::String(s.to_string()))
                                .collect(),
                        ),
                    );
                }
            }
            params.insert("friction".into(), Value::from(a.friction));
            if let Some(v) = &a.a {
                params.insert("a".into(), Value::String(v.clone()));
            }
            if let Some(v) = &a.b {
                params.insert("b".into(), Value::String(v.clone()));
            }
            if let Some(v) = &a.part {
                params.insert("part".into(), Value::String(v.clone()));
            }
            if let Some(v) = &a.into {
                params.insert("into".into(), Value::String(v.clone()));
            }
            if a.distance != 30.0 || a.kind == "insert" {
                params.insert("distance".into(), Value::from(a.distance));
            }
            if let Some(v) = a.step {
                params.insert("step".into(), Value::from(v));
            }
            let res = actions::action_try(&root, &a.kind, &params, !a.no_render)?;
            if json {
                print_json(&res);
            } else {
                print_test(&res);
            }
            Ok(0)
        }
        Cmd::Stress(a) => {
            let root = root(&cli.project)?;
            let res = actions::action_stress(
                &root,
                &a.part,
                &Value::String(a.load.clone()),
                &Value::String(a.dir.clone()),
                a.axis.as_deref(),
                &a.fix,
                a.sustained,
                a.material.as_deref(),
                a.slices,
                a.target_sf,
                a.modulus,
                a.strength,
                !a.no_render,
            )?;
            if json {
                print_json(&res);
            } else {
                print_test(&res);
            }
            Ok(0)
        }
        Cmd::Export(a) => {
            let root = root(&cli.project)?;
            let res = actions::action_export(&root, &a.format, a.out.as_deref())?;
            if json {
                print_json(&res);
                return Ok(0);
            }
            let version = res.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
            let out_dir = res.get("out_dir").and_then(|v| v.as_str()).unwrap_or("");
            println!("Exported v{version} to {out_dir}:");
            if let Some(files) = res.get("files").and_then(|v| v.as_array()) {
                for f in files {
                    if let Some(s) = f.as_str() {
                        println!("  {s}");
                    }
                }
            }
            if let Some(ws) = res.get("warnings").and_then(|v| v.as_array()) {
                for w in ws {
                    if let Some(s) = w.as_str() {
                        println!("Warning: {s}");
                    }
                }
            }
            if let Some(ns) = res.get("notes").and_then(|v| v.as_array()) {
                for n in ns {
                    if let Some(s) = n.as_str() {
                        println!("Note: {s}");
                    }
                }
            }
            Ok(0)
        }
        Cmd::Versions => {
            let root = root(&cli.project)?;
            let res = actions::action_versions(&root)?;
            if json {
                print_json(&res);
                return Ok(0);
            }
            let name = res.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let versions = res
                .get("versions")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            println!("{name}: {} version(s)", versions.len());
            for v in &versions {
                let num = v.get("version").and_then(|x| x.as_i64()).unwrap_or(0);
                let mark = if v.get("current").and_then(|x| x.as_bool()).unwrap_or(false) {
                    " (current)"
                } else {
                    ""
                };
                let mass = match v.get("mass_g").and_then(|x| x.as_f64()) {
                    Some(m) => format!(", {} g", fmt(m, 1)),
                    None => String::new(),
                };
                let created = v.get("created").and_then(|x| x.as_str()).unwrap_or("");
                let message = v.get("message").and_then(|x| x.as_str()).unwrap_or("");
                println!("  v{num}{mark}  {created}{mass}  {message}");
            }
            Ok(0)
        }
        Cmd::Restore(a) => {
            let root = root(&cli.project)?;
            let res = actions::action_restore(&root, a.version)?;
            if json {
                print_json(&res);
            } else {
                print_build(&res);
            }
            Ok(0)
        }
        Cmd::Plan => {
            let root = root(&cli.project)?;
            let res = actions::action_plan(&root)?;
            if json {
                print_json(&res);
            } else {
                let path = res.get("path").and_then(|v| v.as_str()).unwrap_or("");
                let lines = res.get("lines").and_then(|v| v.as_i64()).unwrap_or(0);
                println!("Wrote {path} ({lines} lines)");
            }
            Ok(0)
        }
        Cmd::Info => {
            let root = root(&cli.project)?;
            let res = actions::action_info(&root)?;
            if json {
                print_json(&res);
                return Ok(0);
            }
            let name = res.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let version = res.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
            let count = res.get("version_count").and_then(|v| v.as_i64()).unwrap_or(0);
            let project = res.get("project").and_then(|v| v.as_str()).unwrap_or("");
            println!("{name} - v{version} of {count} version(s) in {project}");
            if let Some(d) = res.get("description").and_then(|v| v.as_str()) {
                if !d.is_empty() {
                    println!("  {d}");
                }
            }
            let process = res.get("process").and_then(|v| v.as_str()).unwrap_or("");
            let material = res.get("material").and_then(|v| v.as_str()).unwrap_or("");
            let printer = res
                .get("printer")
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            println!(
                "  Process: {} | Material: {} | Printer: {}",
                crate::materials::process_label(process),
                material,
                printer
            );
            if let Some(parts) = res.get("parts").and_then(|v| v.as_array()) {
                for p in parts {
                    let b: Vec<f64> = p
                        .get("bbox_mm")
                        .and_then(|v| v.as_array())
                        .map(|a| a.iter().filter_map(|x| x.as_f64()).collect())
                        .unwrap_or_else(|| vec![0.0, 0.0, 0.0]);
                    let pname = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let mass = p.get("mass_g").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let flags = match (
                        p.get("is_valid").and_then(|v| v.as_bool()),
                        p.get("watertight").and_then(|v| v.as_bool()),
                    ) {
                        (Some(true), Some(true)) => ", valid, watertight",
                        (_, Some(false)) => ", NOT watertight",
                        (Some(false), _) => ", INVALID",
                        _ => "",
                    };
                    println!(
                        "  Part {pname}: {} x {} x {} mm, {} g{}",
                        fmt(b[0], 1),
                        fmt(b[1], 1),
                        fmt(b[2], 1),
                        fmt(mass, 1),
                        flags
                    );
                }
            }
            if let Some(e) = res.get("estimate") {
                if e.is_object() {
                    let mass = e.get("mass_g").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let fil = e.get("filament_m").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let time = e.get("time_min").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    println!(
                        "  Print estimate: about {} g, {} m, {} min (rough)",
                        fmt(mass, 1),
                        fmt(fil, 2),
                        fmt(time, 0)
                    );
                }
            }
            if let Some(params) = res.get("params").and_then(|v| v.as_object()) {
                if !params.is_empty() {
                    let joined: Vec<String> = params
                        .iter()
                        .map(|(k, v)| format!("{k}={}", fmt_value(v, 4)))
                        .collect();
                    println!("  Overrides: {}", joined.join(", "));
                }
            }
            if let Some(tests) = res.get("tests").and_then(|v| v.as_array()) {
                for t in tests {
                    let id = t.get("id").and_then(|v| v.as_str()).unwrap_or("");
                    let ver = t.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
                    let stale = if t.get("stale").and_then(|v| v.as_bool()).unwrap_or(false) {
                        " [stale]"
                    } else {
                        ""
                    };
                    let summary = t.get("summary").and_then(|v| v.as_str()).unwrap_or("");
                    println!("  Check {id} (v{ver}){stale}: {summary}");
                }
            }
            Ok(0)
        }
        Cmd::Meta(a) => {
            let root = root(&cli.project)?;
            let changes = parse_assignments(&a.changes)?;
            let res = actions::action_set_meta(&root, &changes)?;
            if json {
                print_json(&res);
            } else {
                let updated: Vec<String> = res
                    .get("updated")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .unwrap_or_default();
                println!("Updated: {}", updated.join(", "));
            }
            Ok(0)
        }
        Cmd::Template(a) => {
            let src = get_template(&a.kind)?;
            print!("{src}");
            if !src.ends_with('\n') {
                println!();
            }
            Ok(0)
        }
        Cmd::Catalog => {
            if json {
                let mut data = Map::new();
                data.insert("materials".into(), crate::materials::materials_json());
                data.insert("printers".into(), crate::materials::printers_json());
                data.insert("processes".into(), crate::materials::processes_json());
                data.insert(
                    "templates".into(),
                    Value::Array(
                        TEMPLATE_NAMES
                            .iter()
                            .map(|s| Value::String(s.to_string()))
                            .collect(),
                    ),
                );
                print_json(&Value::Object(data));
                return Ok(0);
            }
            println!("Materials:");
            println!(
                "  {:<12} {:>8} {:>12} {:>13}  note",
                "name", "density", "modulus MPa", "strength MPa"
            );
            for m in MATERIALS {
                println!(
                    "  {:<12} {:>8} {:>12} {:>13}  {}",
                    m.name, m.density, m.modulus_mpa, m.strength_mpa, m.note
                );
            }
            println!("\nPrinters:");
            for p in PRINTERS {
                println!(
                    "  {:<16} bed {} x {} x {} mm, nozzle {} mm",
                    p.name,
                    fmt(p.bed_mm[0], 0),
                    fmt(p.bed_mm[1], 0),
                    fmt(p.bed_mm[2], 0),
                    p.nozzle_mm
                );
            }
            let proc_names: Vec<&str> = PROCESSES.iter().map(|(k, _)| *k).collect();
            println!("\nProcesses: {}", proc_names.join(", "));
            println!("Templates: {}", TEMPLATE_NAMES.join(", "));
            Ok(0)
        }
        Cmd::Viewer(a) => {
            let root = root(&cli.project)?;
            let wf = if a.wireframe { Some(true) } else { None };
            let grid = if a.grid { Some(true) } else { None };
            run_viewer(&root, a.view.as_deref(), wf, grid)
        }
        Cmd::Mcp => {
            mcp::serve();
            Ok(0)
        }
    }
}

fn normalize_argv(argv: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < argv.len() {
        let tok = &argv[i];
        if tok == "--dir"
            && i + 1 < argv.len()
            && argv[i + 1].starts_with('-')
            && argv[i + 1] != "-"
            && argv[i + 1] != "--"
        {
            out.push(format!("{tok}={}", argv[i + 1]));
            i += 2;
            continue;
        }
        out.push(tok.clone());
        i += 1;
    }
    out
}

pub fn main_entry() -> i32 {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let cli = match Cli::try_parse_from(
        std::iter::once("claude3d".to_string()).chain(normalize_argv(raw)),
    ) {
        Ok(c) => c,
        Err(e) => {
            let code = e.exit_code();
            let _ = e.print();
            return code;
        }
    };
    match dispatch(&cli) {
        Ok(code) => code,
        Err(ProjectError(msg)) => {
            eprintln!("Error: {msg}");
            1
        }
    }
}

#[allow(dead_code)]
fn _unused() {
    let _ = fmt_size(&[1.0]);
}
