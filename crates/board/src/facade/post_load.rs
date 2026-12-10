// ported from: board/facade/BasicBoard.java, board/facade/RoutingBoard.java, board/searchtree/SearchTreeManager.java, board/model/items/Item.java

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use oxitrace_geometry::{IntBox, Point};

use crate::actions::forced_via_inserter;
use crate::command::CommandError;
use crate::facade::{BasicBoard, java_hash_map_order};
use crate::items::{Item, ItemKind};
use crate::rules::Nets;
use crate::rules::default_item_clearance_classes::ItemClass;
use crate::structure::Unit;

const BOARD_EDGE_CLEARANCE_CLASS_NAME: &str = "board_edge";

fn box_contains(outer: &IntBox, inner: &IntBox) -> bool {
    inner.ll.x >= outer.ll.x
        && inner.ll.y >= outer.ll.y
        && inner.ur.x <= outer.ur.x
        && inner.ur.y <= outer.ur.y
}

fn find_root(parent: &mut [usize], i: usize) -> usize {
    if parent[i] == i {
        return i;
    }

    let root = find_root(parent, parent[i]);
    parent[i] = root;

    root
}

fn pins_overlap_copper(board: &BasicBoard, p1: &Item, p2: &Item) -> bool {
    for i in 0..p1.tile_shape_count(board) {
        let Some(s1) = p1.drill_shape(board, i) else {
            continue;
        };
        let layer1 = p1.shape_layer(board, i);

        for j in 0..p2.tile_shape_count(board) {
            if layer1 == p2.shape_layer(board, j)
                && let Some(s2) = p2.drill_shape(board, j)
                && s1.intersects(&s2)
            {
                return true;
            }
        }
    }

    false
}

impl BasicBoard {
    pub(crate) fn modify_item(
        &mut self,
        id: i32,
        save_for_undo: bool,
        change: impl FnOnce(&mut Item),
    ) {
        if save_for_undo {
            self.item_list.save_for_undo(&Reverse(id));
        }

        if let Some(item) = self.item_list.get_mut(&Reverse(id)) {
            change(Arc::make_mut(item));
            self.item_list.note_content_change();
        }
    }

    fn net_assignment_changed(&mut self, id: i32) {
        if self.item(id).is_some_and(|i| i.is_pin()) && self.outline().is_some() {
            self.update_outline_slices();
        }
    }

    pub fn assign_net_no(&mut self, id: i32, net_number: i32) {
        if !Nets::is_normal_net_number(net_number) || net_number > self.rules.nets.max_net_number()
        {
            return;
        }

        self.modify_item(id, true, |item| {
            if item.net_numbers.is_empty() {
                item.net_numbers.push(net_number);
            } else {
                item.net_numbers[0] = net_number;
            }
        });
        self.net_assignment_changed(id);
    }

    pub fn assign_net_numbers(&mut self, id: i32, net_numbers: &[i32]) {
        let max_net_number = self.rules.nets.max_net_number();

        if net_numbers
            .iter()
            .any(|&n| !Nets::is_normal_net_number(n) || n > max_net_number)
        {
            return;
        }

        self.modify_item(id, true, |item| item.net_numbers = net_numbers.to_vec());
        self.net_assignment_changed(id);
    }

    pub fn swappable_pins(&self, pin_id: i32) -> Vec<i32> {
        let Some(item) = self.item(pin_id) else {
            return Vec::new();
        };
        let ItemKind::Pin(pin) = &item.kind else {
            return Vec::new();
        };

        if item.component_id <= 0 || item.component_id as usize > self.components.count() {
            return Vec::new();
        }

        let Some(part) = self
            .components
            .get(item.component_id)
            .logical_part()
            .and_then(|id| self.library.logical_parts.get(id))
        else {
            return Vec::new();
        };
        let Some(own) = part.pin(pin.pin_index).filter(|p| p.gate_pin_swap_code > 0) else {
            return Vec::new();
        };
        let partners: BTreeSet<usize> = (0..part.pin_count())
            .filter_map(|i| part.pin(i))
            .filter(|p| {
                p.gate_pin_swap_code == own.gate_pin_swap_code
                    && p.gate_name == own.gate_name
                    && p.pin_index as usize != pin.pin_index
            })
            .map(|p| p.pin_index as usize)
            .collect();

        self.items()
            .filter(|i| {
                i.component_id == item.component_id
                    && matches!(&i.kind, ItemKind::Pin(p) if partners.contains(&p.pin_index))
            })
            .map(|i| i.id)
            .collect()
    }

