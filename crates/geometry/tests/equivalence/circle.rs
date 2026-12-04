use oxitrace_geometry::{Circle, TileShape};

use crate::common::*;

#[test]
fn circle_matches_freerouting() {
    replay("circle", |op, v| {
        let circle = Circle::new(int_point(&v[0]), int(&v[1]));

        match op {
            "bounding_octagon" => enc_tile(&TileShape::Octagon(circle.bounding_octagon())),
            "bounding_tile" => enc_tile(&circle.bounding_tile_with_divisions(int(&v[2]))),
            _ => panic!("unknown op {op}"),
        }
    });
}
