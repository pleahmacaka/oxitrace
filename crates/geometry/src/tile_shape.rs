// ported from: geometry/planar/TileShape.java, geometry/planar/RegularTileShape.java

use crate::GeometryError;
use crate::basics::Side;
use crate::direction::{Direction, IntDirection};
use crate::float_line::FloatLine;
use crate::float_point::{FloatPoint, java_max, java_min};
use crate::int_box::IntBox;
use crate::int_octagon::IntOctagon;
use crate::line::Line;
use crate::line_segment::LineSegment;
use crate::point::{IntPoint, Point};
use crate::polygon::Polygon;
use crate::polyline::Polyline;
use crate::polyline_shape::PolylineShapeOps;
use crate::shape::Shape;
use crate::simplex::Simplex;
use crate::vector::Vector;

#[derive(Clone, Debug, PartialEq)]
pub enum TileShape {
    Box(IntBox),
    Octagon(IntOctagon),
    Simplex(Simplex),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegularTileShape {
    Box(IntBox),
    Octagon(IntOctagon),
}

const MAX_TIGHT_OCTAGON_SPLIT_DEPTH: i32 = 12;

impl RegularTileShape {
    pub fn tile(&self) -> TileShape {
        match self {
            RegularTileShape::Box(b) => TileShape::Box(*b),
            RegularTileShape::Octagon(o) => TileShape::Octagon(*o),
        }
    }

    pub fn area(&self) -> f64 {
        match self {
            RegularTileShape::Box(b) => b.area(),
            RegularTileShape::Octagon(o) => o.area(),
        }
    }

    pub fn octagon(&self) -> IntOctagon {
        match self {
            RegularTileShape::Box(b) => b.to_int_octagon(),
            RegularTileShape::Octagon(o) => *o,
        }
    }

    pub fn offset(&self, distance: f64) -> RegularTileShape {
        match self {
            RegularTileShape::Box(b) => RegularTileShape::Box(b.offset(distance)),
            RegularTileShape::Octagon(o) => RegularTileShape::Octagon(o.offset(distance)),
        }
    }

    pub fn compare(&self, other: &RegularTileShape, edge_index: usize) -> Side {
        let other_side = match (other, self) {
            (RegularTileShape::Box(o), RegularTileShape::Box(s)) => o.compare(s, edge_index),
            (RegularTileShape::Box(o), RegularTileShape::Octagon(s)) => {
                o.compare_octagon(s, edge_index)
            }
            (RegularTileShape::Octagon(o), RegularTileShape::Box(s)) => {
                o.compare_box(s, edge_index)
            }
            (RegularTileShape::Octagon(o), RegularTileShape::Octagon(s)) => {
                o.compare_octagon(s, edge_index)
            }
        };

        other_side.negate()
    }

    pub fn union(&self, other: &RegularTileShape) -> RegularTileShape {
        match (other, self) {
            (RegularTileShape::Box(o), RegularTileShape::Box(s)) => {
                RegularTileShape::Box(o.union(s))
            }
            (RegularTileShape::Box(o), RegularTileShape::Octagon(s)) => {
                RegularTileShape::Octagon(o.union_octagon(s))
            }
            (RegularTileShape::Octagon(o), RegularTileShape::Box(s)) => {
                RegularTileShape::Octagon(o.union_box(s))
            }
            (RegularTileShape::Octagon(o), RegularTileShape::Octagon(s)) => {
                RegularTileShape::Octagon(o.union_octagon(s))
            }
        }
    }

    pub fn contains(&self, other: &RegularTileShape) -> bool {
        match (other, self) {
            (RegularTileShape::Box(o), RegularTileShape::Box(s)) => o.is_contained_in(s),
            (RegularTileShape::Box(o), RegularTileShape::Octagon(s)) => {
                o.is_contained_in_octagon(s)
            }
            (RegularTileShape::Octagon(o), RegularTileShape::Box(s)) => o.is_contained_in_box(s),
            (RegularTileShape::Octagon(o), RegularTileShape::Octagon(s)) => {
                o.is_contained_in_octagon(s)
            }
        }
    }

    pub fn is_contained_in_box(&self, b: &IntBox) -> bool {
        match self {
            RegularTileShape::Box(s) => s.is_contained_in(b),
            RegularTileShape::Octagon(s) => s.is_contained_in_box(b),
        }
    }
}

impl From<IntBox> for TileShape {
    fn from(b: IntBox) -> TileShape {
        TileShape::Box(b)
    }
}

impl From<IntOctagon> for TileShape {
    fn from(o: IntOctagon) -> TileShape {
        TileShape::Octagon(o)
    }
}

impl From<Simplex> for TileShape {
    fn from(s: Simplex) -> TileShape {
        TileShape::Simplex(s)
    }
}

impl PolylineShapeOps for TileShape {
    fn border_line_count(&self) -> usize {
        match self {
            TileShape::Box(b) => b.border_line_count(),
            TileShape::Octagon(o) => o.border_line_count(),
            TileShape::Simplex(s) => s.border_line_count(),
        }
    }

    fn corner(&self, no: usize) -> Point {
        match self {
            TileShape::Box(b) => Point::Int(b.corner(no)),
            TileShape::Octagon(o) => Point::Int(o.corner(no)),
            TileShape::Simplex(s) => s.corner(no),
        }
    }

