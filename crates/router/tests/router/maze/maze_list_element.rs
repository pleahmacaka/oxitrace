use std::collections::BTreeSet;

use oxitrace_geometry::{FloatLine, FloatPoint};
use oxitrace_router::expansion::{DoorId, ExpandableObject};
use oxitrace_router::maze::{Adjustment, MazeListElement};

fn element(
    sorting_value: f64,
    expansion_value: f64,
    door_id: i32,
    section: usize,
) -> MazeListElement {
    MazeListElement {
        door: ExpandableObject::Door(DoorId::default()),
        door_id,
        section_no_of_door: section,
        backtrack_door: None,
        section_no_of_backtrack_door: 0,
        expansion_value,
        sorting_value,
        next_room: None,
        shape_entry: FloatLine {
            a: FloatPoint::new(0.0, 0.0),
            b: FloatPoint::new(0.0, 0.0),
        },
        room_ripped: false,
        adjustment: Adjustment::None,
        already_checked: false,
        ripup_cost: 0,
    }
}

fn key(e: &MazeListElement) -> (i32, usize) {
    (e.door_id, e.section_no_of_door)
}

#[test]
fn pops_in_java_tree_set_order() {
    let mut list = BTreeSet::new();

    for e in [
        element(5.0, 1.0, 3, 0),
        element(2.0, 9.0, 7, 1),
        element(5.0, 0.5, 9, 0),
        element(5.0, 1.0, 2, 4),
        element(5.0, 1.0, 2, 1),
    ] {
        list.insert(e);
    }

    let order: Vec<_> = std::iter::from_fn(|| list.pop_first())
        .map(|e| key(&e))
        .collect();

    assert_eq!(order, vec![(7, 1), (9, 0), (2, 1), (2, 4), (3, 0)]);
}

#[test]
fn equal_element_is_rejected_like_tree_set_add() {
    let mut list = BTreeSet::new();
    let mut later = element(1.0, 1.0, 4, 2);
    later.ripup_cost = 99;

    assert!(list.insert(element(1.0, 1.0, 4, 2)));
    assert!(!list.insert(later));
    assert_eq!(list.first().map(|e| e.ripup_cost), Some(0));
}
