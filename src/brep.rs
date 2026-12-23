//! Analytic B-rep sidecar (JSON) and analytic STEP writer.
//!
//! The mesh stays the source of truth for booleans and previews. Tagged
//! polygons (planes and cylinders) are saved beside each STL and rebuilt as
//! merged planar and cylindrical faces for editable STEP output.

use crate::export::{step_dir, step_doc_finish, step_doc_start, step_num, step_str};
use crate::mesh::{point_in_poly_2d, signed_area_2d, Analytic, Polygon, Shape, V3};
use crate::util::{err, read_json, write_json, ProjectError, Result};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::f64::consts::{PI, TAU};
use std::path::{Path, PathBuf};

const FORMAT: &str = "claude3d-brep/1";
const QUANT: f64 = 1e4;
const POINT_TOL: f64 = 2e-3;
const ANG_TOL: f64 = 3e-4;

pub fn sidecar_path(stl_path: &Path) -> PathBuf {
    stl_path.with_extension("brep.json")
}

pub fn save_brep(path: &Path, shape: &Shape) -> Result<()> {
    let mut polys = Vec::with_capacity(shape.polys.len());
    for p in &shape.polys {
        let verts: Vec<Value> = p.vertices.iter().map(|v| json!([v.x, v.y, v.z])).collect();
        let mut m = Map::new();
        m.insert("verts".into(), Value::Array(verts));
        m.insert(
            "normal".into(),
            json!([p.plane.normal.x, p.plane.normal.y, p.plane.normal.z]),
        );
        m.insert("w".into(), json!(p.plane.w));
        if let Some(Analytic::Cylinder {
            origin,
            axis,
            radius,
        }) = &p.analytic
        {
            m.insert(
                "analytic".into(),
                json!({
                    "kind": "cylinder",
                    "origin": [origin.x, origin.y, origin.z],
                    "axis": [axis.x, axis.y, axis.z],
                    "radius": radius,
                }),
            );
        }
        polys.push(Value::Object(m));
    }
    write_json(path, &json!({"format": FORMAT, "polygons": polys}))
}

fn vec3_from(v: &Value) -> Option<V3> {
    let a = v.as_array()?;
    if a.len() != 3 {
        return None;
    }
    Some(V3::new(a[0].as_f64()?, a[1].as_f64()?, a[2].as_f64()?))
}

pub fn load_brep(path: &Path) -> Result<Shape> {
    let data = read_json(path, None)?;
    let fmt = data.get("format").and_then(|v| v.as_str()).unwrap_or("");
    if fmt != FORMAT {
        return err(format!(
            "Unsupported B-rep sidecar format in {}: {fmt:?}.",
            path.display()
        ));
    }
    let arr = data
        .get("polygons")
        .and_then(|v| v.as_array())
        .ok_or_else(|| ProjectError("B-rep sidecar has no polygons.".into()))?;
    let mut polys = Vec::with_capacity(arr.len());
    for item in arr {
        let verts: Vec<V3> = item
            .get("verts")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(vec3_from).collect())
            .unwrap_or_default();
        if verts.len() < 3 {
            continue;
        }
        let mut plane = None;
        for i in 2..verts.len() {
            if let Some(p) = crate::mesh::Plane::from_points(verts[0], verts[1], verts[i]) {
                plane = Some(p);
                break;
            }
        }
        let Some(mut plane) = plane else { continue };
        if let Some(n) = item.get("normal").and_then(vec3_from) {
            if n.length() > 1e-9 {
                plane.normal = n.unit();
                plane.w = plane.normal.dot(verts[0]);
            }
        }
        let mut analytic = None;
        if let Some(a) = item.get("analytic") {
            if a.get("kind").and_then(|v| v.as_str()) == Some("cylinder") {
                if let (Some(origin), Some(axis), Some(radius)) = (
                    a.get("origin").and_then(vec3_from),
                    a.get("axis").and_then(vec3_from),
                    a.get("radius").and_then(|v| v.as_f64()),
                ) {
                    if radius > 1e-9 && axis.length() > 1e-9 {
                        analytic = Some(Analytic::Cylinder {
                            origin,
                            axis: axis.unit(),
                            radius,
                        });
                    }
                }
            }
        }
        polys.push(Polygon {
            vertices: verts,
            plane,
            analytic,
        });
    }
    if polys.is_empty() {
        return err(format!(
            "B-rep sidecar has no usable polygons: {}",
            path.display()
        ));
    }
    Ok(Shape { polys })
}

// --------------------------------------------------------------------------- topology

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct VKey(i64, i64, i64);

fn vkey(v: V3) -> VKey {
    VKey(
        (v.x * QUANT).round() as i64,
        (v.y * QUANT).round() as i64,
        (v.z * QUANT).round() as i64,
    )
}

struct VStore {
    pos: Vec<V3>,
    keys: Vec<VKey>,
    map: HashMap<VKey, usize>,
}

impl VStore {
    fn new() -> VStore {
        VStore {
            pos: Vec::new(),
            keys: Vec::new(),
            map: HashMap::new(),
        }
    }
    fn get(&mut self, p: V3) -> usize {
        let k = vkey(p);
        if let Some(&id) = self.map.get(&k) {
            return id;
        }
        let id = self.pos.len();
        self.pos.push(p);
        self.keys.push(k);
        self.map.insert(k, id);
        id
    }
    fn pos(&self, id: usize) -> V3 {
        self.pos[id]
    }
}

fn plane_basis(n: V3) -> (V3, V3) {
    let n = n.unit();
    let refv = if n.x.abs() < 0.9 {
        V3::new(1.0, 0.0, 0.0)
    } else {
        V3::new(0.0, 1.0, 0.0)
    };
    let u = (refv - n * refv.dot(n)).unit();
    let v = n.cross(u);
    (u, v)
}

fn ang_diff(a: f64, b: f64) -> f64 {
    let mut d = (a - b) % TAU;
    if d > PI {
        d -= TAU;
    }
    if d < -PI {
        d += TAU;
    }
    d.abs()
}

