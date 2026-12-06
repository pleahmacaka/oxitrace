// ported from: gui/interactive/Route.java, gui/interactive/RouteState.java, board/facade/RoutingBoardSearchFacade.java

use std::collections::BTreeSet;
use std::sync::Arc;

use oxitrace_geometry::{FloatPoint, IntOctagon, IntPoint, Point, Polyline};

use crate::datastructures::{TimeBudget, TimeLimit, WorkLimit};
use crate::facade::BasicBoard;
use crate::facade::routing_board::{ForcedTraceRequest, ForcedViaRequest, OptChangedAreaRequest};
use crate::items::{Item, ItemKind, ItemSet};
use crate::optimize::trace_shover::ShoveDepths;
use crate::structure::AngleRestriction;

const CHECK_FORCED_TRACE_TIME_LIMIT: i32 = 3000;
const PULL_TIGHT_TIME_LIMIT: i32 = 2000;

#[derive(Clone, Copy, Debug)]
pub struct RouteSettings {
    pub push_enabled: bool,
    pub trace_tidy_width: i32,
    pub pull_tight_accuracy: i32,
    pub stitch_mode: bool,
    pub neckdown: bool,
    pub via_snap_to_smd_center: bool,
}

impl Default for RouteSettings {
    fn default() -> RouteSettings {
        RouteSettings {
            push_enabled: true,
            trace_tidy_width: i32::MAX,
            pull_tight_accuracy: 500,
            stitch_mode: false,
            neckdown: true,
            via_snap_to_smd_center: true,
        }
    }
}

pub struct Route {
    pub net_numbers: Vec<i32>,
    start_item: Arc<Item>,
    target_set: BTreeSet<i32>,
    pen_half_width_arr: Vec<i32>,
    layer_active: Vec<bool>,
    clearance_class: i32,
    via_rule: Option<usize>,
    depths: ShoveDepths,
    trace_tidy_width: i32,
    pull_tight_accuracy: i32,
    is_stitch_mode: bool,
    with_neckdown: bool,
    via_snap_to_smd_center: bool,
    prev_corner: Point,
    layer: i32,
    target_points: Vec<(FloatPoint, Arc<Item>)>,
    target_traces_and_areas: Vec<Arc<Item>>,
    nearest_target_item: Option<Arc<Item>>,
    shove_failing_obstacle: Option<Arc<Item>>,
}

impl BasicBoard {
    pub fn pick_nearest_routing_item(
        &self,
        location: &Point,
        layer: i32,
        from_item: Option<&Arc<Item>>,
    ) -> Option<Arc<Item>> {
        let found = self.pick_items(location, layer);
        let pick_location = location.to_float();
        let mut min_dist = f64::from(i32::MAX);
        let mut nearest: Option<Arc<Item>> = None;
        let mut ignore_set: Option<ItemSet> = None;

        for item in found.values() {
            if !item.is_connectable() {
                continue;
            }

            let mut candidate_found = false;
            let mut current_distance = 0.0;

            match &item.kind {
                ItemKind::PolylineTrace(trace) => {
                    if layer < 0 || trace.layer == layer {
                        if nearest.as_ref().is_some_and(|n| n.is_drill_item()) {
                            continue;
                        }

                        current_distance = trace.polyline.distance(pick_location);

                        if current_distance < min_dist
                            && current_distance <= f64::from(trace.half_width)
                        {
                            candidate_found = true;
                        }
                    }
                }
                ItemKind::Pin(_) | ItemKind::Via(_) => {
                    if layer < 0 || is_on_layer(item, self, layer) {
                        let Some(center) = item.drill_center(self) else {
                            continue;
                        };
                        current_distance = center.to_float().distance(pick_location);

                        if current_distance < min_dist
                            || nearest.as_ref().is_some_and(|n| n.trace().is_some())
                        {
                            candidate_found = true;
                        }
                    }
                }
                ItemKind::ConductionArea(area)
                    if (layer < 0 || area.area.layer == layer) && nearest.is_none() =>
                {
                    candidate_found = true;
                    current_distance = f64::from(i32::MAX);
                }
                _ => {}
            }

            if candidate_found {
                if let Some(from) = from_item {
                    let ignore = ignore_set.get_or_insert_with(|| from.connected_set(self, -1));

                    if ignore.contains_key(&item.key()) {
                        continue;
                    }
                }

                min_dist = current_distance;
                nearest = Some(Arc::clone(item));
            }
        }

        nearest
    }
}

