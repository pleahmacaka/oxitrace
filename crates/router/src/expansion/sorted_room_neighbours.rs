// ported from: autoroute/expansion/SortedRoomNeighbours.java, autoroute/expansion/ObstacleExpansionRoom.java, autoroute/expansion/CompleteFreeSpaceExpansionRoom.java

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::ItemKind;
use oxitrace_board::searchtree::{TreeHit, TreeObject};
use oxitrace_geometry::java::sort;
use oxitrace_geometry::{
    Direction, Line, Point, PolylineShapeOps, Side, Signum, Simplex, TileShape,
};

use super::expansion_door::TargetItemExpansionDoor;
use super::expansion_room::{ExpansionRoom, RoomId, RoomKind};
use crate::connectable::{is_connectable, trace_connection_shape};
use crate::java_tree_set::JavaTreeSet;
use crate::maze::AutorouteEngine;
use crate::searchtree::{
    IncompleteRoomInput, IncompleteShape, complete_shape, object_is_trace_obstacle,
};

pub enum FromRoom<'a> {
    Incomplete(&'a mut IncompleteShape),
    Obstacle(RoomId),
}

pub(crate) struct FromInfo {
    pub shape: TileShape,
    pub layer: i32,
    pub contained: Option<TileShape>,
}

impl FromRoom<'_> {
    pub(crate) fn info(&self, engine: &AutorouteEngine) -> FromInfo {
        match self {
            FromRoom::Incomplete(room) => FromInfo {
                shape: room.shape.clone(),
                layer: room.layer,
                contained: Some(room.contained.clone()),
            },
            FromRoom::Obstacle(room) => FromInfo {
                shape: engine.rooms[*room].shape.clone(),
                layer: engine.rooms[*room].layer,
                contained: None,
            },
        }
    }

    pub(crate) fn is_obstacle(&self) -> bool {
        matches!(self, FromRoom::Obstacle(_))
    }
}

struct AnyAngleNeighbour {
    object: TreeObject,
    neighbour_shape: TileShape,
    touching_side_no_of_room: usize,
    touching_side_no_of_neighbour_room: usize,
    room_touch_is_corner: bool,
    neighbour_room_touch_is_corner: bool,
    first_corner: Point,
    last_corner: Point,
}

impl AnyAngleNeighbour {
    fn new(
        room_shape: &TileShape,
        object: TreeObject,
        neighbour_shape: TileShape,
        touching_side_no_of_room: usize,
        touching_side_no_of_neighbour_room: usize,
        room_touch_is_corner: bool,
        neighbour_room_touch_is_corner: bool,
    ) -> AnyAngleNeighbour {
        let (first_corner, last_corner) = if room_touch_is_corner {
            let corner = room_shape.corner(touching_side_no_of_room);

            (corner.clone(), corner)
        } else if neighbour_room_touch_is_corner {
            let corner = neighbour_shape.corner(touching_side_no_of_neighbour_room);

            (corner.clone(), corner)
        } else {
            let current_first_corner =
                neighbour_shape.corner(neighbour_shape.next_no(touching_side_no_of_neighbour_room));
            let prev_line = room_shape.border_line(room_shape.prev_no(touching_side_no_of_room));
            let first_corner = if prev_line.side_of(&current_first_corner) == Side::OnTheRight {
                current_first_corner
            } else {
                room_shape.corner(touching_side_no_of_room)
            };
            let current_last_corner = neighbour_shape.corner(touching_side_no_of_neighbour_room);
            let next_line = room_shape.border_line(room_shape.next_no(touching_side_no_of_room));
            let last_corner = if next_line.side_of(&current_last_corner) == Side::OnTheRight {
                current_last_corner
            } else {
                room_shape.corner(room_shape.next_no(touching_side_no_of_room))
            };

            (first_corner, last_corner)
        };

        AnyAngleNeighbour {
            object,
            neighbour_shape,
            touching_side_no_of_room,
            touching_side_no_of_neighbour_room,
            room_touch_is_corner,
            neighbour_room_touch_is_corner,
            first_corner,
            last_corner,
        }
    }

