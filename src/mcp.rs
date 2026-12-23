//! Minimal stdio MCP server exposing the claude3d actions as tools.
//!
//! The server speaks newline-delimited JSON-RPC 2.0, the MCP stdio transport.
//! Tool output never goes to stdout, so the protocol stream stays clean.

use crate::actions;
use crate::project::find_project;
use crate::util::{err, pretty, ProjectError, Result};
use serde_json::{json, Map, Value};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

pub const DEFAULT_PROTOCOL: &str = "2025-06-18";
pub const VERSION: &str = "2.0.0";
pub const SERVER_INSTRUCTIONS: &str = "claude3d recreates the Claude 3D Builds workflow for any agent. Use claude3d_init to start a project, write or edit model.rhai with Rhai (params map, optional colors map, fn build(p) returning named solids), claude3d_import to load a .stl or .3mf file as an editable model, claude3d_build to create a version, claude3d_render, claude3d_measure and claude3d_check to inspect it, claude3d_try / claude3d_stress to test it, and claude3d_export / claude3d_plan to build it. In Rhai use import_stl(path) or import_3mf(path) / import_3mf_parts(path), then edit with scale(shape, sx, sy, sz), rotate(shape, axis, degrees), rotate_x/y/z, translate, bounds and booleans (+, -, *, union, cut, intersect). Rhai helpers screw_hole, screw_boss, heat_set_insert and snap_hook make fasteners and snap fits. A live viewer window opens automatically on the desktop and re-renders after every build. All dimensions are millimeters.";

fn schema(props: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": props,
        "required": required,
    })
}

fn obj(pairs: Vec<(&str, Value)>) -> Value {
    let mut m = Map::new();
    for (k, v) in pairs {
        m.insert(k.to_string(), v);
    }
    Value::Object(m)
}

fn project_opt() -> Value {
    obj(vec![(
        "description",
        Value::String(
            "Project folder (default: nearest build.json from the working directory).".into(),
        ),
    ), ("type", Value::String("string".into()))])
}

