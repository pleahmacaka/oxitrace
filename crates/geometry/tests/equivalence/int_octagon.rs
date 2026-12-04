use oxitrace_geometry::TileShape;
use serde_json::json;

use crate::common::*;

#[test]
fn int_octagon_matches_freerouting() {
    replay("int_octagon", |op, v| {
        if op == "normalize" {
            return enc_octagon(&octagon(v).normalize());
        }

        if op == "cutout_from_box" {
            return enc_tiles(
                &TileShape::Box(int_box(&v[0])).cutout(&TileShape::Octagon(octagon(&v[1]))),
            );
        }

        let a = TileShape::Octagon(octagon(&v[0]));

        match op {
            "intersection" => enc_tile(&a.intersection(&TileShape::Octagon(octagon(&v[1])))),
            "cutout" => enc_tiles(&a.cutout(&TileShape::Octagon(octagon(&v[1])))),
            "cutout_box" => enc_tiles(&a.cutout(&TileShape::Box(int_box(&v[1])))),
            "offset" => enc_tile(&a.offset(dbl(&v[1]))),
            "corners" => enc_corners(&a),
            "simplify" => enc_tile(&a.simplify()),
            "to_simplex" => enc_tile(&TileShape::Simplex(a.to_simplex())),
            "contains" => json!(a.contains(&point(&v[1]))),
            "nearest_border_point" => enc_opt_point(a.nearest_border_point(&point(&v[1]))),
            _ => panic!("unknown op {op}"),
        }
    });
}
