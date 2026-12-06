// ported from: board/model/items/ConductionArea.java

use std::collections::BTreeSet;
use std::sync::Arc;

use oxitrace_geometry::{Point, TileShape};

use super::{Item, ItemKind, ItemSet, ObstacleArea, insert_into};
use crate::facade::BasicBoard;

#[derive(Clone, Debug)]
pub struct ConductionArea {
    pub area: ObstacleArea,
    pub is_obstacle: bool,
}

impl Item {
    fn conduction_layer(&self) -> i32 {
        self.obstacle_area().map_or(0, |a| a.layer)
    }

    fn conduction_contact_points(&self, object: &Item, board: &BasicBoard) -> Option<Vec<Point>> {
        if object.id == self.id || !object.shares_net(self) || !object.shares_layer(self, board) {
            return None;
        }

        match &object.kind {
            ItemKind::PolylineTrace(t) => Some(vec![t.first_corner(), t.last_corner()]),
            ItemKind::Via(_) => Some(vec![object.drill_center_point(board)?]),
            _ => None,
        }
    }

    fn is_pin_candidate(&self, object: &Item, board: &BasicBoard) -> bool {
        object.is_pin() && object.shares_net(self) && object.shares_layer(self, board)
    }

    fn is_contact_in_tile(&self, object: &Item, tile: &TileShape, board: &BasicBoard) -> bool {
        if self.is_pin_candidate(object, board) {
            return object
                .drill_tree_shape_on_layer(board, self.conduction_layer())
                .is_some_and(|d| tile.intersection(&d).dimension() == 2);
        }

        self.conduction_contact_points(object, board)
            .is_some_and(|points| points.iter().any(|p| tile.contains(p)))
    }

    pub(crate) fn conduction_area_normal_contacts(&self, board: &BasicBoard) -> ItemSet {
        let tree = board.search_tree_manager.default_tree();
        let layer = self.conduction_layer();
        let overlaps = tree.overlapping_objects_with_point_in(
            board,
            self,
            layer,
            |o| self.conduction_contact_points(o, board),
            |o| self.is_pin_candidate(o, board),
        );

        if let Some(overlaps) = overlaps {
            return overlaps;
        }

        let mut result = ItemSet::new();

        for i in 0..self.tile_shape_count(board) {
            let Some(tile) = tree.tree_shape(board, self, i) else {
                continue;
            };

            for current in board.overlapping_objects(&tile, layer).values() {
                if self.is_contact_in_tile(current, &tile, board) {
                    insert_into(&mut result, current);
                }
            }
        }

        result
    }

    pub fn overlaps_copper_of(&self, board: &BasicBoard, drill_item: &Item) -> bool {
        if !self.is_pin_candidate(drill_item, board) {
            return false;
        }

        let layer = self.conduction_layer();
        let tree = board.search_tree_manager.default_tree();
        let Some(drill_shape) = drill_item.drill_tree_shape_on_layer(board, layer) else {
            return false;
        };

        if !tree.has_entries(self.id) {
            return (0..self.tile_shape_count(board)).any(|i| {
                tree.tree_shape(board, self, i)
                    .is_some_and(|t| t.intersection(&drill_shape).dimension() == 2)
            });
        }

        tree.overlapping_tree_entries(board, &drill_shape, layer, &[])
            .iter()
            .any(|entry| {
                entry.item.id == self.id
                    && tree
                        .tree_shape(board, self, entry.shape_index)
                        .is_some_and(|t| t.intersection(&drill_shape).dimension() == 2)
            })
    }
}

impl Item {
    pub fn is_fractured(&self, board: &BasicBoard) -> bool {
        self.is_conduction_area() && board.fracture_result(self).is_fractured()
    }

    pub fn touches_end_of(&self, board: &BasicBoard, trace_id: i32, first: bool) -> bool {
        board
            .fracture_result(self)
            .end_islands(trace_id, first)
            .is_none_or(|islands| !islands.is_empty())
    }

    pub fn joins_ends_of(&self, board: &BasicBoard, trace_id: i32) -> bool {
        let result = board.fracture_result(self);

        if !result.is_fractured() {
            return true;
        }

        let (Some(first), Some(last)) = (
            result.end_islands(trace_id, true),
            result.end_islands(trace_id, false),
        ) else {
            return true;
        };

        first.iter().any(|a| last.contains(a))
    }

    pub fn reaches_pin_of_net(self: &Arc<Self>, board: &BasicBoard, net_number: i32) -> bool {
        self.connected_set(board, net_number)
            .values()
            .any(|item| item.is_pin())
    }

    pub fn is_floating_fragment(self: &Arc<Self>, board: &BasicBoard, net_number: i32) -> bool {
        if self.is_fractured(board) {
            return !self.has_pin_on_any_island(board, net_number);
        }

        !self.reaches_pin_of_net(board, net_number)
    }

