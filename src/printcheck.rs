//! Printability checks against a printer profile (bed fit, overhangs, walls).

use crate::materials::resolve_printer;
use crate::measure;
use crate::mesh::Mesh;
use crate::project::{abs_path, current_version, load_meshes, load_state};
use crate::util::{arr_f64, err, fmt, num, round_val, Result};
use serde_json::{Map, Value};
use std::path::Path;

fn load_printer(_project: &Path, state: &Value, printer_override: Option<&str>) -> Result<Value> {
    if let Some(name) = printer_override {
        if !name.trim().is_empty() {
            return Ok(resolve_printer(name, None, None)?.to_json());
        }
    }
    let Some(obj) = state.get("printer").and_then(|v| v.as_object()) else {
        return Ok(resolve_printer("generic", None, None)?.to_json());
    };
    let name = obj
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("generic");
    let bed = obj
        .get("bed_mm")
        .and_then(|v| arr_f64(Some(v)))
        .filter(|a| a.len() == 3)
        .map(|a| [a[0], a[1], a[2]]);
    let nozzle = obj.get("nozzle_mm").and_then(|v| v.as_f64());
    Ok(resolve_printer(name, bed, nozzle)?.to_json())
}

pub fn check_project(
    project: &Path,
    printer_override: Option<&str>,
    overhang_deg: f64,
    part_filter: Option<&str>,
) -> Result<Value> {
    let root = abs_path(project);
    let state = load_state(&root)?;
    let v = current_version(&state);
    if v < 1 {
        return err("No build exists yet. Run `claude3d build` first.");
    }
    let printer = load_printer(&root, &state, printer_override)?;
    let pname = printer
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("generic")
        .to_string();
    let bed_arr = printer
        .get("bed_mm")
        .and_then(|v| arr_f64(Some(v)))
        .unwrap_or_else(|| vec![220.0, 220.0, 250.0]);
    let bed = [
        bed_arr.first().copied().unwrap_or(220.0),
        bed_arr.get(1).copied().unwrap_or(220.0),
        bed_arr.get(2).copied().unwrap_or(250.0),
    ];
    let nozzle = printer
        .get("nozzle_mm")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.4);
    let min_wall = 2.0 * nozzle;
    let overhang_limit = overhang_deg.clamp(0.0, 90.0);
    let walls_setting = state
        .get("print")
        .and_then(|p| p.get("walls"))
        .and_then(|v| v.as_i64())
        .unwrap_or(3);

    let loaded = load_meshes(&root, Some(v))?;
    let filter = part_filter.map(|s| s.trim()).filter(|s| !s.is_empty());
    let mut selected = Vec::new();
    for p in loaded {
        let name = p
            .info
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("part");
        if let Some(want) = filter {
            if name != want {
                continue;
            }
        }
        selected.push(p);
    }
    if selected.is_empty() {
        return match filter {
            Some(w) => err(format!("Part {w:?} was not found in v{v}.")),
            None => err("This version has no parts to check."),
        };
    }

    let mut part_rows: Vec<Value> = Vec::new();
    let mut all_warnings: Vec<String> = Vec::new();
    for p in selected {
        let name = p
            .info
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("part")
            .to_string();
        let mesh: &Mesh = &p.mesh;
        let (mn, mx) = mesh.bounds();
        let (w, d, h) = (mx.x - mn.x, mx.y - mn.y, mx.z - mn.z);
        let mut warnings: Vec<String> = Vec::new();
        let fits_xy = w <= bed[0] + 1e-6 && d <= bed[1] + 1e-6 && h <= bed[2] + 1e-6;
        let fits_rot = d <= bed[0] + 1e-6 && w <= bed[1] + 1e-6 && h <= bed[2] + 1e-6;
        let fits = fits_xy || fits_rot;
        if !fits {
            if h > bed[2] + 1e-6 {
                warnings.push(format!(
                    "Part '{}' is {} mm tall; the bed height is {} mm.",
                    name,
                    fmt(h, 1),
                    fmt(bed[2], 0)
                ));
            }
            if !fits_rot {
                warnings.push(format!(
                    "Part '{}' ({} x {} mm) does not fit the {} bed ({} x {} mm), even turned 90 degrees.",
                    name,
                    fmt(w, 1),
                    fmt(d, 1),
                    pname,
                    fmt(bed[0], 0),
                    fmt(bed[1], 0)
                ));
            }
        }
        // Overhang check: downward faces whose normal is steeper than the limit.
        let min_z = mn.z;
        let mut overhang_area = 0.0f64;
        let mut overhang_faces = 0i64;
        let mut max_angle = 0.0f64;
        for f in &mesh.faces {
            let a = mesh.verts[f[0]];
            let b = mesh.verts[f[1]];
            let c = mesh.verts[f[2]];
            let n = (b - a).cross(c - a);
            let len = n.length();
            if len < 1e-12 {
                continue;
            }
            let area = 0.5 * len;
            let nz = n.z / len;
            if nz >= 0.0 {
                continue;
            }
            let centroid_z = (a.z + b.z + c.z) / 3.0;
            if centroid_z <= min_z + 0.2 {
                continue;
            }
            let angle = (-nz).clamp(0.0, 1.0).asin().to_degrees();
            if angle > max_angle {
                max_angle = angle;
            }
            if angle > overhang_limit {
                overhang_area += area;
                overhang_faces += 1;
            }
        }
        if overhang_area > 0.5 {
            warnings.push(format!(
                "Part '{}' has {} mm^2 of overhang past {} deg (max {} deg). Add supports or turn it.",
                name,
                fmt(overhang_area, 1),
                fmt(overhang_limit, 0),
                fmt(max_angle, 0)
            ));
        }
        // Wall thickness check from ray sampling.
        let wall = measure::wall_thickness(mesh, 800, 7);
        let wall_ok = wall.get("ok").and_then(|v| v.as_bool()).unwrap_or(false);
        let mut wall_json = Map::new();
        wall_json.insert("min_wall_mm".into(), num(min_wall));
        wall_json.insert("estimate".into(), wall.clone());
        if wall_ok {
            let min_mm = wall.get("min_mm").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let p05 = wall.get("p05_mm").and_then(|v| v.as_f64()).unwrap_or(0.0);
            if p05 < min_wall {
                warnings.push(format!(
                    "Part '{}' has thin walls: 5% of sampled walls are under {} mm (p05 {} mm, target {} mm for a {} mm nozzle).",
                    name,
                    fmt(min_wall, 2),
                    fmt(p05, 2),
                    fmt(min_wall, 2),
                    fmt(nozzle, 1)
                ));
            }
            if min_mm < nozzle * 0.5 {
                warnings.push(format!(
                    "Part '{}' has walls thinner than half the nozzle (min {} mm, nozzle {} mm).",
                    name,
                    fmt(min_mm, 2),
                    fmt(nozzle, 1)
                ));
            }
        }
        all_warnings.extend(warnings.iter().cloned());
        let mut pm = Map::new();
        pm.insert("name".into(), Value::String(name));
        pm.insert(
            "bbox_mm".into(),
            Value::Array(vec![round_val(w, 2), round_val(d, 2), round_val(h, 2)]),
        );
        let mut bed_json = Map::new();
        bed_json.insert("fits".into(), Value::Bool(fits));
        bed_json.insert("rotated_xy".into(), Value::Bool(!fits_xy && fits_rot));
        bed_json.insert(
            "overflow_mm".into(),
            Value::Array(vec![
                round_val((w - bed[0]).max(0.0), 2),
                round_val((d - bed[1]).max(0.0), 2),
                round_val((h - bed[2]).max(0.0), 2),
            ]),
        );
        pm.insert("bed".into(), Value::Object(bed_json));
        let mut oh = Map::new();
        oh.insert("threshold_deg".into(), num(overhang_limit));
        oh.insert("area_mm2".into(), round_val(overhang_area, 2));
        oh.insert("faces".into(), Value::from(overhang_faces));
        oh.insert("max_angle_deg".into(), round_val(max_angle, 1));
        pm.insert("overhang".into(), Value::Object(oh));
        pm.insert("walls".into(), Value::Object(wall_json));
        pm.insert(
            "warnings".into(),
            Value::Array(warnings.into_iter().map(Value::String).collect()),
        );
        part_rows.push(Value::Object(pm));
    }

    let mut settings = Map::new();
    settings.insert("overhang_deg".into(), num(overhang_limit));
    settings.insert("min_wall_mm".into(), num(min_wall));
    settings.insert("nozzle_mm".into(), num(nozzle));
    settings.insert("walls".into(), Value::from(walls_setting));
    let verdict = if all_warnings.is_empty() { "ok" } else { "warnings" };
    let summary = if all_warnings.is_empty() {
        format!(
            "{} part(s) fit the {} bed. No print warnings.",
            part_rows.len(),
            pname
        )
    } else {
        format!(
            "{} print warning(s) in {} part(s) for {}.",
            all_warnings.len(),
            part_rows.len(),
            pname
        )
    };
    let mut out = Map::new();
    out.insert("version".into(), Value::from(v));
    out.insert(
        "name".into(),
        state.get("name").cloned().unwrap_or(Value::Null),
    );
    out.insert("printer".into(), printer);
    out.insert("settings".into(), Value::Object(settings));
    out.insert("parts".into(), Value::Array(part_rows));
    out.insert(
        "warnings".into(),
        Value::Array(all_warnings.iter().cloned().map(Value::String).collect()),
    );
    out.insert("verdict".into(), Value::String(verdict.into()));
    out.insert("summary".into(), Value::String(summary));
    Ok(Value::Object(out))
}

