// ported from: autoroute/expansion/Sorted45DegreeRoomNeighbours.java

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::searchtree::{TreeHit, TreeObject};
use oxitrace_geometry::{CRIT_INT, IntOctagon, PolylineShapeOps, TileShape};

use super::expansion_room::RoomId;
use super::sorted_room_neighbours::{FromInfo, FromRoom};
use crate::java_tree_set::JavaTreeSet;
use crate::maze::AutorouteEngine;
use crate::searchtree::{
    IncompleteRoomInput, IncompleteShape, complete_shape, object_is_trace_obstacle,
};

struct Neighbour45 {
    object: TreeObject,
    intersection: IntOctagon,
    first_touching_side: i32,
    last_touching_side: i32,
}

fn first_touching_side(is: &IntOctagon, room: &IntOctagon) -> i32 {
    if is.ly == room.ly && is.llx > room.llx {
        0
    } else if is.lrx == room.lrx && is.ly > room.ly {
        1
    } else if is.rx == room.rx && is.lrx < room.lrx {
        2
    } else if is.urx == room.urx && is.rx < room.rx {
        3
    } else if is.uy == room.uy && is.urx < room.urx {
        4
    } else if is.ulx == room.ulx && is.uy < room.uy {
        5
    } else if is.lx == room.lx && is.ulx > room.ulx {
        6
    } else if is.llx == room.llx && is.lx > room.lx {
        7
    } else {
        -1
    }
}

fn last_touching_side(is: &IntOctagon, room: &IntOctagon) -> i32 {
    if is.llx == room.llx && is.ly > room.ly {
        7
    } else if is.lx == room.lx && is.llx > room.llx {
        6
    } else if is.ulx == room.ulx && is.lx > room.lx {
        5
    } else if is.uy == room.uy && is.ulx > room.ulx {
        4
    } else if is.urx == room.urx && is.uy < room.uy {
        3
    } else if is.rx == room.rx && is.urx < room.urx {
        2
    } else if is.lrx == room.lrx && is.rx < room.rx {
        1
    } else if is.ly == room.ly && is.lrx < room.lrx {
        0
    } else {
        -1
    }
}

impl Neighbour45 {
    fn new(
        object: TreeObject,
        intersection: IntOctagon,
        room_shape: &IntOctagon,
        edge_interior_touches_obstacle: &mut [bool; 8],
    ) -> Neighbour45 {
        let first = first_touching_side(&intersection, room_shape);
        let last = if first < 0 {
            -1
        } else {
            last_touching_side(&intersection, room_shape)
        };
        let result = Neighbour45 {
            object,
            intersection,
            first_touching_side: first,
            last_touching_side: last,
        };

        if first < 0 || last < 0 {
            return result;
        }

        let mut next_side_no = first as usize;

        loop {
            let current_side_index = next_side_no;
            next_side_no = (next_side_no + 1) % 8;

            if !edge_interior_touches_obstacle[current_side_index] {
                let mut touch_only_at_corner = false;

                if current_side_index as i32 == first
                    && intersection.corner(current_side_index) == room_shape.corner(next_side_no)
                {
                    touch_only_at_corner = true;
                }

                if current_side_index as i32 == last
                    && intersection.corner(next_side_no) == room_shape.corner(current_side_index)
                {
                    touch_only_at_corner = true;
                }

                if !touch_only_at_corner {
                    edge_interior_touches_obstacle[current_side_index] = true;
                }
            }

            if current_side_index as i32 == last {
                break;
            }
        }

        result
    }

