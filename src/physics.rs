//! Try-it checks: tipping / sliding, part clearance, and slide-in fit.

use crate::materials::resolve_material;
use crate::mesh::{point_in_poly_2d, Mesh, Polygon, Shape, V3};
use crate::project::{
    current_version, load_meshes, load_state, record_test, LoadedPart, OUT_DIR,
};
use crate::render::{self, Arrow, RenderPart};
use crate::util::{
    arr_f64, err, fmt, json_f64, parse_load_kg, parse_vector, rel_to, round_to, round_val, unit,
    Result,
};
use serde_json::{Map, Value};
use std::path::Path;

pub const G: f64 = 9.80665;

pub fn find_part<'a>(parts: &'a [LoadedPart], name: &str) -> Result<&'a LoadedPart> {
    for p in parts {
        if p.info.get("name").and_then(|v| v.as_str()) == Some(name) {
            return Ok(p);
        }
    }
    let names: Vec<String> = parts
        .iter()
        .map(|p| {
            p.info
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("part")
                .to_string()
        })
        .collect();
    let list = if names.is_empty() {
        "(none)".to_string()
    } else {
        names.join(", ")
    };
    err(format!("No part named {name:?}. Parts: {list}."))
}

struct MassProps {
    total_g: f64,
    com: V3,
    per: Vec<Value>,
}

fn mass_properties(parts: &[LoadedPart], density: f64) -> MassProps {
    let mut total_g = 0.0;
    let mut weighted = V3::new(0.0, 0.0, 0.0);
    let mut per = Vec::new();
    for p in parts {
        let name = p
            .info
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("part");
        let mut volume = p
            .info
            .get("volume_mm3")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        if volume <= 0.0 {
            volume = p.mesh.volume().abs();
        }
        let (mn, mx) = p.mesh.bounds();
        let mid = V3::new((mn.x + mx.x) / 2.0, (mn.y + mx.y) / 2.0, (mn.z + mx.z) / 2.0);
        let centre = if p.mesh.watertight() {
            let c = p.mesh.centroid();
            if c.x.is_finite() && c.y.is_finite() && c.z.is_finite() {
                c
            } else {
                mid
            }
        } else {
            mid
        };
        let mass_g = volume / 1000.0 * density;
        total_g += mass_g;
        weighted = weighted + centre * mass_g;
        let mut row = Map::new();
        row.insert("name".into(), Value::String(name.to_string()));
        row.insert("volume_mm3".into(), round_val(volume, 1));
        row.insert("mass_g".into(), round_val(mass_g, 2));
        row.insert(
            "center_of_mass_mm".into(),
            Value::Array(vec![
                round_val(centre.x, 2),
                round_val(centre.y, 2),
                round_val(centre.z, 2),
            ]),
        );
        per.push(Value::Object(row));
    }
    let com = weighted * (1.0 / total_g.max(1e-9));
    MassProps {
        total_g,
        com,
        per,
    }
}

fn mesh_to_shape(mesh: &Mesh) -> Option<Shape> {
    let mut polys = Vec::with_capacity(mesh.faces.len());
    for f in &mesh.faces {
        let p = Polygon::new(vec![
            mesh.verts[f[0]],
            mesh.verts[f[1]],
            mesh.verts[f[2]],
        ])?;
        polys.push(p);
    }
    Some(Shape::new(polys))
}

fn overlap_volume(mesh_a: &Mesh, shift: V3, mesh_b: &Mesh) -> Option<f64> {
    let sa = mesh_to_shape(mesh_a)?;
    let sb = mesh_to_shape(mesh_b)?;
    let shifted = if shift.x != 0.0 || shift.y != 0.0 || shift.z != 0.0 {
        sa.translate(shift)
    } else {
        sa
    };
    let inter = shifted.intersect(&sb);
    if inter.polys.is_empty() {
        return Some(0.0);
    }
    Some(inter.mesh().volume().abs())
}

fn bbox_overlap(a: (V3, V3), b: (V3, V3)) -> bool {
    let (amn, amx) = a;
    let (bmn, bmx) = b;
    amn.x <= bmx.x
        && bmn.x <= amx.x
        && amn.y <= bmx.y
        && bmn.y <= amx.y
        && amn.z <= bmx.z
        && bmn.z <= amx.z
}

