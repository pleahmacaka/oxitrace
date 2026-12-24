// ported from: board/facade/RoutingBoard.java

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::sync::Arc;

use oxitrace_geometry::{
    FloatPoint, IntOctagon, IntPoint, IntVector, LineSegment, Point, Polyline, PolylineShapeOps,
    Shape, TileShape,
};

use crate::actions::{drill_item_mover, forced_via_inserter};
use crate::datastructures::{NodeId, Stoppable, TimeBudget, WorkLimit};
use crate::facade::BasicBoard;
use crate::items::{Item, ItemKind, ItemSet, StopConnectionOption, insert_into};
use crate::optimize::trace_shover::{self, ShoveDepths, ShoveTarget, SpringOver};
use crate::optimize::{ExpansionCostFactor, TightenerOptions, TraceParams, TraceTightener};
use crate::rules::ViaInfo;
use crate::searchtree::shape_trace_entries::ShapeTraceEntries;
use crate::searchtree::{ShapeSearchTree, TreeVariant};
use crate::state::ChangedArea;
use crate::structure::{AngleRestriction, FixedState, ShapeEntrySide};
use crate::trace::PolylineTrace;

const PULL_TIGHT_TIME_LIMIT: i32 = 2000;

pub trait AutorouteHook: Debug {
    fn additional_update_after_change(&mut self, board: &mut BasicBoard, item_id: i32);

    fn clear_autoroute_info(&mut self, item_id: i32);
}

#[derive(Clone, Copy, Debug)]
pub struct ForcedTraceRequest<'a> {
    pub half_width: i32,
    pub layer: i32,
    pub net_numbers: &'a [i32],
    pub clearance_class: i32,
    pub depths: ShoveDepths,
    pub tidy_width: i32,
    pub pull_tight_accuracy: i32,
    pub with_check: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ForcedTraceEnd {
    Start,
    End,
    Partial(Point),
}

impl ForcedTraceEnd {
    pub fn point(&self, from_corner: &Point, to_corner: &Point) -> Point {
        match self {
            ForcedTraceEnd::Start => from_corner.clone(),
            ForcedTraceEnd::End => to_corner.clone(),
            ForcedTraceEnd::Partial(point) => point.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ForcedViaRequest<'a> {
    pub via_info: &'a ViaInfo,
    pub location: &'a Point,
    pub net_numbers: &'a [i32],
    pub trace_clearance_class: i32,
    pub trace_pen_half_width_arr: &'a [i32],
    pub max_recursion_depth: i32,
    pub max_via_recursion_depth: i32,
    pub tidy_width: i32,
    pub pull_tight_accuracy: i32,
    pub pull_tight_time_limit: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct TraceSegmentCheck<'a> {
    pub layer: i32,
    pub net_numbers: &'a [i32],
    pub trace_half_width: i32,
    pub clearance_class: i32,
    pub only_not_shovable_obstacles: bool,
}

#[derive(Clone)]
pub struct OptChangedAreaRequest<'a> {
    pub only_net_no_arr: &'a [i32],
    pub clip_shape: Option<IntOctagon>,
    pub accuracy: i32,
    pub trace_costs: Option<&'a [ExpansionCostFactor]>,
    pub stoppable: Option<&'a dyn Stoppable>,
    pub time_limit: i32,
    pub keep_point: Option<Point>,
    pub keep_point_layer: i32,
}

impl BasicBoard {
    pub fn additional_update_after_change(&mut self, item_id: i32) {
        if let Some(hook) = self.autoroute_hook.clone() {
            hook.lock()
                .expect("autoroute hook lock")
                .additional_update_after_change(self, item_id);
        }
    }

    fn clear_autoroute_info(&mut self, item_id: i32) {
        if let Some(hook) = self.autoroute_hook.clone() {
            hook.lock()
                .expect("autoroute hook lock")
                .clear_autoroute_info(item_id);
        }
    }

    pub fn new_trace_item(
        &mut self,
        polyline: Polyline,
        layer: i32,
        half_width: i32,
        net_numbers: &[i32],
        clearance_class: usize,
        fixed_state: FixedState,
    ) -> Item {
        self.new_item(
            net_numbers,
            clearance_class,
            0,
            fixed_state,
            ItemKind::PolylineTrace(PolylineTrace {
                polyline,
                layer,
                half_width,
            }),
        )
    }

    pub(crate) fn reuse_entries_after_cutout(&mut self, from_id: i32, start_id: i32, end_id: i32) {
        let (Some(start), Some(end)) = (self.item(start_id).cloned(), self.item(end_id).cloned())
        else {
            return;
        };
        let shapes: Vec<_> = self
            .search_tree_manager
            .trees()
            .iter()
            .map(|t| {
                (
                    t.calculate_tree_shapes(self, &start),
                    t.calculate_tree_shapes(self, &end),
                )
            })
            .collect();

        for (tree, (start_shapes, end_shapes)) in
            self.search_tree_manager.trees_mut().iter_mut().zip(shapes)
        {
            tree.reuse_entries_after_cutout(from_id, start_id, start_shapes, end_id, end_shapes);
        }
    }

    pub(crate) fn change_trace_entries(
        &mut self,
        id: i32,
        new_polyline: &Polyline,
        keep_at_start_count: usize,
        keep_at_end_count: usize,
    ) {
        let Some(item) = self.item(id).cloned() else {
            return;
        };
        let trace = item.trace().expect("trace item");
        let widths: Vec<i32> = self
            .search_tree_manager
            .trees()
            .iter()
            .map(|t| {
                trace.half_width
                    + t.clearance_compensation_value(self, item.clearance_class as i32, trace.layer)
            })
            .collect();

        for (tree, width) in self.search_tree_manager.trees_mut().iter_mut().zip(widths) {
            tree.change_entries(
                id,
                new_polyline,
                width,
                keep_at_start_count,
                keep_at_end_count,
            );
        }
    }

