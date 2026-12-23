// A clamp-on headphone hook for a desk edge. The desk surface is z = 0,
// the desk edge is the x = 0 plane, and the desk body fills x > 0, z < 0.
// Increase desk_thickness if the hook must fit a thicker desk.
let params = #{
    desk_thickness: 28.0,  // thickest desk the clamp fits
    width: 60.0,           // hook width along Y
    on_desk: 55.0,         // top plate length that rests on the desk
    drop: 45.0,            // clear height under the desk for the headphones
    arm: 55.0,             // length of the lower hook arm
    lip: 18.0,             // upturned tip that keeps headphones on
    thickness: 6.0,        // wall thickness of every plate
};
let colors = #{ body: "#f97316" };

fn build(p) {
    let t = p.thickness;
    let w = p.width;
    let z_bottom = -(p.desk_thickness + p.drop);

    // Top plate: lies on the desk. It spans x = -t .. on_desk.
    let top = translate(box(p.on_desk + t, w, t), (p.on_desk - t) / 2.0, 0.0, t / 2.0);
    // Front plate: runs down the desk edge, from z_bottom to the top plate.
    let front = translate(box(t, w, t - z_bottom), -t / 2.0, 0.0, (z_bottom + t) / 2.0);
    // Lower arm: extends outward from the front plate.
    let arm = translate(box(p.arm, w, t), -p.arm / 2.0, 0.0, z_bottom + t / 2.0);
    // Lip: overlaps the arm end and turns upward.
    let lip = translate(box(2.0 * t, w, t + p.lip), -p.arm, 0.0, z_bottom + (t + p.lip) / 2.0);

    return #{ body: top + front + arm + lip };
}
