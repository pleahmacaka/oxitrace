// ported from: board/optimize/StepSlider.java

use std::collections::HashMap;
use std::sync::Arc;

use oxitrace_board::drc::all_clearance_violations;
use oxitrace_board::facade::{BasicBoard, ForcedTraceRequest};
use oxitrace_board::items::{Item, ItemSet};
use oxitrace_board::optimize::trace_shover::ShoveDepths;
use oxitrace_board::rules::BoardRules;
use oxitrace_geometry::{IntPoint, IntVector, Point, Polyline, Side};

use crate::net_incompletes::incomplete_count;

const MAX_STEP_LENGTH_IN_PITCHES: i32 = 4;
const MAX_SLIDE_SEGMENTS: i32 = 16;
const BEND_WEIGHT_IN_HALF_PITCHES: f64 = 0.5;
const MAX_PASSES: i32 = 10;
const MAX_SHOVE_RECURSION_DEPTH: i32 = 0;

#[derive(Clone, Copy, Debug, Default)]
pub struct StepSlideResult {
    pub passes: i32,
    pub tried_moves: i32,
    pub accepted_moves: i32,
}

#[derive(Clone, Copy)]
struct Cost {
    length: f64,
    bends: i32,
    vias: i32,
}

pub fn clear_transient_autoroute_state(board: &mut BasicBoard) {
    board.changed_area = None;
    board.shove_failing_obstacle = None;
    board.shove_failing_layer = -1;
}

pub fn slide_steps(board: &mut BasicBoard, pull_tight_accuracy: i32) -> StepSlideResult {
    let zones: Vec<Arc<Item>> = board.conduction_areas();
    let violations_allowed = all_clearance_violations(board).len();
    let mut result = StepSlideResult::default();

    while violations_allowed == 0 && result.passes < MAX_PASSES {
        result.passes += 1;
        let mut accepted_in_this_pass = 0;
        let mut trace_ids: Vec<i32> = board
            .traces()
            .iter()
            .filter(|t| t.trace().is_some())
            .map(|t| t.id)
            .collect();
        trace_ids.sort_unstable();

        for trace_id in trace_ids {
            let Some(trace) = trace_by_id(board, trace_id) else {
                continue;
            };

            if trace.is_shove_fixed() || trace.is_user_fixed() {
                continue;
            }

            let moves = moves(board, &trace);

            if moves.is_empty() {
                continue;
            }

            let half_pitch = half_pitch(board, &trace);
            let before = cost(board);
            let traces_before = trace_signatures(board, &zones);
            let incomplete_before = incomplete_count(board);
            let bend_weight = BEND_WEIGHT_IN_HALF_PITCHES * f64::from(half_pitch);
            let tolerance = 1e-6 * before.length.max(1.0);
            let mut best_move: Option<&Vec<Point>> = None;
            let mut best_score = before.length + bend_weight * f64::from(before.bends);

            for candidate in &moves {
                result.tried_moves += 1;
                board.generate_snapshot();

                if insert(board, trace_id, candidate, pull_tight_accuracy)
                    && !changed_trace_enters_zone(board, &zones, &traces_before)
                {
                    let after = cost(board);
                    let not_worse = after.vias <= before.vias
                        && after.bends <= before.bends
                        && after.length <= before.length + tolerance
                        && incomplete_count(board) <= incomplete_before;
                    let better =
                        after.bends < before.bends || after.length < before.length - tolerance;
                    let score = after.length + bend_weight * f64::from(after.bends);

                    if not_worse && better && score < best_score - tolerance {
                        best_score = score;
                        best_move = Some(candidate);
                    }
                }

                board.undo(None);
                clear_transient_autoroute_state(board);
            }

            let Some(best_move) = best_move else {
                continue;
            };

            board.generate_snapshot();

            if insert(board, trace_id, best_move, pull_tight_accuracy)
                && !changed_trace_enters_zone(board, &zones, &traces_before)
                && incomplete_count(board) <= incomplete_before
                && all_clearance_violations(board).len() <= violations_allowed
            {
                board.pop_snapshot();
                clear_transient_autoroute_state(board);
                result.accepted_moves += 1;
                accepted_in_this_pass += 1;
            } else {
                board.undo(None);
                clear_transient_autoroute_state(board);
            }
        }

        if accepted_in_this_pass == 0 {
            break;
        }
    }

    result
}

fn int_corners(trace: &Item) -> Option<Vec<IntPoint>> {
    let polyline = &trace.trace()?.polyline;

    (0..polyline.corner_count())
        .map(|i| match polyline.corner(i) {
            Point::Int(p) => Some(p),
            Point::Rational(_) => None,
        })
        .collect()
}

