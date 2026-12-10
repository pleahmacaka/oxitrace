// ported from: board/model/items/Connectable.java, board/model/items/Item.java

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_board::searchtree::ShapeSearchTree;
use oxitrace_geometry::{LineSegment, TileShape};

pub fn is_connectable(item: &Item) -> bool {
    matches!(
        item.kind,
        ItemKind::Pin(_)
            | ItemKind::Via(_)
            | ItemKind::PolylineTrace(_)
            | ItemKind::ConductionArea(_)
    )
}

pub fn trace_connection_shape(
    board: &BasicBoard,
    tree: &ShapeSearchTree,
    item: &Item,
    index: usize,
) -> Option<TileShape> {
    match &item.kind {
        ItemKind::Pin(_) | ItemKind::Via(_) => {
            let center = item.drill_center_point(board)?;

            Some(TileShape::Box(TileShape::from_point(&center)))
        }
        ItemKind::PolylineTrace(trace) => (index < trace.tile_shape_count()).then(|| {
            LineSegment::new(&trace.polyline, index + 1)
                .to_simplex()
                .simplify()
        }),
        ItemKind::ConductionArea(_) => {
            if index >= tree.tree_shape_count(board, item) {
                return None;
            }

            tree.tree_shape(board, item, index)
        }
        _ => None,
    }
}

pub fn is_drillable(board: &BasicBoard, item: &Item, net_number: i32) -> bool {
    match &item.kind {
        ItemKind::ConductionArea(area) => !area.is_obstacle || item.contains_net(net_number),
        ItemKind::PolylineTrace(_) => {
            !board.plane_escape_obstacles.contains(&item.id) && item.contains_net(net_number)
        }
        ItemKind::WireObstacleArea(_) => true,
        _ => false,
    }
}