    pub fn start_marking_changed_area(&mut self) {
        if self.changed_area.is_none() {
            self.changed_area = Some(ChangedArea::new(self.layer_count()));
        }
    }

    pub fn join_changed_area(&mut self, point: FloatPoint, layer: i32) {
        if let Some(area) = self.changed_area.as_mut() {
            area.join(point, layer);
        }
    }

    pub fn mark_all_changed_area(&mut self) {
        self.start_marking_changed_area();
        let b = self.bounding_box;
        let corners = [
            FloatPoint::new(f64::from(b.ll.x), f64::from(b.ll.y)),
            FloatPoint::new(f64::from(b.ur.x), f64::from(b.ll.y)),
            FloatPoint::new(f64::from(b.ur.x), f64::from(b.ur.y)),
            FloatPoint::new(f64::from(b.ll.x), f64::from(b.ur.y)),
        ];

        for layer in 0..self.layer_count() {
            for corner in corners {
                self.join_changed_area(corner, layer);
            }
        }
    }

    pub fn set_shove_failing_obstacle(&mut self, item: Option<Arc<Item>>) {
        self.shove_failing_obstacle = item;
        self.shove_failing_obstacle_writes += 1;
    }

    pub fn set_shove_failing_layer(&mut self, layer: i32) {
        self.shove_failing_layer = layer;
        self.shove_failing_layer_writes += 1;
    }

    fn clear_shove_failing_obstacle(&mut self) {
        self.shove_failing_obstacle = None;
        self.shove_failing_layer = -1;
        self.shove_failing_obstacle_writes += 1;
        self.shove_failing_layer_writes += 1;
    }

    pub fn overlapping_items_with_clearance_exact(
        &self,
        shape: &TileShape,
        layer: i32,
        ignore_net_nos: &[i32],
        clearance_class: i32,
        exact_shape: Option<&Shape>,
    ) -> ItemSet {
        let mut result = ItemSet::new();

        for entry in self
            .search_tree_manager
            .default_tree()
            .overlapping_tree_entries_with_clearance_exact(
                self,
                shape,
                layer,
                ignore_net_nos,
                clearance_class,
                exact_shape,
            )
        {
            insert_into(&mut result, &entry.item);
        }

        result
    }

    pub fn contains_trace_tails(&self, items: &[Arc<Item>], except_net_no_arr: &[i32]) -> bool {
        items.iter().any(|item| {
            item.trace().is_some() && !item.nets_equal(except_net_no_arr) && item.is_tail(self)
        })
    }

    pub fn remove_trace_tails(
        &mut self,
        net_number: i32,
        stop_connection_option: StopConnectionOption,
    ) -> bool {
        let mut stub_set = ItemSet::new();

        for current_item in self.items() {
            if !current_item.is_routable() || current_item.net_count() != 1 {
                continue;
            }

            if net_number > 0 && current_item.net_numbers[0] != net_number {
                continue;
            }

            if !current_item.is_tail(self) {
                continue;
            }

            if current_item.trace().is_some() && current_item.trace_has_interior_contacts(self) {
                continue;
            }

            if current_item.is_via() {
                if stop_connection_option == StopConnectionOption::Via {
                    continue;
                }

                if stop_connection_option == StopConnectionOption::FanoutVia
                    && current_item.is_fanout_via(self, &ItemSet::new())
                {
                    continue;
                }
            }

            insert_into(&mut stub_set, current_item);
        }

        let mut stub_connections = ItemSet::new();

        for current_item in stub_set.values() {
            if current_item.normal_contacts(self).len() == 1 {
                for item in current_item
                    .connection_items(self, stop_connection_option)
                    .values()
                {
                    insert_into(&mut stub_connections, item);
                }
            } else {
                insert_into(&mut stub_connections, current_item);
            }
        }

        if stub_connections.is_empty() {
            return false;
        }

        self.remove_items(&stub_connections);
        self.combine_traces(net_number);

        true
    }

    pub fn combine_traces(&mut self, net_number: i32) -> bool {
        let mut result = false;
        let mut something_changed = true;

        while something_changed {
            something_changed = false;
            let candidates: Vec<i32> = self
                .items()
                .filter(|i| (net_number < 0 || i.contains_net(net_number)) && i.trace().is_some())
                .map(|i| i.id)
                .collect();

            for id in candidates {
                if self.is_on_board(id) && self.combine_trace(id) {
                    something_changed = true;
                    result = true;
                    break;
                }
            }
        }

        result
    }

    pub fn normalize_traces(&mut self, net_number: i32) -> bool {
        if self.normalize_suppressed_net_nos.contains(&net_number) {
            return false;
        }

        let mut result = false;
        let mut something_changed = true;
        let mut iteration_count = 0;

        while something_changed {
            iteration_count += 1;

            if iteration_count > super::basic_board::MAX_NORMALIZE_ITERATIONS {
                self.normalize_suppressed_net_nos.insert(net_number);
                break;
            }

            something_changed = false;
            let net_traces: Vec<i32> = self
                .items()
                .filter(|i| i.contains_net(net_number) && i.trace().is_some())
                .map(|i| i.id)
                .collect();

            for id in net_traces {
                if !self.is_on_board(id) {
                    continue;
                }

                if self.normalize_trace(id, None)
                    || (self.item(id).is_some_and(|i| !i.is_user_fixed())
                        && self.remove_if_cycle(id))
                {
                    something_changed = true;
                    result = true;
                }
            }
        }

        result
    }

