"""Live 3D model viewer window.

A small Tkinter window that shows the current model with the software
renderer. It polls the project and re-renders after every build, parameter
change, restore or render. Tool actions start it automatically on a desktop
(skip it with CLAUDE3D_NO_VIEWER=1 or on headless machines).

Run by hand with:  claude3d viewer
"""

from __future__ import annotations

import json
import math
import os
import re
import subprocess
import sys
from pathlib import Path
from typing import Any

import numpy as np
from PIL import Image, ImageDraw

from . import render as render_mod
from .materials import PROCESSES
from .project import (
    BUILD_FILE,
    MODEL_FILE,
    OUT_DIR,
    VERSIONS_DIR,
    current_version,
    load_meshes,
    load_state,
    version_dir,
    version_meta,
)
from .util import ProjectError, fmt, fmt_size, now_iso

STATE_NAME = "viewer.json"
LOCK_NAME = "viewer.lock"
DEFAULT_VIEW = "iso"
POLL_MS = 450

_CHILDREN: dict[int, subprocess.Popen[Any]] = {}


# --------------------------------------------------------------------------- state file
def state_path(project: os.PathLike | str) -> Path:
    return Path(project) / OUT_DIR / STATE_NAME


def lock_path(project: os.PathLike | str) -> Path:
    return Path(project) / OUT_DIR / LOCK_NAME


def read_viewer_state(project: os.PathLike | str) -> dict[str, Any]:
    p = state_path(project)
    try:
        data = json.loads(p.read_text(encoding="utf-8"))
    except Exception:
        return {}
    return data if isinstance(data, dict) else {}


