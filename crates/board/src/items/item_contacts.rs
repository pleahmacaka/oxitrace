// ported from: board/model/items/Item.java

use oxitrace_geometry::{Point, TileShape};

use super::{Item, ItemKind, ItemSet, insert_into};
use crate::facade::BasicBoard;

impl Item {
    pub fn is_connectable(&self) -> bool {
        matches!(
            self.kind,
            ItemKind::Pin(_)
                | ItemKind::Via(_)
                | ItemKind::PolylineTrace(_)
                | ItemKind::ConductionArea(_)
        )
    }

    pub fn tile_shape(&self, board: &BasicBoard, index: usize) -> Option<TileShape> {
        board
            .search_tree_manager
            .default_tree()
            .tree_shape(board, self, index)
    }

    pub fn all_contacts(&self, board: &BasicBoard, layer: i32) -> ItemSet {
        let mut result = ItemSet::new();

        if !self.is_connectable() {
            return result;
        }

        for i in 0..self.tile_shape_count(board) {
            if self.shape_layer(board, i) != layer {
                continue;
            }

            let Some(shape) = self.tile_shape(board, i) else {
                continue;
            };

            for current in board.overlapping_objects(&shape, layer).values() {
                if current.id != self.id && current.is_connectable() && current.shares_net(self) {
                    insert_into(&mut result, current);
                }
            }
        }

        result
    }

    pub fn is_tail(&self, board: &BasicBoard) -> bool {
        match &self.kind {
            ItemKind::PolylineTrace(_) => {
                !self.trace_has_contact_at(board, true) || !self.trace_has_contact_at(board, false)
            }
            ItemKind::Via(_) => {
                let contacts = self.normal_contacts(board);
                let mut layers = contacts
                    .values()
                    .map(|c| (c.first_layer(board), c.last_layer(board)));
                let Some(first) = layers.next() else {
                    return true;
                };

                layers.all(|l| l == first)
            }
            _ => false,
        }
    }

    fn trace_has_contact_at(&self, board: &BasicBoard, first: bool) -> bool {
        let contacts = if first {
            self.trace_start_contacts(board)
        } else {
            self.trace_end_contacts(board)
        };

        contacts.values().any(|c| match &c.kind {
            ItemKind::ConductionArea(_) => c.touches_end_of(board, self.id, first),
            _ => true,
        })
    }

    pub fn interior_junctions(&self, board: &BasicBoard) -> Vec<Point> {
        let Some(trace) = self.trace() else {
            return Vec::new();
        };
        let first = trace.first_corner();
        let last = trace.last_corner();
        let mut result: Vec<Point> = Vec::new();

        for contact in self.normal_contacts(board).values() {
            if let Some(point) = self.normal_contact_point(contact, board)
                && point != first
                && point != last
                && !result.contains(&point)
            {
                result.push(point);
            }
        }

        result
    }

    pub fn obstacle_area_convex_pieces(&self, board: &BasicBoard) -> Option<Vec<TileShape>> {
        self.obstacle_area()?.split_to_convex(self, board)
    }

    pub fn drill_min_width(&self, board: &BasicBoard) -> f64 {
        let mut min_width = f64::from(i32::MAX);

        for layer in self.first_layer(board)..=self.last_layer(board) {
            if board
                .layer_structure
                .layers
                .get(layer as usize)
                .is_some_and(|l| !l.is_signal)
            {
                continue;
            }

            if let Some(shape) = self.drill_shape_on_layer(board, layer) {
                let bounding_box = shape.bounding_box();
                min_width = min_width
                    .min(f64::from(bounding_box.width()))
                    .min(f64::from(bounding_box.height()));
            }
        }

        min_width
    }
}
