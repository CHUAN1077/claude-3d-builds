//! Import STL and 3MF files as editable CSG shapes.

use crate::mesh::{read_stl, Mesh, Shape, V3};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct ImportedPart {
    pub name: String,
    pub shape: Shape,
}

pub fn import_stl_shape(path: &Path) -> std::result::Result<Shape, String> {
    let parts = load_stl_parts(path)?;
    parts
        .into_iter()
        .next()
        .map(|p| p.shape)
        .ok_or_else(|| format!("STL file {} has no triangles.", path.display()))
}

pub fn load_stl_parts(path: &Path) -> std::result::Result<Vec<ImportedPart>, String> {
    let mesh = read_stl(path)?;
    if mesh.faces.is_empty() {
        return Err(format!("STL file {} has no triangles.", path.display()));
    }
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("import")
        .to_string();
    Ok(vec![ImportedPart {
        name,
        shape: Shape::from_mesh(&mesh),
    }])
}

pub fn import_3mf_shape(path: &Path) -> std::result::Result<Shape, String> {
    let parts = load_3mf_parts(path)?;
    let shapes: Vec<Shape> = parts.into_iter().map(|p| p.shape).collect();
    if shapes.is_empty() {
        return Err(format!("3MF file {} has no solid geometry.", path.display()));
    }
    Ok(Shape::combine(&shapes))
}

pub fn load_parts(path: &Path) -> std::result::Result<Vec<ImportedPart>, String> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "stl" => load_stl_parts(path),
        "3mf" => load_3mf_parts(path),
        _ => Err(format!(
            "Unsupported file type {:?} for {}. Use .stl or .3mf.",
            ext,
            path.display()
        )),
    }
}

// --------------------------------------------------------------------------- 3MF

#[derive(Clone, Copy, Debug)]
struct Transform {
    // Row form: out.x = dot(rx, p) + t.x, and so on.
    rx: [f64; 3],
    ry: [f64; 3],
    rz: [f64; 3],
    t: V3,
}

impl Transform {
    fn identity() -> Self {
        Transform {
            rx: [1.0, 0.0, 0.0],
            ry: [0.0, 1.0, 0.0],
            rz: [0.0, 0.0, 1.0],
            t: V3::default(),
        }
    }

    // 3MF stores 12 numbers with row-vector convention:
    // x' = x*m00 + y*m10 + z*m20 + tx, etc. Translation is in model units.
    fn parse(text: &str, unit_mm: f64) -> std::result::Result<Self, String> {
        let vals: Vec<f64> = text
            .split_whitespace()
            .map(|s| {
                s.parse::<f64>()
                    .map_err(|_| format!("Bad 3MF transform value {s:?}."))
            })
            .collect::<std::result::Result<_, _>>()?;
        if vals.len() != 12 || vals.iter().any(|v| !v.is_finite()) {
            return Err(format!("3MF transform must be 12 numbers, got {:?}.", text));
        }
        Ok(Transform {
            rx: [vals[0], vals[3], vals[6]],
            ry: [vals[1], vals[4], vals[7]],
            rz: [vals[2], vals[5], vals[8]],
            t: V3::new(vals[9] * unit_mm, vals[10] * unit_mm, vals[11] * unit_mm),
        })
    }

    fn apply(&self, p: V3) -> V3 {
        let a = |r: [f64; 3]| r[0] * p.x + r[1] * p.y + r[2] * p.z;
        V3::new(a(self.rx) + self.t.x, a(self.ry) + self.t.y, a(self.rz) + self.t.z)
    }

    // Result applies `child` first, then `self`.
    fn compose(&self, child: &Transform) -> Transform {
        let combine = |r: [f64; 3]| -> [f64; 3] {
            let mut out = [0.0; 3];
            for k in 0..3 {
                out[k] = r[0] * child.rx[k] + r[1] * child.ry[k] + r[2] * child.rz[k];
            }
            out
        };
        Transform {
            rx: combine(self.rx),
            ry: combine(self.ry),
            rz: combine(self.rz),
            t: self.apply(child.t),
        }
    }
}

