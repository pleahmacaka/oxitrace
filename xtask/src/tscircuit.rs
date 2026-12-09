use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use oxitrace_board::drc::board_unit_to_um;
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_board::structure::FixedState;
use oxitrace_geometry::{IntBox, IntPoint, Point, Polyline, PolylineShapeOps};
use oxitrace_io::write_ses;
use serde_json::{Value, json};

use super::Result;
use crate::quality::load;

fn mm_per_unit(board: &BasicBoard) -> f64 {
    board_unit_to_um(board) / 1000.0
}

fn layer_name(board: &BasicBoard, layer: i32) -> String {
    if layer == 0 {
        "top".into()
    } else if layer == board.layer_count() - 1 {
        "bottom".into()
    } else {
        format!("inner{layer}")
    }
}

fn layer_index(board: &BasicBoard, name: &str) -> Option<i32> {
    match name {
        "top" => Some(0),
        "bottom" => Some(board.layer_count() - 1),
        other => other.strip_prefix("inner")?.parse().ok(),
    }
}

fn net_id(net: i32) -> String {
    format!("n{net}")
}

fn net_of(connection: &str) -> Option<i32> {
    let digits: String = connection
        .strip_prefix('n')?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();

    digits.parse().ok()
}

fn blocks_routing(item: &Item) -> bool {
    match &item.kind {
        ItemKind::Pin(_)
        | ItemKind::Via(_)
        | ItemKind::PolylineTrace(_)
        | ItemKind::ObstacleArea(_)
        | ItemKind::WireObstacleArea(_) => true,
        ItemKind::ConductionArea(area) => area.is_obstacle,
        _ => false,
    }
}

fn rect(bounds: &IntBox, mm: f64, layer: String, nets: &[String], pour: bool) -> Value {
    let (ll, ur) = (bounds.ll, bounds.ur);

    json!({
        "type": "rect",
        "layers": [layer],
        "center": {
            "x": (f64::from(ll.x) + f64::from(ur.x)) / 2.0 * mm,
            "y": (f64::from(ll.y) + f64::from(ur.y)) / 2.0 * mm,
        },
        "width": (f64::from(ur.x) - f64::from(ll.x)) * mm,
        "height": (f64::from(ur.y) - f64::from(ll.y)) * mm,
        "connectedTo": nets,
        "isCopperPour": pour,
    })
}

fn obstacles(board: &BasicBoard, mm: f64) -> Vec<Value> {
    let mut out = Vec::new();

    for item in board.items().filter(|i| blocks_routing(i)) {
        let nets: Vec<String> = item.net_numbers.iter().map(|&n| net_id(n)).collect();
        let pour = matches!(item.kind, ItemKind::ConductionArea(_));

        for index in 0..item.tile_shape_count(board) {
            if let Some(shape) = item.tile_shape(board, index) {
                let layer = layer_name(board, item.shape_layer(board, index));
                out.push(rect(&shape.bounding_box(), mm, layer, &nets, pour));
            }
        }
    }

    out
}

fn connections(board: &BasicBoard, mm: f64) -> Vec<Value> {
    let mut points: BTreeMap<i32, Vec<Value>> = BTreeMap::new();

    for pin in board.pins() {
        let Some(center) = pin.drill_center(board) else {
            continue;
        };
        let layers: Vec<String> = (pin.first_layer(board)..=pin.last_layer(board))
            .map(|layer| layer_name(board, layer))
            .collect();

        for &net in pin.net_numbers.iter().filter(|&&n| n > 0) {
            points.entry(net).or_default().push(json!({
                "x": f64::from(center.x) * mm,
                "y": f64::from(center.y) * mm,
                "layers": layers,
            }));
        }
    }

    points
        .into_iter()
        .filter(|(_, pins)| pins.len() > 1)
        .map(|(net, pins)| {
            json!({
                "name": net_id(net),
                "nominalTraceWidth": f64::from(board.rules.trace_half_width(net, 0)) * 2.0 * mm,
                "pointsToConnect": pins,
            })
        })
        .collect()
}

struct ViaChoice {
    padstack: i32,
    clearance_class: usize,
}

fn via_for(board: &BasicBoard, net: i32) -> Option<ViaChoice> {
    let rules = &board.rules;
    let class = rules
        .nets
        .get(net)
        .map(|n| rules.net_classes.get(n.net_class()));
    let rule = class
        .and_then(|c| c.via_rule())
        .or_else(|| rules.default_via_rule())?;
    let info = rules
        .via_infos
        .get(*rules.via_rules.get(rule).vias().first()?);

    Some(ViaChoice {
        padstack: info.padstack(),
        clearance_class: usize::try_from(info.clearance_class_index()).unwrap_or(0),
    })
}

fn via_diameter_mm(board: &BasicBoard, mm: f64) -> Option<f64> {
    let via = via_for(board, 1)?;
    let bounds = board
        .library
        .padstacks
        .as_ref()?
        .get(via.padstack)?
        .shape(0)?
        .bounding_box();

    Some((f64::from(bounds.ur.x) - f64::from(bounds.ll.x)) * mm)
}

