"""Pure-software 3D renderer (numpy + Pillow).

No GPU, display or OpenGL is needed, so previews work in any headless agent
sandbox. It renders shaded orthographic views, multi-view sheets, section
cuts, exploded views, version comparison overlays and stress heat maps.
"""

from __future__ import annotations

import math
from pathlib import Path
from typing import Any, Iterable, Sequence

import numpy as np
from PIL import Image, ImageDraw, ImageFont

from .util import ProjectError, clamp, hex_to_rgb, unit

# Direction from the object center toward the camera.
VIEWS: dict[str, tuple[float, float, float]] = {
    "iso": (1.0, -1.0, 0.8),
    "iso-back": (-1.0, 1.0, 0.8),
    "iso-left": (-1.0, -1.0, 0.8),
    "front": (0.0, -1.0, 0.0),
    "back": (0.0, 1.0, 0.0),
    "right": (1.0, 0.0, 0.0),
    "left": (-1.0, 0.0, 0.0),
    "top": (0.0, 0.0, 1.0),
    "bottom": (0.0, 0.0, -1.0),
}
VIEW_LABELS = {
    "iso": "Isometric",
    "iso-back": "Isometric (back)",
    "iso-left": "Isometric (left)",
    "front": "Front",
    "back": "Back",
    "right": "Right",
    "left": "Left",
    "top": "Top",
    "bottom": "Bottom",
}
DEFAULT_VIEWS = ("iso", "front", "right", "top")
BACKGROUND = (246, 247, 249)
INK = (28, 33, 43)
MUTED = (100, 110, 128)
CUT_LINE = (226, 114, 42)
AXIS_COLORS = {"X": (214, 69, 69), "Y": (47, 158, 68), "Z": (59, 130, 246)}

_HEADER_H = 62
_FOOTER_H = 30
_LABEL_H = 26


# --------------------------------------------------------------------------- helpers

def _font(size: int) -> ImageFont.ImageFont:
    try:
        return ImageFont.load_default(size=size)
    except Exception:  # pragma: no cover - very old Pillow
        return ImageFont.load_default()


def _nice_step(span: float) -> float:
    if span <= 0:
        return 10.0
    raw = span / 8.0
    mag = 10 ** math.floor(math.log10(raw))
    for m in (1, 2, 5, 10):
        if raw <= m * mag:
            return m * mag
    return 10 * mag


def utilization_rgb(u: float) -> tuple[float, float, float]:
    """Blue -> cyan -> yellow -> red colormap for stress utilisation 0..1+."""
    u = clamp(float(u), 0.0, 1.0)
    stops = [
        (0.00, (0.16, 0.32, 0.72)),
        (0.30, (0.10, 0.66, 0.82)),
        (0.55, (0.38, 0.80, 0.42)),
        (0.75, (0.96, 0.82, 0.20)),
        (0.90, (0.95, 0.52, 0.16)),
        (1.00, (0.84, 0.15, 0.15)),
    ]
    for i in range(len(stops) - 1):
        a, ca = stops[i]
        b, cb = stops[i + 1]
        if u <= b:
            t = (u - a) / max(1e-9, b - a)
            return tuple(ca[j] + (cb[j] - ca[j]) * t for j in range(3))
    return stops[-1][1]


class Camera:
    """Orthographic camera fitted to a world bounding box."""

    def __init__(
        self,
        bounds_min: Sequence[float],
        bounds_max: Sequence[float],
        view: str | Sequence[float] = "iso",
        width: int = 900,
        height: int = 700,
        margin: float = 0.09,
    ) -> None:
        if isinstance(view, str):
            if view not in VIEWS:
                raise ProjectError(f"Unknown view {view!r}. Choose one of: {', '.join(VIEWS)}.")
            raw = VIEWS[view]
        else:
            raw = view
        self.view = view if isinstance(view, str) else "custom"
        self.view_dir = unit(raw, "view direction")
        self.forward = -self.view_dir
        world_up = np.array([0.0, 0.0, 1.0])
        if abs(float(np.dot(self.forward, world_up))) > 0.985:
            world_up = np.array([0.0, 1.0, 0.0])
        self.right = unit(np.cross(self.forward, world_up), "right vector")
        self.up = np.cross(self.right, self.forward)
        self.width = int(width)
        self.height = int(height)
        self.margin = float(margin)

        mn = np.asarray(bounds_min, dtype=float)
        mx = np.asarray(bounds_max, dtype=float)
        self.center = (mn + mx) / 2.0
        corners = np.array([[x, y, z] for x in (mn[0], mx[0]) for y in (mn[1], mx[1]) for z in (mn[2], mx[2])])
        rel = corners - self.center
        px = rel @ self.right
        py = rel @ self.up
        span_x = max(float(px.max() - px.min()), 1e-6)
        span_y = max(float(py.max() - py.min()), 1e-6)
        usable_w = self.width * (1.0 - 2.0 * self.margin)
        usable_h = self.height * (1.0 - 2.0 * self.margin)
        self.scale = min(usable_w / span_x, usable_h / span_y)  # pixels per mm
        self.mid_x = (px.max() + px.min()) / 2.0
        self.mid_y = (py.max() + py.min()) / 2.0

    def project(self, points: np.ndarray) -> np.ndarray:
        """Project world points (N,3) to (N,3) of pixel x, pixel y, depth (bigger = closer)."""
        pts = np.asarray(points, dtype=float).reshape(-1, 3) - self.center
        px = pts @ self.right
        py = pts @ self.up
        depth = pts @ self.view_dir
        x = self.width / 2.0 + (px - self.mid_x) * self.scale
        y = self.height / 2.0 - (py - self.mid_y) * self.scale
        return np.stack([x, y, depth], axis=1)


