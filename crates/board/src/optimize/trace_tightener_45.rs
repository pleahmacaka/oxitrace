// ported from: board/optimize/TraceTightener45.java

use oxitrace_geometry::{
    Direction, FloatPoint, IntPoint, Line, Point, Polyline, SQRT2, Side, Signum,
};

use crate::facade::BasicBoard;
use crate::items::Item;
use crate::optimize::TraceTightener;
use crate::optimize::trace_tightener::sign_of;

pub(crate) struct EndContact {
    pub other_trace_corner_approx: FloatPoint,
    pub other_trace_line: Line,
    pub other_prev_trace_line: Line,
    pub prev_corner_side: Side,
    pub acute_angle: bool,
}

pub(crate) struct EndCornerQuery<'q> {
    pub trace: &'q Item,
    pub at_start: bool,
    pub end_corner: Point,
    pub prev_end_corner: Point,
    pub line_direction: Direction,
    pub prev_line_direction: Direction,
    pub corner_count: usize,
    pub require_orthogonal_other: bool,
    pub require_other_corner_count: bool,
}

pub(crate) fn find_end_contact(
    board: &BasicBoard,
    query: &EndCornerQuery,
) -> Result<Option<EndContact>, ()> {
    let contacts = if query.at_start {
        query.trace.trace_start_contacts(board)
    } else {
        query.trace.trace_end_contacts(board)
    };
    let mut found: Option<EndContact> = None;
    let mut any_acute_angle = false;

    for contact in contacts.values() {
        let Some(contact_trace) = contact.trace().filter(|_| !contact.is_shove_fixed()) else {
            return Err(());
        };
        let contact_polyline = &contact_trace.polyline;

        if query.require_other_corner_count && contact_polyline.corner_count() <= 2 {
            continue;
        }

        let (corner_approx, other_line, other_prev_line) =
            if contact_polyline.first_corner() == query.end_corner {
                (
                    contact_polyline.corner_approx(1),
                    contact_polyline.lines[1],
                    contact_polyline.lines[2],
                )
            } else if contact_polyline.last_corner() == query.end_corner {
                let corner_no = contact_polyline.corner_count() - 2;

                (
                    contact_polyline.corner_approx(corner_no),
                    contact_polyline.lines[corner_no + 1].opposite(),
                    contact_polyline.lines[corner_no],
                )
            } else {
                return Err(());
            };
        let prev_corner_side = query.prev_end_corner.side_of_line(&other_line);
        let projection = query.line_direction.projection(&other_line.direction());
        let mut acute_angle = None;

        if projection == Signum::Positive && prev_corner_side != Side::Collinear {
            if !query.require_orthogonal_other || other_line.direction().is_orthogonal() {
                acute_angle = Some(true);
            }
        } else if projection == Signum::Zero
            && query.corner_count > 2
            && query
                .prev_line_direction
                .projection(&other_line.direction())
                == Signum::Positive
        {
            acute_angle = Some(false);
        }

        if let Some(acute_angle) = acute_angle {
            any_acute_angle |= acute_angle;
            found = Some(EndContact {
                other_trace_corner_approx: corner_approx,
                other_trace_line: other_line,
                other_prev_trace_line: other_prev_line,
                prev_corner_side,
                acute_angle: false,
            });
        }
    }

    Ok(found.map(|f| EndContact {
        acute_angle: any_acute_angle,
        ..f
    }))
}

