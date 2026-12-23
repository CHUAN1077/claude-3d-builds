//! Generate BUILD.md: parts, print plan, shopping list, steps, checks and limits.

use crate::materials::{process_label, resolve_material};
use crate::project::{
    current_meta, current_version, load_state, print_estimate_for_state, test_is_stale, OUT_DIR,
};
use crate::util::{err, fmt, json_f64, now_iso, rel_to, Result};
use serde_json::{Map, Value};
use std::path::Path;

fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        Value::Null => "None".into(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else {
                n.to_string()
            }
        }
        other => other.to_string(),
    }
}

fn list_lines(items: &[Value], numbered: bool) -> Vec<String> {
    let mut lines = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let prefix = if numbered {
            format!("{}.", i + 1)
        } else {
            "-".to_string()
        };
        let text = match item {
            Value::Object(obj) => {
                if let Some(it) = obj.get("item") {
                    let mut text = py_str(it);
                    let qty = obj.get("qty").or_else(|| obj.get("quantity"));
                    let qty_ok = qty.map(|q| !q.is_null() && py_str(q) != "0").unwrap_or(false);
                    if qty_ok {
                        text = format!("{} x {}", py_str(qty.unwrap()), text);
                    }
                    if let Some(note) = obj.get("note") {
                        if !note.is_null() {
                            text = format!("{text} ({})", py_str(note));
                        }
                    }
                    text
                } else if let Some(step) = obj.get("step") {
                    py_str(step)
                } else {
                    obj.iter()
                        .map(|(k, v)| format!("{k}: {}", py_str(v)))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            }
            other => py_str(other),
        };
        lines.push(format!("{prefix} {text}"));
    }
    lines
}

fn dedup_files(dir: &Path, root: &Path, out: &mut Vec<String>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        if p.is_dir() {
            dedup_files(&p, root, out);
        } else if p.is_file() {
            let ext = p
                .extension()
                .and_then(|x| x.to_str())
                .unwrap_or("")
                .to_lowercase();
            if matches!(ext.as_str(), "stl" | "3mf" | "step" | "svg" | "dxf" | "pdf" | "png") {
                out.push(rel_to(root, &p));
            }
        }
    }
}