    pub fn can_change_net(&self, id: i32, net_number: i32) -> bool {
        let Some(item) = self.item(id) else {
            return false;
        };

        (0..item.tile_shape_count(self)).all(|index| {
            let Some(shape) = item.tile_shape(self, index) else {
                return true;
            };

            self.overlapping_items_with_clearance(
                &shape,
                item.shape_layer(self, index),
                &[net_number],
                item.clearance_class as i32,
            )
            .values()
            .all(|other| {
                other.id == id || !other.is_connectable() || other.contains_net(net_number)
            })
        })
    }

    pub fn swap_pins(&mut self, first: i32, second: i32) -> Result<(), CommandError> {
        if !self.swappable_pins(first).contains(&second) {
            return Err(CommandError::PinsNotSwappable);
        }

        let nets = |board: &BasicBoard, id: i32| {
            board
                .item(id)
                .map(|i| i.net_numbers.clone())
                .unwrap_or_default()
        };
        let (first_nets, second_nets) = (nets(self, first), nets(self, second));

        if first_nets.len() > 1 || second_nets.len() > 1 {
            return Err(CommandError::PinsNotSwappable);
        }

        let first_net = first_nets.first().copied().unwrap_or(-1);
        let second_net = second_nets.first().copied().unwrap_or(-1);

        if !self.can_change_net(first, second_net) || !self.can_change_net(second, first_net) {
            return Err(CommandError::PinConnected);
        }

        self.modify_item(first, true, |item| item.net_numbers = second_nets);
        self.modify_item(second, true, |item| item.net_numbers = first_nets);
        self.net_assignment_changed(first);
        self.net_assignment_changed(second);

        Ok(())
    }

    pub fn remove_from_net(&mut self, id: i32, net_number: i32) -> bool {
        let Some(found_index) = self
            .item(id)
            .and_then(|item| item.net_numbers.iter().rposition(|&n| n == net_number))
        else {
            return false;
        };

        self.modify_item(id, false, |item| {
            item.net_numbers.remove(found_index);
        });

        true
    }

    pub fn expand_bounding_box_to_include_all_items(&mut self) {
        let mut bounds = self.bounding_box;
        let mut changed = false;

        for item in self.items() {
            let item_box = item.bounding_box(self);

            if !item_box.is_empty() && !box_contains(&bounds, &item_box) {
                bounds = bounds.union(&item_box);
                changed = true;
            }
        }

        if changed {
            self.bounding_box = bounds.offset(1000.0);
        }
    }

    fn reduce_via_nets(&mut self, item: &Arc<Item>) -> bool {
        let contacts: Vec<Arc<Item>> = item.normal_contacts(self).into_values().collect();

        for &net in &item.net_numbers {
            if contacts.iter().any(|c| !c.contains_net(net)) {
                self.remove_from_net(item.id, net);

                return true;
            }
        }

        false
    }

    fn reduce_trace_nets(&mut self, item: &Arc<Item>) -> bool {
        let mut something_changed = false;
        let mut contacts: Vec<Arc<Item>> = item.trace_start_contacts(self).into_values().collect();

        for i in 0..2 {
            for &net in &item.net_numbers {
                let mut pin_found = false;

                for contact in &contacts {
                    if contact.is_pin() {
                        pin_found = true;

                        if !contact.contains_net(net) {
                            self.remove_from_net(item.id, net);
                            something_changed = true;
                            break;
                        }
                    }
                }

                if !pin_found && contacts.iter().any(|c| !c.is_pin() && !c.contains_net(net)) {
                    self.remove_from_net(item.id, net);
                    something_changed = true;
                }
            }

            if something_changed {
                break;
            }

            if i == 0 {
                contacts = item.trace_end_contacts(self).into_values().collect();
            }
        }

        something_changed
    }

