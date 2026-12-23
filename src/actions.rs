//! High-level actions shared by the CLI and the MCP server.

use crate::export;
use crate::materials::{
    process_label, resolve_material, resolve_printer, valid_process, PROCESSES,
};
use crate::measure;
use crate::physics;
use crate::plan;
use crate::project::{
    abs_path, build_project, current_version, init_project, load_meshes, load_state,
    print_estimate_for_state, project_info, restore_version, save_state, set_params, version_meta,
    InitOptions, DEFAULT_ANGULAR_TOLERANCE, DEFAULT_TOLERANCE, MODEL_FILE, OUT_DIR,
};
use crate::render::{self, RenderOpts, RenderPart};
use crate::stress;
use crate::templates::{get_template, TEMPLATE_NAMES};
use crate::util::{ctx, err, fmt_size, parse_force, rel_to, safe_name, ProjectError, Result};
use crate::viewer::ensure_viewer;
use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};

fn with_viewer(project: &Path, result: Value) -> Value {
    let _ = ensure_viewer(project, None, None, None);
    result
}

fn path_arg(project: &Path) -> PathBuf {
    abs_path(project)
}

pub fn action_init(
    directory: &Path,
    name: &str,
    description: &str,
    process: &str,
    material: &str,
    printer: &str,
    bed: Option<Vec<f64>>,
    nozzle: Option<f64>,
    template: &str,
    force: bool,
    template_explicit: bool,
) -> Result<Value> {
    let opts = InitOptions {
        name: name.to_string(),
        description: description.to_string(),
        process: process.to_string(),
        material: material.to_string(),
        printer: printer.to_string(),
        bed,
        nozzle,
        template: template.to_string(),
        force,
        template_explicit,
    };
    let res = init_project(directory, &opts)?;
    let proj_path = res
        .get("project")
        .and_then(|v| v.as_str())
        .map(PathBuf::from)
        .unwrap_or_else(|| path_arg(directory));
    Ok(with_viewer(&proj_path, res))
}

