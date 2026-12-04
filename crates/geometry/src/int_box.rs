// ported from: geometry/planar/IntBox.java

use crate::GeometryError;
use crate::basics::{CRIT_INT, Side};
use crate::circle::Circle;
use crate::direction::Direction;
use crate::float_point::{FloatPoint, java_max};
use crate::int_octagon::IntOctagon;
use crate::java::{ceil_i32, round_i32};
use crate::line::Line;
use crate::point::{IntPoint, Point};
use crate::simplex::Simplex;
use crate::tile_shape::TileShape;
use crate::vector::Vector;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IntBox {
    pub ll: IntPoint,
    pub ur: IntPoint,
}

impl IntBox {
    pub const EMPTY: IntBox = IntBox::new(CRIT_INT, CRIT_INT, -CRIT_INT, -CRIT_INT);

    pub const fn new(llx: i32, lly: i32, urx: i32, ury: i32) -> IntBox {
        IntBox {
            ll: IntPoint::new(llx, lly),
            ur: IntPoint::new(urx, ury),
        }
    }

    pub const fn from_corners(ll: IntPoint, ur: IntPoint) -> IntBox {
        IntBox { ll, ur }
    }

    pub fn is_empty(&self) -> bool {
        self.ll.x > self.ur.x || self.ll.y > self.ur.y
    }

    pub fn border_line_count(&self) -> usize {
        4
    }

    pub fn width(&self) -> i32 {
        self.ur.x - self.ll.x
    }

    pub fn height(&self) -> i32 {
        self.ur.y - self.ll.y
    }

    pub fn max_width(&self) -> f64 {
        f64::from(self.width().max(self.height()))
    }

    pub fn min_width(&self) -> f64 {
        f64::from(self.width().min(self.height()))
    }

    pub fn area(&self) -> f64 {
        f64::from(self.width()) * f64::from(self.height())
    }

    pub fn circumference(&self) -> f64 {
        f64::from(2 * (self.width() + self.height()))
    }

    pub fn corner(&self, no: usize) -> IntPoint {
        match no {
            0 => self.ll,
            1 => IntPoint::new(self.ur.x, self.ll.y),
            2 => self.ur,
            3 => IntPoint::new(self.ll.x, self.ur.y),
            _ => panic!("IntBox.corner: no out of range"),
        }
    }

    pub fn dimension(&self) -> i32 {
        if self.is_empty() {
            -1
        } else if self.ll == self.ur {
            0
        } else if self.ur.x == self.ll.x || self.ll.y == self.ur.y {
            1
        } else {
            2
        }
    }

    pub fn contains_inside_int(&self, point: IntPoint) -> bool {
        point.x > self.ll.x && point.x < self.ur.x && point.y > self.ll.y && point.y < self.ur.y
    }

    pub fn nearest_point(&self, from: FloatPoint) -> FloatPoint {
        let clamp = |value: f64, low: i32, high: i32| {
            if value <= f64::from(low) {
                f64::from(low)
            } else if value >= f64::from(high) {
                f64::from(high)
            } else {
                value
            }
        };

        FloatPoint::new(
            clamp(from.x, self.ll.x, self.ur.x),
            clamp(from.y, self.ll.y, self.ur.y),
        )
    }

    pub fn nearest_border_projections(
        &self,
        point: IntPoint,
        max_result_points: i32,
    ) -> Vec<IntPoint> {
        if max_result_points <= 0 {
            return Vec::new();
        }

        let max_result_points = max_result_points.min(2);
        let lower_horizontal = point.x - self.ll.x;
        let upper_horizontal = self.ur.x - point.x;
        let lower_vertical = point.y - self.ll.y;
        let upper_vertical = self.ur.y - point.y;

        let (mut min_diff, mut second_min_diff, mut nearest, mut second) =
            if lower_horizontal <= upper_horizontal {
                (
                    lower_horizontal,
                    upper_horizontal,
                    IntPoint::new(self.ll.x, point.y),
                    IntPoint::new(self.ur.x, point.y),
                )
            } else {
                (
                    upper_horizontal,
                    lower_horizontal,
                    IntPoint::new(self.ur.x, point.y),
                    IntPoint::new(self.ll.x, point.y),
                )
            };

        for (difference, candidate) in [
            (lower_vertical, IntPoint::new(point.x, self.ll.y)),
            (upper_vertical, IntPoint::new(point.x, self.ur.y)),
        ] {
            if difference < min_diff {
                second_min_diff = min_diff;
                min_diff = difference;
                second = nearest;
                nearest = candidate;
            } else if difference < second_min_diff {
                second_min_diff = difference;
                second = candidate;
            }
        }

        let mut result = vec![nearest];

        if max_result_points > 1 {
            result.push(second);
        }

        result
    }

