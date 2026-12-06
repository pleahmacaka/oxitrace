// ported from: board/trace/PolylineTrace.java

use std::sync::Arc;

use oxitrace_geometry::{
    Direction, Line, Point, Polyline, PolylineShapeOps, Shape, Signum, TileShape,
};

use crate::facade::BasicBoard;
use crate::items::{Item, ItemKind, nearest_exit};
use crate::structure::{AngleRestriction, FixedState};

fn end_contacts(board: &BasicBoard, item: &Item, at_start: bool) -> Vec<Arc<Item>> {
    let contacts = if at_start {
        item.trace_start_contacts(board)
    } else {
        item.trace_end_contacts(board)
    };

    contacts.into_values().collect()
}

fn first_pin(contacts: &[Arc<Item>]) -> Option<&Arc<Item>> {
    contacts.iter().find(|c| c.is_pin())
}

fn pin_of(item: &Item) -> &crate::items::Pin {
    match &item.kind {
        ItemKind::Pin(pin) => pin,
        _ => unreachable!("pin item"),
    }
}

impl BasicBoard {
    pub fn check_connection_to_pin(&self, id: i32, at_start: bool) -> bool {
        let Some(item) = self.item(id) else {
            return true;
        };
        let Some(trace) = item.trace() else {
            return true;
        };

        if trace.corner_count() < 2 {
            return true;
        }

        let contacts = end_contacts(self, item, at_start);
        let Some(contact_pin) = first_pin(&contacts) else {
            return true;
        };
        let restrictions =
            pin_of(contact_pin).trace_exit_restrictions(contact_pin, self, trace.layer);

        if restrictions.is_empty() {
            return true;
        }

        let (end_corner, prev_end_corner) = if at_start {
            (trace.first_corner(), trace.polyline.corner(1))
        } else {
            (
                trace.last_corner(),
                trace.polyline.corner(trace.polyline.corner_count() - 2),
            )
        };
        let Some(trace_end_direction) = Direction::between(&end_corner, &prev_end_corner) else {
            return true;
        };
        let Some(matching) = restrictions
            .iter()
            .find(|r| r.direction == trace_end_direction)
        else {
            return false;
        };
        let edge_to_turn_dist = self.rules.pin_edge_to_turn_dist();

        if edge_to_turn_dist < 0.0 {
            return false;
        }

        let end_line_length = end_corner.to_float().distance(prev_end_corner.to_float());
        let current_clearance = f64::from(self.clearance_value(
            item.clearance_class as i32,
            contact_pin.clearance_class as i32,
            trace.layer,
        ));
        let add_width = edge_to_turn_dist.max(current_clearance + 1.0);
        let preserve_length = matching.min_length + f64::from(trace.half_width) + add_width;

        preserve_length <= end_line_length
    }