fn normalize_angle(a: f64) -> f64 {
    let r = a.rem_euclid(TAU);
    if r >= TAU {
        0.0
    } else {
        r
    }
}

fn point_on_segment(p: V3, a: V3, b: V3) -> Option<f64> {
    let ab = b - a;
    let len2 = ab.dot(ab);
    if len2 < 1e-12 {
        return None;
    }
    let t = (p - a).dot(ab) / len2;
    if t <= 1e-5 || t >= 1.0 - 1e-5 {
        return None;
    }
    let proj = a + ab * t;
    if (p - proj).length() <= POINT_TOL {
        Some(t)
    } else {
        None
    }
}

struct CylGroup {
    origin: V3,
    axis: V3,
    radius: f64,
    polys: Vec<usize>,
}

struct ArcDef {
    level: f64,
    start: f64,
    #[allow(dead_code)]
    span: f64,
    start_v: usize,
    end_v: usize,
    ring: Vec<usize>,
}

#[derive(Clone)]
enum LoopEdge {
    Line { a: usize, b: usize },
    Arc { arc: usize, forward: bool },
}

impl LoopEdge {
    fn endpoints(&self, arcs: &[ArcDef]) -> (usize, usize) {
        match self {
            LoopEdge::Line { a, b } => (*a, *b),
            LoopEdge::Arc { arc, forward } => {
                let d = &arcs[*arc];
                if *forward {
                    (d.start_v, d.end_v)
                } else {
                    (d.end_v, d.start_v)
                }
            }
        }
    }
}

enum SurfaceDef {
    Plane { origin: V3, normal: V3 },
    Cylinder { group: usize, outer: bool },
}

