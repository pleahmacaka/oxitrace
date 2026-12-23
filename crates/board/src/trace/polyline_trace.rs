// ported from: board/trace/PolylineTrace.java

use std::sync::Arc;

use oxitrace_geometry::{IntBox, IntOctagon, Line, LineSegment, Point, Polyline, Side};

use crate::facade::BasicBoard;
use crate::items::{Item, ItemKind};

#[derive(Clone, Debug)]
pub struct PolylineTrace {
    pub polyline: Polyline,
    pub layer: i32,
    pub half_width: i32,
}

impl PolylineTrace {
    pub fn first_corner(&self) -> Point {
        self.polyline.corner(0)
    }

    pub fn last_corner(&self) -> Point {
        self.polyline.corner(self.polyline.lines.len() - 2)
    }

    pub fn corner_count(&self) -> usize {
        self.polyline.lines.len() - 1
    }

    pub fn tile_shape_count(&self) -> usize {
        self.polyline.lines.len().saturating_sub(2)
    }

    pub fn bounding_box(&self) -> IntBox {
        self.polyline
            .bounding_box()
            .offset(f64::from(self.half_width))
    }

    pub fn contains(&self, point: &Point) -> bool {
        if point.is_infinite() {
            return false;
        }

        if *point == self.first_corner() || *point == self.last_corner() {
            return true;
        }

        if !point.is_contained_in(&self.bounding_box()) {
            return false;
        }

        self.polyline.contains(point)
    }

    pub fn centre_line_contains(&self, point: &Point) -> bool {
        let lines = &self.polyline.lines;

        for i in 1..lines.len().saturating_sub(1) {
            if lines[i].side_of(point) != Side::Collinear {
                continue;
            }

            let from_start = lines[i - 1].side_of(point);
            let from_end = lines[i + 1].side_of(point);

            if (from_start == Side::Collinear
                || from_start == lines[i - 1].side_of(&self.polyline.corner(i)))
                && (from_end == Side::Collinear
                    || from_end == lines[i + 1].side_of(&self.polyline.corner(i - 1)))
            {
                return true;
            }
        }

        false
    }

    pub fn is_connection_point(&self, point: &Point) -> bool {
        *point == self.first_corner()
            || *point == self.last_corner()
            || self.centre_line_contains(point)
    }
}

fn trace_of(item: &Item) -> &PolylineTrace {
    item.trace().expect("trace item")
}

impl BasicBoard {
    pub fn combine_trace(&mut self, id: i32) -> bool {
        let mut something_changed = false;

        while self.is_on_board(id) && (self.combine_at_start(id) || self.combine_at_end(id)) {
            something_changed = true;
            self.notify_changed(id);
            self.additional_update_after_change(id);
        }

        something_changed
    }

    fn combine_at_start(&mut self, id: i32) -> bool {
        self.combine_trace_end(id, true)
    }

    fn combine_at_end(&mut self, id: i32) -> bool {
        self.combine_trace_end(id, false)
    }

