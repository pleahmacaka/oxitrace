// ported from: datastructures/MinAreaTree.java

use std::ops::{Deref, DerefMut};

use oxitrace_geometry::{BoundingDirections, IntOctagon, RegularTileShape, TileShape};

use super::shape_tree::{LeafWalk, ShapeTree, TreeNode, TreeNodeId, TreeNodeKind};

#[derive(Clone, Debug)]
pub struct MinAreaTree<T> {
    tree: ShapeTree<T>,
}

impl<T> Deref for MinAreaTree<T> {
    type Target = ShapeTree<T>;

    fn deref(&self) -> &ShapeTree<T> {
        &self.tree
    }
}

impl<T> DerefMut for MinAreaTree<T> {
    fn deref_mut(&mut self) -> &mut ShapeTree<T> {
        &mut self.tree
    }
}

pub fn regular_intersects(a: &RegularTileShape, b: &RegularTileShape) -> bool {
    match (b, a) {
        (RegularTileShape::Box(o), RegularTileShape::Box(s)) => o.intersects(s),
        (RegularTileShape::Box(o), RegularTileShape::Octagon(s)) => o.intersects_octagon(s),
        (RegularTileShape::Octagon(o), RegularTileShape::Box(s)) => o.intersects_box(s),
        (RegularTileShape::Octagon(o), RegularTileShape::Octagon(s)) => o.intersects_octagon(s),
    }
}

pub const DRILL_MASK: u64 = 1 << 63;

pub fn layer_mask(layer: i32) -> u64 {
    if (0..63).contains(&layer) {
        1 << layer
    } else {
        u64::MAX
    }
}

const TREES_PER_LAYER: usize = 2;

fn layer_slot(mask: u64) -> usize {
    TREES_PER_LAYER * (mask & !DRILL_MASK).trailing_zeros() as usize
}

impl<T: Copy + Ord> MinAreaTree<T> {
    pub fn new(bounding_directions: BoundingDirections) -> MinAreaTree<T> {
        MinAreaTree {
            tree: ShapeTree::new(bounding_directions),
        }
    }

    pub fn insert_object(&mut self, object: T, shapes: &[TileShape]) -> Vec<Option<TreeNodeId>> {
        (0..shapes.len())
            .map(|i| self.insert_shape(object, i, &shapes[i], u64::MAX))
            .collect()
    }

    pub fn insert_shape(
        &mut self,
        object: T,
        index: usize,
        shape: &TileShape,
        mask: u64,
    ) -> Option<TreeNodeId> {
        self.insert_into_slot(object, index, shape, mask, layer_slot(mask))
    }

    pub fn insert_transient(
        &mut self,
        object: T,
        shape: &TileShape,
        mask: u64,
    ) -> Option<TreeNodeId> {
        self.insert_into_slot(object, 0, shape, mask, layer_slot(mask) + 1)
    }

    fn insert_into_slot(
        &mut self,
        object: T,
        index: usize,
        shape: &TileShape,
        mask: u64,
        slot: usize,
    ) -> Option<TreeNodeId> {
        let bounding_shape = shape.bounding_shape(self.bounding_directions)?;
        let leaf = self.alloc(TreeNode {
            bounding_shape,
            mask,
            parent: None,
            kind: TreeNodeKind::Leaf {
                object,
                shape_index_in_object: index,
            },
        });

        if self.forest.is_empty() {
            self.insert_leaf(leaf);
        } else {
            self.insert_leaf_at(slot, leaf);
        }

        Some(leaf)
    }

    fn insert_leaf_at(&mut self, slot: usize, leaf: TreeNodeId) {
        let tree = &mut self.tree;

        if tree.forest.len() <= slot {
            tree.forest.resize(slot + 1, None);
        }

        std::mem::swap(&mut tree.root, &mut tree.forest[slot]);
        self.insert_leaf(leaf);
        let tree = &mut self.tree;
        std::mem::swap(&mut tree.root, &mut tree.forest[slot]);
    }

    pub fn overlaps(&self, shape: &RegularTileShape) -> Vec<TreeNodeId> {
        let mut result = Vec::new();
        self.overlaps_into(shape, &mut result);

        result
    }

    pub fn overlaps_into(&self, shape: &RegularTileShape, result: &mut Vec<TreeNodeId>) {
        let first = result.len();
        self.collect_overlaps(shape, result);
        result[first..].sort_by(|&a, &b| self.compare_leaves(a, b));
    }

    pub fn collect_overlaps(&self, shape: &RegularTileShape, result: &mut Vec<TreeNodeId>) {
        self.collect_overlaps_masked(shape, u64::MAX, result);
    }

