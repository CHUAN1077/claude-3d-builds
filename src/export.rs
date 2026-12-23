//! Export builds as STL, 3MF, STEP, and flat cutting / paper templates.

use crate::mesh::{point_in_poly_2d, signed_area_2d, Mesh, V3};
use crate::project::{
    current_version, load_meshes, load_state, print_estimate_for_state, version_meta, LoadedPart, OUT_DIR,
};
use crate::util::{
    ctx, err, fmt, hex_to_rgb_str, json_f64, num, num4, pretty, rel_to, round_val, safe_name,
    xml_attr, xml_escape, write_json, Result,
};
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "claude3d 2.0";

fn color_3mf(color: &str) -> String {
    let [r, g, b] = hex_to_rgb_str(color, "#8a94a6");
    format!(
        "#{:02X}{:02X}{:02X}FF",
        (r * 255.0).round() as i32,
        (g * 255.0).round() as i32,
        (b * 255.0).round() as i32
    )
}

fn part_info<'a>(p: &'a LoadedPart, key: &str) -> &'a Value {
    static NULL: Value = Value::Null;
    p.info.get(key).unwrap_or(&NULL)
}

fn part_name(p: &LoadedPart) -> String {
    p.info
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("part")
        .to_string()
}

fn combined_mesh(parts: &[LoadedPart]) -> Mesh {
    let mut verts: Vec<V3> = Vec::new();
    let mut faces: Vec<[usize; 3]> = Vec::new();
    for p in parts {
        let off = verts.len();
        verts.extend(p.mesh.verts.iter().copied());
        for f in &p.mesh.faces {
            faces.push([f[0] + off, f[1] + off, f[2] + off]);
        }
    }
    Mesh { verts, faces }
}

// --------------------------------------------------------------------------- STL
fn export_stl(
    root: &Path,
    out_dir: &Path,
    state: &Value,
    parts: &[LoadedPart],
) -> Result<Vec<String>> {
    let stl_dir = out_dir.join("stl");
    ctx(fs::create_dir_all(&stl_dir), "Cannot create STL folder")?;
    let mut files = Vec::new();
    for p in parts {
        let target = stl_dir.join(format!("{}.stl", safe_name(&part_name(p), "part")));
        let src = p.mesh_path.clone();
        ctx(fs::copy(&src, &target), "Cannot copy STL")?;
        files.push(target.to_string_lossy().into_owned());
    }
    let combined = combined_mesh(parts);
    let pname = safe_name(
        state.get("name").and_then(|v| v.as_str()).unwrap_or("model"),
        "model",
    );
    let all_path = stl_dir.join(format!("{pname}_all.stl"));
    crate::util::ctx(crate::mesh::write_stl(&all_path, &combined), "Cannot write STL")?;
    files.push(all_path.to_string_lossy().into_owned());
    let _ = root;
    Ok(files)
}

// --------------------------------------------------------------------------- STEP (faceted B-rep)
pub(crate) fn step_str(s: &str) -> String {
    s.replace('\'', "''")
}

pub(crate) fn step_num(v: f64) -> String {
    let v = if v.abs() < 1e-12 { 0.0 } else { v };
    let mut s = format!("{:.6}", v);
    while s.ends_with('0') {
        s.pop();
    }
    if !s.contains('.') {
        s.push('.');
    }
    s
}

pub(crate) fn step_dir(v: V3) -> String {
    format!("({},{},{})", step_num(v.x), step_num(v.y), step_num(v.z))
}

pub(crate) struct StepBuilder {
    pub next: i64,
    pub lines: Vec<String>,
}

impl StepBuilder {
    pub(crate) fn new() -> Self {
        StepBuilder {
            next: 1,
            lines: Vec::new(),
        }
    }
    pub(crate) fn add(&mut self, body: String) -> i64 {
        let id = self.next;
        self.next += 1;
        self.lines.push(format!("#{id} = {body};"));
        id
    }
    pub(crate) fn head_for(&mut self, file_name: &str, description: &str) {
        let dt = crate::util::now_iso();
        self.lines.push("ISO-10303-21;".into());
        self.lines.push("HEADER;".into());
        self.lines.push(format!(
            "FILE_DESCRIPTION(('{}'),'2;1');",
            step_str(description)
        ));
        self.lines.push(format!(
            "FILE_NAME('{}','{}',('claude3d'),(''),'claude3d 2.0','claude3d 2.0','');",
            step_str(file_name),
            dt
        ));
        self.lines.push("FILE_SCHEMA(('CONFIG_CONTROL_DESIGN'));".into());
        self.lines.push("ENDSEC;".into());
        self.lines.push("DATA;".into());
    }
}

pub(crate) struct StepDoc {
    pub b: StepBuilder,
    pub pds: i64,
    pub origin: i64,
}

pub(crate) fn step_doc_start(title: &str, description: &str) -> StepDoc {
    let mut b = StepBuilder::new();
    b.head_for(&format!("{}.step", safe_name(title, "model")), description);
    let app = b.add("APPLICATION_CONTEXT('configuration controlled 3d designs of mechanical parts and assemblies')".into());
    b.add(format!(
        "APPLICATION_PROTOCOL_DEFINITION('international standard','config_control_design',1994,#{app})"
    ));
    let pctx = b.add(format!("PRODUCT_CONTEXT('',#{app},'mechanical')"));
    let prod = b.add(format!(
        "PRODUCT('{}','{}','',(#{pctx}))",
        step_str(title),
        step_str(title)
    ));
    let pdf = b.add(format!(
        "PRODUCT_DEFINITION_FORMATION_WITH_SPECIFIED_SOURCE('','',#{prod},.NOT_KNOWN.)"
    ));
    let dctx = b.add(format!("DESIGN_CONTEXT('',#{app},'design')"));
    let pd = b.add(format!("PRODUCT_DEFINITION('design','',#{pdf},#{dctx})"));
    let pds = b.add(format!("PRODUCT_DEFINITION_SHAPE('','',#{pd})"));
    let cp0 = b.add("CARTESIAN_POINT('',(0.,0.,0.))".into());
    let dz = b.add("DIRECTION('',(0.,0.,1.))".into());
    let dx = b.add("DIRECTION('',(1.,0.,0.))".into());
    let origin = b.add(format!("AXIS2_PLACEMENT_3D('',#{cp0},#{dz},#{dx})"));
    StepDoc { b, pds, origin }
}