    pub fn connectable_items(&self, net_number: i32) -> Vec<Arc<Item>> {
        self.items()
            .filter(|i| {
                matches!(
                    i.kind,
                    ItemKind::Pin(_)
                        | ItemKind::Via(_)
                        | ItemKind::PolylineTrace(_)
                        | ItemKind::ConductionArea(_)
                ) && i.net_numbers.contains(&net_number)
            })
            .cloned()
            .collect()
    }

    pub fn conduction_areas(&self) -> Vec<Arc<Item>> {
        self.items()
            .filter(|i| i.is_conduction_area())
            .cloned()
            .collect()
    }

    pub fn generate_snapshot(&mut self) {
        self.item_list.generate_snapshot();
        self.components.generate_snapshot();
    }

    pub fn pop_snapshot(&mut self) -> bool {
        let item_popped = self.item_list.pop_snapshot();
        let component_popped = self.components.pop_snapshot();

        item_popped && component_popped
    }

    pub fn undo(&mut self, changed_nets: Option<&mut BTreeSet<i32>>) -> bool {
        self.components.undo();
        let mut cancelled = Vec::new();
        let mut restored = Vec::new();
        let result = self
            .item_list
            .undo(Some(&mut cancelled), Some(&mut restored));
        self.apply_undo_redo_side_effects(&cancelled, &restored, changed_nets);

        result
    }

    pub fn redo(&mut self, changed_nets: Option<&mut BTreeSet<i32>>) -> bool {
        self.components.redo();
        let mut cancelled = Vec::new();
        let mut restored = Vec::new();
        let result = self
            .item_list
            .redo(Some(&mut cancelled), Some(&mut restored));
        self.apply_undo_redo_side_effects(&cancelled, &restored, changed_nets);

        result
    }

    fn apply_undo_redo_side_effects(
        &mut self,
        cancelled: &[NodeId],
        restored: &[NodeId],
        mut changed_nets: Option<&mut BTreeSet<i32>>,
    ) {
        for &node in cancelled {
            let item = Arc::clone(self.item_list.object(node));

            for tree in self.search_tree_manager.trees_mut() {
                tree.remove(item.id);
            }

            self.communication.observers.notify_deleted(item.id);

            if let Some(nets) = changed_nets.as_deref_mut() {
                nets.extend(item.net_numbers.iter().copied());
            }
        }

        for &node in restored {
            let item = Arc::clone(self.item_list.object(node));
            self.search_tree_manager_insert(item.id);
            self.clear_autoroute_info(item.id);
            self.communication.observers.notify_new(&item);

            if let Some(nets) = changed_nets.as_deref_mut() {
                nets.extend(item.net_numbers.iter().copied());
            }
        }
    }

    pub fn check_trace_segment_points(
        &mut self,
        from_point: &Point,
        to_point: &Point,
        check: TraceSegmentCheck,
    ) -> f64 {
        if from_point == to_point {
            return 0.0;
        }

        let Ok(current_polyline) = Polyline::between(from_point, to_point) else {
            return 0.0;
        };

        if current_polyline.lines.len() < 3 {
            return 0.0;
        }

        self.check_trace_segment(&LineSegment::new(&current_polyline, 1), check)
    }

    pub fn check_trace_segment(
        &mut self,
        line_segment: &LineSegment,
        check: TraceSegmentCheck,
    ) -> f64 {
        let check_polyline = line_segment.to_polyline();

        if check_polyline.lines.len() != 3 {
            return 0.0;
        }

        let default_tree = self.search_tree_manager.default_tree();
        let tree_index = if default_tree.is_clearance_compensation_used()
            && default_tree.compensated_clearance_class != check.clearance_class
        {
            Some(self.uncompensated_tree_index())
        } else {
            None
        };
        let default_tree = match tree_index {
            Some(i) => &self.search_tree_manager.trees()[i],
            None => self.search_tree_manager.default_tree(),
        };

        let query_half_width = check.trace_half_width
            + default_tree.clearance_compensation_value(self, check.clearance_class, check.layer);
        let Some(shape_to_check) = check_polyline.offset_shape(query_half_width, 0) else {
            return 0.0;
        };
        let from_point = line_segment.start_point_approx();
        let to_point = line_segment.end_point_approx();
        let line_length = to_point.distance(from_point);
        let mut ok_length = f64::from(i32::MAX);

        for entry in default_tree.overlapping_tree_entries_with_clearance(
            self,
            &shape_to_check,
            check.layer,
            check.net_numbers,
            check.clearance_class,
        ) {
            let current_obstacle = &entry.item;

            if let ItemKind::BoardOutline(outline) = &current_obstacle.kind
                && outline.exempts_trace(
                    current_obstacle,
                    self,
                    entry.shape_index,
                    check.net_numbers,
                )
            {
                continue;
            }

            if check.only_not_shovable_obstacles
                && current_obstacle.is_routable()
                && !current_obstacle.is_shove_fixed()
            {
                continue;
            }

            let Some(current_obstacle_shape) =
                default_tree.tree_shape(self, current_obstacle, entry.shape_index)
            else {
                continue;
            };
            let (current_offset_shape, shorten_value) =
                if default_tree.is_clearance_compensation_used() {
                    (shape_to_check.clone(), f64::from(query_half_width))
                } else {
                    let clearance_value = self.clearance_value(
                        current_obstacle.clearance_class as i32,
                        check.clearance_class,
                        check.layer,
                    );

                    (
                        shape_to_check.offset(f64::from(clearance_value)),
                        f64::from(check.trace_half_width + clearance_value),
                    )
                };
            let intersection = current_obstacle_shape.intersection(&current_offset_shape);

            if intersection.is_empty() {
                continue;
            }

            let nearest_obstacle_point = intersection.nearest_point_approx(from_point);
            let projection =
                from_point.scalar_product(to_point, nearest_obstacle_point) / line_length;
            let projection = (projection - shorten_value - 1.0).max(0.0);

            if projection < ok_length {
                ok_length = projection;

                if ok_length <= 0.0 {
                    return 0.0;
                }
            }
        }

        ok_length
    }

