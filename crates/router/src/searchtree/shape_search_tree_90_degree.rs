// ported from: board/searchtree/ShapeSearchTree90Degree.java

use oxitrace_board::datastructures::min_area_tree::{layer_mask, regular_intersects};
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::searchtree::{ShapeSearchTree, TreeObject};
use oxitrace_geometry::{IntBox, PolylineShapeOps, RegularTileShape, TileShape};

use super::shape_search_tree::{IncompleteRoomInput, IncompleteShape, object_is_trace_obstacle};

fn box_room(shape: IntBox, layer: i32, contained: IntBox) -> IncompleteShape {
    IncompleteShape {
        shape: TileShape::Box(shape),
        layer,
        contained: TileShape::Box(contained),
    }
}

pub fn complete_shape(
    tree: &ShapeSearchTree,
    board: &BasicBoard,
    room: IncompleteRoomInput,
    net_number: i32,
    ignore_object: Option<TreeObject>,
    ignore_shape: Option<&TileShape>,
) -> Vec<IncompleteShape> {
    let TileShape::Box(shape_to_be_contained) = room.contained else {
        return Vec::new();
    };
    let Some(root) = tree.tree.root() else {
        return Vec::new();
    };
    let start_shape = match room.shape {
        None => board.bounding_box,
        Some(TileShape::Box(b)) => b.intersection(&board.bounding_box),
        Some(_) => return Vec::new(),
    };
    let mut bounding_shape = start_shape;
    let room_layer = room.layer;
    let mut result = vec![box_room(start_shape, room_layer, *shape_to_be_contained)];
    let mask = layer_mask(room_layer);
    let mut stack = vec![root];

    while let Some(current) = stack.pop() {
        if tree.tree.node(current).mask & mask == 0
            || !regular_intersects(
                &tree.tree.node(current).bounding_shape,
                &RegularTileShape::Box(bounding_shape),
            )
        {
            continue;
        }

        if let Some((first, second)) = tree.tree.children(current) {
            stack.push(first);
            stack.push(second);

            continue;
        }

        let (object, shape_index) = tree.tree.leaf(current);

        if !object_is_trace_obstacle(board, object, shape_index, net_number)
            || tree.object_layer(board, object, shape_index) != room_layer
            || Some(object) == ignore_object
        {
            continue;
        }

        let Some(object_shape) = tree.object_shape(board, object, shape_index) else {
            continue;
        };
        let object_shape = object_shape.bounding_box();
        let mut new_result = Vec::new();
        let mut new_bounding_shape = IntBox::EMPTY;

        for current_room in result {
            let current_shape = current_room.shape.bounding_box();

            if !current_shape.overlaps(&object_shape) {
                new_bounding_shape = new_bounding_shape.union(&current_shape);
                new_result.push(current_room);

                continue;
            }

            if object.room_id().is_some()
                && let Some(ignore_shape) = ignore_shape
                && ignore_shape
                    .contains_tile(&TileShape::Box(current_shape.intersection(&object_shape)))
            {
                if !ignore_shape.contains_tile(&TileShape::Box(current_shape)) {
                    new_result.push(current_room);
                    new_bounding_shape = new_bounding_shape.union(&current_shape);
                }

                continue;
            }

            new_result.extend(restrain_shape(&current_room, &object_shape));

            for piece in &new_result {
                new_bounding_shape = new_bounding_shape.union(&piece.shape.bounding_box());
            }
        }

        result = new_result;
        bounding_shape = new_bounding_shape;
    }

    result
}