    fn compare(&self, other: &AnyAngleNeighbour, room_shape: &TileShape) -> i32 {
        let compare_value =
            self.touching_side_no_of_room as i32 - other.touching_side_no_of_room as i32;

        if compare_value != 0 {
            return compare_value;
        }

        let compare_corner = room_shape.corner_approx(self.touching_side_no_of_room);
        let this_distance = self.first_corner.to_float().distance(compare_corner);
        let other_distance = other.first_corner.to_float().distance(compare_corner);
        let mut delta_distance = this_distance - other_distance;

        if delta_distance.abs() <= 1.0 && self.first_corner == other.first_corner {
            let this_distance2 = self.last_corner.to_float().distance(compare_corner);
            let other_distance2 = other.last_corner.to_float().distance(compare_corner);
            delta_distance = this_distance2 - other_distance2;

            if delta_distance.abs() <= 1.0
                && self.neighbour_room_touch_is_corner
                && other.neighbour_room_touch_is_corner
            {
                let mut compare_line_no = self.touching_side_no_of_room;

                if self.room_touch_is_corner {
                    compare_line_no = room_shape.prev_no(compare_line_no);
                }

                let compare_dir: Direction = room_shape
                    .border_line(compare_line_no)
                    .direction()
                    .opposite();
                let this_compare_line = self
                    .neighbour_shape
                    .border_line(self.touching_side_no_of_neighbour_room);
                let other_compare_line = other
                    .neighbour_shape
                    .border_line(other.touching_side_no_of_neighbour_room);
                delta_distance = f64::from(compare_dir.compare_from(
                    &this_compare_line.direction(),
                    &other_compare_line.direction(),
                ));
            }
        }

        match Signum::as_int(delta_distance) {
            0 => self.object.0.wrapping_sub(other.object.0),
            res => res,
        }
    }
}

impl AutorouteEngine {
    pub(crate) fn sorted_overlaps(
        &self,
        board: &BasicBoard,
        shape: &TileShape,
        layer: i32,
    ) -> Vec<TreeHit> {
        let mut hits = self
            .tree(board)
            .overlapping_hits(board, shape, layer, &[], true);
        sort(&mut hits, |e1, e2| {
            let id_diff = e1.object.0.wrapping_sub(e2.object.0);

            if id_diff != 0 {
                return id_diff;
            }

            e1.shape_index as i32 - e2.shape_index as i32
        });

        hits
    }

    pub(crate) fn begin_completion(&mut self, from: &FromRoom, info: &FromInfo) -> RoomId {
        let room_id_no = self.generate_room_id_no();

        self.begin_completion_with_id(from, info, room_id_no)
    }

    pub(crate) fn begin_completion_with_id(
        &mut self,
        from: &FromRoom,
        info: &FromInfo,
        room_id_no: i32,
    ) -> RoomId {
        match from {
            FromRoom::Obstacle(room) => *room,
            FromRoom::Incomplete(_) => self.rooms.insert(ExpansionRoom {
                shape: info.shape.clone(),
                layer: info.layer,
                doors: Vec::new(),
                kind: RoomKind::CompleteFree {
                    id: room_id_no,
                    target_doors: Vec::new(),
                    net_dependent: false,
                },
            }),
        }
    }

    pub(crate) fn discard_completion(&mut self, completed: RoomId) {
        self.remove_all_doors(completed);

        if self.rooms[completed].is_complete_free() {
            self.rooms.remove(completed);
        }
    }

    pub(crate) fn neighbour_room(
        &mut self,
        board: &BasicBoard,
        object: TreeObject,
        shape_index: usize,
    ) -> Option<RoomId> {
        match object.room_id() {
            Some(id) => self.room_by_tree_id.get(&id).copied(),
            None => {
                let item_id = object.0;

                if !board.item(item_id)?.is_routable() {
                    return None;
                }

                self.expansion_room_of(board, item_id, shape_index)
            }
        }
    }

    pub(crate) fn overlap_with_obstacle(
        &mut self,
        board: &BasicBoard,
        completed: RoomId,
        object: TreeObject,
        shape_index: usize,
    ) {
        let Some(item_id) = object.item_id() else {
            return;
        };

        if !board.item(item_id).is_some_and(|item| item.is_routable()) {
            return;
        }

        if let Some(overlap_room) = self.expansion_room_of(board, item_id, shape_index) {
            self.create_overlap_door(board, completed, overlap_room);
        }
    }

