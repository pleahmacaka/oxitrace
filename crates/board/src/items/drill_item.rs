// ported from: board/model/items/DrillItem.java

use std::sync::Arc;

use oxitrace_geometry::{IntBox, IntPoint, Point, Shape, TileShape};

use super::{Item, ItemKind, ItemSet, Pin, insert_into};
use crate::facade::BasicBoard;
use crate::library::Padstack;

impl Item {
    pub fn drill_center(&self, board: &BasicBoard) -> Option<IntPoint> {
        match &self.kind {
            ItemKind::Pin(p) => p.center(self, board),
            ItemKind::Via(v) => Some(v.center),
            _ => None,
        }
    }

    pub fn drill_center_point(&self, board: &BasicBoard) -> Option<Point> {
        self.drill_center(board).map(Point::Int)
    }

    pub fn padstack<'a>(&self, board: &'a BasicBoard) -> Option<&'a Padstack> {
        match &self.kind {
            ItemKind::Pin(p) => p.padstack(self, board),
            ItemKind::Via(v) => board.library.padstacks.as_ref()?.get(v.padstack_id),
            _ => None,
        }
    }

    fn is_placed_on_front(&self, board: &BasicBoard) -> bool {
        match &self.kind {
            ItemKind::Pin(_) => Pin::placed_on_front(self, board),
            _ => true,
        }
    }

    pub(crate) fn drill_first_layer(&self, board: &BasicBoard) -> i32 {
        let Some(padstack) = self.padstack(board) else {
            return 0;
        };

        if self.is_placed_on_front(board) || padstack.placed_absolute {
            padstack.from_layer()
        } else {
            padstack.board_layer_count() as i32 - padstack.to_layer() - 1
        }
    }

    pub(crate) fn drill_last_layer(&self, board: &BasicBoard) -> i32 {
        let Some(padstack) = self.padstack(board) else {
            return 0;
        };

        if self.is_placed_on_front(board) || padstack.placed_absolute {
            padstack.to_layer()
        } else {
            padstack.board_layer_count() as i32 - padstack.from_layer() - 1
        }
    }

    pub(crate) fn drill_shape_layer(&self, board: &BasicBoard, index: usize) -> i32 {
        let from_layer = self.drill_first_layer(board);
        let to_layer = self.drill_last_layer(board);
        let index = (index as i32).min(to_layer - from_layer);

        from_layer + index
    }

    pub(crate) fn drill_tile_shape_count(&self, board: &BasicBoard) -> usize {
        self.padstack(board)
            .map_or(0, |p| (p.to_layer() - p.from_layer() + 1).max(0) as usize)
    }

    pub fn drill_shape(&self, board: &BasicBoard, index: usize) -> Option<Shape> {
        let shapes = match &self.kind {
            ItemKind::Pin(p) => p.shapes(self, board),
            ItemKind::Via(v) => v.shapes(self, board),
            _ => return None,
        };

        shapes.get(index).cloned().flatten()
    }

    pub(crate) fn drill_bounding_box(&self, board: &BasicBoard) -> IntBox {
        let mut result = IntBox::EMPTY;

        for i in 0..self.drill_tile_shape_count(board) {
            if let Some(shape) = self.drill_shape(board, i) {
                result = result.union(&shape.bounding_box());
            }
        }

        result
    }

    pub fn drill_shape_on_layer(&self, board: &BasicBoard, layer: i32) -> Option<Shape> {
        let from_layer = self.drill_first_layer(board);

        if layer < from_layer || layer > self.drill_last_layer(board) {
            return None;
        }

        self.drill_shape(board, (layer - from_layer) as usize)
    }

    pub fn drill_tree_shape_on_layer(&self, board: &BasicBoard, layer: i32) -> Option<TileShape> {
        let from_layer = self.drill_first_layer(board);

        if layer < from_layer || layer > self.drill_last_layer(board) {
            return None;
        }

        board.search_tree_manager.default_tree().tree_shape(
            board,
            self,
            (layer - from_layer) as usize,
        )
    }

    pub fn contains_copper(&self, board: &BasicBoard, point: &Point, layer: i32) -> bool {
        if layer < self.first_layer(board) || layer > self.last_layer(board) {
            return false;
        }

        self.drill_shape(board, (layer - self.first_layer(board)) as usize)
            .is_some_and(|s| s.contains(point))
    }

    pub(crate) fn pin_normal_contacts(&self, board: &BasicBoard) -> ItemSet {
        let mut result = self.drill_normal_contacts(board);

        if self.component_id == 0 {
            return result;
        }

        for other in self.copper_overlapping_pins(board, |o| o.shares_net(self)) {
            insert_into(&mut result, &other);
        }

        result
    }

    pub fn copper_overlapping_pins(
        &self,
        board: &BasicBoard,
        accept: impl Fn(&Item) -> bool,
    ) -> Vec<Arc<Item>> {
        let bounds = self.bounding_box(board);
        let candidates = board
            .search_tree_manager
            .default_tree()
            .overlapping_objects(board, &TileShape::Box(bounds), -1);
        let mut result = Vec::new();

        for other in candidates.values() {
            if !other.is_pin()
                || other.id == self.id
                || !accept(other)
                || !other.shares_layer(self, board)
                || !bounds.intersects(&other.bounding_box(board))
            {
                continue;
            }

            let overlaps = (0..self.tile_shape_count(board)).any(|i| {
                let mine = self.drill_shape(board, i);

                (0..other.tile_shape_count(board)).any(|j| {
                    let theirs = other.drill_shape(board, j);

                    match (&mine, &theirs) {
                        (Some(mine), Some(theirs)) => {
                            self.shape_layer(board, i) == other.shape_layer(board, j)
                                && mine.intersects(theirs)
                        }
                        _ => false,
                    }
                })
            });

            if overlaps {
                result.push(Arc::clone(other));
            }
        }

        result
    }

    pub(crate) fn drill_normal_contacts(&self, board: &BasicBoard) -> ItemSet {
        let drill_center = self.drill_center_point(board);
        let mut result = ItemSet::new();
        let Some(center) = drill_center else {
            return result;
        };
        let search_shape = TileShape::Box(TileShape::from_point(&center));
        let overlaps = board.overlapping_objects(&search_shape, -1);

        if self.is_pin() {
            for layer in self.first_layer(board)..=self.last_layer(board) {
                let Some(layer_shape) = self.drill_tree_shape_on_layer(board, layer) else {
                    continue;
                };

                for current in board.overlapping_objects(&layer_shape, layer).values() {
                    if current.is_conduction_area() && current.overlaps_copper_of(board, self) {
                        insert_into(&mut result, current);
                    }
                }
            }
        }

        for current in overlaps.values() {
            if current.id == self.id
                || !current.shares_net(self)
                || !current.shares_layer(self, board)
            {
                continue;
            }

            let contact = match &current.kind {
                ItemKind::PolylineTrace(t) => {
                    center == t.first_corner() || center == t.last_corner() || t.contains(&center)
                }
                ItemKind::Pin(_) | ItemKind::Via(_) => {
                    Some(&center) == current.drill_center_point(board).as_ref()
                }
                ItemKind::ConductionArea(c) => c
                    .area
                    .area(current, board)
                    .is_some_and(|a| a.contains(&center)),
                _ => false,
            };

            if contact {
                insert_into(&mut result, current);
            }
        }

        result
    }

    pub(crate) fn drill_contact_point_with_drill(
        &self,
        other: &Item,
        board: &BasicBoard,
    ) -> Option<Point> {
        let center = self.drill_center_point(board);

        if self.shares_layer(other, board) && center == other.drill_center_point(board) {
            return center;
        }

        None
    }

    pub(crate) fn drill_contact_point_with_trace(
        &self,
        trace: &Item,
        board: &BasicBoard,
    ) -> Option<Point> {
        if !self.shares_layer(trace, board) {
            return None;
        }

        let center = self.drill_center_point(board)?;

        trace
            .trace()
            .is_some_and(|t| t.contains(&center))
            .then_some(center)
    }
}
