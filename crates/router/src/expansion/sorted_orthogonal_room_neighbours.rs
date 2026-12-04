// ported from: autoroute/expansion/SortedOrthogonalRoomNeighbours.java

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::searchtree::TreeObject;
use oxitrace_geometry::{CRIT_INT, IntBox, TileShape};

use super::expansion_room::RoomId;
use super::sorted_room_neighbours::{FromInfo, FromRoom};
use crate::java_tree_set::JavaTreeSet;
use crate::maze::AutorouteEngine;
use crate::searchtree::{
    IncompleteRoomInput, IncompleteShape, complete_shape, object_is_trace_obstacle,
};

struct OrthogonalNeighbour {
    object: TreeObject,
    intersection: IntBox,
    first_touching_side: i32,
    last_touching_side: i32,
}

impl OrthogonalNeighbour {
    fn new(
        object: TreeObject,
        is: IntBox,
        room: &IntBox,
        edge_interior_touches_obstacle: &mut [bool; 4],
    ) -> OrthogonalNeighbour {
        if is.ll.y == room.ll.y && is.ur.x > room.ll.x && is.ll.x < room.ur.x {
            edge_interior_touches_obstacle[0] = true;
        }

        if is.ur.x == room.ur.x && is.ur.y > room.ll.y && is.ll.y < room.ur.y {
            edge_interior_touches_obstacle[1] = true;
        }

        if is.ur.y == room.ur.y && is.ur.x > room.ll.x && is.ll.x < room.ur.x {
            edge_interior_touches_obstacle[2] = true;
        }

        if is.ll.x == room.ll.x && is.ur.y > room.ll.y && is.ll.y < room.ur.y {
            edge_interior_touches_obstacle[3] = true;
        }

        let first_touching_side = if is.ll.y == room.ll.y && is.ll.x > room.ll.x {
            0
        } else if is.ur.x == room.ur.x && is.ll.y > room.ll.y {
            1
        } else if is.ur.y == room.ur.y {
            2
        } else if is.ll.x == room.ll.x {
            3
        } else {
            -1
        };
        let last_touching_side = if is.ll.x == room.ll.x && is.ll.y > room.ll.y {
            3
        } else if is.ur.y == room.ur.y && is.ll.x > room.ll.x {
            2
        } else if is.ur.x == room.ur.x {
            1
        } else if is.ll.y == room.ll.y {
            0
        } else {
            -1
        };

        OrthogonalNeighbour {
            object,
            intersection: is,
            first_touching_side,
            last_touching_side,
        }
    }

    fn compare(&self, other: &OrthogonalNeighbour) -> i32 {
        if self.first_touching_side > other.first_touching_side {
            return 1;
        }

        if self.first_touching_side < other.first_touching_side {
            return -1;
        }

        let is1 = &self.intersection;
        let is2 = &other.intersection;
        let mut cmp_value = match self.first_touching_side {
            0 => is1.ll.x - is2.ll.x,
            1 => is1.ll.y - is2.ll.y,
            2 => is2.ur.x - is1.ur.x,
            3 => is2.ur.y - is1.ur.y,
            _ => return 0,
        };

        if cmp_value == 0 {
            let this_diff = (self.last_touching_side - self.first_touching_side + 4) % 4;
            let other_diff = (other.last_touching_side - other.first_touching_side + 4) % 4;

            if this_diff > other_diff {
                return 1;
            }

            if this_diff < other_diff {
                return -1;
            }

            cmp_value = match self.last_touching_side {
                0 => is1.ur.x - is2.ur.x,
                1 => is1.ur.y - is2.ur.y,
                2 => is2.ll.x - is1.ll.x,
                3 => is2.ll.y - is1.ll.y,
                _ => return 0,
            };
        }

        if cmp_value == 0 {
            cmp_value = self.object.0.wrapping_sub(other.object.0);
        }

        cmp_value
    }
}

struct ContextOrthogonal {
    completed: RoomId,
    room_shape: IntBox,
    layer: i32,
    is_obstacle_expansion_room: bool,
    board_bounds: IntBox,
}

fn remove_border_line(room: &IntBox, remove_edge_no: usize) -> IntBox {
    match remove_edge_no {
        0 => IntBox::new(room.ll.x, -CRIT_INT, room.ur.x, room.ur.y),
        1 => IntBox::new(room.ll.x, room.ll.y, CRIT_INT, room.ur.y),
        2 => IntBox::new(room.ll.x, room.ll.y, room.ur.x, CRIT_INT),
        _ => IntBox::new(-CRIT_INT, room.ll.y, room.ur.x, room.ur.y),
    }
}

