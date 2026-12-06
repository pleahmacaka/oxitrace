// ported from: board/actions/ForcedPadRouter.java

use std::sync::Arc;

use oxitrace_geometry::{Line, Point, Polyline, PolylineShapeOps, Shape, TileShape};

use crate::actions::drill_item_mover;
use crate::datastructures::TimeBudget;
use crate::facade::BasicBoard;
use crate::items::Item;
use crate::optimize::trace_shover::{self, ShoveDepths, ShoveTarget};
use crate::searchtree::shape_trace_entries::ShapeTraceEntries;
use crate::structure::{ShapeAndEntrySide, ShapeEntrySide};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckDrillResult {
    Drillable,
    DrillableWithAttachSmd,
    NotDrillable,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PadOptions<'a> {
    pub copper_sharing_allowed: bool,
    pub ignore_items: Option<&'a [i32]>,
    pub check_only_front: bool,
    pub hole_only: bool,
    pub exact_pad_shape: Option<&'a Shape>,
}

fn calc_check_shape_for_from_side(shape_center: &Point, border_line: &Line) -> Option<TileShape> {
    let offset_projection = shape_center.to_float().projection_approx(border_line);
    let current_direction = border_line.direction();
    let lines = [
        Line::with_direction(shape_center, &current_direction).ok()?,
        Line::with_direction(shape_center, &current_direction.turn_45_degree(2)).ok()?,
        Line::with_direction(&Point::Int(offset_projection.round()), &current_direction).ok()?,
    ];

    Polyline::from_lines(lines.to_vec()).offset_shape(1, 0)
}

pub fn in_front_of_pad(
    line: &Line,
    pad_shape: &TileShape,
    from_side: i32,
    width: i32,
    with_sides: bool,
) -> bool {
    if !pad_shape.is_int_octagon() {
        return true;
    }

    let Some(pad) = pad_shape.bounding_octagon() else {
        return true;
    };
    let (a, b) = (line.a, line.b);
    let w = f64::from(width);
    let diag_width = w * 2f64.sqrt();
    let min_y = f64::from(a.y.min(b.y));
    let max_y = f64::from(a.y.max(b.y));
    let min_x = f64::from(a.x.min(b.x));
    let max_x = f64::from(a.x.max(b.x));
    let min_diff = f64::from((a.x - a.y).min(b.x - b.y));
    let max_diff = f64::from((a.x - a.y).max(b.x - b.y));
    let min_sum = f64::from((a.x + a.y).min(b.x + b.y));
    let max_sum = f64::from((a.x + a.y).max(b.x + b.y));
    let top = f64::from(pad.uy) + w;
    let bottom = f64::from(pad.ly) - w;
    let left = f64::from(pad.lx) - w;
    let right = f64::from(pad.rx) + w;
    let upper_left = f64::from(pad.ulx) - diag_width;
    let lower_right = f64::from(pad.lrx) + diag_width;
    let lower_left = f64::from(pad.llx) - diag_width;
    let upper_right = f64::from(pad.urx) + diag_width;

    let (front, sides) = match from_side {
        0 => (
            min_y >= top || max_diff <= upper_left || min_sum >= upper_right,
            max_x <= left && min_diff <= upper_left || min_x >= right && min_sum >= upper_right,
        ),
        1 => (
            min_y >= top || max_diff <= upper_left || max_x <= left,
            min_x <= left && max_sum <= lower_left || max_y >= top && min_sum >= upper_right,
        ),
        2 => (
            max_x <= left || max_diff <= upper_left || max_sum <= lower_left,
            max_y <= bottom && min_sum <= lower_left || min_y >= top && min_diff <= upper_left,
        ),
        3 => (
            max_x <= left || max_y <= bottom || max_sum <= lower_left,
            min_y <= bottom && min_diff >= lower_right || min_x <= left && max_diff <= upper_left,
        ),
        4 => (
            max_y <= bottom || max_sum <= lower_left || min_diff >= lower_right,
            min_x >= right && max_diff >= lower_right || max_x <= left && min_sum <= lower_left,
        ),
        5 => (
            max_y <= bottom || min_x >= right || min_diff >= lower_right,
            max_x >= right && min_sum >= upper_right || min_y <= bottom && max_sum <= lower_left,
        ),
        6 => (
            min_x >= right || min_sum >= upper_right || min_diff >= lower_right,
            max_y <= bottom && max_diff >= lower_right || min_y >= top && max_sum >= upper_right,
        ),
        7 => (
            min_y >= top || min_sum >= upper_right || min_x >= right,
            max_y >= top && max_diff <= upper_left || max_x >= right && min_diff >= lower_right,
        ),
        _ => (true, false),
    };

    front || (with_sides && sides)
}

