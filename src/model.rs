//! Rhai model engine: run model.rhai, expose the geometry API, normalize parts.

use crate::mesh::{
    box_shape, cylinder_segments, cylinder_shape, extrude_polygon_shape, extrude_xz_shape,
    rounded_rect_extrude_shape, screw_boss_shape, screw_clearance_diameter as clearance_diameter,
    snap_hook_shape, sphere_shape, Shape, V3,
};
use crate::util::{err, palette_color, safe_name, Result};
use rhai::{Array, Dynamic, Engine, EvalAltResult, ImmutableString, Position, Scope};
use rhai::Map as RhaiMap;
use serde_json::{Map as JsonMap, Value};
use std::path::{Path, PathBuf};

const META_TAIL: &str = r#"
let __c3d_params = if is_def_var("params") { params } else { #{} };
let __c3d_colors = if is_def_var("colors") { colors } else { #{} };
#{ params: __c3d_params, colors: __c3d_colors }
"#;

fn rerr(msg: impl Into<String>) -> Box<EvalAltResult> {
    Box::new(EvalAltResult::ErrorRuntime(
        Dynamic::from(msg.into()),
        Position::NONE,
    ))
}

fn dyn_f64(v: &Dynamic) -> std::result::Result<f64, Box<EvalAltResult>> {
    if let Some(i) = v.clone().try_cast::<i64>() {
        return Ok(i as f64);
    }
    if let Some(f) = v.clone().try_cast::<f64>() {
        return Ok(f);
    }
    Err(rerr(format!(
        "Expected a number, got {}",
        v.type_name()
    )))
}

fn parse_points(v: &Dynamic) -> std::result::Result<Vec<(f64, f64)>, Box<EvalAltResult>> {
    let arr = v
        .clone()
        .try_cast::<Array>()
        .ok_or_else(|| rerr("Expected a list of [x, y] points."))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let pair = item
            .clone()
            .try_cast::<Array>()
            .ok_or_else(|| rerr("Each point must be [x, y]."))?;
        if pair.len() != 2 {
            return Err(rerr("Each point must have two numbers [x, y]."));
        }
        out.push((dyn_f64(&pair[0])?, dyn_f64(&pair[1])?));
    }
    Ok(out)
}

fn resolve_import_path(root: &Path, path: &str) -> PathBuf {
    let p = crate::project::expand_tilde(Path::new(path));
    if p.is_absolute() {
        p
    } else {
        root.join(p)
    }
}

fn do_rotate(
    shape: Shape,
    axis: V3,
    degrees: Dynamic,
) -> std::result::Result<Shape, Box<EvalAltResult>> {
    let deg = dyn_f64(&degrees)?;
    if !deg.is_finite() {
        return Err(rerr("Rotation angle must be finite."));
    }
    Ok(shape.rotated(axis, deg))
}

fn v3_array(v: V3) -> Array {
    vec![
        Dynamic::from(v.x),
        Dynamic::from(v.y),
        Dynamic::from(v.z),
    ]
}

fn build_engine(project: &Path) -> Engine {
    let mut engine = Engine::new();
    engine.on_print(|_| {});
    engine.on_debug(|_, _, _| {});
    engine.register_type_with_name::<Shape>("Shape");

    let root_stl = project.to_path_buf();
    engine.register_fn(
        "import_stl",
        move |path: ImmutableString| -> std::result::Result<Shape, Box<EvalAltResult>> {
            let p = resolve_import_path(&root_stl, &path.to_string());
            crate::import::import_stl_shape(&p).map_err(rerr)
        },
    );
    let root_3mf = project.to_path_buf();
    engine.register_fn(
        "import_3mf",
        move |path: ImmutableString| -> std::result::Result<Shape, Box<EvalAltResult>> {
            let p = resolve_import_path(&root_3mf, &path.to_string());
            crate::import::import_3mf_shape(&p).map_err(rerr)
        },
    );
    let root_parts = project.to_path_buf();
    engine.register_fn(
        "import_3mf_parts",
        move |path: ImmutableString| -> std::result::Result<RhaiMap, Box<EvalAltResult>> {
            let p = resolve_import_path(&root_parts, &path.to_string());
            let parts = crate::import::load_3mf_parts(&p).map_err(rerr)?;
            let mut m = RhaiMap::new();
            for part in parts {
                m.insert(part.name.as_str().into(), Dynamic::from(part.shape));
            }
            Ok(m)
        },
    );
    engine.register_fn(
        "scale",
        |s: Shape, factor: Dynamic| -> std::result::Result<Shape, Box<EvalAltResult>> {
            let f = dyn_f64(&factor)?;
            if !f.is_finite() || f == 0.0 {
                return Err(rerr("scale factor must be finite and nonzero."));
            }
            Ok(s.scaled(f, f, f))
        },
    );
    engine.register_fn(
        "scale",
        |s: Shape, x: Dynamic, y: Dynamic, z: Dynamic| -> std::result::Result<Shape, Box<EvalAltResult>> {
            let sx = dyn_f64(&x)?;
            let sy = dyn_f64(&y)?;
            let sz = dyn_f64(&z)?;
            if !sx.is_finite() || !sy.is_finite() || !sz.is_finite() {
                return Err(rerr("scale factors must be finite."));
            }
            if sx == 0.0 || sy == 0.0 || sz == 0.0 {
                return Err(rerr("scale factors must be nonzero."));
            }
            Ok(s.scaled(sx, sy, sz))
        },
    );
    engine.register_fn(
        "rotate",
        |s: Shape,
         axis: ImmutableString,
         degrees: Dynamic|
         -> std::result::Result<Shape, Box<EvalAltResult>> {
            let a = match axis.to_string().trim().to_ascii_lowercase().as_str() {
                "x" => V3::new(1.0, 0.0, 0.0),
                "y" => V3::new(0.0, 1.0, 0.0),
                "z" => V3::new(0.0, 0.0, 1.0),
                other => {
                    return Err(rerr(format!(
                        "rotate axis must be \"x\", \"y\" or \"z\", got {other:?}."
                    )))
                }
            };
            do_rotate(s, a, degrees)
        },
    );
    engine.register_fn(
        "rotate_x",
        |s: Shape, degrees: Dynamic| -> std::result::Result<Shape, Box<EvalAltResult>> {
            do_rotate(s, V3::new(1.0, 0.0, 0.0), degrees)
        },
    );
    engine.register_fn(
        "rotate_y",
        |s: Shape, degrees: Dynamic| -> std::result::Result<Shape, Box<EvalAltResult>> {
            do_rotate(s, V3::new(0.0, 1.0, 0.0), degrees)
        },
    );
    engine.register_fn(
        "rotate_z",
        |s: Shape, degrees: Dynamic| -> std::result::Result<Shape, Box<EvalAltResult>> {
            do_rotate(s, V3::new(0.0, 0.0, 1.0), degrees)
        },
    );
    engine.register_fn("bounds", |s: Shape| -> RhaiMap {
        let (mn, mx) = s.bounds();
        let mut m = RhaiMap::new();
        m.insert("min".into(), Dynamic::from(v3_array(mn)));
        m.insert("max".into(), Dynamic::from(v3_array(mx)));
        m.insert("size".into(), Dynamic::from(v3_array(mx - mn)));
        m
    });

    engine.register_fn(
        "box",
        |w: Dynamic, h: Dynamic, d: Dynamic| -> std::result::Result<Shape, Box<EvalAltResult>> {
            Ok(box_shape(dyn_f64(&w)?, dyn_f64(&h)?, dyn_f64(&d)?))
        },
    );
    engine.register_fn(
        "cylinder",
        |r: Dynamic, h: Dynamic| -> std::result::Result<Shape, Box<EvalAltResult>> {
            Ok(cylinder_shape(dyn_f64(&r)?, dyn_f64(&h)?))
        },
    );
    engine.register_fn(
        "sphere",
        |r: Dynamic| -> std::result::Result<Shape, Box<EvalAltResult>> {
            Ok(sphere_shape(dyn_f64(&r)?))
        },
    );
    engine.register_fn(
        "rounded_rect_extrude",
        |w: Dynamic, d: Dynamic, r: Dynamic, h: Dynamic| -> std::result::Result<Shape, Box<EvalAltResult>> {
            Ok(rounded_rect_extrude_shape(
                dyn_f64(&w)?,
                dyn_f64(&d)?,
                dyn_f64(&r)?,
                dyn_f64(&h)?,
            ))
        },
    );
    engine.register_fn(
        "extrude_polygon",
        |points: Dynamic, h: Dynamic| -> std::result::Result<Shape, Box<EvalAltResult>> {
            let pts = parse_points(&points)?;
            Ok(extrude_polygon_shape(&pts, dyn_f64(&h)?))
        },
    );
    engine.register_fn(
        "extrude_xz",
        |points: Dynamic, width: Dynamic| -> std::result::Result<Shape, Box<EvalAltResult>> {
            let pts = parse_points(&points)?;
            Ok(extrude_xz_shape(&pts, dyn_f64(&width)?))
        },
    );
    engine.register_fn(
        "translate",
        |s: Shape, x: Dynamic, y: Dynamic, z: Dynamic| -> std::result::Result<Shape, Box<EvalAltResult>> {
            Ok(s.translate(V3::new(dyn_f64(&x)?, dyn_f64(&y)?, dyn_f64(&z)?)))
        },
    );
    engine.register_fn("union", |a: Shape, b: Shape| -> Shape { a.union(&b) });
    engine.register_fn("cut", |a: Shape, b: Shape| -> Shape { a.subtract(&b) });
    engine.register_fn("intersect", |a: Shape, b: Shape| -> Shape { a.intersect(&b) });
    engine.register_fn("screw_clearance_diameter", |nominal: Dynamic| -> std::result::Result<f64, Box<EvalAltResult>> {
        let n = dyn_f64(&nominal)?;
        if n <= 0.0 {
            return Err(rerr("screw_clearance_diameter needs a positive nominal diameter."));
        }
        Ok(clearance_diameter(n))
    });
    let cut_hole = |part: Shape,
                    x: f64,
                    y: f64,
                    diameter: f64,
                    depth: f64|
     -> std::result::Result<Shape, Box<EvalAltResult>> {
        if !diameter.is_finite() || diameter <= 0.0 {
            return Err(rerr("Hole diameter must be positive."));
        }
        if !depth.is_finite() || depth < 0.0 {
            return Err(rerr("Hole depth must be 0 (through) or positive."));
        }
        if !x.is_finite() || !y.is_finite() {
            return Err(rerr("Hole position must be finite."));
        }
        let (mn, mx) = part.mesh().bounds();
        let span = mx.z - mn.z;
        if !span.is_finite() || span <= 1e-6 {
            return Err(rerr("Part has no height for a vertical hole."));
        }
        let (h, cz) = if depth == 0.0 {
            (span + 2.0, (mn.z + mx.z) / 2.0)
        } else {
            if depth > span + 1e-6 {
                return Err(rerr("Hole depth is deeper than the part."));
            }
            (depth + 1.0, mx.z - depth / 2.0 + 0.5)
        };
        let cutter = cylinder_segments(diameter / 2.0, h, 48).translate(V3::new(x, y, cz));
        Ok(part.subtract(&cutter))
    };
    engine.register_fn(
        "screw_hole",
        move |part: Shape, x: Dynamic, y: Dynamic, diameter: Dynamic, depth: Dynamic| {
            cut_hole(
                part,
                dyn_f64(&x)?,
                dyn_f64(&y)?,
                dyn_f64(&diameter)?,
                dyn_f64(&depth)?,
            )
        },
    );
    engine.register_fn(
        "heat_set_insert",
        move |part: Shape, x: Dynamic, y: Dynamic, diameter: Dynamic, depth: Dynamic| {
            let d = dyn_f64(&depth)?;
            if d <= 0.0 {
                return Err(rerr("heat_set_insert needs a positive depth."));
            }
            cut_hole(part, dyn_f64(&x)?, dyn_f64(&y)?, dyn_f64(&diameter)?, d)
        },
    );
    let make_boss = |outer: f64, bore: f64, height: f64| -> std::result::Result<Shape, Box<EvalAltResult>> {
        if !outer.is_finite() || !bore.is_finite() || !height.is_finite() {
            return Err(rerr("screw_boss dimensions must be finite."));
        }
        if outer <= 0.0 || height <= 0.0 {
            return Err(rerr("screw_boss outer diameter and height must be positive."));
        }
        if bore < 0.0 || bore >= outer {
            return Err(rerr("screw_boss bore must be >= 0 and smaller than the outer diameter."));
        }
        Ok(screw_boss_shape(outer, bore, height))
    };
    engine.register_fn(
        "screw_boss",
        move |outer: Dynamic, bore: Dynamic, height: Dynamic| -> std::result::Result<Shape, Box<EvalAltResult>> {
            make_boss(dyn_f64(&outer)?, dyn_f64(&bore)?, dyn_f64(&height)?)
        },
    );
    engine.register_fn(
        "screw_boss",
        move |part: Shape,
         x: Dynamic,
         y: Dynamic,
         outer: Dynamic,
         bore: Dynamic,
         height: Dynamic|
         -> std::result::Result<Shape, Box<EvalAltResult>> {
            let boss = make_boss(dyn_f64(&outer)?, dyn_f64(&bore)?, dyn_f64(&height)?)?
                .translate(V3::new(dyn_f64(&x)?, dyn_f64(&y)?, 0.0));
            Ok(part.union(&boss))
        },
    );
    let make_hook = |length: f64,
                     width: f64,
                     thickness: f64,
                     tooth: f64|
     -> std::result::Result<Shape, Box<EvalAltResult>> {
        if !length.is_finite() || !width.is_finite() || !thickness.is_finite() || !tooth.is_finite() {
            return Err(rerr("snap_hook dimensions must be finite."));
        }
        if length <= 0.0 || width <= 0.0 || thickness <= 0.0 {
            return Err(rerr("snap_hook length, width and thickness must be positive."));
        }
        if tooth < 0.0 {
            return Err(rerr("snap_hook tooth height must be >= 0."));
        }
        Ok(snap_hook_shape(length, width, thickness, tooth))
    };
    engine.register_fn(
        "snap_hook",
        move |length: Dynamic, width: Dynamic, thickness: Dynamic, tooth: Dynamic| {
            make_hook(
                dyn_f64(&length)?,
                dyn_f64(&width)?,
                dyn_f64(&thickness)?,
                dyn_f64(&tooth)?,
            )
        },
    );
    engine.register_fn(
        "snap_fit",
        move |length: Dynamic, width: Dynamic, thickness: Dynamic, tooth: Dynamic| {
            make_hook(
                dyn_f64(&length)?,
                dyn_f64(&width)?,
                dyn_f64(&thickness)?,
                dyn_f64(&tooth)?,
            )
        },
    );
    engine.register_fn("+", |a: Shape, b: Shape| -> Shape { a.union(&b) });
    engine.register_fn("-", |a: Shape, b: Shape| -> Shape { a.subtract(&b) });
    engine.register_fn("*", |a: Shape, b: Shape| -> Shape { a.intersect(&b) });
    engine
}

pub fn json_to_dynamic(v: &Value) -> Dynamic {
    match v {
        Value::Null => Dynamic::UNIT,
        Value::Bool(b) => Dynamic::from(*b),
        Value::Number(n) => Dynamic::from(n.as_f64().unwrap_or(0.0)),
        Value::String(s) => Dynamic::from(s.clone()),
        Value::Array(arr) => {
            let a: Array = arr.iter().map(json_to_dynamic).collect();
            Dynamic::from(a)
        }
        Value::Object(map) => {
            let mut m = RhaiMap::new();
            for (k, x) in map {
                m.insert(k.as_str().into(), json_to_dynamic(x));
            }
            Dynamic::from(m)
        }
    }
}

pub fn dynamic_to_json(v: &Dynamic) -> Value {
    if v.is_unit() {
        return Value::Null;
    }
    if let Some(b) = v.clone().try_cast::<bool>() {
        return Value::Bool(b);
    }
    if let Some(i) = v.clone().try_cast::<i64>() {
        return Value::from(i);
    }
    if let Some(f) = v.clone().try_cast::<f64>() {
        return crate::util::num(f);
    }
    if let Some(s) = v.clone().try_cast::<String>() {
        return Value::String(s);
    }
    if let Some(a) = v.clone().try_cast::<Array>() {
        return Value::Array(a.iter().map(dynamic_to_json).collect());
    }
    if let Some(m) = v.clone().try_cast::<RhaiMap>() {
        let mut out = JsonMap::new();
        for (k, x) in m.iter() {
            out.insert(k.to_string(), dynamic_to_json(x));
        }
        return Value::Object(out);
    }
    Value::String(v.to_string())
}

pub fn read_model_source(project: &Path) -> Result<String> {
    let model = project.join("model.rhai");
    if model.is_file() {
        return std::fs::read_to_string(&model)
            .map_err(|e| crate::util::ProjectError(format!("Cannot read {}: {e}", model.display())));
    }
    if project.join("model.py").is_file() {
        return err(format!(
            "This project has a model.py from the old Python version. This version of claude3d runs model.rhai (the Rhai language). Rewrite model.py as model.rhai, then build again."
        ));
    }
    err(format!(
        "Missing model.rhai in {}. Create it from `claude3d template`.",
        project.display()
    ))
}

struct CompiledModel {
    engine: Engine,
    ast: rhai::AST,
}

fn load_model(project: &Path) -> Result<(String, CompiledModel, JsonMap<String, Value>, JsonMap<String, Value>)> {
    let source = read_model_source(project)?;
    let engine = build_engine(project);
    let full_source = format!("{}\n{}", source, META_TAIL);
    let ast = engine
        .compile(full_source)
        .map_err(|e| crate::util::ProjectError(format!("model.rhai failed to load: {e}")))?;
    let mut scope = Scope::new();
    let meta: Dynamic = engine
        .eval_ast_with_scope(&mut scope, &ast)
        .map_err(|e| crate::util::ProjectError(format!("model.rhai failed to load: {e}")))?;
    let meta_map = meta
        .try_cast::<RhaiMap>()
        .ok_or_else(|| crate::util::ProjectError("model.rhai failed to load: bad model metadata".into()))?;
    let params_val = meta_map
        .get("params")
        .map(dynamic_to_json)
        .unwrap_or_else(|| Value::Object(JsonMap::new()));
    let colors_val = meta_map
        .get("colors")
        .map(dynamic_to_json)
        .unwrap_or_else(|| Value::Object(JsonMap::new()));
    let params = match params_val {
        Value::Object(m) => m,
        _ => return err("model.rhai: params must be a map of named values."),
    };
    let colors = match colors_val {
        Value::Object(m) => m,
        _ => return err("model.rhai: colors must be a map of part name -> hex color."),
    };
    Ok((source, CompiledModel { engine, ast }, params, colors))
}

pub fn model_defaults(project: &Path) -> Result<JsonMap<String, Value>> {
    let (_source, _model, params, _colors) = load_model(project)?;
    Ok(params)
}

pub struct ModelPart {
    pub key: String,
    pub shape: Shape,
    pub color: String,
}

pub struct Evaluation {
    pub params: Value,
    pub parts: Vec<ModelPart>,
}

fn as_shape(v: &Dynamic) -> Option<Shape> {
    v.clone().try_cast::<Shape>()
}

fn color_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.trim().is_empty() => Some(s.clone()),
        _ => None,
    }
}