#[derive(Clone, Debug)]
struct RefItem {
    object_id: String,
    transform: Transform,
    path: Option<String>,
}

#[derive(Clone, Debug)]
struct ObjectDef {
    id: String,
    name: Option<String>,
    part_number: Option<String>,
    verts: Vec<V3>,
    tris: Vec<[usize; 3]>,
    components: Vec<RefItem>,
}

#[derive(Clone, Debug)]
struct ModelDoc {
    path: String,
    objects: HashMap<String, ObjectDef>,
    order: Vec<String>,
    build: Vec<RefItem>,
}

#[derive(Debug)]
enum Event {
    Start(String, Vec<(String, String)>),
    Empty(String, Vec<(String, String)>),
    End(String),
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\r' | b'\n')
}

fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(k, _)| k == name)
        .or_else(|| {
            attrs
                .iter()
                .find(|(k, _)| k.rsplit(':').next() == Some(name))
        })
        .map(|(_, v)| v.as_str())
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '&' {
            out.push(c);
            continue;
        }
        let mut ent = String::new();
        let mut closed = false;
        for _ in 0..12 {
            match chars.peek() {
                Some(&';') => {
                    chars.next();
                    closed = true;
                    break;
                }
                Some(&n) if !n.is_whitespace() && n != '&' => {
                    ent.push(n);
                    chars.next();
                }
                _ => break,
            }
        }
        if closed {
            let decoded = match ent.as_str() {
                "amp" => Some("&".to_string()),
                "lt" => Some("<".to_string()),
                "gt" => Some(">".to_string()),
                "quot" => Some("\"".to_string()),
                "apos" => Some("'".to_string()),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string())
                }
                _ if ent.starts_with('#') => ent[1..]
                    .parse::<u32>()
                    .ok()
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
                _ => None,
            };
            if let Some(d) = decoded {
                out.push_str(&d);
            } else {
                out.push('&');
                out.push_str(&ent);
                out.push(';');
            }
        } else {
            out.push('&');
            out.push_str(&ent);
        }
    }
    out
}

