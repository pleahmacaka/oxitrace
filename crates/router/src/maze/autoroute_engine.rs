// ported from: autoroute/maze/AutorouteEngine.java, board/facade/RoutingBoard.java

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::Mutex;

use oxitrace_board::datastructures::TimeBudget;
use oxitrace_board::facade::{AutorouteHook, BasicBoard};
use oxitrace_board::items::{ItemSet, StopConnectionOption};
use oxitrace_board::searchtree::{ShapeSearchTree, TreeObject, TreeVariant};
use oxitrace_geometry::{PolylineShapeOps, Simplex, TileShape};
use rustc_hash::FxHashMap;
use slotmap::SlotMap;

use crate::autoroute_attempt_result::{AutorouteAttemptResult, AutorouteAttemptState};
use crate::drill::{DrillId, DrillPageArray, ExpansionDrill};
use crate::expansion::{
    DoorId, ExpansionDoor, ExpansionRoom, FromRoom, RoomId, RoomKind, TargetDoorId,
    TargetItemExpansionDoor,
};
use crate::failure_reason::{FailureReason, FailureType};
use crate::item_autoroute_info::ItemAutorouteInfo;
use crate::maze::{AutorouteControl, MazeSearchEngine};
use crate::path::{FoundConnectionInserter, FoundConnectionLocator};
use crate::searchtree::{IncompleteRoomInput, IncompleteShape, complete_shape};

pub const TRACE_WIDTH_TOLERANCE: i32 = 2;

#[derive(Debug)]
pub struct AutorouteEngine {
    pub tree_index: usize,
    pub maintain_database: bool,
    pub drill_page_array: DrillPageArray,
    net_number: i32,
    incomplete_rooms: Option<Vec<RoomId>>,
    complete_rooms: Vec<RoomId>,
    room_count: i32,
    pub rooms: SlotMap<RoomId, ExpansionRoom>,
    pub doors: SlotMap<DoorId, ExpansionDoor>,
    pub target_doors: SlotMap<TargetDoorId, TargetItemExpansionDoor>,
    pub drills: SlotMap<DrillId, ExpansionDrill>,
    pub room_by_tree_id: FxHashMap<i32, RoomId>,
    pub(crate) item_infos: FxHashMap<i32, ItemAutorouteInfo>,
}

impl AutorouteEngine {
    pub fn new(
        board: &mut BasicBoard,
        trace_clearance_class_index: i32,
        maintain_database: bool,
    ) -> AutorouteEngine {
        let tree_index = board.autoroute_tree(trace_clearance_class_index);
        let default_via_diameter = board
            .rules
            .default_via_diameter(board.library.padstacks.as_ref());
        let max_drill_page_width = ((5.0 * default_via_diameter) as i32).max(10000);

        AutorouteEngine {
            tree_index,
            maintain_database,
            drill_page_array: DrillPageArray::new(
                board.bounding_box,
                board.layer_count(),
                max_drill_page_width,
            ),
            net_number: -1,
            incomplete_rooms: None,
            complete_rooms: Vec::new(),
            room_count: 0,
            rooms: SlotMap::with_key(),
            doors: SlotMap::with_key(),
            target_doors: SlotMap::with_key(),
            drills: SlotMap::with_key(),
            room_by_tree_id: FxHashMap::default(),
            item_infos: FxHashMap::default(),
        }
    }

