//! Material and printer profiles, plus rough print estimates.

use crate::util::{err, json_f64, num, Result};
use serde_json::{Map, Value};

pub struct MatDef {
    pub name: &'static str,
    pub density: f64,
    pub modulus_mpa: f64,
    pub strength_mpa: f64,
    pub creep_factor: f64,
    pub kind: &'static str,
    pub note: &'static str,
}

pub const MATERIALS: &[MatDef] = &[
    MatDef { name: "PLA", density: 1.24, modulus_mpa: 3500.0, strength_mpa: 50.0, creep_factor: 0.60, kind: "fdm", note: "Stiff and easy to print. Softens near 60 C. Not for hot cars." },
    MatDef { name: "PLA-CF", density: 1.30, modulus_mpa: 6500.0, strength_mpa: 55.0, creep_factor: 0.60, kind: "fdm", note: "Stiffer and stronger than PLA, with a matte finish." },
    MatDef { name: "PETG", density: 1.27, modulus_mpa: 2100.0, strength_mpa: 50.0, creep_factor: 0.60, kind: "fdm", note: "Tough, slightly flexible, good water and heat resistance." },
    MatDef { name: "PETG-CF", density: 1.30, modulus_mpa: 5000.0, strength_mpa: 55.0, creep_factor: 0.60, kind: "fdm", note: "Stiffer PETG with carbon fiber." },
    MatDef { name: "ABS", density: 1.04, modulus_mpa: 2300.0, strength_mpa: 42.0, creep_factor: 0.50, kind: "fdm", note: "Heat resistant. Needs an enclosure to avoid warping." },
    MatDef { name: "ASA", density: 1.07, modulus_mpa: 2200.0, strength_mpa: 45.0, creep_factor: 0.50, kind: "fdm", note: "UV resistant ABS family. Good for outdoors." },
    MatDef { name: "TPU", density: 1.21, modulus_mpa: 30.0, strength_mpa: 30.0, creep_factor: 0.75, kind: "fdm", note: "Flexible rubber-like material. Slow to print." },
    MatDef { name: "Nylon", density: 1.01, modulus_mpa: 1700.0, strength_mpa: 48.0, creep_factor: 0.55, kind: "fdm", note: "Strong and tough. Absorbs water. Dry before printing." },
    MatDef { name: "Nylon-CF", density: 1.15, modulus_mpa: 5500.0, strength_mpa: 70.0, creep_factor: 0.60, kind: "fdm", note: "Stiff, strong engineering nylon with carbon fiber." },
    MatDef { name: "Resin", density: 1.15, modulus_mpa: 2800.0, strength_mpa: 55.0, creep_factor: 0.50, kind: "sla", note: "Fine detail, brittle. Needs washing and UV curing." },
    MatDef { name: "Plywood", density: 0.68, modulus_mpa: 11000.0, strength_mpa: 45.0, creep_factor: 0.50, kind: "sheet", note: "Birch plywood, values across the grain are rough." },
    MatDef { name: "Wood", density: 0.50, modulus_mpa: 9000.0, strength_mpa: 40.0, creep_factor: 0.45, kind: "sheet", note: "Pine-like softwood. Grain direction matters a lot." },
    MatDef { name: "MDF", density: 0.75, modulus_mpa: 3000.0, strength_mpa: 25.0, creep_factor: 0.40, kind: "sheet", note: "Smooth and cheap. Weak in bending and sensitive to water." },
    MatDef { name: "Acrylic", density: 1.18, modulus_mpa: 3200.0, strength_mpa: 70.0, creep_factor: 0.60, kind: "sheet", note: "Stiff and clear. Brittle: it cracks at sharp inner corners." },
    MatDef { name: "Cardboard", density: 0.45, modulus_mpa: 1500.0, strength_mpa: 8.0, creep_factor: 0.35, kind: "sheet", note: "Corrugated board. Direction and moisture change the strength a lot." },
    MatDef { name: "Aluminum", density: 2.70, modulus_mpa: 69000.0, strength_mpa: 310.0, creep_factor: 0.90, kind: "metal", note: "6061-T6 aluminum. Strong and light. Needs machining or bending." },
    MatDef { name: "Steel", density: 7.85, modulus_mpa: 200000.0, strength_mpa: 400.0, creep_factor: 0.90, kind: "metal", note: "Mild steel. Very stiff and heavy." },
];

pub struct PrinterDef {
    pub name: &'static str,
    pub bed_mm: [f64; 3],
    pub nozzle_mm: f64,
}