fn pad_obstacles(
    board: &BasicBoard,
    pad_shape: &TileShape,
    target: ShoveTarget,
    options: PadOptions,
) -> Vec<Arc<Item>> {
    let mut obstacles = board.overlapping_items_with_clearance_exact(
        pad_shape,
        target.layer,
        &[],
        target.clearance_class,
        options.exact_pad_shape,
    );

    if let Some(ignore) = options.ignore_items {
        obstacles.retain(|_, item| !ignore.contains(&item.id));
    }

    obstacles.into_values().collect()
}

pub fn check_forced_pad(
    board: &mut BasicBoard,
    pad_shape: &TileShape,
    from_side: Option<ShapeEntrySide>,
    target: ShoveTarget,
    options: PadOptions,
    depths: ShoveDepths,
    time_limit: Option<&dyn TimeBudget>,
) -> CheckDrillResult {
    if !pad_shape.is_contained_in(&board.bounding_box) {
        board.set_shove_failing_obstacle(board.outline().cloned());
        return CheckDrillResult::NotDrillable;
    }

    let mut shape_entries = ShapeTraceEntries::new(
        pad_shape.clone(),
        target.layer,
        target.net_numbers,
        target.clearance_class,
        from_side,
    );
    let obstacles = pad_obstacles(board, pad_shape, target, options);

    if !shape_entries.store_items(
        board,
        &obstacles,
        true,
        options.copper_sharing_allowed,
        options.hole_only,
    ) {
        board.set_shove_failing_obstacle(shape_entries.found_obstacle().cloned());
        return CheckDrillResult::NotDrillable;
    }

    for current_shove_via in shape_entries.shove_via_list.clone() {
        if depths.max_via_recursion_depth <= 0 {
            board.set_shove_failing_obstacle(Some(current_shove_via));
            return CheckDrillResult::NotDrillable;
        }

        let new_via_center = drill_item_mover::try_shove_via_points(
            board,
            pad_shape,
            target.layer,
            &current_shove_via,
            target.clearance_class,
            false,
        );

        let Some(first_center) = new_via_center.first() else {
            board.set_shove_failing_obstacle(Some(current_shove_via));
            return CheckDrillResult::NotDrillable;
        };

        let via_center = current_shove_via.drill_center(board).expect("via center");
        let mut check_ignore_items = Vec::new();

        if !drill_item_mover::check(
            board,
            &current_shove_via,
            first_center.difference_by(via_center),
            ShoveDepths::new(
                depths.max_recursion_depth,
                depths.max_via_recursion_depth - 1,
            ),
            &mut check_ignore_items,
            time_limit,
        ) {
            return CheckDrillResult::NotDrillable;
        }
    }

    let result = if options.copper_sharing_allowed && obstacles.iter().any(|o| o.is_pin()) {
        CheckDrillResult::DrillableWithAttachSmd
    } else {
        CheckDrillResult::Drillable
    };

    if shape_entries.substitute_trace_count() == 0 {
        return result;
    }

    if depths.max_recursion_depth <= 0 || shape_entries.stack_depth() > 1 {
        board.set_shove_failing_obstacle(shape_entries.found_obstacle().cloned());
        return CheckDrillResult::NotDrillable;
    }

    let is_orthogonal_mode = matches!(pad_shape, TileShape::Box(_));
    let from_side_no = from_side.map_or(-1, |s| s.no);

    while let Some(substitute) = shape_entries.next_substitute_trace_piece(board) {
        let substitute_trace = substitute.trace().expect("trace item");
        let substitute_nets = substitute.net_numbers.clone();

        for i in 0..substitute_trace.tile_shape_count() {
            let current_line = substitute_trace.polyline.lines[i + 1];
            let current_direction = current_line.direction();
            let is_in_front = !options.check_only_front
                || in_front_of_pad(
                    &current_line,
                    pad_shape,
                    from_side_no,
                    substitute_trace.half_width,
                    true,
                );

            if !is_in_front {
                continue;
            }

            let current = ShapeAndEntrySide::new(board, &substitute, i, is_orthogonal_mode, true);

            if !trace_shover::check(
                board,
                &current.shape,
                current.from_side,
                Some(&current_direction),
                ShoveTarget {
                    layer: target.layer,
                    net_numbers: &substitute_nets,
                    clearance_class: substitute.clearance_class as i32,
                },
                ShoveDepths::new(
                    depths.max_recursion_depth - 1,
                    depths.max_via_recursion_depth,
                ),
                time_limit,
            ) {
                return CheckDrillResult::NotDrillable;
            }
        }
    }

    result
}

