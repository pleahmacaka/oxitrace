// ported from: geometry/planar/FloatPoint.java

use crate::basics::Side;
use crate::direction::Direction;
use crate::float_line::FloatLine;
use crate::int_box::IntBox;
use crate::int_octagon::IntOctagon;
use crate::java::{ceil_i32, floor_i32, rint, round_i32};
use crate::line::Line;
use crate::point::IntPoint;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct FloatPoint {
    pub x: f64,
    pub y: f64,
}

impl FloatPoint {
    pub const ZERO: FloatPoint = FloatPoint { x: 0.0, y: 0.0 };

    pub const fn new(x: f64, y: f64) -> FloatPoint {
        FloatPoint { x, y }
    }

    pub fn bounding_octagon(points: &[FloatPoint]) -> IntOctagon {
        let mut min_x = f64::from(i32::MAX);
        let mut min_y = f64::from(i32::MAX);
        let mut max_x = f64::from(i32::MIN);
        let mut max_y = f64::from(i32::MIN);
        let mut min_ul = f64::from(i32::MAX);
        let mut max_lr = f64::from(i32::MIN);
        let mut min_ll = f64::from(i32::MAX);
        let mut max_ur = f64::from(i32::MIN);

        for p in points {
            min_x = java_min(min_x, p.x);
            min_y = java_min(min_y, p.y);
            max_x = java_max(max_x, p.x);
            max_y = java_max(max_y, p.y);

            let difference = p.x - p.y;
            min_ul = java_min(min_ul, difference);
            max_lr = java_max(max_lr, difference);

            let sum = p.x + p.y;
            min_ll = java_min(min_ll, sum);
            max_ur = java_max(max_ur, sum);
        }

        IntOctagon::new(
            floor_i32(min_x),
            floor_i32(min_y),
            ceil_i32(max_x),
            ceil_i32(max_y),
            floor_i32(min_ul),
            ceil_i32(max_lr),
            floor_i32(min_ll),
            ceil_i32(max_ur),
        )
    }

    pub fn size_square(self) -> f64 {
        self.x * self.x + self.y * self.y
    }

    pub fn size(self) -> f64 {
        self.size_square().sqrt()
    }

    pub fn distance_square(self, other: FloatPoint) -> f64 {
        let dx = other.x - self.x;
        let dy = other.y - self.y;

        dx * dx + dy * dy
    }

    pub fn distance(self, other: FloatPoint) -> f64 {
        self.distance_square(other).sqrt()
    }

    pub fn weighted_distance(self, other: FloatPoint, horizontal: f64, vertical: f64) -> f64 {
        let dx = (self.x - other.x) * horizontal;
        let dy = (self.y - other.y) * vertical;

        (dx * dx + dy * dy).sqrt()
    }

    pub fn round(self) -> IntPoint {
        IntPoint::new(round_i32(self.x), round_i32(self.y))
    }

    pub fn round_to_the_right(self, dir: &Direction) -> IntPoint {
        let v = dir.vector().to_float();

        let x = if v.y > 0.0 {
            ceil_i32(self.x)
        } else if v.y < 0.0 {
            floor_i32(self.x)
        } else {
            round_i32(self.x)
        };

        let y = if v.x > 0.0 {
            floor_i32(self.y)
        } else if v.x < 0.0 {
            ceil_i32(self.y)
        } else {
            round_i32(self.y)
        };

        IntPoint::new(x, y)
    }

    pub fn round_to_the_left(self, dir: &Direction) -> IntPoint {
        let v = dir.vector().to_float();

        let x = if v.y > 0.0 {
            floor_i32(self.x)
        } else if v.y < 0.0 {
            ceil_i32(self.x)
        } else {
            round_i32(self.x)
        };

        let y = if v.x > 0.0 {
            ceil_i32(self.y)
        } else if v.x < 0.0 {
            floor_i32(self.y)
        } else {
            round_i32(self.y)
        };

        IntPoint::new(x, y)
    }

    pub fn round_to_grid(self, horizontal: i32, vertical: i32) -> IntPoint {
        let x = if horizontal > 0 {
            rint(self.x / f64::from(horizontal)) * f64::from(horizontal)
        } else {
            self.x
        };

        let y = if vertical > 0 {
            rint(self.y / f64::from(vertical)) * f64::from(vertical)
        } else {
            self.y
        };

        IntPoint::new(x as i32, y as i32)
    }

    pub fn subtract(self, other: FloatPoint) -> FloatPoint {
        FloatPoint::new(self.x - other.x, self.y - other.y)
    }

    pub fn projection_approx(self, line: &Line) -> FloatPoint {
        FloatLine::new(line.a.to_float(), line.b.to_float()).perpendicular_projection(self)
    }

    pub fn scalar_product(self, p1: FloatPoint, p2: FloatPoint) -> f64 {
        let dx1 = p1.x - self.x;
        let dx2 = p2.x - self.x;
        let dy1 = p1.y - self.y;
        let dy2 = p2.y - self.y;

        dx1 * dx2 + dy1 * dy2
    }

    pub fn change_size(self, new_size: f64) -> FloatPoint {
        if self.x == 0.0 && self.y == 0.0 {
            return self;
        }

        let length = (self.x * self.x + self.y * self.y).sqrt();

        FloatPoint::new((self.x * new_size) / length, (self.y * new_size) / length)
    }

    pub fn change_length(self, to: FloatPoint, new_length: f64) -> FloatPoint {
        let dx = to.x - self.x;
        let dy = to.y - self.y;

        if dx == 0.0 && dy == 0.0 {
            return to;
        }

        let length = (dx * dx + dy * dy).sqrt();

        FloatPoint::new(
            self.x + (dx * new_length) / length,
            self.y + (dy * new_length) / length,
        )
    }

