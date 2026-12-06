// ported from: board/searchtree/ShapeTraceEntries.java

use std::sync::Arc;

use oxitrace_geometry::{FloatPoint, Line, Polyline, PolylineShapeOps, TileShape};

use crate::facade::BasicBoard;
use crate::items::{Item, ItemKind};
use crate::structure::{FixedState, ShapeEntrySide};

const C_OFFSET_ADD: f64 = 1.0;

#[derive(Clone, Debug)]
struct EntryPoint {
    trace: Arc<Item>,
    trace_line_no: usize,
    entry_approx: FloatPoint,
    edge_index: usize,
    stack_level: i32,
    next: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct ShapeTraceEntries {
    pub shove_via_list: Vec<Arc<Item>>,
    shape: TileShape,
    layer: i32,
    own_net_nos: Vec<i32>,
    clearance_class: i32,
    from_side: Option<ShapeEntrySide>,
    entries: Vec<EntryPoint>,
    list_anchor: Option<usize>,
    trace_piece_count: i32,
    max_stack_level: i32,
    shape_contains_trace_tails: bool,
    found_obstacle: Option<Arc<Item>>,
}

fn net_nos_equal(net_nos1: &[i32], net_nos2: &[i32]) -> bool {
    net_nos1.len() == net_nos2.len() && net_nos1.iter().all(|n| net_nos2.contains(n))
}

pub fn trace_offset_shape(
    board: &BasicBoard,
    shape: &TileShape,
    trace_item: &Item,
    clearance_class: i32,
    layer: i32,
) -> TileShape {
    let trace = trace_item.trace().expect("trace item");
    let search_tree = board.search_tree_manager.default_tree();
    let trace_class = trace_item.clearance_class as i32;

    if search_tree.is_clearance_compensation_used() {
        let current_offset = f64::from(
            trace.half_width
                + search_tree.clearance_compensation_value(board, trace_class, trace.layer),
        ) + f64::from(search_tree.additional_clearance(
            board,
            clearance_class,
            trace_class,
            layer,
        )) + C_OFFSET_ADD;

        shape.offset(current_offset)
    } else {
        let cl_offset =
            f64::from(board.clearance_value(trace_class, clearance_class, layer)) + C_OFFSET_ADD;

        shape.offset(f64::from(trace.half_width)).offset(cl_offset)
    }
}

impl ShapeTraceEntries {
    pub fn new(
        shape: TileShape,
        layer: i32,
        own_net_nos: &[i32],
        clearance_class: i32,
        from_side: Option<ShapeEntrySide>,
    ) -> ShapeTraceEntries {
        ShapeTraceEntries {
            shove_via_list: Vec::new(),
            shape,
            layer,
            own_net_nos: own_net_nos.to_vec(),
            clearance_class,
            from_side,
            entries: Vec::new(),
            list_anchor: None,
            trace_piece_count: 0,
            max_stack_level: 0,
            shape_contains_trace_tails: false,
            found_obstacle: None,
        }
    }

    pub fn cutout_trace(
        board: &mut BasicBoard,
        trace_id: i32,
        shape: &TileShape,
        clearance_class: i32,
    ) {
        let Some(trace_item) = board.item(trace_id).cloned() else {
            return;
        };
        let trace = trace_item.trace().expect("trace item");
        let offset_shape =
            trace_offset_shape(board, shape, &trace_item, clearance_class, trace.layer);
        let trace_lines = &trace.polyline;
        let pieces = offset_shape.cutout_polyline(trace_lines);

        if pieces.len() == 1 && pieces[0].lines == trace_lines.lines {
            return;
        }

        if pieces.len() == 2
            && offset_shape.is_outside(&pieces[0].first_corner())
            && offset_shape.is_outside(&pieces[1].last_corner())
        {
            let [start_piece, end_piece] = <[Polyline; 2]>::try_from(pieces).expect("two pieces");
            Self::fast_cutout_trace(board, &trace_item, start_piece, end_piece);
        } else {
            board.remove_item(trace_id);

            for piece in pieces {
                board.insert_trace_without_cleaning(
                    piece,
                    trace.layer,
                    trace.half_width,
                    &trace_item.net_numbers,
                    trace_item.clearance_class,
                    FixedState::Unfixed,
                );
            }
        }
    }

