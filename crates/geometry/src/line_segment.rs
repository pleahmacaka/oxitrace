// ported from: geometry/planar/LineSegment.java

use std::cell::OnceCell;
use std::cmp::Ordering;

use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::Zero;

use crate::GeometryError;
use crate::basics::Side;
use crate::big::{big, int_value, within_crit};
use crate::direction::Direction;
use crate::float_point::{FloatPoint, java_max, java_min};
use crate::int_box::IntBox;
use crate::int_octagon::IntOctagon;
use crate::java::{abs_i32, ceil_i32, floor_i32, round_i32};
use crate::line::Line;
use crate::point::{IntPoint, Point};
use crate::polyline::Polyline;
use crate::polyline_shape::PolylineShapeOps;
use crate::simplex::Simplex;
use crate::tile_shape::TileShape;
use crate::vector::Vector;

#[derive(Clone, Debug)]
pub struct LineSegment {
    start: Line,
    middle: Line,
    end: Line,
    precalculated_start_point: OnceCell<Point>,
    precalculated_end_point: OnceCell<Point>,
}

impl LineSegment {
    pub fn from_lines(start: Line, middle: Line, end: Line) -> LineSegment {
        LineSegment {
            start,
            middle,
            end,
            precalculated_start_point: OnceCell::new(),
            precalculated_end_point: OnceCell::new(),
        }
    }

    pub fn new(polyline: &Polyline, no: usize) -> LineSegment {
        assert!(
            no > 0 && no + 1 < polyline.lines.len(),
            "LineSegment from Polyline: no out of range"
        );

        LineSegment::from_lines(
            polyline.lines[no - 1],
            polyline.lines[no],
            polyline.lines[no + 1],
        )
    }

    pub fn from_shape<S: PolylineShapeOps + ?Sized>(shape: &S, no: usize) -> LineSegment {
        let line_count = shape.border_line_count();

        assert!(
            no < line_count,
            "LineSegment from TileShape: no out of range"
        );

        let start = shape.border_line(if no == 0 { line_count - 1 } else { no - 1 });
        let end = shape.border_line(if no == line_count - 1 { 0 } else { no + 1 });

        LineSegment::from_lines(start, shape.border_line(no), end)
    }

    pub fn start_point(&self) -> Point {
        self.precalculated_start_point
            .get_or_init(|| self.middle.intersection(&self.start))
            .clone()
    }

    pub fn end_point(&self) -> Point {
        self.precalculated_end_point
            .get_or_init(|| self.middle.intersection(&self.end))
            .clone()
    }

    pub fn start_point_approx(&self) -> FloatPoint {
        match self.precalculated_start_point.get() {
            Some(p) => p.to_float(),
            None => self.start.intersection_approx(&self.middle),
        }
    }

    pub fn end_point_approx(&self) -> FloatPoint {
        match self.precalculated_end_point.get() {
            Some(p) => p.to_float(),
            None => self.end.intersection_approx(&self.middle),
        }
    }

    pub fn line(&self) -> Line {
        self.middle
    }

    pub fn start_closing_line(&self) -> Line {
        self.start
    }

    pub fn end_closing_line(&self) -> Line {
        self.end
    }

    pub fn opposite(&self) -> LineSegment {
        LineSegment::from_lines(
            self.end.opposite(),
            self.middle.opposite(),
            self.start.opposite(),
        )
    }

    pub fn to_polyline(&self) -> Polyline {
        Polyline::from_lines(vec![self.start, self.middle, self.end])
    }

    pub fn to_simplex(&self) -> Simplex {
        let first = if self.end_point().side_of_line(&self.start) == Side::OnTheRight {
            self.start.opposite()
        } else {
            self.start
        };

        let last = if self.start_point().side_of_line(&self.end) == Side::OnTheRight {
            self.end.opposite()
        } else {
            self.end
        };

        Simplex::get_instance(vec![first, self.middle, self.middle.opposite(), last])
    }

