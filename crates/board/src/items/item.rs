// ported from: board/model/items/Item.java

use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::sync::Arc;

use oxitrace_geometry::{IntBox, Point};

use super::{ComponentOutline, ConductionArea, ObstacleArea, Pin, Via};
use crate::datastructures::Storable;
use crate::facade::BasicBoard;
use crate::rules::Nets;
use crate::structure::{BoardOutline, FixedState};
use crate::trace::PolylineTrace;

pub type ItemKey = Reverse<i32>;

pub type ItemSet = BTreeMap<ItemKey, Arc<Item>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StopConnectionOption {
    None,
    FanoutVia,
    Via,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub id: i32,
    pub net_numbers: Vec<i32>,
    pub clearance_class: usize,
    pub fixed_state: FixedState,
    pub component_id: i32,
    pub kind: ItemKind,
}

#[derive(Clone, Debug)]
pub enum ItemKind {
    Pin(Pin),
    Via(Via),
    PolylineTrace(PolylineTrace),
    ObstacleArea(ObstacleArea),
    ViaObstacleArea(ObstacleArea),
    WireObstacleArea(ObstacleArea),
    ComponentObstacleArea(ObstacleArea),
    ConductionArea(ConductionArea),
    ComponentOutline(ComponentOutline),
    BoardOutline(BoardOutline),
}

impl Storable for Arc<Item> {
    type Key = ItemKey;

    fn key(&self) -> ItemKey {
        Reverse(self.id)
    }

    fn lookup_index(key: &ItemKey) -> Option<i32> {
        Some(key.0)
    }
}

pub fn insert_into(set: &mut ItemSet, item: &Arc<Item>) {
    set.insert(item.key(), Arc::clone(item));
}

impl Item {
    pub fn key(&self) -> ItemKey {
        Reverse(self.id)
    }

    pub fn clear_derived_data(&mut self) {
        match &mut self.kind {
            ItemKind::Pin(p) => p.clear_derived_data(),
            ItemKind::Via(v) => v.clear_derived_data(),
            ItemKind::ObstacleArea(a)
            | ItemKind::ViaObstacleArea(a)
            | ItemKind::WireObstacleArea(a)
            | ItemKind::ComponentObstacleArea(a) => a.clear_derived_data(),
            ItemKind::ConductionArea(c) => c.area.clear_derived_data(),
            ItemKind::PolylineTrace(_)
            | ItemKind::ComponentOutline(_)
            | ItemKind::BoardOutline(_) => {}
        }
    }