    pub fn distance(&self, from: FloatPoint) -> f64 {
        from.distance(self.nearest_point(from))
    }

    pub fn weighted_distance(&self, other: &IntBox, horizontal: f64, vertical: f64) -> f64 {
        let max_ll_x = f64::from(self.ll.x.max(other.ll.x));
        let max_ll_y = f64::from(self.ll.y.max(other.ll.y));
        let min_ur_x = f64::from(self.ur.x.min(other.ur.x));
        let min_ur_y = f64::from(self.ur.y.min(other.ur.y));

        if min_ur_x >= max_ll_x {
            java_max(vertical * (max_ll_y - min_ur_y), 0.0)
        } else if min_ur_y >= max_ll_y {
            java_max(horizontal * (max_ll_x - min_ur_x), 0.0)
        } else {
            let dx = (max_ll_x - min_ur_x) * horizontal;
            let dy = (max_ll_y - min_ur_y) * vertical;

            (dx * dx + dy * dy).sqrt()
        }
    }

    pub fn id(&self) -> i32 {
        31i32.wrapping_mul(self.ll.id()).wrapping_add(self.ur.id())
    }

    pub fn bounding_octagon(&self) -> IntOctagon {
        self.to_int_octagon()
    }

    pub fn union(&self, other: &IntBox) -> IntBox {
        IntBox::new(
            self.ll.x.min(other.ll.x),
            self.ll.y.min(other.ll.y),
            self.ur.x.max(other.ur.x),
            self.ur.y.max(other.ur.y),
        )
    }

    pub fn union_octagon(&self, other: &IntOctagon) -> IntOctagon {
        other.union_octagon(&self.to_int_octagon())
    }

    pub fn intersection(&self, other: &IntBox) -> IntBox {
        if other.ll.x > self.ur.x
            || other.ll.y > self.ur.y
            || self.ll.x > other.ur.x
            || self.ll.y > other.ur.y
        {
            return IntBox::EMPTY;
        }

        IntBox::new(
            self.ll.x.max(other.ll.x),
            self.ll.y.max(other.ll.y),
            self.ur.x.min(other.ur.x),
            self.ur.y.min(other.ur.y),
        )
    }

    pub fn intersection_octagon(&self, other: &IntOctagon) -> IntOctagon {
        other.intersection_octagon(&self.to_int_octagon())
    }

    pub fn intersection_simplex(&self, other: &Simplex) -> Simplex {
        other.intersection_simplex(&self.to_simplex())
    }

    pub fn intersects(&self, other: &IntBox) -> bool {
        other.ll.x <= self.ur.x
            && other.ll.y <= self.ur.y
            && self.ll.x <= other.ur.x
            && self.ll.y <= other.ur.y
    }

    pub fn intersects_octagon(&self, other: &IntOctagon) -> bool {
        other.intersects_octagon(&self.to_int_octagon())
    }

    pub fn intersects_simplex(&self, other: &Simplex) -> bool {
        other.intersects_simplex(&self.to_simplex())
    }

    pub fn intersects_circle(&self, other: &Circle) -> bool {
        other.intersects_box(self)
    }

    pub fn overlaps(&self, other: &IntBox) -> bool {
        other.ll.x < self.ur.x
            && other.ll.y < self.ur.y
            && self.ll.x < other.ur.x
            && self.ll.y < other.ur.y
    }

    pub fn enlarge(&self, offset: f64) -> IntOctagon {
        self.bounding_octagon().offset(offset)
    }

    pub fn translate_by(&self, vector: &Vector) -> Result<IntBox, GeometryError> {
        if *vector == Vector::ZERO {
            return Ok(*self);
        }

        let translation = vector.to_integer_exact()?;

        Ok(IntBox::from_corners(
            self.ll.translate_by(translation),
            self.ur.translate_by(translation),
        ))
    }

    pub fn turn_90_degree(&self, factor: i32, pole: IntPoint) -> IntBox {
        let turn = |p: IntPoint| {
            Point::Int(p)
                .turn_90_degree(factor, &Point::Int(pole))
                .as_int()
                .unwrap_or(p)
        };

        let p1 = turn(self.ll);
        let p2 = turn(self.ur);

        IntBox::new(
            p1.x.min(p2.x),
            p1.y.min(p2.y),
            p1.x.max(p2.x),
            p1.y.max(p2.y),
        )
    }

