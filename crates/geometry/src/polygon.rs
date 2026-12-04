// ported from: geometry/planar/Polygon.java

use crate::basics::Side;
use crate::point::Point;

#[derive(Clone, Debug)]
pub struct Polygon {
    corners: Vec<Point>,
}

impl Polygon {
    pub fn new(points: &[Point]) -> Polygon {
        let mut corners = points.to_vec();
        let mut corner_removed = !corners.is_empty();

        while corner_removed {
            corner_removed = false;
            let before = corners.len();
            corners.dedup();
            corner_removed |= corners.len() != before;

            for i in 1..corners.len().saturating_sub(1) {
                if corners[i].side_of(&corners[i - 1], &corners[i + 1]) == Side::Collinear {
                    corners.remove(i);
                    corner_removed = true;

                    break;
                }
            }
        }

        Polygon { corners }
    }

    pub fn without_spikes(corners: &[Point]) -> Vec<Point> {
        let mut result = corners.to_vec();
        let closed = result.len() > 1 && result.first() == result.last();

        if closed {
            result.pop();
        }

        let mut removed = true;

        while removed && result.len() > 3 {
            removed = false;
            let count = result.len();

            for i in 0..count {
                if is_spike(
                    &result[(i + count - 1) % count],
                    &result[i],
                    &result[(i + 1) % count],
                ) {
                    result.remove(i);
                    removed = true;

                    break;
                }
            }
        }

        if result.len() == corners.len() - usize::from(closed) {
            return corners.to_vec();
        }

        if closed {
            result.push(result[0].clone());
        }

        result
    }

    pub fn corner_array(&self) -> Vec<Point> {
        self.corners.clone()
    }

    pub fn revert_corners(&self) -> Polygon {
        let reversed: Vec<Point> = self.corners.iter().rev().cloned().collect();

        Polygon::new(&reversed)
    }

    pub fn winding_number_after_closing(&self) -> i32 {
        let corners = &self.corners;

        if corners.len() < 2 {
            return 0;
        }

        let first_side = corners[1].difference_by(&corners[0]);
        let mut prev_side = first_side.clone();
        let mut count = corners.len();

        if corners[0] == corners[count - 1] {
            count -= 1;
        }

        let mut angle_sum = 0.0;

        for i in 1..count.saturating_sub(1) {
            let next_side = corners[i + 1].difference_by(&corners[i]);
            angle_sum += prev_side.angle_approx_to(&next_side);
            prev_side = next_side;
        }

        if count > 1 {
            let next_side = corners[0].difference_by(&corners[count - 1]);
            angle_sum += prev_side.angle_approx_to(&next_side);
            prev_side = next_side;
        }

        angle_sum += prev_side.angle_approx_to(&first_side);
        angle_sum /= 2.0 * std::f64::consts::PI;

        crate::java::round(angle_sum) as i32
    }
}

fn is_spike(prev_corner: &Point, corner: &Point, next_corner: &Point) -> bool {
    let prev = prev_corner.to_float();
    let current = corner.to_float();
    let next = next_corner.to_float();
    let in_x = current.x - prev.x;
    let in_y = current.y - prev.y;
    let out_x = next.x - current.x;
    let out_y = next.y - current.y;

    if in_x * out_x + in_y * out_y >= 0.0 {
        return false;
    }

    let chord_x = next.x - prev.x;
    let chord_y = next.y - prev.y;
    let cross = in_x * chord_y - in_y * chord_x;

    cross * cross <= chord_x * chord_x + chord_y * chord_y
}
