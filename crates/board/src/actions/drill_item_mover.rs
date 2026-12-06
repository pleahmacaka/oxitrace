// ported from: board/actions/DrillItemMover.java

use std::sync::Arc;

use oxitrace_geometry::{
    FloatPoint, IntOctagon, IntPoint, IntVector, Point, PolylineShapeOps, Shape, TileShape, Vector,
};

use crate::actions::forced_pad_router::{self, CheckDrillResult, PadOptions};
use crate::datastructures::TimeBudget;
use crate::facade::BasicBoard;
use crate::items::{Item, ItemKind};
use crate::optimize::trace_shover::{ShoveDepths, ShoveTarget};
use crate::rules::hole_spacing;
use crate::searchtree::shape_trace_entries::ShapeTraceEntries;
use crate::structure::{AngleRestriction, ShapeEntrySide};

fn moved_tile_shape(board: &BasicBoard, current_shape: &TileShape, vector: IntVector) -> TileShape {
    let new_shape = current_shape
        .translate_by(&Vector::Int(vector))
        .unwrap_or_else(|_| current_shape.clone());

    if board.rules.trace_angle_restriction() == AngleRestriction::NinetyDegree {
        TileShape::Box(new_shape.bounding_box())
    } else {
        new_shape
            .bounding_octagon()
            .map_or(new_shape, TileShape::Octagon)
    }
}

fn via_hole_clear(
    board: &BasicBoard,
    drill_item: &Item,
    vector: IntVector,
    ignore_items: Option<&[i32]>,
) -> bool {
    let ItemKind::Via(via) = &drill_item.kind else {
        return true;
    };

    let Some(padstack) = drill_item.padstack(board) else {
        return true;
    };

    hole_spacing::clear(
        board,
        padstack,
        &Point::Int(via.center.translate_by(vector)),
        Some(drill_item.id),
        ignore_items,
    )
}

fn attach_allowed(drill_item: &Item) -> bool {
    match &drill_item.kind {
        ItemKind::Via(via) => via.attach_allowed,
        _ => false,
    }
}

pub fn check(
    board: &mut BasicBoard,
    drill_item: &Arc<Item>,
    vector: IntVector,
    depths: ShoveDepths,
    ignore_items: &mut Vec<i32>,
    time_limit: Option<&dyn TimeBudget>,
) -> bool {
    if time_limit.is_some_and(|t| t.limit_exceeded()) {
        return false;
    }

    if drill_item.is_shove_fixed() {
        return false;
    }

    if drill_item
        .normal_contacts(board)
        .values()
        .any(|c| c.trace().is_none() && !c.is_conduction_area())
    {
        return false;
    }

    ignore_items.push(drill_item.id);

    if !via_hole_clear(board, drill_item, vector, Some(ignore_items)) {
        return false;
    }

    let first_layer = drill_item.first_layer(board);
    let center = drill_item.drill_center(board).expect("drill center");

    for current_layer in first_layer..=drill_item.last_layer(board) {
        let current_ind = (current_layer - first_layer) as usize;
        let Some(current_shape) =
            board
                .search_tree_manager
                .default_tree()
                .tree_shape(board, drill_item, current_ind)
        else {
            continue;
        };
        let current_tile_shape = moved_tile_shape(board, &current_shape, vector);
        let from_side = ShapeEntrySide::from_point(&Point::Int(center), &current_tile_shape);
        let exact = if board.rules.is_exact_copper() {
            moved_copper(board, drill_item, current_ind, vector)
        } else {
            None
        };

        if forced_pad_router::check_forced_pad(
            board,
            &current_tile_shape,
            Some(from_side),
            ShoveTarget {
                layer: current_layer,
                net_numbers: &drill_item.net_numbers,
                clearance_class: drill_item.clearance_class as i32,
            },
            PadOptions {
                copper_sharing_allowed: attach_allowed(drill_item),
                ignore_items: Some(ignore_items),
                check_only_front: true,
                hole_only: false,
                exact_pad_shape: exact.as_ref(),
            },
            depths,
            time_limit,
        ) == CheckDrillResult::NotDrillable
        {
            return false;
        }
    }

    true
}