impl AutorouteEngine {
    pub(crate) fn calculate_orthogonal(
        &mut self,
        board: &mut BasicBoard,
        mut from: FromRoom,
    ) -> Option<RoomId> {
        loop {
            let info = from.info(self);
            let room_id_no_consumed = self.generate_room_id_no();
            let TileShape::Box(room_shape) = info.shape else {
                return None;
            };
            let completed = self.begin_completion_with_id(&from, &info, room_id_no_consumed);
            let context = ContextOrthogonal {
                completed,
                room_shape,
                layer: info.layer,
                is_obstacle_expansion_room: from.is_obstacle(),
                board_bounds: board.bounding_box,
            };
            let mut edge_interior_touches_obstacle = [false; 4];
            let neighbours = self.neighbours_orthogonal(
                board,
                &context,
                &info,
                &mut edge_interior_touches_obstacle,
            )?;

            if let FromRoom::Incomplete(room) = &mut from
                && self.try_remove_edge_orthogonal(
                    board,
                    room,
                    &context,
                    &edge_interior_touches_obstacle,
                )
            {
                self.discard_completion(completed);

                continue;
            }

            if neighbours.is_empty() {
                if from.is_obstacle() {
                    self.orthogonal_rooms_with_empty_neighbours(&context);
                }
            } else {
                self.new_incomplete_rooms_orthogonal(&context, &neighbours);
            }

            return Some(completed);
        }
    }

    fn orthogonal_rooms_with_empty_neighbours(&mut self, context: &ContextOrthogonal) {
        let room_box = context.room_shape;
        let bounding_box = context.board_bounds;

        for i in 0..4 {
            let new_room_box = match i {
                0 => IntBox::new(
                    bounding_box.ll.x,
                    bounding_box.ll.y,
                    bounding_box.ur.x,
                    room_box.ll.y,
                ),
                1 => IntBox::new(
                    room_box.ur.x,
                    bounding_box.ll.y,
                    bounding_box.ur.x,
                    bounding_box.ur.y,
                ),
                2 => IntBox::new(
                    bounding_box.ll.x,
                    room_box.ur.y,
                    bounding_box.ur.x,
                    bounding_box.ur.y,
                ),
                _ => IntBox::new(
                    bounding_box.ll.x,
                    bounding_box.ll.y,
                    room_box.ll.x,
                    bounding_box.ur.y,
                ),
            };
            let new_contained_box = room_box.intersection(&new_room_box);
            let new_room = self.add_incomplete_expansion_room(
                TileShape::Box(new_room_box),
                context.layer,
                TileShape::Box(new_contained_box),
            );
            self.add_door(context.completed, new_room, 1);
        }
    }

    fn neighbours_orthogonal(
        &mut self,
        board: &BasicBoard,
        context: &ContextOrthogonal,
        info: &FromInfo,
        edge_interior_touches_obstacle: &mut [bool; 4],
    ) -> Option<Vec<OrthogonalNeighbour>> {
        let completed = context.completed;
        let net_number = self.net_number();
        let mut sorted = JavaTreeSet::new();

        for entry in self.sorted_overlaps(board, &info.shape, info.layer) {
            let object = entry.object;
            let shape_index = entry.shape_index;

            if self.rooms[completed].is_complete_free()
                && !object_is_trace_obstacle(board, object, shape_index, net_number)
            {
                self.calculate_target_door_entry(board, completed, entry);

                continue;
            }

            let Some(TileShape::Box(current_box)) =
                self.tree(board).object_shape(board, object, shape_index)
            else {
                return None;
            };
            let intersection = context.room_shape.intersection(&current_box);
            let dimension = intersection.dimension();

            if dimension > 1 && self.rooms[completed].is_obstacle() {
                self.overlap_with_obstacle(board, completed, object, shape_index);

                continue;
            }

            if dimension < 0 {
                continue;
            }

            let neighbour = OrthogonalNeighbour::new(
                object,
                intersection,
                &context.room_shape,
                edge_interior_touches_obstacle,
            );
            sorted.insert(neighbour, OrthogonalNeighbour::compare);

            if dimension > 0
                && let Some(neighbour_room) = self.neighbour_room(board, object, shape_index)
                && self.insert_door_ok(
                    board,
                    completed,
                    neighbour_room,
                    &TileShape::Box(intersection),
                )
            {
                self.add_door_with_intersection(completed, neighbour_room);
            }
        }

        Some(sorted.into_vec())
    }

    fn try_remove_edge_orthogonal(
        &self,
        board: &BasicBoard,
        room: &mut IncompleteShape,
        context: &ContextOrthogonal,
        edge_interior_touches_obstacle: &[bool; 4],
    ) -> bool {
        let TileShape::Box(room_box) = room.shape else {
            return false;
        };
        let room_area = room_box.area();
        let Some(remove_edge_no) = (0..4).find(|&i| !edge_interior_touches_obstacle[i]) else {
            return false;
        };
        let enlarged_box = remove_border_line(&room_box, remove_edge_no);
        let (ignore_shape, ignore_object) = self.largest_free_door(context.completed);
        let new_rooms = complete_shape(
            self.tree(board),
            board,
            IncompleteRoomInput {
                shape: Some(&TileShape::Box(enlarged_box)),
                layer: context.layer,
                contained: &room.contained,
            },
            self.net_number(),
            ignore_object,
            ignore_shape.as_ref(),
        );

        if let [new_room] = new_rooms.as_slice()
            && new_room.shape.area() > room_area
        {
            room.shape = new_room.shape.clone();
            room.contained = new_room.contained.clone();

            return true;
        }

        false
    }

