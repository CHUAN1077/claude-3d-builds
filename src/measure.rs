//! Measure parts and estimate wall thickness from the current version's meshes.

use crate::mesh::{Mesh, Rng};
use crate::project::{
    current_meta, current_version, load_meshes, load_state, version_meta,
};
use crate::util::{fmt, json_f64, round_val, Result};
use serde_json::{Map, Value};
use std::path::Path;

pub fn wall_thickness(mesh: &Mesh, samples: usize, seed: u64) -> Value {
    let n_faces = mesh.faces.len();
    if n_faces < 8 {
        let mut m = Map::new();
        m.insert("ok".into(), Value::Bool(false));
        m.insert("reason".into(), Value::String("mesh has too few triangles".into()));
        return Value::Object(m);
    }
    let n = samples.max(50).min(n_faces * 4);
    let mut areas: Vec<f64> = Vec::with_capacity(n_faces);
    let mut total = 0.0;
    for f in &mesh.faces {
        let a = mesh.verts[f[0]];
        let b = mesh.verts[f[1]];
        let c = mesh.verts[f[2]];
        let ar = 0.5 * (b - a).cross(c - a).length();
        total += ar;
        areas.push(ar);
    }
    if total <= 0.0 {
        let mut m = Map::new();
        m.insert("ok".into(), Value::Bool(false));
        m.insert("reason".into(), Value::String("surface sampling failed: empty mesh".into()));
        return Value::Object(m);
    }
    let mut cum = Vec::with_capacity(n_faces);
    let mut acc = 0.0;
    for a in &areas {
        acc += a;
        cum.push(acc);
    }
    let mut rng = Rng::new(seed);
    let eps = 0.005;
    let mut distances: Vec<f64> = Vec::new();
    for _ in 0..n {
        let r = rng.f64() * total;
        let fi = cum.partition_point(|&c| c < r).min(n_faces - 1);
        let f = mesh.faces[fi];
        let a = mesh.verts[f[0]];
        let b = mesh.verts[f[1]];
        let c = mesh.verts[f[2]];
        let mut u = rng.f64();
        let mut v = rng.f64();
        if u + v > 1.0 {
            u = 1.0 - u;
            v = 1.0 - v;
        }
        let p = a + (b - a) * u + (c - a) * v;
        let normal = (b - a).cross(c - a);
        let len = normal.length();
        if len < 1e-12 {
            continue;
        }
        let nrm = normal * (1.0 / len);
        let origin = p - nrm * eps;
        let dir = -nrm;
        // Find nearest hit of the inward ray with the mesh.
        let mut best = f64::INFINITY;
        for ff in &mesh.faces {
            let v0 = mesh.verts[ff[0]];
            let v1 = mesh.verts[ff[1]];
            let v2 = mesh.verts[ff[2]];
            let e1 = v1 - v0;
            let e2 = v2 - v0;
            let h = dir.cross(e2);
            let det = e1.dot(h);
            if det.abs() < 1e-12 {
                continue;
            }
            let inv = 1.0 / det;
            let s = origin - v0;
            let uu = s.dot(h) * inv;
            if uu < -1e-9 || uu > 1.0 + 1e-9 {
                continue;
            }
            let q = s.cross(e1);
            let vv = dir.dot(q) * inv;
            if vv < -1e-9 || uu + vv > 1.0 + 1e-9 {
                continue;
            }
            let t = e2.dot(q) * inv;
            if t > 1e-7 && t < best {
                best = t;
            }
        }
        if best.is_finite() {
            let d = best + eps;
            if d > 0.02 {
                distances.push(d);
            }
        }
    }
    if distances.is_empty() {
        let mut m = Map::new();
        m.insert("ok".into(), Value::Bool(false));
        m.insert(
            "reason".into(),
            Value::String("no inward ray hits (mesh may be open)".into()),
        );
        return Value::Object(m);
    }
    distances.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let percentile = |p: f64| -> f64 {
        let pos = p * (distances.len() - 1) as f64;
        let lo = pos.floor() as usize;
        let hi = pos.ceil() as usize;
        if lo == hi {
            distances[lo]
        } else {
            let t = pos - lo as f64;
            distances[lo] + (distances[hi] - distances[lo]) * t
        }
    };
    let p05 = percentile(0.05);
    let median = percentile(0.5);
    let min = distances[0];
    let mean = distances.iter().sum::<f64>() / distances.len() as f64;
    let mut m = Map::new();
    m.insert("ok".into(), Value::Bool(true));
    m.insert("samples".into(), Value::from(distances.len() as i64));
    m.insert("min_mm".into(), round_val(min, 2));
    m.insert("p05_mm".into(), round_val(p05, 2));
    m.insert("median_mm".into(), round_val(median, 2));
    m.insert("mean_mm".into(), round_val(mean, 2));
    m.insert(
        "note".into(),
        Value::String(
            "Ray-sampled estimate; one-sided walls read as thickness. Small features may be missed."
                .into(),
        ),
    );
    Value::Object(m)
}