    pub fn split_line(&self, point: &Point) -> Option<Line> {
        if !self.contains(point) {
            return None;
        }

        let rational = match point {
            Point::Int(_) => {
                return Line::with_direction(point, &self.middle.direction().turn_45_degree(2))
                    .ok();
            }
            Point::Rational(r) => r,
        };

        if self.start.side_of(point) == Side::Collinear {
            return Some(self.start);
        }

        if self.end.side_of(point) == Side::Collinear {
            return Some(self.end);
        }

        let (x, y, z) = rational.coordinates();
        let base_x = x / z;
        let base_y = y / z;

        if !within_crit(&base_x) || !within_crit(&base_y) {
            return None;
        }

        for (offset_x, offset_y) in [(0, 0), (1, 0), (0, 1), (-1, 0), (0, -1)] {
            let ax = &base_x + big(offset_x);
            let ay = &base_y + big(offset_y);

            if !within_crit(&ax) || !within_crit(&ay) {
                continue;
            }

            let dx: BigInt = x - &ax * z;
            let dy: BigInt = y - &ay * z;
            let divisor = dx.gcd(&dy);

            if divisor.is_zero() {
                continue;
            }

            let dx = dx / &divisor;
            let dy = dy / &divisor;

            for sign in [1, -1] {
                let bx = &ax + &dx * big(sign);
                let by = &ay + &dy * big(sign);

                if !within_crit(&bx) || !within_crit(&by) {
                    continue;
                }

                let cap = Line::from_coordinates(
                    int_value(&ax),
                    int_value(&ay),
                    int_value(&bx),
                    int_value(&by),
                );

                if !self.middle.is_parallel(&cap) && self.middle.intersection(&cap) == *point {
                    return Some(cap);
                }
            }
        }

        None
    }

    pub fn contains(&self, point: &Point) -> bool {
        if point.is_infinite() {
            return false;
        }

        if self.middle.side_of(point) != Side::Collinear {
            return false;
        }

        let first = self.start_point();
        let last = self.end_point();
        let sign = |o: Ordering| o as i32;

        sign(point.compare_x(&first)) * sign(point.compare_x(&last)) <= 0
            && sign(point.compare_y(&first)) * sign(point.compare_y(&last)) <= 0
    }

    pub fn bounding_box(&self) -> IntBox {
        let start_corner = self.middle.intersection_approx(&self.start);
        let end_corner = self.middle.intersection_approx(&self.end);
        let llx = java_min(start_corner.x, end_corner.x);
        let lly = java_min(start_corner.y, end_corner.y);
        let urx = java_max(start_corner.x, end_corner.x);
        let ury = java_max(start_corner.y, end_corner.y);

        IntBox::new(floor_i32(llx), floor_i32(lly), ceil_i32(urx), ceil_i32(ury))
    }

    pub fn bounding_octagon(&self) -> IntOctagon {
        let s = self.middle.intersection_approx(&self.start);
        let e = self.middle.intersection_approx(&self.end);

        IntOctagon::new(
            floor_i32(java_min(s.x, e.x)),
            floor_i32(java_min(s.y, e.y)),
            ceil_i32(java_max(s.x, e.x)),
            ceil_i32(java_max(s.y, e.y)),
            floor_i32(java_min(s.x - s.y, e.x - e.y)),
            ceil_i32(java_max(s.x - s.y, e.x - e.y)),
            floor_i32(java_min(s.x + s.y, e.x + e.y)),
            ceil_i32(java_max(s.x + s.y, e.x + e.y)),
        )
        .normalize()
    }

    pub fn change_length_approx(&self, new_length: f64) -> Result<LineSegment, GeometryError> {
        let new_end_point = self
            .start_point_approx()
            .change_length(self.end_point_approx(), new_length);
        let perpendicular: Direction = self.middle.direction().turn_45_degree(2);
        let new_end_line =
            Line::with_direction(&Point::Int(new_end_point.round()), &perpendicular)?;

        Ok(LineSegment::from_lines(
            self.start,
            self.middle,
            new_end_line,
        ))
    }

    pub fn intersection(&self, other: &LineSegment) -> Vec<Line> {
        if !self.bounding_box().intersects(&other.bounding_box()) {
            return Vec::new();
        }

        let start_side = self.start_point().side_of_line(&other.middle);
        let end_side = self.end_point().side_of_line(&other.middle);

        if start_side == Side::Collinear && end_side == Side::Collinear {
            let this_sorted = self.sort_endpoints_in_xy();
            let other_sorted = other.sort_endpoints_in_xy();

            let (left, right) = if this_sorted
                .start_point()
                .compare_xy(&other_sorted.start_point())
                != Ordering::Greater
            {
                (this_sorted, other_sorted)
            } else {
                (other_sorted, this_sorted)
            };

            return match left.end_point().compare_xy(&right.start_point()) {
                Ordering::Less => Vec::new(),
                Ordering::Equal => vec![left.end],
                Ordering::Greater => {
                    let second =
                        if right.end_point().compare_xy(&left.end_point()) != Ordering::Less {
                            left.end
                        } else {
                            right.end
                        };

                    vec![right.start, second]
                }
            };
        }

        if start_side == end_side
            || other.start_point().side_of_line(&self.middle)
                == other.end_point().side_of_line(&self.middle)
        {
            return Vec::new();
        }

        vec![other.middle]
    }

