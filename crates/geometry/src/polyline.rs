// ported from: geometry/planar/Polyline.java

use crate::GeometryError;
use crate::basics::Side;
use crate::float_point::{FloatPoint, java_max, java_min};
use crate::int_box::IntBox;
use crate::int_octagon::IntOctagon;
use crate::java::{ceil_i32, floor_i32};
use crate::line::Line;
use crate::line_segment::LineSegment;
use crate::point::{IntPoint, Point};
use crate::polygon::Polygon;
use crate::tile_shape::TileShape;
use crate::vector::Vector;

#[derive(Clone, Debug)]
pub struct Polyline {
    pub lines: Vec<Line>,
}

impl Polyline {
    pub fn from_polygon(polygon: &Polygon) -> Result<Polyline, GeometryError> {
        let points = polygon.corner_array();

        if points.len() < 2 {
            return Ok(Polyline { lines: Vec::new() });
        }

        let n = points.len();
        let mut lines = Vec::with_capacity(n + 1);
        let mut inner = Vec::with_capacity(n - 1);

        for i in 1..n {
            inner.push(Line::from_points(&points[i - 1], &points[i])?);
        }

        lines.push(endpoint_cap(&inner[0], &points[0])?);
        let last_cap = endpoint_cap(&inner[n - 2].opposite(), &points[n - 1])?;
        lines.extend(inner);
        lines.push(last_cap);

        Ok(Polyline { lines })
    }

    pub fn from_corners(points: &[Point]) -> Result<Polyline, GeometryError> {
        Polyline::from_polygon(&Polygon::new(points))
    }

    pub fn between(from: &Point, to: &Point) -> Result<Polyline, GeometryError> {
        if from == to {
            return Ok(Polyline { lines: Vec::new() });
        }

        let middle = Line::from_points(from, to)?;
        let first = endpoint_cap(&middle, from)?;
        let last = endpoint_cap(&middle, to)?;

        Ok(Polyline {
            lines: vec![first, middle, last],
        })
    }

    pub fn from_lines(input: Vec<Line>) -> Polyline {
        let mut lines = remove_overlaps(remove_consecutive_parallel_lines(input));

        if lines.len() < 3 {
            return Polyline { lines: Vec::new() };
        }

        for i in 1..lines.len() - 1 {
            let corner = lines[i].intersection_approx(&lines[i + 1]);
            let side_of_line = lines[i - 1].side_of_float(corner);

            if side_of_line != Side::Collinear {
                let d0 = lines[i - 1].direction();
                let d1 = lines[i].direction();

                if d0.side_of(&d1) != side_of_line {
                    lines[i] = lines[i].opposite();
                }
            }
        }

        Polyline { lines }
    }

    pub fn corner_count(&self) -> usize {
        self.lines.len().saturating_sub(1)
    }

    pub fn is_empty(&self) -> bool {
        self.lines.len() < 3
    }

    pub fn is_point(&self) -> bool {
        if self.lines.len() < 3 {
            return true;
        }

        let first = self.corner(0);

        (1..self.lines.len() - 1).all(|i| self.corner(i) == first)
    }

    pub fn is_orthogonal(&self) -> bool {
        self.lines.iter().all(Line::is_orthogonal)
    }

    pub fn is_multiple_of_45_degree(&self) -> bool {
        self.lines.iter().all(Line::is_multiple_of_45_degree)
    }

    pub fn first_corner(&self) -> Point {
        self.corner(0)
    }

    pub fn last_corner(&self) -> Point {
        self.corner(self.lines.len() - 2)
    }

    pub fn corners(&self) -> Vec<Point> {
        if self.lines.len() < 2 {
            return Vec::new();
        }

        self.lines
            .windows(2)
            .map(|w| w[0].intersection(&w[1]))
            .collect()
    }

    pub fn corner_approx_arr(&self) -> Vec<FloatPoint> {
        if self.lines.len() < 2 {
            return Vec::new();
        }

        self.lines
            .windows(2)
            .map(|w| w[0].intersection_approx(&w[1]))
            .collect()
    }

    pub fn corner_approx(&self, corner_index: usize) -> FloatPoint {
        let no = corner_index.min(self.lines.len() - 2);

        self.lines[no].intersection_approx(&self.lines[no + 1])
    }

    pub fn corner(&self, corner_index: usize) -> Point {
        assert!(
            self.lines.len() >= 2,
            "Polyline.corner: lines.length is < 2"
        );

        let no = corner_index.min(self.lines.len() - 2);

        self.lines[no].intersection(&self.lines[no + 1])
    }

