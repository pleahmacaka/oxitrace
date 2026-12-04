use oxitrace_geometry::Polyline;

use crate::common::*;

#[test]
fn polyline_matches_freerouting() {
    replay("polyline", |op, v| match op {
        "from_corners" => enc_lines(
            &Polyline::from_corners(&points(&v[0]))
                .expect("polyline")
                .lines,
        ),
        "offset_shapes" => {
            let polyline = Polyline::from_corners(&points(&v[0])).expect("polyline");

            enc_tiles(&polyline.offset_shapes(int(&v[1])))
        }
        "from_lines" => enc_lines(&Polyline::from_lines(lines(&v[0])).lines),
        _ => panic!("unknown op {op}"),
    });
}