    pub fn intersects(&self, other: &LineSegment) -> bool {
        !self.intersection(other).is_empty()
    }

    pub fn overlaps(&self, other: &LineSegment) -> bool {
        self.intersection(other).len() > 1
    }

    pub fn stair_approximation(&self, width: f64, to_the_right: bool) -> Vec<IntPoint> {
        let start_point = self.start_point().to_float().round();
        let end_point = self.end_point().to_float().round();

        if start_point == end_point {
            return Vec::new();
        }

        if start_point.x == end_point.x || start_point.y == end_point.y {
            return vec![start_point, end_point];
        }

        let dx = end_point.x - start_point.x;
        let dy = end_point.y - start_point.y;
        let abs_dx = abs_i32(dx);
        let abs_dy = abs_i32(dy);
        let function_of_x = abs_dx >= abs_dy;

        let (stair_width, stair_count) = if function_of_x {
            let width = 1.max(round_i32((width * f64::from(abs_dx)) / f64::from(abs_dy)));
            let count = (abs_dx - 1) / width + 1;

            (
                if end_point.x < start_point.x {
                    -width
                } else {
                    width
                },
                count,
            )
        } else {
            let width = 1.max(round_i32((width * f64::from(abs_dy)) / f64::from(abs_dx)));
            let count = (abs_dy - 1) / width + 1;

            (
                if end_point.y < start_point.y {
                    -width
                } else {
                    width
                },
                count,
            )
        };

        let mut result = vec![start_point];
        let det = f64::from(dx) * f64::from(dy);
        let change_x_first = to_the_right && det > 0.0 || !to_the_right && det < 0.0;
        let mut prev_x = start_point.x;
        let mut prev_y = start_point.y;

        for i in 1..stair_count {
            let (current_x, current_y) = if function_of_x {
                let x = start_point.x + i * stair_width;

                (
                    x,
                    round_i32(self.middle.function_value_approx(f64::from(x))),
                )
            } else {
                let y = start_point.y + i * stair_width;

                (
                    round_i32(self.middle.function_in_y_value_approx(f64::from(y))),
                    y,
                )
            };

            result.push(if change_x_first {
                IntPoint::new(current_x, prev_y)
            } else {
                IntPoint::new(prev_x, current_y)
            });
            result.push(IntPoint::new(current_x, current_y));
            prev_x = current_x;
            prev_y = current_y;
        }

        result.push(if change_x_first {
            IntPoint::new(end_point.x, prev_y)
        } else {
            IntPoint::new(prev_x, end_point.y)
        });
        result.push(end_point);

        result
    }

    pub fn stair_approximation_45(&self, width: f64, to_the_right: bool) -> Vec<IntPoint> {
        let start_point = self.start_point().to_float().round();
        let end_point = self.end_point().to_float().round();

        if start_point == end_point {
            return Vec::new();
        }

        let delta = end_point.difference_by(start_point);

        if Vector::Int(delta).is_multiple_of_45_degree() {
            return vec![start_point, end_point];
        }

        let abs_x = abs_i32(delta.x);
        let abs_y = abs_i32(delta.y);
        let function_of_x = abs_x >= abs_y;
        let det = f64::from(delta.x) * f64::from(delta.y);

        let (stair_width, stair_count) = if function_of_x {
            let width = 1.max(round_i32((width * f64::from(abs_x)) / f64::from(abs_y)));
            let count = (abs_x - 1) / width + 1;

            (
                if end_point.x < start_point.x {
                    -width
                } else {
                    width
                },
                count,
            )
        } else {
            let width = 1.max(round_i32((width * f64::from(abs_y)) / f64::from(abs_x)));
            let count = (abs_x - 1) / width + 1;

            (
                if end_point.y < start_point.y {
                    -width
                } else {
                    width
                },
                count,
            )
        };

        let mut result = vec![start_point];
        let mut prev = start_point;
        let step_sign = stair_width.signum();

        for i in 1..=stair_count {
            let current = if i == stair_count {
                end_point
            } else if function_of_x {
                let x = start_point.x + i * stair_width;

                IntPoint::new(
                    x,
                    round_i32(self.middle.function_value_approx(f64::from(x))),
                )
            } else {
                let y = start_point.y + i * stair_width;

                IntPoint::new(
                    round_i32(self.middle.function_in_y_value_approx(f64::from(y))),
                    y,
                )
            };

            let (current_x, current_y) = if function_of_x {
                let diagonal_first = to_the_right && det < 0.0 || !to_the_right && det > 0.0;
                let shift = step_sign * abs_i32(current.y - prev.y);

                if diagonal_first {
                    (prev.x + shift, current.y)
                } else {
                    (current.x - shift, prev.y)
                }
            } else {
                let diagonal_first = to_the_right && det > 0.0 || !to_the_right && det < 0.0;
                let shift = step_sign * abs_i32(current.x - prev.x);

                if diagonal_first {
                    (current.x, prev.y + shift)
                } else {
                    (prev.x, current.y - shift)
                }
            };

            result.push(IntPoint::new(current_x, current_y));
            result.push(current);
            prev = current;
        }

        result
    }

