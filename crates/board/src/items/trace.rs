// ported from: board/model/items/Trace.java

use oxitrace_geometry::{Point, TileShape};

use super::{Item, ItemKind, ItemSet, insert_into};
use crate::facade::BasicBoard;
use crate::trace::PolylineTrace;

impl Item {
    fn expect_trace(&self) -> &PolylineTrace {
        self.trace().expect("trace item")
    }

    pub fn trace_start_contacts(&self, board: &BasicBoard) -> ItemSet {
        let trace = self.expect_trace();

        self.trace_normal_contacts_at(board, &trace.first_corner(), false)
    }

    pub fn trace_end_contacts(&self, board: &BasicBoard) -> ItemSet {
        let trace = self.expect_trace();

        self.trace_normal_contacts_at(board, &trace.last_corner(), false)
    }

    pub fn trace_normal_contacts_at(
        &self,
        board: &BasicBoard,
        point: &Point,
        ignore_net: bool,
    ) -> ItemSet {
        let trace = self.expect_trace();
        let mut result = ItemSet::new();

        if *point != trace.first_corner() && *point != trace.last_corner() {
            return result;
        }

        let search_shape = TileShape::Box(TileShape::from_point(point));

        for current in board
            .overlapping_objects(&search_shape, trace.layer)
            .values()
        {
            if current.id == self.id
                || !current.shares_layer(self, board)
                || !(ignore_net || current.shares_net(self))
            {
                continue;
            }

            let contact = match &current.kind {
                ItemKind::PolylineTrace(t) => t.is_connection_point(point),
                ItemKind::Pin(_) | ItemKind::Via(_) => {
                    Some(point) == current.drill_center_point(board).as_ref()
                }
                ItemKind::ConductionArea(c) => c
                    .area
                    .area(current, board)
                    .is_some_and(|a| a.contains(point)),
                _ => false,
            };

            if contact {
                insert_into(&mut result, current);
            }
        }

        result
    }

    pub(crate) fn trace_normal_contacts(&self, board: &BasicBoard) -> ItemSet {
        let trace = self.expect_trace();
        let mut result = self.trace_normal_contacts_at(board, &trace.first_corner(), false);
        result.extend(self.trace_normal_contacts_at(board, &trace.last_corner(), false));

        let contact_bounds = TileShape::Octagon(
            trace
                .polyline
                .bounding_octagon_between(0, trace.corner_count() - 1)
                .offset(f64::from(trace.half_width)),
        );

        for current in board
            .overlapping_objects(&contact_bounds, trace.layer)
            .values()
        {
            if current.id == self.id
                || !current.shares_net(self)
                || !current.shares_layer(self, board)
            {
                continue;
            }

            let contact = match &current.kind {
                ItemKind::PolylineTrace(t) => {
                    trace.centre_line_contains(&t.first_corner())
                        || trace.centre_line_contains(&t.last_corner())
                }
                ItemKind::Pin(_) | ItemKind::Via(_) => current
                    .drill_center_point(board)
                    .is_some_and(|c| trace.centre_line_contains(&c)),
                _ => false,
            };

            if contact {
                insert_into(&mut result, current);
            }
        }

        result
    }

    pub(crate) fn trace_contact_point_with_trace(&self, other: &Item) -> Option<Point> {
        let this = self.expect_trace();
        let other = other.expect_trace();

        if this.layer != other.layer {
            return None;
        }

        let p1 = this.first_corner();
        let p2 = this.last_corner();
        let op1 = other.first_corner();
        let op2 = other.last_corner();
        let candidates = [
            (other.is_connection_point(&p1), p1),
            (other.is_connection_point(&p2), p2),
            (this.is_connection_point(&op1), op1),
            (this.is_connection_point(&op2), op2),
        ];
        let mut unique_point: Option<Point> = None;
        let mut count = 0;

        for (index, (found, point)) in candidates.into_iter().enumerate() {
            if !found {
                continue;
            }

            if index == 0 || unique_point.as_ref() != Some(&point) {
                unique_point = Some(point);
                count += 1;
            }
        }

        if count == 1 { unique_point } else { None }
    }

    fn trace_is_interior_point(&self, point: Option<&Point>) -> bool {
        let trace = self.expect_trace();

        point.is_some_and(|p| {
            *p != trace.first_corner() && *p != trace.last_corner() && trace.contains(p)
        })
    }

    pub fn trace_has_interior_contacts(&self, board: &BasicBoard) -> bool {
        for contact in self.normal_contacts(board).values() {
            let interior = match &contact.kind {
                ItemKind::PolylineTrace(t) => {
                    self.trace_is_interior_point(Some(&t.first_corner()))
                        || self.trace_is_interior_point(Some(&t.last_corner()))
                }
                ItemKind::Pin(_) | ItemKind::Via(_) => {
                    self.trace_is_interior_point(contact.drill_center_point(board).as_ref())
                }
                _ => false,
            };

            if interior {
                return true;
            }
        }

        false
    }

    pub fn trace_is_overlap(&self, board: &BasicBoard) -> bool {
        let start_contacts = self.trace_start_contacts(board);

        self.trace_end_contacts(board).values().any(|contact| {
            start_contacts.contains_key(&contact.key())
                && !matches!(&contact.kind, ItemKind::ConductionArea(c) if !c.joins_ends_of())
        })
    }

    pub fn trace_is_cycle(&self, board: &BasicBoard) -> bool {
        if self.trace_is_overlap(board) {
            return true;
        }

        let start_contacts = self.trace_start_contacts(board);
        let mut visited_items = start_contacts.clone();
        let ignore_areas = self.ignore_cycles_with_areas(board);

        start_contacts.values().any(|contact| {
            contact.is_cycle_recu(board, &mut visited_items, self.id, self.id, ignore_areas)
        })
    }

    pub(crate) fn ignore_cycles_with_areas(&self, board: &BasicBoard) -> bool {
        let Some(&net_number) = self.net_numbers.first() else {
            return false;
        };

        board.rules.nets.get(net_number).is_some_and(|net| {
            board
                .rules
                .net_classes
                .get(net.net_class())
                .ignore_cycles_with_areas()
        })
    }
}