pub fn forced_pad(
    board: &mut BasicBoard,
    pad_shape: &TileShape,
    from_side: Option<ShapeEntrySide>,
    target: ShoveTarget,
    options: PadOptions,
    depths: ShoveDepths,
) -> bool {
    if pad_shape.is_empty() {
        return true;
    }

    if !pad_shape.is_contained_in(&board.bounding_box) {
        board.set_shove_failing_obstacle(board.outline().cloned());
        return false;
    }

    if !drill_item_mover::shove_vias(
        board,
        pad_shape,
        from_side,
        target,
        options.ignore_items,
        depths,
        false,
        options.exact_pad_shape,
    ) {
        return false;
    }

    let mut shape_entries = ShapeTraceEntries::new(
        pad_shape.clone(),
        target.layer,
        target.net_numbers,
        target.clearance_class,
        from_side,
    );
    let obstacles = pad_obstacles(board, pad_shape, target, options);
    let obstacles_shovable = shape_entries.store_items(
        board,
        &obstacles,
        true,
        options.copper_sharing_allowed,
        options.hole_only,
    ) && shape_entries.shove_via_list.is_empty();

    if !obstacles_shovable {
        board.set_shove_failing_obstacle(shape_entries.found_obstacle().cloned());
        return false;
    }

    if shape_entries.substitute_trace_count() == 0 {
        return true;
    }

    if depths.max_recursion_depth <= 0 {
        board.set_shove_failing_obstacle(shape_entries.found_obstacle().cloned());
        return false;
    }

    let tails_exist_before = board.contains_trace_tails(&obstacles, target.net_numbers);
    shape_entries.cutout_traces(board, &obstacles);
    let is_orthogonal_mode = matches!(pad_shape, TileShape::Box(_));

    while let Some(substitute) = shape_entries.next_substitute_trace_piece(board) {
        if substitute
            .trace()
            .is_some_and(|t| t.first_corner() == t.last_corner())
        {
            continue;
        }

        if !trace_shover::insert_substitute_trace(
            board,
            substitute,
            target.layer,
            options.ignore_items,
            ShoveDepths::new(
                depths.max_recursion_depth - 1,
                depths.max_via_recursion_depth,
            ),
            is_orthogonal_mode,
            tails_exist_before,
            true,
        ) {
            return false;
        }
    }

    true
}

pub fn calc_from_side(
    board: &BasicBoard,
    shape: &TileShape,
    shape_center: &Point,
    layer: i32,
    offset: i32,
    clearance_class: i32,
) -> ShapeEntrySide {
    let offset_shape = shape.offset(f64::from(offset));

    for check_class in [clearance_class, 0] {
        for i in 0..offset_shape.border_line_count() {
            let Some(check_shape) =
                calc_check_shape_for_from_side(shape_center, &offset_shape.border_line(i))
            else {
                continue;
            };

            if board.check_trace_shape(&check_shape, layer, &[], check_class, None) {
                return ShapeEntrySide {
                    no: i as i32,
                    border_intersection: None,
                };
            }
        }
    }

    ShapeEntrySide::NOT_CALCULATED
}
