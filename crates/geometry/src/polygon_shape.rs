// ported from: geometry/planar/PolygonShape.java

use std::sync::OnceLock;

use crate::basics::Side;
use crate::circle::Circle;
use crate::float_line::FloatLine;
use crate::float_point::{FloatPoint, java_max, java_min};
use crate::int_box::IntBox;
use crate::int_octagon::IntOctagon;
use crate::java::{JavaRandom, ceil_i32, floor_i32};
use crate::line::Line;
use crate::point::{IntPoint, Point};
use crate::polygon::Polygon;
use crate::polyline_shape::PolylineShapeOps;
use crate::simplex::Simplex;
use crate::tile_shape::TileShape;
use crate::vector::Vector;

const SEED: i64 = 99;

#[derive(Clone, Debug)]
pub struct PolygonShape {
    pub corners: Vec<Point>,
    convex_pieces: OnceLock<Option<Vec<TileShape>>>,
}

impl PartialEq for PolygonShape {
    fn eq(&self, other: &Self) -> bool {
        self.corners == other.corners
    }
}

impl PolygonShape {
    pub fn new(polygon: &Polygon) -> PolygonShape {
        let polygon = if polygon.winding_number_after_closing() < 0 {
            polygon.revert_corners()
        } else {
            polygon.clone()
        };

        let corners = polygon.corner_array();
        let mut last = corners.len() as i64 - 1;

        if last > 0 && corners[0] == corners[last as usize] {
            last -= 1;
        }

        if last >= 2 {
            let l = last as usize;

            if corners[l].side_of(&corners[l - 1], &corners[0]) == Side::Collinear {
                last -= 1;
            }
        }

        let mut first = 0i64;

        if last - first >= 2
            && corners[0].side_of(&corners[1], &corners[last as usize]) == Side::Collinear
        {
            first += 1;
        }

        let mut result = Vec::new();

        if last >= first {
            let (first, last) = (first as usize, last as usize);
            let mut start = first;
            let mut start_corner = corners[start].to_float();

            for (i, corner) in corners.iter().enumerate().take(last + 1).skip(first + 1) {
                let current = corner.to_float();

                if current.y < start_corner.y
                    || current.y == start_corner.y && current.x < start_corner.x
                {
                    start = i;
                    start_corner = current;
                }
            }

            result.extend_from_slice(&corners[start..=last]);
            result.extend_from_slice(&corners[first..start]);
        }

        PolygonShape {
            corners: result,
            convex_pieces: OnceLock::new(),
        }
    }

    pub fn from_corners(corners: &[Point]) -> PolygonShape {
        PolygonShape::new(&Polygon::new(corners))
    }

    pub fn dimension(&self) -> i32 {
        match self.corners.len() {
            0 => -1,
            1 => 0,
            2 => 1,
            _ => 2,
        }
    }

    fn pieces(&self) -> &[TileShape] {
        self.split_to_convex().unwrap_or(&[])
    }

    pub fn intersects_polygon(&self, other: &PolygonShape) -> bool {
        let other_pieces = other.pieces();

        self.pieces()
            .iter()
            .any(|p| other_pieces.iter().any(|o| p.intersects_tile(o)))
    }

    pub fn intersects_circle(&self, circle: &Circle) -> bool {
        self.pieces().iter().any(|p| p.intersects_circle(circle))
    }

    pub fn intersects_tile(&self, tile: &TileShape) -> bool {
        self.pieces().iter().any(|p| p.intersects_tile(tile))
    }

    pub fn intersects_simplex(&self, simplex: &Simplex) -> bool {
        self.intersects_tile(&TileShape::Simplex(simplex.clone()))
    }

    pub fn intersects_octagon(&self, oct: &IntOctagon) -> bool {
        self.intersects_tile(&TileShape::Octagon(*oct))
    }

    pub fn intersects_box(&self, b: &IntBox) -> bool {
        self.intersects_tile(&TileShape::Box(*b))
    }

    pub fn enlarge(&self, offset: f64) -> Option<PolygonShape> {
        (offset == 0.0).then(|| self.clone())
    }

    pub fn border_distance(&self, point: FloatPoint) -> f64 {
        let Some(last) = self.corners.last() else {
            return 0.0;
        };

        let mut prev = last.to_float();
        let mut result = prev.distance(point);

        for corner in &self.corners {
            let current = corner.to_float();
            result = java_min(
                result,
                FloatLine::new(prev, current).segment_distance(point),
            );
            prev = current;
        }

        result
    }

    pub fn smallest_radius(&self) -> f64 {
        self.border_distance(self.centre_of_gravity())
    }