pub fn action_import(project: &Path, source: &str, force: bool) -> Result<Value> {
    let root = path_arg(project);
    let source = source.trim();
    if source.is_empty() {
        return err("Missing file path to import. Give a .stl or .3mf file.");
    }
    let raw = crate::project::expand_tilde(Path::new(source));
    let src = if raw.is_absolute() {
        raw
    } else {
        let cwd_path = abs_path(&raw);
        if cwd_path.is_file() {
            cwd_path
        } else {
            let in_project = root.join(&raw);
            if in_project.is_file() {
                abs_path(&in_project)
            } else {
                cwd_path
            }
        }
    };
    if !src.is_file() {
        return err(format!("File not found: {}", src.display()));
    }
    let ext = src
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext != "stl" && ext != "3mf" {
        return err(format!(
            "Unsupported file type {:?}. Use a .stl or .3mf file.",
            ext
        ));
    }
    let parts = crate::import::load_parts(&src).map_err(ProjectError)?;
    for part in &parts {
        let mesh = part.shape.mesh();
        if mesh.faces.is_empty() || mesh.volume() <= 1e-6 {
            return err(format!(
                "Imported part {:?} has no solid volume. Check the mesh or file units.",
                part.name
            ));
        }
    }
    let model_path = root.join(MODEL_FILE);
    let existing = fs::read_to_string(&model_path).ok();
    if let Some(old) = &existing {
        if !force {
            let starter = TEMPLATE_NAMES
                .iter()
                .any(|n| get_template(n).map(|t| t == *old).unwrap_or(false));
            let state = load_state(&root)?;
            let v = current_version(&state);
            if !(v == 0 && starter) {
                return err(
                    "Project already has a model.rhai. Use --force to replace it, or edit model.rhai and call import_stl/import_3mf directly.",
                );
            }
        }
    }
    let file_name = src
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("import")
        .to_string();
    let raw_stem = Path::new(&file_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("import");
    let stem = safe_name(raw_stem, "import");
    let part_key = safe_name(raw_stem, "part");
    let dest_name = format!("{stem}.{ext}");
    let imports_dir = root.join("imports");
    ctx(fs::create_dir_all(&imports_dir), "Cannot create imports folder")?;
    let dest = imports_dir.join(&dest_name);
    let same = fs::canonicalize(&src).ok() == fs::canonicalize(&dest).ok();
    if !same {
        ctx(fs::copy(&src, &dest), "Cannot copy import file")?;
    }
    let rel_file = format!("imports/{dest_name}");
    let model_source = crate::import::import_model_source(&ext, &rel_file, &part_key);
    ctx(fs::write(&model_path, &model_source), "Cannot write model.rhai")?;
    let build = match build_project(
        &root,
        &format!("Import {file_name}"),
        None,
        DEFAULT_TOLERANCE,
        DEFAULT_ANGULAR_TOLERANCE,
    ) {
        Ok(v) => v,
        Err(e) => {
            match &existing {
                Some(old) => {
                    let _ = fs::write(&model_path, old);
                }
                None => {
                    let _ = fs::remove_file(&model_path);
                }
            }
            return Err(e);
        }
    };
    let mut res = Map::new();
    res.insert(
        "source".into(),
        Value::String(src.to_string_lossy().into_owned()),
    );
    res.insert("file".into(), Value::String(rel_file));
    res.insert("model".into(), Value::String(MODEL_FILE.to_string()));
    res.insert(
        "parts".into(),
        Value::Array(
            parts
                .iter()
                .map(|p| Value::String(p.name.clone()))
                .collect(),
        ),
    );
    res.insert("build".into(), build);
    Ok(with_viewer(&root, Value::Object(res)))
}

pub fn action_build(
    project: &Path,
    message: &str,
    params: Option<&Map<String, Value>>,
) -> Result<Value> {
    let res = build_project(
        project,
        message,
        params,
        DEFAULT_TOLERANCE,
        DEFAULT_ANGULAR_TOLERANCE,
    )?;
    Ok(with_viewer(project, res))
}

pub fn action_set(
    project: &Path,
    changes: &Map<String, Value>,
    message: Option<&str>,
) -> Result<Value> {
    let res = set_params(project, changes, message)?;
    Ok(with_viewer(project, res))
}

pub fn action_measure(
    project: &Path,
    thickness: bool,
    samples: usize,
) -> Result<Value> {
    let res = measure::measure_project(project, None, thickness, samples, 0.8)?;
    Ok(with_viewer(project, res))
}

pub fn action_check(
    project: &Path,
    printer: Option<&str>,
    overhang: f64,
    part: Option<&str>,
) -> Result<Value> {
    let res = crate::printcheck::check_project(project, printer, overhang, part)?;
    Ok(with_viewer(project, res))
}

#[allow(clippy::too_many_arguments)]
pub fn action_render(
    project: &Path,
    views: Option<&str>,
    section: Option<&str>,
    explode: f64,
    grid: bool,
    wireframe: bool,
    compare: Option<i64>,
    out: Option<&str>,
    width: usize,
    height: usize,
    supersample: usize,
) -> Result<Value> {
    let root = path_arg(project);
    let state = load_state(&root)?;
    let v = current_version(&state);
    if v < 1 {
        return err("No build exists yet. Run `claude3d build` first.");
    }
    let loaded = load_meshes(&root, Some(v))?;
    let parts: Vec<RenderPart> = loaded.iter().map(RenderPart::from_loaded).collect();
    let views_list = render::parse_views(views)?;
    let sec = render::parse_section(section)?;
    let out_dir = root.join(OUT_DIR);
    ctx(fs::create_dir_all(&out_dir), "Cannot create output folder")?;
    let meta = version_meta(&root, v)?;
    let totals = meta.get("totals").cloned().unwrap_or(Value::Object(Map::new()));
    let process = state
        .get("process")
        .and_then(|v| v.as_str())
        .unwrap_or("general");
    let bbox: Vec<f64> = totals
        .get("bbox_mm")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_f64()).collect())
        .unwrap_or_else(|| vec![0.0, 0.0, 0.0]);
    let material = state.get("material").and_then(|v| v.as_str()).unwrap_or("");
    let subtitle = format!(
        "{} mm | {} | {}",
        fmt_size(&bbox),
        material,
        process_label(process)
    );

    if let Some(old_v) = compare {
        if old_v < 1 || old_v == v {
            return err(format!(
                "Pick a different existing version to compare with (current is v{v})."
            ));
        }
        let old_loaded = load_meshes(&root, Some(old_v))?;
        let old_parts: Vec<RenderPart> = old_loaded.iter().map(RenderPart::from_loaded).collect();
        let target = match out {
            Some(o) if !o.is_empty() => {
                let p = PathBuf::from(o);
                if p.is_absolute() {
                    p
                } else {
                    root.join(p)
                }
            }
            _ => out_dir.join(format!("compare_v{old_v}_v{v}.png")),
        };
        let sub = format!("red = v{old_v} only | green = v{v} only");
        render::render_compare(
            &old_parts,
            &parts,
            &target,
            &views_list,
            width,
            height,
            "Version compare",
            Some(&sub),
            &format!("v{old_v}"),
            &format!("v{v}"),
        )?;
        let mut res = Map::new();
        res.insert("version".into(), Value::from(v));
        res.insert("compare".into(), Value::from(old_v));
        res.insert(
            "views".into(),
            Value::Array(views_list.iter().cloned().map(Value::String).collect()),
        );
        res.insert(
            "files".into(),
            Value::Array(vec![Value::String(rel_to(&root, &target))]),
        );
        res.insert(
            "path".into(),
            Value::String(target.to_string_lossy().into_owned()),
        );
        return Ok(with_viewer(&root, Value::Object(res)));
    }

    let target = match out {
        Some(o) if !o.is_empty() => {
            let p = PathBuf::from(o);
            if p.is_absolute() {
                p
            } else {
                root.join(p)
            }
        }
        _ => out_dir.join(if views_list.len() == 1 {
            format!("views_v{v}_{}.png", views_list.join("_"))
        } else {
            format!("views_v{v}.png")
        }),
    };
    let state_name = state.get("name").and_then(|v| v.as_str()).unwrap_or("model");
    if views_list.len() == 1 {
        let mut opts = RenderOpts::default();
        opts.section = sec.clone();
        opts.explode = explode;
        opts.grid = grid;
        opts.wireframe = wireframe;
        opts.supersample = supersample.max(1);
        opts.title = Some(format!("{state_name} - v{v}"));
        opts.subtitle = None;
        opts.footer = Some(subtitle.clone());
        let img = render::render_view(&parts, &views_list[0], width, height, &opts)?;
        if let Some(parent) = target.parent() {
            ctx(fs::create_dir_all(parent), "Cannot create output folder")?;
        }
        img.save_png(&target)?;
    } else {
        let title = format!("{state_name} - v{v}");
        render::render_sheet(
            &parts,
            &target,
            &views_list,
            width,
            height,
            sec.as_ref(),
            explode,
            grid,
            wireframe,
            Some(&title),
            Some(&subtitle),
            supersample,
        )?;
    }
    let mut res = Map::new();
    res.insert("version".into(), Value::from(v));
    res.insert(
        "views".into(),
        Value::Array(views_list.iter().cloned().map(Value::String).collect()),
    );
    res.insert(
        "files".into(),
        Value::Array(vec![Value::String(rel_to(&root, &target))]),
    );
    res.insert(
        "path".into(),
        Value::String(target.to_string_lossy().into_owned()),
    );
    let section_val = match &sec {
        Some(s) => {
            let mut m = Map::new();
            m.insert(
                "axis".into(),
                Value::String(match s.axis {
                    0 => "x",
                    1 => "y",
                    _ => "z",
                }.to_string()),
            );
            m.insert("offset".into(), Value::from(s.offset));
            m.insert("keep".into(), Value::String(s.keep.clone()));
            Value::Object(m)
        }
        None => Value::Null,
    };
    res.insert("section".into(), section_val);
    res.insert("explode".into(), Value::from(explode));
    res.insert("grid".into(), Value::Bool(grid));
    res.insert("wireframe".into(), Value::Bool(wireframe));
    Ok(with_viewer(&root, Value::Object(res)))
}