    fn fast_cutout_trace(
        board: &mut BasicBoard,
        trace_item: &Arc<Item>,
        start_piece: Polyline,
        end_piece: Polyline,
    ) {
        let trace = trace_item.trace().expect("trace item");
        board.additional_update_after_change(trace_item.id);
        board.item_list.save_for_undo(&trace_item.key());

        let start_trace = board.new_trace_item(
            start_piece,
            trace.layer,
            trace.half_width,
            &trace_item.net_numbers,
            trace_item.clearance_class,
            FixedState::Unfixed,
        );
        let start_id = start_trace.id;
        board.item_list.insert(Arc::new(start_trace));

        let end_trace = board.new_trace_item(
            end_piece,
            trace.layer,
            trace.half_width,
            &trace_item.net_numbers,
            trace_item.clearance_class,
            FixedState::Unfixed,
        );
        let end_id = end_trace.id;
        board.item_list.insert(Arc::new(end_trace));

        board.reuse_entries_after_cutout(trace_item.id, start_id, end_id);
        board.remove_item(trace_item.id);

        for id in [start_id, end_id] {
            if let Some(item) = board.item(id).cloned() {
                board.communication.observers.notify_new(&item);
            }
        }
    }

    pub fn store_items(
        &mut self,
        board: &BasicBoard,
        items: &[Arc<Item>],
        is_pad_check: bool,
        copper_sharing_allowed: bool,
        hole_only: bool,
    ) -> bool {
        for current_item in items {
            let skip = match &current_item.kind {
                ItemKind::ViaObstacleArea(_) => !is_pad_check,
                ItemKind::ComponentObstacleArea(_) => true,
                ItemKind::WireObstacleArea(_) => is_pad_check,
                _ => false,
            };

            if skip {
                continue;
            }

            let contains_own_net = current_item.shares_net_no(&self.own_net_nos);

            if let ItemKind::ConductionArea(area) = &current_item.kind
                && (contains_own_net || !area.is_obstacle)
            {
                continue;
            }

            if let ItemKind::BoardOutline(outline) = &current_item.kind {
                let blocks = if is_pad_check {
                    outline.blocks_nets(current_item, &self.own_net_nos)
                } else {
                    outline.blocks_trace_at(
                        current_item,
                        board,
                        &self.shape,
                        self.layer,
                        &self.own_net_nos,
                        self.clearance_class,
                    )
                };

                if !blocks {
                    continue;
                }
            }

            if current_item.is_shove_fixed() && !contains_own_net {
                self.found_obstacle = Some(Arc::clone(current_item));
                return false;
            }

            match &current_item.kind {
                ItemKind::Via(_) => {
                    if !contains_own_net {
                        self.shove_via_list.push(Arc::clone(current_item));
                    }
                }
                ItemKind::Pin(pin) if is_pad_check && contains_own_net => {
                    let may_overlap = hole_only
                        || (crate::items::Pin::drill_allowed(current_item, board)
                            && (copper_sharing_allowed || pin.via_may_attach()));

                    if !may_overlap && self.overlaps_copper(board, current_item) {
                        self.found_obstacle = Some(Arc::clone(current_item));
                        return false;
                    }
                }
                ItemKind::PolylineTrace(_) => {
                    if !self.store_trace(board, current_item) {
                        return false;
                    }
                }
                _ => {
                    if contains_own_net {
                        if !copper_sharing_allowed {
                            self.found_obstacle = Some(Arc::clone(current_item));
                            return false;
                        }

                        if is_pad_check
                            && !(current_item.is_pin()
                                && crate::items::Pin::drill_allowed(current_item, board))
                        {
                            self.found_obstacle = Some(Arc::clone(current_item));
                            return false;
                        }
                    } else {
                        self.found_obstacle = Some(Arc::clone(current_item));
                        return false;
                    }
                }
            }
        }

        self.search_from_side();
        self.resort();

        self.calculate_stack_levels()
    }

