// ported from: board/optimize/TraceTightenerAnyAngle.java

use oxitrace_geometry::{FloatPoint, Line, Point, Polyline, Side, Signum};

use crate::facade::BasicBoard;
use crate::items::Item;
use crate::optimize::TraceTightener;
use crate::optimize::trace_tightener::{C_MAX_COS_ANGLE, sign_of};
use crate::optimize::trace_tightener_45::{EndCornerQuery, find_end_contact};

const SKIP_LENGTH: f64 = 10.0;

impl TraceTightener<'_> {
    pub(crate) fn pull_tight_round_any_angle(
        &mut self,
        board: &mut BasicBoard,
        polyline: &mut Polyline,
    ) -> bool {
        let mut changed = false;
        let step = self.skip_segments_of_length_0(board, polyline);
        changed |= Self::apply(polyline, step);
        let step = self.reduce_lines(board, polyline);
        changed |= Self::apply(polyline, step);
        let step = self.skip_lines(board, polyline);
        changed |= Self::apply(polyline, step);
        let step = self.reduce_corners_any_angle(board, polyline);
        changed |= Self::apply(polyline, step);
        let step = self.reposition_lines_any_angle(board, polyline);
        changed |= Self::apply(polyline, step);
        let step = self.smoothen_corners_any_angle(board, polyline);
        changed |= Self::apply(polyline, step);

        changed
    }

    fn reduce_corners_any_angle(
        &self,
        board: &mut BasicBoard,
        polyline: &Polyline,
    ) -> Option<Polyline> {
        let len = polyline.lines.len();

        if len < 4 {
            return None;
        }

        const CHECK_DIST: f64 = 100.0;

        let last_index = len - 4;
        let mut new_lines = vec![polyline.lines[0]; len];
        new_lines[1] = polyline.lines[1];
        let mut new_line_index = 1;
        let mut polyline_changed = false;
        let mut current_lines = [polyline.lines[0]; 3];

        for i in 0..=last_index {
            let mut skip_line = false;
            let new_a =
                new_lines[new_line_index - 1].intersection_approx(&new_lines[new_line_index]);
            let new_b = polyline.corner_approx(i + 2);
            let in_clip_shape = self.current_clip_shape.is_none()
                || (self.clip_contains(new_a)
                    && self.clip_contains(new_b)
                    && self.clip_contains(polyline.corner_approx(new_line_index)));

            if in_clip_shape {
                current_lines[1] = Line::new(new_a.round(), new_b.round());
                let mut ok = true;

                if new_line_index == 1 {
                    match polyline.first_corner() {
                        first @ Point::Int(_) => {
                            match Line::of(&first, &current_lines[1].direction().turn_45_degree(2))
                            {
                                Ok(line) => current_lines[0] = line,
                                Err(_) => ok = false,
                            }
                        }
                        _ => ok = false,
                    }
                } else {
                    current_lines[0] = new_lines[new_line_index - 1];
                }

                if i == last_index {
                    match polyline.last_corner() {
                        last @ Point::Int(_) => {
                            match Line::of(&last, &current_lines[1].direction().turn_45_degree(2)) {
                                Ok(line) => current_lines[2] = line,
                                Err(_) => ok = false,
                            }
                        }
                        _ => ok = false,
                    }
                } else {
                    current_lines[2] = polyline.lines[i + 3];
                }

                if ok
                    && current_lines[0]
                        .intersection_approx(&current_lines[1])
                        .distance_square(new_a)
                        > CHECK_DIST
                {
                    ok = false;
                }

                if ok
                    && current_lines[1]
                        .intersection_approx(&current_lines[2])
                        .distance_square(new_b)
                        > CHECK_DIST
                {
                    ok = false;
                }

                if ok && i == 1 && !matches!(polyline.first_corner(), Point::Int(_)) {
                    let new_corner = current_lines[0].intersection(&current_lines[1]);

                    if new_corner.side_of_line(&new_lines[0])
                        != polyline.corner(1).side_of_line(&new_lines[0])
                    {
                        ok = false;
                    }
                }

                if ok && i + 1 == last_index && !matches!(polyline.last_corner(), Point::Int(_)) {
                    let new_corner = current_lines[1].intersection(&current_lines[2]);

                    if new_corner.side_of_line(&new_lines[0])
                        != polyline
                            .corner(polyline.corner_count() - 2)
                            .side_of_line(&new_lines[0])
                    {
                        ok = false;
                    }
                }

                let mut current_polyline = None;

                if ok {
                    let skip_corner =
                        new_lines[new_line_index].intersection_approx(&polyline.lines[i + 2]);
                    let tmp = Polyline::from_lines(current_lines.to_vec());

                    if tmp.lines.len() != 3 {
                        ok = false;
                    }

                    let length_before = skip_corner.distance(new_a) + skip_corner.distance(new_b);
                    let length_after = tmp.length_approx() + 1.5;

                    if length_after >= length_before {
                        ok = false;
                    }

                    current_polyline = Some(tmp);
                }

                if ok && let Some(tmp) = &current_polyline {
                    skip_line =
                        self.check_shape(board, tmp.offset_shape(self.current_half_width, 0));
                }
            }

            if skip_line {
                polyline_changed = true;
                new_lines[new_line_index] = current_lines[1];

                if new_line_index == 1 {
                    new_lines[0] = current_lines[0];
                }

                if i == last_index {
                    new_line_index += 1;
                    new_lines[new_line_index] = current_lines[2];
                }

                self.join_changed_area(board, new_a);
                self.join_changed_area(board, new_b);
            } else {
                new_line_index += 1;
                new_lines[new_line_index] = polyline.lines[i + 2];

                if i == last_index {
                    new_line_index += 1;
                    new_lines[new_line_index] = polyline.lines[i + 3];
                }
            }

            if new_lines[new_line_index].is_parallel(&new_lines[new_line_index - 1]) {
                new_line_index -= 1;
            }
        }

        if !polyline_changed {
            return None;
        }

        new_lines.truncate(new_line_index + 1);

        Some(Polyline::from_lines(new_lines))
    }

    fn smoothen_corners_any_angle(
        &self,
        board: &mut BasicBoard,
        polyline: &Polyline,
    ) -> Option<Polyline> {
        if polyline.lines.len() < 4 {
            return None;
        }

        let mut polyline_changed = false;
        let mut lines = polyline.lines.clone();
        let mut i = 0;

        while i + 3 < lines.len() {
            if let Some(new_line) = self.smoothen_corner_any_angle(board, &lines, i) {
                polyline_changed = true;
                lines.insert(i + 2, new_line);
                i += 1;
            }

            i += 1;
        }

        polyline_changed.then(|| Polyline::from_lines(lines))
    }

    fn reposition_lines_any_angle(
        &self,
        board: &mut BasicBoard,
        polyline: &Polyline,
    ) -> Option<Polyline> {
        if polyline.lines.len() < 5 {
            return None;
        }

        let mut polyline_changed = false;
        let mut lines = polyline.lines.clone();

        for i in 0..lines.len() - 4 {
            if let Some(new_line) = self.reposition_line_any_angle(board, &lines, i) {
                polyline_changed = true;
                lines[i + 2] = new_line;

                if lines[i + 2].is_parallel(&lines[i + 1])
                    || lines[i + 2].is_parallel(&lines[i + 3])
                {
                    break;
                }
            }
        }

        polyline_changed.then(|| Polyline::from_lines(lines))
    }

    fn reduce_lines(&self, board: &mut BasicBoard, polyline: &Polyline) -> Option<Polyline> {
        if polyline.lines.len() < 6 {
            return None;
        }

        let mut polyline_changed = false;
        let mut lines = polyline.lines.clone();
        let mut i = 2;

        while i + 2 < lines.len() {
            let prev_corner = lines[i - 2].intersection_approx(&lines[i - 1]);
            let next_corner = lines[i + 1].intersection_approx(&lines[i + 2]);

            if let Some(reduced) = self.try_reduce_line(board, &lines, i, prev_corner, next_corner)
            {
                self.join_changed_area(board, prev_corner);
                self.join_changed_area(board, next_corner);
                polyline_changed = true;
                lines = reduced;
                continue;
            }

            i += 1;
        }

        polyline_changed.then(|| Polyline::from_lines(lines))
    }

    fn try_reduce_line(
        &self,
        board: &BasicBoard,
        lines: &[Line],
        i: usize,
        prev_corner: FloatPoint,
        next_corner: FloatPoint,
    ) -> Option<Vec<Line>> {
        if !(self.clip_contains(prev_corner) && self.clip_contains(next_corner)) {
            return None;
        }

        let translate_line = lines[i];
        let prev_dist = translate_line.signed_distance(prev_corner);
        let next_dist = translate_line.signed_distance(next_corner);

        if Signum::of(prev_dist) != Signum::of(next_dist) {
            return None;
        }

        let mut translate_dist = if prev_dist.abs() < next_dist.abs() {
            prev_dist
        } else {
            next_dist
        };

        if translate_dist == 0.0 {
            return None;
        }

        let line_side = translate_line.side_of_float(prev_corner);
        let mut new_line = translate_line.translate(-translate_dist);
        let sign = sign_of(translate_dist);
        let mut side_of_prev = new_line.side_of_float(prev_corner);
        let mut side_of_next = new_line.side_of_float(next_corner);

        while side_of_prev == line_side && side_of_next == line_side {
            translate_dist += sign * 0.5;
            new_line = translate_line.translate(-translate_dist);
            side_of_prev = new_line.side_of_float(prev_corner);
            side_of_next = new_line.side_of_float(next_corner);
        }

        let crossed_before = usize::from(side_of_prev != line_side);
        let crossed_after = usize::from(side_of_next != line_side);

        if crossed_before > 0 {
            if i < 3 {
                return None;
            }

            let prev_prev_corner = lines[i - 3].intersection_approx(&lines[i - 2]);

            if new_line.side_of_float(prev_prev_corner) != line_side {
                return None;
            }
        }

        if crossed_after > 0 {
            if i >= lines.len() - 3 {
                return None;
            }

            let next_next_corner = lines[i + 2].intersection_approx(&lines[i + 3]);

            if new_line.side_of_float(next_next_corner) != line_side {
                return None;
            }
        }

        let keep_before_ind = i - crossed_before;
        let mut current_lines = lines[..keep_before_ind].to_vec();
        current_lines.push(new_line);
        current_lines.extend_from_slice(&lines[i + 1 + crossed_after..]);
        let expected_len = current_lines.len();
        let tmp = Polyline::from_lines(current_lines.clone());
        let check_ok = tmp.lines.len() == expected_len
            && self.check_shape(
                board,
                tmp.offset_shape(self.current_half_width, keep_before_ind - 1),
            );

        check_ok.then_some(current_lines)
    }

    fn smoothen_corner_any_angle(
        &self,
        board: &mut BasicBoard,
        lines: &[Line],
        start_no: usize,
    ) -> Option<Line> {
        if lines.len() - start_no < 4 {
            return None;
        }

        let current_corner = lines[start_no + 1].intersection_approx(&lines[start_no + 2]);

        if !self.clip_contains(current_corner) {
            return None;
        }

        if lines[start_no + 1].cos_angle(&lines[start_no + 2]) > C_MAX_COS_ANGLE {
            return None;
        }

        let prev_corner = lines[start_no].intersection_approx(&lines[start_no + 1]);
        let next_corner = lines[start_no + 2].intersection_approx(&lines[start_no + 3]);
        let middle_dir = lines[start_no + 1]
            .direction()
            .middle_approx(&lines[start_no + 2].direction());
        let translate_line = Line::of(&Point::Int(current_corner.round()), &middle_dir).ok()?;
        let prev_dist = translate_line.signed_distance(prev_corner);
        let next_dist = translate_line.signed_distance(next_corner);
        let (nearest_point, mut max_translate_dist) = if prev_dist.abs() < next_dist.abs() {
            (prev_corner, prev_dist)
        } else {
            (next_corner, next_dist)
        };

        if max_translate_dist.abs() < 1.0 {
            return None;
        }

        let mut current_lines = lines[..start_no + 2].to_vec();
        current_lines.push(translate_line);
        current_lines.extend_from_slice(&lines[start_no + 2..]);
        let mut translate_dist = max_translate_dist;
        let mut delta_dist = max_translate_dist;
        let side_of_nearest_point = translate_line.side_of_float(nearest_point);
        let sign = sign_of(max_translate_dist);
        let mut result = None;

        while delta_dist.abs() > f64::from(self.min_translate_dist) {
            let new_line = translate_line.translate(-translate_dist);
            let new_side = new_line.side_of_float(nearest_point);

            if new_side == side_of_nearest_point || new_side == Side::Collinear {
                current_lines[start_no + 2] = new_line;
                let tmp = Polyline::from_lines(current_lines.clone());
                let check_ok = tmp.lines.len() == current_lines.len()
                    && self.check_shape(
                        board,
                        tmp.offset_shape(self.current_half_width, start_no + 1),
                    );
                delta_dist /= 2.0;

                if check_ok {
                    result = Some(current_lines[start_no + 2]);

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

        let result = result?;
        self.join_changed_area(
            board,
            current_lines[start_no].intersection_approx(&current_lines[start_no + 1]),
        );
        self.join_changed_area(
            board,
            current_lines[start_no + 3].intersection_approx(&current_lines[start_no + 4]),
        );

        Some(result)
    }

    pub(crate) fn reposition_line_any_angle(
        &self,
        board: &mut BasicBoard,
        lines: &[Line],
        start_no: usize,
    ) -> Option<Line> {
        if lines.len() < start_no + 5 {
            return None;
        }

        if self.current_clip_shape.is_some() {
            for i in 1..3 {
                let current_corner =
                    lines[start_no + i].intersection_approx(&lines[start_no + i + 1]);

                if !self.clip_contains(current_corner) {
                    return None;
                }
            }
        }

        const EPSILON: f64 = 0.001;

        let translate_line = lines[start_no + 2];
        let mut prev_corner = lines[start_no].intersection_approx(&lines[start_no + 1]);
        let mut next_corner = lines[start_no + 3].intersection_approx(&lines[start_no + 4]);
        let mut prev_dist = translate_line.signed_distance(prev_corner);
        let mut corners_skipped_before = 0;
        let mut corners_skipped_after = 0;

        while prev_dist.abs() < EPSILON {
            corners_skipped_before += 1;

            if corners_skipped_before > start_no {
                return None;
            }

            let current_no = start_no - corners_skipped_before;
            prev_corner = lines[current_no].intersection_approx(&lines[current_no + 1]);
            prev_dist = translate_line.signed_distance(prev_corner);
        }

        let mut next_dist = translate_line.signed_distance(next_corner);

        while next_dist.abs() < EPSILON {
            corners_skipped_after += 1;
            let current_no = start_no + 3 + corners_skipped_after;

            if current_no + 2 >= lines.len() {
                return None;
            }

            next_corner = lines[current_no].intersection_approx(&lines[current_no + 1]);
            next_dist = translate_line.signed_distance(next_corner);
        }

        if Signum::of(prev_dist) != Signum::of(next_dist) {
            return None;
        }

        let (nearest_point, mut max_translate_dist) = if prev_dist.abs() < next_dist.abs() {
            (prev_corner, prev_dist)
        } else {
            (next_corner, next_dist)
        };
        let mut current_lines = lines.to_vec();
        let mut translate_dist = max_translate_dist;
        let mut delta_dist = max_translate_dist;
        let side_of_nearest_point = translate_line.side_of_float(nearest_point);
        let sign = sign_of(max_translate_dist);
        let mut result = None;
        let mut first_time = true;

        while first_time || delta_dist.abs() > f64::from(self.min_translate_dist) {
            let mut new_line = translate_line.translate(-translate_dist);

            if first_time && translate_dist.abs() < 1.0 {
                if new_line == translate_line {
                    let rounded = nearest_point.round();

                    if nearest_point.distance(rounded.to_float()) < translate_dist.abs()
                        && let Ok(line) =
                            Line::of(&Point::Int(rounded), &translate_line.direction())
                    {
                        new_line = line;
                    }

                    first_time = false;
                }

                if new_line == translate_line {
                    return None;
                }
            }

            let new_side = new_line.side_of_float(nearest_point);

            if new_side == side_of_nearest_point || new_side == Side::Collinear {
                first_time = false;
                current_lines[start_no + 2] = new_line;
                let mut prev_translated_line = new_line;

                for i in 0..corners_skipped_before {
                    let prev_line_no = start_no + 1 - corners_skipped_before;
                    let current_prev_corner =
                        prev_translated_line.intersection_approx(&current_lines[prev_line_no]);
                    let current_translate_line = lines[start_no + 1 - i];
                    let current_translate_dist =
                        current_translate_line.signed_distance(current_prev_corner);
                    prev_translated_line =
                        current_translate_line.translate(-current_translate_dist);
                    current_lines[start_no + 1 - i] = prev_translated_line;
                }

                prev_translated_line = new_line;

                for i in 0..corners_skipped_after {
                    let next_line_no = start_no + 3 + corners_skipped_after;
                    let current_next_corner =
                        prev_translated_line.intersection_approx(&current_lines[next_line_no]);
                    let current_translate_line = lines[start_no + 3 + i];
                    let current_translate_dist =
                        current_translate_line.signed_distance(current_next_corner);
                    prev_translated_line =
                        current_translate_line.translate(-current_translate_dist);
                    current_lines[start_no + 3 + i] = prev_translated_line;
                }

                let tmp = Polyline::from_lines(current_lines.clone());
                let check_ok = tmp.lines.len() == current_lines.len()
                    && self.check_shape(
                        board,
                        tmp.offset_shape(self.current_half_width, start_no + 1),
                    );
                delta_dist /= 2.0;

                if check_ok {
                    result = Some(current_lines[start_no + 2]);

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

        let result = result?;
        self.join_changed_area(
            board,
            current_lines[start_no].intersection_approx(&current_lines[start_no + 1]),
        );
        self.join_changed_area(
            board,
            current_lines[start_no + 3].intersection_approx(&current_lines[start_no + 4]),
        );

        Some(result)
    }

    fn skip_lines(&self, board: &mut BasicBoard, polyline: &Polyline) -> Option<Polyline> {
        let len = polyline.lines.len();

        for i in 1..len.saturating_sub(3) {
            for j in 0..=1 {
                let (mut current_line, corner1, corner2) = if j == 0 {
                    (
                        polyline.lines[i + 2],
                        polyline.corner_approx(i),
                        polyline.corner_approx(i - 1),
                    )
                } else {
                    (
                        polyline.lines[i],
                        polyline.corner_approx(i + 1),
                        polyline.corner_approx(i + 2),
                    )
                };

                if !(self.clip_contains(corner1) && self.clip_contains(corner2)) {
                    continue;
                }

                let mut side1 = current_line.side_of_float(corner1);
                let mut side2 = current_line.side_of_float(corner2);
                let shape_index = if j == 0 { i } else { i - 1 };

                if side1 != side2 {
                    let reduced = polyline.skip_lines(i + 1, i + 1);

                    if reduced.lines.len() == len - 1
                        && self.check_shape(
                            board,
                            reduced.offset_shape(self.current_half_width, shape_index),
                        )
                    {
                        self.join_changed_area(board, corner1);
                        self.join_changed_area(board, corner2);

                        return Some(reduced);
                    }
                }

                if i + 4 >= len {
                    break;
                }

                let corner3 = if j == 1 {
                    polyline.corner_approx(i + 3)
                } else {
                    polyline.corner_approx(i + 1)
                };

                if !self.clip_contains(corner3) {
                    continue;
                }

                if j == 0 {
                    current_line = polyline.lines[i + 3];
                    side1 = current_line.side_of_float(corner1);
                    side2 = current_line.side_of_float(corner2);
                } else {
                    side1 = current_line.side_of_float(corner3);
                }

                if side1 != side2 {
                    let reduced = polyline.skip_lines(i + 1, i + 2);

                    if reduced.lines.len() == len - 2
                        && self.check_shape(
                            board,
                            reduced.offset_shape(self.current_half_width, shape_index),
                        )
                    {
                        self.join_changed_area(board, corner1);
                        self.join_changed_area(board, corner2);
                        self.join_changed_area(board, corner3);

                        return Some(reduced);
                    }
                }
            }
        }

        None
    }

    pub(crate) fn smoothen_start_corner_at_trace_any_angle(
        &mut self,
        board: &mut BasicBoard,
        trace: &Item,
    ) -> Option<Polyline> {
        let trace_polyline = &trace.trace()?.polyline;
        let end_corner = trace_polyline.corner(0);

        if self.clip_is_outside(&end_corner) {
            return None;
        }

        let mut prev_end_corner = trace_polyline.corner(1);
        let skip_short_segment = !matches!(end_corner, Point::Int(_))
            && end_corner
                .to_float()
                .distance_square(prev_end_corner.to_float())
                < SKIP_LENGTH;
        let mut start_line_no = 1;

        if skip_short_segment {
            if trace_polyline.corner_count() < 3 {
                return None;
            }

            prev_end_corner = trace_polyline.corner(2);
            start_line_no += 1;
        }

        let query = EndCornerQuery {
            trace,
            at_start: true,
            end_corner: end_corner.clone(),
            prev_end_corner: prev_end_corner.clone(),
            line_direction: trace_polyline.lines[start_line_no].direction(),
            prev_line_direction: trace_polyline.lines[start_line_no + 1].direction(),
            corner_count: trace_polyline.corner_count(),
            require_orthogonal_other: false,
            require_other_corner_count: false,
        };
        let contact = find_end_contact(board, &query).ok()??;
        let lines = &trace_polyline.lines;
        let diff = if skip_short_segment { 0 } else { 1 };

        if contact.acute_angle {
            let add_line = self.chamfer_line(&contact, &end_corner, &prev_end_corner, 2)?;
            let mut new_lines = vec![contact.other_trace_line, add_line];
            new_lines.extend_from_slice(&lines[2 - diff..]);

            return Some(Polyline::from_lines(new_lines));
        }

        let mut check_line_arr = vec![contact.other_prev_trace_line, contact.other_trace_line];
        check_line_arr.extend_from_slice(&lines[2 - diff..]);
        let new_line = self.reposition_line_any_angle(board, &check_line_arr, 0)?;
        let mut new_lines = vec![contact.other_trace_line, new_line];
        new_lines.extend_from_slice(&lines[2..]);

        Some(Polyline::from_lines(new_lines))
    }

    pub(crate) fn smoothen_end_corner_at_trace_any_angle(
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
        let mut prev_end_corner = trace_polyline.corner(trace_polyline.corner_count() - 2);
        let skip_short_segment = !matches!(end_corner, Point::Int(_))
            && end_corner
                .to_float()
                .distance_square(prev_end_corner.to_float())
                < SKIP_LENGTH;
        let mut end_line_no = len - 2;

        if skip_short_segment {
            if trace_polyline.corner_count() < 3 {
                return None;
            }

            prev_end_corner = trace_polyline.corner(trace_polyline.corner_count() - 3);
            end_line_no -= 1;
        }

        let query = EndCornerQuery {
            trace,
            at_start: false,
            end_corner: end_corner.clone(),
            prev_end_corner: prev_end_corner.clone(),
            line_direction: trace_polyline.lines[end_line_no].direction().opposite(),
            prev_line_direction: trace_polyline.lines[end_line_no].direction().opposite(),
            corner_count: trace_polyline.corner_count(),
            require_orthogonal_other: false,
            require_other_corner_count: true,
        };
        let contact = find_end_contact(board, &query).ok()??;
        let lines = &trace_polyline.lines;
        let (new_line_count, diff) = if skip_short_segment {
            (len, 1)
        } else {
            (len + 1, 0)
        };

        if contact.acute_angle {
            let add_line = self.chamfer_line(&contact, &end_corner, &prev_end_corner, 6)?;
            let mut new_lines = lines[..len - 1].to_vec();
            new_lines.truncate(new_line_count - 2);
            new_lines.push(add_line);
            new_lines.push(contact.other_trace_line);

            return Some(Polyline::from_lines(new_lines));
        }

        let mut check_line_arr = lines[diff..diff + new_line_count - 2].to_vec();
        check_line_arr.push(contact.other_trace_line);
        check_line_arr.push(contact.other_prev_trace_line);
        let check_start = check_line_arr.len().checked_sub(5)?;
        let new_line = self.reposition_line_any_angle(board, &check_line_arr, check_start)?;
        let mut new_lines = lines[..len - 2].to_vec();
        new_lines.push(new_line);
        new_lines.push(contact.other_trace_line);

        Some(Polyline::from_lines(new_lines))
    }
}