def write_viewer_state(project: os.PathLike | str, state: dict[str, Any]) -> None:
    p = state_path(project)
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_name(f"{p.name}.{os.getpid()}.tmp")
    tmp.write_text(json.dumps(state, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    os.replace(tmp, p)


# --------------------------------------------------------------------------- process / display checks
def viewer_disabled() -> bool:
    return os.environ.get("CLAUDE3D_NO_VIEWER", "").strip().lower() in ("1", "true", "yes", "on")


def has_display() -> bool:
    if os.name == "nt" or sys.platform == "darwin":
        return True
    if not sys.platform.startswith("linux"):
        return bool(os.environ.get("DISPLAY"))
    return bool(os.environ.get("DISPLAY"))


def _pid_alive(pid: int) -> bool:
    if not pid or pid <= 0:
        return False
    try:
        if os.name == "nt":
            import ctypes

            kernel32 = ctypes.windll.kernel32
            handle = kernel32.OpenProcess(0x1000, False, int(pid))
            if not handle:
                return False
            try:
                code = ctypes.c_ulong()
                ok = kernel32.GetExitCodeProcess(handle, ctypes.byref(code))
                return bool(ok) and code.value == 259
            finally:
                kernel32.CloseHandle(handle)
        os.kill(int(pid), 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    except OSError:
        return False


def _reap_children() -> None:
    for pid in list(_CHILDREN):
        proc = _CHILDREN[pid]
        if proc.poll() is not None:
            _CHILDREN.pop(pid, None)


def _viewer_pid_alive(pid: int) -> bool:
    _reap_children()
    proc = _CHILDREN.get(int(pid))
    if proc is not None:
        return proc.poll() is None
    return _pid_alive(pid)


# --------------------------------------------------------------------------- lock file
def _acquire_lock(path: Path) -> Any:
    path.parent.mkdir(parents=True, exist_ok=True)
    fh = open(path, "a+b")
    try:
        if os.name == "nt":
            import msvcrt

            if fh.tell() == 0:
                fh.write(b"\0")
                fh.flush()
            fh.seek(0)
            msvcrt.locking(fh.fileno(), msvcrt.LK_NBLCK, 1)
        else:
            import fcntl

            fcntl.flock(fh.fileno(), fcntl.LOCK_EX | fcntl.LOCK_NB)
        return fh
    except OSError:
        fh.close()
        return None


def _release_lock(fh: Any) -> None:
    try:
        if os.name == "nt":
            import msvcrt

            fh.seek(0)
            msvcrt.locking(fh.fileno(), msvcrt.LK_UNLCK, 1)
        else:
            import fcntl

            fcntl.flock(fh.fileno(), fcntl.LOCK_UN)
    except Exception:
        pass
    try:
        fh.close()
    except Exception:
        pass


def _lock_is_held(project: os.PathLike | str) -> bool:
    p = lock_path(project)
    if not p.exists():
        return False
    fh = _acquire_lock(p)
    if fh is None:
        return True
    _release_lock(fh)
    return False


# --------------------------------------------------------------------------- auto-launch
def viewer_command(project: os.PathLike | str, *, view: str | None = None,
                   wireframe: bool | None = None, grid: bool | None = None) -> list[str]:
    cmd = [sys.executable, "-m", "claude3d", "viewer", "-C", str(Path(project).expanduser().resolve())]
    if view:
        cmd += ["--view", str(view)]
    if wireframe is True:
        cmd.append("--wireframe")
    if grid is True:
        cmd.append("--grid")
    return cmd


def ensure_viewer(project: os.PathLike | str, *, view: str | None = None,
                  wireframe: bool | None = None, grid: bool | None = None) -> dict[str, Any]:
    """Start the live viewer for this project if it is not open already.

    Never raises: returns a small status dict instead. Does nothing when
    CLAUDE3D_NO_VIEWER is set or when no desktop display is available.
    """
    root = Path(project).expanduser().resolve()
    if viewer_disabled():
        return {"status": "disabled"}
    if not has_display():
        return {"status": "no-display"}
    if not root.is_dir():
        return {"status": "no-project"}
    state = read_viewer_state(root)
    try:
        pid = int(state.get("pid") or 0)
    except (TypeError, ValueError):
        pid = 0
    if pid and _viewer_pid_alive(pid):
        return {"status": "running", "pid": pid}
    if _lock_is_held(root):
        return {"status": "running", "pid": pid or None}

    cmd = viewer_command(root, view=view, wireframe=wireframe, grid=grid)
    try:
        kwargs: dict[str, Any] = {
            "stdin": subprocess.DEVNULL,
            "stdout": subprocess.DEVNULL,
            "stderr": subprocess.DEVNULL,
            "close_fds": True,
            "cwd": str(root),
        }
        if os.name == "nt":
            kwargs["creationflags"] = (
                getattr(subprocess, "DETACHED_PROCESS", 0)
                | getattr(subprocess, "CREATE_NEW_PROCESS_GROUP", 0)
            )
        else:
            kwargs["start_new_session"] = True
        proc = subprocess.Popen(cmd, **kwargs)
    except Exception as exc:
        return {"status": "failed", "error": str(exc)}
    _CHILDREN[proc.pid] = proc
    state.update({"pid": proc.pid, "project": str(root), "started": now_iso()})
    try:
        write_viewer_state(root, state)
    except Exception:
        pass
    return {"status": "started", "pid": proc.pid}


# --------------------------------------------------------------------------- geometry helpers
def direction_to_angles(direction: Any) -> tuple[float, float]:
    v = np.asarray(direction, dtype=float).reshape(3)
    n = float(np.linalg.norm(v))
    if n < 1e-12:
        raise ProjectError("View direction has zero length.")
    x, y, z = (v / n).tolist()
    return math.atan2(y, x), math.asin(max(-1.0, min(1.0, z)))


def angles_to_direction(azimuth: float, elevation: float) -> tuple[float, float, float]:
    ce = math.cos(elevation)
    return (ce * math.cos(azimuth), ce * math.sin(azimuth), math.sin(elevation))


def _clean_geometry(text: Any) -> str | None:
    if not isinstance(text, str):
        return None
    m = re.fullmatch(r"(\d+)x(\d+)([+-]\d+[+-]\d+)?", text.strip())
    if not m:
        return None
    w, h = int(m.group(1)), int(m.group(2))
    if not (320 <= w <= 10000 and 240 <= h <= 10000):
        return None
    pos = m.group(3)
    if pos:
        pm = re.fullmatch(r"([+-]\d+)([+-]\d+)", pos)
        if pm:
            x, y = int(pm.group(1)), int(pm.group(2))
            if x < -w + 80 or y < -40 or x > 12000 or y > 12000:
                return f"{w}x{h}"
            return f"{w}x{h}{pm.group(1)}{pm.group(2)}"
    return f"{w}x{h}"


def _stat_ns(path: Path) -> int:
    try:
        return path.stat().st_mtime_ns
    except OSError:
        return 0


def _fingerprint(root: Path) -> tuple[int, int, int]:
    """Changes when the project is built, restored or model.py is edited."""
    return (
        _stat_ns(root / BUILD_FILE),
        _stat_ns(root / MODEL_FILE),
        _stat_ns(root / VERSIONS_DIR),
    )


def _model_changed(root: Path, version: int) -> bool:
    try:
        model_m = (root / MODEL_FILE).stat().st_mtime_ns
        meta_m = (version_dir(root, version) / "meta.json").stat().st_mtime_ns
    except OSError:
        return False
    return model_m > meta_m + 1_000_000


# --------------------------------------------------------------------------- frame rendering
def _placeholder_image(width: int, height: int, title: str, message: str) -> Image.Image:
    img = Image.new("RGB", (width, height), render_mod.BACKGROUND)
    draw = ImageDraw.Draw(img)
    cx = width / 2.0
    cy = height / 2.0 - height * 0.07
    r = max(22.0, min(width, height) * 0.11)

    def corner(sx: int, sy: int, sz: int) -> tuple[float, float]:
        u = (sx - sy) * 0.866
        v = (sx + sy) * 0.5 - sz
        return (cx + u * r, cy + v * r * 0.82)

    for sx in (-1, 1):
        for sy in (-1, 1):
            for sz in (-1, 1):
                for axis in range(3):
                    if (sx, sy, sz)[axis] == -1:
                        a = [sx, sy, sz]
                        b = list(a)
                        b[axis] = 1
                        draw.line([corner(*a), corner(*b)], fill=(196, 204, 216), width=2)
    draw.ellipse([cx - r * 0.17, cy - r * 0.17, cx + r * 0.17, cy + r * 0.17], fill=(214, 221, 232))

    font_title = render_mod._font(max(15, min(28, int(width / 28))))
    font_msg = render_mod._font(max(10, min(15, int(width / 52))))
    ty = cy + r * 1.75
    tw = draw.textlength(title, font=font_title)
    draw.text((cx - tw / 2.0, ty), title, font=font_title, fill=render_mod.INK)
    msg = message if len(message) <= 110 else message[:107] + "..."
    tw2 = draw.textlength(msg, font=font_msg)
    draw.text((cx - tw2 / 2.0, ty + max(28, int(width / 30))), msg, font=font_msg, fill=render_mod.MUTED)
    return img


def render_live_frame(
    project: os.PathLike | str,
    *,
    width: int = 900,
    height: int = 640,
    view: str | tuple[float, float, float] = DEFAULT_VIEW,
    wireframe: bool = False,
    grid: bool = False,
    zoom: float = 1.0,
    supersample: int = 2,
) -> tuple[Image.Image, dict[str, Any]]:
    """Render one frame of the current model plus info for the window chrome."""
    root = Path(project).expanduser().resolve()
    w = max(64, int(width))
    h = max(64, int(height))
    state = load_state(root)
    name = str(state.get("name") or root.name)
    v = current_version(state)
    if v < 1:
        img = _placeholder_image(w, h, name, "No build yet. Run: claude3d build")
        return img, {"name": name, "version": 0, "parts": 0, "model_changed": False}

    parts = load_meshes(root, v)
    meta = version_meta(root, v)
    totals = meta.get("totals") or {}

    bounds: tuple[list[float], list[float]] | None = None
    z = max(0.2, min(8.0, float(zoom or 1.0)))
    if abs(z - 1.0) > 1e-3:
        mns = np.array([np.asarray(p["mesh"].bounds[0], dtype=float) for p in parts])
        mxs = np.array([np.asarray(p["mesh"].bounds[1], dtype=float) for p in parts])
        mn = mns.min(axis=0)
        mx = mxs.max(axis=0)
        center = (mn + mx) / 2.0
        half = (mx - mn) / 2.0 / z
        bounds = ((center - half).tolist(), (center + half).tolist())

    img = render_mod.render_view(
        parts,
        view=view,
        width=w,
        height=h,
        grid=bool(grid),
        wireframe=bool(wireframe),
        supersample=max(1, int(supersample)),
        bounds=bounds,
    )
    info = {
        "name": name,
        "version": v,
        "parts": len(parts),
        "bbox_mm": totals.get("bbox_mm"),
        "mass_g": totals.get("mass_g"),
        "material": state.get("material"),
        "process": state.get("process"),
        "model_changed": _model_changed(root, v),
    }
    return img, info


# --------------------------------------------------------------------------- Tk window
def _hex(rgb: tuple[int, int, int]) -> str:
    return "#%02x%02x%02x" % tuple(max(0, min(255, int(c))) for c in rgb[:3])


class ViewerApp:
    """Tkinter window that shows the model and re-renders when it changes."""

    def __init__(
        self,
        project: os.PathLike | str,
        *,
        view: str | None = None,
        wireframe: bool | None = None,
        grid: bool | None = None,
        saved: dict[str, Any] | None = None,
    ) -> None:
        import tkinter as tk
        from tkinter import font as tkfont

        self.root = Path(project).expanduser().resolve()
        self.saved = dict(saved if saved is not None else read_viewer_state(self.root))

        self.tk = tk.Tk()
        self.tk.title(f"claude3d viewer - {self.root.name}")
        self.tk.configure(bg="#ffffff")
        self.tk.protocol("WM_DELETE_WINDOW", self._on_close)
        self.tk.minsize(560, 440)

        geometry = _clean_geometry(self.saved.get("geometry"))
        if geometry:
            self.tk.geometry(geometry)
            base_geom = geometry
        else:
            sw, sh = self.tk.winfo_screenwidth(), self.tk.winfo_screenheight()
            w = min(1040, max(680, int(sw * 0.52)))
            h = min(760, max(500, int(sh * 0.70)))
            x = max(0, (sw - w) // 2)
            y = max(0, (sh - h) // 3)
            base_geom = f"{w}x{h}+{x}+{y}"
            self.tk.geometry(base_geom)
        self._geometry = base_geom

        base_font = tkfont.nametofont("TkDefaultFont")
        family = base_font.actual("family")
        size = abs(int(base_font.actual("size") or 10))
        self.font_brand = tkfont.Font(family=family, size=size + 1, weight="bold")
        self.font_btn = tkfont.Font(family=family, size=size)
        self.font_small = tkfont.Font(family=family, size=max(8, size - 1))

        # View state.
        saved_view = str(self.saved.get("view") or DEFAULT_VIEW)
        if view is not None and view in render_mod.VIEWS:
            self.view_name = view
        elif saved_view == "custom":
            self.view_name = "custom"
        elif saved_view in render_mod.VIEWS:
            self.view_name = saved_view
        else:
            self.view_name = DEFAULT_VIEW
        if self.view_name == "custom":
            try:
                self.az = float(self.saved.get("azimuth", 0.0))
                self.el = float(self.saved.get("elevation", 0.5))
            except (TypeError, ValueError):
                self.az, self.el = direction_to_angles(render_mod.VIEWS[DEFAULT_VIEW])
            self.el = max(-1.45, min(1.45, self.el))
        else:
            self.az, self.el = direction_to_angles(render_mod.VIEWS[self.view_name])
        try:
            self.zoom = max(0.35, min(5.0, float(self.saved.get("zoom", 1.0))))
        except (TypeError, ValueError):
            self.zoom = 1.0
        self.wireframe = bool(wireframe) if wireframe is not None else bool(self.saved.get("wireframe", False))
        self.grid = bool(grid) if grid is not None else bool(self.saved.get("grid", False))

        self.photo: Any = None
        self.info: dict[str, Any] = {}
        self._after_id: Any = None
        self._poll_id: Any = None
        self._fast = False
        self._closing = False
        self._last_fp: tuple[int, int, int] | None = None
        self._drag: tuple[int, int, float, float] | None = None
        self._last_size: tuple[int, int] = (0, 0)
        self.view_buttons: dict[str, Any] = {}

        self._build_ui()
        self._save_state(os.getpid(), self._geometry)

        self.tk.after(90, lambda: self._schedule(0, debounce=True))
        self.tk.after(POLL_MS, self._poll)

    # ------------------------------------------------------------------ UI
    def _build_ui(self) -> None:
        import tkinter as tk

        bg = _hex(render_mod.BACKGROUND)
        white = "#ffffff"
        ink = _hex(render_mod.INK)
        muted = _hex(render_mod.MUTED)

        top = tk.Frame(self.tk, bg=white)
        top.pack(side="top", fill="x")
        tk.Label(top, text="claude3d", font=self.font_brand, bg=white, fg=ink, padx=12, pady=6).pack(side="left")

        for name, label in (("iso", "Iso"), ("front", "Front"), ("right", "Right"), ("top", "Top")):
            btn = tk.Button(
                top, text=label, font=self.font_btn, relief="flat", bd=0, highlightthickness=0,
                padx=10, pady=4, bg=white, fg=muted, activebackground="#e8edf5", activeforeground=ink,
                cursor="hand2", command=lambda n=name: self.set_view(n),
            )
            btn.pack(side="left", padx=1, pady=6)
            self.view_buttons[name] = btn

        self.wire_var = tk.BooleanVar(value=self.wireframe)
        self.grid_var = tk.BooleanVar(value=self.grid)
        for label, var, key in (("Grid", self.grid_var, "grid"), ("Wireframe", self.wire_var, "wire")):
            cb = tk.Checkbutton(
                top, text=label, variable=var, font=self.font_btn, bg=white, fg=muted,
                activebackground=white, activeforeground=ink, highlightthickness=0, bd=0,
                selectcolor=white, cursor="hand2", command=lambda k=key: self._on_toggle(k),
            )
            cb.pack(side="right", padx=6, pady=6)

        tk.Button(
            top, text="Reset", font=self.font_btn, relief="flat", bd=0, highlightthickness=0,
            padx=10, pady=4, bg=white, fg=muted, activebackground="#e8edf5", activeforeground=ink,
            cursor="hand2", command=self.reset_view,
        ).pack(side="right", padx=1, pady=6)

        bottom = tk.Frame(self.tk, bg=white)
        bottom.pack(side="bottom", fill="x")
        self.status = tk.Label(
            bottom, text="Loading...", font=self.font_small, bg=white, fg=muted,
            anchor="w", padx=12, pady=5,
        )
        self.status.pack(side="left", fill="x", expand=True)
        tk.Label(
            bottom, text="Drag to rotate  ·  Scroll to zoom", font=self.font_small,
            bg=white, fg="#9aa3b2", padx=12, pady=5,
        ).pack(side="right")

        self.canvas = tk.Canvas(self.tk, bg=bg, highlightthickness=0, bd=0)
        self.canvas.pack(side="top", fill="both", expand=True)
        self._img_item = self.canvas.create_image(0, 0, anchor="nw")
        self.canvas.bind("<Configure>", self._on_configure)
        self.canvas.bind("<ButtonPress-1>", self._on_press)
        self.canvas.bind("<B1-Motion>", self._on_drag)
        self.canvas.bind("<ButtonRelease-1>", self._on_release)
        self.canvas.bind("<Double-Button-1>", lambda _e: self.reset_view())
        self.canvas.bind("<Button-4>", lambda _e: self._on_wheel(120))
        self.canvas.bind("<Button-5>", lambda _e: self._on_wheel(-120))
        self.canvas.bind("<MouseWheel>", lambda e: self._on_wheel(getattr(e, "delta", 0)))
        self._update_view_buttons()

    def _update_view_buttons(self) -> None:
        ink = _hex(render_mod.INK)
        muted = _hex(render_mod.MUTED)
        for name, btn in self.view_buttons.items():
            active = name == self.view_name
            btn.configure(bg="#dbe7fb" if active else "#ffffff", fg=ink if active else muted)

    def _on_toggle(self, key: str) -> None:
        if key == "wire":
            self.wireframe = bool(self.wire_var.get())
        else:
            self.grid = bool(self.grid_var.get())
        self._schedule(0, reset_fast=True)

    # ------------------------------------------------------------------ render scheduling
    def _schedule(self, delay: int = 0, *, fast: bool = False, debounce: bool = False,
                  reset_fast: bool = False) -> None:
        if self._closing:
            return
        if debounce or reset_fast:
            if self._after_id is not None:
                self.tk.after_cancel(self._after_id)
                self._after_id = None
        if reset_fast:
            self._fast = fast
        else:
            self._fast = self._fast or fast
        if self._after_id is None:
            self._after_id = self.tk.after(delay, self._do_render)

    def _do_render(self) -> None:
        self._after_id = None
        if self._closing:
            return
        from PIL import ImageTk

        w = int(self.canvas.winfo_width())
        h = int(self.canvas.winfo_height())
        if w <= 2 or h <= 2:
            self._after_id = self.tk.after(70, self._do_render)
            return
        w = max(160, w)
        h = max(120, h)
        fast = self._fast
        self._fast = False
        supersample = 1 if (fast or w * h > 1_600_000) else 2
        fp_before = _fingerprint(self.root)
        direction = angles_to_direction(self.az, self.el)
        try:
            img, info = render_live_frame(
                self.root, width=w, height=h, view=direction,
                wireframe=self.wireframe, grid=self.grid, zoom=self.zoom, supersample=supersample,
            )
        except Exception as exc:
            msg = str(exc).splitlines()[0] if str(exc) else type(exc).__name__
            img = _placeholder_image(w, h, "Render failed", msg)
            info = {"name": self.info.get("name") or self.root.name, "version": self.info.get("version") or 0}
        self._last_fp = fp_before
        self.info = info
        self.photo = ImageTk.PhotoImage(img)
        self.canvas.itemconfigure(self._img_item, image=self.photo)
        self.canvas.coords(self._img_item, (w - img.width) // 2, (h - img.height) // 2)
        self._update_chrome()

    def _update_chrome(self) -> None:
        info = self.info or {}
        name = str(info.get("name") or self.root.name)
        v = int(info.get("version") or 0)
        if v < 1:
            self.tk.title(f"claude3d viewer - {name}")
            self.status.configure(text="Waiting for the first build. Run: claude3d build")
            return
        self.tk.title(f"claude3d viewer - {name} - v{v}")
        bits = [name, f"v{v}"]
        bbox = info.get("bbox_mm")
        if bbox and len(bbox) == 3:
            bits.append(f"{fmt_size(bbox)} mm")
        if info.get("mass_g") is not None:
            bits.append(f"{fmt(info['mass_g'], 1)} g")
        if info.get("material"):
            bits.append(str(info["material"]))
        if info.get("parts") and int(info["parts"]) > 1:
            bits.append(f"{int(info['parts'])} parts")
        if info.get("model_changed"):
            bits.append("model.py changed, run claude3d build")
        self.status.configure(text="  ·  ".join(bits))

    # ------------------------------------------------------------------ events
    def _on_configure(self, event: Any) -> None:
        if self._closing:
            return
        w, h = int(event.width), int(event.height)
        if w <= 2 or h <= 2:
            return
        if abs(w - self._last_size[0]) <= 3 and abs(h - self._last_size[1]) <= 3:
            return
        self._last_size = (w, h)
        self._schedule(140, debounce=True, reset_fast=True)

    def _on_press(self, event: Any) -> None:
        self._drag = (int(event.x), int(event.y), self.az, self.el)
        self.canvas.configure(cursor="fleur")

    def _on_drag(self, event: Any) -> None:
        if self._drag is None:
            return
        x0, y0, az0, el0 = self._drag
        self.az = az0 - (int(event.x) - x0) * 0.012
        self.el = max(-1.45, min(1.45, el0 + (int(event.y) - y0) * 0.012))
        self.view_name = "custom"
        self._update_view_buttons()
        self._schedule(15, fast=True)

    def _on_release(self, _event: Any) -> None:
        if self._drag is None:
            return
        self._drag = None
        self.canvas.configure(cursor="")
        self._schedule(0, reset_fast=True)

    def _on_wheel(self, delta: int) -> None:
        if not delta:
            return
        factor = 1.1 if delta > 0 else 1.0 / 1.1
        self.zoom = max(0.35, min(5.0, self.zoom * factor))
        self._schedule(10, reset_fast=True)

    def set_view(self, name: str) -> None:
        if name not in render_mod.VIEWS:
            return
        self.view_name = name
        self.az, self.el = direction_to_angles(render_mod.VIEWS[name])
        self.zoom = 1.0
        self._update_view_buttons()
        self._schedule(0, reset_fast=True)

    def reset_view(self) -> None:
        self.zoom = 1.0
        self.set_view(DEFAULT_VIEW)

    # ------------------------------------------------------------------ polling
    def _poll(self) -> None:
        if self._closing:
            return
        try:
            fp = _fingerprint(self.root)
            if self._last_fp is None:
                self._last_fp = fp
            elif fp != self._last_fp:
                self._schedule(0)
        except Exception:
            pass
        self._poll_id = self.tk.after(POLL_MS, self._poll)

    # ------------------------------------------------------------------ persistence / close
    def _save_state(self, pid: int, geometry: str | None) -> None:
        try:
            state = read_viewer_state(self.root)
            geom = _clean_geometry(geometry) or state.get("geometry")
            state.update({
                "pid": int(pid),
                "project": str(self.root),
                "geometry": geom,
                "view": self.view_name,
                "azimuth": round(float(self.az), 5),
                "elevation": round(float(self.el), 5),
                "wireframe": bool(self.wireframe),
                "grid": bool(self.grid),
                "zoom": round(float(self.zoom), 3),
            })
            if pid:
                state["started"] = now_iso()
            write_viewer_state(self.root, state)
        except Exception:
            pass

    def _on_close(self) -> None:
        if self._closing:
            return
        self._closing = True
        try:
            self._save_state(0, self.tk.geometry())
        except Exception:
            pass
        try:
            self.tk.destroy()
        except Exception:
            pass


def run_viewer(project: os.PathLike | str, *, view: str | None = None,
               wireframe: bool | None = None, grid: bool | None = None) -> int:
    """Open the live viewer window and block until it is closed."""
    root = Path(project).expanduser().resolve()
    if not root.is_dir():
        raise ProjectError(f"Project folder not found: {root}")
    if view is not None and view not in render_mod.VIEWS:
        raise ProjectError(f"Unknown view {view!r}. Choose one of: {', '.join(render_mod.VIEWS)}.")
    lock = _acquire_lock(lock_path(root))
    if lock is None:
        return 0  # Another viewer window is already open for this project.
    try:
        try:
            import tkinter  # noqa: F401
        except Exception as exc:
            raise ProjectError("Tkinter is not available, so the viewer window cannot open.") from exc
        try:
            app = ViewerApp(root, view=view, wireframe=wireframe, grid=grid)
        except Exception as exc:
            raise ProjectError(
                f"Cannot open the viewer window: {exc}. On a headless machine set CLAUDE3D_NO_VIEWER=1."
            ) from exc
        app.tk.mainloop()
        return 0
    finally:
        _release_lock(lock)