pub fn action_try(
    project: &Path,
    kind: &str,
    params: &Map<String, Value>,
    do_render: bool,
) -> Result<Value> {
    let res = physics::try_test(project, kind, params, do_render)?;
    Ok(with_viewer(project, res))
}

#[allow(clippy::too_many_arguments)]
pub fn action_stress(
    project: &Path,
    part: &str,
    load: &Value,
    direction: &Value,
    axis: Option<&str>,
    fix: &str,
    sustained: bool,
    material_name: Option<&str>,
    n_slices: i64,
    target_sf: f64,
    modulus_mpa: Option<f64>,
    strength_mpa: Option<f64>,
    do_render: bool,
) -> Result<Value> {
    let load_n = parse_force(load)?;
    let res = stress::stress_test(
        project,
        part,
        load_n,
        direction,
        axis,
        fix,
        sustained,
        material_name,
        n_slices,
        target_sf,
        modulus_mpa,
        strength_mpa,
        do_render,
    )?;
    Ok(with_viewer(project, res))
}

pub fn action_versions(project: &Path) -> Result<Value> {
    let state = load_state(project)?;
    let cur = current_version(&state);
    let mut versions = Vec::new();
    for entry in crate::project::list_versions(project)? {
        let mut row = Map::new();
        row.insert(
            "version".into(),
            entry.get("version").cloned().unwrap_or(Value::Null),
        );
        row.insert(
            "created".into(),
            entry.get("created").cloned().unwrap_or(Value::Null),
        );
        row.insert(
            "message".into(),
            Value::String(
                entry
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
            ),
        );
        row.insert(
            "current".into(),
            Value::Bool(entry.get("version").and_then(|v| v.as_i64()) == Some(cur)),
        );
        let totals = entry.get("totals").cloned().unwrap_or(Value::Null);
        row.insert(
            "mass_g".into(),
            totals.get("mass_g").cloned().unwrap_or(Value::Null),
        );
        row.insert(
            "bbox_mm".into(),
            totals.get("bbox_mm").cloned().unwrap_or(Value::Null),
        );
        versions.push(Value::Object(row));
    }
    let mut res = Map::new();
    res.insert("current".into(), Value::from(cur));
    res.insert(
        "name".into(),
        state.get("name").cloned().unwrap_or(Value::Null),
    );
    res.insert("versions".into(), Value::Array(versions));
    Ok(with_viewer(project, Value::Object(res)))
}