    fn uncompensated_tree_index(&mut self) -> usize {
        if let Some(i) = self
            .search_tree_manager
            .trees()
            .iter()
            .position(|t| t.compensated_clearance_class == 0 && t.variant == TreeVariant::Plain)
        {
            return i;
        }

        let mut tree = ShapeSearchTree::new(TreeVariant::Plain, 0);

        for item in self.items() {
            let shapes = tree.calculate_tree_shapes(self, item);
            let masks = crate::facade::shape_masks(self, item, shapes.len());
            tree.insert(item.id, shapes, &masks);
        }

        self.search_tree_manager.add_tree(tree)
    }

    pub fn connect_to_trace(
        &mut self,
        from_point: IntPoint,
        to_trace_item: &Item,
        pen_half_width: i32,
        clearance_class: i32,
    ) -> bool {
        let Some(to_trace) = to_trace_item.trace() else {
            return false;
        };
        let from = Point::Int(from_point);

        if to_trace.polyline.contains(&from) {
            return true;
        }

        let Some(projection_line) = to_trace.polyline.projection_line(&from) else {
            return false;
        };
        let connection_line = projection_line.to_polyline();

        if connection_line.lines.len() != 3 {
            return false;
        }

        let trace_layer = to_trace.layer;
        let net_numbers = to_trace_item.net_numbers.clone();

        if !self.check_polyline_trace(
            &connection_line,
            trace_layer,
            pen_half_width,
            &net_numbers,
            clearance_class.max(0) as usize,
        ) {
            return false;
        }

        for i in 0..connection_line.corner_count() {
            self.join_changed_area(connection_line.corner_approx(i), trace_layer);
        }

        self.insert_trace(
            connection_line,
            trace_layer,
            pen_half_width,
            &net_numbers,
            clearance_class.max(0) as usize,
            FixedState::Unfixed,
        );

        for corner in [to_trace.first_corner(), to_trace.last_corner()] {
            if from == corner {
                continue;
            }

            if let Some(tail) = self.trace_tail(&corner, trace_layer, &net_numbers)
                && !tail.is_user_fixed()
            {
                self.remove_item(tail.id);
            }
        }

        true
    }

    pub fn move_drill_item(&mut self, id: i32, vector: IntVector) {
        let Some(drill_item) = self.item(id).cloned() else {
            return;
        };
        let Some(old_center) = drill_item.drill_center(self) else {
            return;
        };
        let mut contact_trace_info: Vec<(i32, i32, usize)> = Vec::new();

        for contact in drill_item.normal_contacts(self).values() {
            if let Some(trace) = contact.trace()
                && !contact_trace_info.iter().any(|t| t.0 == trace.layer)
            {
                contact_trace_info.push((trace.layer, trace.half_width, contact.clearance_class));
            }
        }

        contact_trace_info.sort_by_key(|t| std::cmp::Reverse(t.0));

        self.item_list.save_for_undo(&drill_item.key());
        self.search_tree_manager_remove(id);

        if let Some(item) = self.item_list.get_mut(&drill_item.key()) {
            let item = Arc::make_mut(item);

            if let ItemKind::Via(via) = &mut item.kind {
                via.center = via.center.translate_by(vector);
                via.clear_derived_data();
            }
        }

        self.search_tree_manager_insert(id);
        self.notify_changed(id);

        let new_center = old_center.translate_by(vector);
        let add_corner = match self.rules.trace_angle_restriction() {
            AngleRestriction::NinetyDegree => old_center.ninety_degree_corner(new_center, true),
            AngleRestriction::FortyfiveDegree => {
                old_center.fortyfive_degree_corner(new_center, true)
            }
            _ => None,
        };
        let mut connect_points = vec![Point::Int(old_center)];
        connect_points.extend(add_corner.map(Point::Int));
        connect_points.push(Point::Int(new_center));

        for (layer, half_width, clearance_class) in contact_trace_info {
            if let Ok(polyline) = Polyline::from_corners(&connect_points) {
                self.insert_trace(
                    polyline,
                    layer,
                    half_width,
                    &drill_item.net_numbers,
                    clearance_class,
                    FixedState::Unfixed,
                );
            }
        }
    }

