// ported from: board/facade/BasicBoard.java

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use oxitrace_geometry::{
    Area, IntBox, IntPoint, Point, Polyline, PolylineShape, PolylineShapeOps, TileShape, Vector,
};

use crate::actions::ItemIdGenerator;
use crate::datastructures::min_area_tree::{DRILL_MASK, layer_mask};
use crate::datastructures::{SharedCache, UndoableObjects};
use crate::drc::ClearanceBaseline;
use crate::facade::AutorouteHook;
use crate::items::{
    ComponentOutline, ConductionArea, Item, ItemKind, ItemSet, ObstacleArea, Pin,
    StopConnectionOption, Via, insert_into,
};
use crate::library::BoardLibrary;
use crate::optimize::shove_check_cache::ShoveCheckCache;
use crate::plane_connectivity::{PlaneFractureResult, evaluate_fracture};
use crate::rules::BoardRules;
use crate::searchtree::{SearchTreeManager, ShapeSearchTree};
use crate::state::{ChangedArea, Communication};
use crate::structure::{BoardOutline, Components, FixedState, LayerStructure};
use crate::trace::PolylineTrace;

pub(crate) const MAX_NORMALIZE_ITERATIONS: u32 = 2000;

pub type NetIncompleteCache = HashMap<i32, (Vec<Arc<Item>>, i32)>;

#[derive(Clone, Debug)]
pub struct BasicBoard {
    pub layer_structure: LayerStructure,
    pub rules: BoardRules,
    pub library: Arc<BoardLibrary>,
    pub components: Components,
    pub communication: Communication,
    pub bounding_box: IntBox,
    pub item_list: UndoableObjects<Arc<Item>>,
    pub search_tree_manager: SearchTreeManager,
    pub id_generator: ItemIdGenerator,
    pub changed_area: Option<ChangedArea>,
    pub shove_failing_obstacle: Option<Arc<Item>>,
    pub shove_failing_layer: i32,
    pub shove_failing_obstacle_writes: u64,
    pub shove_failing_layer_writes: u64,
    pub shove_checks: ShoveCheckCache,
    pub autoroute_hook: Option<Arc<Mutex<dyn AutorouteHook + Send>>>,
    pub normalize_suppressed_net_nos: HashSet<i32>,
    pub plane_escape_obstacles: HashSet<i32>,
    pub deterministic_limits: bool,
    max_trace_half_width: i32,
    min_trace_half_width: i32,
    pub clearance_baseline: Option<Arc<ClearanceBaseline>>,
    fracture_cache: SharedCache<HashMap<i32, (u64, Arc<PlaneFractureResult>)>>,
    normal_contact_cache: SharedCache<(u64, HashMap<i32, Arc<ItemSet>>)>,
    pub net_incomplete_cache: SharedCache<NetIncompleteCache>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObstacleKind {
    Obstacle,
    Via,
    Wire,
    Component,
}

impl BasicBoard {
    pub fn new(
        bounding_box: IntBox,
        layer_structure: LayerStructure,
        outline_shapes: Vec<PolylineShape>,
        outline_clearance_class: usize,
        rules: BoardRules,
        communication: Communication,
    ) -> BasicBoard {
        let mut board = BasicBoard {
            layer_structure,
            rules,
            library: Arc::new(BoardLibrary::new(None, None)),
            components: Components::new(),
            communication,
            bounding_box,
            item_list: UndoableObjects::new(),
            search_tree_manager: SearchTreeManager::default(),
            id_generator: ItemIdGenerator::default(),
            changed_area: None,
            shove_failing_obstacle: None,
            shove_failing_layer: -1,
            shove_failing_obstacle_writes: 0,
            shove_failing_layer_writes: 0,
            shove_checks: ShoveCheckCache::default(),
            autoroute_hook: None,
            normalize_suppressed_net_nos: HashSet::new(),
            plane_escape_obstacles: HashSet::new(),
            deterministic_limits: false,
            max_trace_half_width: 1000,
            min_trace_half_width: 10000,
            clearance_baseline: None,
            fracture_cache: SharedCache::new(HashMap::new()),
            normal_contact_cache: SharedCache::new((u64::MAX, HashMap::new())),
            net_incomplete_cache: SharedCache::new(HashMap::new()),
        };
        board.insert_outline(outline_shapes, outline_clearance_class);

        board
    }