    pub fn collect_overlaps_masked(
        &self,
        shape: &RegularTileShape,
        mask: u64,
        result: &mut Vec<TreeNodeId>,
    ) {
        let query = shape.octagon();
        let mut walk = LeafWalk::new(&self.tree, &query, mask);

        while let Some(leaf) = walk.next(&self.tree, &query, mask) {
            result.push(leaf);
        }
    }

    pub fn collect_transient_overlaps(
        &self,
        shape: &RegularTileShape,
        result: &mut Vec<TreeNodeId>,
    ) {
        let query = shape.octagon();
        let transient = self.forest.iter().skip(1).step_by(TREES_PER_LAYER);
        let roots = self.root.into_iter().chain(transient.flatten().copied());
        let mut walk = LeafWalk::from_roots(&self.tree, roots, &query, u64::MAX);

        while let Some(leaf) = walk.next(&self.tree, &query, u64::MAX) {
            result.push(leaf);
        }
    }

    fn insert_leaf(&mut self, leaf: TreeNodeId) {
        self.leaf_count += 1;

        let Some(root) = self.root else {
            self.root = Some(leaf);

            return;
        };

        let leaf_to_replace = self.position_locate(root, leaf);
        let new_bounds = self
            .node(leaf)
            .bounding_shape
            .union(&self.node(leaf_to_replace).bounding_shape);
        let current_parent = self.node(leaf_to_replace).parent;
        let new_mask = self.node(leaf).mask | self.node(leaf_to_replace).mask;
        let new_node = self.alloc(TreeNode {
            bounding_shape: new_bounds,
            mask: new_mask,
            parent: current_parent,
            kind: TreeNodeKind::Inner {
                first_child: leaf_to_replace,
                second_child: leaf,
            },
        });

        if let Some(parent) = current_parent {
            self.replace_child(parent, leaf_to_replace, new_node);
        }

        self.node_mut(leaf_to_replace).parent = Some(new_node);
        self.node_mut(leaf).parent = Some(new_node);

        if self.root == Some(leaf_to_replace) {
            self.root = Some(new_node);
        }
    }

    fn replace_child(&mut self, parent: TreeNodeId, old: TreeNodeId, new: TreeNodeId) {
        if let TreeNodeKind::Inner {
            first_child,
            second_child,
        } = &mut self.node_mut(parent).kind
        {
            if *first_child == old {
                *first_child = new;
            } else {
                *second_child = new;
            }

            self.sync_hot(parent);
        }
    }

    fn position_locate(&mut self, start: TreeNodeId, leaf_to_insert: TreeNodeId) -> TreeNodeId {
        let leaf_shape = self.node(leaf_to_insert).bounding_shape;
        let leaf_mask = self.node(leaf_to_insert).mask;
        let grown = |tree: &ShapeTree<T>, id: TreeNodeId| {
            let shape = leaf_shape.union(&tree.node(id).bounding_shape);
            let area = shape.area();

            (id, shape, area)
        };
        let (mut current, mut shape, mut area) = grown(&self.tree, start);

        while let Some((first, second)) = self.children(current) {
            self.grow(current, shape, area, leaf_mask);

            let first = grown(&self.tree, first);
            let second = grown(&self.tree, second);
            let first_increase = first.2 - self.area(first.0);
            let second_increase = second.2 - self.area(second.0);

            (current, shape, area) = if first_increase <= second_increase {
                first
            } else {
                second
            };
        }

        current
    }

    pub fn split_by_layer(&mut self) {
        let mut slots: Vec<Vec<TreeNodeId>> = Vec::new();
        let items = self.root.into_iter().chain(
            self.forest
                .iter()
                .step_by(TREES_PER_LAYER)
                .flatten()
                .copied(),
        );
        let mut pending: Vec<TreeNodeId> = items.collect();

        while let Some(id) = pending.pop() {
            if let Some((first, second)) = self.children(id) {
                pending.extend([first, second]);
                self.release(id);

                continue;
            }

            let slot = layer_slot(self.hot()[id].mask);

            if slots.len() <= slot {
                slots.resize_with(slot + 1, Vec::new);
            }

            slots[slot].push(id);
        }

        self.free.sort_unstable_by(|a, b| b.cmp(a));
        self.tree.root = None;

        if self.forest.len() < slots.len() {
            self.tree.forest.resize(slots.len(), None);
        }

        for (slot, mut leaves) in slots.into_iter().enumerate().step_by(TREES_PER_LAYER) {
            self.tree.forest[slot] = (!leaves.is_empty()).then(|| {
                let margin = self.mean_extent(&leaves);
                let root = self.build_balanced(&mut leaves, margin);
                self.node_mut(root).parent = None;

                root
            });
        }
    }

    fn mean_extent(&self, leaves: &[TreeNodeId]) -> f64 {
        let total: f64 = leaves
            .iter()
            .map(|&leaf| {
                let bounds = &self.hot()[leaf].bounds;

                f64::from(bounds.rx - bounds.lx) + f64::from(bounds.uy - bounds.ly)
            })
            .sum();

        total / (2 * leaves.len()) as f64
    }