fn restrain_shape(room: &IncompleteShape, obstacle_shape: &IntBox) -> Vec<IncompleteShape> {
    let mut result = Vec::new();

    if room.contained.is_empty() {
        return result;
    }

    let room_shape = room.shape.bounding_box();
    let contained = room.contained.bounding_box();
    let layer = room.layer;
    let mut cut_line_distance = 0;
    let mut restrained_shape = None;

    if room_shape.ll.x < obstacle_shape.ur.x
        && room_shape.ur.x > obstacle_shape.ur.x
        && room_shape.ur.y > obstacle_shape.ll.y
        && room_shape.ll.y < obstacle_shape.ur.y
    {
        let current_distance = contained.ll.x - obstacle_shape.ur.x;

        if current_distance > cut_line_distance {
            cut_line_distance = current_distance;
            restrained_shape = Some(IntBox::new(
                obstacle_shape.ur.x,
                room_shape.ll.y,
                room_shape.ur.x,
                room_shape.ur.y,
            ));
        }
    }

    if room_shape.ll.x < obstacle_shape.ll.x
        && room_shape.ur.x > obstacle_shape.ll.x
        && room_shape.ur.y > obstacle_shape.ll.y
        && room_shape.ll.y < obstacle_shape.ur.y
    {
        let current_distance = obstacle_shape.ll.x - contained.ur.x;

        if current_distance > cut_line_distance {
            cut_line_distance = current_distance;
            restrained_shape = Some(IntBox::new(
                room_shape.ll.x,
                room_shape.ll.y,
                obstacle_shape.ll.x,
                room_shape.ur.y,
            ));
        }
    }

    if room_shape.ll.y < obstacle_shape.ll.y
        && room_shape.ur.y > obstacle_shape.ll.y
        && room_shape.ur.x > obstacle_shape.ll.x
        && room_shape.ll.x < obstacle_shape.ur.x
    {
        let current_distance = obstacle_shape.ll.y - contained.ur.y;

        if current_distance > cut_line_distance {
            cut_line_distance = current_distance;
            restrained_shape = Some(IntBox::new(
                room_shape.ll.x,
                room_shape.ll.y,
                room_shape.ur.x,
                obstacle_shape.ll.y,
            ));
        }
    }

    if room_shape.ll.y < obstacle_shape.ur.y
        && room_shape.ur.y > obstacle_shape.ur.y
        && room_shape.ur.x > obstacle_shape.ll.x
        && room_shape.ll.x < obstacle_shape.ur.x
    {
        let current_distance = contained.ll.y - obstacle_shape.ur.y;

        if current_distance > cut_line_distance {
            restrained_shape = Some(IntBox::new(
                room_shape.ll.x,
                obstacle_shape.ur.y,
                room_shape.ur.x,
                room_shape.ur.y,
            ));
        }
    }

    if let Some(restrained_shape) = restrained_shape {
        result.push(box_room(restrained_shape, layer, contained));

        return result;
    }

    let is = contained.intersection(obstacle_shape);

    if is.is_empty() {
        return result;
    }

    let split =
        if is.ll.x > room_shape.ll.x && is.ll.x == obstacle_shape.ll.x && is.ll.x < room_shape.ur.x
        {
            Some((
                IntBox::new(room_shape.ll.x, room_shape.ll.y, is.ll.x, room_shape.ur.y),
                IntBox::new(is.ll.x, room_shape.ll.y, room_shape.ur.x, room_shape.ur.y),
            ))
        } else if is.ur.x > room_shape.ll.x
            && is.ur.x == obstacle_shape.ur.x
            && is.ur.x < room_shape.ur.x
        {
            Some((
                IntBox::new(is.ur.x, room_shape.ll.y, room_shape.ur.x, room_shape.ur.y),
                IntBox::new(room_shape.ll.x, room_shape.ll.y, is.ur.x, room_shape.ur.y),
            ))
        } else if is.ll.y > room_shape.ll.y
            && is.ll.y == obstacle_shape.ll.y
            && is.ll.y < room_shape.ur.y
        {
            Some((
                IntBox::new(room_shape.ll.x, room_shape.ll.y, room_shape.ur.x, is.ll.y),
                IntBox::new(room_shape.ll.x, is.ll.y, room_shape.ur.x, room_shape.ur.y),
            ))
        } else if is.ur.y > room_shape.ll.y
            && is.ur.y == obstacle_shape.ur.y
            && is.ur.y < room_shape.ur.y
        {
            Some((
                IntBox::new(room_shape.ll.x, is.ur.y, room_shape.ur.x, room_shape.ur.y),
                IntBox::new(room_shape.ll.x, room_shape.ll.y, room_shape.ur.x, is.ur.y),
            ))
        } else {
            None
        };

    if let Some((new_shape1, new_shape2)) = split {
        let new_contained = contained.intersection(&new_shape1);

        if new_contained.dimension() > 0 {
            result.push(box_room(new_shape1, layer, new_contained));
            let rest = box_room(new_shape2, layer, contained.intersection(&new_shape2));
            result.extend(restrain_shape(&rest, obstacle_shape));
        }
    }

    result
}
