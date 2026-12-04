// ported from: geometry/planar/PlacementTransform.java

use crate::GeometryError;
use crate::circle::Circle;
use crate::float_point::FloatPoint;
use crate::int_box::IntBox;
use crate::line_segment::LineSegment;
use crate::point::Point;
use crate::polygon_shape::PolygonShape;
use crate::polyline::Polyline;
use crate::polyline_area::PolylineArea;
use crate::polyline_shape::{PolylineShape, PolylineShapeOps};
use crate::shape::{Area, Shape};
use crate::tile_shape::TileShape;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacementTransform {
    location: FloatPoint,
    rotation: f64,
    mirrored: bool,
    rotate_first: bool,
}

impl PlacementTransform {
    pub fn new(
        location: FloatPoint,
        rotation: f64,
        mirrored: bool,
        rotate_first: bool,
    ) -> PlacementTransform {
        PlacementTransform {
            location,
            rotation,
            mirrored,
            rotate_first,
        }
    }

    pub fn direction(&self, point: FloatPoint) -> FloatPoint {
        let mut result = point;

        if self.mirrored && !self.rotate_first {
            result = FloatPoint::new(-result.x, result.y);
        }

        result = rotate(result, self.rotation);

        if self.mirrored && self.rotate_first {
            result = FloatPoint::new(-result.x, result.y);
        }

        result
    }

    pub fn point(&self, point: FloatPoint) -> FloatPoint {
        let offset = self.direction(point);

        FloatPoint::new(self.location.x + offset.x, self.location.y + offset.y)
    }

    pub fn pad_point(
        &self,
        point: FloatPoint,
        offset: FloatPoint,
        pin_rotation: f64,
    ) -> FloatPoint {
        let rotated = rotate(point, pin_rotation);

        self.point(FloatPoint::new(offset.x + rotated.x, offset.y + rotated.y))
    }

    pub fn shape(
        &self,
        shape: &Shape,
        offset: FloatPoint,
        pin_rotation: f64,
    ) -> Result<Shape, GeometryError> {
        if shape.is_empty() {
            return Ok(shape.clone());
        }

        match shape {
            Shape::Circle(c) => Ok(Shape::Circle(Circle::new(
                self.pad_point(c.center.to_float(), offset, pin_rotation)
                    .round(),
                c.radius,
            ))),
            Shape::Tile(t) => Ok(Shape::Tile(self.tile(
                &t.corner_approx_arr(),
                offset,
                pin_rotation,
            )?)),
            Shape::Polygon(p) => Ok(Shape::Polygon(self.polygon(
                &p.corner_approx_arr(),
                offset,
                pin_rotation,
            ))),
        }
    }

    fn placed_corners(
        &self,
        corners: &[FloatPoint],
        offset: FloatPoint,
        pin_rotation: f64,
    ) -> Vec<Point> {
        let mut placed: Vec<Point> = corners
            .iter()
            .map(|c| Point::Int(self.pad_point(*c, offset, pin_rotation).round()))
            .collect();

        if self.mirrored {
            placed.reverse();
        }

        placed
    }

    fn polygon(
        &self,
        corners: &[FloatPoint],
        offset: FloatPoint,
        pin_rotation: f64,
    ) -> PolygonShape {
        PolygonShape::from_corners(&self.placed_corners(corners, offset, pin_rotation))
    }

    fn tile(
        &self,
        corners: &[FloatPoint],
        offset: FloatPoint,
        pin_rotation: f64,
    ) -> Result<TileShape, GeometryError> {
        let mut unique: Vec<Point> = Vec::new();

        for p in self.placed_corners(corners, offset, pin_rotation) {
            if !unique.contains(&p) {
                unique.push(p);
            }
        }

        let normalized = if unique.len() < 3 {
            unique
        } else {
            PolygonShape::from_corners(&unique).corners
        };

        Ok(match normalized.len() {
            0 => TileShape::Box(IntBox::EMPTY),
            1 => TileShape::Box(TileShape::from_point(&normalized[0])),
            2 => TileShape::Simplex(
                LineSegment::new(&Polyline::from_corners(&normalized)?, 1).to_simplex(),
            ),
            _ => TileShape::from_convex_polygon(&normalized)?,
        })
    }

    fn polyline_shape(&self, shape: &PolylineShape) -> Result<PolylineShape, GeometryError> {
        if shape.is_empty() {
            return Ok(shape.clone());
        }

        let corners = shape.corner_approx_arr();

        Ok(match shape {
            PolylineShape::Tile(_) => {
                PolylineShape::Tile(self.tile(&corners, FloatPoint::ZERO, 0.0)?)
            }
            PolylineShape::Polygon(_) => {
                PolylineShape::Polygon(self.polygon(&corners, FloatPoint::ZERO, 0.0))
            }
        })
    }

    pub fn area(&self, area: &Area) -> Result<Area, GeometryError> {
        match area {
            Area::Shape(s) => Ok(Area::Shape(self.shape(s, FloatPoint::ZERO, 0.0)?)),
            Area::Polyline(a) => {
                let border = self.polyline_shape(&a.border)?;

                if a.holes.is_empty() {
                    return Ok(Area::Shape(border.into()));
                }

                let holes = a
                    .holes
                    .iter()
                    .map(|h| self.polyline_shape(h))
                    .collect::<Result<Vec<_>, _>>()?;

                Ok(Area::Polyline(PolylineArea::new(border, holes)))
            }
        }
    }
}

pub fn rotate(point: FloatPoint, degrees: f64) -> FloatPoint {
    if degrees % 90.0 == 0.0 {
        point.turn_90_degree(((degrees / 90.0) as i32).rem_euclid(4))
    } else {
        point.rotate(degrees.to_radians(), FloatPoint::ZERO)
    }
}
