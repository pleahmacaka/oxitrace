use std::path::{Path, PathBuf};

use oxitrace_board::items::ItemKind;
use oxitrace_io::kicad::{KiCadProject, SexprNode, append_routing, read_kicad_pcb};

use crate::load;

const UNITS_PER_MM: f64 = 10000.0;
const TOLERANCE: f64 = 2.0;

fn board_files() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/freerouting/fixtures");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("fixtures")
        .flatten()
        .filter(|e| e.path().is_dir())
        .flat_map(|e| std::fs::read_dir(e.path()).expect("fixture dir").flatten())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "kicad_pcb"))
        .collect();

    files.sort();
    files
}

fn project_for(path: &Path) -> Option<KiCadProject> {
    let text = std::fs::read_to_string(path.with_extension("kicad_pro")).ok()?;

    KiCadProject::parse(&text, "project").ok()
}

struct FilePad {
    center: (f64, f64),
    size: (f64, f64),
    angle: f64,
    shape: String,
    side: Option<bool>,
}

fn file_pads(root: &SexprNode) -> Vec<FilePad> {
    let mut pads = Vec::new();

    for footprint in root
        .lists()
        .filter(|n| n.keyword == "footprint" || n.keyword == "module")
    {
        let at = footprint.child("at").expect("footprint at");
        let (fx, fy, fa) = (at.number(0, 0.0), at.number(1, 0.0), at.number(2, 0.0));
        let (cos, sin) = (fa.to_radians().cos(), fa.to_radians().sin());

        for pad in footprint.children_named("pad") {
            let has_copper = pad
                .child("layers")
                .is_some_and(|l| l.atoms().any(|a| a.ends_with(".Cu")));
            let drilled = pad.child("drill").is_some_and(|d| d.number(0, 0.0) > 0.0);

            if !has_copper && !drilled {
                continue;
            }

            let pad_at = pad.child("at").expect("pad at");
            let (px, py) = (pad_at.number(0, 0.0), pad_at.number(1, 0.0));
            let size = pad.child("size").expect("pad size");

            pads.push(FilePad {
                center: (fx + px * cos + py * sin, fy - px * sin + py * cos),
                size: (size.number(0, 0.0), size.number(1, 0.0)),
                angle: pad_at.number(2, 0.0),
                shape: if has_copper { pad.atom(2) } else { "circle" }.to_string(),
                side: pad.child("layers").and_then(|l| {
                    let copper: Vec<&str> = l.atoms().filter(|a| a.ends_with(".Cu")).collect();

                    match copper.as_slice() {
                        ["F.Cu"] => Some(true),
                        ["B.Cu"] => Some(false),
                        _ => None,
                    }
                }),
            });
        }
    }

    pads
}

fn expected_corners(pad: &FilePad) -> Vec<(f64, f64)> {
    let (hw, hh) = (pad.size.0 / 2.0, pad.size.1 / 2.0);
    let (cos, sin) = (pad.angle.to_radians().cos(), pad.angle.to_radians().sin());

    [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)]
        .into_iter()
        .map(|(x, y)| {
            let wx = pad.center.0 + x * cos + y * sin;
            let wy = pad.center.1 - x * sin + y * cos;

            (wx * UNITS_PER_MM, -wy * UNITS_PER_MM)
        })
        .collect()
}

fn expected_half_extents(pad: &FilePad) -> (f64, f64) {
    let (cos, sin) = (
        pad.angle.to_radians().cos().abs(),
        pad.angle.to_radians().sin().abs(),
    );
    let (w, h) = pad.size;
    let r = w.min(h) / 2.0;
    let (x, y) = match pad.shape.as_str() {
        "circle" => (r, r),
        "oval" if w >= h => ((w - h) / 2.0 * cos + r, (w - h) / 2.0 * sin + r),
        "oval" => ((h - w) / 2.0 * sin + r, (h - w) / 2.0 * cos + r),
        _ => (w / 2.0 * cos + h / 2.0 * sin, w / 2.0 * sin + h / 2.0 * cos),
    };

    (x * UNITS_PER_MM, y * UNITS_PER_MM)
}

