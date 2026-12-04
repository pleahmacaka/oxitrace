use oxitrace_geometry::{Circle, PlacementTransform, Shape, TileShape};

use crate::common::*;

#[test]
fn placement_matches_freerouting() {
    replay("placement", |op, v| {
        let t = &v[0];
        let transform =
            PlacementTransform::new(float_point(&t[0]), dbl(&t[1]), flag(&t[2]), flag(&t[3]));
        let offset = float_point(&v[2]);
        let pin_rotation = dbl(&v[3]);

        let shape = match op {
            "shape_octagon" => Shape::Tile(TileShape::Octagon(octagon(&v[1]))),
            "shape_circle" => Shape::Circle(Circle::new(int_point(&v[1][0]), int(&v[1][1]))),
            _ => panic!("unknown op {op}"),
        };

        enc_shape(
            &transform
                .shape(&shape, offset, pin_rotation)
                .expect("placed shape"),
        )
    });
}
