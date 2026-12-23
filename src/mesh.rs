//! Tessellated CSG geometry: vectors, BSP polygons, meshes, primitives, STL, slicing.

use std::collections::HashMap;
use std::ops::{Add, Mul, Neg, Sub};

pub const EPS: f64 = 1e-5;
pub const WELD: f64 = 1e-4;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct V3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl V3 {
    pub fn new(x: f64, y: f64, z: f64) -> Self {
        V3 { x, y, z }
    }
    pub fn dot(self, o: V3) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    pub fn cross(self, o: V3) -> V3 {
        V3::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }
    pub fn length(self) -> f64 {
        self.dot(self).sqrt()
    }
    pub fn unit(self) -> V3 {
        let l = self.length();
        if l < 1e-12 {
            V3::new(0.0, 0.0, 0.0)
        } else {
            self * (1.0 / l)
        }
    }
    pub fn lerp(self, o: V3, t: f64) -> V3 {
        self + (o - self) * t
    }
    pub fn comp(self, axis: usize) -> f64 {
        match axis {
            0 => self.x,
            1 => self.y,
            _ => self.z,
        }
    }
    pub fn neg(self) -> V3 {
        V3::new(-self.x, -self.y, -self.z)
    }
}

impl Add for V3 {
    type Output = V3;
    fn add(self, o: V3) -> V3 {
        V3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}
impl Sub for V3 {
    type Output = V3;
    fn sub(self, o: V3) -> V3 {
        V3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}
impl Mul<f64> for V3 {
    type Output = V3;
    fn mul(self, s: f64) -> V3 {
        V3::new(self.x * s, self.y * s, self.z * s)
    }
}
impl Neg for V3 {
    type Output = V3;
    fn neg(self) -> V3 {
        V3::new(-self.x, -self.y, -self.z)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Plane {
    pub normal: V3,
    pub w: f64,
}

impl Plane {
    pub fn from_points(a: V3, b: V3, c: V3) -> Option<Plane> {
        let n = (b - a).cross(c - a).unit();
        if n.length() < 1e-9 {
            return None;
        }
        Some(Plane {
            normal: n,
            w: n.dot(a),
        })
    }
    pub fn flip(&mut self) {
        self.normal = -self.normal;
        self.w = -self.w;
    }
}

/// Exact surface metadata kept beside a tessellated polygon so STEP export can
/// rebuild analytic faces instead of only triangles.
#[derive(Clone, Debug, PartialEq)]
pub enum Analytic {
    Cylinder { origin: V3, axis: V3, radius: f64 },
}

#[derive(Clone, Debug)]
pub struct Polygon {
    pub vertices: Vec<V3>,
    pub plane: Plane,
    pub analytic: Option<Analytic>,
}

impl Polygon {
    pub fn new(vertices: Vec<V3>) -> Option<Polygon> {
        if vertices.len() < 3 {
            return None;
        }
        let mut plane = None;
        for i in 2..vertices.len() {
            if let Some(p) = Plane::from_points(vertices[0], vertices[1], vertices[i]) {
                plane = Some(p);
                break;
            }
        }
        plane.map(|plane| Polygon { vertices, plane, analytic: None })
    }
    pub fn flip(&mut self) {
        self.vertices.reverse();
        self.plane.flip();
    }
}

// Classification bits.
const COPLANAR: u8 = 0;
const FRONT: u8 = 1;
const BACK: u8 = 2;
const SPANNING: u8 = 3;

#[allow(clippy::too_many_arguments)]
fn split_polygon(
    plane: &Plane,
    polygon: &Polygon,
    coplanar_front: &mut Vec<Polygon>,
    coplanar_back: &mut Vec<Polygon>,
    front: &mut Vec<Polygon>,
    back: &mut Vec<Polygon>,
) {
    let mut polygon_type = 0u8;
    let mut types = Vec::with_capacity(polygon.vertices.len());
    for v in &polygon.vertices {
        let t = plane.normal.dot(*v) - plane.w;
        let ty = if t < -EPS {
            BACK
        } else if t > EPS {
            FRONT
        } else {
            COPLANAR
        };
        polygon_type |= ty;
        types.push(ty);
    }
    match polygon_type {
        COPLANAR => {
            if plane.normal.dot(polygon.plane.normal) > 0.0 {
                coplanar_front.push(polygon.clone());
            } else {
                coplanar_back.push(polygon.clone());
            }
        }
        FRONT => front.push(polygon.clone()),
        BACK => back.push(polygon.clone()),
        _ => {
            let mut f: Vec<V3> = Vec::new();
            let mut b: Vec<V3> = Vec::new();
            let n = polygon.vertices.len();
            for i in 0..n {
                let j = (i + 1) % n;
                let ti = types[i];
                let tj = types[j];
                let vi = polygon.vertices[i];
                let vj = polygon.vertices[j];
                if ti != BACK {
                    f.push(vi);
                }
                if ti != FRONT {
                    b.push(vi);
                }
                if (ti | tj) == SPANNING {
                    let denom = plane.normal.dot(vj - vi);
                    if denom.abs() > 1e-12 {
                        let t = (plane.w - plane.normal.dot(vi)) / denom;
                        let v = vi.lerp(vj, t);
                        f.push(v);
                        b.push(v);
                    }
                }
            }
            if f.len() >= 3 {
                if let Some(mut p) = Polygon::new(f) {
                    p.analytic = polygon.analytic.clone();
                    front.push(p);
                }
            }
            if b.len() >= 3 {
                if let Some(mut p) = Polygon::new(b) {
                    p.analytic = polygon.analytic.clone();
                    back.push(p);
                }
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Node {
    plane: Option<Plane>,
    front: Option<Box<Node>>,
    back: Option<Box<Node>>,
    polygons: Vec<Polygon>,
}

impl Node {
    fn empty() -> Node {
        Node::default()
    }
    fn new(polygons: Vec<Polygon>) -> Node {
        let mut n = Node::empty();
        if !polygons.is_empty() {
            n.build(polygons);
        }
        n
    }
    fn invert(&mut self) {
        if let Some(p) = &mut self.plane {
            p.flip();
        }
        for p in &mut self.polygons {
            p.flip();
        }
        if let Some(f) = &mut self.front {
            f.invert();
        }
        if let Some(b) = &mut self.back {
            b.invert();
        }
        std::mem::swap(&mut self.front, &mut self.back);
    }
    fn clip_polygons(&self, polygons: Vec<Polygon>) -> Vec<Polygon> {
        let Some(plane) = &self.plane else {
            return polygons;
        };
        let (mut cf, mut cb, mut f, mut b) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for p in &polygons {
            split_polygon(plane, p, &mut cf, &mut cb, &mut f, &mut b);
        }
        let mut front = cf;
        front.extend(f);
        let mut back = cb;
        back.extend(b);
        if let Some(fr) = &self.front {
            front = fr.clip_polygons(front);
        }
        if let Some(bk) = &self.back {
            back = bk.clip_polygons(back);
        } else {
            back.clear();
        }
        front.extend(back);
        front
    }
    fn clip_to(&mut self, other: &Node) {
        let polys = std::mem::take(&mut self.polygons);
        self.polygons = other.clip_polygons(polys);
        if let Some(f) = &mut self.front {
            f.clip_to(other);
        }
        if let Some(b) = &mut self.back {
            b.clip_to(other);
        }
    }
    fn build(&mut self, polygons: Vec<Polygon>) {
        if polygons.is_empty() {
            return;
        }
        if self.plane.is_none() {
            self.plane = Some(polygons[0].plane);
        }
        let plane = self.plane.unwrap();
        let (mut cf, mut cb, mut f, mut b) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        for p in &polygons {
            split_polygon(&plane, p, &mut cf, &mut cb, &mut f, &mut b);
        }
        self.polygons.extend(cf);
        self.polygons.extend(cb);
        if !f.is_empty() {
            self.front
                .get_or_insert_with(|| Box::new(Node::empty()))
                .build(f);
        }
        if !b.is_empty() {
            self.back
                .get_or_insert_with(|| Box::new(Node::empty()))
                .build(b);
        }
    }
    fn all_polygons(&self) -> Vec<Polygon> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }
    fn collect(&self, out: &mut Vec<Polygon>) {
        out.extend(self.polygons.iter().cloned());
        if let Some(f) = &self.front {
            f.collect(out);
        }
        if let Some(b) = &self.back {
            b.collect(out);
        }
    }
}

pub fn csg_union(a: &[Polygon], b: &[Polygon]) -> Vec<Polygon> {
    let mut na = Node::new(a.to_vec());
    let mut nb = Node::new(b.to_vec());
    na.clip_to(&nb);
    nb.clip_to(&na);
    nb.invert();
    nb.clip_to(&na);
    nb.invert();
    na.build(nb.all_polygons());
    na.all_polygons()
}

pub fn csg_subtract(a: &[Polygon], b: &[Polygon]) -> Vec<Polygon> {
    let mut na = Node::new(a.to_vec());
    let mut nb = Node::new(b.to_vec());
    na.invert();
    na.clip_to(&nb);
    nb.clip_to(&na);
    nb.invert();
    nb.clip_to(&na);
    nb.invert();
    na.build(nb.all_polygons());
    na.invert();
    na.all_polygons()
}

pub fn csg_intersect(a: &[Polygon], b: &[Polygon]) -> Vec<Polygon> {
    let mut na = Node::new(a.to_vec());
    let mut nb = Node::new(b.to_vec());
    na.invert();
    nb.clip_to(&na);
    nb.invert();
    na.clip_to(&nb);
    nb.clip_to(&na);
    na.build(nb.all_polygons());
    na.invert();
    na.all_polygons()
}

// --------------------------------------------------------------------------- mesh

#[derive(Clone, Debug, Default)]
pub struct Mesh {
    pub verts: Vec<V3>,
    pub faces: Vec<[usize; 3]>,
}

fn cell_key(v: V3, cell: f64) -> (i64, i64, i64) {
    (
        (v.x / cell).round() as i64,
        (v.y / cell).round() as i64,
        (v.z / cell).round() as i64,
    )
}

fn triangle_area(a: V3, b: V3, c: V3) -> f64 {
    0.5 * (b - a).cross(c - a).length()
}

impl Mesh {
    pub fn from_polygons(polys: &[Polygon]) -> Mesh {
        let mut tris: Vec<[V3; 3]> = Vec::new();
        for p in polys {
            for t in triangulate_poly_3d(&p.vertices, p.plane.normal) {
                tris.push([p.vertices[t[0]], p.vertices[t[1]], p.vertices[t[2]]]);
            }
        }
        Mesh::from_triangles(&tris)
    }

    pub fn from_triangles(tris: &[[V3; 3]]) -> Mesh {
        let mut verts: Vec<V3> = Vec::new();
        let mut buckets: HashMap<(i64, i64, i64), Vec<usize>> = HashMap::new();
        let weld2 = WELD * WELD;
        fn add_vertex(
            verts: &mut Vec<V3>,
            buckets: &mut HashMap<(i64, i64, i64), Vec<usize>>,
            p: V3,
            weld2: f64,
        ) -> usize {
            let key = cell_key(p, WELD);
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        if let Some(list) = buckets.get(&(key.0 + dx, key.1 + dy, key.2 + dz)) {
                            for &idx in list {
                                let q = verts[idx];
                                if (q - p).dot(q - p) <= weld2 {
                                    return idx;
                                }
                            }
                        }
                    }
                }
            }
            let idx = verts.len();
            verts.push(p);
            buckets.entry(key).or_default().push(idx);
            idx
        }
        let mut faces: Vec<[usize; 3]> = Vec::new();
        for t in tris {
            let a = add_vertex(&mut verts, &mut buckets, t[0], weld2);
            let b = add_vertex(&mut verts, &mut buckets, t[1], weld2);
            let c = add_vertex(&mut verts, &mut buckets, t[2], weld2);
            if a == b || b == c || a == c {
                continue;
            }
            if triangle_area(verts[a], verts[b], verts[c]) < 1e-10 {
                continue;
            }
            faces.push([a, b, c]);
        }
        let mut mesh = Mesh { verts, faces };
        mesh.repair_tjunctions();
        mesh.compact();
        let v = mesh.signed_volume();
        if v < 0.0 {
            for f in &mut mesh.faces {
                f.swap(1, 2);
            }
        }
        mesh
    }

    fn repair_tjunctions(&mut self) {
        let verts = &self.verts;
        let tol2 = 1e-5_f64 * 1e-5_f64;
        // Spatial grid keyed by vertex position. Edges scan only the cells
        // their bounding box touches instead of every vertex in the mesh.
        let mut total_len = 0.0;
        let mut edge_count = 0usize;
        for f in &self.faces {
            for k in 0..3 {
                total_len += (verts[f[(k + 1) % 3]] - verts[f[k]]).length();
                edge_count += 1;
            }
        }
        let avg_edge = if edge_count > 0 { total_len / edge_count as f64 } else { 1.0 };
        let cell = avg_edge.max(1e-3);
        let mut grid: HashMap<(i64, i64, i64), Vec<usize>> = HashMap::new();
        if verts.len() <= 256 {
            // Small meshes are faster with a direct scan.
        } else {
            for (vi, v) in verts.iter().enumerate() {
                grid.entry(cell_key(*v, cell)).or_default().push(vi);
            }
        }
        let use_grid = !grid.is_empty();
        let mut faces: Vec<[usize; 3]> = Vec::with_capacity(self.faces.len());
        for f in &self.faces {
            let mut poly: Vec<usize> = Vec::new();
            for k in 0..3 {
                let a = f[k];
                let b = f[(k + 1) % 3];
                if poly.last() != Some(&a) {
                    poly.push(a);
                }
                let va = verts[a];
                let vb = verts[b];
                let ab = vb - va;
                let len2 = ab.dot(ab);
                if len2 < 1e-18 {
                    continue;
                }
                let mut mids: Vec<(f64, usize)> = Vec::new();
                let mut test_vertex = |vi: usize, vp: V3| {
                    if vi == a || vi == b {
                        return;
                    }
                    let t = (vp - va).dot(ab) / len2;
                    if t > 1e-6 && t < 1.0 - 1e-6 {
                        let proj = va + ab * t;
                        if (vp - proj).dot(vp - proj) <= tol2 {
                            mids.push((t, vi));
                        }
                    }
                };
                if use_grid {
                    let lo = cell_key(
                        V3::new(va.x.min(vb.x), va.y.min(vb.y), va.z.min(vb.z)),
                        cell,
                    );
                    let hi = cell_key(
                        V3::new(va.x.max(vb.x), va.y.max(vb.y), va.z.max(vb.z)),
                        cell,
                    );
                    let cells = (hi.0 - lo.0 + 1) as i128
                        * (hi.1 - lo.1 + 1) as i128
                        * (hi.2 - lo.2 + 1) as i128;
                    if cells <= 4096 {
                        for ix in lo.0..=hi.0 {
                            for iy in lo.1..=hi.1 {
                                for iz in lo.2..=hi.2 {
                                    if let Some(list) = grid.get(&(ix, iy, iz)) {
                                        for &vi in list {
                                            test_vertex(vi, verts[vi]);
                                        }
                                    }
                                }
                            }
                        }
                    } else {
                        for (vi, vp) in verts.iter().enumerate() {
                            test_vertex(vi, *vp);
                        }
                    }
                } else {
                    for (vi, vp) in verts.iter().enumerate() {
                        test_vertex(vi, *vp);
                    }
                }
                mids.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
                mids.dedup_by_key(|m| m.1);
                for (_, vi) in mids {
                    if poly.last() != Some(&vi) {
                        poly.push(vi);
                    }
                }
            }
            while poly.len() > 1 && poly[0] == *poly.last().unwrap() {
                poly.pop();
            }
            if poly.len() < 3 {
                continue;
            }
            let pts: Vec<V3> = poly.iter().map(|&i| verts[i]).collect();
            let mut normal = V3::default();
            for k in 1..pts.len() - 1 {
                let n = (pts[k] - pts[0]).cross(pts[k + 1] - pts[0]);
                if n.length() > 1e-12 {
                    normal = n.unit();
                    break;
                }
            }
            for t in triangulate_poly_3d(&pts, normal) {
                let a = poly[t[0]];
                let b = poly[t[1]];
                let c = poly[t[2]];
                if a == b || b == c || a == c {
                    continue;
                }
                if triangle_area(verts[a], verts[b], verts[c]) < 1e-10 {
                    continue;
                }
                faces.push([a, b, c]);
            }
        }
        self.faces = faces;
    }

    fn compact(&mut self) {
        let mut remap: Vec<Option<usize>> = vec![None; self.verts.len()];
        let mut new_verts: Vec<V3> = Vec::new();
        for f in &mut self.faces {
            for idx in f.iter_mut() {
                let ni = match remap[*idx] {
                    Some(n) => n,
                    None => {
                        let n = new_verts.len();
                        new_verts.push(self.verts[*idx]);
                        remap[*idx] = Some(n);
                        n
                    }
                };
                *idx = ni;
            }
        }
        self.verts = new_verts;
    }

    pub fn signed_volume(&self) -> f64 {
        let mut v = 0.0;
        for f in &self.faces {
            let a = self.verts[f[0]];
            let b = self.verts[f[1]];
            let c = self.verts[f[2]];
            v += a.dot(b.cross(c)) / 6.0;
        }
        v
    }

    pub fn volume(&self) -> f64 {
        self.signed_volume().abs()
    }

    pub fn area(&self) -> f64 {
        self.faces
            .iter()
            .map(|f| triangle_area(self.verts[f[0]], self.verts[f[1]], self.verts[f[2]]))
            .sum()
    }

    pub fn bounds(&self) -> (V3, V3) {
        if self.verts.is_empty() {
            return (V3::default(), V3::default());
        }
        let mut mn = self.verts[0];
        let mut mx = self.verts[0];
        for v in &self.verts {
            mn.x = mn.x.min(v.x);
            mn.y = mn.y.min(v.y);
            mn.z = mn.z.min(v.z);
            mx.x = mx.x.max(v.x);
            mx.y = mx.y.max(v.y);
            mx.z = mx.z.max(v.z);
        }
        (mn, mx)
    }

    pub fn centroid(&self) -> V3 {
        let vol = self.signed_volume();
        if vol.abs() > 1e-9 {
            let mut c = V3::default();
            for f in &self.faces {
                let a = self.verts[f[0]];
                let b = self.verts[f[1]];
                let d = self.verts[f[2]];
                let w = a.dot(b.cross(d)) / 6.0;
                c = c + (a + b + d) * (0.25 * w);
            }
            return c * (1.0 / vol);
        }
        if self.verts.is_empty() {
            return V3::default();
        }
        let mut c = V3::default();
        for v in &self.verts {
            c = c + *v;
        }
        c * (1.0 / self.verts.len() as f64)
    }

    fn edge_counts(&self) -> (HashMap<(usize, usize), usize>, HashMap<(usize, usize), usize>) {
        let mut undirected: HashMap<(usize, usize), usize> = HashMap::new();
        let mut directed: HashMap<(usize, usize), usize> = HashMap::new();
        for f in &self.faces {
            for k in 0..3 {
                let a = f[k];
                let b = f[(k + 1) % 3];
                let key = if a < b { (a, b) } else { (b, a) };
                *undirected.entry(key).or_insert(0) += 1;
                *directed.entry((a, b)).or_insert(0) += 1;
            }
        }
        (undirected, directed)
    }

    pub fn watertight(&self) -> bool {
        if self.faces.is_empty() {
            return false;
        }
        let (undirected, _) = self.edge_counts();
        undirected.values().all(|&c| c == 2)
    }

    pub fn is_valid(&self) -> bool {
        if self.faces.is_empty() {
            return false;
        }
        let (undirected, directed) = self.edge_counts();
        undirected.values().all(|&c| c == 2)
            && directed.values().all(|&c| c == 1)
            && self.signed_volume() > 1e-9
    }

    pub fn solids(&self) -> usize {
        if self.faces.is_empty() {
            return 0;
        }
        let n = self.verts.len();
        let mut parent: Vec<usize> = (0..n).collect();
        fn find(parent: &mut Vec<usize>, mut x: usize) -> usize {
            while parent[x] != x {
                parent[x] = parent[parent[x]];
                x = parent[x];
            }
            x
        }
        for f in &self.faces {
            let a = find(&mut parent, f[0]);
            let b = find(&mut parent, f[1]);
            if a != b {
                parent[a] = b;
            }
            let c = find(&mut parent, f[2]);
            let b = find(&mut parent, f[1]);
            if c != b {
                parent[c] = b;
            }
        }
        let mut roots: std::collections::HashSet<usize> = std::collections::HashSet::new();
        for f in &self.faces {
            roots.insert(find(&mut parent, f[0]));
        }
        roots.len()
    }

    pub fn translate(&mut self, d: V3) {
        for v in &mut self.verts {
            *v = *v + d;
        }
    }

    pub fn transformed(&self, d: V3) -> Mesh {
        let mut m = self.clone();
        m.translate(d);
        m
    }
}

// --------------------------------------------------------------------------- shape (CSG polygons)

fn polys_signed_volume(polys: &[Polygon]) -> f64 {
    let mut v = 0.0;
    for p in polys {
        for i in 1..p.vertices.len().saturating_sub(1) {
            v += p.vertices[0].dot(p.vertices[i].cross(p.vertices[i + 1])) / 6.0;
        }
    }
    v
}

#[derive(Clone, Debug, Default)]
pub struct Shape {
    pub polys: Vec<Polygon>,
}

impl Shape {
    pub fn new(mut polys: Vec<Polygon>) -> Shape {
        if polys_signed_volume(&polys) < 0.0 {
            for p in &mut polys {
                p.flip();
            }
        }
        Shape { polys }
    }
    pub fn from_mesh(mesh: &Mesh) -> Shape {
        let mut polys = Vec::with_capacity(mesh.faces.len());
        for f in &mesh.faces {
            if let Some(p) = Polygon::new(vec![
                mesh.verts[f[0]],
                mesh.verts[f[1]],
                mesh.verts[f[2]],
            ]) {
                polys.push(p);
            }
        }
        Shape::new(polys)
    }
    pub fn empty() -> Shape {
        Shape { polys: Vec::new() }
    }
    pub fn mesh(&self) -> Mesh {
        Mesh::from_polygons(&self.polys)
    }
    pub fn translate(&self, d: V3) -> Shape {
        let polys = self
            .polys
            .iter()
            .map(|p| {
                let vertices: Vec<V3> = p.vertices.iter().map(|v| *v + d).collect();
                let mut np = p.clone();
                np.vertices = vertices;
                np.plane.w += np.plane.normal.dot(d);
                if let Some(Analytic::Cylinder { origin, .. }) = &mut np.analytic {
                    *origin = *origin + d;
                }
                np
            })
            .collect();
        Shape { polys }
    }
    pub fn combine(shapes: &[Shape]) -> Shape {
        let mut polys: Vec<Polygon> = Vec::new();
        for s in shapes {
            polys.extend(s.polys.iter().cloned());
        }
        Shape::new(polys)
    }
    pub fn bounds(&self) -> (V3, V3) {
        let mut mn = V3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
        let mut mx = V3::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        let mut any = false;
        for p in &self.polys {
            for v in &p.vertices {
                any = true;
                mn.x = mn.x.min(v.x);
                mn.y = mn.y.min(v.y);
                mn.z = mn.z.min(v.z);
                mx.x = mx.x.max(v.x);
                mx.y = mx.y.max(v.y);
                mx.z = mx.z.max(v.z);
            }
        }
        if !any {
            return (V3::default(), V3::default());
        }
        (mn, mx)
    }
    pub fn scaled(&self, sx: f64, sy: f64, sz: f64) -> Shape {
        if (sx - 1.0).abs() < 1e-12 && (sy - 1.0).abs() < 1e-12 && (sz - 1.0).abs() < 1e-12 {
            return self.clone();
        }
        let reverse = sx * sy * sz < 0.0;
        let mut polys = Vec::with_capacity(self.polys.len());
        for p in &self.polys {
            let mut vertices: Vec<V3> = p
                .vertices
                .iter()
                .map(|v| V3::new(v.x * sx, v.y * sy, v.z * sz))
                .collect();
            if reverse {
                vertices.reverse();
            }
            if let Some(mut np) = Polygon::new(vertices) {
                np.analytic = None;
                polys.push(np);
            }
        }
        Shape::new(polys)
    }
    pub fn rotated(&self, axis: V3, degrees: f64) -> Shape {
        let u = axis.unit();
        if u.length() < 0.5 || degrees == 0.0 {
            return self.clone();
        }
        let th = degrees.to_radians();
        let (s, c) = th.sin_cos();
        let rot = |v: V3| v * c + u.cross(v) * s + u * (u.dot(v) * (1.0 - c));
        let mut polys = Vec::with_capacity(self.polys.len());
        for p in &self.polys {
            let vertices: Vec<V3> = p.vertices.iter().map(|v| rot(*v)).collect();
            if let Some(mut np) = Polygon::new(vertices) {
                if let Some(Analytic::Cylinder { origin, axis, radius }) = &p.analytic {
                    np.analytic = Some(Analytic::Cylinder {
                        origin: rot(*origin),
                        axis: rot(*axis).unit(),
                        radius: *radius,
                    });
                }
                polys.push(np);
            }
        }
        Shape::new(polys)
    }
    pub fn union(&self, other: &Shape) -> Shape {
        Shape {
            polys: csg_union(&self.polys, &other.polys),
        }
    }
    pub fn subtract(&self, other: &Shape) -> Shape {
        Shape {
            polys: csg_subtract(&self.polys, &other.polys),
        }
    }
    pub fn intersect(&self, other: &Shape) -> Shape {
        Shape {
            polys: csg_intersect(&self.polys, &other.polys),
        }
    }
    pub fn union_all(shapes: &[Shape]) -> Shape {
        let mut polys: Vec<Polygon> = Vec::new();
        // Build a single tree by unioning sequentially to keep BSP stable.
        let mut acc: Option<Shape> = None;
        for s in shapes {
            acc = Some(match acc {
                None => s.clone(),
                Some(a) => a.union(s),
            });
        }
        if let Some(a) = acc {
            polys = a.polys;
        }
        Shape { polys }
    }
}

// --------------------------------------------------------------------------- primitives

fn poly(points: &[V3]) -> Polygon {
    Polygon::new(points.to_vec()).expect("valid polygon")
}

pub fn box_shape(w: f64, h: f64, d: f64) -> Shape {
    let (x, y, z) = (w / 2.0, h / 2.0, d / 2.0);
    let v = |a: f64, b: f64, c: f64| V3::new(a, b, c);
    let polys = vec![
        poly(&[
            v(x, -y, -z),
            v(x, y, -z),
            v(x, y, z),
            v(x, -y, z),
        ]),
        poly(&[
            v(-x, y, -z),
            v(-x, -y, -z),
            v(-x, -y, z),
            v(-x, y, z),
        ]),
        poly(&[
            v(x, y, -z),
            v(-x, y, -z),
            v(-x, y, z),
            v(x, y, z),
        ]),
        poly(&[
            v(-x, -y, -z),
            v(x, -y, -z),
            v(x, -y, z),
            v(-x, -y, z),
        ]),
        poly(&[
            v(-x, -y, z),
            v(x, -y, z),
            v(x, y, z),
            v(-x, y, z),
        ]),
        poly(&[
            v(-x, y, -z),
            v(x, y, -z),
            v(x, -y, -z),
            v(-x, -y, -z),
        ]),
    ];
    Shape::new(polys)
}

pub fn cylinder_shape(radius: f64, height: f64) -> Shape {
    cylinder_segments(radius, height, 48)
}

pub fn cylinder_segments(radius: f64, height: f64, segments: usize) -> Shape {
    let n = segments.max(3);
    let r = radius;
    let z0 = -height / 2.0;
    let z1 = height / 2.0;
    let mut polys = Vec::with_capacity(n + 2);
    let mut top = Vec::with_capacity(n);
    let mut bottom = Vec::with_capacity(n);
    for i in 0..n {
        let a = 2.0 * std::f64::consts::PI * i as f64 / n as f64;
        let (cx, sy) = (r * a.cos(), r * a.sin());
        top.push(V3::new(cx, sy, z1));
        bottom.push(V3::new(cx, sy, z0));
    }
    for i in 0..n {
        let j = (i + 1) % n;
        let mut side = poly(&[
            bottom[i],
            bottom[j],
            top[j],
            top[i],
        ]);
        side.analytic = Some(Analytic::Cylinder {
            origin: V3::new(0.0, 0.0, 0.0),
            axis: V3::new(0.0, 0.0, 1.0),
            radius: r,
        });
        polys.push(side);
    }
    polys.push(poly(&top));
    let mut bot_rev = bottom.clone();
    bot_rev.reverse();
    polys.push(poly(&bot_rev));
    Shape::new(polys)
}

pub fn sphere_shape(radius: f64) -> Shape {
    sphere_segments(radius, 48, 24)
}

pub fn sphere_segments(radius: f64, segments: usize, rings: usize) -> Shape {
    let seg = segments.max(3);
    let rng = rings.max(2);
    let r = radius;
    let point = |i: usize, j: usize| -> V3 {
        let theta = 2.0 * std::f64::consts::PI * (i % seg) as f64 / seg as f64;
        let phi = std::f64::consts::PI * j as f64 / rng as f64;
        V3::new(
            r * phi.sin() * theta.cos(),
            r * phi.sin() * theta.sin(),
            r * phi.cos(),
        )
    };
    let mut polys = Vec::new();
    let top = V3::new(0.0, 0.0, r);
    let bottom = V3::new(0.0, 0.0, -r);
    for i in 0..seg {
        polys.push(poly(&[top, point(i, 1), point(i + 1, 1)]));
    }
    for j in 1..rng - 1 {
        for i in 0..seg {
            let a = point(i, j);
            let b = point(i, j + 1);
            let c = point(i + 1, j + 1);
            let d = point(i + 1, j);
            polys.push(poly(&[a, b, c, d]));
        }
    }
    for i in 0..seg {
        polys.push(poly(&[bottom, point(i + 1, rng - 1), point(i, rng - 1)]));
    }
    Shape::new(polys)
}

fn triangulate_poly_3d(pts: &[V3], normal: V3) -> Vec<[usize; 3]> {
    let n = pts.len();
    if n < 3 {
        return Vec::new();
    }
    if n == 3 {
        return vec![[0, 1, 2]];
    }
    let ax = normal.x.abs();
    let ay = normal.y.abs();
    let az = normal.z.abs();
    let (u, v) = if az >= ax && az >= ay {
        (0, 1)
    } else if ay >= ax {
        (0, 2)
    } else {
        (1, 2)
    };
    let p2: Vec<(f64, f64)> = pts.iter().map(|p| (p.comp(u), p.comp(v))).collect();
    let area = signed_area_2d(&p2);
    let orient = if area >= 0.0 { 1.0 } else { -1.0 };
    let cross = |a: usize, b: usize, c: usize| -> f64 {
        (p2[b].0 - p2[a].0) * (p2[c].1 - p2[a].1)
            - (p2[b].1 - p2[a].1) * (p2[c].0 - p2[a].0)
    };
    let mut idx: Vec<usize> = (0..n).collect();
    let mut tris: Vec<[usize; 3]> = Vec::with_capacity(n - 2);
    let mut guard = 0usize;
    while idx.len() > 3 {
        let m = idx.len();
        let mut clipped = false;
        for k in 0..m {
            let i0 = idx[(k + m - 1) % m];
            let i1 = idx[k];
            let i2 = idx[(k + 1) % m];
            if cross(i0, i1, i2) * orient <= 1e-12 {
                continue;
            }
            let mut contains = false;
            for &j in &idx {
                if j == i0 || j == i1 || j == i2 {
                    continue;
                }
                if point_in_triangle_2d(p2[j], p2[i0], p2[i1], p2[i2]) {
                    contains = true;
                    break;
                }
            }
            if contains {
                continue;
            }
            tris.push([i0, i1, i2]);
            idx.remove(k);
            clipped = true;
            break;
        }
        guard += 1;
        if !clipped || guard > n * n + 10 {
            break;
        }
    }
    if idx.len() == 3 {
        tris.push([idx[0], idx[1], idx[2]]);
    } else if idx.len() > 3 {
        for k in 1..idx.len() - 1 {
            tris.push([idx[0], idx[k], idx[k + 1]]);
        }
    }
    tris
}

pub fn signed_area_2d(pts: &[(f64, f64)]) -> f64 {
    let n = pts.len();
    if n < 3 {
        return 0.0;
    }
    let mut a = 0.0;
    for i in 0..n {
        let j = (i + 1) % n;
        a += pts[i].0 * pts[j].1 - pts[j].0 * pts[i].1;
    }
    0.5 * a
}

fn clean_polygon_2d(points: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut pts: Vec<(f64, f64)> = Vec::new();
    for &p in points {
        if let Some(q) = pts.last() {
            if (p.0 - q.0).abs() < 1e-9 && (p.1 - q.1).abs() < 1e-9 {
                continue;
            }
        }
        pts.push(p);
    }
    if pts.len() > 1 {
        let first = pts[0];
        let last = *pts.last().unwrap();
        if (first.0 - last.0).abs() < 1e-9 && (first.1 - last.1).abs() < 1e-9 {
            pts.pop();
        }
    }
    if signed_area_2d(&pts) < 0.0 {
        pts.reverse();
    }
    pts
}

fn point_in_triangle_2d(p: (f64, f64), a: (f64, f64), b: (f64, f64), c: (f64, f64)) -> bool {
    let cross = |u: (f64, f64), v: (f64, f64)| u.0 * v.1 - u.1 * v.0;
    let ab = (b.0 - a.0, b.1 - a.1);
    let bc = (c.0 - b.0, c.1 - b.1);
    let ca = (a.0 - c.0, a.1 - c.1);
    let ap = (p.0 - a.0, p.1 - a.1);
    let bp = (p.0 - b.0, p.1 - b.1);
    let cp = (p.0 - c.0, p.1 - c.1);
    let d1 = cross(ab, ap);
    let d2 = cross(bc, bp);
    let d3 = cross(ca, cp);
    let has_neg = d1 < -1e-12 || d2 < -1e-12 || d3 < -1e-12;
    let has_pos = d1 > 1e-12 || d2 > 1e-12 || d3 > 1e-12;
    !(has_neg && has_pos)
}

fn ear_clip(points: &[(f64, f64)]) -> Vec<[usize; 3]> {
    let n = points.len();
    if n < 3 {
        return Vec::new();
    }
    let mut idx: Vec<usize> = (0..n).collect();
    let mut tris = Vec::with_capacity(n - 2);
    let cross = |a: (f64, f64), b: (f64, f64), c: (f64, f64)| -> f64 {
        (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0)
    };
    let mut guard = 0usize;
    while idx.len() > 3 {
        let m = idx.len();
        let mut clipped = false;
        for k in 0..m {
            let i0 = idx[(k + m - 1) % m];
            let i1 = idx[k];
            let i2 = idx[(k + 1) % m];
            let a = points[i0];
            let b = points[i1];
            let c = points[i2];
            if cross(a, b, c) <= 1e-12 {
                continue;
            }
            let mut contains = false;
            for &j in &idx {
                if j == i0 || j == i1 || j == i2 {
                    continue;
                }
                if point_in_triangle_2d(points[j], a, b, c) {
                    contains = true;
                    break;
                }
            }
            if contains {
                continue;
            }
            tris.push([i0, i1, i2]);
            idx.remove(k);
            clipped = true;
            break;
        }
        guard += 1;
        if !clipped || guard > n * n + 10 {
            // Fallback: fan triangulation.
            break;
        }
    }
    if idx.len() == 3 {
        tris.push([idx[0], idx[1], idx[2]]);
    } else if idx.len() > 3 {
        for k in 1..idx.len() - 1 {
            tris.push([idx[0], idx[k], idx[k + 1]]);
        }
    }
    tris
}

fn extrude_polygon_shape_tagged(
    pts: &[(f64, f64)],
    height: f64,
    tags: Option<&[Option<Analytic>]>,
) -> Shape {
    if pts.len() < 3 {
        return Shape::empty();
    }
    let h = height;
    let mut polys: Vec<Polygon> = Vec::new();
    let tris = ear_clip(pts);
    for [a, b, c] in tris {
        let pa = pts[a];
        let pb = pts[b];
        let pc = pts[c];
        polys.push(poly(&[
            V3::new(pa.0, pa.1, h),
            V3::new(pb.0, pb.1, h),
            V3::new(pc.0, pc.1, h),
        ]));
        polys.push(poly(&[
            V3::new(pc.0, pc.1, 0.0),
            V3::new(pb.0, pb.1, 0.0),
            V3::new(pa.0, pa.1, 0.0),
        ]));
    }
    let n = pts.len();
    for i in 0..n {
        let j = (i + 1) % n;
        let (x0, y0) = pts[i];
        let (x1, y1) = pts[j];
        let mut side = poly(&[
            V3::new(x0, y0, 0.0),
            V3::new(x1, y1, 0.0),
            V3::new(x1, y1, h),
            V3::new(x0, y0, h),
        ]);
        if let Some(tag) = tags.and_then(|t| t.get(i)).and_then(|t| t.clone()) {
            side.analytic = Some(tag);
        }
        polys.push(side);
    }
    Shape::new(polys)
}

pub fn extrude_polygon_shape(points_xy: &[(f64, f64)], height: f64) -> Shape {
    let pts = clean_polygon_2d(points_xy);
    extrude_polygon_shape_tagged(&pts, height, None)
}

pub fn extrude_xz_shape(points_xz: &[(f64, f64)], width: f64) -> Shape {
    let pts = clean_polygon_2d(points_xz);
    if pts.len() < 3 {
        return Shape::empty();
    }
    let y0 = -width / 2.0;
    let y1 = width / 2.0;
    let mut polys: Vec<Polygon> = Vec::new();
    let tris = ear_clip(&pts);
    for [a, b, c] in tris {
        let pa = pts[a];
        let pb = pts[b];
        let pc = pts[c];
        // y = y0: CCW in (x,z) gives normal -y (outward).
        polys.push(poly(&[
            V3::new(pa.0, y0, pa.1),
            V3::new(pb.0, y0, pb.1),
            V3::new(pc.0, y0, pc.1),
        ]));
        // y = y1: reversed gives normal +y (outward).
        polys.push(poly(&[
            V3::new(pc.0, y1, pc.1),
            V3::new(pb.0, y1, pb.1),
            V3::new(pa.0, y1, pa.1),
        ]));
    }
    let n = pts.len();
    for i in 0..n {
        let j = (i + 1) % n;
        let (x0, z0) = pts[i];
        let (x1, z1) = pts[j];
        polys.push(poly(&[
            V3::new(x0, y0, z0),
            V3::new(x0, y1, z0),
            V3::new(x1, y1, z1),
            V3::new(x1, y0, z1),
        ]));
    }
    Shape::new(polys)
}

pub fn rounded_rect_points(w: f64, d: f64, r: f64) -> Vec<(f64, f64)> {
    let max_r = (w.min(d) / 2.0 - 1e-6).max(0.0);
    let r = r.max(0.0).min(max_r);
    if r < 1e-6 {
        return vec![
            (w / 2.0, -d / 2.0),
            (w / 2.0, d / 2.0),
            (-w / 2.0, d / 2.0),
            (-w / 2.0, -d / 2.0),
        ];
    }
    let corners = [
        (w / 2.0 - r, -d / 2.0 + r, -90.0_f64),
        (w / 2.0 - r, d / 2.0 - r, 0.0_f64),
        (-w / 2.0 + r, d / 2.0 - r, 90.0_f64),
        (-w / 2.0 + r, -d / 2.0 + r, 180.0_f64),
    ];
    let steps = 6usize;
    let mut pts = Vec::with_capacity(4 * (steps + 1));
    for (cx, cy, start) in corners {
        for k in 0..=steps {
            let ang = (start + 90.0 * k as f64 / steps as f64).to_radians();
            pts.push((cx + r * ang.cos(), cy + r * ang.sin()));
        }
    }
    pts
}

pub fn rounded_rect_extrude_shape(w: f64, d: f64, r: f64, h: f64) -> Shape {
    let pts = rounded_rect_points(w, d, r);
    let max_r = (w.min(d) / 2.0 - 1e-6).max(0.0);
    let r_eff = r.max(0.0).min(max_r);
    let mut cleaned = clean_polygon_2d(&pts);
    if r_eff < 1e-6 || cleaned.len() != pts.len() {
        return extrude_polygon_shape_tagged(&cleaned, h, None);
    }
    // clean_polygon_2d reverses clockwise input; rounded_rect_points is already CCW.
    if signed_area_2d(&pts) < 0.0 {
        cleaned.reverse();
    }
    let corners = [
        (w / 2.0 - r_eff, -d / 2.0 + r_eff),
        (w / 2.0 - r_eff, d / 2.0 - r_eff),
        (-w / 2.0 + r_eff, d / 2.0 - r_eff),
        (-w / 2.0 + r_eff, -d / 2.0 + r_eff),
    ];
    let steps = 6usize;
    let mut tags: Vec<Option<Analytic>> = Vec::with_capacity(pts.len());
    for (cx, cy) in corners {
        for k in 0..=steps {
            if k < steps {
                tags.push(Some(Analytic::Cylinder {
                    origin: V3::new(cx, cy, 0.0),
                    axis: V3::new(0.0, 0.0, 1.0),
                    radius: r_eff,
                }));
            } else {
                tags.push(None);
            }
        }
    }
    if signed_area_2d(&pts) < 0.0 {
        tags.reverse();
    }
    extrude_polygon_shape_tagged(&cleaned, h, Some(&tags))
}

/// Standard metric clearance-hole diameters (ISO 273 medium series).
pub fn screw_clearance_diameter(nominal: f64) -> f64 {
    const TABLE: &[(f64, f64)] = &[
        (2.0, 2.4),
        (2.5, 2.9),
        (3.0, 3.4),
        (3.5, 3.9),
        (4.0, 4.5),
        (5.0, 5.5),
        (6.0, 6.6),
        (8.0, 9.0),
    ];
    for (m, d) in TABLE {
        if (nominal - m).abs() < 0.01 {
            return *d;
        }
    }
    nominal * 1.08 + 0.2
}

/// Hollow cylindrical screw boss, base at z = 0 and top at z = height.
pub fn screw_boss_shape(outer_d: f64, bore_d: f64, height: f64) -> Shape {
    let zc = height / 2.0;
    let outer = cylinder_segments((outer_d / 2.0).max(1e-3), height.max(1e-3), 48)
        .translate(V3::new(0.0, 0.0, zc));
    let bore = cylinder_segments((bore_d / 2.0).max(1e-3), height.max(1e-3) + 2.0, 48)
        .translate(V3::new(0.0, 0.0, zc));
    outer.subtract(&bore)
}

/// Cantilever snap hook extruded across width. Base strip spans z = 0..thickness;
/// the catch tooth points down (-z) near x = length.
pub fn snap_hook_shape(length: f64, width: f64, thickness: f64, tooth_height: f64) -> Shape {
    let l = length.max(1e-3);
    let t = thickness.max(1e-3);
    let tl = t.min(l / 2.0);
    let pts = if tooth_height <= 1e-6 {
        vec![(0.0, 0.0), (l, 0.0), (l, t), (0.0, t)]
    } else {
        vec![
            (0.0, 0.0),
            (l - tl, 0.0),
            (l - tl, -tooth_height),
            (l, -tooth_height),
            (l, t),
            (0.0, t),
        ]
    };
    extrude_xz_shape(&pts, width.max(1e-3))
}

// --------------------------------------------------------------------------- STL

pub fn write_stl(path: &std::path::Path, mesh: &Mesh) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut buf: Vec<u8> = Vec::with_capacity(84 + 50 * mesh.faces.len());
    let mut header = [0u8; 80];
    let tag = b"claude3d binary STL";
    header[..tag.len()].copy_from_slice(tag);
    buf.extend_from_slice(&header);
    buf.extend_from_slice(&(mesh.faces.len() as u32).to_le_bytes());
    for f in &mesh.faces {
        let a = mesh.verts[f[0]];
        let b = mesh.verts[f[1]];
        let c = mesh.verts[f[2]];
        let n = (b - a).cross(c - a).unit();
        let mut vals = [
            n.x as f32, n.y as f32, n.z as f32, a.x as f32, a.y as f32, a.z as f32,
            b.x as f32, b.y as f32, b.z as f32, c.x as f32, c.y as f32, c.z as f32,
        ];
        for v in &mut vals {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        buf.extend_from_slice(&0u16.to_le_bytes());
    }
    let mut file = std::fs::File::create(path)?;
    file.write_all(&buf)?;
    Ok(())
}

pub fn read_stl(path: &std::path::Path) -> Result<Mesh, String> {
    let data = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if data.len() >= 84 {
        let count = u32::from_le_bytes([data[80], data[81], data[82], data[83]]) as usize;
        if data.len() == 84 + 50 * count && count > 0 && count < 50_000_000 {
            let mut tris: Vec<[V3; 3]> = Vec::with_capacity(count);
            let mut off = 84usize;
            let f = |o: usize| -> f64 {
                f32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]) as f64
            };
            for _ in 0..count {
                let base = off + 12;
                let a = V3::new(f(base), f(base + 4), f(base + 8));
                let b = V3::new(f(base + 12), f(base + 16), f(base + 20));
                let c = V3::new(f(base + 24), f(base + 28), f(base + 32));
                tris.push([a, b, c]);
                off += 50;
            }
            return Ok(Mesh::from_triangles(&tris));
        }
    }
    let text = String::from_utf8_lossy(&data);
    let mut vals: Vec<f64> = Vec::new();
    let mut tris: Vec<[V3; 3]> = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        if parts.next() == Some("vertex") {
            let nums: Vec<f64> = parts.filter_map(|p| p.parse::<f64>().ok()).collect();
            if nums.len() >= 3 {
                vals.push(nums[0]);
                vals.push(nums[1]);
                vals.push(nums[2]);
                if vals.len() == 9 {
                    tris.push([
                        V3::new(vals[0], vals[1], vals[2]),
                        V3::new(vals[3], vals[4], vals[5]),
                        V3::new(vals[6], vals[7], vals[8]),
                    ]);
                    vals.clear();
                }
            }
        }
    }
    if tris.is_empty() {
        return Err(format!("no triangles found in {}", path.display()));
    }
    Ok(Mesh::from_triangles(&tris))
}

// --------------------------------------------------------------------------- random / sampling

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(if seed == 0 { 0x9E3779B97F4A7C15 } else { seed })
    }
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }
    pub fn f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / ((1u64 << 53) as f64)
    }
}

