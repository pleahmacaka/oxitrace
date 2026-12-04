// ported from: core/library/PadOval.java

use oxitrace_geometry::FloatPoint;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PadOval {
    pub start: FloatPoint,
    pub end: FloatPoint,
    pub radius: f64,
}