    pub fn border_intersections(&self, shape: &TileShape) -> Vec<usize> {
        if !self.bounding_box().intersects(&shape.bounding_box()) {
            return Vec::new();
        }

        let edge_count = shape.border_line_count();
        let mut prev_line = shape.border_line(edge_count - 1);
        let mut current_line = shape.border_line(0);
        let mut result: Vec<usize> = Vec::with_capacity(2);
        let mut intersections: Vec<Point> = Vec::with_capacity(2);
        let line_start = self.start_point();
        let line_end = self.end_point();

        for edge_line_no in 0..edge_count {
            let next_line = shape.border_line(if edge_line_no == edge_count - 1 {
                0
            } else {
                edge_line_no + 1
            });
            let start_side = current_line.side_of(&line_start);
            let end_side = current_line.side_of(&line_end);

            if start_side == Side::OnTheLeft && end_side == Side::OnTheLeft {
                return Vec::new();
            }

            if start_side == Side::Collinear && end_side != Side::OnTheRight {
                return Vec::new();
            }

            if end_side == Side::Collinear && start_side != Side::OnTheRight {
                return Vec::new();
            }

            if start_side != Side::OnTheRight || end_side != Side::OnTheRight {
                let is = self.middle.intersection(&current_line);
                let prev_side_of_is = prev_line.side_of(&is);
                let next_side_of_is = next_line.side_of(&is);

                if prev_side_of_is != Side::OnTheLeft && next_side_of_is != Side::OnTheLeft {
                    if prev_side_of_is == Side::Collinear {
                        let prev_prev_corner = shape.corner(if edge_line_no == 0 {
                            edge_count - 1
                        } else {
                            edge_line_no - 1
                        });
                        let next_corner = shape.corner(if edge_line_no == edge_count - 1 {
                            0
                        } else {
                            edge_line_no + 1
                        });
                        let prev_prev_side = self.middle.side_of(&prev_prev_corner);
                        let next_side = self.middle.side_of(&next_corner);

                        if prev_prev_side == Side::Collinear
                            || next_side == Side::Collinear
                            || prev_prev_side == next_side
                        {
                            return Vec::new();
                        }
                    }

                    if next_side_of_is == Side::Collinear {
                        let prev_corner = shape.corner(edge_line_no);
                        let next_next_corner = shape.corner(if edge_line_no + 2 == edge_count {
                            0
                        } else if edge_line_no + 1 == edge_count {
                            1
                        } else {
                            edge_line_no + 2
                        });
                        let prev_side = self.middle.side_of(&prev_corner);
                        let next_next_side = self.middle.side_of(&next_next_corner);

                        if prev_side == Side::Collinear
                            || next_next_side == Side::Collinear
                            || prev_side == next_next_side
                        {
                            return Vec::new();
                        }
                    }

                    if !intersections.contains(&is) && result.len() < 2 {
                        result.push(edge_line_no);
                        intersections.push(is);
                    }
                }
            }

            prev_line = current_line;
            current_line = next_line;
        }

        if result.len() == 2 {
            let is0 = intersections[0].to_float();
            let is1 = intersections[1].to_float();
            let current_start = line_start.to_float();

            if current_start.distance_square(is1) < current_start.distance_square(is0) {
                result.swap(0, 1);
            }
        }

        result
    }

    pub fn sort_endpoints_in_xy(&self) -> LineSegment {
        if self.start_point().compare_xy(&self.end_point()) != Ordering::Greater {
            return self.clone();
        }

        LineSegment {
            start: self.end,
            middle: self.middle,
            end: self.start,
            precalculated_start_point: self.precalculated_end_point.clone(),
            precalculated_end_point: self.precalculated_start_point.clone(),
        }
    }
}