    pub fn contains_float(&self, point: FloatPoint) -> bool {
        self.pieces().iter().any(|p| p.contains_float(point))
    }

    pub fn contains(&self, point: &Point) -> bool {
        !self.is_outside(point)
    }

    pub fn contains_inside(&self, point: &Point) -> bool {
        !self.contains_on_border(point) && !self.is_outside(point)
    }

    pub fn is_outside(&self, point: &Point) -> bool {
        self.pieces().iter().all(|p| p.is_outside(point))
    }

    pub fn contains_on_border(&self, point: &Point) -> bool {
        let n = self.corners.len();

        for i in 0..n {
            let a = &self.corners[i];
            let b = &self.corners[(i + 1) % n];

            if point == a {
                return true;
            }

            if point.side_of(a, b) != Side::Collinear {
                continue;
            }

            let x = point.compare_x(a) as i32 * point.compare_x(b) as i32;
            let y = point.compare_y(a) as i32 * point.compare_y(b) as i32;

            if x <= 0 && y <= 0 {
                return true;
            }
        }

        false
    }

    pub fn distance(&self, _point: FloatPoint) -> f64 {
        0.0
    }

    pub fn translate_by(&self, vector: &Vector) -> PolygonShape {
        if *vector == Vector::ZERO {
            return self.clone();
        }

        let corners: Vec<Point> = self
            .corners
            .iter()
            .map(|c| c.translate_by(vector))
            .collect();

        PolygonShape::from_corners(&corners)
    }

    pub fn bounding_octagon(&self) -> IntOctagon {
        let mut lx = f64::from(i32::MAX);
        let mut ly = f64::from(i32::MAX);
        let mut rx = f64::from(i32::MIN);
        let mut uy = f64::from(i32::MIN);
        let mut ulx = f64::from(i32::MAX);
        let mut lrx = f64::from(i32::MIN);
        let mut llx = f64::from(i32::MAX);
        let mut urx = f64::from(i32::MIN);

        for corner in &self.corners {
            let c = corner.to_float();
            lx = java_min(lx, c.x);
            ly = java_min(ly, c.y);
            rx = java_max(rx, c.x);
            uy = java_max(uy, c.y);
            let diff = c.x - c.y;
            ulx = java_min(ulx, diff);
            lrx = java_max(lrx, diff);
            let sum = c.x + c.y;
            llx = java_min(llx, sum);
            urx = java_max(urx, sum);
        }

        IntOctagon::new(
            floor_i32(lx),
            floor_i32(ly),
            ceil_i32(rx),
            ceil_i32(uy),
            floor_i32(ulx),
            ceil_i32(lrx),
            floor_i32(llx),
            ceil_i32(urx),
        )
    }

    pub fn is_convex(&self) -> bool {
        let c = &self.corners;
        let n = c.len();

        if n <= 2 {
            return true;
        }

        let mut prev = &c[n - 1];
        let mut current = &c[0];
        let mut next = &c[1];

        for ind in 0..n {
            if next.side_of(prev, current) == Side::OnTheRight {
                return false;
            }

            prev = current;
            current = next;
            next = if ind == n - 2 {
                &c[0]
            } else if ind == n - 1 {
                &c[1]
            } else {
                &c[ind + 2]
            };
        }

        let first_direction = line_between(&c[n - 1], &c[0]).int_direction();
        let mut current_line = line_between(&c[0], &c[1]);
        let mut last_det = first_direction.determinant(current_line.int_direction());

        for corner in &c[2..] {
            current_line = line_between(&Point::Int(current_line.b), corner);
            let current_det = first_direction.determinant(current_line.int_direction());

            if last_det <= 0.0 && current_det > 0.0 {
                return false;
            }

            last_det = current_det;
        }

        true
    }

    pub fn convex_hull(&self) -> PolygonShape {
        let c = &self.corners;
        let n = c.len();

        if n <= 2 {
            return self.clone();
        }

        let mut prev = &c[n - 1];
        let mut current = &c[0];

        for ind in 0..n {
            let next = if ind == n - 1 { &c[0] } else { &c[ind + 1] };

            if next.side_of(prev, current) != Side::OnTheLeft {
                let mut new_corners = c.clone();
                new_corners.remove(ind);

                return PolygonShape::from_corners(&new_corners).convex_hull();
            }

            prev = current;
            current = next;
        }

        self.clone()
    }

    pub fn bounding_tile(&self) -> TileShape {
        let hull = self.convex_hull();
        let n = hull.corners.len();
        let lines = (0..n)
            .map(|i| line_between(&hull.corners[i], &hull.corners[(i + 1) % n]))
            .collect();

        TileShape::from_lines(lines)
    }

