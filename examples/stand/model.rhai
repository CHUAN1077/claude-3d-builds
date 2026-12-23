// A phone stand. The phone rests on the base, leans on the back plate,
// and the front lip stops it from sliding off. Width runs along Y.
let params = #{
    depth: 85.0,          // front to back
    width: 75.0,          // stand width
    height: 95.0,         // back plate height
    lip_height: 14.0,     // front lip height
    lip_thickness: 8.0,   // front lip thickness
    back_thickness: 12.0, // back plate thickness
    base_thickness: 8.0,  // base plate thickness
};
let colors = #{ body: "#22c55e" };

fn build(p) {
    let D = p.depth;
    // Side profile in the XZ plane, drawn from the front-bottom corner.
    let outline = [
        [0.0, 0.0],
        [D, 0.0],
        [D, p.lip_height],
        [D - p.lip_thickness, p.lip_height],
        [D - p.lip_thickness, p.base_thickness],
        [p.back_thickness, p.base_thickness],
        [p.back_thickness, p.height],
        [0.0, p.height],
    ];
    let body = extrude_xz(outline, p.width);
    return #{ body: body };
}
