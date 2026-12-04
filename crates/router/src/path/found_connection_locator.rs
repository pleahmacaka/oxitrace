// ported from: autoroute/path/FoundConnectionLocator.java

use std::collections::HashMap;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind, ItemSet, insert_into};
use oxitrace_board::searchtree::ShapeSearchTree;
use oxitrace_board::structure::AngleRestriction;
use oxitrace_geometry::java::round;
use oxitrace_geometry::{
    FloatPoint, IntBox, IntPoint, Point, Polyline, PolylineShapeOps, TileShape,
};

use crate::connectable::trace_connection_shape;
use crate::expansion::{ExpandableObject, RoomId, TargetDoorId};
use crate::maze::{AutorouteControl, AutorouteEngine, MazeSearchResult};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResultItem {
    pub corners: Vec<IntPoint>,
    pub layer: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BacktrackElement {
    pub door: ExpandableObject,
    pub section_no_of_door: usize,
    pub next_room: Option<RoomId>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Corner {
    Current,
    New(FloatPoint),
}

impl Corner {
    pub fn resolve(self, current: FloatPoint) -> FloatPoint {
        match self {
            Corner::Current => current,
            Corner::New(point) => point,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct FoundConnectionLocator {
    pub connection_items: Vec<ResultItem>,
    pub start_item: Option<i32>,
    pub start_layer: i32,
    pub target_item: Option<i32>,
    pub target_layer: i32,
}

pub(super) struct Locator<'a> {
    pub(super) engine: &'a mut AutorouteEngine,
    pub(super) board: &'a BasicBoard,
    pub(super) ctrl: &'a AutorouteControl,
    pub(super) angle_restriction: AngleRestriction,
    pub(super) backtrack_array: Vec<BacktrackElement>,
    pub(super) current_from_point: FloatPoint,
    pub(super) previous_from_point: FloatPoint,
    pub(super) current_trace_layer: i32,
    pub(super) current_from_door_index: usize,
    pub(super) current_to_door_index: usize,
    pub(super) current_target_door_index: usize,
    pub(super) current_target_shape: TileShape,
}

pub(super) fn round_to_integer(point: FloatPoint) -> FloatPoint {
    point.round().to_float()
}

pub(super) fn point_shape(point: IntPoint) -> TileShape {
    TileShape::Box(TileShape::from_point(&point.point()))
}

fn ninety_degree_corner(from: FloatPoint, to: FloatPoint, horizontal_first: bool) -> FloatPoint {
    if horizontal_first {
        FloatPoint::new(to.x, from.y)
    } else {
        FloatPoint::new(from.x, to.y)
    }
}

fn fortyfive_degree_corner(from: FloatPoint, to: FloatPoint, horizontal_first: bool) -> FloatPoint {
    let abs_dx = (to.x - from.x).abs();
    let abs_dy = (to.y - from.y).abs();

    if abs_dx <= abs_dy {
        if horizontal_first {
            let y = if to.y >= from.y {
                from.y + abs_dx
            } else {
                from.y - abs_dx
            };

            FloatPoint::new(to.x, y)
        } else {
            let y = if to.y > from.y {
                to.y - abs_dx
            } else {
                to.y + abs_dx
            };

            FloatPoint::new(from.x, y)
        }
    } else if horizontal_first {
        let x = if to.x > from.x {
            to.x - abs_dy
        } else {
            to.x + abs_dy
        };

        FloatPoint::new(x, from.y)
    } else {
        let x = if to.x > from.x {
            from.x + abs_dy
        } else {
            from.x - abs_dy
        };

        FloatPoint::new(x, to.y)
    }
}

pub fn calculate_additional_corner(
    from: FloatPoint,
    to: FloatPoint,
    horizontal_first: bool,
    angle_restriction: AngleRestriction,
) -> FloatPoint {
    match angle_restriction {
        AngleRestriction::NinetyDegree => ninety_degree_corner(from, to, horizontal_first),
        AngleRestriction::FortyfiveDegree => fortyfive_degree_corner(from, to, horizontal_first),
        AngleRestriction::None => to,
    }
}

fn default_tree(board: &BasicBoard) -> &ShapeSearchTree {
    board.search_tree_manager.default_tree()
}

fn is_unshovable(item: &Item) -> bool {
    item.is_pin() || item.is_user_fixed() || !(item.trace().is_some() || item.is_via())
}

pub fn unshovable_copper_overlaps_pad(
    board: &BasicBoard,
    pin_id: i32,
    copper: &TileShape,
    layer: i32,
    net_number: i32,
) -> bool {
    let tree = default_tree(board);

    tree.overlapping_tree_entries(board, copper, layer, &[])
        .into_iter()
        .any(|entry| {
            let item = &entry.item;

            item.id != pin_id
                && item.is_trace_obstacle_at(board, net_number, entry.shape_index)
                && is_unshovable(item)
                && tree
                    .tree_shape(board, item, entry.shape_index)
                    .is_some_and(|shape| shape.intersection(copper).dimension() >= 2)
        })
}

fn end_blocked_by_unshovable_copper(
    board: &BasicBoard,
    shape: &TileShape,
    layer: i32,
    net_number: i32,
    clearance_class: i32,
) -> bool {
    if !shape.is_contained_in(&board.bounding_box) {
        return true;
    }

    let tree = default_tree(board);
    let entries = if tree.is_clearance_compensation_used() {
        tree.overlapping_tree_entries(board, shape, layer, &[])
    } else {
        tree.overlapping_tree_entries_with_clearance(board, shape, layer, &[], clearance_class)
    };

    entries.iter().any(|entry| {
        entry
            .item
            .is_trace_obstacle_at(board, net_number, entry.shape_index)
            && is_unshovable(&entry.item)
    })
}

fn inside_conduction_area(board: &BasicBoard, item: &Item, shape: TileShape) -> TileShape {
    let ItemKind::ConductionArea(area) = &item.kind else {
        return shape;
    };

    if shape.is_empty() {
        return shape;
    }

    let Some(pieces) = area.area.split_to_convex(item, board) else {
        return shape;
    };

    pieces
        .iter()
        .map(|piece| shape.intersection(piece))
        .find(|inside| !inside.is_empty())
        .unwrap_or(shape)
}

impl FoundConnectionLocator {
    pub fn get_instance(
        maze_search_result: Option<&MazeSearchResult>,
        engine: &mut AutorouteEngine,
        board: &BasicBoard,
        ctrl: &AutorouteControl,
        ripped_item_list: &mut ItemSet,
        ripup_costs: Option<&mut HashMap<i32, i32>>,
    ) -> Option<FoundConnectionLocator> {
        let result = maze_search_result?;
        let angle_restriction = board.rules.trace_angle_restriction();

        Some(Self::new(
            result,
            engine,
            board,
            ctrl,
            angle_restriction,
            ripped_item_list,
            ripup_costs,
        ))
    }

    pub fn new(
        maze_search_result: &MazeSearchResult,
        engine: &mut AutorouteEngine,
        board: &BasicBoard,
        ctrl: &AutorouteControl,
        angle_restriction: AngleRestriction,
        ripped_item_list: &mut ItemSet,
        ripup_costs: Option<&mut HashMap<i32, i32>>,
    ) -> FoundConnectionLocator {
        let backtrack_array = backtrack(
            engine,
            board,
            maze_search_result,
            ripped_item_list,
            ripup_costs,
        );
        let mut result = FoundConnectionLocator::default();
        let Some(&BacktrackElement {
            door: ExpandableObject::TargetDoor(start_door),
            ..
        }) = backtrack_array.last()
        else {
            return result;
        };
        let start_item_id = engine.target_doors[start_door].item_id;
        result.start_item = Some(start_item_id);
        result.start_layer = engine.rooms[engine.target_doors[start_door].room].layer;
        let mut at_fanout_end = false;
        let current_from_point;

        match maze_search_result.destination_door {
            ExpandableObject::TargetDoor(destination_door) => {
                let door = &engine.target_doors[destination_door];
                result.target_item = Some(door.item_id);
                result.target_layer = engine.rooms[door.room].layer;
                current_from_point =
                    calculate_starting_point(engine, board, ctrl, destination_door);
            }
            ExpandableObject::Drill(drill) => {
                let drill = &engine.drills[drill];
                current_from_point = drill.location.to_float();
                result.target_layer =
                    drill.first_layer + maze_search_result.section_no_of_door as i32;
                at_fanout_end = true;
            }
            _ => return result,
        }

        let Some(start_item) = board.item(start_item_id) else {
            return result;
        };
        let mut locator = Locator {
            engine,
            board,
            ctrl,
            angle_restriction,
            backtrack_array,
            current_from_point,
            previous_from_point: current_from_point,
            current_trace_layer: result.target_layer,
            current_from_door_index: 0,
            current_to_door_index: 0,
            current_target_door_index: 0,
            current_target_shape: TileShape::Box(IntBox::EMPTY),
        };
        let mut connection_done = false;

        while !connection_done {
            let mut layer_changed = false;

            if at_fanout_end {
                layer_changed = true;
            } else {
                locator.current_target_door_index = locator.current_from_door_index + 1;

                while locator.current_target_door_index < locator.backtrack_array.len()
                    && !layer_changed
                {
                    if let ExpandableObject::Drill(_) =
                        locator.backtrack_array[locator.current_target_door_index].door
                    {
                        layer_changed = true;
                    } else {
                        locator.current_target_door_index += 1;
                    }
                }
            }

            if layer_changed {
                let ExpandableObject::Drill(drill) =
                    locator.backtrack_array[locator.current_target_door_index].door
                else {
                    return result;
                };
                let location = locator.engine.drills[drill].location.clone();
                locator.current_target_shape = TileShape::Box(TileShape::from_point(&location));
            } else {
                connection_done = true;
                locator.current_target_door_index = locator.backtrack_array.len() - 1;

                if !locator.set_final_target_shape(start_door, start_item) {
                    return result;
                }
            }

            locator.current_to_door_index = locator.current_from_door_index + 1;
            let next_trace = locator.calculate_next_trace(layer_changed, at_fanout_end);
            at_fanout_end = false;
            result.connection_items.push(next_trace);
        }

        result
    }
}

fn calculate_width_safe_target_shape(
    engine: &AutorouteEngine,
    board: &BasicBoard,
    ctrl: &AutorouteControl,
    door: TargetDoorId,
    target_shape: &TileShape,
) -> TileShape {
    let door = &engine.target_doors[door];
    let room = &engine.rooms[door.room];

    if board
        .item(door.item_id)
        .is_some_and(|item| item.is_pin() || item.is_via())
    {
        return target_shape.intersection(&room.shape);
    }

    let layer = room.layer;
    let shrink_offset = if room.is_obstacle() {
        ctrl.compensated_trace_half_width[layer as usize]
    } else {
        ctrl.trace_clearance_offset(layer)
    };
    let safe_room_shape = room.shape.offset(-f64::from(shrink_offset));

    if !safe_room_shape.is_empty() {
        let safe_target_shape = target_shape.intersection(&safe_room_shape);

        if !safe_target_shape.is_empty() {
            return safe_target_shape;
        }
    }

    target_shape.intersection(&room.shape)
}

fn calculate_starting_point(
    engine: &AutorouteEngine,
    board: &BasicBoard,
    ctrl: &AutorouteControl,
    from_door: TargetDoorId,
) -> FloatPoint {
    let door = &engine.target_doors[from_door];
    let room_centre = || {
        engine.rooms[door.room]
            .shape
            .centre_of_gravity()
            .round()
            .to_float()
    };
    let Some(item) = board.item(door.item_id) else {
        return room_centre();
    };
    let connection_shape =
        trace_connection_shape(board, engine.tree(board), item, door.tree_entry_no);

    match connection_shape {
        Some(shape) if !shape.is_empty() => {
            let safe_shape =
                calculate_width_safe_target_shape(engine, board, ctrl, from_door, &shape);

            inside_conduction_area(board, item, safe_shape)
                .centre_of_gravity()
                .round()
                .to_float()
        }
        _ => room_centre(),
    }
}

fn backtrack(
    engine: &mut AutorouteEngine,
    board: &BasicBoard,
    maze_search_result: &MazeSearchResult,
    ripped_item_list: &mut ItemSet,
    mut ripup_costs: Option<&mut HashMap<i32, i32>>,
) -> Vec<BacktrackElement> {
    let mut result = Vec::new();
    let mut add_ripped = |engine: &AutorouteEngine, room: Option<RoomId>, cost: i32| {
        let Some((item_id, _)) = room.and_then(|room| engine.rooms[room].obstacle_item()) else {
            return;
        };

        if let Some(item) = board.item(item_id) {
            insert_into(ripped_item_list, item);
        }

        if let Some(costs) = ripup_costs.as_deref_mut() {
            costs.insert(item_id, cost);
        }
    };
    let mut current_door = maze_search_result.destination_door;
    let mut current_section_no = maze_search_result.section_no_of_door;
    let mut current_element = engine
        .maze_search_element(current_door, current_section_no)
        .clone();
    let mut current_next_room = None;

    match current_door {
        ExpandableObject::TargetDoor(door) => {
            current_next_room = Some(engine.target_doors[door].room)
        }
        ExpandableObject::Drill(drill) => {
            let drill = &engine.drills[drill];
            current_next_room = usize::try_from(drill.first_layer + current_section_no as i32)
                .ok()
                .and_then(|index| drill.room_arr.get(index).copied().flatten());

            if current_element.room_ripped {
                for &room in &drill.room_arr {
                    add_ripped(engine, room, current_element.ripup_cost);
                }
            }
        }
        _ => {}
    }

    loop {
        result.push(BacktrackElement {
            door: current_door,
            section_no_of_door: current_section_no,
            next_room: current_next_room,
        });

        let Some(backtrack_door) = current_element.backtrack_door else {
            break;
        };
        current_door = backtrack_door;
        current_section_no = current_element.section_no_of_backtrack_door;
        let count = engine.maze_search_element_count(current_door);

        if current_section_no >= count {
            current_section_no = count.saturating_sub(1);
        }

        current_next_room = match current_door {
            ExpandableObject::Drill(drill) => engine.drills[drill]
                .room_arr
                .get(current_section_no)
                .copied()
                .flatten(),
            _ => {
                current_next_room.and_then(|room| engine.expandable_other_room(current_door, room))
            }
        };
        current_element = engine
            .maze_search_element(current_door, current_section_no)
            .clone();

        if current_element.room_ripped {
            add_ripped(engine, current_next_room, current_element.ripup_cost);
        }
    }

    result
}

impl Locator<'_> {
    pub(super) fn tree(&self) -> &ShapeSearchTree {
        self.engine.tree(self.board)
    }

    pub(super) fn shrink_offset(&self, room: RoomId) -> i32 {
        if self.engine.rooms[room].is_obstacle() {
            self.ctrl.compensated_trace_half_width[self.current_trace_layer as usize]
        } else {
            self.ctrl.trace_clearance_offset(self.current_trace_layer)
        }
    }

    fn set_final_target_shape(&mut self, start_door: TargetDoorId, start_item: &Item) -> bool {
        let door = self.engine.target_doors[start_door].clone();
        let start_room_layer = self.engine.rooms[door.room].layer;
        let Some(target_shape) =
            trace_connection_shape(self.board, self.tree(), start_item, door.tree_entry_no)
        else {
            return false;
        };
        let safe_shape = calculate_width_safe_target_shape(
            self.engine,
            self.board,
            self.ctrl,
            start_door,
            &target_shape,
        );
        let mut bounded_shape = inside_conduction_area(self.board, start_item, safe_shape);
        let trace_half_width =
            f64::from(self.ctrl.compensated_trace_half_width[start_room_layer as usize]);

        if bounded_shape.dimension() >= 2 && !(start_item.is_pin() || start_item.is_via()) {
            let shrinked_shape = bounded_shape.offset(-trace_half_width);

            if !shrinked_shape.is_empty() {
                bounded_shape = shrinked_shape;
            }
        }

        self.current_target_shape = bounded_shape;

        if start_item.is_pin() {
            let copper = default_tree(self.board)
                .tree_shape(self.board, start_item, door.tree_entry_no)
                .unwrap_or(target_shape);
            let usual_end = self
                .current_target_shape
                .nearest_point_approx(self.current_from_point)
                .round();
            let shrunk_target_room = self.engine.rooms[door.room].shape.offset(-trace_half_width);

            if let Some(clear_end) = self.pad_end_with_clear_stub(
                start_item.id,
                &copper,
                &shrunk_target_room,
                usual_end,
                start_room_layer,
                false,
            ) {
                self.current_target_shape = point_shape(clear_end);
            }
        }

        true
    }

    fn calculate_next_trace(&mut self, layer_changed: bool, at_fanout_end: bool) -> ResultItem {
        let mut corner_list = vec![self.current_from_point];

        if !at_fanout_end {
            let adjusted_start_corner = self.adjust_start_corner();
            corner_list[0] = self.current_from_point;

            if let Some(adjusted) = adjusted_start_corner {
                corner_list.push(calculate_additional_corner(
                    self.current_from_point,
                    adjusted,
                    true,
                    self.angle_restriction,
                ));
                corner_list.push(adjusted);
                self.previous_from_point = self.current_from_point;
                self.current_from_point = adjusted;
            }
        }

        loop {
            let next_corners = self.calculate_next_trace_corners();

            if next_corners.is_empty() {
                break;
            }

            for corner in next_corners {
                if let Corner::New(corner) = corner {
                    corner_list.push(corner);
                    self.previous_from_point = self.current_from_point;
                    self.current_from_point = corner;
                }
            }
        }

        let mut next_layer = self.current_trace_layer;

        if layer_changed {
            self.current_from_door_index = self.current_target_door_index + 1;

            if let Some(next_room) = self
                .backtrack_array
                .get(self.current_from_door_index)
                .and_then(|element| element.next_room)
            {
                next_layer = self.engine.rooms[next_room].layer;
            }
        }

        let mut corners: Vec<IntPoint> = Vec::new();

        for corner in corner_list {
            let current_point = corner.round();

            if corners.last() != Some(&current_point) {
                corners.push(current_point);
            }
        }

        let result = ResultItem {
            corners,
            layer: self.current_trace_layer,
        };
        self.current_trace_layer = next_layer;

        result
    }

    fn calculate_next_trace_corners(&mut self) -> Vec<Corner> {
        match self.angle_restriction {
            AngleRestriction::NinetyDegree | AngleRestriction::FortyfiveDegree => {
                self.calculate_next_trace_corners_45_degree()
            }
            AngleRestriction::None => self.calculate_next_trace_corners_any_angle(),
        }
    }

    fn adjust_start_corner(&mut self) -> Option<FloatPoint> {
        let current_from_info = self.backtrack_array[self.current_from_door_index];
        let next_room = current_from_info.next_room?;
        let shrink_offset = f64::from(self.shrink_offset(next_room));
        let shrinked_room_shape = self.engine.rooms[next_room].shape.offset(-shrink_offset);

        if shrinked_room_shape.is_empty()
            || shrinked_room_shape.contains_float(self.current_from_point)
        {
            return None;
        }

        if self.current_from_door_index == 0
            && let ExpandableObject::TargetDoor(pad_door) = current_from_info.door
        {
            let door = &self.engine.target_doors[pad_door];

            if let Some(pin) = self.board.item(door.item_id).filter(|item| item.is_pin())
                && let Some(copper) =
                    default_tree(self.board).tree_shape(self.board, pin, door.tree_entry_no)
                && let Some(clear_end) = self.pad_end_with_clear_stub(
                    pin.id,
                    &copper,
                    &shrinked_room_shape,
                    self.current_from_point.round(),
                    self.current_trace_layer,
                    true,
                )
            {
                self.current_from_point = clear_end.to_float();
                self.previous_from_point = self.current_from_point;
            }
        }

        Some(
            shrinked_room_shape
                .nearest_point_approx(self.current_from_point)
                .round()
                .to_float(),
        )
    }

    fn stub_is_clear(
        &self,
        end: IntPoint,
        shrunk_room: &TileShape,
        layer: i32,
        from_pad: bool,
    ) -> bool {
        let ctrl = self.ctrl;
        let half_width = ctrl.trace_half_width[layer as usize];
        let end_point = end.to_float();
        let corner = shrunk_room
            .nearest_point_approx(end_point)
            .round()
            .to_float();
        let path = if from_pad {
            [
                end_point,
                calculate_additional_corner(end_point, corner, true, self.angle_restriction),
                corner,
            ]
        } else {
            let mut add =
                calculate_additional_corner(corner, end_point, true, self.angle_restriction);

            if !shrunk_room.contains_float(add) {
                add = calculate_additional_corner(corner, end_point, false, self.angle_restriction);
            }

            [corner, add, end_point]
        };
        let mut corners: Vec<Point> = Vec::new();

        for point in path {
            let rounded = point.round().point();

            if corners.last() != Some(&rounded) {
                corners.push(rounded);
            }
        }

        if corners.len() < 2 {
            let check_box = IntBox::new(
                end.x - half_width,
                end.y - half_width,
                end.x + half_width,
                end.y + half_width,
            );

            return !end_blocked_by_unshovable_copper(
                self.board,
                &TileShape::Box(check_box),
                layer,
                ctrl.net_number,
                ctrl.trace_clearance_class_index,
            );
        }

        let Ok(stub) = Polyline::from_corners(&corners) else {
            return false;
        };

        for i in 0..stub.corner_count().saturating_sub(1) {
            if let Some(shape) = stub.offset_shape(half_width, i)
                && end_blocked_by_unshovable_copper(
                    self.board,
                    &shape,
                    layer,
                    ctrl.net_number,
                    ctrl.trace_clearance_class_index,
                )
            {
                return false;
            }
        }

        true
    }

    fn pad_end_with_clear_stub(
        &self,
        pin_id: i32,
        copper: &TileShape,
        shrunk_room: &TileShape,
        usual_end: IntPoint,
        layer: i32,
        from_pad: bool,
    ) -> Option<IntPoint> {
        if copper.dimension() < 2
            || shrunk_room.is_empty()
            || !unshovable_copper_overlaps_pad(
                self.board,
                pin_id,
                copper,
                layer,
                self.ctrl.net_number,
            )
        {
            return None;
        }

        if self.stub_is_clear(usual_end, shrunk_room, layer, from_pad) {
            return None;
        }

        let bounds = copper.bounding_box();
        let steps = 32;
        let step_x = f64::from(bounds.ur.x - bounds.ll.x) / f64::from(steps);
        let step_y = f64::from(bounds.ur.y - bounds.ll.y) / f64::from(steps);
        let mut best = None;
        let mut best_distance = f64::MAX;

        for i in 1..steps {
            for j in 1..steps {
                let at = IntPoint {
                    x: round(f64::from(bounds.ll.x) + f64::from(i) * step_x) as i32,
                    y: round(f64::from(bounds.ll.y) + f64::from(j) * step_y) as i32,
                };
                let distance = at.to_float().distance(usual_end.to_float());

                if distance >= best_distance
                    || !copper.contains(&at.point())
                    || !self.stub_is_clear(at, shrunk_room, layer, from_pad)
                {
                    continue;
                }

                best = Some(at);
                best_distance = distance;
            }
        }

        best
    }
}
