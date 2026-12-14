// ported from: autoroute/maze/MazeRipupResolver.java

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_board::structure::FixedState;
use oxitrace_geometry::{FloatPoint, Line, Polyline, PolylineShapeOps};

use super::autoroute_engine::TRACE_WIDTH_TOLERANCE;
use super::maze_list_element::MazeListElement;
use super::maze_search_element::Adjustment;
use super::maze_search_engine::{ALREADY_RIPPED_COSTS, MazeSearchEngine};
use crate::congestion::RIPUP_WEIGHT;
use crate::expansion::ExpandableObject;
use crate::path::connection::Connection;

const FANOUT_COST_CONSTANT: f64 = 20000.0;

pub fn calc_fanout_via_ripup_cost_factor(board: &BasicBoard, trace_item: &Item) -> f64 {
    let Some(trace) = trace_item.trace() else {
        return 1.0;
    };

    for end_contacts in [
        trace_item.trace_start_contacts(board),
        trace_item.trace_end_contacts(board),
    ] {
        if end_contacts.len() != 1 {
            continue;
        }

        let Some(contact) = end_contacts.values().next() else {
            continue;
        };
        let protect_fanout_via = match &contact.kind {
            ItemKind::Pin(_) => contact.first_layer(board) == contact.last_layer(board),
            ItemKind::PolylineTrace(contact_trace) => {
                contact.fixed_state == FixedState::ShoveFixed && contact_trace.corner_count() == 2
            }
            _ => false,
        };

        if protect_fanout_via {
            let mut factor = f64::from(trace.half_width) / trace.polyline.length_approx();
            factor *= factor;
            factor *= FANOUT_COST_CONSTANT;

            return factor.max(1.0);
        }
    }

    1.0
}

