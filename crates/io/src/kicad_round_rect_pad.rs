// ported from: io/specctra/parser/KiCadRoundRectPad.java

use std::f64::consts::PI;

use oxitrace_board::structure::Unit;
use oxitrace_geometry::java;

use crate::coordinate_transform::CoordinateTransform;
use crate::lexer::parse_java_double;
use crate::shape::{Polygon, Shape};

const MAX_CORNER_EXCESS_UM: f64 = 0.5;

fn legacy_compensation() -> f64 {
    1.0 - (PI / 36.0).cos()
}

struct NameMatch<'a> {
    width: &'a str,
    height: &'a str,
    radius: &'a str,
    hex: &'a str,
}

fn split_number(s: &str) -> Option<(&str, &str)> {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();

    if digits == 0 {
        return None;
    }

    let mut end = digits;

    if s.as_bytes().get(end) == Some(&b'.') {
        end += 1;
        end += s[end..].bytes().take_while(u8::is_ascii_digit).count();
    }

    Some(s.split_at(end))
}

fn skip_bracket_group(s: &str) -> Option<&str> {
    let rest = s.strip_prefix('[')?;
    let close = rest.find(']')?;

    Some(&rest[close + 1..])
}

fn match_name(name: &str) -> Option<NameMatch<'_>> {
    let rest = name.strip_prefix("RoundRect")?;
    let mut rest = skip_bracket_group(rest)?;

    if rest.starts_with('[') {
        rest = skip_bracket_group(rest)?;
    }

    let rest = rest.strip_prefix("Pad_")?;
    let (width, rest) = split_number(rest)?;
    let rest = rest.strip_prefix('x')?;
    let (height, rest) = split_number(rest)?;
    let rest = rest.strip_prefix('_')?;
    let (radius, rest) = split_number(rest)?;
    let rest = rest.strip_prefix("_um_")?;
    let (_, rest) = split_number(rest)?;
    let hex = rest.strip_prefix('_')?;

    if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }

    Some(NameMatch {
        width,
        height,
        radius,
        hex,
    })
}

pub fn correct(
    padstack_name: &str,
    shape: Shape,
    dsn_unit: Unit,
    coordinate_transform: &CoordinateTransform,
) -> Shape {
    let Shape::Polygon(polygon) = &shape else {
        return shape;
    };

    if polygon.coor.len() < 6 {
        return shape;
    }

    let Some(matched) = match_name(padstack_name) else {
        return shape;
    };

    if matched.hex.bytes().any(|b| b != b'0') {
        return shape;
    }

    let (Some(width_um), Some(height_um), Some(name_radius_um)) = (
        parse_java_double(matched.width),
        parse_java_double(matched.height),
        parse_java_double(matched.radius),
    ) else {
        return shape;
    };
    let radius_um = legacy_real_radius_um(name_radius_um);
    let extra_um = name_radius_um - radius_um;

    if radius_um <= 0.0 || extra_um <= 0.0 || 2.0 * radius_um > width_um.min(height_um) {
        return shape;
    }

    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;

    for pair in polygon.coor.as_chunks::<2>().0 {
        min_x = min_x.min(pair[0]);
        max_x = max_x.max(pair[0]);
        min_y = min_y.min(pair[1]);
        max_y = max_y.max(pair[1]);
    }

    let excess_x = (Unit::scale(max_x - min_x, dsn_unit, Unit::Um) - width_um) / 2.0;
    let excess_y = (Unit::scale(max_y - min_y, dsn_unit, Unit::Um) - height_um) / 2.0;

    if (excess_x - extra_um).abs() > extra_um / 2.0 || (excess_y - extra_um).abs() > extra_um / 2.0
    {
        return shape;
    }

    let centre_x = (min_x + max_x) / 2.0;
    let centre_y = (min_y + max_y) / 2.0;

    if !is_on_outline_once_around(
        &polygon.coor,
        centre_x,
        centre_y,
        (max_x - min_x) / 2.0,
        (max_y - min_y) / 2.0,
        Unit::scale(radius_um + extra_um, Unit::Um, dsn_unit),
        Unit::scale(extra_um / 2.0, Unit::Um, dsn_unit),
    ) {
        return shape;
    }

    let half_width = Unit::scale(width_um / 2.0, Unit::Um, dsn_unit);
    let half_height = Unit::scale(height_um / 2.0, Unit::Um, dsn_unit);
    let radius = Unit::scale(radius_um, Unit::Um, dsn_unit);
    let t = coordinate_transform;

    Shape::Polygon(Polygon {
        layer: polygon.layer.clone(),
        coor: corners(
            outwards(centre_x - half_width, -1, t),
            outwards(centre_y - half_height, -1, t),
            outwards(centre_x + half_width, 1, t),
            outwards(centre_y + half_height, 1, t),
            radius,
            segments_per_quarter(radius_um),
            t.board_to_dsn(1.0),
        ),
    })
}