    pub fn layer_count(&self) -> i32 {
        self.layer_structure.layers.len() as i32
    }

    pub fn max_trace_half_width(&self) -> i32 {
        self.max_trace_half_width
    }

    pub fn min_trace_half_width(&self) -> i32 {
        self.min_trace_half_width
    }

    pub fn item(&self, id: i32) -> Option<&Arc<Item>> {
        self.item_list.get(&Reverse(id))
    }

    pub fn is_on_board(&self, id: i32) -> bool {
        self.item_list.contains(&Reverse(id))
    }

    pub fn items(&self) -> impl Iterator<Item = &Arc<Item>> {
        self.item_list.iter()
    }

    pub fn pins(&self) -> Vec<Arc<Item>> {
        self.items().filter(|i| i.is_pin()).cloned().collect()
    }

    pub fn traces(&self) -> Vec<Arc<Item>> {
        self.items()
            .filter(|i| i.trace().is_some())
            .cloned()
            .collect()
    }

    pub fn outline(&self) -> Option<&Arc<Item>> {
        self.items().find(|i| i.board_outline().is_some())
    }

    pub(crate) fn new_item(
        &mut self,
        net_numbers: &[i32],
        clearance_class: usize,
        component_id: i32,
        fixed_state: FixedState,
        kind: ItemKind,
    ) -> Item {
        Item {
            id: self.id_generator.new_id(),
            net_numbers: net_numbers.to_vec(),
            clearance_class,
            fixed_state,
            component_id,
            kind,
        }
    }

    pub fn insert_item(&mut self, mut item: Item) -> Arc<Item> {
        if item.clearance_class >= self.rules.clearance_matrix.class_count()
            && self.rules.clearance_matrix.class_count() > 0
        {
            item.clearance_class = 0;
        }

        let id = item.id;
        let item = Arc::new(item);
        self.item_list.insert(Arc::clone(&item));
        self.search_tree_manager_insert(id);
        self.communication.observers.notify_new(&item);
        self.additional_update_after_change(id);

        if item.is_pin()
            && let Some(outline) = self.outline().cloned()
            && outline.board_outline().is_some_and(|o| {
                o.keepout_outside()
                    || o.edge_pin_nets_cross()
                    || o.needs_edge_window(&outline, self, &item)
            })
        {
            self.update_outline_slices();
        }

        item
    }

    pub(crate) fn notify_changed(&self, id: i32) {
        if let Some(item) = self.item(id) {
            self.communication.observers.notify_changed(item);
        }
    }

    pub fn remove_item(&mut self, id: i32) {
        let Some(item) = self.item(id).cloned() else {
            return;
        };

        if item.is_deletion_forbidden(self) {
            return;
        }

        self.additional_update_after_change(id);
        self.search_tree_manager_remove(id);
        self.item_list.delete(&Reverse(id));
        self.communication.observers.notify_deleted(id);
    }

    pub fn remove_items(&mut self, items: &ItemSet) -> bool {
        let mut result = true;

        for item in items.values() {
            if item.is_deletion_forbidden(self) || item.is_user_fixed() {
                result = false;
            } else {
                self.remove_item(item.id);
            }
        }

        result
    }

    pub fn set_fixed_state(&mut self, id: i32, fixed_state: FixedState) {
        if let Some(item) = self.item_list.get_mut(&Reverse(id)) {
            Arc::make_mut(item).fixed_state = fixed_state;
        }
    }

    pub fn change_clearance_class_index(&mut self, id: i32, index: usize) {
        if index >= self.rules.clearance_matrix.class_count() {
            return;
        }

        let Some(item) = self.item_list.get_mut(&Reverse(id)) else {
            return;
        };
        let item = Arc::make_mut(item);
        item.clearance_class = index;
        item.clear_derived_data();
        self.item_list.note_content_change();

        if self.search_tree_manager.is_clearance_compensation_used() {
            self.search_tree_manager_remove(id);
            self.search_tree_manager_insert(id);
        }
    }