    fn corner_is_bounded(&self, no: usize) -> bool {
        match self {
            TileShape::Box(_) => true,
            TileShape::Octagon(o) => o.corner_is_bounded(no),
            TileShape::Simplex(s) => s.corner_is_bounded(no),
        }
    }

    fn border_line(&self, no: usize) -> Line {
        match self {
            TileShape::Box(b) => b.border_line(no),
            TileShape::Octagon(o) => o.border_line(no),
            TileShape::Simplex(s) => s.border_line(no),
        }
    }

    fn is_empty(&self) -> bool {
        match self {
            TileShape::Box(b) => b.is_empty(),
            TileShape::Octagon(o) => o.is_empty(),
            TileShape::Simplex(s) => s.is_empty(),
        }
    }

    fn is_bounded(&self) -> bool {
        match self {
            TileShape::Box(_) => true,
            TileShape::Octagon(o) => o.is_bounded(),
            TileShape::Simplex(s) => s.is_bounded(),
        }
    }

    fn bounding_box(&self) -> IntBox {
        match self {
            TileShape::Box(b) => *b,
            TileShape::Octagon(o) => o.bounding_box(),
            TileShape::Simplex(s) => s.bounding_box(),
        }
    }

    fn corner_approx(&self, no: usize) -> FloatPoint {
        match self {
            TileShape::Simplex(s) => s.corner_approx(no),
            _ => self.corner(no).to_float(),
        }
    }

    fn corner_approx_arr(&self) -> Vec<FloatPoint> {
        match self {
            TileShape::Simplex(s) => s.corner_approx_arr(),
            _ => (0..self.border_line_count())
                .map(|i| self.corner_approx(i))
                .collect(),
        }
    }

    fn circumference(&self) -> f64 {
        match self {
            TileShape::Box(b) => b.circumference(),
            _ => crate::polyline_shape::polyline_circumference(self),
        }
    }
}

impl TileShape {
    pub fn from_lines(lines: Vec<Line>) -> TileShape {
        Simplex::get_instance(lines).simplify()
    }

    pub fn from_convex_polygon(points: &[Point]) -> Result<TileShape, GeometryError> {
        let n = points.len();
        let mut lines = Vec::with_capacity(n);

        for j in 0..n {
            lines.push(Line::from_points(&points[j], &points[(j + 1) % n])?);
        }

        Ok(TileShape::from_lines(lines))
    }

    pub fn from_line(line: Line) -> TileShape {
        TileShape::Simplex(Simplex::get_instance(vec![line]))
    }

    pub fn octagon(
        lx: i32,
        ly: i32,
        rx: i32,
        uy: i32,
        ulx: i32,
        lrx: i32,
        llx: i32,
        urx: i32,
    ) -> IntOctagon {
        IntOctagon::new(lx, ly, rx, uy, ulx, lrx, llx, urx).normalize()
    }

    pub fn box_octagon(llx: i32, lly: i32, urx: i32, ury: i32) -> IntOctagon {
        IntBox::new(llx, lly, urx, ury).to_int_octagon()
    }

    pub fn from_point(point: &Point) -> IntBox {
        point.surrounding_box()
    }

    pub fn intersection_with_simplify(&self, other: &TileShape) -> TileShape {
        self.intersection(other).simplify()
    }

    pub fn simplify(&self) -> TileShape {
        match self {
            TileShape::Box(b) => TileShape::Box(*b),
            TileShape::Octagon(o) => o.simplify(),
            TileShape::Simplex(s) => s.simplify(),
        }
    }

    pub fn id(&self) -> i32 {
        match self {
            TileShape::Box(b) => b.id(),
            TileShape::Octagon(o) => o.id(),
            TileShape::Simplex(s) => s.id(),
        }
    }

    pub fn is_int_box(&self) -> bool {
        match self {
            TileShape::Box(_) => true,
            TileShape::Octagon(o) => o.is_int_box(),
            TileShape::Simplex(s) => s.is_int_box(),
        }
    }

    pub fn is_int_octagon(&self) -> bool {
        match self {
            TileShape::Box(_) => true,
            TileShape::Octagon(o) => o.is_int_octagon(),
            TileShape::Simplex(s) => s.is_int_octagon(),
        }
    }

    pub fn dimension(&self) -> i32 {
        match self {
            TileShape::Box(b) => b.dimension(),
            TileShape::Octagon(o) => o.dimension(),
            TileShape::Simplex(s) => s.dimension(),
        }
    }

    pub fn bounding_octagon(&self) -> Option<IntOctagon> {
        match self {
            TileShape::Box(b) => Some(b.bounding_octagon()),
            TileShape::Octagon(o) => Some(o.bounding_octagon()),
            TileShape::Simplex(s) => s.bounding_octagon(),
        }
    }

    pub fn bounding_tile(&self) -> TileShape {
        self.clone()
    }

    pub fn max_width(&self) -> f64 {
        match self {
            TileShape::Box(b) => b.max_width(),
            TileShape::Octagon(o) => o.max_width(),
            TileShape::Simplex(s) => s.max_width(),
        }
    }

    pub fn min_width(&self) -> f64 {
        match self {
            TileShape::Box(b) => b.min_width(),
            TileShape::Octagon(o) => o.min_width(),
            TileShape::Simplex(s) => s.min_width(),
        }
    }