    pub fn area(&self) -> f64 {
        if self.dimension() < 2 {
            return 0.0;
        }

        let c = &self.corners;
        let n = c.len();
        let mut result = 0.0;
        let mut prev = c[n - 2].to_float();
        let mut current = c[n - 1].to_float();

        for corner in c {
            let next = corner.to_float();
            result += current.x * (next.y - prev.y);
            prev = current;
            current = next;
        }

        0.5 * result.abs()
    }

    pub fn nearest_point_approx(&self, from: FloatPoint) -> Option<FloatPoint> {
        let mut min_dist = f64::MAX;
        let mut result = None;

        for piece in self.pieces() {
            let nearest = piece.nearest_point_approx(from);
            let distance = nearest.distance_square(from);

            if distance < min_dist {
                min_dist = distance;
                result = Some(nearest);
            }
        }

        result
    }

    pub fn turn_90_degree(&self, factor: i32, pole: IntPoint) -> PolygonShape {
        let pole = Point::Int(pole);
        let corners: Vec<Point> = self
            .corners
            .iter()
            .map(|c| c.turn_90_degree(factor, &pole))
            .collect();

        PolygonShape::from_corners(&corners)
    }

    pub fn rotate_approx(&self, angle: f64, pole: FloatPoint) -> PolygonShape {
        if angle == 0.0 {
            return self.clone();
        }

        let corners: Vec<Point> = self
            .corners
            .iter()
            .map(|c| Point::Int(c.to_float().rotate(angle, pole).round()))
            .collect();

        PolygonShape::from_corners(&corners)
    }

    pub fn mirror_vertical(&self, pole: IntPoint) -> PolygonShape {
        let pole = Point::Int(pole);
        let corners: Vec<Point> = self
            .corners
            .iter()
            .map(|c| c.mirror_vertical(&pole))
            .collect();

        PolygonShape::from_corners(&corners)
    }

    pub fn mirror_horizontal(&self, pole: IntPoint) -> PolygonShape {
        let pole = Point::Int(pole);
        let corners: Vec<Point> = self
            .corners
            .iter()
            .map(|c| c.mirror_horizontal(&pole))
            .collect();

        PolygonShape::from_corners(&corners)
    }

    pub fn reuse_convex_pieces_of(&self, source: &PolygonShape) {
        if let Some(pieces) = source.convex_pieces.get()
            && self.convex_pieces.get().is_none()
            && self.corners == source.corners
        {
            let _ = self.convex_pieces.set(pieces.clone());
        }
    }

    pub fn split_to_convex(&self) -> Option<&[TileShape]> {
        self.convex_pieces
            .get_or_init(|| {
                let mut random = JavaRandom::new(SEED);
                let pieces = self.split_to_convex_recu(&mut random)?;

                pieces
                    .iter()
                    .map(|p| TileShape::from_convex_polygon(&p.corners).ok())
                    .collect()
            })
            .as_deref()
    }

    fn split_to_convex_recu(&self, random: &mut JavaRandom) -> Option<Vec<PolygonShape>> {
        let c = &self.corners;
        let n = c.len();
        let mut start = random.next_int(n as i32) as usize;
        let mut current = &c[start];
        let mut prev = if start != 0 { &c[start - 1] } else { &c[n - 1] };
        let mut concave = None;

        for _ in 0..n {
            let next = if start < n - 1 { &c[start + 1] } else { &c[0] };

            if next.side_of(prev, current) == Side::OnTheRight {
                concave = Some(start);

                break;
            }

            prev = current;
            current = next;
            start = (start + 1) % n;
        }

        let Some(concave) = concave else {
            return Some(vec![self.clone()]);
        };

        let (after_projection, projection) = self.division_point(concave);
        let projection = Point::Int(projection?.round());

        let mut count =
            (after_projection as i64 - concave as i64).rem_euclid(n as i64) as usize + 1;
        let mut first = Vec::with_capacity(count);
        let mut index = concave;

        for _ in 0..count - 1 {
            first.push(c[index].clone());
            index = (index + 1) % n;
        }

        first.push(projection.clone());

        count = (concave as i64 - after_projection as i64).rem_euclid(n as i64) as usize + 2;
        let mut last = Vec::with_capacity(count);
        last.push(projection);
        index = after_projection;

        for _ in 1..count {
            last.push(c[index].clone());
            index = (index + 1) % n;
        }

        let last_piece = PolygonShape::from_corners(&last);
        let first_piece = PolygonShape::from_corners(&first);
        let mut result = first_piece.split_to_convex_recu(random)?;
        result.extend(last_piece.split_to_convex_recu(random)?);

        Some(result)
    }

