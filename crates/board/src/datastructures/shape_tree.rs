// ported from: datastructures/ShapeTree.java

use oxitrace_geometry::{BoundingDirections, IntOctagon, RegularTileShape};
use smallvec::SmallVec;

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

#[derive(Clone, Copy, Debug)]
pub struct HotNode {
    pub bounds: IntOctagon,
    pub mask: u64,
    pub first: u32,
    pub second: u32,
}

impl HotNode {
    pub const LEAF: u32 = u32::MAX;

    pub fn intersects(&self, query: &IntOctagon) -> bool {
        self.bounds.intersects_octagon(query)
    }
}

const LEAF_BIT: u32 = 1 << 31;

#[derive(Clone, Copy, Debug)]
struct Extent {
    low: [i32; 4],
    high: [i32; 4],
}

impl Extent {
    const EMPTY: Extent = Extent::of(&IntOctagon::EMPTY);

    const fn of(o: &IntOctagon) -> Extent {
        Extent {
            low: [o.lx, o.ly, o.ulx, o.llx],
            high: [o.rx, o.uy, o.lrx, o.urx],
        }
    }

    fn distance_squared(&self, point: [i32; 2]) -> f64 {
        let along = |axis: usize| {
            let position = f64::from(point[axis]);

            (f64::from(self.low[axis]) - position)
                .max(position - f64::from(self.high[axis]))
                .max(0.0)
        };
        let (x, y) = (along(0), along(1));

        x * x + y * y
    }

    fn touches(&self, query: &Extent) -> bool {
        let mut touching = true;

        for i in 0..4 {
            touching &= self.low[i] <= query.high[i];
            touching &= query.low[i] <= self.high[i];
        }

        touching
    }
}

#[derive(Clone, Copy, Debug)]
struct WideNode {
    bounds: [Extent; 2],
    masks: [u64; 2],
    children: [u32; 2],
}

impl WideNode {
    const EMPTY: WideNode = WideNode {
        bounds: [Extent::EMPTY; 2],
        masks: [0; 2],
        children: [0; 2],
    };
}

pub struct LeafWalk {
    stack: SmallVec<[u32; 64]>,
    nearest_to: Option<[i32; 2]>,
}

impl LeafWalk {
    pub fn new<T: Copy + Ord>(tree: &ShapeTree<T>, query: &IntOctagon, mask: u64) -> LeafWalk {
        LeafWalk::from_roots(tree, tree.roots(), query, mask)
    }

    pub fn from_roots<T: Copy + Ord>(
        tree: &ShapeTree<T>,
        roots: impl Iterator<Item = TreeNodeId>,
        query: &IntOctagon,
        mask: u64,
    ) -> LeafWalk {
        let mut stack = SmallVec::new();

        for root in roots {
            if tree.hot[root].mask & mask != 0 && tree.hot[root].intersects(query) {
                stack.push(tree.tagged(root));
            }
        }

        LeafWalk {
            stack,
            nearest_to: None,
        }
    }

    pub fn nearest_first(mut self, point: [i32; 2]) -> LeafWalk {
        self.nearest_to = Some(point);

        self
    }

    pub fn next<T>(
        &mut self,
        tree: &ShapeTree<T>,
        query: &IntOctagon,
        mask: u64,
    ) -> Option<TreeNodeId> {
        let extent = Extent::of(query);

        while let Some(entry) = self.stack.pop() {
            let id = (entry & !LEAF_BIT) as usize;

            if entry & LEAF_BIT != 0 {
                if tree.hot[id].intersects(query) {
                    return Some(id);
                }

                continue;
            }

            let wide = &tree.wide[id];
            let order = match self.nearest_to {
                Some(point)
                    if wide.bounds[0].distance_squared(point)
                        < wide.bounds[1].distance_squared(point) =>
                {
                    [1, 0]
                }
                _ => [0, 1],
            };

            for k in order {
                if (wide.masks[k] & mask != 0) & wide.bounds[k].touches(&extent) {
                    self.stack.push(wide.children[k]);
                }
            }
        }

        None
    }
}

#[derive(Clone, Debug)]
pub struct ShapeTree<T> {
    pub bounding_directions: BoundingDirections,
    pub(crate) nodes: Vec<Option<TreeNode<T>>>,
    hot: Vec<HotNode>,
    wide: Vec<WideNode>,
    areas: Vec<f64>,
    pub(crate) free: Vec<TreeNodeId>,
    pub(crate) root: Option<TreeNodeId>,
    pub(crate) forest: Vec<Option<TreeNodeId>>,
    pub(crate) leaf_count: usize,
}

