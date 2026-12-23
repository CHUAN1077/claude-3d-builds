//! Project state, parametric model builds, versioning, and mesh loading.

use crate::materials::{
    default_print, resolve_material, resolve_printer, Material,
};
use crate::brep::{save_brep, sidecar_path};
use crate::mesh::{read_stl, write_stl, Mesh};
use crate::model::{evaluate_model, model_defaults as model_defaults_impl};
use crate::templates::get_template;
use crate::util::{
    ctx, err, json_f64, now_iso, num, palette_color, read_json, round_to, round_val, safe_name,
    write_json, ProjectError, Result,
};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const SCHEMA: &str = "claude3d/1";
pub const BUILD_FILE: &str = "build.json";
pub const MODEL_FILE: &str = "model.rhai";
pub const LEGACY_MODEL_FILE: &str = "model.py";
pub const VERSIONS_DIR: &str = "versions";
pub const OUT_DIR: &str = "out";
pub const DEFAULT_TOLERANCE: f64 = 0.05;
pub const DEFAULT_ANGULAR_TOLERANCE: f64 = 0.2;

pub fn expand_tilde(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if s == "~" {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home);
        }
    } else if let Some(rest) = s.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    }
    path.to_path_buf()
}

pub fn abs_path(path: &Path) -> PathBuf {
    let p = expand_tilde(path);
    let abs = if p.is_absolute() {
        p
    } else {
        std::env::current_dir().unwrap_or_default().join(p)
    };
    std::fs::canonicalize(&abs).unwrap_or(abs)
}

// --------------------------------------------------------------------------- paths / state

pub fn find_project(start: Option<&Path>) -> Result<PathBuf> {
    let raw = match start {
        Some(p) => abs_path(p),
        None => {
            let cwd = std::env::current_dir().unwrap_or_default();
            std::fs::canonicalize(&cwd).unwrap_or(cwd)
        }
    };
    let p = if raw.is_file() {
        raw.parent().map(|x| x.to_path_buf()).unwrap_or(raw.clone())
    } else {
        raw
    };
    for cand in p.ancestors() {
        if cand.join(BUILD_FILE).is_file() {
            return Ok(cand.to_path_buf());
        }
    }
    err(format!(
        "No {BUILD_FILE} found in {} or its parents. Run `claude3d init <name>` first, or pass -C <dir>.",
        p.display()
    ))
}

pub fn load_state(project: &Path) -> Result<Value> {
    let state = read_json(&project.join(BUILD_FILE), None)?;
    let schema_ok = state
        .as_object()
        .map(|o| o.get("schema").and_then(|s| s.as_str()) == Some(SCHEMA))
        .unwrap_or(false);
    if !schema_ok {
        return err(format!(
            "{BUILD_FILE} has an unknown schema. Expected {SCHEMA}."
        ));
    }
    let mut state = state;
    let obj = state.as_object_mut().unwrap();
    obj.entry("versions").or_insert_with(|| Value::Array(vec![]));
    obj.entry("tests").or_insert_with(|| Value::Array(vec![]));
    obj.entry("params").or_insert_with(|| Value::Object(Map::new()));
    obj.entry("colors").or_insert_with(|| Value::Object(Map::new()));
    obj.entry("parts").or_insert_with(|| Value::Array(vec![]));
    obj.entry("shopping_list").or_insert_with(|| Value::Array(vec![]));
    obj.entry("steps").or_insert_with(|| Value::Array(vec![]));
    obj.entry("notes").or_insert_with(|| Value::String(String::new()));
    obj.entry("print").or_insert_with(|| default_print("fdm"));
    obj.entry("material_properties").or_insert_with(|| Value::Object(Map::new()));
    obj.entry("version").or_insert_with(|| Value::from(0));
    Ok(state)
}

pub fn save_state(project: &Path, state: &mut Value) -> Result<()> {
    if let Some(obj) = state.as_object_mut() {
        obj.insert("updated".into(), Value::String(now_iso()));
    }
    write_json(&project.join(BUILD_FILE), state)
}

pub fn version_dir(project: &Path, version: i64) -> PathBuf {
    project.join(VERSIONS_DIR).join(format!("v{version}"))
}

