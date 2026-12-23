//! Small shared helpers: errors, JSON I/O, value parsing, colors, directions, formatting.

use serde_json::{Map, Value};
use std::fmt;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone)]
pub struct ProjectError(pub String);

impl fmt::Display for ProjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for ProjectError {}

pub type Result<T> = std::result::Result<T, ProjectError>;

pub fn err<T>(msg: impl Into<String>) -> Result<T> {
    Err(ProjectError(msg.into()))
}

/// Convert any displayable error into a user-facing project error with context.
pub fn ctx<T, E: fmt::Display>(res: std::result::Result<T, E>, what: &str) -> Result<T> {
    res.map_err(|e| ProjectError(format!("{what}: {e}")))
}

// --------------------------------------------------------------------------- time / json

pub fn now_iso() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    if mo <= 2 {
        y += 1;
    }
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

pub fn read_json(path: &Path, default: Option<Value>) -> Result<Value> {
    if !path.is_file() {
        return match default {
            Some(v) => Ok(v),
            None => err(format!("Missing file: {}", path.display())),
        };
    }
    let text = ctx(fs::read_to_string(path), &format!("Cannot read {}", path.display()))?;
    serde_json::from_str(&text)
        .map_err(|e| ProjectError(format!("Invalid JSON in {}: {e}", path.display())))
}

pub fn write_json(path: &Path, data: &Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        ctx(fs::create_dir_all(parent), "Cannot create folder")?;
    }
    let mut text = serde_json::to_string_pretty(data)
        .map_err(|e| ProjectError(format!("Cannot encode JSON: {e}")))?;
    text.push('\n');
    ctx(fs::write(path, text), &format!("Cannot write {}", path.display()))
}

/// Pretty JSON text with a trailing newline (for stdout and MCP payloads).
pub fn pretty(data: &Value) -> String {
    serde_json::to_string_pretty(data).unwrap_or_else(|_| "null".to_string())
}

// --------------------------------------------------------------------------- value parsing

/// Turn "30", "true", "[1,2]" or "plain text" into a JSON value.
pub fn parse_value(text: &str) -> Value {
    let t = text.trim();
    if t.is_empty() {
        return Value::String(String::new());
    }
    match serde_json::from_str::<Value>(t) {
        Ok(v) => match &v {
            Value::Number(_) | Value::Bool(_) | Value::Array(_) | Value::Object(_) => v,
            Value::String(_) if t.starts_with('"') => v,
            _ => Value::String(t.to_string()),
        },
        Err(_) => Value::String(t.to_string()),
    }
}

pub fn parse_assignments(items: &[String]) -> Result<Map<String, Value>> {
    let mut out = Map::new();
    for item in items {
        let Some((key, value)) = item.split_once('=') else {
            return err(format!("Expected key=value, got {item:?}"));
        };
        let key = key.trim();
        if key.is_empty() {
            return err(format!("Missing parameter name in {item:?}"));
        }
        out.insert(key.to_string(), parse_value(value));
    }
    Ok(out)
}

pub fn safe_name(name: &str, fallback: &str) -> String {
    let mut s = String::new();
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            s.push(ch);
        } else {
            s.push('_');
        }
    }
    // Collapse runs of underscores like the original regex [^A-Za-z0-9._-]+ -> "_".
    let mut collapsed = String::new();
    let mut prev_us = false;
    for ch in s.chars() {
        if ch == '_' {
            if prev_us {
                continue;
            }
            prev_us = true;
        } else {
            prev_us = false;
        }
        collapsed.push(ch);
    }
    let trimmed = collapsed.trim_matches(|c| c == '.' || c == '_' || c == '-');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

// --------------------------------------------------------------------------- colors

const PALETTE: [&str; 8] = [
    "#4f8ef7", "#f97316", "#22c55e", "#a855f7", "#eab308", "#ef4444", "#14b8a6", "#ec4899",
];

pub fn palette_color(index: usize) -> String {
    PALETTE[index % PALETTE.len()].to_string()
}

pub fn hex_to_rgb_str(value: &str, default: &str) -> [f64; 3] {
    let s = value.trim().trim_start_matches('#');
    let expanded: String;
    let s = if s.len() == 3 {
        expanded = s.chars().flat_map(|c| [c, c]).collect();
        &expanded
    } else {
        s
    };
    let s = if s.len() == 8 { &s[..6] } else { s };
    if s.len() != 6 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        if value.trim().is_empty() || value == default {
            return [138.0 / 255.0, 148.0 / 255.0, 166.0 / 255.0];
        }
        return hex_to_rgb_str(default, "#8a94a6");
    }
    let parse = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).unwrap_or(0) as f64 / 255.0;
    [parse(0), parse(2), parse(4)]
}

