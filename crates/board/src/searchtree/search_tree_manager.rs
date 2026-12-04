// ported from: board/searchtree/SearchTreeManager.java

use super::{ShapeSearchTree, TreeVariant};
use crate::structure::AngleRestriction;

#[derive(Clone, Debug)]
pub struct SearchTreeManager {
    trees: Vec<ShapeSearchTree>,
    default_tree: usize,
    clearance_compensation_used: bool,
}

impl Default for SearchTreeManager {
    fn default() -> Self {
        SearchTreeManager {
            trees: vec![ShapeSearchTree::new(TreeVariant::Plain, 0)],
            default_tree: 0,
            clearance_compensation_used: false,
        }
    }
}

impl SearchTreeManager {
    pub fn default_tree(&self) -> &ShapeSearchTree {
        &self.trees[self.default_tree]
    }

    pub fn trees(&self) -> &[ShapeSearchTree] {
        &self.trees
    }

    pub(crate) fn trees_mut(&mut self) -> &mut [ShapeSearchTree] {
        &mut self.trees
    }

    pub fn is_clearance_compensation_used(&self) -> bool {
        self.clearance_compensation_used
    }

    pub fn autoroute_tree_index(&self, clearance_class: i32) -> Option<usize> {
        self.trees
            .iter()
            .position(|t| t.compensated_clearance_class == clearance_class)
    }

    pub(crate) fn add_tree(&mut self, tree: ShapeSearchTree) -> usize {
        self.trees.push(tree);

        self.trees.len() - 1
    }

    pub(crate) fn reset(&mut self, clearance_compensation_used: bool) {
        self.clearance_compensation_used = clearance_compensation_used;
        self.trees = vec![ShapeSearchTree::new(
            TreeVariant::Plain,
            i32::from(clearance_compensation_used),
        )];
        self.default_tree = 0;
    }

    pub(crate) fn clear_entries(&mut self, id: i32) {
        for tree in &mut self.trees {
            tree.clear_entries(id);
        }
    }

    pub fn autoroute_variant(restriction: AngleRestriction) -> TreeVariant {
        match restriction {
            AngleRestriction::NinetyDegree => TreeVariant::NinetyDegree,
            AngleRestriction::FortyfiveDegree => TreeVariant::FortyfiveDegree,
            AngleRestriction::None => TreeVariant::Plain,
        }
    }
}
