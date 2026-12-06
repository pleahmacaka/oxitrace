// ported from: board/optimize/ViaOptimizer.java

use std::collections::HashMap;
use std::sync::Arc;

use oxitrace_geometry::{FloatLine, FloatPoint, IntPoint, Point, Side, Vector};

use crate::actions::drill_item_mover;
use crate::facade::{BasicBoard, TraceSegmentCheck};
use crate::items::Item;
use crate::optimize::trace_shover::ShoveDepths;
use crate::optimize::{ExpansionCostFactor, TightenerOptions, TraceTightener};
use crate::structure::AngleRestriction;

const RETURNS_FOR_CYCLE: i32 = 2;

#[derive(Debug, Default)]
struct Track {
    locations: Vec<FloatPoint>,
    returns: i32,
}

impl Track {
    fn is_return(&self, from: FloatPoint, to: FloatPoint, accuracy: i32) -> bool {
        let accuracy = f64::from(accuracy);

        if to.distance(from) <= accuracy {
            return false;
        }

        self.locations
            .iter()
            .any(|l| l.distance(to) <= accuracy && l.distance(from) > accuracy)
    }
}

#[derive(Debug, Default)]
pub struct ViaMoveHistory {
    tracks: HashMap<i32, Track>,
}

impl ViaMoveHistory {
    fn allows_move(&self, via_id: i32, from: &Point, to: &Point, accuracy: i32) -> bool {
        match self.tracks.get(&via_id) {
            Some(track) if track.returns + 1 >= RETURNS_FOR_CYCLE => {
                !track.is_return(from.to_float(), to.to_float(), accuracy)
            }
            _ => true,
        }
    }

    fn record_move(&mut self, via_id: i32, from: &Point, to: &Point, accuracy: i32) {
        let track = self.tracks.entry(via_id).or_default();
        let from_point = from.to_float();
        let to_point = to.to_float();

        if track.locations.is_empty() {
            track.locations.push(from_point);
        }

        if track.is_return(from_point, to_point, accuracy) {
            track.returns += 1;
        }

        track.locations.push(to_point);
    }
}

#[derive(Clone, Copy, Debug)]
struct TraceEnd {
    half_width: i32,
    clearance_class: i32,
    layer: i32,
    costs: ExpansionCostFactor,
}

fn is_within_tolerance(p1: &Point, p2: &Point, tolerance: i32) -> bool {
    let fp1 = p1.to_float();
    let fp2 = p2.to_float();

    (fp1.x - fp2.x).abs() + (fp1.y - fp2.y).abs() <= f64::from(tolerance)
}

fn is_unfractured_plane(board: &BasicBoard, item: &Item) -> bool {
    item.is_conduction_area() && !item.is_fractured(board)
}

fn via_center(board: &BasicBoard, via: &Item) -> Option<Point> {
    via.drill_center(board).map(Point::Int)
}

fn check_move(board: &mut BasicBoard, via: &Arc<Item>, delta: Vector) -> bool {
    let Vector::Int(delta) = delta else {
        return false;
    };
    let mut ignore_items = Vec::new();

    drill_item_mover::check(
        board,
        via,
        delta,
        ShoveDepths::new(0, 0),
        &mut ignore_items,
        None,
    )
}

fn insert_move(board: &mut BasicBoard, via: &Arc<Item>, delta: Vector) -> bool {
    let Vector::Int(delta) = delta else {
        return false;
    };

    drill_item_mover::insert(board, via, delta, ShoveDepths::new(9, 9), None)
}

fn pull_tight_traces_at(board: &mut BasicBoard, location: &Point, layer: i32, accuracy: i32) {
    let picked: Vec<Arc<Item>> = board
        .pick_items(location, layer)
        .into_values()
        .filter(|i| i.trace().is_some())
        .collect();

    for item in picked {
        let mut tightener = TraceTightener::new(
            board.rules.trace_angle_restriction(),
            TightenerOptions {
                only_net_no_arr: &item.net_numbers,
                min_translate_dist: accuracy,
                time_limit: -1,
                keep_point_layer: -1,
                ..TightenerOptions::default()
            },
        );
        board.pull_tight_trace(item.id, &mut tightener);
    }
}

fn segment_check(net_numbers: &[i32], end: TraceEnd) -> TraceSegmentCheck<'_> {
    TraceSegmentCheck {
        layer: end.layer,
        net_numbers,
        trace_half_width: end.half_width,
        clearance_class: end.clearance_class,
        only_not_shovable_obstacles: false,
    }
}

