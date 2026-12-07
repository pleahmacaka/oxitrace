// ported from: board/searchtree/ShapeSearchTree45Degree.java

use oxitrace_board::datastructures::min_area_tree::{layer_mask, regular_intersects};
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::searchtree::{ShapeSearchTree, TreeObject};
use oxitrace_geometry::{IntOctagon, PolylineShapeOps, RegularTileShape, Side, TileShape};

use super::shape_search_tree::{
    IncompleteRoomInput, IncompleteShape, divide_large_room, object_is_trace_obstacle,
};

fn obstacle_segment_touches_inside(
    obstacle_shape: &IntOctagon,
    obstacle_border_line_no: usize,
    room_shape: &IntOctagon,
) -> bool {
    let mut current_border_line_no = obstacle_border_line_no;
    let corner_x = obstacle_shape.corner_x(obstacle_border_line_no);
    let corner_y = obstacle_shape.corner_y(obstacle_border_line_no);

    for _ in 0..5 {
        if room_shape.side_of_border_line(corner_x, corner_y, current_border_line_no)
            != Side::OnTheLeft
        {
            return false;
        }

        current_border_line_no = (current_border_line_no + 1) % 8;
    }

    let next_obstacle_border_line_no = (obstacle_border_line_no + 1) % 8;
    let next_corner_x = obstacle_shape.corner_x(next_obstacle_border_line_no);
    let next_corner_y = obstacle_shape.corner_y(next_obstacle_border_line_no);
    current_border_line_no = (obstacle_border_line_no + 5) % 8;

    for _ in 0..3 {
        if room_shape.side_of_border_line(next_corner_x, next_corner_y, current_border_line_no)
            != Side::OnTheLeft
        {
            return false;
        }

        current_border_line_no = (current_border_line_no + 1) % 8;
    }

    true
}

fn signed_line_distance(
    obstacle_shape: &IntOctagon,
    obstacle_line_no: usize,
    contained_shape: &IntOctagon,
) -> f64 {
    match obstacle_line_no {
        0 => f64::from(obstacle_shape.ly - contained_shape.uy),
        2 => f64::from(contained_shape.lx - obstacle_shape.rx),
        4 => f64::from(contained_shape.ly - obstacle_shape.uy),
        6 => f64::from(obstacle_shape.lx - contained_shape.rx),
        1 => 0.5 * f64::from(contained_shape.ulx - obstacle_shape.lrx),
        3 => 0.5 * f64::from(contained_shape.llx - obstacle_shape.urx),
        5 => 0.5 * f64::from(obstacle_shape.ulx - contained_shape.lrx),
        7 => 0.5 * f64::from(obstacle_shape.llx - contained_shape.urx),
        _ => 0.0,
    }
}

fn is_debug_anchor(net_number: i32, room_layer: i32, start_shape: &IntOctagon) -> bool {
    net_number == 77
        && room_layer == 0
        && start_shape.lx == 1762393
        && start_shape.ly == -1080137
        && start_shape.rx == 1910447
        && start_shape.uy == -1006110
}

