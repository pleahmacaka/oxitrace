// ported from: board/facade/RoutingBoard.java, board/facade/BasicBoard.java

use std::sync::Arc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::Item;
use oxitrace_geometry::Point;

use crate::connectable::is_connectable;

pub fn connectable_items(board: &BasicBoard, net_number: i32) -> Vec<Arc<Item>> {
    board
        .items()
        .filter(|item| is_connectable(item) && item.contains_net(net_number))
        .cloned()
        .collect()
}

pub fn pick_conduction_items(board: &BasicBoard, location: &Point, layer: i32) -> Vec<Arc<Item>> {
    board
        .pick_items(location, layer)
        .into_values()
        .filter(|item| item.is_conduction_area())
        .collect()
}