fn normalize_parts(
    result: &Dynamic,
    model_colors: &JsonMap<String, Value>,
    state_colors: &JsonMap<String, Value>,
    fallback_name: &str,
) -> Result<Vec<ModelPart>> {
    let mut items: Vec<(String, Dynamic)> = Vec::new();
    if let Some(map) = result.clone().try_cast::<RhaiMap>() {
        for (k, v) in map.iter() {
            items.push((k.to_string(), v.clone()));
        }
    } else if let Some(arr) = result.clone().try_cast::<Array>() {
        for (i, v) in arr.iter().enumerate() {
            items.push((format!("part{}", i + 1), v.clone()));
        }
    } else {
        items.push((safe_name(fallback_name, "part"), result.clone()));
    }
    if items.is_empty() {
        return err("build(p) returned no parts. Return a Shape or a map of {name: Shape}.");
    }
    let mut parts: Vec<ModelPart> = Vec::new();
    for (idx, (name, value)) in items.into_iter().enumerate() {
        if name.trim().is_empty() {
            return err("Each part needs a non-empty string name.");
        }
        let mut shape_opt = as_shape(&value);
        let mut inline_color: Option<String> = None;
        if shape_opt.is_none() {
            if let Some(vmap) = value.clone().try_cast::<RhaiMap>() {
                if let Some(sv) = vmap.get("shape") {
                    shape_opt = as_shape(sv);
                    if let Some(cv) = vmap.get("color") {
                        inline_color = color_string(&dynamic_to_json(cv));
                    }
                }
            }
        }
        let Some(shape) = shape_opt else {
            return err(format!(
                "Part {name:?} is not a Shape. fn build(p) must return Shape values from box, cylinder, extrude_polygon, etc."
            ));
        };
        let key = safe_name(&name, &format!("part{}", idx + 1));
        if parts.iter().any(|p| p.key == key) {
            return err(format!("Duplicate part name {key:?}."));
        }
        let chosen = color_string(state_colors.get(&name).unwrap_or(&Value::Null))
            .or_else(|| color_string(state_colors.get(&key).unwrap_or(&Value::Null)))
            .or_else(|| color_string(model_colors.get(&name).unwrap_or(&Value::Null)))
            .or_else(|| color_string(model_colors.get(&key).unwrap_or(&Value::Null)))
            .or(inline_color)
            .unwrap_or_else(|| palette_color(idx));
        parts.push(ModelPart { key, shape, color: chosen });
    }
    Ok(parts)
}

