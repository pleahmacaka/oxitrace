// ported from: autoroute/path/Connection.java

use std::sync::Arc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemSet, insert_into};
use oxitrace_geometry::Point;

use crate::maze::AutorouteEngine;

const DETOUR_ADD: f64 = 100.0;
const DETOUR_ITEM_COST: f64 = 0.1;

#[derive(Clone, Debug)]
pub struct Connection {
    pub start_point: Option<Point>,
    pub start_layer: i32,
    pub end_point: Option<Point>,
    pub end_layer: i32,
    pub item_list: ItemSet,
}

fn has_interior_contacts(board: &BasicBoard, item: &Item) -> bool {
    item.trace().is_some() && item.trace_has_interior_contacts(board)
}

impl Connection {
    pub fn get(
        board: &BasicBoard,
        engine: &mut AutorouteEngine,
        item_id: i32,
    ) -> Option<Arc<Connection>> {
        let item = board.item(item_id)?.clone();

        if !item.is_routable() || has_interior_contacts(board, &item) {
            return None;
        }

        if let Some(connection) = &engine.item_info(item_id).precalculated_connection {
            return Some(connection.clone());
        }

        let mut connection_items = ItemSet::new();
        insert_into(&mut connection_items, &item);
        let mut start_point: Option<Point> = None;
        let mut start_layer = 0;
        let mut end_point = None;
        let mut end_layer = 0;

        for contact in item.normal_contacts(board).into_values() {
            let Some(mut prev_contact_point) = item.normal_contact_point(&contact, board) else {
                continue;
            };
            let mut prev_contact_layer = item.first_common_layer(&contact, board);
            let mut fork_found = item.trace().is_some()
                && item
                    .trace_normal_contacts_at(board, &prev_contact_point, false)
                    .len()
                    != 1;
            let mut current_item = contact;
            let mut ring_item = current_item.id;
            let mut ring_point = prev_contact_point.clone();
            let mut ring_layer = prev_contact_layer;
            let mut ring_steps: i64 = 0;
            let mut ring_mark: i64 = 1;

            loop {
                ring_steps += 1;

                if ring_steps > 1
                    && current_item.id == ring_item
                    && prev_contact_layer == ring_layer
                    && prev_contact_point == ring_point
                {
                    break;
                }

                if ring_steps == ring_mark {
                    ring_item = current_item.id;
                    ring_point = prev_contact_point.clone();
                    ring_layer = prev_contact_layer;
                    ring_mark = ring_mark.wrapping_mul(2);
                }

                if !current_item.is_routable()
                    || fork_found
                    || has_interior_contacts(board, &current_item)
                {
                    match &start_point {
                        None => {
                            start_point = Some(prev_contact_point.clone());
                            start_layer = prev_contact_layer;
                        }
                        Some(start) if *start != prev_contact_point => {
                            end_point = Some(prev_contact_point.clone());
                            end_layer = prev_contact_layer;
                        }
                        Some(_) => {}
                    }

                    break;
                }

                insert_into(&mut connection_items, &current_item);
                let mut next: Option<(Point, i32, Arc<Item>)> = None;

                for tmp_contact in current_item.normal_contacts(board).into_values() {
                    let tmp_contact_layer = current_item.first_common_layer(&tmp_contact, board);

                    if tmp_contact_layer < 0 {
                        continue;
                    }

                    let Some(tmp_contact_point) =
                        current_item.normal_contact_point(&tmp_contact, board)
                    else {
                        fork_found = true;

                        break;
                    };

                    if prev_contact_layer != tmp_contact_layer
                        || prev_contact_point != tmp_contact_point
                    {
                        if next.is_some() {
                            fork_found = true;

                            break;
                        }

                        next = Some((tmp_contact_point, tmp_contact_layer, tmp_contact));
                    }
                }

                let Some((next_point, next_layer, next_contact)) = next else {
                    break;
                };
                current_item = next_contact;
                prev_contact_point = next_point;
                prev_contact_layer = next_layer;
            }
        }

        let result = Arc::new(Connection {
            start_point,
            start_layer,
            end_point,
            end_layer,
            item_list: connection_items,
        });

        for current in result.item_list.values() {
            engine.item_info(current.id).precalculated_connection = Some(result.clone());
        }

        Some(result)
    }

    pub fn trace_length(&self) -> f64 {
        self.item_list
            .values()
            .filter_map(|item| item.trace())
            .fold(0.0, |sum, trace| sum + trace.polyline.length_approx())
    }

    pub fn detour(&self) -> f64 {
        let (Some(start), Some(end)) = (&self.start_point, &self.end_point) else {
            return f64::from(i32::MAX);
        };
        let min_trace_length = start.to_float().distance(end.to_float());

        (self.trace_length() + DETOUR_ADD) / (min_trace_length + DETOUR_ADD)
            + DETOUR_ITEM_COST * (self.item_list.len() as f64 - 1.0)
    }
}
