use oxitrace_protocol::RouteOptions;
use oxitrace_scheduler::LoadedBoard;

use crate::{fixture, load};

#[test]
fn kicad_json_input_routes_to_a_kicad_session() {
    let named = load("Issue787-kicad-ipc/dev-board-ipc.json");
    let options = RouteOptions {
        max_passes: Some(1),
        optimizer_enabled: Some(false),
        fanout_enabled: Some(false),
        ..RouteOptions::default()
    };
    let bytes = std::fs::read(fixture("Issue787-kicad-ipc/dev-board-ipc.json")).expect("fixture");
    let mut loaded = LoadedBoard::load(&bytes, "board.txt", &options).expect("content detection");

    assert!(named.kicad_input());
    assert!(loaded.kicad_input());
    assert_eq!(loaded.result_file_name(), "board.json");

    loaded.route(None);
    let result = String::from_utf8(loaded.result().expect("result")).expect("utf-8");

    assert!(result.trim_start().starts_with('{'));
    assert!(result.contains("\"designName\": \"board\""));
    assert!(!result.contains("\"traces\": []"));
}