impl<T: Copy + Ord> ShapeTree<T> {
    pub fn new(bounding_directions: BoundingDirections) -> ShapeTree<T> {
        ShapeTree {
            bounding_directions,
            nodes: Vec::new(),
            hot: Vec::new(),
            wide: Vec::new(),
            areas: Vec::new(),
            free: Vec::new(),
            root: None,
            forest: Vec::new(),
            leaf_count: 0,
        }
    }

    pub fn roots(&self) -> impl Iterator<Item = TreeNodeId> {
        self.root
            .into_iter()
            .chain(self.forest.iter().flatten().copied())
    }

    pub(crate) fn replace_root(&mut self, old: TreeNodeId, new: Option<TreeNodeId>) {
        for root in std::iter::once(&mut self.root).chain(&mut self.forest) {
            if *root == Some(old) {
                *root = new;
            }
        }
    }

    pub fn node(&self, id: TreeNodeId) -> &TreeNode<T> {
        self.nodes[id].as_ref().expect("live tree node")
    }

    pub(crate) fn node_mut(&mut self, id: TreeNodeId) -> &mut TreeNode<T> {
        self.nodes[id].as_mut().expect("live tree node")
    }

    pub fn hot(&self) -> &[HotNode] {
        &self.hot
    }

    pub(crate) fn sync_hot(&mut self, id: TreeNodeId) {
        let node = self.node(id);
        let bounds = node.bounding_shape.octagon();
        let area = node.bounding_shape.area();
        let (first, second) = match node.kind {
            TreeNodeKind::Inner {
                first_child,
                second_child,
            } => (first_child as u32, second_child as u32),
            TreeNodeKind::Leaf { .. } => (HotNode::LEAF, HotNode::LEAF),
        };
        let hot = HotNode {
            bounds,
            mask: node.mask,
            first,
            second,
        };

        let parent = node.parent;

        if id < self.hot.len() {
            self.hot[id] = hot;
            self.areas[id] = area;
        } else {
            self.hot.push(hot);
            self.wide.push(WideNode::EMPTY);
            self.areas.push(area);
        }

        if first != HotNode::LEAF {
            let (a, b) = (first as usize, second as usize);
            self.wide[id] = WideNode {
                bounds: [a, b].map(|child| Extent::of(&self.hot[child].bounds)),
                masks: [self.hot[a].mask, self.hot[b].mask],
                children: [self.tagged(a), self.tagged(b)],
            };
        }

        if let Some(parent) = parent {
            self.sync_parent(id, parent);
        }
    }

    fn sync_parent(&mut self, id: TreeNodeId, parent: TreeNodeId) {
        let tagged = self.tagged(id);
        let HotNode { bounds, mask, .. } = self.hot[id];
        let wide = &mut self.wide[parent];

        for k in 0..2 {
            if wide.children[k] & !LEAF_BIT == id as u32 {
                wide.bounds[k] = Extent::of(&bounds);
                wide.masks[k] = mask;
                wide.children[k] = tagged;
            }
        }
    }

    pub(crate) fn area(&self, id: TreeNodeId) -> f64 {
        self.areas[id]
    }

    pub(crate) fn grow(&mut self, id: TreeNodeId, shape: RegularTileShape, area: f64, mask: u64) {
        let bounds = shape.octagon();
        let hot = &mut self.hot[id];

        if hot.bounds == bounds && hot.mask | mask == hot.mask {
            return;
        }

        hot.bounds = bounds;
        hot.mask |= mask;
        self.areas[id] = area;

        let node = self.node_mut(id);
        node.bounding_shape = shape;
        node.mask |= mask;

        if let Some(parent) = node.parent {
            self.sync_parent(id, parent);
        }
    }

    fn tagged(&self, id: TreeNodeId) -> u32 {
        if self.hot[id].first == HotNode::LEAF {
            id as u32 | LEAF_BIT
        } else {
            id as u32
        }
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
                self.sync_hot(id);

                id
            }
            None => {
                self.nodes.push(Some(node));
                let id = self.nodes.len() - 1;
                self.sync_hot(id);

                id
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
