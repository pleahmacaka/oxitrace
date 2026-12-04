// ported from: board/model/items/ComponentOutline.java

use std::cell::OnceCell;

use oxitrace_geometry::{Area, Vector};

use super::Item;
use super::obstacle_area::transformed_area;
use crate::facade::BasicBoard;

#[derive(Clone, Debug)]
pub struct ComponentOutline {
    pub relative_area: Area,
    pub is_front: bool,
    pub translation: Vector,
    pub rotation_in_degree: f64,
    pub is_courtyard: bool,
    pub is_fabrication: bool,
    pub is_closed: bool,
    absolute_area: OnceCell<Option<Area>>,
}

impl ComponentOutline {
    pub fn new(
        relative_area: Area,
        is_front: bool,
        translation: Vector,
        rotation_in_degree: f64,
        is_courtyard: bool,
        is_fabrication: bool,
        is_closed: bool,
    ) -> ComponentOutline {
        ComponentOutline {
            relative_area,
            is_front,
            translation,
            rotation_in_degree,
            is_courtyard,
            is_fabrication,
            is_closed,
            absolute_area: OnceCell::new(),
        }
    }

    pub fn layer(&self, board: &BasicBoard) -> i32 {
        if self.is_front {
            0
        } else {
            board.layer_count() - 1
        }
    }

    pub fn area(&self, item: &Item, board: &BasicBoard) -> Option<&Area> {
        self.absolute_area
            .get_or_init(|| {
                transformed_area(
                    &self.relative_area,
                    item.component_id,
                    !self.is_front,
                    self.rotation_in_degree,
                    &self.translation,
                    board,
                )
            })
            .as_ref()
    }
}
