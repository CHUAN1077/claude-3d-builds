//! Pure-software 3D renderer. No GPU or display is needed.

use crate::mesh::{Mesh, V3};
use crate::project::LoadedPart;
use crate::util::{clamp, err, hex_to_rgb_str, unit, Result};
use std::io::BufWriter;
use std::path::Path;

pub const BACKGROUND: [u8; 3] = [246, 247, 249];
pub const INK: [u8; 3] = [28, 33, 43];
pub const MUTED: [u8; 3] = [100, 110, 128];
const CUT_LINE: [u8; 3] = [226, 114, 42];
const HEADER_H: usize = 62;
const FOOTER_H: usize = 30;
const LABEL_H: usize = 26;

pub fn view_names() -> Vec<&'static str> {
    vec![
        "iso", "iso-back", "iso-left", "front", "back", "right", "left", "top", "bottom",
    ]
}

pub fn view_dir(name: &str) -> Option<[f64; 3]> {
    Some(match name {
        "iso" => [1.0, -1.0, 0.8],
        "iso-back" => [-1.0, 1.0, 0.8],
        "iso-left" => [-1.0, -1.0, 0.8],
        "front" => [0.0, -1.0, 0.0],
        "back" => [0.0, 1.0, 0.0],
        "right" => [1.0, 0.0, 0.0],
        "left" => [-1.0, 0.0, 0.0],
        "top" => [0.0, 0.0, 1.0],
        "bottom" => [0.0, 0.0, -1.0],
        _ => return None,
    })
}

pub fn view_label(name: &str) -> String {
    match name {
        "iso" => "Isometric",
        "iso-back" => "Isometric (back)",
        "iso-left" => "Isometric (left)",
        "front" => "Front",
        "back" => "Back",
        "right" => "Right",
        "left" => "Left",
        "top" => "Top",
        "bottom" => "Bottom",
        _ => name,
    }
    .to_string()
}

pub fn default_views() -> Vec<String> {
    vec!["iso".into(), "front".into(), "right".into(), "top".into()]
}

pub fn parse_views(text: Option<&str>) -> Result<Vec<String>> {
    let Some(t) = text else {
        return Ok(default_views());
    };
    if t.trim().is_empty() {
        return Ok(default_views());
    }
    let mut views = Vec::new();
    for v in t.split(',') {
        let v = v.trim();
        if v.is_empty() {
            continue;
        }
        if view_dir(v).is_none() {
            return err(format!(
                "Unknown view {v:?}. Choose from: {}.",
                view_names().join(", ")
            ));
        }
        views.push(v.to_string());
    }
    Ok(views)
}

#[derive(Clone, Debug)]
pub struct Section {
    pub axis: usize,
    pub offset: f64,
    pub keep: String,
}

pub fn parse_section(text: Option<&str>) -> Result<Option<Section>> {
    let Some(t) = text else { return Ok(None) };
    if t.trim().is_empty() {
        return Ok(None);
    }
    let mut s = t.trim().to_lowercase();
    let mut keep = "min".to_string();
    if let Some((left, right)) = s.clone().split_once(',') {
        let k = right.trim().to_string();
        s = left.trim().to_string();
        if k == "min" || k == "max" {
            keep = k;
        }
    }
    let Some((ax, val)) = s.split_once('=') else {
        return err("Section must look like axis=value, e.g. z=12 or x=5,max.");
    };
    let axis = match ax.trim() {
        "x" => 0,
        "y" => 1,
        "z" => 2,
        _ => return err("Section axis must be x, y or z."),
    };
    let Ok(offset) = val.trim().parse::<f64>() else {
        return err("Section value must be a number in mm.");
    };
    Ok(Some(Section { axis, offset, keep }))
}

// --------------------------------------------------------------------------- image

#[derive(Clone)]
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub data: Vec<[u8; 3]>,
}

impl Image {
    pub fn new(w: usize, h: usize, bg: [u8; 3]) -> Image {
        Image {
            w,
            h,
            data: vec![bg; w * h],
        }
    }

    pub fn set(&mut self, x: i32, y: i32, c: [u8; 3]) {
        if x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h {
            self.data[y as usize * self.w + x as usize] = c;
        }
    }

    pub fn blend(&mut self, x: i32, y: i32, c: [u8; 3], alpha: u8) {
        if x < 0 || y < 0 || x as usize >= self.w || y as usize >= self.h {
            return;
        }
        let i = y as usize * self.w + x as usize;
        let a = alpha as f64 / 255.0;
        let p = &mut self.data[i];
        for k in 0..3 {
            p[k] = (p[k] as f64 * (1.0 - a) + c[k] as f64 * a).round() as u8;
        }
    }

