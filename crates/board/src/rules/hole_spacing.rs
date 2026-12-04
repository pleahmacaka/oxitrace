// ported from: rules/HoleSpacing.java

use oxitrace_geometry::FloatPoint;

use crate::library::Padstack;

pub fn has_hole(padstack: &Padstack) -> bool {
    (padstack.hole_only || padstack.from_layer() < padstack.to_layer())
        && padstack.drill_radius() > 0.0
}

pub fn gap(center1: FloatPoint, radius1: f64, center2: FloatPoint, radius2: f64) -> f64 {
    center1.distance(center2) - radius1 - radius2
}
