// ported from: board/optimize/TraceTightener.java

use std::sync::Arc;

use oxitrace_geometry::{
    FloatPoint, IntOctagon, Line, Point, Polyline, SQRT2, Side, Signum, TileShape,
};

use crate::datastructures::{Stoppable, TimeBudget, TimeLimit};
use crate::facade::BasicBoard;
use crate::items::{Item, ItemSet};
use crate::optimize::ExpansionCostFactor;
use crate::optimize::via_optimizer::{self, ViaMoveHistory};
use crate::structure::AngleRestriction;

pub(crate) const C_MAX_COS_ANGLE: f64 = 0.999;
const C_MIN_CORNER_DIST_SQUARE: f64 = 0.9;
const MAX_ROUNDS: i32 = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Variant {
    Ninety,
    Fortyfive,
    AnyAngle,
}

#[derive(Clone, Default)]
pub struct TightenerOptions<'a> {
    pub only_net_no_arr: &'a [i32],
    pub clip_shape: Option<IntOctagon>,
    pub min_translate_dist: i32,
    pub stoppable: Option<&'a dyn Stoppable>,
    pub time_limit: i32,
    pub keep_point: Option<Point>,
    pub keep_point_layer: i32,
}

pub struct TraceTightener<'a> {
    variant: Variant,
    pub only_net_no_arr: Vec<i32>,
    stoppable: Option<&'a dyn Stoppable>,
    time_limit: Option<Box<dyn TimeBudget>>,
    keep_point: Option<Point>,
    keep_point_layer: i32,
    pub(crate) current_layer: i32,
    pub(crate) current_half_width: i32,
    pub(crate) current_net_numbers: Vec<i32>,
    pub(crate) current_clearance_class: i32,
    pub(crate) current_clip_shape: Option<IntOctagon>,
    pub(crate) contact_pins: Option<ItemSet>,
    pub(crate) min_translate_dist: i32,
}

pub(crate) fn sign_of(value: f64) -> f64 {
    match Signum::of(value) {
        Signum::Positive => 1.0,
        Signum::Negative => -1.0,
        Signum::Zero => 0.0,
    }
}

impl<'a> TraceTightener<'a> {
    pub fn new(angle_restriction: AngleRestriction, options: TightenerOptions<'a>) -> Self {
        let variant = match angle_restriction {
            AngleRestriction::NinetyDegree => Variant::Ninety,
            AngleRestriction::FortyfiveDegree => Variant::Fortyfive,
            _ => Variant::AnyAngle,
        };
        let time_limit: Option<Box<dyn TimeBudget>> = (options.time_limit > 0)
            .then(|| Box::new(TimeLimit::new(options.time_limit)) as Box<dyn TimeBudget>);

        TraceTightener {
            variant,
            only_net_no_arr: options.only_net_no_arr.to_vec(),
            stoppable: options.stoppable,
            time_limit,
            keep_point: options.keep_point,
            keep_point_layer: options.keep_point_layer,
            current_layer: 0,
            current_half_width: 0,
            current_net_numbers: Vec::new(),
            current_clearance_class: 0,
            current_clip_shape: options.clip_shape,
            contact_pins: None,
            min_translate_dist: options.min_translate_dist.max(100),
        }
    }

    pub fn with_budget(mut self, budget: Box<dyn TimeBudget>) -> Self {
        self.time_limit = Some(budget);
        self
    }

    pub(crate) fn min_contact_chamfer_room(&self) -> f64 {
        (0.25 * (SQRT2 - 1.0) * f64::from(self.current_half_width)).max(2.0)
    }

    pub(crate) fn clip_is_outside(&self, point: &Point) -> bool {
        self.current_clip_shape
            .is_some_and(|c| TileShape::Octagon(c).is_outside(point))
    }

    pub(crate) fn clip_contains(&self, point: FloatPoint) -> bool {
        self.current_clip_shape
            .is_none_or(|c| c.contains_float(point))
    }

    pub(crate) fn check_shape(&self, board: &BasicBoard, shape: Option<TileShape>) -> bool {
        shape.is_some_and(|s| {
            board.check_trace_shape(
                &s,
                self.current_layer,
                &self.current_net_numbers,
                self.current_clearance_class,
                self.contact_pins.as_ref(),
            )
        })
    }

    pub(crate) fn join_changed_area(&self, board: &mut BasicBoard, point: FloatPoint) {
        board.join_changed_area(point, self.current_layer);
    }

