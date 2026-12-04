// ported from: board/optimize/TraceTightener90.java

use oxitrace_geometry::Polyline;

use crate::facade::BasicBoard;
use crate::optimize::TraceTightener;

impl TraceTightener<'_> {
    pub(crate) fn pull_tight_round_90(
        &mut self,
        board: &mut BasicBoard,
        polyline: &mut Polyline,
    ) -> bool {
        let mut changed = false;
        let step = self.try_skip_second_corner(board, polyline);
        changed |= Self::apply(polyline, step);
        let step = self.try_skip_corners(board, polyline);
        changed |= Self::apply(polyline, step);
        let step = self.reposition_lines(board, polyline);
        changed |= Self::apply(polyline, step);

        changed
    }

    fn try_skip_second_corner(&self, board: &BasicBoard, polyline: &Polyline) -> Option<Polyline> {
        if polyline.lines.len() < 5 {
            return None;
        }

        let lines = &polyline.lines;
        let check_polyline = Polyline::from_lines(vec![lines[1], lines[0], lines[3], lines[4]]);

        if check_polyline.lines.len() != 4
            || (self.current_clip_shape.is_some()
                && !self.clip_contains(check_polyline.corner_approx(1)))
        {
            return None;
        }

        for i in 0..2 {
            if !self.check_shape(
                board,
                check_polyline.offset_shape(self.current_half_width, i),
            ) {
                return None;
            }
        }

        let mut new_lines = vec![lines[1], lines[0]];
        new_lines.extend_from_slice(&lines[3..]);

        Some(Polyline::from_lines(new_lines))
    }

    fn try_skip_corners(&self, board: &mut BasicBoard, polyline: &Polyline) -> Option<Polyline> {
        let len = polyline.lines.len();

        if len < 5 {
            return None;
        }

        let lines = &polyline.lines;
        let mut new_lines = vec![lines[0], lines[1]];
        let mut polyline_changed = false;
        let mut second_last_corner_skipped = false;
        let mut i = 5;

        while i <= len {
            let mut skip_lines = false;
            let in_clip_shape = self.clip_contains(polyline.corner_approx(i - 3));
            let mut check_lines = [lines[0]; 4];

            if in_clip_shape {
                let n = new_lines.len();
                check_lines = [
                    new_lines[n - 2],
                    new_lines[n - 1],
                    lines[i - 1],
                    if i < len { lines[i] } else { lines[i - 2] },
                ];
                let check_polyline = Polyline::from_lines(check_lines.to_vec());
                skip_lines = check_polyline.lines.len() == 4
                    && self.clip_contains(check_polyline.corner_approx(1));

                if skip_lines {
                    skip_lines = self.check_shape(
                        board,
                        check_polyline.offset_shape(self.current_half_width, 0),
                    );
                }

                if skip_lines {
                    skip_lines = self.check_shape(
                        board,
                        check_polyline.offset_shape(self.current_half_width, 1),
                    );
                }
            }

            if skip_lines {
                if i == len {
                    second_last_corner_skipped = true;
                }

                let new_corner = check_lines[1].intersection_approx(&check_lines[2]);
                self.join_changed_area(board, new_corner);
                let skipped_corner = lines[i - 2].intersection_approx(&lines[i - 3]);
                self.join_changed_area(board, skipped_corner);
                polyline_changed = true;
                i += 1;
            } else {
                new_lines.push(lines[i - 3]);
            }

            i += 1;
        }

        if !polyline_changed {
            return None;
        }

        if second_last_corner_skipped {
            new_lines.push(lines[len - 1]);
            new_lines.push(lines[len - 2]);
        } else {
            new_lines.extend_from_slice(&lines[len - 3..]);
        }

        Some(Polyline::from_lines(new_lines))
    }
}
