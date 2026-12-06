// ported from: board/model/items/Pin.java

use std::sync::OnceLock;

use oxitrace_geometry::{
    Direction, FloatPoint, IntBox, IntPoint, Line, Point, Polyline, PolylineShapeOps, Shape,
    TileShape, rotate,
};

use super::Item;
use crate::facade::BasicBoard;
use crate::library::{Package, PackagePin, PadOval, Padstack};
use crate::structure::Component;

#[derive(Clone, Debug)]
pub struct Pin {
    pub pin_index: usize,
    pub net_tie_cluster_id: i32,
    center: OnceLock<Option<IntPoint>>,
    shapes: OnceLock<Vec<Option<Shape>>>,
}

impl Pin {
    pub fn new(pin_index: usize) -> Pin {
        Pin {
            pin_index,
            net_tie_cluster_id: 0,
            center: OnceLock::new(),
            shapes: OnceLock::new(),
        }
    }

    pub fn set_net_tie_cluster_id(&mut self, net_tie_cluster_id: i32) {
        self.net_tie_cluster_id = net_tie_cluster_id.max(0);
    }

    pub fn clear_derived_data(&mut self) {
        self.center = OnceLock::new();
        self.shapes = OnceLock::new();
    }

    fn component<'a>(item: &Item, board: &'a BasicBoard) -> Option<&'a Component> {
        board
            .components
            .all()
            .get(usize::try_from(item.component_id - 1).ok()?)
    }

    pub(crate) fn package<'a>(item: &Item, board: &'a BasicBoard) -> Option<&'a Package> {
        let package_id = Self::component(item, board)?.package()?;

        Some(board.library.packages.as_ref()?.get(package_id))
    }

    fn package_pin<'a>(&self, item: &Item, board: &'a BasicBoard) -> Option<&'a PackagePin> {
        Self::package(item, board)?.pin(self.pin_index)
    }

    pub fn name<'a>(&self, item: &Item, board: &'a BasicBoard) -> Option<&'a str> {
        self.package_pin(item, board).map(|p| p.name.as_str())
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

    pub fn via_may_attach(&self) -> bool {
        false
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

#[derive(Clone, Debug)]
pub struct TraceExitRestriction {
    pub direction: Direction,
    pub min_length: f64,
}

impl Pin {
    pub fn trace_exit_restrictions(
        &self,
        item: &Item,
        board: &BasicBoard,
        layer: i32,
    ) -> Vec<TraceExitRestriction> {
        let mut result = Vec::new();
        let index = (layer - item.first_layer(board)).max(0) as usize;
        let padstack_layer = self.padstack_layer(item, board, index);
        let component = Self::component(item, board);
        let mut pad_xy_factor = 1.5;

        if component.is_some() && Self::package(item, board).is_some_and(|p| p.pin_count() <= 3) {
            pad_xy_factor *= 2.0;
        }

        let Some(padstack) = self.padstack(item, board) else {
            return result;
        };
        let padstack_exit_directions =
            padstack.trace_exit_directions(padstack_layer, pad_xy_factor);

        if padstack_exit_directions.is_empty() {
            return result;
        }

        let Some(component) = component else {
            return result;
        };
        let Some(Shape::Tile(pad_shape)) = item.drill_shape(board, index) else {
            return result;
        };
        let Some(pin_center) = self.center(item, board).map(Point::Int) else {
            return result;
        };
        let center_approx = pin_center.to_float();
        let Some(package_pin) = self.package_pin(item, board) else {
            return result;
        };
        let transform = component.placement_transform(board.components.flip_style_rotate_first());

        for padstack_exit_direction in padstack_exit_directions {
            let local_direction = rotate(
                padstack_exit_direction.vector().to_float(),
                package_pin.rotation_in_degree,
            );
            let world_direction = transform.direction(local_direction);
            let exit_direction = Direction::approx(world_direction.y.atan2(world_direction.x));
            let Some(border_line_no) =
                pad_shape.intersecting_border_line_no(&pin_center, &exit_direction)
            else {
                continue;
            };
            let Ok(exit_line) = Line::with_direction(&pin_center, &exit_direction) else {
                continue;
            };
            let nearest_border_point =
                exit_line.intersection_approx(&pad_shape.border_line(border_line_no));

            result.push(TraceExitRestriction {
                direction: exit_direction,
                min_length: center_approx.distance(nearest_border_point),
            });
        }

        result
    }

    pub fn nearest_exit_restriction_direction(
        &self,
        item: &Item,
        board: &BasicBoard,
        trace_polyline: &Polyline,
        trace_half_width: i32,
        layer: i32,
    ) -> Option<Direction> {
        let restrictions = self.trace_exit_restrictions(item, board, layer);

        if restrictions.is_empty() {
            return None;
        }

        let index = (layer - item.first_layer(board)).max(0) as usize;
        let Some(Shape::Tile(pin_shape)) = item.drill_shape(board, index) else {
            return None;
        };
        let edge_to_turn_dist = board.rules.pin_edge_to_turn_dist();

        if edge_to_turn_dist < 0.0 {
            return None;
        }

        let offset_pin_shape = pin_shape.offset(edge_to_turn_dist + f64::from(trace_half_width));
        let pin_center = Point::Int(self.center(item, board)?);

        nearest_exit(
            &offset_pin_shape,
            trace_polyline,
            &restrictions,
            &pin_center,
        )
        .map(|e| e.direction)
    }

    fn padstack_bounding_box(&self, item: &Item, board: &BasicBoard, layer: i32) -> Option<IntBox> {
        let index = (layer - item.first_layer(board)).max(0) as usize;
        let padstack_layer = self.padstack_layer(item, board, index);

        Some(
            self.padstack(item, board)?
                .shape(padstack_layer)?
                .bounding_box(),
        )
    }

    pub fn min_width(&self, item: &Item, board: &BasicBoard, layer: i32) -> f64 {
        self.padstack_bounding_box(item, board, layer)
            .map_or(0.0, |b| b.min_width())
    }

    pub fn max_width(&self, item: &Item, board: &BasicBoard, layer: i32) -> f64 {
        self.padstack_bounding_box(item, board, layer)
            .map_or(0.0, |b| b.max_width())
    }

    pub fn trace_neckdown_half_width(&self, item: &Item, board: &BasicBoard, layer: i32) -> i32 {
        let result = (0.5 * self.min_width(item, board, layer) - 1.0).max(1.0);

        (result as i32).max(board.rules.min_allowed_trace_half_width())
    }

    pub fn nearest_trace_exit_corner(
        &self,
        item: &Item,
        board: &BasicBoard,
        from_point: FloatPoint,
        trace_half_width: i32,
        layer: i32,
    ) -> Option<FloatPoint> {
        let restrictions = self.trace_exit_restrictions(item, board, layer);

        if restrictions.is_empty() {
            return None;
        }

        let index = (layer - item.first_layer(board)).max(0) as usize;
        let Some(Shape::Tile(pin_shape)) = item.drill_shape(board, index) else {
            return None;
        };
        let pin_center = Point::Int(self.center(item, board)?);
        let edge_to_turn_dist = board.rules.pin_edge_to_turn_dist();

        if edge_to_turn_dist < 0.0 {
            return None;
        }

        let offset_pin_shape = pin_shape.offset(edge_to_turn_dist + f64::from(trace_half_width));
        let mut min_exit_corner_distance = f64::MAX;
        let mut nearest_exit_corner = None;

        for restriction in &restrictions {
            let Some(border_line_no) =
                offset_pin_shape.intersecting_border_line_no(&pin_center, &restriction.direction)
            else {
                continue;
            };
            let Ok(ray) = Line::with_direction(&pin_center, &restriction.direction) else {
                continue;
            };
            let exit_corner =
                ray.intersection_approx(&offset_pin_shape.border_line(border_line_no));
            let exit_corner_distance = exit_corner.distance_square(from_point);

            if exit_corner_distance < min_exit_corner_distance {
                min_exit_corner_distance = exit_corner_distance;
                nearest_exit_corner = Some(exit_corner);
            }
        }

        nearest_exit_corner
    }
}

#[derive(Clone, Debug)]
pub struct NearestExit {
    pub direction: Direction,
    pub ray: Line,
    pub border_line_no: usize,
    pub latest_entry: (usize, usize),
}

pub fn nearest_exit(
    offset_pin_shape: &TileShape,
    trace_polyline: &Polyline,
    restrictions: &[TraceExitRestriction],
    pin_center: &Point,
) -> Option<NearestExit> {
    const TOLERANCE: f64 = 1.0;

    let entries = offset_pin_shape.entrance_points(trace_polyline);
    let &latest_entry = entries.last()?;
    let trace_entry_location = trace_polyline.lines[latest_entry.0]
        .intersection_approx(&offset_pin_shape.border_line(latest_entry.1));
    let mut min_exit_corner_distance = f64::MAX;
    let mut nearest: Option<(NearestExit, FloatPoint)> = None;

    for restriction in restrictions {
        let Some(border_line_no) =
            offset_pin_shape.intersecting_border_line_no(pin_center, &restriction.direction)
        else {
            continue;
        };
        let Ok(ray) = Line::with_direction(pin_center, &restriction.direction) else {
            continue;
        };
        let exit_corner = ray.intersection_approx(&offset_pin_shape.border_line(border_line_no));
        let exit_corner_distance = exit_corner.distance_square(trace_entry_location);
        let mut new_nearest_found = false;

        if exit_corner_distance + TOLERANCE < min_exit_corner_distance {
            new_nearest_found = true;
        } else if exit_corner_distance < min_exit_corner_distance + TOLERANCE
            && let Some((_, nearest_corner)) = &nearest
        {
            for i in 1..trace_polyline.corner_count() {
                let trace_corner = trace_polyline.corner_approx(i);
                let current_distance = trace_corner.distance_square(exit_corner);
                let old_distance = trace_corner.distance_square(*nearest_corner);

                if current_distance + TOLERANCE < old_distance {
                    new_nearest_found = true;
                    break;
                } else if current_distance > old_distance + TOLERANCE {
                    break;
                }
            }
        }

        if new_nearest_found {
            min_exit_corner_distance = exit_corner_distance;
            nearest = Some((
                NearestExit {
                    direction: restriction.direction.clone(),
                    ray,
                    border_line_no,
                    latest_entry,
                },
                exit_corner,
            ));
        }
    }

    nearest.map(|(n, _)| n)
}