    pub(crate) fn search_tree_manager_insert(&mut self, id: i32) {
        let Some(item) = self.item(id).cloned() else {
            return;
        };
        let shapes: Vec<_> = self
            .search_tree_manager
            .trees()
            .iter()
            .map(|t| {
                let shapes = t.calculate_tree_shapes(self, &item);
                let masks = shape_masks(self, &item, &shapes);

                (shapes, masks)
            })
            .collect();

        for (tree, (shapes, masks)) in self.search_tree_manager.trees_mut().iter_mut().zip(shapes) {
            tree.insert(id, shapes, &masks);
        }
    }

    pub(crate) fn search_tree_manager_remove(&mut self, id: i32) {
        if !self.is_on_board(id) {
            return;
        }

        for tree in self.search_tree_manager.trees_mut() {
            tree.remove(id);
        }
    }

    fn link_half_widths(&self, to_trace: &Item) -> Vec<i32> {
        let trace = to_trace.trace().expect("trace item");

        self.search_tree_manager
            .trees()
            .iter()
            .map(|t| {
                trace.half_width
                    + t.clearance_compensation_value(
                        self,
                        to_trace.clearance_class as i32,
                        trace.layer,
                    )
            })
            .collect()
    }

    pub(crate) fn merge_entries_in_front(
        &mut self,
        from_trace: &Item,
        to_trace: &Item,
        joined_polyline: &Polyline,
        from_entry_no: i32,
        to_entry_no: usize,
    ) {
        let widths = self.link_half_widths(to_trace);

        for (tree, width) in self.search_tree_manager.trees_mut().iter_mut().zip(widths) {
            tree.merge_entries_in_front(
                from_trace,
                to_trace,
                joined_polyline,
                from_entry_no,
                to_entry_no,
                width,
            );
        }
    }

    pub(crate) fn merge_entries_at_end(
        &mut self,
        from_trace: &Item,
        to_trace: &Item,
        joined_polyline: &Polyline,
        from_entry_no: i32,
        to_entry_no: usize,
    ) {
        let widths = self.link_half_widths(to_trace);

        for (tree, width) in self.search_tree_manager.trees_mut().iter_mut().zip(widths) {
            tree.merge_entries_at_end(
                from_trace,
                to_trace,
                joined_polyline,
                from_entry_no,
                to_entry_no,
                width,
            );
        }
    }

    pub fn set_clearance_compensation_used(&mut self, value: bool) {
        if self.search_tree_manager.is_clearance_compensation_used() == value {
            return;
        }

        self.search_tree_manager.reset(value);
        self.insert_all_into_tree(0);
    }

    pub fn deep_copy(&self) -> BasicBoard {
        let mut copy = self.clone();
        copy.changed_area = None;
        copy.shove_failing_obstacle = None;
        copy.shove_failing_layer = -1;
        copy.autoroute_hook = None;
        copy.normalize_suppressed_net_nos.clear();
        copy.plane_escape_obstacles.clear();
        copy.normal_contact_cache = SharedCache::new((u64::MAX, HashMap::new()));
        copy.net_incomplete_cache = SharedCache::new(HashMap::new());
        // the original rebuilds the search tree from the item list on every copy; query order follows it
        copy.search_tree_manager = SearchTreeManager::default();
        copy.insert_all_into_tree(0);

        copy
    }

    pub fn snapshot_without_search_trees(&self) -> BasicBoard {
        let mut copy = self.clone();
        copy.search_tree_manager = SearchTreeManager::default();
        copy.normal_contact_cache = SharedCache::new((u64::MAX, HashMap::new()));
        copy.net_incomplete_cache = SharedCache::new(HashMap::new());

        copy
    }

    pub fn autoroute_tree(&mut self, clearance_class: i32) -> usize {
        if let Some(index) = self
            .search_tree_manager
            .autoroute_tree_index(clearance_class)
        {
            return index;
        }

        let variant = SearchTreeManager::autoroute_variant(self.rules.trace_angle_restriction());

        if !self.deterministic_limits
            && let Some(index) = self.search_tree_manager.trees().iter().position(|tree| {
                tree.variant == variant
                    && tree.is_clearance_compensation_used()
                    && self
                        .rules
                        .clearance_matrix
                        .is_interchangeable(tree.compensated_clearance_class, clearance_class)
            })
        {
            return index;
        }

        let index = self
            .search_tree_manager
            .add_tree(ShapeSearchTree::new(variant, clearance_class));
        self.insert_all_into_tree(index);

        index
    }