impl TraceTightener<'_> {
    pub(crate) fn pull_tight_round_45(
        &mut self,
        board: &mut BasicBoard,
        polyline: &mut Polyline,
    ) -> bool {
        let mut changed = false;
        let step = self.reduce_corners_45(board, polyline);
        changed |= Self::apply(polyline, step);
        let step = self.smoothen_corners_45(board, polyline);
        changed |= Self::apply(polyline, step);
        let step = self.reposition_lines(board, polyline);
        changed |= Self::apply(polyline, step);

        changed
    }

    fn corner_in_clip(&self, point: &Point) -> bool {
        !self.clip_is_outside(point)
    }

    fn check_segment(&self, board: &BasicBoard, from: &Point, to: &Point) -> Option<bool> {
        let check_polyline = Polyline::from_corners(&[from.clone(), to.clone()]).ok()?;

        if check_polyline.lines.len() != 3 {
            return None;
        }

        Some(self.check_shape(
            board,
            check_polyline.offset_shape(self.current_half_width, 0),
        ))
    }

    fn try_remove_corner(
        &self,
        board: &BasicBoard,
        new_corner: &Point,
        first_target: &Point,
        second_target: &Point,
        allow_equal_shortcut: bool,
    ) -> bool {
        match self.check_segment(board, new_corner, first_target) {
            None => true,
            Some(false) => false,
            Some(true) => {
                if allow_equal_shortcut && new_corner == second_target {
                    return true;
                }

                self.check_segment(board, new_corner, second_target)
                    .unwrap_or(true)
            }
        }
    }

    fn reduce_corners_45(&self, board: &mut BasicBoard, polyline: &Polyline) -> Option<Polyline> {
        let len = polyline.lines.len();

        if len <= 4 {
            return None;
        }

        let mut current_corner: [Point; 4] = std::array::from_fn(|i| polyline.corner(i));

        if current_corner.iter().any(|c| !matches!(c, Point::Int(_))) {
            return None;
        }

        let mut in_clip: [bool; 4] =
            std::array::from_fn(|i| self.corner_in_clip(&current_corner[i]));
        let mut polyline_changed = false;
        let mut new_corners = vec![current_corner[0].clone()];
        let mut new_corner = Point::Int(IntPoint::new(0, 0));
        let mut corner_index = 3;

        while corner_index < len - 1 {
            current_corner[3] = polyline.corner(corner_index);

            if !matches!(current_corner[3], Point::Int(_)) {
                return None;
            }

            if current_corner[1] == current_corner[2]
                || (corner_index < len - 2
                    && current_corner[3].side_of(&current_corner[1], &current_corner[2])
                        == Side::Collinear)
            {
                corner_index += 1;
                current_corner[2] = current_corner[3].clone();
                in_clip[2] = in_clip[3];

                if corner_index < len - 1 {
                    current_corner[3] = polyline.corner(corner_index);

                    if !matches!(current_corner[3], Point::Int(_)) {
                        return None;
                    }
                }

                polyline_changed = true;
            }

            in_clip[3] = self.corner_in_clip(&current_corner[3]);
            let mut corner_removed = false;

            if in_clip[1] && in_clip[2] && in_clip[3] {
                let delta = current_corner[3].difference_by(&current_corner[2]);
                new_corner = current_corner[1].translate_by(&delta);

                if current_corner[3] == current_corner[2] {
                    corner_removed = true;
                } else if new_corner.side_of(&current_corner[0], &current_corner[1])
                    == Side::Collinear
                {
                    corner_removed = self.try_remove_corner(
                        board,
                        &new_corner,
                        &current_corner[1],
                        &current_corner[3],
                        true,
                    );
                }
            }

            if !corner_removed && in_clip[0] && in_clip[1] && in_clip[2] {
                let delta = current_corner[0].difference_by(&current_corner[1]);
                new_corner = current_corner[2].translate_by(&delta);

                if current_corner[0] == current_corner[1] {
                    corner_removed = true;
                } else if new_corner.side_of(&current_corner[2], &current_corner[3])
                    == Side::Collinear
                {
                    corner_removed = self.try_remove_corner(
                        board,
                        &new_corner,
                        &current_corner[0],
                        &current_corner[2],
                        false,
                    );
                }
            }

            if corner_removed {
                polyline_changed = true;
                current_corner[1] = new_corner.clone();
                in_clip[1] = self.corner_in_clip(&current_corner[1]);

                for point in [&new_corner, &current_corner[1], &current_corner[2]] {
                    self.join_changed_area(board, point.to_float());
                }
            } else {
                new_corners.push(current_corner[1].clone());
                current_corner[0] = current_corner[1].clone();
                current_corner[1] = current_corner[2].clone();
                in_clip[0] = in_clip[1];
                in_clip[1] = in_clip[2];
            }

            current_corner[2] = current_corner[3].clone();
            in_clip[2] = in_clip[3];
            corner_index += 1;
        }

        if !polyline_changed {
            return None;
        }

        new_corners.push(current_corner[1].clone());
        new_corners.push(current_corner[2].clone());

        Polyline::from_corners(&new_corners).ok()
    }

    fn smoothen_corners_45(&self, board: &mut BasicBoard, polyline: &Polyline) -> Option<Polyline> {
        let mut result: Option<Polyline> = None;
        let mut polyline_changed = true;

        while polyline_changed {
            let current = result.as_ref().unwrap_or(polyline);

            if current.lines.len() < 4 {
                return result;
            }

            polyline_changed = false;
            let mut lines = current.lines.clone();
            let mut i = 1;

            while i + 2 < lines.len() {
                let d1 = lines[i].direction();
                let d2 = lines[i + 1].direction();

                if d1.is_multiple_of_45_degree()
                    && d2.is_multiple_of_45_degree()
                    && d1.projection(&d2) != Signum::Positive
                {
                    let new_line = self
                        .smoothen_corner_45(board, &lines, i)
                        .or_else(|| self.smoothen_sharp_corner(board, &lines, i));

                    if let Some(new_line) = new_line {
                        polyline_changed = true;
                        lines.insert(i + 1, new_line);
                        i += 1;
                    }
                }

                i += 1;
            }

            if polyline_changed {
                result = Some(Polyline::from_lines(lines));
            }
        }

        result
    }

    fn smoothen_sharp_corner(
        &self,
        board: &mut BasicBoard,
        lines: &[Line],
        no: usize,
    ) -> Option<Line> {
        let current_corner = lines[no].intersection_approx(&lines[no + 1]);

        if current_corner.x != f64::from(current_corner.x as i32)
            && let Some(result) = smoothen_non_integer_corner(lines, no)
        {
            return Some(result);
        }

        let prev_corner = lines[no].intersection_approx(&lines[no - 1]);
        let next_corner = lines[no + 1].intersection_approx(&lines[no + 2]);
        let new_line_dir = Direction::of_vector(
            &lines[no]
                .direction()
                .vector()
                .add(&lines[no + 1].direction().vector()),
        );
        let translate_line = Line::of(&Point::Int(current_corner.round()), &new_line_dir).ok()?;
        let prev_dist = translate_line.signed_distance(prev_corner).abs();
        let next_dist = translate_line.signed_distance(next_corner).abs();
        let mut translate_dist = ((SQRT2 - 1.0) * f64::from(self.current_half_width))
            .min(prev_dist)
            .min(next_dist);

        if translate_dist < 0.99 {
            return None;
        }

        translate_dist = (translate_dist - 1.0).max(1.0);

        if translate_line.side_of_float(next_corner) == Side::OnTheLeft {
            translate_dist = -translate_dist;
        }

        let result = translate_line.translate(translate_dist);
        self.join_changed_area(board, current_corner);

        Some(result)
    }

    fn smoothen_corner_45(
        &self,
        board: &mut BasicBoard,
        lines: &[Line],
        no: usize,
    ) -> Option<Line> {
        let prev_corner = lines[no].intersection_approx(&lines[no - 1]);
        let current_corner = lines[no].intersection_approx(&lines[no + 1]);
        let next_corner = lines[no + 1].intersection_approx(&lines[no + 2]);
        let new_line_dir = Direction::of_vector(
            &lines[no]
                .direction()
                .vector()
                .add(&lines[no + 1].direction().vector()),
        );
        let translate_line = Line::of(&Point::Int(current_corner.round()), &new_line_dir).ok()?;
        let prev_dist = translate_line.signed_distance(prev_corner).abs();
        let next_dist = translate_line.signed_distance(next_corner).abs();

        if prev_dist == 0.0 || next_dist == 0.0 {
            return None;
        }

        let (mut max_translate_dist, nearest_corner) = if prev_dist <= next_dist {
            (prev_dist, prev_corner)
        } else {
            (next_dist, next_corner)
        };

        if max_translate_dist < 1.0 {
            return None;
        }

        max_translate_dist = (max_translate_dist - 1.0).max(1.0);

        if translate_line.side_of_float(next_corner) == Side::OnTheLeft {
            max_translate_dist = -max_translate_dist;
        }

        let mut check_lines = [lines[no], lines[no], lines[no + 1]];
        let mut translate_dist = max_translate_dist;
        let mut delta_dist = max_translate_dist;
        let side_of_nearest_corner = translate_line.side_of_float(nearest_corner);
        let sign = sign_of(max_translate_dist);
        let mut result = None;

        while delta_dist.abs() > f64::from(self.min_translate_dist) {
            let new_line = translate_line.translate(translate_dist);
            let new_side = new_line.side_of_float(nearest_corner);

            if new_side == side_of_nearest_corner || new_side == Side::Collinear {
                check_lines[1] = new_line;
                let tmp = Polyline::from_lines(check_lines.to_vec());
                let check_ok = tmp.lines.len() == 3
                    && self.check_shape(board, tmp.offset_shape(self.current_half_width, 0));
                delta_dist /= 2.0;

                if check_ok {
                    result = Some(check_lines[1]);

                    if translate_dist == max_translate_dist {
                        break;
                    }

                    translate_dist += delta_dist;
                } else {
                    translate_dist -= delta_dist;
                }
            } else {
                let shorten_value = sign * 0.5;
                max_translate_dist -= shorten_value;
                translate_dist -= shorten_value;
                delta_dist -= shorten_value;
            }
        }

        if let Some(result) = result {
            self.join_changed_area(board, check_lines[0].intersection_approx(&result));
            self.join_changed_area(board, check_lines[2].intersection_approx(&result));
            self.join_changed_area(board, current_corner);
        }

        result
    }

    pub(crate) fn chamfer_line(
        &self,
        contact: &EndContact,
        end_corner: &Point,
        prev_end_corner: &Point,
        turn_left: i32,
    ) -> Option<Line> {
        let factor = if contact.prev_corner_side == Side::OnTheLeft {
            turn_left
        } else {
            8 - turn_left
        };
        let new_line_dir = contact.other_trace_line.direction().turn_45_degree(factor);
        let translate_line =
            Line::of(&Point::Int(end_corner.to_float().round()), &new_line_dir).ok()?;
        let prev_corner_dist = translate_line
            .signed_distance(prev_end_corner.to_float())
            .abs();
        let other_dist = translate_line
            .signed_distance(contact.other_trace_corner_approx)
            .abs();
        let mut translate_dist = ((SQRT2 - 1.0) * f64::from(self.current_half_width))
            .min(prev_corner_dist)
            .min(other_dist);

        if translate_dist < self.min_contact_chamfer_room() {
            return None;
        }

        translate_dist = (translate_dist - 1.0).max(1.0);

        if translate_line.side_of(prev_end_corner) == Side::OnTheLeft {
            translate_dist = -translate_dist;
        }

        Some(translate_line.translate(translate_dist))
    }

    pub(crate) fn smoothen_start_corner_at_trace_45(
        &mut self,
        board: &mut BasicBoard,
        trace: &Item,
    ) -> Option<Polyline> {
        let trace_polyline = &trace.trace()?.polyline;
        let end_corner = trace_polyline.corner(0);

        if self.clip_is_outside(&end_corner) {
            return None;
        }

        let prev_end_corner = trace_polyline.corner(1);
        let query = EndCornerQuery {
            trace,
            at_start: true,
            end_corner: end_corner.clone(),
            prev_end_corner: prev_end_corner.clone(),
            line_direction: trace_polyline.lines[1].direction(),
            prev_line_direction: trace_polyline.lines[2].direction(),
            corner_count: trace_polyline.corner_count(),
            require_orthogonal_other: true,
            require_other_corner_count: false,
        };
        let contact = find_end_contact(board, &query).ok()??;
        let lines = &trace_polyline.lines;

        if contact.acute_angle {
            let add_line = self.chamfer_line(&contact, &end_corner, &prev_end_corner, 2)?;
            let mut new_lines = vec![contact.other_trace_line, add_line];
            new_lines.extend_from_slice(&lines[1..]);

            return Some(Polyline::from_lines(new_lines));
        }

        let mut check_line_arr = vec![contact.other_prev_trace_line, contact.other_trace_line];
        check_line_arr.extend_from_slice(&lines[1..]);
        let new_line = self.reposition_line(board, &check_line_arr, 2)?;
        let mut new_lines = vec![contact.other_trace_line, new_line];
        new_lines.extend_from_slice(&lines[2..]);

        Some(Polyline::from_lines(new_lines))
    }

    pub(crate) fn smoothen_end_corner_at_trace_45(
        &mut self,
        board: &mut BasicBoard,
        trace: &Item,
    ) -> Option<Polyline> {
        let trace_polyline = &trace.trace()?.polyline;
        let end_corner = trace_polyline.last_corner();

        if self.clip_is_outside(&end_corner) {
            return None;
        }

        let len = trace_polyline.lines.len();
        let prev_end_corner = trace_polyline.corner(trace_polyline.corner_count() - 2);
        let query = EndCornerQuery {
            trace,
            at_start: false,
            end_corner: end_corner.clone(),
            prev_end_corner: prev_end_corner.clone(),
            line_direction: trace_polyline.lines[len - 2].direction().opposite(),
            prev_line_direction: trace_polyline.lines[len - 3].direction().opposite(),
            corner_count: trace_polyline.corner_count(),
            require_orthogonal_other: true,
            require_other_corner_count: false,
        };
        let contact = find_end_contact(board, &query).ok()??;
        let lines = &trace_polyline.lines;

        if contact.acute_angle {
            let add_line = self.chamfer_line(&contact, &end_corner, &prev_end_corner, 6)?;
            let mut new_lines = lines[..len - 1].to_vec();
            new_lines.push(add_line);
            new_lines.push(contact.other_trace_line);

            return Some(Polyline::from_lines(new_lines));
        }

        let mut check_line_arr = lines[..len - 1].to_vec();
        check_line_arr.push(contact.other_trace_line);
        check_line_arr.push(contact.other_prev_trace_line);
        let new_line = self.reposition_line(board, &check_line_arr, len - 2)?;
        let mut new_lines = lines[..len - 2].to_vec();
        new_lines.push(new_line);
        new_lines.push(contact.other_trace_line);

        Some(Polyline::from_lines(new_lines))
    }
}

