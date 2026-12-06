// ported from: autoroute/path/FoundConnectionInserter.java

use std::collections::{BTreeSet, VecDeque};
use std::sync::Arc;

use oxitrace_board::actions::forced_via_inserter::{self, ViaRequest};
use oxitrace_board::facade::{BasicBoard, ForcedTraceEnd, ForcedTraceRequest, TraceSegmentCheck};
use oxitrace_board::items::{Item, ItemKind, Pin};
use oxitrace_board::optimize::trace_shover::ShoveDepths;
use oxitrace_geometry::{FloatPoint, IntPoint, Point, Polyline, TileShape};

use super::found_connection_locator::{FoundConnectionLocator, calculate_additional_corner};
use super::planned_connection::Segment;
use crate::maze::AutorouteControl;

const NECKDOWN_TOLERANCE: f64 = 2.0;

struct TerminalAnchor {
    component: BTreeSet<i32>,
    point: Point,
    layer: i32,
    fanout_end: bool,
}

struct PinRef {
    item: Arc<Item>,
}

impl PinRef {
    fn pin(&self) -> &Pin {
        match &self.item.kind {
            ItemKind::Pin(pin) => pin,
            _ => unreachable!("picked pin"),
        }
    }

    fn is_on_layer(&self, board: &BasicBoard, layer: i32) -> bool {
        is_on_layer(&self.item, board, layer)
    }

    fn center(&self, board: &BasicBoard) -> FloatPoint {
        self.item
            .drill_center_point(board)
            .expect("pin center")
            .to_float()
    }

    fn neckdown_half_width(&self, board: &BasicBoard, layer: i32) -> i32 {
        self.pin()
            .trace_neckdown_half_width(&self.item, board, layer)
    }
}

fn is_on_layer(item: &Item, board: &BasicBoard, layer: i32) -> bool {
    item.first_layer(board) <= layer && layer <= item.last_layer(board)
}

fn is_continuous_plan(segments: &[Segment], layer_count: i32) -> bool {
    if segments.is_empty() {
        return false;
    }

    let mut previous_end: Option<IntPoint> = None;

    for segment in segments {
        if segment.corners.is_empty() || segment.layer < 0 || segment.layer >= layer_count {
            return false;
        }

        if previous_end.is_some_and(|end| end != segment.corners[0]) {
            return false;
        }

        previous_end = segment.corners.last().copied();
    }

    true
}

pub struct FoundConnectionInserter<'a> {
    board: &'a mut BasicBoard,
    ctrl: &'a AutorouteControl,
    first_corner: Option<IntPoint>,
    last_corner: Option<IntPoint>,
}

impl<'a> FoundConnectionInserter<'a> {
    pub fn get_instance(
        connection: &FoundConnectionLocator,
        board: &'a mut BasicBoard,
        ctrl: &'a AutorouteControl,
    ) -> bool {
        let segments: Vec<Segment> = connection
            .connection_items
            .iter()
            .map(|item| Segment {
                corners: item.corners.clone(),
                layer: item.layer,
            })
            .collect();

        Self::insert_segments(
            board,
            ctrl,
            connection.start_item,
            connection.target_item,
            connection.start_layer,
            connection.target_layer,
            &segments,
        )
    }

    pub fn insert_segments(
        board: &'a mut BasicBoard,
        ctrl: &'a AutorouteControl,
        start_item: Option<i32>,
        target_item: Option<i32>,
        start_layer: i32,
        target_layer: i32,
        segments: &[Segment],
    ) -> bool {
        let snapshots =
            [target_item, start_item].map(|id| id.and_then(|id| board.item(id).cloned()));
        let layer_count = board.layer_count();

        if !is_continuous_plan(segments, layer_count)
            || !(0..layer_count).contains(&start_layer)
            || !(0..layer_count).contains(&target_layer)
        {
            return false;
        }

        let mut inserter = FoundConnectionInserter {
            board,
            ctrl,
            first_corner: None,
            last_corner: None,
        };
        let last_segment = &segments[segments.len() - 1];
        let start_anchor = inserter.capture_terminal(
            start_item,
            last_segment.corners[last_segment.corners.len() - 1],
            start_layer,
            false,
        );
        let target_anchor = inserter.capture_terminal(
            target_item,
            segments[0].corners[0],
            target_layer,
            ctrl.is_fanout,
        );
        let (Some(start_anchor), Some(target_anchor)) = (start_anchor, target_anchor) else {
            return false;
        };
        let mut current_layer = target_layer;

        for segment in segments {
            if !inserter.insert_via(segment.corners[0], current_layer, segment.layer) {
                return false;
            }

            current_layer = segment.layer;

            if !inserter.insert_trace(segment) {
                return false;
            }
        }

        let last_corner = inserter.last_corner.expect("trace inserted");

        if !inserter.insert_via(last_corner, current_layer, start_layer) {
            return false;
        }

        let first_corner = inserter.first_corner.expect("trace inserted");

        for (item, snapshot, corner, layer) in [
            (target_item, &snapshots[0], first_corner, target_layer),
            (start_item, &snapshots[1], last_corner, start_layer),
        ] {
            let current = item.and_then(|id| inserter.board.item(id).cloned());

            if let Some(trace) = current
                .or_else(|| snapshot.clone())
                .filter(|i| i.trace().is_some())
                && !inserter.board.connect_to_trace(
                    corner,
                    &trace,
                    ctrl.trace_half_width[layer as usize],
                    ctrl.trace_clearance_class_index,
                )
            {
                return false;
            }
        }

        for segment in segments {
            inserter.remove_trace_stubs(segment);
        }

        inserter.board.normalize_traces(ctrl.net_number);

        inserter.connects_terminals(&start_anchor, &target_anchor)
    }