fn find_tag_end(b: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    let mut quote = 0u8;
    while i < b.len() {
        let c = b[i];
        if quote != 0 {
            if c == quote {
                quote = 0;
            }
            i += 1;
            continue;
        }
        if c == b'"' || c == b'\'' {
            quote = c;
            i += 1;
            continue;
        }
        if c == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn parse_xml(xml: &str) -> std::result::Result<Vec<Event>, String> {
    let b = xml.as_bytes();
    let mut events = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        let Some(rel) = xml[i..].find('<') else {
            break;
        };
        i += rel;
        if xml[i..].starts_with("<?") {
            match xml[i..].find("?>") {
                Some(e) => {
                    i += e + 2;
                    continue;
                }
                None => return Err("3MF XML has an unclosed declaration.".into()),
            }
        }
        if xml[i..].starts_with("<!--") {
            match xml[i..].find("-->") {
                Some(e) => {
                    i += e + 3;
                    continue;
                }
                None => return Err("3MF XML has an unclosed comment.".into()),
            }
        }
        if xml[i..].starts_with("<![CDATA[") {
            match xml[i..].find("]]>") {
                Some(e) => {
                    i += e + 3;
                    continue;
                }
                None => return Err("3MF XML has an unclosed CDATA block.".into()),
            }
        }
        if xml[i..].starts_with("<!") {
            match xml[i..].find('>') {
                Some(e) => {
                    i += e + 1;
                    continue;
                }
                None => return Err("3MF XML has an unclosed declaration.".into()),
            }
        }
        if xml[i..].starts_with("</") {
            let end = xml[i..]
                .find('>')
                .ok_or_else(|| "3MF XML has an unclosed end tag.".to_string())?
                + i;
            let name = local_name(xml[i + 2..end].trim());
            events.push(Event::End(name.to_string()));
            i = end + 1;
            continue;
        }
        let end = find_tag_end(b, i + 1)
            .ok_or_else(|| "3MF XML has an unclosed tag.".to_string())?;
        let mut j = i + 1;
        while j < end && !is_ws(b[j]) {
            j += 1;
        }
        let name = local_name(&xml[i + 1..j]).to_string();
        let mut attrs = Vec::new();
        while j < end {
            while j < end && is_ws(b[j]) {
                j += 1;
            }
            if j >= end {
                break;
            }
            if b[j] == b'/' {
                j += 1;
                continue;
            }
            let ns = j;
            while j < end && !is_ws(b[j]) && b[j] != b'=' && b[j] != b'/' {
                j += 1;
            }
            if ns == j {
                j += 1;
                continue;
            }
            let aname = xml[ns..j].to_string();
            while j < end && is_ws(b[j]) {
                j += 1;
            }
            if j >= end || b[j] != b'=' {
                attrs.push((aname, String::new()));
                continue;
            }
            j += 1;
            while j < end && is_ws(b[j]) {
                j += 1;
            }
            if j >= end {
                break;
            }
            let q = b[j];
            let raw = if q == b'"' || q == b'\'' {
                j += 1;
                let vs = j;
                while j < end && b[j] != q {
                    j += 1;
                }
                let v = &xml[vs..j];
                if j < end {
                    j += 1;
                }
                v
            } else {
                let vs = j;
                while j < end && !is_ws(b[j]) && b[j] != b'>' {
                    j += 1;
                }
                &xml[vs..j]
            };
            attrs.push((aname, decode_entities(raw)));
        }
        let self_close = xml[i..end].trim_end().ends_with('/');
        if self_close {
            events.push(Event::Empty(name, attrs));
        } else {
            events.push(Event::Start(name, attrs));
        }
        i = end + 1;
    }
    Ok(events)
}

fn unit_mm(unit: &str) -> f64 {
    match unit.trim().to_ascii_lowercase().as_str() {
        "micron" => 0.001,
        "centimeter" => 10.0,
        "inch" => 25.4,
        "foot" => 304.8,
        "meter" => 1000.0,
        _ => 1.0,
    }
}

fn parse_vec3(attrs: &[(String, String)], names: [&str; 3], scale: f64) -> std::result::Result<V3, String> {
    let mut out = [0.0; 3];
    for (k, name) in names.iter().enumerate() {
        let text = attr(attrs, name).ok_or_else(|| format!("3MF element is missing attribute {name}."))?;
        let v = text
            .trim()
            .parse::<f64>()
            .map_err(|_| format!("Bad 3MF number {text:?} in {name}."))?;
        if !v.is_finite() {
            return Err(format!("3MF number in {name} is not finite."));
        }
        out[k] = v * scale;
    }
    Ok(V3::new(out[0], out[1], out[2]))
}

fn parse_ref(attrs: &[(String, String)], unit: f64) -> std::result::Result<RefItem, String> {
    let object_id = attr(attrs, "objectid")
        .ok_or_else(|| "3MF reference is missing objectid.".to_string())?
        .trim()
        .to_string();
    if object_id.is_empty() {
        return Err("3MF reference has an empty objectid.".into());
    }
    let transform = match attr(attrs, "transform") {
        Some(t) if !t.trim().is_empty() => Transform::parse(t, unit)?,
        _ => Transform::identity(),
    };
    let path = attr(attrs, "path")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    Ok(RefItem {
        object_id,
        transform,
        path,
    })
}

fn parse_model_doc(xml: &str, path: &str) -> std::result::Result<ModelDoc, String> {
    let events = parse_xml(xml)?;
    let mut doc = ModelDoc {
        path: path.to_string(),
        objects: HashMap::new(),
        order: Vec::new(),
        build: Vec::new(),
    };
    let mut unit = 1.0f64;
    let mut current: Option<ObjectDef> = None;
    let mut in_build = false;
    for ev in events {
        match ev {
            Event::Start(name, attrs) => match name.as_str() {
                "model" => {
                    if let Some(u) = attr(&attrs, "unit") {
                        unit = unit_mm(u);
                    }
                }
                "object" => {
                    let id = attr(&attrs, "id")
                        .ok_or_else(|| "3MF object is missing id.".to_string())?
                        .trim()
                        .to_string();
                    if id.is_empty() {
                        return Err("3MF object has an empty id.".into());
                    }
                    current = Some(ObjectDef {
                        id,
                        name: attr(&attrs, "name")
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty()),
                        part_number: attr(&attrs, "partnumber")
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty()),
                        verts: Vec::new(),
                        tris: Vec::new(),
                        components: Vec::new(),
                    });
                }
                "vertex" => {
                    if let Some(obj) = current.as_mut() {
                        let v = parse_vec3(&attrs, ["x", "y", "z"], unit)?;
                        obj.verts.push(v);
                    }
                }
                "triangle" => {
                    if let Some(obj) = current.as_mut() {
                        let mut idx = [0usize; 3];
                        for (k, name) in ["v1", "v2", "v3"].iter().enumerate() {
                            let text = attr(&attrs, name)
                                .ok_or_else(|| format!("3MF triangle is missing {name}."))?;
                            idx[k] = text
                                .trim()
                                .parse::<usize>()
                                .map_err(|_| format!("Bad 3MF vertex index {text:?}."))?;
                        }
                        obj.tris.push(idx);
                    }
                }
                "component" => {
                    let r = parse_ref(&attrs, unit)?;
                    if let Some(obj) = current.as_mut() {
                        obj.components.push(r);
                    }
                }
                "build" => in_build = true,
                "item" if in_build => {
                    doc.build.push(parse_ref(&attrs, unit)?);
                }
                _ => {}
            },
            Event::Empty(name, attrs) => match name.as_str() {
                "vertex" => {
                    if let Some(obj) = current.as_mut() {
                        let v = parse_vec3(&attrs, ["x", "y", "z"], unit)?;
                        obj.verts.push(v);
                    }
                }
                "triangle" => {
                    if let Some(obj) = current.as_mut() {
                        let mut idx = [0usize; 3];
                        for (k, name) in ["v1", "v2", "v3"].iter().enumerate() {
                            let text = attr(&attrs, name)
                                .ok_or_else(|| format!("3MF triangle is missing {name}."))?;
                            idx[k] = text
                                .trim()
                                .parse::<usize>()
                                .map_err(|_| format!("Bad 3MF vertex index {text:?}."))?;
                        }
                        obj.tris.push(idx);
                    }
                }
                "component" => {
                    let r = parse_ref(&attrs, unit)?;
                    if let Some(obj) = current.as_mut() {
                        obj.components.push(r);
                    }
                }
                "item" if in_build => {
                    doc.build.push(parse_ref(&attrs, unit)?);
                }
                _ => {}
            },
            Event::End(name) => match name.as_str() {
                "object" => {
                    if let Some(mut obj) = current.take() {
                        let nv = obj.verts.len();
                        obj.tris.retain(|t| t.iter().all(|&i| i < nv));
                        if !doc.objects.contains_key(&obj.id) {
                            doc.order.push(obj.id.clone());
                        }
                        doc.objects.insert(obj.id.clone(), obj);
                    }
                }
                "build" => in_build = false,
                _ => {}
            },
        }
    }
    Ok(doc)
}