    pub fn reverse(&self) -> Polyline {
        Polyline::from_lines(self.lines.iter().rev().map(Line::opposite).collect())
    }

    pub fn length_approx_between(&self, from_corner: usize, to_corner: usize) -> f64 {
        let to_corner = to_corner.min(self.lines.len().saturating_sub(2));
        let mut result = 0.0;

        for i in from_corner..to_corner {
            result += self.corner_approx(i + 1).distance(self.corner_approx(i));
        }

        result
    }

    pub fn length_approx(&self) -> f64 {
        self.length_approx_between(0, self.lines.len().saturating_sub(2))
    }

    pub fn offset_shapes(&self, half_width: i32) -> Vec<TileShape> {
        self.offset_shapes_between(half_width, 0, self.lines.len().saturating_sub(1))
    }

    pub fn offset_shapes_between(
        &self,
        half_width: i32,
        from_no: usize,
        to_no: usize,
    ) -> Vec<TileShape> {
        let to_no = to_no.min(self.lines.len().saturating_sub(1));
        let shape_count = to_no.saturating_sub(from_no + 1);
        let mut shapes = Vec::with_capacity(shape_count);

        if shape_count == 0 {
            return shapes;
        }

        let hw = -f64::from(half_width);
        let dir_vector = |i: usize| self.lines[i].direction().vector();
        let mut prev_dir = dir_vector(from_no);
        let mut current_dir = dir_vector(from_no + 1);

        for i in from_no + 1..to_no {
            let next_dir = dir_vector(i + 1);
            let next_from_current = next_dir.side_of(&current_dir);
            let current_from_prev = current_dir.side_of(&prev_dir);

            let offset_lines = vec![
                self.lines[i].translate(hw),
                if next_from_current == Side::OnTheLeft {
                    self.lines[i + 1].translate(hw)
                } else {
                    self.lines[i + 1].opposite().translate(hw)
                },
                self.lines[i].opposite().translate(hw),
                if current_from_prev == Side::OnTheLeft {
                    self.lines[i - 1].translate(hw)
                } else {
                    self.lines[i - 1].opposite().translate(hw)
                },
            ];

            let check_dist_square = 2.0 * f64::from(half_width) * f64::from(half_width);
            let mut cut_dog_ear_lines = Vec::new();

            let mut corner_to_check: Option<FloatPoint> = None;
            let mut current_line = offset_lines[1];
            let check_line = if next_from_current == Side::OnTheLeft {
                offset_lines[2]
            } else {
                offset_lines[0]
            };
            let check_distance_corner = self.corner_approx(i);
            let mut tmp_curr_dir = next_dir.clone();
            let mut direction_changed = false;

            for j in i + 2..self.lines.len() - 1 {
                if self
                    .corner_approx(j - 1)
                    .distance_square(check_distance_corner)
                    > check_dist_square
                {
                    break;
                }

                if !direction_changed {
                    corner_to_check = Some(current_line.intersection_approx(&check_line));
                }

                let tmp_next_dir = dir_vector(j);
                let tmp_side = tmp_next_dir.side_of(&tmp_curr_dir);
                direction_changed = tmp_side != next_from_current;

                if !direction_changed {
                    let next_border_line = if tmp_side == Side::OnTheLeft {
                        self.lines[j].translate(hw)
                    } else {
                        self.lines[j].opposite().translate(hw)
                    };

                    if self.cuts_dog_ear(&next_border_line, corner_to_check, i) {
                        cut_dog_ear_lines.push(next_border_line);
                    }

                    tmp_curr_dir = tmp_next_dir;
                    current_line = next_border_line;
                }
            }

            let check_distance_corner = self.corner_approx(i - 1);
            let check_line = if current_from_prev == Side::OnTheLeft {
                offset_lines[2]
            } else {
                offset_lines[0]
            };
            current_line = offset_lines[3];
            tmp_curr_dir = prev_dir.clone();
            direction_changed = false;

            for j in (1..=i.saturating_sub(2)).rev() {
                if self.corner_approx(j).distance_square(check_distance_corner) > check_dist_square
                {
                    break;
                }

                if !direction_changed {
                    corner_to_check = Some(current_line.intersection_approx(&check_line));
                }

                let tmp_prev_dir = dir_vector(j);
                let tmp_side = tmp_curr_dir.side_of(&tmp_prev_dir);
                direction_changed = tmp_side != current_from_prev;

                if !direction_changed {
                    let prev_border_line = if tmp_side == Side::OnTheLeft {
                        self.lines[j].translate(hw)
                    } else {
                        self.lines[j].opposite().translate(hw)
                    };

                    if self.cuts_dog_ear(&prev_border_line, corner_to_check, i) {
                        cut_dog_ear_lines.push(prev_border_line);
                    }

                    tmp_curr_dir = tmp_prev_dir;
                    current_line = prev_border_line;
                }
            }

            let mut s1 = TileShape::from_lines(offset_lines);

            if !cut_dog_ear_lines.is_empty() {
                s1 = s1.intersection(&TileShape::from_lines(cut_dog_ear_lines));
            }

            let bounding_shape = TileShape::Octagon(
                self.bounding_octagon_between(i - 1, i)
                    .offset(f64::from(half_width)),
            );
            shapes.push(bounding_shape.intersection_with_simplify(&s1));

            prev_dir = current_dir;
            current_dir = next_dir;
        }

        shapes
    }