    pub fn fill_rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: [u8; 3]) {
        let xa = x0.max(0) as usize;
        let ya = y0.max(0) as usize;
        let xb = (x1.min(self.w as i32 - 1)).max(-1);
        let yb = (y1.min(self.h as i32 - 1)).max(-1);
        if xb < 0 || yb < 0 {
            return;
        }
        for y in ya..=yb as usize {
            for x in xa..=xb as usize {
                self.data[y * self.w + x] = c;
            }
        }
    }

    pub fn fill_rect_alpha(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: [u8; 3], alpha: u8) {
        let xa = x0.max(0);
        let ya = y0.max(0);
        let xb = x1.min(self.w as i32 - 1);
        let yb = y1.min(self.h as i32 - 1);
        for y in ya..=yb {
            for x in xa..=xb {
                self.blend(x, y, c, alpha);
            }
        }
    }

    pub fn outline_rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: [u8; 3]) {
        self.line(x0 as f64, y0 as f64, x1 as f64, y0 as f64, c, 1, 255);
        self.line(x1 as f64, y0 as f64, x1 as f64, y1 as f64, c, 1, 255);
        self.line(x1 as f64, y1 as f64, x0 as f64, y1 as f64, c, 1, 255);
        self.line(x0 as f64, y1 as f64, x0 as f64, y0 as f64, c, 1, 255);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn line(&mut self, x0: f64, y0: f64, x1: f64, y1: f64, c: [u8; 3], width: usize, alpha: u8) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        let steps = dx.abs().max(dy.abs()).ceil().max(1.0) as i32;
        let w = width.max(1) as i32;
        let half = (w - 1) / 2;
        for i in 0..=steps {
            let t = i as f64 / steps as f64;
            let x = (x0 + dx * t).round() as i32;
            let y = (y0 + dy * t).round() as i32;
            if w <= 1 {
                if alpha >= 255 {
                    self.set(x, y, c);
                } else {
                    self.blend(x, y, c, alpha);
                }
            } else if alpha >= 255 {
                for oy in -half..=w - 1 - half {
                    for ox in -half..=w - 1 - half {
                        self.set(x + ox, y + oy, c);
                    }
                }
            } else {
                for oy in -half..=w - 1 - half {
                    for ox in -half..=w - 1 - half {
                        self.blend(x + ox, y + oy, c, alpha);
                    }
                }
            }
        }
    }

    pub fn filled_polygon(&mut self, pts: &[(f64, f64)], c: [u8; 3]) {
        if pts.len() < 3 {
            return;
        }
        let mut min_y = f64::INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for p in pts {
            min_y = min_y.min(p.1);
            max_y = max_y.max(p.1);
        }
        let y0 = (min_y.floor() as i32).max(0);
        let y1 = (max_y.ceil() as i32).min(self.h as i32 - 1);
        for y in y0..=y1 {
            let sy = y as f64 + 0.5;
            let mut xs: Vec<f64> = Vec::new();
            for i in 0..pts.len() {
                let a = pts[i];
                let b = pts[(i + 1) % pts.len()];
                if (a.1 <= sy && b.1 > sy) || (b.1 <= sy && a.1 > sy) {
                    let t = (sy - a.1) / (b.1 - a.1);
                    xs.push(a.0 + (b.0 - a.0) * t);
                }
            }
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let mut k = 0;
            while k + 1 < xs.len() {
                let xa = xs[k].ceil() as i32;
                let xb = xs[k + 1].floor() as i32;
                for x in xa.max(0)..=xb.min(self.w as i32 - 1) {
                    self.set(x, y, c);
                }
                k += 2;
            }
        }
    }

    pub fn filled_circle(&mut self, cx: f64, cy: f64, r: f64, c: [u8; 3], outline_only: bool, width: i32) {
        let r = r.max(0.5);
        let x0 = (cx - r).floor() as i32;
        let x1 = (cx + r).ceil() as i32;
        let y0 = (cy - r).floor() as i32;
        let y1 = (cy + r).ceil() as i32;
        for y in y0..=y1 {
            for x in x0..=x1 {
                let d = ((x as f64 + 0.5 - cx).powi(2) + (y as f64 + 0.5 - cy).powi(2)).sqrt();
                if outline_only {
                    if (d - r).abs() <= width as f64 * 0.5 + 0.3 {
                        self.set(x, y, c);
                    }
                } else if d <= r {
                    self.set(x, y, c);
                }
            }
        }
    }

    pub fn text(&mut self, x: i32, y: i32, text: &str, size: u32, c: [u8; 3]) {
        let scale = text_scale(size);
        let mut cx = x;
        for ch in text.chars() {
            let g = glyph(ch);
            for (row, bits) in g.iter().enumerate() {
                for col in 0..5 {
                    if bits & (1 << (4 - col)) != 0 {
                        for sy in 0..scale {
                            for sx in 0..scale {
                                self.set(
                                    cx + col as i32 * scale + sx,
                                    y + row as i32 * scale + sy,
                                    c,
                                );
                            }
                        }
                    }
                }
            }
            cx += 6 * scale;
        }
    }

    pub fn text_alpha(&mut self, x: i32, y: i32, text: &str, size: u32, c: [u8; 3], alpha: u8) {
        if alpha >= 255 {
            self.text(x, y, text, size, c);
            return;
        }
        let scale = text_scale(size);
        let mut cx = x;
        for ch in text.chars() {
            let g = glyph(ch);
            for (row, bits) in g.iter().enumerate() {
                for col in 0..5 {
                    if bits & (1 << (4 - col)) != 0 {
                        for sy in 0..scale {
                            for sx in 0..scale {
                                self.blend(
                                    cx + col as i32 * scale + sx,
                                    y + row as i32 * scale + sy,
                                    c,
                                    alpha,
                                );
                            }
                        }
                    }
                }
            }
            cx += 6 * scale;
        }
    }

    pub fn save_png(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let file = std::fs::File::create(path)
            .map_err(|e| crate::util::ProjectError(format!("Cannot write {}: {e}", path.display())))?;
        let w = BufWriter::new(file);
        let mut enc = png::Encoder::new(w, self.w as u32, self.h as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc
            .write_header()
            .map_err(|e| crate::util::ProjectError(format!("PNG header failed: {e}")))?;
        let mut bytes = Vec::with_capacity(self.w * self.h * 3);
        for p in &self.data {
            bytes.extend_from_slice(p);
        }
        writer
            .write_image_data(&bytes)
            .map_err(|e| crate::util::ProjectError(format!("PNG write failed: {e}")))?;
        Ok(())
    }

    pub fn resize_nearest(&self, w: usize, h: usize) -> Image {
        let mut out = Image::new(w, h, BACKGROUND);
        for y in 0..h {
            for x in 0..w {
                let sx = x * self.w / w.max(1);
                let sy = y * self.h / h.max(1);
                out.data[y * w + x] = self.data[sy.min(self.h - 1) * self.w + sx.min(self.w - 1)];
            }
        }
        out
    }
}

pub fn text_width(text: &str, size: u32) -> i32 {
    let scale = text_scale(size);
    let n = text.chars().count() as i32;
    if n == 0 {
        0
    } else {
        n * 6 * scale - scale
    }
}

fn text_scale(size: u32) -> i32 {
    if size >= 18 {
        3
    } else if size >= 10 {
        2
    } else {
        1
    }
}

// --------------------------------------------------------------------------- camera

#[derive(Clone, Debug)]
pub struct Camera {
    pub view: String,
    pub view_dir: V3,
    pub forward: V3,
    pub right: V3,
    pub up: V3,
    pub width: usize,
    pub height: usize,
    pub center: V3,
    pub scale: f64,
    pub mid_x: f64,
    pub mid_y: f64,
}

impl Camera {
    pub fn new(
        mn: V3,
        mx: V3,
        view: &str,
        dir: V3,
        width: usize,
        height: usize,
        margin: f64,
    ) -> Result<Camera> {
        let view_dir = unit([dir.x, dir.y, dir.z], "view direction")?;
        let view_dir = V3::new(view_dir[0], view_dir[1], view_dir[2]);
        let forward = -view_dir;
        let mut world_up = V3::new(0.0, 0.0, 1.0);
        if forward.dot(world_up).abs() > 0.985 {
            world_up = V3::new(0.0, 1.0, 0.0);
        }
        let cross_r = forward.cross(world_up);
        let rv = unit([cross_r.x, cross_r.y, cross_r.z], "right vector")?;
        let right = V3::new(rv[0], rv[1], rv[2]);
        let up = right.cross(forward);
        let center = V3::new(
            (mn.x + mx.x) / 2.0,
            (mn.y + mx.y) / 2.0,
            (mn.z + mx.z) / 2.0,
        );
        let mut span_x = 1e-6_f64;
        let mut span_y = 1e-6_f64;
        let mut min_px = f64::INFINITY;
        let mut max_px = f64::NEG_INFINITY;
        let mut min_py = f64::INFINITY;
        let mut max_py = f64::NEG_INFINITY;
        for x in [mn.x, mx.x] {
            for y in [mn.y, mx.y] {
                for z in [mn.z, mx.z] {
                    let rel = V3::new(x, y, z) - center;
                    let px = rel.dot(right);
                    let py = rel.dot(up);
                    min_px = min_px.min(px);
                    max_px = max_px.max(px);
                    min_py = min_py.min(py);
                    max_py = max_py.max(py);
                }
            }
        }
        span_x = span_x.max(max_px - min_px);
        span_y = span_y.max(max_py - min_py);
        let usable_w = width as f64 * (1.0 - 2.0 * margin);
        let usable_h = height as f64 * (1.0 - 2.0 * margin);
        let scale = (usable_w / span_x).min(usable_h / span_y);
        Ok(Camera {
            view: view.to_string(),
            view_dir,
            forward,
            right,
            up,
            width,
            height,
            center,
            scale,
            mid_x: (max_px + min_px) / 2.0,
            mid_y: (max_py + min_py) / 2.0,
        })
    }

    pub fn from_named(
        mn: V3,
        mx: V3,
        view: &str,
        width: usize,
        height: usize,
        margin: f64,
    ) -> Result<Camera> {
        let Some(raw) = view_dir(view) else {
            return err(format!(
                "Unknown view {view:?}. Choose one of: {}.",
                view_names().join(", ")
            ));
        };
        Camera::new(
            mn,
            mx,
            view,
            V3::new(raw[0], raw[1], raw[2]),
            width,
            height,
            margin,
        )
    }