# --------------------------------------------------------------------------- mesh preparation

def _prepare_parts(parts: list[dict[str, Any]], explode: float = 0.0) -> list[dict[str, Any]]:
    """Copy meshes, apply explode offsets, and resolve colors."""
    if not parts:
        raise ProjectError("No parts to render.")
    prepared: list[dict[str, Any]] = []
    all_mn = np.array([np.inf, np.inf, np.inf])
    all_mx = -all_mn
    for p in parts:
        mesh = p["mesh"]
        mn, mx = mesh.bounds
        all_mn = np.minimum(all_mn, mn)
        all_mx = np.maximum(all_mx, mx)
    span = float(np.linalg.norm(all_mx - all_mn)) or 1.0
    n = len(parts)
    for idx, p in enumerate(parts):
        mesh = p["mesh"]
        vertices = np.asarray(mesh.vertices, dtype=float).copy()
        faces = np.asarray(mesh.faces, dtype=int)
        offset_vec = np.zeros(3)
        if explode and n > 1:
            shift = (idx - (n - 1) / 2.0) * float(explode) * 0.35 * span
            direction = np.asarray(p.get("explode_dir", (1.0, 0.0, 0.0)), dtype=float)
            offset_vec = unit(direction) * shift
            vertices = vertices + offset_vec
        color = hex_to_rgb(p.get("color", "#8a94a6"))
        face_colors = p.get("face_colors")
        if face_colors is not None:
            face_colors = np.asarray(face_colors, dtype=float)
            if face_colors.max() > 1.5:
                face_colors = face_colors / 255.0
        prepared.append({
            "name": p.get("name", f"part{idx + 1}"),
            "vertices": vertices,
            "faces": faces,
            "color": color,
            "face_colors": face_colors,
            "source_mesh": mesh,
            "source_shift": offset_vec,
        })
    return prepared