fn is_on_layer(item: &Item, board: &BasicBoard, layer: i32) -> bool {
    item.first_layer(board) <= layer && layer <= item.last_layer(board)
}

fn unconnected_set(board: &BasicBoard, item: &Arc<Item>) -> BTreeSet<i32> {
    let connected = item.connected_set(board, -1);
    let mut result = BTreeSet::new();

    for &net in &item.net_numbers {
        for candidate in board.connectable_items(net) {
            if !connected.contains_key(&candidate.key()) {
                result.insert(candidate.id);
            }
        }
    }

    result
}

fn route_net_numbers_at_tie_pin(board: &BasicBoard, pin: &Item, layer: i32) -> Vec<i32> {
    let mut nets: BTreeSet<i32> = pin.net_numbers.iter().copied().collect();

    for contact in pin.normal_contacts(board).values() {
        if contact.first_layer(board) <= layer && contact.last_layer(board) >= layer {
            for net in &contact.net_numbers {
                nets.remove(net);
            }
        }
    }

    nets.into_iter().collect()
}

fn start_item(board: &BasicBoard, location: IntPoint, layer: i32) -> Option<Arc<Item>> {
    let point = Point::Int(location);

    if let Some(item) = board.pick_nearest_routing_item(&point, layer, None) {
        return Some(item);
    }

    let layer_count = board.layer_count();
    let mut order = vec![0, layer_count - 1];
    let signal = |i: i32| board.layer_structure.layers[i as usize].is_signal;
    order.extend((1..layer_count - 1).filter(|&i| signal(i)));
    order.extend((1..layer_count - 1).filter(|&i| !signal(i)));

    order
        .into_iter()
        .filter(|&i| i != layer)
        .find_map(|i| board.pick_nearest_routing_item(&point, i, None))
}

impl Route {
    pub fn start(
        board: &mut BasicBoard,
        float_location: FloatPoint,
        layer: i32,
        settings: RouteSettings,
    ) -> Option<Route> {
        let mut location = float_location.round();
        let picked = start_item(board, location, layer)?;
        let layer = if is_on_layer(&picked, board, layer) {
            layer
        } else {
            picked.first_layer(board)
        };

        if picked.net_numbers.is_empty() {
            return None;
        }

        let route_nets = if picked.is_pin() && picked.net_count() > 1 {
            route_net_numbers_at_tie_pin(board, &picked, layer)
        } else {
            picked.net_numbers.clone()
        };
        let first_net = *route_nets.first()?;
        let net_class = board
            .rules
            .net_classes
            .get(board.rules.nets.get(first_net)?.net_class())
            .clone();
        let layer_count = board.layer_count();
        let mut half_widths: Vec<i32> = (0..layer_count)
            .map(|i| board.rules.trace_half_width(first_net, i))
            .collect();
        let layer_active: Vec<bool> = (0..layer_count)
            .map(|i| {
                route_nets.iter().any(|&n| {
                    board.rules.nets.get(n).is_none_or(|net| {
                        board
                            .rules
                            .net_classes
                            .get(net.net_class())
                            .is_active_routing_layer(i)
                    })
                })
            })
            .collect();
        let mut clearance_class = net_class.trace_clearance_class();

        if let Some(trace) = picked.trace() {
            let corner = nearest_end_point(&trace.polyline, location);

            match corner {
                Point::Int(point)
                    if float_location.distance(corner.to_float())
                        < 5.0 * f64::from(trace.half_width) =>
                {
                    location = point;
                }
                _ => {
                    if let Some(nearest) = trace.polyline.nearest_point_approx(float_location) {
                        location = nearest.round();
                    }

                    let (half_width, class) = (trace.half_width, picked.clearance_class as i32);

                    if !board.connect_to_trace(location, &picked, half_width, class) {
                        return None;
                    }
                }
            }

            half_widths[trace.layer as usize] = trace.half_width;
            clearance_class = picked.clearance_class as i32;
        } else if let Some(center) = picked.drill_center(board) {
            location = center;
        }

        let is_stitch_mode =
            settings.stitch_mode || net_class.is_shove_fixed() || !net_class.pull_tight();
        let target_set = unconnected_set(board, &picked);
        let depths = if settings.push_enabled {
            ShoveDepths::new(20, 8).with_spring_over(5)
        } else {
            ShoveDepths::new(0, 0)
        };

        let mut route = Route {
            net_numbers: route_nets,
            start_item: picked,
            target_set,
            pen_half_width_arr: half_widths,
            layer_active,
            clearance_class,
            via_rule: net_class.via_rule(),
            depths,
            trace_tidy_width: settings.trace_tidy_width,
            pull_tight_accuracy: settings.pull_tight_accuracy,
            is_stitch_mode,
            with_neckdown: settings.neckdown,
            via_snap_to_smd_center: settings.via_snap_to_smd_center,
            prev_corner: Point::Int(location),
            layer,
            target_points: Vec::new(),
            target_traces_and_areas: Vec::new(),
            nearest_target_item: None,
            shove_failing_obstacle: None,
        };
        route.calculate_target_points_and_areas(board);

        Some(route)
    }

