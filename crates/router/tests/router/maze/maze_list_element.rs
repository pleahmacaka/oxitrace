use oxitrace_geometry::{FloatLine, FloatPoint};
use oxitrace_router::expansion::{DoorId, ExpandableObject};
use oxitrace_router::java_tree_set::JavaTreeSet;
use oxitrace_router::maze::{Adjustment, MazeListElement};

type Keyed = (i32, MazeListElement);

fn element(sorting_value: f64, expansion_value: f64, door_id: i32, section: usize) -> Keyed {
    let element = MazeListElement {
        door: ExpandableObject::Door(DoorId::default()),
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
    };

    (door_id, element)
}

fn insert(list: &mut JavaTreeSet<Keyed>, keyed: Keyed) -> bool {
    list.insert(keyed, |a, b| a.1.compare_to(&b.1, a.0, b.0) as i32)
}

#[test]
fn pops_in_java_tree_set_order() {
    let mut list = JavaTreeSet::new();

    for e in [
        element(5.0, 1.0, 3, 0),
        element(2.0, 9.0, 7, 1),
        element(5.0, 0.5, 9, 0),
        element(5.0, 1.0, 2, 4),
        element(5.0, 1.0, 2, 1),
    ] {
        insert(&mut list, e);
    }

    let order: Vec<_> = std::iter::from_fn(|| list.pop_first())
        .map(|(id, e)| (id, e.section_no_of_door))
        .collect();

    assert_eq!(order, vec![(7, 1), (9, 0), (2, 1), (2, 4), (3, 0)]);
}

#[test]
fn equal_element_is_rejected_like_tree_set_add() {
    let mut list = JavaTreeSet::new();
    let mut later = element(1.0, 1.0, 4, 2);
    later.1.ripup_cost = 99;

    assert!(insert(&mut list, element(1.0, 1.0, 4, 2)));
    assert!(!insert(&mut list, later));
    assert_eq!(list.pop_first().map(|(_, e)| e.ripup_cost), Some(0));
}
