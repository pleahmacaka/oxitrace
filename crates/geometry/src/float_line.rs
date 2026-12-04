// ported from: geometry/planar/FloatLine.java

use crate::basics::CRIT_INT;
use crate::float_point::FloatPoint;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FloatLine {
    pub a: FloatPoint,
    pub b: FloatPoint,
}

fn outside_crit(p: FloatPoint) -> bool {
    let limit = f64::from(CRIT_INT);

    p.x.abs() >= limit || p.y.abs() >= limit
}

impl FloatLine {
    pub const fn new(a: FloatPoint, b: FloatPoint) -> FloatLine {
        FloatLine { a, b }
    }

    pub fn opposite(self) -> FloatLine {
        FloatLine::new(self.b, self.a)
    }

    pub fn adjust_direction(self, other: FloatLine) -> FloatLine {
        if self.b.side_of(self.a, other.a) == other.b.side_of(self.a, other.a) {
            self
        } else {
            self.opposite()
        }
    }

    pub fn intersection(self, other: FloatLine) -> Option<FloatPoint> {
        let d1x = self.b.x - self.a.x;
        let d1y = self.b.y - self.a.y;
        let d2x = other.b.x - other.a.x;
        let d2y = other.b.y - other.a.y;
        let det1 = self.a.x * self.b.y - self.a.y * self.b.x;
        let det2 = other.a.x * other.b.y - other.a.y * other.b.x;
        let det = d2x * d1y - d2y * d1x;

        if det == 0.0 {
            return None;
        }

        Some(FloatPoint::new(
            (d2x * det1 - d1x * det2) / det,
            (d2y * det1 - d1y * det2) / det,
        ))
    }

    pub fn translate(self, dist: f64) -> FloatLine {
        let dx = self.b.x - self.a.x;
        let dy = self.b.y - self.a.y;
        let dxdx = dx * dx;
        let dydy = dy * dy;
        let length = (dxdx + dydy).sqrt();

        let new_a = if dxdx <= dydy {
            FloatPoint::new(self.a.x - (dist * length) / dy, self.a.y)
        } else {
            FloatPoint::new(self.a.x, self.a.y + (dist * length) / dx)
        };

        FloatLine::new(new_a, FloatPoint::new(new_a.x + dx, new_a.y + dy))
    }

    pub fn signed_distance(self, point: FloatPoint) -> f64 {
        let dx = self.b.x - self.a.x;
        let dy = self.b.y - self.a.y;
        let det = dy * (point.x - self.a.x) - dx * (point.y - self.a.y);

        det / (dx * dx + dy * dy).sqrt()
    }

    pub fn perpendicular_projection(self, point: FloatPoint) -> FloatPoint {
        let dx = self.b.x - self.a.x;
        let dy = self.b.y - self.a.y;

        if dx == 0.0 && dy == 0.0 {
            return self.a;
        }

        let dxdx = dx * dx;
        let dydy = dy * dy;
        let dxdy = dx * dy;
        let denominator = dxdx + dydy;
        let det = self.a.x * self.b.y - self.b.x * self.a.y;

        FloatPoint::new(
            (point.x * dxdx + point.y * dxdy + det * dy) / denominator,
            (point.x * dxdy + point.y * dydy - det * dx) / denominator,
        )
    }

    pub fn segment_distance(self, point: FloatPoint) -> f64 {
        let projection = self.perpendicular_projection(point);

        if projection.is_contained_in_box(self.a, self.b, 0.01) {
            point.distance(projection)
        } else {
            point.distance(self.a).min(point.distance(self.b))
        }
    }

    pub fn segment_projection(self, segment: FloatLine) -> Option<FloatLine> {
        if self.b.scalar_product(self.a, segment.a) < 0.0 {
            return None;
        }

        if self.a.scalar_product(self.b, segment.b) < 0.0 {
            return None;
        }

        let projected_a = if self.a.scalar_product(self.b, segment.a) < 0.0 {
            self.a
        } else {
            let p = self.perpendicular_projection(segment.a);

            if outside_crit(p) {
                return None;
            }

            p
        };

        let projected_b = if self.b.scalar_product(self.a, segment.b) < 0.0 {
            self.b
        } else {
            self.perpendicular_projection(segment.b)
        };

        if outside_crit(projected_b) {
            return None;
        }

        Some(FloatLine::new(projected_a, projected_b))
    }

    pub fn segment_projection_2(self, segment: FloatLine) -> Option<FloatLine> {
        if segment.a.scalar_product(segment.b, self.b) <= 0.0 {
            return None;
        }

        if segment.b.scalar_product(segment.a, self.a) <= 0.0 {
            return None;
        }

        let projected_a = if segment.a.scalar_product(segment.b, self.a) < 0.0 {
            let perpendicular =
                FloatLine::new(segment.a, segment.b.turn_90_degree_around(1, segment.a));

            perpendicular
                .intersection(self)
                .filter(|p| !outside_crit(*p))?
        } else {
            self.a
        };

        let projected_b = if segment.b.scalar_product(segment.a, self.b) < 0.0 {
            let perpendicular =
                FloatLine::new(segment.b, segment.a.turn_90_degree_around(1, segment.b));

            perpendicular
                .intersection(self)
                .filter(|p| !outside_crit(*p))?
        } else {
            self.b
        };

        Some(FloatLine::new(projected_a, projected_b))
    }

    pub fn shrink_segment(self, offset: f64) -> FloatLine {
        let dx = self.b.x - self.a.x;
        let dy = self.b.y - self.a.y;

        if dx == 0.0 && dy == 0.0 {
            return self;
        }

        let length = (dx * dx + dy * dy).sqrt();
        let offset = offset.min(length / 2.0);
        let new_a = FloatPoint::new(
            self.a.x + (dx * offset) / length,
            self.a.y + (dy * offset) / length,
        );
        let new_length = length - offset;
        let new_b = FloatPoint::new(
            self.a.x + (dx * new_length) / length,
            self.a.y + (dy * new_length) / length,
        );

        FloatLine::new(new_a, new_b)
    }

    pub fn nearest_segment_point(self, from: FloatPoint) -> FloatPoint {
        let projection = self.perpendicular_projection(from);

        if projection.is_contained_in_box(self.a, self.b, 0.01) {
            return projection;
        }

        if from.distance_square(self.a) <= from.distance_square(self.b) {
            self.a
        } else {
            self.b
        }
    }

    pub fn divide_segment_into_sections(self, count: usize) -> Vec<FloatLine> {
        if count <= 1 {
            return if count == 1 { vec![self] } else { Vec::new() };
        }

        let length = self.b.distance(self.a);
        let section = length / count as f64;
        let dx = self.b.x - self.a.x;
        let dy = self.b.y - self.a.y;
        let mut current_a = self.a;
        let mut result = Vec::with_capacity(count);

        for i in 0..count {
            let current_b = if i == count - 1 {
                self.b
            } else {
                let distance = (i + 1) as f64 * section;

                FloatPoint::new(
                    self.a.x + (dx * distance) / length,
                    self.a.y + (dy * distance) / length,
                )
            };

            result.push(FloatLine::new(current_a, current_b));
            current_a = current_b;
        }

        result
    }
}