fn normalize_segments(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    out.join("/")
}

fn normalize_zip_path(base: &str, reference: Option<&str>) -> String {
    let Some(r) = reference else {
        return base.to_string();
    };
    let raw = r.replace('\\', "/");
    let raw = raw.trim();
    if raw.is_empty() {
        return base.to_string();
    }
    if let Some(abs) = raw.strip_prefix('/') {
        return normalize_segments(abs);
    }
    let dir = base.rfind('/').map(|i| &base[..i]).unwrap_or("");
    normalize_segments(&format!("{dir}/{raw}"))
}

fn get_doc<'a>(docs: &'a HashMap<String, ModelDoc>, key: &str) -> Option<&'a ModelDoc> {
    docs.get(key).or_else(|| {
        docs.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    })
}

fn resolve_triangles(
    docs: &HashMap<String, ModelDoc>,
    doc_path: &str,
    object_id: &str,
    xf: &Transform,
    depth: usize,
    stack: &mut Vec<String>,
) -> std::result::Result<Vec<[V3; 3]>, String> {
    if depth > 64 {
        return Err("3MF component nesting is too deep or has a cycle.".into());
    }
    let doc = get_doc(docs, doc_path)
        .ok_or_else(|| format!("3MF references missing model part {doc_path:?}."))?;
    let obj = doc
        .objects
        .get(object_id)
        .ok_or_else(|| format!("3MF part {doc_path:?} has no object {object_id:?}."))?;
    let key = format!("{}\u{0}{}", doc.path, object_id);
    if stack.contains(&key) {
        return Err("3MF components form a cycle.".into());
    }
    stack.push(key);
    let mut tris = Vec::new();
    for t in &obj.tris {
        if let (Some(a), Some(b), Some(c)) = (
            obj.verts.get(t[0]),
            obj.verts.get(t[1]),
            obj.verts.get(t[2]),
        ) {
            tris.push([xf.apply(*a), xf.apply(*b), xf.apply(*c)]);
        }
    }
    for comp in &obj.components {
        let child_path = normalize_zip_path(&doc.path, comp.path.as_deref());
        let child_xf = xf.compose(&comp.transform);
        let child = resolve_triangles(
            docs,
            &child_path,
            &comp.object_id,
            &child_xf,
            depth + 1,
            stack,
        )?;
        tris.extend(child);
    }
    stack.pop();
    Ok(tris)
}