pub fn action_restore(project: &Path, version: i64) -> Result<Value> {
    let res = restore_version(project, version)?;
    Ok(with_viewer(project, res))
}

pub fn action_export(project: &Path, formats: &str, out: Option<&str>) -> Result<Value> {
    let res = export::export_all(project, formats, out)?;
    Ok(with_viewer(project, res))
}

pub fn action_plan(project: &Path) -> Result<Value> {
    let res = plan::write_plan(project)?;
    Ok(with_viewer(project, res))
}

pub fn action_info(project: &Path) -> Result<Value> {
    let mut info = project_info(project)?;
    let state = load_state(project)?;
    let v = current_version(&state);
    if v >= 1 {
        let meta = version_meta(project, v)?;
        let totals = meta.get("totals").cloned().unwrap_or(Value::Object(Map::new()));
        let estimate = print_estimate_for_state(&state, &totals)?;
        let parts: Vec<Value> = meta
            .get("parts")
            .and_then(|p| p.as_array())
            .map(|arr| {
                arr.iter()
                    .map(|p| {
                        let mut m = Map::new();
                        m.insert("name".into(), p.get("name").cloned().unwrap_or(Value::Null));
                        m.insert("bbox_mm".into(), p.get("bbox_mm").cloned().unwrap_or(Value::Null));
                        m.insert("mass_g".into(), p.get("mass_g").cloned().unwrap_or(Value::Null));
                        for k in ["volume_mm3", "is_valid", "watertight", "solids"] {
                            m.insert(k.into(), p.get(k).cloned().unwrap_or(Value::Null));
                        }
                        Value::Object(m)
                    })
                    .collect()
            })
            .unwrap_or_default();
        if let Some(obj) = info.as_object_mut() {
            obj.insert("totals".into(), totals);
            obj.insert("estimate".into(), estimate);
            obj.insert("parts".into(), Value::Array(parts));
        }
    }
    Ok(with_viewer(project, info))
}