fn outwards(dsn: f64, sign: i32, coordinate_transform: &CoordinateTransform) -> f64 {
    let board = coordinate_transform.dsn_to_board(dsn);
    let mut nearest = java::rint(board);

    if (board - nearest).abs() > 1e-6 {
        nearest = if sign > 0 {
            board.ceil()
        } else {
            board.floor()
        };
    }

    coordinate_transform.board_to_dsn(nearest)
}

fn legacy_real_radius_um(name_radius_um: f64) -> f64 {
    let compensation = legacy_compensation();
    let name_nm = java::round(name_radius_um * 1000.0);
    let guess = java::round(name_nm as f64 / (1.0 + compensation));

    for r in guess - 2..=guess + 2 {
        if r > 0 && r + java::round(r as f64 * compensation) == name_nm {
            return r as f64 / 1000.0;
        }
    }

    name_radius_um / (1.0 + compensation)
}

fn is_on_outline_once_around(
    coor: &[f64],
    centre_x: f64,
    centre_y: f64,
    half_width: f64,
    half_height: f64,
    radius: f64,
    tolerance: f64,
) -> bool {
    let mut x: Vec<f64> = Vec::new();
    let mut y: Vec<f64> = Vec::new();

    for pair in coor.as_chunks::<2>().0 {
        let (px, py) = (pair[0], pair[1]);
        let qx = (px - centre_x).abs() - (half_width - radius);
        let qy = (py - centre_y).abs() - (half_height - radius);
        let distance = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - radius;

        if distance.abs() > tolerance {
            return false;
        }

        let distinct_from_last = match (x.last(), y.last()) {
            (Some(lx), Some(ly)) => (px - lx).hypot(py - ly) > tolerance,
            _ => true,
        };

        if distinct_from_last {
            x.push(px);
            y.push(py);
        }
    }

    let mut distinct = x.len();

    if distinct > 1 && (x[0] - x[distinct - 1]).hypot(y[0] - y[distinct - 1]) <= tolerance {
        distinct -= 1;
    }

    if distinct < 3 {
        return false;
    }

    let mut turning = 0.0;

    for i in 0..distinct {
        let j = (i + 1) % distinct;
        let k = (i + 2) % distinct;
        let ax = x[j] - x[i];
        let ay = y[j] - y[i];
        let bx = x[k] - x[j];
        let by = y[k] - y[j];
        turning += (ax * by - ay * bx).atan2(ax * bx + ay * by);
    }

    (f64::abs(turning) - 2.0 * PI).abs() < 1e-6
}

fn segments_per_quarter(radius_um: f64) -> i32 {
    let mut n = 1;

    while radius_um * (1.0 / (PI / f64::from(4 * n)).cos() - 1.0) > MAX_CORNER_EXCESS_UM {
        n += 1;
    }

    n
}

fn corners(
    left: f64,
    bottom: f64,
    right: f64,
    top: f64,
    radius: f64,
    n: i32,
    margin: f64,
) -> Vec<f64> {
    let step = PI / 2.0 / f64::from(n);
    let along = radius * (step / 2.0).tan() + margin;
    let edge_x = [right, left, left, right];
    let edge_y = [top, top, bottom, bottom];
    let sign_x = [1.0, -1.0, -1.0, 1.0];
    let sign_y = [1.0, 1.0, -1.0, -1.0];
    let mut coor = Vec::with_capacity(8 * n as usize);

    for quarter in 0..4 {
        let arc_centre_x = edge_x[quarter] - sign_x[quarter] * radius;
        let arc_centre_y = edge_y[quarter] - sign_y[quarter] * radius;

        for k in 0..n {
            let (x, y) = if n == 1 {
                (edge_x[quarter], edge_y[quarter])
            } else if k == 0 || k == n - 1 {
                if (k == 0) == (quarter % 2 == 0) {
                    (edge_x[quarter], arc_centre_y + sign_y[quarter] * along)
                } else {
                    (arc_centre_x + sign_x[quarter] * along, edge_y[quarter])
                }
            } else {
                let angle = quarter as f64 * PI / 2.0 + (f64::from(k) + 0.5) * step;
                let distance = radius / (step / 2.0).cos() + margin;

                (
                    arc_centre_x + distance * angle.cos(),
                    arc_centre_y + distance * angle.sin(),
                )
            };
            coor.push(x);
            coor.push(y);
        }
    }

    coor
}