pub fn opt_via_location(
    board: &mut BasicBoard,
    via_id: i32,
    trace_costs: Option<&[ExpansionCostFactor]>,
    trace_pull_tight_accuracy: i32,
    max_recursion_depth: i32,
    history: &mut ViaMoveHistory,
) -> bool {
    let Some(via) = board.item(via_id).cloned() else {
        return false;
    };

    if via.is_shove_fixed() || max_recursion_depth <= 0 {
        return false;
    }

    let contacts: Vec<Arc<Item>> = via.normal_contacts(board).into_values().collect();
    let mut is_plane_or_fanout_via = contacts.len() == 1;
    let mut traces: Vec<Arc<Item>> = Vec::new();

    if !is_plane_or_fanout_via {
        if contacts.len() != 2 {
            return false;
        }

        for contact in &contacts {
            if contact.is_shove_fixed() || contact.trace().is_none() {
                if is_unfractured_plane(board, contact) {
                    is_plane_or_fanout_via = true;
                } else {
                    return false;
                }
            } else {
                traces.push(Arc::clone(contact));
            }
        }
    }

    if is_plane_or_fanout_via {
        return opt_plane_or_fanout_via(
            board,
            &via,
            trace_pull_tight_accuracy,
            max_recursion_depth,
        );
    }

    let [first_trace, second_trace] = [&traces[0], &traces[1]];
    let first = first_trace.trace().expect("trace item");
    let second = second_trace.trace().expect("trace item");
    let Some(center) = via_center(board, &via) else {
        return false;
    };
    let tolerance = (via.drill_min_width(board) / 2.0) as i32 + 1;
    let from_corner = |t: &crate::trace::PolylineTrace| {
        if is_within_tolerance(&t.first_corner(), &center, tolerance) {
            Some(t.polyline.corner(1))
        } else if is_within_tolerance(&t.last_corner(), &center, tolerance) {
            Some(t.polyline.corner(t.polyline.corner_count() - 2))
        } else {
            None
        }
    };
    let (Some(first_from_corner), Some(second_from_corner)) =
        (from_corner(first), from_corner(second))
    else {
        return false;
    };
    let default_costs = ExpansionCostFactor::new(1.0, 1.0);
    let (first_costs, second_costs) = match trace_costs {
        Some(costs) => (costs[first.layer as usize], costs[second.layer as usize]),
        None => (default_costs, default_costs),
    };
    let first_end = TraceEnd {
        half_width: first.half_width,
        clearance_class: first_trace.clearance_class as i32,
        layer: first.layer,
        costs: first_costs,
    };
    let second_end = TraceEnd {
        half_width: second.half_width,
        clearance_class: second_trace.clearance_class as i32,
        layer: second.layer,
        costs: second_costs,
    };
    let Some(new_location) = reposition_via_between(
        board,
        &via,
        (first_end, &first_from_corner),
        (second_end, &second_from_corner),
    ) else {
        return false;
    };

    if new_location == center
        || !history.allows_move(via.id, &center, &new_location, trace_pull_tight_accuracy)
    {
        return false;
    }

    if !insert_move(board, &via, new_location.difference_by(&center)) {
        return false;
    }

    history.record_move(via.id, &center, &new_location, trace_pull_tight_accuracy);
    pull_tight_traces_at(board, &new_location, first.layer, trace_pull_tight_accuracy);
    pull_tight_traces_at(
        board,
        &new_location,
        second.layer,
        trace_pull_tight_accuracy,
    );

    let next_via = board
        .pick_items(&new_location, first.layer)
        .into_values()
        .find(|i| i.is_via());

    if let Some(next_via) = next_via {
        opt_via_location(
            board,
            next_via.id,
            trace_costs,
            trace_pull_tight_accuracy,
            max_recursion_depth - 1,
            history,
        );
    }

    true
}

