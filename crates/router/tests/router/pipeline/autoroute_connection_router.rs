use std::sync::Arc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemSet};
use oxitrace_io::{BoardReadResult, read_board};
use oxitrace_router::autoroute_attempt_result::AutorouteAttemptState;
use oxitrace_router::connectable::is_connectable;
use oxitrace_router::maze::connectable_items;
use oxitrace_router::pipeline::{ConnectionAttempt, ConnectionRouter};
use oxitrace_router::post_load::prepare_loaded_board;
use oxitrace_router::settings::RouterSettings;

const VENDOR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../vendor/freerouting");

fn load_prepared_board(path: &str) -> (BasicBoard, RouterSettings) {
    let bytes = std::fs::read(format!("{VENDOR}/{path}")).expect("board readable");
    let BoardReadResult::Success { board, .. } = read_board(&bytes, None) else {
        panic!("{path} must parse");
    };
    let mut board = *board;
    let mut settings = RouterSettings::default();
    assert!(settings.fanout_enabled && settings.optimizer_enabled);
    settings.fanout_enabled = false;
    settings.optimizer_enabled = false;
    prepare_loaded_board(&mut board, &mut settings);
    assert_eq!(settings.layer_count(), board.layer_count() as usize);

    (board, settings)
}

fn unconnected_count(board: &BasicBoard, item: &Arc<Item>, net: i32) -> usize {
    let connected = item.connected_set(board, net);

    connectable_items(board, net)
        .iter()
        .filter(|i| !connected.contains_key(&i.key()))
        .count()
}

fn first_unrouted_item(board: &BasicBoard) -> Option<(Arc<Item>, i32)> {
    board
        .items()
        .filter(|item| is_connectable(item))
        .find_map(|item| {
            let net = *item.net_numbers.first()?;

            (unconnected_count(board, item, net) > 0).then(|| (Arc::clone(item), net))
        })
}

#[test]
fn tutorial_board_has_no_connection_to_route_after_post_load() {
    let (board, _) = load_prepared_board("examples/tutorial_board/tutorial_board.dsn");

    assert!(first_unrouted_item(&board).is_none());
}

#[test]
fn routes_first_connection_of_two_pin_board() {
    let (mut board, settings) = load_prepared_board("fixtures/scoring-perfect-two-pin.dsn");
    let (item, net) = first_unrouted_item(&board).expect("two-pin board has one connection");
    let unconnected_before = unconnected_count(&board, &item, net);
    let traces_before = board.traces().len();
    let mut router = ConnectionRouter::new(&board, settings);
    let mut ripped_items = ItemSet::new();
    let result = router.route(
        &mut board,
        &mut ConnectionAttempt {
            item: &item,
            net_number: net,
            ripped_items: &mut ripped_items,
            ripup_costs: None,
            pass_no: 1,
            nets_not_to_rip: &[],
        },
    );

    assert_eq!(result.state, AutorouteAttemptState::Routed, "{result}");

    let item = board
        .item(item.id)
        .cloned()
        .expect("start item stays on board");

    assert!(unconnected_count(&board, &item, net) < unconnected_before);
    assert!(board.traces().len() > traces_before);

    let layer_count = board.layer_count();
    let max_net = board.rules.nets.max_net_number();

    for item in board.items() {
        assert!(item.net_numbers.iter().all(|&n| n > 0 && n <= max_net));

        if let Some(trace) = item.trace() {
            assert!((0..layer_count).contains(&trace.layer));
            assert!(trace.polyline.corner_count() >= 2);
            assert!(trace.half_width > 0);
        }
    }

    assert!(board.autoroute_hook.is_none());
}