    pub fn change_trace(&mut self, id: i32, new_polyline: Polyline) {
        let Some(item) = self.item(id).cloned() else {
            return;
        };
        let trace = item.trace().expect("trace item");
        self.additional_update_after_change(id);
        self.item_list.save_for_undo(&item.key());

        let old_lines = &trace.polyline.lines;
        let new_lines = &new_polyline.lines;
        let last_index = new_lines.len().min(old_lines.len());
        // the original compares Line references: equal values from new objects must not keep tree entries
        let Some(index_of_first_different_line) =
            (0..last_index).find(|&i| !new_lines[i].is_same_object(&old_lines[i]))
        else {
            return;
        };
        let Some(index_of_last_different_line) = (1..=last_index)
            .find(|&i| {
                !new_lines[new_lines.len() - i].is_same_object(&old_lines[old_lines.len() - i])
            })
            .map(|i| new_lines.len() - i)
        else {
            return;
        };
        let keep_at_start_count = index_of_first_different_line.saturating_sub(2);
        let keep_at_end_count = new_lines
            .len()
            .saturating_sub(index_of_last_different_line + 3);

        self.change_trace_entries(id, &new_polyline, keep_at_start_count, keep_at_end_count);
        self.set_trace_polyline(id, new_polyline);
        self.notify_changed(id);

        let clip_shape = self.changed_area.as_ref().map(|a| a.area(trace.layer));
        self.normalize_trace(id, clip_shape.as_ref());
    }

    pub fn pull_tight_trace(&mut self, id: i32, pull_tight_algo: &mut TraceTightener) -> bool {
        let Some(item) = self.item(id).cloned() else {
            return false;
        };
        let Some(trace) = item.trace() else {
            return false;
        };

        if item.is_shove_fixed() || !item.nets_normal() {
            return false;
        }

        if !pull_tight_algo.only_net_no_arr.is_empty()
            && !item.nets_equal(&pull_tight_algo.only_net_no_arr)
        {
            return false;
        }

        if let Some(&net_number) = item.net_numbers.first()
            && !self
                .rules
                .nets
                .get(net_number)
                .is_some_and(|n| self.rules.net_classes.get(n.net_class()).pull_tight())
        {
            return false;
        }

        if item.trace_has_interior_contacts(self) {
            let pieces = self.split_at_returning_pieces(id, &item.interior_junctions(self), false);

            if self.is_on_board(id) || pieces.len() <= 1 {
                return false;
            }

            for piece in pieces {
                if self.is_on_board(piece)
                    && self
                        .item(piece)
                        .is_some_and(|p| !p.trace_has_interior_contacts(self))
                {
                    self.pull_tight_trace(piece, pull_tight_algo);
                }
            }

            return true;
        }

        let contact_pins = self.touching_pins_at_end_corners(&item);

        if let Some(new_lines) = pull_tight_algo.pull_tight_polyline(
            self,
            &trace.polyline,
            TraceParams {
                layer: trace.layer,
                half_width: trace.half_width,
                net_numbers: &item.net_numbers,
                clearance_class: item.clearance_class as i32,
            },
            Some(contact_pins),
        ) {
            self.change_trace(id, new_lines);

            return true;
        }

        let angle_restriction = self.rules.trace_angle_restriction();

        if angle_restriction == AngleRestriction::NinetyDegree
            || self.rules.pin_edge_to_turn_dist() <= 0.0
        {
            return false;
        }

        let pin_fixed = self.swap_connection_to_pin(id, true)
            || self.swap_connection_to_pin(id, false)
            || self.correct_connection_to_pin(id, true, angle_restriction)
            || self.correct_connection_to_pin(id, false, angle_restriction);

        if pin_fixed {
            self.pull_tight_trace(id, pull_tight_algo);
        }

        pin_fixed
    }

    pub fn split_traces_at_junctions(&mut self) {
        let mut junctions: BTreeMap<i32, Vec<Point>> = BTreeMap::new();
        let mut bridges = Vec::new();

        for item in self.items() {
            let Some(trace) = item.trace() else {
                continue;
            };

            for (corner, contacts) in [
                (trace.first_corner(), item.trace_start_contacts(self)),
                (trace.last_corner(), item.trace_end_contacts(self)),
            ] {
                for contact in contacts.values().filter(|c| c.trace().is_some()) {
                    if contact.is_deletion_forbidden(self) {
                        bridges.extend(self.bridge_onto_grid(item, contact, &corner));
                        continue;
                    }

                    junctions
                        .entry(contact.id)
                        .or_default()
                        .push(corner.clone());
                }
            }
        }

        for (bridge, layer, half_width, net_numbers, clearance_class) in bridges {
            self.insert_trace_without_cleaning(
                bridge,
                layer,
                half_width,
                &net_numbers,
                clearance_class,
                FixedState::Unfixed,
            );
        }

        for (id, points) in junctions {
            self.split_at_returning_pieces(id, &points, true);
        }
    }

    fn bridge_onto_grid(
        &self,
        item: &Item,
        wire: &Item,
        junction: &Point,
    ) -> Option<(Polyline, i32, i32, Vec<i32>, usize)> {
        let (trace, wire) = (item.trace()?, wire.trace()?);

        if matches!(junction, Point::Int(_)) {
            return None;
        }

        let exact = junction.to_float();
        let saved = Point::from(exact.round());

        if wire.is_connection_point(&saved) {
            return None;
        }

        let (left, bottom) = (exact.x.floor() as i32, exact.y.floor() as i32);

        (1..wire.polyline.lines.len() - 1).find_map(|i| {
            let segment = LineSegment::new(&wire.polyline, i);
            let start = segment.split_line(junction)?;
            let end = [(0, 0), (1, 0), (0, 1), (1, 1)]
                .into_iter()
                .find_map(|(x, y)| {
                    segment.split_line(&Point::Int(IntPoint::new(left + x, bottom + y)))
                })
                .unwrap_or_else(|| {
                    let [to_start, to_end] = [i - 1, i]
                        .map(|corner| wire.polyline.corner(corner).to_float().distance(exact));

                    wire.polyline.lines[if to_start < to_end { i - 1 } else { i + 1 }]
                });

            Some((
                Polyline::from_lines(vec![start, wire.polyline.lines[i], end]),
                trace.layer,
                trace.half_width.min(wire.half_width),
                item.net_numbers.to_vec(),
                item.clearance_class,
            ))
        })
    }