    fn compare(&self, other: &Neighbour45) -> i32 {
        if self.first_touching_side > other.first_touching_side {
            return 1;
        }

        if self.first_touching_side < other.first_touching_side {
            return -1;
        }

        let is1 = &self.intersection;
        let is2 = &other.intersection;
        let mut cmp_value = match self.first_touching_side {
            0 => is1.corner(0).x - is2.corner(0).x,
            1 => is1.corner(1).x - is2.corner(1).x,
            2 => is1.corner(2).y - is2.corner(2).y,
            3 => is1.corner(3).y - is2.corner(3).y,
            4 => is2.corner(4).x - is1.corner(4).x,
            5 => is2.corner(5).x - is1.corner(5).x,
            6 => is2.corner(6).y - is1.corner(6).y,
            7 => is2.corner(7).y - is1.corner(7).y,
            _ => return 0,
        };

        if cmp_value == 0 {
            let this_diff = (self.last_touching_side - self.first_touching_side + 8) % 8;
            let other_diff = (other.last_touching_side - other.first_touching_side + 8) % 8;

            if this_diff > other_diff {
                return 1;
            }

            if this_diff < other_diff {
                return -1;
            }

            cmp_value = match self.last_touching_side {
                0 => is1.corner(1).x - is2.corner(1).x,
                1 => is1.corner(2).x - is2.corner(2).x,
                2 => is1.corner(3).y - is2.corner(3).y,
                3 => is1.corner(4).y - is2.corner(4).y,
                4 => is2.corner(5).x - is1.corner(5).x,
                5 => is2.corner(6).x - is1.corner(6).x,
                6 => is2.corner(7).y - is1.corner(7).y,
                7 => is2.corner(0).y - is1.corner(0).y,
                _ => cmp_value,
            };
        }

        if cmp_value == 0 {
            cmp_value = self.object.0.wrapping_sub(other.object.0);
        }

        cmp_value
    }
}

struct Context45 {
    completed: RoomId,
    room_shape: IntOctagon,
    layer: i32,
    board_octagon: IntOctagon,
}

fn remove_not_touching_border_lines(room: &IntOctagon, touches: &[bool; 8]) -> IntOctagon {
    let pick = |side: usize, value: i32, open: i32| if touches[side] { value } else { open };

    IntOctagon::new(
        pick(6, room.lx, -CRIT_INT),
        pick(0, room.ly, -CRIT_INT),
        pick(2, room.rx, CRIT_INT),
        pick(4, room.uy, CRIT_INT),
        pick(5, room.ulx, -CRIT_INT),
        pick(1, room.lrx, CRIT_INT),
        pick(7, room.llx, -CRIT_INT),
        pick(3, room.urx, CRIT_INT),
    )
    .normalize()
}