struct FaceDef {
    surface: SurfaceDef,
    loops: Vec<Vec<LoopEdge>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum EdgeKey {
    Line(usize, usize),
    Arc(usize),
}

struct PartBuild {
    store: VStore,
    faces: Vec<FaceDef>,
    arcs: Vec<ArcDef>,
    groups: Vec<CylGroup>,
}

fn build_cylinders(
    shape: &Shape,
    store: &mut VStore,
) -> Result<(
    Vec<CylGroup>,
    Vec<FaceDef>,
    Vec<ArcDef>,
    HashMap<(usize, usize), (usize, bool)>,
)> {
    let mut groups: Vec<CylGroup> = Vec::new();
    for (pi, p) in shape.polys.iter().enumerate() {
        if let Some(Analytic::Cylinder {
            origin,
            axis,
            radius,
        }) = &p.analytic
        {
            if *radius <= 1e-9 || axis.length() <= 1e-9 {
                return err("Invalid cylinder tag.");
            }
            let axis = axis.unit();
            let mut found = None;
            for (gi, g) in groups.iter().enumerate() {
                let d = (g.origin - *origin).cross(axis).length();
                if d < 3e-3 && g.axis.dot(axis) > 0.9999 && (g.radius - *radius).abs() < 3e-3 {
                    found = Some(gi);
                    break;
                }
            }
            let gi = match found {
                Some(gi) => gi,
                None => {
                    let gi = groups.len();
                    groups.push(CylGroup {
                        origin: *origin,
                        axis,
                        radius: *radius,
                        polys: Vec::new(),
                    });
                    gi
                }
            };
            groups[gi].polys.push(pi);
        }
    }
    let mut faces: Vec<FaceDef> = Vec::new();
    let mut arcs: Vec<ArcDef> = Vec::new();
    let mut chord_map: HashMap<(usize, usize), (usize, bool)> = HashMap::new();

    for (gi, g) in groups.iter().enumerate() {
        let origin = g.origin;
        let axis = g.axis;
        let radius = g.radius;
        let (u, v) = plane_basis(axis);
        let radial_at =
            |angle: f64, level: f64| origin + axis * level + (u * angle.cos() + v * angle.sin()) * radius;
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for &pi in &g.polys {
            for p in &shape.polys[pi].vertices {
                let t = (*p - origin).dot(axis);
                lo = lo.min(t);
                hi = hi.max(t);
            }
        }
        if !lo.is_finite() || hi - lo < 1e-3 {
            return err("Cylinder has no axial extent.");
        }
        let mut orientation: Option<bool> = None;
        let mut facets: Vec<(V3, f64, f64, f64)> = Vec::new();
        for &pi in &g.polys {
            let poly = &shape.polys[pi];
            let mut low_angs: Vec<f64> = Vec::new();
            let mut high_angs: Vec<f64> = Vec::new();
            let mut low_keys: HashSet<VKey> = HashSet::new();
            let mut high_keys: HashSet<VKey> = HashSet::new();
            let mut unique_keys: HashSet<VKey> = HashSet::new();
            for pt in &poly.vertices {
                let rel = *pt - origin;
                let t = rel.dot(axis);
                let raw = rel - axis * t;
                let raw_len = raw.length();
                let radial = if (raw_len - radius).abs() <= 4e-3 {
                    raw
                } else if raw_len > 1e-9
                    && (raw_len - radius).abs() <= (radius * 0.03).max(0.01)
                {
                    // Boolean BSP clipping can split a cylinder facet chord at a
                    // plane far from the cylinder. Project that split vertex back
                    // to the true cylinder radius for analytic reconstruction.
                    raw * (radius / raw_len)
                } else {
                    return err(format!(
                        "Cylinder polygon is not on its radius (r={:.4}, expected {:.4}).",
                        raw_len, radius
                    ));
                };
                if (t - lo).abs() > 4e-3 && (t - hi).abs() > 4e-3 {
                    return err("Cylinder polygon has an unsupported axial cut.");
                }
                let ang = normalize_angle(radial.dot(v).atan2(radial.dot(u)));
                let k = vkey(*pt);
                unique_keys.insert(k);
                if (t - lo).abs() <= 4e-3 {
                    low_keys.insert(k);
                    if !low_angs.iter().any(|a| ang_diff(*a, ang) <= ANG_TOL) {
                        low_angs.push(ang);
                    }
                }
                if (t - hi).abs() <= 4e-3 {
                    high_keys.insert(k);
                    if !high_angs.iter().any(|a| ang_diff(*a, ang) <= ANG_TOL) {
                        high_angs.push(ang);
                    }
                }
            }
            if unique_keys.len() != 4 || low_keys.len() != 2 || high_keys.len() != 2 {
                return err("Cylinder polygon is not a clean quad strip.");
            }
            if low_angs.len() != 2 || high_angs.len() != 2 {
                return err("Cylinder quad has duplicate angles.");
            }
            for a in &low_angs {
                if !high_angs.iter().any(|b| ang_diff(*a, *b) <= ANG_TOL) {
                    return err("Cylinder quad is skewed.");
                }
            }
            let a0 = low_angs[0];
            let a1 = low_angs[1];
            let mut d = (a1 - a0).rem_euclid(TAU);
            if d > TAU - ANG_TOL || d < ANG_TOL {
                return err("Cylinder quad has zero angle span.");
            }
            let start = if d <= PI { a0 } else { a1 };
            if d > PI {
                d = TAU - d;
            }
            if d > PI + ANG_TOL {
                return err("Cylinder quad spans too far.");
            }
            let n = poly.plane.normal.unit();
            let radial_mid = u * (start + d / 2.0).cos() + v * (start + d / 2.0).sin();
            let outer = n.dot(radial_mid) > 0.0;
            match orientation {
                None => orientation = Some(outer),
                Some(o) if o != outer => return err("Cylinder group mixes orientations."),
                _ => {}
            }
            // Merge split fragments that belong to the same original facet plane.
            let mut matched = false;
            for f in facets.iter_mut() {
                if f.0.dot(n) > 0.9999 && (f.1 - n.dot(poly.vertices[0])).abs() <= 1e-3 {
                    f.2 = f.2.min(start);
                    f.3 = f.3.max(start + d);
                    matched = true;
                    break;
                }
            }
            if !matched {
                facets.push((n, n.dot(poly.vertices[0]), start, start + d));
            }
        }
        let outer = orientation.unwrap_or(true);
        let intervals: Vec<(f64, f64)> = facets
            .iter()
            .map(|(_, _, s, e)| (*s, (*e - *s).max(0.0)))
            .collect();
        if intervals.is_empty() {
            return err("Cylinder has no facets.");
        }

        let mut angles: Vec<f64> = Vec::new();
        for (s, sp) in &intervals {
            angles.push(normalize_angle(*s));
            angles.push(normalize_angle(*s + *sp));
        }
        angles.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mut merged: Vec<f64> = Vec::new();
        for a in angles {
            if merged.last().map(|p| (a - *p).abs() > ANG_TOL).unwrap_or(true) {
                merged.push(a);
            }
        }
        if merged.len() >= 2 {
            let first = merged[0];
            let last = *merged.last().unwrap();
            if TAU - (last - first) <= ANG_TOL {
                merged.pop();
            }
        }
        let angles = merged;
        let n = angles.len();
        if n < 2 {
            return err("Cylinder has too few ring angles.");
        }
        let find_angle = |target: f64| -> Option<usize> {
            let t = normalize_angle(target);
            let mut best: Option<(usize, f64)> = None;
            for (i, a) in angles.iter().enumerate() {
                let d = ang_diff(*a, t);
                if best.map(|(_, bd)| d < bd).unwrap_or(true) {
                    best = Some((i, d));
                }
            }
            best.filter(|(_, d)| *d <= ANG_TOL * 3.0).map(|(i, _)| i)
        };
        let gap_angle = |k: usize| -> f64 {
            let a = angles[k];
            let b = if k + 1 < n { angles[k + 1] } else { angles[0] + TAU };
            b - a
        };
        // Keep the original split vertices (which planar caps also use) for each
        // ring angle so planar boundary chord runs collapse to the same arc.
        let mut bot_pts: Vec<Option<V3>> = vec![None; n];
        let mut top_pts: Vec<Option<V3>> = vec![None; n];
        for &pi in &g.polys {
            for pt in &shape.polys[pi].vertices {
                let rel = *pt - origin;
                let t = rel.dot(axis);
                let raw = rel - axis * t;
                let rl = raw.length();
                let radial = if (rl - radius).abs() <= 4e-3 {
                    raw
                } else if rl > 1e-9 {
                    raw * (radius / rl)
                } else {
                    raw
                };
                let ang = normalize_angle(radial.dot(v).atan2(radial.dot(u)));
                let Some(idx) = find_angle(ang) else { continue };
                if (t - lo).abs() <= 4e-3 && bot_pts[idx].is_none() {
                    bot_pts[idx] = Some(*pt);
                }
                if (t - hi).abs() <= 4e-3 && top_pts[idx].is_none() {
                    top_pts[idx] = Some(*pt);
                }
            }
        }
        let mut covered = vec![0u8; n];
        for (s, sp) in &intervals {
            let si = find_angle(*s).ok_or_else(|| {
                ProjectError("Cylinder arc start does not match a ring vertex.".into())
            })?;
            let ei = find_angle(*s + *sp).ok_or_else(|| {
                ProjectError("Cylinder arc end does not match a ring vertex.".into())
            })?;
            let mut k = si;
            let mut total = 0.0;
            let mut guard = 0usize;
            while k != ei {
                if covered[k] != 0 {
                    return err("Cylinder intervals overlap.");
                }
                covered[k] = 1;
                total += gap_angle(k);
                k = (k + 1) % n;
                guard += 1;
                if guard > n {
                    return err("Cylinder interval does not close.");
                }
            }
            if (total - *sp).abs() > 2e-3 {
                return err("Cylinder interval does not match ring angles.");
            }
        }
        let all_covered = covered.iter().all(|x| *x != 0);
        let runs: Vec<(usize, usize)> = if all_covered {
            let mut split = None;
            for j in 1..n {
                let span: f64 = (0..j).map(gap_angle).sum();
                if (span - PI).abs() <= ANG_TOL * 3.0 {
                    split = Some(j);
                    break;
                }
            }
            let Some(j) = split else {
                return err("Full cylinder has no opposite ring vertex to split arcs.");
            };
            vec![(0, j), (j, n - j)]
        } else {
            let mut out = Vec::new();
            let first_uncovered = covered.iter().position(|x| *x == 0).unwrap();
            let mut k = (first_uncovered + 1) % n;
            let mut run_start: Option<usize> = None;
            let mut run_len = 0usize;
            for _ in 0..n {
                if covered[k] != 0 {
                    if run_start.is_none() {
                        run_start = Some(k);
                        run_len = 0;
                    }
                    run_len += 1;
                } else if let Some(s) = run_start.take() {
                    out.push((s, run_len));
                    run_len = 0;
                }
                k = (k + 1) % n;
            }
            if let Some(s) = run_start.take() {
                out.push((s, run_len));
            }
            out
        };

        for (s_idx, gap_count) in runs {
            let span: f64 = (0..gap_count).map(|k| gap_angle((s_idx + k) % n)).sum();
            if span < ANG_TOL || span > TAU - ANG_TOL {
                return err("Cylinder arc span is unsupported.");
            }
            let mut ring_angles: Vec<f64> = Vec::with_capacity(gap_count + 1);
            let mut cur = angles[s_idx];
            ring_angles.push(cur);
            for step in 0..gap_count {
                cur += gap_angle((s_idx + step) % n);
                ring_angles.push(cur);
            }
            let mut bottom_ring = Vec::with_capacity(ring_angles.len());
            let mut top_ring = Vec::with_capacity(ring_angles.len());
            for a in &ring_angles {
                let idx = find_angle(*a).unwrap_or(s_idx);
                let pb = bot_pts[idx].unwrap_or_else(|| radial_at(*a, lo));
                let pt = top_pts[idx].unwrap_or_else(|| radial_at(*a, hi));
                bottom_ring.push(store.get(pb));
                top_ring.push(store.get(pt));
            }
            let bot_id = arcs.len();
            arcs.push(ArcDef {
                level: lo,
                start: ring_angles[0],
                span,
                start_v: bottom_ring[0],
                end_v: *bottom_ring.last().unwrap(),
                ring: bottom_ring,
            });
            let top_id = arcs.len();
            arcs.push(ArcDef {
                level: hi,
                start: ring_angles[0],
                span,
                start_v: top_ring[0],
                end_v: *top_ring.last().unwrap(),
                ring: top_ring,
            });
            for arc_id in [bot_id, top_id] {
                let ring = &arcs[arc_id].ring;
                for pair in ring.windows(2) {
                    if chord_map.insert((pair[0], pair[1]), (arc_id, true)).is_some()
                        || chord_map.insert((pair[1], pair[0]), (arc_id, false)).is_some()
                    {
                        return err("Cylinder arc chords overlap.");
                    }
                }
            }
            let low_s = arcs[bot_id].start_v;
            let low_e = arcs[bot_id].end_v;
            let high_s = arcs[top_id].start_v;
            let high_e = arcs[top_id].end_v;
            let loop_edges = if outer {
                vec![
                    LoopEdge::Arc { arc: bot_id, forward: true },
                    LoopEdge::Line { a: low_e, b: high_e },
                    LoopEdge::Arc { arc: top_id, forward: false },
                    LoopEdge::Line { a: high_s, b: low_s },
                ]
            } else {
                vec![
                    LoopEdge::Arc { arc: bot_id, forward: false },
                    LoopEdge::Line { a: low_s, b: high_s },
                    LoopEdge::Arc { arc: top_id, forward: true },
                    LoopEdge::Line { a: high_e, b: low_e },
                ]
            };
            faces.push(FaceDef {
                surface: SurfaceDef::Cylinder { group: gi, outer },
                loops: vec![loop_edges],
            });
        }
    }
    Ok((groups, faces, arcs, chord_map))
}

fn build_planar_faces(
    shape: &Shape,
    store: &mut VStore,
    arcs: &[ArcDef],
    chord_map: &HashMap<(usize, usize), (usize, bool)>,
) -> Result<Vec<FaceDef>> {
    struct PlaneGroup {
        normal: V3,
        w: f64,
        polys: Vec<usize>,
    }
    let ring_vertices: Vec<(usize, V3)> = arcs
        .iter()
        .flat_map(|a| a.ring.iter().map(|v| (*v, store.pos(*v))))
        .collect();
    let mut groups: Vec<PlaneGroup> = Vec::new();
    for (pi, p) in shape.polys.iter().enumerate() {
        if p.analytic.is_some() {
            continue;
        }
        if p.vertices.len() < 3 {
            return err("Degenerate planar polygon.");
        }
        let n = p.plane.normal.unit();
        if n.length() < 0.5 {
            return err("Planar polygon with zero normal.");
        }
        let w = n.dot(p.vertices[0]);
        let mut found = None;
        for (gi, g) in groups.iter().enumerate() {
            if g.normal.dot(n) > 0.9999 && (g.w - w).abs() <= POINT_TOL {
                found = Some(gi);
                break;
            }
        }
        match found {
            Some(gi) => groups[gi].polys.push(pi),
            None => groups.push(PlaneGroup {
                normal: n,
                w,
                polys: vec![pi],
            }),
        }
    }
    let mut faces = Vec::new();
    for g in groups {
        let n = g.normal;
        let (u, v) = plane_basis(n);
        let mut vids: Vec<usize> = Vec::new();
        let mut seen: HashSet<usize> = HashSet::new();
        let mut poly_loops: Vec<Vec<usize>> = Vec::new();
        for &pi in &g.polys {
            let mut loop_v: Vec<usize> = Vec::new();
            for p in &shape.polys[pi].vertices {
                let id = store.get(*p);
                if loop_v.last() != Some(&id) {
                    loop_v.push(id);
                }
                if seen.insert(id) {
                    vids.push(id);
                }
            }
            if loop_v.len() > 1 && loop_v.first() == loop_v.last() {
                loop_v.pop();
            }
            if loop_v.len() < 3 {
                return err("Degenerate planar loop.");
            }
            poly_loops.push(loop_v);
        }
        let mut dir_edges: HashMap<(usize, usize), i32> = HashMap::new();
        for loop_v in &poly_loops {
            let m = loop_v.len();
            for i in 0..m {
                let a_id = loop_v[i];
                let b_id = loop_v[(i + 1) % m];
                if a_id == b_id {
                    continue;
                }
                let a = store.pos(a_id);
                let b = store.pos(b_id);
                let mut cuts: Vec<(f64, usize)> = Vec::new();
                for &wid in &vids {
                    if wid == a_id || wid == b_id {
                        continue;
                    }
                    if let Some(t) = point_on_segment(store.pos(wid), a, b) {
                        cuts.push((t, wid));
                    }
                }
                cuts.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap());
                let mut chain = vec![a_id];
                for (_, wid) in cuts {
                    if chain.last() != Some(&wid) {
                        chain.push(wid);
                    }
                }
                chain.push(b_id);
                for pair in chain.windows(2) {
                    if pair[0] != pair[1] {
                        *dir_edges.entry((pair[0], pair[1])).or_insert(0) += 1;
                    }
                }
            }
        }
        let mut undirected: HashMap<(usize, usize), i64> = HashMap::new();
        for ((a, b), count) in &dir_edges {
            let key = if a < b { (*a, *b) } else { (*b, *a) };
            let entry = undirected.entry(key).or_insert(0);
            if a < b {
                *entry += *count as i64;
            } else {
                *entry -= *count as i64;
            }
        }
        let mut next: HashMap<usize, usize> = HashMap::new();
        let mut indeg: HashMap<usize, usize> = HashMap::new();
        for ((a, b), net) in &undirected {
            if *net == 0 {
                continue;
            }
            if net.abs() != 1 {
                return err("Planar boundary has non-manifold edges.");
            }
            let (from, to) = if *net > 0 { (*a, *b) } else { (*b, *a) };
            if next.insert(from, to).is_some() || indeg.insert(to, from).is_some() {
                return err("Planar boundary branches.");
            }
        }
        let mut visited: HashSet<(usize, usize)> = HashSet::new();
        let mut loops: Vec<Vec<usize>> = Vec::new();
        for &from in next.keys() {
            if !next.contains_key(&from) || visited.iter().any(|(a, _)| *a == from) {
                continue;
            }
            let mut chain = vec![from];
            let mut cur = from;
            let mut guard = 0usize;
            loop {
                let Some(&nx) = next.get(&cur) else {
                    return err("Planar boundary is open.");
                };
                if !visited.insert((cur, nx)) {
                    return err("Planar boundary self-intersects.");
                }
                if nx == from {
                    break;
                }
                chain.push(nx);
                cur = nx;
                guard += 1;
                if guard > next.len() + 1 {
                    return err("Planar boundary does not close.");
                }
            }
            if chain.len() < 3 {
                return err("Planar boundary has too few vertices.");
            }
            // Snap numeric CSG jitter to exact cylinder ring vertices, then
            // merge consecutive duplicates created by that snapping.
            for v in chain.iter_mut() {
                let p = store.pos(*v);
                let mut best: Option<(usize, f64)> = None;
                for (rid, rp) in &ring_vertices {
                    let d = (*rp - p).length();
                    if d <= 5e-3 && best.map(|(_, bd)| d < bd).unwrap_or(true) {
                        best = Some((*rid, d));
                    }
                }
                if let Some((rid, _)) = best {
                    *v = rid;
                }
            }
            let mut deduped: Vec<usize> = Vec::with_capacity(chain.len());
            for v in chain {
                if deduped.last() != Some(&v) {
                    deduped.push(v);
                }
            }
            while deduped.len() > 1 && deduped.first() == deduped.last() {
                deduped.pop();
            }
            let mut chain = deduped;
            if chain.len() < 3 {
                return err("Planar boundary has too few vertices.");
            }
            // Remove collinear split points left by BSP clipping so boundary
            // edges match the original cylinder facet chords again.
            let mut simplified = true;
            while simplified && chain.len() > 3 {
                simplified = false;
                let m = chain.len();
                let mut keep = vec![true; m];
                for i in 0..m {
                    let p = store.pos(chain[(i + m - 1) % m]);
                    let q = store.pos(chain[i]);
                    let r = store.pos(chain[(i + 1) % m]);
                    let a = q - p;
                    let b = r - q;
                    let len = a.length() + b.length();
                    if len > 1e-12 && a.cross(b).length() / len <= 1e-3 && a.dot(b) > 0.0 {
                        keep[i] = false;
                    }
                }
                let next_chain: Vec<usize> = chain
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| keep[*i])
                    .map(|(_, v)| *v)
                    .collect();
                if next_chain.len() >= 3 && next_chain.len() < chain.len() {
                    chain = next_chain;
                    simplified = true;
                }
            }
            loops.push(chain);
        }
        struct BoundLoop {
            pts2: Vec<(f64, f64)>,
            area: f64,
            edges: Vec<LoopEdge>,
        }
        let mut bounds: Vec<BoundLoop> = Vec::new();
        for chain in loops {
            let pts2: Vec<(f64, f64)> = chain
                .iter()
                .map(|id| {
                    let p = store.pos(*id);
                    (p.dot(u), p.dot(v))
                })
                .collect();
            let area = signed_area_2d(&pts2);
            if area.abs() < 1e-7 {
                return err("Planar boundary has zero area.");
            }
            let m = chain.len();
            let raw: Vec<(usize, usize)> = (0..m).map(|i| (chain[i], chain[(i + 1) % m])).collect();
            let mapped: Vec<Option<(usize, bool)>> =
                raw.iter().map(|key| chord_map.get(key).copied()).collect();
            let mut start = 0usize;
            for i in 0..m {
                let prev = mapped[(i + m - 1) % m];
                if prev != mapped[i] {
                    start = i;
                    break;
                }
            }
            let mut edges: Vec<LoopEdge> = Vec::new();
            let mut idx = 0usize;
            while idx < m {
                let e = raw[(start + idx) % m];
                match mapped[(start + idx) % m] {
                    Some((arc_id, forward)) => {
                        let mut count = 1usize;
                        while idx + count < m {
                            match mapped[(start + idx + count) % m] {
                                Some((aid, fw)) if aid == arc_id && fw == forward => count += 1,
                                _ => break,
                            }
                        }
                        let d = &arcs[arc_id];
                        let (want_start, want_end) = if forward {
                            (d.start_v, d.end_v)
                        } else {
                            (d.end_v, d.start_v)
                        };
                        let last_e = raw[(start + idx + count - 1) % m];
                        if e.0 != want_start || last_e.1 != want_end {
                            return err(format!(
                                "Planar boundary arc is incomplete (arc {arc_id}, count {count})."
                            ));
                        }
                        let expected_count = d.ring.len().saturating_sub(1);
                        if count != expected_count {
                            return err(format!(
                                "Planar boundary arc has a gap (arc {arc_id}, count {count}, expected {expected_count})."
                            ));
                        }
                        for k in 0..count {
                            let expect_v = if forward {
                                d.ring[k]
                            } else {
                                d.ring[d.ring.len() - 1 - k]
                            };
                            if raw[(start + idx + k) % m].0 != expect_v {
                                return err(format!(
                                    "Planar boundary arc is out of order (arc {arc_id}, step {k})."
                                ));
                            }
                        }
                        edges.push(LoopEdge::Arc { arc: arc_id, forward });
                        idx += count;
                    }
                    None => {
                        edges.push(LoopEdge::Line { a: e.0, b: e.1 });
                        idx += 1;
                    }
                }
            }
            for i in 0..edges.len() {
                let end = edges[i].endpoints(arcs).1;
                let start = edges[(i + 1) % edges.len()].endpoints(arcs).0;
                if end != start {
                    return err("Planar loop is not closed after arc collapse.");
                }
            }
            bounds.push(BoundLoop {
                pts2,
                area,
                edges,
            });
        }
        let outers: Vec<usize> = bounds
            .iter()
            .enumerate()
            .filter(|(_, b)| b.area > 0.0)
            .map(|(i, _)| i)
            .collect();
        let holes: Vec<usize> = bounds
            .iter()
            .enumerate()
            .filter(|(_, b)| b.area < 0.0)
            .map(|(i, _)| i)
            .collect();
        if outers.is_empty() {
            return err("Plane has no outer boundary.");
        }
        let mut face_loops: Vec<Vec<Vec<LoopEdge>>> = outers.iter().map(|_| Vec::new()).collect();
        for (oi, &bi) in outers.iter().enumerate() {
            face_loops[oi].push(bounds[bi].edges.clone());
        }
        for hi in holes {
            let pts = &bounds[hi].pts2;
            let mut sx = 0.0;
            let mut sy = 0.0;
            for (x, y) in pts {
                sx += x;
                sy += y;
            }
            let sample = (sx / pts.len() as f64, sy / pts.len() as f64);
            let mut best: Option<(usize, f64)> = None;
            for (oi, &bi) in outers.iter().enumerate() {
                if point_in_poly_2d(sample, &bounds[bi].pts2)
                    && best.map(|(_, ba)| bounds[bi].area < ba).unwrap_or(true)
                {
                    best = Some((oi, bounds[bi].area));
                }
            }
            let Some((oi, _)) = best else {
                return err("Planar hole is outside every outer loop.");
            };
            face_loops[oi].push(bounds[hi].edges.clone());
        }
        for loops in face_loops {
            let first_vid = loops
                .first()
                .and_then(|l| l.first())
                .map(|e| e.endpoints(arcs).0)
                .unwrap_or(vids[0]);
            faces.push(FaceDef {
                surface: SurfaceDef::Plane {
                    origin: store.pos(first_vid),
                    normal: n,
                },
                loops,
            });
        }
    }
    Ok(faces)
}

