use serde_json::{Value, json};

use crate::common::*;

#[test]
fn line_matches_freerouting() {
    replay("line", |op, v| {
        let a = line(&v[0]);

        match op {
            "side_of" => enc_side(a.side_of(&point(&v[1]))),
            "side_of_cut" => enc_side(a.side_of(&line(&v[1]).intersection(&line(&v[2])))),
            "intersection" => {
                let b = line(&v[1]);

                if a.is_parallel(&b) {
                    Value::Null
                } else {
                    enc_point(&a.intersection(&b))
                }
            }
            "intersection_approx" => enc_float_point(a.intersection_approx(&line(&v[1]))),
            "compare_to" => json!(a.compare_to(&line(&v[1]))),
            "direction_compare" => json!(a.direction().compare_to(&line(&v[1]).direction())),
            "translate" => enc_line(&a.translate(dbl(&v[1]))),
            "perpendicular_projection" => enc_point(&a.perpendicular_projection(&point(&v[1]))),
            "perpendicular_projection_cut" => {
                enc_point(&a.perpendicular_projection(&line(&v[1]).intersection(&line(&v[2]))))
            }
            _ => panic!("unknown op {op}"),
        }
    });
}