    fn combine_trace_end(&mut self, id: i32, at_start: bool) -> bool {
        let Some(this_item) = self.item(id).cloned() else {
            return false;
        };
        let this = trace_of(&this_item);
        let corner = if at_start {
            this.first_corner()
        } else {
            this.last_corner()
        };
        let mut contacts = this_item.trace_normal_contacts_at(self, &corner, false);
        contacts.retain(|_, c| !c.is_conduction_area());

        if contacts.len() != 1 {
            return false;
        }

        let mut other_item: Option<Arc<Item>> = None;
        let mut reverse_order = false;

        for current in contacts.values() {
            let ItemKind::PolylineTrace(other) = &current.kind else {
                continue;
            };

            if other.layer == this.layer
                && current.nets_equal(&this_item.net_numbers)
                && other.half_width == this.half_width
                && current.fixed_state == this_item.fixed_state
                && !current.is_deletion_forbidden(self)
                && !this_item.is_deletion_forbidden(self)
            {
                let (same, opposite) = if at_start {
                    (other.last_corner(), other.first_corner())
                } else {
                    (other.first_corner(), other.last_corner())
                };

                if corner == same {
                    other_item = Some(Arc::clone(current));
                    break;
                } else if corner == opposite {
                    reverse_order = true;
                    other_item = Some(Arc::clone(current));
                    break;
                }
            }
        }

        let Some(other_item) = other_item else {
            return false;
        };
        let other = trace_of(&other_item);

        self.item_list.save_for_undo(&this_item.key());

        let this_lines = &this.polyline.lines;
        let other_lines: Vec<Line> = if reverse_order {
            other
                .polyline
                .lines
                .iter()
                .rev()
                .map(Line::opposite)
                .collect()
        } else {
            other.polyline.lines.clone()
        };
        let (first_lines, second_lines) = if at_start {
            (&other_lines, this_lines)
        } else {
            (this_lines, &other_lines)
        };
        let skip_line = first_lines[first_lines.len() - 2].is_equal_or_opposite(&second_lines[1]);
        let mut new_line_count = this_lines.len() + other_lines.len() - 2;

        if skip_line {
            new_line_count -= 1;
        }

        let mut join_pos = first_lines.len() - 1;

        if skip_line {
            join_pos -= 1;
        }

        let mut new_lines = Vec::with_capacity(new_line_count);
        new_lines.extend_from_slice(&first_lines[..first_lines.len() - 1]);
        new_lines.truncate(join_pos);
        new_lines.extend_from_slice(&second_lines[1..]);

        let joined_polyline = Polyline::from_lines(new_lines);
        let has_tree_entries = {
            let tree = self.search_tree_manager.default_tree();

            tree.has_leaves(this_item.id) && tree.has_leaves(other_item.id)
        };

        if joined_polyline.lines.len() != new_line_count || !has_tree_entries {
            self.replace_trace_geometry(id, joined_polyline);
        } else {
            let mut to_no = first_lines.len();

            if skip_line {
                to_no -= 1;
            }

            let from_entry_no = first_lines.len() as i32 - 3;

            if at_start {
                self.merge_entries_in_front(
                    &other_item,
                    &this_item,
                    &joined_polyline,
                    from_entry_no,
                    to_no,
                );
            } else {
                self.merge_entries_at_end(
                    &other_item,
                    &this_item,
                    &joined_polyline,
                    from_entry_no,
                    to_no,
                );
            }

            self.search_tree_manager.clear_entries(other_item.id);
            self.set_trace_polyline(id, joined_polyline);
        }

        if self
            .item(id)
            .is_some_and(|i| trace_of(i).polyline.lines.len() < 3)
        {
            self.remove_item(id);
        }

        self.remove_item(other_item.id);
        self.join_changed_area(corner.to_float(), this.layer);

        true
    }

    pub(crate) fn set_trace_polyline(&mut self, id: i32, polyline: Polyline) {
        if let Some(item) = self.item_list.get_mut(&std::cmp::Reverse(id)) {
            let item = Arc::make_mut(item);

            if let Some(trace) = item.trace_mut() {
                trace.polyline = polyline;
            }
        }
    }

    fn replace_trace_geometry(&mut self, id: i32, polyline: Polyline) {
        self.search_tree_manager_remove(id);
        self.set_trace_polyline(id, polyline);
        self.search_tree_manager_insert(id);
    }