    fn net_numbers(&self) -> [i32; 1] {
        [self.ctrl.net_number]
    }

    fn trace_request<'n>(
        &self,
        net_numbers: &'n [i32],
        half_width: i32,
        layer: i32,
    ) -> ForcedTraceRequest<'n> {
        ForcedTraceRequest {
            half_width,
            layer,
            net_numbers,
            clearance_class: self.ctrl.trace_clearance_class_index,
            depths: self.ctrl.shove_depths(),
            tidy_width: i32::MAX,
            pull_tight_accuracy: self.ctrl.pull_tight_accuracy,
            with_check: true,
        }
    }

    fn insert_segment(&mut self, from: &Point, to: &Point, half_width: i32, layer: i32) -> bool {
        let net_numbers = self.net_numbers();
        let request = self.trace_request(&net_numbers, half_width, layer);

        self.board
            .insert_forced_trace_segment(from, to, request, None)
            == Some(ForcedTraceEnd::End)
    }

    fn find_end_pins(&self, trace: &Segment) -> (Option<PinRef>, Option<PinRef>) {
        let mut start_pin = None;
        let mut end_pin = None;

        if !self.ctrl.with_neckdown {
            return (start_pin, end_pin);
        }

        let ends = [trace.corners[0], trace.corners[trace.corners.len() - 1]];

        for (i, corner) in ends.into_iter().enumerate() {
            let corner = Point::Int(corner);

            for item in self.board.pick_items(&corner, trace.layer).into_values() {
                if item.is_pin()
                    && item.contains_net(self.ctrl.net_number)
                    && item.drill_center_point(self.board).as_ref() == Some(&corner)
                {
                    let found = Some(PinRef { item });

                    if i == 0 {
                        start_pin = found;
                    } else {
                        end_pin = found;
                    }
                }
            }
        }

        (start_pin, end_pin)
    }

    fn insert_trace(&mut self, trace: &Segment) -> bool {
        if trace.corners.len() == 1 {
            self.first_corner.get_or_insert(trace.corners[0]);
            self.last_corner = Some(trace.corners[0]);

            return true;
        }

        let saved_edge_to_turn_dist = self.board.rules.pin_edge_to_turn_dist();
        self.board.rules.set_pin_edge_to_turn_dist(-1.0);
        let (start_pin, end_pin) = self.find_end_pins(trace);
        let net_numbers = self.net_numbers();
        let half_width = self.ctrl.trace_half_width[trace.layer as usize];
        let mut from_corner_no = 0;
        let mut result = true;

        for i in 1..trace.corners.len() {
            let current_corners: Vec<Point> = trace.corners[from_corner_no..=i]
                .iter()
                .map(|&c| Point::Int(c))
                .collect();
            let ok_point =
                Polyline::from_corners(&current_corners)
                    .ok()
                    .and_then(|insert_polyline| {
                        let request = self.trace_request(&net_numbers, half_width, trace.layer);
                        let end = self.board.insert_forced_trace_polyline(
                            &insert_polyline,
                            request,
                            None,
                        )?;
                        let point = end.point(
                            &insert_polyline.first_corner(),
                            &insert_polyline.last_corner(),
                        );

                        Some((end, point))
                    });
            let reached_end = matches!(ok_point, Some((ForcedTraceEnd::End, _)));
            let neckdown_candidate =
                !reached_end && self.ctrl.with_neckdown && current_corners.len() == 2;
            let mut neckdown_inserted = false;
            let mut micro_neckdown_inserted = false;

            if neckdown_candidate && let Some((_, point)) = &ok_point {
                neckdown_inserted = self.insert_neckdown(
                    point,
                    &current_corners[1],
                    trace.layer,
                    start_pin.as_ref(),
                    end_pin.as_ref(),
                );
            }

            if !neckdown_inserted && neckdown_candidate {
                micro_neckdown_inserted = self.insert_fanout_micro_neckdown(
                    ok_point.as_ref().map(|(_, point)| point),
                    &current_corners[1],
                    trace.layer,
                    start_pin.as_ref(),
                    end_pin.as_ref(),
                );
            }

            if reached_end || neckdown_inserted || micro_neckdown_inserted {
                from_corner_no = i;
            } else if matches!(ok_point, Some((ForcedTraceEnd::Start, _)))
                && i != trace.corners.len() - 1
            {
                if from_corner_no > 0 && current_corners.len() < 3 {
                    from_corner_no -= 1;
                }
            } else {
                result = false;
                break;
            }
        }

        self.board
            .rules
            .set_pin_edge_to_turn_dist(saved_edge_to_turn_dist);
        self.first_corner.get_or_insert(trace.corners[0]);
        self.last_corner = Some(trace.corners[trace.corners.len() - 1]);

        result
    }

    fn remove_trace_stubs(&mut self, trace: &Segment) {
        let net_numbers = self.net_numbers();

        for corner in &trace.corners[..trace.corners.len() - 1] {
            if let Some(stub) =
                self.board
                    .trace_tail(&Point::Int(*corner), trace.layer, &net_numbers)
            {
                self.board.remove_item(stub.id);
            }
        }
    }

    fn capture_terminal(
        &self,
        item: Option<i32>,
        endpoint: IntPoint,
        layer: i32,
        fanout_end: bool,
    ) -> Option<TerminalAnchor> {
        let endpoint = Point::Int(endpoint);
        let Some(item_id) = item else {
            return fanout_end.then(|| TerminalAnchor {
                component: BTreeSet::new(),
                point: endpoint,
                layer,
                fanout_end: true,
            });
        };
        let item = self.board.item(item_id)?.clone();

        if !item.contains_net(self.ctrl.net_number) || !is_on_layer(&item, self.board, layer) {
            return None;
        }

        let point = match item.trace() {
            Some(trace) if !trace.contains(&endpoint) => {
                trace.polyline.projection_line(&endpoint)?.end_point()
            }
            Some(_) => endpoint,
            None => item.drill_center_point(self.board).unwrap_or(endpoint),
        };

        Some(TerminalAnchor {
            component: self.terminal_component(&item),
            point,
            layer,
            fanout_end: false,
        })
    }

    fn resolve_terminal(&self, anchor: &TerminalAnchor) -> BTreeSet<i32> {
        let net = self.ctrl.net_number;
        let live: BTreeSet<i32> = anchor
            .component
            .iter()
            .copied()
            .filter(|&id| self.board.item(id).is_some_and(|i| i.contains_net(net)))
            .collect();

        if !live.is_empty() {
            return live;
        }

        let point_shape = TileShape::Box(TileShape::from_point(&anchor.point));
        let board = &*self.board;

        board
            .overlapping_objects(&point_shape, anchor.layer)
            .into_values()
            .filter(|item| item.contains_net(net))
            .filter(|item| {
                let at_center = || item.drill_center_point(board).as_ref() == Some(&anchor.point);

                if anchor.fanout_end {
                    item.is_via() && at_center()
                } else if let Some(trace) = item.trace() {
                    trace.contains(&anchor.point)
                } else if item.is_drill_item() {
                    at_center()
                } else if let ItemKind::ConductionArea(area) = &item.kind {
                    area.area
                        .area(item, board)
                        .is_some_and(|a| a.contains(&anchor.point))
                } else {
                    false
                }
            })
            .map(|item| item.id)
            .collect()
    }

    fn connects_terminals(&self, start: &TerminalAnchor, target: &TerminalAnchor) -> bool {
        let starts = self.resolve_terminal(start);
        let targets = self.resolve_terminal(target);
        let Some(first) = starts.first().and_then(|&id| self.board.item(id)) else {
            return false;
        };

        if targets.is_empty() {
            return false;
        }

        let reached = self.terminal_component(first);

        starts.is_subset(&reached) && targets.is_subset(&reached)
    }

    fn terminal_component(&self, start: &Arc<Item>) -> BTreeSet<i32> {
        let net = self.ctrl.net_number;
        let mut visited = BTreeSet::from([start.id]);
        let mut pending = VecDeque::from([Arc::clone(start)]);

        while let Some(item) = pending.pop_front() {
            for contact in item.normal_contacts(self.board).into_values() {
                if self.board.is_on_board(contact.id)
                    && contact.contains_net(net)
                    && visited.insert(contact.id)
                {
                    pending.push_back(contact);
                }
            }
        }

        visited
    }

    fn insert_fanout_micro_neckdown(
        &mut self,
        ok_point: Option<&Point>,
        target_point: &Point,
        layer: i32,
        start_pin: Option<&PinRef>,
        end_pin: Option<&PinRef>,
    ) -> bool {
        let from_point = ok_point.unwrap_or(target_point).clone();

        if from_point == *target_point {
            return false;
        }

        if !self.reaches_neckdown_zone(&from_point, target_point, layer, start_pin)
            && !self.reaches_neckdown_zone(&from_point, target_point, layer, end_pin)
        {
            return false;
        }

        let base_half_width = self.ctrl.trace_half_width[layer as usize];
        let mut candidate_half_widths: Vec<i32> = Vec::new();
        let mut add_candidate = |width: i32| {
            if !candidate_half_widths.contains(&width) {
                candidate_half_widths.push(width);
            }
        };

        for pin in [start_pin, end_pin].into_iter().flatten() {
            if pin.is_on_layer(self.board, layer) {
                add_candidate(pin.neckdown_half_width(self.board, layer));
            }
        }

        let min_half_width = AutorouteControl::neck_half_width(self.board, &self.ctrl.settings);

        for pct_half_width in [
            ((base_half_width * 3) / 4).max(1),
            ((base_half_width * 3) / 5).max(1),
            (base_half_width / 2).max(1),
        ] {
            if pct_half_width >= min_half_width {
                add_candidate(pct_half_width);
            }
        }

        for candidate_half_width in candidate_half_widths {
            if candidate_half_width <= 0 || candidate_half_width >= base_half_width {
                continue;
            }

            self.board.generate_snapshot();

            if self.insert_segment(&from_point, target_point, candidate_half_width, layer) {
                self.board.pop_snapshot();

                return true;
            }

            self.board.undo(None);
        }

        false
    }

    fn reaches_neckdown_zone(
        &self,
        a: &Point,
        b: &Point,
        layer: i32,
        pin: Option<&PinRef>,
    ) -> bool {
        let Some(pin) = pin.filter(|p| p.is_on_layer(self.board, layer)) else {
            return false;
        };
        let pin_center = pin.center(self.board);
        let zone = self.pin_neck_down_distance(pin, layer);

        pin_center.distance(a.to_float()) < zone || pin_center.distance(b.to_float()) < zone
    }

    fn pin_neck_down_distance(&self, pin: &PinRef, layer: i32) -> f64 {
        let clearance = self.board.rules.clearance_matrix.value(
            self.ctrl.trace_clearance_class_index,
            pin.item.clearance_class as i32,
            layer,
            true,
        );

        2.0 * (0.5 * pin.pin().max_width(&pin.item, self.board, layer) + f64::from(clearance))
    }

    fn insert_neckdown(
        &mut self,
        from_corner: &Point,
        to_corner: &Point,
        layer: i32,
        start_pin: Option<&PinRef>,
        end_pin: Option<&PinRef>,
    ) -> bool {
        if let Some(pin) = start_pin
            && self.try_neck_down(to_corner, from_corner, layer, pin)
        {
            return true;
        }

        end_pin.is_some_and(|pin| self.try_neck_down(from_corner, to_corner, layer, pin))
    }

    fn try_neck_down(
        &mut self,
        from_corner: &Point,
        to_corner: &Point,
        layer: i32,
        pin: &PinRef,
    ) -> bool {
        if !pin.is_on_layer(self.board, layer) {
            return false;
        }

        let pin_center = pin.center(self.board);

        if pin_center.distance(to_corner.to_float()) >= self.pin_neck_down_distance(pin, layer) {
            return false;
        }

        let neck_down_half_width = pin.neckdown_half_width(self.board, layer);
        let half_width = self.ctrl.trace_half_width[layer as usize];

        if neck_down_half_width >= half_width {
            return false;
        }

        let float_from_corner = from_corner.to_float();
        let float_to_corner = to_corner.to_float();
        let net_numbers = self.net_numbers();
        let mut ok_length = self.board.check_trace_segment_points(
            from_corner,
            to_corner,
            TraceSegmentCheck {
                layer,
                net_numbers: &net_numbers,
                trace_half_width: half_width,
                clearance_class: self.ctrl.trace_clearance_class_index,
                only_not_shovable_obstacles: true,
            },
        );

        if ok_length >= f64::from(i32::MAX) {
            return false;
        }

        ok_length -= NECKDOWN_TOLERANCE;
        let angle_restriction = self.board.rules.trace_angle_restriction();
        let mut neck_down_end_point = from_corner.clone();

        if ok_length > NECKDOWN_TOLERANCE {
            let float_neck_down_end_point =
                float_from_corner.change_length(float_to_corner, ok_length);
            neck_down_end_point = Point::Int(float_neck_down_end_point.round());
            let horizontal_first = (float_from_corner.x - float_neck_down_end_point.x).abs()
                >= (float_from_corner.y - float_neck_down_end_point.y).abs();
            let add_corner = Point::Int(
                calculate_additional_corner(
                    float_from_corner,
                    float_neck_down_end_point,
                    horizontal_first,
                    angle_restriction,
                )
                .round(),
            );

            if !self.insert_segment(from_corner, &add_corner, half_width, layer)
                || !self.insert_segment(&add_corner, &neck_down_end_point, half_width, layer)
            {
                return false;
            }

            let add_corner = Point::Int(
                calculate_additional_corner(
                    float_neck_down_end_point,
                    float_to_corner,
                    !horizontal_first,
                    angle_restriction,
                )
                .round(),
            );

            if add_corner != *to_corner {
                if !self.insert_segment(&neck_down_end_point, &add_corner, half_width, layer) {
                    return false;
                }

                neck_down_end_point = add_corner;
            }
        }

        self.insert_segment(&neck_down_end_point, to_corner, neck_down_half_width, layer)
    }

    fn insert_via(
        &mut self,
        location: IntPoint,
        input_from_layer: i32,
        input_to_layer: i32,
    ) -> bool {
        if input_from_layer == input_to_layer {
            return true;
        }

        let from_layer = input_from_layer.min(input_to_layer);
        let to_layer = input_from_layer.max(input_to_layer);
        let location = Point::Int(location);
        let net_numbers = self.net_numbers();
        let ctrl = self.ctrl;
        let depths = ShoveDepths::new(
            ctrl.max_shove_trace_recursion_depth,
            ctrl.max_shove_via_recursion_depth,
        );
        let vias = self
            .board
            .rules
            .via_rules
            .get(ctrl.via_rule)
            .vias()
            .to_vec();
        let mut chosen = None;

        for via in vias {
            let via_info = self.board.rules.via_infos.get(via).clone();
            let Some(padstack) = self
                .board
                .library
                .padstacks
                .as_ref()
                .and_then(|p| p.get(via_info.padstack()))
                .cloned()
            else {
                continue;
            };

            if padstack.from_layer() > from_layer || padstack.to_layer() < to_layer {
                continue;
            }

            let request = ViaRequest {
                via_info: &via_info,
                location: &location,
                net_numbers: &net_numbers,
                trace_pen_half_width_arr: Some(&ctrl.trace_half_width),
                trace_clearance_class: ctrl.trace_clearance_class_index,
                attach_smd_allowed: Some(ctrl.via_attach_allowed(via_info.attach_smd_allowed())),
            };
            let via_hole_allowed = !ctrl.via_touching_pad
                || ctrl.via_in_pad
                || via_info.attach_smd_allowed()
                || !forced_via_inserter::hole_in_smd_pad(
                    self.board,
                    &padstack,
                    &location,
                    &net_numbers,
                );

            if forced_via_inserter::check(self.board, request, depths) && via_hole_allowed {
                chosen = Some(via_info);
                break;
            }
        }

        let Some(via_info) = chosen else {
            return false;
        };
        let request = ViaRequest {
            via_info: &via_info,
            location: &location,
            net_numbers: &net_numbers,
            trace_pen_half_width_arr: Some(&ctrl.trace_half_width),
            trace_clearance_class: ctrl.trace_clearance_class_index,
            attach_smd_allowed: Some(ctrl.via_attach_allowed(via_info.attach_smd_allowed())),
        };

        forced_via_inserter::insert(self.board, request, depths)
    }
}