fn convex_hull(mut pts: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap().then(a.1.partial_cmp(&b.1).unwrap()));
    pts.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-12 && (a.1 - b.1).abs() < 1e-12);
    if pts.len() < 3 {
        return pts;
    }
    let cross = |o: (f64, f64), a: (f64, f64), b: (f64, f64)| -> f64 {
        (a.0 - o.0) * (b.1 - o.1) - (a.1 - o.1) * (b.0 - o.0)
    };
    let mut lower: Vec<(f64, f64)> = Vec::new();
    for &p in &pts {
        while lower.len() >= 2 && cross(lower[lower.len() - 2], lower[lower.len() - 1], p) <= 0.0 {
            lower.pop();
        }
        lower.push(p);
    }
    let mut upper: Vec<(f64, f64)> = Vec::new();
    for &p in pts.iter().rev() {
        while upper.len() >= 2 && cross(upper[upper.len() - 2], upper[upper.len() - 1], p) <= 0.0 {
            upper.pop();
        }
        upper.push(p);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

fn poly_area2(pts: &[(f64, f64)]) -> f64 {
    let mut s = 0.0;
    for i in 0..pts.len() {
        let a = pts[i];
        let b = pts[(i + 1) % pts.len()];
        s += a.0 * b.1 - b.0 * a.1;
    }
    s.abs() / 2.0
}

fn point_in_hull(p: (f64, f64), hull: &[(f64, f64)]) -> bool {
    if hull.len() < 3 {
        return false;
    }
    if point_in_poly_2d(p, hull) {
        return true;
    }
    for i in 0..hull.len() {
        let a = hull[i];
        let b = hull[(i + 1) % hull.len()];
        let ab = (b.0 - a.0, b.1 - a.1);
        let len2 = ab.0 * ab.0 + ab.1 * ab.1;
        if len2 < 1e-18 {
            if (p.0 - a.0).hypot(p.1 - a.1) <= 1e-6 {
                return true;
            }
            continue;
        }
        let t = ((p.0 - a.0) * ab.0 + (p.1 - a.1) * ab.1) / len2;
        if (-1e-9..=1.0 + 1e-9).contains(&t) {
            let proj = (a.0 + ab.0 * t, a.1 + ab.1 * t);
            if (p.0 - proj.0).hypot(p.1 - proj.1) <= 1e-6 {
                return true;
            }
        }
    }
    false
}

fn python_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        Value::Null => "None".into(),
        other => other.to_string(),
    }
}

fn num_or_parse(v: &Value, what: &str) -> Result<f64> {
    match v {
        Value::Number(n) => Ok(n.as_f64().unwrap_or(0.0)),
        Value::String(s) => s
            .trim()
            .parse::<f64>()
            .map_err(|_| crate::util::ProjectError(format!("Cannot read {what}: {v}"))),
        _ => err(format!("Cannot read {what}: {v}")),
    }
}

// --------------------------------------------------------------------------- tip check