impl Mesh {
    pub fn sample_surface(&self, count: usize, seed: u64) -> Vec<V3> {
        if self.faces.is_empty() || count == 0 {
            return Vec::new();
        }
        let mut cum: Vec<f64> = Vec::with_capacity(self.faces.len());
        let mut total = 0.0;
        for f in &self.faces {
            total += triangle_area(self.verts[f[0]], self.verts[f[1]], self.verts[f[2]]);
            cum.push(total);
        }
        let mut rng = Rng::new(seed);
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let r = rng.f64() * total;
            let idx = cum.partition_point(|&c| c < r).min(self.faces.len() - 1);
            let f = self.faces[idx];
            let a = self.verts[f[0]];
            let b = self.verts[f[1]];
            let c = self.verts[f[2]];
            let mut u = rng.f64();
            let mut v = rng.f64();
            if u + v > 1.0 {
                u = 1.0 - u;
                v = 1.0 - v;
            }
            out.push(a + (b - a) * u + (c - a) * v);
        }
        out
    }

    pub fn contains_point(&self, p: V3) -> bool {
        let dir = V3::new(1.0, 0.3713906763541037, 0.23149628948446505).unit();
        let mut hits = 0usize;
        for f in &self.faces {
            let a = self.verts[f[0]];
            let b = self.verts[f[1]];
            let c = self.verts[f[2]];
            let e1 = b - a;
            let e2 = c - a;
            let h = dir.cross(e2);
            let det = e1.dot(h);
            if det.abs() < 1e-12 {
                continue;
            }
            let inv = 1.0 / det;
            let s = p - a;
            let u = s.dot(h) * inv;
            if u < 0.0 || u > 1.0 {
                continue;
            }
            let q = s.cross(e1);
            let v = dir.dot(q) * inv;
            if v < 0.0 || u + v > 1.0 {
                continue;
            }
            let t = e2.dot(q) * inv;
            if t > 1e-9 {
                hits += 1;
            }
        }
        hits % 2 == 1
    }

    pub fn closest_point(&self, p: V3) -> (f64, V3) {
        let mut best = f64::INFINITY;
        let mut bp = p;
        for f in &self.faces {
            let q = closest_point_on_triangle(
                p,
                self.verts[f[0]],
                self.verts[f[1]],
                self.verts[f[2]],
            );
            let d = (p - q).length();
            if d < best {
                best = d;
                bp = q;
            }
        }
        (best, bp)
    }
}

