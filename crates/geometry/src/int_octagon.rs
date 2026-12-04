// ported from: geometry/planar/IntOctagon.java

use std::cmp::Ordering;

use crate::GeometryError;
use crate::basics::{CRIT_INT, SQRT2, Side};
use crate::circle::Circle;
use crate::direction::FortyfiveDegreeDirection;
use crate::float_point::FloatPoint;
use crate::int_box::IntBox;
use crate::java;
use crate::line::Line;
use crate::point::IntPoint;
use crate::simplex::Simplex;
use crate::tile_shape::TileShape;
use crate::vector::Vector;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct IntOctagon {
    pub lx: i32,
    pub ly: i32,
    pub rx: i32,
    pub uy: i32,
    pub ulx: i32,
    pub lrx: i32,
    pub llx: i32,
    pub urx: i32,
}

fn compare_lower(own: i32, other: i32) -> Side {
    if own > other {
        Side::OnTheLeft
    } else if own < other {
        Side::OnTheRight
    } else {
        Side::Collinear
    }
}

fn compare_upper(own: i32, other: i32) -> Side {
    compare_lower(other, own)
}

fn side_from(right: bool, left: bool) -> Side {
    if right {
        Side::OnTheRight
    } else if left {
        Side::OnTheLeft
    } else {
        Side::Collinear
    }
}

fn side_of_tolerance(value: f64, tolerance: f64) -> Side {
    side_from(value > tolerance, value < -tolerance)
}

impl IntOctagon {
    pub const EMPTY: IntOctagon = IntOctagon::new(
        CRIT_INT, CRIT_INT, -CRIT_INT, -CRIT_INT, CRIT_INT, -CRIT_INT, CRIT_INT, -CRIT_INT,
    );

    pub const fn new(
        lx: i32,
        ly: i32,
        rx: i32,
        uy: i32,
        ulx: i32,
        lrx: i32,
        llx: i32,
        urx: i32,
    ) -> IntOctagon {
        IntOctagon {
            lx,
            ly,
            rx,
            uy,
            ulx,
            lrx,
            llx,
            urx,
        }
    }

    pub fn is_empty(&self) -> bool {
        *self == IntOctagon::EMPTY
            || self.lx > self.rx
            || self.ly > self.uy
            || self.llx > self.urx
            || self.ulx > self.lrx
    }

    pub fn is_int_octagon(&self) -> bool {
        true
    }

    pub fn is_bounded(&self) -> bool {
        true
    }

    pub fn corner_is_bounded(&self, _no: usize) -> bool {
        true
    }

    pub fn bounding_box(&self) -> IntBox {
        IntBox::new(self.lx, self.ly, self.rx, self.uy)
    }

    pub fn bounding_octagon(&self) -> IntOctagon {
        *self
    }

    pub fn dimension(&self) -> i32 {
        if self.is_empty() {
            return -1;
        }

        if self.rx > self.lx && self.uy > self.ly && self.lrx > self.ulx && self.urx > self.llx {
            2
        } else if self.rx == self.lx && self.uy == self.ly {
            0
        } else {
            1
        }
    }

    pub fn corner(&self, no: usize) -> IntPoint {
        IntPoint::new(self.corner_x(no), self.corner_y(no))
    }

    pub fn id(&self) -> i32 {
        [
            self.rx, self.ly, self.uy, self.llx, self.urx, self.ulx, self.lrx,
        ]
        .into_iter()
        .fold(self.lx, |acc, v| acc.wrapping_mul(31).wrapping_add(v))
    }

    pub fn corner_y(&self, no: usize) -> i32 {
        match no {
            0 | 1 => self.ly,
            2 => self.rx - self.lrx,
            3 => self.urx - self.rx,
            4 | 5 => self.uy,
            6 => self.lx - self.ulx,
            7 => self.llx - self.lx,
            _ => panic!("IntOctagon.corner: no out of range"),
        }
    }

