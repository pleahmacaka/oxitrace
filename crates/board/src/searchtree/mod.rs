pub mod exact_copper;
pub mod search_tree_manager;
pub mod shape_search_tree;
pub mod shape_trace_entries;

pub use search_tree_manager::SearchTreeManager;
pub use shape_search_tree::{
    ShapeSearchTree, TreeEntry, TreeHit, TreeObject, TreeObjectKind, TreeVariant,
};
