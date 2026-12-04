use oxitrace_board::items::ItemKind;
use oxitrace_geometry::PolylineShapeOps;
use oxitrace_io::BoardReadResult;
use oxitrace_io::kicad::{
    BOARD_EDGE_CLEARANCE_CLASS_NAME, KiCadBoardJson, import_session, read_board,
};

use crate::{DESIGNS, count, fixture, load};

#[test]
fn dev_board_ipc_extraction_matches_original_expectations() {
    let board = load(&fixture("Issue787-kicad-ipc/dev-board-ipc.json"));
    let matrix = &board.rules.clearance_matrix;
    let edge_class = matrix
        .get_no(BOARD_EDGE_CLEARANCE_CLASS_NAME)
        .expect("board edge class");
    let outline = board.outline().expect("outline");

    assert_eq!(board.layer_count(), 2);
    assert_eq!(board.components.count(), 21);
    assert!(edge_class > 1);
    assert_eq!(outline.clearance_class, edge_class);
    assert_eq!(matrix.value(edge_class as i32, 1, 0, false), 5000);
    assert_eq!(board.rules.nets.max_net_number(), 47);
    assert_eq!(board.pins().len(), 145);
}

#[test]
fn every_design_fixture_loads_with_all_items() {
    for name in DESIGNS {
        let bytes = fixture(name);
        let json: KiCadBoardJson = serde_json::from_slice(&bytes).expect("valid JSON");
        let board = load(&bytes);
        let pads: usize = json.components.iter().map(|c| c.pads.len()).sum();

        assert_eq!(board.layer_count() as usize, json.layers.len(), "{name}");
        assert_eq!(board.components.count(), json.components.len(), "{name}");
        assert_eq!(board.pins().len(), pads, "{name}");
        assert!(
            board.rules.nets.max_net_number() as usize >= json.nets.len(),
            "{name}"
        );
        assert_eq!(count(&board, |i| i.is_via()), json.vias.len(), "{name}");
        assert_eq!(
            count(&board, |i| i.is_conduction_area()),
            json.conduction_areas.len(),
            "{name}"
        );
        assert_eq!(board.communication.resolution, 10000, "{name}");
        assert_eq!(board.communication.host_cad.as_deref(), Some("KiCad"));

        if !json.traces.is_empty() {
            assert!(count(&board, |i| i.trace().is_some()) > 0, "{name}");
        }
    }
}

#[test]
fn padstacks_carry_descriptive_names() {
    let board = load(&fixture("Issue368-CorneyIslandWireless_input_design.json"));
    let padstacks = board.library.padstacks.as_ref().expect("padstacks");
    let names: Vec<&str> = (1..=padstacks.count() as i32)
        .filter_map(|id| padstacks.get(id))
        .map(|p| p.name.as_str())
        .collect();

    assert!(names.contains(&"defaultVia"), "{names:?}");
    assert!(
        names
            .iter()
            .any(|n| n.contains("Pad_") && n.ends_with("_um")),
        "{names:?}"
    );
}

#[test]
fn missing_outline_generates_padded_box() {
    let json = r#"{"components":[{"reference":"R1","position":{"x":10,"y":20},"pads":[]}],"outline":null}"#;

    let BoardReadResult::Success {
        board, warnings, ..
    } = read_board(json.as_bytes(), None)
    else {
        panic!("board expected");
    };
    let outline = board
        .outline()
        .and_then(|o| o.board_outline())
        .expect("outline");
    let bounds = outline.shapes[0].bounding_box();

    assert_eq!(warnings.len(), 1);
    assert_eq!((bounds.ll.x, bounds.ur.x), (50_000, 150_000));
    assert_eq!((bounds.ll.y, bounds.ur.y), (-250_000, -150_000));
}

#[test]
fn empty_and_broken_payloads_are_parse_errors() {
    let empty = read_board(b"  ", None);
    let broken = read_board(b"{\"layers\": 3}", None);

    assert!(matches!(
        empty,
        BoardReadResult::ParseError { ref location, .. } if location == "json_root"
    ));
    assert!(matches!(
        broken,
        BoardReadResult::ParseError { ref location, .. } if location == "json_payload"
    ));
}

#[test]
fn session_import_adds_routed_traces() {
    let mut board = load(&fixture(
        "Issue733-kicad_complex_hierarchy_input_design.json",
    ));
    let before = count(&board, |i| matches!(i.kind, ItemKind::PolylineTrace(_)));

    import_session(
        &fixture("Issue733-kicad_complex_hierarchy_output_session.json"),
        &mut board,
    )
    .expect("session imports");

    assert_eq!(before, 0);
    assert!(count(&board, |i| i.trace().is_some()) > 0);
}