    pub fn opt_changed_area(
        &mut self,
        board: &mut BasicBoard,
        trace_costs: Option<&[ExpansionCostFactor]>,
    ) {
        if board.changed_area.is_none() {
            return;
        }

        let mut something_changed = true;
        let mut via_moves = ViaMoveHistory::default();
        let mut rounds = 0;

        while something_changed && !self.must_stop_after(rounds) {
            something_changed = false;

            for i in 0..board.layer_count() {
                let Some(changed_region) = board.changed_area.as_ref().map(|a| a.area(i)) else {
                    return;
                };

                if changed_region.is_empty() {
                    continue;
                }

                if let Some(area) = board.changed_area.as_mut() {
                    area.set_empty(i);
                }

                let changed_area_offset = 1.5
                    * f64::from(
                        board.rules.clearance_matrix.max_value_on_layer(i)
                            + 2 * board.rules.max_trace_half_width(),
                    );
                let changed_region = changed_region.enlarge(changed_area_offset);
                let items: Vec<Arc<Item>> = board
                    .overlapping_objects(&TileShape::Octagon(changed_region), i)
                    .into_values()
                    .collect();

                for current in items {
                    if self.is_stop_requested() {
                        return;
                    }

                    if current.trace().is_some() {
                        if board.pull_tight_trace(current.id, self) {
                            something_changed = true;

                            if self.split_traces_at_keep_point(board) {
                                break;
                            }
                        } else if self.smoothen_end_corners_at_trace(board, &current) {
                            something_changed = true;
                            break;
                        }
                    } else if current.is_via()
                        && let Some(costs) = trace_costs
                        && via_optimizer::opt_via_location(
                            board,
                            current.id,
                            Some(costs),
                            self.min_translate_dist,
                            10,
                            &mut via_moves,
                        )
                    {
                        something_changed = true;
                    }
                }
            }

            rounds += 1;
        }
    }

    pub fn pull_tight_polyline(
        &mut self,
        board: &mut BasicBoard,
        polyline: &Polyline,
        trace: TraceParams,
        contact_pins: Option<ItemSet>,
    ) -> Option<Polyline> {
        self.current_layer = trace.layer;
        self.current_half_width = trace.half_width
            + board
                .search_tree_manager
                .default_tree()
                .clearance_compensation_value(board, trace.clearance_class, trace.layer);
        self.current_net_numbers = trace.net_numbers.to_vec();
        self.current_clearance_class = trace.clearance_class;
        self.contact_pins = contact_pins;

        self.pull_tight(board, polyline)
    }

    fn pull_tight(&mut self, board: &mut BasicBoard, polyline: &Polyline) -> Option<Polyline> {
        let mut result = polyline.clone();
        let mut polyline_changed = false;
        let mut round_changed = true;
        let mut rounds = 0;

        while round_changed && !self.must_stop_after(rounds) {
            round_changed = match self.variant {
                Variant::Ninety => self.pull_tight_round_90(board, &mut result),
                Variant::Fortyfive => self.pull_tight_round_45(board, &mut result),
                Variant::AnyAngle => self.pull_tight_round_any_angle(board, &mut result),
            };
            polyline_changed |= round_changed;
            rounds += 1;
        }

        polyline_changed.then_some(result)
    }

    pub(crate) fn apply(polyline: &mut Polyline, step: Option<Polyline>) -> bool {
        match step {
            Some(p) => {
                *polyline = p;
                true
            }
            None => false,
        }
    }

    pub(crate) fn must_stop_after(&self, rounds: i32) -> bool {
        rounds >= MAX_ROUNDS || self.is_stop_requested()
    }

    pub(crate) fn is_stop_requested(&self) -> bool {
        if self.stoppable.is_some_and(|s| s.is_stop_requested()) {
            return true;
        }

        self.time_limit.as_ref().is_some_and(|t| t.limit_exceeded())
    }

    pub(crate) fn reposition_lines(
        &mut self,
        board: &mut BasicBoard,
        polyline: &Polyline,
    ) -> Option<Polyline> {
        if polyline.lines.len() < 5 {
            return None;
        }

        for i in 2..polyline.lines.len() - 2 {
            if let Some(new_line) = self.reposition_line(board, &polyline.lines, i) {
                let mut lines = polyline.lines.clone();
                lines[i] = new_line;
                let result = Polyline::from_lines(lines);

                return Some(
                    self.skip_segments_of_length_0(board, &result)
                        .unwrap_or(result),
                );
            }
        }

        None
    }