#[test]
fn every_pad_of_every_board_file_lands_on_its_file_geometry() {
    let files = board_files();

    assert!(!files.is_empty());

    for path in files {
        let name = path.display().to_string();
        let text = std::fs::read_to_string(&path).expect("board file");
        let root = SexprNode::parse(&text).expect("s-expression");
        let json = read_kicad_pcb(&text, project_for(&path).as_ref(), "board").expect(&name);
        let board = load(&serde_json::to_vec(&json).expect("json"));
        let expected = file_pads(&root);
        let mut pins = board.pins();

        pins.sort_by_key(|p| match &p.kind {
            ItemKind::Pin(pin) => (p.component_id, pin.pin_index),
            _ => (i32::MAX, 0),
        });

        assert_eq!(pins.len(), expected.len(), "{name}");

        for (index, (pin, pad)) in pins.iter().zip(&expected).enumerate() {
            let ItemKind::Pin(p) = &pin.kind else {
                panic!("{name}: item {index} is not a pin");
            };
            let shape = p
                .shapes(pin, &board)
                .iter()
                .flatten()
                .next()
                .unwrap_or_else(|| panic!("{name}: pin {index} has no shape"));
            let corners = shape.corner_approx_arr();
            let bounds = shape.bounding_box();
            let (min_x, max_x, min_y, max_y) = (
                f64::from(bounds.ll.x),
                f64::from(bounds.ur.x),
                f64::from(bounds.ll.y),
                f64::from(bounds.ur.y),
            );
            let center = (pad.center.0 * UNITS_PER_MM, -pad.center.1 * UNITS_PER_MM);
            let (hx, hy) = expected_half_extents(pad);
            let tolerance = if pad.shape == "rect" || pad.shape == "roundrect" {
                TOLERANCE
            } else {
                0.1 * hx.max(hy) + TOLERANCE
            };

            for (actual, wanted) in [
                (min_x, center.0 - hx),
                (max_x, center.0 + hx),
                (min_y, center.1 - hy),
                (max_y, center.1 + hy),
            ] {
                assert!(
                    (actual - wanted).abs() <= tolerance,
                    "{name}: pin {index} {} {:?} at {} bounds {actual} expected {wanted}",
                    pad.shape,
                    pad.size,
                    pad.angle
                );
            }

            if let Some(front) = pad.side {
                let layer = if front { 0 } else { board.layer_count() - 1 };

                assert_eq!(
                    (pin.first_layer(&board), pin.last_layer(&board)),
                    (layer, layer),
                    "{name}: pin {index} copper layer"
                );
            }

            if pad.shape == "rect" || pad.shape == "roundrect" {
                for (x, y) in expected_corners(pad) {
                    assert!(
                        corners
                            .iter()
                            .any(|c| (c.x - x).abs() <= TOLERANCE && (c.y - y).abs() <= TOLERANCE),
                        "{name}: pin {index} misses corner ({x}, {y})"
                    );
                }
            }
        }
    }
}

#[test]
fn routed_items_append_with_board_net_numbers() {
    let text = "(kicad_pcb (version 20211014)\n  (net 0 \"\")\n  (net 1 \"GND\")\n)\n";
    let original = read_kicad_pcb(text, None, "board").expect("board");
    let mut routed = original.clone();

    routed.layers = vec![
        oxitrace_io::kicad::LayerJson {
            index: 0,
            name: Some("F.Cu".to_string()),
            layer_type: None,
        },
        oxitrace_io::kicad::LayerJson {
            index: 1,
            name: Some("B.Cu".to_string()),
            layer_type: None,
        },
    ];
    routed.traces.push(oxitrace_io::kicad::TraceJson {
        id: 1,
        net_name: Some("GND".to_string()),
        width: 0.25,
        layer_index: 1,
        points: vec![
            oxitrace_io::kicad::Point2D::new(1.0, 2.0),
            oxitrace_io::kicad::Point2D::new(3.0, 2.0),
        ],
    });

    let (written, segments, vias) = append_routing(text, &original, &routed).expect("written");
    let reparsed = SexprNode::parse(&written).expect("s-expression");
    let segment = reparsed.child("segment").expect("segment");

    assert_eq!((segments, vias), (1, 0));
    assert_eq!(segment.child("net").map(|n| n.atom(0)), Some("1"));
    assert_eq!(segment.child("layer").map(|l| l.atom(0)), Some("B.Cu"));
}