pub fn tools() -> Vec<Value> {
    vec![
        obj(vec![
            ("name", json!("claude3d_init")),
            ("description", json!("Start a new 3D build project in a folder. Creates build.json and a starter model.rhai. Call this before other tools when the folder has no build.json yet.")),
            ("inputSchema", schema(obj(vec![
                ("name", obj(vec![("type", json!("string")), ("description", json!("Short project name."))])),
                ("project", obj(vec![("type", json!("string")), ("description", json!("Folder for the project. Defaults to the server's working directory."))])),
                ("description", obj(vec![("type", json!("string"))])),
                ("process", obj(vec![("type", json!("string")), ("enum", json!(["fdm", "sla", "laser", "wood", "cardboard", "general"]))])),
                ("material", obj(vec![("type", json!("string")), ("description", json!("Material name such as PLA, PETG, ABS, Plywood, Cardboard."))])),
                ("printer", obj(vec![("type", json!("string")), ("description", json!("Printer profile name such as generic, bambu-a1-mini, bambu-p1s, prusa-mk4s."))])),
                ("template", obj(vec![("type", json!("string")), ("enum", json!(["minimal", "hook", "stand", "empty"]))])),
            ]), &["name"])),
        ]),
        obj(vec![
            ("name", json!("claude3d_template")),
            ("description", json!("Return a starter model.rhai template that shows the params / colors / build(p) contract.")),
            ("inputSchema", schema(obj(vec![
                ("kind", obj(vec![("type", json!("string")), ("enum", json!(["minimal", "hook", "stand", "empty"]))])),
            ]), &[])),
        ]),
        obj(vec![
            ("name", json!("claude3d_import")),
            ("description", json!("Import a .stl or .3mf file into the project as an editable model. Copies the file to imports/, writes model.rhai with scale_x/scale_y/scale_z, rotation_z and offset_x/y/z params, and builds v1. For multi-part 3MF files each object becomes a named part. Use --force / force to replace an existing model.rhai.")),
            ("inputSchema", schema(obj(vec![
                ("project", project_opt()),
                ("file", obj(vec![("type", json!("string")), ("description", json!("Path to a .stl or .3mf file (absolute, relative to the working folder, or relative to the project)."))])),
                ("force", obj(vec![("type", json!("boolean")), ("description", json!("Replace an existing model.rhai."))])),
            ]), &["file"])),
        ]),
        obj(vec![
            ("name", json!("claude3d_build")),
            ("description", json!("Run model.rhai, validate the solids, snapshot a new version, export part STLs, and update build.json. Optionally pass named parameter overrides with set.")),
            ("inputSchema", schema(obj(vec![
                ("project", project_opt()),
                ("message", obj(vec![("type", json!("string")), ("description", json!("Short note for this version."))])),
                ("set", obj(vec![("type", json!("object")), ("description", json!("Named parameter overrides, e.g. {\"desk_thickness\": 35}."))])),
            ]), &[])),
        ]),
        obj(vec![
            ("name", json!("claude3d_set")),
            ("description", json!("Change one or more named params values and rebuild as the next version.")),
            ("inputSchema", schema(obj(vec![
                ("project", project_opt()),
                ("changes", obj(vec![("type", json!("object")), ("description", json!("Parameter changes, e.g. {\"width\": 80}."))])),
                ("message", obj(vec![("type", json!("string"))])),
            ]), &["changes"])),
        ]),
        obj(vec![
            ("name", json!("claude3d_measure")),
            ("description", json!("Measure the current version: sizes, volume, mass, validity, watertightness, and optional wall-thickness estimates.")),
            ("inputSchema", schema(obj(vec![
                ("project", project_opt()),
                ("thickness", obj(vec![("type", json!("boolean")), ("description", json!("Also estimate wall thickness by inward ray sampling."))])),
                ("samples", obj(vec![("type", json!("integer")), ("minimum", json!(100)), ("maximum", json!(8000))])),
            ]), &[])),
        ]),
        obj(vec![
            ("name", json!("claude3d_check")),
            ("description", json!("Check printability against a printer profile: bed fit (with 90 degree XY rotation), overhang area, and thin walls. Use this before export.")),
            ("inputSchema", schema(obj(vec![
                ("project", project_opt()),
                ("printer", obj(vec![("type", json!("string")), ("description", json!("Printer profile name; defaults to the project printer."))])),
                ("overhang", obj(vec![("type", json!("number")), ("description", json!("Overhang limit in degrees, default 45."))])),
                ("part", obj(vec![("type", json!("string")), ("description", json!("Check only this part."))])),
            ]), &[])),
        ]),
        obj(vec![
            ("name", json!("claude3d_render")),
            ("description", json!("Render shaded preview PNGs (iso, front, right, top). Supports section cuts, exploded views, wireframe, grid and version compare. Look at the PNG when your agent can view images.")),
            ("inputSchema", schema(obj(vec![
                ("project", project_opt()),
                ("views", obj(vec![("type", json!("string")), ("description", json!("Comma list: iso, front, back, right, left, top, bottom, iso-back, iso-left."))])),
                ("section", obj(vec![("type", json!("string")), ("description", json!("Cut plane such as z=10 or x=5,max."))])),
                ("explode", obj(vec![("type", json!("number")), ("description", json!("Explode factor, e.g. 1.0 (0 = off)."))])),
                ("grid", obj(vec![("type", json!("boolean"))])),
                ("wireframe", obj(vec![("type", json!("boolean"))])),
                ("compare", obj(vec![("type", json!("integer")), ("description", json!("Render a red/green overlay against this older version."))])),
                ("out", obj(vec![("type", json!("string")), ("description", json!("Output PNG path (relative to project or absolute)."))])),
                ("width", obj(vec![("type", json!("integer"))])),
                ("height", obj(vec![("type", json!("integer"))])),
            ]), &[])),
        ]),
        obj(vec![
            ("name", json!("claude3d_try")),
            ("description", json!("Try-it physics estimates: tip (tipping/sliding under a horizontal push), clearance (gap or overlap between two parts), insert (does a part slide in without jamming). Saves results and a scene PNG.")),
            ("inputSchema", schema(obj(vec![
                ("project", project_opt()),
                ("kind", obj(vec![("type", json!("string")), ("enum", json!(["tip", "clearance", "insert"]))])),
                ("dir", obj(vec![("type", json!("string")), ("description", json!("Push or move direction: +x, -x, +y, -y, +z, -z."))])),
                ("height", obj(vec![("type", json!("number")), ("description", json!("Push height above the ground in mm (tip check)."))])),
                ("loads", obj(vec![("type", json!("array")), ("items", obj(vec![("type", json!("string"))])), ("description", json!("Test loads such as [\"0.35kg\", \"0.45kg\"]."))])),
                ("friction", obj(vec![("type", json!("number")), ("description", json!("Friction coefficient, default 0.4."))])),
                ("a", obj(vec![("type", json!("string")), ("description", json!("First part (clearance)."))])),
                ("b", obj(vec![("type", json!("string")), ("description", json!("Second part (clearance)."))])),
                ("part", obj(vec![("type", json!("string")), ("description", json!("Moving part (insert)."))])),
                ("into", obj(vec![("type", json!("string")), ("description", json!("Fixed part (insert)."))])),
                ("distance", obj(vec![("type", json!("number")), ("description", json!("Travel distance in mm (insert)."))])),
                ("step", obj(vec![("type", json!("number"))])),
                ("view", obj(vec![("type", json!("string"))])),
                ("render", obj(vec![("type", json!("boolean"))])),
            ]), &["kind"])),
        ]),
        obj(vec![
            ("name", json!("claude3d_stress")),
            ("description", json!("Beam-theory stress estimate for one part: max stress, deflection, peak location, safety factor and estimated failure load, with a heat-map PNG. Unverified estimate; not full FEA.")),
            ("inputSchema", schema(obj(vec![
                ("project", project_opt()),
                ("part", obj(vec![("type", json!("string"))])),
                ("load", obj(vec![("type", json!("string")), ("description", json!("Load such as '20N', '2kg' or '1.5kg'."))])),
                ("dir", obj(vec![("type", json!("string")), ("description", json!("Load direction across the beam axis, e.g. -x, +y, +z."))])),
                ("axis", obj(vec![("type", json!("string")), ("enum", json!(["x", "y", "z"])), ("description", json!("Beam axis (default: longest axis)."))])),
                ("fix", obj(vec![("type", json!("string")), ("enum", json!(["min", "max"])), ("description", json!("Fixed end of the beam axis (default min)."))])),
                ("sustained", obj(vec![("type", json!("boolean")), ("description", json!("Apply a creep knock-down for long-term loads."))])),
                ("material", obj(vec![("type", json!("string")), ("description", json!("Override the project material for this test."))])),
                ("target_sf", obj(vec![("type", json!("number")), ("description", json!("Target safety factor, default 2.0."))])),
                ("slices", obj(vec![("type", json!("integer"))])),
                ("modulus_mpa", obj(vec![("type", json!("number"))])),
                ("strength_mpa", obj(vec![("type", json!("number"))])),
                ("render", obj(vec![("type", json!("boolean"))])),
            ]), &["part", "load"])),
        ]),
        obj(vec![
            ("name", json!("claude3d_export")),
            ("description", json!("Export the current version: stl, 3mf (colors + bed layout), step (analytic planar faces and cylinders from the B-rep sidecar; falls back to a faceted mesh), and for flat parts svg/dxf/pdf cutting templates. Use 'all' for every format.")),
            ("inputSchema", schema(obj(vec![
                ("project", project_opt()),
                ("formats", obj(vec![("type", json!("string")), ("description", json!("Comma list of stl,3mf,step,svg,dxf,pdf or all. Default stl,3mf,step."))])),
            ]), &[])),
        ]),
        obj(vec![
            ("name", json!("claude3d_versions")),
            ("description", json!("List saved versions and show which one is current.")),
            ("inputSchema", schema(obj(vec![("project", project_opt())]), &[])),
        ]),
        obj(vec![
            ("name", json!("claude3d_restore")),
            ("description", json!("Restore model.rhai and parameter overrides from an older version and rebuild it as a new current version.")),
            ("inputSchema", schema(obj(vec![
                ("project", project_opt()),
                ("version", obj(vec![("type", json!("integer"))])),
            ]), &["version"])),
        ]),
        obj(vec![
            ("name", json!("claude3d_plan")),
            ("description", json!("Write BUILD.md with parts, print plan, estimates, shopping list, steps, check results and limits.")),
            ("inputSchema", schema(obj(vec![("project", project_opt())]), &[])),
        ]),
        obj(vec![
            ("name", json!("claude3d_meta")),
            ("description", json!("Update non-geometry project fields: steps, shopping_list, notes, description, process, material, printer, print (walls/infill_pct/supports/orientation), colors.")),
            ("inputSchema", schema(obj(vec![
                ("project", project_opt()),
                ("changes", obj(vec![("type", json!("object"))])),
            ]), &["changes"])),
        ]),
        obj(vec![
            ("name", json!("claude3d_info")),
            ("description", json!("Show project summary: current version, parts, totals, print estimate, tests and parameters.")),
            ("inputSchema", schema(obj(vec![("project", project_opt())]), &[])),
        ]),
    ]
}