    pub(crate) fn reposition_line(
        &mut self,
        board: &mut BasicBoard,
        lines: &[Line],
        no: usize,
    ) -> Option<Line> {
        if lines.len() - no < 3 {
            return None;
        }

        if self.current_clip_shape.is_some() {
            for i in [no - 1, no] {
                let current_corner = lines[i].intersection(&lines[i + 1]);

                if self.clip_is_outside(&current_corner) {
                    return None;
                }
            }
        }

        let translate_line = lines[no];
        let prev_corner = lines[no - 2].intersection(&lines[no - 1]);
        let next_corner = lines[no + 1].intersection(&lines[no + 2]);
        let prev_dist = translate_line.signed_distance(prev_corner.to_float());
        let next_dist = translate_line.signed_distance(next_corner.to_float());

        if Signum::of(prev_dist) != Signum::of(next_dist) {
            return None;
        }

        let (nearest_point, max_translate_dist) = if prev_dist.abs() < next_dist.abs() {
            (prev_corner, prev_dist)
        } else {
            (next_corner, next_dist)
        };
        let mut translate_dist = max_translate_dist;
        let mut delta_dist = max_translate_dist;
        let side_of_nearest_point = translate_line.side_of(&nearest_point);
        let sign = sign_of(max_translate_dist);
        let mut new_line = None;
        let mut check_lines = [lines[no - 1], translate_line, lines[no + 1]];
        let mut first_time = true;

        while first_time || delta_dist.abs() > f64::from(self.min_translate_dist) {
            check_lines[1] = match (&nearest_point, first_time) {
                (Point::Int(_), true) => {
                    Line::of(&nearest_point, &translate_line.direction()).ok()?
                }
                _ => translate_line.translate(-translate_dist),
            };

            if check_lines[1] == translate_line {
                return None;
            }

            let new_line_side_of_nearest_point = check_lines[1].side_of(&nearest_point);

            if new_line_side_of_nearest_point != side_of_nearest_point
                && new_line_side_of_nearest_point != Side::Collinear
            {
                let shorten_value = sign * 0.5;
                translate_dist -= shorten_value;
                delta_dist -= shorten_value;
                continue;
            }

            let tmp = Polyline::from_lines(check_lines.to_vec());
            let check_ok = tmp.lines.len() == 3
                && self.check_shape(board, tmp.offset_shape(self.current_half_width, 0));
            delta_dist /= 2.0;

            if check_ok {
                new_line = Some(check_lines[1]);

                if first_time {
                    break;
                }

                translate_dist += delta_dist;
            } else {
                translate_dist -= delta_dist;
            }

            first_time = false;
        }

        if let Some(new_line) = new_line {
            for point in [
                check_lines[0].intersection_approx(&new_line),
                check_lines[2].intersection_approx(&new_line),
                lines[no - 1].intersection_approx(&lines[no]),
                lines[no].intersection_approx(&lines[no + 1]),
            ] {
                self.join_changed_area(board, point);
            }
        }

        new_line
    }

    pub(crate) fn skip_segments_of_length_0(
        &mut self,
        board: &BasicBoard,
        polyline: &Polyline,
    ) -> Option<Polyline> {
        let mut polyline_changed = false;
        let mut current = polyline.clone();
        let mut i = 1;

        while i + 1 < current.lines.len() {
            let try_skip = if i == 1 || i == current.lines.len() - 2 {
                current.corner(i) == current.corner(i - 1)
            } else {
                current
                    .corner_approx(i)
                    .distance_square(current.corner_approx(i - 1))
                    < C_MIN_CORNER_DIST_SQUARE
            };

            if try_skip {
                let mut current_lines = current.lines.clone();
                current_lines.remove(i);
                let expected_len = current_lines.len();
                let tmp = Polyline::from_lines(current_lines);
                let mut check_ok = tmp.lines.len() == expected_len;

                if check_ok && !current.lines[i].is_multiple_of_45_degree() {
                    if i > 1 {
                        check_ok = self
                            .check_shape(board, tmp.offset_shape(self.current_half_width, i - 2));
                    }

                    if check_ok && i < current.lines.len() - 2 {
                        check_ok = self
                            .check_shape(board, tmp.offset_shape(self.current_half_width, i - 1));
                    }
                }

                if check_ok {
                    polyline_changed = true;
                    current = tmp;
                    continue;
                }
            }

            i += 1;
        }

        polyline_changed.then_some(current)
    }

