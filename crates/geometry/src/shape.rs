// ported from: geometry/planar/Shape.java, geometry/planar/Area.java, geometry/planar/Ellipse.java, geometry/planar/ShapeBoundingDirections.java

use std::f64::consts::PI;

use crate::GeometryError;
use crate::circle::Circle;
use crate::float_point::FloatPoint;
use crate::int_box::IntBox;
use crate::int_octagon::IntOctagon;
use crate::point::{IntPoint, Point};
use crate::polygon_shape::PolygonShape;
use crate::polyline_area::PolylineArea;
use crate::polyline_shape::{PolylineShape, PolylineShapeOps};
use crate::tile_shape::{RegularTileShape, TileShape};
use crate::vector::Vector;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundingDirections {
    Orthogonal,
    FortyfiveDegree,
}

impl BoundingDirections {
    pub fn count(self) -> usize {
        match self {
            BoundingDirections::Orthogonal => 4,
            BoundingDirections::FortyfiveDegree => 8,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ellipse {
    pub center: FloatPoint,
    pub rotation: f64,
    pub bigger_radius: f64,
    pub smaller_radius: f64,
}

impl Ellipse {
    pub fn new(center: FloatPoint, rotation: f64, radius1: f64, radius2: f64) -> Ellipse {
        let (bigger_radius, smaller_radius, mut rotation) = if radius1 >= radius2 {
            (radius1, radius2, rotation)
        } else {
            (radius2, radius1, rotation + 0.5 * PI)
        };

        while rotation >= PI {
            rotation -= PI;
        }

        while rotation < 0.0 {
            rotation += PI;
        }

        Ellipse {
            center,
            rotation,
            bigger_radius,
            smaller_radius,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    Tile(TileShape),
    Polygon(PolygonShape),
    Circle(Circle),
}

macro_rules! dispatch {
    ($self:ident, $s:ident => $body:expr) => {
        match $self {
            Shape::Tile($s) => $body,
            Shape::Polygon($s) => $body,
            Shape::Circle($s) => $body,
        }
    };
}

impl Shape {
    pub fn is_empty(&self) -> bool {
        dispatch!(self, s => s.is_empty())
    }

    pub fn is_bounded(&self) -> bool {
        dispatch!(self, s => s.is_bounded())
    }

    pub fn dimension(&self) -> i32 {
        dispatch!(self, s => s.dimension())
    }

    pub fn bounding_box(&self) -> IntBox {
        dispatch!(self, s => s.bounding_box())
    }

    pub fn bounding_octagon(&self) -> Option<IntOctagon> {
        match self {
            Shape::Tile(t) => t.bounding_octagon(),
            Shape::Polygon(p) => Some(p.bounding_octagon()),
            Shape::Circle(c) => Some(c.bounding_octagon()),
        }
    }

    pub fn bounding_tile(&self) -> TileShape {
        match self {
            Shape::Tile(t) => t.bounding_tile(),
            Shape::Polygon(p) => p.bounding_tile(),
            Shape::Circle(c) => c.bounding_tile(),
        }
    }

    pub fn bounding_shape(&self, dirs: BoundingDirections) -> Option<RegularTileShape> {
        match dirs {
            BoundingDirections::Orthogonal => Some(RegularTileShape::Box(self.bounding_box())),
            BoundingDirections::FortyfiveDegree => {
                self.bounding_octagon().map(RegularTileShape::Octagon)
            }
        }
    }

    pub fn is_contained_in(&self, b: &IntBox) -> bool {
        match self {
            Shape::Tile(t) => t.is_contained_in(b),
            Shape::Polygon(p) => p.is_contained_in(b),
            Shape::Circle(c) => c.is_contained_in(b),
        }
    }

    pub fn contains(&self, point: &Point) -> bool {
        dispatch!(self, s => s.contains(point))
    }

    pub fn contains_float(&self, point: FloatPoint) -> bool {
        dispatch!(self, s => s.contains_float(point))
    }

    pub fn is_outside(&self, point: &Point) -> bool {
        dispatch!(self, s => s.is_outside(point))
    }

    pub fn contains_inside(&self, point: &Point) -> bool {
        dispatch!(self, s => s.contains_inside(point))
    }

    pub fn contains_on_border(&self, point: &Point) -> bool {
        dispatch!(self, s => s.contains_on_border(point))
    }

    pub fn circumference(&self) -> f64 {
        dispatch!(self, s => s.circumference())
    }

    pub fn area(&self) -> f64 {
        dispatch!(self, s => s.area())
    }

    pub fn centre_of_gravity(&self) -> FloatPoint {
        dispatch!(self, s => s.centre_of_gravity())
    }

    pub fn distance(&self, point: FloatPoint) -> f64 {
        dispatch!(self, s => s.distance(point))
    }

    pub fn border_distance(&self, point: FloatPoint) -> f64 {
        dispatch!(self, s => s.border_distance(point))
    }

    pub fn smallest_radius(&self) -> f64 {
        dispatch!(self, s => s.smallest_radius())
    }

    pub fn nearest_point_approx(&self, from: FloatPoint) -> Option<FloatPoint> {
        match self {
            Shape::Tile(t) => Some(t.nearest_point_approx(from)),
            Shape::Polygon(p) => p.nearest_point_approx(from),
            Shape::Circle(_) => None,
        }
    }

    pub fn corner_approx_arr(&self) -> Vec<FloatPoint> {
        match self {
            Shape::Tile(t) => t.corner_approx_arr(),
            Shape::Polygon(p) => p.corner_approx_arr(),
            Shape::Circle(_) => Vec::new(),
        }
    }

    pub fn split_to_convex(&self) -> Option<Vec<TileShape>> {
        match self {
            Shape::Tile(t) => Some(t.split_to_convex()),
            Shape::Polygon(p) => p.split_to_convex().map(<[TileShape]>::to_vec),
            Shape::Circle(c) => Some(c.split_to_convex()),
        }
    }

    pub fn enlarge(&self, offset: f64) -> Option<Shape> {
        Some(match self {
            Shape::Tile(t) => Shape::Tile(t.enlarge(offset)),
            Shape::Polygon(p) => Shape::Polygon(p.enlarge(offset)?),
            Shape::Circle(c) => Shape::Circle(c.enlarge(offset)),
        })
    }

    pub fn translate_by(&self, vector: &Vector) -> Result<Shape, GeometryError> {
        Ok(match self {
            Shape::Tile(t) => Shape::Tile(t.translate_by(vector)?),
            Shape::Polygon(p) => Shape::Polygon(p.translate_by(vector)),
            Shape::Circle(c) => Shape::Circle(c.translate_by(vector)?),
        })
    }

    pub fn turn_90_degree(&self, factor: i32, pole: IntPoint) -> Shape {
        match self {
            Shape::Tile(t) => Shape::Tile(t.turn_90_degree(factor, pole)),
            Shape::Polygon(p) => Shape::Polygon(p.turn_90_degree(factor, pole)),
            Shape::Circle(c) => Shape::Circle(c.turn_90_degree(factor, pole)),
        }
    }

    pub fn rotate_approx(&self, angle: f64, pole: FloatPoint) -> Shape {
        match self {
            Shape::Tile(t) => Shape::Tile(t.rotate_approx(angle, pole)),
            Shape::Polygon(p) => Shape::Polygon(p.rotate_approx(angle, pole)),
            Shape::Circle(c) => Shape::Circle(c.rotate_approx(angle, pole)),
        }
    }

    pub fn mirror_vertical(&self, pole: IntPoint) -> Shape {
        match self {
            Shape::Tile(t) => Shape::Tile(t.mirror_vertical(pole)),
            Shape::Polygon(p) => Shape::Polygon(p.mirror_vertical(pole)),
            Shape::Circle(c) => Shape::Circle(c.mirror_vertical(pole)),
        }
    }

    pub fn mirror_horizontal(&self, pole: IntPoint) -> Shape {
        match self {
            Shape::Tile(t) => Shape::Tile(t.mirror_horizontal(pole)),
            Shape::Polygon(p) => Shape::Polygon(p.mirror_horizontal(pole)),
            Shape::Circle(c) => Shape::Circle(c.mirror_horizontal(pole)),
        }
    }

    pub fn intersects_tile(&self, tile: &TileShape) -> bool {
        match self {
            Shape::Tile(t) => t.intersects_tile(tile),
            Shape::Polygon(p) => p.intersects_tile(tile),
            Shape::Circle(c) => c.intersects_tile(tile),
        }
    }

    pub fn intersects_circle(&self, circle: &Circle) -> bool {
        match self {
            Shape::Tile(t) => t.intersects_circle(circle),
            Shape::Polygon(p) => p.intersects_circle(circle),
            Shape::Circle(c) => c.intersects_circle(circle),
        }
    }

    pub fn intersects(&self, other: &Shape) -> bool {
        match (self, other) {
            (Shape::Polygon(p), Shape::Polygon(o)) => p.intersects_polygon(o),
            (_, Shape::Tile(t)) => self.intersects_tile(t),
            (_, Shape::Circle(c)) => self.intersects_circle(c),
            (Shape::Tile(t), Shape::Polygon(o)) => o.intersects_tile(t),
            (Shape::Circle(c), Shape::Polygon(o)) => o.intersects_circle(c),
        }
    }

    pub fn polyline_shape(&self) -> Option<PolylineShape> {
        match self {
            Shape::Tile(t) => Some(PolylineShape::Tile(t.clone())),
            Shape::Polygon(p) => Some(PolylineShape::Polygon(p.clone())),
            Shape::Circle(_) => None,
        }
    }
}

impl From<PolylineShape> for Shape {
    fn from(shape: PolylineShape) -> Shape {
        match shape {
            PolylineShape::Tile(t) => Shape::Tile(t),
            PolylineShape::Polygon(p) => Shape::Polygon(p),
        }
    }
}

#[derive(Clone, Debug)]
pub enum Area {
    Shape(Shape),
    Polyline(PolylineArea),
}

impl Area {
    pub fn is_empty(&self) -> bool {
        match self {
            Area::Shape(s) => s.is_empty(),
            Area::Polyline(a) => a.is_empty(),
        }
    }

    pub fn is_bounded(&self) -> bool {
        match self {
            Area::Shape(s) => s.is_bounded(),
            Area::Polyline(a) => a.is_bounded(),
        }
    }

    pub fn dimension(&self) -> i32 {
        match self {
            Area::Shape(s) => s.dimension(),
            Area::Polyline(a) => a.dimension(),
        }
    }

    pub fn is_contained_in(&self, b: &IntBox) -> bool {
        match self {
            Area::Shape(s) => s.is_contained_in(b),
            Area::Polyline(a) => a.is_contained_in(b),
        }
    }

    pub fn border(&self) -> Shape {
        match self {
            Area::Shape(s) => s.clone(),
            Area::Polyline(a) => a.border.clone().into(),
        }
    }

    pub fn holes(&self) -> Vec<Shape> {
        match self {
            Area::Shape(_) => Vec::new(),
            Area::Polyline(a) => a.holes.iter().cloned().map(Shape::from).collect(),
        }
    }

    pub fn bounding_box(&self) -> IntBox {
        match self {
            Area::Shape(s) => s.bounding_box(),
            Area::Polyline(a) => a.bounding_box(),
        }
    }

    pub fn bounding_octagon(&self) -> Option<IntOctagon> {
        match self {
            Area::Shape(s) => s.bounding_octagon(),
            Area::Polyline(a) => a.bounding_octagon(),
        }
    }

    pub fn contains(&self, point: &Point) -> bool {
        match self {
            Area::Shape(s) => s.contains(point),
            Area::Polyline(a) => a.contains(point),
        }
    }

    pub fn contains_float(&self, point: FloatPoint) -> bool {
        match self {
            Area::Shape(s) => s.contains_float(point),
            Area::Polyline(a) => a.contains_float(point),
        }
    }

    pub fn nearest_point_approx(&self, from: FloatPoint) -> Option<FloatPoint> {
        match self {
            Area::Shape(s) => s.nearest_point_approx(from),
            Area::Polyline(a) => a.nearest_point_approx(from),
        }
    }

    pub fn corner_approx_arr(&self) -> Vec<FloatPoint> {
        match self {
            Area::Shape(s) => s.corner_approx_arr(),
            Area::Polyline(a) => a.corner_approx_arr(),
        }
    }

    pub fn split_to_convex(&self) -> Option<Vec<TileShape>> {
        match self {
            Area::Shape(s) => s.split_to_convex(),
            Area::Polyline(a) => a.split_to_convex().map(<[TileShape]>::to_vec),
        }
    }

    pub fn translate_by(&self, vector: &Vector) -> Result<Area, GeometryError> {
        Ok(match self {
            Area::Shape(s) => Area::Shape(s.translate_by(vector)?),
            Area::Polyline(a) => Area::Polyline(a.translate_by(vector)?),
        })
    }

    pub fn turn_90_degree(&self, factor: i32, pole: IntPoint) -> Area {
        match self {
            Area::Shape(s) => Area::Shape(s.turn_90_degree(factor, pole)),
            Area::Polyline(a) => Area::Polyline(a.turn_90_degree(factor, pole)),
        }
    }

    pub fn rotate_approx(&self, angle: f64, pole: FloatPoint) -> Area {
        match self {
            Area::Shape(s) => Area::Shape(s.rotate_approx(angle, pole)),
            Area::Polyline(a) => Area::Polyline(a.rotate_approx(angle, pole)),
        }
    }

    pub fn mirror_vertical(&self, pole: IntPoint) -> Area {
        match self {
            Area::Shape(s) => Area::Shape(s.mirror_vertical(pole)),
            Area::Polyline(a) => Area::Polyline(a.mirror_vertical(pole)),
        }
    }

    pub fn mirror_horizontal(&self, pole: IntPoint) -> Area {
        match self {
            Area::Shape(s) => Area::Shape(s.mirror_horizontal(pole)),
            Area::Polyline(a) => Area::Polyline(a.mirror_horizontal(pole)),
        }
    }
}