fn opt_plane_or_fanout_via(
    board: &mut BasicBoard,
    via: &Arc<Item>,
    trace_pull_tight_accuracy: i32,
    max_recursion_depth: i32,
) -> bool {
    if max_recursion_depth <= 0 {
        return false;
    }

    let contacts = via.normal_contacts(board);

    if contacts.is_empty() {
        return false;
    }

    let mut contact_plane: Option<Arc<Item>> = None;
    let mut contact_trace: Option<Arc<Item>> = None;

    for contact in contacts.values() {
        if is_unfractured_plane(board, contact) {
            if contact_plane.is_some() {
                return false;
            }

            contact_plane = Some(Arc::clone(contact));
        } else if contact.trace().is_some() {
            if contact.is_shove_fixed() || contact_trace.is_some() {
                return false;
            }

            contact_trace = Some(Arc::clone(contact));
        } else {
            return false;
        }
    }

    let Some(contact_trace) = contact_trace else {
        return false;
    };
    let trace = contact_trace.trace().expect("trace item");
    let Some(center) = via_center(board, via) else {
        return false;
    };
    let tolerance = (via.drill_min_width(board) / 2.0) as i32 + 1;
    let at_first_corner = if is_within_tolerance(&trace.first_corner(), &center, tolerance) {
        true
    } else if is_within_tolerance(&trace.last_corner(), &center, tolerance) {
        false
    } else {
        return false;
    };
    let trace_polyline = &trace.polyline;
    let check_corner = if at_first_corner {
        trace_polyline.corner(1)
    } else {
        trace_polyline.corner(trace_polyline.corner_count() - 2)
    };
    let rounded_check_corner = check_corner.to_float().round();
    let end = TraceEnd {
        half_width: trace.half_width,
        clearance_class: contact_trace.clearance_class as i32,
        layer: trace.layer,
        costs: ExpansionCostFactor::new(1.0, 1.0),
    };
    let mut new_via_location = reposition_via(board, via, rounded_check_corner, end);

    if new_via_location.is_none() && trace_polyline.corner_count() >= 3 {
        let prev_corner = if at_first_corner {
            trace_polyline.corner(2)
        } else {
            trace_polyline.corner(trace_polyline.corner_count() - 3)
        };
        let float_check_corner = check_corner.to_float();
        let float_via_center = center.to_float();
        let float_prev_corner = prev_corner.to_float();

        if float_check_corner.scalar_product(float_via_center, float_prev_corner) != 0.0 {
            let current_line = FloatLine::new(float_check_corner, float_prev_corner);
            let projection = Point::Int(
                current_line
                    .perpendicular_projection(float_via_center)
                    .round(),
            );
            let diff_vector = projection.difference_by(&center);
            let projection_ok = !(projection == center
                || (board.rules.trace_angle_restriction() == AngleRestriction::NinetyDegree
                    && !diff_vector.is_orthogonal())
                || (board.rules.trace_angle_restriction() == AngleRestriction::FortyfiveDegree
                    && !diff_vector.is_multiple_of_45_degree()));

            if projection_ok && check_move(board, via, diff_vector.clone()) {
                let ok_length = board.check_trace_segment_points(
                    &center,
                    &projection,
                    segment_check(&via.net_numbers, end),
                );

                if ok_length >= f64::from(i32::MAX) {
                    new_via_location = Some(projection);
                }
            }
        }
    }

    let Some(new_via_location) = new_via_location.filter(|l| *l != center) else {
        return false;
    };

    if let Some(plane) = &contact_plane {
        let plane_layer = plane.obstacle_area().map_or(0, |a| a.layer);
        let contact_ok = board
            .pick_items(&new_via_location, plane_layer)
            .values()
            .any(|i| i.is_conduction_area() && i.id == plane.id);

        if !contact_ok {
            return false;
        }
    }

    if !insert_move(board, via, new_via_location.difference_by(&center)) {
        return false;
    }

    pull_tight_traces_at(
        board,
        &new_via_location,
        trace.layer,
        trace_pull_tight_accuracy,
    );

    if new_via_location == check_corner
        && let Some(moved_via) = board.item(via.id).cloned()
    {
        opt_plane_or_fanout_via(
            board,
            &moved_via,
            trace_pull_tight_accuracy,
            max_recursion_depth - 1,
        );
    }

    true
}

fn reposition_via(
    board: &mut BasicBoard,
    via: &Arc<Item>,
    to_location: IntPoint,
    end: TraceEnd,
) -> Option<Point> {
    let from_location = via_center(board, via)?;
    let to = Point::Int(to_location);

    if from_location == to {
        return None;
    }

    let mut ok_length =
        board.check_trace_segment_points(&from_location, &to, segment_check(&via.net_numbers, end));

    if ok_length <= 0.0 {
        return None;
    }

    let float_from_location = from_location.to_float();
    let float_to_location = to.to_float();
    let new_float_to_location = if ok_length >= f64::from(i32::MAX) {
        float_to_location
    } else {
        float_from_location.change_length(float_to_location, ok_length)
    };
    let new_to_location = Point::Int(new_float_to_location.round());

    if new_to_location == from_location {
        return None;
    }

    if check_move(board, via, new_to_location.difference_by(&from_location)) {
        return Some(new_to_location);
    }

    let min_length = 0.3 * f64::from(end.half_width) + 1.0;
    ok_length = ok_length.min(float_from_location.distance(float_to_location));
    let mut current_length = ok_length / 2.0;
    ok_length = 0.0;
    let mut result = None;

    while current_length >= min_length {
        let check_point = Point::Int(
            float_from_location
                .change_length(float_to_location, ok_length + current_length)
                .round(),
        );

        if check_move(board, via, check_point.difference_by(&from_location)) {
            ok_length += current_length;
            result = Some(check_point);
        }

        current_length /= 2.0;
    }

    result
}

