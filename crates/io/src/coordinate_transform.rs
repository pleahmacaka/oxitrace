// ported from: io/CoordinateTransform.java

use oxitrace_geometry::FloatPoint;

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