pub const PRINTERS: &[PrinterDef] = &[
    PrinterDef { name: "generic", bed_mm: [220.0, 220.0, 250.0], nozzle_mm: 0.4 },
    PrinterDef { name: "bambu-a1-mini", bed_mm: [180.0, 180.0, 180.0], nozzle_mm: 0.4 },
    PrinterDef { name: "bambu-a1", bed_mm: [256.0, 256.0, 256.0], nozzle_mm: 0.4 },
    PrinterDef { name: "bambu-p1s", bed_mm: [256.0, 256.0, 256.0], nozzle_mm: 0.4 },
    PrinterDef { name: "bambu-x1c", bed_mm: [256.0, 256.0, 256.0], nozzle_mm: 0.4 },
    PrinterDef { name: "bambu-x1e", bed_mm: [256.0, 256.0, 256.0], nozzle_mm: 0.4 },
    PrinterDef { name: "bambu-h2d", bed_mm: [350.0, 320.0, 325.0], nozzle_mm: 0.4 },
    PrinterDef { name: "prusa-mk4s", bed_mm: [250.0, 210.0, 220.0], nozzle_mm: 0.4 },
    PrinterDef { name: "prusa-core-one", bed_mm: [250.0, 220.0, 220.0], nozzle_mm: 0.4 },
    PrinterDef { name: "ender-3", bed_mm: [220.0, 220.0, 250.0], nozzle_mm: 0.4 },
    PrinterDef { name: "voron-350", bed_mm: [350.0, 350.0, 350.0], nozzle_mm: 0.4 },
];

pub const PROCESSES: &[(&str, &str)] = &[
    ("fdm", "3D print (filament)"),
    ("sla", "3D print (resin)"),
    ("laser", "laser cut sheet parts"),
    ("wood", "woodworking / hand build"),
    ("cardboard", "cardboard / paper build"),
    ("general", "general making"),
];

pub fn process_names() -> Vec<&'static str> {
    PROCESSES.iter().map(|(k, _)| *k).collect()
}

pub fn process_label(name: &str) -> String {
    PROCESSES
        .iter()
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
        .unwrap_or_else(|| name.to_string())
}

pub fn valid_process(name: &str) -> bool {
    PROCESSES.iter().any(|(k, _)| *k == name)
}

#[derive(Debug, Clone)]
pub struct Material {
    pub name: String,
    pub density: f64,
    pub modulus_mpa: f64,
    pub strength_mpa: f64,
    pub creep_factor: f64,
    pub kind: String,
    pub note: String,
}

impl Material {
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("density".into(), num(self.density));
        m.insert("modulus_mpa".into(), num(self.modulus_mpa));
        m.insert("strength_mpa".into(), num(self.strength_mpa));
        m.insert("creep_factor".into(), num(self.creep_factor));
        m.insert("kind".into(), Value::String(self.kind.clone()));
        m.insert("note".into(), Value::String(self.note.clone()));
        m.insert("name".into(), Value::String(self.name.clone()));
        Value::Object(m)
    }
}

pub fn materials_json() -> Value {
    let mut out = Map::new();
    for m in MATERIALS {
        let mut row = Map::new();
        row.insert("density".into(), num(m.density));
        row.insert("modulus_mpa".into(), num(m.modulus_mpa));
        row.insert("strength_mpa".into(), num(m.strength_mpa));
        row.insert("creep_factor".into(), num(m.creep_factor));
        row.insert("kind".into(), Value::String(m.kind.into()));
        row.insert("note".into(), Value::String(m.note.into()));
        out.insert(m.name.into(), Value::Object(row));
    }
    Value::Object(out)
}

pub fn printers_json() -> Value {
    let mut out = Map::new();
    for p in PRINTERS {
        let mut row = Map::new();
        row.insert(
            "bed_mm".into(),
            Value::Array(p.bed_mm.iter().map(|v| num(*v)).collect()),
        );
        row.insert("nozzle_mm".into(), num(p.nozzle_mm));
        out.insert(p.name.into(), Value::Object(row));
    }
    Value::Object(out)
}

pub fn processes_json() -> Value {
    let mut out = Map::new();
    for (k, v) in PROCESSES {
        out.insert((*k).into(), Value::String((*v).into()));
    }
    Value::Object(out)
}

