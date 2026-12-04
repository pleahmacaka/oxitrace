use oxitrace_geometry::{Simplex, TileShape};
use serde_json::json;

use crate::common::*;

#[test]
fn simplex_matches_freerouting() {
    replay("simplex", |op, v| {
        let simplex = Simplex::get_instance(lines(&v[0]));
        let a = TileShape::Simplex(simplex.clone());

        match op {
            "get_instance" => enc_tile(&a),
            "simplify" => enc_tile(&simplex.simplify()),
            "corners" => enc_corners(&a),
            "intersection" => {
                enc_tile(&a.intersection(&TileShape::Simplex(Simplex::get_instance(lines(&v[1])))))
            }
            "cutout" => {
                enc_tiles(&a.cutout(&TileShape::Simplex(Simplex::get_instance(lines(&v[1])))))
            }
            "offset" => enc_tile(&a.offset(dbl(&v[1]))),
            "contains" => json!(a.contains(&point(&v[1]))),
            "nearest_border_point" => enc_opt_point(a.nearest_border_point(&point(&v[1]))),
            "intersection_octagon" => {
                enc_tile(&a.intersection(&TileShape::Octagon(octagon(&v[1]))))
            }
            _ => panic!("unknown op {op}"),
        }
    });
}
