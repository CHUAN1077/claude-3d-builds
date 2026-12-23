// Laser-cut desk organizer: a slotted base and two upright dividers in 3 mm sheet.
//
// All parts are flat plates along XY so they export as 1:1 SVG/DXF outlines and
// A4 PDF templates. Parts are laid out side by side here for clarity; the export
// step packs them on the bed or page again.
//
// Assembly: push each divider upright into a base slot. The slots are
// `sheet + 2 * slot_clearance` wide to give a hand-fit for 3 mm plywood or acrylic.
let params = #{
    base_width: 180.0,
    base_depth: 110.0,
    sheet: 3.0,
    slot_clearance: 0.25,   // per side, in mm
    divider_width: 90.0,    // length of each divider
    divider_height: 65.0,   // height when standing in the base
    slot_spacing: 50.0,     // distance between the two slots
    corner_radius: 10.0,
};
let colors = #{ base: "#d9a066", divider_a: "#c98b4b", divider_b: "#c98b4b" };

fn build(p) {
    let s = p.sheet;
    let gap = 12.0;

    // Base plate with two through slots.
    let base = rounded_rect_extrude(p.base_width, p.base_depth, p.corner_radius, s);
    let slot_w = s + 2.0 * p.slot_clearance;
    let slot_l = p.divider_width + 2.0 * p.slot_clearance;
    let half = p.slot_spacing / 2.0;
    let slot_a = translate(box(slot_w, slot_l, s + 2.0), -half, 0.0, 0.0);
    let slot_b = translate(box(slot_w, slot_l, s + 2.0), half, 0.0, 0.0);
    base = base - slot_a - slot_b;

    // Two dividers, lying flat next to the base for cutting.
    let dx = p.base_width / 2.0 + gap + p.divider_width / 2.0;
    let dy = -(p.base_depth / 2.0 + gap + p.divider_height / 2.0);
    let divider_a = translate(rounded_rect_extrude(p.divider_width, p.divider_height, 4.0, s), dx, 0.0, 0.0);
    let divider_b = translate(rounded_rect_extrude(p.divider_width, p.divider_height, 4.0, s), dx, dy, 0.0);

    return #{ base: base, divider_a: divider_a, divider_b: divider_b };
}
