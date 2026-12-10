// ported from: board/model/items/ObstacleArea.java

use std::sync::OnceLock;

use oxitrace_geometry::{Area, FloatPoint, IntPoint, TileShape, Vector};

use super::Item;
use crate::facade::BasicBoard;

#[derive(Clone, Debug)]
pub struct ObstacleArea {
    pub name: Option<String>,
    pub relative_area: Area,
    pub layer: i32,
    pub translation: Vector,
    pub rotation_in_degree: f64,
    pub side_changed: bool,
    pub pad_copper: bool,
    absolute_area: OnceLock<Option<Area>>,
}

impl ObstacleArea {
    pub fn new(
        relative_area: Area,
        layer: i32,
        translation: Vector,
        rotation_in_degree: f64,
        side_changed: bool,
        name: Option<String>,
    ) -> ObstacleArea {
        ObstacleArea {
            name,
            relative_area,
            layer,
            translation,
            rotation_in_degree,
            side_changed,
            pad_copper: false,
            absolute_area: OnceLock::new(),
        }
    }

    pub fn clear_derived_data(&mut self) {
        self.absolute_area = OnceLock::new();
    }

    pub fn area(&self, item: &Item, board: &BasicBoard) -> Option<&Area> {
        self.absolute_area
            .get_or_init(|| {
                transformed_area(
                    &self.relative_area,
                    item.component_id,
                    self.side_changed,
                    self.rotation_in_degree,
                    &self.translation,
                    board,
                )
            })
            .as_ref()
    }

    pub fn split_to_convex(&self, item: &Item, board: &BasicBoard) -> Option<Vec<TileShape>> {
        self.area(item, board)?.split_to_convex()
    }
}

pub(crate) fn transformed_area(
    relative_area: &Area,
    component_id: i32,
    side_changed: bool,
    rotation_in_degree: f64,
    translation: &Vector,
    board: &BasicBoard,
) -> Option<Area> {
    let rotate_first = board.components.flip_style_rotate_first();

    if component_id > 0 {
        return board
            .components
            .get(component_id)
            .placement_transform(rotate_first)
            .area(relative_area)
            .ok();
    }

    let mut turned_area = relative_area.clone();

    if side_changed && !rotate_first {
        turned_area = turned_area.mirror_vertical(IntPoint::ZERO);
    }

    if rotation_in_degree != 0.0 {
        if rotation_in_degree % 90.0 == 0.0 {
            turned_area =
                turned_area.turn_90_degree(rotation_in_degree as i32 / 90, IntPoint::ZERO);
        } else {
            turned_area =
                turned_area.rotate_approx(rotation_in_degree.to_radians(), FloatPoint::ZERO);
        }
    }

    if side_changed && rotate_first {
        turned_area = turned_area.mirror_vertical(IntPoint::ZERO);
    }

    turned_area.translate_by(translation).ok()
}