    pub fn last_corner(&self) -> &Point {
        &self.prev_corner
    }

    pub fn layer(&self) -> i32 {
        self.layer
    }

    pub fn shove_failing_obstacle(&self) -> Option<&Arc<Item>> {
        self.shove_failing_obstacle.as_ref()
    }

    fn budget(board: &BasicBoard, milli_seconds: i32) -> Box<dyn TimeBudget> {
        if board.deterministic_limits {
            Box::new(WorkLimit::new(milli_seconds.saturating_mul(10)))
        } else {
            Box::new(TimeLimit::new(milli_seconds))
        }
    }

    fn insert_segment(
        &self,
        board: &mut BasicBoard,
        from: &Point,
        to: &Point,
        half_width: i32,
        time_limit: Option<&dyn TimeBudget>,
    ) -> Option<Point> {
        let request = ForcedTraceRequest {
            half_width,
            layer: self.layer,
            net_numbers: &self.net_numbers,
            clearance_class: self.clearance_class,
            depths: self.depths,
            tidy_width: self.trace_tidy_width,
            pull_tight_accuracy: self.pull_tight_accuracy,
            with_check: !self.is_stitch_mode,
        };

        board
            .insert_forced_trace_segment(from, to, request, time_limit)
            .map(|end| end.point(from, to))
    }