pub fn version_meta(project: &Path, version: i64) -> Result<Value> {
    let meta_path = version_dir(project, version).join("meta.json");
    if !meta_path.is_file() {
        return err(format!("Version v{version} does not exist."));
    }
    read_json(&meta_path, None)
}

pub fn current_version(state: &Value) -> i64 {
    state.get("version").and_then(|v| v.as_i64()).unwrap_or(0)
}

pub fn current_meta(project: &Path, state: Option<&Value>) -> Result<Value> {
    let owned;
    let st = match state {
        Some(s) => s,
        None => {
            owned = load_state(project)?;
            &owned
        }
    };
    let v = current_version(st);
    if v < 1 {
        return err("No build exists yet. Run `claude3d build` first.");
    }
    version_meta(project, v)
}

// --------------------------------------------------------------------------- init

#[derive(Debug, Clone)]
pub struct InitOptions {
    pub name: String,
    pub description: String,
    pub process: String,
    pub material: String,
    pub printer: String,
    pub bed: Option<Vec<f64>>,
    pub nozzle: Option<f64>,
    pub template: String,
    pub force: bool,
    pub template_explicit: bool,
}

impl Default for InitOptions {
    fn default() -> Self {
        InitOptions {
            name: String::new(),
            description: String::new(),
            process: "fdm".into(),
            material: "PLA".into(),
            printer: "generic".into(),
            bed: None,
            nozzle: None,
            template: "minimal".into(),
            force: false,
            template_explicit: false,
        }
    }
}

pub fn init_project(directory: &Path, opts: &InitOptions) -> Result<Value> {
    let abs = expand_tilde(directory);
    let _ = std::fs::create_dir_all(&abs);
    let root = std::fs::canonicalize(&abs).unwrap_or(abs);
    if !crate::materials::valid_process(&opts.process) {
        return err(format!(
            "Unknown process {:?}. Choose one of: {}.",
            opts.process,
            crate::materials::process_names().join(", ")
        ));
    }
    if opts.name.trim().is_empty() {
        return err("A project name is required.");
    }
    let existing = root.join(BUILD_FILE).is_file();
    if existing && !opts.force {
        return err(format!(
            "{} already exists. Use --force to reset build.json (this resets versions and tests).",
            root.join(BUILD_FILE).display()
        ));
    }
    let model_path = root.join(MODEL_FILE);
    if opts.template_explicit || !model_path.exists() {
        let model_source = get_template(&opts.template)?;
        if opts.template_explicit || !existing {
            ctx(
                std::fs::write(&model_path, model_source),
                &format!("Cannot write {}", model_path.display()),
            )?;
        }
    }
    let mat = resolve_material(&opts.material, None)?;
    let bed_arr = match &opts.bed {
        Some(v) => {
            if v.len() != 3 {
                return err("Bed size must be three positive numbers: X Y Z in mm.");
            }
            Some([v[0], v[1], v[2]])
        }
        None => None,
    };
    let prn = resolve_printer(&opts.printer, bed_arr, opts.nozzle)?;
    let printing = default_print(&opts.process);
    let now = now_iso();
    let mut state = Map::new();
    state.insert("schema".into(), Value::String(SCHEMA.into()));
    state.insert("name".into(), Value::String(opts.name.trim().into()));
    state.insert(
        "description".into(),
        Value::String(opts.description.trim().into()),
    );
    state.insert("process".into(), Value::String(opts.process.clone()));
    state.insert("material".into(), Value::String(mat.name.clone()));
    state.insert("material_properties".into(), Value::Object(Map::new()));
    state.insert("printer".into(), prn.to_json());
    state.insert("print".into(), printing);
    state.insert("params".into(), Value::Object(Map::new()));
    state.insert("colors".into(), Value::Object(Map::new()));
    state.insert("version".into(), Value::from(0));
    state.insert("versions".into(), Value::Array(vec![]));
    state.insert("parts".into(), Value::Array(vec![]));
    state.insert("totals".into(), Value::Object(Map::new()));
    state.insert("tests".into(), Value::Array(vec![]));
    state.insert("shopping_list".into(), Value::Array(vec![]));
    state.insert("steps".into(), Value::Array(vec![]));
    state.insert("notes".into(), Value::String(String::new()));
    state.insert("created".into(), Value::String(now.clone()));
    state.insert("updated".into(), Value::String(now));
    let mut state = Value::Object(state);
    save_state(&root, &mut state)?;
    let mut res = Map::new();
    res.insert(
        "project".into(),
        Value::String(root.to_string_lossy().into_owned()),
    );
    res.insert("state".into(), state);
    res.insert(
        "model".into(),
        Value::String(model_path.to_string_lossy().into_owned()),
    );
    Ok(Value::Object(res))
}