def _clip_triangles(
    vertices: np.ndarray,
    faces: np.ndarray,
    axis_idx: int,
    offset: float,
    keep: str = "min",
) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Clip triangles against the plane coord[axis] = offset. Returns (verts, faces, source_face_idx)."""
    signed = vertices[:, axis_idx] - offset
    if keep == "max":
        signed = -signed
    d = signed[faces]  # > 0 means outside
    inside = d <= 0.0
    counts = inside.sum(axis=1)
    keep_faces = faces[counts == 3]
    keep_src = np.where(counts == 3)[0]
    mixed_idx = np.where((counts > 0) & (counts < 3))[0]
    new_verts = [vertices]
    n_verts = len(vertices)
    extra_faces: list[list[int]] = []
    extra_src: list[int] = []
    for fi in mixed_idx:
        tri = vertices[faces[fi]]
        dt = d[fi]
        poly: list[np.ndarray] = []
        for i in range(3):
            a, b = tri[i], tri[(i + 1) % 3]
            da, db = dt[i], dt[(i + 1) % 3]
            if da <= 0:
                poly.append(a)
            if (da < 0 < db) or (db < 0 < da):
                t = da / (da - db)
                poly.append(a + (b - a) * t)
        if len(poly) < 3:
            continue
        for k in range(1, len(poly) - 1):
            extra_faces.append([n_verts, n_verts + k, n_verts + k + 1])
            extra_src.append(int(fi))
        for pt in poly:
            new_verts.append(pt.reshape(1, 3))
            n_verts += 1
    all_vertices = np.vstack(new_verts)
    all_faces = keep_faces
    all_src = keep_src
    if extra_faces:
        all_faces = np.vstack([all_faces, np.asarray(extra_faces, dtype=int)])
        all_src = np.concatenate([all_src, np.asarray(extra_src, dtype=int)])
    return all_vertices, all_faces, all_src


def _rasterize(
    vertices_px: np.ndarray,
    faces: np.ndarray,
    face_rgb: np.ndarray,
    width: int,
    height: int,
    double_sided: bool = False,
) -> tuple[np.ndarray, np.ndarray]:
    """Z-buffered triangle rasterizer. Returns (rgb float HxWx3, mask HxW)."""
    tri = vertices_px[faces]  # (F,3,3): x, y, depth
    zbuf = np.full((height, width), -np.inf, dtype=float)
    rgb = np.zeros((height, width, 3), dtype=float)
    x = tri[:, :, 0]
    y = tri[:, :, 1]
    z = tri[:, :, 2]
    minx = np.floor(x.min(axis=1)).astype(int)
    maxx = np.ceil(x.max(axis=1)).astype(int)
    miny = np.floor(y.min(axis=1)).astype(int)
    maxy = np.ceil(y.max(axis=1)).astype(int)
    for i in range(len(faces)):
        x0, x1 = max(int(minx[i]), 0), min(int(maxx[i]), width - 1)
        y0, y1 = max(int(miny[i]), 0), min(int(maxy[i]), height - 1)
        if x0 > x1 or y0 > y1:
            continue
        ax, ay = x[i, 0], y[i, 0]
        bx, by = x[i, 1], y[i, 1]
        cx, cy = x[i, 2], y[i, 2]
        denom = (by - cy) * (ax - cx) + (cx - bx) * (ay - cy)
        if abs(denom) < 1e-12:
            continue
        xs = np.arange(x0, x1 + 1, dtype=float) + 0.5
        ys = np.arange(y0, y1 + 1, dtype=float) + 0.5
        X, Y = np.meshgrid(xs, ys)
        w1 = ((by - cy) * (X - cx) + (cx - bx) * (Y - cy)) / denom
        w2 = ((cy - ay) * (X - cx) + (ax - cx) * (Y - cy)) / denom
        w3 = 1.0 - w1 - w2
        mask = (w1 >= -1e-7) & (w2 >= -1e-7) & (w3 >= -1e-7)
        if not mask.any():
            continue
        depth = w1 * z[i, 0] + w2 * z[i, 1] + w3 * z[i, 2]
        sub_z = zbuf[y0:y1 + 1, x0:x1 + 1]
        upd = mask & (depth > sub_z)
        if upd.any():
            sub_z[upd] = depth[upd]
            rgb[y0:y1 + 1, x0:x1 + 1][upd] = face_rgb[i]
    return rgb, np.isfinite(zbuf)


def _shade(base_rgb: np.ndarray, normals: np.ndarray, view_dir: np.ndarray, double_sided: bool = False) -> np.ndarray:
    n = normals / np.maximum(np.linalg.norm(normals, axis=1, keepdims=True), 1e-12)
    l1 = unit((0.38, -0.55, 0.74))
    l2 = unit((-0.55, 0.35, 0.35))
    d1 = n @ l1
    d2 = n @ l2
    if double_sided:
        d1 = np.abs(d1)
        d2 = np.abs(d2)
    else:
        d1 = np.maximum(d1, 0.0)
        d2 = np.maximum(d2, 0.0)
    intensity = 0.46 + 0.46 * d1 + 0.20 * d2
    intensity = np.clip(intensity, 0.25, 1.08)
    return np.clip(base_rgb * intensity[:, None], 0.0, 1.0)


def _combine(
    prepared: list[dict[str, Any]],
    camera: Camera,
    section: dict[str, Any] | None,
    double_sided: bool,
) -> tuple[np.ndarray, np.ndarray, list[tuple[np.ndarray, np.ndarray, int]]]:
    """Rasterize all parts. Returns (rgb, mask, list of (verts, faces, src_faces) per part)."""
    W, H = camera.width, camera.height
    out_rgb = np.zeros((H, W, 3))
    out_mask = np.zeros((H, W), dtype=bool)
    clipped_info: list[tuple[np.ndarray, np.ndarray, int]] = []
    axis_idx = None
    if section:
        axis_idx = {"x": 0, "y": 1, "z": 2}[section["axis"]]
    for part in prepared:
        verts = part["vertices"]
        faces = part["faces"]
        face_colors = part["face_colors"]
        base_color = np.tile(np.asarray(part["color"], dtype=float), (len(faces), 1))
        if face_colors is not None:
            base_color = face_colors
        if section is not None:
            verts_c, faces_c, src = _clip_triangles(verts, faces, axis_idx, float(section["offset"]), section.get("keep", "min"))
            colors_c = base_color[src]
        else:
            verts_c, faces_c, src = verts, faces, np.arange(len(faces))
            colors_c = base_color
        if len(faces_c) == 0:
            continue
        tri = verts_c[faces_c]
        normals = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
        viewed_dot = normals @ camera.view_dir
        if section is not None or double_sided:
            keep = np.ones(len(faces_c), dtype=bool)
            shaded = _shade(colors_c, normals, camera.view_dir, double_sided=True)
        else:
            keep = viewed_dot > 0
            shaded = _shade(colors_c, normals, camera.view_dir, double_sided=False)
        if not keep.any():
            continue
        px = camera.project(verts_c)
        rgb, mask = _rasterize(px, faces_c[keep], shaded[keep], W, H)
        sel = mask & (~out_mask | (rgb.max(axis=2) > 0))
        # Z-buffer is per part here; combine by re-rasterizing into a shared depth map.
        # To stay exact, rasterize all parts with one shared buffer instead:
        clipped_info.append((verts_c, faces_c[keep], 0))
        out_rgb = np.where(mask[:, :, None] & ~out_mask[:, :, None], rgb, out_rgb)
        out_mask |= mask
    if len(prepared) > 1:
        # Exact combined z-buffer across parts.
        return _combine_exact(prepared, camera, section, double_sided)
    return out_rgb, out_mask, clipped_info


def _combine_exact(
    prepared: list[dict[str, Any]],
    camera: Camera,
    section: dict[str, Any] | None,
    double_sided: bool,
) -> tuple[np.ndarray, np.ndarray, list[tuple[np.ndarray, np.ndarray, int]]]:
    W, H = camera.width, camera.height
    all_px: list[np.ndarray] = []
    all_faces: list[np.ndarray] = []
    all_colors: list[np.ndarray] = []
    clipped_info: list[tuple[np.ndarray, np.ndarray, int]] = []
    face_offset = 0
    axis_idx = {"x": 0, "y": 1, "z": 2}[section["axis"]] if section else None
    for part in prepared:
        verts = part["vertices"]
        faces = part["faces"]
        base_color = part["face_colors"] if part["face_colors"] is not None else np.tile(np.asarray(part["color"], dtype=float), (len(faces), 1))
        if section is not None:
            verts_c, faces_c, src = _clip_triangles(verts, faces, axis_idx, float(section["offset"]), section.get("keep", "min"))
            colors_c = base_color[src]
        else:
            verts_c, faces_c = verts, faces
            colors_c = base_color
        if len(faces_c) == 0:
            continue
        tri = verts_c[faces_c]
        normals = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
        if section is not None or double_sided:
            keep = np.ones(len(faces_c), dtype=bool)
            shaded = _shade(colors_c, normals, camera.view_dir, double_sided=True)
        else:
            keep = (normals @ camera.view_dir) > 0
            shaded = _shade(colors_c, normals, camera.view_dir, double_sided=False)
        if not keep.any():
            continue
        px = camera.project(verts_c)
        all_px.append(px)
        all_faces.append(faces_c[keep] + face_offset)
        all_colors.append(shaded[keep])
        clipped_info.append((verts_c, faces_c[keep], 0))
        face_offset += len(verts_c)
    if not all_px:
        return np.zeros((H, W, 3)), np.zeros((H, W), dtype=bool), []
    px = np.vstack(all_px)
    faces = np.vstack(all_faces)
    colors = np.vstack(all_colors)
    rgb, mask = _rasterize(px, faces, colors, W, H)
    return rgb, mask, clipped_info


# --------------------------------------------------------------------------- background / overlays

def _to_image(rgb: np.ndarray, mask: np.ndarray, size: tuple[int, int]) -> tuple[Image.Image, Image.Image]:
    rgba = np.zeros((rgb.shape[0], rgb.shape[1], 4), dtype=np.uint8)
    rgba[:, :, :3] = np.clip(rgb * 255.0, 0, 255).astype(np.uint8)
    rgba[:, :, 3] = np.where(mask, 255, 0).astype(np.uint8)
    img = Image.fromarray(rgba, mode="RGBA")
    if img.size != size:
        img = img.resize(size, Image.LANCZOS)
    return img, img


def _draw_grid(draw: ImageDraw.ImageDraw, camera: Camera, bounds_min: np.ndarray, bounds_max: np.ndarray, scale_div: int = 1) -> None:
    span_x = float(bounds_max[0] - bounds_min[0])
    span_y = float(bounds_max[1] - bounds_min[1])
    step = _nice_step(max(span_x, span_y) * 1.2)
    z = float(bounds_min[2]) - 0.01
    pad = step * 1.5
    x0 = math.floor((bounds_min[0] - pad) / step) * step
    x1 = math.ceil((bounds_max[0] + pad) / step) * step
    y0 = math.floor((bounds_min[1] - pad) / step) * step
    y1 = math.ceil((bounds_max[1] + pad) / step) * step
    if (x1 - x0) / step > 40 or (y1 - y0) / step > 40:
        return
    line_color = (214, 219, 227)
    for xg in np.arange(x0, x1 + step * 0.5, step):
        pts = camera.project(np.array([[xg, y0, z], [xg, y1, z]]))
        draw.line([(pts[0, 0], pts[0, 1]), (pts[1, 0], pts[1, 1])], fill=line_color, width=1)
    for yg in np.arange(y0, y1 + step * 0.5, step):
        pts = camera.project(np.array([[x0, yg, z], [x1, yg, z]]))
        draw.line([(pts[0, 0], pts[0, 1]), (pts[1, 0], pts[1, 1])], fill=line_color, width=1)


def _draw_axis_triad(img: Image.Image, camera: Camera) -> None:
    draw = ImageDraw.Draw(img)
    ox, oy = 46, img.height - 46
    L = 24
    font = _font(11)
    for label, vec in (("X", (1, 0, 0)), ("Y", (0, 1, 0)), ("Z", (0, 0, 1))):
        v = np.asarray(vec, dtype=float)
        dx = float(v @ camera.right) * L
        dy = -float(v @ camera.up) * L
        if abs(dx) < 1.5 and abs(dy) < 1.5:
            dx, dy = (0.0, 0.0)
        color = AXIS_COLORS[label]
        draw.line([(ox, oy), (ox + dx, oy + dy)], fill=color, width=2)
        draw.ellipse([ox + dx - 2, oy + dy - 2, ox + dx + 2, oy + dy + 2], fill=color)
        draw.text((ox + dx * 1.35 - 3, oy + dy * 1.35 - 6), label, fill=color, font=font)


def _draw_wireframe(img: Image.Image, prepared: list[dict[str, Any]], camera: Camera, alpha: int = 90) -> None:
    layer = Image.new("RGBA", img.size, (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    total = 0
    for part in prepared:
        faces = part["faces"]
        edges = np.vstack([
            faces[:, [0, 1]], faces[:, [1, 2]], faces[:, [2, 0]],
        ])
        edges = np.sort(edges, axis=1)
        edges = np.unique(edges, axis=0)
        total += len(edges)
        if total > 9000:
            return
        px = camera.project(part["vertices"])
        for a, b in edges:
            d.line([(px[a, 0], px[a, 1]), (px[b, 0], px[b, 1])], fill=(28, 33, 43, alpha), width=1)
    img.paste(layer, (0, 0), layer)


def _draw_arrow(img: Image.Image, camera: Camera, origin: Sequence[float], vector: Sequence[float], label: str | None, color=(214, 69, 69)) -> None:
    pts = camera.project(np.array([origin, np.asarray(origin, dtype=float) + np.asarray(vector, dtype=float)]))
    (x0, y0), (x1, y1) = (float(pts[0, 0]), float(pts[0, 1])), (float(pts[1, 0]), float(pts[1, 1]))
    draw = ImageDraw.Draw(img)
    dx, dy = x1 - x0, y1 - y0
    length = math.hypot(dx, dy)
    if length < 2:
        return
    ux, uy = dx / length, dy / length
    nx, ny = -uy, ux
    head = min(14.0, length * 0.35)
    p1 = (x1, y1)
    p2 = (x1 - ux * head + nx * head * 0.5, y1 - uy * head + ny * head * 0.5)
    p3 = (x1 - ux * head - nx * head * 0.5, y1 - uy * head - ny * head * 0.5)
    draw.line([(x0, y0), (x1 - ux * head * 0.8, y1 - uy * head * 0.8)], fill=color, width=4)
    draw.polygon([p1, p2, p3], fill=color)
    draw.ellipse([x0 - 5, y0 - 5, x0 + 5, y0 + 5], outline=color, width=2)
    if label:
        font = _font(14)
        tw = draw.textlength(label, font=font)
        tx = min(max(8.0, x1 - tw / 2), img.width - tw - 8)
        ty = y1 - 26 if y1 > 28 else y1 + 10
        draw.rectangle([tx - 4, ty - 2, tx + tw + 4, ty + 17], fill=(255, 255, 255))
        draw.text((tx, ty), label, fill=color, font=font)


def _draw_text_block(draw: ImageDraw.ImageDraw, xy: tuple[float, float], text: str, font: ImageFont.ImageFont, fill=INK) -> None:
    draw.multiline_text(xy, text, font=font, fill=fill, spacing=3)


# --------------------------------------------------------------------------- public render API

def render_view(
    parts: list[dict[str, Any]],
    view: str = "iso",
    width: int = 900,
    height: int = 700,
    section: dict[str, Any] | None = None,
    explode: float = 0.0,
    grid: bool = False,
    wireframe: bool = False,
    supersample: int = 2,
    title: str | None = None,
    subtitle: str | None = None,
    footer: str | None = None,
    bounds: tuple[Sequence[float], Sequence[float]] | None = None,
    arrow: dict[str, Any] | None = None,
    background: tuple[int, int, int] = BACKGROUND,
    extra_lines: list[dict[str, Any]] | None = None,
) -> Image.Image:
    """Render one view and return a PIL RGB image."""
    prepared = _prepare_parts(parts, explode=explode)
    if bounds is None:
        mn = np.min([p["vertices"].min(axis=0) for p in prepared], axis=0)
        mx = np.max([p["vertices"].max(axis=0) for p in prepared], axis=0)
    else:
        mn, mx = np.asarray(bounds[0], dtype=float), np.asarray(bounds[1], dtype=float)
    ss = max(1, int(supersample))
    W, H = int(width), int(height)
    camera_hi = Camera(mn, mx, view=view, width=W * ss, height=H * ss)
    rgb, mask, _ = _combine_exact(prepared, camera_hi, section, double_sided=False)

    model_img = Image.fromarray(
        np.dstack([np.clip(rgb * 255, 0, 255).astype(np.uint8), np.where(mask, 255, 0).astype(np.uint8)]),
        mode="RGBA",
    ).resize((W, H), Image.LANCZOS)

    # Low-res camera for overlays (pixel coords match the final image).
    camera = Camera(mn, mx, view=view, width=W, height=H)
    base = Image.new("RGB", (W, H), background)
    draw = ImageDraw.Draw(base)
    if grid:
        _draw_grid(draw, camera, mn, mx)
    base.paste(model_img, (0, 0), model_img)
    draw = ImageDraw.Draw(base)

    # Section contour lines.
    if section is not None:
        axis = section["axis"]
        normal = {"x": [1.0, 0.0, 0.0], "y": [0.0, 1.0, 0.0], "z": [0.0, 0.0, 1.0]}[axis]
        axis_idx = {"x": 0, "y": 1, "z": 2}[axis]
        origin = [0.0, 0.0, 0.0]
        origin[axis_idx] = float(section["offset"])
        for part in prepared:
            try:
                path = part["source_mesh"].section(plane_origin=origin, plane_normal=normal)
            except Exception:
                path = None
            if path is None:
                continue
            try:
                loops = path.discrete
            except Exception:
                continue
            shift = part.get("source_shift")
            for loop in loops:
                pts = np.asarray(loop, dtype=float) + (shift if shift is not None else 0.0)
                px = camera.project(pts)
                draw.line([(float(a), float(b)) for a, b, _ in px], fill=CUT_LINE, width=2)

    if wireframe:
        _draw_wireframe(base, prepared, camera)
    if extra_lines:
        for line in extra_lines:
            pts = camera.project(np.asarray(line["points"], dtype=float))
            draw.line([(float(a), float(b)) for a, b, _ in pts], fill=line.get("color", CUT_LINE), width=int(line.get("width", 2)))
    if arrow:
        _draw_arrow(base, camera, arrow["origin"], arrow["vector"], arrow.get("label"), arrow.get("color", (214, 69, 69)))

    _draw_axis_triad(base, camera)

    if title:
        draw.rectangle([0, 0, W, 54], fill=(255, 255, 255))
        draw.text((18, 12), str(title), font=_font(20), fill=INK)
        if subtitle:
            tw = draw.textlength(str(title), font=_font(20))
            draw.text((18 + tw + 14, 16), str(subtitle), font=_font(13), fill=MUTED)
    if footer:
        fb = Image.new("RGBA", (W, 26), (255, 255, 255, 235))
        base.paste(fb, (0, H - 26), fb)
        draw = ImageDraw.Draw(base)
        draw.text((14, H - 21), str(footer), font=_font(12), fill=MUTED)
        _draw_axis_triad(base, camera)
    return base


def render_sheet(
    parts: list[dict[str, Any]],
    out_path: Path | str,
    views: Iterable[str] = DEFAULT_VIEWS,
    width: int = 860,
    height: int = 660,
    section: dict[str, Any] | None = None,
    explode: float = 0.0,
    grid: bool = False,
    wireframe: bool = False,
    title: str | None = None,
    subtitle: str | None = None,
    supersample: int = 2,
) -> str:
    """Render several views into one labelled sheet PNG."""
    views = list(views)
    if not views:
        raise ProjectError("Pick at least one view.")
    if section is not None:
        # Show the section and its opposite side, plus iso.
        default = ["iso", "front", "right", "top"]
    else:
        default = None
    cols = 1 if len(views) == 1 else (2 if len(views) <= 4 else 3)
    rows = math.ceil(len(views) / cols)
    header = _HEADER_H if title else 10
    footer = _FOOTER_H if subtitle else 10
    sheet = Image.new("RGB", (cols * width + (cols + 1) * 8, header + rows * (height + _LABEL_H) + footer + 8), (255, 255, 255))
    draw = ImageDraw.Draw(sheet)
    if title:
        draw.text((20, 12), str(title), font=_font(22), fill=INK)
        if subtitle:
            sub_font = _font(13)
            tw = draw.textlength(str(title), font=_font(22))
            draw.text((20 + tw + 16, 19), str(subtitle), font=sub_font, fill=MUTED)
    for i, view in enumerate(views):
        r, c = divmod(i, cols)
        x = 8 + c * (width + 8)
        y = header + r * (height + _LABEL_H)
        tile = render_view(
            parts, view=view, width=width, height=height, section=section, explode=explode,
            grid=grid, wireframe=wireframe, supersample=supersample,
        )
        sheet.paste(tile, (x, y + _LABEL_H))
        draw = ImageDraw.Draw(sheet)
        draw.text((x + 8, y + 6), VIEW_LABELS.get(view, view), font=_font(15), fill=MUTED)
        draw.rectangle([x, y + _LABEL_H, x + width - 1, y + _LABEL_H + height - 1], outline=(226, 229, 234))
    if subtitle:
        draw.text((20, sheet.height - 22), str(subtitle), font=_font(12), fill=MUTED)
    out = Path(out_path)
    out.parent.mkdir(parents=True, exist_ok=True)
    sheet.save(out, optimize=True)
    return str(out)


def _tint_parts(parts: list[dict[str, Any]], color: str) -> list[dict[str, Any]]:
    out = []
    for p in parts:
        q = dict(p)
        q["color"] = color
        q["face_colors"] = None
        out.append(q)
    return out


def render_compare(
    old_parts: list[dict[str, Any]],
    new_parts: list[dict[str, Any]],
    out_path: Path | str,
    views: Iterable[str] = ("iso", "front", "right"),
    width: int = 860,
    height: int = 660,
    title: str = "Version compare",
    subtitle: str | None = None,
    old_label: str = "old",
    new_label: str = "new",
) -> str:
    """Overlay two versions: red = old only, green = new only, olive = both."""
    views = list(views)
    all_verts = [np.asarray(p["mesh"].vertices) for p in old_parts + new_parts]
    mn = np.min([v.min(axis=0) for v in all_verts], axis=0)
    mx = np.max([v.max(axis=0) for v in all_verts], axis=0)
    old_t = _tint_parts(old_parts, "#e5484d")
    new_t = _tint_parts(new_parts, "#2f9e44")
    cols = 1 if len(views) == 1 else (2 if len(views) <= 4 else 3)
    rows = math.ceil(len(views) / cols)
    header = _HEADER_H
    footer = _FOOTER_H
    sheet = Image.new("RGB", (cols * width + (cols + 1) * 8, header + rows * (height + _LABEL_H) + footer + 8), (255, 255, 255))
    draw = ImageDraw.Draw(sheet)
    draw.text((20, 12), str(title), font=_font(22), fill=INK)
    if subtitle:
        tw = draw.textlength(str(title), font=_font(22))
        draw.text((20 + tw + 16, 19), str(subtitle), font=_font(13), fill=MUTED)
    ss = 2
    for i, view in enumerate(views):
        r, c = divmod(i, cols)
        x = 8 + c * (width + 8)
        y = header + r * (height + _LABEL_H)
        cam_hi = Camera(mn, mx, view=view, width=width * ss, height=height * ss)
        rgb_o, mask_o, _ = _combine_exact(_prepare_parts(old_t), cam_hi, None, False)
        rgb_n, mask_n, _ = _combine_exact(_prepare_parts(new_t), cam_hi, None, False)
        img_o = Image.fromarray(np.dstack([np.clip(rgb_o * 255, 0, 255).astype(np.uint8), np.where(mask_o, 150, 0).astype(np.uint8)]), "RGBA").resize((width, height), Image.LANCZOS)
        img_n = Image.fromarray(np.dstack([np.clip(rgb_n * 255, 0, 255).astype(np.uint8), np.where(mask_n, 160, 0).astype(np.uint8)]), "RGBA").resize((width, height), Image.LANCZOS)
        tile = Image.new("RGB", (width, height), BACKGROUND)
        tile.paste(img_o, (0, 0), img_o)
        tile.paste(img_n, (0, 0), img_n)
        sheet.paste(tile, (x, y + _LABEL_H))
        draw = ImageDraw.Draw(sheet)
        draw.text((x + 8, y + 6), VIEW_LABELS.get(view, view), font=_font(15), fill=MUTED)
        draw.rectangle([x, y + _LABEL_H, x + width - 1, y + _LABEL_H + height - 1], outline=(226, 229, 234))
    # Legend
    lx = 20
    ly = sheet.height - 24
    for color, label in (((229, 72, 77), old_label), ((47, 158, 68), new_label)):
        draw.rectangle([lx, ly + 1, lx + 14, ly + 15], fill=color)
        draw.text((lx + 20, ly), label, font=_font(13), fill=MUTED)
        lx += 30 + int(draw.textlength(label, font=_font(13)))
    out = Path(out_path)
    out.parent.mkdir(parents=True, exist_ok=True)
    sheet.save(out, optimize=True)
    return str(out)


def render_stress(
    part: dict[str, Any],
    stress_result: dict[str, Any],
    out_path: Path | str,
    view: str = "iso",
    width: int = 900,
    height: int = 760,
    title: str | None = None,
    subtitle: str | None = None,
) -> str:
    """Render one part with beam stress colours and a colour bar."""
    mesh = part["mesh"]
    verts = np.asarray(mesh.vertices, dtype=float)
    faces = np.asarray(mesh.faces, dtype=int)
    axis_idx = {"x": 0, "y": 1, "z": 2}[stress_result["axis"]]
    centroids = verts[faces].mean(axis=1)
    coords = centroids[:, axis_idx]
    slices = stress_result.get("slices", [])
    if not slices:
        raise ProjectError("Stress result has no slices to plot.")
    s_pos = np.array([s["position"] for s in slices])
    s_stress = np.array([s["stress_mpa"] for s in slices])
    s_coord = s_pos if not stress_result.get("flipped") else -s_pos
    order = np.argsort(s_coord)
    stress_on_faces = np.interp(coords, s_coord[order], s_stress[order])
    strength = float(stress_result.get("strength_mpa") or max(float(s_stress.max()), 1e-6))
    util = np.clip(stress_on_faces / strength, 0.0, 1.0)
    face_colors = np.array([utilization_rgb(u) for u in util])
    p = {"name": part.get("name", "part"), "mesh": mesh, "color": "#cccccc", "face_colors": face_colors}
    img = render_view([p], view=view, width=width, height=height - 62, grid=False, supersample=2)
    canvas = Image.new("RGB", (width, height), (255, 255, 255))
    canvas.paste(img, (0, 0))
    draw = ImageDraw.Draw(canvas)
    if title:
        draw.text((18, height - 54), str(title), font=_font(18), fill=INK)
    if subtitle:
        draw.text((18, height - 26), str(subtitle), font=_font(12), fill=MUTED)
    # Color bar on the right.
    bar_x, bar_y0, bar_y1, bar_w = width - 46, 70, height - 130, 16
    for i in range(int(bar_y1 - bar_y0)):
        u = 1.0 - i / max(1.0, (bar_y1 - bar_y0 - 1))
        c = tuple(int(v * 255) for v in utilization_rgb(u))
        draw.line([(bar_x, bar_y0 + i), (bar_x + bar_w, bar_y0 + i)], fill=c)
    draw.rectangle([bar_x, bar_y0, bar_x + bar_w, bar_y1], outline=(120, 128, 140))
    font = _font(11)
    for k in (0.0, 0.5, 1.0):
        yy = bar_y1 - k * (bar_y1 - bar_y0)
        draw.text((bar_x - 4, yy - 6), f"{strength * k:.0f}", font=font, fill=MUTED, anchor="ra")
    draw.text((bar_x - 28, bar_y0 - 22), "MPa", font=font, fill=MUTED)
    draw.text((bar_x - 38, bar_y1 + 6), "stress estimate", font=font, fill=MUTED)
    out = Path(out_path)
    out.parent.mkdir(parents=True, exist_ok=True)
    canvas.save(out, optimize=True)
    return str(out)


def render_try_scene(
    parts: list[dict[str, Any]],
    out_path: Path | str,
    title: str,
    subtitle: str,
    view: str = "iso",
    arrow: dict[str, Any] | None = None,
    extra_lines: list[dict[str, Any]] | None = None,
    grid: bool = True,
) -> str:
    img = render_view(
        parts, view=view, width=900, height=700, grid=grid, supersample=2,
        title=title, subtitle=None, footer=subtitle, arrow=arrow, extra_lines=extra_lines,
    )
    out = Path(out_path)
    out.parent.mkdir(parents=True, exist_ok=True)
    img.save(out, optimize=True)
    return str(out)


# --------------------------------------------------------------------------- view CLI parsing

def parse_views(text: str | None) -> list[str]:
    if not text:
        return list(DEFAULT_VIEWS)
    views = [v.strip() for v in str(text).split(",") if v.strip()]
    for v in views:
        if v not in VIEWS:
            raise ProjectError(f"Unknown view {v!r}. Choose from: {', '.join(VIEWS)}.")
    return views


def parse_section(text: str | None) -> dict[str, Any] | None:
    """Parse 'z=12', 'z=-3', 'x=10' or 'z=12,max' into a section dict."""
    if not text:
        return None
    s = str(text).strip().lower()
    keep = "min"
    if "," in s:
        s, k = s.split(",", 1)
        if k.strip() in ("min", "max"):
            keep = k.strip()
    if "=" not in s:
        raise ProjectError("Section must look like axis=value, e.g. z=12 or x=5,max.")
    axis, val = s.split("=", 1)
    axis = axis.strip()
    if axis not in ("x", "y", "z"):
        raise ProjectError("Section axis must be x, y or z.")
    try:
        offset = float(val)
    except ValueError as exc:
        raise ProjectError("Section value must be a number in mm.") from exc
    return {"axis": axis, "offset": offset, "keep": keep}