/// Resolve a material name (case-insensitive, prefix match) with optional numeric overrides.
pub fn resolve_material(name: &str, overrides: Option<&Map<String, Value>>) -> Result<Material> {
    let key = if name.trim().is_empty() { "PLA" } else { name };
    let low = key.to_lowercase();
    let found = MATERIALS
        .iter()
        .find(|m| m.name.to_lowercase() == low)
        .or_else(|| MATERIALS.iter().find(|m| low.starts_with(&m.name.to_lowercase())));
    let Some(def) = found else {
        let names: Vec<&str> = MATERIALS.iter().map(|m| m.name).collect();
        return err(format!(
            "Unknown material {name:?}. Known materials: {}. Set material_properties in build.json for a custom material.",
            names.join(", ")
        ));
    };
    let mut out = Material {
        name: def.name.to_string(),
        density: def.density,
        modulus_mpa: def.modulus_mpa,
        strength_mpa: def.strength_mpa,
        creep_factor: def.creep_factor,
        kind: def.kind.to_string(),
        note: def.note.to_string(),
    };
    if let Some(ov) = overrides {
        if let Some(v) = ov.get("density").and_then(|v| v.as_f64()) {
            out.density = v;
        }
        if let Some(v) = ov.get("modulus_mpa").and_then(|v| v.as_f64()) {
            out.modulus_mpa = v;
        }
        if let Some(v) = ov.get("strength_mpa").and_then(|v| v.as_f64()) {
            out.strength_mpa = v;
        }
        if let Some(v) = ov.get("creep_factor").and_then(|v| v.as_f64()) {
            out.creep_factor = v;
        }
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub struct Printer {
    pub name: String,
    pub bed_mm: [f64; 3],
    pub nozzle_mm: f64,
}

impl Printer {
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert(
            "bed_mm".into(),
            Value::Array(self.bed_mm.iter().map(|v| num(*v)).collect()),
        );
        m.insert("nozzle_mm".into(), num(self.nozzle_mm));
        m.insert("name".into(), Value::String(self.name.clone()));
        Value::Object(m)
    }
}

pub fn resolve_printer(name: &str, bed: Option<[f64; 3]>, nozzle: Option<f64>) -> Result<Printer> {
    let key = if name.trim().is_empty() { "generic" } else { name.trim() };
    let low = key.to_lowercase();
    let mut base = PRINTERS
        .iter()
        .find(|p| p.name.to_lowercase() == low)
        .map(|p| Printer {
            name: p.name.to_string(),
            bed_mm: p.bed_mm,
            nozzle_mm: p.nozzle_mm,
        })
        .unwrap_or(Printer {
            name: key.to_string(),
            bed_mm: [220.0, 220.0, 250.0],
            nozzle_mm: 0.4,
        });
    if let Some(b) = bed {
        if b.len() != 3 || b.iter().any(|v| *v <= 0.0) {
            return err("Bed size must be three positive numbers: X Y Z in mm.");
        }
        base.bed_mm = b;
    }
    if let Some(n) = nozzle {
        base.nozzle_mm = n;
    }
    Ok(base)
}

pub fn default_print(process: &str) -> Value {
    let mut m = Map::new();
    m.insert("walls".into(), Value::from(3));
    m.insert("infill_pct".into(), Value::from(20));
    m.insert(
        "supports".into(),
        Value::String(if matches!(process, "laser" | "wood" | "cardboard" | "general") {
            "not needed".into()
        } else {
            "auto".into()
        }),
    );
    m.insert("orientation".into(), Value::String(String::new()));
    Value::Object(m)
}

pub fn estimate_print(
    volume_mm3: f64,
    area_mm2: f64,
    material: &Material,
    walls: i64,
    infill_pct: f64,
    nozzle_mm: f64,
    flow_mm3_s: f64,
) -> Value {
    let walls = walls.max(1);
    let infill_pct = infill_pct.clamp(0.0, 100.0);
    let shell_thickness = walls as f64 * nozzle_mm;
    let shell_volume = volume_mm3.min(area_mm2 * shell_thickness / 2.0);
    let infill_volume = (volume_mm3 - shell_volume).max(0.0) * (infill_pct / 100.0);
    let effective = shell_volume + infill_volume;
    let mass_g = effective / 1000.0 * material.density;
    let filament_area = std::f64::consts::PI * (1.75 / 2.0_f64).powi(2);
    let filament_m = effective / filament_area / 1000.0;
    let minutes = effective / flow_mm3_s.max(0.1) / 60.0 * 1.25;
    let r = |v: f64, nd: i32| crate::util::round_val(v, nd);
    let mut out = Map::new();
    out.insert("effective_volume_mm3".into(), r(effective, 1));
    out.insert("mass_g".into(), r(mass_g, 1));
    out.insert("filament_m".into(), r(filament_m, 2));
    out.insert("time_min".into(), r(minutes, 0));
    let mut assumptions = Map::new();
    assumptions.insert("walls".into(), Value::from(walls));
    assumptions.insert("infill_pct".into(), num(infill_pct));
    assumptions.insert("nozzle_mm".into(), num(nozzle_mm));
    assumptions.insert("shell_thickness_mm".into(), r(shell_thickness, 2));
    assumptions.insert("flow_mm3_s".into(), num(flow_mm3_s));
    assumptions.insert(
        "note".into(),
        Value::String(
            "Rough estimate. It ignores supports, purge lines, travel and real slicing settings."
                .into(),
        ),
    );
    out.insert("assumptions".into(), Value::Object(assumptions));
    Value::Object(out)
}

pub fn print_estimate_for_state(state: &Value, totals: &Value) -> Result<Value> {
    let mat_name = state
        .get("material")
        .and_then(|v| v.as_str())
        .unwrap_or("PLA");
    let overrides = state.get("material_properties").and_then(|v| v.as_object());
    let mat = resolve_material(mat_name, overrides)?;
    let printing = state.get("print");
    let printer = state.get("printer");
    let walls = json_f64(printing.and_then(|p| p.get("walls")), 3.0) as i64;
    let infill = json_f64(printing.and_then(|p| p.get("infill_pct")), 20.0);
    let nozzle = json_f64(printer.and_then(|p| p.get("nozzle_mm")), 0.4);
    Ok(estimate_print(
        json_f64(totals.get("volume_mm3"), 0.0),
        json_f64(totals.get("area_mm2"), 0.0),
        &mat,
        walls,
        infill,
        nozzle,
        8.0,
    ))
}