    pub fn tree<'a>(&self, board: &'a BasicBoard) -> &'a ShapeSearchTree {
        &board.search_tree_manager.trees()[self.tree_index]
    }

    fn tree_mut<'a>(&self, board: &'a mut BasicBoard) -> &'a mut ShapeSearchTree {
        &mut board.search_tree_manager.trees_mut()[self.tree_index]
    }

    pub fn tree_variant(&self, board: &BasicBoard) -> TreeVariant {
        self.tree(board).variant
    }

    pub fn net_number(&self) -> i32 {
        self.net_number
    }

    pub fn complete_rooms(&self) -> &[RoomId] {
        &self.complete_rooms
    }

    pub fn init_connection(&mut self, board: &mut BasicBoard, net_number: i32) {
        if self.maintain_database && net_number != self.net_number {
            let rooms_to_remove: Vec<RoomId> = self
                .complete_rooms
                .iter()
                .copied()
                .filter(|&room| self.rooms[room].is_net_dependent())
                .collect();

            for room in rooms_to_remove {
                self.remove_complete_expansion_room(board, room);
            }

            let items: Vec<i32> = board
                .items()
                .filter(|item| item.contains_net(net_number))
                .map(|item| item.id)
                .collect();

            for item_id in items {
                self.additional_update_after_change(board, item_id);
            }
        }

        self.net_number = net_number;
    }

    pub fn additional_update_after_change(&mut self, board: &mut BasicBoard, item_id: i32) {
        if !self.maintain_database {
            return;
        }

        let Some(item) = board.item(item_id).cloned() else {
            return;
        };
        let shape_count = self.tree(board).tree_shape_count(board, &item);

        for i in 0..shape_count {
            let Some(current_shape) = self.tree(board).tree_shape(board, &item, i) else {
                continue;
            };
            self.invalidate_drill_pages(&current_shape);
            let current_layer = item.shape_layer(board, i);
            let mut overlap_ids: Vec<i32> = self
                .tree(board)
                .overlapping_hits(board, &current_shape, current_layer, &[], false)
                .into_iter()
                .filter_map(|hit| hit.object.room_id())
                .collect();
            overlap_ids.sort_unstable_by(|a, b| b.cmp(a));
            overlap_ids.dedup();

            for id in overlap_ids {
                if let Some(&room) = self.room_by_tree_id.get(&id) {
                    self.remove_complete_expansion_room(board, room);
                }
            }
        }

        self.clear_item_info(item_id);
    }

    pub fn clear(&mut self, board: &mut BasicBoard) {
        for room in std::mem::take(&mut self.complete_rooms) {
            let id = self.rooms[room].id();
            self.tree_mut(board).remove_room(id);
        }

        self.incomplete_rooms = None;
        self.room_count = 0;
        self.item_infos.clear();
        self.room_by_tree_id.clear();
    }

    pub fn add_incomplete_expansion_room(
        &mut self,
        shape: TileShape,
        layer: i32,
        contained_shape: TileShape,
    ) -> RoomId {
        let room = self.rooms.insert(ExpansionRoom {
            shape,
            layer,
            doors: Vec::new(),
            kind: RoomKind::Incomplete { contained_shape },
        });
        self.incomplete_rooms
            .get_or_insert_with(Vec::new)
            .push(room);

        room
    }

    pub fn open_incomplete_rooms(&mut self) {
        self.incomplete_rooms.get_or_insert_with(Vec::new);
    }

    pub fn first_incomplete_expansion_room(&self) -> Option<RoomId> {
        self.incomplete_rooms.as_ref()?.first().copied()
    }

    pub fn remove_incomplete_expansion_room(&mut self, room: RoomId) {
        self.remove_all_doors(room);

        if let Some(list) = &mut self.incomplete_rooms
            && let Some(index) = list.iter().position(|&r| r == room)
        {
            list.remove(index);
        }

        self.rooms.remove(room);
    }

    pub(crate) fn add_door(&mut self, first_room: RoomId, second_room: RoomId, dimension: i32) {
        let door = self.doors.insert(ExpansionDoor {
            first_room,
            second_room,
            dimension,
            section_arr: Vec::new(),
        });
        self.rooms[first_room].doors.push(door);
        self.rooms[second_room].doors.push(door);
    }

    pub(crate) fn add_door_with_intersection(&mut self, first_room: RoomId, second_room: RoomId) {
        let dimension = self.rooms[first_room]
            .shape
            .intersection(&self.rooms[second_room].shape)
            .dimension();
        self.add_door(first_room, second_room, dimension);
    }

    pub fn door_exists(&self, room: RoomId, other: RoomId) -> bool {
        self.rooms[room].doors.iter().any(|&door| {
            let door = &self.doors[door];

            door.first_room == other || door.second_room == other
        })
    }

    pub fn remove_complete_expansion_room(&mut self, board: &mut BasicBoard, room: RoomId) {
        let room_shape = self.rooms[room].shape.clone();
        let room_layer = self.rooms[room].layer;
        let room_doors = self.rooms[room].doors.clone();

        for door in room_doors {
            let Some(neighbour) = self.doors.get(door).and_then(|d| d.other_room(room)) else {
                continue;
            };
            self.rooms[neighbour].remove_door(door);
            let neighbour_shape = self.rooms[neighbour].shape.clone();
            let intersection = room_shape.intersection(&neighbour_shape);

            if intersection.dimension() == 1 {
                let Some((_, neighbour_side)) = room_shape.touching_sides(&neighbour_shape) else {
                    continue;
                };
                let line = neighbour_shape.border_line(neighbour_side).opposite();
                let new_shape = TileShape::Simplex(Simplex::get_instance(vec![line]));
                let new_room =
                    self.add_incomplete_expansion_room(new_shape, room_layer, intersection);
                self.add_door(neighbour, new_room, 1);
            }
        }

        self.remove_all_doors(room);
        let id = self.rooms[room].id();
        self.tree_mut(board).remove_room(id);
        self.room_by_tree_id.remove(&id);

        if let Some(index) = self.complete_rooms.iter().position(|&r| r == room) {
            self.complete_rooms.remove(index);
        }

        self.invalidate_drill_pages(&room_shape);
        self.rooms.remove(room);
    }

    fn first_free_door_source(&self, room: RoomId) -> (Option<TileShape>, Option<TreeObject>) {
        for &door in &self.rooms[room].doors {
            let current = &self.doors[door];

            if let Some(other) = current.other_room(room)
                && current.dimension == 2
                && let RoomKind::CompleteFree { id, .. } = self.rooms[other].kind
            {
                return (Some(self.door_shape(door)), Some(TreeObject::room(id)));
            }
        }

        (None, None)
    }

    pub fn complete_expansion_room(&mut self, board: &mut BasicBoard, room: RoomId) -> Vec<RoomId> {
        let (from_door_shape, ignore_object) = self.first_free_door_source(room);
        let current = &self.rooms[room];
        let Some(contained) = current.contained_shape() else {
            return Vec::new();
        };
        let completed_shapes = complete_shape(
            self.tree(board),
            board,
            IncompleteRoomInput {
                shape: Some(&current.shape),
                layer: current.layer,
                contained,
            },
            self.net_number,
            ignore_object,
            from_door_shape.as_ref(),
        );
        self.remove_incomplete_expansion_room(room);

        self.add_completed_shapes(
            board,
            completed_shapes,
            ignore_object,
            from_door_shape.as_ref(),
        )
    }

    pub fn complete_room_input(
        &mut self,
        board: &mut BasicBoard,
        shape: Option<&TileShape>,
        layer: i32,
        contained: &TileShape,
    ) -> Vec<RoomId> {
        let completed_shapes = complete_shape(
            self.tree(board),
            board,
            IncompleteRoomInput {
                shape,
                layer,
                contained,
            },
            self.net_number,
            None,
            None,
        );

        if self.incomplete_rooms.is_none() {
            return Vec::new();
        }

        self.add_completed_shapes(board, completed_shapes, None, None)
    }

    fn add_completed_shapes(
        &mut self,
        board: &mut BasicBoard,
        completed_shapes: Vec<IncompleteShape>,
        ignore_object: Option<TreeObject>,
        from_door_shape: Option<&TileShape>,
    ) -> Vec<RoomId> {
        let mut result = Vec::new();
        let mut is_first_completed_room = true;

        for current in completed_shapes {
            if current.shape.dimension() != 2 {
                continue;
            }

            if is_first_completed_room {
                is_first_completed_room = false;
                result.extend(self.add_complete_room(board, current));

                continue;
            }

            let recalculated = complete_shape(
                self.tree(board),
                board,
                IncompleteRoomInput {
                    shape: Some(&current.shape),
                    layer: current.layer,
                    contained: &current.contained,
                },
                self.net_number,
                ignore_object,
                from_door_shape,
            );

            for tmp in recalculated {
                result.extend(self.add_complete_room(board, tmp));
            }
        }

        result
    }

    fn add_complete_room(
        &mut self,
        board: &mut BasicBoard,
        mut room: IncompleteShape,
    ) -> Option<RoomId> {
        let completed = self.calculate_doors(board, FromRoom::Incomplete(&mut room))?;
        let completed_room = &self.rooms[completed];

        if completed_room.shape.dimension() != 2 {
            return None;
        }

        let id = completed_room.id();
        let shape = completed_room.shape.clone();
        let layer = completed_room.layer;
        self.complete_rooms.push(completed);
        self.tree_mut(board).insert_room(id, shape, layer);
        self.room_by_tree_id.insert(id, completed);

        Some(completed)
    }

    pub fn calculate_doors(&mut self, board: &mut BasicBoard, room: FromRoom) -> Option<RoomId> {
        match self.tree_variant(board) {
            TreeVariant::NinetyDegree => self.calculate_orthogonal(board, room),
            TreeVariant::FortyfiveDegree => self.calculate_45_degree(board, room),
            TreeVariant::Plain => self.calculate_any_angle(board, room),
        }
    }

    pub fn complete_neighbour_rooms(&mut self, board: &mut BasicBoard, room: RoomId) {
        let mut index = 0;

        while let Some(&door) = self.rooms[room].doors.get(index) {
            index += 1;
            let Some(neighbour) = self.doors[door].other_room(room) else {
                continue;
            };

            match self.rooms[neighbour].kind {
                RoomKind::Incomplete { .. } => {
                    self.complete_expansion_room(board, neighbour);
                    index = 0;
                }
                RoomKind::Obstacle {
                    doors_calculated: false,
                    ..
                } => {
                    self.calculate_doors(board, FromRoom::Obstacle(neighbour));

                    if let RoomKind::Obstacle {
                        doors_calculated, ..
                    } = &mut self.rooms[neighbour].kind
                    {
                        *doors_calculated = true;
                    }
                }
                _ => {}
            }
        }
    }

    pub fn invalidate_drill_pages(&mut self, shape: &TileShape) {
        for page in self.drill_page_array.overlapping_pages(shape) {
            self.invalidate_drill_page(page);
        }
    }

    pub fn remove_all_doors(&mut self, room: RoomId) {
        let room_doors = std::mem::take(&mut self.rooms[room].doors);

        for door in room_doors {
            let Some(other) = self.doors.remove(door).and_then(|d| d.other_room(room)) else {
                continue;
            };
            let Some(other_room) = self.rooms.get_mut(other) else {
                continue;
            };
            other_room.remove_door(door);

            if other_room.is_incomplete() {
                self.remove_incomplete_expansion_room(other);
            }
        }

        if let RoomKind::CompleteFree { target_doors, .. } = &mut self.rooms[room].kind {
            for target_door in std::mem::take(target_doors) {
                self.target_doors.remove(target_door);
            }
        }
    }

    pub fn rooms_with_target_items(&self, items: &[i32]) -> Vec<RoomId> {
        let mut result: Vec<RoomId> = self
            .complete_rooms
            .iter()
            .copied()
            .filter(|&room| {
                self.rooms[room]
                    .target_doors()
                    .iter()
                    .any(|&door| items.contains(&self.target_doors[door].item_id))
            })
            .collect();
        result.sort_by_key(|&room| std::cmp::Reverse(self.rooms[room].id()));
        result.dedup();

        result
    }

    pub fn validate(&self, board: &BasicBoard) -> bool {
        let tree = self.tree(board);
        let mut result = true;

        for &room in &self.complete_rooms {
            let current = &self.rooms[room];
            let own_object = current.object();

            for hit in tree.overlapping_hits(
                board,
                &current.shape,
                current.layer,
                &[self.net_number],
                true,
            ) {
                if Some(hit.object) == own_object
                    || !crate::searchtree::object_is_trace_obstacle(
                        board,
                        hit.object,
                        hit.shape_index,
                        self.net_number,
                    )
                    || tree.object_layer(board, hit.object, hit.shape_index) != current.layer
                {
                    continue;
                }

                let Some(current_shape) = tree.object_shape(board, hit.object, hit.shape_index)
                else {
                    continue;
                };

                if current.shape.intersection(&current_shape).dimension() > 1 {
                    result = false;
                }
            }
        }

        result
    }

    pub fn reset_room_doors(&mut self, room: RoomId) {
        let current = &self.rooms[room];

        for &door in &current.doors {
            if let Some(door) = self.doors.get_mut(door) {
                door.reset();
            }
        }

        for &door in current.target_doors() {
            if let Some(door) = self.target_doors.get_mut(door) {
                door.maze_search_info.reset();
            }
        }
    }

    pub fn reset_all_doors(&mut self) {
        for room in self.complete_rooms.clone() {
            self.reset_room_doors(room);
        }

        let items: Vec<i32> = self.item_infos.keys().copied().collect();

        for item_id in items {
            self.reset_item_info_doors(item_id);
        }

        let pages: Vec<_> = self.drill_page_array.page_ids().collect();

        for page in pages {
            self.reset_drill_page(page);
        }
    }

    pub fn generate_room_id_no(&mut self) -> i32 {
        self.room_count = self.room_count.wrapping_add(1);

        self.room_count
    }
}