fn unique_name(base: &str, used: &mut HashSet<String>) -> String {
    if used.insert(base.to_string()) {
        return base.to_string();
    }
    for n in 2.. {
        let candidate = format!("{base}_{n}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    base.to_string()
}

fn load_zip_model_docs(path: &Path) -> std::result::Result<(String, HashMap<String, ModelDoc>), String> {
    let file = File::open(path)
        .map_err(|e| format!("Cannot open 3MF file {}: {e}", path.display()))?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| format!("Invalid 3MF archive {}: {e}", path.display()))?;
    let mut names: Vec<(String, String)> = Vec::new();
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| format!("Cannot read 3MF archive {}: {e}", path.display()))?;
        if entry.is_dir() {
            continue;
        }
        let original = entry.name().to_string();
        let normalized = original.replace('\\', "/");
        if normalized.to_ascii_lowercase().ends_with(".model") {
            names.push((normalized, original));
        }
    }
    if names.is_empty() {
        return Err(format!("3MF file {} has no .model part.", path.display()));
    }
    let main_idx = names
        .iter()
        .position(|(n, _)| n.eq_ignore_ascii_case("3D/3dmodel.model"))
        .unwrap_or_else(|| {
            names
                .iter()
                .enumerate()
                .min_by_key(|(_, (n, _))| n.len())
                .map(|(i, _)| i)
                .unwrap_or(0)
        });
    let main_path = names[main_idx].0.clone();
    let mut docs = HashMap::new();
    for (normalized, original) in names {
        let mut entry = archive
            .by_name(&original)
            .map_err(|e| format!("Cannot read 3MF part {normalized:?}: {e}"))?;
        if entry.size() > 512 * 1024 * 1024 {
            return Err(format!("3MF part {normalized:?} is too large."));
        }
        let mut buf = Vec::new();
        entry
            .read_to_end(&mut buf)
            .map_err(|e| format!("Cannot read 3MF part {normalized:?}: {e}"))?;
        let xml = String::from_utf8_lossy(&buf);
        let doc = parse_model_doc(&xml, &normalized)
            .map_err(|e| format!("3MF part {normalized:?}: {e}"))?;
        docs.insert(normalized, doc);
    }
    Ok((main_path, docs))
}