    pub fn corner_x(&self, no: usize) -> i32 {
        match no {
            0 => self.llx - self.ly,
            1 => self.lrx + self.ly,
            2 | 3 => self.rx,
            4 => self.urx - self.uy,
            5 => self.ulx + self.uy,
            6 | 7 => self.lx,
            _ => panic!("IntOctagon.corner: no out of range"),
        }
    }

    pub fn area(&self) -> f64 {
        let f = f64::from;

        let mut result = f(self.llx - self.ly) * f(self.ly - self.llx + self.lx);
        result += f(self.lrx + self.ly) * f(self.rx - self.lrx - self.ly);
        result += f(self.rx) * f(self.urx - 2 * self.rx - self.ly + self.uy + self.lrx);
        result += f(self.urx - self.uy) * f(self.uy - self.urx + self.rx);
        result += f(self.ulx + self.uy) * f(self.lx - self.ulx - self.uy);
        result += f(self.lx) * f(self.llx - 2 * self.lx - self.uy + self.ly + self.ulx);

        0.5 * result.abs()
    }

    pub fn border_line_count(&self) -> usize {
        8
    }

    pub fn border_line(&self, no: usize) -> Line {
        match no {
            0 => Line::from_coordinates(0, self.ly, 1, self.ly),
            1 => Line::from_coordinates(self.lrx, 0, self.lrx + 1, 1),
            2 => Line::from_coordinates(self.rx, 0, self.rx, 1),
            3 => Line::from_coordinates(self.urx, 0, self.urx - 1, 1),
            4 => Line::from_coordinates(0, self.uy, -1, self.uy),
            5 => Line::from_coordinates(self.ulx, 0, self.ulx - 1, -1),
            6 => Line::from_coordinates(self.lx, 0, self.lx, -1),
            7 => Line::from_coordinates(self.llx, 0, self.llx + 1, -1),
            _ => panic!("IntOctagon.borderLine: no out of range"),
        }
    }

    pub fn translate_by(&self, vector: &Vector) -> Result<IntOctagon, GeometryError> {
        if *vector == Vector::ZERO {
            return Ok(*self);
        }

        let v = vector.to_integer_exact()?;

        Ok(IntOctagon::new(
            self.lx + v.x,
            self.ly + v.y,
            self.rx + v.x,
            self.uy + v.y,
            self.ulx + v.x - v.y,
            self.lrx + v.x - v.y,
            self.llx + v.x + v.y,
            self.urx + v.x + v.y,
        ))
    }

    pub fn max_width(&self) -> f64 {
        let width1 = f64::from((self.rx - self.lx).max(self.uy - self.ly));
        let width2 = f64::from((self.urx - self.llx).max(self.lrx - self.ulx));

        width1.max(width2 / SQRT2)
    }

    pub fn min_width(&self) -> f64 {
        let width1 = f64::from((self.rx - self.lx).min(self.uy - self.ly));
        let width2 = f64::from((self.urx - self.llx).min(self.lrx - self.ulx));

        width1.min(width2 / SQRT2)
    }

    pub fn offset(&self, distance: f64) -> IntOctagon {
        let width = java::round_i32(distance);

        if width == 0 {
            return *self;
        }

        let dia_width = java::round_i32(SQRT2 * distance);

        IntOctagon::new(
            self.lx - width,
            self.ly - width,
            self.rx + width,
            self.uy + width,
            self.ulx - dia_width,
            self.lrx + dia_width,
            self.llx - dia_width,
            self.urx + dia_width,
        )
        .normalize()
    }

    pub fn enlarge(&self, offset: f64) -> IntOctagon {
        self.offset(offset)
    }

    pub fn contains_box(&self, other: &IntBox) -> bool {
        other.to_int_octagon().is_contained_in_octagon(self)
    }

    pub fn contains_octagon(&self, other: &IntOctagon) -> bool {
        other.is_contained_in_octagon(self)
    }