// --------------------------------------------------------------------------- model helpers

pub fn model_defaults(project: &Path) -> Result<Map<String, Value>> {
    model_defaults_impl(project)
}

fn sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    format!("{:x}", hasher.finalize())
}

// --------------------------------------------------------------------------- measurement

pub fn measure_mesh(mesh: &Mesh, name: &str, color: &str, density: f64) -> Value {
    let (mn, mx) = mesh.bounds();
    let size = [mx.x - mn.x, mx.y - mn.y, mx.z - mn.z];
    let volume = mesh.volume();
    let area = mesh.area();
    let mut m = Map::new();
    m.insert("name".into(), Value::String(name.into()));
    m.insert("color".into(), Value::String(color.into()));
    m.insert(
        "bbox_mm".into(),
        Value::Array(vec![
            round_val(size[0], 3),
            round_val(size[1], 3),
            round_val(size[2], 3),
        ]),
    );
    m.insert(
        "bbox_min".into(),
        Value::Array(vec![
            round_val(mn.x, 3),
            round_val(mn.y, 3),
            round_val(mn.z, 3),
        ]),
    );
    m.insert(
        "bbox_max".into(),
        Value::Array(vec![
            round_val(mx.x, 3),
            round_val(mx.y, 3),
            round_val(mx.z, 3),
        ]),
    );
    m.insert("volume_mm3".into(), round_val(volume, 2));
    m.insert("area_mm2".into(), round_val(area, 2));
    m.insert("mass_g".into(), round_val(volume / 1000.0 * density, 2));
    m.insert("solids".into(), Value::from(mesh.solids() as i64));
    m.insert("is_valid".into(), Value::Bool(mesh.is_valid()));
    Value::Object(m)
}

// --------------------------------------------------------------------------- build