impl AutorouteEngine {
    pub(crate) fn calculate_45_degree(
        &mut self,
        board: &mut BasicBoard,
        mut from: FromRoom,
    ) -> Option<RoomId> {
        loop {
            let info = from.info(self);
            let completed = self.begin_completion(&from, &info);
            let room_shape = info.shape.bounding_octagon()?;
            let context = Context45 {
                completed,
                room_shape,
                layer: info.layer,
                board_octagon: board.bounding_box.bounding_octagon(),
            };
            let mut edge_interior_touches_obstacle = [false; 8];
            let neighbours =
                self.neighbours_45(board, &context, &info, &mut edge_interior_touches_obstacle);

            if let FromRoom::Incomplete(room) = &mut from
                && self.try_remove_edge_line_45(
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
                    self.edge_incomplete_rooms_45(&context, 0, 7);
                }
            } else {
                self.new_incomplete_rooms_45(&context, from.is_obstacle(), &neighbours);
            }

            return Some(completed);
        }
    }

    fn neighbours_45(
        &mut self,
        board: &BasicBoard,
        context: &Context45,
        info: &FromInfo,
        edge_interior_touches_obstacle: &mut [bool; 8],
    ) -> Vec<Neighbour45> {
        let completed = context.completed;
        let net_number = self.net_number();
        let mut sorted = JavaTreeSet::new();
        let entries: Vec<TreeHit> = self.sorted_overlaps(board, &info.shape, info.layer);

        for entry in entries {
            let object = entry.object;
            let shape_index = entry.shape_index;

            if self.rooms[completed].is_complete_free()
                && !object_is_trace_obstacle(board, object, shape_index, net_number)
            {
                self.calculate_target_door_entry(board, completed, entry);

                continue;
            }

            let Some(current_oct) = self
                .tree(board)
                .object_shape(board, object, shape_index)
                .and_then(|shape| shape.bounding_octagon())
            else {
                continue;
            };
            let intersection = context.room_shape.intersection_octagon(&current_oct);
            let dimension = intersection.dimension();

            if dimension > 1 && self.rooms[completed].is_obstacle() {
                self.overlap_with_obstacle(board, completed, object, shape_index);

                continue;
            }

            if dimension < 0 {
                continue;
            }

            let neighbour = Neighbour45::new(
                object,
                intersection,
                &context.room_shape,
                edge_interior_touches_obstacle,
            );

            if neighbour.last_touching_side >= 0 {
                sorted.insert(neighbour, Neighbour45::compare);
            }

            if dimension > 0
                && let Some(neighbour_room) = self.neighbour_room(board, object, shape_index)
                && self.insert_door_ok(
                    board,
                    completed,
                    neighbour_room,
                    &TileShape::Octagon(intersection),
                )
            {
                self.add_door_with_intersection(completed, neighbour_room);
            }
        }

        sorted.into_vec()
    }

    fn try_remove_edge_line_45(
        &self,
        board: &BasicBoard,
        room: &mut IncompleteShape,
        context: &Context45,
        edge_interior_touches_obstacle: &[bool; 8],
    ) -> bool {
        let TileShape::Octagon(room_oct) = room.shape else {
            return false;
        };
        let room_area = room_oct.area();
        let room_tile = TileShape::Octagon(context.room_shape);
        let try_remove_edge_lines = (0..8).any(|i| {
            !edge_interior_touches_obstacle[i] && {
                let prev_corner = room_tile.corner_approx(i);
                let next_corner = room_tile.corner_approx(room_tile.next_no(i));

                prev_corner.distance_square(next_corner) > 1.0
            }
        });

        if !try_remove_edge_lines {
            return false;
        }

        let enlarged_oct =
            remove_not_touching_border_lines(&room_oct, edge_interior_touches_obstacle);
        let (ignore_shape, ignore_object) = self.largest_free_door(context.completed);
        let new_rooms = complete_shape(
            self.tree(board),
            board,
            IncompleteRoomInput {
                shape: Some(&TileShape::Octagon(enlarged_oct)),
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

    pub(crate) fn largest_free_door(
        &self,
        completed: RoomId,
    ) -> (Option<TileShape>, Option<TreeObject>) {
        let mut ignore_shape = None;
        let mut ignore_object = None;
        let mut max_door_area = 0.0;

        for &door in &self.rooms[completed].doors {
            if self.doors[door].dimension != 2 {
                continue;
            }

            let Some(other) = self.complete_other_room(door, completed) else {
                continue;
            };

            if !self.rooms[other].is_complete_free() {
                continue;
            }

            let current_door_shape = self.door_shape(door);
            let current_door_area = current_door_shape.area();

            if current_door_area > max_door_area {
                max_door_area = current_door_area;
                ignore_shape = Some(current_door_shape);
                ignore_object = self.rooms[other].object();
            }
        }

        (ignore_shape, ignore_object)
    }

    fn insert_incomplete_room_45(&mut self, context: &Context45, shape: IntOctagon) {
        let new_shape = shape.normalize();

        if new_shape.dimension() != 2 {
            return;
        }

        let new_contained_shape = context.room_shape.intersection_octagon(&new_shape);

        if new_contained_shape.is_empty() {
            return;
        }

        let door_dimension = new_contained_shape.dimension();

        if door_dimension > 0 {
            let new_room = self.add_incomplete_expansion_room(
                TileShape::Octagon(new_shape),
                context.layer,
                TileShape::Octagon(new_contained_shape),
            );
            self.add_door(context.completed, new_room, door_dimension);
        }
    }

    fn edge_incomplete_rooms_45(&mut self, context: &Context45, from_side: usize, to_side: usize) {
        let room = context.room_shape;
        let current_corner = room.corner(from_side);
        let mut current_side_index = from_side;

        loop {
            let next_side_no = (current_side_index + 1) % 8;
            let next_corner = room.corner(next_side_no);

            if current_corner != next_corner {
                let mut shape = context.board_octagon;

                match current_side_index {
                    0 => shape.uy = room.ly,
                    1 => shape.ulx = room.lrx,
                    2 => shape.lx = room.rx,
                    3 => shape.llx = room.urx,
                    4 => shape.ly = room.uy,
                    5 => shape.lrx = room.ulx,
                    6 => shape.rx = room.lx,
                    7 => shape.urx = room.llx,
                    _ => return,
                }

                self.insert_incomplete_room_45(context, shape);
            }

            if current_side_index == to_side {
                break;
            }

            current_side_index = next_side_no;
        }
    }

    fn obstacle_incomplete_rooms_45(
        &mut self,
        context: &Context45,
        prev: &Neighbour45,
        next: &Neighbour45,
        same_neighbour: bool,
    ) {
        let from_side_index = prev.last_touching_side;
        let to_side_index = next.first_touching_side;

        if from_side_index == to_side_index && !same_neighbour {
            return;
        }

        let room = context.room_shape;
        let mut shape = context.board_octagon;

        match from_side_index {
            0 => {
                shape.uy = room.ly;
                shape.ulx = prev.intersection.lrx;
            }
            1 => {
                shape.ulx = room.lrx;
                shape.lx = prev.intersection.rx;
            }
            2 => {
                shape.lx = room.rx;
                shape.llx = prev.intersection.urx;
            }
            3 => {
                shape.llx = room.urx;
                shape.ly = prev.intersection.uy;
            }
            4 => {
                shape.ly = room.uy;
                shape.lrx = prev.intersection.ulx;
            }
            5 => {
                shape.lrx = room.ulx;
                shape.rx = prev.intersection.lx;
            }
            6 => {
                shape.rx = room.lx;
                shape.urx = prev.intersection.llx;
            }
            7 => {
                shape.urx = room.llx;
                shape.uy = prev.intersection.ly;
            }
            _ => {}
        }

        self.insert_incomplete_room_45(context, shape);
        let mut shape = context.board_octagon;

        match to_side_index {
            0 => {
                shape.uy = room.ly;
                shape.urx = next.intersection.llx;
            }
            1 => {
                shape.ulx = room.lrx;
                shape.uy = next.intersection.ly;
            }
            2 => {
                shape.lx = room.rx;
                shape.ulx = next.intersection.lrx;
            }
            3 => {
                shape.llx = room.urx;
                shape.lx = next.intersection.rx;
            }
            4 => {
                shape.ly = room.uy;
                shape.llx = next.intersection.urx;
            }
            5 => {
                shape.lrx = room.ulx;
                shape.ly = next.intersection.uy;
            }
            6 => {
                shape.rx = room.lx;
                shape.lrx = next.intersection.ulx;
            }
            7 => {
                shape.urx = room.llx;
                shape.rx = next.intersection.lx;
            }
            _ => {}
        }

        self.insert_incomplete_room_45(context, shape);
        let current_from_side_no = (from_side_index + 1).rem_euclid(8);

        if current_from_side_no == to_side_index {
            return;
        }

        let current_to_side_no = (to_side_index + 7).rem_euclid(8);
        self.edge_incomplete_rooms_45(
            context,
            current_from_side_no as usize,
            current_to_side_no as usize,
        );
    }

    fn new_incomplete_rooms_45(
        &mut self,
        context: &Context45,
        from_is_obstacle: bool,
        neighbours: &[Neighbour45],
    ) {
        let board_oct = context.board_octagon;
        let last = neighbours.len() - 1;

        if from_is_obstacle && neighbours.len() == 1 {
            self.obstacle_incomplete_rooms_45(context, &neighbours[last], &neighbours[last], true);

            return;
        }

        let mut prev_index = last;

        for (next_index, next) in neighbours.iter().enumerate() {
            let prev = &neighbours[prev_index];
            let intersection = next.intersection.intersection_octagon(&prev.intersection);
            let insert_incomplete_room = if intersection.is_empty() {
                true
            } else if intersection.dimension() >= 1
                || prev.last_touching_side == next.first_touching_side
            {
                false
            } else {
                prev.last_touching_side != (next.first_touching_side + 1) % 8
            };

            if insert_incomplete_room {
                if from_is_obstacle && next.first_touching_side != prev.last_touching_side {
                    self.obstacle_incomplete_rooms_45(
                        context,
                        prev,
                        next,
                        prev_index == next_index,
                    );
                } else {
                    let p = &prev.intersection;
                    let n = &next.intersection;
                    let mut shape = board_oct;

                    match next.first_touching_side {
                        0 => {
                            if p.llx < n.llx {
                                shape.urx = n.llx;
                                shape.uy = p.ly;

                                if prev.last_touching_side == 0 {
                                    shape.ulx = p.lrx;
                                }
                            } else if p.llx > n.llx {
                                shape.rx = n.lx;
                                shape.urx = p.llx;
                            } else {
                                shape.urx = n.llx;
                            }
                        }
                        1 => {
                            if p.ly < n.ly {
                                shape.uy = n.ly;
                                shape.ulx = p.lrx;

                                if prev.last_touching_side == 1 {
                                    shape.lx = p.rx;
                                }
                            } else if p.ly > n.ly {
                                shape.uy = p.ly;
                                shape.urx = n.llx;
                            } else {
                                shape.uy = n.ly;
                            }
                        }
                        2 => {
                            if p.lrx > n.lrx {
                                shape.ulx = n.lrx;
                                shape.lx = p.rx;

                                if prev.last_touching_side == 2 {
                                    shape.llx = p.urx;
                                }
                            } else if p.lrx < n.lrx {
                                shape.uy = n.ly;
                                shape.ulx = p.lrx;
                            } else {
                                shape.ulx = n.lrx;
                            }
                        }
                        3 => {
                            if p.rx > n.rx {
                                shape.lx = n.rx;
                                shape.llx = p.urx;

                                if prev.last_touching_side == 3 {
                                    shape.ly = p.uy;
                                }
                            } else if p.rx < n.rx {
                                shape.lx = p.rx;
                                shape.ulx = n.lrx;
                            } else {
                                shape.lx = n.rx;
                            }
                        }
                        4 => {
                            if p.urx > n.urx {
                                shape.llx = n.urx;
                                shape.ly = p.uy;

                                if prev.last_touching_side == 4 {
                                    shape.lrx = p.ulx;
                                }
                            } else if p.urx < n.urx {
                                shape.lx = n.rx;
                                shape.llx = p.urx;
                            } else {
                                shape.llx = n.urx;
                            }
                        }
                        5 => {
                            if p.uy > n.uy {
                                shape.ly = n.uy;
                                shape.lrx = p.ulx;

                                if prev.last_touching_side == 5 {
                                    shape.rx = p.lx;
                                }
                            } else if p.uy < n.uy {
                                shape.ly = p.uy;
                                shape.llx = n.urx;
                            } else {
                                shape.ly = n.uy;
                            }
                        }
                        6 => {
                            if p.ulx < n.ulx {
                                shape.lrx = n.ulx;
                                shape.rx = p.lx;

                                if prev.last_touching_side == 6 {
                                    shape.urx = p.llx;
                                }
                            } else if p.ulx > n.ulx {
                                shape.ly = n.uy;
                                shape.lrx = p.ulx;
                            } else {
                                shape.lrx = n.ulx;
                            }
                        }
                        7 => {
                            if p.lx < n.lx {
                                shape.rx = n.lx;
                                shape.urx = p.llx;

                                if prev.last_touching_side == 7 {
                                    shape.uy = p.ly;
                                }
                            } else if p.lx > n.lx {
                                shape.rx = p.lx;
                                shape.lrx = n.ulx;
                            } else {
                                shape.rx = n.lx;
                            }
                        }
                        _ => {}
                    }

                    self.insert_incomplete_room_45(context, shape);
                }
            }

            prev_index = next_index;
        }
    }
}