    pub fn to_simplex(&self) -> Simplex {
        match self {
            TileShape::Box(b) => b.to_simplex(),
            TileShape::Octagon(o) => o.to_simplex(),
            TileShape::Simplex(s) => s.clone(),
        }
    }

    pub fn regular(&self) -> Option<RegularTileShape> {
        match self {
            TileShape::Box(b) => Some(RegularTileShape::Box(*b)),
            TileShape::Octagon(o) => Some(RegularTileShape::Octagon(*o)),
            TileShape::Simplex(_) => None,
        }
    }

    pub fn intersection(&self, other: &TileShape) -> TileShape {
        match (other, self) {
            (TileShape::Box(o), TileShape::Box(s)) => TileShape::Box(o.intersection(s)),
            (TileShape::Box(o), TileShape::Octagon(s)) => {
                TileShape::Octagon(o.intersection_octagon(s))
            }
            (TileShape::Box(o), TileShape::Simplex(s)) => {
                TileShape::Simplex(o.intersection_simplex(s))
            }
            (TileShape::Octagon(o), TileShape::Box(s)) => TileShape::Octagon(o.intersection_box(s)),
            (TileShape::Octagon(o), TileShape::Octagon(s)) => {
                TileShape::Octagon(o.intersection_octagon(s))
            }
            (TileShape::Octagon(o), TileShape::Simplex(s)) => {
                TileShape::Simplex(o.intersection_simplex(s))
            }
            (TileShape::Simplex(o), TileShape::Box(s)) => TileShape::Simplex(o.intersection_box(s)),
            (TileShape::Simplex(o), TileShape::Octagon(s)) => {
                TileShape::Simplex(o.intersection_octagon(s))
            }
            (TileShape::Simplex(o), TileShape::Simplex(s)) => {
                TileShape::Simplex(o.intersection_simplex(s))
            }
        }
    }

    pub fn intersects_tile(&self, other: &TileShape) -> bool {
        match (other, self) {
            (TileShape::Box(o), TileShape::Box(s)) => o.intersects(s),
            (TileShape::Box(o), TileShape::Octagon(s)) => o.intersects_octagon(s),
            (TileShape::Box(o), TileShape::Simplex(s)) => o.intersects_simplex(s),
            (TileShape::Octagon(o), TileShape::Box(s)) => o.intersects_box(s),
            (TileShape::Octagon(o), TileShape::Octagon(s)) => o.intersects_octagon(s),
            (TileShape::Octagon(o), TileShape::Simplex(s)) => o.intersects_simplex(s),
            (TileShape::Simplex(o), TileShape::Box(s)) => o.intersects_box(s),
            (TileShape::Simplex(o), TileShape::Octagon(s)) => o.intersects_octagon(s),
            (TileShape::Simplex(o), TileShape::Simplex(s)) => o.intersects_simplex(s),
        }
    }

    pub fn intersects(&self, other: &Shape) -> bool {
        other.intersects_tile(self)
    }

    pub fn intersects_circle(&self, circle: &crate::circle::Circle) -> bool {
        match self {
            TileShape::Box(b) => b.intersects_circle(circle),
            TileShape::Octagon(o) => o.intersects_circle(circle),
            TileShape::Simplex(s) => s.intersects_circle(circle),
        }
    }

    pub fn border_line_index(&self, line: &Line) -> Option<usize> {
        match self {
            TileShape::Box(_) => None,
            TileShape::Octagon(o) => o.border_line_index(line),
            TileShape::Simplex(s) => s.border_line_index(line),
        }
    }

    pub fn offset(&self, distance: f64) -> TileShape {
        match self {
            TileShape::Box(b) => TileShape::Box(b.offset(distance)),
            TileShape::Octagon(o) => TileShape::Octagon(o.offset(distance)),
            TileShape::Simplex(s) => TileShape::Simplex(s.offset(distance)),
        }
    }

    pub fn enlarge(&self, offset: f64) -> TileShape {
        match self {
            TileShape::Box(b) => TileShape::Octagon(b.enlarge(offset)),
            TileShape::Octagon(o) => TileShape::Octagon(o.enlarge(offset)),
            TileShape::Simplex(s) => TileShape::Simplex(s.enlarge(offset)),
        }
    }

    pub fn translate_by(&self, vector: &Vector) -> Result<TileShape, GeometryError> {
        Ok(match self {
            TileShape::Box(b) => TileShape::Box(b.translate_by(vector)?),
            TileShape::Octagon(o) => TileShape::Octagon(o.translate_by(vector)?),
            TileShape::Simplex(s) => TileShape::Simplex(s.translate_by(vector)?),
        })
    }

    pub fn bounding_shape(
        &self,
        dirs: crate::shape::BoundingDirections,
    ) -> Option<RegularTileShape> {
        match dirs {
            crate::shape::BoundingDirections::Orthogonal => {
                Some(RegularTileShape::Box(self.bounding_box()))
            }
            crate::shape::BoundingDirections::FortyfiveDegree => {
                self.bounding_octagon().map(RegularTileShape::Octagon)
            }
        }
    }