pub fn export(dsn: &Path, srj: &Path) -> Result<()> {
    let (board, ..) = load(dsn)?;
    let mm = mm_per_unit(&board);
    let connections = connections(&board, mm);
    let min_width = connections
        .iter()
        .filter_map(|c| c["nominalTraceWidth"].as_f64())
        .fold(f64::INFINITY, f64::min);
    let first_net = connections
        .first()
        .and_then(|c| net_of(c["name"].as_str()?))
        .unwrap_or(1);
    let class = board
        .rules
        .nets
        .get(first_net)
        .map(|n| {
            board
                .rules
                .net_classes
                .get(n.net_class())
                .trace_clearance_class()
        })
        .unwrap_or(1);
    let margin = f64::from(board.clearance_value(class, class, 0)) * mm;
    let bounds = board.bounding_box;
    let mut problem = json!({
        "layerCount": board.layer_count(),
        "minTraceWidth": if min_width.is_finite() { min_width } else { 0.15 },
        "defaultObstacleMargin": margin,
        "minTraceToPadEdgeClearance": margin,
        "minViaEdgeToPadEdgeClearance": margin,
        "minPadEdgeToPadEdgeClearance": margin,
        "obstacles": obstacles(&board, mm),
        "connections": connections,
        "bounds": {
            "minX": f64::from(bounds.ll.x) * mm,
            "maxX": f64::from(bounds.ur.x) * mm,
            "minY": f64::from(bounds.ll.y) * mm,
            "maxY": f64::from(bounds.ur.y) * mm,
        },
    });

    if let Some(diameter) = via_diameter_mm(&board, mm) {
        problem["minViaDiameter"] = json!(diameter);
    }

    fs::write(srj, serde_json::to_vec(&problem)?)?;

    Ok(())
}

struct Run {
    layer: i32,
    half_width: i32,
    corners: Vec<Point>,
}

fn flush(board: &mut BasicBoard, run: Option<Run>, net: i32, clearance_class: usize) {
    let Some(mut run) = run else {
        return;
    };

    let pin_center = |corner: &Point| {
        board
            .pins()
            .into_iter()
            .find(|pin| pin.contains_net(net) && pin.contains_copper(board, corner, run.layer))
            .and_then(|pin| pin.drill_center_point(board))
    };

    if let Some(center) = run.corners.first().and_then(pin_center) {
        run.corners.insert(0, center);
    }

    if let Some(center) = run.corners.last().and_then(pin_center) {
        run.corners.push(center);
    }

    run.corners.dedup();

    for pair in run.corners.windows(2) {
        if let Ok(polyline) = Polyline::between(&pair[0], &pair[1]) {
            board.insert_trace(
                polyline,
                run.layer,
                run.half_width.max(1),
                &[net],
                clearance_class,
                FixedState::Unfixed,
            );
        }
    }
}

fn insert_trace(board: &mut BasicBoard, trace: &Value, mm: f64) {
    let Some(net) = trace["connection_name"].as_str().and_then(net_of) else {
        return;
    };
    let Some(found) = board.rules.nets.get(net) else {
        return;
    };
    let clearance_class = usize::try_from(
        board
            .rules
            .net_classes
            .get(found.net_class())
            .trace_clearance_class(),
    )
    .unwrap_or(0);
    let via = via_for(board, net);
    let to_board = |v: &Value| (v.as_f64().unwrap_or_default() / mm).round() as i32;
    let mut run: Option<Run> = None;

    for step in trace["route"].as_array().into_iter().flatten() {
        let at = IntPoint::new(to_board(&step["x"]), to_board(&step["y"]));

        match step["route_type"].as_str() {
            Some("wire") => {
                let Some(layer) = step["layer"].as_str().and_then(|l| layer_index(board, l)) else {
                    continue;
                };

                if run.as_ref().is_some_and(|r| r.layer != layer) {
                    let last = run.as_ref().and_then(|r| r.corners.last().cloned());
                    flush(board, run.take(), net, clearance_class);
                    run = last.map(|corner| Run {
                        layer,
                        half_width: 0,
                        corners: vec![corner],
                    });
                }

                let current = run.get_or_insert_with(|| Run {
                    layer,
                    half_width: 0,
                    corners: Vec::new(),
                });
                current.layer = layer;
                current.half_width = current.half_width.max(to_board(&step["width"]) / 2);
                current.corners.push(Point::Int(at));
            }
            Some("via") => {
                flush(board, run.take(), net, clearance_class);

                if let Some(via) = &via {
                    board.insert_via(
                        via.padstack,
                        at,
                        &[net],
                        via.clearance_class,
                        FixedState::Unfixed,
                        false,
                    );
                }
            }
            _ => {}
        }
    }

    flush(board, run, net, clearance_class);
}

pub fn import(dsn: &Path, routed: &Path, ses: &Path) -> Result<()> {
    let (mut board, parser, design) = load(dsn)?;
    let mm = mm_per_unit(&board);
    let output: Value = serde_json::from_slice(&fs::read(routed)?)?;

    for trace in output["traces"].as_array().into_iter().flatten() {
        insert_trace(&mut board, trace, mm);
    }

    fs::write(ses, write_ses(&board, &parser, &design)?)?;

    Ok(())
}