    pub fn create_overlap_door(&mut self, board: &BasicBoard, room: RoomId, other: RoomId) -> bool {
        if self.door_exists(room, other) {
            return false;
        }

        let (Some((item_id, index)), Some((other_item_id, other_index))) = (
            self.rooms[room].obstacle_item(),
            self.rooms[other].obstacle_item(),
        ) else {
            return false;
        };
        let (Some(item), Some(other_item)) = (board.item(item_id), board.item(other_item_id))
        else {
            return false;
        };

        if !(item.is_routable() && other_item.is_routable()) || !item.shares_net(other_item) {
            return false;
        }

        if item_id == other_item_id {
            if item.trace().is_none() {
                return false;
            }

            if index != other_index + 1 && index + 1 != other_index {
                return false;
            }
        }

        if item_id != other_item_id && meet_on_pin(board, item, other_item) {
            return false;
        }

        self.add_door(room, other, 2);

        true
    }

    pub(crate) fn insert_door_ok(
        &self,
        board: &BasicBoard,
        room1: RoomId,
        room2: RoomId,
        door_shape: &TileShape,
    ) -> bool {
        if self.door_exists(room1, room2) {
            return false;
        }

        let obstacle1 = self.rooms[room1].obstacle_item();
        let obstacle2 = self.rooms[room2].obstacle_item();

        match (obstacle1, obstacle2) {
            (Some((first, _)), Some((second, _))) => {
                return match (board.item(first), board.item(second)) {
                    (Some(a), Some(b)) => a.shares_net(b),
                    _ => false,
                };
            }
            (None, None) => return true,
            _ => {}
        }

        let mut door_line = None;
        let mut prev_corner = door_shape.corner(0);

        for i in 1..door_shape.border_line_count() {
            let current_corner = door_shape.corner(i);

            if current_corner != prev_corner {
                door_line = Some(door_shape.border_line(i - 1));

                break;
            }

            prev_corner = current_corner;
        }

        if obstacle1.is_some() && !self.insert_door_ok_line(board, room1, door_line.as_ref()) {
            return false;
        }

        if obstacle2.is_some() {
            return self.insert_door_ok_line(board, room2, door_line.as_ref());
        }

        true
    }

    pub(crate) fn insert_door_ok_line(
        &self,
        board: &BasicBoard,
        room: RoomId,
        door_line: Option<&Line>,
    ) -> bool {
        let Some(door_line) = door_line else {
            return false;
        };
        let Some((item_id, room_index)) = self.rooms[room].obstacle_item() else {
            return true;
        };

        if let Some(trace) = board.item(item_id).and_then(|item| item.trace())
            && (room_index == 0 || room_index + 1 == trace.tile_shape_count())
        {
            return trace.polyline.lines[room_index + 1].is_parallel(door_line);
        }

        true
    }

    pub(crate) fn add_target_door(&mut self, board: &BasicBoard, room: RoomId, entry: TreeHit) {
        let Some(item) = entry.object.item_id().and_then(|id| board.item(id)) else {
            return;
        };

        if !is_connectable(item) || !item.contains_net(self.net_number()) {
            return;
        }

        let tree = self.tree(board);
        let Some(connection_shape) = trace_connection_shape(board, tree, item, entry.shape_index)
        else {
            return;
        };
        let room_shape = &self.rooms[room].shape;

        if !room_shape.intersects_tile(&connection_shape) {
            return;
        }

        let shape = tree
            .tree_shape(board, item, entry.shape_index)
            .map_or(TileShape::Simplex(Simplex::new(Vec::new())), |s| {
                s.intersection(room_shape)
            });
        let door = self.target_doors.insert(TargetItemExpansionDoor {
            item_id: item.id,
            tree_entry_no: entry.shape_index,
            room,
            shape,
            maze_search_info: Default::default(),
        });

        if let RoomKind::CompleteFree { target_doors, .. } = &mut self.rooms[room].kind {
            target_doors.push(door);
        }
    }