    pub fn split_search_trees_by_layer(&mut self) {
        if self.deterministic_limits {
            return;
        }

        for tree in self.search_tree_manager.trees_mut() {
            tree.tree.split_by_layer();
        }
    }

    fn insert_all_into_tree(&mut self, index: usize) {
        let items: Vec<Arc<Item>> = self.items().cloned().collect();

        for item in items {
            let shapes = self.search_tree_manager.trees()[index].calculate_tree_shapes(self, &item);
            let masks = shape_masks(self, &item, &shapes);
            self.search_tree_manager.trees_mut()[index].insert(item.id, shapes, &masks);
        }

        if !self.deterministic_limits {
            self.search_tree_manager.trees_mut()[index]
                .tree
                .split_by_layer();
        }
    }

    pub fn set_outline_keepout(&mut self, keepout_outside: bool, edge_pin_nets_cross: bool) {
        let Some(outline_item) = self.outline().cloned() else {
            return;
        };
        let Some(outline) = outline_item.board_outline() else {
            return;
        };
        let edge_pin_nets = if keepout_outside || edge_pin_nets_cross {
            outline.edge_pin_nets(self)
        } else {
            BTreeSet::new()
        };

        self.search_tree_manager_remove(outline_item.id);
        self.modify_item(outline_item.id, false, |item| {
            if let ItemKind::BoardOutline(outline) = &mut item.kind {
                outline.set_keepout(keepout_outside, edge_pin_nets_cross, edge_pin_nets);
            }
        });
        self.search_tree_manager_insert(outline_item.id);
    }

    pub fn update_outline_slices(&mut self) {
        let Some(outline_item) = self.outline().cloned() else {
            return;
        };
        let Some(outline) = outline_item.board_outline() else {
            return;
        };

        if outline.keepout_outside() || outline.edge_pin_nets_cross() {
            self.set_outline_keepout(outline.keepout_outside(), outline.edge_pin_nets_cross());

            return;
        }

        if outline.slices_up_to_date(&outline_item, self) {
            return;
        }

        self.search_tree_manager_remove(outline_item.id);
        outline.reset_slices();
        self.search_tree_manager_insert(outline_item.id);
    }

    pub fn overlapping_objects(&self, shape: &TileShape, layer: i32) -> ItemSet {
        self.search_tree_manager
            .default_tree()
            .overlapping_objects(self, shape, layer)
    }

    pub fn pick_items(&self, location: &Point, layer: i32) -> ItemSet {
        self.overlapping_objects(&TileShape::Box(TileShape::from_point(location)), layer)
    }

    pub fn insert_outline(
        &mut self,
        outline_shapes: Vec<PolylineShape>,
        clearance_class: usize,
    ) -> Arc<Item> {
        let item = self.new_item(
            &[],
            clearance_class,
            0,
            FixedState::SystemFixed,
            ItemKind::BoardOutline(BoardOutline::new(outline_shapes)),
        );

        self.insert_item(item)
    }

    pub fn insert_pin(
        &mut self,
        component_id: i32,
        pin_index: usize,
        net_numbers: &[i32],
        clearance_class: usize,
        fixed_state: FixedState,
    ) -> Arc<Item> {
        let item = self.new_item(
            net_numbers,
            clearance_class,
            component_id,
            fixed_state,
            ItemKind::Pin(Pin::new(pin_index)),
        );

        self.insert_item(item)
    }