fn smoothen_non_integer_corner(lines: &[Line], no: usize) -> Option<Line> {
    let prev_line = lines[no];
    let next_line = lines[no + 1];

    if prev_line.is_equal_or_opposite(&next_line)
        || !(prev_line.is_diagonal() && next_line.is_diagonal())
    {
        return None;
    }

    let current_corner = prev_line.intersection_approx(&next_line);
    let prev_corner = prev_line.intersection_approx(&lines[no - 1]);
    let next_corner = next_line.intersection_approx(&lines[no + 2]);
    let ceil = |p: FloatPoint| IntPoint::new(p.x.ceil() as i32, p.y.ceil() as i32);
    let floor = |p: FloatPoint| IntPoint::new(p.x.floor() as i32, p.y.floor() as i32);

    let (line_a, vertical) = if prev_corner.x > current_corner.x && next_corner.x > current_corner.x
    {
        (ceil(current_corner), true)
    } else if prev_corner.x < current_corner.x && next_corner.x < current_corner.x {
        (floor(current_corner), true)
    } else if prev_corner.y > current_corner.y && next_corner.y > current_corner.y {
        (ceil(current_corner), false)
    } else if prev_corner.y < current_corner.y && next_corner.y < current_corner.y {
        (floor(current_corner), false)
    } else {
        return None;
    };
    let new_line_dir = match (
        vertical,
        prev_corner.y < next_corner.y,
        prev_corner.x < next_corner.x,
    ) {
        (true, true, _) => Direction::UP,
        (true, false, _) => Direction::DOWN,
        (false, _, true) => Direction::RIGHT,
        (false, _, false) => Direction::LEFT,
    };

    Line::with_direction(&Point::Int(line_a), &new_line_dir).ok()
}
