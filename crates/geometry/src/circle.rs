// ported from: geometry/planar/Circle.java

use crate::GeometryError;
use crate::direction::Direction;
use crate::float_point::{FloatPoint, java_max};
use crate::int_box::IntBox;
use crate::int_octagon::IntOctagon;
use crate::java::{ceil_i32, floor_i32, round};
use crate::line::Line;
use crate::point::{IntPoint, Point};
use crate::simplex::Simplex;
use crate::tile_shape::TileShape;
use crate::vector::{IntVector, Vector};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Circle {
    pub center: IntPoint,
    pub radius: i32,
}

impl Circle {
    pub fn new(center: IntPoint, radius: i32) -> Circle {
        Circle {
            center,
            radius: radius.wrapping_abs(),
        }
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn is_bounded(&self) -> bool {
        true
    }

    pub fn dimension(&self) -> i32 {
        if self.radius == 0 { 0 } else { 2 }
    }

    pub fn circumference(&self) -> f64 {
        2.0 * std::f64::consts::PI * f64::from(self.radius)
    }

    pub fn area(&self) -> f64 {
        (std::f64::consts::PI * f64::from(self.radius)) * f64::from(self.radius)
    }

    pub fn centre_of_gravity(&self) -> FloatPoint {
        self.center.to_float()
    }

    fn radius_square(&self) -> f64 {
        f64::from(self.radius) * f64::from(self.radius)
    }

    pub fn is_outside(&self, point: &Point) -> bool {
        point.to_float().distance_square(self.center.to_float()) > self.radius_square()
    }

    pub fn contains(&self, point: &Point) -> bool {
        !self.is_outside(point)
    }

    pub fn contains_float(&self, point: FloatPoint) -> bool {
        point.distance_square(self.center.to_float()) <= self.radius_square()
    }

    pub fn contains_inside(&self, point: &Point) -> bool {
        point.to_float().distance_square(self.center.to_float()) < self.radius_square()
    }

    pub fn contains_on_border(&self, point: &Point) -> bool {
        point.to_float().distance_square(self.center.to_float()) == self.radius_square()
    }

    pub fn distance(&self, point: FloatPoint) -> f64 {
        java_max(
            point.distance(self.center.to_float()) - f64::from(self.radius),
            0.0,
        )
    }

    pub fn smallest_radius(&self) -> f64 {
        f64::from(self.radius)
    }

    pub fn bounding_box(&self) -> IntBox {
        let c = self.center;
        let r = self.radius;

        IntBox::new(c.x - r, c.y - r, c.x + r, c.y + r)
    }

    pub fn bounding_octagon(&self) -> IntOctagon {
        let c = self.center;
        let r = self.radius;
        let left_x = c.x - r;
        let right_x = c.x + r;
        let sqrt2_minus1 = 2f64.sqrt() - 1.0;
        let ceil_corner = ceil_i32(sqrt2_minus1 * f64::from(r));
        let floor_corner = floor_i32(sqrt2_minus1 * f64::from(r));

        IntOctagon::new(
            left_x,
            c.y - r,
            right_x,
            c.y + r,
            left_x - (c.y + floor_corner),
            right_x - (c.y - ceil_corner),
            left_x + (c.y - floor_corner),
            right_x + (c.y + ceil_corner),
        )
    }

    pub fn bounding_tile(&self) -> TileShape {
        TileShape::Octagon(self.bounding_octagon())
    }

    pub fn bounding_tile_max_segment(&self, max_segment_length: i32) -> TileShape {
        if max_segment_length <= 0 {
            return self.bounding_tile();
        }

        self.bounding_tile_with_divisions(self.radius / max_segment_length + 1)
    }

    pub fn bounding_tile_with_divisions(&self, quadrant_division_count: i32) -> TileShape {
        if self.radius <= 0 || quadrant_division_count <= 2 {
            return self.bounding_tile();
        }

        let divisions = quadrant_division_count as usize;
        let mut tangents = vec![Line::from_coordinates(0, 0, 1, 0); divisions * 4];

        for i in 0..divisions {
            let angle = i as f64 * std::f64::consts::PI / (2.0 * divisions as f64);

            let (delta, direction) = if i == 0 {
                (IntVector::new(self.radius, 0), Direction::UP)
            } else {
                (
                    IntVector::new(
                        ceil_i32(angle.cos() * f64::from(self.radius)),
                        ceil_i32(angle.sin() * f64::from(self.radius)),
                    ),
                    Direction::approx(angle + std::f64::consts::PI / 2.0),
                )
            };

            let a = Point::Int(self.center.translate_by(delta));
            let Ok(tangent) = Line::with_direction(&a, &direction) else {
                return self.bounding_tile();
            };

            tangents[divisions + i] = tangent;
            tangents[2 * divisions + i] = tangent.turn_90_degree(1, self.center);
            tangents[3 * divisions + i] = tangent.turn_90_degree(2, self.center);
            tangents[i] = tangent.turn_90_degree(3, self.center);
        }

        TileShape::from_lines(tangents)
    }

    pub fn is_contained_in(&self, b: &IntBox) -> bool {
        let c = self.center;
        let r = self.radius;

        b.ll.x <= c.x - r && b.ll.y <= c.y - r && b.ur.x >= c.x + r && b.ur.y >= c.y + r
    }

    pub fn turn_90_degree(&self, factor: i32, pole: IntPoint) -> Circle {
        let center = Point::Int(self.center)
            .turn_90_degree(factor, &Point::Int(pole))
            .as_int()
            .unwrap_or(self.center);

        Circle::new(center, self.radius)
    }

    pub fn rotate_approx(&self, angle: f64, pole: FloatPoint) -> Circle {
        Circle::new(
            self.center.to_float().rotate(angle, pole).round(),
            self.radius,
        )
    }

    pub fn mirror_vertical(&self, pole: IntPoint) -> Circle {
        let center = Point::Int(self.center)
            .mirror_vertical(&Point::Int(pole))
            .as_int()
            .unwrap_or(self.center);

        Circle::new(center, self.radius)
    }

    pub fn mirror_horizontal(&self, pole: IntPoint) -> Circle {
        let center = Point::Int(self.center)
            .mirror_horizontal(&Point::Int(pole))
            .as_int()
            .unwrap_or(self.center);

        Circle::new(center, self.radius)
    }

    pub fn max_width(&self) -> f64 {
        f64::from(2 * self.radius)
    }

    pub fn min_width(&self) -> f64 {
        f64::from(2 * self.radius)
    }

    pub fn offset(&self, offset: f64) -> Circle {
        Circle::new(self.center, round(f64::from(self.radius) + offset) as i32)
    }

    pub fn shrink(&self, offset: f64) -> Circle {
        Circle::new(
            self.center,
            (round(f64::from(self.radius) - offset) as i32).max(1),
        )
    }

    pub fn translate_by(&self, vector: &Vector) -> Result<Circle, GeometryError> {
        if *vector == Vector::ZERO {
            return Ok(*self);
        }

        Ok(Circle::new(
            self.center.translate_by(vector.to_integer_exact()?),
            self.radius,
        ))
    }

    pub fn border_distance(&self, point: FloatPoint) -> f64 {
        (point.distance(self.center.to_float()) - f64::from(self.radius)).abs()
    }

    pub fn enlarge(&self, offset: f64) -> Circle {
        if offset == 0.0 {
            return *self;
        }

        Circle::new(self.center, self.radius + round(offset) as i32)
    }

    pub fn intersects_circle(&self, other: &Circle) -> bool {
        let radius_sum = f64::from(self.radius + other.radius);

        self.center.distance_square(other.center) <= radius_sum * radius_sum
    }

    pub fn intersects_box(&self, b: &IntBox) -> bool {
        b.distance(self.center.to_float()) <= f64::from(self.radius)
    }

    pub fn intersects_octagon(&self, oct: &IntOctagon) -> bool {
        TileShape::Octagon(*oct).distance(self.center.to_float()) <= f64::from(self.radius)
    }

    pub fn intersects_simplex(&self, simplex: &Simplex) -> bool {
        TileShape::Simplex(simplex.clone()).distance(self.center.to_float())
            <= f64::from(self.radius)
    }

    pub fn intersects_tile(&self, tile: &TileShape) -> bool {
        match tile {
            TileShape::Box(b) => self.intersects_box(b),
            TileShape::Octagon(o) => self.intersects_octagon(o),
            TileShape::Simplex(s) => self.intersects_simplex(s),
        }
    }

    pub fn split_to_convex(&self) -> Vec<TileShape> {
        if self.radius >= 16 {
            vec![self.bounding_tile_with_divisions(16)]
        } else {
            vec![self.bounding_tile()]
        }
    }
}