    fn overlaps_copper(&self, board: &BasicBoard, pin: &Item) -> bool {
        (0..pin.tile_shape_count(board)).any(|i| {
            pin.shape_layer(board, i) == self.layer
                && pin
                    .tile_shape(board, i)
                    .is_some_and(|copper| self.shape.intersection(&copper).dimension() == 2)
        })
    }

    pub fn next_substitute_trace_piece(&mut self, board: &mut BasicBoard) -> Option<Item> {
        let (first, last) = self.pop_piece()?;
        let current_trace = Arc::clone(&self.entries[first].trace);
        let offset_shape = trace_offset_shape(
            board,
            &self.shape,
            &current_trace,
            self.clearance_class,
            self.layer,
        );
        let edge_count = self.shape.border_line_count();
        let first_entry = &self.entries[first];
        let last_entry = &self.entries[last];
        let edge_diff = last_entry.edge_index as i64 - first_entry.edge_index as i64;
        let piece_line_count = (edge_diff + 3).max(2) as usize;
        let mut piece_lines: Vec<Line> = Vec::with_capacity(piece_line_count);
        piece_lines.push(
            first_entry
                .trace
                .trace()
                .expect("trace item")
                .polyline
                .lines[first_entry.trace_line_no],
        );

        let mut current_edge_no = first_entry.edge_index % edge_count;

        for _ in 1..piece_line_count - 1 {
            piece_lines.push(offset_shape.border_line(current_edge_no));
            current_edge_no = if current_edge_no == edge_count - 1 {
                0
            } else {
                current_edge_no + 1
            };
        }

        piece_lines.push(
            last_entry.trace.trace().expect("trace item").polyline.lines[last_entry.trace_line_no],
        );

        let piece_polyline = Polyline::from_lines(piece_lines);

        if piece_polyline.is_empty() {
            return self.next_substitute_trace_piece(board);
        }

        let trace = current_trace.trace().expect("trace item");

        Some(board.new_trace_item(
            piece_polyline,
            self.layer,
            trace.half_width,
            &current_trace.net_numbers,
            current_trace.clearance_class,
            FixedState::Unfixed,
        ))
    }

    pub fn stack_depth(&self) -> i32 {
        self.max_stack_level
    }

    pub fn substitute_trace_count(&self) -> i32 {
        self.trace_piece_count
    }

    pub fn trace_tails_in_shape(&self) -> bool {
        self.shape_contains_trace_tails
    }

    pub fn cutout_traces(&self, board: &mut BasicBoard, items: &[Arc<Item>]) {
        for current_item in items {
            if current_item.trace().is_some() && !current_item.shares_net_no(&self.own_net_nos) {
                Self::cutout_trace(board, current_item.id, &self.shape, self.clearance_class);
            }
        }
    }

    pub fn found_obstacle(&self) -> Option<&Arc<Item>> {
        self.found_obstacle.as_ref()
    }