pub fn hex_to_rgb(value: &Value, default: &str) -> [f64; 3] {
    match value {
        Value::Array(arr) if arr.len() >= 3 => {
            let mut vals = [0.0; 3];
            for i in 0..3 {
                vals[i] = arr[i].as_f64().unwrap_or(0.0);
            }
            if vals.iter().cloned().fold(f64::MIN, f64::max) > 1.0 {
                for v in &mut vals {
                    *v /= 255.0;
                }
            }
            vals
        }
        Value::String(s) if !s.trim().is_empty() => hex_to_rgb_str(s, default),
        _ => hex_to_rgb_str(default, "#8a94a6"),
    }
}

pub fn rgb_to_hex(rgb: [f64; 3]) -> String {
    let c = |v: f64| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    format!("#{:02x}{:02x}{:02x}", c(rgb[0]), c(rgb[1]), c(rgb[2]))
}

// --------------------------------------------------------------------------- directions / loads

fn axis_vector(name: &str) -> Option<[f64; 3]> {
    Some(match name {
        "+x" | "x" | "right" => [1.0, 0.0, 0.0],
        "-x" | "left" => [-1.0, 0.0, 0.0],
        "+y" | "y" | "back" => [0.0, 1.0, 0.0],
        "-y" | "front" => [0.0, -1.0, 0.0],
        "+z" | "z" | "up" => [0.0, 0.0, 1.0],
        "-z" | "down" => [0.0, 0.0, -1.0],
        _ => return None,
    })
}

/// Parse '+x', '-y', 'x,y,z' or [x, y, z] into a float vector (not normalized).
pub fn parse_vector(value: &Value) -> Result<[f64; 3]> {
    match value {
        Value::Array(arr) => {
            if arr.len() != 3 {
                return err(format!("Direction must have 3 numbers, got {value}."));
            }
            let mut out = [0.0; 3];
            for (i, v) in arr.iter().enumerate() {
                out[i] = v
                    .as_f64()
                    .ok_or_else(|| ProjectError(format!("Cannot read direction {value}.")))?;
            }
            Ok(out)
        }
        Value::String(text) => {
            let s = text.trim().to_lowercase();
            if let Some(v) = axis_vector(&s) {
                return Ok(v);
            }
            let cleaned = s.replace(['(', ')'], "");
            let parts: Vec<&str> = cleaned.split(',').collect();
            if parts.len() == 3 {
                let mut out = [0.0; 3];
                let mut ok = true;
                for (i, p) in parts.iter().enumerate() {
                    match p.trim().parse::<f64>() {
                        Ok(v) => out[i] = v,
                        Err(_) => {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok {
                    return Ok(out);
                }
            }
            err(format!(
                "Cannot read direction {text:?}. Use +x, -x, +y, -y, +z, -z, or 'x,y,z'."
            ))
        }
        _ => err(format!("Cannot read direction {value}.")),
    }
}

pub fn parse_vector_text(text: &str) -> Result<[f64; 3]> {
    parse_vector(&Value::String(text.to_string()))
}

pub fn unit(v: [f64; 3], what: &str) -> Result<[f64; 3]> {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if n < 1e-12 {
        return err(format!("The {what} has zero length."));
    }
    Ok([v[0] / n, v[1] / n, v[2] / n])
}

/// Split a leading number from an optional unit suffix. Returns (value, unit lowercase).
fn split_number_unit(text: &str) -> Option<(f64, String)> {
    let s: String = text.trim().to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        i += 1;
    }
    let mut digits = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
        digits += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return None;
    }
    let num = s[..i].parse::<f64>().ok()?;
    let unit = s[i..].to_string();
    if !unit.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    Some((num, unit))
}

/// Parse '20N', '20', '2kg', '450g' into newtons.
pub fn parse_force(value: &Value) -> Result<f64> {
    match value {
        Value::Number(n) => n.as_f64().ok_or_else(|| ProjectError("Cannot read load.".into())),
        Value::String(text) => {
            let Some((val, unit)) = split_number_unit(text) else {
                return err(format!(
                    "Cannot read load {text:?}. Use e.g. '20N', '2kg' or '450g'."
                ));
            };
            let factor = match unit.as_str() {
                "" | "n" => 1.0,
                "kn" => 1000.0,
                "kg" | "kgf" => 9.80665,
                "g" => 0.00980665,
                "lb" => 4.44822,
                _ => return err(format!("Cannot read load {text:?}. Use e.g. '20N', '2kg' or '450g'.")),
            };
            Ok(val * factor)
        }
        _ => err(format!(
            "Cannot read load {value}. Use e.g. '20N', '2kg' or '450g'."
        )),
    }
}

/// Parse a test load into kilograms (mass-equivalent). Bare numbers mean kg.
pub fn parse_load_kg(value: &Value) -> Result<f64> {
    match value {
        Value::Number(n) => n.as_f64().ok_or_else(|| ProjectError("Cannot read test load.".into())),
        Value::String(text) => {
            let Some((val, unit)) = split_number_unit(text) else {
                return err(format!(
                    "Cannot read test load {text:?}. Use e.g. '0.45kg' or '5N'."
                ));
            };
            Ok(match unit.as_str() {
                "" | "kg" => val,
                "g" => val / 1000.0,
                "n" => val / 9.80665,
                "kn" => val * 1000.0 / 9.80665,
                "lb" => val * 0.45359237,
                _ => return err(format!("Cannot read test load {text:?}. Use e.g. '0.45kg' or '5N'.")),
            })
        }
        _ => err(format!(
            "Cannot read test load {value}. Use e.g. '0.45kg' or '5N'."
        )),
    }
}

// --------------------------------------------------------------------------- formatting

pub fn fmt(value: f64, nd: usize) -> String {
    if !value.is_finite() {
        return "n/a".to_string();
    }
    if value.abs() >= 1000.0 {
        let rounded = value.round() as i64;
        return group_thousands(rounded);
    }
    let mut s = format!("{:.*}", nd, value);
    if nd > 0 && s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" || s.is_empty() {
        "0".to_string()
    } else {
        s
    }
}