    pub(crate) fn calculate_target_door_entry(
        &mut self,
        board: &BasicBoard,
        room: RoomId,
        entry: TreeHit,
    ) {
        self.rooms[room].set_net_dependent();
        self.add_target_door(board, room, entry);
    }

    pub(crate) fn calculate_any_angle(
        &mut self,
        board: &mut BasicBoard,
        mut from: FromRoom,
    ) -> Option<RoomId> {
        loop {
            let info = from.info(self);
            let completed = self.begin_completion(&from, &info);
            let (neighbours, own_net_objects) =
                self.any_angle_neighbours(board, &from, completed, &info);

            if let FromRoom::Incomplete(room) = &mut from
                && self.any_angle_try_remove_edge(board, room, &neighbours, &info)
            {
                self.discard_completion(completed);

                continue;
            }

            if neighbours.is_empty() {
                if from.is_obstacle() {
                    self.any_angle_rooms_with_empty_neighbours(board, completed);
                }
            } else {
                self.any_angle_new_incomplete_rooms(completed, &neighbours, &info);
            }

            if self.rooms[completed].is_complete_free() {
                if !own_net_objects.is_empty() {
                    self.rooms[completed].set_net_dependent();
                }

                for entry in own_net_objects {
                    self.add_target_door(board, completed, entry);
                }
            }

            return Some(completed);
        }
    }

    fn any_angle_rooms_with_empty_neighbours(&mut self, board: &BasicBoard, room: RoomId) {
        let room_shape = self.rooms[room].shape.clone();
        let layer = self.rooms[room].layer;

        for i in 0..room_shape.border_line_count() {
            let current_line = room_shape.border_line(i);

            if self.insert_door_ok_line(board, room, Some(&current_line)) {
                let new_room_shape =
                    TileShape::Simplex(Simplex::new(vec![current_line.opposite()]));
                let new_contained_shape = room_shape.intersection(&new_room_shape);
                let new_room =
                    self.add_incomplete_expansion_room(new_room_shape, layer, new_contained_shape);
                self.add_door(room, new_room, 1);
            }
        }
    }

    fn any_angle_neighbours(
        &mut self,
        board: &BasicBoard,
        from: &FromRoom,
        completed: RoomId,
        info: &FromInfo,
    ) -> (Vec<AnyAngleNeighbour>, Vec<TreeHit>) {
        let room_shape = &info.shape;
        let net_number = self.net_number();
        let completed_is_obstacle = self.rooms[completed].is_obstacle();
        let mut sorted = JavaTreeSet::new();
        let mut own_net_objects = Vec::new();

        for entry in self.sorted_overlaps(board, room_shape, info.layer) {
            let object = entry.object;
            let shape_index = entry.shape_index;

            if !from.is_obstacle()
                && !object_is_trace_obstacle(board, object, shape_index, net_number)
            {
                own_net_objects.push(entry);

                continue;
            }

            let Some(current_shape) = self.tree(board).object_shape(board, object, shape_index)
            else {
                continue;
            };
            let intersection = room_shape.intersection(&current_shape);
            let dimension = intersection.dimension();

            if dimension > 1 {
                if completed_is_obstacle {
                    self.overlap_with_obstacle(board, completed, object, shape_index);
                }

                continue;
            }

            if dimension < 0 {
                continue;
            }

            if dimension == 1 {
                let Some((room_side, neighbour_side)) = room_shape.touching_sides(&current_shape)
                else {
                    continue;
                };
                let neighbour = AnyAngleNeighbour::new(
                    room_shape,
                    object,
                    current_shape,
                    room_side,
                    neighbour_side,
                    false,
                    false,
                );
                sorted.insert(neighbour, |a, b| a.compare(b, room_shape));

                if let Some(neighbour_room) = self.neighbour_room(board, object, shape_index)
                    && self.insert_door_ok(board, completed, neighbour_room, &intersection)
                {
                    self.add_door(completed, neighbour_room, 1);
                }

                continue;
            }

            let touching_point = intersection.corner(0);
            let (room_side, room_touch_is_corner) = match room_shape.equals_corner(&touching_point)
            {
                Some(corner_no) => (Some(corner_no), true),
                None => (
                    room_shape.contains_on_border_line_no(&touching_point),
                    false,
                ),
            };
            let (neighbour_side, neighbour_touch_is_corner) =
                match current_shape.equals_corner(&touching_point) {
                    Some(corner_no) => (Some(current_shape.prev_no(corner_no)), true),
                    None => (
                        current_shape.contains_on_border_line_no(&touching_point),
                        false,
                    ),
                };
            let (Some(room_side), Some(neighbour_side)) = (room_side, neighbour_side) else {
                continue;
            };
            let neighbour = AnyAngleNeighbour::new(
                room_shape,
                object,
                current_shape,
                room_side,
                neighbour_side,
                room_touch_is_corner,
                neighbour_touch_is_corner,
            );
            sorted.insert(neighbour, |a, b| a.compare(b, room_shape));
        }

        (sorted.into_vec(), own_net_objects)
    }