    pub fn insert_trace_without_cleaning(
        &mut self,
        polyline: Polyline,
        layer: i32,
        half_width: i32,
        net_numbers: &[i32],
        clearance_class: usize,
        fixed_state: FixedState,
    ) -> Option<Arc<Item>> {
        if polyline.corner_count() < 2 {
            return None;
        }

        let layer = layer.max(0).min(self.layer_count() - 1);
        let item = self.new_item(
            net_numbers,
            clearance_class,
            0,
            fixed_state,
            ItemKind::PolylineTrace(PolylineTrace {
                polyline,
                layer,
                half_width,
            }),
        );
        let trace = item.trace().expect("trace item");

        if trace.first_corner() == trace.last_corner() && fixed_state < FixedState::UserFixed {
            return None;
        }

        let nets_normal = item.nets_normal();
        let item = self.insert_item(item);

        if nets_normal {
            self.max_trace_half_width = self.max_trace_half_width.max(half_width);
            self.min_trace_half_width = self.min_trace_half_width.min(half_width);
        }

        Some(item)
    }

    pub fn insert_trace(
        &mut self,
        polyline: Polyline,
        layer: i32,
        half_width: i32,
        net_numbers: &[i32],
        clearance_class: usize,
        fixed_state: FixedState,
    ) {
        if let Some(trace) = self.insert_trace_without_cleaning(
            polyline,
            layer,
            half_width,
            net_numbers,
            clearance_class,
            fixed_state,
        ) {
            let clip_shape = self.changed_area.as_ref().map(|a| a.area(layer));
            self.normalize_trace(trace.id, clip_shape.as_ref());
        }
    }

    pub fn insert_via(
        &mut self,
        padstack_id: i32,
        center: IntPoint,
        net_numbers: &[i32],
        clearance_class: usize,
        fixed_state: FixedState,
        attach_allowed: bool,
    ) -> Arc<Item> {
        let item = self.new_item(
            net_numbers,
            clearance_class,
            0,
            fixed_state,
            ItemKind::Via(Via::new(padstack_id, center, attach_allowed)),
        );
        let item = self.insert_item(item);
        let (from_layer, to_layer) = self
            .library
            .padstacks
            .as_ref()
            .and_then(|p| p.get(padstack_id))
            .map_or((0, -1), |p| (p.from_layer(), p.to_layer()));

        for layer in from_layer..=to_layer {
            for &net_number in net_numbers {
                self.split_traces(&Point::Int(center), layer, net_number);
            }
        }

        item
    }

    pub fn insert_obstacle_area(
        &mut self,
        kind: ObstacleKind,
        area: ObstacleArea,
        net_numbers: &[i32],
        clearance_class: usize,
        component_id: i32,
        fixed_state: FixedState,
    ) -> Arc<Item> {
        let kind = match kind {
            ObstacleKind::Obstacle => ItemKind::ObstacleArea(area),
            ObstacleKind::Via => ItemKind::ViaObstacleArea(area),
            ObstacleKind::Wire => ItemKind::WireObstacleArea(area),
            ObstacleKind::Component => ItemKind::ComponentObstacleArea(area),
        };
        let item = self.new_item(
            net_numbers,
            clearance_class,
            component_id,
            fixed_state,
            kind,
        );

        self.insert_item(item)
    }

    pub fn insert_simple_obstacle(
        &mut self,
        kind: ObstacleKind,
        area: Option<Area>,
        layer: i32,
        clearance_class: usize,
        fixed_state: FixedState,
    ) -> Option<Arc<Item>> {
        let area = ObstacleArea::new(area?, layer, Vector::ZERO, 0.0, false, None);

        Some(self.insert_obstacle_area(kind, area, &[], clearance_class, 0, fixed_state))
    }

    pub fn insert_component_outline(
        &mut self,
        outline: ComponentOutline,
        component_id: i32,
        fixed_state: FixedState,
    ) -> Option<Arc<Item>> {
        if !outline.relative_area.is_bounded() {
            return None;
        }

        let item = self.new_item(
            &[],
            0,
            component_id,
            fixed_state,
            ItemKind::ComponentOutline(outline),
        );

        Some(self.insert_item(item))
    }

    pub fn insert_conduction_area(
        &mut self,
        area: Option<Area>,
        layer: i32,
        net_numbers: &[i32],
        clearance_class: usize,
        is_obstacle: bool,
        fixed_state: FixedState,
    ) -> Option<Arc<Item>> {
        let area = ObstacleArea::new(area?, layer, Vector::ZERO, 0.0, false, None);
        let item = self.new_item(
            net_numbers,
            clearance_class,
            0,
            fixed_state,
            ItemKind::ConductionArea(ConductionArea { area, is_obstacle }),
        );

        Some(self.insert_item(item))
    }

