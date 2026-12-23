//! Beam-theory stress and deflection estimate for a single part.

use crate::materials::{resolve_material, Material};
use crate::mesh::{point_in_poly_2d, signed_area_2d};
use crate::project::{
    current_version, load_meshes, load_state, record_test, LoadedPart, OUT_DIR,
};
use crate::render::{self, RenderPart};
use crate::util::{err, fmt, num, parse_vector, rel_to, round_val, unit, Result};
use serde_json::{Map, Value};
use std::path::Path;

pub const G: f64 = 9.80665;

#[derive(Clone, Copy)]
struct Props {
    area: f64,
    inertia: f64,
    c: f64,
}

fn axis_uv(axis: usize) -> (usize, usize) {
    match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    }
}

fn slice_comp(axis: usize, idx: usize, offset: f64, u: f64, v: f64) -> f64 {
    let (a, b) = axis_uv(axis);
    if idx == a {
        u
    } else if idx == b {
        v
    } else {
        offset
    }
}

fn loops_to_points(
    loops: &[Vec<(f64, f64)>],
    axis: usize,
    offset: f64,
    u_idx: usize,
    v_idx: usize,
) -> Vec<Vec<(f64, f64)>> {
    let mut out: Vec<Vec<(f64, f64)>> = Vec::new();
    for lp in loops {
        if lp.len() < 3 {
            continue;
        }
        let pts: Vec<(f64, f64)> = lp
            .iter()
            .map(|(u, v)| {
                (
                    slice_comp(axis, u_idx, offset, *u, *v),
                    slice_comp(axis, v_idx, offset, *u, *v),
                )
            })
            .collect();
        let a = signed_area_2d(&pts).abs();
        if a > 1e-9 {
            out.push(pts);
        }
    }
    out
}

fn oriented_ring(mut pts: Vec<(f64, f64)>, ccw: bool) -> Vec<(f64, f64)> {
    let a = signed_area_2d(&pts);
    if (a > 0.0) != ccw {
        pts.reverse();
    }
    pts
}

fn section_props(loops: &[Vec<(f64, f64)>]) -> Option<Props> {
    if loops.is_empty() {
        return None;
    }
    let areas: Vec<f64> = loops.iter().map(|l| signed_area_2d(l).abs()).collect();
    let n = loops.len();
    let mut depth = vec![0usize; n];
    let mut parent: Vec<Option<usize>> = vec![None; n];
    for i in 0..n {
        let p = loops[i][0];
        let mut best: Option<(usize, f64)> = None;
        for j in 0..n {
            if i == j || areas[j] <= areas[i] + 1e-9 {
                continue;
            }
            if point_in_poly_2d(p, &loops[j]) {
                depth[i] += 1;
                if best.map(|(_, a)| areas[j] < a).unwrap_or(true) {
                    best = Some((j, areas[j]));
                }
            }
        }
        if depth[i] % 2 == 1 {
            parent[i] = best.map(|(j, _)| j);
        }
    }
    // Outer loops (even depth) with their direct holes.
    let mut sections: Vec<(Vec<(f64, f64)>, Vec<Vec<(f64, f64)>>)> = Vec::new();
    let mut outer_index: Vec<Option<usize>> = vec![None; n];
    for i in 0..n {
        if depth[i] % 2 == 0 {
            outer_index[i] = Some(sections.len());
            sections.push((oriented_ring(loops[i].clone(), true), Vec::new()));
        }
    }
    for i in 0..n {
        if depth[i] % 2 == 1 {
            if let Some(p) = parent[i] {
                if let Some(si) = outer_index[p] {
                    sections[si]
                        .1
                        .push(oriented_ring(loops[i].clone(), false));
                }
            }
        }
    }

    let mut area = 0.0;
    let mut first_u = 0.0;
    let mut i_origin = 0.0;
    let mut max_u = f64::NEG_INFINITY;
    let mut min_u = f64::INFINITY;
    let mut any = false;
    for (outer, holes) in &sections {
        for ring in std::iter::once(outer).chain(holes.iter()) {
            if ring.len() < 3 {
                continue;
            }
            any = true;
            for i in 0..ring.len() {
                let (x0, y0) = ring[i];
                let (x1, y1) = ring[(i + 1) % ring.len()];
                let cross = x0 * y1 - x1 * y0;
                area += 0.5 * cross;
                first_u += (x0 + x1) * cross / 6.0;
                i_origin += (x0 * x0 + x0 * x1 + x1 * x1) * cross / 12.0;
                max_u = max_u.max(x0);
                min_u = min_u.min(x0);
            }
        }
    }
    if area <= 1e-9 || !any {
        return None;
    }
    let cu = first_u / area;
    let inertia = i_origin - area * cu * cu;
    if inertia <= 1e-9 {
        return None;
    }
    let c = (max_u - cu).abs().max((cu - min_u).abs());
    if c <= 1e-9 {
        return None;
    }
    Some(Props {
        area,
        inertia,
        c,
    })
}

