mod maze;
mod pipeline;

use oxitrace_board::searchtree::TreeObject;
use oxitrace_router::java_tree_set::JavaTreeSet;

fn tolerance_compare(a: &f64, b: &f64) -> i32 {
    let delta = a - b;

    if delta.abs() <= 1.0 {
        0
    } else if delta > 0.0 {
        1
    } else {
        -1
    }
}

#[test]
fn tree_set_drops_first_equal_on_search_path() {
    let mut set = JavaTreeSet::new();

    for value in [0.0, 2.0, 4.0, 6.0, 5.2, 0.9] {
        set.insert(value, tolerance_compare);
    }

    assert_eq!(set.into_vec(), vec![0.0, 2.0, 4.0, 6.0]);
}

#[test]
fn tree_set_keeps_order_after_rotations() {
    let mut set = JavaTreeSet::new();

    for value in [9, 8, 7, 6, 5, 4, 3, 2, 1, 5] {
        set.insert(value, |a: &i32, b: &i32| a - b);
    }

    assert_eq!(set.len(), 9);
    assert_eq!(set.into_vec(), (1..=9).collect::<Vec<_>>());
}

#[test]
fn rooms_sort_before_items_in_descending_id_order() {
    let mut objects = vec![
        TreeObject::item(3),
        TreeObject::room(1),
        TreeObject::item(7),
        TreeObject::room(5),
    ];
    objects.sort();

    assert_eq!(
        objects,
        vec![
            TreeObject::room(5),
            TreeObject::room(1),
            TreeObject::item(7),
            TreeObject::item(3),
        ]
    );
}
