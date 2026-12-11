// ported from: io/CoordinateTransform.java

use std::sync::Arc;

use oxitrace_geometry::{FloatPoint, IntBox, Shape as BoardShape, TileShape};

use crate::shape::{Circle, Layer, Polygon, Rectangle, Shape};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CoordinateTransform {
    scale_factor: f64,
    base_x: f64,
    base_y: f64,
}

impl CoordinateTransform {
    pub fn new(scale_factor: f64, base_x: f64, base_y: f64) -> CoordinateTransform {
        CoordinateTransform {
            scale_factor,
            base_x,
            base_y,
        }
    }

    pub fn board_to_dsn(&self, value: f64) -> f64 {
        value / self.scale_factor
    }

    pub fn board_to_dsn_point(&self, point: FloatPoint) -> [f64; 2] {
        [
            self.board_to_dsn(point.x) + self.base_x,
            self.board_to_dsn(point.y) + self.base_y,
        ]
    }

    pub fn board_to_dsn_rel_point(&self, point: FloatPoint) -> [f64; 2] {
        [self.board_to_dsn(point.x), self.board_to_dsn(point.y)]
    }

    pub fn board_to_dsn_int_box(&self, b: &IntBox) -> [f64; 4] {
        self.board_to_dsn_box(b, self.base_x, self.base_y)
    }

    fn board_to_dsn_box(&self, b: &IntBox, base_x: f64, base_y: f64) -> [f64; 4] {
        [
            f64::from(b.ll.x) / self.scale_factor + base_x,
            f64::from(b.ll.y) / self.scale_factor + base_y,
            f64::from(b.ur.x) / self.scale_factor + base_x,
            f64::from(b.ur.y) / self.scale_factor + base_y,
        ]
    }

    pub fn board_to_dsn_shape(&self, shape: &BoardShape, layer: Arc<Layer>) -> Shape {
        self.shape_to_dsn(shape, layer, false)
    }

    pub fn board_to_dsn_shape_rel(&self, shape: &BoardShape, layer: Arc<Layer>) -> Shape {
        self.shape_to_dsn(shape, layer, true)
    }

    fn shape_to_dsn(&self, shape: &BoardShape, layer: Arc<Layer>, relative: bool) -> Shape {
        let (base_x, base_y) = if relative {
            (0.0, 0.0)
        } else {
            (self.base_x, self.base_y)
        };
        let point = |p: FloatPoint| {
            if relative {
                self.board_to_dsn_rel_point(p)
            } else {
                self.board_to_dsn_point(p)
            }
        };

        match shape {
            BoardShape::Tile(TileShape::Box(b)) => Shape::Rectangle(Rectangle {
                layer,
                coor: self.board_to_dsn_box(b, base_x, base_y),
            }),
            BoardShape::Circle(c) => {
                let center = point(c.center.to_float());

                Shape::Circle(Circle {
                    layer,
                    coor: [
                        2.0 * self.board_to_dsn(f64::from(c.radius)),
                        center[0],
                        center[1],
                    ],
                })
            }
            _ => Shape::Polygon(Polygon {
                layer,
                coor: shape
                    .corner_approx_arr()
                    .into_iter()
                    .flat_map(point)
                    .collect(),
            }),
        }
    }

    pub fn dsn_to_board(&self, value: f64) -> f64 {
        value * self.scale_factor
    }

    pub fn dsn_to_board_point(&self, tuple: [f64; 2]) -> FloatPoint {
        FloatPoint::new(
            self.dsn_to_board(tuple[0] - self.base_x),
            self.dsn_to_board(tuple[1] - self.base_y),
        )
    }

    pub fn dsn_to_board_rel(&self, tuple: [f64; 2]) -> FloatPoint {
        FloatPoint::new(self.dsn_to_board(tuple[0]), self.dsn_to_board(tuple[1]))
    }
}