    pub fn next_corner(&mut self, board: &mut BasicBoard, corner: FloatPoint) -> bool {
        if !self.layer_active[self.layer as usize] {
            return false;
        }

        let mut current_corner = corner.round();
        let contained = Point::Int(current_corner).is_contained_in(&board.bounding_box)
            && self.prev_corner.is_contained_in(&board.bounding_box);

        if !contained || !board.layer_structure.layers[self.layer as usize].is_signal {
            return false;
        }

        if Point::Int(current_corner) == self.prev_corner {
            return false;
        }

        if let Some(target) = &self.nearest_target_item
            && target.is_drill_item()
            && target.drill_center_point(board).as_ref() == Some(&self.prev_corner)
        {
            return true;
        }

        self.shove_failing_obstacle = None;
        let angle_restriction = board.rules.trace_angle_restriction();
        let prev_int = match &self.prev_corner {
            Point::Int(p) => Some(*p),
            Point::Rational(_) => None,
        };

        if angle_restriction != AngleRestriction::None && prev_int.is_none() {
            return false;
        }

        if let Some(prev) = prev_int {
            if angle_restriction == AngleRestriction::NinetyDegree {
                current_corner = current_corner.orthogonal_projection(prev);
            } else if angle_restriction == AngleRestriction::FortyfiveDegree {
                current_corner = current_corner.fortyfive_degree_projection(prev);
            }
        }

        let current = Point::Int(current_corner);
        let end_routing_item = board.pick_nearest_routing_item(&self.prev_corner, self.layer, None);
        self.nearest_target_item =
            board.pick_nearest_routing_item(&current, self.layer, end_routing_item.as_ref());

        let check_limit =
            (!self.is_stitch_mode).then(|| Route::budget(board, CHECK_FORCED_TRACE_TIME_LIMIT));
        let prev = self.prev_corner.clone();
        let mut ok_point = self.insert_segment(
            board,
            &prev,
            &current,
            self.pen_half_width_arr[self.layer as usize],
            check_limit.as_deref(),
        );

        if ok_point.as_ref() == Some(&prev) && self.with_neckdown {
            ok_point = self.try_neckdown_at_start(board, current_corner);
        }

        if ok_point.as_ref() == Some(&prev) && self.with_neckdown {
            ok_point = self.try_neckdown_at_end(board, &prev, &current);
        }

        let Some(ok_point) = ok_point else {
            board.undo(None);

            return !self.is_stitch_mode;
        };

        if ok_point == prev {
            self.shove_failing_obstacle = board.shove_failing_obstacle.clone();

            return false;
        }

        self.prev_corner = ok_point.clone();
        let route_completed = ok_point == current && self.connect_to_target(board, current_corner);

        let tidy_clip_shape = if self.trace_tidy_width == i32::MAX {
            None
        } else if self.trace_tidy_width == 0 {
            Some(IntOctagon::EMPTY)
        } else {
            Some(
                ok_point
                    .surrounding_octagon()
                    .enlarge(f64::from(self.trace_tidy_width)),
            )
        };
        let opt_net_no_arr: Vec<i32> = if self.depths.max_recursion_depth <= 0 {
            self.net_numbers.clone()
        } else {
            Vec::new()
        };

        if route_completed {
            board.reduce_nets_of_route_items();

            for &net in &self.net_numbers {
                board.combine_traces(net);
            }
        } else {
            self.calc_nearest_target_point(board, self.prev_corner.to_float());
        }

        board.opt_changed_area(OptChangedAreaRequest {
            only_net_no_arr: &opt_net_no_arr,
            clip_shape: tidy_clip_shape,
            accuracy: self.pull_tight_accuracy,
            trace_costs: None,
            stoppable: None,
            time_limit: PULL_TIGHT_TIME_LIMIT,
            keep_point: Some(ok_point),
            keep_point_layer: self.layer,
        });

        route_completed
    }

    pub fn change_layer(&mut self, board: &mut BasicBoard, to_layer: i32) -> bool {
        if self.layer == to_layer {
            return true;
        }

        if to_layer < 0 || to_layer as usize >= self.layer_active.len() {
            return false;
        }

        if !self.layer_active[to_layer as usize] {
            return false;
        }

        let Some(via_rule) = self.via_rule else {
            return false;
        };
        self.shove_failing_obstacle = None;

        if self.via_snap_to_smd_center && !self.snap_to_smd_center(board, to_layer) {
            self.snap_to_smd_center(board, self.layer);
        }

        let mut result = true;
        let min_layer = self.layer.min(to_layer);
        let max_layer = self.layer.max(to_layer);
        let mut via_found = false;
        let vias: Vec<usize> = board.rules.via_rules.get(via_rule).vias().to_vec();

        for via in vias {
            let via_info = board.rules.via_infos.get(via).clone();
            let Some(padstack) = board
                .library
                .padstacks
                .as_ref()
                .and_then(|p| p.get(via_info.padstack()))
            else {
                continue;
            };

            if min_layer < padstack.from_layer() || max_layer > padstack.to_layer() {
                continue;
            }

            board.generate_snapshot();
            let location = self.prev_corner.clone();
            result = board.forced_via(ForcedViaRequest {
                via_info: &via_info,
                location: &location,
                net_numbers: &self.net_numbers,
                trace_clearance_class: self.clearance_class,
                trace_pen_half_width_arr: &self.pen_half_width_arr,
                max_recursion_depth: self.depths.max_recursion_depth,
                max_via_recursion_depth: 0,
                tidy_width: self.trace_tidy_width,
                pull_tight_accuracy: self.pull_tight_accuracy,
                pull_tight_time_limit: PULL_TIGHT_TIME_LIMIT,
            });

            if result {
                via_found = true;

                break;
            }

            self.shove_failing_obstacle = board.shove_failing_obstacle.clone();
            board.undo(None);
        }

        if via_found {
            self.layer = to_layer;
        }

        result
    }