fn describe_items(items: &ItemSet) -> String {
    items
        .values()
        .map(|item| format!("{} #{}", item.class_name(), item.id))
        .collect::<Vec<_>>()
        .join(", ")
}

fn describe_connection(start_set: &ItemSet, dest_set: &ItemSet) -> String {
    format!(
        "{} and {}",
        describe_items(start_set),
        describe_items(dest_set)
    )
}

fn is_disabled_signal_layer(board: &BasicBoard, ctrl: &AutorouteControl, layer: i32) -> bool {
    !ctrl.layer_active[layer as usize] && board.layer_structure.layers[layer as usize].is_signal
}

pub fn rip_connections(
    board: &mut BasicBoard,
    ripped_items: &ItemSet,
    remove_unconnected_vias: bool,
) -> BTreeSet<i32> {
    let stop_option = if remove_unconnected_vias {
        StopConnectionOption::None
    } else {
        StopConnectionOption::FanoutVia
    };
    let mut ripped_connections = ItemSet::new();
    let mut changed_nets = BTreeSet::new();

    for item in ripped_items.values() {
        ripped_connections.extend(item.connection_items(board, stop_option));
        changed_nets.extend(item.net_numbers.iter().copied());
    }

    board.remove_items(&ripped_connections);

    for &net in &changed_nets {
        board.remove_trace_tails(net, stop_option);
    }

    changed_nets
}