    pub fn split_traces(&mut self, location: &Point, layer: i32, net_number: i32) -> bool {
        let picked: Vec<Arc<Item>> = self
            .pick_items(location, layer)
            .into_values()
            .filter(|i| i.trace().is_some())
            .collect();
        let Some(location_shape) =
            TileShape::Box(TileShape::from_point(location)).bounding_octagon()
        else {
            return false;
        };
        let mut trace_split = false;

        for trace in picked {
            if trace.contains_net(net_number)
                && self.split_trace(trace, Some(&location_shape)).len() != 1
            {
                trace_split = true;
            }
        }

        trace_split
    }

    pub fn normalize_all_traces(&mut self) -> bool {
        let mut result = false;
        let mut net_order: Vec<i32> = Vec::new();
        let mut traces_by_net: std::collections::HashMap<i32, Vec<i32>> =
            std::collections::HashMap::new();

        for item in self.items() {
            if item.trace().is_none() {
                continue;
            }

            for &net_number in &item.net_numbers {
                traces_by_net
                    .entry(net_number)
                    .or_insert_with(|| {
                        net_order.push(net_number);
                        Vec::new()
                    })
                    .push(item.id);
            }
        }

        for net_number in java_hash_map_order(&net_order) {
            let mut net_traces = traces_by_net.remove(&net_number).unwrap_or_default();
            let mut something_changed = true;
            let mut iteration_count = 0;

            while something_changed {
                iteration_count += 1;

                if iteration_count > MAX_NORMALIZE_ITERATIONS {
                    break;
                }

                something_changed = false;

                for &id in &net_traces {
                    if !self.is_on_board(id) {
                        continue;
                    }

                    if self.normalize_trace(id, None)
                        || (self.item(id).is_some_and(|i| !i.is_user_fixed())
                            && self.remove_if_cycle(id))
                    {
                        something_changed = true;
                        result = true;
                    }
                }

                if something_changed {
                    net_traces = self
                        .items()
                        .filter(|i| i.contains_net(net_number) && i.trace().is_some())
                        .map(|i| i.id)
                        .collect();
                }
            }
        }

        result
    }

    pub fn remove_if_cycle(&mut self, id: i32) -> bool {
        let Some(trace_item) = self.item(id).cloned() else {
            return false;
        };

        if trace_item.is_deletion_forbidden(self) || !trace_item.trace_is_cycle(self) {
            return false;
        }

        let mut connection_items = trace_item.connection_items(self, StopConnectionOption::None);

        if !connection_items.contains_key(&trace_item.key()) {
            return false;
        }

        self.keep_junction_vias(&mut connection_items);

        let trace = trace_item.trace().expect("trace item");
        let end_corners = [trace.first_corner(), trace.last_corner()];
        let tail_at_endpoint_before = end_corners.clone().map(|c| {
            self.trace_tail(&c, trace.layer, &trace_item.net_numbers)
                .is_some()
        });

        self.remove_items(&connection_items);

        for (corner, tail_before) in end_corners.iter().zip(tail_at_endpoint_before) {
            if tail_before {
                continue;
            }

            if let Some(tail) = self.trace_tail(corner, trace.layer, &trace_item.net_numbers) {
                let mut tail_items = tail.connection_items(self, StopConnectionOption::None);
                self.keep_junction_vias(&mut tail_items);
                self.remove_items(&tail_items);
            }
        }

        true
    }

    fn keep_junction_vias(&self, connection_items: &mut ItemSet) {
        let walked = connection_items.clone();

        connection_items.retain(|_, item| {
            !(item.is_via()
                && item
                    .normal_contacts(self)
                    .keys()
                    .any(|k| !walked.contains_key(k)))
        });
    }

