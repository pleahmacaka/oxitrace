use oxitrace_geometry::{LineSegment, Polyline, TileShape};
use serde_json::{Value, json};

use crate::common::*;

#[test]
fn line_segment_matches_freerouting() {
    replay("line_segment", |op, v| match op {
        "border_intersections" => {
            let polyline = Polyline::from_corners(&points(&v[0])).expect("polyline");
            let tile = TileShape::Octagon(octagon(&v[1]));

            Value::Array(
                (1..polyline.lines.len() - 1)
                    .map(|k| json!(LineSegment::new(&polyline, k).border_intersections(&tile)))
                    .collect(),
            )
        }
        _ => panic!("unknown op {op}"),
    });
}