pub fn build_project(
    project: &Path,
    message: &str,
    overrides: Option<&Map<String, Value>>,
    tolerance: f64,
    angular_tolerance: f64,
) -> Result<Value> {
    let root = abs_path(project);
    let mut state = load_state(&root)?;
    if let Some(ov) = overrides {
        if !ov.is_empty() {
            let mut params = state
                .get("params")
                .and_then(|v| v.as_object())
                .cloned()
                .unwrap_or_default();
            for (k, v) in ov {
                params.insert(k.clone(), v.clone());
            }
            state
                .as_object_mut()
                .unwrap()
                .insert("params".into(), Value::Object(params));
        }
    }
    let mat_name = state
        .get("material")
        .and_then(|v| v.as_str())
        .unwrap_or("PLA");
    let mat_overrides = state.get("material_properties").and_then(|v| v.as_object());
    let mat: Material = resolve_material(mat_name, mat_overrides)?;

    let evaluation = evaluate_model(&root, &state, None)?;
    let mut warnings: Vec<String> = Vec::new();
    let mut parts_summary: Vec<Value> = Vec::new();
    let mut meshes: std::collections::HashMap<String, Mesh> = std::collections::HashMap::new();
    for part in &evaluation.parts {
        let mesh = part.shape.mesh();
        let info = measure_mesh(&mesh, &part.key, &part.color, mat.density);
        let vol = info.get("volume_mm3").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let solids = info.get("solids").and_then(|v| v.as_i64()).unwrap_or(0);
        if vol <= 0.0 || solids < 1 {
            return err(format!(
                "Part {:?} is not a solid (volume={} mm^3, solids={}). Check the boolean operations in model.rhai.",
                part.key, vol, solids
            ));
        }
        let valid = info.get("is_valid").and_then(|v| v.as_bool()).unwrap_or(false);
        if !valid {
            warnings.push(format!(
                "Part {:?} fails the CAD validity check. Check the geometry before printing.",
                part.key
            ));
        }
        meshes.insert(part.key.clone(), mesh);
        parts_summary.push(info);
    }

    let mut existing: Vec<i64> = state
        .get("versions")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|e| e.get("version").and_then(|v| v.as_i64()))
                .collect()
        })
        .unwrap_or_default();
    let vroot = root.join(VERSIONS_DIR);
    if vroot.is_dir() {
        if let Ok(rd) = std::fs::read_dir(&vroot) {
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if let Some(rest) = name.strip_prefix('v') {
                    if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
                        if let Ok(n) = rest.parse::<i64>() {
                            existing.push(n);
                        }
                    }
                }
            }
        }
    }
    existing.push(current_version(&state));
    let version = existing.into_iter().max().unwrap_or(0) + 1;
    let vdir = version_dir(&root, version);
    if vdir.exists() {
        ctx(
            std::fs::remove_dir_all(&vdir),
            &format!("Cannot clear {}", vdir.display()),
        )?;
    }
    ctx(
        std::fs::create_dir_all(vdir.join("parts")),
        "Cannot create version folder",
    )?;

    let model_source = ctx(
        std::fs::read_to_string(root.join(MODEL_FILE)),
        &format!("Cannot read {}", root.join(MODEL_FILE).display()),
    )?;
    ctx(
        std::fs::write(vdir.join(MODEL_FILE), &model_source),
        "Cannot save model snapshot",
    )?;
    write_json(&vdir.join("params.json"), &evaluation.params)?;

    for (idx, info) in parts_summary.iter_mut().enumerate() {
        let key = info
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("part")
            .to_string();
        let mesh = meshes.get(&key).unwrap();
        let stl_path = vdir.join("parts").join(format!("{key}.stl"));
        ctx(
            write_stl(&stl_path, mesh),
            &format!("STL export failed for {}", stl_path.display()),
        )?;
        let sidecar = sidecar_path(&stl_path);
        save_brep(&sidecar, &evaluation.parts[idx].shape)?;
        let obj = info.as_object_mut().unwrap();
        obj.insert("file".into(), Value::String(format!("parts/{key}.stl")));
        obj.insert("triangles".into(), Value::from(mesh.faces.len() as i64));
        obj.insert("watertight".into(), Value::Bool(mesh.watertight()));
    }

    let sum_f = |key: &str| -> f64 {
        parts_summary
            .iter()
            .filter_map(|p| p.get(key).and_then(|v| v.as_f64()))
            .sum::<f64>()
    };
    let sum_i = |key: &str| -> i64 {
        parts_summary
            .iter()
            .filter_map(|p| p.get(key).and_then(|v| v.as_i64()))
            .sum::<i64>()
    };
    let mut all_min = [f64::INFINITY; 3];
    let mut all_max = [f64::NEG_INFINITY; 3];
    for p in &parts_summary {
        for i in 0..3 {
            let mn = p.get("bbox_min").and_then(|v| v.get(i)).and_then(|v| v.as_f64()).unwrap_or(0.0);
            let mx = p.get("bbox_max").and_then(|v| v.get(i)).and_then(|v| v.as_f64()).unwrap_or(0.0);
            all_min[i] = all_min[i].min(mn);
            all_max[i] = all_max[i].max(mx);
        }
    }
    let mut totals = Map::new();
    totals.insert("part_count".into(), Value::from(parts_summary.len() as i64));
    totals.insert("volume_mm3".into(), round_val(sum_f("volume_mm3"), 1));
    totals.insert("area_mm2".into(), round_val(sum_f("area_mm2"), 1));
    totals.insert("mass_g".into(), round_val(sum_f("mass_g"), 1));
    totals.insert("triangles".into(), Value::from(sum_i("triangles")));
    totals.insert(
        "bbox_mm".into(),
        Value::Array(vec![
            round_val(all_max[0] - all_min[0], 3),
            round_val(all_max[1] - all_min[1], 3),
            round_val(all_max[2] - all_min[2], 3),
        ]),
    );
    totals.insert(
        "bbox_min".into(),
        Value::Array(all_min.iter().map(|v| round_val(*v, 3)).collect()),
    );
    totals.insert(
        "bbox_max".into(),
        Value::Array(all_max.iter().map(|v| round_val(*v, 3)).collect()),
    );
    let totals = Value::Object(totals);

    let created = now_iso();
    let mut meta = Map::new();
    meta.insert("version".into(), Value::from(version));
    meta.insert("created".into(), Value::String(created.clone()));
    meta.insert("message".into(), Value::String(message.to_string()));
    meta.insert("params".into(), evaluation.params.clone());
    meta.insert(
        "overrides".into(),
        state
            .get("params")
            .cloned()
            .unwrap_or_else(|| Value::Object(Map::new())),
    );
    meta.insert("parts".into(), Value::Array(parts_summary.clone()));
    meta.insert("totals".into(), totals.clone());
    meta.insert("model_sha256".into(), Value::String(sha256_hex(&model_source)));
    let mut ms = Map::new();
    ms.insert("tolerance_mm".into(), num(tolerance));
    ms.insert("angular_tolerance_rad".into(), num(angular_tolerance));
    meta.insert("mesh_settings".into(), Value::Object(ms));
    meta.insert(
        "warnings".into(),
        Value::Array(warnings.iter().map(|w| Value::String(w.clone())).collect()),
    );
    let meta = Value::Object(meta);
    write_json(&vdir.join("meta.json"), &meta)?;

    {
        let saved_overrides = state
            .get("params")
            .cloned()
            .unwrap_or_else(|| Value::Object(Map::new()));
        let model_sha = meta
            .get("model_sha256")
            .cloned()
            .unwrap_or(Value::Null);
        let mut entry = Map::new();
        entry.insert("version".into(), Value::from(version));
        entry.insert("created".into(), Value::String(created));
        entry.insert("message".into(), Value::String(message.to_string()));
        entry.insert("overrides".into(), saved_overrides);
        entry.insert("totals".into(), totals.clone());
        entry.insert("model_sha256".into(), model_sha);
        let obj = state.as_object_mut().unwrap();
        obj.insert("version".into(), Value::from(version));
        obj.insert("parts".into(), Value::Array(parts_summary.clone()));
        obj.insert("totals".into(), totals.clone());
        let versions = obj
            .entry("versions")
            .or_insert_with(|| Value::Array(vec![]));
        if let Some(arr) = versions.as_array_mut() {
            arr.push(Value::Object(entry));
        }
    }
    save_state(&root, &mut state)?;

    let stale_tests: Vec<Value> = state
        .get("tests")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|t| t.get("version").and_then(|v| v.as_i64()) != Some(version))
                .filter_map(|t| t.get("id").cloned())
                .collect()
        })
        .unwrap_or_default();
    let mut result = Map::new();
    result.insert("version".into(), Value::from(version));
    result.insert("message".into(), Value::String(message.to_string()));
    result.insert("params".into(), evaluation.params);
    result.insert("parts".into(), Value::Array(parts_summary));
    result.insert("totals".into(), totals);
    result.insert(
        "warnings".into(),
        Value::Array(warnings.into_iter().map(Value::String).collect()),
    );
    result.insert("warnings_note".into(), Value::String(String::new()));
    result.insert("stale_tests".into(), Value::Array(stale_tests));
    Ok(Value::Object(result))
}