pub(crate) fn step_doc_finish(
    doc: StepDoc,
    path: &Path,
    title: &str,
    breps: &[i64],
    uncertainty: &str,
) -> Result<()> {
    let StepDoc { mut b, pds, origin } = doc;
    let items = breps
        .iter()
        .map(|i| format!("#{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let ctx_id = b.next;
    let unc_id = ctx_id + 1;
    let len_id = ctx_id + 2;
    let ang_id = ctx_id + 3;
    let sol_id = ctx_id + 4;
    b.next += 5;
    b.lines.push(format!(
        "#{ctx_id} = ( GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{unc_id})) GLOBAL_UNIT_ASSIGNED_CONTEXT((#{len_id},#{ang_id},#{sol_id})) REPRESENTATION_CONTEXT('','','') );"
    ));
    b.lines.push(format!(
        "#{unc_id} = UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE({uncertainty}),#{len_id},'distance_accuracy_value','');"
    ));
    b.lines.push(format!(
        "#{len_id} = ( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) );"
    ));
    b.lines.push(format!(
        "#{ang_id} = ( NAMED_UNIT(*) PLANE_ANGLE_UNIT() SI_UNIT($,.RADIAN.) );"
    ));
    b.lines.push(format!(
        "#{sol_id} = ( NAMED_UNIT(*) SI_UNIT($,.STERADIAN.) SOLID_ANGLE_UNIT() );"
    ));
    let sr = b.add(format!(
        "SHAPE_REPRESENTATION('{}',(#{origin},{items}),#{ctx_id})",
        step_str(title)
    ));
    b.add(format!("SHAPE_DEFINITION_REPRESENTATION(#{pds},#{sr})"));
    b.lines.push("ENDSEC;".into());
    b.lines.push("END-ISO-10303-21;".into());
    let text = b.lines.join("\n") + "\n";
    ctx(fs::write(path, text), "Cannot write STEP file")
}

fn step_write(path: &Path, title: &str, meshes: &[(String, Mesh)]) -> Result<()> {
    let mut doc = step_doc_start(title, "claude3d faceted mesh export");
    let b = &mut doc.b;
    let mut breps: Vec<i64> = Vec::new();

    for (name, mesh) in meshes {
        if mesh.faces.is_empty() {
            continue;
        }
        let mut vps: Vec<i64> = Vec::with_capacity(mesh.verts.len());
        let mut cps: Vec<i64> = Vec::with_capacity(mesh.verts.len());
        for v in &mesh.verts {
            let cp = b.add(format!(
                "CARTESIAN_POINT('',({},{},{}))",
                step_num(v.x),
                step_num(v.y),
                step_num(v.z)
            ));
            let vp = b.add(format!("VERTEX_POINT('',#{cp})"));
            cps.push(cp);
            vps.push(vp);
        }
        let mut face_ids: Vec<i64> = Vec::with_capacity(mesh.faces.len());
        for f in &mesh.faces {
            let a = mesh.verts[f[0]];
            let bb = mesh.verts[f[1]];
            let c = mesh.verts[f[2]];
            let n = (bb - a).cross(c - a);
            let nl = n.length();
            if nl < 1e-12 {
                continue;
            }
            let nrm = n * (1.0 / nl);
            // Pick a reference direction not parallel to the normal.
            let refv = if nrm.x.abs() < 0.9 {
                V3::new(1.0, 0.0, 0.0)
            } else {
                V3::new(0.0, 1.0, 0.0)
            };
            let dn = b.add(format!("DIRECTION('',{})", step_dir(nrm)));
            let dr = b.add(format!("DIRECTION('',{})", step_dir(refv)));
            let axis = b.add(format!(
                "AXIS2_PLACEMENT_3D('',#{},#{dn},#{dr})",
                cps[f[0]]
            ));
            let plane = b.add(format!("PLANE('',#{axis})"));
            let idx = [f[0], f[1], f[2]];
            let mut oes: Vec<i64> = Vec::new();
            for k in 0..3 {
                let i0 = idx[k];
                let i1 = idx[(k + 1) % 3];
                let d = (mesh.verts[i1] - mesh.verts[i0]).unit();
                let line_d = b.add(format!("DIRECTION('',{})", step_dir(d)));
                let line = b.add(format!("LINE('',#{},#{line_d})", cps[i0]));
                let edge = b.add(format!(
                    "EDGE_CURVE('',#{},#{},#{line},.T.)",
                    vps[i0], vps[i1]
                ));
                let oe = b.add(format!("ORIENTED_EDGE('',*,*,#{edge},.T.)"));
                oes.push(oe);
            }
            let oes_s = oes
                .iter()
                .map(|i| format!("#{i}"))
                .collect::<Vec<_>>()
                .join(",");
            let lp = b.add(format!("EDGE_LOOP('',({oes_s}))"));
            let bound = b.add(format!("FACE_OUTER_BOUND('',#{lp},.T.)"));
            let face = b.add(format!("ADVANCED_FACE('',(#{bound}),#{plane},.T.)"));
            face_ids.push(face);
        }
        if face_ids.is_empty() {
            continue;
        }
        let fs = face_ids
            .iter()
            .map(|i| format!("#{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let shell = b.add(format!("CLOSED_SHELL('',({fs}))"));
        let brep = b.add(format!("MANIFOLD_SOLID_BREP('{}',#{shell})", step_str(name)));
        breps.push(brep);
    }
    if breps.is_empty() {
        return err("No geometry to export as STEP.");
    }
    step_doc_finish(doc, path, title, &breps, "1.E-5")
}

// --------------------------------------------------------------------------- 3MF
pub fn layout_on_bed(
    parts: &[LoadedPart],
    bed: Option<[f64; 3]>,
    gap: f64,
    margin: f64,
) -> (Vec<Value>, Vec<String>) {
    let bed = bed.unwrap_or([220.0, 220.0, 250.0]);
    let (bed_x, bed_y, bed_z) = (bed[0], bed[1], bed[2]);
    let mut warnings: Vec<String> = Vec::new();
    let mut placements: Vec<Value> = Vec::new();
    let eps = 1e-6;
    let place = |name: &str, t: [f64; 3], x: f64, y: f64, fits: bool| -> Value {
        let mut m = Map::new();
        m.insert("name".into(), Value::String(name.to_string()));
        m.insert(
            "translation".into(),
            Value::Array(t.iter().map(|v| round_val(*v, 4)).collect()),
        );
        m.insert("x".into(), round_val(x, 2));
        m.insert("y".into(), round_val(y, 2));
        m.insert("fits".into(), Value::Bool(fits));
        Value::Object(m)
    };
    if parts.len() == 1 {
        let p = &parts[0];
        let (mn, mx) = p.mesh.bounds();
        let (w, d, h) = (mx.x - mn.x, mx.y - mn.y, mx.z - mn.z);
        let fits = w <= bed_x - 2.0 * margin + eps
            && d <= bed_y - 2.0 * margin + eps
            && h <= bed_z + eps;
        let name = part_name(p);
        if w > bed_x - 2.0 * margin + eps || d > bed_y - 2.0 * margin + eps {
            warnings.push(format!(
                "Part '{}' ({} x {} mm) is larger than the bed ({} x {} mm).",
                name,
                fmt(w, 1),
                fmt(d, 1),
                fmt(bed_x, 0),
                fmt(bed_y, 0)
            ));
        }
        if h > bed_z + eps {
            warnings.push(format!(
                "Part '{}' is {} mm tall; the bed height is {} mm.",
                name,
                fmt(h, 1),
                fmt(bed_z, 0)
            ));
        }
        let t = [
            bed_x / 2.0 - (mn.x + mx.x) / 2.0,
            bed_y / 2.0 - (mn.y + mx.y) / 2.0,
            -mn.z,
        ];
        placements.push(place(&name, t, mn.x + t[0], mn.y + t[1], fits));
        return (placements, warnings);
    }
    let mut x_cursor = margin;
    let mut y_cursor = margin;
    let mut row_depth = 0.0f64;
    for p in parts {
        let (mn, mx) = p.mesh.bounds();
        let (w, d, h) = (mx.x - mn.x, mx.y - mn.y, mx.z - mn.z);
        let name = part_name(p);
        let mut fits = true;
        if w > bed_x - 2.0 * margin + eps || d > bed_y - 2.0 * margin + eps {
            fits = false;
            warnings.push(format!(
                "Part '{}' ({} x {} mm) is larger than the bed ({} x {} mm).",
                name,
                fmt(w, 1),
                fmt(d, 1),
                fmt(bed_x, 0),
                fmt(bed_y, 0)
            ));
        }
        if h > bed_z + eps {
            fits = false;
            warnings.push(format!(
                "Part '{}' is {} mm tall; the bed height is {} mm.",
                name,
                fmt(h, 1),
                fmt(bed_z, 0)
            ));
        }
        if x_cursor + w > bed_x - margin + eps && x_cursor > margin + eps {
            x_cursor = margin;
            y_cursor += row_depth + gap;
            row_depth = 0.0;
        }
        if y_cursor + d > bed_y - margin + eps {
            fits = false;
            warnings.push(format!(
                "No bed space left for part '{}'; it is placed outside the plate. Export it alone.",
                name
            ));
            x_cursor = margin;
            y_cursor = margin;
        }
        let t = [x_cursor - mn.x, y_cursor - mn.y, -mn.z];
        placements.push(place(&name, t, x_cursor, y_cursor, fits));
        x_cursor += w + gap;
        row_depth = row_depth.max(d);
    }
    (placements, warnings)
}

pub fn write_3mf(
    parts: &[LoadedPart],
    path: &Path,
    bed: Option<[f64; 3]>,
    title: &str,
    layout: bool,
    metadata: Option<&Value>,
) -> Result<Value> {
    if parts.is_empty() {
        return err("No parts to write to 3MF.");
    }
    if let Some(parent) = path.parent() {
        ctx(fs::create_dir_all(parent), "Cannot create 3MF folder")?;
    }
    let mut warnings: Vec<String> = Vec::new();
    let placements: Vec<Value> = if layout {
        let (pl, w) = layout_on_bed(parts, bed, 6.0, 5.0);
        warnings.extend(w);
        pl
    } else {
        parts
            .iter()
            .map(|p| {
                let (mn, _mx) = p.mesh.bounds();
                let mut m = Map::new();
                m.insert("name".into(), Value::String(part_name(p)));
                m.insert(
                    "translation".into(),
                    Value::Array(vec![
                        round_val(-mn.x, 4),
                        round_val(-mn.y, 4),
                        round_val(-mn.z, 4),
                    ]),
                );
                m.insert("x".into(), num(0.0));
                m.insert("y".into(), num(0.0));
                m.insert("fits".into(), Value::Bool(true));
                Value::Object(m)
            })
            .collect()
    };
    let mut model = String::new();
    model.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    model.push_str("<model unit=\"millimeter\" xml:lang=\"en-US\" xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\">\n");
    model.push_str(&format!("  <metadata name=\"Title\">{}</metadata>\n", xml_escape(title)));
    model.push_str(&format!(
        "  <metadata name=\"Application\">{APP_NAME}</metadata>\n"
    ));
    model.push_str("  <resources>\n    <basematerials id=\"1\">\n");
    for p in parts {
        let color = p
            .info
            .get("color")
            .and_then(|v| v.as_str())
            .unwrap_or("#8a94a6");
        model.push_str(&format!(
            "      <base name=\"{}\" displaycolor=\"{}\"/>\n",
            xml_attr(&part_name(p)),
            color_3mf(color)
        ));
    }
    model.push_str("    </basematerials>\n");
    for (i, p) in parts.iter().enumerate() {
        let obj_id = 2 + i;
        model.push_str(&format!(
            "    <object id=\"{obj_id}\" type=\"model\" name=\"{}\" pid=\"1\" pindex=\"{i}\">\n",
            xml_attr(&part_name(p))
        ));
        model.push_str("      <mesh>\n        <vertices>\n");
        for v in &p.mesh.verts {
            model.push_str(&format!(
                "          <vertex x=\"{}\" y=\"{}\" z=\"{}\"/>\n",
                num4(v.x),
                num4(v.y),
                num4(v.z)
            ));
        }
        model.push_str("        </vertices>\n        <triangles>\n");
        for f in &p.mesh.faces {
            model.push_str(&format!(
                "          <triangle v1=\"{}\" v2=\"{}\" v3=\"{}\"/>\n",
                f[0], f[1], f[2]
            ));
        }
        model.push_str("        </triangles>\n      </mesh>\n    </object>\n");
    }
    model.push_str("  </resources>\n  <build>\n");
    for (i, pl) in placements.iter().enumerate() {
        let t = pl
            .get("translation")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let t = |k: usize| t.get(k).and_then(|v| v.as_f64()).unwrap_or(0.0);
        model.push_str(&format!(
            "    <item objectid=\"{}\" transform=\"1 0 0 0 1 0 0 0 1 {} {} {}\"/>\n",
            2 + i,
            num4(t(0)),
            num4(t(1)),
            num4(t(2))
        ));
    }
    model.push_str("  </build>\n</model>\n");

    let content_types = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\n  <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\n  <Default Extension=\"model\" ContentType=\"application/vnd.ms-package.3dmanufacturing-3dmodel+xml\"/>\n</Types>\n";
    let rels = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\n  <Relationship Target=\"/3D/3dmodel.model\" Id=\"rel0\" Type=\"http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel\"/>\n</Relationships>\n";

    let file = ctx(fs::File::create(path), "Cannot create 3MF file")?;
    let mut zf = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    ctx(zf.start_file("[Content_Types].xml", opts), "3MF write failed")?;
    ctx(zf.write_all(content_types.as_bytes()), "3MF write failed")?;
    ctx(zf.start_file("_rels/.rels", opts), "3MF write failed")?;
    ctx(zf.write_all(rels.as_bytes()), "3MF write failed")?;
    ctx(zf.start_file("3D/3dmodel.model", opts), "3MF write failed")?;
    ctx(zf.write_all(model.as_bytes()), "3MF write failed")?;
    if let Some(md) = metadata {
        ctx(zf.start_file("Metadata/claude3d.json", opts), "3MF write failed")?;
        let text = serde_json::to_string_pretty(md).unwrap_or_else(|_| "{}".into());
        ctx(zf.write_all(text.as_bytes()), "3MF write failed")?;
    }
    ctx(zf.finish(), "3MF write failed")?;
    let mut out = Map::new();
    out.insert("path".into(), Value::String(path.to_string_lossy().into_owned()));
    out.insert("placements".into(), Value::Array(placements));
    out.insert(
        "warnings".into(),
        Value::Array(warnings.into_iter().map(Value::String).collect()),
    );
    Ok(Value::Object(out))
}

// --------------------------------------------------------------------------- flat templates
#[derive(Clone)]
struct FlatItem {
    name: String,
    polygons: Vec<Vec<Vec<(f64, f64)>>>,
    width: f64,
    height: f64,
}

#[derive(Clone)]
struct Placed {
    item: FlatItem,
    px: f64,
    py: f64,
}

fn close_ring(ring: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut r: Vec<(f64, f64)> = ring.to_vec();
    if r.len() >= 2 {
        let first = r[0];
        let last = r[r.len() - 1];
        if (first.0 - last.0).abs() > 1e-9 || (first.1 - last.1).abs() > 1e-9 {
            r.push(first);
        }
    }
    r
}

fn flat_outline(mesh: &Mesh) -> std::result::Result<Vec<Vec<(f64, f64)>>, String> {
    let (mn, mx) = mesh.bounds();
    let zc = (mn.z + mx.z) / 2.0;
    let loops = mesh.slice_loops(2, zc, 1e-4);
    let usable: Vec<Vec<(f64, f64)>> = loops
        .into_iter()
        .filter(|l| l.len() >= 3 && signed_area_2d(l).abs() > 1e-7)
        .map(|l| close_ring(&l))
        .collect();
    if usable.is_empty() {
        return Err("no usable horizontal faces".into());
    }
    Ok(usable)
}

fn flat_parts(parts: &[LoadedPart]) -> (Vec<FlatItem>, Vec<String>) {
    let mut items: Vec<FlatItem> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for p in parts {
        let mesh = &p.mesh;
        let name = part_name(p);
        let (mn, mx) = mesh.bounds();
        let (w, d, h) = (mx.x - mn.x, mx.y - mn.y, mx.z - mn.z);
        if h > 0.5 * w.min(d) || h <= 0.0 {
            warnings.push(format!(
                "Part '{}' is not a flat plate along XY (Z={} mm). Skipped for templates.",
                name,
                fmt(h, 1)
            ));
            continue;
        }
        let rings = match flat_outline(mesh) {
            Ok(r) => r,
            Err(exc) => {
                warnings.push(format!("Part '{}': outline failed ({exc}). Skipped.", name));
                continue;
            }
        };
        if rings.is_empty() {
            warnings.push(format!("Part '{}': no outline found. Skipped.", name));
            continue;
        }
        let minx = rings
            .iter()
            .flat_map(|r| r.iter())
            .map(|p| p.0)
            .fold(f64::INFINITY, f64::min);
        let miny = rings
            .iter()
            .flat_map(|r| r.iter())
            .map(|p| p.1)
            .fold(f64::INFINITY, f64::min);
        let maxx = rings
            .iter()
            .flat_map(|r| r.iter())
            .map(|p| p.0)
            .fold(f64::NEG_INFINITY, f64::max);
        let maxy = rings
            .iter()
            .flat_map(|r| r.iter())
            .map(|p| p.1)
            .fold(f64::NEG_INFINITY, f64::max);
        let norm: Vec<Vec<(f64, f64)>> = rings
            .iter()
            .map(|r| r.iter().map(|q| (q.0 - minx, q.1 - miny)).collect())
            .collect();
        // Determine nesting depth of each ring.
        let n = norm.len();
        let mut depth = vec![0usize; n];
        let areas: Vec<f64> = norm.iter().map(|r| signed_area_2d(r).abs()).collect();
        for i in 0..n {
            let sample = ring_sample(&norm[i]);
            let mut dcount = 0usize;
            for j in 0..n {
                if i == j {
                    continue;
                }
                if point_in_poly_2d(sample, &norm[j]) {
                    dcount += 1;
                }
            }
            depth[i] = dcount;
        }
        let mut groups: Vec<Vec<Vec<(f64, f64)>>> = Vec::new();
        let mut outer_of: HashMap<usize, usize> = HashMap::new();
        for i in 0..n {
            if depth[i] % 2 == 0 {
                outer_of.insert(i, groups.len());
                groups.push(vec![norm[i].clone()]);
            }
        }
        for i in 0..n {
            if depth[i] % 2 == 1 {
                let sample = ring_sample(&norm[i]);
                // Attach to the smallest even-depth ring that contains it.
                let mut best: Option<usize> = None;
                let mut best_area = f64::INFINITY;
                for &j in outer_of.keys() {
                    if point_in_poly_2d(sample, &norm[j]) && areas[j] < best_area {
                        best_area = areas[j];
                        best = outer_of.get(&j).copied();
                    }
                }
                if let Some(g) = best {
                    groups[g].push(norm[i].clone());
                } else {
                    groups.push(vec![norm[i].clone()]);
                }
            }
        }
        items.push(FlatItem {
            name,
            polygons: groups,
            width: maxx - minx,
            height: maxy - miny,
        });
    }
    (items, warnings)
}

fn ring_sample(ring: &[(f64, f64)]) -> (f64, f64) {
    // Use an interior point: average of vertices; for convex-ish loops this is
    // inside. Fall back to vertex average.
    let mut sx = 0.0;
    let mut sy = 0.0;
    let cnt = ring.len().max(1) as f64;
    for p in ring {
        sx += p.0;
        sy += p.1;
    }
    (sx / cnt, sy / cnt)
}

fn shelf_pack(items: &[FlatItem], avail_w: f64, avail_h: f64, gap: f64) -> (Vec<Vec<Placed>>, Vec<FlatItem>) {
    let mut order: Vec<&FlatItem> = items.iter().collect();
    order.sort_by(|a, b| {
        b.height
            .partial_cmp(&a.height)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.width.partial_cmp(&a.width).unwrap_or(std::cmp::Ordering::Equal))
    });
    let mut pages: Vec<Vec<Placed>> = Vec::new();
    let mut skipped: Vec<FlatItem> = Vec::new();
    let mut current: Vec<Placed> = Vec::new();
    let mut x = 0.0;
    let mut y = 0.0;
    let mut row_h = 0.0;
    for it in order {
        let (w, h) = (it.width, it.height);
        if w > avail_w + 1e-6 || h > avail_h + 1e-6 {
            skipped.push(it.clone());
            continue;
        }
        if x + w > avail_w + 1e-6 && !current.is_empty() {
            x = 0.0;
            y += row_h + gap;
            row_h = 0.0;
        }
        if y + h > avail_h + 1e-6 {
            if !current.is_empty() {
                pages.push(std::mem::take(&mut current));
            }
            x = 0.0;
            y = 0.0;
            row_h = 0.0;
        }
        current.push(Placed {
            item: it.clone(),
            px: x,
            py: y,
        });
        x += w + gap;
        row_h = row_h.max(h);
    }
    if !current.is_empty() {
        pages.push(current);
    }
    (pages, skipped)
}

fn svg_path_for(rings: &[Vec<(f64, f64)>], dx: f64, dy: f64) -> String {
    let mut segs: Vec<String> = Vec::new();
    for ring in rings {
        if ring.len() < 3 {
            continue;
        }
        let pts = ring
            .iter()
            .map(|(x, y)| format!("{} {}", num4(x + dx), num4(y + dy)))
            .collect::<Vec<_>>()
            .join(" L ");
        segs.push(format!("M {pts} Z"));
    }
    segs.join(" ")
}

fn write_flat_templates(
    items: &[FlatItem],
    out_dir: &Path,
    base: &str,
    formats: &[String],
) -> Result<Vec<String>> {
    ctx(fs::create_dir_all(out_dir), "Cannot create templates folder")?;
    let mut files: Vec<String> = Vec::new();
    let gap = 8.0;
    let margin = 10.0;
    let (packed, _skipped) = shelf_pack(items, 190.0, 270.0, gap);
    let placed: Vec<Placed> = packed.iter().flatten().cloned().collect();
    let has = |f: &str| formats.iter().any(|x| x == f);

    if has("svg") && !placed.is_empty() {
        let max_x = placed
            .iter()
            .map(|p| p.px + p.item.width)
            .fold(10.0f64, f64::max);
        let max_y = placed
            .iter()
            .map(|p| p.py + p.item.height)
            .fold(10.0f64, f64::max);
        let canvas_w = max_x + 2.0 * margin;
        let canvas_h = max_y + 2.0 * margin + 8.0;
        let mut s = String::new();
        s.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
        s.push_str(&format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}mm\" height=\"{}mm\" viewBox=\"0 0 {} {}\">\n",
            num4(canvas_w), num4(canvas_h), num4(canvas_w), num4(canvas_h)
        ));
        s.push_str(&format!(
            "  <rect x=\"0\" y=\"0\" width=\"{}\" height=\"{}\" fill=\"#ffffff\"/>\n",
            num4(canvas_w), num4(canvas_h)
        ));
        s.push_str(&format!(
            "  <text x=\"{}\" y=\"{}\" font-family=\"sans-serif\" font-size=\"4\" fill=\"#555555\">{} - 1:1 outlines in mm</text>\n",
            num4(margin), num4(canvas_h - 8.0), xml_escape(base)
        ));
        for it in &placed {
            let dx = margin + it.px;
            let dy = margin + 6.0 + it.py;
            let mut d = String::new();
            for (gi, group) in it.item.polygons.iter().enumerate() {
                let piece = svg_path_for(group, dx, dy);
                if gi == 0 {
                    d = piece;
                } else if !piece.is_empty() {
                    d.push(' ');
                    d.push_str(&piece);
                }
            }
            s.push_str(&format!(
                "  <path d=\"{}\" fill=\"none\" stroke=\"#111111\" stroke-width=\"0.25\" fill-rule=\"evenodd\"/>\n",
                d
            ));
            s.push_str(&format!(
                "  <text x=\"{}\" y=\"{}\" font-family=\"sans-serif\" font-size=\"3.5\" fill=\"#555555\">{}</text>\n",
                num4(dx),
                num4(dy + it.item.height + 4.5),
                xml_escape(&it.item.name)
            ));
        }
        s.push_str("</svg>\n");
        let svg_path = out_dir.join(format!("{}_outlines.svg", safe_name(base, "model")));
        ctx(fs::write(&svg_path, s), "Cannot write SVG")?;
        files.push(svg_path.to_string_lossy().into_owned());
    }

    if has("dxf") && !placed.is_empty() {
        let mut lines: Vec<String> = [
            "0", "SECTION", "2", "HEADER", "9", "$ACADVER", "1", "AC1009", "9", "$INSUNITS", "70", "4", "0",
            "ENDSEC", "0", "SECTION", "2", "ENTITIES",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        for it in &placed {
            let ox = margin + it.px;
            let oy = margin + it.py;
            for group in &it.item.polygons {
                for ring in group {
                    if ring.len() < 3 {
                        continue;
                    }
                    let pts: Vec<(f64, f64)> = ring.iter().map(|(x, y)| (x + ox, y + oy)).collect();
                    for i in 0..pts.len() - 1 {
                        let (x1, y1) = pts[i];
                        let (x2, y2) = pts[i + 1];
                        for g in [
                            "0".to_string(),
                            "LINE".into(),
                            "8".into(),
                            "OUTLINE".into(),
                            "10".into(),
                            num4(x1),
                            "20".into(),
                            num4(y1),
                            "30".into(),
                            "0".into(),
                            "11".into(),
                            num4(x2),
                            "21".into(),
                            num4(y2),
                            "31".into(),
                            "0".into(),
                        ] {
                            lines.push(g);
                        }
                    }
                }
            }
        }
        lines.extend(
            ["0", "ENDSEC", "0", "EOF"]
                .iter()
                .map(|s| s.to_string()),
        );
        let dxf_path = out_dir.join(format!("{}_outlines.dxf", safe_name(base, "model")));
        ctx(fs::write(&dxf_path, lines.join("\n") + "\n"), "Cannot write DXF")?;
        files.push(dxf_path.to_string_lossy().into_owned());
    }

    if has("pdf") && !placed.is_empty() {
        let pdf_path = out_dir.join(format!("{}_templates.pdf", safe_name(base, "model")));
        write_pdf_templates(items, base, &pdf_path)?;
        files.push(pdf_path.to_string_lossy().into_owned());
    }
    Ok(files)
}

fn pdf_escape(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('(', "\\(")
        .replace(')', "\\)")
}

fn pdf_text(x: f64, y: f64, size: f64, text: &str) -> String {
    format!(
        "BT /F1 {} Tf {} {} Td ({}) Tj ET\n",
        num4(size),
        num4(x),
        num4(y),
        pdf_escape(text)
    )
}

fn write_pdf_templates(items: &[FlatItem], base: &str, path: &Path) -> Result<()> {
    let page_w = 210.0f64;
    let page_h = 297.0f64;
    let m = 12.0f64;
    let header = 14.0f64;
    let usable_w = page_w - 2.0 * m;
    let usable_h = page_h - 2.0 * m - header;
    let (pages, _skipped) = shelf_pack(items, usable_w, usable_h, 8.0);
    let scale = 72.0 / 25.4;
    let pw = page_w * scale;
    let ph = page_h * scale;
    let total = pages.len().max(1);
    let mut streams: Vec<String> = Vec::new();
    if pages.is_empty() {
        let mut c = String::new();
        c.push_str(&pdf_text(m * scale, ph - 9.0 * scale, 9.0, &format!("{base} - cutting template (1:1 mm)")));
        c.push_str("0.6 w\n");
        let x1 = (page_w - m - 50.0) * scale;
        let x2 = (page_w - m) * scale;
        let yb = (page_h - 4.5) * scale;
        c.push_str(&format!("{x1} {yb} m {x2} {yb} l S\n"));
        c.push_str(&pdf_text(page_w - m - 37.0, page_h - 2.2, 5.5, "50 mm check"));
        streams.push(c);
    }
    for (pno, page) in pages.iter().enumerate() {
        let mut c = String::new();
        // Header.
        c.push_str(&pdf_text(
            m * scale,
            ph - 9.0 * scale,
            9.0,
            &format!("{base} - cutting template (1:1 mm)"),
        ));
        let right = format!("page {} / {total}", pno + 1);
        c.push_str(&pdf_text(
            (page_w - m - right.len() as f64 * 1.6) * scale,
            ph - 9.0 * scale,
            8.0,
            &right,
        ));
        // 50 mm check bar.
        let x1 = (page_w - m - 50.0) * scale;
        let x2 = (page_w - m) * scale;
        let yb = (page_h - 4.5) * scale;
        c.push_str(&format!("0.6 w {x1} {yb} m {x2} {yb} l S\n"));
        c.push_str(&pdf_text(
            (page_w - m - 37.0) * scale,
            (page_h - 2.2) * scale,
            5.5,
            "50 mm check",
        ));
        // Dashed page border.
        let bx1 = m * scale;
        let by1 = (page_h - m - usable_h) * scale;
        let bw = usable_w * scale;
        let bh = usable_h * scale;
        c.push_str(&format!(
            "0.3 w [2 2] 0 d {bx1} {by1} {bw} {bh} re S [] 0 d\n"
        ));
        for it in page {
            let ox = m + it.px;
            let oy = m + it.py;
            for group in &it.item.polygons {
                for ring in group {
                    if ring.len() < 2 {
                        continue;
                    }
                    for (i, (x, y)) in ring.iter().enumerate() {
                        let px = (x + ox) * scale;
                        let py = ph - (y + oy) * scale;
                        if i == 0 {
                            c.push_str(&format!("{px} {py} m "));
                        } else {
                            c.push_str(&format!("{px} {py} l "));
                        }
                    }
                    c.push_str("S\n");
                }
            }
            c.push_str(&pdf_text(
                ox * scale,
                ph - (oy + it.item.height + 2.0) * scale,
                6.0,
                &it.item.name,
            ));
        }
        // Make outline stroke consistent before each page end.
        streams.push(c);
    }
    if streams.is_empty() {
        return err("PDF template generation failed: no pages");
    }
    // Build PDF objects:
    // 1 Catalog, 2 Pages, 3 Font, then pairs (Page, Content) starting at 4.
    let mut objects: Vec<String> = Vec::new();
    let page_ids: Vec<i64> = (0..streams.len())
        .map(|i| 4 + (i as i64) * 2)
        .collect();
    let kids = page_ids
        .iter()
        .map(|i| format!("{i} 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    objects.push("<< /Type /Catalog /Pages 2 0 R >>".into());
    objects.push(format!(
        "<< /Type /Pages /Kids [{kids}] /Count {} >>",
        page_ids.len()
    ));
    objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".into());
    for (i, content) in streams.iter().enumerate() {
        let content_id = page_ids[i] + 1;
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources << /Font << /F1 3 0 R >> >> /Contents {content_id} 0 R >>",
            num4(pw),
            num4(ph)
        ));
        objects.push(format!(
            "<< /Length {} >>\nstream\n{}\nendstream",
            content.len(),
            content
        ));
    }
    let mut out = String::new();
    out.push_str("%PDF-1.4\n");
    out.push_str("%claude3d cutting templates\n");
    let mut offsets: Vec<usize> = Vec::new();
    for (i, obj) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n{}\nendobj\n", i + 1, obj));
    }
    let xref_pos = out.len();
    out.push_str(&format!("xref\n0 {}\n", objects.len() + 1));
    out.push_str("0000000000 65535 f \n");
    for off in &offsets {
        out.push_str(&format!("{off:010} 00000 n \n"));
    }
    out.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n",
        objects.len() + 1
    ));
    ctx(fs::write(path, out), "Cannot write PDF template")
}