#[derive(Clone, Copy)]
pub struct ConnectionRequest<'a> {
    pub start_set: &'a ItemSet,
    pub dest_set: &'a ItemSet,
    pub ctrl: &'a AutorouteControl,
    pub budget: &'a dyn TimeBudget,
}

impl AutorouteEngine {
    pub fn autoroute_connection(
        engine: &Mutex<AutorouteEngine>,
        board: &mut BasicBoard,
        request: ConnectionRequest,
        ripped_item_list: &mut ItemSet,
        ripup_costs: Option<&mut HashMap<i32, i32>>,
    ) -> AutorouteAttemptResult {
        let ConnectionRequest {
            start_set,
            dest_set,
            ctrl,
            budget,
        } = request;
        let net = ctrl.net_number;
        let (search_result, failure_reason, locator) = {
            let mut engine = engine.lock().expect("autoroute engine lock");
            let mut search =
                MazeSearchEngine::create(start_set, dest_set, &mut engine, board, ctrl, budget);

            if !search.is_initialized() {
                let reason = search.failure_reason().cloned().unwrap_or_else(|| {
                    FailureReason::new(
                        FailureType::InitializationFailed,
                        format!("Maze search initialization failed for net #{net}"),
                    )
                });

                return AutorouteAttemptResult::failed(
                    format!(
                        "Failed to route connection between {}, because the maze search algorithm could not be initialized.",
                        describe_connection(start_set, dest_set)
                    ),
                    reason,
                );
            }

            let search_result = search.find_connection();
            let failure_reason = search.failure_reason().cloned();
            drop(search);
            let locator = FoundConnectionLocator::get_instance(
                search_result.as_ref(),
                &mut engine,
                board,
                ctrl,
                ripped_item_list,
                ripup_costs,
            );

            if engine.maintain_database {
                engine.reset_all_doors();
            } else {
                engine.clear(board);
            }

            (search_result, failure_reason, locator)
        };

        if search_result.is_none() {
            let reason = failure_reason.unwrap_or_else(|| {
                FailureReason::new(
                    FailureType::UnexpectedException,
                    "Maze search returned null without a recorded reason (possible internal error).",
                )
            });

            return AutorouteAttemptResult::failed(
                format!(
                    "Failed to route connection between {}, because no connection was found between their nets.",
                    describe_connection(start_set, dest_set)
                ),
                reason,
            );
        }

        let Some(locator) = locator else {
            return AutorouteAttemptResult::failed(
                format!(
                    "Failed to route connection between {}.",
                    describe_connection(start_set, dest_set)
                ),
                FailureReason::new(
                    FailureType::ConnectionInsertionFailed,
                    "The maze search found a connection, but it could not be backtracked into board items.",
                ),
            );
        };

        if is_disabled_signal_layer(board, ctrl, locator.start_layer)
            || is_disabled_signal_layer(board, ctrl, locator.target_layer)
        {
            return AutorouteAttemptResult::failed(
                format!(
                    "Failed to route connection between {}, because some of their layers are disabled.",
                    describe_connection(start_set, dest_set)
                ),
                FailureReason::new(
                    FailureType::LayerRestrictionConflict,
                    "The connection endpoints lie on layers that are not active routing layers for this net (net-class layer restriction or non-signal plane layer).",
                ),
            );
        }

        rip_connections(board, ripped_item_list, ctrl.remove_unconnected_vias);

        if !FoundConnectionInserter::get_instance(&locator, board, ctrl) {
            return AutorouteAttemptResult::failed(
                format!(
                    "Failed to route connection between {}, because the new connection could not be inserted.",
                    describe_connection(start_set, dest_set)
                ),
                FailureReason::new(
                    FailureType::ConnectionInsertionFailed,
                    "The found connection could not be inserted into the board.",
                ),
            );
        }

        AutorouteAttemptResult::new(AutorouteAttemptState::Routed)
    }
}