    fn cuts_dog_ear(
        &self,
        border_line: &Line,
        corner_to_check: Option<FloatPoint>,
        i: usize,
    ) -> bool {
        let Some(corner) = corner_to_check else {
            return false;
        };

        border_line.side_of_float(corner) == Side::OnTheLeft
            && border_line.side_of(&self.corner(i)) == Side::OnTheRight
            && border_line.side_of(&self.corner(i - 1)) == Side::OnTheRight
    }

    pub fn offset_shape(&self, half_width: i32, no: usize) -> Option<TileShape> {
        if no + 3 > self.lines.len() {
            return None;
        }

        self.offset_shapes_between(half_width, no, no + 2)
            .into_iter()
            .next()
    }

    pub fn offset_box(&self, half_width: i32, no: usize) -> IntBox {
        LineSegment::new(self, no + 1)
            .bounding_box()
            .offset(f64::from(half_width))
    }

    pub fn translate_by(&self, vector: &Vector) -> Result<Polyline, GeometryError> {
        if *vector == Vector::ZERO {
            return Ok(self.clone());
        }

        let lines = self
            .lines
            .iter()
            .map(|l| l.translate_by(vector))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Polyline::from_lines(lines))
    }

    pub fn turn_90_degree(&self, factor: i32, pole: IntPoint) -> Polyline {
        Polyline::from_lines(
            self.lines
                .iter()
                .map(|l| l.turn_90_degree(factor, pole))
                .collect(),
        )
    }

    pub fn rotate_approx(&self, angle: f64, pole: FloatPoint) -> Result<Polyline, GeometryError> {
        if angle == 0.0 {
            return Ok(self.clone());
        }

        let corners: Vec<Point> = (0..self.corner_count())
            .map(|i| Point::Int(self.corner_approx(i).rotate(angle, pole).round()))
            .collect();

        Polyline::from_corners(&corners)
    }

    pub fn mirror_vertical(&self, pole: IntPoint) -> Polyline {
        Polyline::from_lines(self.lines.iter().map(|l| l.mirror_vertical(pole)).collect())
    }

    pub fn mirror_horizontal(&self, pole: IntPoint) -> Polyline {
        Polyline::from_lines(
            self.lines
                .iter()
                .map(|l| l.mirror_horizontal(pole))
                .collect(),
        )
    }

    pub fn bounding_box_between(&self, from_corner: usize, to_corner: usize) -> IntBox {
        let to_corner = to_corner as i64;
        let to_corner = to_corner.min(self.lines.len() as i64 - 2);
        let mut llx = f64::from(i32::MAX);
        let mut lly = llx;
        let mut urx = f64::from(i32::MIN);
        let mut ury = urx;
        let mut i = from_corner as i64;

        while i <= to_corner {
            let corner = self.corner_approx(i as usize);
            llx = java_min(llx, corner.x);
            lly = java_min(lly, corner.y);
            urx = java_max(urx, corner.x);
            ury = java_max(ury, corner.y);
            i += 1;
        }

        IntBox::new(floor_i32(llx), floor_i32(lly), ceil_i32(urx), ceil_i32(ury))
    }

    pub fn bounding_box(&self) -> IntBox {
        self.bounding_box_between(0, self.corner_count().saturating_sub(1))
    }

    pub fn bounding_octagon_between(&self, from_corner: usize, to_corner: usize) -> IntOctagon {
        let to_corner = (to_corner as i64).min(self.lines.len() as i64 - 2);
        let mut lx = f64::from(i32::MAX);
        let mut ly = f64::from(i32::MAX);
        let mut rx = f64::from(i32::MIN);
        let mut uy = f64::from(i32::MIN);
        let mut ulx = f64::from(i32::MAX);
        let mut lrx = f64::from(i32::MIN);
        let mut llx = f64::from(i32::MAX);
        let mut urx = f64::from(i32::MIN);
        let mut i = from_corner as i64;

        while i <= to_corner {
            let c = self.corner_approx(i as usize);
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
            i += 1;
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

    pub fn nearest_point_approx(&self, from: FloatPoint) -> Option<FloatPoint> {
        let mut min_distance = f64::MAX;
        let mut nearest = None;
        let corners = self.corner_approx_arr();

        for c in &corners {
            let distance = c.distance(from);

            if distance < min_distance {
                min_distance = distance;
                nearest = Some(*c);
            }
        }

        for i in 1..self.lines.len().saturating_sub(1) {
            let projection = from.projection_approx(&self.lines[i]);
            let distance = projection.distance(from);

            if distance < min_distance {
                let segment_length = corners[i].distance(corners[i - 1]);

                if projection.distance(corners[i]) + projection.distance(corners[i - 1])
                    < segment_length + 1.0
                {
                    min_distance = distance;
                    nearest = Some(projection);
                }
            }
        }

        nearest
    }

    pub fn distance(&self, from: FloatPoint) -> f64 {
        self.nearest_point_approx(from)
            .map_or(f64::NAN, |p| from.distance(p))
    }

    pub fn combine(&self, other: Option<&Polyline>) -> Polyline {
        let Some(other) = other else {
            return self.clone();
        };

        if self.lines.len() < 3 || other.lines.len() < 3 {
            return self.clone();
        }

        let (at_start, other_at_start) = if self.first_corner() == other.first_corner() {
            (true, true)
        } else if self.first_corner() == other.last_corner() {
            (true, false)
        } else if self.last_corner() == other.first_corner() {
            (false, true)
        } else if self.last_corner() == other.last_corner() {
            (false, false)
        } else {
            return self.clone();
        };

        let ol = &other.lines;
        let tl = &self.lines;
        let mut new_lines = Vec::with_capacity(tl.len() + ol.len() - 2);

        if at_start {
            if other_at_start {
                new_lines.extend(ol[1..].iter().rev().map(Line::opposite));
            } else {
                new_lines.extend_from_slice(&ol[..ol.len() - 1]);
            }

            new_lines.extend_from_slice(&tl[1..]);
        } else {
            new_lines.extend_from_slice(&tl[..tl.len() - 1]);

            if other_at_start {
                new_lines.extend_from_slice(&ol[1..]);
            } else {
                new_lines.extend(ol[..ol.len() - 1].iter().rev().map(Line::opposite));
            }
        }

        Polyline::from_lines(new_lines)
    }

    pub fn split(&self, line_index: usize, end_line: &Line) -> Option<[Polyline; 2]> {
        if line_index < 1 || line_index + 2 > self.lines.len() {
            return None;
        }

        if self.lines[line_index].is_parallel(end_line) {
            return None;
        }

        let new_end_corner = self.lines[line_index].intersection(end_line);

        if line_index == 1 && new_end_corner == self.first_corner()
            || line_index + 2 >= self.lines.len() && new_end_corner == self.last_corner()
        {
            return None;
        }

        let mut first_piece = self.lines[..=line_index].to_vec();

        if self.corner(line_index - 1) != new_end_corner {
            first_piece.push(*end_line);
        }

        let mut second_piece = Vec::with_capacity(self.lines.len() - line_index + 1);

        if self.corner(line_index) != new_end_corner {
            second_piece.push(*end_line);
        }

        second_piece.extend_from_slice(&self.lines[line_index..]);

        let result = [
            Polyline::from_lines(first_piece),
            Polyline::from_lines(second_piece),
        ];

        if result[0].is_point() || result[1].is_point() {
            return None;
        }

        Some(result)
    }

    pub fn skip_lines(&self, from_no: usize, to_no: usize) -> Polyline {
        if to_no + 1 > self.lines.len() || from_no > to_no {
            return self.clone();
        }

        let mut lines = self.lines[..from_no].to_vec();
        lines.extend_from_slice(&self.lines[to_no + 1..]);

        Polyline::from_lines(lines)
    }

    pub fn contains(&self, point: &Point) -> bool {
        (1..self.lines.len().saturating_sub(1)).any(|i| LineSegment::new(self, i).contains(point))
    }

    pub fn projection_line(&self, point: &Point) -> Option<LineSegment> {
        let from = point.to_float();
        let mut min_distance = f64::MAX;
        let mut result_line: Option<Line> = None;
        let mut nearest_line: Option<Line> = None;

        for i in 1..self.lines.len().saturating_sub(1) {
            let projection = from.projection_approx(&self.lines[i]);
            let distance = projection.distance(from);

            if distance < min_distance {
                let Some(toward) = self.lines[i].perpendicular_direction(point) else {
                    continue;
                };

                let Ok(candidate) = Line::with_direction(point, &toward) else {
                    continue;
                };

                let prev_side = candidate.side_of(&self.corner(i - 1));
                let next_side = candidate.side_of(&self.corner(i));

                if prev_side == next_side && prev_side != Side::Collinear {
                    continue;
                }

                nearest_line = Some(self.lines[i]);
                min_distance = distance;
                result_line = Some(candidate);
            }
        }

        let nearest_line = nearest_line?;
        let result_line = result_line?;

        let start_line = match point {
            Point::Int(_) => Line::with_direction(point, &nearest_line.direction()).ok()?,
            Point::Rational(_) => result_line.cap_at(point)?,
        };

        Some(LineSegment::from_lines(
            start_line,
            result_line,
            nearest_line,
        ))
    }

    pub fn shorten(
        &self,
        new_line_count: usize,
        last_segment_length: f64,
    ) -> Result<Polyline, GeometryError> {
        let last = self.corner_approx(new_line_count - 2);
        let prev_last = self.corner_approx(new_line_count - 3);
        let new_last_corner = prev_last.change_length(last, last_segment_length).round();

        if Point::Int(new_last_corner) == self.corner(self.corner_count() - 2) {
            return Ok(self.skip_lines(new_line_count - 1, new_line_count - 1));
        }

        let mut lines = self.lines[..new_line_count - 2].to_vec();
        let mut first_line_point = self.lines[new_line_count - 2].a;

        if first_line_point == new_last_corner {
            first_line_point = self.lines[new_line_count - 2].b;
        }

        let new_prev_last_line = Line::new(first_line_point, new_last_corner);
        let last_line = Line::of(
            &Point::Int(new_last_corner),
            &new_prev_last_line.direction().turn_45_degree(6),
        )?;
        lines.push(new_prev_last_line);
        lines.push(last_line);

        Ok(Polyline::from_lines(lines))
    }
}

fn endpoint_cap(support: &Line, point: &Point) -> Result<Line, GeometryError> {
    support.cap_at(point).ok_or(GeometryError::NoIntegerSupport)
}

fn remove_consecutive_parallel_lines(lines: Vec<Line>) -> Vec<Line> {
    if lines.len() < 3 {
        return lines;
    }

    let mut result: Vec<Line> = Vec::with_capacity(lines.len());
    result.push(lines[0]);

    for line in &lines[1..] {
        if !result[result.len() - 1].is_parallel(line) {
            result.push(*line);
        }
    }

    if result.len() == lines.len() {
        return lines;
    }

    if result.len() < 3 {
        return Vec::new();
    }

    result
}

fn remove_overlaps(lines: Vec<Line>) -> Vec<Line> {
    let n = lines.len();

    if n < 4 {
        return lines;
    }

    let mut tmp: Vec<Line> = vec![lines[0]; n];
    let mut new_length = 0usize;

    if !lines[0].is_equal_or_opposite(&lines[2]) {
        new_length += 1;
    }

    tmp[new_length] = lines[1];
    new_length += 1;

    for i in 2..n - 2 {
        if new_length > 0 && tmp[new_length - 1].is_equal_or_opposite(&lines[i + 1]) {
            new_length -= 1;
        } else {
            tmp[new_length] = lines[i];
            new_length += 1;
        }
    }

    tmp[new_length] = lines[n - 2];
    new_length += 1;

    if new_length >= 2 && !lines[n - 1].is_equal_or_opposite(&tmp[new_length - 2]) {
        tmp[new_length] = lines[n - 1];
        new_length += 1;
    }

    if new_length == n {
        return lines;
    }

    if new_length < 3 {
        return Vec::new();
    }

    tmp.truncate(new_length);

    tmp
}