    fn any_angle_try_remove_edge(
        &self,
        board: &BasicBoard,
        room: &mut IncompleteShape,
        neighbours: &[AnyAngleNeighbour],
        info: &FromInfo,
    ) -> bool {
        let room_simplex = room.shape.to_simplex();
        let room_shape_area = TileShape::Simplex(room_simplex.clone()).area();
        let mut remove_edge_no = None;
        let mut prev_edge_no: i64 = -1;
        let mut current_edge_no: usize = 0;

        for next_neighbour in neighbours {
            let side = next_neighbour.touching_side_no_of_room;

            if side as i64 == prev_edge_no {
                continue;
            }

            if side == current_edge_no {
                prev_edge_no = current_edge_no as i64;
                current_edge_no += 1;
            } else {
                remove_edge_no = Some(current_edge_no);

                break;
            }
        }

        if remove_edge_no.is_none() && current_edge_no < room_simplex.border_line_count() {
            remove_edge_no = Some(current_edge_no);
        }

        let Some(remove_edge_no) = remove_edge_no else {
            return false;
        };
        let enlarged_shape = TileShape::Simplex(room_simplex.remove_border_line(remove_edge_no));
        let new_rooms = complete_shape(
            self.tree(board),
            board,
            IncompleteRoomInput {
                shape: Some(&enlarged_shape),
                layer: info.layer,
                contained: &room.contained,
            },
            self.net_number(),
            None,
            None,
        );
        let [new_room] = new_rooms.as_slice() else {
            return false;
        };

        if new_room.shape.area() > room_shape_area {
            room.shape = new_room.shape.clone();
            room.contained = new_room.contained.clone();

            return true;
        }

        false
    }