impl MazeSearchEngine<'_> {
    pub(super) fn check_ripup(
        &mut self,
        list_element: &MazeListElement,
        obstacle_id: i32,
        door_is_small: bool,
    ) -> i32 {
        let ctrl = self.ctrl;
        let Some(obstacle_item) = self.board.item(obstacle_id).cloned() else {
            return -1;
        };

        if !obstacle_item.is_routable() {
            return -1;
        }

        if obstacle_item
            .net_numbers
            .iter()
            .any(|net| ctrl.nets_not_to_rip.contains(net))
        {
            return -1;
        }

        if door_is_small && !self.enter_through_small_door(list_element, obstacle_id) {
            return -1;
        }

        let previous_item = list_element
            .next_room
            .and_then(|room| self.engine.expandable_other_room(list_element.door, room))
            .and_then(|room| self.engine.rooms[room].obstacle_item())
            .map(|(item_id, _)| item_id);

        if list_element.adjustment != Adjustment::None {
            if let Some(previous_id) = previous_item
                && previous_id != obstacle_id
                && self
                    .board
                    .item(previous_id)
                    .is_some_and(|previous| previous.shares_net(&obstacle_item))
            {
                return -1;
            }
        } else if previous_item == Some(obstacle_id) {
            return ALREADY_RIPPED_COSTS;
        }

        let mut fanout_via_cost_factor = 1.0;
        let mut cost_factor = 1.0;
        let preserve_fanout_protection = !ctrl.remove_unconnected_vias
            && ctrl.ripup_costs <= ctrl.settings.start_ripup_costs.wrapping_mul(2);

        match &obstacle_item.kind {
            ItemKind::PolylineTrace(trace) => {
                cost_factor = f64::from(trace.half_width);

                if preserve_fanout_protection {
                    fanout_via_cost_factor =
                        calc_fanout_via_ripup_cost_factor(self.board, &obstacle_item);
                }
            }
            ItemKind::Via(_) => {
                let mut look_if_fanout_via = preserve_fanout_protection;
                let mut contact_count = 0;

                for contact in obstacle_item.normal_contacts(self.board).values() {
                    let Some(contact_trace) = contact.trace() else {
                        return -1;
                    };

                    if contact.is_user_fixed() {
                        return -1;
                    }

                    contact_count += 1;
                    cost_factor = f64::max(cost_factor, f64::from(contact_trace.half_width));

                    if look_if_fanout_via && !ctrl.is_fanout {
                        let current = calc_fanout_via_ripup_cost_factor(self.board, contact);

                        if current > 1.0 {
                            fanout_via_cost_factor = current;
                            look_if_fanout_via = false;
                        }
                    }
                }

                if fanout_via_cost_factor <= 1.0 {
                    cost_factor *= 0.5 * f64::from((contact_count - 1).max(0));
                }
            }
            _ => {}
        }

        let mut ripup_cost = f64::from(ctrl.ripup_costs) * cost_factor;
        let mut detour = 1.0;

        if fanout_via_cost_factor <= 1.0
            && !ctrl.is_fanout
            && let Some(connection) = Connection::get(self.board, self.engine, obstacle_id)
        {
            detour = connection.detour();
        }

        if ctrl.ripup_pass_no >= 4 && ctrl.ripup_pass_no % 3 != 0 {
            let random_number = self.random_generator.next_double();
            detour *= 0.5 + random_number * random_number;
        }

        ripup_cost /= detour;
        ripup_cost *= fanout_via_cost_factor;

        if let Some(congestion) = &ctrl.congestion {
            let b = obstacle_item.bounding_box(self.board);
            let center = FloatPoint::new(
                (f64::from(b.ll.x) + f64::from(b.ur.x)) / 2.0,
                (f64::from(b.ll.y) + f64::from(b.ur.y)) / 2.0,
            );
            let layer = obstacle_item.first_layer(self.board);
            ripup_cost *= 1.0 + RIPUP_WEIGHT * congestion.at(layer, center);
        }

        (ripup_cost as i32).clamp(1, i32::MAX / 100)
    }

    pub(super) fn check_leaving_ripped_item(&self, list_element: &MazeListElement) -> bool {
        let (ExpandableObject::Door(door), Some(next_room)) =
            (list_element.door, list_element.next_room)
        else {
            return false;
        };
        let Some((item_id, _)) = self
            .engine
            .complete_other_room(door, next_room)
            .and_then(|room| self.engine.rooms[room].obstacle_item())
        else {
            return false;
        };

        if !self
            .board
            .item(item_id)
            .is_some_and(|item| item.is_routable())
        {
            return false;
        }

        self.enter_through_small_door(list_element, item_id)
    }

    fn contacts_include(&self, item: &Item, id: i32) -> bool {
        if !matches!(item.kind, ItemKind::ConductionArea(_)) {
            return item
                .normal_contacts(self.board)
                .values()
                .any(|c| c.id == id);
        }

        self.area_contacts
            .borrow_mut()
            .entry(item.id)
            .or_insert_with(|| {
                item.normal_contacts(self.board)
                    .values()
                    .map(|c| c.id)
                    .collect()
            })
            .contains(&id)
    }

    fn enter_through_small_door(&self, list_element: &MazeListElement, ignore_id: i32) -> bool {
        let Some(next_room) = list_element.next_room else {
            return false;
        };

        if self.engine.expandable_dimension(list_element.door) != 1 {
            return false;
        }

        let door_shape = self.engine.expandable_shape(list_element.door);
        let mut door_line = None;
        let mut prev_corner = door_shape.corner_approx(0);

        for i in 1..door_shape.border_line_count() {
            let next_corner = door_shape.corner_approx(i);

            if next_corner.distance_square(prev_corner) > 1.0 {
                door_line = Some(door_shape.border_line(i - 1));

                break;
            }

            prev_corner = next_corner;
        }

        let Some(door_line) = door_line else {
            return false;
        };
        let door_center = door_shape.centre_of_gravity().round().point();
        let current_layer = self.room_layer(next_room);
        let check_radius =
            self.ctrl.compensated_trace_half_width[current_layer as usize] + TRACE_WIDTH_TOLERANCE;
        let Ok(middle_line) =
            Line::with_direction(&door_center, &door_line.direction().turn_45_degree(2))
        else {
            return false;
        };
        let check_polyline = Polyline::from_lines(vec![
            door_line.translate(f64::from(check_radius)),
            middle_line,
            door_line.translate(-f64::from(check_radius)),
        ]);
        let Some(check_shape) = check_polyline.offset_shape(check_radius, 0) else {
            return false;
        };
        let Some(ignore_item) = self.board.item(ignore_id) else {
            return false;
        };
        let entries = self.tree().overlapping_tree_entries(
            self.board,
            &check_shape,
            current_layer,
            &[self.ctrl.net_number],
        );

        for entry in entries {
            let current_item = &entry.item;

            if current_item.id == ignore_id {
                continue;
            }

            if !current_item.shares_net(ignore_item) {
                return false;
            }

            if !self.contacts_include(current_item, ignore_id) {
                return false;
            }
        }

        true
    }
}