    pub fn border_line(&self, no: usize) -> Line {
        match no {
            0 => Line::from_coordinates(0, self.ll.y, 1, self.ll.y),
            1 => Line::from_coordinates(self.ur.x, 0, self.ur.x, 1),
            2 => Line::from_coordinates(0, self.ur.y, -1, self.ur.y),
            3 => Line::from_coordinates(self.ll.x, 0, self.ll.x, -1),
            _ => panic!("IntBox.borderLine: no out of range"),
        }
    }

    pub fn offset(&self, dist: f64) -> IntBox {
        if dist == 0.0 || self.is_empty() {
            return *self;
        }

        let d = round_i32(dist);

        IntBox::new(self.ll.x - d, self.ll.y - d, self.ur.x + d, self.ur.y + d)
    }

    pub fn horizontal_offset(&self, dist: f64) -> IntBox {
        if dist == 0.0 || self.is_empty() {
            return *self;
        }

        let d = round_i32(dist);

        IntBox::new(self.ll.x - d, self.ll.y, self.ur.x + d, self.ur.y)
    }

    pub fn vertical_offset(&self, dist: f64) -> IntBox {
        if dist == 0.0 || self.is_empty() {
            return *self;
        }

        let d = round_i32(dist);

        IntBox::new(self.ll.x, self.ll.y - d, self.ur.x, self.ur.y + d)
    }

    pub fn shrink_by(&self, width: i32) -> IntBox {
        let (llx, urx) = if 2 * width <= self.ur.x - self.ll.x {
            (self.ll.x + width, self.ur.x - width)
        } else {
            let middle = (self.ll.x + self.ur.x) / 2;

            (middle, middle)
        };

        let (lly, ury) = if 2 * width <= self.ur.y - self.ll.y {
            (self.ll.y + width, self.ur.y - width)
        } else {
            let middle = (self.ll.y + self.ur.y) / 2;

            (middle, middle)
        };

        IntBox::new(llx, lly, urx, ury)
    }

    pub fn compare(&self, other: &IntBox, edge_index: usize) -> Side {
        let ordered = |a: i32, b: i32| {
            if a > b {
                Side::OnTheLeft
            } else if a < b {
                Side::OnTheRight
            } else {
                Side::Collinear
            }
        };

        match edge_index {
            0 => ordered(self.ll.y, other.ll.y),
            1 => ordered(other.ur.x, self.ur.x),
            2 => ordered(other.ur.y, self.ur.y),
            3 => ordered(self.ll.x, other.ll.x),
            _ => panic!("IntBox.compare: edgeIndex out of range"),
        }
    }

    pub fn compare_octagon(&self, other: &IntOctagon, edge_index: usize) -> Side {
        self.to_int_octagon().compare_octagon(other, edge_index)
    }

    pub fn to_int_octagon(&self) -> IntOctagon {
        IntOctagon::new(
            self.ll.x,
            self.ll.y,
            self.ur.x,
            self.ur.y,
            self.ll.x - self.ur.y,
            self.ur.x - self.ll.y,
            self.ll.x + self.ll.y,
            self.ur.x + self.ur.y,
        )
    }

    pub fn to_simplex(&self) -> Simplex {
        if self.is_empty() {
            return Simplex::new(Vec::new());
        }

        let line = |p: IntPoint, d: Direction| {
            Line::new(p, p.translate_by(d.vector().as_int().unwrap_or_default()))
        };

        Simplex::new(vec![
            line(self.ll, Direction::RIGHT),
            line(self.ur, Direction::UP),
            line(self.ur, Direction::LEFT),
            line(self.ll, Direction::DOWN),
        ])
    }

    pub fn is_contained_in(&self, other: &IntBox) -> bool {
        if self.is_empty() || self == other {
            return true;
        }

        self.ll.x >= other.ll.x
            && self.ll.y >= other.ll.y
            && self.ur.x <= other.ur.x
            && self.ur.y <= other.ur.y
    }

    pub fn is_contained_in_octagon(&self, other: &IntOctagon) -> bool {
        other.contains_octagon(&self.to_int_octagon())
    }

    pub fn contains_in_interior(&self, other: &IntBox) -> bool {
        if other.is_empty() {
            return true;
        }

        other.ll.x > self.ll.x
            && other.ll.y > self.ll.y
            && other.ur.x < self.ur.x
            && other.ur.y < self.ur.y
    }