    pub fn project(&self, p: V3) -> (f64, f64, f64) {
        let rel = p - self.center;
        let px = rel.dot(self.right);
        let py = rel.dot(self.up);
        let depth = rel.dot(self.view_dir);
        (
            self.width as f64 / 2.0 + (px - self.mid_x) * self.scale,
            self.height as f64 / 2.0 - (py - self.mid_y) * self.scale,
            depth,
        )
    }
}

// --------------------------------------------------------------------------- parts

#[derive(Clone)]
pub struct RenderPart {
    pub name: String,
    pub color: String,
    pub mesh: Mesh,
    pub face_colors: Option<Vec<[f64; 3]>>,
    pub explode_dir: [f64; 3],
}

impl RenderPart {
    pub fn new(name: &str, color: &str, mesh: Mesh) -> RenderPart {
        RenderPart {
            name: name.to_string(),
            color: color.to_string(),
            mesh,
            face_colors: None,
            explode_dir: [1.0, 0.0, 0.0],
        }
    }

    pub fn from_loaded(p: &LoadedPart) -> RenderPart {
        let name = p
            .info
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("part");
        let color = p
            .info
            .get("color")
            .and_then(|v| v.as_str())
            .unwrap_or("#8a94a6");
        RenderPart::new(name, color, p.mesh.clone())
    }
}

fn part_shift(parts: &[RenderPart], idx: usize, explode: f64, span: f64) -> V3 {
    if explode != 0.0 && parts.len() > 1 {
        let n = parts.len() as f64;
        let shift = (idx as f64 - (n - 1.0) / 2.0) * explode * 0.35 * span;
        let d = unit(parts[idx].explode_dir, "explode direction").unwrap_or([1.0, 0.0, 0.0]);
        V3::new(d[0], d[1], d[2]) * shift
    } else {
        V3::new(0.0, 0.0, 0.0)
    }
}

fn bounds_of(parts: &[RenderPart], explode: f64) -> (V3, V3) {
    let mut mn = V3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
    let mut mx = V3::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for p in parts {
        let (a, b) = p.mesh.bounds();
        mn = V3::new(mn.x.min(a.x), mn.y.min(a.y), mn.z.min(a.z));
        mx = V3::new(mx.x.max(b.x), mx.y.max(b.y), mx.z.max(b.z));
    }
    let span = (mx - mn).length().max(1.0);
    for (idx, p) in parts.iter().enumerate() {
        let (a, b) = p.mesh.bounds();
        let s = part_shift(parts, idx, explode, span);
        mn = V3::new(mn.x.min(a.x + s.x), mn.y.min(a.y + s.y), mn.z.min(a.z + s.z));
        mx = V3::new(mx.x.max(b.x + s.x), mx.y.max(b.y + s.y), mx.z.max(b.z + s.z));
    }
    (mn, mx)
}

// --------------------------------------------------------------------------- shading / raster

fn shade(base: [f64; 3], normal: V3, double_sided: bool) -> [f64; 3] {
    let len = normal.length();
    let n = if len > 1e-12 {
        V3::new(normal.x / len, normal.y / len, normal.z / len)
    } else {
        V3::new(0.0, 0.0, 1.0)
    };
    let l1 = unit([0.38, -0.55, 0.74], "light").unwrap_or([0.0, 0.0, 1.0]);
    let l2 = unit([-0.55, 0.35, 0.35], "light").unwrap_or([0.0, 0.0, 1.0]);
    let l1v = V3::new(l1[0], l1[1], l1[2]);
    let l2v = V3::new(l2[0], l2[1], l2[2]);
    let (mut d1, mut d2) = (n.dot(l1v), n.dot(l2v));
    if double_sided {
        d1 = d1.abs();
        d2 = d2.abs();
    } else {
        d1 = d1.max(0.0);
        d2 = d2.max(0.0);
    }
    let intensity = (0.46 + 0.46 * d1 + 0.20 * d2).clamp(0.25, 1.08);
    [
        (base[0] * intensity).clamp(0.0, 1.0),
        (base[1] * intensity).clamp(0.0, 1.0),
        (base[2] * intensity).clamp(0.0, 1.0),
    ]
}

fn clip_triangles(
    verts: &[V3],
    faces: &[[usize; 3]],
    axis: usize,
    offset: f64,
    keep_max: bool,
) -> (Vec<V3>, Vec<[usize; 3]>, Vec<usize>) {
    let signed = |v: V3| -> f64 {
        let s = v.comp(axis) - offset;
        if keep_max {
            -s
        } else {
            s
        }
    };
    let mut out_verts = verts.to_vec();
    let mut out_faces: Vec<[usize; 3]> = Vec::new();
    let mut out_src: Vec<usize> = Vec::new();
    for (fi, f) in faces.iter().enumerate() {
        let d = [
            signed(verts[f[0]]),
            signed(verts[f[1]]),
            signed(verts[f[2]]),
        ];
        let inside = [d[0] <= 0.0, d[1] <= 0.0, d[2] <= 0.0];
        let count = inside.iter().filter(|x| **x).count();
        if count == 3 {
            out_faces.push(*f);
            out_src.push(fi);
        } else if count > 0 {
            let tri = [verts[f[0]], verts[f[1]], verts[f[2]]];
            let mut poly: Vec<V3> = Vec::new();
            for i in 0..3 {
                let j = (i + 1) % 3;
                let (a, b) = (tri[i], tri[j]);
                let (da, db) = (d[i], d[j]);
                if da <= 0.0 {
                    poly.push(a);
                }
                if (da < 0.0 && db > 0.0) || (db < 0.0 && da > 0.0) {
                    let t = da / (da - db);
                    poly.push(a + (b - a) * t);
                }
            }
            if poly.len() < 3 {
                continue;
            }
            let base = out_verts.len();
            for p in &poly {
                out_verts.push(*p);
            }
            for k in 1..poly.len() - 1 {
                out_faces.push([base, base + k, base + k + 1]);
                out_src.push(fi);
            }
        }
    }
    (out_verts, out_faces, out_src)
}

struct Frame {
    w: usize,
    h: usize,
    zbuf: Vec<f64>,
    rgb: Vec<[f64; 3]>,
}

impl Frame {
    fn new(w: usize, h: usize) -> Frame {
        Frame {
            w,
            h,
            zbuf: vec![f64::NEG_INFINITY; w * h],
            rgb: vec![[0.0; 3]; w * h],
        }
    }

    fn raster_triangle(&mut self, a: (f64, f64, f64), b: (f64, f64, f64), c: (f64, f64, f64), color: [f64; 3]) {
        let minx = a.0.min(b.0).min(c.0).floor() as i32;
        let maxx = a.0.max(b.0).max(c.0).ceil() as i32;
        let miny = a.1.min(b.1).min(c.1).floor() as i32;
        let maxy = a.1.max(b.1).max(c.1).ceil() as i32;
        let x0 = minx.max(0);
        let x1 = maxx.min(self.w as i32 - 1);
        let y0 = miny.max(0);
        let y1 = maxy.min(self.h as i32 - 1);
        if x0 > x1 || y0 > y1 {
            return;
        }
        let (ax, ay) = (a.0, a.1);
        let (bx, by) = (b.0, b.1);
        let (cx, cy) = (c.0, c.1);
        let denom = (by - cy) * (ax - cx) + (cx - bx) * (ay - cy);
        if denom.abs() < 1e-12 {
            return;
        }
        // Incremental barycentrics: compute once per row, step across x.
        let a1 = (by - cy) / denom;
        let b1 = (cx - bx) / denom;
        let a2 = (cy - ay) / denom;
        let b2 = (ax - cx) / denom;
        let dac = a.2 - c.2;
        let dbc = b.2 - c.2;
        for y in y0..=y1 {
            let py = y as f64 + 0.5 - cy;
            let px0 = x0 as f64 + 0.5 - cx;
            let mut w1 = a1 * px0 + b1 * py;
            let mut w2 = a2 * px0 + b2 * py;
            let mut depth = c.2 + w1 * dac + w2 * dbc;
            let ddepth = a1 * dac + a2 * dbc;
            let mut idx = y as usize * self.w + x0 as usize;
            for _x in x0..=x1 {
                let w3 = 1.0 - w1 - w2;
                if w1 >= -1e-7 && w2 >= -1e-7 && w3 >= -1e-7 && depth > self.zbuf[idx] {
                    self.zbuf[idx] = depth;
                    self.rgb[idx] = color;
                }
                w1 += a1;
                w2 += a2;
                depth += ddepth;
                idx += 1;
            }
        }
    }
}