    fn build_balanced(&mut self, leaves: &mut [TreeNodeId], margin: f64) -> TreeNodeId {
        if let [leaf] = leaves {
            return *leaf;
        }

        let split = self.balanced_split(leaves, margin);
        let (low, high) = leaves.split_at_mut(split);
        let first_child = self.build_balanced(low, margin);
        let second_child = self.build_balanced(high, margin);
        let (first, second) = (self.node(first_child), self.node(second_child));
        let node = TreeNode {
            bounding_shape: first.bounding_shape.union(&second.bounding_shape),
            mask: first.mask | second.mask,
            parent: None,
            kind: TreeNodeKind::Inner {
                first_child,
                second_child,
            },
        };
        let id = self.alloc(node);
        self.node_mut(first_child).parent = Some(id);
        self.node_mut(second_child).parent = Some(id);

        id
    }

    fn balanced_split(&self, leaves: &mut [TreeNodeId], margin: f64) -> usize {
        let hot = self.hot();
        let centre_x = |leaf: &TreeNodeId| {
            let bounds = &hot[*leaf].bounds;

            i64::from(bounds.lx) + i64::from(bounds.rx)
        };
        let centre_y = |leaf: &TreeNodeId| {
            let bounds = &hot[*leaf].bounds;

            i64::from(bounds.ly) + i64::from(bounds.uy)
        };

        leaves.sort_unstable_by_key(centre_x);
        let (split_x, cost_x) = self.cheapest_split(leaves, margin);
        leaves.sort_unstable_by_key(centre_y);
        let (split_y, cost_y) = self.cheapest_split(leaves, margin);

        if cost_y <= cost_x {
            return split_y;
        }

        leaves.sort_unstable_by_key(centre_x);

        split_x
    }

    fn cheapest_split(&self, leaves: &[TreeNodeId], margin: f64) -> (usize, f64) {
        let hot = self.hot();
        let reach = |bounds: &mut IntOctagon, leaf: TreeNodeId| {
            *bounds = bounds.union_octagon(&hot[leaf].bounds);

            (f64::from(bounds.rx - bounds.lx) + margin)
                * (f64::from(bounds.uy - bounds.ly) + margin)
        };
        let mut bounds = hot[leaves[0]].bounds;
        let low: Vec<f64> = leaves
            .iter()
            .map(|&leaf| reach(&mut bounds, leaf))
            .collect();
        let mut bounds = hot[leaves[leaves.len() - 1]].bounds;
        let mut best = (leaves.len() / 2, f64::INFINITY);

        for split in (1..leaves.len()).rev() {
            let high = reach(&mut bounds, leaves[split]);
            let cost = low[split - 1] * split as f64 + high * (leaves.len() - split) as f64;

            if cost < best.1 {
                best = (split, cost);
            }
        }

        best
    }

    pub fn remove(&mut self, entries: &[Option<TreeNodeId>]) {
        for &entry in entries.iter().flatten() {
            self.remove_leaf(entry);
        }
    }

    pub fn remove_leaf(&mut self, leaf: TreeNodeId) {
        if self.nodes.get(leaf).is_none_or(Option::is_none) {
            return;
        }

        let Some(parent) = self.node(leaf).parent else {
            self.leaf_count -= 1;
            self.replace_root(leaf, None);
            self.release(leaf);

            return;
        };

        self.leaf_count -= 1;

        let (first, second) = self.children(parent).expect("inner parent");
        let other = if second == leaf {
            first
        } else if first == leaf {
            second
        } else {
            panic!("MinAreaTree.remove_leaf: parent inconsistent");
        };

        let grand_parent = self.node(parent).parent;
        self.node_mut(other).parent = grand_parent;

        match grand_parent {
            None => self.replace_root(parent, Some(other)),
            Some(g) => self.replace_child(g, parent, other),
        }

        self.release(parent);
        self.release(leaf);

        let mut to_recalculate = grand_parent;
        let mut bounds_settled = false;

        while let Some(id) = to_recalculate {
            let (first, second) = self.children(id).expect("inner node");
            let new_mask = self.node(first).mask | self.node(second).mask;
            let mask_settled = new_mask == self.node(id).mask;

            if !bounds_settled {
                let new_bounds = self
                    .node(second)
                    .bounding_shape
                    .union(&self.node(first).bounding_shape);
                bounds_settled = new_bounds.contains(&self.node(id).bounding_shape);

                if !bounds_settled {
                    self.node_mut(id).bounding_shape = new_bounds;
                    self.sync_hot(id);
                }
            }

            if bounds_settled && mask_settled {
                break;
            }

            self.node_mut(id).mask = new_mask;
            self.sync_hot(id);
            to_recalculate = self.node(id).parent;
        }
    }
}