    fn insert_incomplete_room_orthogonal(
        &mut self,
        context: &ContextOrthogonal,
        ll_x: i32,
        ll_y: i32,
        ur_x: i32,
        ur_y: i32,
    ) {
        let new_shape = IntBox::new(ll_x, ll_y, ur_x, ur_y);

        if new_shape.dimension() != 2 {
            return;
        }

        let new_contained_shape = context.room_shape.intersection(&new_shape);

        if new_contained_shape.is_empty() {
            return;
        }

        let door_dimension = new_shape.intersection(&context.room_shape).dimension();

        if door_dimension > 0 {
            let new_room = self.add_incomplete_expansion_room(
                TileShape::Box(new_shape),
                context.layer,
                TileShape::Box(new_contained_shape),
            );
            self.add_door(context.completed, new_room, door_dimension);
        }
    }

    fn new_incomplete_rooms_orthogonal(
        &mut self,
        context: &ContextOrthogonal,
        neighbours: &[OrthogonalNeighbour],
    ) {
        let board = context.board_bounds;
        let room = context.room_shape;
        let obstacle = context.is_obstacle_expansion_room;
        let mut prev_index = neighbours.len() - 1;

        for (next_index, next) in neighbours.iter().enumerate() {
            let prev = &neighbours[prev_index];
            let p = prev.intersection;
            let n = next.intersection;

            if !n.intersects(&p) {
                match next.first_touching_side {
                    0 => {
                        if prev.last_touching_side == 0 {
                            if p.ur.x < n.ll.x {
                                self.insert_incomplete_room_orthogonal(
                                    context, p.ur.x, board.ll.y, n.ll.x, room.ll.y,
                                );
                            }
                        } else if p.ll.y > room.ll.y || n.ll.x > room.ll.x {
                            if obstacle {
                                if prev.last_touching_side == 3 {
                                    self.insert_incomplete_room_orthogonal(
                                        context, board.ll.x, room.ll.y, room.ll.x, p.ll.y,
                                    );
                                }

                                self.insert_incomplete_room_orthogonal(
                                    context, room.ll.x, board.ll.y, n.ll.x, room.ll.y,
                                );
                            } else {
                                self.insert_incomplete_room_orthogonal(
                                    context, board.ll.x, board.ll.y, n.ll.x, p.ll.y,
                                );
                            }
                        }
                    }
                    1 => {
                        if prev.last_touching_side == 1 {
                            if p.ur.y < n.ll.y {
                                self.insert_incomplete_room_orthogonal(
                                    context, room.ur.x, p.ur.y, board.ur.x, n.ll.y,
                                );
                            }
                        } else if p.ur.x < room.ur.x || n.ll.y > room.ll.y {
                            if obstacle {
                                if prev.last_touching_side == 0 {
                                    self.insert_incomplete_room_orthogonal(
                                        context, p.ur.x, board.ll.y, room.ur.x, room.ll.y,
                                    );
                                }

                                self.insert_incomplete_room_orthogonal(
                                    context, room.ur.x, room.ll.y, room.ur.x, n.ll.y,
                                );
                            } else {
                                self.insert_incomplete_room_orthogonal(
                                    context, p.ur.x, board.ll.y, board.ur.x, n.ll.y,
                                );
                            }
                        }
                    }
                    2 => {
                        if prev.last_touching_side == 2 {
                            if p.ll.x > n.ur.x {
                                self.insert_incomplete_room_orthogonal(
                                    context, n.ur.x, room.ur.y, p.ll.x, board.ur.y,
                                );
                            }
                        } else if p.ur.y < room.ur.y || n.ur.x < room.ur.x {
                            if obstacle {
                                if prev.last_touching_side == 1 {
                                    self.insert_incomplete_room_orthogonal(
                                        context, room.ur.x, p.ur.y, board.ur.x, room.ur.y,
                                    );
                                }

                                self.insert_incomplete_room_orthogonal(
                                    context, n.ur.x, room.ur.y, room.ur.x, board.ur.y,
                                );
                            } else {
                                self.insert_incomplete_room_orthogonal(
                                    context, n.ur.x, p.ur.y, board.ur.x, board.ur.y,
                                );
                            }
                        }
                    }
                    3 => {
                        if prev.last_touching_side == 3 {
                            if p.ll.y > n.ur.y {
                                self.insert_incomplete_room_orthogonal(
                                    context, board.ll.x, n.ur.y, room.ll.x, p.ll.y,
                                );
                            }
                        } else if n.ur.y < room.ur.y || p.ll.x > room.ll.x {
                            if obstacle {
                                if prev.last_touching_side == 2 {
                                    self.insert_incomplete_room_orthogonal(
                                        context, room.ll.x, room.ur.y, p.ll.x, board.ur.y,
                                    );
                                }

                                self.insert_incomplete_room_orthogonal(
                                    context, board.ll.x, n.ur.y, room.ll.x, room.ur.y,
                                );
                            } else {
                                self.insert_incomplete_room_orthogonal(
                                    context, board.ll.x, n.ur.y, p.ll.x, board.ur.y,
                                );
                            }
                        }
                    }
                    _ => {}
                }
            }

            prev_index = next_index;
        }
    }
}
