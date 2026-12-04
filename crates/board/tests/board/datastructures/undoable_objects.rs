use oxitrace_board::datastructures::{Storable, UndoableObjects};

#[derive(Clone, Debug, PartialEq)]
struct Thing {
    id: i32,
    value: i32,
}

impl Storable for Thing {
    type Key = i32;

    fn key(&self) -> i32 {
        self.id
    }
}

fn state(list: &UndoableObjects<Thing>) -> Vec<(i32, i32)> {
    list.iter().map(|t| (t.id, t.value)).collect()
}

#[test]
fn undo_and_redo_restore_snapshots() {
    let mut list = UndoableObjects::new();
    list.insert(Thing { id: 1, value: 10 });
    list.insert(Thing { id: 2, value: 20 });
    list.generate_snapshot();

    list.save_for_undo(&1);
    list.get_mut(&1).unwrap().value = 11;
    list.delete(&2);
    list.insert(Thing { id: 3, value: 30 });
    assert_eq!(state(&list), [(1, 11), (3, 30)]);

    let mut cancelled = Vec::new();
    let mut restored = Vec::new();
    assert!(list.undo(Some(&mut cancelled), Some(&mut restored)));
    assert_eq!(state(&list), [(1, 10), (2, 20)]);
    assert_eq!(cancelled.len(), 2);
    assert_eq!(restored.len(), 2);

    assert!(list.redo(None, None));
    assert_eq!(state(&list), [(1, 11), (3, 30)]);
    assert!(!list.redo(None, None));

    assert!(list.undo(None, None));
    list.insert(Thing { id: 4, value: 40 });
    assert!(!list.redo(None, None));
    assert_eq!(state(&list), [(1, 10), (2, 20), (4, 40)]);
}

#[test]
fn pop_snapshot_merges_levels() {
    let mut list = UndoableObjects::new();
    list.insert(Thing { id: 1, value: 1 });
    list.generate_snapshot();
    list.save_for_undo(&1);
    list.get_mut(&1).unwrap().value = 2;
    list.generate_snapshot();

    assert!(list.pop_snapshot());
    assert_eq!(list.stack_level(), 1);
    assert_eq!(state(&list), [(1, 2)]);
    assert!(list.undo(None, None));
    assert_eq!(state(&list), [(1, 1)]);
}
