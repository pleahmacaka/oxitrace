// ported from: geometry/planar/ConvexShape.java

use oxitrace_geometry::{Circle, IntBox, PolylineShapeOps, Shape, TileShape};

#[derive(Clone, Debug)]
pub enum ConvexShape {
    Tile(TileShape),
    Circle(Circle),
}

impl ConvexShape {
    pub fn bounding_box(&self) -> IntBox {
        match self {
            ConvexShape::Tile(t) => t.bounding_box(),
            ConvexShape::Circle(c) => c.bounding_box(),
        }
    }

    pub fn max_width(&self) -> f64 {
        match self {
            ConvexShape::Tile(t) => t.max_width(),
            ConvexShape::Circle(c) => c.max_width(),
        }
    }

    pub fn min_width(&self) -> f64 {
        match self {
            ConvexShape::Tile(t) => t.min_width(),
            ConvexShape::Circle(c) => c.min_width(),
        }
    }

    pub fn shape(&self) -> Shape {
        match self {
            ConvexShape::Tile(t) => Shape::Tile(t.clone()),
            ConvexShape::Circle(c) => Shape::Circle(*c),
        }
    }
}