fn python_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        Value::Null => "None".into(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

pub fn set_params(project: &Path, changes: &Map<String, Value>, message: Option<&str>) -> Result<Value> {
    let root = abs_path(project);
    let mut state = load_state(&root)?;
    if changes.is_empty() {
        return err("No parameter changes given. Use key=value.");
    }
    let defaults = model_defaults(&root)?;
    let unknown: Vec<String> = changes
        .keys()
        .filter(|k| !defaults.contains_key(*k))
        .cloned()
        .collect();
    let mut params = state
        .get("params")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    for (k, v) in changes {
        params.insert(k.clone(), v.clone());
    }
    state
        .as_object_mut()
        .unwrap()
        .insert("params".into(), Value::Object(params));
    let msg = match message {
        Some(m) if !m.is_empty() => m.to_string(),
        _ => {
            let parts: Vec<String> = changes
                .iter()
                .map(|(k, v)| format!("{k}={}", python_str(v)))
                .collect();
            format!("Set {}", parts.join(", "))
        }
    };
    save_state(&root, &mut state)?;
    let mut result = build_project(&root, &msg, None, DEFAULT_TOLERANCE, DEFAULT_ANGULAR_TOLERANCE)?;
    if !unknown.is_empty() {
        if let Some(w) = result.get_mut("warnings").and_then(|v| v.as_array_mut()) {
            w.push(Value::String(format!(
                "These keys are not in params: {}. build(p) received them anyway.",
                unknown.join(", ")
            )));
        }
    }
    Ok(result)
}

pub fn restore_version(project: &Path, version: i64) -> Result<Value> {
    let root = abs_path(project);
    let mut state = load_state(&root)?;
    let vdir = version_dir(&root, version);
    let meta = version_meta(&root, version)?;
    let snap_model = vdir.join(MODEL_FILE);
    if !snap_model.is_file() {
        return err(format!("Version v{version} has no {MODEL_FILE}."));
    }
    ctx(
        std::fs::copy(&snap_model, root.join(MODEL_FILE)),
        "Cannot restore model snapshot",
    )?;
    let overrides = meta
        .get("overrides")
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()));
    state.as_object_mut().unwrap().insert("params".into(), overrides);
    save_state(&root, &mut state)?;
    build_project(
        &root,
        &format!("Restored v{version}"),
        None,
        DEFAULT_TOLERANCE,
        DEFAULT_ANGULAR_TOLERANCE,
    )
}