    fn split_at_returning_pieces(
        &mut self,
        id: i32,
        points: &[Point],
        inside_pads: bool,
    ) -> Vec<i32> {
        let mut pieces = vec![id];

        for point in points {
            let index = pieces.iter().position(|&piece| {
                self.item(piece).and_then(|i| i.trace()).is_some_and(|t| {
                    *point != t.first_corner()
                        && *point != t.last_corner()
                        && t.centre_line_contains(point)
                })
            });

            let Some(index) = index else {
                continue;
            };
            let Some(split) = self.split_trace_at(pieces[index], point, inside_pads) else {
                continue;
            };
            let split_ids: Vec<i32> = split.iter().flatten().map(|i| i.id).collect();

            if split_ids.is_empty() {
                continue;
            }

            pieces.remove(index);
            pieces.extend(split_ids);
        }

        pieces
    }

    pub fn move_drill_item_shoving(
        &mut self,
        drill_item: &Arc<Item>,
        vector: IntVector,
        depths: ShoveDepths,
        tidy_width: i32,
        pull_tight_accuracy: i32,
        pull_tight_time_limit: i32,
    ) -> bool {
        self.clear_shove_failing_obstacle();

        for contact in drill_item.normal_contacts(self).values() {
            if contact.fixed_state == FixedState::ShoveFixed {
                self.set_fixed_state(contact.id, FixedState::Unfixed);
            }
        }

        let (mut tidy_region, calculate_tidy_region) = if tidy_width < i32::MAX {
            (Some(IntOctagon::EMPTY), tidy_width > 0)
        } else {
            (None, false)
        };

        self.start_marking_changed_area();

        if !drill_item_mover::insert(self, drill_item, vector, depths, tidy_region.as_mut()) {
            return false;
        }

        if calculate_tidy_region {
            tidy_region = tidy_region.map(|r| r.enlarge(f64::from(tidy_width)));
        }

        let opt_net_no_arr: &[i32] = if depths.max_recursion_depth <= 0 {
            &drill_item.net_numbers
        } else {
            &[]
        };

        self.opt_changed_area(OptChangedAreaRequest {
            only_net_no_arr: opt_net_no_arr,
            clip_shape: tidy_region,
            accuracy: pull_tight_accuracy,
            trace_costs: None,
            stoppable: None,
            time_limit: pull_tight_time_limit,
            keep_point: None,
            keep_point_layer: 0,
        });

        true
    }

    pub fn forced_via(&mut self, request: ForcedViaRequest) -> bool {
        self.clear_shove_failing_obstacle();
        self.start_marking_changed_area();

        let result = forced_via_inserter::insert(
            self,
            forced_via_inserter::ViaRequest {
                via_info: request.via_info,
                location: request.location,
                net_numbers: request.net_numbers,
                trace_pen_half_width_arr: Some(request.trace_pen_half_width_arr),
                trace_clearance_class: request.trace_clearance_class,
                attach_smd_allowed: None,
            },
            ShoveDepths::new(request.max_recursion_depth, request.max_via_recursion_depth),
        );

        if result {
            let tidy_clip_shape = (request.tidy_width < i32::MAX).then(|| {
                request
                    .location
                    .surrounding_octagon()
                    .enlarge(f64::from(request.tidy_width))
            });
            let opt_net_no_arr: &[i32] = if request.max_recursion_depth <= 0 {
                request.net_numbers
            } else {
                &[]
            };

            self.opt_changed_area(OptChangedAreaRequest {
                only_net_no_arr: opt_net_no_arr,
                clip_shape: tidy_clip_shape,
                accuracy: request.pull_tight_accuracy,
                trace_costs: None,
                stoppable: None,
                time_limit: request.pull_tight_time_limit,
                keep_point: None,
                keep_point_layer: 0,
            });
        }

        result
    }

    pub fn insert_forced_trace_segment(
        &mut self,
        from_corner: &Point,
        to_corner: &Point,
        request: ForcedTraceRequest,
        time_limit: Option<&dyn TimeBudget>,
    ) -> Option<ForcedTraceEnd> {
        if from_corner == to_corner {
            return Some(ForcedTraceEnd::End);
        }

        let insert_polyline = Polyline::between(from_corner, to_corner).ok()?;

        self.insert_forced_trace_polyline(&insert_polyline, request, time_limit)
    }

    fn shove_shape(&self, shape: TileShape) -> TileShape {
        if self.rules.trace_angle_restriction() == AngleRestriction::NinetyDegree {
            TileShape::Box(shape.bounding_box())
        } else {
            shape
        }
    }

    pub fn check_forced_trace_polyline(
        &mut self,
        polyline: &Polyline,
        half_width: i32,
        target: ShoveTarget,
        depths: ShoveDepths,
    ) -> bool {
        let compensated_half_width = half_width
            + self
                .search_tree_manager
                .default_tree()
                .clearance_compensation_value(self, target.clearance_class, target.layer);
        let trace_shapes =
            polyline.offset_shapes_between(compensated_half_width, 0, polyline.lines.len() - 1);

        for (i, shape) in trace_shapes.into_iter().enumerate() {
            let current_trace_shape = self.shove_shape(shape);
            let from_side = ShapeEntrySide::from_polyline(polyline, i + 1, &current_trace_shape);

            if !trace_shover::check(
                self,
                &current_trace_shape,
                Some(from_side),
                None,
                target,
                depths,
                None,
            ) {
                return false;
            }
        }

        true
    }