    fn snap_to_smd_center(&mut self, board: &mut BasicBoard, layer: i32) -> bool {
        let found = board
            .pick_items(&self.prev_corner, layer)
            .into_values()
            .find(|i| {
                i.is_pin()
                    && i.shares_net_no(&self.net_numbers)
                    && i.first_layer(board) == layer
                    && i.last_layer(board) == layer
            });
        let Some(pin) = found else {
            return false;
        };
        let Some(center) = pin.drill_center(board) else {
            return false;
        };
        let from = self.prev_corner.clone();

        if self.connect(board, &from, center) {
            self.prev_corner = Point::Int(center);
        }

        true
    }

    fn connect_to_target(&mut self, board: &mut BasicBoard, from_point: IntPoint) -> bool {
        if self
            .nearest_target_item
            .as_ref()
            .is_some_and(|t| !self.target_set.contains(&t.id))
        {
            self.nearest_target_item = None;
        }

        let Some(target) = self.nearest_target_item.clone() else {
            return false;
        };

        if !target.shares_net_no(&self.net_numbers) {
            return false;
        }

        let connection_point = match &target.kind {
            ItemKind::Pin(_) | ItemKind::Via(_) => target.drill_center(board),
            ItemKind::PolylineTrace(_) => {
                return board.connect_to_trace(
                    from_point,
                    &target,
                    self.pen_half_width_arr[self.layer as usize],
                    self.clearance_class,
                );
            }
            ItemKind::ConductionArea(_) => Some(from_point),
            _ => None,
        };

        connection_point.is_some_and(|p| self.connect(board, &Point::Int(from_point), p))
    }

    fn connect(&mut self, board: &mut BasicBoard, from_point: &Point, to_point: IntPoint) -> bool {
        let corners = self.angled_connection(board, from_point, to_point);
        let half_width = self.pen_half_width_arr[self.layer as usize];

        for pair in corners.windows(2) {
            let mut from_corner = pair[0].clone();
            let to_corner = &pair[1];
            let time_limit = Route::budget(board, CHECK_FORCED_TRACE_TIME_LIMIT);

            while from_corner != *to_corner {
                let Some(mut ok_point) = self.insert_segment(
                    board,
                    &from_corner,
                    to_corner,
                    half_width,
                    Some(time_limit.as_ref()),
                ) else {
                    board.undo(None);

                    return true;
                };

                if ok_point == from_corner && self.with_neckdown {
                    ok_point = self
                        .try_neckdown_at_end(board, &from_corner, to_corner)
                        .unwrap_or_else(|| from_corner.clone());
                }

                if ok_point == from_corner {
                    self.prev_corner = from_corner;

                    return false;
                }

                from_corner = ok_point;
            }
        }

        true
    }

    fn angled_connection(&self, board: &BasicBoard, from: &Point, to: IntPoint) -> Vec<Point> {
        let mut result = vec![from.clone()];

        if let Point::Int(from_int) = from {
            let add_corner = match board.rules.trace_angle_restriction() {
                AngleRestriction::NinetyDegree => from_int.ninety_degree_corner(to, true),
                AngleRestriction::FortyfiveDegree => from_int.fortyfive_degree_corner(to, true),
                AngleRestriction::None => None,
            };
            result.extend(add_corner.map(Point::Int));
        }

        result.push(Point::Int(to));

        result
    }

    pub fn nearest_target_layer(&self, board: &BasicBoard) -> i32 {
        let Some(target) = &self.nearest_target_item else {
            return self.layer;
        };
        let first = target.first_layer(board);

        if self.layer < first {
            first
        } else {
            self.layer.min(target.last_layer(board))
        }
    }

    fn calculate_target_points_and_areas(&mut self, board: &BasicBoard) {
        for &id in &self.target_set {
            let Some(item) = board.item(id) else {
                continue;
            };

            if let Some(center) = item.drill_center(board) {
                self.target_points
                    .push((center.to_float(), Arc::clone(item)));
            } else if item.trace().is_some() || item.is_conduction_area() {
                self.target_traces_and_areas.push(Arc::clone(item));
            }
        }
    }