fn root(args: &Map<String, Value>) -> Result<PathBuf> {
    match args.get("project").and_then(|v| v.as_str()) {
        Some(p) if !p.is_empty() => find_project(Some(Path::new(p))),
        _ => {
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            find_project(Some(&cwd))
        }
    }
}

fn arg_str(args: &Map<String, Value>, key: &str) -> Option<String> {
    match args.get(key) {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Null) | None => None,
        Some(other) => Some(other.to_string()),
    }
}

fn arg_bool(args: &Map<String, Value>, key: &str, default: bool) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

fn arg_usize(args: &Map<String, Value>, key: &str, default: usize) -> usize {
    match args.get(key) {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .map(|i| i.max(0) as usize)
            .unwrap_or(default),
        _ => default,
    }
}

fn arg_i64(args: &Map<String, Value>, key: &str, default: i64) -> i64 {
    match args.get(key) {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .unwrap_or(default),
        _ => default,
    }
}

fn arg_f64(args: &Map<String, Value>, key: &str, default: f64) -> f64 {
    match args.get(key) {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(default),
        _ => default,
    }
}

fn tool_call(name: &str, args: &Map<String, Value>) -> Result<Value> {
    if name == "claude3d_init" {
        let directory = match arg_str(args, "project") {
            Some(p) if !p.is_empty() => PathBuf::from(p),
            _ => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        };
        let Some(pname) = arg_str(args, "name") else {
            return err("Missing required argument: name.");
        };
        let template_explicit = args.contains_key("template");
        return actions::action_init(
            &directory,
            &pname,
            &arg_str(args, "description").unwrap_or_default(),
            &arg_str(args, "process").unwrap_or_else(|| "fdm".into()),
            &arg_str(args, "material").unwrap_or_else(|| "PLA".into()),
            &arg_str(args, "printer").unwrap_or_else(|| "generic".into()),
            None,
            None,
            &arg_str(args, "template").unwrap_or_else(|| "minimal".into()),
            false,
            template_explicit,
        );
    }
    if name == "claude3d_template" {
        let kind = arg_str(args, "kind").unwrap_or_else(|| "minimal".into());
        let source = actions::action_template(&kind)?;
        let mut m = Map::new();
        m.insert("kind".into(), Value::String(kind));
        m.insert("source".into(), Value::String(source));
        return Ok(Value::Object(m));
    }
    let project = root(args)?;
    match name {
        "claude3d_import" => {
            let Some(file) = arg_str(args, "file") else {
                return err("Missing required argument: file.");
            };
            actions::action_import(&project, &file, arg_bool(args, "force", false))
        }
        "claude3d_build" => {
            let params = args.get("set").and_then(|v| v.as_object()).cloned();
            actions::action_build(
                &project,
                &arg_str(args, "message").unwrap_or_default(),
                params.as_ref(),
            )
        }
        "claude3d_set" => {
            let changes = args
                .get("changes")
                .and_then(|v| v.as_object())
                .cloned()
                .unwrap_or_default();
            let msg = arg_str(args, "message");
            actions::action_set(&project, &changes, msg.as_deref())
        }
        "claude3d_measure" => actions::action_measure(
            &project,
            arg_bool(args, "thickness", false),
            arg_usize(args, "samples", 1200),
        ),
        "claude3d_check" => {
            let printer = arg_str(args, "printer");
            let part = arg_str(args, "part");
            actions::action_check(
                &project,
                printer.as_deref(),
                arg_f64(args, "overhang", 45.0),
                part.as_deref(),
            )
        }
        "claude3d_render" => {
            let views = arg_str(args, "views");
            let section = arg_str(args, "section");
            let out = arg_str(args, "out");
            let compare = match args.get("compare") {
                Some(Value::Number(_)) => Some(arg_i64(args, "compare", 0)),
                _ => None,
            };
            actions::action_render(
                &project,
                views.as_deref(),
                section.as_deref(),
                arg_f64(args, "explode", 0.0),
                arg_bool(args, "grid", false),
                arg_bool(args, "wireframe", false),
                compare,
                out.as_deref(),
                arg_usize(args, "width", 860),
                arg_usize(args, "height", 660),
                2,
            )
        }
        "claude3d_try" => {
            let kind = arg_str(args, "kind").unwrap_or_default();
            let mut params = Map::new();
            for key in ["dir", "height", "friction", "a", "b", "part", "into", "distance", "step", "view"] {
                if let Some(v) = args.get(key) {
                    if !v.is_null() {
                        params.insert(key.into(), v.clone());
                    }
                }
            }
            let loads = match args.get("loads") {
                Some(Value::String(s)) => Some(Value::Array(
                    s.split(',')
                        .map(|x| x.trim())
                        .filter(|x| !x.is_empty())
                        .map(|x| Value::String(x.to_string()))
                        .collect(),
                )),
                Some(Value::Array(a)) if !a.is_empty() => Some(Value::Array(a.clone())),
                _ => None,
            };
            if let Some(l) = loads {
                params.insert("loads".into(), l);
            }
            actions::action_try(&project, &kind, &params, arg_bool(args, "render", true))
        }
        "claude3d_stress" => {
            let Some(part) = arg_str(args, "part") else {
                return err("Missing required argument: part.");
            };
            let Some(load) = args.get("load").cloned() else {
                return err("Missing required argument: load.");
            };
            let direction = match args.get("dir") {
                Some(v) if !v.is_null() => v.clone(),
                _ => Value::String("-x".into()),
            };
            let axis = arg_str(args, "axis");
            let fix = arg_str(args, "fix").unwrap_or_else(|| "min".into());
            let sustained = arg_bool(args, "sustained", false);
            let material = arg_str(args, "material");
            let target_sf = arg_f64(args, "target_sf", 2.0);
            let n_slices = arg_i64(args, "slices", 48);
            let modulus = args.get("modulus_mpa").and_then(|v| v.as_f64());
            let strength = args.get("strength_mpa").and_then(|v| v.as_f64());
            actions::action_stress(
                &project,
                &part,
                &load,
                &direction,
                axis.as_deref(),
                &fix,
                sustained,
                material.as_deref(),
                n_slices,
                target_sf,
                modulus,
                strength,
                arg_bool(args, "render", true),
            )
        }
        "claude3d_export" => {
            let formats = arg_str(args, "formats").unwrap_or_else(|| "stl,3mf,step".into());
            actions::action_export(&project, &formats, None)
        }
        "claude3d_versions" => actions::action_versions(&project),
        "claude3d_restore" => {
            let Some(version) = args.get("version").and_then(|v| {
                v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))
            }) else {
                return err("Missing required argument: version.");
            };
            actions::action_restore(&project, version)
        }
        "claude3d_plan" => actions::action_plan(&project),
        "claude3d_meta" => {
            let changes = args
                .get("changes")
                .and_then(|v| v.as_object())
                .cloned()
                .unwrap_or_default();
            actions::action_set_meta(&project, &changes)
        }
        "claude3d_info" => actions::action_info(&project),
        other => err(format!("Unknown tool: {other}")),
    }
}