fn render_frame(
    parts: &[RenderPart],
    camera: &Camera,
    section: Option<&Section>,
    explode: f64,
    double_sided: bool,
) -> Frame {
    let mut frame = Frame::new(camera.width, camera.height);
    let (mn, mx) = bounds_of(parts, explode);
    let span = (mx - mn).length().max(1.0);
    let section_mode = section.is_some() || double_sided;
    for (idx, part) in parts.iter().enumerate() {
        let shift = part_shift(parts, idx, explode, span);
        let base_color = hex_to_rgb_str(&part.color, "#8a94a6");
        let nf = part
            .face_colors
            .as_ref()
            .map(|fc| fc.len())
            .unwrap_or(0);
        if let Some(sec) = section {
            let shifted: Vec<V3> = part.mesh.verts.iter().map(|v| *v + shift).collect();
            let (verts, faces, src) = clip_triangles(
                &shifted,
                &part.mesh.faces,
                sec.axis,
                sec.offset,
                sec.keep == "max",
            );
            if faces.is_empty() {
                continue;
            }
            let proj: Vec<(f64, f64, f64)> = verts.iter().map(|v| camera.project(*v)).collect();
            for (fi, f) in faces.iter().enumerate() {
                let a = verts[f[0]];
                let b = verts[f[1]];
                let c = verts[f[2]];
                let normal = (b - a).cross(c - a);
                let base = if nf > 0 {
                    let fc = part.face_colors.as_ref().unwrap();
                    fc[src[fi].min(fc.len() - 1)]
                } else {
                    base_color
                };
                let color = shade(base, normal, section_mode);
                frame.raster_triangle(proj[f[0]], proj[f[1]], proj[f[2]], color);
            }
        } else {
            // Fast path: no clipping, no face or vertex vector copies.
            let verts = &part.mesh.verts;
            let proj: Vec<(f64, f64, f64)> = if shift.x == 0.0
                && shift.y == 0.0
                && shift.z == 0.0
            {
                verts.iter().map(|v| camera.project(*v)).collect()
            } else {
                verts.iter().map(|v| camera.project(*v + shift)).collect()
            };
            for (fi, f) in part.mesh.faces.iter().enumerate() {
                let a = verts[f[0]] + shift;
                let b = verts[f[1]] + shift;
                let c = verts[f[2]] + shift;
                let normal = (b - a).cross(c - a);
                if !section_mode && normal.dot(camera.view_dir) <= 0.0 {
                    continue;
                }
                let base = if nf > 0 {
                    let fc = part.face_colors.as_ref().unwrap();
                    fc[fi.min(fc.len() - 1)]
                } else {
                    base_color
                };
                let color = shade(base, normal, section_mode);
                frame.raster_triangle(proj[f[0]], proj[f[1]], proj[f[2]], color);
            }
        }
    }
    frame
}

/// Downsample the frame to W x H. Returns (rgb in 0..1, alpha coverage in 0..1).
fn downsample_frame(frame: &Frame, w: usize, h: usize) -> (Vec<[f64; 3]>, Vec<f64>) {
    let ss = (frame.w / w.max(1)).max(1);
    let mut rgb = vec![[0.0; 3]; w * h];
    let mut alpha = vec![0.0; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut sum = [0.0; 3];
            let mut count = 0usize;
            for sy in 0..ss {
                for sx in 0..ss {
                    let px = x * ss + sx;
                    let py = y * ss + sy;
                    if px < frame.w && py < frame.h {
                        let i = py * frame.w + px;
                        if frame.zbuf[i].is_finite() {
                            sum[0] += frame.rgb[i][0];
                            sum[1] += frame.rgb[i][1];
                            sum[2] += frame.rgb[i][2];
                            count += 1;
                        }
                    }
                }
            }
            let total = (ss * ss) as f64;
            let i = y * w + x;
            alpha[i] = count as f64 / total;
            if count > 0 {
                rgb[i] = [
                    sum[0] / count as f64,
                    sum[1] / count as f64,
                    sum[2] / count as f64,
                ];
            }
        }
    }
    (rgb, alpha)
}