fn reposition_via_connecting(
    board: &mut BasicBoard,
    via: &Arc<Item>,
    to_location: IntPoint,
    to_end: TraceEnd,
    connect_location: IntPoint,
    connect_end: TraceEnd,
) -> bool {
    let Some(from_location) = via_center(board, via) else {
        return false;
    };
    let to = Point::Int(to_location);

    if from_location == to {
        return false;
    }

    let delta = to.difference_by(&from_location);

    if board.rules.trace_angle_restriction() == AngleRestriction::None
        && delta.length_approx() <= 1.5
    {
        return false;
    }

    let net_numbers = via.net_numbers.clone();

    if board.check_trace_segment_points(&from_location, &to, segment_check(&net_numbers, to_end))
        < f64::from(i32::MAX)
    {
        return false;
    }

    if board.check_trace_segment_points(
        &to,
        &Point::Int(connect_location),
        segment_check(&net_numbers, connect_end),
    ) < f64::from(i32::MAX)
    {
        return false;
    }

    check_move(board, via, delta)
}

fn reposition_via_between(
    board: &mut BasicBoard,
    via: &Arc<Item>,
    first: (TraceEnd, &Point),
    second: (TraceEnd, &Point),
) -> Option<Point> {
    let (first_end, first_from_corner) = first;
    let (second_end, second_from_corner) = second;
    let via_location = via_center(board, via)?;
    let first_delta = first_from_corner.difference_by(&via_location);
    let second_delta = second_from_corner.difference_by(&via_location);
    let scalar_product = first_delta.scalar_product(&second_delta);
    let float_via_location = via_location.to_float();
    let float_first = first_from_corner.to_float();
    let float_second = second_from_corner.to_float();
    let first_distance = float_via_location.distance(float_first);
    let second_distance = float_via_location.distance(float_second);
    let rounded_first = float_first.round();
    let rounded_second = float_second.round();
    let weighted = |from: FloatPoint, to: FloatPoint, costs: ExpansionCostFactor| {
        from.weighted_distance(to, costs.horizontal, costs.vertical)
    };

    if via_location.side_of(first_from_corner, second_from_corner) == Side::Collinear
        && scalar_product > 0.0
    {
        if second_distance < first_distance {
            return reposition_via(board, via, rounded_second, first_end);
        }

        return reposition_via(board, via, rounded_first, second_end);
    }

    if weighted(float_via_location, float_first, first_end.costs)
        > weighted(float_via_location, float_first, second_end.costs)
        && let Some(result) = reposition_via(board, via, rounded_first, second_end)
    {
        return Some(result);
    }

    if weighted(float_via_location, float_second, second_end.costs)
        > weighted(float_via_location, float_second, first_end.costs)
        && let Some(result) = reposition_via(board, via, rounded_second, first_end)
    {
        return Some(result);
    }

    if scalar_product > 0.0
        && board.rules.trace_angle_restriction() != AngleRestriction::NinetyDegree
    {
        let (to_point1, float_to_point1, to_point2, float_to_point2) = if first_distance
            < second_distance
        {
            let float_to_point2 = float_via_location.change_length(float_second, first_distance);

            (
                rounded_first,
                float_first,
                float_to_point2.round(),
                float_to_point2,
            )
        } else {
            let float_to_point1 = float_via_location.change_length(float_first, second_distance);

            (
                float_to_point1.round(),
                float_to_point1,
                rounded_second,
                float_second,
            )
        };
        let result = if weighted(float_to_point1, float_to_point2, first_end.costs)
            > weighted(float_to_point1, float_to_point2, second_end.costs)
        {
            reposition_via(board, via, to_point1, second_end)
                .or_else(|| reposition_via(board, via, to_point2, first_end))
        } else {
            reposition_via(board, via, to_point2, first_end)
                .or_else(|| reposition_via(board, via, to_point1, second_end))
        };

        if result.is_some() {
            return result;
        }
    }

    let corner_moves = [
        (
            &first_delta,
            float_first,
            rounded_first,
            first_end,
            second_end,
        ),
        (
            &second_delta,
            float_second,
            rounded_second,
            second_end,
            first_end,
        ),
    ];

    for (delta, float_from_corner, rounded_from_corner, own_end, other_end) in corner_moves {
        if delta.is_orthogonal() {
            continue;
        }

        let weighted_1 = weighted(float_via_location, float_from_corner, own_end.costs);

        for float_check_location in [
            FloatPoint::new(float_via_location.x, float_from_corner.y),
            FloatPoint::new(float_from_corner.x, float_via_location.y),
        ] {
            let weighted_2 = weighted(float_via_location, float_check_location, other_end.costs);
            let weighted_3 = weighted(float_check_location, float_from_corner, own_end.costs);

            if weighted_1 > weighted_2 + weighted_3 {
                let check_location = float_check_location.round();

                if reposition_via_connecting(
                    board,
                    via,
                    check_location,
                    other_end,
                    rounded_from_corner,
                    own_end,
                ) {
                    return Some(Point::Int(check_location));
                }
            }
        }
    }

    None
}
