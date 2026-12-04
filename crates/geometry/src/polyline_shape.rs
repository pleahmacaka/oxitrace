// ported from: geometry/planar/PolylineShape.java

use crate::GeometryError;
use crate::basics::Side;
use crate::float_line::FloatLine;
use crate::float_point::FloatPoint;
use crate::int_box::IntBox;
use crate::int_octagon::IntOctagon;
use crate::line::Line;
use crate::point::{IntPoint, Point};
use crate::polygon_shape::PolygonShape;
use crate::tile_shape::TileShape;
use crate::vector::Vector;

#[derive(Clone, Debug)]
pub enum PolylineShape {
    Tile(TileShape),
    Polygon(PolygonShape),
}

pub trait PolylineShapeOps {
    fn border_line_count(&self) -> usize;

    fn corner(&self, no: usize) -> Point;

    fn corner_is_bounded(&self, no: usize) -> bool;

    fn border_line(&self, no: usize) -> Line;

    fn is_empty(&self) -> bool;

    fn is_bounded(&self) -> bool;

    fn bounding_box(&self) -> IntBox;

    fn corner_approx(&self, no: usize) -> FloatPoint {
        self.corner(no).to_float()
    }

    fn corner_approx_arr(&self) -> Vec<FloatPoint> {
        (0..self.border_line_count())
            .map(|i| self.corner_approx(i))
            .collect()
    }

    fn bounded_corners(&self) -> Vec<Point> {
        (0..self.border_line_count())
            .filter(|&i| self.corner_is_bounded(i))
            .map(|i| self.corner(i))
            .collect()
    }

    fn equals_corner(&self, point: &Point) -> Option<usize> {
        (0..self.border_line_count()).find(|&i| *point == self.corner(i))
    }

    fn circumference(&self) -> f64 {
        polyline_circumference(self)
    }

    fn centre_of_gravity(&self) -> FloatPoint {
        let count = self.border_line_count();
        let mut x = 0.0;
        let mut y = 0.0;

        for i in 0..count {
            let p = self.corner_approx(i);
            x += p.x;
            y += p.y;
        }

        FloatPoint::new(x / count as f64, y / count as f64)
    }

    fn is_contained_in(&self, b: &IntBox) -> bool {
        self.bounding_box().is_contained_in(b)
    }

    fn index_of_left_most_corner(&self, from: FloatPoint) -> usize {
        let mut most = self.corner_approx(0);
        let mut result = 0;

        for i in 1..self.border_line_count() {
            let current = self.corner_approx(i);

            if current.side_of(from, most) == Side::OnTheLeft {
                most = current;
                result = i;
            }
        }

        result
    }

    fn index_of_right_most_corner(&self, from: FloatPoint) -> usize {
        let mut most = self.corner_approx(0);
        let mut result = 0;

        for i in 1..self.border_line_count() {
            let current = self.corner_approx(i);

            if current.side_of(from, most) == Side::OnTheRight {
                most = current;
                result = i;
            }
        }

        result
    }

    fn polar_line_segment(&self, from: FloatPoint) -> Option<FloatLine> {
        if self.is_empty() {
            return None;
        }

        let mut left = self.corner_approx(0);
        let mut right = self.corner_approx(0);

        for i in 1..self.border_line_count() {
            let current = self.corner_approx(i);

            if current.side_of(from, right) == Side::OnTheRight {
                right = current;
            }

            if current.side_of(from, left) == Side::OnTheLeft {
                left = current;
            }
        }

        Some(FloatLine::new(left, right))
    }

    fn prev_no(&self, no: usize) -> usize {
        if no == 0 {
            self.border_line_count() - 1
        } else {
            no - 1
        }
    }

    fn next_no(&self, no: usize) -> usize {
        (no + 1) % self.border_line_count()
    }

    fn intersects_line(&self, line: &Line) -> bool {
        let first = line.side_of(&self.corner(0));

        if first == Side::Collinear {
            return true;
        }

        (1..self.border_line_count()).any(|i| line.side_of(&self.corner(i)) != first)
    }

    fn left_most_corner(&self, from: &Point) -> Point {
        if self.is_empty() {
            return from.clone();
        }

        let mut result = self.corner(0);

        for i in 1..self.border_line_count() {
            let current = self.corner(i);

            if current.side_of(from, &result) == Side::OnTheLeft {
                result = current;
            }
        }

        result
    }

    fn right_most_corner(&self, from: &Point) -> Point {
        if self.is_empty() {
            return from.clone();
        }

        let mut result = self.corner(0);

        for i in 1..self.border_line_count() {
            let current = self.corner(i);

            if current.side_of(from, &result) == Side::OnTheRight {
                result = current;
            }
        }

        result
    }
}

pub(crate) fn polyline_circumference<S: PolylineShapeOps + ?Sized>(shape: &S) -> f64 {
    if !shape.is_bounded() {
        return f64::from(i32::MAX);
    }

    let count = shape.border_line_count();
    let mut result = 0.0;
    let mut prev = shape.corner_approx(count.wrapping_sub(1));

    for i in 0..count {
        let current = shape.corner_approx(i);
        result += current.distance(prev);
        prev = current;
    }

    result
}