fn composite(base: &mut Image, rgb: &[[f64; 3]], alpha: &[f64]) {
    for y in 0..base.h {
        for x in 0..base.w {
            let i = y * base.w + x;
            let a = alpha[i];
            if a <= 0.0 {
                continue;
            }
            let p = &mut base.data[i];
            for k in 0..3 {
                let v = p[k] as f64 * (1.0 - a) + rgb[i][k] * 255.0 * a;
                p[k] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

fn nice_step(span: f64) -> f64 {
    if span <= 0.0 {
        return 10.0;
    }
    let raw = span / 8.0;
    let mag = 10f64.powf(raw.log10().floor());
    for m in [1.0, 2.0, 5.0, 10.0] {
        if raw <= m * mag {
            return m * mag;
        }
    }
    10.0 * mag
}

fn draw_grid(img: &mut Image, camera: &Camera, mn: V3, mx: V3) {
    let span_x = mx.x - mn.x;
    let span_y = mx.y - mn.y;
    let step = nice_step(span_x.max(span_y) * 1.2);
    let z = mn.z - 0.01;
    let pad = step * 1.5;
    let x0 = ((mn.x - pad) / step).floor() * step;
    let x1 = ((mx.x + pad) / step).ceil() * step;
    let y0 = ((mn.y - pad) / step).floor() * step;
    let y1 = ((mx.y + pad) / step).ceil() * step;
    if (x1 - x0) / step > 40.0 || (y1 - y0) / step > 40.0 {
        return;
    }
    let line_color = [214, 219, 227];
    let mut xg = x0;
    while xg <= x1 + step * 0.5 {
        let a = camera.project(V3::new(xg, y0, z));
        let b = camera.project(V3::new(xg, y1, z));
        img.line(a.0, a.1, b.0, b.1, line_color, 1, 255);
        xg += step;
    }
    let mut yg = y0;
    while yg <= y1 + step * 0.5 {
        let a = camera.project(V3::new(x0, yg, z));
        let b = camera.project(V3::new(x1, yg, z));
        img.line(a.0, a.1, b.0, b.1, line_color, 1, 255);
        yg += step;
    }
}

fn draw_axis_triad(img: &mut Image, camera: &Camera) {
    let ox = 46.0;
    let oy = img.h as f64 - 46.0;
    let l = 24.0;
    let axes: [(&str, V3, [u8; 3]); 3] = [
        ("X", V3::new(1.0, 0.0, 0.0), [214, 69, 69]),
        ("Y", V3::new(0.0, 1.0, 0.0), [47, 158, 68]),
        ("Z", V3::new(0.0, 0.0, 1.0), [59, 130, 246]),
    ];
    for (label, v, color) in axes {
        let mut dx = v.dot(camera.right) * l;
        let mut dy = -v.dot(camera.up) * l;
        if dx.abs() < 1.5 && dy.abs() < 1.5 {
            dx = 0.0;
            dy = 0.0;
        }
        img.line(ox, oy, ox + dx, oy + dy, color, 2, 255);
        img.filled_circle(ox + dx, oy + dy, 2.2, color, false, 1);
        img.text(
            (ox + dx * 1.35 - 3.0) as i32,
            (oy + dy * 1.35 - 6.0) as i32,
            label,
            11,
            color,
        );
    }
}

fn draw_wireframe(img: &mut Image, parts: &[RenderPart], camera: &Camera, explode: f64, alpha: u8) {
    use std::collections::HashSet;
    let (mn, mx) = bounds_of(parts, explode);
    let span = (mx - mn).length().max(1.0);
    let mut total = 0usize;
    for (idx, part) in parts.iter().enumerate() {
        let shift = part_shift(parts, idx, explode, span);
        let mut edges: HashSet<(usize, usize)> = HashSet::new();
        for f in &part.mesh.faces {
            for (a, b) in [(f[0], f[1]), (f[1], f[2]), (f[2], f[0])] {
                edges.insert(if a < b { (a, b) } else { (b, a) });
            }
        }
        total += edges.len();
        if total > 9000 {
            return;
        }
        let proj: Vec<(f64, f64, f64)> = part
            .mesh
            .verts
            .iter()
            .map(|v| camera.project(*v + shift))
            .collect();
        for (a, b) in edges {
            img.line(proj[a].0, proj[a].1, proj[b].0, proj[b].1, INK, 1, alpha);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_arrow(
    img: &mut Image,
    camera: &Camera,
    origin: [f64; 3],
    vector: [f64; 3],
    label: Option<&str>,
    color: [u8; 3],
) {
    let p0 = camera.project(V3::new(origin[0], origin[1], origin[2]));
    let p1 = camera.project(V3::new(
        origin[0] + vector[0],
        origin[1] + vector[1],
        origin[2] + vector[2],
    ));
    let (x0, y0) = (p0.0, p0.1);
    let (x1, y1) = (p1.0, p1.1);
    let dx = x1 - x0;
    let dy = y1 - y0;
    let length = dx.hypot(dy);
    if length < 2.0 {
        return;
    }
    let (ux, uy) = (dx / length, dy / length);
    let (nx, ny) = (-uy, ux);
    let head = 14.0_f64.min(length * 0.35);
    let p1t = (x1, y1);
    let p2 = (x1 - ux * head + nx * head * 0.5, y1 - uy * head + ny * head * 0.5);
    let p3 = (x1 - ux * head - nx * head * 0.5, y1 - uy * head - ny * head * 0.5);
    img.line(
        x0,
        y0,
        x1 - ux * head * 0.8,
        y1 - uy * head * 0.8,
        color,
        4,
        255,
    );
    img.filled_polygon(&[p1t, p2, p3], color);
    img.filled_circle(x0, y0, 5.0, color, true, 2);
    if let Some(text) = label {
        if !text.is_empty() {
            let tw = text_width(text, 14) as f64;
            let tx = (x1 - tw / 2.0).clamp(8.0, (img.w as f64 - tw - 8.0).max(8.0));
            let ty = if y1 > 28.0 { y1 - 26.0 } else { y1 + 10.0 };
            img.fill_rect(tx as i32 - 4, ty as i32 - 2, (tx + tw + 4.0) as i32, ty as i32 + 17, [255, 255, 255]);
            img.text(tx as i32, ty as i32, text, 14, color);
        }
    }
}

fn axis_uv_to_3d(axis: usize, offset: f64, u: f64, v: f64) -> V3 {
    match axis {
        0 => V3::new(offset, u, v),
        1 => V3::new(u, offset, v),
        _ => V3::new(u, v, offset),
    }
}

// --------------------------------------------------------------------------- options

#[derive(Clone)]
pub struct Arrow {
    pub origin: [f64; 3],
    pub vector: [f64; 3],
    pub label: Option<String>,
    pub color: [u8; 3],
}

impl Arrow {
    pub fn new(origin: [f64; 3], vector: [f64; 3], label: Option<String>) -> Arrow {
        Arrow {
            origin,
            vector,
            label,
            color: [214, 69, 69],
        }
    }
}

#[derive(Clone)]
pub struct ExtraLine {
    pub points: Vec<[f64; 3]>,
    pub color: [u8; 3],
    pub width: usize,
}

#[derive(Clone)]
pub struct RenderOpts {
    pub section: Option<Section>,
    pub explode: f64,
    pub grid: bool,
    pub wireframe: bool,
    pub supersample: usize,
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub footer: Option<String>,
    pub bounds: Option<(V3, V3)>,
    pub arrow: Option<Arrow>,
    pub background: [u8; 3],
    pub extra_lines: Vec<ExtraLine>,
}

impl Default for RenderOpts {
    fn default() -> Self {
        RenderOpts {
            section: None,
            explode: 0.0,
            grid: false,
            wireframe: false,
            supersample: 2,
            title: None,
            subtitle: None,
            footer: None,
            bounds: None,
            arrow: None,
            background: BACKGROUND,
            extra_lines: Vec::new(),
        }
    }
}

impl RenderOpts {
    pub fn new() -> RenderOpts {
        RenderOpts::default()
    }
    pub fn supersample(mut self, n: usize) -> Self {
        self.supersample = n;
        self
    }
    pub fn grid(mut self, v: bool) -> Self {
        self.grid = v;
        self
    }
    pub fn wireframe(mut self, v: bool) -> Self {
        self.wireframe = v;
        self
    }
    pub fn title(mut self, t: impl Into<String>) -> Self {
        self.title = Some(t.into());
        self
    }
    pub fn subtitle(mut self, t: impl Into<String>) -> Self {
        self.subtitle = Some(t.into());
        self
    }
    pub fn footer(mut self, t: impl Into<String>) -> Self {
        self.footer = Some(t.into());
        self
    }
}

// --------------------------------------------------------------------------- render view

pub fn render_view(
    parts: &[RenderPart],
    view: &str,
    width: usize,
    height: usize,
    opts: &RenderOpts,
) -> Result<Image> {
    render_view_inner(parts, view, None, width, height, opts)
}

/// Render a view from an explicit camera direction vector.
pub fn render_view_dir(
    parts: &[RenderPart],
    dir: [f64; 3],
    width: usize,
    height: usize,
    opts: &RenderOpts,
) -> Result<Image> {
    render_view_inner(parts, "custom", Some(dir), width, height, opts)
}

fn render_view_inner(
    parts: &[RenderPart],
    view: &str,
    dir: Option<[f64; 3]>,
    width: usize,
    height: usize,
    opts: &RenderOpts,
) -> Result<Image> {
    if parts.is_empty() {
        return err("No parts to render.");
    }
    let (mn, mx) = match opts.bounds {
        Some((a, b)) => (a, b),
        None => bounds_of(parts, opts.explode),
    };
    let make_cam = |w: usize, h: usize| -> Result<Camera> {
        match dir {
            Some(d) => Camera::new(mn, mx, view, V3::new(d[0], d[1], d[2]), w, h, 0.09),
            None => Camera::from_named(mn, mx, view, w, h, 0.09),
        }
    };
    let ss = opts.supersample.max(1);
    let camera_hi = make_cam(width * ss, height * ss)?;
    let frame = render_frame(parts, &camera_hi, opts.section.as_ref(), opts.explode, false);
    let (rgb, alpha) = downsample_frame(&frame, width, height);

    let camera = make_cam(width, height)?;
    let mut base = Image::new(width, height, opts.background);
    if opts.grid {
        draw_grid(&mut base, &camera, mn, mx);
    }
    composite(&mut base, &rgb, &alpha);

    if let Some(section) = &opts.section {
        let (bmn, bmx) = bounds_of(parts, opts.explode);
        let span = (bmx - bmn).length().max(1.0);
        for (idx, part) in parts.iter().enumerate() {
            let shift = part_shift(parts, idx, opts.explode, span);
            let loops = part.mesh.slice_loops(section.axis, section.offset, 1e-4);
            for lp in loops {
                let pts: Vec<(f64, f64)> = lp
                    .iter()
                    .map(|(u, v)| {
                        let p = axis_uv_to_3d(section.axis, section.offset, *u, *v) + shift;
                        let q = camera.project(p);
                        (q.0, q.1)
                    })
                    .collect();
                for i in 0..pts.len() {
                    let a = pts[i];
                    let b = pts[(i + 1) % pts.len()];
                    base.line(a.0, a.1, b.0, b.1, CUT_LINE, 2, 255);
                }
            }
        }
    }
    if opts.wireframe {
        draw_wireframe(&mut base, parts, &camera, opts.explode, 90);
    }
    for line in &opts.extra_lines {
        for pair in line.points.windows(2) {
            let a = camera.project(V3::new(pair[0][0], pair[0][1], pair[0][2]));
            let b = camera.project(V3::new(pair[1][0], pair[1][1], pair[1][2]));
            base.line(a.0, a.1, b.0, b.1, line.color, line.width, 255);
        }
    }
    if let Some(arrow) = &opts.arrow {
        draw_arrow(
            &mut base,
            &camera,
            arrow.origin,
            arrow.vector,
            arrow.label.as_deref(),
            arrow.color,
        );
    }
    draw_axis_triad(&mut base, &camera);

    if let Some(title) = &opts.title {
        base.fill_rect(0, 0, width as i32, 54, [255, 255, 255]);
        base.text(18, 12, title, 20, INK);
        if let Some(sub) = &opts.subtitle {
            if !sub.is_empty() {
                let tw = text_width(title, 20);
                base.text(18 + tw + 14, 16, sub, 13, MUTED);
            }
        }
    }
    if let Some(footer) = &opts.footer {
        if !footer.is_empty() {
            base.fill_rect_alpha(0, height as i32 - 26, width as i32, height as i32, [255, 255, 255], 235);
            base.text(14, height as i32 - 21, footer, 12, MUTED);
            draw_axis_triad(&mut base, &camera);
        }
    }
    Ok(base)
}

/// Pick the topmost-looking part under a screen point (smallest projected box).
pub fn part_at(
    parts: &[RenderPart],
    view: &str,
    dir: Option<[f64; 3]>,
    width: usize,
    height: usize,
    opts: &RenderOpts,
    px: f64,
    py: f64,
) -> Option<String> {
    if parts.is_empty() {
        return None;
    }
    let (mn, mx) = match opts.bounds {
        Some((a, b)) => (a, b),
        None => bounds_of(parts, opts.explode),
    };
    let camera = match dir {
        Some(d) => Camera::new(mn, mx, view, V3::new(d[0], d[1], d[2]), width, height, 0.09),
        None => Camera::from_named(mn, mx, view, width, height, 0.09),
    }
    .ok()?;
    let span = (mx - mn).length().max(1.0);
    let mut best: Option<(String, f64)> = None;
    for (idx, part) in parts.iter().enumerate() {
        let shift = part_shift(parts, idx, opts.explode, span);
        let (a, b) = part.mesh.bounds();
        let mut minx = f64::INFINITY;
        let mut maxx = f64::NEG_INFINITY;
        let mut miny = f64::INFINITY;
        let mut maxy = f64::NEG_INFINITY;
        for x in [a.x, b.x] {
            for y in [a.y, b.y] {
                for z in [a.z, b.z] {
                    let q = camera.project(V3::new(x, y, z) + shift);
                    minx = minx.min(q.0);
                    maxx = maxx.max(q.0);
                    miny = miny.min(q.1);
                    maxy = maxy.max(q.1);
                }
            }
        }
        if px >= minx && px <= maxx && py >= miny && py <= maxy {
            let area = (maxx - minx) * (maxy - miny);
            if best.as_ref().map(|(_, cur)| area < *cur).unwrap_or(true) {
                best = Some((part.name.clone(), area));
            }
        }
    }
    best.map(|(n, _)| n)
}

pub fn render_view_simple(
    parts: &[RenderPart],
    view: &str,
    width: usize,
    height: usize,
) -> Result<Image> {
    render_view(parts, view, width, height, &RenderOpts::default())
}

// --------------------------------------------------------------------------- sheet

#[allow(clippy::too_many_arguments)]
pub fn render_sheet(
    parts: &[RenderPart],
    out_path: &Path,
    views: &[String],
    width: usize,
    height: usize,
    section: Option<&Section>,
    explode: f64,
    grid: bool,
    wireframe: bool,
    title: Option<&str>,
    subtitle: Option<&str>,
    supersample: usize,
) -> Result<String> {
    if views.is_empty() {
        return err("Pick at least one view.");
    }
    let cols = if views.len() == 1 {
        1
    } else if views.len() <= 4 {
        2
    } else {
        3
    };
    let rows = (views.len() + cols - 1) / cols;
    let header = if title.is_some() { HEADER_H } else { 10 };
    let footer = if subtitle.is_some() { FOOTER_H } else { 10 };
    let sheet_w = cols * width + (cols + 1) * 8;
    let sheet_h = header + rows * (height + LABEL_H) + footer + 8;
    let mut sheet = Image::new(sheet_w, sheet_h, [255, 255, 255]);
    if let Some(t) = title {
        sheet.text(20, 12, t, 22, INK);
        if let Some(sub) = subtitle {
            let tw = text_width(t, 22);
            sheet.text(20 + tw + 16, 19, sub, 13, MUTED);
        }
    }
    for (i, view) in views.iter().enumerate() {
        let r = i / cols;
        let c = i % cols;
        let x = 8 + c * (width + 8);
        let y = header + r * (height + LABEL_H);
        let mut opts = RenderOpts::default();
        opts.section = section.cloned();
        opts.explode = explode;
        opts.grid = grid;
        opts.wireframe = wireframe;
        opts.supersample = supersample;
        let tile = render_view(parts, view, width, height, &opts)?;
        for ty in 0..height {
            for tx in 0..width {
                let dst_x = x + tx;
                let dst_y = y + LABEL_H + ty;
                if dst_x < sheet.w && dst_y < sheet.h {
                    sheet.data[dst_y * sheet.w + dst_x] = tile.data[ty * width + tx];
                }
            }
        }
        sheet.text(x as i32 + 8, y as i32 + 6, &view_label(view), 15, MUTED);
        sheet.outline_rect(
            x as i32,
            (y + LABEL_H) as i32,
            (x + width - 1) as i32,
            (y + LABEL_H + height - 1) as i32,
            [226, 229, 234],
        );
    }
    if let Some(sub) = subtitle {
        sheet.text(20, sheet_h as i32 - 22, sub, 12, MUTED);
    }
    if let Some(parent) = out_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    sheet.save_png(out_path)?;
    Ok(out_path.to_string_lossy().into_owned())
}

// --------------------------------------------------------------------------- compare

#[allow(clippy::too_many_arguments)]
pub fn render_compare(
    old_parts: &[RenderPart],
    new_parts: &[RenderPart],
    out_path: &Path,
    views: &[String],
    width: usize,
    height: usize,
    title: &str,
    subtitle: Option<&str>,
    old_label: &str,
    new_label: &str,
) -> Result<String> {
    if old_parts.is_empty() || new_parts.is_empty() {
        return err("No parts to render.");
    }
    if views.is_empty() {
        return err("Pick at least one view.");
    }
    let mut all: Vec<RenderPart> = Vec::new();
    all.extend(old_parts.iter().cloned());
    all.extend(new_parts.iter().cloned());
    let (mn, mx) = bounds_of(&all, 0.0);
    let tint = |parts: &[RenderPart], color: &str| -> Vec<RenderPart> {
        parts
            .iter()
            .map(|p| RenderPart {
                name: p.name.clone(),
                color: color.to_string(),
                mesh: p.mesh.clone(),
                face_colors: None,
                explode_dir: p.explode_dir,
            })
            .collect()
    };
    let old_t = tint(old_parts, "#e5484d");
    let new_t = tint(new_parts, "#2f9e44");
    let cols = if views.len() == 1 {
        1
    } else if views.len() <= 4 {
        2
    } else {
        3
    };
    let rows = (views.len() + cols - 1) / cols;
    let header = HEADER_H;
    let footer = FOOTER_H;
    let sheet_w = cols * width + (cols + 1) * 8;
    let sheet_h = header + rows * (height + LABEL_H) + footer + 8;
    let mut sheet = Image::new(sheet_w, sheet_h, [255, 255, 255]);
    sheet.text(20, 12, title, 22, INK);
    if let Some(sub) = subtitle {
        let tw = text_width(title, 22);
        sheet.text(20 + tw + 16, 19, sub, 13, MUTED);
    }
    let ss = 2usize;
    for (i, view) in views.iter().enumerate() {
        let r = i / cols;
        let c = i % cols;
        let x = 8 + c * (width + 8);
        let y = header + r * (height + LABEL_H);
        let cam_hi = Camera::from_named(mn, mx, view, width * ss, height * ss, 0.09)?;
        let fo = render_frame(&old_t, &cam_hi, None, 0.0, false);
        let fnw = render_frame(&new_t, &cam_hi, None, 0.0, false);
        let (rgb_o, alpha_o) = downsample_frame(&fo, width, height);
        let (rgb_n, alpha_n) = downsample_frame(&fnw, width, height);
        let mut tile = Image::new(width, height, BACKGROUND);
        composite_alpha(&mut tile, &rgb_o, &alpha_o, 150.0 / 255.0);
        composite_alpha(&mut tile, &rgb_n, &alpha_n, 160.0 / 255.0);
        for ty in 0..height {
            for tx in 0..width {
                let dst_x = x + tx;
                let dst_y = y + LABEL_H + ty;
                if dst_x < sheet.w && dst_y < sheet.h {
                    sheet.data[dst_y * sheet.w + dst_x] = tile.data[ty * width + tx];
                }
            }
        }
        sheet.text(x as i32 + 8, y as i32 + 6, &view_label(view), 15, MUTED);
        sheet.outline_rect(
            x as i32,
            (y + LABEL_H) as i32,
            (x + width - 1) as i32,
            (y + LABEL_H + height - 1) as i32,
            [226, 229, 234],
        );
    }
    let mut lx = 20i32;
    let ly = sheet_h as i32 - 24;
    for (color, label) in [([229u8, 72, 77], old_label), ([47u8, 158, 68], new_label)] {
        sheet.fill_rect(lx, ly + 1, lx + 14, ly + 15, color);
        sheet.text(lx + 20, ly, label, 13, MUTED);
        lx += 30 + text_width(label, 13);
    }
    if let Some(parent) = out_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    sheet.save_png(out_path)?;
    Ok(out_path.to_string_lossy().into_owned())
}

fn composite_alpha(base: &mut Image, rgb: &[[f64; 3]], alpha: &[f64], layer_alpha: f64) {
    for i in 0..base.data.len() {
        let a = alpha[i] * layer_alpha;
        if a <= 0.0 {
            continue;
        }
        for k in 0..3 {
            let v = base.data[i][k] as f64 * (1.0 - a) + rgb[i][k] * 255.0 * a;
            base.data[i][k] = v.round().clamp(0.0, 255.0) as u8;
        }
    }
}

// --------------------------------------------------------------------------- stress image

pub fn utilization_rgb(u: f64) -> [f64; 3] {
    let u = clamp(u, 0.0, 1.0);
    let stops: [(f64, [f64; 3]); 6] = [
        (0.00, [0.16, 0.32, 0.72]),
        (0.30, [0.10, 0.66, 0.82]),
        (0.55, [0.38, 0.80, 0.42]),
        (0.75, [0.96, 0.82, 0.20]),
        (0.90, [0.95, 0.52, 0.16]),
        (1.00, [0.84, 0.15, 0.15]),
    ];
    for i in 0..stops.len() - 1 {
        let (a, ca) = stops[i];
        let (b, cb) = stops[i + 1];
        if u <= b {
            let t = (u - a) / (b - a).max(1e-9);
            return [
                ca[0] + (cb[0] - ca[0]) * t,
                ca[1] + (cb[1] - ca[1]) * t,
                ca[2] + (cb[2] - ca[2]) * t,
            ];
        }
    }
    stops[stops.len() - 1].1
}

#[allow(clippy::too_many_arguments)]
pub fn render_stress(
    part: &RenderPart,
    stress_result: &serde_json::Value,
    out_path: &Path,
    view: &str,
    width: usize,
    height: usize,
    title: Option<&str>,
    subtitle: Option<&str>,
) -> Result<String> {
    let axis_name = stress_result
        .get("axis")
        .and_then(|v| v.as_str())
        .unwrap_or("z");
    let axis_idx = match axis_name {
        "x" => 0,
        "y" => 1,
        _ => 2,
    };
    let slices = stress_result
        .get("slices")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if slices.is_empty() {
        return err("Stress result has no slices to plot.");
    }
    let flipped = stress_result
        .get("flipped")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let mut s_coord: Vec<f64> = Vec::new();
    let mut s_stress: Vec<f64> = Vec::new();
    let mut max_s = 0.0_f64;
    for s in &slices {
        let pos = s.get("position").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let st = s.get("stress_mpa").and_then(|v| v.as_f64()).unwrap_or(0.0);
        s_coord.push(if flipped { -pos } else { pos });
        s_stress.push(st);
        max_s = max_s.max(st);
    }
    let mut order: Vec<usize> = (0..s_coord.len()).collect();
    order.sort_by(|a, b| s_coord[*a].partial_cmp(&s_coord[*b]).unwrap());
    let xs: Vec<f64> = order.iter().map(|i| s_coord[*i]).collect();
    let ys: Vec<f64> = order.iter().map(|i| s_stress[*i]).collect();
    let strength = stress_result
        .get("strength_mpa")
        .and_then(|v| v.as_f64())
        .filter(|v| *v > 0.0)
        .unwrap_or(max_s.max(1e-6));
    let mut face_colors = Vec::with_capacity(part.mesh.faces.len());
    for f in &part.mesh.faces {
        let a = part.mesh.verts[f[0]];
        let b = part.mesh.verts[f[1]];
        let c = part.mesh.verts[f[2]];
        let coord = (a.comp(axis_idx) + b.comp(axis_idx) + c.comp(axis_idx)) / 3.0;
        let stress = interp(coord, &xs, &ys);
        let util = (stress / strength).clamp(0.0, 1.0);
        face_colors.push(utilization_rgb(util));
    }
    let p = RenderPart {
        name: part.name.clone(),
        color: "#cccccc".into(),
        mesh: part.mesh.clone(),
        face_colors: Some(face_colors),
        explode_dir: part.explode_dir,
    };
    let img_h = height.saturating_sub(62);
    let mut opts = RenderOpts::default();
    opts.supersample = 2;
    let img = render_view(&[p], view, width, img_h, &opts)?;
    let mut canvas = Image::new(width, height, [255, 255, 255]);
    for y in 0..img.h.min(height) {
        for x in 0..width {
            canvas.data[y * width + x] = img.data[y * img.w + x];
        }
    }
    if let Some(t) = title {
        canvas.text(18, height as i32 - 54, t, 18, INK);
    }
    if let Some(sub) = subtitle {
        canvas.text(18, height as i32 - 26, sub, 12, MUTED);
    }
    let bar_x = width as i32 - 46;
    let bar_y0 = 70i32;
    let bar_y1 = height as i32 - 130;
    let bar_w = 16i32;
    let span = (bar_y1 - bar_y0).max(1);
    for i in 0..span {
        let u = 1.0 - i as f64 / (span - 1).max(1) as f64;
        let c = utilization_rgb(u);
        let rgb = [
            (c[0] * 255.0) as u8,
            (c[1] * 255.0) as u8,
            (c[2] * 255.0) as u8,
        ];
        canvas.line(
            bar_x as f64,
            (bar_y0 + i) as f64,
            (bar_x + bar_w) as f64,
            (bar_y0 + i) as f64,
            rgb,
            1,
            255,
        );
    }
    canvas.outline_rect(bar_x, bar_y0, bar_x + bar_w, bar_y1, [120, 128, 140]);
    for k in [0.0, 0.5, 1.0] {
        let yy = bar_y1 as f64 - k * (bar_y1 - bar_y0) as f64;
        let label = format!("{:.0}", strength * k);
        let tw = text_width(&label, 11);
        canvas.text(bar_x - 4 - tw, (yy - 6.0) as i32, &label, 11, MUTED);
    }
    canvas.text(bar_x - 28, bar_y0 - 22, "MPa", 11, MUTED);
    canvas.text(bar_x - 38, bar_y1 + 6, "stress estimate", 11, MUTED);
    if let Some(parent) = out_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    canvas.save_png(out_path)?;
    Ok(out_path.to_string_lossy().into_owned())
}

fn interp(x: f64, xs: &[f64], ys: &[f64]) -> f64 {
    if xs.is_empty() {
        return 0.0;
    }
    if x <= xs[0] {
        return ys[0];
    }
    if x >= xs[xs.len() - 1] {
        return ys[ys.len() - 1];
    }
    for i in 0..xs.len() - 1 {
        if x >= xs[i] && x <= xs[i + 1] {
            let t = (x - xs[i]) / (xs[i + 1] - xs[i]).max(1e-12);
            return ys[i] + (ys[i + 1] - ys[i]) * t;
        }
    }
    ys[ys.len() - 1]
}

// --------------------------------------------------------------------------- try scene

#[allow(clippy::too_many_arguments)]
pub fn render_try_scene(
    parts: &[RenderPart],
    out_path: &Path,
    title: &str,
    subtitle: &str,
    view: &str,
    arrow: Option<Arrow>,
    extra_lines: Vec<ExtraLine>,
    grid: bool,
) -> Result<String> {
    let mut opts = RenderOpts::default();
    opts.grid = grid;
    opts.supersample = 2;
    opts.title = Some(title.to_string());
    opts.footer = Some(subtitle.to_string());
    opts.arrow = arrow;
    opts.extra_lines = extra_lines;
    let img = render_view(parts, view, 900, 700, &opts)?;
    if let Some(parent) = out_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    img.save_png(out_path)?;
    Ok(out_path.to_string_lossy().into_owned())
}

// --------------------------------------------------------------------------- bitmap font (5x7)

fn glyph(c: char) -> [u8; 7] {
    match c {
        ' ' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '"' => [0x0A, 0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00],
        '#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        '$' => [0x04, 0x0F, 0x14, 0x0E, 0x05, 0x1E, 0x04],
        '%' => [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03],
        '&' => [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D],
        '\'' => [0x04, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '*' => [0x00, 0x04, 0x15, 0x0E, 0x15, 0x04, 0x00],
        '+' => [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00],
        ',' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x08],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x04, 0x00],
        '/' => [0x01, 0x02, 0x04, 0x08, 0x10, 0x00, 0x00],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        ';' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x08],
        '<' => [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02],
        '=' => [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00],
        '>' => [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08],
        '?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
        '@' => [0x0E, 0x11, 0x15, 0x15, 0x15, 0x11, 0x0E],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '[' => [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E],
        '\\' => [0x10, 0x08, 0x04, 0x02, 0x01, 0x00, 0x00],
        ']' => [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E],
        '^' => [0x04, 0x0A, 0x11, 0x00, 0x00, 0x00, 0x00],
        '_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        '`' => [0x08, 0x04, 0x02, 0x00, 0x00, 0x00, 0x00],
        'a' => [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F],
        'b' => [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x1E],
        'c' => [0x00, 0x00, 0x0E, 0x10, 0x10, 0x11, 0x0E],
        'd' => [0x01, 0x01, 0x0D, 0x13, 0x11, 0x11, 0x0F],
        'e' => [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E],
        'f' => [0x06, 0x09, 0x08, 0x1C, 0x08, 0x08, 0x08],
        'g' => [0x00, 0x0F, 0x11, 0x11, 0x0F, 0x01, 0x0E],
        'h' => [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x11],
        'i' => [0x04, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E],
        'j' => [0x02, 0x00, 0x06, 0x02, 0x02, 0x12, 0x0C],
        'k' => [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12],
        'l' => [0x0C, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'm' => [0x00, 0x00, 0x1A, 0x15, 0x15, 0x15, 0x15],
        'n' => [0x00, 0x00, 0x16, 0x19, 0x11, 0x11, 0x11],
        'o' => [0x00, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E],
        'p' => [0x00, 0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10],
        'q' => [0x00, 0x0F, 0x11, 0x11, 0x0F, 0x01, 0x01],
        'r' => [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10],
        's' => [0x00, 0x00, 0x0F, 0x10, 0x0E, 0x01, 0x1E],
        't' => [0x08, 0x08, 0x1C, 0x08, 0x08, 0x09, 0x06],
        'u' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0D],
        'v' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'w' => [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0A],
        'x' => [0x00, 0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11],
        'y' => [0x00, 0x11, 0x11, 0x11, 0x0F, 0x01, 0x0E],
        'z' => [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F],
        '{' => [0x02, 0x04, 0x04, 0x08, 0x04, 0x04, 0x02],
        '|' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        '}' => [0x08, 0x04, 0x04, 0x02, 0x04, 0x04, 0x08],
        '~' => [0x00, 0x00, 0x08, 0x15, 0x02, 0x00, 0x00],
        _ => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
    }
}

#[allow(dead_code)]
pub fn hex_color_hex(s: &str, default: &str) -> [f64; 3] {
    hex_to_rgb_str(s, default)
}

#[allow(dead_code)]
pub fn debug_dump_image(img: &Image, path: &Path) -> Result<()> {
    img.save_png(path)
}
