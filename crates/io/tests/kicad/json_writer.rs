use oxitrace_io::kicad::{KiCadBoardJson, write, write_json};

use crate::{DESIGNS, count, fixture, load};

#[test]
fn written_session_reloads_with_same_routing_items() {
    for name in DESIGNS {
        let board = load(&fixture(name));
        let text = write_json(&board, Some("design"));
        let reloaded = load(text.as_bytes());
        let json: KiCadBoardJson = serde_json::from_str(&text).expect("valid JSON");

        assert_eq!(json.design_name.as_deref(), Some("design"));
        assert_eq!(json.unit.as_deref(), Some("MM"));
        assert_eq!(json.resolution, 10000.0);
        assert_eq!(reloaded.layer_count(), board.layer_count(), "{name}");
        assert_eq!(
            reloaded.rules.nets.max_net_number(),
            board.rules.nets.max_net_number(),
            "{name}"
        );
        assert_eq!(
            count(&reloaded, |i| i.is_via()),
            count(&board, |i| i.is_via()),
            "{name}"
        );
        assert_eq!(
            count(&reloaded, |i| i.is_conduction_area()),
            count(&board, |i| i.is_conduction_area()),
            "{name}"
        );
        assert_eq!(
            json.traces.len(),
            count(&board, |i| i.trace().is_some()),
            "{name}"
        );
    }
}

#[test]
fn written_geometry_keeps_board_resolution_and_kicad_axes() {
    let board = load(&fixture("Issue787-kicad-ipc/dev-board-ipc.json"));
    let json = write(&board, None);
    let outline = json.outline.expect("outline");

    assert_eq!(json.design_name.as_deref(), Some("KiCad_Design"));
    assert!((outline.clearance - 0.5).abs() < 1e-9);
    assert!(outline.corners.len() >= 4);

    for corner in &outline.corners {
        assert_eq!(corner.x, (corner.x * 1e4).round() / 1e4);
        assert!(corner.y > 0.0, "KiCad y axis points down: {corner:?}");
    }

    let default_class = json
        .net_classes
        .iter()
        .find(|c| c.name.as_deref() == Some("default"))
        .expect("default class");

    assert!(default_class.trace_width > 0.0);
    assert_eq!(default_class.via_drill, default_class.via_diameter * 0.5);
}