    fn store_trace(&mut self, board: &BasicBoard, trace_item: &Arc<Item>) -> bool {
        let search_tree = board.search_tree_manager.default_tree();
        let trace = trace_item.trace().expect("trace item");
        let offset_shape = trace_offset_shape(
            board,
            &self.shape,
            trace_item,
            self.clearance_class,
            trace.layer,
        );

        for (line_no, edge_no) in offset_shape.entrance_points(&trace.polyline) {
            let entry_approx = trace.polyline.lines[line_no]
                .intersection_approx(&offset_shape.border_line(edge_no));
            self.insert_entry_point(trace_item, line_no, edge_no, entry_approx);
        }

        if !trace_item.shares_net_no(&self.own_net_nos) {
            if !trace_item.nets_normal() {
                return false;
            }

            let compensated_half_width = trace.half_width
                + search_tree.clearance_compensation_value(
                    board,
                    trace_item.clearance_class as i32,
                    trace.layer,
                );

            for i in 0..2 {
                let end_corner = if i == 0 {
                    trace.first_corner()
                } else {
                    trace.last_corner()
                };

                if !offset_shape.contains(&end_corner) {
                    continue;
                }

                let contact_list = if i == 0 {
                    trace_item.trace_start_contacts(board)
                } else {
                    trace_item.trace_end_contacts(board)
                };
                let mut contact_count = 0;
                let mut store_end_corner = true;

                for contact_item in contact_list.values() {
                    if !contact_item.is_routable() {
                        self.found_obstacle = Some(Arc::clone(contact_item));
                        return false;
                    }

                    if let Some(contact_trace) = contact_item.trace() {
                        if (contact_item.is_shove_fixed()
                            || contact_trace.half_width != trace.half_width)
                            && offset_shape.contains_inside(&end_corner)
                        {
                            self.found_obstacle = Some(Arc::clone(contact_item));
                            return false;
                        }
                    } else if contact_item.is_via() {
                        let Some(via_shape) =
                            contact_item.drill_tree_shape_on_layer(board, self.layer)
                        else {
                            continue;
                        };
                        let mut via_trace_diff =
                            via_shape.smallest_radius() - f64::from(compensated_half_width);
                        let via_clearance = search_tree.additional_clearance(
                            board,
                            contact_item.clearance_class as i32,
                            self.clearance_class,
                            self.layer,
                        );
                        let trace_clearance = search_tree.additional_clearance(
                            board,
                            trace_item.clearance_class as i32,
                            self.clearance_class,
                            self.layer,
                        );

                        if trace_clearance > via_clearance {
                            via_trace_diff += f64::from(via_clearance - trace_clearance);
                        }

                        if via_trace_diff < 0.0 {
                            self.found_obstacle = Some(Arc::clone(contact_item));
                            return false;
                        }

                        if via_trace_diff == 0.0 && !offset_shape.contains_inside(&end_corner) {
                            store_end_corner = false;
                        }
                    }

                    contact_count += 1;
                }

                if contact_count == 1 && store_end_corner {
                    if let Some(projection) = offset_shape.nearest_border_point(&end_corner)
                        && let Some(projection_side) =
                            offset_shape.contains_on_border_line_no(&projection)
                    {
                        let trace_line_segment_no = if i == 0 {
                            0
                        } else {
                            trace.polyline.lines.len() - 1
                        };
                        self.insert_entry_point(
                            trace_item,
                            trace_line_segment_no,
                            projection_side,
                            projection.to_float(),
                        );
                    }
                } else if contact_count != 1 && offset_shape.contains_inside(&end_corner) {
                    self.shape_contains_trace_tails = contact_count == 0;
                    self.found_obstacle = Some(Arc::clone(trace_item));
                    return false;
                }
            }
        }

        self.found_obstacle = Some(Arc::clone(trace_item));

        true
    }

    fn search_from_side(&mut self) {
        if self.from_side.is_some_and(|s| s.no >= 0) {
            return;
        }

        let mut current_node = self.list_anchor;
        let mut current_from_side_no = 0;
        let mut current_entry_approx = None;

        while let Some(node) = current_node {
            let entry = &self.entries[node];

            if entry.trace.shares_net_no(&self.own_net_nos) {
                current_from_side_no = entry.edge_index as i32;
                current_entry_approx = Some(entry.entry_approx);
                break;
            }

            current_node = entry.next;
        }

        self.from_side = Some(ShapeEntrySide {
            no: current_from_side_no,
            border_intersection: current_entry_approx,
        });
    }

