// ported from: autoroute/maze/MazeSearchEngine.java

use std::cell::RefCell;
use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use oxitrace_board::actions::forced_pad_router::CheckDrillResult;
use oxitrace_board::datastructures::TimeBudget;
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind, ItemSet};
use oxitrace_board::optimize::trace_shover::ShoveTarget;
use oxitrace_board::searchtree::ShapeSearchTree;
use oxitrace_board::structure::{AngleRestriction, Unit};
use oxitrace_geometry::{FloatLine, FloatPoint, Polyline, PolylineShapeOps, Simplex, TileShape};

use super::autoroute_control::AutorouteControl;
use super::autoroute_engine::{AutorouteEngine, TRACE_WIDTH_TOLERANCE};
use super::board_ops::{connectable_items, pick_conduction_items};
use super::destination_distance::DestinationDistance;
use super::maze_list_element::MazeListElement;
use super::maze_search_element::Adjustment;
use super::maze_trace_shover::check_shove_trace_line;
use crate::congestion::TRAVERSAL_WEIGHT;
use crate::connectable::{is_connectable, trace_connection_shape};
use crate::drill::DrillId;
use crate::expansion::{DoorId, ExpandableObject, RoomId, TargetDoorId};
use crate::failure_reason::{FailureContext, FailureReason, FailureType};
use crate::java_tree_set::JavaTreeSet;
use oxitrace_geometry::java::JavaRandom;

pub const ALREADY_RIPPED_COSTS: i32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MazeSearchResult {
    pub destination_door: ExpandableObject,
    pub section_no_of_door: usize,
}

pub(super) struct DrillCheck {
    pub(super) shape: TileShape,
    pub(super) result: CheckDrillResult,
    pub(super) failing_obstacle: Option<Option<Arc<Item>>>,
    pub(super) ids: i32,
}

pub struct MazeSearchEngine<'a> {
    pub engine: &'a mut AutorouteEngine,
    pub board: &'a mut BasicBoard,
    pub ctrl: &'a AutorouteControl,
    budget: &'a dyn TimeBudget,
    pub(super) expansion_list: JavaTreeSet<MazeListElement>,
    backtrack_visited: FxHashSet<(ExpandableObject, usize)>,
    pub(super) drill_checks: FxHashMap<(DrillId, i32), DrillCheck>,
    pub(super) area_contacts: RefCell<FxHashMap<i32, FxHashSet<i32>>>,
    pub(super) destination_distance: DestinationDistance,
    pub(super) random_generator: JavaRandom,
    first_plane_drill: Option<MazeListElement>,
    destination: Option<MazeSearchResult>,
    failure_reason: Option<FailureReason>,
    initialized: bool,
    pub via_expansion_attempts: i32,
    pub via_expansion_successes: i32,
    pub obstacle_rooms_blocked_by_ripup_disabled: i32,
    pub obstacle_rooms_blocked_by_protected_or_fixed: i32,
    pub rippable_rooms_accepted: i32,
}

fn net_context(net_number: i32) -> FailureContext {
    FailureContext {
        net_number: Some(net_number),
        ..FailureContext::EMPTY
    }
}

pub(super) fn middle(line: &FloatLine) -> FloatPoint {
    line.a.middle_point(line.b)
}

fn nearer(first: FloatPoint, second: FloatPoint, target: FloatPoint) -> FloatPoint {
    if first == target || second == target {
        target
    } else if first.distance_square(target) <= second.distance_square(target) {
        first
    } else {
        second
    }
}

fn segment_projection(from_segment: FloatLine, to_segment: FloatLine) -> Option<FloatLine> {
    let check_segment = from_segment.adjust_direction(to_segment);
    let first = to_segment.segment_projection(check_segment);
    let second = to_segment.segment_projection_2(check_segment);

    match (first, second) {
        (Some(first), Some(second)) => Some(FloatLine::new(
            nearer(first.a, second.a, to_segment.a),
            nearer(first.b, second.b, to_segment.b),
        )),
        (Some(first), None) => Some(first),
        (None, second) => second,
    }
}

impl<'a> MazeSearchEngine<'a> {
    pub fn create(
        start_items: &ItemSet,
        destination_items: &ItemSet,
        engine: &'a mut AutorouteEngine,
        board: &'a mut BasicBoard,
        ctrl: &'a AutorouteControl,
        budget: &'a dyn TimeBudget,
    ) -> MazeSearchEngine<'a> {
        let mut result = MazeSearchEngine {
            engine,
            board,
            ctrl,
            budget,
            expansion_list: JavaTreeSet::new(),
            backtrack_visited: FxHashSet::default(),
            drill_checks: FxHashMap::default(),
            area_contacts: RefCell::default(),
            destination_distance: DestinationDistance::new(
                &ctrl.trace_costs,
                &ctrl.layer_active,
                ctrl.min_normal_via_cost,
                ctrl.min_cheap_via_cost,
            ),
            random_generator: JavaRandom::new(i64::from(ctrl.ripup_costs)),
            first_plane_drill: None,
            destination: None,
            failure_reason: None,
            initialized: false,
            via_expansion_attempts: 0,
            via_expansion_successes: 0,
            obstacle_rooms_blocked_by_ripup_disabled: 0,
            obstacle_rooms_blocked_by_protected_or_fixed: 0,
            rippable_rooms_accepted: 0,
        };
        result.initialized = result.init(start_items, destination_items);