pub fn load_3mf_parts(path: &Path) -> std::result::Result<Vec<ImportedPart>, String> {
    let (main_path, docs) = load_zip_model_docs(path)?;
    let main = get_doc(&docs, &main_path)
        .ok_or_else(|| format!("3MF file {} has no main model.", path.display()))?;
    let items: Vec<(String, RefItem)> = if main.build.is_empty() {
        main.order
            .iter()
            .map(|id| {
                (
                    main.path.clone(),
                    RefItem {
                        object_id: id.clone(),
                        transform: Transform::identity(),
                        path: None,
                    },
                )
            })
            .collect()
    } else {
        main.build
            .iter()
            .map(|r| {
                (
                    normalize_zip_path(&main.path, r.path.as_deref()),
                    r.clone(),
                )
            })
            .collect()
    };
    let mut parts = Vec::new();
    let mut used_names = HashSet::new();
    for (doc_path, item) in items {
        let Some(doc) = get_doc(&docs, &doc_path) else {
            return Err(format!(
                "3MF references missing model part {doc_path:?}."
            ));
        };
        let Some(obj) = doc.objects.get(&item.object_id) else {
            return Err(format!(
                "3MF part {doc_path:?} has no object {:?}.",
                item.object_id
            ));
        };
        let name = obj
            .name
            .clone()
            .or_else(|| obj.part_number.clone())
            .unwrap_or_else(|| format!("part{}", obj.id));
        let mut stack = Vec::new();
        let tris =
            resolve_triangles(&docs, &doc_path, &item.object_id, &item.transform, 0, &mut stack)?;
        if tris.is_empty() {
            continue;
        }
        let mesh = Mesh::from_triangles(&tris);
        if mesh.faces.is_empty() {
            continue;
        }
        let (mn, mx) = mesh.bounds();
        if !mn.x.is_finite()
            || !mn.y.is_finite()
            || !mn.z.is_finite()
            || !mx.x.is_finite()
            || !mx.y.is_finite()
            || !mx.z.is_finite()
        {
            continue;
        }
        parts.push(ImportedPart {
            name: unique_name(&name, &mut used_names),
            shape: Shape::from_mesh(&mesh),
        });
    }
    if parts.is_empty() {
        return Err(format!(
            "3MF file {} has no solid geometry.",
            path.display()
        ));
    }
    Ok(parts)
}

// --------------------------------------------------------------------------- Rhai helpers

pub fn rhai_string(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
    )
}

pub fn import_model_source(ext: &str, rel_file: &str, part_name: &str) -> String {
    let file = rhai_string(rel_file);
    if ext.eq_ignore_ascii_case("stl") {
        let key = rhai_string(part_name);
        format!(
            r##"// Imported STL mesh. Edit params or build(p) to edit the model.
// Helpers: import_stl, scale, rotate_x/y/z, translate, bounds, booleans.
let params = #{{
    scale_x: 1.0,
    scale_y: 1.0,
    scale_z: 1.0,
    rotation_z: 0.0,
    offset_x: 0.0,
    offset_y: 0.0,
    offset_z: 0.0,
}};
let colors = #{{}};
colors[{key}] = "#4f8ef7";

fn build(p) {{
    let s = import_stl({file});
    s = scale(s, p.scale_x, p.scale_y, p.scale_z);
    s = rotate_z(s, p.rotation_z);
    s = translate(s, p.offset_x, p.offset_y, p.offset_z);
    let out = #{{}};
    out[{key}] = s;
    return out;
}}
"##
        )
    } else {
        format!(
            r#"// Imported 3MF parts. Edit params or build(p) to edit the model.
// Helpers: import_3mf_parts, import_3mf, scale, rotate_x/y/z, translate, bounds, booleans.
let params = #{{
    scale_x: 1.0,
    scale_y: 1.0,
    scale_z: 1.0,
    rotation_z: 0.0,
    offset_x: 0.0,
    offset_y: 0.0,
    offset_z: 0.0,
}};
let colors = #{{}};

fn build(p) {{
    let parts = import_3mf_parts({file});
    let out = #{{}};
    for name in parts.keys() {{
        let s = parts[name];
        s = scale(s, p.scale_x, p.scale_y, p.scale_z);
        s = rotate_z(s, p.rotation_z);
        s = translate(s, p.offset_x, p.offset_y, p.offset_z);
        out[name] = s;
    }}
    return out;
}}
"#
        )
    }
}