    pub fn nearest_part(&self, from: &IntBox) -> IntBox {
        let llx = if from.ll.x >= self.ll.x {
            from.ll.x
        } else {
            from.ur.x.min(self.ll.x)
        };
        let urx = if from.ur.x <= self.ur.x {
            from.ur.x
        } else {
            from.ll.x.max(self.ur.x)
        };
        let lly = if from.ll.y >= self.ll.y {
            from.ll.y
        } else {
            from.ur.y.min(self.ll.y)
        };
        let ury = if from.ur.y <= self.ur.y {
            from.ur.y
        } else {
            from.ll.y.max(self.ur.y)
        };

        IntBox::new(llx, lly, urx, ury)
    }

    pub fn divide_into_sections(&self, max_section_width: f64) -> Vec<IntBox> {
        if max_section_width <= 0.0 {
            return Vec::new();
        }

        let length = f64::from(self.ur.x - self.ll.x);
        let height = f64::from(self.ur.y - self.ll.y);
        let x_count = ceil_i32(length / max_section_width);
        let y_count = ceil_i32(height / max_section_width);
        let section_x = ceil_i32(length / f64::from(x_count));
        let section_y = ceil_i32(height / f64::from(y_count));
        let mut result = Vec::new();

        for j in 0..y_count {
            let lly = self.ll.y + j * section_y;
            let ury = if j == y_count - 1 {
                self.ur.y
            } else {
                lly + section_y
            };

            for i in 0..x_count {
                let llx = self.ll.x + i * section_x;
                let urx = if i == x_count - 1 {
                    self.ur.x
                } else {
                    llx + section_x
                };

                result.push(IntBox::new(llx, lly, urx, ury));
            }
        }

        result
    }

    pub fn cutout_from(&self, d: &IntBox) -> Vec<IntBox> {
        let c = self.intersection(d);

        if self.is_empty() || c.dimension() < self.dimension() {
            return vec![*d];
        }

        let mut result = [
            IntBox::new(d.ll.x, d.ll.y, c.ur.x, c.ll.y),
            IntBox::new(d.ll.x, c.ll.y, c.ll.x, d.ur.y),
            IntBox::new(c.ur.x, d.ll.y, d.ur.x, c.ur.y),
            IntBox::new(c.ll.x, c.ur.y, d.ur.x, d.ur.y),
        ];

        if c.ll.x - d.ll.x > c.ll.y - d.ll.y {
            let b = result[0];
            result[0] = IntBox::new(c.ll.x, b.ll.y, b.ur.x, b.ur.y);
            let b = result[1];
            result[1] = IntBox::new(b.ll.x, d.ll.y, b.ur.x, b.ur.y);
        }

        if d.ur.y - c.ur.y > c.ll.x - d.ll.x {
            let b = result[1];
            result[1] = IntBox::new(b.ll.x, b.ll.y, b.ur.x, c.ur.y);
            let b = result[3];
            result[3] = IntBox::new(d.ll.x, b.ll.y, b.ur.x, b.ur.y);
        }

        if d.ur.x - c.ur.x > d.ur.y - c.ur.y {
            let b = result[2];
            result[2] = IntBox::new(b.ll.x, b.ll.y, b.ur.x, d.ur.y);
            let b = result[3];
            result[3] = IntBox::new(b.ll.x, b.ll.y, c.ur.x, b.ur.y);
        }

        if c.ll.y - d.ll.y > d.ur.x - c.ur.x {
            let b = result[0];
            result[0] = IntBox::new(b.ll.x, b.ll.y, d.ur.x, b.ur.y);
            let b = result[2];
            result[2] = IntBox::new(b.ll.x, c.ll.y, b.ur.x, b.ur.y);
        }

        result.to_vec()
    }

    pub fn cutout_from_simplex(&self, simplex: &Simplex) -> Vec<Simplex> {
        self.to_simplex().cutout_from_simplex(simplex)
    }

    pub fn cutout_from_octagon(&self, oct: &IntOctagon) -> Vec<IntOctagon> {
        self.to_int_octagon().cutout_from_octagon(oct)
    }

    pub fn cutout(&self, shape: &TileShape) -> Vec<TileShape> {
        shape
            .cutout_from(&TileShape::Box(*self))
            .into_iter()
            .map(|t| t.simplify())
            .collect()
    }
}