    fn resort(&mut self) {
        let edge_count = self.shape.border_line_count();
        let Some(mut from_side) = self.from_side else {
            return;
        };

        if from_side.no < 0 || from_side.no as usize >= edge_count {
            return;
        }

        let from_no = from_side.no as usize;
        let compare_corner1 = self.shape.corner_approx(from_no);
        let compare_corner2 = if from_no == edge_count - 1 {
            self.shape.corner_approx(0)
        } else {
            self.shape.corner_approx(from_no + 1)
        };
        let from_border_line = self.shape.border_line(from_no);
        let mut from_point_dist = 0.0;
        let mut from_point_projection = FloatPoint::ZERO;

        if let Some(border_intersection) = from_side.border_intersection {
            from_point_projection = border_intersection.projection_approx(&from_border_line);
            from_point_dist = from_point_projection.distance_square(compare_corner1);

            if from_point_dist >= compare_corner1.distance_square(compare_corner2) {
                from_side = ShapeEntrySide {
                    no: from_side.no,
                    border_intersection: None,
                };
                self.from_side = Some(from_side);
            }
        }

        let mut current = self.list_anchor;

        while let Some(node) = current {
            let entry = &self.entries[node];

            if entry.edge_index > from_no {
                break;
            }

            if entry.edge_index == from_no {
                if from_side.border_intersection.is_some() {
                    let current_projection =
                        entry.entry_approx.projection_approx(&from_border_line);

                    if current_projection.distance_square(compare_corner1) >= from_point_dist
                        && current_projection.distance_square(from_point_projection)
                            <= current_projection.distance_square(compare_corner1)
                    {
                        break;
                    }
                } else if entry.entry_approx.distance_square(compare_corner2)
                    <= entry.entry_approx.distance_square(compare_corner1)
                {
                    break;
                }
            }

            current = entry.next;
        }

        if let Some(node) = current
            && Some(node) != self.list_anchor
        {
            self.rotate_entry_list_around_anchor(node, edge_count);
        }

        let Some(anchor) = self.list_anchor else {
            return;
        };

        let mut prev = anchor;
        let mut prev_net_nos = self.entries[prev].trace.net_numbers.clone();
        let mut current = self.entries[anchor].next;
        let (mut current_net_numbers, mut next) = match current {
            Some(c) => (
                self.entries[c].trace.net_numbers.clone(),
                self.entries[c].next,
            ),
            None => (Vec::new(), None),
        };
        let mut before_prev = None;

        while let Some(next_node) = next {
            let next_net_nos = self.entries[next_node].trace.net_numbers.clone();

            if net_nos_equal(&prev_net_nos, &current_net_numbers)
                && net_nos_equal(&current_net_numbers, &next_net_nos)
            {
                self.entries[prev].next = Some(next_node);
            } else {
                before_prev = Some(prev);
                prev = current.expect("current entry");
                prev_net_nos = current_net_numbers;
            }

            current_net_numbers = next_net_nos;
            current = Some(next_node);
            next = self.entries[next_node].next;
        }

        if current.is_some() && net_nos_equal(&current_net_numbers, &self.own_net_nos) {
            self.entries[prev].next = None;

            if net_nos_equal(&prev_net_nos, &self.own_net_nos) {
                match before_prev {
                    Some(b) => self.entries[b].next = None,
                    None => self.list_anchor = None,
                }
            }
        }

        if let Some(anchor) = self.list_anchor
            && self.entries[anchor].trace.nets_equal(&self.own_net_nos)
        {
            self.list_anchor = self.entries[anchor].next;

            if let Some(anchor) = self.list_anchor
                && self.entries[anchor].trace.nets_equal(&self.own_net_nos)
            {
                self.list_anchor = self.entries[anchor].next;
            }
        }
    }

    fn calculate_stack_levels(&mut self) -> bool {
        let Some(anchor) = self.list_anchor else {
            return true;
        };

        let mut current_entry = Some(anchor);
        let mut current_net_numbers = self.entries[anchor].trace.net_numbers.clone();
        let mut current_level = if net_nos_equal(&current_net_numbers, &self.own_net_nos) {
            0
        } else {
            1
        };

        while let Some(current) = current_entry {
            if self.entries[current].stack_level < 0 {
                self.trace_piece_count += 1;
                self.entries[current].stack_level = current_level;

                if current_level > self.max_stack_level {
                    if self.max_stack_level > 1 {
                        self.found_obstacle = Some(Arc::clone(&self.entries[current].trace));
                    }

                    self.max_stack_level = current_level;
                }
            }

            let mut check_entry = self.entries[current].next;
            let mut index_of_next_foreign_set = 0;
            let mut index_of_last_occurrence_of_set = 0;
            let mut next_index = 0;
            let mut last_own_entry = None;
            let mut first_foreign_entry = None;

            while let Some(check) = check_entry {
                next_index += 1;

                if net_nos_equal(&self.entries[check].trace.net_numbers, &current_net_numbers) {
                    index_of_last_occurrence_of_set = next_index;
                    last_own_entry = Some(check);
                    self.entries[check].stack_level = self.entries[current].stack_level;
                } else if index_of_next_foreign_set == 0 {
                    index_of_next_foreign_set = next_index;
                    first_foreign_entry = Some(check);
                }

                check_entry = self.entries[check].next;
            }

            if next_index == 0 {
                current_entry = None;
                continue;
            }

            let next_entry;

            if index_of_next_foreign_set != 0
                && index_of_next_foreign_set < index_of_last_occurrence_of_set
            {
                next_entry = first_foreign_entry.expect("foreign entry");

                if self.entries[next_entry].stack_level >= 0 {
                    return false;
                }

                current_level += 1;
            } else if index_of_last_occurrence_of_set != 0 {
                next_entry = last_own_entry.expect("own entry");
            } else {
                next_entry = first_foreign_entry.expect("foreign entry");

                if self.entries[next_entry].stack_level >= 0 {
                    current_level -= 1;

                    if self.entries[next_entry].stack_level != current_level {
                        return false;
                    }
                }
            }

            current_net_numbers = self.entries[next_entry].trace.net_numbers.clone();
            self.entries[current].next = Some(next_entry);
            current_entry = Some(next_entry);
        }

        current_level == 1
    }