fn split_lines_at_vertices(faces: &mut [FaceDef], arcs: &[ArcDef], store: &VStore) -> Result<()> {
    let mut used: HashSet<usize> = HashSet::new();
    for f in faces.iter() {
        for lp in &f.loops {
            for e in lp {
                let (a, b) = e.endpoints(arcs);
                used.insert(a);
                used.insert(b);
            }
        }
    }
    let pts: Vec<(usize, V3)> = used.iter().map(|id| (*id, store.pos(*id))).collect();
    for f in faces.iter_mut() {
        for lp in f.loops.iter_mut() {
            let mut out: Vec<LoopEdge> = Vec::new();
            for e in lp.iter() {
                match e {
                    LoopEdge::Line { a, b } => {
                        let pa = store.pos(*a);
                        let pb = store.pos(*b);
                        let mut cuts: Vec<(f64, usize)> = Vec::new();
                        for (wid, wp) in &pts {
                            if wid == a || wid == b {
                                continue;
                            }
                            if let Some(t) = point_on_segment(*wp, pa, pb) {
                                cuts.push((t, *wid));
                            }
                        }
                        cuts.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap());
                        let mut chain = vec![*a];
                        for (_, wid) in cuts {
                            if chain.last() != Some(&wid) && wid != *b {
                                chain.push(wid);
                            }
                        }
                        chain.push(*b);
                        for pair in chain.windows(2) {
                            if pair[0] != pair[1] {
                                out.push(LoopEdge::Line {
                                    a: pair[0],
                                    b: pair[1],
                                });
                            }
                        }
                    }
                    LoopEdge::Arc { .. } => out.push(e.clone()),
                }
            }
            *lp = out;
        }
    }
    Ok(())
}

