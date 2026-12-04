// ported from: board/searchtree/ExactCopper.java

use oxitrace_geometry::{FloatPoint, PolylineShapeOps, Shape, TileShape};

use crate::library::PadOval;

#[derive(Clone, Debug)]
pub struct ExactCopper {
    corners: Option<Vec<FloatPoint>>,
    polygon: Option<TileShape>,
    centre: FloatPoint,
    pub radius: f64,
}

impl ExactCopper {
    fn from_polygon(polygon: Option<TileShape>, centre: FloatPoint, radius: f64) -> ExactCopper {
        ExactCopper {
            corners: polygon.as_ref().map(|p| p.corner_approx_arr()),
            polygon,
            centre,
            radius,
        }
    }

    pub fn of(shape: &Shape, grow: f64) -> Option<ExactCopper> {
        match shape {
            Shape::Circle(circle) => Some(ExactCopper::from_polygon(
                None,
                circle.center.to_float(),
                f64::from(circle.radius) + grow,
            )),
            Shape::Tile(tile) => ExactCopper::of_tile(tile, grow),
            Shape::Polygon(_) => None,
        }
    }

    pub fn of_tile(tile: &TileShape, grow: f64) -> Option<ExactCopper> {
        (!tile.is_empty() && tile.is_bounded() && tile.border_line_count() > 0)
            .then(|| ExactCopper::from_polygon(Some(tile.clone()), FloatPoint::new(0.0, 0.0), grow))
    }

    pub fn of_oval(oval: &PadOval, grow: f64) -> ExactCopper {
        if oval.start.x == oval.end.x && oval.start.y == oval.end.y {
            return ExactCopper::from_polygon(None, oval.start, oval.radius + grow);
        }

        ExactCopper {
            corners: Some(vec![oval.start, oval.end]),
            polygon: None,
            centre: oval.start,
            radius: oval.radius + grow,
        }
    }

    pub fn distance(a: &ExactCopper, b: &ExactCopper) -> f64 {
        let core = match (&a.corners, &b.corners) {
            (None, None) => a.centre.distance(b.centre),
            (None, Some(corners)) => point_distance(corners, a.centre),
            (Some(corners), None) => point_distance(corners, b.centre),
            (Some(_), Some(_)) if a.polygon.is_some() && b.polygon.is_some() => {
                polygon_distance(a, b)
            }
            _ => segment_distance(a, b),
        };

        (core - a.radius - b.radius).max(0.0)
    }
}

fn corners(copper: &ExactCopper) -> &[FloatPoint] {
    copper.corners.as_deref().unwrap_or_default()
}

fn segment_distance(a: &ExactCopper, b: &ExactCopper) -> f64 {
    let (segment, other) = if a.polygon.is_none() { (a, b) } else { (b, a) };
    let segment_corners = corners(segment);
    let other_corners = corners(other);
    let start = segment_corners[0];
    let end = segment_corners[1];
    let mut previous = other_corners[other_corners.len() - 1];

    for &current in other_corners {
        if segments_cross(start, end, previous, current) {
            return 0.0;
        }

        previous = current;
    }

    let mut result = f64::MAX;

    for &corner in segment_corners {
        result = result.min(point_distance(other_corners, corner));
    }

    for &corner in other_corners {
        result = result.min(point_distance(segment_corners, corner));
    }

    result
}

fn segments_cross(p1: FloatPoint, p2: FloatPoint, q1: FloatPoint, q2: FloatPoint) -> bool {
    let d1 = cross(q1, q2, p1);
    let d2 = cross(q1, q2, p2);
    let d3 = cross(p1, p2, q1);
    let d4 = cross(p1, p2, q2);

    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

fn cross(from: FloatPoint, to: FloatPoint, point: FloatPoint) -> f64 {
    (to.x - from.x) * (point.y - from.y) - (to.y - from.y) * (point.x - from.x)
}

fn polygon_distance(a: &ExactCopper, b: &ExactCopper) -> f64 {
    if let (Some(pa), Some(pb)) = (&a.polygon, &b.polygon)
        && pa.intersects_tile(pb)
    {
        return 0.0;
    }

    let mut result = f64::MAX;

    for &corner in corners(a) {
        result = result.min(point_distance(corners(b), corner));
    }

    for &corner in corners(b) {
        result = result.min(point_distance(corners(a), corner));
    }

    result
}

pub fn point_distance(corners: &[FloatPoint], point: FloatPoint) -> f64 {
    let count = corners.len();

    if count == 1 {
        return corners[0].distance(point);
    }

    let mut left = false;
    let mut right = false;
    let mut best = f64::MAX;
    let mut previous = corners[count - 1];

    for &current in corners {
        let ex = current.x - previous.x;
        let ey = current.y - previous.y;
        let px = point.x - previous.x;
        let py = point.y - previous.y;
        let cross = ex * py - ey * px;

        if cross > 0.0 {
            left = true;
        } else if cross < 0.0 {
            right = true;
        }

        let length_square = ex * ex + ey * ey;
        let t = if length_square > 0.0 {
            ((px * ex + py * ey) / length_square).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let dx = px - t * ex;
        let dy = py - t * ey;
        best = best.min((dx * dx + dy * dy).sqrt());
        previous = current;
    }

    if count <= 2 || (left && right) {
        best
    } else {
        0.0
    }
}
