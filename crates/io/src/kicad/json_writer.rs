// ported from: io/kicad/KiCadJsonWriter.java

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_board::structure::Unit;
use oxitrace_geometry::{FloatPoint, PolylineShapeOps};

use super::board_json::{
    ConductionAreaJson, KiCadBoardJson, LayerJson, NetClassJson, NetJson, OutlineJson, Point2D,
    TraceJson, ViaJson,
};
use super::java_format::two_decimals;

pub fn write(board: &BasicBoard, design_name: Option<&str>) -> KiCadBoardJson {
    let (sf, unit) = match board.communication.unit {
        Unit::Mil => (254.0, "MIL"),
        Unit::Um => (10.0, "UM"),
        _ => (10000.0, "MM"),
    };
    let rules = &board.rules;
    let exact = |v: f64| (v * 1e6).round() / 1e6;
    let point = |p: FloatPoint| Point2D::new(exact(p.x / sf), exact(-p.y / sf));
    let net_name = |item: &Item| {
        item.net_numbers
            .first()
            .and_then(|n| rules.nets.get(*n))
            .map(|n| n.name.clone())
    };

    let mut json = KiCadBoardJson {
        design_name: Some(design_name.unwrap_or("KiCad_Design").to_string()),
        unit: Some(unit.to_string()),
        resolution: sf,
        ..KiCadBoardJson::default()
    };

    json.layers = board
        .layer_structure
        .layers
        .iter()
        .enumerate()
        .map(|(i, l)| LayerJson {
            index: i as i32,
            name: Some(l.name.clone()),
            layer_type: Some(if l.is_signal { "signal" } else { "plane" }.to_string()),
        })
        .collect();

    json.nets = rules
        .nets
        .all()
        .iter()
        .map(|net| NetJson {
            id: net.net_number,
            name: Some(net.name.clone()),
            class_name: Some(rules.net_classes.get(net.net_class()).name().to_string()),
            contains_plane: net.contains_plane(),
        })
        .collect();

    json.net_classes = rules
        .net_classes
        .iter()
        .map(|(id, class)| {
            let clearance_class = class.trace_clearance_class();
            let via_diameter = class
                .via_rule()
                .map(|r| rules.via_rules.get(r))
                .filter(|r| r.via_count() > 0)
                .map(|r| rules.via_infos.get(r.via(0)).padstack())
                .and_then(|p| board.library.padstacks.as_ref()?.get(p))
                .and_then(|p| p.shape(0))
                .map_or(0.8, |s| f64::from(s.bounding_box().width()) / sf);

            NetClassJson {
                name: Some(class.name().to_string()),
                clearance: two_decimals(
                    f64::from(rules.clearance_matrix.value(
                        clearance_class,
                        clearance_class,
                        0,
                        false,
                    )) / sf,
                ),
                trace_width: two_decimals(f64::from(2 * class.trace_half_width(0)) / sf),
                via_diameter: two_decimals(via_diameter),
                via_drill: two_decimals(via_diameter * 0.5),
                net_names: rules
                    .nets
                    .all()
                    .iter()
                    .filter(|n| n.net_class() == id)
                    .map(|n| n.name.clone())
                    .collect(),
            }
        })
        .collect();

    if let Some(item) = board.outline()
        && let Some(outline) = item.board_outline()
    {
        let class = item.clearance_class as i32;
        json.outline = Some(OutlineJson {
            clearance: two_decimals(
                f64::from(rules.clearance_matrix.value(class, class, 0, false)) / sf,
            ),
            corners: outline
                .shapes
                .iter()
                .flat_map(|s| s.bounded_corners())
                .map(|p| point(p.to_float()))
                .collect(),
        });
    }

    for item in board.items() {
        match &item.kind {
            ItemKind::PolylineTrace(trace) => json.traces.push(TraceJson {
                id: json.traces.len() as i32 + 1,
                net_name: net_name(item),
                width: exact(f64::from(2 * trace.half_width) / sf),
                layer_index: trace.layer,
                points: trace
                    .polyline
                    .corners()
                    .iter()
                    .map(|p| point(p.to_float()))
                    .collect(),
            }),
            ItemKind::Via(via) => {
                let layer_count = board.layer_count();
                let padstack = board
                    .library
                    .padstacks
                    .as_ref()
                    .and_then(|p| p.get(via.padstack_id));
                let has_shape = |l: i32| padstack.is_some_and(|p| p.shape(l).is_some());
                let first = (0..layer_count)
                    .find(|l| has_shape(*l))
                    .unwrap_or(layer_count);
                let last = (0..layer_count).rev().find(|l| has_shape(*l)).unwrap_or(-1);
                let diameter = padstack
                    .and_then(|p| p.shape(first))
                    .map_or(0.8, |s| f64::from(s.bounding_box().width()) / sf);

                json.vias.push(ViaJson {
                    id: json.vias.len() as i32 + 1,
                    net_name: net_name(item),
                    position: point(via.center.to_float()),
                    diameter: exact(diameter),
                    drill: exact(diameter * 0.5),
                    start_layer_index: first,
                    end_layer_index: last,
                });
            }
            ItemKind::ConductionArea(area) => json.conduction_areas.push(ConductionAreaJson {
                id: json.conduction_areas.len() as i32 + 1,
                net_name: net_name(item),
                layer_index: area.area.layer,
                is_obstacle: area.is_obstacle,
                polygon: area
                    .area
                    .area(item, board)
                    .map(|a| a.corner_approx_arr())
                    .unwrap_or_default()
                    .into_iter()
                    .map(point)
                    .collect(),
            }),
            _ => {}
        }
    }

    json
}

pub fn write_json(board: &BasicBoard, design_name: Option<&str>) -> String {
    serde_json::to_string_pretty(&write(board, design_name)).unwrap_or_default()
}
