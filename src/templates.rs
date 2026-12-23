//! Starter model.rhai templates written by `claude3d init --template ...`.

use crate::util::{err, Result};

const GUIDE: &str = r#"// Parametric model for this build.
//
// Contract used by claude3d:
//   let params - named dimensions (mm). Edit them or use `claude3d set key=value`.
//   let colors - optional hex colors per part name.
//   fn build(p) - returns a Shape or a map of { part_name: Shape }.
//
// Keep every important size in params so an agent can change it by name.
// Units are millimeters. Put the part on the XY plane (Z up) when you can.
// Fastener helpers: screw_hole(part,x,y,d,depth), screw_boss(...), heat_set_insert(...),
// snap_hook(...), screw_clearance_diameter(nominal).
// Import helpers: import_stl(path), import_3mf(path), import_3mf_parts(path),
// scale(shape,sx,sy,sz), rotate(shape,"x"|"y"|"z",deg), rotate_x/y/z(shape,deg), bounds(shape).
"#;

pub fn minimal() -> String {
    format!(
        "{GUIDE}\nlet params = #{{\n    width: 60.0,\n    depth: 40.0,\n    height: 10.0,\n    corner_radius: 8.0,\n    hole_diameter: 8.0,\n}};\nlet colors = #{{ body: \"#4f8ef7\" }};\n\nfn build(p) {{\n    // A rounded plate with a through hole.\n    let body = rounded_rect_extrude(p.width, p.depth, p.corner_radius, p.height);\n    let hole = translate(cylinder(p.hole_diameter / 2.0, p.height + 2.0), 0.0, 0.0, p.height / 2.0);\n    body = body - hole;\n    return #{{ body: body }};\n}}\n"
    )
}

pub fn hook() -> String {
    format!(
        "{GUIDE}\n// A clamp-on headphone hook for a desk edge. The desk surface is z = 0,\n// the desk edge is the x = 0 plane, and the desk body fills x > 0, z < 0.\n// Increase desk_thickness if the hook must fit a thicker desk.\nlet params = #{{\n    desk_thickness: 28.0,  // thickest desk the clamp fits\n    width: 60.0,           // hook width along Y\n    on_desk: 55.0,         // top plate length that rests on the desk\n    drop: 45.0,            // clear height under the desk for the headphones\n    arm: 55.0,             // length of the lower hook arm\n    lip: 18.0,             // upturned tip that keeps headphones on\n    thickness: 6.0,        // wall thickness of every plate\n}};\nlet colors = #{{ body: \"#f97316\" }};\n\nfn build(p) {{\n    let t = p.thickness;\n    let w = p.width;\n    let z_bottom = -(p.desk_thickness + p.drop);\n\n    // Top plate: lies on the desk. It spans x = -t .. on_desk.\n    let top = translate(box(p.on_desk + t, w, t), (p.on_desk - t) / 2.0, 0.0, t / 2.0);\n    // Front plate: runs down the desk edge, from z_bottom to the top plate.\n    let front = translate(box(t, w, t - z_bottom), -t / 2.0, 0.0, (z_bottom + t) / 2.0);\n    // Lower arm: extends outward from the front plate.\n    let arm = translate(box(p.arm, w, t), -p.arm / 2.0, 0.0, z_bottom + t / 2.0);\n    // Lip: overlaps the arm end and turns upward.\n    let lip = translate(box(2.0 * t, w, t + p.lip), -p.arm, 0.0, z_bottom + (t + p.lip) / 2.0);\n\n    return #{{ body: top + front + arm + lip }};\n}}\n"
    )
}

pub fn stand() -> String {
    format!(
        "{GUIDE}\n// A phone stand. The phone rests on the base, leans on the back plate,\n// and the front lip stops it from sliding off. Width runs along Y.\nlet params = #{{\n    depth: 85.0,          // front to back\n    width: 75.0,          // stand width\n    height: 95.0,         // back plate height\n    lip_height: 14.0,     // front lip height\n    lip_thickness: 8.0,   // front lip thickness\n    back_thickness: 12.0, // back plate thickness\n    base_thickness: 8.0,  // base plate thickness\n}};\nlet colors = #{{ body: \"#22c55e\" }};\n\nfn build(p) {{\n    let D = p.depth;\n    // Side profile in the XZ plane, drawn from the front-bottom corner.\n    let outline = [\n        [0.0, 0.0],\n        [D, 0.0],\n        [D, p.lip_height],\n        [D - p.lip_thickness, p.lip_height],\n        [D - p.lip_thickness, p.base_thickness],\n        [p.back_thickness, p.base_thickness],\n        [p.back_thickness, p.height],\n        [0.0, p.height],\n    ];\n    let body = extrude_xz(outline, p.width);\n    return #{{ body: body }};\n}}\n"
    )
}

pub fn empty() -> String {
    format!(
        "{GUIDE}\nlet params = #{{\n    size: 40.0,\n}};\nlet colors = #{{ body: \"#4f8ef7\" }};\n\nfn build(p) {{\n    let s = p.size;\n    return #{{ body: box(s, s, s) }};\n}}\n"
    )
}

pub const TEMPLATE_NAMES: [&str; 4] = ["minimal", "hook", "stand", "empty"];

pub fn get_template(name: &str) -> Result<String> {
    match name {
        "minimal" => Ok(minimal()),
        "hook" => Ok(hook()),
        "stand" => Ok(stand()),
        "empty" => Ok(empty()),
        _ => err(format!(
            "Unknown template {name:?}. Choose one of: {}.",
            TEMPLATE_NAMES.join(", ")
        )),
    }
}