pub fn list_versions(project: &Path) -> Result<Vec<Value>> {
    let root = abs_path(project);
    let state = load_state(&root)?;
    let mut out = Vec::new();
    for entry in state
        .get("versions")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
    {
        if let Some(v) = entry.get("version").and_then(|v| v.as_i64()) {
            if version_dir(&root, v).join("meta.json").is_file() {
                out.push(entry);
            }
        }
    }
    Ok(out)
}

// --------------------------------------------------------------------------- tests

pub fn record_test(
    project: &Path,
    kind: &str,
    name: &str,
    result: Value,
    summary: &str,
    render: Option<String>,
) -> Result<Value> {
    let root = abs_path(project);
    let mut state = load_state(&root)?;
    let id = format!(
        "t{}",
        state
            .get("tests")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0)
            + 1
    );
    let mut test = Map::new();
    test.insert("id".into(), Value::String(id));
    test.insert("kind".into(), Value::String(kind.into()));
    test.insert("name".into(), Value::String(name.into()));
    test.insert("version".into(), Value::from(current_version(&state)));
    test.insert("created".into(), Value::String(now_iso()));
    test.insert("summary".into(), Value::String(summary.into()));
    test.insert("result".into(), result);
    test.insert(
        "render".into(),
        match render {
            Some(r) => Value::String(r),
            None => Value::Null,
        },
    );
    let test = Value::Object(test);
    let obj = state.as_object_mut().unwrap();
    let tests = obj.entry("tests").or_insert_with(|| Value::Array(vec![]));
    if let Some(arr) = tests.as_array_mut() {
        arr.push(test.clone());
    }
    save_state(&root, &mut state)?;
    Ok(test)
}

pub fn test_is_stale(test: &Value, state: &Value) -> bool {
    test.get("version").and_then(|v| v.as_i64()).unwrap_or(0) != current_version(state)
}

// --------------------------------------------------------------------------- meshes

#[derive(Clone)]
pub struct LoadedPart {
    pub info: Value,
    pub mesh: Mesh,
    pub mesh_path: PathBuf,
    pub version: i64,
}

