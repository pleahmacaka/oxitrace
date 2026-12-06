// ported from: datastructures/ShapeTree.java

use oxitrace_geometry::{BoundingDirections, RegularTileShape};

pub type TreeNodeId = usize;

#[derive(Clone, Copy, Debug)]
pub enum TreeNodeKind<T> {
    Inner {
        first_child: TreeNodeId,
        second_child: TreeNodeId,
    },
    Leaf {
        object: T,
        shape_index_in_object: usize,
    },
}

#[derive(Clone, Debug)]
pub struct TreeNode<T> {
    pub bounding_shape: RegularTileShape,
    pub mask: u64,
    pub parent: Option<TreeNodeId>,
    pub kind: TreeNodeKind<T>,
}

#[derive(Clone, Debug)]
pub struct ShapeTree<T> {
    pub bounding_directions: BoundingDirections,
    pub(crate) nodes: Vec<Option<TreeNode<T>>>,
    pub(crate) free: Vec<TreeNodeId>,
    pub(crate) root: Option<TreeNodeId>,
    pub(crate) leaf_count: usize,
}

impl<T: Copy + Ord> ShapeTree<T> {
    pub fn new(bounding_directions: BoundingDirections) -> ShapeTree<T> {
        ShapeTree {
            bounding_directions,
            nodes: Vec::new(),
            free: Vec::new(),
            root: None,
            leaf_count: 0,
        }
    }

    pub fn root(&self) -> Option<TreeNodeId> {
        self.root
    }

    pub fn node(&self, id: TreeNodeId) -> &TreeNode<T> {
        self.nodes[id].as_ref().expect("live tree node")
    }

    pub(crate) fn node_mut(&mut self, id: TreeNodeId) -> &mut TreeNode<T> {
        self.nodes[id].as_mut().expect("live tree node")
    }

    pub fn leaf(&self, id: TreeNodeId) -> (T, usize) {
        match self.node(id).kind {
            TreeNodeKind::Leaf {
                object,
                shape_index_in_object,
            } => (object, shape_index_in_object),
            TreeNodeKind::Inner { .. } => panic!("tree node {id} is not a leaf"),
        }
    }

    pub fn children(&self, id: TreeNodeId) -> Option<(TreeNodeId, TreeNodeId)> {
        match self.node(id).kind {
            TreeNodeKind::Inner {
                first_child,
                second_child,
            } => Some((first_child, second_child)),
            TreeNodeKind::Leaf { .. } => None,
        }
    }

    pub(crate) fn alloc(&mut self, node: TreeNode<T>) -> TreeNodeId {
        match self.free.pop() {
            Some(id) => {
                self.nodes[id] = Some(node);

                id
            }
            None => {
                self.nodes.push(Some(node));

                self.nodes.len() - 1
            }
        }
    }

    pub(crate) fn release(&mut self, id: TreeNodeId) {
        self.nodes[id] = None;
        self.free.push(id);
    }

    pub fn compare_leaves(&self, a: TreeNodeId, b: TreeNodeId) -> std::cmp::Ordering {
        let (object_a, index_a) = self.leaf(a);
        let (object_b, index_b) = self.leaf(b);

        object_a.cmp(&object_b).then(index_a.cmp(&index_b))
    }

    pub fn to_array(&self) -> Vec<TreeNodeId> {
        let mut result = Vec::with_capacity(self.leaf_count);
        let Some(mut current) = self.root else {
            return result;
        };

        loop {
            while let Some((first, _)) = self.children(current) {
                current = first;
            }

            result.push(current);

            let mut parent = self.node(current).parent;

            while let Some(p) = parent
                && self.children(p).map(|(_, second)| second) == Some(current)
            {
                current = p;
                parent = self.node(current).parent;
            }

            match parent {
                Some(p) => current = self.children(p).expect("inner parent").1,
                None => break,
            }
        }

        result
    }

    pub fn size(&self) -> usize {
        self.leaf_count
    }

    pub fn distance_to_root(&self, leaf: TreeNodeId) -> usize {
        let mut result = 1;
        let mut current = self.node(leaf).parent.expect("leaf below the root");

        while let Some(parent) = self.node(current).parent {
            current = parent;
            result += 1;
        }

        result
    }
}
