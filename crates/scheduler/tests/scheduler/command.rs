use oxitrace_board::command::{Command, CommandError};
use oxitrace_geometry::{IntPoint, Point};

use crate::load;

#[test]
fn add_trace_undo_redo_and_delete_report_diffs() {
    let mut loaded = load("routing-without-vias.dsn");
    let board = &mut loaded.board;
    let count = board.items().count();
    let center = IntPoint::new(
        (board.bounding_box.ll.x + board.bounding_box.ur.x) / 2,
        (board.bounding_box.ll.y + board.bounding_box.ur.y) / 2,
    );
    let add = Command::AddTrace {
        net: 1,
        points: vec![center, IntPoint::new(center.x + 5000, center.y)],
        layer: 0,
        width: 0,
    };

    let added = add.apply(board).expect("trace is added").diff;
    assert!(!added.added.is_empty());
    assert!(added.removed.is_empty());
    let ids: Vec<i32> = added.added.iter().map(|i| i.id).collect();

    let undone = Command::Undo.apply(board).expect("undo works").diff;
    assert_eq!(undone.removed, ids);
    assert_eq!(board.items().count(), count);

    let redone = Command::Redo.apply(board).expect("redo works").diff;
    assert_eq!(redone.added.iter().map(|i| i.id).collect::<Vec<_>>(), ids);

    let deleted = Command::DeleteItems { ids: ids.clone() }
        .apply(board)
        .expect("delete works")
        .diff;
    assert_eq!(deleted.removed, ids);
    assert_eq!(board.items().count(), count);
}

#[test]
fn move_component_changes_its_items_and_undoes() {
    let mut loaded = load("routing-without-vias.dsn");
    let board = &mut loaded.board;
    let Some(Point::Int(from)) = board.components.get(1).location() else {
        panic!("component 1 has an integer location");
    };
    let to = IntPoint::new(from.x + 1000, from.y);

    let moved = Command::MoveComponent {
        component: 1,
        to,
        rotation: 0.0,
        flip: false,
    }
    .apply(board)
    .expect("component moves")
    .diff;
    assert!(!moved.changed.is_empty());
    assert!(moved.changed.iter().all(|i| i.component_id == 1));
    assert_eq!(board.components.get(1).location(), Some(Point::Int(to)));

    Command::Undo.apply(board).expect("undo works");
    assert_eq!(board.components.get(1).location(), Some(Point::Int(from)));
}

#[test]
fn invalid_commands_are_rejected_without_changes() {
    let mut loaded = load("routing-without-vias.dsn");
    let board = &mut loaded.board;
    let point = IntPoint::new(0, 0);

    let unknown_net = Command::AddTrace {
        net: 100_000,
        points: vec![point, IntPoint::new(10, 0)],
        layer: 0,
        width: 0,
    };
    assert_eq!(
        unknown_net.apply(board).err(),
        Some(CommandError::UnknownNet(100_000))
    );

    let degenerate = Command::AddTrace {
        net: 1,
        points: vec![point, point],
        layer: 0,
        width: 0,
    };
    assert_eq!(
        degenerate.apply(board).err(),
        Some(CommandError::InvalidTrace)
    );

    let missing = Command::MoveComponent {
        component: 100_000,
        to: point,
        rotation: 0.0,
        flip: false,
    };
    assert_eq!(
        missing.apply(board).err(),
        Some(CommandError::UnknownComponent(100_000))
    );
}