    pub fn contains_float(&self, point: FloatPoint) -> bool {
        if f64::from(self.lx) > point.x
            || f64::from(self.ly) > point.y
            || f64::from(self.rx) < point.x
            || f64::from(self.uy) < point.y
        {
            return false;
        }

        let tmp1 = point.x - point.y;
        let tmp2 = point.x + point.y;

        f64::from(self.ulx) <= tmp1
            && f64::from(self.lrx) >= tmp1
            && f64::from(self.llx) <= tmp2
            && f64::from(self.urx) >= tmp2
    }

    pub fn union_octagon(&self, other: &IntOctagon) -> IntOctagon {
        IntOctagon::new(
            self.lx.min(other.lx),
            self.ly.min(other.ly),
            self.rx.max(other.rx),
            self.uy.max(other.uy),
            self.ulx.min(other.ulx),
            self.lrx.max(other.lrx),
            self.llx.min(other.llx),
            self.urx.max(other.urx),
        )
    }

    pub fn union_box(&self, other: &IntBox) -> IntOctagon {
        self.union_octagon(&other.to_int_octagon())
    }

    pub fn intersection_simplex(&self, other: &Simplex) -> Simplex {
        other.intersection_simplex(&self.to_simplex())
    }

    pub fn intersection_octagon(&self, other: &IntOctagon) -> IntOctagon {
        IntOctagon::new(
            self.lx.max(other.lx),
            self.ly.max(other.ly),
            self.rx.min(other.rx),
            self.uy.min(other.uy),
            self.ulx.max(other.ulx),
            self.lrx.min(other.lrx),
            self.llx.max(other.llx),
            self.urx.min(other.urx),
        )
        .normalize()
    }

    pub fn intersection_box(&self, other: &IntBox) -> IntOctagon {
        self.intersection_octagon(&other.to_int_octagon())
    }

    pub fn normalize(&self) -> IntOctagon {
        if self.lx > self.rx || self.ly > self.uy || self.llx > self.urx || self.ulx > self.lrx {
            return IntOctagon::EMPTY;
        }

        let mut lx = self.lx;
        let mut rx = self.rx;
        let mut ly = self.ly;
        let mut uy = self.uy;
        let mut llx = self.llx;
        let mut ulx = self.ulx;
        let mut lrx = self.lrx;
        let mut urx = self.urx;

        if lx < llx - uy {
            lx = llx - uy;
        }

        if lx < ulx + ly {
            lx = ulx + ly;
        }

        if rx > urx - ly {
            rx = urx - ly;
        }

        if rx > lrx + uy {
            rx = lrx + uy;
        }

        if ly < lx - lrx {
            ly = lx - lrx;
        }

        if ly < llx - rx {
            ly = llx - rx;
        }

        if uy > urx - lx {
            uy = urx - lx;
        }

        if uy > rx - ulx {
            uy = rx - ulx;
        }

        if llx - lx < ly {
            llx = lx + ly;
        }

        if rx - lrx < ly {
            lrx = rx - ly;
        }

        if urx - rx > uy {
            urx = uy + rx;
        }

        if lx - ulx > uy {
            ulx = lx - uy;
        }

        let diag_upper_y = java::ceil_i32(f64::from(urx - ulx) / 2.0);

        if uy > diag_upper_y {
            uy = diag_upper_y;
        }

        let diag_lower_y = java::floor_i32(f64::from(llx - lrx) / 2.0);

        if ly < diag_lower_y {
            ly = diag_lower_y;
        }

        let diag_right_x = java::ceil_i32(f64::from(urx + lrx) / 2.0);

        if rx > diag_right_x {
            rx = diag_right_x;
        }

        let diag_left_x = java::floor_i32(f64::from(llx + ulx) / 2.0);

        if lx < diag_left_x {
            lx = diag_left_x;
        }

        if lx > rx || ly > uy || llx > urx || ulx > lrx {
            return IntOctagon::EMPTY;
        }

        IntOctagon::new(lx, ly, rx, uy, ulx, lrx, llx, urx)
    }

    pub fn is_normalized(&self) -> bool {
        self.normalize() == *self
    }