pub fn closest_point_on_triangle(p: V3, a: V3, b: V3, c: V3) -> V3 {
    let ab = b - a;
    let ac = c - a;
    let ap = p - a;
    let d1 = ab.dot(ap);
    let d2 = ac.dot(ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let d3 = ab.dot(bp);
    let d4 = ac.dot(bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return a + ab * v;
    }
    let cp = p - c;
    let d5 = ab.dot(cp);
    let d6 = ac.dot(cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return a + ac * w;
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return b + (c - b) * w;
    }
    let denom = 1.0 / (va + vb + vc);
    let v = vb * denom;
    let w = vc * denom;
    a + ab * v + ac * w
}

// --------------------------------------------------------------------------- slicing

fn axis_uv(axis: usize) -> (usize, usize) {
    match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    }
}

impl Mesh {
    pub fn slice_segments(&self, axis: usize, offset: f64) -> Vec<[(f64, f64); 2]> {
        let (u, v) = axis_uv(axis);
        let mut segs = Vec::new();
        for f in &self.faces {
            let p = [self.verts[f[0]], self.verts[f[1]], self.verts[f[2]]];
            let d = [
                p[0].comp(axis) - offset,
                p[1].comp(axis) - offset,
                p[2].comp(axis) - offset,
            ];
            if d.iter().all(|&x| x.abs() < 1e-12) {
                continue;
            }
            let mut pts: Vec<(f64, f64)> = Vec::new();
            let mut push = |q: (f64, f64)| {
                for e in &pts {
                    if (e.0 - q.0).hypot(e.1 - q.1) < 1e-9 {
                        return;
                    }
                }
                pts.push(q);
            };
            for i in 0..3 {
                let j = (i + 1) % 3;
                let (di, dj) = (d[i], d[j]);
                if di == 0.0 {
                    if dj != 0.0 || i == 0 {
                        push((p[i].comp(u), p[i].comp(v)));
                    }
                } else if (di < 0.0 && dj > 0.0) || (di > 0.0 && dj < 0.0) {
                    let t = di / (di - dj);
                    let q = p[i].lerp(p[j], t);
                    push((q.comp(u), q.comp(v)));
                }
            }
            if pts.len() >= 2 {
                // Farthest pair (normally exactly two points).
                let mut best = (0usize, 1usize, -1.0);
                for a in 0..pts.len() {
                    for b in a + 1..pts.len() {
                        let dist = (pts[a].0 - pts[b].0).hypot(pts[a].1 - pts[b].1);
                        if dist > best.2 {
                            best = (a, b, dist);
                        }
                    }
                }
                if best.2 > 1e-9 {
                    segs.push([pts[best.0], pts[best.1]]);
                }
            }
        }
        segs
    }