fn build_part(shape: &Shape) -> Result<PartBuild> {
    let mut store = VStore::new();
    for p in &shape.polys {
        for v in &p.vertices {
            store.get(*v);
        }
    }
    let (groups, mut faces, arcs, chord_map) = build_cylinders(shape, &mut store)?;
    let mut planar = build_planar_faces(shape, &mut store, &arcs, &chord_map)?;
    faces.append(&mut planar);
    if faces.is_empty() {
        return err("Shape has no B-rep faces.");
    }
    split_lines_at_vertices(&mut faces, &arcs, &store)?;
    let mut uses: HashMap<EdgeKey, Vec<bool>> = HashMap::new();
    for f in &faces {
        for lp in &f.loops {
            if lp.is_empty() {
                return err("Empty face loop.");
            }
            for i in 0..lp.len() {
                let cur = &lp[i];
                let nxt = &lp[(i + 1) % lp.len()];
                if cur.endpoints(&arcs).1 != nxt.endpoints(&arcs).0 {
                    return err("Face loop is not closed.");
                }
                match cur {
                    LoopEdge::Line { a, b } => {
                        if store.keys[*a] == store.keys[*b] {
                            return err("Zero length edge.");
                        }
                        let (lo, high, forward) = if a < b { (*a, *b, true) } else { (*b, *a, false) };
                        uses.entry(EdgeKey::Line(lo, high)).or_default().push(forward);
                    }
                    LoopEdge::Arc { arc, forward } => {
                        uses.entry(EdgeKey::Arc(*arc)).or_default().push(*forward);
                    }
                }
            }
        }
    }
    for (key, flags) in &uses {
        if flags.len() != 2 || flags[0] == flags[1] {
            return err(format!(
                "Open or non-manifold B-rep edge {key:?}: {} use(s).",
                flags.len()
            ));
        }
    }
    Ok(PartBuild {
        store,
        faces,
        arcs,
        groups,
    })
}