    pub fn to_simplex(&self) -> Simplex {
        if self.is_empty() {
            return Simplex::new(Vec::new());
        }

        let lines = (0..8).map(|i| self.border_line(i)).collect();

        Simplex::new(lines).remove_redundant_lines()
    }

    pub fn side_of_border_line(&self, x: i32, y: i32, border_line_no: usize) -> Side {
        let tmp = match border_line_no {
            0 => self.ly - y,
            1 => x - y - self.lrx,
            2 => x - self.rx,
            3 => x + y - self.urx,
            4 => y - self.uy,
            5 => self.ulx + y - x,
            6 => self.lx - x,
            7 => self.llx - x - y,
            _ => 0,
        };

        match tmp.cmp(&0) {
            Ordering::Less => Side::OnTheLeft,
            Ordering::Greater => Side::OnTheRight,
            Ordering::Equal => Side::Collinear,
        }
    }

    pub fn is_contained_in_box(&self, b: &IntBox) -> bool {
        self.lx >= b.ll.x && self.ly >= b.ll.y && self.rx <= b.ur.x && self.uy <= b.ur.y
    }

    pub fn is_contained_in_octagon(&self, other: &IntOctagon) -> bool {
        self.lx >= other.lx
            && self.ly >= other.ly
            && self.rx <= other.rx
            && self.uy <= other.uy
            && self.llx >= other.llx
            && self.ulx >= other.ulx
            && self.lrx <= other.lrx
            && self.urx <= other.urx
    }

    pub fn intersects_box(&self, other: &IntBox) -> bool {
        self.intersects_octagon(&other.to_int_octagon())
    }

    pub fn intersects_octagon(&self, other: &IntOctagon) -> bool {
        other.lx.max(self.lx) <= other.rx.min(self.rx)
            && other.ly.max(self.ly) <= other.uy.min(self.uy)
            && other.llx.max(self.llx) <= other.urx.min(self.urx)
            && other.ulx.max(self.ulx) <= other.lrx.min(self.lrx)
    }

    pub fn intersects_simplex(&self, other: &Simplex) -> bool {
        other.intersects_simplex(&self.to_simplex())
    }

    pub fn intersects_circle(&self, other: &Circle) -> bool {
        other.intersects_octagon(self)
    }

    pub fn overlaps(&self, other: &IntOctagon) -> bool {
        other.lx.max(self.lx) < other.rx.min(self.rx)
            && other.ly.max(self.ly) < other.uy.min(self.uy)
            && other.llx.max(self.llx) < other.urx.min(self.urx)
            && other.ulx.max(self.ulx) < other.lrx.min(self.lrx)
    }

    pub fn left_x_value(&self, y: i32) -> i32 {
        self.lx.max(self.ulx + y).max(self.llx - y)
    }

    pub fn right_x_value(&self, y: i32) -> i32 {
        self.rx.min(self.urx - y).min(self.lrx + y)
    }

    pub fn lower_y_value(&self, x: i32) -> i32 {
        self.ly.max(self.llx - x).max(x - self.lrx)
    }

    pub fn upper_y_value(&self, x: i32) -> i32 {
        self.uy.min(x - self.ulx).min(self.urx - x)
    }

    pub fn compare_octagon(&self, other: &IntOctagon, edge_index: usize) -> Side {
        match edge_index {
            0 => compare_lower(self.ly, other.ly),
            1 => compare_upper(self.lrx, other.lrx),
            2 => compare_upper(self.rx, other.rx),
            3 => compare_upper(self.urx, other.urx),
            4 => compare_upper(self.uy, other.uy),
            5 => compare_lower(self.ulx, other.ulx),
            6 => compare_lower(self.lx, other.lx),
            7 => compare_lower(self.llx, other.llx),
            _ => panic!("IntBox.compare: edgeIndex out of range"),
        }
    }

    pub fn compare_box(&self, other: &IntBox, edge_index: usize) -> Side {
        self.compare_octagon(&other.to_int_octagon(), edge_index)
    }