fn direction_display(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn analyze_stress(
    part: &LoadedPart,
    material: &Material,
    load_n: f64,
    direction: &Value,
    axis: Option<&str>,
    fix: &str,
    sustained: bool,
    n_slices: i64,
    target_sf: f64,
) -> Result<Value> {
    let mesh = &part.mesh;
    let part_name = part
        .info
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("part")
        .to_string();
    if load_n <= 0.0 {
        return err("Load must be greater than 0 N.");
    }
    let fix = fix.to_lowercase();
    if fix != "min" && fix != "max" {
        return err("fix must be 'min' or 'max' (the end that is held).");
    }
    if !(6..=200).contains(&n_slices) {
        return err("slices must be between 6 and 200.");
    }
    let d_raw = parse_vector(direction)?;
    if (d_raw[0] * d_raw[0] + d_raw[1] * d_raw[1] + d_raw[2] * d_raw[2]).sqrt() < 1e-9 {
        return err("Load direction has zero length.");
    }
    let d = unit(d_raw, "load direction")?;
    let (mn, mx) = mesh.bounds();
    let sizes = [mx.x - mn.x, mx.y - mn.y, mx.z - mn.z];
    let axis_names = ["x", "y", "z"];
    let axis_idx = match axis {
        None => {
            let mut best = 0;
            for i in 1..3 {
                if sizes[i] > sizes[best] {
                    best = i;
                }
            }
            best
        }
        Some(a) => {
            let a = a.to_lowercase();
            match a.as_str() {
                "x" => 0,
                "y" => 1,
                "z" => 2,
                _ => return err("axis must be x, y or z."),
            }
        }
    };
    let axis_name = axis_names[axis_idx];
    let dir_text = direction_display(direction);
    if d[axis_idx].abs() > 0.15 {
        let example = if axis_idx != 0 { "x" } else { "y" };
        return err(format!(
            "The load direction {dir_text} runs along the beam axis {axis_name}. Use a direction across the beam, e.g. '+{example}' or '-{example}'."
        ));
    }
    let non_axis: Vec<usize> = (0..3).filter(|i| *i != axis_idx).collect();
    let u_idx = if d[non_axis[0]].abs() >= d[non_axis[1]].abs() {
        non_axis[0]
    } else {
        non_axis[1]
    };
    let v_idx = if non_axis[0] == u_idx {
        non_axis[1]
    } else {
        non_axis[0]
    };
    let u_name = axis_names[u_idx];
    let v_name = axis_names[v_idx];
    if d[u_idx].abs() < 0.5 {
        return err(format!(
            "Load direction {dir_text} is mostly along the {v_name} axis. Use a load across the beam: along {u_name} for a {} beam.",
            axis_name.to_uppercase()
        ));
    }
    let a_lo = mn.comp(axis_idx);
    let a_hi = mx.comp(axis_idx);
    let length = a_hi - a_lo;
    if length <= 1e-6 {
        return err("The part has zero length along the beam axis.");
    }
    let flipped = fix == "max";
    let (t_lo, t_hi) = if flipped { (-a_hi, -a_lo) } else { (a_lo, a_hi) };
    let n = n_slices as usize;

    struct Raw {
        t: f64,
        coord: f64,
        props: Props,
    }
    let mut raw: Vec<Raw> = Vec::new();
    for i in 0..n {
        let t = t_lo + (i as f64 + 0.5) * (t_hi - t_lo) / n as f64;
        let coord = if flipped { -t } else { t };
        let loops = mesh.slice_loops(axis_idx, coord, 1e-4);
        if loops.is_empty() {
            continue;
        }
        let rings = loops_to_points(&loops, axis_idx, coord, u_idx, v_idx);
        if rings.is_empty() {
            continue;
        }
        if let Some(props) = section_props(&rings) {
            raw.push(Raw { t, coord, props });
        }
    }
    if raw.len() < 3 {
        return err(
            "Could not find enough cross-sections. Check that the part is a closed solid and that the axis is right.",
        );
    }
    let max_area = raw.iter().map(|r| r.props.area).fold(0.0_f64, f64::max);
    let mut valid: Vec<Raw> = raw
        .into_iter()
        .filter(|r| r.props.area >= 0.01 * max_area)
        .collect();
    if valid.len() < 3 {
        return err("Cross-sections are too small to analyse. The part may be shell-like along this axis.");
    }
    valid.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap());

    let modulus = material.modulus_mpa;
    let strength = material.strength_mpa;
    let creep_factor = material.creep_factor;
    let allowable = strength * if sustained { creep_factor } else { 1.0 };
    let force = load_n;

    let mut slices_out: Vec<Value> = Vec::new();
    let mut max_stress = -1.0_f64;
    let mut peak: Option<Value> = None;
    for r in &valid {
        let moment = force * (t_hi - r.t).max(0.0);
        let stress = moment * r.props.c / r.props.inertia;
        let mut entry = Map::new();
        entry.insert("position".into(), round_val(r.t, 3));
        entry.insert("axis_coord_mm".into(), round_val(r.coord, 3));
        entry.insert("area_mm2".into(), round_val(r.props.area, 2));
        entry.insert("inertia_mm4".into(), round_val(r.props.inertia, 2));
        entry.insert("c_mm".into(), round_val(r.props.c, 3));
        entry.insert("moment_Nmm".into(), round_val(moment, 1));
        entry.insert("stress_mpa".into(), round_val(stress, 3));
        let entry = Value::Object(entry);
        slices_out.push(entry.clone());
        if stress > max_stress {
            max_stress = stress;
            peak = Some(entry);
        }
    }
    let Some(peak_entry) = peak else {
        return err("Peak stress came out as zero. The load may not bend this part along the chosen axis.");
    };
    if max_stress <= 0.0 {
        return err("Peak stress came out as zero. The load may not bend this part along the chosen axis.");
    }

    let span = (t_hi - t_lo).max(1e-9);
    let fixed_end = force * span * span / (modulus * valid[0].props.inertia);
    let mut xs: Vec<f64> = vec![t_lo];
    let mut ys: Vec<f64> = vec![fixed_end];
    for r in &valid {
        let arm = (t_hi - r.t).max(0.0);
        xs.push(r.t);
        ys.push(force * arm * arm / (modulus * r.props.inertia));
    }
    xs.push(t_hi);
    ys.push(0.0);
    let mut deflection = 0.0;
    for i in 0..xs.len() - 1 {
        deflection += (ys[i] + ys[i + 1]) / 2.0 * (xs[i + 1] - xs[i]);
    }
    if deflection < 0.0 {
        deflection = 0.0;
    }

    let safety_factor = allowable / max_stress;
    let failure_load = force * safety_factor;
    let (verdict, verdict_text) = if safety_factor < 1.0 {
        (
            "fails",
            "Fails below the applied load (safety factor < 1).".to_string(),
        )
    } else if safety_factor < target_sf {
        (
            "marginal",
            format!(
                "Marginally safe: safety factor {} is below the target {}.",
                fmt(safety_factor, 2),
                fmt(target_sf, 2)
            ),
        )
    } else {
        (
            "passes",
            format!(
                "Passes the target safety factor of {}.",
                fmt(target_sf, 2)
            ),
        )
    };

    let peak_pos = peak_entry
        .get("position")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let peak_fraction = (peak_pos - t_lo) / (t_hi - t_lo);
    let mut peak_out = peak_entry.as_object().cloned().unwrap_or_default();
    peak_out.insert("fraction_from_fixed_end".into(), round_val(peak_fraction, 3));

    let mut mat = Map::new();
    mat.insert("name".into(), Value::String(material.name.clone()));
    mat.insert("modulus_mpa".into(), num(modulus));
    mat.insert("strength_mpa".into(), num(strength));
    mat.insert("creep_factor".into(), num(creep_factor));
    mat.insert("allowable_mpa".into(), round_val(allowable, 3));
    mat.insert(
        "basis".into(),
        Value::String(
            if sustained {
                "strength x creep factor (sustained load)"
            } else {
                "short-term tensile strength"
            }
            .into(),
        ),
    );

    let mut result = Map::new();
    result.insert("kind".into(), Value::String("stress".into()));
    result.insert("part".into(), Value::String(part_name));
    result.insert("material".into(), Value::Object(mat));
    result.insert("load_N".into(), round_val(force, 3));
    result.insert("load_kg_equivalent".into(), round_val(force / G, 3));
    result.insert(
        "direction".into(),
        Value::Array(vec![
            round_val(d[0], 3),
            round_val(d[1], 3),
            round_val(d[2], 3),
        ]),
    );
    result.insert("axis".into(), Value::String(axis_name.into()));
    result.insert("load_axis".into(), Value::String(u_name.into()));
    result.insert("neutral_axis".into(), Value::String(v_name.into()));
    result.insert("fix".into(), Value::String(fix));
    result.insert("flipped".into(), Value::Bool(flipped));
    result.insert("sustained".into(), Value::Bool(sustained));
    result.insert("strength_mpa".into(), round_val(strength, 3));
    result.insert("modulus_mpa".into(), num(modulus));
    result.insert("beam_length_mm".into(), round_val(length, 2));
    result.insert("slices_used".into(), Value::from(slices_out.len() as i64));
    result.insert("max_stress_mpa".into(), round_val(max_stress, 3));
    result.insert("peak".into(), Value::Object(peak_out));
    result.insert("max_deflection_mm".into(), round_val(deflection, 3));
    result.insert("safety_factor".into(), round_val(safety_factor, 2));
    result.insert("allowable_mpa".into(), round_val(allowable, 2));
    result.insert("target_safety_factor".into(), num(target_sf));
    result.insert("estimated_failure_load_N".into(), round_val(failure_load, 2));
    result.insert(
        "estimated_failure_load_kg".into(),
        round_val(failure_load / G, 2),
    );
    result.insert("verdict".into(), Value::String(verdict.into()));
    result.insert("verdict_text".into(), Value::String(verdict_text));
    result.insert("slices".into(), Value::Array(slices_out));
    result.insert(
        "assumptions".into(),
        Value::Array(vec![
            Value::String("Cantilever beam: one end fixed, load applied at the far end, perpendicular to the beam axis.".into()),
            Value::String("Linear-elastic bending only. No stress concentrations, shear, buckling, fatigue or layer adhesion.".into()),
            Value::String("For sustained loads, strength is reduced by the material creep factor (rough).".into()),
            Value::String("This is an unverified early estimate. Test real parts before trusting a load.".into()),
        ]),
    );
    Ok(Value::Object(result))
}