        result
    }

    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    pub fn failure_reason(&self) -> Option<&FailureReason> {
        self.failure_reason.as_ref()
    }

    pub(super) fn tree(&self) -> &ShapeSearchTree {
        self.engine.tree(self.board)
    }

    pub(super) fn room_layer(&self, room: RoomId) -> i32 {
        self.engine.rooms[room].layer
    }

    pub(super) fn add_element(&mut self, element: MazeListElement) -> bool {
        let ctrl = self.ctrl;

        if ctrl.is_fanout
            && !ctrl.ignore_escape_window
            && let Some(pin_center) = &ctrl.fanout_start_pin_center
        {
            let pin_center = pin_center.to_float();
            let resolution = self.board.communication.resolution_in(Unit::Um);
            let on_start_layer = element
                .next_room
                .is_some_and(|room| self.room_layer(room) == ctrl.fanout_start_pin_layer);

            if on_start_layer {
                let max_len = ctrl.settings.fanout_max_escape_length_um();

                if middle(&element.shape_entry).distance(pin_center) > max_len * resolution {
                    return false;
                }
            }

            if let ExpandableObject::Drill(drill) = element.door {
                let min_len = ctrl.settings.fanout_min_escape_length_um();
                let drill_dist = self.engine.drills[drill]
                    .location
                    .to_float()
                    .distance(pin_center);

                if drill_dist < min_len * resolution {
                    return false;
                }
            }
        }

        let engine = &self.engine;

        // the original compares live door ids: a drill page changes its id when it is recalculated for the net
        self.expansion_list.insert(element, |a, b| {
            a.compare_values(b).then_with(|| {
                engine
                    .expandable_id(a.door)
                    .cmp(&engine.expandable_id(b.door))
                    .then(a.section_no_of_door.cmp(&b.section_no_of_door))
            }) as i32
        })
    }

    pub(super) fn new_element(
        &self,
        door: ExpandableObject,
        section_no_of_door: usize,
        next_room: Option<RoomId>,
        shape_entry: FloatLine,
    ) -> MazeListElement {
        MazeListElement {
            door,
            section_no_of_door,
            backtrack_door: None,
            section_no_of_backtrack_door: 0,
            expansion_value: 0.0,
            sorting_value: 0.0,
            next_room,
            shape_entry,
            room_ripped: false,
            adjustment: Adjustment::None,
            already_checked: false,
            ripup_cost: 0,
        }
    }

    pub fn find_connection(&mut self) -> Option<MazeSearchResult> {
        while self.occupy_next_element() {}

        if self.destination.is_none() && self.failure_reason.is_none() {
            self.failure_reason = Some(self.classify_exhausted_failure());
        }

        self.destination
    }

    pub fn classify_exhausted_failure(&self) -> FailureReason {
        let ctrl = self.ctrl;
        let net = ctrl.net_number;

        if !ctrl.ripup_allowed
            && self.obstacle_rooms_blocked_by_ripup_disabled > 0
            && self.rippable_rooms_accepted == 0
        {
            return FailureReason::with_context(
                FailureType::RipupDisallowed,
                format!(
                    "Path blocked by existing traces or vias while rip-up is disabled for net #{net}."
                ),
                FailureContext {
                    blocked_obstacles: Some(self.obstacle_rooms_blocked_by_ripup_disabled),
                    ..net_context(net)
                },
            );
        }

        if self.via_expansion_attempts > 0
            && self.via_expansion_successes == 0
            && ctrl.layer_count > 1
        {
            return FailureReason::with_context(
                FailureType::ViaPlacementBlocked,
                "Via placement exhausted; no via could be placed at any attempted location (all candidate via layers failed DRC or via-mask checks).",
                FailureContext {
                    attempted_vias: Some(self.via_expansion_attempts),
                    ..net_context(net)
                },
            );
        }

        if self.obstacle_rooms_blocked_by_protected_or_fixed > 0
            && self.rippable_rooms_accepted == 0
        {
            return FailureReason::with_context(
                FailureType::RipupBlocked,
                format!(
                    "Path blocked by unrippable or protected obstacles (fixed items, keepouts, or rip-up-protected nets) for net #{net}."
                ),
                FailureContext {
                    blocked_obstacles: Some(self.obstacle_rooms_blocked_by_protected_or_fixed),
                    ..net_context(net)
                },
            );
        }

        FailureReason::with_context(
            FailureType::ClearanceWalkedExhausted,
            format!(
                "Maze expansion list exhausted; no DRC-legal path to destination found for net #{net}"
            ),
            FailureContext {
                attempted_vias: (self.via_expansion_attempts > 0)
                    .then_some(self.via_expansion_attempts),
                ..net_context(net)
            },
        )
    }

    fn stop_requested(&mut self, message: impl FnOnce(i32) -> String) -> bool {
        if !self.budget.limit_exceeded() {
            return false;
        }

        let net = self.ctrl.net_number;
        self.failure_reason = Some(FailureReason::with_context(
            FailureType::TimeLimitExceeded,
            message(net),
            net_context(net),
        ));

        true
    }

    fn init_stop_requested(&mut self) -> bool {
        self.stop_requested(|net| {
            format!("Maze initialization stopped by thread request for net #{net}.")
        })
    }

    pub fn occupy_next_element(&mut self) -> bool {
        if self.destination.is_some() {
            return false;
        }

        let mut next_element = None;

        while !self.expansion_list.is_empty() {
            if self.stop_requested(|net| {
                format!(
                    "Maze expansion stopped by thread request; net #{net} did not reach destination"
                )
            }) {
                return false;
            }

            let Some(list_element) = self.expansion_list.pop_first() else {
                break;
            };
            let section = self
                .engine
                .maze_search_element(list_element.door, list_element.section_no_of_door);

            if !section.is_occupied {
                if section.backtrack_door.is_some() && self.closes_backtrack_cycle(&list_element) {
                    continue;
                }

                next_element = Some(list_element);

                break;
            }
        }

        let Some(list_element) = next_element else {
            if self.ctrl.is_fanout
                && let Some(plane) = &self.first_plane_drill
            {
                self.destination = Some(MazeSearchResult {
                    destination_door: plane.door,
                    section_no_of_door: plane.section_no_of_door,
                });
            }

            return false;
        };

        let section = self
            .engine
            .maze_search_element(list_element.door, list_element.section_no_of_door);
        section.backtrack_door = list_element.backtrack_door;
        section.section_no_of_backtrack_door = list_element.section_no_of_backtrack_door;
        section.room_ripped = list_element.room_ripped;
        section.ripup_cost = list_element.ripup_cost;
        section.adjustment = list_element.adjustment;

        match list_element.door {
            ExpandableObject::DrillPage(_) => {
                self.expand_to_drills_of_page(&list_element);

                return true;
            }
            ExpandableObject::TargetDoor(door)
                if self.engine.is_destination_door(self.board, door) =>
            {
                self.destination = Some(MazeSearchResult {
                    destination_door: list_element.door,
                    section_no_of_door: list_element.section_no_of_door,
                });

                return false;
            }
            _ => {}
        }

        if self.ctrl.is_fanout
            && matches!(list_element.door, ExpandableObject::Drill(_))
            && matches!(
                list_element.backtrack_door,
                Some(ExpandableObject::Drill(_))
            )
            && self.fanout_may_stop_at(&list_element)
        {
            let end = match &self.first_plane_drill {
                Some(plane) if self.is_far_from_first_plane_drill(&list_element, plane) => plane,
                _ => &list_element,
            };
            self.destination = Some(MazeSearchResult {
                destination_door: end.door,
                section_no_of_door: end.section_no_of_door,
            });

            return false;
        }

        if self.ctrl.vias_allowed
            && matches!(list_element.door, ExpandableObject::Drill(_))
            && !matches!(
                list_element.backtrack_door,
                Some(ExpandableObject::Drill(_))
            )
        {
            self.expand_to_other_layers(&list_element);
        }

        if list_element.next_room.is_some() && !self.expand_to_room_doors(&list_element) {
            return true;
        }

        self.engine
            .maze_search_element(list_element.door, list_element.section_no_of_door)
            .is_occupied = true;

        true
    }

    fn fanout_may_stop_at(&mut self, list_element: &MazeListElement) -> bool {
        let ExpandableObject::Drill(drill) = list_element.door else {
            return false;
        };
        let drill = &self.engine.drills[drill];
        let layer = drill.first_layer + list_element.section_no_of_door as i32;

        if self.ctrl.layer_active[layer as usize] {
            return true;
        }

        if self.board.layer_structure.layers[layer as usize].is_signal {
            return false;
        }

        if pick_conduction_items(self.board, &drill.location, layer)
            .iter()
            .any(|item| item.contains_net(self.ctrl.net_number))
        {
            return true;
        }

        let Some(ExpandableObject::Drill(from_drill)) = list_element.backtrack_door else {
            return false;
        };
        let from_layer = self.engine.drills[from_drill].first_layer
            + list_element.section_no_of_backtrack_door as i32;

        if self.first_plane_drill.is_none()
            && self.every_via_through_plane_reaches_an_active_layer(from_layer, layer)
        {
            self.first_plane_drill = Some(list_element.clone());
        }

        false
    }

    fn is_far_from_first_plane_drill(
        &self,
        list_element: &MazeListElement,
        plane: &MazeListElement,
    ) -> bool {
        if list_element.door == plane.door {
            return false;
        }

        let (ExpandableObject::Drill(end), ExpandableObject::Drill(plane)) =
            (list_element.door, plane.door)
        else {
            return false;
        };
        let max_escape_length_um = self.ctrl.settings.fanout_max_escape_length_um();
        let resolution = self.board.communication.resolution_in(Unit::Um);
        let end = self.engine.drills[end].location.to_float();
        let plane = self.engine.drills[plane].location.to_float();

        end.distance(plane) > max_escape_length_um * resolution
    }

    fn every_via_through_plane_reaches_an_active_layer(
        &self,
        from_layer: i32,
        plane_layer: i32,
    ) -> bool {
        let low = from_layer.min(plane_layer);
        let high = from_layer.max(plane_layer);
        let mut spanning_via_found = false;

        for via in &self.ctrl.via_infos {
            if via.from_layer > low || via.to_layer < high {
                continue;
            }

            spanning_via_found = true;
            let reaches_active_layer = (via.from_layer..=via.to_layer)
                .any(|i| i != from_layer && self.ctrl.layer_active[i as usize]);

            if !reaches_active_layer {
                return false;
            }
        }

        spanning_via_found
    }

    fn section_key(door: ExpandableObject, section_no: usize) -> (ExpandableObject, usize) {
        match door {
            ExpandableObject::TargetDoor(_) => (door, 0),
            _ => (door, section_no),
        }
    }

    pub fn closes_backtrack_cycle(&mut self, list_element: &MazeListElement) -> bool {
        let section = Self::section_key(list_element.door, list_element.section_no_of_door);
        let mut visited = std::mem::take(&mut self.backtrack_visited);
        visited.clear();
        let mut door = list_element.backtrack_door;
        let mut section_no = list_element.section_no_of_backtrack_door;

        let mut closes = false;

        while let Some(current_door) = door {
            let count = self.engine.maze_search_element_count(current_door);
            let current = Self::section_key(current_door, section_no.min(count.saturating_sub(1)));

            if current == section {
                closes = true;

                break;
            }

            if !visited.insert(current) {
                break;
            }

            let element = self.engine.maze_search_element(current.0, current.1);
            door = element.backtrack_door;
            section_no = element.section_no_of_backtrack_door;
        }

        self.backtrack_visited = visited;

        closes
    }

    fn expand_to_room_doors(&mut self, list_element: &MazeListElement) -> bool {
        let Some(next_room) = list_element.next_room else {
            return true;
        };
        let ctrl = self.ctrl;
        let layer_index = self.room_layer(next_room);
        let layer = layer_index as usize;
        let layer_active = ctrl.layer_active[layer];

        if !layer_active && self.board.layer_structure.layers[layer].is_signal {
            return true;
        }

        let mut half_width = f64::from(ctrl.compensated_trace_half_width[layer]);
        let mut current_door_is_small = false;

        if let ExpandableObject::Door(current_door) = list_element.door {
            let mut half_width_add = half_width + f64::from(TRACE_WIDTH_TOLERANCE);

            if ctrl.with_neckdown {
                let neck_down_half_width = self.check_neck_down_at_dest_pin(next_room);

                if neck_down_half_width > 0.0 {
                    half_width_add = half_width_add.min(neck_down_half_width);
                    half_width = half_width_add;
                }
            }

            current_door_is_small = self.door_is_small(current_door, 2.0 * half_width_add);
        }

        self.engine.complete_neighbour_rooms(self.board, next_room);
        let shape_entry_middle = middle(&list_element.shape_entry);

        if ctrl.with_neckdown
            && let ExpandableObject::TargetDoor(door) = list_element.door
        {
            let item_id = self.engine.target_doors[door].item_id;

            if let Some(neckdown_half_width) =
                pin_neckdown_half_width(self.board, item_id, layer_index).map(f64::from)
                && neckdown_half_width > 0.0
            {
                half_width = half_width.min(neckdown_half_width);
            }
        }

        let next_room_is_thick = if self.engine.rooms[next_room].is_obstacle() {
            self.room_shape_is_thick(next_room)
        } else {
            let next_room_shape = &self.engine.rooms[next_room].shape;

            if next_room_shape.min_width() < 2.0 * half_width {
                false
            } else if !list_element.already_checked
                && self.engine.expandable_dimension(list_element.door) == 1
                && !current_door_is_small
            {
                let nearest_points =
                    next_room_shape.nearest_border_points_approx(shape_entry_middle, 2);

                nearest_points.len() >= 2
                    && nearest_points[1].distance(shape_entry_middle) > half_width + 1.0
            } else {
                true
            }
        };

        if !layer_active
            && let ExpandableObject::Drill(drill) = list_element.door
            && pick_conduction_items(self.board, &self.engine.drills[drill].location, layer_index)
                .iter()
                .any(|item| !item.contains_net(ctrl.net_number))
        {
            return true;
        }

        let mut something_expanded = self.expand_to_target_doors(
            list_element,
            next_room_is_thick,
            current_door_is_small,
            shape_entry_middle,
        );

        if !layer_active {
            return true;
        }

        let mut ripup_costs = 0;

        if self.engine.rooms[next_room].is_complete_free() {
            if !list_element.already_checked && current_door_is_small {
                let enter_through_small_door =
                    next_room_is_thick && self.check_leaving_ripped_item(list_element);

                if !enter_through_small_door {
                    return something_expanded;
                }
            }
        } else if let Some((obstacle_item, _)) = self.engine.rooms[next_room].obstacle_item()
            && !list_element.already_checked
        {
            let mut room_rippable = false;

            if ctrl.ripup_allowed {
                ripup_costs = self.check_ripup(list_element, obstacle_item, current_door_is_small);
                room_rippable = ripup_costs >= 0;
            }

            if ripup_costs != ALREADY_RIPPED_COSTS
                && next_room_is_thick
                && !current_door_is_small
                && ctrl.max_shove_trace_recursion_depth > 0
                && self
                    .board
                    .item(obstacle_item)
                    .is_some_and(|item| item.trace().is_some())
                && !self.shove_trace_room(list_element, next_room)
            {
                if ripup_costs > 0 {
                    let mut new_element = list_element.clone();
                    new_element.expansion_value += f64::from(ripup_costs);
                    new_element.sorting_value += f64::from(ripup_costs);
                    new_element.room_ripped = true;
                    new_element.already_checked = true;
                    new_element.ripup_cost = ripup_costs;
                    self.add_element(new_element);
                }

                return something_expanded;
            }

            if !room_rippable {
                if !ctrl.ripup_allowed {
                    self.obstacle_rooms_blocked_by_ripup_disabled += 1;
                } else {
                    self.obstacle_rooms_blocked_by_protected_or_fixed += 1;
                }

                return true;
            }

            self.rippable_rooms_accepted += 1;
        }

        let room_doors = self.engine.rooms[next_room].doors.clone();

        for to_door in room_doors {
            if ExpandableObject::Door(to_door) == list_element.door {
                continue;
            }

            if self.expand_to_door(to_door, list_element, ripup_costs, next_room_is_thick) {
                something_expanded = true;
            }
        }

        if ctrl.vias_allowed && !matches!(list_element.door, ExpandableObject::Drill(_)) {
            if (something_expanded || next_room_is_thick)
                && self.engine.rooms[next_room].is_complete_free()
            {
                let pages = self
                    .engine
                    .drill_page_array
                    .overlapping_pages(&self.engine.rooms[next_room].shape);

                for page in pages {
                    self.expand_to_drill_page(page, list_element);
                    something_expanded = true;
                }
            } else if let Some((item_id, _)) = self.engine.rooms[next_room].obstacle_item()
                && self.board.item(item_id).is_some_and(|item| item.is_via())
                && let Some(drill) = self.via_drill_info(item_id)
            {
                self.expand_to_drill(drill, list_element, ripup_costs);
            }
        }

        something_expanded
    }

    fn expand_to_target_doors(
        &mut self,
        list_element: &MazeListElement,
        next_room_is_thick: bool,
        current_door_is_small: bool,
        shape_entry_middle: FloatPoint,
    ) -> bool {
        let Some(next_room) = list_element.next_room else {
            return false;
        };

        if current_door_is_small {
            let enter_through_small_door = matches!(list_element.door, ExpandableObject::Door(_))
                && self
                    .engine
                    .expandable_other_room(list_element.door, next_room)
                    .is_some_and(|room| self.engine.rooms[room].is_obstacle());

            if !enter_through_small_door {
                return false;
            }
        }

        let ctrl = self.ctrl;
        let next_room_layer = self.room_layer(next_room);
        let target_doors = self.engine.rooms[next_room].target_doors().to_vec();
        let mut result = false;

        for to_door in target_doors {
            let to_door_layer = self.room_layer(self.engine.target_doors[to_door].room) as usize;

            if !ctrl.layer_active[to_door_layer]
                && self.board.layer_structure.layers[to_door_layer].is_signal
            {
                continue;
            }

            if ExpandableObject::TargetDoor(to_door) == list_element.door {
                continue;
            }

            let Some(safe_target_shape) = self.width_safe_target_shape(to_door) else {
                continue;
            };

            if !ctrl.layer_active[next_room_layer as usize]
                && !safe_target_shape.contains_float(shape_entry_middle)
            {
                continue;
            }

            let connection_point = safe_target_shape.nearest_point_approx(shape_entry_middle);
            let from_corner = shape_entry_middle.round();
            let to_corner = connection_point.round();

            if !next_room_is_thick && from_corner != to_corner {
                let Ok(check_polyline) =
                    Polyline::from_corners(&[from_corner.point(), to_corner.point()])
                else {
                    continue;
                };
                let net_numbers = [ctrl.net_number];
                let target = ShoveTarget {
                    layer: next_room_layer,
                    net_numbers: &net_numbers,
                    clearance_class: ctrl.trace_clearance_class_index,
                };

                if !self.board.check_forced_trace_polyline(
                    &check_polyline,
                    ctrl.trace_half_width[next_room_layer as usize],
                    target,
                    ctrl.shove_depths(),
                ) {
                    continue;
                }
            }

            if self.expand_to_door_section(
                ExpandableObject::TargetDoor(to_door),
                0,
                Some(FloatLine::new(connection_point, connection_point)),
                list_element,
                0,
                Adjustment::None,
            ) {
                result = true;
            }
        }

        result
    }

    fn expand_to_door(
        &mut self,
        to_door: DoorId,
        list_element: &MazeListElement,
        add_costs: i32,
        next_room_is_thick: bool,
    ) -> bool {
        let Some(next_room) = list_element.next_room else {
            return false;
        };
        let half_width =
            f64::from(self.ctrl.compensated_trace_half_width[self.room_layer(next_room) as usize]);
        let line_sections = self.engine.door_section_segments(to_door, half_width);
        let mut something_expanded = false;

        for (i, line_section) in line_sections.iter().enumerate() {
            let door = &self.engine.doors[to_door];

            if door.section_arr[i].is_occupied {
                continue;
            }

            let new_shape_entry = if next_room_is_thick {
                if door.dimension == 1
                    && line_sections.len() == 1
                    && self.engine.rooms[door.first_room].is_complete_free()
                    && self.engine.rooms[door.second_room].is_complete_free()
                {
                    let shape_entry_middle = middle(line_section);
                    let room_shape = &self.engine.rooms[next_room].shape;

                    if room_shape.min_width() < 2.0 * half_width {
                        return false;
                    }

                    let nearest_points =
                        room_shape.nearest_border_points_approx(shape_entry_middle, 2);

                    if nearest_points.len() < 2
                        || nearest_points[1].distance(shape_entry_middle) <= half_width + 1.0
                    {
                        return false;
                    }
                }

                *line_section
            } else {
                if door.dimension == 1
                    && i == 0
                    && line_sections[0].b.distance_square(line_sections[0].a) < 1.0
                {
                    continue;
                }

                let Some(entry) = segment_projection(list_element.shape_entry, *line_section)
                else {
                    continue;
                };

                entry
            };

            if self.expand_to_door_section(
                ExpandableObject::Door(to_door),
                i,
                Some(new_shape_entry),
                list_element,
                add_costs,
                Adjustment::None,
            ) {
                something_expanded = true;
            }
        }

        something_expanded
    }

    fn door_is_small(&self, door: DoorId, trace_width: f64) -> bool {
        let current = &self.engine.doors[door];

        if current.dimension != 1
            && !(self.engine.rooms[current.first_room].is_complete_free()
                && self.engine.rooms[current.second_room].is_complete_free())
        {
            return false;
        }

        let door_shape = self.engine.door_shape(door);

        if door_shape.is_empty() {
            return true;
        }

        let door_length = match self.board.rules.trace_angle_restriction() {
            AngleRestriction::NinetyDegree => door_shape.bounding_box().max_width(),
            AngleRestriction::FortyfiveDegree => door_shape
                .bounding_octagon()
                .map_or(0.0, |octagon| octagon.max_width()),
            AngleRestriction::None => door_shape
                .diagonal_corner_segment()
                .map_or(0.0, |segment| segment.b.distance(segment.a)),
        };

        door_length < trace_width
    }

    pub(super) fn expand_to_door_section(
        &mut self,
        door: ExpandableObject,
        section_index: usize,
        shape_entry: Option<FloatLine>,
        from_element: &MazeListElement,
        add_costs: i32,
        adjustment: Adjustment,
    ) -> bool {
        let door_section_occupied = self
            .engine
            .maze_search_element(door, section_index)
            .is_occupied;
        let (Some(shape_entry), Some(from_room)) = (shape_entry, from_element.next_room) else {
            return false;
        };

        if door_section_occupied {
            return false;
        }

        let ctrl = self.ctrl;
        let next_room = self.engine.expandable_other_room(door, from_room);
        let layer = self.room_layer(from_room);
        let layer_index = layer as usize;
        let shape_entry_middle = middle(&shape_entry);
        let from_middle = middle(&from_element.shape_entry);
        let mut bend_cost_penalty = 0.0;

        if ctrl.bend_costs[layer_index] > 0.0
            && let Some(backtrack_door) = from_element.backtrack_door
        {
            let backtrack_cog = self
                .engine
                .expandable_shape(backtrack_door)
                .centre_of_gravity();
            let prev_dx = from_middle.x - backtrack_cog.x;
            let prev_dy = from_middle.y - backtrack_cog.y;
            let next_dx = shape_entry_middle.x - from_middle.x;
            let next_dy = shape_entry_middle.y - from_middle.y;
            let cross_product = prev_dx * next_dy - prev_dy * next_dx;
            let sq_len_prev = prev_dx * prev_dx + prev_dy * prev_dy;
            let sq_len_next = next_dx * next_dx + next_dy * next_dy;

            if sq_len_prev > 0.0
                && sq_len_next > 0.0
                && (cross_product * cross_product) > 0.01 * sq_len_prev * sq_len_next
            {
                bend_cost_penalty = ctrl.bend_costs[layer_index];
            }
        }

        let cost = ctrl.trace_costs[layer_index];
        let mut distance =
            shape_entry_middle.weighted_distance(from_middle, cost.horizontal, cost.vertical);

        if let Some(congestion) = &ctrl.congestion {
            distance *= 1.0 + TRAVERSAL_WEIGHT * congestion.at(layer, shape_entry_middle);
        }

        let expansion_value =
            from_element.expansion_value + f64::from(add_costs) + bend_cost_penalty + distance;
        let sorting_value = expansion_value
            + self
                .destination_distance
                .calculate(shape_entry_middle, layer);
        let ripped_here = add_costs > 0 && adjustment == Adjustment::None;
        let new_element = MazeListElement {
            backtrack_door: Some(from_element.door),
            section_no_of_backtrack_door: from_element.section_no_of_door,
            expansion_value,
            sorting_value,
            room_ripped: ripped_here || from_element.already_checked && from_element.room_ripped,
            adjustment,
            ripup_cost: if ripped_here { add_costs } else { 0 },
            ..self.new_element(door, section_index, next_room, shape_entry)
        };
        self.add_element(new_element);

        true
    }

    fn reduce_trace_shapes_at_tie_pins(&mut self, items: &ItemSet) {
        let own_net_no = self.ctrl.net_number;
        let mut reductions = Vec::new();

        for item in items.values() {
            if !item.is_pin() || item.net_count() <= 1 {
                continue;
            }

            for contact in item.normal_contacts(self.board).values() {
                if contact.trace().is_none() || contact.contains_net(own_net_no) {
                    continue;
                }

                reductions.push((item.id, contact.id));
            }
        }

        for (pin, trace) in reductions {
            reduce_trace_shape_at_tie_pin(self.board, self.engine.tree_index, pin, trace);
        }
    }

    fn init(&mut self, start_items: &ItemSet, destination_items: &ItemSet) -> bool {
        let ctrl = self.ctrl;
        let net = ctrl.net_number;
        self.reduce_trace_shapes_at_tie_pins(start_items);
        self.reduce_trace_shapes_at_tie_pins(destination_items);

        for item in connectable_items(self.board, net) {
            let info = self.engine.item_info(item.id);
            info.start_info = false;
            info.destination_info = false;
        }

        let mut destination_ok = false;
        let mut any_inactive_dest = false;
        let mut first_inactive_dest_layer = -1;

        for item in destination_items.values() {
            if self.init_stop_requested() {
                return false;
            }

            let info = self.engine.item_info(item.id);
            info.start_info = false;
            info.destination_info = true;
            let mut any_inactive = false;
            let mut any_active = false;
            let tree = self.engine.tree(self.board);

            for i in 0..tree.tree_shape_count(self.board, item) {
                let shape_layer = item.shape_layer(self.board, i);

                if let Some(shape) = tree.tree_shape(self.board, item, i) {
                    self.destination_distance
                        .join(&shape.bounding_box(), shape_layer);
                }

                if ctrl.layer_active[shape_layer as usize]
                    || !self.board.layer_structure.layers[shape_layer as usize].is_signal
                {
                    any_active = true;
                } else {
                    any_inactive = true;
                    any_inactive_dest = true;

                    if first_inactive_dest_layer < 0 {
                        first_inactive_dest_layer = shape_layer;
                    }
                }
            }

            if any_active || !any_inactive {
                destination_ok = true;
            }
        }

        if !destination_ok && ctrl.is_fanout {
            let board_bounding_box = self.board.bounding_box;
            self.destination_distance.join(&board_bounding_box, 0);
            self.destination_distance
                .join(&board_bounding_box, ctrl.layer_count as i32 - 1);
            destination_ok = true;
        }

        if !destination_ok {
            self.failure_reason = Some(if any_inactive_dest {
                FailureReason::with_context(
                    FailureType::LayerRestrictionConflict,
                    format!("All destination items lie on inactive routing layers for net #{net}."),
                    FailureContext {
                        layer_index: (first_inactive_dest_layer >= 0)
                            .then_some(first_inactive_dest_layer),
                        ..net_context(net)
                    },
                )
            } else {
                FailureReason::with_context(
                    FailureType::NoValidDestinationItems,
                    "Destination set has no usable items on active layers; the maze has nothing to aim at.",
                    net_context(net),
                )
            });

            return false;
        }

        let mut start_rooms = Vec::new();

        for item in start_items.values() {
            if self.init_stop_requested() {
                return false;
            }

            let info = self.engine.item_info(item.id);
            info.start_info = true;
            info.destination_info = false;

            if is_connectable(item) {
                let tree = self.engine.tree(self.board);

                for i in 0..tree.tree_shape_count(self.board, item) {
                    if let Some(contained_shape) = trace_connection_shape(self.board, tree, item, i)
                    {
                        start_rooms.push((item.shape_layer(self.board, i), contained_shape));
                    }
                }
            }
        }

        let mut completed_start_rooms = Vec::new();

        if self.engine.maintain_database {
            let start_ids: Vec<i32> = start_items.values().map(|item| item.id).collect();
            completed_start_rooms.extend(self.engine.rooms_with_target_items(&start_ids));
        }

        if !start_rooms.is_empty() {
            self.engine.open_incomplete_rooms();
        }

        for (layer, contained_shape) in &start_rooms {
            if self.init_stop_requested() {
                return false;
            }

            completed_start_rooms.extend(self.engine.complete_room_input(
                self.board,
                None,
                *layer,
                contained_shape,
            ));
        }

        let mut start_ok = false;
        let mut start_doors_seen = 0;
        let mut width_rejected_start_doors = 0;

        for current_room in completed_start_rooms {
            let target_doors = self.engine.rooms[current_room].target_doors().to_vec();

            for current_door in target_doors {
                if self.init_stop_requested() {
                    return false;
                }

                if self.engine.is_destination_door(self.board, current_door)
                    || !self.engine.is_start_door(current_door)
                {
                    continue;
                }

                start_doors_seen += 1;
                let Some(safe_connection_shape) = self.width_safe_target_shape(current_door) else {
                    width_rejected_start_doors += 1;

                    continue;
                };
                let current_center = safe_connection_shape.centre_of_gravity();
                let new_element = MazeListElement {
                    sorting_value: self
                        .destination_distance
                        .calculate(current_center, self.room_layer(current_room)),
                    ..self.new_element(
                        ExpandableObject::TargetDoor(current_door),
                        0,
                        Some(current_room),
                        FloatLine::new(current_center, current_center),
                    )
                };
                self.add_element(new_element);
                start_ok = true;
            }
        }

        if !start_ok {
            self.failure_reason = Some(
                if start_doors_seen > 0 && width_rejected_start_doors == start_doors_seen {
                    FailureReason::with_context(
                        FailureType::TraceWidthTooWide,
                        format!(
                            "Configured trace width plus clearance is too wide for all {start_doors_seen} start-pin escape door(s) on net #{net}."
                        ),
                        FailureContext {
                            rejected_start_doors: Some(width_rejected_start_doors),
                            ..net_context(net)
                        },
                    )
                } else {
                    FailureReason::with_context(
                        FailureType::StartPinEscapeFailed,
                        format!(
                            "Start items have no accessible expansion doors; the start pin cannot escape into free space (ripupAllowed={}).",
                            ctrl.ripup_allowed
                        ),
                        FailureContext {
                            rejected_start_doors: (width_rejected_start_doors > 0)
                                .then_some(width_rejected_start_doors),
                            ..net_context(net)
                        },
                    )
                },
            );
        }

        start_ok
    }

    fn room_shape_is_thick(&self, obstacle_room: RoomId) -> bool {
        let room = &self.engine.rooms[obstacle_room];
        let layer = room.layer;
        let Some(item) = room
            .obstacle_item()
            .and_then(|(item_id, _)| self.board.item(item_id))
        else {
            return false;
        };
        let tree = self.tree();
        let obstacle_half_width = match &item.kind {
            ItemKind::PolylineTrace(trace) => f64::from(
                trace.half_width
                    + tree.clearance_compensation_value(
                        self.board,
                        item.clearance_class as i32,
                        layer,
                    ),
            ),
            ItemKind::Via(_) => usize::try_from(layer - item.first_layer(self.board))
                .ok()
                .and_then(|index| tree.tree_shape(self.board, item, index))
                .map_or(0.0, |shape| 0.5 * shape.max_width()),
            _ => 0.0,
        };

        obstacle_half_width >= f64::from(self.ctrl.compensated_trace_half_width[layer as usize])
    }

    fn shove_trace_room(&mut self, list_element: &MazeListElement, obstacle_room: RoomId) -> bool {
        let count = self.engine.maze_search_element_count(list_element.door);

        if list_element.section_no_of_door != 0 && list_element.section_no_of_door + 1 != count {
            return true;
        }

        let mut result = false;

        for (shove_to_the_left, excluded, side) in [
            (false, Adjustment::Right, Adjustment::Left),
            (true, Adjustment::Left, Adjustment::Right),
        ] {
            if list_element.adjustment == excluded {
                continue;
            }

            let (shoved, door_sections) =
                check_shove_trace_line(self, list_element, obstacle_room, shove_to_the_left);

            if shoved {
                result = true;
            }

            for section in door_sections {
                let adjustment = if self.engine.doors[section.door].dimension == 2 {
                    side
                } else {
                    Adjustment::None
                };
                self.expand_to_door_section(
                    ExpandableObject::Door(section.door),
                    section.section_index,
                    Some(section.section_line),
                    list_element,
                    0,
                    adjustment,
                );
            }
        }

        result
    }

    pub fn width_safe_target_shape(&self, target_door: TargetDoorId) -> Option<TileShape> {
        let door = &self.engine.target_doors[target_door];
        let room = &self.engine.rooms[door.room];
        let layer = room.layer;

        if layer < 0 || layer as usize >= self.ctrl.layer_count {
            return None;
        }

        let item = self.board.item(door.item_id)?;

        if !is_connectable(item) {
            return None;
        }

        let tree = self.tree();

        if door.tree_entry_no >= tree.tree_shape_count(self.board, item) {
            return None;
        }

        let target_shape = trace_connection_shape(self.board, tree, item, door.tree_entry_no)?;

        if target_shape.is_empty() {
            return None;
        }

        if item.is_pin() || item.is_via() {
            let connection_shape = target_shape.intersection(&room.shape);

            return (!connection_shape.is_empty()).then_some(connection_shape);
        }

        let shrink_offset = if room.is_obstacle() {
            self.ctrl.compensated_trace_half_width[layer as usize]
        } else {
            self.ctrl.trace_clearance_offset(layer)
        };
        let safe_room_shape = room.shape.offset(-f64::from(shrink_offset));

        if safe_room_shape.is_empty() {
            return None;
        }

        let safe_shape = target_shape.intersection(&safe_room_shape);

        (!safe_shape.is_empty()).then_some(safe_shape)
    }

    fn check_neck_down_at_dest_pin(&self, room: RoomId) -> f64 {
        let layer = self.room_layer(room);

        for &door in self.engine.rooms[room].target_doors() {
            let item_id = self.engine.target_doors[door].item_id;

            if let Some(half_width) = pin_neckdown_half_width(self.board, item_id, layer) {
                return f64::from(half_width);
            }
        }

        0.0
    }
}