    pub fn border_line_index(&self, _line: &Line) -> Option<usize> {
        None
    }

    pub fn border_point(&self, point: IntPoint, dir: FortyfiveDegreeDirection) -> IntPoint {
        let (x, y) = match dir {
            FortyfiveDegreeDirection::Right => (self.right_x_value(point.y), point.y),
            FortyfiveDegreeDirection::Left => (self.left_x_value(point.y), point.y),
            FortyfiveDegreeDirection::Up => (point.x, self.upper_y_value(point.x)),
            FortyfiveDegreeDirection::Down => (point.x, self.lower_y_value(point.x)),
            FortyfiveDegreeDirection::Right45 => {
                let x = java::ceil_i32(0.5 * f64::from(point.x - point.y + self.urx))
                    .min(self.rx)
                    .min(point.x - point.y + self.uy);

                (x, point.y - point.x + x)
            }
            FortyfiveDegreeDirection::Up45 => {
                let x = java::floor_i32(0.5 * f64::from(point.x + point.y + self.ulx))
                    .max(self.lx)
                    .max(point.x + point.y - self.uy);

                (x, point.y + point.x - x)
            }
            FortyfiveDegreeDirection::Left45 => {
                let x = java::floor_i32(0.5 * f64::from(point.x - point.y + self.llx))
                    .max(self.lx)
                    .max(point.x - point.y + self.ly);

                (x, point.y - point.x + x)
            }
            FortyfiveDegreeDirection::Down45 => {
                let x = java::ceil_i32(0.5 * f64::from(point.x + point.y + self.lrx))
                    .min(self.rx)
                    .min(point.x + point.y - self.ly);

                (x, point.y + point.x - x)
            }
        };

        IntPoint::new(x, y)
    }

    fn contains_int(&self, point: IntPoint) -> bool {
        (0..8).all(|i| self.border_line(i).side_of_int(point) != Side::OnTheLeft)
    }

    pub fn nearest_border_projections(
        &self,
        point: IntPoint,
        max_result_points: i32,
    ) -> Vec<IntPoint> {
        if !self.contains_int(point) || max_result_points <= 0 {
            return Vec::new();
        }

        let count = max_result_points.min(8) as usize;
        let mut result: Vec<Option<IntPoint>> = vec![None; count];
        let mut min_dist = vec![f64::MAX; count];
        let inside = point.to_float();

        for dir in FortyfiveDegreeDirection::ALL {
            let border = self.border_point(point, dir);
            let distance = inside.distance_square(border.to_float());

            if let Some(i) = min_dist.iter().position(|&d| distance < d) {
                min_dist.insert(i, distance);
                min_dist.truncate(count);
                result.insert(i, Some(border));
                result.truncate(count);
            }
        }

        result.into_iter().flatten().collect()
    }

    pub fn border_line_side_of(
        &self,
        point: FloatPoint,
        line_index: usize,
        tolerance: f64,
    ) -> Side {
        let ly = f64::from(self.ly);
        let rx = f64::from(self.rx);
        let uy = f64::from(self.uy);
        let lx = f64::from(self.lx);

        match line_index {
            0 => side_from(point.y > ly + tolerance, point.y < ly - tolerance),
            2 => side_from(point.x < rx - tolerance, point.x > rx + tolerance),
            4 => side_from(point.y < uy - tolerance, point.y > uy + tolerance),
            6 => side_from(point.x > lx + tolerance, point.x < lx - tolerance),
            1 => side_of_tolerance(point.y - point.x + f64::from(self.lrx), tolerance),
            3 => side_of_tolerance(-(point.x + point.y - f64::from(self.urx)), tolerance),
            5 => side_of_tolerance(-(point.y - point.x + f64::from(self.ulx)), tolerance),
            7 => side_of_tolerance(point.x + point.y - f64::from(self.llx), tolerance),
            _ => Side::Collinear,
        }
    }

    pub fn is_int_box(&self) -> bool {
        self.llx == self.lx + self.ly
            && self.lrx == self.rx - self.ly
            && self.urx == self.rx + self.uy
            && self.ulx == self.lx - self.uy
    }

