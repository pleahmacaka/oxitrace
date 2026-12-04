use oxitrace_geometry::TileShape;

use crate::common::*;

#[test]
fn int_box_matches_freerouting() {
    replay("int_box", |op, v| {
        let a = int_box(&v[0]);

        match op {
            "intersection" => enc_tile(&TileShape::Box(a.intersection(&int_box(&v[1])))),
            "cutout" => enc_tiles(&TileShape::Box(a).cutout(&TileShape::Box(int_box(&v[1])))),
            "nearest_border_point" => {
                enc_opt_point(TileShape::Box(a).nearest_border_point(&point(&v[1])))
            }
            _ => panic!("unknown op {op}"),
        }
    });
}