    fn division_point(&self, concave_no: usize) -> (usize, Option<FloatPoint>) {
        let c = &self.corners;
        let n = c.len();
        let concave = c[concave_no].to_float();
        let before = if concave_no != 0 {
            c[concave_no - 1].to_float()
        } else {
            c[n - 1].to_float()
        };
        let after = if concave_no == n - 1 {
            c[0].to_float()
        } else {
            c[concave_no + 1].to_float()
        };

        let search_right = before.y > concave.y || concave.y > after.y;
        let search_left = before.y < concave.y || concave.y < after.y;
        let search_up = before.x < concave.x || concave.x < after.x;
        let search_down = before.x > concave.x || concave.x > after.x;

        let mut min_dist = f64::from(i32::MAX);
        let mut min_projection = None;
        let mut corner_after_min = 0;
        let mut corner_after_current = (concave_no + 2) % n;
        let mut corner_before = if corner_after_current != 0 {
            &c[corner_after_current - 1]
        } else {
            &c[n - 1]
        };
        let mut before_approx = corner_before.to_float();

        for _ in 0..n.saturating_sub(2) {
            let corner_after = &c[corner_after_current];
            let after_approx = corner_after.to_float();

            if before_approx.y != after_approx.y {
                let (min_y, max_y) = if after_approx.y > before_approx.y {
                    (before_approx.y, after_approx.y)
                } else {
                    (after_approx.y, before_approx.y)
                };

                if concave.y >= min_y && concave.y <= max_y {
                    let x = line_between(corner_before, corner_after)
                        .function_in_y_value_approx(concave.y);
                    let distance = (x - concave.x).abs();
                    let ok = distance < min_dist
                        && (search_right && x > concave.x && concave.y <= after_approx.y
                            || search_left && x < concave.x && concave.y >= after_approx.y);

                    if ok {
                        min_dist = distance;
                        corner_after_min = corner_after_current;
                        min_projection = Some(FloatPoint::new(x, concave.y));
                    }
                }
            }

            if before_approx.x != after_approx.x {
                let (min_x, max_x) = if after_approx.x > before_approx.x {
                    (before_approx.x, after_approx.x)
                } else {
                    (after_approx.x, before_approx.x)
                };

                if concave.x >= min_x && concave.x <= max_x {
                    let y =
                        line_between(corner_before, corner_after).function_value_approx(concave.x);
                    let distance = (y - concave.y).abs();
                    let ok = distance < min_dist
                        && (search_up && y > concave.y && concave.x >= after_approx.x
                            || search_down && y < concave.y && concave.x <= after_approx.x);

                    if ok {
                        min_dist = distance;
                        corner_after_min = corner_after_current;
                        min_projection = Some(FloatPoint::new(concave.x, y));
                    }
                }
            }

            corner_before = corner_after;
            before_approx = after_approx;
            corner_after_current = if corner_after_current == n - 1 {
                0
            } else {
                corner_after_current + 1
            };
        }

        (corner_after_min, min_projection)
    }
}

fn line_between(a: &Point, b: &Point) -> Line {
    Line::from_points(a, b).expect("polygon corners define a line with integer support")
}

impl PolylineShapeOps for PolygonShape {
    fn border_line_count(&self) -> usize {
        self.corners.len()
    }

    fn corner(&self, no: usize) -> Point {
        self.corners[no].clone()
    }

    fn corner_is_bounded(&self, _no: usize) -> bool {
        true
    }

    fn border_line(&self, no: usize) -> Line {
        let next = if no == self.corners.len() - 1 {
            0
        } else {
            no + 1
        };

        line_between(&self.corners[no], &self.corners[next])
    }

    fn is_empty(&self) -> bool {
        self.corners.is_empty()
    }

    fn is_bounded(&self) -> bool {
        true
    }

    fn bounding_box(&self) -> IntBox {
        let mut llx = f64::from(i32::MAX);
        let mut lly = f64::from(i32::MAX);
        let mut urx = f64::from(i32::MIN);
        let mut ury = f64::from(i32::MIN);

        for corner in &self.corners {
            let c = corner.to_float();
            llx = java_min(llx, c.x);
            lly = java_min(lly, c.y);
            urx = java_max(urx, c.x);
            ury = java_max(ury, c.y);
        }

        IntBox::new(floor_i32(llx), floor_i32(lly), ceil_i32(urx), ceil_i32(ury))
    }
}