    pub fn slice_loops(&self, axis: usize, offset: f64, tol: f64) -> Vec<Vec<(f64, f64)>> {
        let tol = if tol > 1e-9 { tol } else { 1e-4 };
        let segs = self.slice_segments(axis, offset);
        if segs.is_empty() {
            return Vec::new();
        }
        let key = |p: (f64, f64)| -> (i64, i64) {
            ((p.0 / tol).round() as i64, (p.1 / tol).round() as i64)
        };
        let mut adj: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        for (i, s) in segs.iter().enumerate() {
            adj.entry(key(s[0])).or_default().push(i);
            adj.entry(key(s[1])).or_default().push(i);
        }
        let mut used = vec![false; segs.len()];
        let mut loops: Vec<Vec<(f64, f64)>> = Vec::new();
        for start in 0..segs.len() {
            if used[start] {
                continue;
            }
            used[start] = true;
            let first = segs[start][0];
            let mut cur = segs[start][1];
            let start_key = key(first);
            let mut pts: Vec<(f64, f64)> = vec![first, cur];
            loop {
                if key(cur) == start_key {
                    break;
                }
                let Some(cands) = adj.get(&key(cur)) else {
                    break;
                };
                let mut next: Option<(usize, (f64, f64))> = None;
                for &si in cands {
                    if used[si] {
                        continue;
                    }
                    let s = &segs[si];
                    if key(s[0]) == key(cur) {
                        next = Some((si, s[1]));
                        break;
                    }
                    if key(s[1]) == key(cur) {
                        next = Some((si, s[0]));
                        break;
                    }
                }
                let Some((si, np)) = next else {
                    break;
                };
                used[si] = true;
                pts.push(np);
                cur = np;
            }
            if pts.len() < 3 {
                continue;
            }
            let last = *pts.last().unwrap();
            if (last.0 - pts[0].0).hypot(last.1 - pts[0].1) < tol * 2.0 {
                pts.pop();
            }
            let mut clean: Vec<(f64, f64)> = Vec::new();
            for p in pts {
                if let Some(q) = clean.last() {
                    if (p.0 - q.0).hypot(p.1 - q.1) < tol {
                        continue;
                    }
                }
                clean.push(p);
            }
            if clean.len() >= 3 {
                loops.push(clean);
            }
        }
        loops
    }
}

pub fn polygon_area_centroid(pts: &[(f64, f64)]) -> (f64, f64, f64) {
    let n = pts.len();
    if n < 3 {
        return (0.0, 0.0, 0.0);
    }
    let mut a2 = 0.0;
    let mut cx = 0.0;
    let mut cy = 0.0;
    for i in 0..n {
        let j = (i + 1) % n;
        let cross = pts[i].0 * pts[j].1 - pts[j].0 * pts[i].1;
        a2 += cross;
        cx += (pts[i].0 + pts[j].0) * cross;
        cy += (pts[i].1 + pts[j].1) * cross;
    }
    let area = 0.5 * a2;
    if a2.abs() < 1e-15 {
        return (area, 0.0, 0.0);
    }
    (area, cx / (3.0 * a2), cy / (3.0 * a2))
}

pub fn point_in_poly_2d(p: (f64, f64), poly: &[(f64, f64)]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        let cond = (yi > p.1) != (yj > p.1);
        if cond && p.0 < (xj - xi) * (p.1 - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}