    pub fn smoothen_end_corners_at_trace(
        &mut self,
        board: &mut BasicBoard,
        trace: &Arc<Item>,
    ) -> bool {
        if !self.only_net_no_arr.is_empty() && !trace.nets_equal(&self.only_net_no_arr) {
            return false;
        }

        let Some(t) = trace.trace() else {
            return false;
        };
        self.current_layer = t.layer;
        self.current_half_width = t.half_width;
        self.current_net_numbers = trace.net_numbers.clone();
        self.current_clearance_class = trace.clearance_class as i32;

        self.smoothen_end_corners_at_trace_1(board, trace)
    }

    fn smoothen_end_corners_at_trace_1(
        &mut self,
        board: &mut BasicBoard,
        trace: &Arc<Item>,
    ) -> bool {
        if trace.is_shove_fixed() || trace.trace_has_interior_contacts(board) {
            return false;
        }

        let saved_contact_pins = self.contact_pins.take();
        let mut result = false;
        let mut connection_to_trace_improved = true;
        let mut current_trace = Arc::clone(trace);
        let mut rounds = 0;

        while connection_to_trace_improved && !self.must_stop_after(rounds) {
            connection_to_trace_improved = false;

            if let Some(adjusted_polyline) =
                self.smoothen_end_corners_at_trace_2(board, &current_trace)
            {
                let current = board
                    .item(current_trace.id)
                    .cloned()
                    .unwrap_or(current_trace);
                let trace_layer = current.trace().expect("trace item").layer;
                board.remove_item(current.id);
                let inserted = board.insert_trace_without_cleaning(
                    adjusted_polyline.clone(),
                    trace_layer,
                    self.current_half_width,
                    &current.net_numbers,
                    current.clearance_class,
                    current.fixed_state,
                );

                current_trace = current;

                if let Some(inserted) = inserted {
                    result = true;
                    connection_to_trace_improved = true;
                    board.remove_item(current_trace.id);
                    current_trace = inserted;

                    for net_number in current_trace.net_numbers.clone() {
                        board.split_traces(
                            &adjusted_polyline.first_corner(),
                            trace_layer,
                            net_number,
                        );
                        board.split_traces(
                            &adjusted_polyline.last_corner(),
                            trace_layer,
                            net_number,
                        );
                        board.normalize_traces(net_number);

                        if self.split_traces_at_keep_point(board) {
                            return true;
                        }
                    }
                }
            }

            rounds += 1;
        }

        self.contact_pins = saved_contact_pins;

        result
    }

    pub fn split_traces_at_keep_point(&self, board: &mut BasicBoard) -> bool {
        let Some(keep_point) = &self.keep_point else {
            return false;
        };
        let picked: Vec<i32> = board
            .pick_items(keep_point, self.keep_point_layer)
            .values()
            .filter(|i| i.trace().is_some())
            .map(|i| i.id)
            .collect();

        picked
            .into_iter()
            .any(|id| board.split_trace_at_point(id, keep_point).is_some())
    }

    fn smoothen_end_corners_at_trace_2(
        &mut self,
        board: &mut BasicBoard,
        trace: &Arc<Item>,
    ) -> Option<Polyline> {
        let trace = board.item(trace.id).cloned()?;
        let mut result = match self.smoothen_start_corner_at_trace(board, &trace) {
            Some(r) => {
                self.join_changed_area(board, r.corner_approx(0));
                r
            }
            None => {
                let r = self.smoothen_end_corner_at_trace(board, &trace)?;
                self.join_changed_area(board, r.corner_approx(r.corner_count() - 1));
                r
            }
        };

        self.contact_pins = Some(board.touching_pins_at_end_corners(&trace));

        if let Some(skipped) = self.skip_segments_of_length_0(board, &result) {
            result = skipped;
        }

        Some(result)
    }

    fn smoothen_start_corner_at_trace(
        &mut self,
        board: &mut BasicBoard,
        trace: &Item,
    ) -> Option<Polyline> {
        match self.variant {
            Variant::Ninety => None,
            Variant::Fortyfive => self.smoothen_start_corner_at_trace_45(board, trace),
            Variant::AnyAngle => self.smoothen_start_corner_at_trace_any_angle(board, trace),
        }
    }

    fn smoothen_end_corner_at_trace(
        &mut self,
        board: &mut BasicBoard,
        trace: &Item,
    ) -> Option<Polyline> {
        match self.variant {
            Variant::Ninety => None,
            Variant::Fortyfive => self.smoothen_end_corner_at_trace_45(board, trace),
            Variant::AnyAngle => self.smoothen_end_corner_at_trace_any_angle(board, trace),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TraceParams<'a> {
    pub layer: i32,
    pub half_width: i32,
    pub net_numbers: &'a [i32],
    pub clearance_class: i32,
}