pub fn tip_check(
    parts: &[LoadedPart],
    density: f64,
    direction: &Value,
    height_mm: Option<f64>,
    loads: &[Value],
    friction: f64,
    contact_tol_mm: f64,
) -> Result<Value> {
    if !(0.0..1.0).contains(&friction) {
        return err("Friction must be between 0 and 1 (for example 0.4 for plastic on wood).");
    }
    let mp = mass_properties(parts, density);
    if mp.total_g <= 0.0 {
        return err("Total mass is zero; cannot run a tipping check.");
    }
    let mass_kg = mp.total_g / 1000.0;
    let weight_n = mass_kg * G;
    let com = mp.com;

    let mut all_v: Vec<V3> = Vec::new();
    for p in parts {
        all_v.extend(p.mesh.verts.iter().cloned());
    }
    let mut mn = all_v[0];
    let mut mx = all_v[0];
    for v in &all_v {
        mn.x = mn.x.min(v.x);
        mn.y = mn.y.min(v.y);
        mn.z = mn.z.min(v.z);
        mx.x = mx.x.max(v.x);
        mx.y = mx.y.max(v.y);
        mx.z = mx.z.max(v.z);
    }
    let ground_z = mn.z;
    let obj_h = mx.z - ground_z;

    let mut d = parse_vector(direction)?;
    d[2] = 0.0;
    if (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() < 1e-9 {
        return err("Push direction must be horizontal, e.g. +x, -y or 'x,y'.");
    }
    let d = unit(d, "push direction")?;
    let tol = contact_tol_mm.max(0.004 * obj_h);
    let contact: Vec<(f64, f64)> = all_v
        .iter()
        .filter(|v| v.z <= ground_z + tol)
        .map(|v| (v.x, v.y))
        .collect();
    let h_force = height_mm.unwrap_or_else(|| round_to(obj_h, 2));
    if h_force <= 0.0 {
        return err("Push height must be above the ground plane (> 0 mm).");
    }

    let mut base = Map::new();
    base.insert("kind".into(), Value::String("tip".into()));
    base.insert("mass_g".into(), round_val(mp.total_g, 1));
    base.insert(
        "center_of_mass_mm".into(),
        Value::Array(vec![
            round_val(com.x, 2),
            round_val(com.y, 2),
            round_val(com.z, 2),
        ]),
    );
    base.insert("parts".into(), Value::Array(mp.per));
    base.insert("ground_z_mm".into(), round_val(ground_z, 2));
    base.insert("object_height_mm".into(), round_val(obj_h, 2));
    base.insert("height_mm".into(), round_val(h_force, 2));
    base.insert(
        "push_direction".into(),
        Value::Array(vec![
            round_val(d[0], 3),
            round_val(d[1], 3),
            round_val(d[2], 3),
        ]),
    );
    base.insert("friction".into(), crate::util::num(friction));
    base.insert(
        "assumptions".into(),
        Value::Array(vec![
            Value::String("Static rigid-body estimate with a horizontal push at the given height.".into()),
            Value::String("Friction is a single assumed coefficient; real surfaces vary.".into()),
            Value::String("The push acts through the centre of mass in the horizontal plane.".into()),
        ]),
    );

    let slide_force = friction * weight_n;
    let early = |base: &mut Map<String, Value>, area: f64, area_nd: i32, note: &str| -> Value {
        base.insert("com_inside_support".into(), Value::Bool(false));
        let mut support = Map::new();
        support.insert("contact_points".into(), Value::from(contact.len() as i64));
        support.insert("convex_hull_area_mm2".into(), round_val(area, area_nd));
        base.insert("support".into(), Value::Object(support));
        base.insert("verdict".into(), Value::String("unstable".into()));
        base.insert("tip_force_N".into(), round_val(0.0, 3));
        base.insert("tip_load_kg".into(), round_val(0.0, 3));
        base.insert("slide_force_N".into(), round_val(slide_force, 3));
        base.insert("slide_load_kg".into(), round_val(friction * mass_kg, 3));
        base.insert("first_failure".into(), Value::String("tips".into()));
        base.insert("tipping_angle_deg".into(), round_val(0.0, 1));
        base.insert("verdicts".into(), Value::Array(vec![]));
        base.insert("note".into(), Value::String(note.into()));
        Value::Object(base.clone())
    };

    if contact.len() < 3 {
        return Ok(early(
            &mut base,
            0.0,
            2,
            "Too few bottom contact points to form a support base. The object will fall over.",
        ));
    }
    let hull = convex_hull(contact.clone());
    let hull_area = poly_area2(&hull);
    if hull.len() < 3 || hull_area < 1e-6 {
        return Ok(early(
            &mut base,
            hull_area,
            2,
            "The bottom contact points are in a line. The object will fall over.",
        ));
    }
    let inside = point_in_hull((com.x, com.y), &hull);
    let d2 = [d[0], d[1]];
    let mut min_proj = f64::INFINITY;
    for p in &hull {
        min_proj = min_proj.min(p.0 * d2[0] + p.1 * d2[1]);
    }
    let mut r = com.x * d2[0] + com.y * d2[1] - min_proj;
    if r < 0.0 {
        r = 0.0;
    }
    let com_height = (com.z - ground_z).max(0.0);
    let mut tip_force = weight_n * r / h_force;
    let mut first_mode = if tip_force <= slide_force { "tips" } else { "slides" };
    let mut first_force = tip_force.min(slide_force);
    let mut tipping_angle = if com_height > 1e-9 {
        (r.atan2(com_height)).to_degrees()
    } else {
        90.0
    };
    if !inside {
        tip_force = 0.0;
        first_mode = "tips";
        first_force = 0.0;
        tipping_angle = 0.0;
    }

    let mut verdicts: Vec<Value> = Vec::new();
    for item in loads {
        let (label, load_kg) = match item {
            Value::Object(obj) => {
                let label = obj
                    .get("label")
                    .or_else(|| obj.get("load"))
                    .map(python_str)
                    .unwrap_or_default();
                let kg = if let Some(k) = obj.get("kg") {
                    match k {
                        Value::Number(n) => n.as_f64().unwrap_or(0.0),
                        Value::String(s) => s.trim().parse::<f64>().unwrap_or(0.0),
                        _ => parse_load_kg(k)?,
                    }
                } else {
                    let l = obj.get("load").cloned().unwrap_or(Value::from(0));
                    parse_load_kg(&l)?
                };
                (label, kg)
            }
            other => (python_str(other), parse_load_kg(other)?),
        };
        if load_kg < 0.0 {
            return err("Test loads cannot be negative.");
        }
        let force_n = load_kg * G;
        let outcome = if !inside {
            "unstable"
        } else if force_n > first_force {
            first_mode
        } else {
            "holds"
        };
        let mut v = Map::new();
        v.insert("load".into(), Value::String(label));
        v.insert("load_kg".into(), round_val(load_kg, 3));
        v.insert("force_N".into(), round_val(force_n, 3));
        v.insert("outcome".into(), Value::String(outcome.into()));
        verdicts.push(Value::Object(v));
    }

    base.insert("com_inside_support".into(), Value::Bool(inside));
    let mut support = Map::new();
    support.insert("contact_points".into(), Value::from(contact.len() as i64));
    support.insert("convex_hull_area_mm2".into(), round_val(hull_area, 1));
    support.insert("stability_margin_mm".into(), round_val(r, 2));
    base.insert("support".into(), Value::Object(support));
    base.insert(
        "verdict".into(),
        Value::String(if inside { "stable" } else { "unstable" }.into()),
    );
    base.insert("tip_force_N".into(), round_val(tip_force, 3));
    base.insert("tip_load_kg".into(), round_val(tip_force / G, 3));
    base.insert("slide_force_N".into(), round_val(slide_force, 3));
    base.insert("slide_load_kg".into(), round_val(slide_force / G, 3));
    base.insert("first_failure".into(), Value::String(first_mode.into()));
    base.insert("first_failure_force_N".into(), round_val(first_force, 3));
    base.insert("tipping_angle_deg".into(), round_val(tipping_angle, 1));
    base.insert("verdicts".into(), Value::Array(verdicts));
    if !inside {
        base.insert(
            "note".into(),
            Value::String(
                "The centre of mass sits outside the support base. The object falls over without a push."
                    .into(),
            ),
        );
    }
    Ok(Value::Object(base))
}

// --------------------------------------------------------------------------- clearance / insert

pub fn clearance_check(parts: &[LoadedPart], a: &str, b: &str, samples: i64) -> Result<Value> {
    let pa = find_part(parts, a)?;
    let pb = find_part(parts, b)?;
    let overlap = overlap_volume(&pa.mesh, V3::new(0.0, 0.0, 0.0), &pb.mesh);
    let n = samples.clamp(100, 8000) as usize;
    let pts = pa.mesh.sample_surface(n, 1);
    let mut min_d = f64::INFINITY;
    for p in &pts {
        let (d, _q) = pb.mesh.closest_point(*p);
        if d < min_d {
            min_d = d;
        }
    }
    let colliding = overlap.map(|o| o > 1e-3).unwrap_or(false);
    let verdict = if colliding {
        format!("collides: overlap {} mm^3", fmt(overlap.unwrap_or(0.0), 1))
    } else if min_d.is_infinite() {
        "distance not measured".to_string()
    } else if min_d < 0.05 {
        "touching: 0 mm gap".to_string()
    } else {
        format!("clear by {} mm", fmt(min_d, 2))
    };
    let mut m = Map::new();
    m.insert("kind".into(), Value::String("clearance".into()));
    m.insert("a".into(), Value::String(a.into()));
    m.insert("b".into(), Value::String(b.into()));
    m.insert("colliding".into(), Value::Bool(colliding));
    m.insert(
        "overlap_volume_mm3".into(),
        match overlap {
            None => Value::Null,
            Some(o) => round_val(o, 3),
        },
    );
    m.insert(
        "sampled_min_distance_mm".into(),
        if min_d.is_infinite() {
            Value::Null
        } else {
            round_val(min_d, 3)
        },
    );
    m.insert("verdict".into(), Value::String(verdict));
    m.insert(
        "note".into(),
        Value::String(
            "Distance is sampled on part A's surface. Boolean overlap is exact for closed meshes."
                .into(),
        ),
    );
    Ok(Value::Object(m))
}

pub fn insert_check(
    parts: &[LoadedPart],
    movable: &str,
    fixed: &str,
    direction: &Value,
    distance_mm: f64,
    step_mm: Option<f64>,
) -> Result<Value> {
    let pm = find_part(parts, movable)?;
    let pf = find_part(parts, fixed)?;
    let mm = &pm.mesh;
    let mf = &pf.mesh;
    let d = unit(parse_vector(direction)?, "insert direction")?;
    let dist = distance_mm;
    if dist <= 0.0 {
        return err("Insert distance must be > 0 mm.");
    }
    let n: usize = match step_mm {
        Some(st) if st > 0.0 => ((dist / st).ceil() as i64).clamp(2, 200) as usize,
        _ => (dist.round() as i64).clamp(12, 80) as usize,
    };
    let b_bounds = mf.bounds();
    let mut first: Option<f64> = None;
    for i in 0..=n {
        let s = dist * i as f64 / n as f64;
        let shift = V3::new(d[0] * s, d[1] * s, d[2] * s);
        let (amn, amx) = mm.bounds();
        let moved_bounds = (amn + shift, amx + shift);
        if !bbox_overlap(moved_bounds, b_bounds) {
            continue;
        }
        if let Some(vol) = overlap_volume(mm, shift, mf) {
            if vol > 1e-3 {
                first = Some(s);
                break;
            }
        }
    }
    let verdict = match first {
        None => format!("slides freely for {} mm", fmt(dist, 1)),
        Some(f) if f <= 1e-6 => "collides at the start position".to_string(),
        Some(f) => format!(
            "jams after {} mm of {} mm travel",
            fmt(f, 1),
            fmt(dist, 1)
        ),
    };
    let mut m = Map::new();
    m.insert("kind".into(), Value::String("insert".into()));
    m.insert("movable".into(), Value::String(movable.into()));
    m.insert("fixed".into(), Value::String(fixed.into()));
    m.insert(
        "direction".into(),
        Value::Array(vec![
            round_val(d[0], 3),
            round_val(d[1], 3),
            round_val(d[2], 3),
        ]),
    );
    m.insert("distance_mm".into(), round_val(dist, 2));
    m.insert("step_mm".into(), round_val(dist / n as f64, 3));
    m.insert(
        "jams_at_mm".into(),
        match first {
            None => Value::Null,
            Some(f) => round_val(f, 2),
        },
    );
    m.insert(
        "collides_at_start".into(),
        Value::Bool(first.map(|f| f <= 1e-6).unwrap_or(false)),
    );
    m.insert("slides_freely".into(), Value::Bool(first.is_none()));
    m.insert("verdict".into(), Value::String(verdict));
    m.insert(
        "note".into(),
        Value::String(
            "Rigid translation only. Real parts need clearance for printing tolerance (about 0.2-0.4 mm per side)."
                .into(),
        ),
    );
    Ok(Value::Object(m))
}

// --------------------------------------------------------------------------- entry point

fn get_f64(params: &Map<String, Value>, key: &str, default: f64) -> Result<f64> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => num_or_parse(v, key),
    }
}