    fn calc_nearest_target_point(&mut self, board: &BasicBoard, from: FloatPoint) {
        let mut min_dist = f64::MAX;
        let mut nearest_item = None;

        for (location, item) in &self.target_points {
            let distance = from.distance(*location);

            if distance < min_dist {
                min_dist = distance;
                nearest_item = Some(Arc::clone(item));
            }
        }

        for item in &self.target_traces_and_areas {
            let nearest = match &item.kind {
                ItemKind::PolylineTrace(trace)
                    if trace.polyline.bounding_box().distance(from) < min_dist =>
                {
                    trace.polyline.nearest_point_approx(from)
                }
                ItemKind::ConductionArea(area) if item.tile_shape_count(board) > 0 => area
                    .area
                    .area(item, board)
                    .filter(|a| a.bounding_box().distance(from) < min_dist)
                    .and_then(|a| a.nearest_point_approx(from)),
                _ => None,
            };

            if let Some(point) = nearest {
                let distance = from.distance(point);

                if distance < min_dist {
                    min_dist = distance;
                    nearest_item = Some(Arc::clone(item));
                }
            }
        }

        if nearest_item.is_some() {
            self.nearest_target_item = nearest_item;
        }
    }

    fn neckdown_half_width(&self, board: &BasicBoard, pin: &Item, from: &Point) -> Option<i32> {
        let ItemKind::Pin(pin_data) = &pin.kind else {
            return None;
        };

        if !is_on_layer(pin, board, self.layer) {
            return None;
        }

        let center = pin.drill_center(board)?;
        let clearance = board.rules.clearance_matrix.value(
            self.clearance_class,
            pin.clearance_class as i32,
            self.layer,
            true,
        );
        let neck_down_distance =
            2.0 * (0.5 * pin_data.max_width(pin, board, self.layer) + f64::from(clearance));

        if center.to_float().distance(from.to_float()) >= neck_down_distance {
            return None;
        }

        let half_width = pin_data.trace_neckdown_half_width(pin, board, self.layer);

        (half_width < self.pen_half_width_arr[self.layer as usize]).then_some(half_width)
    }

    fn try_neckdown_at_start(&self, board: &mut BasicBoard, to_corner: IntPoint) -> Option<Point> {
        let prev = self.prev_corner.clone();
        let start = Arc::clone(&self.start_item);
        let Some(half_width) = self.neckdown_half_width(board, &start, &prev) else {
            return Some(prev);
        };

        if start.drill_center_point(board).as_ref() != Some(&prev)
            && let Some(picked) = board.pick_nearest_routing_item(&prev, self.layer, None)
            && let Some(trace) = picked.trace()
            && trace.half_width > half_width
        {
            return Some(prev);
        }

        let time_limit = Route::budget(board, CHECK_FORCED_TRACE_TIME_LIMIT);

        self.insert_segment(
            board,
            &prev,
            &Point::Int(to_corner),
            half_width,
            Some(time_limit.as_ref()),
        )
    }

    fn try_neckdown_at_end(
        &self,
        board: &mut BasicBoard,
        from_corner: &Point,
        to_corner: &Point,
    ) -> Option<Point> {
        let Some(target) = self.nearest_target_item.clone() else {
            return Some(from_corner.clone());
        };
        let Some(half_width) = self.neckdown_half_width(board, &target, from_corner) else {
            return Some(from_corner.clone());
        };
        let time_limit = Route::budget(board, CHECK_FORCED_TRACE_TIME_LIMIT);

        self.insert_segment(
            board,
            from_corner,
            to_corner,
            half_width,
            Some(time_limit.as_ref()),
        )
    }
}

fn nearest_end_point(polyline: &Polyline, location: IntPoint) -> Point {
    let first = polyline.first_corner();
    let last = polyline.last_corner();
    let from = location.to_float();

    if from.distance(first.to_float()) < from.distance(last.to_float()) {
        first
    } else {
        last
    }
}
