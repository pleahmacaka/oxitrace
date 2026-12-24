// ported from: board/searchtree/ShapeSearchTree.java

use oxitrace_board::datastructures::min_area_tree::layer_mask;
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::searchtree::{ShapeSearchTree, TreeObject, TreeVariant};
use oxitrace_geometry::{IntBox, Line, LineSegment, PolylineShapeOps, Side, TileShape};

use super::{shape_search_tree_45_degree, shape_search_tree_90_degree};

#[derive(Clone, Debug)]
pub struct IncompleteShape {
    pub shape: TileShape,
    pub layer: i32,
    pub contained: TileShape,
}

#[derive(Clone, Copy, Debug)]
pub struct IncompleteRoomInput<'a> {
    pub shape: Option<&'a TileShape>,
    pub layer: i32,
    pub contained: &'a TileShape,
}

pub fn object_is_trace_obstacle(
    board: &BasicBoard,
    object: TreeObject,
    shape_index: usize,
    net_number: i32,
) -> bool {
    match object.item_id() {
        Some(id) => board.item(id).is_some_and(|item| {
            (!board.plane_escape_obstacles.is_empty() && board.plane_escape_obstacles.contains(&id))
                || item.is_trace_obstacle_at(board, net_number, shape_index)
        }),
        None => true,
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
    match tree.variant {
        TreeVariant::Plain => {
            complete_plain_shape(tree, board, room, net_number, ignore_object, ignore_shape)
        }
        TreeVariant::FortyfiveDegree => shape_search_tree_45_degree::complete_shape(
            tree,
            board,
            room,
            net_number,
            ignore_object,
            ignore_shape,
        ),
        TreeVariant::NinetyDegree => shape_search_tree_90_degree::complete_shape(
            tree,
            board,
            room,
            net_number,
            ignore_object,
            ignore_shape,
        ),
    }
}

fn complete_plain_shape(
    tree: &ShapeSearchTree,
    board: &BasicBoard,
    room: IncompleteRoomInput,
    net_number: i32,
    ignore_object: Option<TreeObject>,
    ignore_shape: Option<&TileShape>,
) -> Vec<IncompleteShape> {
    if tree.tree.roots().next().is_none() {
        return Vec::new();
    }

    let board_box = TileShape::Box(board.bounding_box);
    let start_shape = match room.shape {
        Some(shape) => board_box.intersection(shape),
        None => board_box,
    };
    let Some(bounding_shape) = start_shape.bounding_shape(tree.tree.bounding_directions) else {
        return Vec::new();
    };
    let mut result = Vec::new();

    if start_shape.dimension() == 2 {
        result.push(IncompleteShape {
            shape: start_shape,
            layer: room.layer,
            contained: room.contained.clone(),
        });
    }

    let mut leaves = Vec::new();
    tree.tree
        .collect_overlaps_masked(&bounding_shape, layer_mask(room.layer), &mut leaves);
    leaves.sort_by(|&a, &b| tree.tree.compare_leaves(a, b));

    for leaf in leaves {
        let (object, shape_index) = tree.tree.leaf(leaf);

        if !object_is_trace_obstacle(board, object, shape_index, net_number)
            || tree.object_layer(board, object, shape_index) != room.layer
            || Some(object) == ignore_object
        {
            continue;
        }

        let Some(object_shape) = tree.object_shape(board, object, shape_index) else {
            continue;
        };
        let mut new_result = Vec::new();

        for current in result {
            let intersection = current.shape.intersection(&object_shape);
            let ignore_room = intersection.dimension() == 2
                && object.room_id().is_some()
                && ignore_shape.is_some_and(|s| s.contains_tile(&intersection));

            if intersection.dimension() == 2 && !ignore_room {
                new_result.extend(restrain_shape(&current, &object_shape));
            } else {
                new_result.push(current);
            }
        }

        result = new_result;
    }

    divide_large_room(result, &board.bounding_box)
}

fn restrain_shape(room: &IncompleteShape, obstacle_shape: &TileShape) -> Vec<IncompleteShape> {
    let mut result = Vec::new();
    let obstacle_simplex = obstacle_shape.to_simplex();
    let contained = TileShape::Simplex(room.contained.to_simplex());

    if contained.is_empty() {
        return result;
    }

    let room_shape = &room.shape;
    let mut cut_line: Option<Line> = None;
    let mut cut_line_distance = -1.0;

    for i in 0..obstacle_simplex.border_line_count() {
        let segment = LineSegment::from_shape(&obstacle_simplex, i);

        if room_shape.is_intersected_interior_by_segment(&segment) {
            let current_line = obstacle_simplex.border_line(i);
            let current_min_distance = contained.distance_to_the_left(&current_line);

            if current_min_distance > cut_line_distance {
                cut_line_distance = current_min_distance;
                cut_line = Some(current_line.opposite());
            }
        }
    }

    if let Some(cut_line) = cut_line {
        let piece = room_shape.intersection(&TileShape::from_line(cut_line));

        if piece.dimension() >= 2 {
            result.push(IncompleteShape {
                shape: piece,
                layer: room.layer,
                contained,
            });
        }

        return result;
    }

    if contained.dimension() < 1 {
        return result;
    }

    for i in 0..obstacle_simplex.border_line_count() {
        let segment = LineSegment::from_shape(&obstacle_simplex, i);

        if room_shape.is_intersected_interior_by_segment(&segment) {
            let current_line = obstacle_simplex.border_line(i);

            if contained.side_of_line(&current_line) == Side::Collinear {
                cut_line = Some(current_line.opposite());

                break;
            }
        }
    }

    let Some(cut_line) = cut_line else {
        return result;
    };
    let cut_half_plane = TileShape::from_line(cut_line);
    let piece = room_shape.intersection(&cut_half_plane);

    if piece.dimension() >= 2 {
        result.push(IncompleteShape {
            shape: piece,
            layer: room.layer,
            contained: contained.intersection(&cut_half_plane),
        });
    }

    let opposite_half_plane = TileShape::from_line(cut_line.opposite());
    let rest_piece = room_shape.intersection(&opposite_half_plane);

    if rest_piece.dimension() >= 2 {
        let rest_room = IncompleteShape {
            shape: rest_piece,
            layer: room.layer,
            contained: contained.intersection(&opposite_half_plane),
        };
        result.extend(restrain_shape(&rest_room, obstacle_shape));
    }

    result
}

pub(crate) fn divide_large_room(
    rooms: Vec<IncompleteShape>,
    board_bounding_box: &IntBox,
) -> Vec<IncompleteShape> {
    let [room] = rooms.as_slice() else {
        return rooms;
    };
    let room_box = room.shape.bounding_box();

    if 2 * room_box.height() <= board_bounding_box.height()
        || 2 * room_box.width() <= board_bounding_box.width()
    {
        return rooms;
    }

    let max_section_width =
        0.5 * f64::from(board_bounding_box.height().max(board_bounding_box.width()));

    room.shape
        .divide_into_sections(max_section_width)
        .into_iter()
        .map(|section| IncompleteShape {
            contained: section.intersection(&room.contained),
            shape: section,
            layer: room.layer,
        })
        .collect()
}