    pub fn class_name(&self) -> &'static str {
        match &self.kind {
            ItemKind::Pin(_) => "Pin",
            ItemKind::Via(_) => "Via",
            ItemKind::PolylineTrace(_) => "PolylineTrace",
            ItemKind::ObstacleArea(_) => "ObstacleArea",
            ItemKind::ViaObstacleArea(_) => "ViaObstacleArea",
            ItemKind::WireObstacleArea(_) => "WireObstacleArea",
            ItemKind::ComponentObstacleArea(_) => "ComponentObstacleArea",
            ItemKind::ConductionArea(_) => "ConductionArea",
            ItemKind::ComponentOutline(_) => "ComponentOutline",
            ItemKind::BoardOutline(_) => "BoardOutline",
        }
    }

    pub fn trace(&self) -> Option<&PolylineTrace> {
        match &self.kind {
            ItemKind::PolylineTrace(t) => Some(t),
            _ => None,
        }
    }

    pub fn trace_mut(&mut self) -> Option<&mut PolylineTrace> {
        match &mut self.kind {
            ItemKind::PolylineTrace(t) => Some(t),
            _ => None,
        }
    }

    pub fn obstacle_area(&self) -> Option<&ObstacleArea> {
        match &self.kind {
            ItemKind::ObstacleArea(a)
            | ItemKind::ViaObstacleArea(a)
            | ItemKind::WireObstacleArea(a)
            | ItemKind::ComponentObstacleArea(a) => Some(a),
            ItemKind::ConductionArea(c) => Some(&c.area),
            _ => None,
        }
    }

    pub fn board_outline(&self) -> Option<&BoardOutline> {
        match &self.kind {
            ItemKind::BoardOutline(o) => Some(o),
            _ => None,
        }
    }

    pub fn is_pin(&self) -> bool {
        matches!(self.kind, ItemKind::Pin(_))
    }

    pub fn is_via(&self) -> bool {
        matches!(self.kind, ItemKind::Via(_))
    }

    pub fn is_drill_item(&self) -> bool {
        self.is_pin() || self.is_via()
    }

    pub fn is_conduction_area(&self) -> bool {
        matches!(self.kind, ItemKind::ConductionArea(_))
    }

    pub fn contains_net(&self, net_number: i32) -> bool {
        net_number > 0 && self.net_numbers.contains(&net_number)
    }

    pub fn is_obstacle_for_net(&self, net_number: i32) -> bool {
        !self.contains_net(net_number)
    }

    pub fn is_trace_obstacle(&self, net_number: i32) -> bool {
        match &self.kind {
            ItemKind::ComponentObstacleArea(_) | ItemKind::ViaObstacleArea(_) => false,
            ItemKind::ConductionArea(c) => c.is_obstacle && !self.contains_net(net_number),
            ItemKind::BoardOutline(outline) => outline.is_trace_obstacle(net_number),
            _ => !self.contains_net(net_number),
        }
    }

    pub fn is_trace_obstacle_at(
        &self,
        board: &BasicBoard,
        net_number: i32,
        shape_index: usize,
    ) -> bool {
        match &self.kind {
            ItemKind::BoardOutline(outline) => {
                self.is_trace_obstacle(net_number)
                    && !outline.exempts_piece(self, board, shape_index, net_number)
            }
            _ => self.is_trace_obstacle(net_number),
        }
    }

    pub fn shares_net(&self, other: &Item) -> bool {
        self.shares_net_no(&other.net_numbers)
    }

    pub fn shares_net_no(&self, net_numbers: &[i32]) -> bool {
        self.net_numbers.iter().any(|n| net_numbers.contains(n))
    }

    pub fn nets_normal(&self) -> bool {
        self.net_numbers
            .iter()
            .all(|&n| Nets::is_normal_net_number(n))
    }

    pub fn nets_equal(&self, net_numbers: &[i32]) -> bool {
        self.net_numbers.len() == net_numbers.len()
            && net_numbers.iter().all(|&n| self.contains_net(n))
    }

    pub fn net_count(&self) -> usize {
        self.net_numbers.len()
    }

    pub fn is_user_fixed(&self) -> bool {
        self.fixed_state >= FixedState::UserFixed
    }

    pub fn is_shove_fixed(&self) -> bool {
        self.fixed_state >= FixedState::ShoveFixed
    }

    pub fn is_routable(&self) -> bool {
        match self.kind {
            ItemKind::PolylineTrace(_) | ItemKind::Via(_) => {
                !self.is_user_fixed() && self.net_count() > 0
            }
            _ => false,
        }
    }

    pub fn is_deletion_forbidden(&self, board: &BasicBoard) -> bool {
        if self.component_id > 0 || self.is_user_fixed() {
            return true;
        }

        match &self.kind {
            ItemKind::ConductionArea(c) => {
                !board.layer_structure.layers[c.area.layer as usize].is_signal
            }
            _ => false,
        }
    }

    pub fn first_layer(&self, board: &BasicBoard) -> i32 {
        match &self.kind {
            ItemKind::Pin(_) | ItemKind::Via(_) => self.drill_first_layer(board),
            ItemKind::PolylineTrace(t) => t.layer,
            ItemKind::ObstacleArea(a)
            | ItemKind::ViaObstacleArea(a)
            | ItemKind::WireObstacleArea(a)
            | ItemKind::ComponentObstacleArea(a) => a.layer,
            ItemKind::ConductionArea(c) => c.area.layer,
            ItemKind::ComponentOutline(o) => o.layer(board),
            ItemKind::BoardOutline(_) => 0,
        }
    }

    pub fn last_layer(&self, board: &BasicBoard) -> i32 {
        match &self.kind {
            ItemKind::Pin(_) | ItemKind::Via(_) => self.drill_last_layer(board),
            ItemKind::BoardOutline(_) => board.layer_count() - 1,
            _ => self.first_layer(board),
        }
    }

    pub fn shares_layer(&self, other: &Item, board: &BasicBoard) -> bool {
        self.first_common_layer(other, board) >= 0
    }

    pub fn first_common_layer(&self, other: &Item, board: &BasicBoard) -> i32 {
        let max_first = self.first_layer(board).max(other.first_layer(board));
        let min_last = self.last_layer(board).min(other.last_layer(board));

        if max_first > min_last {
            return -1;
        }

        max_first
    }

    pub fn tile_shape_count(&self, board: &BasicBoard) -> usize {
        match &self.kind {
            ItemKind::Pin(_) | ItemKind::Via(_) => self.drill_tile_shape_count(board),
            ItemKind::PolylineTrace(t) => t.tile_shape_count(),
            ItemKind::ObstacleArea(_)
            | ItemKind::ViaObstacleArea(_)
            | ItemKind::WireObstacleArea(_)
            | ItemKind::ComponentObstacleArea(_)
            | ItemKind::ConductionArea(_) => board
                .search_tree_manager
                .default_tree()
                .tree_shape_count(board, self),
            ItemKind::ComponentOutline(_) => 0,
            ItemKind::BoardOutline(o) => o.tile_shape_count(self, board),
        }
    }

    pub fn shape_layer(&self, board: &BasicBoard, index: usize) -> i32 {
        match &self.kind {
            ItemKind::Pin(_) | ItemKind::Via(_) => self.drill_shape_layer(board, index),
            ItemKind::BoardOutline(o) => o.shape_layer(self, board, index),
            _ => self.first_layer(board),
        }
    }

    pub fn bounding_box(&self, board: &BasicBoard) -> IntBox {
        match &self.kind {
            ItemKind::Pin(_) | ItemKind::Via(_) => self.drill_bounding_box(board),
            ItemKind::PolylineTrace(t) => t.bounding_box(),
            ItemKind::ObstacleArea(a)
            | ItemKind::ViaObstacleArea(a)
            | ItemKind::WireObstacleArea(a)
            | ItemKind::ComponentObstacleArea(a) => a
                .area(self, board)
                .map_or(IntBox::EMPTY, |a| a.bounding_box()),
            ItemKind::ConductionArea(c) => c
                .area
                .area(self, board)
                .map_or(IntBox::EMPTY, |a| a.bounding_box()),
            ItemKind::ComponentOutline(o) => o
                .area(self, board)
                .map_or(IntBox::EMPTY, |a| a.bounding_box()),
            ItemKind::BoardOutline(o) => o.bounding_box(),
        }
    }

    pub fn normal_contacts(&self, board: &BasicBoard) -> ItemSet {
        match &self.kind {
            ItemKind::Pin(_) => self.pin_normal_contacts(board),
            ItemKind::Via(_) => self.drill_normal_contacts(board),
            ItemKind::PolylineTrace(_) => self.trace_normal_contacts(board),
            ItemKind::ConductionArea(_) => self.conduction_area_normal_contacts(board),
            _ => ItemSet::new(),
        }
    }

    pub fn normal_contact_point(&self, other: &Item, board: &BasicBoard) -> Option<Point> {
        match (&self.kind, &other.kind) {
            (ItemKind::Pin(_) | ItemKind::Via(_), ItemKind::Pin(_) | ItemKind::Via(_)) => {
                other.drill_contact_point_with_drill(self, board)
            }
            (ItemKind::Pin(_) | ItemKind::Via(_), ItemKind::PolylineTrace(_)) => {
                self.drill_contact_point_with_trace(other, board)
            }
            (ItemKind::PolylineTrace(_), ItemKind::Pin(_) | ItemKind::Via(_)) => {
                other.drill_contact_point_with_trace(self, board)
            }
            (ItemKind::PolylineTrace(_), ItemKind::PolylineTrace(_)) => {
                other.trace_contact_point_with_trace(self)
            }
            _ => None,
        }
    }

    pub fn connection_items(
        self: &Arc<Self>,
        board: &BasicBoard,
        stop_option: StopConnectionOption,
    ) -> ItemSet {
        let contacts = self.normal_contacts(board);
        let mut result = ItemSet::new();

        if self.trace().is_some() && self.trace_has_interior_contacts(board) {
            return result;
        }

        if self.is_routable() {
            insert_into(&mut result, self);
        }

        for start_contact in contacts.values() {
            let Some(mut prev_contact_point) = self.normal_contact_point(start_contact, board)
            else {
                continue;
            };
            let mut prev_contact_layer = self.first_common_layer(start_contact, board);

            if self.trace().is_some()
                && self
                    .trace_normal_contacts_at(board, &prev_contact_point, false)
                    .len()
                    != 1
            {
                continue;
            }

            let mut current_item = Arc::clone(start_contact);
            let mut ring_item = Arc::clone(&current_item);
            let mut ring_point = prev_contact_point.clone();
            let mut ring_layer = prev_contact_layer;
            let mut ring_steps: u64 = 0;
            let mut ring_mark: u64 = 1;

            loop {
                ring_steps += 1;

                if ring_steps > 1
                    && current_item.id == ring_item.id
                    && prev_contact_layer == ring_layer
                    && prev_contact_point == ring_point
                {
                    break;
                }

                if ring_steps == ring_mark {
                    ring_item = Arc::clone(&current_item);
                    ring_point = prev_contact_point.clone();
                    ring_layer = prev_contact_layer;
                    ring_mark *= 2;
                }

                if !current_item.is_routable()
                    || (current_item.trace().is_some()
                        && current_item.trace_has_interior_contacts(board))
                {
                    break;
                }

                if current_item.is_via() {
                    if stop_option == StopConnectionOption::Via {
                        break;
                    }

                    if stop_option == StopConnectionOption::FanoutVia
                        && current_item.is_fanout_via(board, &result)
                    {
                        break;
                    }
                }

                insert_into(&mut result, &current_item);

                let current_contacts = current_item.normal_contacts(board);
                let mut next: Option<(Arc<Item>, Point, i32)> = None;
                let mut fork_found = false;

                for tmp_contact in current_contacts.values() {
                    let tmp_contact_layer = current_item.first_common_layer(tmp_contact, board);

                    if tmp_contact_layer < 0 {
                        continue;
                    }

                    let Some(tmp_contact_point) =
                        current_item.normal_contact_point(tmp_contact, board)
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

                        next = Some((
                            Arc::clone(tmp_contact),
                            tmp_contact_point,
                            tmp_contact_layer,
                        ));
                    }
                }

                let Some((next_contact, next_point, next_layer)) = next else {
                    break;
                };

                if fork_found {
                    break;
                }

                current_item = next_contact;
                prev_contact_point = next_point;
                prev_contact_layer = next_layer;
            }
        }

        result
    }

    pub fn is_fanout_via(&self, board: &BasicBoard, ignore_items: &ItemSet) -> bool {
        for contact in self.normal_contacts(board).values() {
            if contact.is_pin()
                && contact.first_layer(board) == contact.last_layer(board)
                && contact.normal_contacts(board).len() <= 1
            {
                return true;
            }

            if let Some(trace) = contact.trace() {
                if ignore_items.contains_key(&contact.key()) {
                    continue;
                }

                if trace.polyline.length_approx()
                    >= PROTECT_FANOUT_LENGTH * f64::from(trace.half_width)
                {
                    continue;
                }

                for tmp_contact in contact.normal_contacts(board).values() {
                    if tmp_contact.is_pin()
                        && tmp_contact.first_layer(board) == tmp_contact.last_layer(board)
                        && tmp_contact.normal_contacts(board).len() <= 1
                    {
                        return true;
                    }

                    if let Some(contact_trace) = tmp_contact.trace()
                        && tmp_contact.fixed_state == FixedState::ShoveFixed
                        && contact_trace.corner_count() == 2
                    {
                        return true;
                    }
                }
            }
        }

        false
    }

    pub fn is_cycle_recu(
        &self,
        board: &BasicBoard,
        visited_items: &mut ItemSet,
        search_item: i32,
        come_from_item: i32,
        ignore_areas: bool,
    ) -> bool {
        if ignore_areas && self.is_conduction_area() {
            return false;
        }

        if self.is_conduction_area()
            && let Some(cycle) = self.fractured_is_cycle_recu(
                board,
                visited_items,
                search_item,
                come_from_item,
                ignore_areas,
            )
        {
            return cycle;
        }

        for current_contact in board.cached_normal_contacts(self).values() {
            if current_contact.id == come_from_item {
                continue;
            }

            if current_contact.id == search_item {
                return true;
            }

            if visited_items
                .insert(current_contact.key(), Arc::clone(current_contact))
                .is_none()
                && current_contact.is_cycle_recu(
                    board,
                    visited_items,
                    search_item,
                    self.id,
                    ignore_areas,
                )
            {
                return true;
            }
        }

        false
    }

    pub fn connected_set(self: &Arc<Self>, board: &BasicBoard, net_number: i32) -> ItemSet {
        let mut result = ItemSet::new();

        if net_number > 0 && !self.contains_net(net_number) {
            return result;
        }

        insert_into(&mut result, self);
        self.connected_set_recu(board, &mut result, net_number);
        Item::add_later_reached_islands(board, &mut result, net_number);

        result
    }

    pub fn connected_set_stopping_at_planes(
        self: &Arc<Self>,
        board: &BasicBoard,
        net_number: i32,
    ) -> ItemSet {
        let mut result = ItemSet::new();

        if net_number > 0 && !self.contains_net(net_number) {
            return result;
        }

        insert_into(&mut result, self);
        let mut pending = vec![Arc::clone(self)];

        while let Some(current) = pending.pop() {
            for contact in board.cached_normal_contacts(&current).values() {
                let plane = contact.is_conduction_area() && contact.component_id <= 0;

                if plane || (net_number > 0 && !contact.contains_net(net_number)) {
                    continue;
                }

                if result.insert(contact.key(), Arc::clone(contact)).is_none() {
                    pending.push(Arc::clone(contact));
                }
            }
        }

        result
    }

    pub(crate) fn connected_set_recu(
        &self,
        board: &BasicBoard,
        result: &mut ItemSet,
        net_number: i32,
    ) {
        if self.is_conduction_area() && self.fractured_connected_set_recu(board, result, net_number)
        {
            return;
        }

        for current_contact in board.cached_normal_contacts(self).values() {
            if net_number > 0 && !current_contact.contains_net(net_number) {
                continue;
            }

            if result
                .insert(current_contact.key(), Arc::clone(current_contact))
                .is_none()
                || current_contact.is_fractured(board)
            {
                current_contact.connected_set_recu(board, result, net_number);
            }
        }
    }
}

const PROTECT_FANOUT_LENGTH: f64 = 400.0;