    pub fn split_trace(
        &mut self,
        this_item: Arc<Item>,
        clip_shape: Option<&IntOctagon>,
    ) -> Vec<Arc<Item>> {
        let mut result: Vec<Arc<Item>> = Vec::new();
        let id = this_item.id;

        if !this_item.nets_normal() {
            result.push(this_item);

            return result;
        }

        let this = trace_of(&this_item);
        let mut own_trace_split = false;

        for i in 0..this.polyline.lines.len().saturating_sub(2) {
            if let Some(clip) = clip_shape {
                let segment = LineSegment::new(&this.polyline, i + 1);

                if !clip.intersects_box(&segment.bounding_box()) {
                    continue;
                }
            }

            let Some(current_shape) = self
                .search_tree_manager
                .default_tree()
                .tree_shape(self, &this_item, i)
            else {
                continue;
            };
            let current_segment = LineSegment::new(&this.polyline, i + 1);
            let mut entries = self
                .search_tree_manager
                .default_tree()
                .overlapping_tree_entries(self, &current_shape, this.layer, &[]);
            let mut position = 0;

            while position < entries.len() {
                if !self.is_on_board(id) {
                    return result;
                }

                let found_item = Arc::clone(&entries[position].item);
                let found_index = entries[position].shape_index;
                position += 1;

                if found_item.id == this_item.id {
                    if found_index + 1 >= i && found_index <= i + 1 {
                        continue;
                    }

                    if i < found_index {
                        if this.polyline.corner(i + 1) == this.polyline.corner(found_index) {
                            continue;
                        }
                    } else if this.polyline.corner(found_index + 1) == this.polyline.corner(i) {
                        continue;
                    }
                }

                if !found_item.shares_net(&this_item) {
                    continue;
                }

                match &found_item.kind {
                    ItemKind::PolylineTrace(found_trace) => {
                        let found_segment =
                            LineSegment::new(&found_trace.polyline, found_index + 1);
                        let intersecting_lines = found_segment.intersection(&current_segment);
                        let mut split_pieces: Vec<Arc<Item>> = Vec::new();
                        let mut found_trace_split = false;

                        if found_item.id != this_item.id {
                            for line in &intersecting_lines {
                                let Some(pieces) = self.split_trace_line(
                                    found_item.id,
                                    found_index + 1,
                                    line,
                                    false,
                                ) else {
                                    continue;
                                };

                                for piece in pieces.into_iter().flatten() {
                                    found_trace_split = true;
                                    split_pieces.push(piece);
                                }

                                if found_trace_split {
                                    entries.extend(
                                        self.search_tree_manager
                                            .default_tree()
                                            .overlapping_tree_entries(
                                                self,
                                                &current_shape,
                                                this.layer,
                                                &[],
                                            ),
                                    );
                                    position = 0;
                                    break;
                                }
                            }

                            if !found_trace_split {
                                split_pieces.push(Arc::clone(&found_item));
                            }
                        }

                        for line in &current_segment.intersection(&found_segment) {
                            let Some(pieces) = self.split_trace_line(id, i + 1, line, false) else {
                                continue;
                            };

                            own_trace_split = true;

                            for piece in pieces.into_iter().flatten() {
                                let piece_result = self.split_trace(piece, clip_shape);
                                result.extend(piece_result);
                            }

                            break;
                        }

                        if found_trace_split || own_trace_split {
                            for piece in &split_pieces {
                                self.remove_if_cycle(piece.id);
                            }

                            let result_pieces: Vec<i32> = result.iter().map(|r| r.id).collect();

                            for piece in result_pieces {
                                self.remove_if_cycle(piece);
                            }
                        }

                        if own_trace_split {
                            break;
                        }
                    }
                    ItemKind::Pin(_) | ItemKind::Via(_) => {
                        if let Some(split_point) = found_item.drill_center_point(self)
                            && current_segment.contains(&split_point)
                        {
                            let split_direction =
                                current_segment.line().direction().turn_45_degree(2);

                            if let Ok(split_line) =
                                Line::with_direction(&split_point, &split_direction)
                            {
                                self.split_trace_line(id, i + 1, &split_line, false);
                            }
                        }
                    }
                    ItemKind::ConductionArea(_) => {
                        if this_item.is_user_fixed() {
                            continue;
                        }

                        if !this_item.ignore_cycles_with_areas(self)
                            && this_item
                                .trace_start_contacts(self)
                                .contains_key(&found_item.key())
                            && this_item
                                .trace_end_contacts(self)
                                .contains_key(&found_item.key())
                            && found_item.joins_ends_of(self, this_item.id)
                        {
                            self.remove_item(id);

                            return result;
                        }
                    }
                    _ => {}
                }
            }

            if own_trace_split {
                break;
            }
        }

        if !own_trace_split {
            result.push(this_item);
        }

        if result.len() > 1 {
            for item in &result {
                self.additional_update_after_change(item.id);
            }
        }

        result
    }