    fn pop_piece(&mut self) -> Option<(usize, usize)> {
        let mut first = self.list_anchor?;
        let mut prev_first = None;

        while self.entries[first].stack_level != self.max_stack_level {
            prev_first = Some(first);
            first = self.entries[first].next?;
        }

        let mut last = first;
        let mut after_last = self.entries[first].next;

        while let Some(after) = after_last {
            if self.entries[after].stack_level != self.max_stack_level
                || !self.entries[after]
                    .trace
                    .nets_equal(&self.entries[first].trace.net_numbers)
            {
                break;
            }

            last = after;
            after_last = self.entries[after].next;
        }

        match prev_first {
            Some(p) => self.entries[p].next = after_last,
            None => self.list_anchor = after_last,
        }

        self.max_stack_level = 0;
        let mut current = self.list_anchor;

        while let Some(node) = current {
            self.max_stack_level = self.max_stack_level.max(self.entries[node].stack_level);
            current = self.entries[node].next;
        }

        self.trace_piece_count -= 1;

        if self.entries[first].trace.nets_equal(&self.own_net_nos) {
            return self.pop_piece();
        }

        Some((first, last))
    }

    fn insert_entry_point(
        &mut self,
        trace: &Arc<Item>,
        trace_line_no: usize,
        edge_index: usize,
        entry_approx: FloatPoint,
    ) {
        let mut current_prev = None;
        let mut current_next = self.list_anchor;

        while let Some(next) = current_next {
            let next_entry = &self.entries[next];

            if next_entry.edge_index > edge_index {
                break;
            }

            if next_entry.edge_index == edge_index {
                let prev_corner = self.shape.corner_approx(edge_index);
                let next_corner = if edge_index == self.shape.border_line_count() - 1 {
                    self.shape.corner_approx(0)
                } else {
                    self.shape.corner_approx(edge_index + 1)
                };

                if prev_corner.scalar_product(entry_approx, next_corner)
                    <= prev_corner.scalar_product(next_entry.entry_approx, next_corner)
                {
                    break;
                }
            }

            current_prev = Some(next);
            current_next = next_entry.next;
        }

        let new_entry = self.entries.len();
        self.entries.push(EntryPoint {
            trace: Arc::clone(trace),
            trace_line_no,
            entry_approx,
            edge_index,
            stack_level: -1,
            next: current_next,
        });

        match current_prev {
            Some(p) => self.entries[p].next = Some(new_entry),
            None => self.list_anchor = Some(new_entry),
        }
    }

    fn rotate_entry_list_around_anchor(&mut self, new_anchor: usize, edge_count: usize) {
        let mut prev = new_anchor;

        while let Some(next) = self.entries[prev].next {
            prev = next;
        }

        self.entries[prev].next = self.list_anchor;
        let mut current = self.list_anchor;

        while let Some(node) = current {
            if node == new_anchor {
                break;
            }

            self.entries[node].edge_index += edge_count;
            prev = node;
            current = self.entries[node].next;
        }

        self.entries[prev].next = None;
        self.list_anchor = Some(new_anchor);
    }
}