    fn any_angle_new_incomplete_rooms(
        &mut self,
        completed: RoomId,
        neighbours: &[AnyAngleNeighbour],
        info: &FromInfo,
    ) {
        let last = neighbours.len() - 1;
        let room_simplex = TileShape::Simplex(info.shape.to_simplex());
        let mut prev_index = last;

        for (next_index, next_neighbour) in neighbours.iter().enumerate() {
            let prev_neighbour = &neighbours[prev_index];
            let mut first_touching_side_no = prev_neighbour.touching_side_no_of_room;
            let mut last_touching_side_no = next_neighbour.touching_side_no_of_room;
            let current_next_no = room_simplex.next_no(first_touching_side_no);
            let sides_differ =
                first_touching_side_no != last_touching_side_no || prev_index == last;
            let prev_ends_at_corner =
                sides_differ && prev_neighbour.last_corner == room_simplex.corner(current_next_no);
            let next_starts_at_corner = sides_differ
                && next_neighbour.first_corner == room_simplex.corner(last_touching_side_no);

            if prev_ends_at_corner {
                first_touching_side_no = current_next_no;
            }

            if next_starts_at_corner {
                last_touching_side_no = room_simplex.prev_no(last_touching_side_no);
            }

            let neighbours_touch =
                neighbours.len() > 1 && prev_neighbour.last_corner == next_neighbour.first_corner;

            if !neighbours_touch {
                let mut last_bounding_line_no = prev_neighbour.touching_side_no_of_neighbour_room;

                if !(prev_ends_at_corner || prev_neighbour.room_touch_is_corner) {
                    last_bounding_line_no = prev_neighbour
                        .neighbour_shape
                        .prev_no(last_bounding_line_no);
                }

                let mut first_bounding_line_no = next_neighbour.touching_side_no_of_neighbour_room;

                if !(next_starts_at_corner || next_neighbour.neighbour_room_touch_is_corner) {
                    first_bounding_line_no = next_neighbour
                        .neighbour_shape
                        .next_no(first_bounding_line_no);
                }

                let mut start_edge_line = Some(
                    next_neighbour
                        .neighbour_shape
                        .border_line(first_bounding_line_no)
                        .opposite(),
                );
                let mut current_touching_side_no = last_touching_side_no;
                let mut first_time = true;

                loop {
                    let mut corner_cut_off = false;
                    let mut middle_edge_line = None;

                    if let Some(contained) = &info.contained
                        && current_touching_side_no == last_touching_side_no
                        && first_touching_side_no != last_touching_side_no
                    {
                        let cut_line_start = prev_neighbour.last_corner.to_float().round();
                        let cut_line_end = next_neighbour.first_corner.to_float().round();
                        let cut_line = Line::new(cut_line_start, cut_line_end);
                        let cut_half_plane = TileShape::from_line(cut_line);
                        let completed_room = &mut self.rooms[completed];
                        completed_room.shape = completed_room.shape.intersection(&cut_half_plane);
                        corner_cut_off = contained.side_of_line(&cut_line) == Side::OnTheLeft;

                        if corner_cut_off {
                            middle_edge_line = Some(cut_line.opposite());
                        }
                    }

                    let next_touching_side_no = room_simplex.prev_no(current_touching_side_no);
                    let middle_edge_line = middle_edge_line.unwrap_or_else(|| {
                        room_simplex
                            .border_line(current_touching_side_no)
                            .opposite()
                    });
                    let middle_line_dir = middle_edge_line.direction();
                    let last_time = (current_touching_side_no == first_touching_side_no
                        && !(prev_index == last && first_time))
                        || corner_cut_off;
                    let end_edge_line = if last_time {
                        let line = prev_neighbour
                            .neighbour_shape
                            .border_line(last_bounding_line_no)
                            .opposite();

                        (line.direction().side_of(&middle_line_dir) == Side::OnTheLeft)
                            .then_some(line)
                    } else {
                        None
                    };

                    if start_edge_line.as_ref().is_some_and(|line| {
                        middle_line_dir.side_of(&line.direction()) != Side::OnTheLeft
                    }) {
                        start_edge_line = None;
                    }

                    let mut new_edge_lines = Vec::with_capacity(3);
                    new_edge_lines.extend(start_edge_line.take());
                    new_edge_lines.push(middle_edge_line);
                    new_edge_lines.extend(end_edge_line);
                    let new_room_shape = Simplex::get_instance(new_edge_lines);

                    if !new_room_shape.is_empty() {
                        let new_room_shape = TileShape::Simplex(new_room_shape);
                        let new_contained_shape =
                            self.rooms[completed].shape.intersection(&new_room_shape);

                        if !new_contained_shape.is_empty() {
                            let new_room = self.add_incomplete_expansion_room(
                                new_room_shape,
                                info.layer,
                                new_contained_shape,
                            );
                            self.add_door(completed, new_room, 1);
                        }
                    }

                    if last_time {
                        break;
                    }

                    current_touching_side_no = next_touching_side_no;
                    first_time = false;
                }
            }

            prev_index = next_index;
        }
    }
}

fn meet_on_pin(
    board: &BasicBoard,
    first: &oxitrace_board::items::Item,
    second: &oxitrace_board::items::Item,
) -> bool {
    let (Some(a), Some(b)) = (first.trace(), second.trace()) else {
        return false;
    };
    let b_ends = [b.first_corner(), b.last_corner()];

    [a.first_corner(), a.last_corner()].iter().any(|end| {
        b_ends.contains(end)
            && board
                .pick_items(end, a.layer)
                .values()
                .any(|item| matches!(item.kind, ItemKind::Pin(_)))
    })
}