impl AutorouteHook for AutorouteEngine {
    fn additional_update_after_change(&mut self, board: &mut BasicBoard, item_id: i32) {
        AutorouteEngine::additional_update_after_change(self, board, item_id);
    }

    fn clear_autoroute_info(&mut self, item_id: i32) {
        self.clear_item_info(item_id);
    }
}

#[derive(Debug, Default)]
pub struct AutorouteDatabase {
    engine: Option<Arc<Mutex<AutorouteEngine>>>,
}

impl AutorouteDatabase {
    pub fn init_autoroute(
        &mut self,
        board: &mut BasicBoard,
        net_number: i32,
        trace_clearance_class_index: i32,
        retain_autoroute_database: bool,
    ) -> Arc<Mutex<AutorouteEngine>> {
        let reusable = retain_autoroute_database
            && self.engine.as_ref().is_some_and(|engine| {
                engine
                    .lock()
                    .expect("autoroute engine lock")
                    .tree(board)
                    .compensated_clearance_class
                    == trace_clearance_class_index
            });

        if !reusable {
            let engine = Arc::new(Mutex::new(AutorouteEngine::new(
                board,
                trace_clearance_class_index,
                retain_autoroute_database,
            )));
            board.autoroute_hook = if retain_autoroute_database {
                let hook: Arc<Mutex<dyn AutorouteHook + Send>> = engine.clone();
                Some(hook)
            } else {
                None
            };
            self.engine = Some(engine);
        }

        let engine = Arc::clone(self.engine.as_ref().expect("engine initialised"));
        engine
            .lock()
            .expect("autoroute engine lock")
            .init_connection(board, net_number);

        engine
    }

    pub fn finish_autoroute(&mut self, board: &mut BasicBoard) {
        if let Some(engine) = self.engine.take() {
            engine.lock().expect("autoroute engine lock").clear(board);
        }

        board.autoroute_hook = None;
    }

    pub fn is_active(&self) -> bool {
        self.engine.is_some()
    }
}