#[allow(clippy::too_many_arguments)]
pub fn stress_test(
    project: &Path,
    part_name: &str,
    load_n: f64,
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
    let root = project;
    let state = load_state(root)?;
    let v = current_version(&state);
    if v < 1 {
        return err("No build exists yet. Run `claude3d build` first.");
    }
    let parts = load_meshes(root, Some(v))?;
    let Some(part) = parts.iter().find(|p| {
        p.info.get("name").and_then(|v| v.as_str()) == Some(part_name)
    }) else {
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
        return err(format!("No part named {part_name:?}. Parts: {}.", names.join(", ")));
    };
    let mut overrides = state
        .get("material_properties")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    if let Some(m) = modulus_mpa {
        overrides.insert("modulus_mpa".into(), num(m));
    }
    if let Some(s) = strength_mpa {
        overrides.insert("strength_mpa".into(), num(s));
    }
    let mat_name = material_name
        .map(|s| s.to_string())
        .or_else(|| {
            state
                .get("material")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| "PLA".to_string());
    let material = resolve_material(&mat_name, Some(&overrides))?;

    let result = analyze_stress(
        part,
        &material,
        load_n,
        direction,
        axis,
        fix,
        sustained,
        n_slices,
        target_sf,
    )?;
    let summary = format!(
        "{part_name}: max stress {} MPa, deflection {} mm, safety factor {} ({}).",
        fmt(result.get("max_stress_mpa").and_then(|v| v.as_f64()).unwrap_or(0.0), 2),
        fmt(result.get("max_deflection_mm").and_then(|v| v.as_f64()).unwrap_or(0.0), 3),
        fmt(result.get("safety_factor").and_then(|v| v.as_f64()).unwrap_or(0.0), 2),
        result.get("verdict").and_then(|v| v.as_str()).unwrap_or(""),
    );
    let mut render_rel: Option<String> = None;
    if do_render {
        let out = root
            .join(OUT_DIR)
            .join(format!("stress_{part_name}_v{v}.png"));
        let title = format!("Stress estimate: {part_name} (beam theory)");
        let subtitle = format!(
            "{} N at {} mm deflection | safety factor {} | unverified estimate",
            fmt(result.get("load_N").and_then(|v| v.as_f64()).unwrap_or(0.0), 1),
            fmt(result.get("max_deflection_mm").and_then(|v| v.as_f64()).unwrap_or(0.0), 3),
            fmt(result.get("safety_factor").and_then(|v| v.as_f64()).unwrap_or(0.0), 2),
        );
        let rp = RenderPart::from_loaded(part);
        let path = render::render_stress(
            &rp,
            &result,
            &out,
            "iso",
            900,
            760,
            Some(&title),
            Some(&subtitle),
        )?;
        render_rel = Some(rel_to(root, Path::new(&path)));
    }
    let test = record_test(
        root,
        "stress",
        &format!("Stress: {part_name}"),
        result,
        &summary,
        render_rel,
    )?;
    let mut test = test;
    let render_path = test
        .get("render")
        .and_then(|v| v.as_str())
        .map(|r| root.join(r).to_string_lossy().into_owned());
    test.as_object_mut().unwrap().insert(
        "render_path".into(),
        render_path.map(Value::String).unwrap_or(Value::Null),
    );
    Ok(test)
}