    pub fn trace_tail(
        &self,
        location: &Point,
        layer: i32,
        net_numbers: &[i32],
    ) -> Option<Arc<Item>> {
        let point_shape = TileShape::Box(TileShape::from_point(location));

        for current in self.overlapping_objects(&point_shape, layer).values() {
            let Some(trace) = current.trace() else {
                continue;
            };

            if !current.nets_equal(net_numbers) || current.trace_has_interior_contacts(self) {
                continue;
            }

            if trace.first_corner() == *location && current.trace_start_contacts(self).is_empty() {
                return Some(Arc::clone(current));
            }

            if trace.last_corner() == *location && current.trace_end_contacts(self).is_empty() {
                return Some(Arc::clone(current));
            }
        }

        None
    }
}

pub fn java_hash_map_order(keys_in_insertion_order: &[i32]) -> Vec<i32> {
    java_hash_map_positions(keys_in_insertion_order)
        .into_iter()
        .map(|position| keys_in_insertion_order[position])
        .collect()
}

pub fn java_hash_map_positions(hashes_in_insertion_order: &[i32]) -> Vec<usize> {
    let mut capacity: usize = 16;

    while hashes_in_insertion_order.len() > capacity * 3 / 4 {
        capacity *= 2;
    }

    let mut ordered: Vec<(usize, usize)> = hashes_in_insertion_order
        .iter()
        .enumerate()
        .map(|(position, &key)| {
            let hash = key ^ ((key as u32) >> 16) as i32;

            ((hash as u32 as usize) & (capacity - 1), position)
        })
        .collect();
    ordered.sort_unstable();

    ordered.into_iter().map(|(_, position)| position).collect()
}

impl BasicBoard {
    pub fn clearance_value(&self, class1: i32, class2: i32, layer: i32) -> i32 {
        self.rules
            .clearance_matrix
            .value(class1, class2, layer, true)
    }

    pub fn overlapping_items_with_clearance(
        &self,
        shape: &TileShape,
        layer: i32,
        ignore_net_nos: &[i32],
        clearance_class: i32,
    ) -> ItemSet {
        let mut result = ItemSet::new();

        for entry in self
            .search_tree_manager
            .default_tree()
            .overlapping_tree_entries_with_clearance(
                self,
                shape,
                layer,
                ignore_net_nos,
                clearance_class,
            )
        {
            insert_into(&mut result, &entry.item);
        }

        result
    }

    pub fn check_trace_shape(
        &self,
        shape: &TileShape,
        layer: i32,
        net_numbers: &[i32],
        clearance_class: i32,
        contact_pins: Option<&ItemSet>,
    ) -> bool {
        if !shape.is_contained_in(&self.bounding_box) {
            return false;
        }

        let entries = self
            .search_tree_manager
            .default_tree()
            .overlapping_tree_entries_with_clearance(self, shape, layer, &[], clearance_class);

        for entry in entries {
            let current_item = &entry.item;

            if let Some(pins) = contact_pins {
                if pins.contains_key(&current_item.key()) {
                    continue;
                }

                if current_item.is_pin() {
                    return false;
                }
            }

            let mut is_obstacle = true;

            if let ItemKind::BoardOutline(outline) = &current_item.kind {
                is_obstacle =
                    !outline.exempts_trace(current_item, self, entry.shape_index, net_numbers);
            } else {
                for &net in net_numbers {
                    if !current_item.is_trace_obstacle_at(self, net, entry.shape_index) {
                        is_obstacle = false;
                    }
                }
            }

            if is_obstacle
                && current_item.trace().is_some()
                && let Some(pins) = contact_pins
            {
                let mut intersection: Option<TileShape> = None;

                for pin in pins.values() {
                    if pin.net_count() <= 1 || !pin.shares_net(current_item) {
                        continue;
                    }

                    if intersection.is_none() {
                        let obstacle_trace_shape = self
                            .search_tree_manager
                            .default_tree()
                            .tree_shape(self, current_item, entry.shape_index);
                        intersection = obstacle_trace_shape.map(|s| shape.intersection(&s));
                    }

                    let pin_shape = pin.drill_tree_shape_on_layer(self, layer);

                    if let (Some(pin_shape), Some(intersection)) = (pin_shape, &intersection)
                        && pin_shape.contains_approx(intersection)
                    {
                        is_obstacle = false;
                        break;
                    }
                }
            }

            if is_obstacle {
                return false;
            }
        }

        true
    }