    pub fn cutout_from(&self, shape: &TileShape) -> Vec<TileShape> {
        match (self, shape) {
            (TileShape::Box(s), TileShape::Box(d)) => {
                s.cutout_from(d).into_iter().map(TileShape::Box).collect()
            }
            (TileShape::Box(s), TileShape::Octagon(d)) => s
                .cutout_from_octagon(d)
                .into_iter()
                .map(TileShape::Octagon)
                .collect(),
            (TileShape::Box(s), TileShape::Simplex(d)) => s
                .cutout_from_simplex(d)
                .into_iter()
                .map(TileShape::Simplex)
                .collect(),
            (TileShape::Octagon(s), TileShape::Box(d)) => s
                .cutout_from_box(d)
                .into_iter()
                .map(TileShape::Octagon)
                .collect(),
            (TileShape::Octagon(s), TileShape::Octagon(d)) => s
                .cutout_from_octagon(d)
                .into_iter()
                .map(TileShape::Octagon)
                .collect(),
            (TileShape::Octagon(s), TileShape::Simplex(d)) => s
                .cutout_from_simplex(d)
                .into_iter()
                .map(TileShape::Simplex)
                .collect(),
            (TileShape::Simplex(s), TileShape::Box(d)) => s
                .cutout_from_box(d)
                .into_iter()
                .map(TileShape::Simplex)
                .collect(),
            (TileShape::Simplex(s), TileShape::Octagon(d)) => s
                .cutout_from_octagon(d)
                .into_iter()
                .map(TileShape::Simplex)
                .collect(),
            (TileShape::Simplex(s), TileShape::Simplex(d)) => s
                .cutout_from_simplex(d)
                .into_iter()
                .map(TileShape::Simplex)
                .collect(),
        }
    }

    pub fn cutout(&self, shape: &TileShape) -> Vec<TileShape> {
        let pieces = shape.cutout_from(self);

        match self {
            TileShape::Box(_) => pieces.into_iter().map(|t| t.simplify()).collect(),
            _ => pieces,
        }
    }

    pub fn area(&self) -> f64 {
        match self {
            TileShape::Box(b) => return b.area(),
            TileShape::Octagon(o) => return o.area(),
            TileShape::Simplex(_) => {}
        }

        if !self.is_bounded() {
            return f64::MAX;
        }

        if self.dimension() < 2 {
            return 0.0;
        }

        let count = self.border_line_count();
        let mut result = 0.0;
        let mut prev = self.corner_approx(count - 2);
        let mut current = self.corner_approx(count - 1);

        for i in 0..count {
            let next = self.corner_approx(i);
            result += current.x * (next.y - prev.y);
            prev = current;
            current = next;
        }

        0.5 * result.abs()
    }

    pub fn is_outside(&self, point: &Point) -> bool {
        let count = self.border_line_count();

        if count == 0 {
            return true;
        }

        (0..count).any(|i| self.border_line(i).side_of(point) == Side::OnTheLeft)
    }

    pub fn contains(&self, point: &Point) -> bool {
        !self.is_outside(point)
    }

    pub fn contains_float(&self, point: FloatPoint) -> bool {
        match self {
            TileShape::Octagon(o) => o.contains_float(point),
            _ => self.contains_float_tolerance(point, 0.0),
        }
    }

    pub fn contains_float_tolerance(&self, point: FloatPoint, tolerance: f64) -> bool {
        let count = self.border_line_count();

        if count == 0 {
            return false;
        }

        (0..count).all(|i| {
            self.border_line(i)
                .side_of_float_tolerance(point, tolerance)
                == Side::OnTheRight
        })
    }

    pub fn contains_tile(&self, other: &TileShape) -> bool {
        (0..other.border_line_count()).all(|i| self.contains(&other.corner(i)))
    }

    pub fn contains_inside(&self, point: &Point) -> bool {
        if let (TileShape::Box(b), Point::Int(p)) = (self, point) {
            return b.contains_inside_int(*p);
        }

        let count = self.border_line_count();

        if count == 0 {
            return false;
        }

        (0..count).all(|i| self.border_line(i).side_of(point) == Side::OnTheRight)
    }

    pub fn side_of_border(&self, point: FloatPoint, tolerance: f64) -> Side {
        let count = self.border_line_count();

        if count == 0 {
            return Side::Collinear;
        }

        let mut result = Side::OnTheRight;

        for i in 0..count {
            match self
                .border_line(i)
                .side_of_float_tolerance(point, tolerance)
            {
                Side::OnTheLeft => return Side::OnTheLeft,
                Side::Collinear => result = Side::Collinear,
                Side::OnTheRight => {}
            }
        }

        result
    }

    pub fn contains_on_border_line_no(&self, point: &Point) -> Option<usize> {
        let mut containing = None;

        for i in 0..self.border_line_count() {
            match self.border_line(i).side_of(point) {
                Side::OnTheLeft => return None,
                Side::Collinear => containing = Some(i),
                Side::OnTheRight => {}
            }
        }

        containing
    }

    pub fn contains_on_border(&self, point: &Point) -> bool {
        self.contains_on_border_line_no(point).is_some()
    }

    pub fn contains_approx(&self, other: &TileShape) -> bool {
        other
            .corner_approx_arr()
            .into_iter()
            .all(|c| self.contains_float(c))
    }

