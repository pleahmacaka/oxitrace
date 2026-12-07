// ported from: geometry/planar/Simplex.java

use crate::GeometryError;
use crate::basics::{CRIT_INT, Side};
use crate::circle::Circle;
use crate::direction::IntDirection;
use crate::float_point::{FloatPoint, java_max, java_min};
use crate::int_box::IntBox;
use crate::int_octagon::IntOctagon;
use crate::java::{ceil_i32, floor_i32};
use crate::line::Line;
use crate::point::{IntPoint, Point};
use crate::polyline_shape::PolylineShapeOps;
use crate::tile_shape::TileShape;
use crate::vector::Vector;

#[derive(Clone, Debug, PartialEq)]
pub struct Simplex {
    lines: Vec<Line>,
}

fn perpendicular_int_direction(point: IntPoint, line: &Line) -> IntDirection {
    match point.side_of_line(line) {
        Side::Collinear => IntDirection::NULL,
        Side::OnTheRight => line.int_direction().turn_45_degree(2),
        Side::OnTheLeft => line.int_direction().turn_45_degree(6),
    }
}

fn line_from(point: IntPoint, dir: IntDirection) -> Line {
    Line::new(point, point.translate_by(dir.vector()))
}

fn sort_lines(lines: &mut [Line]) {
    crate::java::sort(lines, Line::compare_to);
}

impl Simplex {
    pub const fn new(lines: Vec<Line>) -> Simplex {
        Simplex { lines }
    }

    pub const fn empty() -> Simplex {
        Simplex { lines: Vec::new() }
    }