pub fn group_thousands(n: i64) -> String {
    let neg = n < 0;
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    if neg {
        format!("-{out}")
    } else {
        out
    }
}

pub fn fmt_size(sizes: &[f64]) -> String {
    sizes
        .iter()
        .map(|v| fmt(*v, 1))
        .collect::<Vec<_>>()
        .join(" x ")
}

pub fn fmt_value(value: &Value, nd: usize) -> String {
    match value {
        Value::Bool(b) => if *b { "yes" } else { "no" }.to_string(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if n.is_i64() || n.is_u64() {
                    return i.to_string();
                }
            }
            fmt(n.as_f64().unwrap_or(0.0), nd)
        }
        Value::Null => "None".to_string(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub fn pct(value: f64, nd: usize) -> String {
    format!("{:.*}%", nd, value)
}

pub fn clamp(v: f64, lo: f64, hi: f64) -> f64 {
    v.max(lo).min(hi)
}

pub fn round_to(value: f64, nd: i32) -> f64 {
    let factor = 10f64.powi(nd);
    (value * factor).round() / factor
}

/// Read a numeric value from JSON (int or float).
pub fn json_f64(value: Option<&Value>, default: f64) -> f64 {
    match value {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(default),
        _ => default,
    }
}

pub fn num(v: f64) -> Value {
    serde_json::Number::from_f64(v)
        .map(Value::Number)
        .unwrap_or(Value::Null)
}

pub fn round_val(v: f64, nd: i32) -> Value {
    num(round_to(v, nd))
}

pub fn vec3_json(v: [f64; 3]) -> Value {
    Value::Array(vec![num(v[0]), num(v[1]), num(v[2])])
}

pub fn vec3_round_json(v: [f64; 3], nd: i32) -> Value {
    Value::Array(vec![round_val(v[0], nd), round_val(v[1], nd), round_val(v[2], nd)])
}

pub fn arr_f64(value: Option<&Value>) -> Option<Vec<f64>> {
    let arr = value?.as_array()?;
    let mut out = Vec::with_capacity(arr.len());
    for v in arr {
        out.push(v.as_f64()?);
    }
    Some(out)
}

pub fn str_field<'a>(v: &'a Value, key: &str, default: &'a str) -> &'a str {
    v.get(key).and_then(|x| x.as_str()).unwrap_or(default)
}

pub fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

pub fn xml_attr(text: &str) -> String {
    xml_escape(text).replace('"', "&quot;")
}

pub fn num4(v: f64) -> String {
    let s = format!("{:.4}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" {
        "0".to_string()
    } else {
        s.to_string()
    }
}

/// Relative path if under root, else the full path.
pub fn rel_to(root: &Path, path: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(rel) => rel.to_string_lossy().replace('\\', "/"),
        Err(_) => path.to_string_lossy().into_owned(),
    }
}