pub fn measure_project(
    project: &Path,
    version: Option<i64>,
    thickness: bool,
    samples: usize,
    thin_mm: f64,
) -> Result<Value> {
    let root = project;
    let state = load_state(root)?;
    let v = match version {
        Some(x) => x,
        None => current_version(&state),
    };
    let parts = load_meshes(root, Some(v))?;
    let meta = if v == current_version(&state) {
        current_meta(root, Some(&state))?
    } else {
        version_meta(root, v)?
    };
    let mut out_parts: Vec<Value> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for part in &parts {
        let mesh = &part.mesh;
        let info_in = &part.info;
        let name = info_in
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("part");
        let mut info = Map::new();
        for k in ["name", "color", "bbox_mm", "bbox_min", "bbox_max", "volume_mm3", "area_mm2", "mass_g", "solids"] {
            info.insert(
                k.into(),
                info_in.get(k).cloned().unwrap_or(Value::Null),
            );
        }
        info.insert("triangles".into(), Value::from(mesh.faces.len() as i64));
        info.insert("watertight".into(), Value::Bool(mesh.watertight()));
        info.insert(
            "is_valid".into(),
            info_in.get("is_valid").cloned().unwrap_or(Value::Null),
        );
        if thickness {
            let wt = wall_thickness(mesh, samples, 7);
            if wt.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                let p05 = wt.get("p05_mm").and_then(|v| v.as_f64()).unwrap_or(0.0);
                let mn = wt.get("min_mm").and_then(|v| v.as_f64()).unwrap_or(0.0);
                if p05 < thin_mm {
                    warnings.push(format!(
                        "Part '{name}': 5th-percentile wall is {} mm, below {} mm. Thin walls may fail to print or break.",
                        fmt(p05, 2),
                        fmt(thin_mm, 2)
                    ));
                }
                if mn < 0.4 {
                    warnings.push(format!(
                        "Part '{name}': minimum sampled wall is {} mm. Check for knife edges.",
                        fmt(mn, 2)
                    ));
                }
            }
            info.insert("thickness".into(), wt);
        }
        if !mesh.watertight() {
            warnings.push(format!(
                "Part '{name}' mesh is not watertight. Slicers may repair it or refuse it."
            ));
        }
        out_parts.push(Value::Object(info));
    }
    let totals = meta.get("totals").cloned().unwrap_or_else(|| Value::Object(Map::new()));
    let mut result = Map::new();
    result.insert("version".into(), Value::from(v));
    result.insert(
        "name".into(),
        state.get("name").cloned().unwrap_or(Value::Null),
    );
    result.insert(
        "material".into(),
        state.get("material").cloned().unwrap_or(Value::Null),
    );
    result.insert("parts".into(), Value::Array(out_parts));
    result.insert("totals".into(), totals);
    result.insert(
        "warnings".into(),
        Value::Array(warnings.into_iter().map(Value::String).collect()),
    );
    Ok(Value::Object(result))
}

pub fn format_measure_text(result: &Value) -> String {
    let name = result.get("name").and_then(|v| v.as_str()).unwrap_or("model");
    let version = result.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
    let material = result.get("material").and_then(|v| v.as_str()).unwrap_or("");
    let mut lines = vec![
        format!("{name} - version v{version} ({material})"),
        String::new(),
        "Parts:".to_string(),
    ];
    let parts = result
        .get("parts")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    for p in &parts {
        let pname = p.get("name").and_then(|v| v.as_str()).unwrap_or("part");
        let bbox = p.get("bbox_mm").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let b = |i: usize| bbox.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0);
        let vol = p.get("volume_mm3").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let mass = p.get("mass_g").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let valid = p.get("is_valid").and_then(|v| v.as_bool()).unwrap_or(false);
        let water = p.get("watertight").and_then(|v| v.as_bool()).unwrap_or(false);
        let tris = p.get("triangles").and_then(|v| v.as_i64()).unwrap_or(0);
        lines.push(format!(
            "  {pname}: {} x {} x {} mm, {} mm^3, {} g, {}, {}, {} tris",
            fmt(b(0), 1),
            fmt(b(1), 1),
            fmt(b(2), 1),
            fmt(vol, 0),
            fmt(mass, 1),
            if valid { "valid" } else { "INVALID" },
            if water { "watertight" } else { "NOT watertight" },
            tris
        ));
        if let Some(t) = p.get("thickness") {
            if t.get("ok").and_then(|v| v.as_bool()) == Some(true) {
                lines.push(format!(
                    "    wall thickness: min {} mm, p05 {} mm, median {} mm",
                    json_f64(t.get("min_mm"), 0.0),
                    json_f64(t.get("p05_mm"), 0.0),
                    json_f64(t.get("median_mm"), 0.0)
                ));
            } else if let Some(reason) = t.get("reason").and_then(|v| v.as_str()) {
                lines.push(format!("    wall thickness: not measured ({reason})"));
            }
        }
    }
    let totals = result.get("totals").cloned().unwrap_or(Value::Null);
    let part_count = totals
        .get("part_count")
        .and_then(|v| v.as_i64())
        .unwrap_or(parts.len() as i64);
    let vol = json_f64(totals.get("volume_mm3"), 0.0);
    let mass = json_f64(totals.get("mass_g"), 0.0);
    lines.push(String::new());
    lines.push(format!(
        "Total: {part_count} part(s), {} mm^3, {} g solid mass",
        fmt(vol, 0),
        fmt(mass, 1)
    ));
    if let Some(ws) = result.get("warnings").and_then(|v| v.as_array()) {
        if !ws.is_empty() {
            lines.push(String::new());
            lines.push("Warnings:".to_string());
            for w in ws {
                lines.push(format!("  - {}", w.as_str().unwrap_or("")));
            }
        }
    }
    lines.join("\n")
}

