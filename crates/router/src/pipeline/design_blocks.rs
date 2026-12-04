// ported from: autoroute/DesignBlocks.java, board/model/items/Item.java

use std::collections::{BTreeSet, HashSet};
use std::rc::Rc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind, ItemSet};

use crate::maze::connectable_items;
use crate::net_incompletes::AirLine;

fn is_copper(item: &Item) -> bool {
    matches!(
        item.kind,
        ItemKind::Pin(_)
            | ItemKind::Via(_)
            | ItemKind::PolylineTrace(_)
            | ItemKind::ConductionArea(_)
    )
}

fn covers_centre(board: &BasicBoard, pin: &Item, other: &Item, layer: i32, clearance: f64) -> bool {
    let Some(centre) = pin.drill_center(board) else {
        return false;
    };
    let centre = centre.to_float();
    let half_width = pin
        .net_numbers
        .first()
        .and_then(|&n| board.rules.nets.get(n))
        .map_or(0, |net| {
            board
                .rules
                .net_classes
                .get(net.net_class())
                .trace_half_width(layer)
        });

    (0..other.tile_shape_count(board)).any(|i| {
        other.shape_layer(board, i) == layer
            && other
                .tile_shape(board, i)
                .is_some_and(|s| s.distance(centre) < clearance + f64::from(half_width))
    })
}

fn overlaps_on_layer(
    board: &BasicBoard,
    other: &Item,
    layer: i32,
    pin_shape: &oxitrace_geometry::TileShape,
) -> bool {
    (0..other.tile_shape_count(board)).any(|i| {
        other.shape_layer(board, i) == layer
            && other
                .tile_shape(board, i)
                .is_some_and(|s| s.intersects_tile(pin_shape))
    })
}

pub fn is_blocked(board: &BasicBoard, pin: &Item) -> bool {
    let mut pin_layers = BTreeSet::new();
    let mut blocked_layers = BTreeSet::new();

    for i in 0..pin.tile_shape_count(board) {
        let layer = pin.shape_layer(board, i);
        pin_layers.insert(layer);

        let Some(shape) = pin.tile_shape(board, i) else {
            continue;
        };

        for other in board.overlapping_objects(&shape, layer).values() {
            if other.id == pin.id
                || other.is_routable()
                || !is_copper(other)
                || other.shares_net(pin)
                || !overlaps_on_layer(board, other, layer, &shape)
            {
                continue;
            }

            let clearance = f64::from(board.clearance_value(
                pin.clearance_class as i32,
                other.clearance_class as i32,
                layer,
            ));

            if covers_centre(board, pin, other, layer, clearance) {
                blocked_layers.insert(layer);
            }
        }
    }

    !pin_layers.is_empty() && pin_layers.is_subset(&blocked_layers)
}

fn is_blocked_set(board: &BasicBoard, set: &ItemSet) -> bool {
    !set.is_empty() && set.values().all(|i| i.is_pin() && is_blocked(board, i))
}

pub fn connections_blocked(board: &BasicBoard, item: &Rc<Item>, net: i32) -> bool {
    let own = item.connected_set(board, net);

    if is_blocked_set(board, &own) {
        return true;
    }

    let mut seen: HashSet<i32> = own.values().map(|i| i.id).collect();
    let mut saw_other_set = false;

    for net_item in connectable_items(board, net) {
        if seen.contains(&net_item.id) {
            continue;
        }

        let other = net_item.connected_set(board, net);
        seen.extend(other.values().map(|i| i.id));

        if !is_blocked_set(board, &other) {
            return false;
        }

        saw_other_set = true;
    }

    saw_other_set
}

pub fn design_blocked(board: &BasicBoard, item: &Rc<Item>, net: i32) -> bool {
    item.net_count() == 1 && connections_blocked(board, item, net)
}

fn end_blocked(board: &BasicBoard, item: &Rc<Item>, net: i32) -> bool {
    item.is_pin()
        && is_blocked(board, item)
        && is_blocked_set(board, &item.connected_set(board, net))
}

pub fn blocked_airline_count(board: &BasicBoard, airlines: &[AirLine]) -> i32 {
    airlines
        .iter()
        .filter(|a| {
            end_blocked(board, &a.from_item, a.net) || end_blocked(board, &a.to_item, a.net)
        })
        .count() as i32
}