fn render_parts(parts: &[LoadedPart]) -> Vec<RenderPart> {
    parts.iter().map(RenderPart::from_loaded).collect()
}

fn all_span(parts: &[LoadedPart]) -> f64 {
    let mut mn = V3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
    let mut mx = V3::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in parts {
        let (a, b) = p.mesh.bounds();
        mn = V3::new(mn.x.min(a.x), mn.y.min(a.y), mn.z.min(a.z));
        mx = V3::new(mx.x.max(b.x), mx.y.max(b.y), mx.z.max(b.z));
    }
    let s = (mx - mn).length();
    if s > 0.0 { s } else { 1.0 }
}

pub fn try_test(
    project: &Path,
    kind: &str,
    params: &Map<String, Value>,
    do_render: bool,
) -> Result<Value> {
    let root = project;
    let state = load_state(root)?;
    let v = current_version(&state);
    if v < 1 {
        return err("No build exists yet. Run `claude3d build` first.");
    }
    let parts = load_meshes(root, Some(v))?;
    let mat_name = state
        .get("material")
        .and_then(|v| v.as_str())
        .unwrap_or("PLA");
    let mat_overrides = state
        .get("material_properties")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let material = resolve_material(mat_name, Some(&mat_overrides))?;
    let kind = kind.to_lowercase();
    let out_dir = root.join(OUT_DIR);
    let _ = std::fs::create_dir_all(&out_dir);
    let mut render_rel: Option<String> = None;
    let rparts = render_parts(&parts);

    let test = if kind == "tip" {
        let loads: Vec<Value> = params
            .get("loads")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let dir_value = params
            .get("dir")
            .cloned()
            .unwrap_or_else(|| Value::String("+x".into()));
        let height = match params.get("height") {
            None | Some(Value::Null) => None,
            Some(h) => Some(num_or_parse(h, "height")?),
        };
        let friction = get_f64(params, "friction", 0.4)?;
        let result = tip_check(&parts, material.density, &dir_value, height, &loads, friction, 0.5)?;
        let com = result.get("center_of_mass_mm").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let cx = com.first().and_then(|v| v.as_f64()).unwrap_or(0.0);
        let cy = com.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0);
        let ground_z = result.get("ground_z_mm").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let h_force = result.get("height_mm").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let dir_v: Vec<f64> = result
            .get("push_direction")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_f64()).collect())
            .unwrap_or_else(|| vec![1.0, 0.0, 0.0]);
        let diag = all_span(&parts);
        let arrow = Arrow::new(
            [cx, cy, ground_z + h_force],
            [dir_v[0] * 0.35 * diag, dir_v[1] * 0.35 * diag, dir_v[2] * 0.35 * diag],
            Some(format!("push at {} mm", fmt(h_force, 0))),
        );
        let verdict = result.get("verdict").and_then(|v| v.as_str()).unwrap_or("");
        let summary = if verdict == "stable" {
            let mut s = format!(
                "Stable. Tips at {} N ({} kg) at {} mm height; slides at {} N (friction {}). First failure: {}.",
                fmt(result.get("tip_force_N").and_then(|v| v.as_f64()).unwrap_or(0.0), 2),
                fmt(result.get("tip_load_kg").and_then(|v| v.as_f64()).unwrap_or(0.0), 2),
                fmt(h_force, 0),
                fmt(result.get("slide_force_N").and_then(|v| v.as_f64()).unwrap_or(0.0), 2),
                fmt(result.get("friction").and_then(|v| v.as_f64()).unwrap_or(0.0), 2),
                result.get("first_failure").and_then(|v| v.as_str()).unwrap_or(""),
            );
            if let Some(vs) = result.get("verdicts").and_then(|v| v.as_array()) {
                for vr in vs {
                    s.push_str(&format!(
                        " {}: {}.",
                        vr.get("load").and_then(|v| v.as_str()).unwrap_or(""),
                        vr.get("outcome").and_then(|v| v.as_str()).unwrap_or("")
                    ));
                }
            }
            s
        } else {
            "Unstable: the centre of mass sits outside the support base.".to_string()
        };
        if do_render {
            let view = params
                .get("view")
                .and_then(|v| v.as_str())
                .unwrap_or("iso")
                .to_string();
            let path = render::render_try_scene(
                &rparts,
                &out_dir.join(format!("try_tip_v{v}.png")),
                "Try it: push test",
                &summary,
                &view,
                Some(arrow),
                Vec::new(),
                true,
            )?;
            render_rel = Some(rel_to(root, Path::new(&path)));
        }
        record_test(root, "try", "Tip test", result, &summary, render_rel)?
    } else if kind == "clearance" {
        let a = params.get("a").and_then(|v| v.as_str()).unwrap_or("");
        let b = params.get("b").and_then(|v| v.as_str()).unwrap_or("");
        if a.is_empty() || b.is_empty() {
            return err("clearance needs --a <part> --b <part>.");
        }
        let samples = get_f64(params, "samples", 1200.0)? as i64;
        let result = clearance_check(&parts, a, b, samples)?;
        let summary = format!(
            "{a} vs {b}: {}.",
            result.get("verdict").and_then(|v| v.as_str()).unwrap_or("")
        );
        if do_render {
            let view = params
                .get("view")
                .and_then(|v| v.as_str())
                .unwrap_or("iso")
                .to_string();
            let path = render::render_try_scene(
                &rparts,
                &out_dir.join(format!("try_clearance_v{v}.png")),
                "Try it: clearance check",
                &summary,
                &view,
                None,
                Vec::new(),
                true,
            )?;
            render_rel = Some(rel_to(root, Path::new(&path)));
        }
        record_test(root, "try", "Clearance check", result, &summary, render_rel)?
    } else if kind == "insert" {
        let movable = params.get("part").and_then(|v| v.as_str()).unwrap_or("");
        let fixed = params.get("into").and_then(|v| v.as_str()).unwrap_or("");
        if movable.is_empty() || fixed.is_empty() {
            return err("insert needs --part <movable> --into <fixed>.");
        }
        let dir_value = params
            .get("dir")
            .cloned()
            .unwrap_or_else(|| Value::String("+z".into()));
        let distance = get_f64(params, "distance", 30.0)?;
        let step = match params.get("step") {
            None | Some(Value::Null) => None,
            Some(s) => Some(num_or_parse(s, "step")?),
        };
        let result = insert_check(&parts, movable, fixed, &dir_value, distance, step)?;
        let summary = format!(
            "{movable} into {fixed}: {}.",
            result.get("verdict").and_then(|v| v.as_str()).unwrap_or("")
        );
        if do_render {
            let pm = find_part(&parts, movable)?;
            let (mn, mx) = pm.mesh.bounds();
            let centre = [(mn.x + mx.x) / 2.0, (mn.y + mx.y) / 2.0, (mn.z + mx.z) / 2.0];
            let diag = all_span(&parts);
            let dvec: Vec<f64> = result
                .get("direction")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_f64()).collect())
                .unwrap_or_else(|| vec![0.0, 0.0, 1.0]);
            let dist = result
                .get("distance_mm")
                .and_then(|v| v.as_f64())
                .unwrap_or(distance);
            let arrow = Arrow::new(
                centre,
                [dvec[0] * 0.3 * diag, dvec[1] * 0.3 * diag, dvec[2] * 0.3 * diag],
                Some(format!("move {} mm", fmt(dist, 0))),
            );
            let view = params
                .get("view")
                .and_then(|v| v.as_str())
                .unwrap_or("iso")
                .to_string();
            let path = render::render_try_scene(
                &rparts,
                &out_dir.join(format!("try_insert_v{v}.png")),
                "Try it: slide-in check",
                &summary,
                &view,
                Some(arrow),
                Vec::new(),
                true,
            )?;
            render_rel = Some(rel_to(root, Path::new(&path)));
        }
        record_test(root, "try", "Slide-in check", result, &summary, render_rel)?
    } else {
        return err(format!(
            "Unknown try-it check {kind:?}. Choose tip, clearance or insert."
        ));
    };

    let mut test = test;
    let render_path = test
        .get("render")
        .and_then(|v| v.as_str())
        .map(|r| root.join(r).to_string_lossy().into_owned());
    test.as_object_mut()
        .unwrap()
        .insert("render_path".into(), render_path.map(Value::String).unwrap_or(Value::Null));
    Ok(test)
}

#[allow(dead_code)]
fn _keep_helpers() {
    let _ = arr_f64(None);
    let _ = json_f64(None, 0.0);
}