    pub fn simplify(&self) -> TileShape {
        if self.is_int_box() {
            TileShape::Box(self.bounding_box())
        } else {
            TileShape::Octagon(*self)
        }
    }

    pub fn cutout_from_box(&self, d: &IntBox) -> Vec<IntOctagon> {
        let c = self.intersection_box(d);

        if self.is_empty() || c.dimension() < self.dimension() {
            return vec![d.to_int_octagon()];
        }

        let mut boxes = [
            IntBox::new(d.ll.x, c.llx - c.lx, c.lx, c.lx - c.ulx),
            IntBox::new(c.rx, c.rx - c.lrx, d.ur.x, c.urx - c.rx),
            IntBox::new(c.llx - c.ly, d.ll.y, c.lrx + c.ly, c.ly),
            IntBox::new(c.ulx + c.uy, c.uy, c.urx - c.uy, d.ur.y),
        ];

        let mut octagons = [
            IntOctagon::new(
                d.ll.x,
                boxes[0].ur.y,
                boxes[3].ll.x,
                d.ur.y,
                -CRIT_INT,
                c.ulx,
                -CRIT_INT,
                CRIT_INT,
            )
            .normalize(),
            IntOctagon::new(
                d.ll.x,
                d.ll.y,
                boxes[2].ll.x,
                boxes[0].ll.y,
                -CRIT_INT,
                CRIT_INT,
                -CRIT_INT,
                c.llx,
            )
            .normalize(),
            IntOctagon::new(
                boxes[2].ur.x,
                d.ll.y,
                d.ur.x,
                boxes[1].ll.y,
                c.lrx,
                CRIT_INT,
                -CRIT_INT,
                CRIT_INT,
            )
            .normalize(),
            IntOctagon::new(
                boxes[3].ur.x,
                boxes[1].ur.y,
                d.ur.x,
                d.ur.y,
                -CRIT_INT,
                CRIT_INT,
                c.urx,
                CRIT_INT,
            )
            .normalize(),
        ];

        let b = boxes[0];
        let o = octagons[0];

        if b.ur.x - b.ll.x > o.uy - o.ly {
            boxes[0] = IntBox::new(b.ll.x, b.ll.y, b.ur.x, o.uy);
            octagons[0] = IntOctagon { lx: b.ur.x, ..o }.normalize();
        }

        let b = boxes[3];
        let o = octagons[0];

        if b.ur.y - b.ll.y > o.rx - o.lx {
            boxes[3] = IntBox::new(o.lx, b.ll.y, b.ur.x, b.ur.y);
            octagons[0] = IntOctagon { uy: b.ll.y, ..o }.normalize();
        }

        let b = boxes[3];
        let o = octagons[3];

        if b.ur.y - b.ll.y > o.rx - o.lx {
            boxes[3] = IntBox::new(b.ll.x, b.ll.y, o.rx, b.ur.y);
            octagons[3] = o.normalize();
        }

        let b = boxes[1];
        let o = octagons[3];

        if b.ur.x - b.ll.x > o.uy - o.ly {
            boxes[1] = IntBox::new(b.ll.x, b.ll.y, b.ur.x, o.uy);
            octagons[3] = IntOctagon { rx: b.ll.x, ..o }.normalize();
        }

        let b = boxes[1];
        let o = octagons[2];

        if b.ur.x - b.ll.x > o.uy - o.ly {
            boxes[1] = IntBox::new(b.ll.x, o.ly, b.ur.x, b.ur.y);
            octagons[2] = IntOctagon { rx: b.ll.x, ..o }.normalize();
        }

        let b = boxes[2];
        let o = octagons[2];

        if b.ur.y - b.ll.y > o.rx - o.lx {
            boxes[2] = IntBox::new(b.ll.x, b.ll.y, o.rx, b.ur.y);
            octagons[2] = IntOctagon { ly: b.ur.y, ..o }.normalize();
        }

        let b = boxes[2];
        let o = octagons[1];

        if b.ur.y - b.ll.y > o.rx - o.lx {
            boxes[2] = IntBox::new(o.lx, b.ll.y, b.ur.x, b.ur.y);
            octagons[1] = IntOctagon { ly: b.ur.y, ..o }.normalize();
        }

        let b = boxes[0];
        let o = octagons[1];

        if b.ur.x - b.ll.x > o.uy - o.ly {
            boxes[0] = IntBox::new(b.ll.x, o.ly, b.ur.x, b.ur.y);
            octagons[1] = IntOctagon { lx: b.ur.x, ..o }.normalize();
        }

        boxes
            .iter()
            .map(IntBox::to_int_octagon)
            .chain(octagons)
            .collect()
    }