// --------------------------------------------------------------------------- top level
fn export_step_all(
    root: &Path,
    out_dir: &Path,
    state: &Value,
    parts: &[LoadedPart],
) -> Result<(Vec<String>, bool)> {
    let step_dir = out_dir.join("step");
    ctx(fs::create_dir_all(&step_dir), "Cannot create STEP folder")?;
    let mut files = Vec::new();
    let mut all_analytic = true;
    let mut sidecars: Vec<(String, crate::mesh::Shape)> = Vec::new();
    for p in parts {
        let name = part_name(p);
        let target = step_dir.join(format!("{}.step", safe_name(&name, "part")));
        let sidecar = crate::brep::sidecar_path(&p.mesh_path);
        let loaded = if sidecar.is_file() {
            crate::brep::load_brep(&sidecar).ok()
        } else {
            None
        };
        match loaded {
            Some(shape) => {
                match crate::brep::write_analytic_step(
                    &target,
                    &name,
                    &[(name.clone(), shape.clone())],
                ) {
                    Ok(()) => {
                        sidecars.push((name.clone(), shape));
                    }
                    Err(_) => {
                        all_analytic = false;
                        step_write(&target, &name, &[(name.clone(), p.mesh.clone())])?;
                    }
                }
            }
            None => {
                all_analytic = false;
                step_write(&target, &name, &[(name.clone(), p.mesh.clone())])?;
            }
        }
        files.push(target.to_string_lossy().into_owned());
    }
    let pname = state.get("name").and_then(|v| v.as_str()).unwrap_or("model");
    let all_path = step_dir.join(format!("{}.step", safe_name(pname, "model")));
    let mut analytic_all = all_analytic && sidecars.len() == parts.len();
    if analytic_all {
        if crate::brep::write_analytic_step(&all_path, pname, &sidecars).is_err() {
            analytic_all = false;
        }
    }
    if !analytic_all {
        let meshes: Vec<(String, Mesh)> = parts
            .iter()
            .map(|p| (part_name(p), p.mesh.clone()))
            .collect();
        step_write(&all_path, pname, &meshes)?;
    }
    files.push(all_path.to_string_lossy().into_owned());
    let _ = root;
    Ok((files, all_analytic))
}