    pub fn reduce_nets_of_route_items(&mut self) -> bool {
        let mut result = false;
        let mut something_changed = true;

        while something_changed {
            something_changed = false;
            let items: Vec<Arc<Item>> = self.items().cloned().collect();

            for item in items {
                if item.net_numbers.len() <= 1 || item.fixed_state.is_fix() {
                    continue;
                }

                match item.kind {
                    ItemKind::Via(_) => {
                        something_changed = self.reduce_via_nets(&item);
                        result |= something_changed;
                    }
                    ItemKind::PolylineTrace(_) => {
                        something_changed = self.reduce_trace_nets(&item);
                    }
                    _ => {}
                }

                if something_changed {
                    break;
                }
            }
        }

        result
    }

    pub fn connect_netless_pads_to_their_footprints_net(&mut self) -> (usize, usize) {
        let mut assigned = 0;
        let mut tie_pads = 0;

        for pin in self.pins() {
            if !pin.net_numbers.is_empty() {
                continue;
            }

            let mut nets = BTreeSet::new();
            let mut own_footprint = true;

            for other in pin.copper_overlapping_pins(self, |o| !o.net_numbers.is_empty()) {
                own_footprint &= other.component_id == pin.component_id;
                nets.extend(other.net_numbers.iter().copied());
            }

            if nets.is_empty() {
                continue;
            }

            if nets.len() == 1 {
                self.assign_net_no(pin.id, *nets.first().expect("one net"));
            } else if own_footprint {
                let net_arr: Vec<i32> = nets.into_iter().collect();
                self.assign_net_numbers(pin.id, &net_arr);
                tie_pads += 1;
            } else {
                continue;
            }

            assigned += 1;
        }

        (assigned, tie_pads)
    }

    pub fn cluster_net_ties(&mut self) -> usize {
        let mut pins_by_component: HashMap<i32, Vec<Arc<Item>>> = HashMap::new();
        let mut component_order = Vec::new();

        for pin in self.pins() {
            if pin.component_id > 0 {
                pins_by_component
                    .entry(pin.component_id)
                    .or_insert_with(|| {
                        component_order.push(pin.component_id);
                        Vec::new()
                    })
                    .push(pin);
            }
        }

        let mut next_cluster_id = 1;
        let mut multi_pin_clusters = 0;
        let mut assignments = Vec::new();

        for component in java_hash_map_order(&component_order) {
            let comp_pins = &pins_by_component[&component];
            let count = comp_pins.len();

            if count <= 1 {
                continue;
            }

            let mut parent: Vec<usize> = (0..count).collect();

            for i in 0..count {
                let p1 = &comp_pins[i];
                let b1 = p1.bounding_box(self);

                for (j, p2) in comp_pins.iter().enumerate().skip(i + 1) {
                    if !p1.shares_layer(p2, self) || !b1.intersects(&p2.bounding_box(self)) {
                        continue;
                    }

                    if pins_overlap_copper(self, p1, p2) {
                        let root_i = find_root(&mut parent, i);
                        let root_j = find_root(&mut parent, j);

                        if root_i != root_j {
                            parent[root_i] = root_j;
                        }
                    }
                }
            }

            let mut groups: HashMap<i32, Vec<i32>> = HashMap::new();
            let mut root_order = Vec::new();

            for (i, pin) in comp_pins.iter().enumerate() {
                let root = find_root(&mut parent, i) as i32;
                groups
                    .entry(root)
                    .or_insert_with(|| {
                        root_order.push(root);
                        Vec::new()
                    })
                    .push(pin.id);
            }

            for root in java_hash_map_order(&root_order) {
                let cluster = &groups[&root];

                if cluster.len() > 1 {
                    assignments.extend(cluster.iter().map(|&id| (id, next_cluster_id)));
                    next_cluster_id += 1;
                    multi_pin_clusters += 1;
                }
            }
        }

        for (id, cluster_id) in assignments {
            self.modify_item(id, false, |item| {
                if let ItemKind::Pin(pin) = &mut item.kind {
                    pin.set_net_tie_cluster_id(cluster_id);
                }
            });
        }

        multi_pin_clusters
    }