// --------------------------------------------------------------------------- STEP writer

fn arc_used(faces: &[FaceDef], arc_id: usize) -> bool {
    faces.iter().any(|f| {
        f.loops
            .iter()
            .any(|lp| lp.iter().any(|e| matches!(e, LoopEdge::Arc { arc, .. } if *arc == arc_id)))
    })
}

fn emit_part(doc: &mut crate::export::StepDoc, name: &str, shape: &Shape) -> Result<Option<i64>> {
    let PartBuild {
        store,
        faces,
        arcs,
        groups,
    } = match build_part(shape) {
        Ok(p) => p,
        Err(e) => {
            if std::env::var_os("CLAUDE3D_DEBUG_BREP").is_some() {
                eprintln!("analytic brep skipped for {name}: {}", e.0);
            }
            return Ok(None);
        }
    };
    let mut all_ids: Vec<usize> = Vec::new();
    let mut id_seen: HashSet<usize> = HashSet::new();
    for f in &faces {
        for lp in &f.loops {
            for e in lp {
                let ids = match e {
                    LoopEdge::Line { a, b } => vec![*a, *b],
                    LoopEdge::Arc { arc, .. } => vec![arcs[*arc].start_v, arcs[*arc].end_v],
                };
                for id in ids {
                    if id_seen.insert(id) {
                        all_ids.push(id);
                    }
                }
            }
        }
    }
    let mut vp_ids: HashMap<usize, i64> = HashMap::new();
    for id in &all_ids {
        let p = store.pos(*id);
        let cp = doc.b.add(format!(
            "CARTESIAN_POINT('',({},{},{}))",
            step_num(p.x),
            step_num(p.y),
            step_num(p.z)
        ));
        let vp = doc.b.add(format!("VERTEX_POINT('',#{cp})"));
        vp_ids.insert(*id, vp);
    }

    struct EdgeEmit {
        id: i64,
    }
    let mut edge_emits: HashMap<EdgeKey, EdgeEmit> = HashMap::new();
    let mut line_keys: Vec<(usize, usize)> = Vec::new();
    let mut line_seen: HashSet<(usize, usize)> = HashSet::new();
    for f in &faces {
        for lp in &f.loops {
            for e in lp {
                if let LoopEdge::Line { a, b } = e {
                    let key = if a < b { (*a, *b) } else { (*b, *a) };
                    if line_seen.insert(key) {
                        line_keys.push(key);
                    }
                }
            }
        }
    }
    line_keys.sort();
    for (lo, high) in line_keys {
        let p0 = store.pos(lo);
        let p1 = store.pos(high);
        let d = (p1 - p0).unit();
        let cp = doc.b.add(format!(
            "CARTESIAN_POINT('',({},{},{}))",
            step_num(p0.x),
            step_num(p0.y),
            step_num(p0.z)
        ));
        let dir = doc.b.add(format!("DIRECTION('',{})", step_dir(d)));
        let vec = doc.b.add(format!("VECTOR('',#{dir},1.)"));
        let line = doc.b.add(format!("LINE('',#{cp},#{vec})"));
        let ec = doc.b.add(format!(
            "EDGE_CURVE('',#{},#{},#{line},.T.)",
            vp_ids[&lo], vp_ids[&high]
        ));
        edge_emits.insert(EdgeKey::Line(lo, high), EdgeEmit { id: ec });
    }
    for (arc_id, a) in arcs.iter().enumerate() {
        if !arc_used(&faces, arc_id) {
            continue;
        }
        let g = &groups[arcs[arc_id].ring.first().map(|_| 0).unwrap_or(0)];
        let _ = g;
        // Find the group by matching arc level/ring endpoints? Arc does not store
        // group index; locate the cylinder that contains the arc endpoints.
        let p_start = store.pos(a.start_v);
        let mut found_group = None;
        for (gi, cand) in groups.iter().enumerate() {
            let rel = p_start - cand.origin;
            let t = rel.dot(cand.axis);
            let radial = rel - cand.axis * t;
            if (t - a.level).abs() < 4e-3
                && (radial.length() - cand.radius).abs() < 4e-3
                && arc_matches_group(&store, &arcs[arc_id], cand)
            {
                found_group = Some(gi);
                break;
            }
        }
        let Some(gi) = found_group else {
            return Ok(None);
        };
        let g = &groups[gi];
        let center = g.origin + g.axis * a.level;
        let (u, v) = plane_basis(g.axis);
        let radial = u * a.start.cos() + v * a.start.sin();
        let cp = doc.b.add(format!(
            "CARTESIAN_POINT('',({},{},{}))",
            step_num(center.x),
            step_num(center.y),
            step_num(center.z)
        ));
        let da = doc.b.add(format!("DIRECTION('',{})", step_dir(g.axis)));
        let dr = doc.b.add(format!("DIRECTION('',{})", step_dir(radial)));
        let ax = doc.b.add(format!("AXIS2_PLACEMENT_3D('',#{cp},#{da},#{dr})"));
        let circ = doc.b.add(format!("CIRCLE('',#{ax},{})", step_num(g.radius)));
        let ec = doc.b.add(format!(
            "EDGE_CURVE('',#{},#{},#{circ},.T.)",
            vp_ids[&a.start_v], vp_ids[&a.end_v]
        ));
        edge_emits.insert(EdgeKey::Arc(arc_id), EdgeEmit { id: ec });
    }

    let mut face_ids: Vec<i64> = Vec::new();
    for f in &faces {
        let mut bound_ids: Vec<i64> = Vec::new();
        for (li, lp) in f.loops.iter().enumerate() {
            let mut oe_ids: Vec<i64> = Vec::new();
            for e in lp {
                let (key, orient) = match e {
                    LoopEdge::Line { a, b } => {
                        let (lo, high, fw) = if a < b { (*a, *b, true) } else { (*b, *a, false) };
                        (EdgeKey::Line(lo, high), fw)
                    }
                    LoopEdge::Arc { arc, forward } => (EdgeKey::Arc(*arc), *forward),
                };
                let Some(em) = edge_emits.get(&key) else {
                    return Ok(None);
                };
                let oe = doc.b.add(format!(
                    "ORIENTED_EDGE('',*,*,#{}, {})",
                    em.id,
                    if orient { ".T." } else { ".F." }
                ));
                oe_ids.push(oe);
            }
            let list = oe_ids
                .iter()
                .map(|i| format!("#{i}"))
                .collect::<Vec<_>>()
                .join(",");
            let el = doc.b.add(format!("EDGE_LOOP('',({list}))"));
            let bound = if li == 0 {
                doc.b.add(format!("FACE_OUTER_BOUND('',#{el},.T.)"))
            } else {
                doc.b.add(format!("FACE_BOUND('',#{el},.T.)"))
            };
            bound_ids.push(bound);
        }
        let bstr = bound_ids
            .iter()
            .map(|i| format!("#{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let (surf_id, same_sense) = match &f.surface {
            SurfaceDef::Plane { origin, normal } => {
                let (ru, _) = plane_basis(*normal);
                let cp = doc.b.add(format!(
                    "CARTESIAN_POINT('',({},{},{}))",
                    step_num(origin.x),
                    step_num(origin.y),
                    step_num(origin.z)
                ));
                let dn = doc.b.add(format!("DIRECTION('',{})", step_dir(*normal)));
                let dr = doc.b.add(format!("DIRECTION('',{})", step_dir(ru)));
                let ax = doc
                    .b
                    .add(format!("AXIS2_PLACEMENT_3D('',#{cp},#{dn},#{dr})"));
                (doc.b.add(format!("PLANE('',#{ax})")), true)
            }
            SurfaceDef::Cylinder { group, outer } => {
                let g = &groups[*group];
                let (u, _) = plane_basis(g.axis);
                let cp = doc.b.add(format!(
                    "CARTESIAN_POINT('',({},{},{}))",
                    step_num(g.origin.x),
                    step_num(g.origin.y),
                    step_num(g.origin.z)
                ));
                let da = doc.b.add(format!("DIRECTION('',{})", step_dir(g.axis)));
                let dr = doc.b.add(format!("DIRECTION('',{})", step_dir(u)));
                let ax = doc
                    .b
                    .add(format!("AXIS2_PLACEMENT_3D('',#{cp},#{da},#{dr})"));
                let surf = doc
                    .b
                    .add(format!("CYLINDRICAL_SURFACE('',#{ax},{})", step_num(g.radius)));
                (surf, *outer)
            }
        };
        let af = doc.b.add(format!(
            "ADVANCED_FACE('',({bstr}),#{surf_id}, {})",
            if same_sense { ".T." } else { ".F." }
        ));
        face_ids.push(af);
    }
    if face_ids.is_empty() {
        return Ok(None);
    }
    let fs = face_ids
        .iter()
        .map(|i| format!("#{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let shell = doc.b.add(format!("CLOSED_SHELL('',({fs}))"));
    let brep = doc
        .b
        .add(format!("MANIFOLD_SOLID_BREP('{}',#{shell})", step_str(name)));
    Ok(Some(brep))
}

fn arc_matches_group(store: &VStore, arc: &ArcDef, g: &CylGroup) -> bool {
    for &id in &arc.ring {
        let rel = store.pos(id) - g.origin;
        let t = rel.dot(g.axis);
        let radial = rel - g.axis * t;
        if (t - arc.level).abs() > 4e-3 || (radial.length() - g.radius).abs() > 4e-3 {
            return false;
        }
    }
    true
}

pub fn write_analytic_step(path: &Path, title: &str, shapes: &[(String, Shape)]) -> Result<()> {
    let mut doc = step_doc_start(title, "claude3d analytic B-rep export");
    let mut breps: Vec<i64> = Vec::new();
    for (name, shape) in shapes {
        match emit_part(&mut doc, name, shape)? {
            Some(id) => breps.push(id),
            None => return err("Analytic STEP rebuild is not supported for this shape."),
        }
    }
    if breps.is_empty() {
        return err("No geometry to export as analytic STEP.");
    }
    step_doc_finish(doc, path, title, &breps, "1.E-4")
}