pub fn action_template(kind: &str) -> Result<String> {
    get_template(kind)
}

pub fn action_set_meta(project: &Path, changes: &Map<String, Value>) -> Result<Value> {
    let root = path_arg(project);
    let mut state = load_state(&root)?;
    let mut allowed = vec![
        "steps",
        "shopping_list",
        "notes",
        "description",
        "process",
        "material",
        "printer",
        "print",
        "name",
        "colors",
        "material_properties",
    ];
    allowed.sort();
    let unknown: Vec<&str> = changes
        .keys()
        .map(|k| k.as_str())
        .filter(|k| !allowed.contains(k))
        .collect();
    if !unknown.is_empty() {
        return err(format!(
            "Cannot set field(s): {}. Allowed: {}.",
            unknown.join(", "),
            allowed.join(", ")
        ));
    }
    for (k, v) in changes {
        match k.as_str() {
            "print" => {
                let Some(obj) = v.as_object() else {
                    return err("print must be an object like {\"walls\": 3, \"infill_pct\": 20}.");
                };
                let mut merged = state
                    .get("print")
                    .and_then(|p| p.as_object())
                    .cloned()
                    .unwrap_or_default();
                for (pk, pv) in obj {
                    merged.insert(pk.clone(), pv.clone());
                }
                state
                    .as_object_mut()
                    .unwrap()
                    .insert("print".into(), Value::Object(merged));
            }
            "material" => {
                let text = match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                let mat = resolve_material(&text, None)?;
                state
                    .as_object_mut()
                    .unwrap()
                    .insert("material".into(), Value::String(mat.name));
            }
            "process" => {
                let text = match v {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                if !valid_process(&text) {
                    let names: Vec<&str> = PROCESSES.iter().map(|(k, _)| *k).collect();
                    return err(format!(
                        "Unknown process '{}'. Choose from: {}.",
                        text,
                        names.join(", ")
                    ));
                }
                state
                    .as_object_mut()
                    .unwrap()
                    .insert("process".into(), Value::String(text));
            }
            "printer" => {
                let printer_val = if let Some(obj) = v.as_object() {
                    let pname = obj
                        .get("name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("generic")
                        .to_string();
                    let bed = obj.get("bed_mm").and_then(|x| {
                        crate::util::arr_f64(Some(x)).and_then(|a| {
                            if a.len() == 3 {
                                Some([a[0], a[1], a[2]])
                            } else {
                                None
                            }
                        })
                    });
                    let nozzle = obj.get("nozzle_mm").and_then(|x| x.as_f64());
                    resolve_printer(&pname, bed, nozzle)?.to_json()
                } else {
                    let pname = match v {
                        Value::String(s) => s.clone(),
                        other => other.to_string(),
                    };
                    resolve_printer(&pname, None, None)?.to_json()
                };
                state
                    .as_object_mut()
                    .unwrap()
                    .insert("printer".into(), printer_val);
            }
            _ => {
                state.as_object_mut().unwrap().insert(k.clone(), v.clone());
            }
        }
    }
    save_state(&root, &mut state)?;
    let updated: Vec<Value> = changes.keys().cloned().map(Value::String).collect();
    let info = action_info(&root)?;
    let mut res = Map::new();
    res.insert("updated".into(), Value::Array(updated));
    res.insert("info".into(), info);
    Ok(Value::Object(res))
}