    pub fn reinsert_tree_items(&mut self) {
        let ids: Vec<i32> = self.items().map(|i| i.id).collect();

        for &id in &ids {
            self.search_tree_manager_remove(id);
        }

        for &id in &ids {
            if let Some(item) = self.item_list.get_mut(&Reverse(id)) {
                Arc::make_mut(item).clear_derived_data();
            }
        }

        for &id in &ids {
            self.search_tree_manager_insert(id);
        }
    }

    pub fn default_area_clearance_class(&mut self) -> i32 {
        let class = self.rules.default_net_class();

        self.rules
            .net_classes
            .get(class)
            .default_item_clearance_classes
            .get(ItemClass::Area)
    }

    pub fn apply_copper_to_edge_clearance(&mut self, clearance_um: f64, uses_default_value: bool) {
        let Some(outline) = self.outline().cloned() else {
            return;
        };
        let uses_fallback_outline_class =
            outline.clearance_class as i32 == self.default_area_clearance_class();

        if uses_default_value && !uses_fallback_outline_class {
            return;
        }

        let mut clearance = self
            .communication
            .physical_to_board(clearance_um, Unit::Um)
            .round() as i32;

        if uses_default_value {
            let minimum_pin_gap = outline
                .board_outline()
                .map_or(f64::INFINITY, |o| o.minimum_pin_gap(self));

            if minimum_pin_gap < f64::from(clearance) {
                clearance = minimum_pin_gap.floor().max(0.0) as i32;
            }
        }

        let matrix = &mut self.rules.clearance_matrix;

        if matrix.get_no(BOARD_EDGE_CLEARANCE_CLASS_NAME).is_none() {
            matrix.append_class(BOARD_EDGE_CLEARANCE_CLASS_NAME);
        }

        let Some(edge_class) = matrix.get_no(BOARD_EDGE_CLEARANCE_CLASS_NAME) else {
            return;
        };

        for layer in 0..matrix.layer_count() {
            for class in 1..matrix.class_count() {
                matrix.set_value_on_layer(edge_class, class, layer, clearance);
                matrix.set_value_on_layer(class, edge_class, layer, clearance);
            }
        }

        self.search_tree_manager_remove(outline.id);
        self.modify_item(outline.id, false, |item| {
            item.clearance_class = edge_class;
            item.clear_derived_data();
        });
        self.search_tree_manager_insert(outline.id);
        self.update_outline_slices();
    }

    pub fn detect_via_in_pad(&self) -> (bool, bool) {
        let mut touching_detected = false;

        for item in self.items() {
            let ItemKind::Via(via) = &item.kind else {
                continue;
            };
            let Some(padstack) = item.padstack(self) else {
                continue;
            };
            let center = Point::Int(via.center);

            if forced_via_inserter::hole_in_smd_pad(self, padstack, &center, &item.net_numbers) {
                return (true, true);
            }

            if !touching_detected
                && forced_via_inserter::crowds_own_pad(
                    self,
                    padstack,
                    item.clearance_class as i32,
                    &center,
                    item.net_numbers.first().copied().unwrap_or(0),
                )
            {
                touching_detected = true;
            }
        }

        (false, touching_detected)
    }

    pub fn change_plane_as_obstacle(&mut self, value: bool) {
        let target_ignore = !value;
        let mut something_changed = false;
        let ids: Vec<i32> = self
            .items()
            .filter(|item| match &item.kind {
                ItemKind::ConductionArea(area) => {
                    self.layer_structure.layers[area.area.layer as usize].is_signal
                        && area.is_obstacle != value
                }
                _ => false,
            })
            .map(|item| item.id)
            .collect();

        for id in ids {
            self.modify_item(id, false, |item| {
                if let ItemKind::ConductionArea(area) = &mut item.kind {
                    area.is_obstacle = value;
                }
            });
            something_changed = true;
        }

        if self.rules.ignore_conduction() != target_ignore {
            self.rules.set_ignore_conduction(target_ignore);
            something_changed = true;
        }

        if something_changed {
            self.reinsert_tree_items();
        }
    }
}
