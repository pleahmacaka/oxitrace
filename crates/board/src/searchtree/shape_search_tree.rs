// ported from: board/searchtree/ShapeSearchTree.java

use rustc_hash::FxHashMap;
use std::cmp::Ordering;
use std::sync::Arc;

use oxitrace_geometry::{
    BoundingDirections, Circle, FloatPoint, IntOctagon, Point, Polyline, PolylineShapeOps,
    RegularTileShape, Shape, TileShape,
};

use super::exact_copper::ExactCopper;
use crate::datastructures::min_area_tree::{layer_mask, regular_intersects};
use crate::datastructures::{MinAreaTree, TreeNodeId, TreeNodeKind};
use crate::facade::BasicBoard;
use crate::items::{Item, ItemKind, ItemSet, insert_into};
use crate::rules::BoardRules;
use crate::structure::{AngleRestriction, Unit};

const DRILL_HOLE_CLEARANCE_MARGIN: f64 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeVariant {
    Plain,
    FortyfiveDegree,
    NinetyDegree,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TreeObjectKind {
    Room,
    Item,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TreeObject(pub i32, pub TreeObjectKind);

impl TreeObject {
    pub fn item(id: i32) -> TreeObject {
        TreeObject(id, TreeObjectKind::Item)
    }

    pub fn room(id: i32) -> TreeObject {
        TreeObject(id, TreeObjectKind::Room)
    }

    pub fn item_id(self) -> Option<i32> {
        (self.1 == TreeObjectKind::Item).then_some(self.0)
    }

    pub fn room_id(self) -> Option<i32> {
        (self.1 == TreeObjectKind::Room).then_some(self.0)
    }
}

impl Ord for TreeObject {
    fn cmp(&self, other: &TreeObject) -> Ordering {
        self.1.cmp(&other.1).then(other.0.cmp(&self.0))
    }
}

impl PartialOrd for TreeObject {
    fn partial_cmp(&self, other: &TreeObject) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TreeHit {
    pub object: TreeObject,
    pub shape_index: usize,
}

#[derive(Clone, Debug)]
struct RoomEntry {
    shape: TileShape,
    layer: i32,
    leaf: Option<TreeNodeId>,
}

#[derive(Clone, Debug)]
pub struct TreeEntry {
    pub item: Arc<Item>,
    pub shape_index: usize,
}

#[derive(Clone, Debug, Default)]
struct ItemEntries {
    shapes: Vec<Option<TileShape>>,
    leaves: Option<Vec<Option<TreeNodeId>>>,
}

#[derive(Clone, Debug)]
pub struct ShapeSearchTree {
    pub tree: MinAreaTree<TreeObject>,
    pub variant: TreeVariant,
    pub compensated_clearance_class: i32,
    entries: FxHashMap<i32, Arc<ItemEntries>>,
    rooms: FxHashMap<i32, RoomEntry>,
}

impl ShapeSearchTree {
    pub fn new(variant: TreeVariant, compensated_clearance_class: i32) -> ShapeSearchTree {
        let directions = match variant {
            TreeVariant::NinetyDegree => BoundingDirections::Orthogonal,
            _ => BoundingDirections::FortyfiveDegree,
        };

        ShapeSearchTree {
            tree: MinAreaTree::new(directions),
            variant,
            compensated_clearance_class,
            entries: FxHashMap::default(),
            rooms: FxHashMap::default(),
        }
    }

    pub fn is_clearance_compensation_used(&self) -> bool {
        self.compensated_clearance_class > 0
    }

    pub fn clearance_compensation_value(
        &self,
        board: &BasicBoard,
        clearance_class: i32,
        layer: i32,
    ) -> i32 {
        if clearance_class <= 0 {
            return 0;
        }

        let matrix = &board.rules.clearance_matrix;
        let result = matrix.value(
            clearance_class,
            self.compensated_clearance_class,
            layer,
            false,
        ) - matrix
            .clearance_compensation_value(self.compensated_clearance_class, layer);

        result.max(0)
    }

    pub fn has_entries(&self, id: i32) -> bool {
        self.entries.contains_key(&id)
    }

    pub fn has_leaves(&self, id: i32) -> bool {
        self.entries.get(&id).is_some_and(|e| e.leaves.is_some())
    }

    pub fn leaves(&self, id: i32) -> Option<&[Option<TreeNodeId>]> {
        self.entries.get(&id)?.leaves.as_deref()
    }

    pub fn tree_shape_count(&self, board: &BasicBoard, item: &Item) -> usize {
        match self.entries.get(&item.id) {
            Some(entries) => entries.shapes.len(),
            None => self.calculate_tree_shapes(board, item).len(),
        }
    }

    pub fn tree_shape(&self, board: &BasicBoard, item: &Item, index: usize) -> Option<TileShape> {
        match self.entries.get(&item.id) {
            Some(entries) => entries.shapes.get(index).cloned().flatten(),
            None => self
                .calculate_tree_shapes(board, item)
                .into_iter()
                .nth(index)
                .flatten(),
        }
    }

    pub fn stored_shape(&self, id: i32, index: usize) -> Option<&TileShape> {
        self.entries.get(&id)?.shapes.get(index)?.as_ref()
    }

    pub(crate) fn insert(&mut self, id: i32, shapes: Vec<Option<TileShape>>, masks: &[u64]) {
        let leaves = if shapes.is_empty() {
            None
        } else {
            Some(
                shapes
                    .iter()
                    .enumerate()
                    .map(|(i, s)| {
                        s.as_ref().and_then(|s| {
                            let mask = masks.get(i).copied().unwrap_or(u64::MAX);

                            self.tree.insert_shape(TreeObject::item(id), i, s, mask)
                        })
                    })
                    .collect(),
            )
        };

        self.entries
            .insert(id, Arc::new(ItemEntries { shapes, leaves }));
    }

    pub(crate) fn remove(&mut self, id: i32) {
        if let Some(entries) = self.entries.remove(&id)
            && let Some(leaves) = &entries.leaves
        {
            self.tree.remove(leaves);
        }
    }

    pub fn change_item_shape(&mut self, id: i32, shape_index: usize, new_shape: TileShape) {
        let Some(mut entries) = self.entries.remove(&id).map(Arc::unwrap_or_clone) else {
            return;
        };

        if shape_index < entries.shapes.len() {
            let mut leaves = entries
                .leaves
                .take()
                .unwrap_or_else(|| vec![None; entries.shapes.len()]);
            let mask = self.leaves_mask(&leaves[shape_index..=shape_index]);
            self.remove_leaf(leaves[shape_index]);
            leaves[shape_index] =
                self.tree
                    .insert_shape(TreeObject::item(id), shape_index, &new_shape, mask);
            entries.shapes[shape_index] = Some(new_shape);
            entries.leaves = Some(leaves);
        }

        self.entries.insert(id, Arc::new(entries));
    }

    pub(crate) fn clear_entries(&mut self, id: i32) {
        self.entries.remove(&id);
    }

    pub fn insert_room(&mut self, id: i32, shape: TileShape, layer: i32) {
        let leaf = self
            .tree
            .insert_transient(TreeObject::room(id), &shape, layer_mask(layer));
        self.rooms.insert(id, RoomEntry { shape, layer, leaf });
    }

    pub fn remove_room(&mut self, id: i32) {
        if let Some(entry) = self.rooms.remove(&id)
            && let Some(leaf) = entry.leaf
        {
            self.tree.remove_leaf(leaf);
        }
    }

    pub fn object_shape(
        &self,
        board: &BasicBoard,
        object: TreeObject,
        index: usize,
    ) -> Option<TileShape> {
        match object.1 {
            TreeObjectKind::Room => self.rooms.get(&object.0).map(|r| r.shape.clone()),
            TreeObjectKind::Item => self.tree_shape(board, board.item(object.0)?, index),
        }
    }

    pub fn object_layer(&self, board: &BasicBoard, object: TreeObject, index: usize) -> i32 {
        match object.1 {
            TreeObjectKind::Room => self.rooms.get(&object.0).map_or(-1, |r| r.layer),
            TreeObjectKind::Item => board
                .item(object.0)
                .map_or(-1, |item| item.shape_layer(board, index)),
        }
    }

    fn insert_leaf(
        &mut self,
        id: i32,
        index: usize,
        shapes: &[Option<TileShape>],
        mask: u64,
    ) -> Option<TreeNodeId> {
        let shape = shapes.get(index)?.as_ref()?;

        self.tree
            .insert_shape(TreeObject::item(id), index, shape, mask)
    }

    fn leaves_mask(&self, leaves: &[Option<TreeNodeId>]) -> u64 {
        leaves
            .iter()
            .flatten()
            .filter(|&&leaf| self.tree.nodes.get(leaf).is_some_and(Option::is_some))
            .map(|&leaf| self.tree.node(leaf).mask)
            .reduce(|a, b| a | b)
            .unwrap_or(u64::MAX)
    }

    fn relabel_leaf(&mut self, leaf: Option<TreeNodeId>, id: i32, index: usize) {
        if let Some(leaf) = leaf
            && let TreeNodeKind::Leaf {
                object,
                shape_index_in_object,
            } = &mut self.tree.node_mut(leaf).kind
        {
            *object = TreeObject::item(id);
            *shape_index_in_object = index;
        }
    }

    fn remove_leaf(&mut self, leaf: Option<TreeNodeId>) {
        if let Some(leaf) = leaf {
            self.tree.remove_leaf(leaf);
        }
    }

    pub fn offset_shape(
        &self,
        polyline: &Polyline,
        half_width: i32,
        no: usize,
    ) -> Option<TileShape> {
        match self.variant {
            TreeVariant::NinetyDegree => (no + 3 <= polyline.lines.len())
                .then(|| TileShape::Box(polyline.offset_box(half_width, no))),
            _ => polyline.offset_shape(half_width, no),
        }
    }

    pub fn offset_shapes(
        &self,
        polyline: &Polyline,
        half_width: i32,
        from_no: i32,
        to_no: usize,
    ) -> Vec<TileShape> {
        let from_no = from_no.max(0) as usize;

        match self.variant {
            TreeVariant::NinetyDegree => {
                let to_no = to_no.min(polyline.lines.len() - 1);

                (from_no..to_no.saturating_sub(1))
                    .map(|j| TileShape::Box(polyline.offset_box(half_width, j)))
                    .collect()
            }
            _ => polyline.offset_shapes_between(half_width, from_no, to_no),
        }
    }

    pub fn calculate_tree_shapes(&self, board: &BasicBoard, item: &Item) -> Vec<Option<TileShape>> {
        match &item.kind {
            ItemKind::Pin(_) | ItemKind::Via(_) => self.drill_tree_shapes(board, item),
            ItemKind::PolylineTrace(trace) => {
                let offset_width = trace.half_width
                    + self.clearance_compensation_value(
                        board,
                        item.clearance_class as i32,
                        trace.layer,
                    );

                (0..trace.tile_shape_count())
                    .map(|i| self.offset_shape(&trace.polyline, offset_width, i))
                    .collect()
            }
            ItemKind::ObstacleArea(_)
            | ItemKind::ViaObstacleArea(_)
            | ItemKind::WireObstacleArea(_)
            | ItemKind::ComponentObstacleArea(_)
            | ItemKind::ConductionArea(_) => {
                self.regularize(self.obstacle_tree_shapes(board, item))
            }
            ItemKind::ComponentOutline(_) => Vec::new(),
            ItemKind::BoardOutline(outline) if outline.keepout_outside() => {
                let tiles = outline.keepout_tiles(board);
                let mut result = Vec::new();

                for layer in 0..board.layer_count() {
                    let compensation = self.clearance_compensation_value(
                        board,
                        item.clearance_class as i32,
                        layer,
                    );

                    result.extend(
                        tiles
                            .iter()
                            .map(|tile| Some(tile.enlarge(f64::from(compensation)))),
                    );
                }

                self.regularize(result)
            }
            ItemKind::BoardOutline(outline) => {
                let mut result = Vec::new();
                let half_width = outline.half_width();

                for layer in 0..board.layer_count() {
                    let compensation = self.clearance_compensation_value(
                        board,
                        item.clearance_class as i32,
                        layer,
                    );

                    for line_index in 0..outline.line_count() {
                        let line_shape = outline.line_shape(line_index, half_width + compensation);

                        result.extend(outline.split_line(
                            item,
                            board,
                            line_index,
                            line_shape.as_ref(),
                            half_width + compensation,
                        ));
                    }
                }

                self.regularize(result)
            }
        }
    }

    fn regularize(&self, shapes: Vec<Option<TileShape>>) -> Vec<Option<TileShape>> {
        match self.variant {
            TreeVariant::Plain => shapes,
            TreeVariant::FortyfiveDegree => shapes
                .into_iter()
                .map(|s| s.and_then(|s| s.bounding_octagon()).map(TileShape::Octagon))
                .collect(),
            TreeVariant::NinetyDegree => shapes
                .into_iter()
                .map(|s| s.map(|s| TileShape::Box(s.bounding_box())))
                .collect(),
        }
    }

    fn obstacle_tree_shapes(&self, board: &BasicBoard, item: &Item) -> Vec<Option<TileShape>> {
        let Some(area) = item.obstacle_area() else {
            return Vec::new();
        };
        let Some(convex_shapes) = area.split_to_convex(item, board) else {
            return Vec::new();
        };
        let mut max_tree_shape_width = 50000.0;

        if board.communication.host_cad_exists() {
            max_tree_shape_width =
                (500.0 * board.communication.resolution_in(Unit::Mil)).min(max_tree_shape_width);
        }

        let mut result = Vec::new();

        for convex_shape in convex_shapes {
            let offset_width =
                self.clearance_compensation_value(board, item.clearance_class as i32, area.layer);
            let enlarged = convex_shape.enlarge(f64::from(offset_width));

            result.extend(
                enlarged
                    .divide_into_sections(max_tree_shape_width)
                    .into_iter()
                    .map(Some),
            );
        }

        result
    }

    fn drill_tree_shapes(&self, board: &BasicBoard, item: &Item) -> Vec<Option<TileShape>> {
        (0..item.tile_shape_count(board))
            .map(|i| {
                let current_shape = item
                    .drill_shape(board, i)
                    .or_else(|| self.drill_hole_obstacle(board, item))?;
                let layer = item.shape_layer(board, i);
                let offset_width =
                    self.clearance_compensation_value(board, item.clearance_class as i32, layer)
                        + self.drill_hole_clearance_delta(board, item, &current_shape, layer);

                match self.variant {
                    TreeVariant::Plain => {
                        let tile = match board.rules.trace_angle_restriction() {
                            AngleRestriction::NinetyDegree => {
                                TileShape::Box(current_shape.bounding_box())
                            }
                            AngleRestriction::FortyfiveDegree => {
                                TileShape::Octagon(current_shape.bounding_octagon()?)
                            }
                            AngleRestriction::None => current_shape.bounding_tile(),
                        };

                        Some(tile.enlarge(f64::from(offset_width)))
                    }
                    TreeVariant::FortyfiveDegree => {
                        let mut tile = TileShape::Octagon(current_shape.bounding_octagon()?);

                        if tile.is_int_box() {
                            tile = TileShape::Box(current_shape.bounding_box());
                        }

                        tile.offset(f64::from(offset_width))
                            .bounding_octagon()
                            .map(TileShape::Octagon)
                    }
                    TreeVariant::NinetyDegree => Some(TileShape::Box(
                        current_shape.bounding_box().offset(f64::from(offset_width)),
                    )),
                }
            })
            .collect()
    }

    fn drill_hole_obstacle(&self, board: &BasicBoard, item: &Item) -> Option<Shape> {
        if board.rules.hole_clearance() <= 0 {
            return None;
        }

        let drill_radius = item.padstack(board)?.drill_radius();

        if drill_radius <= 0.0 {
            return None;
        }

        let center = item.drill_center(board)?;

        Some(Shape::Circle(Circle::new(
            center,
            drill_radius.ceil() as i32,
        )))
    }

    pub(crate) fn drill_hole_clearance_delta(
        &self,
        board: &BasicBoard,
        item: &Item,
        shape: &Shape,
        layer: i32,
    ) -> i32 {
        let hole_clearance = board.rules.hole_clearance();
        let Some(padstack) = item.padstack(board) else {
            return 0;
        };

        if hole_clearance <= 0 {
            return 0;
        }

        let drill_radius = padstack.drill_radius();

        if drill_radius <= 0.0 {
            return 0;
        }

        let copper_radius = if padstack.hole_only {
            drill_radius
        } else {
            let center = item
                .drill_center_point(board)
                .map_or(FloatPoint::ZERO, |c| c.to_float());
            let radius = shape.border_distance(center);

            if radius <= 0.0 {
                padstack.shape(layer).map_or(drill_radius, |s| {
                    s.shape().border_distance(FloatPoint::ZERO)
                })
            } else {
                radius
            }
        };
        let clearance_class = if self.compensated_clearance_class > 0 {
            self.compensated_clearance_class
        } else {
            BoardRules::default_clearance_class()
        };
        let copper_clearance = board.rules.clearance_matrix.value(
            item.clearance_class as i32,
            clearance_class,
            layer,
            false,
        );

        let delta = (drill_radius + f64::from(hole_clearance) + DRILL_HOLE_CLEARANCE_MARGIN
            - copper_radius
            - f64::from(copper_clearance))
        .ceil() as i32;

        delta.max(0)
    }

    pub fn overlapping_tree_entries(
        &self,
        board: &BasicBoard,
        shape: &TileShape,
        layer: i32,
        ignore_net_nos: &[i32],
    ) -> Vec<TreeEntry> {
        let mut result = Vec::new();
        self.overlapping_tree_entries_into(board, shape, layer, ignore_net_nos, true, &mut result);

        result
    }

    pub fn any_overlapping_item(
        &self,
        board: &BasicBoard,
        shape: &TileShape,
        mask: u64,
        mut accept: impl FnMut(&Arc<Item>) -> bool,
    ) -> bool {
        let Some(bounds) = shape.bounding_shape(self.tree.bounding_directions) else {
            return false;
        };
        let is_45_degree = matches!(shape, TileShape::Octagon(_));
        let mut leaves = Vec::new();
        self.tree
            .collect_overlaps_masked(&bounds, mask, &mut leaves);

        leaves.into_iter().any(|leaf| {
            let (TreeObject(id, kind), shape_index) = self.tree.leaf(leaf);

            matches!(kind, TreeObjectKind::Item)
                && board.item(id).is_some_and(&mut accept)
                && self.stored_shape(id, shape_index).is_some_and(|s| {
                    (is_45_degree && matches!(s, TileShape::Octagon(_))) || s.intersects_tile(shape)
                })
        })
    }

    pub fn overlapping_rooms(&self, shape: &TileShape) -> Vec<i32> {
        let Some(bounds) = shape.bounding_shape(self.tree.bounding_directions) else {
            return Vec::new();
        };
        let mut leaves = Vec::new();
        self.tree.collect_transient_overlaps(&bounds, &mut leaves);

        leaves
            .into_iter()
            .filter_map(|leaf| self.tree.leaf(leaf).0.room_id())
            .filter(|id| {
                self.rooms
                    .get(id)
                    .is_some_and(|room| room.shape.intersects_tile(shape))
            })
            .collect()
    }

    pub fn overlapping_hits(
        &self,
        board: &BasicBoard,
        shape: &TileShape,
        layer: i32,
        ignore_net_nos: &[i32],
        in_leaf_order: bool,
    ) -> Vec<TreeHit> {
        let Some(bounds) = shape.bounding_shape(self.tree.bounding_directions) else {
            return Vec::new();
        };
        let is_45_degree = matches!(shape, TileShape::Octagon(_));
        let mut leaves = Vec::new();
        self.tree
            .collect_overlaps_masked(&bounds, layer_mask(layer), &mut leaves);

        let mut kept = Vec::with_capacity(leaves.len());

        for leaf in leaves {
            let (object, shape_index) = self.tree.leaf(leaf);
            let current_shape = match object.1 {
                TreeObjectKind::Item => {
                    let Some(item) = board.item(object.0) else {
                        continue;
                    };

                    if layer >= 0 && item.shape_layer(board, shape_index) != layer {
                        continue;
                    }

                    if ignore_net_nos.iter().any(|&n| !item.is_obstacle_for_net(n)) {
                        continue;
                    }

                    self.stored_shape(object.0, shape_index)
                }
                TreeObjectKind::Room => {
                    let Some(room) = self.rooms.get(&object.0) else {
                        continue;
                    };

                    if layer >= 0 && room.layer != layer {
                        continue;
                    }

                    Some(&room.shape)
                }
            };
            let Some(current_shape) = current_shape else {
                continue;
            };

            if (is_45_degree && matches!(current_shape, TileShape::Octagon(_)))
                || current_shape.intersects_tile(shape)
            {
                kept.push(leaf);
            }
        }

        if in_leaf_order {
            kept.sort_by(|&a, &b| self.tree.compare_leaves(a, b));
        }

        kept.into_iter()
            .map(|leaf| {
                let (object, shape_index) = self.tree.leaf(leaf);

                TreeHit {
                    object,
                    shape_index,
                }
            })
            .collect()
    }

    fn overlapping_tree_entries_into(
        &self,
        board: &BasicBoard,
        shape: &TileShape,
        layer: i32,
        ignore_net_nos: &[i32],
        in_leaf_order: bool,
        result: &mut Vec<TreeEntry>,
    ) {
        for hit in self.overlapping_hits(board, shape, layer, ignore_net_nos, in_leaf_order) {
            if let Some(item) = hit.object.item_id().and_then(|id| board.item(id)) {
                result.push(TreeEntry {
                    item: Arc::clone(item),
                    shape_index: hit.shape_index,
                });
            }
        }
    }

    pub fn overlapping_objects(
        &self,
        board: &BasicBoard,
        shape: &TileShape,
        layer: i32,
    ) -> ItemSet {
        let mut entries = Vec::new();
        self.overlapping_tree_entries_into(board, shape, layer, &[], false, &mut entries);

        let mut result = ItemSet::new();

        for entry in &entries {
            insert_into(&mut result, &entry.item);
        }

        result
    }

    pub fn overlapping_objects_with_point_in(
        &self,
        board: &BasicBoard,
        area: &Item,
        layer: i32,
        points: impl Fn(&Item) -> Option<Vec<Point>>,
        by_shape: impl Fn(&Item) -> bool,
    ) -> Option<ItemSet> {
        let area_leaves = self.leaves(area.id)?;
        let mut area_bounds = None;

        for leaf in area_leaves.iter().flatten() {
            let bounds = self.tree.node(*leaf).bounding_shape;
            area_bounds = Some(match area_bounds {
                None => bounds,
                Some(current) => bounds.union(&current),
            });
        }

        let mut result = ItemSet::new();
        let Some(area_bounds) = area_bounds else {
            return Some(result);
        };
        let mut leaves = Vec::new();
        self.tree.collect_overlaps(&area_bounds, &mut leaves);

        for leaf in leaves {
            let (object, shape_index) = self.tree.leaf(leaf);
            let Some(id) = object.item_id() else {
                continue;
            };
            let Some(current) = board.item(id) else {
                continue;
            };

            if (layer >= 0 && current.shape_layer(board, shape_index) != layer)
                || result.contains_key(&current.key())
            {
                continue;
            }

            let leaf_bounds = self.tree.node(leaf).bounding_shape;

            if by_shape(current) {
                let Some(object_shape) = self.stored_shape(id, shape_index) else {
                    continue;
                };
                let mut point_leaves = Vec::new();
                self.tree.collect_overlaps(&leaf_bounds, &mut point_leaves);

                for area_leaf in point_leaves {
                    let (area_object, area_index) = self.tree.leaf(area_leaf);

                    if area_object == TreeObject::item(area.id)
                        && self
                            .stored_shape(area.id, area_index)
                            .is_some_and(|s| s.intersection(object_shape).dimension() == 2)
                    {
                        insert_into(&mut result, current);
                        break;
                    }
                }

                continue;
            }

            let Some(object_points) = points(current) else {
                continue;
            };

            'search: for point in &object_points {
                let Some(point_bounds) = TileShape::Box(point.surrounding_box())
                    .bounding_shape(self.tree.bounding_directions)
                else {
                    continue;
                };
                let mut point_leaves = Vec::new();
                self.tree.collect_overlaps(&point_bounds, &mut point_leaves);

                for area_leaf in point_leaves {
                    let (area_object, area_index) = self.tree.leaf(area_leaf);

                    if area_object != TreeObject::item(area.id)
                        || !regular_intersects(
                            &leaf_bounds,
                            &self.tree.node(area_leaf).bounding_shape,
                        )
                    {
                        continue;
                    }

                    let Some(area_shape) = self.stored_shape(area.id, area_index) else {
                        continue;
                    };

                    if !area_shape.contains(point) {
                        continue;
                    }

                    let Some(leaf_shape) = self.stored_shape(id, shape_index) else {
                        continue;
                    };

                    if (matches!(area_shape, TileShape::Octagon(_))
                        && matches!(leaf_shape, TileShape::Octagon(_)))
                        || leaf_shape.intersects_tile(area_shape)
                    {
                        insert_into(&mut result, current);
                        break 'search;
                    }
                }
            }
        }

        Some(result)
    }

    pub(crate) fn merge_entries_in_front(
        &mut self,
        from_trace: &Item,
        to_trace: &Item,
        joined_polyline: &Polyline,
        from_entry_no: i32,
        to_entry_no: usize,
        link_half_width: i32,
    ) {
        let from = from_trace.trace().expect("trace item");
        let to = to_trace.trace().expect("trace item");
        let change_order = from.first_corner() == to.first_corner();
        let from_shape_count_minus_1 = from.tile_shape_count() - 1;
        let remove_no = if change_order {
            0
        } else {
            from_shape_count_minus_1
        };
        let from_entries = self
            .entries
            .remove(&from_trace.id)
            .map(Arc::unwrap_or_clone)
            .unwrap_or_default();
        let to_entries = self
            .entries
            .remove(&to_trace.id)
            .map(Arc::unwrap_or_clone)
            .unwrap_or_default();
        let from_leaves = from_entries.leaves.unwrap_or_default();
        let to_leaves = to_entries.leaves.unwrap_or_default();
        let mask = self.leaves_mask(&from_leaves) | self.leaves_mask(&to_leaves);

        self.remove_leaf(from_leaves[remove_no]);
        self.remove_leaf(to_leaves[0]);

        let link_shapes =
            self.offset_shapes(joined_polyline, link_half_width, from_entry_no, to_entry_no);
        let new_shape_count = from_leaves.len() + link_shapes.len() + to_leaves.len() - 2;
        let mut new_leaves = vec![None; new_shape_count];
        let mut new_shapes = vec![None; new_shape_count];

        for i in 0..from_shape_count_minus_1 {
            let from_no = if change_order {
                from_shape_count_minus_1 - i
            } else {
                i
            };
            new_shapes[i] = from_entries.shapes.get(from_no).cloned().flatten();
            new_leaves[i] = from_leaves[from_no];
            self.relabel_leaf(new_leaves[i], to_trace.id, i);
        }

        for (i, &leaf) in to_leaves.iter().enumerate().skip(1) {
            let current = from_shape_count_minus_1 + link_shapes.len() + i - 1;
            new_shapes[current] = to_entries.shapes.get(i).cloned().flatten();
            new_leaves[current] = leaf;
            self.relabel_leaf(new_leaves[current], to_trace.id, current);
        }

        for (i, link) in link_shapes.iter().enumerate() {
            new_shapes[from_shape_count_minus_1 + i] = Some(link.clone());
        }

        for i in 0..link_shapes.len() {
            let current = from_shape_count_minus_1 + i;
            new_leaves[current] = self.insert_leaf(to_trace.id, current, &new_shapes, mask);
        }

        self.entries.insert(
            to_trace.id,
            Arc::new(ItemEntries {
                shapes: new_shapes,
                leaves: Some(new_leaves),
            }),
        );
    }

    pub(crate) fn merge_entries_at_end(
        &mut self,
        from_trace: &Item,
        to_trace: &Item,
        joined_polyline: &Polyline,
        from_entry_no: i32,
        to_entry_no: usize,
        link_half_width: i32,
    ) {
        let from = from_trace.trace().expect("trace item");
        let to = to_trace.trace().expect("trace item");
        let change_order = from.last_corner() == to.last_corner();
        let from_entries = self
            .entries
            .remove(&from_trace.id)
            .map(Arc::unwrap_or_clone)
            .unwrap_or_default();
        let to_entries = self
            .entries
            .remove(&to_trace.id)
            .map(Arc::unwrap_or_clone)
            .unwrap_or_default();
        let from_leaves = from_entries.leaves.unwrap_or_default();
        let to_leaves = to_entries.leaves.unwrap_or_default();
        let mask = self.leaves_mask(&from_leaves) | self.leaves_mask(&to_leaves);
        let to_shape_count_minus_1 = to.tile_shape_count() - 1;

        self.remove_leaf(to_leaves[to_shape_count_minus_1]);

        let remove_no = if change_order {
            from.tile_shape_count() - 1
        } else {
            0
        };
        self.remove_leaf(from_leaves[remove_no]);

        let link_shapes =
            self.offset_shapes(joined_polyline, link_half_width, from_entry_no, to_entry_no);
        let new_shape_count = from_leaves.len() + link_shapes.len() + to_leaves.len() - 2;
        let mut new_leaves = vec![None; new_shape_count];
        let mut new_shapes = vec![None; new_shape_count];

        for i in 0..to_shape_count_minus_1 {
            new_shapes[i] = to_entries.shapes.get(i).cloned().flatten();
            new_leaves[i] = to_leaves[i];
        }

        for i in 1..from_leaves.len() {
            let current = to_shape_count_minus_1 + link_shapes.len() + i - 1;
            let from_no = if change_order {
                from_leaves.len() - i - 1
            } else {
                i
            };
            new_shapes[current] = from_entries.shapes.get(from_no).cloned().flatten();
            new_leaves[current] = from_leaves[from_no];
            self.relabel_leaf(new_leaves[current], to_trace.id, current);
        }

        for (i, link) in link_shapes.iter().enumerate() {
            new_shapes[to_shape_count_minus_1 + i] = Some(link.clone());
        }

        for i in 0..link_shapes.len() {
            let current = to_shape_count_minus_1 + i;
            new_leaves[current] = self.insert_leaf(to_trace.id, current, &new_shapes, mask);
        }

        self.entries.insert(
            to_trace.id,
            Arc::new(ItemEntries {
                shapes: new_shapes,
                leaves: Some(new_leaves),
            }),
        );
    }
}

const ENLARGED_OCTAGON_MARGIN: f64 = 2.0;

struct EntrySortedByClearance {
    leaf: TreeNodeId,
    clearance: i32,
}

impl ShapeSearchTree {
    pub fn additional_clearance(
        &self,
        board: &BasicBoard,
        first_class: i32,
        second_class: i32,
        layer: i32,
    ) -> i32 {
        if !self.is_clearance_compensation_used() {
            return board.clearance_value(first_class, second_class, layer);
        }

        let clearance = board
            .rules
            .clearance_matrix
            .value(first_class, second_class, layer, false);

        (clearance
            - self.clearance_compensation_value(board, first_class, layer)
            - self.clearance_compensation_value(board, second_class, layer))
        .max(0)
    }

    pub fn overlapping_tree_entries_with_clearance(
        &self,
        board: &BasicBoard,
        shape: &TileShape,
        layer: i32,
        ignore_net_nos: &[i32],
        clearance_class: i32,
    ) -> Vec<TreeEntry> {
        self.overlapping_tree_entries_with_clearance_exact(
            board,
            shape,
            layer,
            ignore_net_nos,
            clearance_class,
            None,
        )
    }

    pub fn overlapping_tree_entries_with_clearance_exact(
        &self,
        board: &BasicBoard,
        shape: &TileShape,
        layer: i32,
        ignore_net_nos: &[i32],
        clearance_class: i32,
        exact_shape: Option<&Shape>,
    ) -> Vec<TreeEntry> {
        if self.is_clearance_compensation_used()
            && clearance_class == self.compensated_clearance_class
        {
            return self.overlapping_tree_entries(board, shape, layer, ignore_net_nos);
        }

        let mut result = Vec::new();
        self.overlapping_tree_entries_with_clearance_into(
            board,
            shape,
            layer,
            clearance_class,
            exact_shape.and_then(|s| ExactCopper::of(s, 0.0)),
            &|item| ignore_net_nos.iter().all(|&n| item.is_obstacle_for_net(n)),
            &mut result,
        );

        result
    }

    pub fn overlapping_tree_entries_with_clearance_copper(
        &self,
        board: &BasicBoard,
        shape: &TileShape,
        layer: i32,
        clearance_class: i32,
        exact_query: Option<ExactCopper>,
        keep: &dyn Fn(&Item) -> bool,
    ) -> Vec<TreeEntry> {
        if self.is_clearance_compensation_used()
            && clearance_class == self.compensated_clearance_class
        {
            let mut entries = self.overlapping_tree_entries(board, shape, layer, &[]);
            entries.retain(|e| keep(&e.item));

            return entries;
        }

        let mut result = Vec::new();
        self.overlapping_tree_entries_with_clearance_into(
            board,
            shape,
            layer,
            clearance_class,
            exact_query,
            keep,
            &mut result,
        );

        result
    }

    fn overlapping_tree_entries_with_clearance_into(
        &self,
        board: &BasicBoard,
        shape: &TileShape,
        layer: i32,
        clearance_class: i32,
        exact_query: Option<ExactCopper>,
        keep: &dyn Fn(&Item) -> bool,
        result: &mut Vec<TreeEntry>,
    ) {
        if layer < 0 {
            for current_layer in 0..board.layer_count() {
                self.overlapping_tree_entries_with_clearance_into(
                    board,
                    shape,
                    current_layer,
                    clearance_class,
                    exact_query.clone(),
                    keep,
                    result,
                );
            }

            return;
        }

        let bounds = shape
            .bounding_shape(self.tree.bounding_directions)
            .unwrap_or(RegularTileShape::Box(board.bounding_box));
        let max_clearance = (1.2
            * f64::from(
                board
                    .rules
                    .clearance_matrix
                    .max_value(clearance_class, layer),
            )) as i32;
        let offset_bounds = bounds.offset(f64::from(max_clearance));
        let mut leaves = Vec::new();
        self.tree
            .collect_overlaps_masked(&offset_bounds, layer_mask(layer), &mut leaves);

        let mut sorted_items = Vec::new();

        for leaf in leaves {
            let (object, shape_index) = self.tree.leaf(leaf);
            let Some(item) = object.item_id().and_then(|id| board.item(id)) else {
                continue;
            };

            if item.shape_layer(board, shape_index) != layer {
                continue;
            }

            if !keep(item) {
                continue;
            }

            let clearance = self.additional_clearance(
                board,
                clearance_class,
                item.clearance_class as i32,
                layer,
            );
            sorted_items.push(EntrySortedByClearance { leaf, clearance });
        }

        sorted_items.sort_by(|a, b| {
            a.clearance
                .cmp(&b.clearance)
                .then_with(|| self.tree.compare_leaves(a.leaf, b.leaf))
        });

        let exact_copper = board.rules.is_exact_copper();
        let mut query_copper: Option<Option<ExactCopper>> = exact_query.map(Some);
        let query_is_copper = query_copper.is_some();
        let mut current_half_clearance = 0;
        let mut current_offset_shape = shape.clone();
        let mut current_offset_octagon = current_offset_shape.bounding_octagon();

        for entry in sorted_items {
            let tmp_half_clearance = if self.is_clearance_compensation_used() {
                (entry.clearance + 1) / 2
            } else {
                entry.clearance / 2
            };

            if tmp_half_clearance != current_half_clearance {
                current_half_clearance = tmp_half_clearance;
                current_offset_shape = shape.enlarge(f64::from(current_half_clearance));
                current_offset_octagon = current_offset_shape.bounding_octagon();
            }

            let (TreeObject(id, _), shape_index) = self.tree.leaf(entry.leaf);
            let Some(tmp_shape) = self.stored_shape(id, shape_index) else {
                continue;
            };

            if enlarged_simplex_apart(
                current_offset_octagon.as_ref(),
                tmp_shape,
                current_half_clearance,
            ) {
                continue;
            }

            let tmp_offset_shape = tmp_shape.enlarge(f64::from(current_half_clearance));
            let Some(item) = board.item(id) else {
                continue;
            };

            if !bounding_octagons_apart(&current_offset_shape, &tmp_offset_shape)
                && current_offset_shape.intersects_tile(&tmp_offset_shape)
                && !(exact_copper
                    && self.copper_apart(
                        shape,
                        &mut query_copper,
                        self.entry_copper(
                            board,
                            item,
                            shape_index,
                            query_is_copper.then_some(tmp_shape),
                        ),
                        entry.clearance,
                    ))
            {
                result.push(TreeEntry {
                    item: Arc::clone(item),
                    shape_index,
                });
            }
        }
    }

    fn entry_copper(
        &self,
        board: &BasicBoard,
        entry_item: &Item,
        entry_index: usize,
        copper_query_tile: Option<&TileShape>,
    ) -> Option<ExactCopper> {
        self.exact_copper_of(board, entry_item, entry_index)
            .or_else(|| copper_query_tile.and_then(|tile| ExactCopper::of_tile(tile, 0.0)))
    }

    fn copper_apart(
        &self,
        query_shape: &TileShape,
        query_copper: &mut Option<Option<ExactCopper>>,
        entry: Option<ExactCopper>,
        clearance: i32,
    ) -> bool {
        let query = query_copper.get_or_insert_with(|| ExactCopper::of_tile(query_shape, 0.0));
        let (Some(query), Some(entry)) = (query, entry) else {
            return false;
        };

        ExactCopper::distance(query, &entry) >= f64::from(clearance.max(1))
    }

    pub fn exact_copper_of(
        &self,
        board: &BasicBoard,
        item: &Item,
        index: usize,
    ) -> Option<ExactCopper> {
        if !item.is_drill_item() || index >= item.tile_shape_count(board) {
            return None;
        }

        let own_shape = item.drill_shape(board, index);
        let shape = own_shape
            .clone()
            .or_else(|| self.drill_hole_obstacle(board, item))?;
        let layer = item.shape_layer(board, index);
        let grow = self.clearance_compensation_value(board, item.clearance_class as i32, layer)
            + self.drill_hole_clearance_delta(board, item, &shape, layer);
        let oval = match &item.kind {
            ItemKind::Pin(pin) if own_shape.is_some() => pin.placed_oval(item, board, index),
            _ => None,
        };

        match oval {
            Some(oval) => Some(ExactCopper::of_oval(&oval, f64::from(grow))),
            None => ExactCopper::of(&shape, f64::from(grow)),
        }
    }
}

fn enlarged_simplex_apart(
    query_octagon: Option<&IntOctagon>,
    entry_shape: &TileShape,
    half_clearance: i32,
) -> bool {
    let (Some(query_octagon), TileShape::Simplex(_)) = (query_octagon, entry_shape) else {
        return false;
    };

    entry_shape.bounding_octagon().is_some_and(|entry_octagon| {
        !entry_octagon
            .offset(f64::from(half_clearance) + ENLARGED_OCTAGON_MARGIN)
            .intersects_octagon(query_octagon)
    })
}

fn bounding_octagons_apart(a: &TileShape, b: &TileShape) -> bool {
    if !matches!(a, TileShape::Simplex(_)) && !matches!(b, TileShape::Simplex(_)) {
        return false;
    }

    match (a.bounding_octagon(), b.bounding_octagon()) {
        (Some(octagon_a), Some(octagon_b)) => !octagon_a.intersects_octagon(&octagon_b),
        _ => false,
    }
}

impl ShapeSearchTree {
    pub(crate) fn change_entries(
        &mut self,
        id: i32,
        new_polyline: &Polyline,
        compensated_half_width: i32,
        keep_at_start_count: usize,
        keep_at_end_count: usize,
    ) {
        let changed_shapes = self.offset_shapes(
            new_polyline,
            compensated_half_width,
            keep_at_start_count as i32,
            new_polyline.lines.len() - 1 - keep_at_end_count,
        );
        let old_entries = self
            .entries
            .remove(&id)
            .map(Arc::unwrap_or_clone)
            .unwrap_or_default();
        let old_leaves = old_entries.leaves.unwrap_or_default();
        let mask = self.leaves_mask(&old_leaves);
        let old_shape_count = old_entries.shapes.len();
        let new_shape_count = changed_shapes.len() + keep_at_start_count + keep_at_end_count;
        let mut new_leaves = vec![None; new_shape_count];
        let mut new_shapes = vec![None; new_shape_count];

        for i in 0..keep_at_start_count {
            new_leaves[i] = old_leaves.get(i).copied().flatten();
            new_shapes[i] = old_entries.shapes.get(i).cloned().flatten();
        }

        for i in keep_at_start_count..old_shape_count.saturating_sub(keep_at_end_count) {
            self.remove_leaf(old_leaves.get(i).copied().flatten());
        }

        for i in 0..keep_at_end_count {
            let new_index = new_shape_count - keep_at_end_count + i;
            let old_index = old_shape_count - keep_at_end_count + i;
            new_leaves[new_index] = old_leaves.get(old_index).copied().flatten();
            self.relabel_leaf(new_leaves[new_index], id, new_index);
            new_shapes[new_index] = old_entries.shapes.get(old_index).cloned().flatten();
        }

        for (i, shape) in changed_shapes.into_iter().enumerate() {
            new_shapes[keep_at_start_count + i] = Some(shape);
        }

        for (i, leaf) in new_leaves
            .iter_mut()
            .enumerate()
            .take(new_shape_count - keep_at_end_count)
            .skip(keep_at_start_count)
        {
            *leaf = self.insert_leaf(id, i, &new_shapes, mask);
        }

        self.entries.insert(
            id,
            Arc::new(ItemEntries {
                shapes: new_shapes,
                leaves: Some(new_leaves),
            }),
        );
    }

    pub(crate) fn reuse_entries_after_cutout(
        &mut self,
        from_id: i32,
        start_id: i32,
        start_shapes: Vec<Option<TileShape>>,
        end_id: i32,
        end_shapes: Vec<Option<TileShape>>,
    ) {
        let mut from_leaves = self
            .entries
            .get_mut(&from_id)
            .and_then(|e| Arc::make_mut(e).leaves.take())
            .unwrap_or_default();
        let start_count = start_shapes.len();
        let mask = self.leaves_mask(&from_leaves);
        let mut start_leaves = vec![None; start_count];

        for (i, slot) in start_leaves
            .iter_mut()
            .enumerate()
            .take(start_count.saturating_sub(1))
        {
            *slot = from_leaves.get_mut(i).and_then(Option::take);
            self.relabel_leaf(*slot, start_id, i);
        }

        if start_count > 0 {
            start_leaves[start_count - 1] =
                self.insert_leaf(start_id, start_count - 1, &start_shapes, mask);
        }

        let end_count = end_shapes.len();
        let mut end_leaves = vec![None; end_count];

        if end_count > 0 {
            end_leaves[0] = self.insert_leaf(end_id, 0, &end_shapes, mask);
        }

        for (i, slot) in end_leaves.iter_mut().enumerate().skip(1) {
            let from_index = from_leaves.len() + i - end_count;
            *slot = from_leaves.get_mut(from_index).and_then(Option::take);
            self.relabel_leaf(*slot, end_id, i);
        }

        if let Some(entries) = self.entries.get_mut(&from_id) {
            Arc::make_mut(entries).leaves = Some(from_leaves);
        }

        self.entries.insert(
            start_id,
            Arc::new(ItemEntries {
                shapes: start_shapes,
                leaves: Some(start_leaves),
            }),
        );
        self.entries.insert(
            end_id,
            Arc::new(ItemEntries {
                shapes: end_shapes,
                leaves: Some(end_leaves),
            }),
        );
    }
}