    pub fn has_pin_on_any_island(&self, board: &BasicBoard, net_number: i32) -> bool {
        let result = board.fracture_result(self);

        result.is_fractured()
            && result
                .island_items
                .iter()
                .flatten()
                .any(|item| item.is_pin() && (net_number <= 0 || item.contains_net(net_number)))
    }

    pub fn has_unreached_pin_island(&self, board: &BasicBoard, connected: &ItemSet) -> bool {
        let result = board.fracture_result(self);

        result.is_fractured()
            && result
                .island_items
                .iter()
                .flatten()
                .any(|item| item.is_pin() && !connected.contains_key(&item.key()))
    }

    pub fn collect_pins_on_fractured_islands(&self, board: &BasicBoard, out: &mut Vec<Arc<Item>>) {
        let result = board.fracture_result(self);

        if !result.is_fractured() {
            return;
        }

        for island in &result.island_items {
            if let Some(pin) = island.iter().find(|item| item.is_pin()) {
                out.push(Arc::clone(pin));
            }
        }
    }

    pub(crate) fn fractured_connected_set_recu(
        &self,
        board: &BasicBoard,
        result: &mut ItemSet,
        net_number: i32,
    ) -> bool {
        let fracture = board.fracture_result(self);

        if !fracture.is_fractured() {
            return false;
        }

        let mut reached: BTreeSet<usize> = BTreeSet::new();

        for item in result.values() {
            if item.id != self.id && item.shares_net(self) && item.shares_layer(self, board) {
                for (island, members) in fracture.island_items.iter().enumerate() {
                    if members.iter().any(|m| m.id == item.id) {
                        reached.insert(island);
                    }
                }
            }
        }

        if reached.is_empty() {
            reached.insert(0);
        }

        for island in reached {
            for item in &fracture.island_items[island] {
                if item.id != self.id
                    && (net_number <= 0 || item.contains_net(net_number))
                    && result.insert(item.key(), Arc::clone(item)).is_none()
                {
                    item.connected_set_recu(board, result, net_number);
                }
            }
        }

        true
    }

    pub(crate) fn add_later_reached_islands(
        board: &BasicBoard,
        result: &mut ItemSet,
        net_number: i32,
    ) {
        let mut changed = true;

        while changed {
            changed = false;
            let fractured: Vec<Arc<Item>> = result
                .values()
                .filter(|item| item.is_fractured(board))
                .cloned()
                .collect();

            for area in fractured {
                let fracture = board.fracture_result(&area);

                for island in &fracture.island_items {
                    let reached = island
                        .iter()
                        .any(|item| item.id != area.id && result.contains_key(&item.key()));

                    if !reached {
                        continue;
                    }

                    for item in island {
                        if item.id != area.id
                            && (net_number <= 0 || item.contains_net(net_number))
                            && result.insert(item.key(), Arc::clone(item)).is_none()
                        {
                            item.connected_set_recu(board, result, net_number);
                            changed = true;
                        }
                    }
                }
            }
        }
    }

    pub(crate) fn fractured_is_cycle_recu(
        &self,
        board: &BasicBoard,
        visited_items: &mut ItemSet,
        search_item: i32,
        come_from_item: i32,
        ignore_areas: bool,
    ) -> Option<bool> {
        let fracture = board.fracture_result(self);

        if !fracture.is_fractured() {
            return None;
        }

        let mut from_islands: Option<BTreeSet<i32>> = None;
        let start_islands = if come_from_item == search_item {
            fracture.end_islands(come_from_item, true)
        } else {
            None
        };

        if let Some(start_islands) = start_islands {
            let from: BTreeSet<i32> = start_islands.iter().copied().collect();

            if fracture
                .end_islands(come_from_item, false)
                .is_some_and(|last| last.iter().any(|i| from.contains(i)))
            {
                return Some(true);
            }

            from_islands = Some(from);
        } else {
            let islands = fracture.islands_of(come_from_item);

            if !islands.is_empty() {
                from_islands = Some(islands.into_iter().collect());
            } else if fracture.trace_end_islands.contains_key(&come_from_item) {
                return Some(false);
            }
        }

        for contact in self.normal_contacts(board).values() {
            if contact.id == come_from_item {
                continue;
            }

            if let Some(from) = &from_islands
                && !from
                    .iter()
                    .any(|&i| fracture.island_contains(i, contact.id))
            {
                continue;
            }

            if contact.id == search_item {
                return Some(true);
            }

            if visited_items
                .insert(contact.key(), Arc::clone(contact))
                .is_none()
                && contact.is_cycle_recu(board, visited_items, search_item, self.id, ignore_areas)
            {
                return Some(true);
            }
        }

        Some(false)
    }
}
