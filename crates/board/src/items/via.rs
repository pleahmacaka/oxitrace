// ported from: board/model/items/Via.java

use std::cell::OnceCell;

use oxitrace_geometry::{IntPoint, Point, Shape};

use super::Item;
use crate::facade::BasicBoard;

#[derive(Clone, Debug)]
pub struct Via {
    pub padstack_id: i32,
    pub center: IntPoint,
    pub attach_allowed: bool,
    shapes: OnceCell<Vec<Option<Shape>>>,
}

impl Via {
    pub fn new(padstack_id: i32, center: IntPoint, attach_allowed: bool) -> Via {
        Via {
            padstack_id,
            center,
            attach_allowed,
            shapes: OnceCell::new(),
        }
    }

    pub fn clear_derived_data(&mut self) {
        self.shapes = OnceCell::new();
    }

    pub fn shapes(&self, item: &Item, board: &BasicBoard) -> &[Option<Shape>] {
        self.shapes.get_or_init(|| {
            let Some(padstack) = board
                .library
                .padstacks
                .as_ref()
                .and_then(|p| p.get(self.padstack_id))
            else {
                return Vec::new();
            };
            let shape_count = (padstack.to_layer() - padstack.from_layer() + 1).max(0) as usize;
            let first_layer = item.drill_first_layer(board);
            let translate_vector = Point::Int(self.center).difference_by(&Point::ZERO);

            (0..shape_count)
                .map(|i| {
                    padstack
                        .shape(i as i32 + first_layer)
                        .and_then(|s| s.shape().translate_by(&translate_vector).ok())
                })
                .collect()
        })
    }
}