fn moves(board: &BasicBoard, trace: &Item) -> Vec<Vec<Point>> {
    let mut result = Vec::new();
    let Some(corners) = int_corners(trace) else {
        return result;
    };
    let corner_count = corners.len();

    if corner_count < 4 {
        return result;
    }

    let points: Vec<Point> = corners.iter().map(|&c| Point::Int(c)).collect();
    let max_step_length = 2.0 * f64::from(MAX_STEP_LENGTH_IN_PITCHES * half_pitch(board, trace));
    let steps = step_count(&points);

    for k in 1..corner_count - 2 {
        if !is_step(&points, k)
            || corners[k].to_float().distance(corners[k + 1].to_float()) > max_step_length
        {
            continue;
        }

        let step = corners[k + 1].difference_by(corners[k]);

        for m in 1..=MAX_SLIDE_SEGMENTS {
            let m = m as usize;

            if k + m + 1 < corner_count {
                add_if_promising(
                    &mut result,
                    slide(&corners, k, m as i32 + 1, step),
                    corner_count,
                    steps,
                );
            }

            if k >= m {
                add_if_promising(
                    &mut result,
                    slide(&corners, k, -(m as i32), step),
                    corner_count,
                    steps,
                );
            }
        }
    }

    result
}

fn add_if_promising(
    result: &mut Vec<Vec<Point>>,
    moved: Vec<Point>,
    corner_count: usize,
    steps: usize,
) {
    if moved.len() < 2 || moved.len() > corner_count {
        return;
    }

    if moved.len() == corner_count && step_count(&moved) >= steps {
        return;
    }

    result.push(moved);
}

fn slide(corners: &[IntPoint], k: usize, shift: i32, step: IntVector) -> Vec<Point> {
    let k = k as i32;
    let (kept_before, from, to, kept_after, translation) = if shift > 0 {
        (
            k,
            k + 2,
            k + shift,
            k + shift,
            IntVector::new(-step.x, -step.y),
        )
    } else {
        (k + shift, k + shift, k - 1, k + 1, step)
    };
    let mut moved = Vec::with_capacity(corners.len() + 1);

    for i in 0..=kept_before {
        moved.push(Point::Int(corners[i as usize]));
    }

    for i in from..=to {
        moved.push(Point::Int(corners[i as usize].translate_by(translation)));
    }

    for corner in &corners[kept_after as usize..] {
        moved.push(Point::Int(*corner));
    }

    without_collinear_corners(moved)
}

fn without_collinear_corners(corners: Vec<Point>) -> Vec<Point> {
    let mut result: Vec<Point> = Vec::with_capacity(corners.len());

    for corner in corners {
        if result.last() == Some(&corner) {
            continue;
        }

        while result.len() >= 2
            && corner.side_of(&result[result.len() - 2], &result[result.len() - 1])
                == Side::Collinear
        {
            result.pop();
        }

        result.push(corner);
    }

    result
}

fn step_count(corners: &[Point]) -> usize {
    (1..corners.len().saturating_sub(2))
        .filter(|&k| is_step(corners, k))
        .count()
}

fn is_step(corners: &[Point], k: usize) -> bool {
    let (&Point::Int(a), &Point::Int(b), &Point::Int(c), &Point::Int(d)) = (
        &corners[k - 1],
        &corners[k],
        &corners[k + 1],
        &corners[k + 2],
    ) else {
        return false;
    };
    let ax = i64::from(b.x) - i64::from(a.x);
    let ay = i64::from(b.y) - i64::from(a.y);
    let sx = i64::from(c.x) - i64::from(b.x);
    let sy = i64::from(c.y) - i64::from(b.y);
    let bx = i64::from(d.x) - i64::from(c.x);
    let by = i64::from(d.y) - i64::from(c.y);

    ax * by - ay * bx == 0 && ax * bx + ay * by > 0 && ax * sy - ay * sx != 0
}