fn handle(message: &Map<String, Value>) -> Option<Value> {
    let method = message.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let msg_id = message.get("id").cloned();
    let is_notification = !message.contains_key("id");
    let result: Value;
    match method {
        "initialize" => {
            let params = message.get("params").and_then(|v| v.as_object());
            let version = params
                .and_then(|p| p.get("protocolVersion"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(DEFAULT_PROTOCOL)
                .to_string();
            let mut res = Map::new();
            res.insert("protocolVersion".into(), Value::String(version));
            res.insert(
                "capabilities".into(),
                json!({"tools": {"listChanged": false}}),
            );
            res.insert(
                "serverInfo".into(),
                json!({"name": "claude3d", "version": VERSION}),
            );
            res.insert(
                "instructions".into(),
                Value::String(SERVER_INSTRUCTIONS.into()),
            );
            result = Value::Object(res);
        }
        "ping" => {
            result = json!({});
        }
        "tools/list" => {
            result = json!({"tools": tools()});
        }
        "tools/call" => {
            let params = message.get("params").and_then(|v| v.as_object());
            let name = params
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let args = params
                .and_then(|p| p.get("arguments"))
                .and_then(|v| v.as_object())
                .cloned()
                .unwrap_or_default();
            let payload = tool_call(name, &args);
            let mut res = Map::new();
            match payload {
                Ok(data) => {
                    res.insert(
                        "content".into(),
                        json!([{"type": "text", "text": pretty(&data)}]),
                    );
                    res.insert("isError".into(), Value::Bool(false));
                }
                Err(exc) => {
                    res.insert(
                        "content".into(),
                        json!([{"type": "text", "text": format!("Error: {}", exc.0)}]),
                    );
                    res.insert("isError".into(), Value::Bool(true));
                }
            }
            result = Value::Object(res);
        }
        "notifications/initialized" | "notifications/cancelled" | "notifications/progress" => {
            return None;
        }
        "resources/list" => {
            result = json!({"resources": []});
        }
        "prompts/list" => {
            result = json!({"prompts": []});
        }
        _ => {
            if is_notification {
                return None;
            }
            let mut err_obj = Map::new();
            err_obj.insert("code".into(), Value::from(-32601));
            err_obj.insert(
                "message".into(),
                Value::String(format!("Method not found: {method}")),
            );
            let mut resp = Map::new();
            resp.insert("jsonrpc".into(), Value::String("2.0".into()));
            resp.insert("id".into(), msg_id.unwrap_or(Value::Null));
            resp.insert("error".into(), Value::Object(err_obj));
            return Some(Value::Object(resp));
        }
    }
    if is_notification {
        return None;
    }
    let mut resp = Map::new();
    resp.insert("jsonrpc".into(), Value::String("2.0".into()));
    resp.insert("id".into(), msg_id.unwrap_or(Value::Null));
    resp.insert("result".into(), result);
    Some(Value::Object(resp))
}

fn write_response(dst: &mut impl Write, value: &Value) -> std::io::Result<()> {
    let mut line = serde_json::to_string(value).unwrap_or_else(|_| "{}".into());
    line.push('\n');
    dst.write_all(line.as_bytes())?;
    dst.flush()
}

pub fn serve() {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let reader = stdin.lock();
    for line in reader.lines() {
        let Ok(line) = line else { break };
        let line = line.trim().to_string();
        if line.is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => {
                let _ = write_response(
                    &mut out,
                    &json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}}),
                );
                continue;
            }
        };
        let Some(obj) = message.as_object() else {
            continue;
        };
        let response = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(obj))) {
            Ok(r) => r,
            Err(exc) => {
                let msg = if let Some(s) = exc.downcast_ref::<&str>() {
                    s.to_string()
                } else if let Some(s) = exc.downcast_ref::<String>() {
                    s.clone()
                } else {
                    "Internal error".to_string()
                };
                Some(json!({"jsonrpc": "2.0", "id": obj.get("id").cloned().unwrap_or(Value::Null), "error": {"code": -32603, "message": msg}}))
            }
        };
        if let Some(resp) = response {
            if write_response(&mut out, &resp).is_err() {
                break;
            }
        }
    }
}

#[allow(dead_code)]
fn _unused() {
    let _ = ProjectError("x".into());
    let _ = Result::<()>::Ok(());
}