pub fn insert(
    board: &mut BasicBoard,
    drill_item: &Arc<Item>,
    vector: IntVector,
    depths: ShoveDepths,
    tidy_region: Option<&mut IntOctagon>,
) -> bool {
    if drill_item.is_shove_fixed() {
        return false;
    }

    if !via_hole_clear(board, drill_item, vector, None) {
        return false;
    }

    let mut tidy_region = tidy_region;
    let ignore_items = [drill_item.id];
    let first_layer = drill_item.first_layer(board);
    let center = drill_item.drill_center(board).expect("drill center");

    for current_layer in first_layer..=drill_item.last_layer(board) {
        let current_ind = (current_layer - first_layer) as usize;
        let Some(current_shape) =
            board
                .search_tree_manager
                .default_tree()
                .tree_shape(board, drill_item, current_ind)
        else {
            continue;
        };
        let current_tile_shape = moved_tile_shape(board, &current_shape, vector);

        if let Some(region) = tidy_region.as_deref_mut()
            && let Some(octagon) = current_tile_shape.bounding_octagon()
        {
            *region = region.union_octagon(&octagon);
        }

        let from_side = ShapeEntrySide::from_point(&Point::Int(center), &current_tile_shape);
        let exact = if board.rules.is_exact_copper() {
            moved_copper(board, drill_item, current_ind, vector)
        } else {
            None
        };

        if !forced_pad_router::forced_pad(
            board,
            &current_tile_shape,
            Some(from_side),
            ShoveTarget {
                layer: current_layer,
                net_numbers: &drill_item.net_numbers,
                clearance_class: drill_item.clearance_class as i32,
            },
            PadOptions {
                copper_sharing_allowed: attach_allowed(drill_item),
                ignore_items: Some(&ignore_items),
                check_only_front: false,
                hole_only: false,
                exact_pad_shape: exact.as_ref(),
            },
            depths,
        ) {
            return false;
        }

        let current_bounding_box = current_shape.bounding_box();

        for j in 0..4 {
            board.join_changed_area(current_bounding_box.corner(j).to_float(), current_layer);
        }
    }

    board.move_drill_item(drill_item.id, vector);

    true
}

fn moved_copper(
    board: &BasicBoard,
    drill_item: &Item,
    index: usize,
    vector: IntVector,
) -> Option<Shape> {
    let copper = drill_item.drill_shape(board, index)?;
    let layer = drill_item.shape_layer(board, index);
    let tree = board.search_tree_manager.default_tree();
    let grow = tree.clearance_compensation_value(board, drill_item.clearance_class as i32, layer)
        + tree.drill_hole_clearance_delta(board, drill_item, &copper, layer);

    match copper {
        Shape::Circle(circle) => circle
            .translate_by(&Vector::Int(vector))
            .ok()
            .map(|c| Shape::Circle(c.enlarge(f64::from(grow)))),
        Shape::Tile(tile) if grow == 0 => tile
            .translate_by(&Vector::Int(vector))
            .ok()
            .map(Shape::Tile),
        _ => None,
    }
}

pub fn shove_vias(
    board: &mut BasicBoard,
    obstacle_shape: &TileShape,
    from_side: Option<ShapeEntrySide>,
    target: ShoveTarget,
    ignore_items: Option<&[i32]>,
    depths: ShoveDepths,
    copper_sharing_allowed: bool,
    exact_shape: Option<&Shape>,
) -> bool {
    let mut shape_entries = ShapeTraceEntries::new(
        obstacle_shape.clone(),
        target.layer,
        target.net_numbers,
        target.clearance_class,
        from_side,
    );
    let obstacles: Vec<Arc<Item>> = board
        .overlapping_items_with_clearance_exact(
            obstacle_shape,
            target.layer,
            &[],
            target.clearance_class,
            exact_shape,
        )
        .into_values()
        .collect();

    if !shape_entries.store_items(board, &obstacles, false, copper_sharing_allowed, false) {
        return true;
    }

    if let Some(ignore) = ignore_items {
        shape_entries
            .shove_via_list
            .retain(|v| !ignore.contains(&v.id));
    }

    let shape_radius = 0.5 * obstacle_shape.bounding_box().min_width();

    for current_via in shape_entries.shove_via_list.clone() {
        if current_via.shares_net_no(target.net_numbers) {
            continue;
        }

        if depths.max_via_recursion_depth <= 0 {
            return true;
        }

        let try_via_centers = try_shove_via_points(
            board,
            obstacle_shape,
            target.layer,
            &current_via,
            target.clearance_class,
            true,
        );
        let max_dist = max_via_shove_dist(board, &current_via, target.layer, shape_radius);
        let max_dist_square = max_dist * max_dist;
        let current_via_center = current_via.drill_center(board).expect("via center");
        let check_via_center = current_via_center.to_float();
        let mut rel_coor = None;

        for (i, try_center) in try_via_centers.iter().enumerate() {
            if i == 0 || check_via_center.distance_square(try_center.to_float()) <= max_dist_square
            {
                let mut local_ignore_items = ignore_items.map_or_else(Vec::new, <[i32]>::to_vec);
                let delta = try_center.difference_by(current_via_center);

                if check(
                    board,
                    &current_via,
                    delta,
                    ShoveDepths::new(
                        depths.max_recursion_depth,
                        depths.max_via_recursion_depth - 1,
                    ),
                    &mut local_ignore_items,
                    None,
                ) {
                    rel_coor = Some(delta);
                    break;
                }
            }
        }

        let Some(rel_coor) = rel_coor else {
            continue;
        };

        if !insert(
            board,
            &current_via,
            rel_coor,
            ShoveDepths::new(
                depths.max_recursion_depth,
                depths.max_via_recursion_depth - 1,
            ),
            None,
        ) {
            return false;
        }
    }

    true
}