pub(super) fn pin_neckdown_half_width(board: &BasicBoard, item_id: i32, layer: i32) -> Option<i32> {
    let item = board.item(item_id)?;

    match &item.kind {
        ItemKind::Pin(pin) => Some(pin.trace_neckdown_half_width(item, board, layer)),
        _ => None,
    }
}

fn reduce_trace_shape_at_tie_pin(
    board: &mut BasicBoard,
    tree_index: usize,
    tie_pin: i32,
    trace: i32,
) {
    let (Some(pin), Some(trace_item)) = (board.item(tie_pin).cloned(), board.item(trace).cloned())
    else {
        return;
    };
    let Some(polyline_trace) = trace_item.trace() else {
        return;
    };
    let tree = &board.search_tree_manager.trees()[tree_index];
    let layer = polyline_trace.layer;
    let first_layer = pin.first_layer(board);

    if layer < first_layer || layer > pin.last_layer(board) {
        return;
    }

    let Some(pin_shape) = tree.tree_shape(board, &pin, (layer - first_layer) as usize) else {
        return;
    };
    let Some(pin_center) = pin.drill_center_point(board) else {
        return;
    };
    let polyline = &polyline_trace.polyline;
    let corner_count = polyline.corner_count();
    let (trace_shape_no, compare_corner) = if polyline.first_corner() == pin_center {
        (0, polyline.corner_approx(1))
    } else if polyline.last_corner() == pin_center {
        (corner_count - 2, polyline.corner_approx(corner_count - 2))
    } else {
        return;
    };
    let Some(trace_shape) = tree.tree_shape(board, &trace_item, trace_shape_no) else {
        return;
    };

    if trace_shape.intersection(&pin_shape).dimension() < 2 {
        return;
    }

    let mut new_trace_shape: Option<TileShape> = None;

    for piece in trace_shape.cutout(&pin_shape) {
        if piece.dimension() == 2
            && (new_trace_shape.is_none() || piece.contains_float(compare_corner))
        {
            new_trace_shape = Some(piece);
        }
    }

    board.search_tree_manager.trees_mut()[tree_index].change_item_shape(
        trace,
        trace_shape_no,
        new_trace_shape.unwrap_or(TileShape::Simplex(Simplex::empty())),
    );
}