pub fn format_check_text(res: &Value) -> String {
    let version = res.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
    let name = res.get("name").and_then(|v| v.as_str()).unwrap_or("");
    let printer = res.get("printer").cloned().unwrap_or(Value::Null);
    let pname = printer.get("name").and_then(|v| v.as_str()).unwrap_or("generic");
    let bed: Vec<f64> = printer
        .get("bed_mm")
        .and_then(|v| arr_f64(Some(v)))
        .unwrap_or_default();
    let nozzle = printer
        .get("nozzle_mm")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.4);
    let mut lines = Vec::new();
    lines.push(format!("Print check v{version} - {name} (v{version})"));
    if bed.len() == 3 {
        lines.push(format!(
            "  Printer: {} (bed {} x {} x {} mm, nozzle {} mm)",
            pname,
            fmt(bed[0], 0),
            fmt(bed[1], 0),
            fmt(bed[2], 0),
            fmt(nozzle, 1)
        ));
    }
    if let Some(parts) = res.get("parts").and_then(|v| v.as_array()) {
        for p in parts {
            let n = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let fits = p
                .get("bed")
                .and_then(|b| b.get("fits"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let rot = p
                .get("bed")
                .and_then(|b| b.get("rotated_xy"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let bb: Vec<f64> = p
                .get("bbox_mm")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_f64()).collect())
                .unwrap_or_default();
            let size = if bb.len() == 3 {
                format!("{} x {} x {} mm", fmt(bb[0], 1), fmt(bb[1], 1), fmt(bb[2], 1))
            } else {
                String::new()
            };
            let fit_text = if !fits {
                "DOES NOT FIT bed".to_string()
            } else if rot {
                "fits bed when turned 90 deg".to_string()
            } else {
                "fits bed".to_string()
            };
            lines.push(format!("  {n}: {size}, {fit_text}"));
            let oh = p.get("overhang").cloned().unwrap_or(Value::Null);
            let oa = oh.get("area_mm2").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let omax = oh.get("max_angle_deg").and_then(|v| v.as_f64()).unwrap_or(0.0);
            lines.push(format!(
                "    overhang: {} mm^2 past {} deg (max {} deg)",
                fmt(oa, 1),
                fmt(oh.get("threshold_deg").and_then(|v| v.as_f64()).unwrap_or(45.0), 0),
                fmt(omax, 0)
            ));
            let wall = p.get("walls").cloned().unwrap_or(Value::Null);
            let est = wall.get("estimate").cloned().unwrap_or(Value::Null);
            if est.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                lines.push(format!(
                    "    walls: min {} mm, p05 {} mm, median {} mm (target {} mm)",
                    fmt(est.get("min_mm").and_then(|v| v.as_f64()).unwrap_or(0.0), 2),
                    fmt(est.get("p05_mm").and_then(|v| v.as_f64()).unwrap_or(0.0), 2),
                    fmt(est.get("median_mm").and_then(|v| v.as_f64()).unwrap_or(0.0), 2),
                    fmt(wall.get("min_wall_mm").and_then(|v| v.as_f64()).unwrap_or(0.0), 2)
                ));
            } else {
                lines.push(format!(
                    "    walls: no estimate ({})",
                    est.get("reason").and_then(|v| v.as_str()).unwrap_or("mesh too small")
                ));
            }
        }
    }
    if let Some(ws) = res.get("warnings").and_then(|v| v.as_array()) {
        for w in ws {
            if let Some(s) = w.as_str() {
                lines.push(format!("  Warning: {s}"));
            }
        }
    }
    let verdict = res.get("verdict").and_then(|v| v.as_str()).unwrap_or("ok");
    lines.push(format!(
        "Verdict: {} ({})",
        if verdict == "ok" { "OK" } else { "WARNINGS" },
        res.get("summary").and_then(|v| v.as_str()).unwrap_or("")
    ));
    lines.join("\n")
}