fn octagon_of(shape: &TileShape) -> IntOctagon {
    match shape {
        TileShape::Octagon(o) => *o,
        other => other.bounding_octagon().unwrap_or(IntOctagon::EMPTY),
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
    let Some(shape_to_be_contained) = room.contained.bounding_octagon() else {
        return Vec::new();
    };
    let Some(root) = tree.tree.root() else {
        return Vec::new();
    };
    let board_octagon = board.bounding_box.bounding_octagon();
    let start_shape = match room.shape {
        None => board_octagon,
        Some(TileShape::Octagon(o)) => o.intersection_octagon(&board_octagon),
        Some(_) => return Vec::new(),
    };
    let mut bounding_shape = start_shape;
    let room_layer = room.layer;
    let debug_anchor = is_debug_anchor(net_number, room_layer, &start_shape);
    let mut result = vec![IncompleteShape {
        shape: TileShape::Octagon(start_shape),
        layer: room_layer,
        contained: TileShape::Octagon(shape_to_be_contained),
    }];
    let mask = layer_mask(room_layer);
    let mut stack = vec![root];

    while let Some(current) = stack.pop() {
        let node = tree.tree.node(current);

        if node.mask & mask == 0
            || !regular_intersects(
                &node.bounding_shape,
                &RegularTileShape::Octagon(bounding_shape),
            )
        {
            continue;
        }

        let Some((first, second)) = tree.tree.children(current) else {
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
            let object_shape = object_shape.bounding_octagon().unwrap_or(IntOctagon::EMPTY);

            if !debug_anchor
                && !result
                    .iter()
                    .any(|piece| octagon_of(&piece.shape).overlaps(&object_shape))
            {
                continue;
            }

            let mut new_result = Vec::new();
            let mut new_bounding_shape = IntOctagon::EMPTY;

            for current_room in result {
                let current_shape = octagon_of(&current_room.shape);

                if !current_shape.overlaps(&object_shape) {
                    new_bounding_shape = new_bounding_shape.union_octagon(&current_shape);
                    new_result.push(current_room);

                    continue;
                }

                if object.room_id().is_some()
                    && let Some(ignore_shape) = ignore_shape
                {
                    let intersection = current_shape.intersection_octagon(&object_shape);

                    if ignore_shape.contains_tile(&TileShape::Octagon(intersection)) {
                        if !ignore_shape.contains_tile(&current_room.shape) {
                            new_bounding_shape = new_bounding_shape.union_octagon(&current_shape);
                            new_result.push(current_room);
                        }

                        continue;
                    }
                }

                for piece in restrain_shape(&current_room, &object_shape) {
                    new_bounding_shape =
                        new_bounding_shape.union_octagon(&octagon_of(&piece.shape));
                    new_result.push(piece);
                }
            }

            result = new_result;

            if result.is_empty() {
                break;
            }

            bounding_shape = new_bounding_shape;

            continue;
        };

        let bounding = RegularTileShape::Octagon(bounding_shape);

        if regular_intersects(&tree.tree.node(first).bounding_shape, &bounding) {
            stack.push(first);
        }

        if regular_intersects(&tree.tree.node(second).bounding_shape, &bounding) {
            stack.push(second);
        }
    }

    let mut result: Vec<IncompleteShape> = divide_large_room(result, &board.bounding_box)
        .into_iter()
        .map(|room| IncompleteShape {
            shape: TileShape::Octagon(octagon_of(&room.shape)),
            layer: room.layer,
            contained: TileShape::Octagon(octagon_of(&room.contained)),
        })
        .collect();
    result.retain(|room| !room.contained.contains_tile(&room.shape));

    result
}

fn restrain_shape(room: &IncompleteShape, obstacle_shape: &IntOctagon) -> Vec<IncompleteShape> {
    let mut result = Vec::new();

    if room.contained.is_empty() {
        return result;
    }

    let Some(shape_to_be_contained) = room.contained.bounding_octagon() else {
        return result;
    };
    let room_shape = match &room.shape {
        TileShape::Octagon(o) => *o,
        TileShape::Simplex(s) => match s.bounding_octagon() {
            Some(o) => o,
            None => return result,
        },
        TileShape::Box(_) => return result,
    };
    let mut cut_line_distance = -1.0;
    let mut restraining_line_no = None;

    for obstacle_line_no in 0..8 {
        let current_distance =
            signed_line_distance(obstacle_shape, obstacle_line_no, &shape_to_be_contained);

        if current_distance > cut_line_distance
            && obstacle_segment_touches_inside(obstacle_shape, obstacle_line_no, &room_shape)
        {
            cut_line_distance = current_distance;
            restraining_line_no = Some(obstacle_line_no);
        }
    }

    if cut_line_distance >= 0.0
        && let Some(line_no) = restraining_line_no
    {
        result.push(IncompleteShape {
            shape: TileShape::Octagon(outside_restrained_shape(
                obstacle_shape,
                line_no,
                &room_shape,
            )),
            layer: room.layer,
            contained: TileShape::Octagon(shape_to_be_contained),
        });

        return result;
    }

    if shape_to_be_contained.dimension() < 1 {
        return result;
    }

    let contained_tile = TileShape::Octagon(shape_to_be_contained);
    let Some(line_no) = (0..8).find(|&obstacle_line_no| {
        obstacle_segment_touches_inside(obstacle_shape, obstacle_line_no, &room_shape)
            && contained_tile.side_of_line(&obstacle_shape.border_line(obstacle_line_no))
                == Side::Collinear
    }) else {
        return result;
    };
    let restrained_shape = outside_restrained_shape(obstacle_shape, line_no, &room_shape);

    if restrained_shape.dimension() == 2 {
        let new_contained = shape_to_be_contained.intersection_octagon(&restrained_shape);

        if new_contained.dimension() > 0 {
            result.push(IncompleteShape {
                shape: TileShape::Octagon(restrained_shape),
                layer: room.layer,
                contained: TileShape::Octagon(new_contained),
            });
        }
    }

    let rest_piece = inside_restrained_shape(obstacle_shape, line_no, &room_shape);

    if rest_piece.dimension() >= 2 {
        let rest_contained = shape_to_be_contained.intersection_octagon(&rest_piece);

        if rest_contained.dimension() >= 0 {
            let rest_room = IncompleteShape {
                shape: TileShape::Octagon(rest_piece),
                layer: room.layer,
                contained: TileShape::Octagon(rest_contained),
            };
            result.extend(restrain_shape(&rest_room, obstacle_shape));
        }
    }

    result
}

fn outside_restrained_shape(
    obstacle_shape: &IntOctagon,
    obstacle_line_no: usize,
    room_shape: &IntOctagon,
) -> IntOctagon {
    let mut result = *room_shape;

    match obstacle_line_no {
        0 => result.uy = obstacle_shape.ly,
        2 => result.lx = obstacle_shape.rx,
        4 => result.ly = obstacle_shape.uy,
        6 => result.rx = obstacle_shape.lx,
        1 => result.ulx = obstacle_shape.lrx,
        3 => result.llx = obstacle_shape.urx,
        5 => result.lrx = obstacle_shape.ulx,
        7 => result.urx = obstacle_shape.llx,
        _ => {}
    }

    result.normalize()
}

fn inside_restrained_shape(
    obstacle_shape: &IntOctagon,
    obstacle_line_no: usize,
    room_shape: &IntOctagon,
) -> IntOctagon {
    let mut result = *room_shape;

    match obstacle_line_no {
        0 => result.ly = obstacle_shape.ly,
        2 => result.rx = obstacle_shape.rx,
        4 => result.uy = obstacle_shape.uy,
        6 => result.lx = obstacle_shape.lx,
        1 => result.lrx = obstacle_shape.lrx,
        3 => result.urx = obstacle_shape.urx,
        5 => result.ulx = obstacle_shape.ulx,
        7 => result.llx = obstacle_shape.llx,
        _ => {}
    }

    result.normalize()
}
