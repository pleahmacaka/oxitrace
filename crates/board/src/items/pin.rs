// ported from: board/model/items/Pin.java

use std::cell::OnceCell;

use oxitrace_geometry::{IntPoint, Point, Shape};

use super::Item;
use crate::facade::BasicBoard;
use crate::library::{Package, PackagePin, PadOval, Padstack};
use crate::structure::Component;

#[derive(Clone, Debug)]
pub struct Pin {
    pub pin_index: usize,
    pub net_tie_cluster_id: i32,
    center: OnceCell<Option<IntPoint>>,
    shapes: OnceCell<Vec<Option<Shape>>>,
}

impl Pin {
    pub fn new(pin_index: usize) -> Pin {
        Pin {
            pin_index,
            net_tie_cluster_id: 0,
            center: OnceCell::new(),
            shapes: OnceCell::new(),
        }
    }

    pub fn set_net_tie_cluster_id(&mut self, net_tie_cluster_id: i32) {
        self.net_tie_cluster_id = net_tie_cluster_id.max(0);
    }

    pub fn clear_derived_data(&mut self) {
        self.center = OnceCell::new();
        self.shapes = OnceCell::new();
    }

    fn component<'a>(item: &Item, board: &'a BasicBoard) -> Option<&'a Component> {
        board
            .components
            .all()
            .get(usize::try_from(item.component_id - 1).ok()?)
    }

    fn package<'a>(item: &Item, board: &'a BasicBoard) -> Option<&'a Package> {
        let package_id = Self::component(item, board)?.package()?;

        Some(board.library.packages.as_ref()?.get(package_id))
    }

    fn package_pin<'a>(&self, item: &Item, board: &'a BasicBoard) -> Option<&'a PackagePin> {
        Self::package(item, board)?.pin(self.pin_index)
    }

    pub fn padstack<'a>(&self, item: &Item, board: &'a BasicBoard) -> Option<&'a Padstack> {
        let padstack_id = self.package_pin(item, board)?.padstack_id;

        board.library.padstacks.as_ref()?.get(padstack_id)
    }

    pub(crate) fn placed_on_front(item: &Item, board: &BasicBoard) -> bool {
        Self::component(item, board).is_none_or(Component::placed_on_front)
    }

    fn padstack_layer(&self, item: &Item, board: &BasicBoard, index: usize) -> i32 {
        let first_layer = item.drill_first_layer(board);
        let Some(padstack) = self.padstack(item, board) else {
            return index as i32 + first_layer;
        };

        if Self::placed_on_front(item, board) || padstack.placed_absolute {
            index as i32 + first_layer
        } else {
            padstack.board_layer_count() as i32 - index as i32 - first_layer - 1
        }
    }

    pub fn shapes(&self, item: &Item, board: &BasicBoard) -> &[Option<Shape>] {
        self.shapes
            .get_or_init(|| self.calculate_shapes(item, board))
    }

    fn calculate_shapes(&self, item: &Item, board: &BasicBoard) -> Vec<Option<Shape>> {
        let Some(padstack) = self.padstack(item, board) else {
            return Vec::new();
        };
        let shape_count = (padstack.to_layer() - padstack.from_layer() + 1).max(0) as usize;
        let mut result = vec![None; shape_count];
        let (Some(component), Some(package_pin)) =
            (Self::component(item, board), self.package_pin(item, board))
        else {
            return result;
        };
        let transform = component.placement_transform(board.components.flip_style_rotate_first());

        for (index, slot) in result.iter_mut().enumerate() {
            let Some(shape) = padstack.shape(self.padstack_layer(item, board, index)) else {
                continue;
            };

            *slot = transform
                .shape(
                    &shape.shape(),
                    package_pin.exact_relative_location(),
                    package_pin.rotation_in_degree,
                )
                .ok();
        }

        result
    }

    pub fn transform_to_board(
        &self,
        item: &Item,
        board: &BasicBoard,
        padstack_shape: &Shape,
    ) -> Option<Shape> {
        let component = Self::component(item, board)?;
        let package_pin = self.package_pin(item, board)?;

        component
            .placement_transform(board.components.flip_style_rotate_first())
            .shape(
                padstack_shape,
                package_pin.exact_relative_location(),
                package_pin.rotation_in_degree,
            )
            .ok()
    }

    pub fn placed_oval(&self, item: &Item, board: &BasicBoard, index: usize) -> Option<PadOval> {
        let padstack = self.padstack(item, board)?;

        if index as i32 > padstack.to_layer() - padstack.from_layer() {
            return None;
        }

        let oval = padstack.oval(self.padstack_layer(item, board, index))?;
        let component = Self::component(item, board)?;
        let package_pin = self.package_pin(item, board)?;
        let placement = component.placement_transform(board.components.flip_style_rotate_first());
        let offset = package_pin.exact_relative_location();

        Some(PadOval {
            start: placement.pad_point(oval.start, offset, package_pin.rotation_in_degree),
            end: placement.pad_point(oval.end, offset, package_pin.rotation_in_degree),
            radius: oval.radius,
        })
    }

    pub fn center(&self, item: &Item, board: &BasicBoard) -> Option<IntPoint> {
        *self
            .center
            .get_or_init(|| self.calculate_center(item, board))
    }

    fn calculate_center(&self, item: &Item, board: &BasicBoard) -> Option<IntPoint> {
        let component = Self::component(item, board)?;
        let location = component.location()?;
        let package_pin = self.package_pin(item, board)?;
        let rounded = component
            .placement_transform(board.components.flip_style_rotate_first())
            .point(package_pin.exact_relative_location())
            .round();
        let relative_location = Point::Int(rounded).difference_by(&location);
        let mut pin_center = location.translate_by(&relative_location);
        let first_shape = self.shapes(item, board).iter().flatten().next();

        if let Some(shape) = first_shape
            && !shape.contains_inside(&pin_center)
        {
            pin_center = Point::Int(shape.centre_of_gravity().round());
        }

        pin_center.to_integer_exact().ok()
    }

    pub fn drill_allowed(item: &Item, board: &BasicBoard) -> bool {
        item.first_layer(board) == item.last_layer(board)
    }

    pub fn base_pin_name(pin_name: &str) -> String {
        if let Some(at) = pin_name.find('@') {
            return if at > 0 {
                pin_name[..at].to_string()
            } else {
                "@".to_string()
            };
        }

        if let Some(hash) = pin_name.find('#') {
            return if hash > 0 {
                pin_name[..hash].to_string()
            } else {
                "#".to_string()
            };
        }

        for separator in ['_', '-'] {
            if let Some(last) = pin_name.rfind(separator)
                && last > 0
                && last < pin_name.len() - 1
                && pin_name[last + 1..].chars().all(|c| c.is_ascii_digit())
            {
                return pin_name[..last].to_string();
            }
        }

        pin_name.to_string()
    }
}