    pub fn insert_forced_trace_polyline(
        &mut self,
        polyline: &Polyline,
        request: ForcedTraceRequest,
        time_limit: Option<&dyn TimeBudget>,
    ) -> Option<ForcedTraceEnd> {
        self.clear_shove_failing_obstacle();

        if polyline.lines.len() < 3 {
            return None;
        }

        let from_corner = polyline.first_corner();
        let to_corner = polyline.last_corner();

        if from_corner == to_corner {
            return Some(ForcedTraceEnd::End);
        }

        if !matches!(from_corner, Point::Int(_)) || !matches!(to_corner, Point::Int(_)) {
            return Some(ForcedTraceEnd::Start);
        }

        self.start_marking_changed_area();

        let layer = request.layer;
        let net_numbers = request.net_numbers;
        let target = ShoveTarget {
            layer,
            net_numbers,
            clearance_class: request.clearance_class,
        };
        let picked_items = self.picked_traces(&from_corner, layer);
        let picked_trace = if picked_items.len() == 1 {
            picked_items.into_iter().next().filter(|t| {
                t.nets_equal(net_numbers)
                    && t.trace()
                        .is_some_and(|tr| tr.half_width == request.half_width)
                    && t.clearance_class as i32 == request.clearance_class
            })
        } else {
            None
        };
        let compensated_half_width = request.half_width
            + self
                .search_tree_manager
                .default_tree()
                .clearance_compensation_value(self, request.clearance_class, layer);
        let mut new_polyline = match trace_shover::spring_over_obstacles(
            self,
            polyline,
            compensated_half_width,
            layer,
            net_numbers,
            request.clearance_class,
            None,
        ) {
            SpringOver::Failed => return Some(ForcedTraceEnd::Start),
            SpringOver::Unchanged => polyline.clone(),
            SpringOver::Changed(p) => p,
        };
        let combine_with_picked = |p: &Polyline| match &picked_trace {
            Some(t) => p.combine(Some(&t.trace().expect("trace item").polyline)),
            None => p.clone(),
        };
        let mut combined_polyline = combine_with_picked(&new_polyline);

        if combined_polyline.lines.len() < 3 {
            return Some(ForcedTraceEnd::Start);
        }

        let start_shape_no = combined_polyline
            .lines
            .len()
            .saturating_sub(new_polyline.lines.len());
        let trace_shapes = combined_polyline.offset_shapes_between(
            compensated_half_width,
            start_shape_no,
            combined_polyline.lines.len() - 1,
        );
        let trace_shape_count = trace_shapes.len();
        let mut last_shape_no = trace_shape_count;
        let depths = request.depths;

        for (i, shape) in trace_shapes.iter().enumerate() {
            let current_trace_shape = self.shove_shape(shape.clone());
            let from_side = ShapeEntrySide::from_polyline(
                &combined_polyline,
                combined_polyline.corner_count() - trace_shape_count - 1 + i,
                &current_trace_shape,
            );

            if request.with_check
                && !trace_shover::check(
                    self,
                    &current_trace_shape,
                    Some(from_side),
                    None,
                    target,
                    depths,
                    time_limit,
                )
            {
                last_shape_no = i;
                break;
            }

            if !trace_shover::insert(
                self,
                &current_trace_shape,
                Some(from_side),
                target,
                None,
                depths,
            ) {
                return None;
            }
        }

        let mut new_corner = to_corner.clone();
        let mut reached_end = true;

        if last_shape_no < trace_shape_count {
            let mut last_trace_shape = self.shove_shape(trace_shapes[last_shape_no].clone());
            let sample_width = 2 * self.min_trace_half_width();
            let last_corner = new_polyline.corner_approx(last_shape_no + 1);
            let prev_last_corner = new_polyline.corner_approx(last_shape_no);
            let last_segment_length = last_corner.distance(prev_last_corner);

            if last_segment_length > 100.0 * f64::from(sample_width) {
                return Some(ForcedTraceEnd::Start);
            }

            let mut shape_index =
                combined_polyline.corner_count() - trace_shape_count - 1 + last_shape_no;

            if last_segment_length > f64::from(sample_width) {
                new_polyline = match new_polyline.shorten(
                    new_polyline.lines.len() - (trace_shape_count - last_shape_no - 1),
                    f64::from(sample_width),
                ) {
                    Ok(p) => p,
                    Err(_) => return Some(ForcedTraceEnd::Start),
                };
                let current_last_corner = new_polyline.last_corner();

                if !matches!(current_last_corner, Point::Int(_)) {
                    return Some(ForcedTraceEnd::Start);
                }

                new_corner = current_last_corner;
                reached_end = false;
                combined_polyline = combine_with_picked(&new_polyline);

                if combined_polyline.lines.len() < 3 {
                    return Some(ForcedTraceEnd::Partial(new_corner));
                }

                shape_index = combined_polyline.lines.len() - 3;
                last_trace_shape = self.shove_shape(
                    combined_polyline.offset_shape(compensated_half_width, shape_index)?,
                );
            }

            let from_side =
                ShapeEntrySide::from_polyline(&combined_polyline, shape_index, &last_trace_shape);

            if !trace_shover::check(
                self,
                &last_trace_shape,
                Some(from_side),
                None,
                target,
                depths,
                time_limit,
            ) {
                return Some(ForcedTraceEnd::Start);
            }

            if !trace_shover::insert(
                self,
                &last_trace_shape,
                Some(from_side),
                target,
                None,
                depths,
            ) {
                return None;
            }
        }

        for i in 0..new_polyline.corner_count() {
            self.join_changed_area(new_polyline.corner_approx(i), layer);
        }

        let mut new_trace = self.insert_trace_without_cleaning(
            new_polyline,
            layer,
            request.half_width,
            net_numbers,
            request.clearance_class.max(0) as usize,
            FixedState::Unfixed,
        );

        if let Some(trace) = &new_trace {
            self.combine_trace(trace.id);
        }

        let tidy_region = (request.tidy_width < i32::MAX).then(|| {
            new_corner
                .surrounding_octagon()
                .enlarge(f64::from(request.tidy_width))
        });
        let opt_net_no_arr: &[i32] = if depths.max_recursion_depth <= 0 {
            net_numbers
        } else {
            &[]
        };
        let mut pull_tight_algo = TraceTightener::new(
            self.rules.trace_angle_restriction(),
            TightenerOptions {
                only_net_no_arr: opt_net_no_arr,
                clip_shape: tidy_region,
                min_translate_dist: request.pull_tight_accuracy,
                stoppable: None,
                time_limit: -1,
                keep_point: Some(new_corner.clone()),
                keep_point_layer: layer,
            },
        );
        let clip_shape = self.changed_area.as_ref().map(|a| a.area(layer));
        let normalize_result = new_trace
            .as_ref()
            .is_some_and(|t| self.normalize_trace(t.id, clip_shape.as_ref()));

        if normalize_result {
            pull_tight_algo.split_traces_at_keep_point(self);
            new_trace = self
                .picked_traces(&new_corner, layer)
                .into_iter()
                .next()
                .filter(|t| t.trace().is_some());
        }

        if request.tidy_width > 0
            && let Some(trace) = new_trace
        {
            self.pull_tight_trace(trace.id, &mut pull_tight_algo);
        }

        Some(if reached_end {
            ForcedTraceEnd::End
        } else {
            ForcedTraceEnd::Partial(new_corner)
        })
    }