pub fn export_all(project: &Path, formats: &str, out: Option<&str>) -> Result<Value> {
    let root = project;
    let state = load_state(root)?;
    let v = current_version(&state);
    if v < 1 {
        return err("No build exists yet. Run `claude3d build` first.");
    }
    let mut wanted: Vec<String> = formats
        .split(',')
        .map(|f| f.trim().to_lowercase())
        .filter(|f| !f.is_empty())
        .collect();
    if wanted.iter().any(|f| f == "all") {
        wanted = ["stl", "3mf", "step", "svg", "dxf", "pdf"]
            .iter()
            .map(|s| s.to_string())
            .collect();
    }
    let known = ["stl", "3mf", "step", "svg", "dxf", "pdf"];
    let unknown: Vec<String> = wanted
        .iter()
        .filter(|f| !known.contains(&f.as_str()))
        .cloned()
        .collect();
    if !unknown.is_empty() {
        return err(format!(
            "Unknown export format(s): {}. Choose from: {} or all.",
            unknown.join(", "),
            known.join(", ")
        ));
    }
    if wanted.is_empty() {
        return err("Pick at least one export format.");
    }
    let out_dir = match out {
        Some(o) if !o.is_empty() => {
            let expanded = if let Some(rest) = o.strip_prefix("~/") {
                format!("{}/{}", std::env::var("HOME").unwrap_or_default(), rest)
            } else {
                o.to_string()
            };
            let p = PathBuf::from(expanded);
            if p.is_absolute() {
                p
            } else {
                root.join(p)
            }
        }
        _ => root.join(OUT_DIR),
    };
    ctx(fs::create_dir_all(&out_dir), "Cannot create output folder")?;

    let parts = load_meshes(root, Some(v))?;
    if parts.is_empty() {
        return err("This version has no parts to export.");
    }
    let mut files: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let meta = version_meta(root, v)?;
    let totals = meta.get("totals").cloned().unwrap_or(Value::Object(Map::new()));
    let has = |f: &str| wanted.iter().any(|x| x == f);

    if has("stl") {
        files.extend(export_stl(root, &out_dir, &state, &parts)?);
        notes.push("STL stores shape only: no units and no colors. Use 3MF or STEP when units and colors matter.".into());
    }
    if has("3mf") {
        let printer = state.get("printer").cloned().unwrap_or(Value::Null);
        let bed_arr = printer
            .get("bed_mm")
            .and_then(|v| v.as_array())
            .map(|a| {
                let mut b = [220.0, 220.0, 250.0];
                for i in 0..3.min(a.len()) {
                    if let Some(x) = a[i].as_f64() {
                        b[i] = x;
                    }
                }
                b
            });
        let mat = state
            .get("material")
            .and_then(|v| v.as_str())
            .unwrap_or("PLA");
        let printing = state.get("print").cloned().unwrap_or(Value::Null);
        let estimate = print_estimate_for_state(&state, &totals)?;
        let mut md = Map::new();
        md.insert("generator".into(), Value::String(APP_NAME.into()));
        md.insert("version".into(), Value::from(v));
        md.insert("material".into(), Value::String(mat.into()));
        md.insert("printer".into(), printer);
        md.insert("print_settings".into(), printing);
        md.insert("print_estimate".into(), estimate);
        md.insert(
            "note".into(),
            Value::String(
                "Geometry and colors follow the 3MF core spec. Print settings are hints, not slicer project settings."
                    .into(),
            ),
        );
        let title = state.get("name").and_then(|v| v.as_str()).unwrap_or("model");
        let target = out_dir
            .join("3mf")
            .join(format!("{}.3mf", safe_name(title, "model")));
        let res = write_3mf(
            &parts,
            &target,
            bed_arr,
            title,
            true,
            Some(&Value::Object(md)),
        )?;
        files.push(
            res.get("path")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
        );
        if let Some(ws) = res.get("warnings").and_then(|x| x.as_array()) {
            for w in ws {
                warnings.push(w.as_str().unwrap_or("").to_string());
            }
        }
        notes.push("3MF colors follow the 3MF core spec. Print settings are saved in Metadata/claude3d.json and the print.json file, not as slicer-specific settings.".into());
    }
    if has("step") {
        let (step_files, analytic) = export_step_all(root, &out_dir, &state, &parts)?;
        files.extend(step_files);
        if analytic {
            notes.push("STEP contains analytic planar faces and cylinders from the B-rep sidecar: edit sketches and features in CAD tools. It has no feature history.".into());
        } else {
            notes.push("STEP contains a faceted B-rep mesh (triangles, no analytic surfaces or feature history). Deleted features can leave traces; share STL or 3MF for confidential designs.".into());
        }
    }
    let flat_formats: Vec<String> = wanted
        .iter()
        .filter(|f| matches!(f.as_str(), "svg" | "dxf" | "pdf"))
        .cloned()
        .collect();
    if !flat_formats.is_empty() {
        let (items, flat_warnings) = flat_parts(&parts);
        warnings.extend(flat_warnings);
        if !items.is_empty() {
            let title = state.get("name").and_then(|v| v.as_str()).unwrap_or("model");
            let tfiles = write_flat_templates(&items, &out_dir.join("templates"), title, &flat_formats)?;
            files.extend(tfiles);
            notes.push("Templates are drawn at 1:1 in mm. Print them at 100% and check the 50 mm bar before cutting.".into());
        } else {
            warnings.push("No flat XY parts were found, so no cutting or paper templates were written.".into());
        }
    }
    let estimate = print_estimate_for_state(&state, &totals)?;
    let mut pm = Map::new();
    pm.insert("name".into(), state.get("name").cloned().unwrap_or(Value::Null));
    pm.insert("version".into(), Value::from(v));
    pm.insert("process".into(), state.get("process").cloned().unwrap_or(Value::Null));
    pm.insert("material".into(), state.get("material").cloned().unwrap_or(Value::Null));
    pm.insert("printer".into(), state.get("printer").cloned().unwrap_or(Value::Null));
    pm.insert("print".into(), state.get("print").cloned().unwrap_or(Value::Null));
    pm.insert("estimate".into(), estimate.clone());
    let part_summaries: Vec<Value> = parts
        .iter()
        .map(|p| {
            let mut m = Map::new();
            m.insert("name".into(), Value::String(part_name(p)));
            m.insert("bbox_mm".into(), part_info(p, "bbox_mm").clone());
            m.insert("mass_g".into(), part_info(p, "mass_g").clone());
            m.insert("color".into(), part_info(p, "color").clone());
            Value::Object(m)
        })
        .collect();
    pm.insert("parts".into(), Value::Array(part_summaries));
    pm.insert(
        "notes".into(),
        Value::Array(notes.iter().cloned().map(Value::String).collect()),
    );
    let print_json = out_dir.join("print.json");
    write_json(&print_json, &Value::Object(pm))?;
    files.push(print_json.to_string_lossy().into_owned());

    let rel_files: Vec<Value> = files.iter().map(|f| Value::String(rel_to(root, Path::new(f)))).collect();
    let mut res = Map::new();
    res.insert("version".into(), Value::from(v));
    res.insert(
        "out_dir".into(),
        Value::String(out_dir.to_string_lossy().into_owned()),
    );
    res.insert("formats".into(), Value::Array(wanted.iter().cloned().map(Value::String).collect()));
    res.insert("files".into(), Value::Array(rel_files));
    res.insert(
        "warnings".into(),
        Value::Array(warnings.into_iter().map(Value::String).collect()),
    );
    res.insert(
        "notes".into(),
        Value::Array(notes.into_iter().map(Value::String).collect()),
    );
    res.insert("estimate".into(), estimate);
    Ok(Value::Object(res))
}

#[allow(dead_code)]
fn _unused() {
    let _ = PI;
    let _ = json_f64(None, 0.0);
    let _ = pretty(&Value::Null);
}
