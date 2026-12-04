// ported from: board/model/structure/ShapeEntrySide.java

use oxitrace_geometry::{
    FloatLine, FloatPoint, LineSegment, Point, Polyline, PolylineShapeOps, TileShape,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShapeEntrySide {
    pub no: i32,
    pub border_intersection: Option<FloatPoint>,
}

impl ShapeEntrySide {
    pub const NOT_CALCULATED: ShapeEntrySide = ShapeEntrySide {
        no: -1,
        border_intersection: None,
    };

    pub fn new(no: i32, border_intersection: FloatPoint) -> ShapeEntrySide {
        ShapeEntrySide {
            no,
            border_intersection: Some(border_intersection),
        }
    }

    pub fn from_polyline(polyline: &Polyline, no: usize, shape: &TileShape) -> ShapeEntrySide {
        for current_no in (1..=no).rev() {
            let current_seg = LineSegment::new(polyline, current_no);
            let intersections = current_seg.border_intersections(shape);

            if let Some(&first) = intersections.first() {
                let intersection = current_seg
                    .line()
                    .intersection_approx(&shape.border_line(first));

                return ShapeEntrySide::new(first as i32, intersection);
            }
        }

        let from_point = polyline.corner_approx(0);
        let check_line = polyline.lines[1];
        let mut min_dist = f64::MAX;
        let mut from_side_no = -1;
        let mut intersection = None;

        for i in 0..shape.border_line_count() {
            let current_intersection = check_line.intersection_approx(&shape.border_line(i));
            let current_distance = current_intersection.distance(from_point).abs();

            if current_distance < min_dist {
                from_side_no = i as i32;
                intersection = Some(current_intersection);
                min_dist = current_distance;
            }
        }

        ShapeEntrySide {
            no: from_side_no,
            border_intersection: intersection,
        }
    }

    pub fn from_point(from_point: &Point, shape: &TileShape) -> ShapeEntrySide {
        let Some(border_projection) = shape.nearest_border_point(from_point) else {
            return ShapeEntrySide::NOT_CALCULATED;
        };
        let no = shape
            .contains_on_border_line_no(&border_projection)
            .map_or(-1, |n| n as i32);

        ShapeEntrySide::new(no, border_projection.to_float())
    }

    pub fn from_line_segment(
        line_segment: &LineSegment,
        shape: &TileShape,
        shove_to_the_left: bool,
    ) -> ShapeEntrySide {
        let start_corner = line_segment.start_point_approx();
        let end_corner = line_segment.end_point_approx();
        let border_line_count = shape.border_line_count();
        let check_line = line_segment.line();
        let first_corner = shape.corner_approx(0);
        let mut prev_side = check_line.side_of_float(first_corner);
        let mut front_side_no = None;

        for i in 1..=border_line_count {
            let next_corner = if i == border_line_count {
                first_corner
            } else {
                shape.corner_approx(i)
            };
            let next_side = check_line.side_of_float(next_corner);

            if prev_side != next_side {
                let current_intersection =
                    shape.border_line(i - 1).intersection_approx(&check_line);

                if current_intersection.distance_square(start_corner)
                    < current_intersection.distance_square(end_corner)
                {
                    front_side_no = Some(i - 1);
                    break;
                }
            }

            prev_side = next_side;
        }

        let front_side_no = front_side_no.unwrap_or_else(|| {
            let mut min_distance = f64::MAX;
            let mut nearest_side = 0;

            for i in 0..border_line_count {
                let border = shape.border_line(i);
                let border_line = FloatLine::new(border.a.to_float(), border.b.to_float());
                let projection = border_line.perpendicular_projection(start_corner);
                let side_start = shape.corner_approx(i);
                let side_end = shape.corner_approx((i + 1) % border_line_count);

                if projection.is_contained_in_box(side_start, side_end, 0.01) {
                    let distance = start_corner.distance(projection);

                    if distance < min_distance {
                        min_distance = distance;
                        nearest_side = i;
                    }
                }
            }

            nearest_side
        });

        let no = if shove_to_the_left {
            (front_side_no + 2) % border_line_count
        } else {
            (front_side_no + border_line_count - 2) % border_line_count
        };
        let prev_corner = shape.corner_approx(no);
        let next_corner = shape.corner_approx((no + 1) % border_line_count);

        ShapeEntrySide::new(no as i32, prev_corner.middle_point(next_corner))
    }
}