    fn picked_traces(&self, location: &Point, layer: i32) -> Vec<Arc<Item>> {
        self.pick_items(location, layer)
            .into_values()
            .filter(|i| i.trace().is_some())
            .collect()
    }

    pub fn opt_changed_area(&mut self, request: OptChangedAreaRequest) {
        if self.changed_area.is_none() {
            return;
        }

        if request.clip_shape != Some(IntOctagon::EMPTY) {
            let mut pull_tight_algo = TraceTightener::new(
                self.rules.trace_angle_restriction(),
                TightenerOptions {
                    only_net_no_arr: request.only_net_no_arr,
                    clip_shape: request.clip_shape,
                    min_translate_dist: request.accuracy,
                    stoppable: request.stoppable,
                    time_limit: request.time_limit,
                    keep_point: request.keep_point,
                    keep_point_layer: request.keep_point_layer,
                },
            );

            if self.deterministic_limits && request.time_limit > 0 {
                pull_tight_algo = pull_tight_algo.with_budget(Box::new(WorkLimit::new(
                    request.time_limit.saturating_mul(10),
                )));
            }

            pull_tight_algo.opt_changed_area(self, request.trace_costs);
        }

        self.changed_area = None;
    }

    pub fn remove_items_and_pull_tight(
        &mut self,
        items: &[Arc<Item>],
        tidy_width: i32,
        pull_tight_accuracy: i32,
    ) -> bool {
        let mut result = true;
        let (mut tidy_region, calculate_tidy_region) = if tidy_width < i32::MAX {
            (Some(IntOctagon::EMPTY), tidy_width > 0)
        } else {
            (None, false)
        };

        self.start_marking_changed_area();
        let mut changed_nets = BTreeSet::new();

        for current_item in items {
            if current_item.is_deletion_forbidden(self) || current_item.is_user_fixed() {
                result = false;
                continue;
            }

            for i in 0..current_item.tile_shape_count(self) {
                let Some(current_shape) = current_item.tile_shape(self, i) else {
                    continue;
                };
                let layer = current_item.shape_layer(self, i);

                if let Some(area) = self.changed_area.as_mut() {
                    area.join_shape(&current_shape, layer);
                }

                if calculate_tidy_region
                    && let (Some(region), Some(octagon)) =
                        (tidy_region.as_mut(), current_shape.bounding_octagon())
                {
                    *region = region.union_octagon(&octagon);
                }
            }

            self.remove_item(current_item.id);
            changed_nets.extend(current_item.net_numbers.iter().copied());
        }

        for net_number in changed_nets {
            self.combine_traces(net_number);
        }

        if calculate_tidy_region {
            tidy_region = tidy_region.map(|r| r.enlarge(f64::from(tidy_width)));
        }

        self.opt_changed_area(OptChangedAreaRequest {
            only_net_no_arr: &[],
            clip_shape: tidy_region,
            accuracy: pull_tight_accuracy,
            trace_costs: None,
            stoppable: None,
            time_limit: PULL_TIGHT_TIME_LIMIT,
            keep_point: None,
            keep_point_layer: 0,
        });

        result
    }

    pub fn cutout_trace(&mut self, trace_id: i32, shape: &TileShape, clearance_class: i32) {
        ShapeTraceEntries::cutout_trace(self, trace_id, shape, clearance_class);
    }
}
