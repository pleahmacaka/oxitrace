use oxitrace_geometry::PolygonShape;
use serde_json::{Value, json};

use crate::common::*;

#[test]
fn polygon_shape_matches_freerouting() {
    replay("polygon_shape", |op, v| {
        let shape = PolygonShape::from_corners(&points(&v[0]));

        match op {
            "new" => enc_points(&shape.corners),
            "split_to_convex" => shape.split_to_convex().map_or(Value::Null, enc_tiles),
            "is_convex" => json!(shape.is_convex()),
            _ => panic!("unknown op {op}"),
        }
    });
}