    pub fn split_trace_at_point(
        &mut self,
        id: i32,
        point: &Point,
    ) -> Option<[Option<Arc<Item>>; 2]> {
        self.split_trace_at(id, point, false)
    }

    pub(crate) fn split_trace_at(
        &mut self,
        id: i32,
        point: &Point,
        inside_pads: bool,
    ) -> Option<[Option<Arc<Item>>; 2]> {
        let this_item = self.item(id).cloned()?;
        let this = trace_of(&this_item);

        for i in 0..this.polyline.lines.len().saturating_sub(2) {
            let segment = LineSegment::new(&this.polyline, i + 1);

            if let Some(split_line) = segment.split_line(point)
                && let Some(result) = self.split_trace_line(id, i + 1, &split_line, inside_pads)
            {
                return Some(result);
            }
        }

        None
    }

    fn split_trace_line(
        &mut self,
        id: i32,
        line_index: usize,
        new_end_line: &Line,
        inside_pads: bool,
    ) -> Option<[Option<Arc<Item>>; 2]> {
        let this_item = self.item(id).cloned()?;

        if this_item.is_deletion_forbidden(self) {
            return None;
        }

        let this = trace_of(&this_item);
        let [first, second] = this.polyline.split(line_index, new_end_line)?;

        if !inside_pads
            && self.split_inside_drill_pad_prohibited(&this_item, line_index, new_end_line)
        {
            return None;
        }

        self.remove_item(id);

        let first = self.insert_trace_without_cleaning(
            first,
            this.layer,
            this.half_width,
            &this_item.net_numbers,
            this_item.clearance_class,
            this_item.fixed_state,
        );
        let second = self.insert_trace_without_cleaning(
            second,
            this.layer,
            this.half_width,
            &this_item.net_numbers,
            this_item.clearance_class,
            this_item.fixed_state,
        );

        Some([first, second])
    }

    fn split_inside_drill_pad_prohibited(
        &self,
        this_item: &Item,
        line_index: usize,
        line: &Line,
    ) -> bool {
        let this = trace_of(this_item);
        let intersection = this.polyline.lines[line_index].intersection(line);
        let mut pad_found = false;

        for current in self.pick_items(&intersection, this.layer).values() {
            if !current.shares_net(this_item) {
                continue;
            }

            match &current.kind {
                ItemKind::Pin(_) => {
                    if current.drill_center_point(self).as_ref() == Some(&intersection) {
                        return false;
                    }

                    pad_found = true;
                }
                ItemKind::PolylineTrace(t)
                    if (current.id != this_item.id && t.first_corner() == intersection)
                        || t.last_corner() == intersection =>
                {
                    return false;
                }
                _ => {}
            }
        }

        pad_found
    }

    pub fn normalize_trace(&mut self, id: i32, clip_shape: Option<&IntOctagon>) -> bool {
        match self.item(id).cloned() {
            Some(item) => self.normalize_trace_recu(item, clip_shape, 0),
            None => false,
        }
    }

    fn normalize_trace_recu(
        &mut self,
        trace: Arc<Item>,
        clip_shape: Option<&IntOctagon>,
        depth: u32,
    ) -> bool {
        if depth > MAX_NORMALIZATION_DEPTH {
            return false;
        }

        let split_pieces = self.split_trace(trace, clip_shape);
        let mut result = split_pieces.len() != 1;

        for piece in &split_pieces {
            if !self.is_on_board(piece.id) {
                continue;
            }

            let trace_combined = self.combine_trace(piece.id);
            let current = self
                .item(piece.id)
                .cloned()
                .unwrap_or_else(|| Arc::clone(piece));
            let current_trace = trace_of(&current);

            if current_trace.corner_count() == 2
                && current_trace.first_corner() == current_trace.last_corner()
            {
                if !current.is_deletion_forbidden(self) {
                    self.remove_item(piece.id);
                    result = true;
                }
            } else if trace_combined {
                self.normalize_trace_recu(current, clip_shape, depth + 1);
                result = true;
            }
        }

        result
    }
}

const MAX_NORMALIZATION_DEPTH: u32 = 16;