    pub fn check_polyline_trace(
        &mut self,
        polyline: &Polyline,
        layer: i32,
        pen_half_width: i32,
        net_numbers: &[i32],
        clearance_class: usize,
    ) -> bool {
        let tmp_trace = Item {
            id: self.id_generator.new_id(),
            net_numbers: net_numbers.to_vec(),
            clearance_class,
            fixed_state: FixedState::Unfixed,
            component_id: 0,
            kind: ItemKind::PolylineTrace(PolylineTrace {
                polyline: polyline.clone(),
                layer,
                half_width: pen_half_width,
            }),
        };
        let contact_pins = self.touching_pins_at_end_corners(&tmp_trace);
        let tree = self.search_tree_manager.default_tree();

        for i in 0..tmp_trace.tile_shape_count(self) {
            let Some(shape) = tree.tree_shape(self, &tmp_trace, i) else {
                continue;
            };

            if !self.check_trace_shape(
                &shape,
                layer,
                net_numbers,
                clearance_class as i32,
                Some(&contact_pins),
            ) {
                return false;
            }
        }

        true
    }

    pub fn touching_pins_at_end_corners(&self, trace_item: &Item) -> ItemSet {
        let mut result = ItemSet::new();
        let Some(trace) = trace_item.trace() else {
            return result;
        };
        let compensated_half_width = trace.half_width
            + self
                .search_tree_manager
                .default_tree()
                .clearance_compensation_value(self, trace_item.clearance_class as i32, trace.layer);

        for end_point in [trace.first_corner(), trace.last_corner()] {
            let octagon = end_point
                .surrounding_octagon()
                .enlarge(f64::from(compensated_half_width));
            let overlaps = self.overlapping_items_with_clearance(
                &TileShape::Octagon(octagon),
                trace.layer,
                &[],
                trace_item.clearance_class as i32,
            );

            for item in overlaps.values() {
                if item.is_pin() && item.shares_net(trace_item) {
                    insert_into(&mut result, item);
                }
            }
        }

        result
    }
}

impl BasicBoard {
    pub fn cached_normal_contacts(&self, item: &Item) -> Arc<ItemSet> {
        let on_board = self
            .item(item.id)
            .is_some_and(|i| std::ptr::eq(Arc::as_ptr(i), item));

        if !on_board {
            return Arc::new(item.normal_contacts(self));
        }

        let version = self.item_list.content_version();

        {
            let mut cache = self.normal_contact_cache.lock();

            if cache.0 != version {
                *cache = (version, HashMap::new());
            }

            if let Some(contacts) = cache.1.get(&item.id) {
                return Arc::clone(contacts);
            }
        }

        let contacts = Arc::new(item.normal_contacts(self));
        self.normal_contact_cache
            .lock()
            .1
            .insert(item.id, Arc::clone(&contacts));

        contacts
    }

    pub fn fracture_result(&self, area: &Item) -> Arc<PlaneFractureResult> {
        let version = self.item_list.content_version();

        if let Some((cached_version, result)) = self.fracture_cache.lock().get(&area.id)
            && *cached_version == version
        {
            return Arc::clone(result);
        }

        let contacts = area.conduction_area_normal_contacts(self);
        let result = Arc::new(evaluate_fracture(self, area, &contacts));
        self.fracture_cache
            .lock()
            .insert(area.id, (version, Arc::clone(&result)));

        result
    }
}

pub fn shape_masks(board: &BasicBoard, item: &Item, shapes: &[Option<TileShape>]) -> Vec<u64> {
    let mut masks: Vec<u64> = (0..shapes.len())
        .map(|i| layer_mask(item.shape_layer(board, i)))
        .collect();

    if item.is_drill_item() {
        let at_center = item.drill_center_point(board).and_then(|center| {
            shapes
                .iter()
                .position(|shape| shape.as_ref().is_some_and(|s| s.contains(&center)))
        });
        let marked = at_center.map_or(0..masks.len(), |i| i..i + 1);

        for mask in &mut masks[marked] {
            *mask |= DRILL_MASK;
        }
    }

    masks
}