fn insert(
    board: &mut BasicBoard,
    trace_id: i32,
    corners: &[Point],
    pull_tight_accuracy: i32,
) -> bool {
    let Some(trace_item) = trace_by_id(board, trace_id) else {
        return false;
    };
    let Ok(polyline) = Polyline::from_corners(corners) else {
        return false;
    };

    if polyline.corner_count() < 2 {
        return false;
    }

    let Some(trace) = trace_item.trace() else {
        return false;
    };
    let half_width = trace.half_width;
    let layer = trace.layer;
    let clearance_class = trace_item.clearance_class as i32;
    let net_numbers = trace_item.net_numbers.clone();
    let mut removed = ItemSet::new();
    removed.insert(trace_item.key(), Arc::clone(&trace_item));

    if !board.remove_items(&removed) {
        return false;
    }

    let request = ForcedTraceRequest {
        half_width,
        layer,
        net_numbers: &net_numbers,
        clearance_class,
        depths: ShoveDepths {
            max_recursion_depth: MAX_SHOVE_RECURSION_DEPTH,
            max_via_recursion_depth: 0,
            max_spring_over_recursion_depth: MAX_SHOVE_RECURSION_DEPTH,
        },
        tidy_width: i32::MAX,
        pull_tight_accuracy,
        with_check: true,
    };
    let first = polyline.first_corner();
    let last = polyline.last_corner();

    board
        .insert_forced_trace_polyline(&polyline, request, None)
        .is_some_and(|end| end.point(&first, &last) == last)
}

fn trace_by_id(board: &BasicBoard, id: i32) -> Option<Arc<Item>> {
    board.item(id).filter(|i| i.trace().is_some()).cloned()
}

fn trace_enters_zone(board: &BasicBoard, zones: &[Arc<Item>], trace_item: &Item) -> bool {
    let Some(trace) = trace_item.trace() else {
        return false;
    };
    let trace_box = trace_item.bounding_box(board);

    for zone in zones {
        let Some(zone_area) = zone.obstacle_area() else {
            continue;
        };

        if zone_area.layer != trace.layer {
            continue;
        }

        let reach = trace.half_width
            + board.clearance_value(
                trace_item.clearance_class as i32,
                zone.clearance_class as i32,
                trace.layer,
            );
        let zone_box = zone.bounding_box(board);

        if trace_box.ur.x + reach < zone_box.ll.x
            || trace_box.ll.x - reach > zone_box.ur.x
            || trace_box.ur.y + reach < zone_box.ll.y
            || trace_box.ll.y - reach > zone_box.ur.y
        {
            continue;
        }

        let zone_tiles: Vec<_> = (0..zone.tile_shape_count(board))
            .filter_map(|j| zone.tile_shape(board, j))
            .collect();

        for trace_shape in trace.polyline.offset_shapes(reach) {
            if zone_tiles.iter().any(|z| trace_shape.intersects_tile(z)) {
                return true;
            }
        }
    }

    false
}

fn trace_signatures(board: &BasicBoard, zones: &[Arc<Item>]) -> HashMap<i32, i32> {
    if zones.is_empty() {
        return HashMap::new();
    }

    board
        .items()
        .filter(|i| i.trace().is_some())
        .map(|t| (t.id, signature(t)))
        .collect()
}

fn signature(trace_item: &Item) -> i32 {
    let Some(trace) = trace_item.trace() else {
        return 0;
    };
    let double_hash = |v: f64| {
        let bits = v.to_bits();

        (bits ^ (bits >> 32)) as i32
    };
    let mut result = trace.layer;

    for i in 0..trace.polyline.corner_count() {
        let corner = trace.polyline.corner(i).to_float();
        result = result.wrapping_mul(31).wrapping_add(double_hash(corner.x));
        result = result.wrapping_mul(31).wrapping_add(double_hash(corner.y));
    }

    result
}

fn changed_trace_enters_zone(
    board: &BasicBoard,
    zones: &[Arc<Item>],
    traces_before: &HashMap<i32, i32>,
) -> bool {
    if zones.is_empty() {
        return false;
    }

    board.items().filter(|i| i.trace().is_some()).any(|t| {
        traces_before.get(&t.id) != Some(&signature(t)) && trace_enters_zone(board, zones, t)
    })
}

fn half_pitch(board: &BasicBoard, trace_item: &Item) -> i32 {
    let Some(trace) = trace_item.trace() else {
        return 1;
    };
    let pitch = 2 * trace.half_width
        + board.clearance_value(
            trace_item.clearance_class as i32,
            BoardRules::default_clearance_class(),
            trace.layer,
        );

    (pitch / 2).max(1)
}

fn cost(board: &BasicBoard) -> Cost {
    let mut cost = Cost {
        length: 0.0,
        bends: 0,
        vias: 0,
    };

    for item in board.items() {
        if let Some(trace) = item.trace() {
            cost.length += trace.polyline.length_approx();
            cost.bends += (trace.polyline.corner_count() as i32 - 2).max(0);
        } else if item.is_via() {
            cost.vias += 1;
        }
    }

    cost
}