    pub fn distance(&self, point: FloatPoint) -> f64 {
        match self {
            TileShape::Box(b) => b.distance(point),
            _ => self.nearest_point_approx(point).distance(point),
        }
    }

    pub fn border_distance(&self, point: FloatPoint) -> f64 {
        self.nearest_border_point_approx(point)
            .map_or(f64::NAN, |nearest| nearest.distance(point))
    }

    pub fn smallest_radius(&self) -> f64 {
        self.border_distance(self.centre_of_gravity())
    }

    pub fn nearest_point(&self, from: &Point) -> Option<Point> {
        if !self.is_outside(from) {
            return Some(from.clone());
        }

        self.nearest_border_point(from)
    }

    pub fn nearest_point_approx(&self, from: FloatPoint) -> FloatPoint {
        if let TileShape::Box(b) = self {
            return b.nearest_point(from);
        }

        if self.contains_float(from) {
            return from;
        }

        self.nearest_border_point_approx(from).unwrap_or(from)
    }

    pub fn nearest_border_point(&self, from: &Point) -> Option<Point> {
        let count = self.border_line_count();

        if count == 0 {
            return None;
        }

        let from_f = from.to_float();

        if count == 1 {
            return Some(self.border_line(0).perpendicular_projection(from));
        }

        let mut min_dist = f64::MAX;
        let mut min_index = 0;

        for i in 0..count {
            let distance = self.corner_approx(i).distance_square(from_f);

            if distance < min_dist {
                min_dist = distance;
                min_index = i;
            }
        }

        let mut nearest = self.corner(min_index);
        let mut prev = count - 2;
        let mut current = count - 1;

        for next in 0..count {
            let projection = self.border_line(current).perpendicular_projection(from);

            if (!self.corner_is_bounded(current)
                || self.border_line(prev).side_of(&projection) == Side::OnTheRight)
                && (!self.corner_is_bounded(next)
                    || self.border_line(next).side_of(&projection) == Side::OnTheRight)
            {
                let distance = projection.to_float().distance_square(from_f);

                if distance < min_dist {
                    min_dist = distance;
                    nearest = projection;
                }
            }

            prev = current;
            current = next;
        }

        Some(nearest)
    }

    pub fn nearest_border_point_approx(&self, from: FloatPoint) -> Option<FloatPoint> {
        self.nearest_border_points_approx(from, 1)
            .into_iter()
            .next()
    }

    pub fn nearest_border_points_approx(&self, from: FloatPoint, count: usize) -> Vec<FloatPoint> {
        if count == 0 {
            return Vec::new();
        }

        let line_count = self.border_line_count();

        if line_count == 0 {
            return Vec::new();
        }

        if line_count == 1 {
            return vec![from.projection_approx(&self.border_line(0))];
        }

        if self.dimension() == 0 {
            return vec![self.corner_approx(0)];
        }

        let result_count = count.min(line_count);
        let mut nearest: Vec<Option<FloatPoint>> = vec![None; result_count];
        let mut min_dists = vec![f64::MAX; result_count];

        let mut insert =
            |distance: f64, point: FloatPoint, nearest: &mut Vec<Option<FloatPoint>>| {
                for j in 0..result_count {
                    if distance < min_dists[j] {
                        // the original shifts forward, repeating the entry at j; results depend on it
                        for k in j + 1..result_count {
                            min_dists[k] = min_dists[k - 1];
                            nearest[k] = nearest[k - 1];
                        }

                        min_dists[j] = distance;
                        nearest[j] = Some(point);

                        break;
                    }
                }
            };

        for i in 0..line_count {
            if self.corner_is_bounded(i) {
                let corner = self.corner_approx(i);
                insert(corner.distance_square(from), corner, &mut nearest);
            }
        }

        let mut prev = line_count - 2;
        let mut current = line_count - 1;

        for next in 0..line_count {
            let projection = from.projection_approx(&self.border_line(current));

            if (!self.corner_is_bounded(current)
                || self.border_line(prev).side_of_float(projection) == Side::OnTheRight)
                && (!self.corner_is_bounded(next)
                    || self.border_line(next).side_of_float(projection) == Side::OnTheRight)
            {
                insert(projection.distance_square(from), projection, &mut nearest);
            }

            prev = current;
            current = next;
        }

        nearest
            .into_iter()
            .map(|p| p.unwrap_or(FloatPoint::ZERO))
            .collect()
    }

    pub fn index_of_nearest_corner(&self, from: &Point) -> usize {
        let from_f = from.to_float();
        let mut result = 0;
        let mut min_dist = f64::MAX;

        for i in 0..self.border_line_count() {
            let distance = self.corner_approx(i).distance(from_f);

            if distance < min_dist {
                min_dist = distance;
                result = i;
            }
        }

        result
    }

    pub fn diagonal_corner_segment(&self) -> Option<FloatLine> {
        if self.is_empty() {
            return None;
        }

        Some(FloatLine::new(
            self.corner_approx(0),
            self.corner_approx(self.border_line_count() / 2),
        ))
    }

