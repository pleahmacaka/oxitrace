mod basics;
mod big;
mod circle;
mod direction;
mod float_line;
mod float_point;
mod int_box;
mod int_octagon;
pub mod java;
mod line;
mod line_segment;
mod placement;
mod point;
mod polygon;
mod polygon_shape;
mod polyline;
mod polyline_area;
mod polyline_shape;
mod shape;
mod simplex;
mod tile_shape;
mod vector;

pub use basics::{CRIT_DOUBLE, CRIT_INT, SQRT2, Side, Signum};
pub use circle::Circle;
pub use direction::{BigIntDirection, Direction, FortyfiveDegreeDirection, IntDirection};
pub use float_line::FloatLine;
pub use float_point::FloatPoint;
pub use int_box::IntBox;
pub use int_octagon::IntOctagon;
pub use line::Line;
pub use line_segment::LineSegment;
pub use placement::{PlacementTransform, rotate};
pub use point::{IntPoint, Point, RationalPoint};
pub use polygon::Polygon;
pub use polygon_shape::PolygonShape;
pub use polyline::Polyline;
pub use polyline_area::PolylineArea;
pub use polyline_shape::{PolylineShape, PolylineShapeOps};
pub use shape::{Area, BoundingDirections, Ellipse, Shape};
pub use simplex::Simplex;
pub use tile_shape::{RegularTileShape, TileShape};
pub use vector::{IntVector, RationalVector, Vector};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GeometryError {
    InfinitePoint,
    NotIntegerPoint,
    DegenerateLine,
    NoIntegerSupport,
    OutOfRange,
}

impl std::fmt::Display for GeometryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let message = match self {
            GeometryError::InfinitePoint => "an infinite point is not an integer board position",
            GeometryError::NotIntegerPoint => "the point is not a bounded integer board position",
            GeometryError::DegenerateLine => "a line requires distinct points",
            GeometryError::NoIntegerSupport => "the line has no bounded integer defining points",
            GeometryError::OutOfRange => "the value exceeds the integer coordinate range",
        };

        f.write_str(message)
    }
}

impl std::error::Error for GeometryError {}
