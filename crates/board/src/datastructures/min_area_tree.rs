// ported from: datastructures/MinAreaTree.java

use std::ops::{Deref, DerefMut};

use oxitrace_geometry::{BoundingDirections, RegularTileShape, TileShape};

use super::shape_tree::{ShapeTree, TreeNode, TreeNodeId, TreeNodeKind};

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

fn regular_area(shape: &RegularTileShape) -> f64 {
    shape.tile().area()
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
        self.insert_leaf(leaf);

        Some(leaf)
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
        let Some(root) = self.root else {
            return;
        };

        let mut stack: smallvec::SmallVec<[TreeNodeId; 64]> = smallvec::smallvec![root];

        while let Some(current) = stack.pop() {
            let node = self.node(current);

            if node.mask & mask != 0 && regular_intersects(&node.bounding_shape, shape) {
                match node.kind {
                    TreeNodeKind::Leaf { .. } => result.push(current),
                    TreeNodeKind::Inner {
                        first_child,
                        second_child,
                    } => {
                        stack.push(first_child);
                        stack.push(second_child);
                    }
                }
            }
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
        }
    }

    fn position_locate(&mut self, start: TreeNodeId, leaf_to_insert: TreeNodeId) -> TreeNodeId {
        let leaf_shape = self.node(leaf_to_insert).bounding_shape;
        let leaf_mask = self.node(leaf_to_insert).mask;
        let mut current = start;

        while let Some((first, second)) = self.children(current) {
            let union = leaf_shape.union(&self.node(current).bounding_shape);
            self.node_mut(current).bounding_shape = union;
            self.node_mut(current).mask |= leaf_mask;

            let first_shape = self.node(first).bounding_shape;
            let first_increase =
                regular_area(&leaf_shape.union(&first_shape)) - regular_area(&first_shape);
            let second_shape = self.node(second).bounding_shape;
            let second_increase =
                regular_area(&leaf_shape.union(&second_shape)) - regular_area(&second_shape);

            current = if first_increase <= second_increase {
                first
            } else {
                second
            };
        }

        current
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
            if self.root == Some(leaf) {
                self.leaf_count -= 1;
                self.root = None;
                self.release(leaf);
            }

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
            None => self.root = Some(other),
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
                }
            }

            if bounds_settled && mask_settled {
                break;
            }

            self.node_mut(id).mask = new_mask;
            to_recalculate = self.node(id).parent;
        }
    }
}