    pub fn get_instance(mut lines: Vec<Line>) -> Simplex {
        if lines.is_empty() {
            return Simplex::empty();
        }

        sort_lines(&mut lines);

        Simplex::new(lines).remove_redundant_lines()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn simplify(&self) -> TileShape {
        if self.is_empty() {
            return TileShape::Simplex(Simplex::empty());
        }

        if self.is_int_box() {
            return TileShape::Box(self.bounding_box());
        }

        match self.to_int_octagon() {
            Some(octagon) => TileShape::Octagon(octagon),
            None => TileShape::Simplex(self.clone()),
        }
    }

    pub fn id(&self) -> i32 {
        self.lines.iter().fold(0i32, |result, l| {
            31i32.wrapping_mul(result).wrapping_add(l.id())
        })
    }

    fn clamp_index(&self, no: usize) -> usize {
        no.min(self.lines.len() - 1)
    }

    fn prev_index(&self, no: usize) -> usize {
        if no == 0 {
            self.lines.len() - 1
        } else {
            no - 1
        }
    }

    pub fn corner_is_bounded(&self, corner_index: usize) -> bool {
        let no = self.clamp_index(corner_index);

        if self.lines.len() == 1 {
            return false;
        }

        let prev_dir = self.lines[self.prev_index(no)].int_direction().vector();
        let current_dir = self.lines[no].int_direction().vector();

        prev_dir.determinant(current_dir) > 0
    }

    pub fn is_bounded(&self) -> bool {
        if self.lines.is_empty() {
            return true;
        }

        if self.lines.len() < 3 {
            return false;
        }

        (0..self.lines.len()).all(|i| self.corner_is_bounded(i))
    }

    pub fn border_line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn corner(&self, corner_index: usize) -> Point {
        let no = self.clamp_index(corner_index);

        self.lines[no].intersection(&self.lines[self.prev_index(no)])
    }

    pub fn corner_approx(&self, corner_index: usize) -> FloatPoint {
        let no = self.clamp_index(corner_index);

        self.lines[no].intersection_approx(&self.lines[self.prev_index(no)])
    }

    pub fn corner_approx_arr(&self) -> Vec<FloatPoint> {
        (0..self.lines.len())
            .map(|i| self.corner_approx(i))
            .collect()
    }

    pub fn border_line(&self, edge_index: usize) -> Line {
        self.lines[self.clamp_index(edge_index)]
    }

    pub fn dimension(&self) -> i32 {
        let lines = &self.lines;

        match lines.len() {
            0 => -1,
            1 => 2,
            2 => {
                if lines[0].overlaps(&lines[1]) {
                    1
                } else {
                    2
                }
            }
            3 => {
                if lines[0].overlaps(&lines[1])
                    || lines[0].overlaps(&lines[2])
                    || lines[1].overlaps(&lines[2])
                {
                    return 1;
                }

                match lines[0].side_of(&lines[1].intersection(&lines[2])) {
                    Side::OnTheRight => 2,
                    Side::OnTheLeft => -1,
                    Side::Collinear => 0,
                }
            }
            4 => {
                let collinear_02 = lines[0].overlaps(&lines[2]);
                let collinear_13 = lines[1].overlaps(&lines[3]);

                if collinear_02 && collinear_13 {
                    0
                } else if collinear_02 || collinear_13 {
                    1
                } else {
                    2
                }
            }
            _ => 2,
        }
    }

    pub fn max_width(&self) -> f64 {
        if !self.is_bounded() {
            return f64::from(i32::MAX);
        }

        let mut max_distance = f64::from(i32::MIN);
        let mut max_distance_2 = f64::from(i32::MIN);
        let gravity_point = self.centre_of_gravity();

        for l in &self.lines {
            let current = l.signed_distance(gravity_point).abs();

            if current > max_distance {
                max_distance_2 = max_distance;
                max_distance = current;
            } else if current > max_distance_2 {
                max_distance_2 = current;
            }
        }

        max_distance + max_distance_2
    }

    pub fn min_width(&self) -> f64 {
        if !self.is_bounded() {
            return f64::from(i32::MAX);
        }

        let mut min_distance = f64::from(i32::MAX);
        let mut min_distance_2 = f64::from(i32::MAX);
        let gravity_point = self.centre_of_gravity();

        for l in &self.lines {
            let current = l.signed_distance(gravity_point).abs();

            if current < min_distance {
                min_distance_2 = min_distance;
                min_distance = current;
            } else if current < min_distance_2 {
                min_distance_2 = current;
            }
        }

        min_distance + min_distance_2
    }

    pub fn is_int_box(&self) -> bool {
        (0..self.lines.len()).all(|i| self.lines[i].is_orthogonal() && self.corner_is_bounded(i))
    }

    pub fn is_int_octagon(&self) -> bool {
        (0..self.lines.len())
            .all(|i| self.lines[i].is_multiple_of_45_degree() && self.corner_is_bounded(i))
    }

    pub fn to_int_octagon(&self) -> Option<IntOctagon> {
        if !self.is_int_octagon() {
            return None;
        }

        if self.is_empty() {
            return Some(IntOctagon::EMPTY);
        }

        let mut rx = CRIT_INT;
        let mut uy = CRIT_INT;
        let mut lrx = CRIT_INT;
        let mut urx = CRIT_INT;
        let mut lx = -CRIT_INT;
        let mut ly = -CRIT_INT;
        let mut llx = -CRIT_INT;
        let mut ulx = -CRIT_INT;

        for l in &self.lines {
            let (a, b) = (l.a, l.b);

            if a.y == b.y {
                if b.x >= a.x {
                    ly = a.y;
                }

                if b.x <= a.x {
                    uy = a.y;
                }
            }

            if a.x == b.x {
                if b.y >= a.y {
                    rx = a.x;
                }

                if b.y <= a.y {
                    lx = a.x;
                }
            }

            if a.y < b.y {
                if a.x < b.x {
                    lrx = a.x - a.y;
                } else if a.x > b.x {
                    urx = a.x + a.y;
                }
            } else if a.y > b.y {
                if a.x < b.x {
                    llx = a.x + a.y;
                } else if a.x > b.x {
                    ulx = a.x - a.y;
                }
            }
        }

        Some(IntOctagon::new(lx, ly, rx, uy, ulx, lrx, llx, urx).normalize())
    }

    pub fn translate_by(&self, vector: &Vector) -> Result<Simplex, GeometryError> {
        if *vector == Vector::ZERO {
            return Ok(self.clone());
        }

        let lines = self
            .lines
            .iter()
            .map(|l| l.translate_by(vector))
            .collect::<Result<Vec<_>, _>>()?;

        Ok(Simplex::new(lines))
    }

    pub fn bounding_box(&self) -> IntBox {
        if self.lines.is_empty() {
            return IntBox::EMPTY;
        }

        let mut llx = f64::from(i32::MAX);
        let mut lly = f64::from(i32::MAX);
        let mut urx = f64::from(i32::MIN);
        let mut ury = f64::from(i32::MIN);

        for c in self.corner_approx_arr() {
            llx = java_min(llx, c.x);
            lly = java_min(lly, c.y);
            urx = java_max(urx, c.x);
            ury = java_max(ury, c.y);
        }

        IntBox::new(floor_i32(llx), floor_i32(lly), ceil_i32(urx), ceil_i32(ury))
    }

    pub fn bounding_octagon(&self) -> Option<IntOctagon> {
        let mut lx = f64::from(i32::MAX);
        let mut ly = f64::from(i32::MAX);
        let mut rx = f64::from(i32::MIN);
        let mut uy = f64::from(i32::MIN);
        let mut ulx = f64::from(i32::MAX);
        let mut lrx = f64::from(i32::MIN);
        let mut llx = f64::from(i32::MAX);
        let mut urx = f64::from(i32::MIN);

        for c in self.corner_approx_arr() {
            lx = java_min(lx, c.x);
            ly = java_min(ly, c.y);
            rx = java_max(rx, c.x);
            uy = java_max(uy, c.y);

            let difference = c.x - c.y;
            ulx = java_min(ulx, difference);
            lrx = java_max(lrx, difference);

            let sum = c.x + c.y;
            llx = java_min(llx, sum);
            urx = java_max(urx, sum);
        }

        let crit = f64::from(CRIT_INT);

        if java_min(lx, ly) < -crit
            || java_max(rx, uy) > crit
            || java_min(ulx, llx) < -crit
            || java_max(lrx, urx) > crit
        {
            return None;
        }

        Some(IntOctagon::new(
            floor_i32(lx),
            floor_i32(ly),
            ceil_i32(rx),
            ceil_i32(uy),
            floor_i32(ulx),
            ceil_i32(lrx),
            floor_i32(llx),
            ceil_i32(urx),
        ))
    }

    pub fn offset(&self, width: f64) -> Simplex {
        if width == 0.0 {
            return self.clone();
        }

        let offset_simplex = Simplex::new(self.lines.iter().map(|l| l.translate(-width)).collect());

        if width < 0.0 {
            offset_simplex.remove_redundant_lines()
        } else {
            offset_simplex
        }
    }

    pub fn enlarge(&self, offset: f64) -> Simplex {
        if offset == 0.0 {
            return self.clone();
        }

        let offset_simplex = self.offset(offset);

        let Some(bounding) = self.bounding_octagon() else {
            return Simplex::empty();
        };

        offset_simplex.intersection_simplex(&bounding.offset(offset).to_simplex())
    }

    pub fn index_of_right_most_corner_point(&self, from: &Point) -> usize {
        let mut right_most = self.corner(0);
        let mut result = 0;

        for i in 1..self.lines.len() {
            let current = self.corner(i);

            if current.side_of(from, &right_most) == Side::OnTheRight {
                right_most = current;
                result = i;
            }
        }

        result
    }

    pub fn intersection_box(&self, other: &IntBox) -> Simplex {
        self.intersection_simplex(&other.to_simplex())
    }

    pub fn intersection_octagon(&self, other: &IntOctagon) -> Simplex {
        self.intersection_simplex(&other.to_simplex())
    }

    pub fn intersection_simplex(&self, other: &Simplex) -> Simplex {
        if self.is_empty() || other.is_empty() {
            return Simplex::empty();
        }

        let mut lines = Vec::with_capacity(self.lines.len() + other.lines.len());
        lines.extend_from_slice(&self.lines);
        lines.extend_from_slice(&other.lines);
        sort_lines(&mut lines);

        Simplex::new(lines).remove_redundant_lines()
    }

    pub fn intersects_simplex(&self, other: &Simplex) -> bool {
        !self.intersection_simplex(other).is_empty()
    }

    pub fn intersects_box(&self, other: &IntBox) -> bool {
        self.intersects_simplex(&other.to_simplex())
    }

    pub fn intersects_octagon(&self, other: &IntOctagon) -> bool {
        self.intersects_simplex(&other.to_simplex())
    }

    pub fn intersects_circle(&self, circle: &Circle) -> bool {
        circle.intersects_simplex(self)
    }

    pub fn border_line_index(&self, line: &Line) -> Option<usize> {
        self.lines.iter().position(|l| line == l)
    }

    pub fn remove_border_line(&self, no: usize) -> Simplex {
        if no >= self.lines.len() {
            return self.clone();
        }

        let mut lines = self.lines.clone();
        lines.remove(no);

        Simplex::new(lines)
    }

    pub fn to_simplex(&self) -> Simplex {
        self.clone()
    }

    pub fn cutout_from_simplex(&self, outer: &Simplex) -> Vec<Simplex> {
        if self.dimension() < 2 {
            return Vec::new();
        }

        let inner = self.intersection_simplex(outer);

        if inner.dimension() < 2 {
            return vec![outer.clone()];
        }

        let inner_corner_count = inner.lines.len();
        let division_lines = (0..inner_corner_count)
            .map(|corner_no| inner.calc_division_lines(corner_no, outer))
            .collect::<Option<Vec<_>>>();

        let Some(division_lines) = division_lines else {
            return vec![outer.clone()];
        };

        let first_division_line = division_lines[0][0];
        let first_direction = first_division_line.int_direction();
        let mut check_cross_first_line = false;
        let mut result = Vec::new();

        // the original never assigns prevDivisionLine, so its merge branches are dead and omitted here
        for (corner_no, current_division_lines) in division_lines.iter().enumerate() {
            let next_division_line = division_lines[(corner_no + 1) % inner_corner_count][0];

            if current_division_lines.len() == 2 {
                let current_direction = current_division_lines[0].int_direction();

                if !check_cross_first_line {
                    check_cross_first_line =
                        corner_no > 0 && current_direction.determinant(first_direction) > 0.0;
                }

                let merge_first_division_line = check_cross_first_line
                    && current_division_lines[1]
                        .int_direction()
                        .determinant(first_direction)
                        < 0.0;

                let mut piece_lines = vec![
                    current_division_lines[1].opposite(),
                    current_division_lines[0],
                ];

                if merge_first_division_line {
                    piece_lines.push(first_division_line.opposite());
                }

                result.push(Simplex::new(piece_lines).intersection_simplex(outer));
            }

            let merge_next_division_line = next_division_line.b != next_division_line.a;
            let last_current_division_line =
                current_division_lines[current_division_lines.len() - 1];
            let last_current_direction = last_current_division_line.int_direction();
            let merge_last_current_division_line =
                last_current_division_line.b != last_current_division_line.a;

            if !check_cross_first_line {
                check_cross_first_line = corner_no > 0
                    && last_current_direction.determinant(first_direction) > 0.0
                    && Vector::Int(last_current_direction.vector())
                        .scalar_product(&Vector::Int(first_direction.vector()))
                        < 0.0;
            }

            let merge_first_division_line = check_cross_first_line
                && next_division_line
                    .int_direction()
                    .determinant(first_direction)
                    < 0.0;

            let mut piece_lines = vec![inner.lines[corner_no].opposite()];

            if merge_next_division_line {
                piece_lines.push(next_division_line.opposite());
            }

            if merge_last_current_division_line {
                piece_lines.push(last_current_division_line);
            }

            if merge_first_division_line {
                piece_lines.push(first_division_line.opposite());
            }

            result.push(Simplex::new(piece_lines).intersection_simplex(outer));
        }

        result
    }

    pub fn cutout_from_octagon(&self, octagon: &IntOctagon) -> Vec<Simplex> {
        self.cutout_from_simplex(&octagon.to_simplex())
    }

    pub fn cutout_from_box(&self, b: &IntBox) -> Vec<Simplex> {
        self.cutout_from_simplex(&b.to_simplex())
    }

    pub fn remove_redundant_lines(&self) -> Simplex {
        if self.lines.is_empty() {
            return self.clone();
        }

        let mut lines: Vec<Line> = Vec::with_capacity(self.lines.len());
        lines.push(self.lines[0]);

        for l in &self.lines[1..] {
            if !l.fast_equals(&lines[lines.len() - 1]) {
                lines.push(*l);
            }
        }

        let mut sides: Vec<Option<Side>> = vec![None; lines.len()];
        let mut is_empty = false;
        let mut try_again = lines.len() > 2;
        let mut index_of_last_removed_line = lines.len() as isize;

        while try_again {
            try_again = false;
            let mut prev_ind = lines.len() - 1;
            let mut prev_line = lines[prev_ind];
            let mut current_line = lines[0];
            let mut ind: isize = 0;

            while (ind as usize) < lines.len() {
                let i = ind as usize;
                let next_line = lines[if i == lines.len() - 1 { 0 } else { i + 1 }];
                let mut remove_line = false;
                let prev_dir = prev_line.int_direction();
                let det = prev_dir.determinant(next_line.int_direction());

                if det != 0.0 {
                    let side = *sides[i].get_or_insert_with(|| {
                        current_line.side_of_intersection(&prev_line, &next_line)
                    });

                    if det > 0.0 {
                        remove_line = side != Side::OnTheLeft;
                    } else if side == Side::OnTheLeft
                        && prev_dir.determinant(current_line.int_direction()) > 0.0
                    {
                        is_empty = true;
                        try_again = false;
                        break;
                    }
                } else if prev_line.side_of_int(next_line.a) == Side::OnTheLeft {
                    is_empty = true;
                    try_again = false;
                    break;
                }

                if remove_line {
                    try_again = true;
                    lines.remove(i);
                    sides.remove(i);

                    if lines.len() < 3 {
                        try_again = false;
                        break;
                    }

                    if i == 0 {
                        prev_ind = lines.len() - 1;
                    }

                    sides[prev_ind] = None;
                    let next_ind = if i >= lines.len() { 0 } else { i };
                    sides[next_ind] = None;
                    ind -= 1;
                    index_of_last_removed_line = ind;
                } else {
                    prev_line = current_line;
                    prev_ind = i;
                }

                current_line = next_line;

                if !try_again && ind >= index_of_last_removed_line {
                    break;
                }

                ind += 1;
            }
        }

        if is_empty {
            return Simplex::empty();
        }

        if lines.len() == 2 && lines[0].is_parallel(&lines[1]) {
            let first_is_left = lines[1].side_of_int(lines[0].a) == Side::OnTheLeft;

            if lines[0].direction() == lines[1].direction() {
                if first_is_left {
                    lines[0] = lines[1];
                }

                lines.truncate(1);
            } else if first_is_left {
                return Simplex::empty();
            }
        }

        if lines.len() == self.lines.len() {
            return self.clone();
        }

        Simplex::new(lines)
    }

    fn calc_division_lines(&self, inner_corner_no: usize, outer: &Simplex) -> Option<Vec<Line>> {
        let current_inner_line = self.lines[inner_corner_no];
        let prev_inner_line = self.lines[self.prev_index(inner_corner_no)];
        let intersection = current_inner_line.intersection_approx(&prev_inner_line);

        if intersection.x >= f64::from(i32::MAX) {
            return None;
        }

        let inner_corner = intersection.round();
        let tolerance = 0.0001;
        let is_exact = (f64::from(inner_corner.x) - intersection.x).abs() < tolerance
            && (f64::from(inner_corner.y) - intersection.y).abs() < tolerance;

        if !is_exact {
            return Some(vec![prev_inner_line]);
        }

        let degenerate = vec![Line::new(inner_corner, inner_corner)];
        let prev_inner_dir = prev_inner_line.int_direction().turn_45_degree(4);
        let next_inner_dir = current_inner_line.int_direction();
        let outer_count = outer.lines.len();
        let mut first_projection_dir = IntDirection::NULL;
        let mut second_projection_dir = IntDirection::NULL;
        let mut min_distance = f64::from(i32::MAX);

        for (outer_line_no, outer_line) in outer.lines.iter().enumerate() {
            let current_projection_dir = perpendicular_int_direction(inner_corner, outer_line);

            if current_projection_dir == IntDirection::NULL {
                return Some(degenerate);
            }

            if prev_inner_dir.determinant(current_projection_dir) < 0.0 {
                continue;
            }

            let mut current_distance = outer_line.signed_distance(inner_corner.to_float()).abs();
            let mut current_second_projection_dir = current_projection_dir;

            if current_projection_dir.determinant(next_inner_dir) < 0.0 {
                let mut second_projection_visible = false;
                let mut tmp_outer_line_no = outer_line_no;

                while !second_projection_visible {
                    tmp_outer_line_no = (tmp_outer_line_no + 1) % outer_count;
                    current_second_projection_dir =
                        perpendicular_int_direction(inner_corner, &outer.lines[tmp_outer_line_no]);

                    if current_second_projection_dir == IntDirection::NULL {
                        return Some(degenerate);
                    }

                    if current_projection_dir.determinant(current_second_projection_dir) < 0.0 {
                        current_distance = f64::from(i32::MAX);
                        break;
                    }

                    second_projection_visible =
                        current_second_projection_dir.determinant(next_inner_dir) >= 0.0;
                }

                current_distance += outer.lines[tmp_outer_line_no]
                    .signed_distance(inner_corner.to_float())
                    .abs();
            }

            if current_distance < min_distance {
                min_distance = current_distance;
                first_projection_dir = current_projection_dir;
                second_projection_dir = current_second_projection_dir;
            }
        }

        if min_distance == f64::from(i32::MAX) {
            return None;
        }

        if first_projection_dir == second_projection_dir {
            Some(vec![line_from(inner_corner, first_projection_dir)])
        } else {
            Some(vec![
                line_from(inner_corner, first_projection_dir),
                line_from(inner_corner, second_projection_dir),
            ])
        }
    }
}

impl PolylineShapeOps for Simplex {
    fn border_line_count(&self) -> usize {
        Simplex::border_line_count(self)
    }

    fn corner(&self, no: usize) -> Point {
        Simplex::corner(self, no)
    }

    fn corner_is_bounded(&self, no: usize) -> bool {
        Simplex::corner_is_bounded(self, no)
    }

    fn border_line(&self, no: usize) -> Line {
        Simplex::border_line(self, no)
    }

    fn is_empty(&self) -> bool {
        Simplex::is_empty(self)
    }

    fn is_bounded(&self) -> bool {
        Simplex::is_bounded(self)
    }

    fn bounding_box(&self) -> IntBox {
        Simplex::bounding_box(self)
    }

    fn corner_approx(&self, no: usize) -> FloatPoint {
        Simplex::corner_approx(self, no)
    }

    fn corner_approx_arr(&self) -> Vec<FloatPoint> {
        Simplex::corner_approx_arr(self)
    }
}