pub fn evaluate_model(project: &Path, state: &Value, overrides: Option<&JsonMap<String, Value>>) -> Result<Evaluation> {
    let (_source, model, defaults, model_colors) = load_model(project)?;
    let mut merged = defaults.clone();
    if let Some(sp) = state.get("params").and_then(|v| v.as_object()) {
        for (k, v) in sp {
            merged.insert(k.clone(), v.clone());
        }
    }
    if let Some(ov) = overrides {
        for (k, v) in ov {
            merged.insert(k.clone(), v.clone());
        }
    }
    let has_build = model.ast.iter_functions().any(|f| f.name == "build");
    if !has_build {
        return err("model.rhai must define `fn build(p)` that returns a Shape or a map of part name -> Shape.");
    }
    let params_val = Value::Object(merged.clone());
    let args = json_to_dynamic(&params_val);
    let mut scope = Scope::new();
    let result: Dynamic = model
        .engine
        .call_fn(&mut scope, &model.ast, "build", (args,))
        .map_err(|e| crate::util::ProjectError(format!("build(p) failed: {e}")))?;
    let state_colors = state
        .get("colors")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let fallback = state.get("name").and_then(|v| v.as_str()).unwrap_or("part");
    let parts = normalize_parts(&result, &model_colors, &state_colors, fallback)?;
    Ok(Evaluation {
        params: params_val,
        parts,
    })
}