fn max_via_shove_dist(board: &BasicBoard, via: &Item, layer: i32, shape_radius: f64) -> f64 {
    0.5 * via
        .drill_shape_on_layer(board, layer)
        .map_or(0.0, |s| s.bounding_box().max_width())
        + shape_radius
}

pub(crate) fn try_shove_via_somewhere(
    board: &mut BasicBoard,
    via: &Arc<Item>,
    trace_shape: &TileShape,
    target: ShoveTarget,
    shape_radius: f64,
    depths: ShoveDepths,
    time_limit: Option<&dyn TimeBudget>,
) -> bool {
    let via_center = via.drill_center(board).expect("via center");
    let current_center = via_center.to_float();
    let try_via_centers = try_shove_via_points(
        board,
        trace_shape,
        target.layer,
        via,
        target.clearance_class,
        true,
    );
    let max_dist = max_via_shove_dist(board, via, target.layer, shape_radius);
    let max_dist_square = max_dist * max_dist;

    for (i, try_center) in try_via_centers.iter().enumerate() {
        if i == 0 || current_center.distance_square(try_center.to_float()) <= max_dist_square {
            let mut ignore_items = Vec::new();

            if check(
                board,
                via,
                try_center.difference_by(via_center),
                ShoveDepths::new(
                    depths.max_recursion_depth,
                    depths.max_via_recursion_depth - 1,
                ),
                &mut ignore_items,
                time_limit,
            ) {
                return true;
            }
        }
    }

    false
}

pub fn try_shove_via_points(
    board: &BasicBoard,
    obstacle_shape: &TileShape,
    layer: i32,
    via: &Item,
    clearance_class: i32,
    extended_check: bool,
) -> Vec<IntPoint> {
    let search_tree = board.search_tree_manager.default_tree();
    let Some(current_via_shape) = via.drill_tree_shape_on_layer(board, layer) else {
        return Vec::new();
    };
    let is_int_octagon = obstacle_shape.is_int_octagon();
    let clearance_value = f64::from(search_tree.additional_clearance(
        board,
        clearance_class,
        via.clearance_class as i32,
        layer,
    ));
    let ninety_degree = board.rules.trace_angle_restriction() == AngleRestriction::NinetyDegree;
    let mut shove_distance = if ninety_degree || is_int_octagon {
        0.5 * current_via_shape.bounding_box().max_width() + clearance_value
    } else {
        0.5 * clearance_value
    };
    shove_distance += 2.0;

    let current_via_center = via.drill_center(board).expect("via center");

    if ninety_degree {
        let try_count = if extended_check { 2 } else { 1 };

        obstacle_shape
            .bounding_box()
            .offset(shove_distance)
            .nearest_border_projections(current_via_center, try_count)
    } else if is_int_octagon {
        let try_count = if extended_check { 4 } else { 1 };

        obstacle_shape
            .bounding_octagon()
            .map_or_else(Vec::new, |o| {
                o.enlarge(shove_distance)
                    .nearest_border_projections(current_via_center, try_count)
            })
    } else {
        let try_count = if extended_check { 4 } else { 1 };
        let current_offset_shape = obstacle_shape.enlarge(shove_distance);
        let via_shape = current_via_shape.enlarge(0.5 * clearance_value);

        current_offset_shape
            .nearest_relative_outside_locations(&via_shape, try_count)
            .into_iter()
            .map(|delta: FloatPoint| {
                let delta = delta.round();

                current_via_center.translate_by(IntVector {
                    x: delta.x,
                    y: delta.y,
                })
            })
            .collect()
    }
}