    pub fn cutout_from_octagon(&self, d: &IntOctagon) -> Vec<IntOctagon> {
        let c = self.intersection_octagon(d);

        if self.is_empty() || c.dimension() < self.dimension() {
            return vec![*d];
        }

        let mut tmp = c.llx - c.lx;
        let mut tmp2 = c.llx - c.ly;
        let mut result = [*d; 8];

        result[0] = IntOctagon {
            ly: tmp,
            rx: c.lx,
            uy: c.lx - c.ulx,
            ..*d
        };
        result[1] = IntOctagon {
            rx: tmp2,
            uy: tmp,
            urx: c.llx,
            ..*d
        };

        tmp = c.lrx + c.ly;
        result[2] = IntOctagon {
            lx: tmp2,
            rx: tmp,
            uy: c.ly,
            ..*d
        };

        tmp2 = c.rx - c.lrx;
        result[3] = IntOctagon {
            lx: tmp,
            uy: tmp2,
            ulx: c.lrx,
            ..*d
        };

        tmp = c.urx - c.rx;
        result[4] = IntOctagon {
            lx: c.rx,
            ly: tmp2,
            uy: tmp,
            ..*d
        };

        tmp2 = c.urx - c.uy;
        result[5] = IntOctagon {
            lx: tmp2,
            ly: tmp,
            llx: c.urx,
            ..*d
        };

        tmp = c.ulx + c.uy;
        result[6] = IntOctagon {
            lx: tmp,
            ly: c.uy,
            rx: tmp2,
            ..*d
        };

        tmp2 = c.lx - c.ulx;
        result[7] = IntOctagon {
            ly: tmp2,
            rx: tmp,
            lrx: c.ulx,
            ..*d
        };

        for r in result.iter_mut() {
            *r = r.normalize();
        }

        let curr1 = result[0];
        let curr2 = result[7];

        if !(curr1.is_empty() || curr2.is_empty())
            && curr1.rx - curr1.left_x_value(curr1.uy) > curr2.upper_y_value(curr1.rx) - curr2.ly
        {
            let curr1 = IntOctagon {
                lx: curr1.lx.min(curr2.lx),
                uy: curr2.uy,
                ulx: curr2.ulx,
                urx: curr2.urx,
                ..curr1
            };
            let curr2 = IntOctagon {
                lx: curr1.rx,
                ..curr2
            };

            result[0] = curr1.normalize();
            result[7] = curr2.normalize();
        }

        let curr1 = result[7];
        let curr2 = result[6];

        if !(curr1.is_empty() || curr2.is_empty())
            && curr2.upper_y_value(curr1.rx) - curr2.ly > curr1.rx - curr1.left_x_value(curr2.ly)
        {
            let curr2 = IntOctagon {
                lx: curr1.lx,
                uy: curr2.uy.max(curr1.uy),
                ulx: curr1.ulx,
                llx: curr1.llx,
                ..curr2
            };
            let curr1 = IntOctagon {
                uy: curr2.ly,
                ..curr1
            };

            result[7] = curr1.normalize();
            result[6] = curr2.normalize();
        }

        let curr1 = result[6];
        let curr2 = result[5];

        if !(curr1.is_empty() || curr2.is_empty())
            && curr2.upper_y_value(curr1.rx) - curr1.ly > curr2.right_x_value(curr1.ly) - curr2.lx
        {
            let curr1 = IntOctagon {
                rx: curr2.rx,
                uy: curr2.uy.max(curr1.uy),
                lrx: curr2.lrx,
                urx: curr2.urx,
                ..curr1
            };
            let curr2 = IntOctagon {
                uy: curr1.ly,
                ..curr2
            };

            result[6] = curr1.normalize();
            result[5] = curr2.normalize();
        }

        let curr1 = result[5];
        let curr2 = result[4];

        if !(curr1.is_empty() || curr2.is_empty())
            && curr2.right_x_value(curr2.uy) - curr2.lx > curr1.upper_y_value(curr2.lx) - curr2.uy
        {
            let curr2 = IntOctagon {
                rx: curr2.rx.max(curr1.rx),
                uy: curr1.uy,
                ulx: curr1.ulx,
                urx: curr1.urx,
                ..curr2
            };
            let curr1 = IntOctagon {
                rx: curr2.lx,
                ..curr1
            };

            result[5] = curr1.normalize();
            result[4] = curr2.normalize();
        }

        let curr1 = result[4];
        let curr2 = result[3];

        if !(curr1.is_empty() || curr2.is_empty())
            && curr1.right_x_value(curr1.ly) - curr1.lx > curr1.ly - curr2.lower_y_value(curr1.lx)
        {
            let curr1 = IntOctagon {
                ly: curr2.ly,
                rx: curr2.rx.max(curr1.rx),
                lrx: curr2.lrx,
                llx: curr2.llx,
                ..curr1
            };
            let curr2 = IntOctagon {
                rx: curr1.lx,
                ..curr2
            };

            result[4] = curr1.normalize();
            result[3] = curr2.normalize();
        }

        let curr1 = result[3];
        let curr2 = result[2];

        if !(curr1.is_empty() || curr2.is_empty())
            && curr2.uy - curr2.lower_y_value(curr2.rx) > curr1.right_x_value(curr2.uy) - curr2.rx
        {
            let curr2 = IntOctagon {
                ly: curr1.ly.min(curr2.ly),
                rx: curr1.rx,
                lrx: curr1.lrx,
                urx: curr1.urx,
                ..curr2
            };
            let curr1 = IntOctagon {
                ly: curr2.uy,
                ..curr1
            };

            result[3] = curr1.normalize();
            result[2] = curr2.normalize();
        }

        let curr1 = result[2];
        let curr2 = result[1];

        if !(curr1.is_empty() || curr2.is_empty())
            && curr1.uy - curr1.lower_y_value(curr1.lx) > curr1.lx - curr2.left_x_value(curr1.uy)
        {
            let curr1 = IntOctagon {
                lx: curr2.lx,
                ly: curr1.ly.min(curr2.ly),
                ulx: curr2.ulx,
                llx: curr2.llx,
                ..curr1
            };
            let curr2 = IntOctagon {
                ly: curr1.uy,
                ..curr2
            };

            result[2] = curr1.normalize();
            result[1] = curr2.normalize();
        }

        let curr1 = result[1];
        let curr2 = result[0];

        if !(curr1.is_empty() || curr2.is_empty())
            && curr2.rx - curr2.left_x_value(curr2.ly) > curr2.ly - curr1.lower_y_value(curr2.rx)
        {
            let curr2 = IntOctagon {
                lx: curr2.lx.min(curr1.lx),
                ly: curr1.ly,
                lrx: curr1.lrx,
                llx: curr1.llx,
                ..curr2
            };
            let curr1 = IntOctagon {
                lx: curr2.rx,
                ..curr1
            };

            result[1] = curr1.normalize();
            result[0] = curr2.normalize();
        }

        result.to_vec()
    }

    pub fn cutout_from_simplex(&self, simplex: &Simplex) -> Vec<Simplex> {
        self.to_simplex().cutout_from_simplex(simplex)
    }
}