pub fn render_plan(project: &Path) -> Result<String> {
    let root = project;
    let state = load_state(root)?;
    let v = current_version(&state);
    let mat_name = state.get("material").and_then(|v| v.as_str()).unwrap_or("PLA");
    let mat_overrides = state.get("material_properties").and_then(|v| v.as_object());
    let material = resolve_material(mat_name, mat_overrides)?;
    let printer = state
        .get("printer")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let printing = state
        .get("print")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    let process = state.get("process").and_then(|v| v.as_str()).unwrap_or("general");
    let name = state.get("name").and_then(|v| v.as_str()).unwrap_or("unnamed");
    let mut lines: Vec<String> = Vec::new();
    lines.push(format!("# Build plan: {name}"));
    lines.push(String::new());
    lines.push(format!(
        "Version v{v} | Process: {} | Material: {} | Generated {}",
        process_label(process),
        material.name,
        now_iso()
    ));
    lines.push(String::new());
    if let Some(desc) = state.get("description").and_then(|v| v.as_str()) {
        if !desc.is_empty() {
            lines.push(desc.trim().to_string());
            lines.push(String::new());
        }
    }
    if v < 1 {
        lines.push("No build exists yet. Run `claude3d build` first.".to_string());
        return Ok(lines.join("\n") + "\n");
    }
    let meta = current_meta(root, Some(&state))?;
    let totals = meta.get("totals").cloned().unwrap_or(Value::Object(Map::new()));
    let estimate = print_estimate_for_state(&state, &totals)?;
    let parts = meta.get("parts").and_then(|v| v.as_array()).cloned().unwrap_or_default();

    lines.push("## Parts".into());
    lines.push(String::new());
    lines.push("| Part | Size X x Y x Z (mm) | Volume (cm^3) | Solid mass (g) | Color |".into());
    lines.push("|---|---|---|---|---|".into());
    for p in &parts {
        let size = p.get("bbox_mm").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let s = |i: usize| size.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0);
        let vol = json_f64(p.get("volume_mm3"), 0.0) / 1000.0;
        let mass = json_f64(p.get("mass_g"), 0.0);
        let color = p.get("color").and_then(|v| v.as_str()).unwrap_or("");
        let pname = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
        lines.push(format!(
            "| {pname} | {} x {} x {} | {} | {} | `{color}` |",
            fmt(s(0), 1),
            fmt(s(1), 1),
            fmt(s(2), 1),
            fmt(vol, 1),
            fmt(mass, 1)
        ));
    }
    lines.push(String::new());
    let tb = totals.get("bbox_mm").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let tbb = |i: usize| tb.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0);
    lines.push(format!(
        "Total solid volume {} cm^3, solid mass {} g, overall size {} x {} x {} mm.",
        fmt(json_f64(totals.get("volume_mm3"), 0.0) / 1000.0, 1),
        fmt(json_f64(totals.get("mass_g"), 0.0), 1),
        fmt(tbb(0), 1),
        fmt(tbb(1), 1),
        fmt(tbb(2), 1)
    ));
    lines.push(String::new());

    lines.push("## Print / making plan".into());
    lines.push(String::new());
    if process == "fdm" || process == "sla" {
        let bed = printer.get("bed_mm").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let b = |i: usize| bed.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0);
        let pname = printer.get("name").and_then(|v| v.as_str()).unwrap_or("generic");
        let nozzle = json_f64(printer.get("nozzle_mm"), 0.4);
        lines.push(format!(
            "- Printer: {pname} with a {} x {} x {} mm bed and a {} mm nozzle.",
            fmt(b(0), 0),
            fmt(b(1), 0),
            fmt(b(2), 0),
            fmt(nozzle, 2)
        ));
        lines.push(format!("- Material: {} - {}", material.name, material.note));
        let walls = printing.get("walls").cloned().unwrap_or(Value::from(3));
        let infill = printing.get("infill_pct").cloned().unwrap_or(Value::from(20));
        let supports = printing
            .get("supports")
            .and_then(|v| v.as_str())
            .unwrap_or("auto");
        lines.push(format!(
            "- Walls: {} | Infill: {}% | Supports: {supports}",
            py_str(&walls),
            fmt(json_f64(Some(&infill), 20.0), 0)
        ));
        if let Some(o) = printing.get("orientation").and_then(|v| v.as_str()) {
            if !o.is_empty() {
                lines.push(format!("- Orientation: {o}"));
            }
        }
        lines.push(format!(
            "- Rough estimate: {} g of filament ({} m), about {} min. The estimate ignores supports, purge and travel.",
            fmt(json_f64(estimate.get("mass_g"), 0.0), 1),
            fmt(json_f64(estimate.get("filament_m"), 0.0), 2),
            fmt(json_f64(estimate.get("time_min"), 0.0), 0)
        ));
    } else {
        lines.push(format!("- Process: {}", process_label(process)));
        lines.push(format!("- Material: {} - {}", material.name, material.note));
        if let Some(o) = printing.get("orientation").and_then(|v| v.as_str()) {
            if !o.is_empty() {
                lines.push(format!("- Notes: {o}"));
            }
        }
        lines.push("- Flat parts can be exported as 1:1 SVG/DXF outlines and A4 PDF templates: `claude3d export --format pdf,svg,dxf`.".into());
    }
    lines.push(String::new());

    lines.push("## Shopping list".into());
    lines.push(String::new());
    let shop = state
        .get("shopping_list")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if shop.is_empty() {
        lines.push("No shopping list yet. Add items to `shopping_list` in build.json (or via `claude3d meta shopping_list '[...]'`).".into());
    } else {
        lines.extend(list_lines(&shop, false));
    }
    lines.push(String::new());

    lines.push("## Steps".into());
    lines.push(String::new());
    let steps = state
        .get("steps")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if steps.is_empty() {
        lines.push("No steps yet. Add assembly or making steps to `steps` in build.json.".into());
    } else {
        lines.extend(list_lines(&steps, true));
    }
    lines.push(String::new());

    lines.push("## Checks".into());
    lines.push(String::new());
    let tests = state
        .get("tests")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if tests.is_empty() {
        lines.push("No checks run yet. Run a try-it check (`claude3d try tip`) or a stress estimate (`claude3d stress --part ... --load ...`).".into());
    } else {
        lines.push("| Check | Version | Status | Result |".into());
        lines.push("|---|---|---|---|".into());
        for t in &tests {
            let status = if test_is_stale(t, &state) {
                "stale (rebuild check)"
            } else {
                "current"
            };
            let name = t
                .get("name")
                .or_else(|| t.get("kind"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let ver = t.get("version").and_then(|v| v.as_i64()).unwrap_or(0);
            let summary = t.get("summary").and_then(|v| v.as_str()).unwrap_or("").replace('|', "/");
            lines.push(format!("| {name} | v{ver} | {status} | {summary} |"));
        }
    }
    lines.push(String::new());
    lines.push("> Stress and tipping results are early estimates. They use beam theory and simple rigid-body statics.".into());
    lines.push("> They ignore layer adhesion, stress concentrations, creep (except a rough factor), fatigue and real-world misuse.".into());
    lines.push("> Test real load-bearing and safety-critical parts before you trust a load.".into());
    lines.push(String::new());

    if let Some(notes) = state.get("notes").and_then(|v| v.as_str()) {
        if !notes.is_empty() {
            lines.push("## Notes".into());
            lines.push(String::new());
            lines.push(notes.trim().to_string());
            lines.push(String::new());
        }
    }

    lines.push("## Files".into());
    lines.push(String::new());
    lines.push(format!("- Model source: `{}`", root.join("model.rhai").display()));
    lines.push(format!("- Version snapshot: `versions/v{v}/`"));
    let out_dir = root.join(OUT_DIR);
    if out_dir.is_dir() {
        let mut exported: Vec<String> = Vec::new();
        dedup_files(&out_dir, root, &mut exported);
        exported.sort();
        for p in exported.iter().take(40) {
            lines.push(format!("- `{p}`"));
        }
        if exported.len() > 40 {
            lines.push(format!(
                "- ... and {} more in `{OUT_DIR}/`",
                exported.len() - 40
            ));
        }
    } else {
        lines.push("- No exports yet. Run `claude3d export --format all`.".into());
    }
    lines.push(String::new());
    Ok(lines.join("\n"))
}

pub fn write_plan(project: &Path) -> Result<Value> {
    let root = project;
    let text = render_plan(root)?;
    let target = root.join("BUILD.md");
    crate::util::ctx(std::fs::write(&target, &text), "Cannot write BUILD.md")?;
    let mut m = Map::new();
    m.insert(
        "path".into(),
        Value::String(target.to_string_lossy().into_owned()),
    );
    m.insert("relative".into(), Value::String("BUILD.md".into()));
    m.insert("lines".into(), Value::from(text.lines().count() as i64));
    Ok(Value::Object(m))
}

#[allow(dead_code)]
fn _unused() {
    let _ = err::<()>("x");
}