    pub fn nearest_relative_outside_locations(
        &self,
        shape: &TileShape,
        count: usize,
    ) -> Vec<FloatPoint> {
        let line_count = self.border_line_count();

        if count == 0 || line_count < 3 || !self.intersects_tile(shape) {
            return Vec::new();
        }

        let result_count = count.min(line_count);
        let mut translations: Vec<Option<FloatPoint>> = vec![None; result_count];
        let mut min_dists = vec![f64::MAX; result_count];
        let mut current = line_count - 1;

        for next in 0..line_count {
            let mut current_max = 0.0;
            let mut translation = FloatPoint::ZERO;
            let border = self.border_line(current);

            for corner_index in 0..shape.border_line_count() {
                let corner = shape.corner_approx(corner_index);

                if border.side_of_float(corner) == Side::OnTheRight {
                    let projection = corner.projection_approx(&border);
                    let distance = projection.distance_square(corner);

                    if distance > current_max {
                        current_max = distance;
                        translation = projection.subtract(corner);
                    }
                }
            }

            for j in 0..result_count {
                if current_max < min_dists[j] {
                    // the original shifts forward, repeating the entry at j; results depend on it
                    for k in j + 1..result_count {
                        min_dists[k] = min_dists[k - 1];
                        translations[k] = translations[k - 1];
                    }

                    min_dists[j] = current_max;
                    translations[j] = Some(translation);

                    break;
                }
            }

            current = next;
        }

        translations
            .into_iter()
            .map(|p| p.unwrap_or(FloatPoint::ZERO))
            .collect()
    }

    pub fn shrink(&self, offset: f64) -> TileShape {
        let result = self.offset(-offset);

        if result.is_empty() {
            let centre_box = self.centre_of_gravity().bounding_box();

            return self.intersection(&TileShape::Box(centre_box));
        }

        result
    }

    pub fn length(&self) -> f64 {
        if !self.is_bounded() {
            return f64::from(i32::MAX);
        }

        let dimension = self.dimension();

        if dimension <= 0 {
            return 0.0;
        }

        if dimension == 1 {
            return self.circumference() / 2.0;
        }

        let mut max_distance = -1.0;
        let mut max_distance2 = -1.0;
        let gravity = self.centre_of_gravity();

        for i in 0..self.border_line_count() {
            let distance = self.border_line(i).signed_distance(gravity).abs();

            if distance > max_distance {
                max_distance2 = max_distance;
                max_distance = distance;
            } else if distance > max_distance2 {
                max_distance2 = distance;
            }
        }

        max_distance + max_distance2
    }

    pub fn touching_sides(&self, other: &TileShape) -> Option<(usize, usize)> {
        let mut side_no2 = 0;
        let mut dir2 = None;

        for i in 0..other.border_line_count() {
            let direction = other.border_line(i).direction();

            if direction.compare_to_int(IntDirection::LEFT) >= 0 {
                side_no2 = i;
                dir2 = Some(direction.opposite());

                break;
            }
        }

        let mut dir2 = dir2?;
        let mut side_no1 = 0;
        let mut dir1 = self.border_line(0).direction();
        let max_index = self.border_line_count() + other.border_line_count();

        for _ in 0..max_index {
            let compare = dir2.compare_to(&dir1);

            if compare == 0
                && self
                    .border_line(side_no1)
                    .is_equal_or_opposite(&other.border_line(side_no2))
            {
                return Some((side_no1, side_no2));
            }

            if compare >= 0 {
                side_no1 = (side_no1 + 1) % self.border_line_count();
                dir1 = self.border_line(side_no1).direction();
            } else {
                side_no2 = (side_no2 + 1) % other.border_line_count();
                dir2 = other.border_line(side_no2).direction().opposite();
            }
        }

        None
    }

    pub fn distance_to_the_left(&self, line: &Line) -> f64 {
        let mut result = f64::from(i32::MAX);

        for i in 0..self.border_line_count() {
            let corner = self.corner_approx(i);
            let mut side = line.side_of_float_tolerance(corner, 1.0);

            if side == Side::Collinear {
                side = line.side_of(&self.corner(i));
            }

            if side == Side::OnTheRight {
                result = -1.0;

                break;
            }

            result = java_min(result, line.signed_distance(corner));
        }

        result
    }

    pub fn side_of_line(&self, line: &Line) -> Side {
        let mut on_the_left = false;
        let mut on_the_right = false;

        for i in 0..self.border_line_count() {
            match line.side_of(&self.corner(i)) {
                Side::OnTheLeft => on_the_right = true,
                Side::OnTheRight => on_the_left = true,
                Side::Collinear => {}
            }

            if on_the_left && on_the_right {
                return Side::Collinear;
            }
        }

        if on_the_left {
            Side::OnTheLeft
        } else {
            Side::OnTheRight
        }
    }

    pub fn turn_90_degree(&self, factor: i32, pole: IntPoint) -> TileShape {
        if let TileShape::Box(b) = self {
            return TileShape::Box(b.turn_90_degree(factor, pole));
        }

        let lines = (0..self.border_line_count())
            .map(|i| self.border_line(i).turn_90_degree(factor, pole))
            .collect();

        TileShape::from_lines(lines)
    }

    pub fn mirror_vertical(&self, pole: IntPoint) -> TileShape {
        let lines = (0..self.border_line_count())
            .map(|i| self.border_line(i).mirror_vertical(pole))
            .collect();

        TileShape::from_lines(lines)
    }

