// ported from: board/model/items/ConductionArea.java

use oxitrace_geometry::{Point, TileShape};

use super::{Item, ItemKind, ItemSet, ObstacleArea, insert_into};
use crate::facade::BasicBoard;

#[derive(Clone, Debug)]
pub struct ConductionArea {
    pub area: ObstacleArea,
    pub is_obstacle: bool,
}

impl ConductionArea {
    pub fn joins_ends_of(&self) -> bool {
        true
    }

    pub fn touches_end_of(&self) -> bool {
        true
    }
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