pub fn load_meshes(project: &Path, version: Option<i64>) -> Result<Vec<LoadedPart>> {
    let root = abs_path(project);
    let state = load_state(&root)?;
    let v = match version {
        Some(x) => x,
        None => current_version(&state),
    };
    if v < 1 {
        return err("No build exists yet. Run `claude3d build` first.");
    }
    let meta = version_meta(&root, v)?;
    let vdir = version_dir(&root, v);
    let mut parts = Vec::new();
    for info in meta
        .get("parts")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
    {
        let name = info
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("part")
            .to_string();
        let file = info
            .get("file")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let stl = vdir.join(&file);
        if !stl.is_file() {
            return err(format!("Missing mesh file for part {name:?}: {}", stl.display()));
        }
        let mesh = read_stl(&stl)
            .map_err(|e| ProjectError(format!("Cannot read mesh for part {name:?}: {e}")))?;
        parts.push(LoadedPart {
            info,
            mesh,
            mesh_path: stl,
            version: v,
        });
    }
    Ok(parts)
}

pub fn project_info(project: &Path) -> Result<Value> {
    let root = abs_path(project);
    let state = load_state(&root)?;
    let v = current_version(&state);
    let mut info = Map::new();
    info.insert(
        "project".into(),
        Value::String(root.to_string_lossy().into_owned()),
    );
    info.insert("name".into(), state.get("name").cloned().unwrap_or(Value::Null));
    info.insert(
        "description".into(),
        state.get("description").cloned().unwrap_or(Value::Null),
    );
    info.insert("process".into(), state.get("process").cloned().unwrap_or(Value::Null));
    info.insert("material".into(), state.get("material").cloned().unwrap_or(Value::Null));
    info.insert("printer".into(), state.get("printer").cloned().unwrap_or(Value::Null));
    info.insert("print".into(), state.get("print").cloned().unwrap_or(Value::Null));
    info.insert("version".into(), Value::from(v));
    info.insert(
        "version_count".into(),
        Value::from(
            state
                .get("versions")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0) as i64,
        ),
    );
    info.insert("params".into(), state.get("params").cloned().unwrap_or(Value::Null));
    let tests: Vec<Value> = state
        .get("tests")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .map(|t| {
                    let mut row = Map::new();
                    for k in ["id", "kind", "name", "version", "summary"] {
                        row.insert(k.into(), t.get(k).cloned().unwrap_or(Value::Null));
                    }
                    row.insert("stale".into(), Value::Bool(test_is_stale(t, &state)));
                    Value::Object(row)
                })
                .collect()
        })
        .unwrap_or_default();
    info.insert("tests".into(), Value::Array(tests));
    info.insert(
        "has_steps".into(),
        Value::Bool(
            state
                .get("steps")
                .and_then(|v| v.as_array())
                .map(|a| !a.is_empty())
                .unwrap_or(false),
        ),
    );
    info.insert(
        "shopping_items".into(),
        Value::from(
            state
                .get("shopping_list")
                .and_then(|v| v.as_array())
                .map(|a| a.len())
                .unwrap_or(0) as i64,
        ),
    );
    if v >= 1 {
        let meta = version_meta(&root, v)?;
        info.insert(
            "model_sha256".into(),
            meta.get("model_sha256").cloned().unwrap_or(Value::Null),
        );
        info.insert("versions".into(), Value::Array(list_versions(&root)?));
    }
    Ok(Value::Object(info))
}

pub fn print_estimate_for_state(state: &Value, totals: &Value) -> Result<Value> {
    crate::materials::print_estimate_for_state(state, totals)
}

#[allow(dead_code)]
pub fn estimate_for_state_from_meta(state: &Value, meta: &Value) -> Result<Value> {
    let totals = meta.get("totals").cloned().unwrap_or(Value::Null);
    let _ = json_f64(totals.get("volume_mm3"), 0.0);
    crate::materials::print_estimate_for_state(state, &totals)
}

// Keep these helpers referenced so future modules can use them without warnings.
#[allow(dead_code)]
fn _unused_helpers() {
    let _ = palette_color(0);
    let _ = round_to(1.0, 0);
    let _ = safe_name("x", "y");
}

#[allow(dead_code)]
pub fn current_meta_parts(project: &Path) -> Result<Vec<Value>> {
    let meta = current_meta(project, None)?;
    Ok(meta
        .get("parts")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default())
}