    pub fn mirror_horizontal(&self, pole: IntPoint) -> TileShape {
        let lines = (0..self.border_line_count())
            .map(|i| self.border_line(i).mirror_horizontal(pole))
            .collect();

        TileShape::from_lines(lines)
    }

    pub fn rotate_approx(&self, angle: f64, pole: FloatPoint) -> TileShape {
        if angle == 0.0 {
            return self.clone();
        }

        let corners: Vec<Point> = (0..self.border_line_count())
            .map(|i| Point::Int(self.corner_approx(i).rotate(angle, pole).round()))
            .collect();

        let polygon_corners = Polygon::new(&corners).corner_array();

        match polygon_corners.len() {
            0 => TileShape::Simplex(Simplex::empty()),
            1 => TileShape::Box(TileShape::from_point(&polygon_corners[0])),
            2 => match Polyline::from_corners(&polygon_corners) {
                Ok(polyline) => TileShape::Simplex(LineSegment::new(&polyline, 0).to_simplex()),
                Err(_) => TileShape::Simplex(Simplex::empty()),
            },
            _ => TileShape::from_convex_polygon(&polygon_corners)
                .unwrap_or_else(|_| TileShape::Simplex(Simplex::empty())),
        }
    }

    pub fn intersecting_border_line_no(
        &self,
        point: &Point,
        direction: &Direction,
    ) -> Option<usize> {
        if !self.contains(point) {
            return None;
        }

        let from = point.to_float();
        let intersection_line = Line::with_direction(point, direction).ok()?;
        let second = intersection_line.b.to_float();
        let mut result = None;
        let mut min_distance = crate::java::float_max_value();

        for i in 0..self.border_line_count() {
            let border = self.border_line(i);
            let intersection = border.intersection_approx(&intersection_line);

            if intersection.x >= f64::from(i32::MAX) {
                continue;
            }

            let distance = intersection.distance_square(from);

            if distance < min_distance {
                let direction_ok = border.side_of_float(second) == Side::OnTheLeft
                    || second.distance_square(intersection) < distance;

                if direction_ok {
                    result = Some(i);
                    min_distance = distance;
                }
            }
        }

        result
    }

    pub fn cutout_polyline(&self, polyline: &Polyline) -> Vec<Polyline> {
        let intersections = self.entrance_points(polyline);
        let first_corner = polyline.first_corner();
        let first_inside = self.contains_inside(&first_corner);

        if intersections.is_empty() {
            return if first_inside {
                Vec::new()
            } else {
                vec![polyline.clone()]
            };
        }

        let mut pieces = Vec::new();
        let mut index = 0;
        let (line_no, edge_no) = intersections[index];
        let first_intersection = polyline.lines[line_no].intersection(&self.border_line(edge_no));

        if !first_inside {
            if first_corner != first_intersection {
                let mut lines = polyline.lines[..=line_no].to_vec();
                lines.push(self.border_line(edge_no));
                push_piece(&mut pieces, lines);
            }

            index += 1;
        }

        while index + 1 < intersections.len() {
            let (current_line, current_edge) = intersections[index];
            let (next_line, next_edge) = intersections[index + 1];
            let insert =
                (current_line + 1..next_line).any(|i| self.is_outside(&polyline.corner(i)));

            if insert {
                let mut lines = vec![self.border_line(current_edge)];
                lines.extend_from_slice(&polyline.lines[current_line..=next_line]);
                lines.push(self.border_line(next_edge));
                push_piece(&mut pieces, lines);
            }

            index += 2;
        }

        if index < intersections.len() {
            let (line_no, edge_no) = intersections[index];
            let mut lines = vec![self.border_line(edge_no)];
            lines.extend_from_slice(&polyline.lines[line_no..]);
            push_piece(&mut pieces, lines);
        }

        pieces
    }

    pub fn entrance_points(&self, polyline: &Polyline) -> Vec<(usize, usize)> {
        let mut result = Vec::new();
        let mut prev: Option<(usize, usize)> = None;

        for line_index in 1..polyline.lines.len().saturating_sub(1) {
            let segment = LineSegment::new(polyline, line_index);

            for edge_index in segment.border_intersections(self) {
                if prev != Some((line_index, edge_index)) {
                    result.push((line_index, edge_index));
                    prev = Some((line_index, edge_index));
                }
            }
        }

        result
    }

    pub fn split_to_convex(&self) -> Vec<TileShape> {
        vec![self.clone()]
    }

    pub fn split_into_slices(&self, count: i32) -> Vec<TileShape> {
        let n = count.max(1) as usize;

        if n == 1 {
            return vec![self.clone()];
        }

        let b = self.bounding_box();
        let along_x = b.width() >= b.height();
        let low = i64::from(if along_x { b.ll.x } else { b.ll.y });
        let extent = i64::from(if along_x { b.width() } else { b.height() });
        let mut result = Vec::with_capacity(n);

        for i in 0..n as i64 {
            let from = (low + extent * i / n as i64) as i32;
            let to = (low + extent * (i + 1) / n as i64) as i32;
            let slab = if along_x {
                IntBox::new(from, b.ll.y, to, b.ur.y)
            } else {
                IntBox::new(b.ll.x, from, b.ur.x, to)
            };

            let slice = (to > from).then(|| self.intersection_with_simplify(&TileShape::Box(slab)));

            result.push(match slice {
                Some(s) if !s.is_empty() && s.dimension() >= 2 => s,
                _ => self.clone(),
            });
        }

        result
    }

