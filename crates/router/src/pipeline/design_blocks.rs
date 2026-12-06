// ported from: autoroute/DesignBlocks.java

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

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

pub fn is_blocked(board: &BasicBoard, pin: &Item) -> bool {
    let pin_layers: BTreeSet<i32> = (0..pin.tile_shape_count(board))
        .map(|i| pin.shape_layer(board, i))
        .collect();

    if pin_layers.is_empty() {
        return false;
    }

    let mut blocked_layers = BTreeSet::new();

    for v in pin.clearance_violations(board) {
        let other = if v.first_item.id == pin.id {
            &v.second_item
        } else {
            &v.first_item
        };

        if v.actual_clearance > 0.0
            || other.is_routable()
            || !is_copper(other)
            || other.shares_net(pin)
            || !covers_centre(board, pin, other, v.layer, v.expected_clearance)
        {
            continue;
        }

        blocked_layers.insert(v.layer);
    }

    pin_layers.is_subset(&blocked_layers)
}

fn is_blocked_set(board: &BasicBoard, set: &ItemSet) -> bool {
    !set.is_empty() && set.values().all(|i| i.is_pin() && is_blocked(board, i))
}

pub fn connections_blocked(board: &BasicBoard, item: &Arc<Item>, net: i32) -> bool {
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

pub fn design_blocked(board: &BasicBoard, item: &Arc<Item>, net: i32) -> bool {
    item.net_count() == 1 && connections_blocked(board, item, net)
}

fn end_blocked(board: &BasicBoard, item: &Arc<Item>, net: i32) -> bool {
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