    pub fn correct_connection_to_pin(
        &mut self,
        id: i32,
        at_start: bool,
        angle_restriction: AngleRestriction,
    ) -> bool {
        if self.check_connection_to_pin(id, at_start) {
            return false;
        }

        let Some(item) = self.item(id).cloned() else {
            return false;
        };
        let trace = item.trace().expect("trace item");
        let trace_polyline = if at_start {
            trace.polyline.clone()
        } else {
            trace.polyline.reverse()
        };
        let contacts = end_contacts(self, &item, at_start);
        let Some(contact_pin) = first_pin(&contacts).cloned() else {
            return false;
        };
        let pin = pin_of(&contact_pin);
        let restrictions = pin.trace_exit_restrictions(&contact_pin, self, trace.layer);

        if restrictions.is_empty() {
            return false;
        }

        let index = (trace.layer - contact_pin.first_layer(self)).max(0) as usize;
        let Some(Shape::Tile(pin_shape)) = contact_pin.drill_shape(self, index) else {
            return false;
        };
        let edge_to_turn_dist = self.rules.pin_edge_to_turn_dist();

        if edge_to_turn_dist < 0.0 {
            return false;
        }

        let current_clearance = f64::from(self.clearance_value(
            item.clearance_class as i32,
            contact_pin.clearance_class as i32,
            trace.layer,
        ));
        let add_width = edge_to_turn_dist.max(current_clearance + 1.0);
        let mut offset_pin_shape = pin_shape.offset(f64::from(trace.half_width) + add_width);

        if angle_restriction == AngleRestriction::NinetyDegree || offset_pin_shape.is_int_box() {
            offset_pin_shape = TileShape::Box(offset_pin_shape.bounding_box());
        } else if angle_restriction == AngleRestriction::FortyfiveDegree
            && let Some(octagon) = offset_pin_shape.bounding_octagon()
        {
            offset_pin_shape = TileShape::Octagon(octagon);
        }

        let Some(pin_center) = pin.center(&contact_pin, self).map(Point::Int) else {
            return false;
        };
        let Some(nearest) = nearest_exit(
            &offset_pin_shape,
            &trace_polyline,
            &restrictions,
            &pin_center,
        ) else {
            return false;
        };
        let corner_count = offset_pin_shape.border_line_count();
        let entry_side = nearest.latest_entry.1;
        let clock_wise_side_diff =
            (nearest.border_line_no + corner_count - entry_side) % corner_count;
        let counter_clock_wise_side_diff =
            (entry_side + corner_count - nearest.border_line_no) % corner_count;
        let mut current_border_line_no = nearest.border_line_no;
        let mut current_lines = vec![nearest.ray];

        if counter_clock_wise_side_diff <= clock_wise_side_diff {
            for _ in 0..=counter_clock_wise_side_diff {
                current_lines.push(offset_pin_shape.border_line(current_border_line_no));
                current_border_line_no = (current_border_line_no + 1) % corner_count;
            }
        } else {
            for _ in 0..=clock_wise_side_diff {
                current_lines.push(offset_pin_shape.border_line(current_border_line_no));
                current_border_line_no = (current_border_line_no + corner_count - 1) % corner_count;
            }
        }

        let last_border_line = current_lines[current_lines.len() - 1];
        current_lines.push(trace_polyline.lines[nearest.latest_entry.0]);
        let border_polyline = Polyline::from_lines(current_lines);

        if !self.check_polyline_trace(
            &border_polyline,
            trace.layer,
            trace.half_width,
            &item.net_numbers,
            item.clearance_class,
        ) {
            return false;
        }

        let mut cut_lines = vec![last_border_line];
        cut_lines.extend_from_slice(&trace_polyline.lines[nearest.latest_entry.0..]);
        let cut_polyline = Polyline::from_lines(cut_lines);
        let mut changed_polyline = if cut_polyline.first_corner() == cut_polyline.last_corner() {
            border_polyline
        } else {
            border_polyline.combine(Some(&cut_polyline))
        };

        if !at_start {
            changed_polyline = changed_polyline.reverse();
        }

        self.change_trace(id, changed_polyline);

        let Ok(exit_line) = Line::with_direction(&pin_center, &nearest.direction.turn_45_degree(2))
        else {
            return true;
        };
        let exit_line_segment = Polyline::from_lines(vec![
            exit_line,
            nearest.ray,
            offset_pin_shape.border_line(nearest.border_line_no),
        ]);

        self.insert_trace(
            exit_line_segment,
            trace.layer,
            trace.half_width,
            &item.net_numbers,
            item.clearance_class,
            FixedState::ShoveFixed,
        );

        true
    }

    pub fn swap_connection_to_pin(&mut self, id: i32, at_start: bool) -> bool {
        let Some(item) = self.item(id).cloned() else {
            return false;
        };
        let trace = item.trace().expect("trace item");
        let trace_polyline = if at_start {
            trace.polyline.clone()
        } else {
            trace.polyline.reverse()
        };
        let contacts = end_contacts(self, &item, at_start);

        if contacts.len() != 1 {
            return false;
        }

        let contact = &contacts[0];
        let Some(contact_trace) = contact.trace() else {
            return false;
        };

        if contact.fixed_state != FixedState::ShoveFixed {
            return false;
        }

        let contact_polyline = &contact_trace.polyline;

        if contact_polyline.last_corner() != trace_polyline.first_corner() {
            return false;
        }

        let contact_last_line = contact_polyline.lines[contact_polyline.lines.len() - 2];
        let mut check_swap = contact_last_line
            .direction()
            .projection(&trace_polyline.lines[1].direction())
            == Signum::Negative;

        if !check_swap {
            let half_width = f64::from(trace.half_width);

            if trace_polyline.lines.len() > 3
                && trace_polyline
                    .corner_approx(0)
                    .distance_square(trace_polyline.corner_approx(1))
                    <= half_width * half_width
            {
                check_swap = contact_last_line
                    .direction()
                    .projection(&trace_polyline.lines[2].direction())
                    == Signum::Negative;
            }
        }

        if !check_swap {
            return false;
        }

        let contact_start_contacts = end_contacts(self, contact, true);
        let Some(contact_pin) = first_pin(&contact_start_contacts) else {
            return false;
        };
        let combined_polyline = contact_polyline.combine(Some(&trace_polyline));
        let Some(nearest_direction) = pin_of(contact_pin).nearest_exit_restriction_direction(
            contact_pin,
            self,
            &combined_polyline,
            trace.half_width,
            trace.layer,
        ) else {
            return false;
        };

        if nearest_direction == contact_polyline.lines[1].direction() {
            return false;
        }

        self.set_fixed_state(contact.id, item.fixed_state);
        self.combine_trace(id);

        true
    }
}