    pub fn split_to_tight_octagons(shapes: &[TileShape], tolerance: f64) -> Vec<TileShape> {
        let mut pieces = Vec::new();

        for shape in shapes {
            add_tight_octagon_pieces(shape, tolerance, 0, &mut pieces);
        }

        pieces
    }

    pub fn bounding_octagon_excess(&self) -> f64 {
        let Some(octagon) = self.bounding_octagon() else {
            return f64::MAX;
        };
        let mut result = 0.0;

        for i in 0..octagon.border_line_count() {
            result = java_max(
                result,
                self.distance(Point::Int(octagon.corner(i)).to_float()),
            );
        }

        result
    }

    pub fn divide_into_sections(&self, max_section_width: f64) -> Vec<TileShape> {
        if self.is_empty() {
            return vec![self.clone()];
        }

        self.bounding_box()
            .divide_into_sections(max_section_width)
            .into_iter()
            .map(|b| self.intersection_with_simplify(&TileShape::Box(b)))
            .filter(|s| s.dimension() == 2)
            .collect()
    }

    pub fn is_intersected_interior_by_segment(&self, segment: &LineSegment) -> bool {
        self.is_intersected_interior_by(
            &segment.start_point(),
            &segment.end_point(),
            &segment.line(),
        )
    }

    pub fn is_intersected_interior_by(&self, start: &Point, end: &Point, line: &Line) -> bool {
        let start_f = start.to_float();
        let end_f = end.to_float();
        let count = self.border_line_count();
        let mut start_sides = Vec::with_capacity(count);
        let mut end_sides = Vec::with_capacity(count);

        for i in 0..count {
            let border = self.border_line(i);
            let mut start_side = border.side_of_float_tolerance(start_f, 1.0);

            if start_side == Side::Collinear {
                start_side = border.side_of(start);
            }

            let mut end_side = border.side_of_float_tolerance(end_f, 1.0);

            if end_side == Side::Collinear {
                end_side = border.side_of(end);
            }

            if start_side != Side::OnTheRight && end_side != Side::OnTheRight {
                return false;
            }

            start_sides.push(start_side);
            end_sides.push(end_side);
        }

        if start_sides.iter().all(|s| *s == Side::OnTheRight) {
            return true;
        }

        if end_sides.iter().all(|s| *s == Side::OnTheRight) {
            return true;
        }

        for i in 0..count {
            let start_side = start_sides[i];
            let end_side = end_sides[i];

            if start_side == end_side {
                continue;
            }

            if start_side == Side::Collinear && end_side == Side::OnTheLeft
                || end_side == Side::Collinear && start_side == Side::OnTheLeft
            {
                continue;
            }

            let side_of_corner = |index: usize| {
                let side = line.side_of_float_tolerance(self.corner_approx(index), 1.0);

                if side == Side::Collinear {
                    line.side_of(&self.corner(index))
                } else {
                    side
                }
            };

            let prev_side = side_of_corner(i);
            let next_side = side_of_corner(if i == count - 1 { 0 } else { i + 1 });

            if prev_side == Side::OnTheLeft && next_side == Side::OnTheRight
                || prev_side == Side::OnTheRight && next_side == Side::OnTheLeft
            {
                return true;
            }
        }

        false
    }

    pub fn nearest_border_projections(
        &self,
        point: IntPoint,
        max_result_points: i32,
    ) -> Vec<IntPoint> {
        match self {
            TileShape::Box(b) => b.nearest_border_projections(point, max_result_points),
            TileShape::Octagon(o) => o.nearest_border_projections(point, max_result_points),
            TileShape::Simplex(_) => Vec::new(),
        }
    }
}

fn push_piece(pieces: &mut Vec<Polyline>, lines: Vec<Line>) {
    let piece = Polyline::from_lines(lines);

    if !piece.is_empty() {
        pieces.push(piece);
    }
}

fn add_tight_octagon_pieces(
    shape: &TileShape,
    tolerance: f64,
    depth: i32,
    pieces: &mut Vec<TileShape>,
) {
    if shape.dimension() < 2
        || depth >= MAX_TIGHT_OCTAGON_SPLIT_DEPTH
        || shape.bounding_octagon_excess() <= tolerance
    {
        pieces.push(shape.clone());

        return;
    }

    let b = shape.bounding_box();

    if b.width().max(b.height()) < 2 {
        pieces.push(shape.clone());

        return;
    }

    let halves = if b.width() >= b.height() {
        let middle = b.ll.x + b.width() / 2;

        [
            IntBox::new(b.ll.x, b.ll.y, middle, b.ur.y),
            IntBox::new(middle, b.ll.y, b.ur.x, b.ur.y),
        ]
    } else {
        let middle = b.ll.y + b.height() / 2;

        [
            IntBox::new(b.ll.x, b.ll.y, b.ur.x, middle),
            IntBox::new(b.ll.x, middle, b.ur.x, b.ur.y),
        ]
    };

    for half in halves {
        let piece = shape.intersection_with_simplify(&TileShape::Box(half));

        if !piece.is_empty() && piece.dimension() == 2 {
            add_tight_octagon_pieces(&piece, tolerance, depth + 1, pieces);
        }
    }
}