    pub fn middle_point(self, to: FloatPoint) -> FloatPoint {
        FloatPoint::new(0.5 * (self.x + to.x), 0.5 * (self.y + to.y))
    }

    pub fn side_of(self, p1: FloatPoint, p2: FloatPoint) -> Side {
        let d21x = p2.x - p1.x;
        let d21y = p2.y - p1.y;
        let d01x = self.x - p1.x;
        let d01y = self.y - p1.y;

        Side::of(d21x * d01y - d21y * d01x)
    }

    pub fn rotate(self, angle: f64, pole: FloatPoint) -> FloatPoint {
        if angle == 0.0 {
            return self;
        }

        let dx = self.x - pole.x;
        let dy = self.y - pole.y;
        let sin = angle.sin();
        let cos = angle.cos();

        FloatPoint::new(
            pole.x + (dx * cos - dy * sin),
            pole.y + (dx * sin + dy * cos),
        )
    }

    pub fn turn_90_degree(self, factor: i32) -> FloatPoint {
        match factor.rem_euclid(4) {
            0 => self,
            1 => FloatPoint::new(-self.y, self.x),
            2 => FloatPoint::new(-self.x, -self.y),
            _ => FloatPoint::new(self.y, -self.x),
        }
    }

    pub fn turn_90_degree_around(self, factor: i32, pole: FloatPoint) -> FloatPoint {
        pole + self.subtract(pole).turn_90_degree(factor)
    }

    pub fn is_contained_in_box(self, p1: FloatPoint, p2: FloatPoint, tolerance: f64) -> bool {
        let (min_x, max_x) = if p1.x < p2.x {
            (p1.x, p2.x)
        } else {
            (p2.x, p1.x)
        };

        if self.x < min_x - tolerance || self.x > max_x + tolerance {
            return false;
        }

        let (min_y, max_y) = if p1.y < p2.y {
            (p1.y, p2.y)
        } else {
            (p2.y, p1.y)
        };

        self.y >= min_y - tolerance && self.y <= max_y + tolerance
    }

    pub fn bounding_box(self) -> IntBox {
        IntBox::from_corners(
            IntPoint::new(floor_i32(self.x), floor_i32(self.y)),
            IntPoint::new(ceil_i32(self.x), ceil_i32(self.y)),
        )
    }

    pub fn tangential_points(self, to: FloatPoint, distance: f64) -> Option<[FloatPoint; 2]> {
        let turned = (self.y - to.y).abs() > (self.x - to.x).abs();

        let (pole, center) = if turned {
            (
                FloatPoint::new(-self.y, self.x),
                FloatPoint::new(-to.y, to.x),
            )
        } else {
            (self, to)
        };

        let dx = pole.x - center.x;
        let dy = pole.y - center.y;
        let dx_square = dx * dx;
        let dy_square = dy * dy;
        let dist_square = dx_square + dy_square;
        let radius_square = distance * distance;
        let discriminant = radius_square * dy_square - (radius_square - dx_square) * dist_square;

        if discriminant <= 0.0 {
            return None;
        }

        let root = discriminant.sqrt();
        let a1 = radius_square * dy;
        let dy1 = (a1 + distance * root) / dist_square;
        let dy2 = (a1 - distance * root) / dist_square;
        let first_y = dy1 + center.y;
        let first_x = (radius_square - dy * dy1) / dx + center.x;
        let second_y = dy2 + center.y;
        let second_x = (radius_square - dy * dy2) / dx + center.x;

        if turned {
            Some([
                FloatPoint::new(first_y, -first_x),
                FloatPoint::new(second_y, -second_x),
            ])
        } else {
            Some([
                FloatPoint::new(first_x, first_y),
                FloatPoint::new(second_x, second_y),
            ])
        }
    }

    pub fn left_tangential_point(self, to: FloatPoint, distance: f64) -> Option<FloatPoint> {
        let points = self.tangential_points(to, distance)?;

        if to.side_of(self, points[0]) == Side::OnTheRight {
            Some(points[0])
        } else {
            Some(points[1])
        }
    }

    pub fn right_tangential_point(self, to: FloatPoint, distance: f64) -> Option<FloatPoint> {
        let points = self.tangential_points(to, distance)?;

        if to.side_of(self, points[0]) == Side::OnTheLeft {
            Some(points[0])
        } else {
            Some(points[1])
        }
    }

    pub fn circle_center(self, p1: FloatPoint, p2: FloatPoint) -> FloatPoint {
        let slope1 = (p1.y - self.y) / (p1.x - self.x);
        let slope2 = (p2.y - p1.y) / (p2.x - p1.x);
        let center_x = (slope1 * slope2 * (self.y - p2.y) + slope2 * (self.x + p1.x)
            - slope1 * (p1.x + p2.x))
            / (2.0 * (slope2 - slope1));
        let center_y = (0.5 * (self.x + p1.x) - center_x) / slope1 + 0.5 * (self.y + p1.y);

        FloatPoint::new(center_x, center_y)
    }

    pub fn inside_circle(self, p1: FloatPoint, p2: FloatPoint, p3: FloatPoint) -> bool {
        let center = p1.circle_center(p2, p3);
        let radius_square = center.distance_square(p1);

        self.distance_square(center) < radius_square - 1.0
    }
}

pub(crate) fn java_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

pub(crate) fn java_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

impl std::ops::Add for FloatPoint {
    type Output = FloatPoint;

    fn add(self, other: FloatPoint) -> FloatPoint {
        FloatPoint::new(self.x + other.x, self.y + other.y)
    }
}