impl PolylineShapeOps for PolylineShape {
    fn border_line_count(&self) -> usize {
        match self {
            PolylineShape::Tile(t) => t.border_line_count(),
            PolylineShape::Polygon(p) => p.border_line_count(),
        }
    }

    fn corner(&self, no: usize) -> Point {
        match self {
            PolylineShape::Tile(t) => t.corner(no),
            PolylineShape::Polygon(p) => p.corner(no),
        }
    }

    fn corner_is_bounded(&self, no: usize) -> bool {
        match self {
            PolylineShape::Tile(t) => t.corner_is_bounded(no),
            PolylineShape::Polygon(p) => p.corner_is_bounded(no),
        }
    }

    fn border_line(&self, no: usize) -> Line {
        match self {
            PolylineShape::Tile(t) => t.border_line(no),
            PolylineShape::Polygon(p) => p.border_line(no),
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            PolylineShape::Tile(t) => t.is_empty(),
            PolylineShape::Polygon(p) => p.is_empty(),
        }
    }

    fn is_bounded(&self) -> bool {
        match self {
            PolylineShape::Tile(t) => t.is_bounded(),
            PolylineShape::Polygon(p) => p.is_bounded(),
        }
    }

    fn bounding_box(&self) -> IntBox {
        match self {
            PolylineShape::Tile(t) => t.bounding_box(),
            PolylineShape::Polygon(p) => p.bounding_box(),
        }
    }

    fn corner_approx(&self, no: usize) -> FloatPoint {
        match self {
            PolylineShape::Tile(t) => t.corner_approx(no),
            PolylineShape::Polygon(p) => p.corner_approx(no),
        }
    }

    fn circumference(&self) -> f64 {
        match self {
            PolylineShape::Tile(t) => t.circumference(),
            PolylineShape::Polygon(p) => p.circumference(),
        }
    }
}

impl PolylineShape {
    pub fn dimension(&self) -> i32 {
        match self {
            PolylineShape::Tile(t) => t.dimension(),
            PolylineShape::Polygon(p) => p.dimension(),
        }
    }

    pub fn bounding_octagon(&self) -> Option<IntOctagon> {
        match self {
            PolylineShape::Tile(t) => t.bounding_octagon(),
            PolylineShape::Polygon(p) => Some(p.bounding_octagon()),
        }
    }

    pub fn contains(&self, point: &Point) -> bool {
        match self {
            PolylineShape::Tile(t) => t.contains(point),
            PolylineShape::Polygon(p) => p.contains(point),
        }
    }

    pub fn contains_float(&self, point: FloatPoint) -> bool {
        match self {
            PolylineShape::Tile(t) => t.contains_float(point),
            PolylineShape::Polygon(p) => p.contains_float(point),
        }
    }

    pub fn contains_inside(&self, point: &Point) -> bool {
        match self {
            PolylineShape::Tile(t) => t.contains_inside(point),
            PolylineShape::Polygon(p) => p.contains_inside(point),
        }
    }

    pub fn split_to_convex(&self) -> Option<Vec<TileShape>> {
        match self {
            PolylineShape::Tile(t) => Some(t.split_to_convex()),
            PolylineShape::Polygon(p) => p.split_to_convex().map(<[TileShape]>::to_vec),
        }
    }

    pub fn translate_by(&self, vector: &Vector) -> Result<PolylineShape, GeometryError> {
        Ok(match self {
            PolylineShape::Tile(t) => PolylineShape::Tile(t.translate_by(vector)?),
            PolylineShape::Polygon(p) => PolylineShape::Polygon(p.translate_by(vector)),
        })
    }

    pub fn turn_90_degree(&self, factor: i32, pole: IntPoint) -> PolylineShape {
        match self {
            PolylineShape::Tile(t) => PolylineShape::Tile(t.turn_90_degree(factor, pole)),
            PolylineShape::Polygon(p) => PolylineShape::Polygon(p.turn_90_degree(factor, pole)),
        }
    }

    pub fn rotate_approx(&self, angle: f64, pole: FloatPoint) -> PolylineShape {
        match self {
            PolylineShape::Tile(t) => PolylineShape::Tile(t.rotate_approx(angle, pole)),
            PolylineShape::Polygon(p) => PolylineShape::Polygon(p.rotate_approx(angle, pole)),
        }
    }

    pub fn mirror_vertical(&self, pole: IntPoint) -> PolylineShape {
        match self {
            PolylineShape::Tile(t) => PolylineShape::Tile(t.mirror_vertical(pole)),
            PolylineShape::Polygon(p) => PolylineShape::Polygon(p.mirror_vertical(pole)),
        }
    }

    pub fn mirror_horizontal(&self, pole: IntPoint) -> PolylineShape {
        match self {
            PolylineShape::Tile(t) => PolylineShape::Tile(t.mirror_horizontal(pole)),
            PolylineShape::Polygon(p) => PolylineShape::Polygon(p.mirror_horizontal(pole)),
        }
    }
}
