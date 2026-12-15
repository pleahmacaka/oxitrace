// ported from: io/kicad/KiCadJsonReader.java

use std::sync::Arc;

use oxitrace_board::equals_ignore_case;
use oxitrace_board::facade::{BasicBoard, ObstacleKind};
use oxitrace_board::items::ObstacleArea;
use oxitrace_board::library::{ConvexShape, PackageParts, PackagePin, Packages, Padstacks};
use oxitrace_board::rules::{BoardRules, ClearanceMatrix, ItemClass, ViaInfo, ViaRule};
use oxitrace_board::state::Communication;
use oxitrace_board::structure::{FixedState, Layer, LayerStructure, Unit};
use oxitrace_geometry::java::round_i32;
use oxitrace_geometry::{
    Area, Circle, FloatPoint, IntBox, IntOctagon, IntPoint, PlacementTransform, Point, Polygon,
    PolygonShape, Polyline, PolylineArea, PolylineShape, Shape, TileShape, Vector,
};

use super::board_json::{KiCadBoardJson, NetClassJson, PadJson, Point2D};
use super::java_format::fixed;
use super::net_class_names::is_kicad_default_net_class_name;
use crate::{BoardReadResult, ParserInfo};

pub const BOARD_EDGE_CLEARANCE_CLASS_NAME: &str = "board_edge";

const OUTLINE_MISSING_WARNING: &str = "Board Outline/Boundary is missing or empty in the JSON file. A supposed board edge around components with 5mm padding was generated.";

pub fn read_board(bytes: &[u8], design_name: Option<&str>) -> BoardReadResult {
    let board_json = match parse(bytes) {
        Ok(Some(json)) => json,
        Ok(None) => {
            return BoardReadResult::ParseError {
                location: "json_root".to_string(),
                detail: "JSON payload is empty or invalid".to_string(),
            };
        }
        Err(detail) => return payload_error(detail),
    };

    match build_board(&board_json) {
        Ok((board, outline_missing)) => {
            let parser = ParserInfo {
                host_cad: board.communication.host_cad.clone(),
                host_version: board.communication.host_version.clone(),
                dsn_file_generated_by_host: false,
                ..ParserInfo::default()
            };
            let design_name = board_json
                .design_name
                .clone()
                .filter(|n| !n.is_empty())
                .or_else(|| design_name.map(str::to_string))
                .unwrap_or_else(|| "KiCad_Design".to_string());
            let warnings = if outline_missing {
                vec![OUTLINE_MISSING_WARNING.to_string()]
            } else {
                Vec::new()
            };

            BoardReadResult::Success {
                board: Box::new(board),
                parser,
                design_name,
                warnings,
                autoroute_settings: None,
            }
        }
        Err(detail) => payload_error(detail),
    }
}

pub fn import_session(bytes: &[u8], board: &mut BasicBoard) -> Result<(), String> {
    let board_json =
        parse(bytes)?.ok_or_else(|| "JSON session file payload is empty or invalid".to_string())?;
    let scale_factor = f64::from(resolution(&board_json).1);

    insert_routing_items(board, &board_json, scale_factor, true)
}

fn parse(bytes: &[u8]) -> Result<Option<KiCadBoardJson>, String> {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }

    serde_json::from_slice(bytes).map_err(|e| e.to_string())
}

fn payload_error(detail: String) -> BoardReadResult {
    BoardReadResult::ParseError {
        location: "json_payload".to_string(),
        detail: format!("Exception occurred: {detail}"),
    }
}

fn resolution(json: &KiCadBoardJson) -> (Unit, i32) {
    let unit = match json.unit.as_deref() {
        Some("MIL") => Unit::Mil,
        Some("UM") => Unit::Um,
        _ => Unit::Mm,
    };
    let resolution = if json.resolution == 1.0 && unit == Unit::Mm {
        10000
    } else {
        java_max(1.0, json.resolution) as i32
    };

    (unit, resolution)
}

fn build_board(json: &KiCadBoardJson) -> Result<(BasicBoard, bool), String> {
    let (unit, resolution) = resolution(json);
    let sf = f64::from(resolution);

    let board_layers: Vec<Layer> = if json.layers.is_empty() {
        vec![Layer::new("F.Cu", true), Layer::new("B.Cu", true)]
    } else {
        json.layers
            .iter()
            .map(|l| {
                let is_plane = l
                    .layer_type
                    .as_deref()
                    .is_some_and(|t| equals_ignore_case("plane", t));

                Layer::new(l.name.clone().unwrap_or_default(), !is_plane)
            })
            .collect()
    };
    let layer_count = board_layers.len();
    let layer_structure = LayerStructure::new(board_layers);

    let additional: Vec<&NetClassJson> = json
        .net_classes
        .iter()
        .filter(|c| !is_kicad_default_net_class_name(c.name.as_deref()))
        .collect();
    let kicad_default = json
        .net_classes
        .iter()
        .find(|c| is_kicad_default_net_class_name(c.name.as_deref()));

    let has_edge_clearance = json.outline.as_ref().is_some_and(|o| o.clearance > 0.0);
    let class_count = (additional.len() + 2 + usize::from(has_edge_clearance)).max(2);
    let mut class_names = vec!["null".to_string(), "default".to_string()];
    class_names.extend(
        additional
            .iter()
            .map(|c| c.name.clone().unwrap_or_default()),
    );

    if has_edge_clearance {
        class_names.push(BOARD_EDGE_CLEARANCE_CLASS_NAME.to_string());
    }

    let mut matrix = ClearanceMatrix::new(class_count, layer_count, &class_names);
    let fallback = round_i32(Unit::scale(0.2, Unit::Mm, unit) * sf);
    matrix.set_default_value(fallback);

    let default_clearance = kicad_default
        .filter(|c| c.clearance > 0.0)
        .map_or(fallback, |c| round_i32(c.clearance * sf));
    let clearances: Vec<i32> = std::iter::once(default_clearance)
        .chain(additional.iter().map(|c| round_i32(c.clearance * sf)))
        .collect();

    for (i, &a) in clearances.iter().enumerate() {
        for (j, &b) in clearances.iter().enumerate() {
            matrix.set_value(i + 1, j + 1, if i == j { a } else { a.max(b) });
        }
    }

    let edge_class_no = if has_edge_clearance {
        matrix.get_no(BOARD_EDGE_CLEARANCE_CLASS_NAME)
    } else {
        None
    };

    if let (Some(edge_no), Some(outline)) = (edge_class_no, json.outline.as_ref()) {
        let value = round_i32(outline.clearance * sf);

        for c in 1..class_count {
            matrix.set_value(edge_no, c, value);
            matrix.set_value(c, edge_no, value);
        }
    }

    for rule in &json.clearance_rules {
        let a = rule.class_a.as_deref().and_then(|n| matrix.get_no(n));
        let b = rule.class_b.as_deref().and_then(|n| matrix.get_no(n));

        if let (Some(a), Some(b)) = (a, b) {
            matrix.set_value(a, b, round_i32(rule.clearance * sf));
            matrix.set_value(b, a, round_i32(rule.clearance * sf));
        }
    }

    let outline_corners = json.outline.as_ref().map(|o| &o.corners);
    let outline_missing = outline_corners.is_none_or(|c| c.len() < 3);
    let outline_points = match outline_corners {
        Some(corners) if !outline_missing => sorted_outline(corners, sf),
        _ => generated_outline(json, unit, sf),
    };
    let bounding_box = point_bounding_box(&outline_points).offset(1000.0);
    let outline_shapes = vec![PolylineShape::Polygon(PolygonShape::from_corners(
        &outline_points,
    ))];
    let outline_clearance_no = edge_class_no.unwrap_or(1);

    let host_cad = json
        .host_cad
        .clone()
        .filter(|h| !h.trim().is_empty())
        .unwrap_or_else(|| "KiCad".to_string());
    let host_version = json
        .host_version
        .clone()
        .filter(|h| !h.trim().is_empty())
        .unwrap_or_else(|| "v10.0".to_string());
    let communication = Communication {
        unit,
        resolution,
        host_cad: Some(host_cad),
        host_version: Some(host_version),
        dsn_scale_factor: Some(sf),
        observers: Default::default(),
    };

    let rules = BoardRules::new(layer_structure.clone(), matrix);
    let mut board = BasicBoard::new(
        bounding_box,
        layer_structure.clone(),
        outline_shapes,
        outline_clearance_no,
        rules,
        communication,
    );
    Arc::make_mut(&mut board.library).padstacks = Some(Padstacks::new(layer_count));
    Arc::make_mut(&mut board.library).packages = Some(Packages::new());

    if let Some(width) = json.min_track_width.filter(|w| *w > 0.0) {
        board
            .rules
            .set_min_allowed_trace_half_width((width * sf / 2.0).ceil() as i32);
    }

    board.rules.create_default_net_class();
    let default_class = board.rules.default_net_class();
    let mut class_index: Vec<(String, usize)> = Vec::new();

    if let Some(class) = kicad_default {
        apply_net_class_parameters(&mut board.rules, default_class, class, sf, 1);
    }

    for (i, class) in additional.iter().enumerate() {
        let cl_no = i + 2;
        let name = class.name.clone().unwrap_or_default();
        let id = board
            .rules
            .net_classes
            .append(name.clone(), &layer_structure, false);
        apply_net_class_parameters(&mut board.rules, id, class, sf, cl_no);
        class_index.push((name, cl_no));
    }

    board.update_outline_slices();

    let mut def_via_dia = match unit {
        Unit::Mil => 30.0,
        Unit::Um => 800.0,
        _ => 0.8,
    };

    if let Some(class) = kicad_default.filter(|c| c.via_diameter > 0.0) {
        def_via_dia = class.via_diameter;
    }

    add_via_rule(
        &mut board,
        default_class,
        "defaultVia".to_string(),
        "default".to_string(),
        def_via_dia * sf / 2.0,
    );

    for (i, class) in additional.iter().enumerate() {
        let id = board.rules.net_classes.id_at(i + 1);
        let via_dia = if class.via_diameter > 0.0 {
            class.via_diameter
        } else {
            def_via_dia
        };
        let name = class.name.clone().unwrap_or_default();

        add_via_rule(
            &mut board,
            id,
            format!("via_{name}"),
            name,
            via_dia * sf / 2.0,
        );
    }

    for net in &json.nets {
        let cl_no = resolve_net_class_index(&class_index, net.class_name.as_deref());
        let class_id = board.rules.net_classes.id_at(cl_no - 1);
        board
            .rules
            .nets
            .add(
                net.name.clone().unwrap_or_default(),
                1,
                net.contains_plane,
                default_class,
            )
            .set_class(class_id);
    }

    let referenced = java_hash_set_order(referenced_net_names(json));
    let first_class = board.rules.net_classes.id_at(0);

    for name in referenced {
        if board.rules.nets.get_subnet(&name, 1).is_none() {
            board
                .rules
                .nets
                .add(name, 1, false, default_class)
                .set_class(first_class);
        }
    }

    for comp in &json.components {
        let mut pins = Vec::with_capacity(comp.pads.len());
        let mut padstack_ids = Vec::with_capacity(comp.pads.len());

        for pad in &comp.pads {
            let padstack_id = pad_padstack(&mut board, &layer_structure, pad, sf);
            padstack_ids.push(padstack_id);
            let location = FloatPoint::new(pad.offset.x * sf, -pad.offset.y * sf);
            pins.push(PackagePin::new(
                pad.name.clone().unwrap_or_default(),
                padstack_id,
                location,
                pad.rotation,
            ));
        }

        let is_front = !comp
            .layer
            .as_deref()
            .is_some_and(|l| equals_ignore_case("B.Cu", l));
        let base_name = comp
            .footprint
            .clone()
            .filter(|f| !f.is_empty())
            .unwrap_or_else(|| "Package".to_string());
        let package_id = package_for(&mut board, &base_name, pins, is_front);
        let location = FloatPoint::new(comp.position.x * sf, -comp.position.y * sf);
        let component_id = board
            .components
            .add_precise(
                comp.reference.clone().unwrap_or_default(),
                Some(location),
                comp.rotation,
                is_front,
                (Some(package_id), Some(package_id)),
                true,
                comp.value.clone(),
            )
            .id;

        for (pad_index, pad) in comp.pads.iter().enumerate() {
            let nets = net_numbers(&board, pad.net_name.as_deref());
            let clearance_class = net_clearance_class(&board, &nets);
            board.insert_pin(
                component_id,
                pad_index,
                &nets,
                clearance_class,
                FixedState::SystemFixed,
            );
            insert_custom_pad_areas(
                &mut board,
                component_id,
                pad,
                padstack_ids[pad_index],
                &nets,
                sf,
            );
        }
    }

    insert_routing_items(&mut board, json, sf, false)?;

    Ok((board, outline_missing))
}

fn insert_routing_items(
    board: &mut BasicBoard,
    json: &KiCadBoardJson,
    sf: f64,
    clip_via_layers: bool,
) -> Result<(), String> {
    let edge_class = board
        .rules
        .clearance_matrix
        .get_no(BOARD_EDGE_CLEARANCE_CLASS_NAME)
        .unwrap_or(1);

    for zone in &json.conduction_areas {
        let nets = net_numbers(board, zone.net_name.as_deref());
        let points: Vec<Point> = zone.polygon.iter().map(|p| board_point(p, sf)).collect();
        let area = Area::Shape(Shape::Polygon(PolygonShape::from_corners(&points)));
        if zone.is_obstacle && zone.net_name.is_none() {
            let cutout = ObstacleArea::new(area, zone.layer_index, Vector::ZERO, 0.0, false, None);
            board.insert_obstacle_area(
                ObstacleKind::Obstacle,
                cutout,
                &[],
                edge_class,
                0,
                FixedState::SystemFixed,
            );
            continue;
        }

        board.insert_conduction_area(
            Some(area),
            zone.layer_index,
            &nets,
            1,
            zone.is_obstacle,
            FixedState::UserFixed,
        );
    }

    for trace in &json.traces {
        let nets = net_numbers(board, trace.net_name.as_deref());
        let half_width = round_i32(trace.width * sf / 2.0);
        let points: Vec<Point> = trace.points.iter().map(|p| board_point(p, sf)).collect();
        let polyline = Polyline::from_corners(&points).map_err(|e| e.to_string())?;
        board.insert_trace(
            polyline,
            trace.layer_index,
            half_width,
            &nets,
            net_clearance_class(board, &nets),
            FixedState::UserFixed,
        );
    }

    let layer_count = board.layer_count();

    for via in &json.vias {
        let nets = net_numbers(board, via.net_name.as_deref());
        let center = IntPoint::new(
            round_i32(via.position.x * sf),
            round_i32(-via.position.y * sf),
        );
        let shape = circle(via.diameter * sf / 2.0);
        let mut shapes = vec![None; layer_count as usize];

        for li in via.start_layer_index..=via.end_layer_index {
            if (0..layer_count).contains(&li) {
                shapes[li as usize] = Some(shape.clone());
            } else if !clip_via_layers {
                return Err(format!("Index {li} out of bounds for length {layer_count}"));
            }
        }

        let name = format!(
            "Via[{}-{}]_{}:{}_um",
            via.start_layer_index,
            via.end_layer_index,
            fixed(via.diameter * 1000.0, 0),
            fixed(via.drill * 1000.0, 0)
        );
        let padstack_id = find_or_add_padstack(board, name, shapes, true);
        let clearance_class = net_clearance_class(board, &nets);
        board.insert_via(
            padstack_id,
            center,
            &nets,
            clearance_class,
            FixedState::UserFixed,
            true,
        );
    }

    Ok(())
}

fn board_point(p: &Point2D, sf: f64) -> Point {
    Point::new(round_i32(p.x * sf), round_i32(-p.y * sf))
}

fn circle(radius: f64) -> ConvexShape {
    ConvexShape::Circle(Circle::new(IntPoint::ZERO, round_i32(radius)))
}

fn net_numbers(board: &BasicBoard, name: Option<&str>) -> Vec<i32> {
    name.and_then(|n| board.rules.nets.get_subnet(n, 1))
        .map(|n| n.net_number)
        .filter(|n| *n > 0)
        .into_iter()
        .collect()
}

fn net_clearance_class(board: &BasicBoard, nets: &[i32]) -> usize {
    nets.first()
        .and_then(|&n| board.rules.nets.get(n))
        .map(|net| {
            board
                .rules
                .net_classes
                .get(net.net_class())
                .trace_clearance_class()
        })
        .filter(|&c| c > 0)
        .map_or(1, |c| c as usize)
}

fn insert_custom_pad_areas(
    board: &mut BasicBoard,
    component_id: i32,
    pad: &PadJson,
    padstack_id: i32,
    nets: &[i32],
    sf: f64,
) {
    let Some(padstack) = board
        .library
        .padstacks
        .as_ref()
        .and_then(|p| p.get(padstack_id))
        .filter(|p| p.has_auxiliary_shapes())
        .cloned()
    else {
        return;
    };
    let pin_placement = PlacementTransform::new(
        FloatPoint::ZERO,
        0.0,
        false,
        board.components.flip_style_rotate_first(),
    );
    let offset = FloatPoint::new(pad.offset.x * sf, -pad.offset.y * sf);
    let name = format!("{}_aux", pad.name.as_deref().unwrap_or_default());

    for layer in 0..padstack.board_layer_count() as i32 {
        for aux in padstack.auxiliary_shapes(layer).unwrap_or_default() {
            let Ok(shape) = pin_placement.shape(&aux.shape(), offset, pad.rotation) else {
                continue;
            };
            let area = match shape.polyline_shape() {
                Some(poly) => Area::Polyline(PolylineArea::new(poly, Vec::new())),
                None => Area::Shape(shape),
            };

            if area.is_empty() {
                continue;
            }

            let mut obstacle =
                ObstacleArea::new(area, layer, Vector::ZERO, 0.0, false, Some(name.clone()));
            obstacle.pad_copper = true;
            board.insert_obstacle_area(
                ObstacleKind::Obstacle,
                obstacle,
                nets,
                net_clearance_class(board, nets),
                component_id,
                FixedState::SystemFixed,
            );
        }
    }
}

fn primitive_pieces(primitives: &[Vec<Point2D>], sf: f64) -> Vec<ConvexShape> {
    let mut pieces = Vec::new();

    for primitive in primitives {
        let corners: Vec<Point> = primitive
            .iter()
            .map(|p| Point::Int(IntPoint::new(round_i32(p.x * sf), round_i32(-p.y * sf))))
            .collect();
        let shape = PolygonShape::new(&Polygon::new(&corners));
        let convex = shape
            .split_to_convex()
            .map(<[TileShape]>::to_vec)
            .unwrap_or_else(|| {
                shape
                    .convex_hull()
                    .split_to_convex()
                    .unwrap_or_default()
                    .to_vec()
            });

        pieces.extend(
            convex
                .into_iter()
                .filter(|t| t.dimension() == 2)
                .map(ConvexShape::Tile),
        );
    }

    pieces
}

fn primitives_hash(primitives: &[Vec<Point2D>]) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();

    for point in primitives.iter().flatten() {
        std::hash::Hash::hash(&point.x.to_bits(), &mut hasher);
        std::hash::Hash::hash(&point.y.to_bits(), &mut hasher);
    }

    std::hash::Hasher::finish(&hasher)
}

fn find_or_add_padstack(
    board: &mut BasicBoard,
    name: String,
    shapes: Vec<Option<ConvexShape>>,
    drill_allowed: bool,
) -> i32 {
    let padstacks = Arc::make_mut(&mut board.library)
        .padstacks
        .get_or_insert_with(|| Padstacks::new(shapes.len()));

    if let Some(existing) = padstacks.get_by_name(&name) {
        return existing.id;
    }

    padstacks.add(name, shapes, None, drill_allowed, true).id
}

fn apply_net_class_parameters(
    rules: &mut BoardRules,
    class_id: usize,
    source: &NetClassJson,
    sf: f64,
    clearance_class: usize,
) {
    let class = rules.net_classes.get_mut(class_id);

    if source.trace_width > 0.0 {
        class.set_trace_half_width(round_i32(source.trace_width * sf / 2.0));
    }

    if source.clearance > 0.0 {
        class.set_trace_clearance_class(clearance_class as i32);
    }
}

fn add_via_rule(
    board: &mut BasicBoard,
    class_id: usize,
    via_name: String,
    rule_name: String,
    radius: f64,
) {
    let layer_count = board.layer_count() as usize;
    let shapes = vec![Some(circle(radius)); layer_count];
    let padstack_id = Arc::make_mut(&mut board.library)
        .padstacks
        .get_or_insert_with(|| Padstacks::new(layer_count))
        .add(via_name.clone(), shapes, None, true, false)
        .id;
    Arc::make_mut(&mut board.library).add_via_padstack(padstack_id);

    let rules = &mut board.rules;
    let clearance_class = rules
        .net_classes
        .get(class_id)
        .default_item_clearance_classes
        .get(ItemClass::Via);
    let info_id = match rules.via_infos.find(&via_name) {
        Some(id) => id,
        None => rules
            .via_infos
            .push(ViaInfo::new(via_name, padstack_id, clearance_class, true)),
    };
    let mut rule = ViaRule::new(rule_name);
    rule.append_via(info_id);
    let rule_id = rules.via_rules.push(rule);
    rules
        .net_classes
        .get_mut(class_id)
        .set_via_rule(Some(rule_id));
}

fn pad_padstack(
    board: &mut BasicBoard,
    layer_structure: &LayerStructure,
    pad: &PadJson,
    sf: f64,
) -> i32 {
    let layer_count = layer_structure.layers.len();
    let dx = pad.size.x * sf / 2.0;
    let dy = pad.size.y * sf / 2.0;
    let shape_name = pad.shape.as_deref();

    let pad_shape = if shape_name.is_some_and(|s| equals_ignore_case("circle", s)) {
        circle(java_min(pad.size.x, pad.size.y) * sf / 2.0)
    } else if shape_name.is_some_and(|s| equals_ignore_case("oval", s)) {
        let lx = round_i32(-dx);
        let rx = round_i32(dx);
        let ly = round_i32(-dy);
        let uy = round_i32(dy);
        let r = round_i32(java_min(dx, dy));
        let cut = round_i32((2.0 - 2.0_f64.sqrt()) * f64::from(r));
        let octagon = IntOctagon::new(
            lx,
            ly,
            rx,
            uy,
            lx - uy + cut,
            rx - ly - cut,
            lx + ly + cut,
            rx + uy - cut,
        );

        ConvexShape::Tile(TileShape::Simplex(octagon.to_simplex()))
    } else {
        let rect = IntBox::new(round_i32(-dx), round_i32(-dy), round_i32(dx), round_i32(dy));

        ConvexShape::Tile(TileShape::Simplex(rect.to_simplex()))
    };

    let mut start_layer = 0;
    let mut end_layer = layer_count - 1;
    let mut matched = false;

    if !pad.layers.is_empty() {
        let mut lowest = layer_count - 1;
        let mut highest = 0;

        for name in &pad.layers {
            if equals_ignore_case("*.Cu", name) || equals_ignore_case("all", name) {
                lowest = 0;
                highest = layer_count - 1;
                matched = true;
                break;
            }

            for (li, layer) in layer_structure.layers.iter().enumerate() {
                if equals_ignore_case(&layer.name, name) {
                    lowest = lowest.min(li);
                    highest = highest.max(li);
                    matched = true;
                }
            }
        }

        if matched {
            start_layer = lowest;
            end_layer = highest;
        }
    }

    let drillable = pad.drill > 0.0;

    if !matched && !drillable {
        start_layer = 0;
        end_layer = 0;
    }

    let mut shapes = vec![None; layer_count];

    for shape in &mut shapes[start_layer..=end_layer] {
        *shape = Some(pad_shape.clone());
    }

    let name = descriptive_padstack_name(pad, layer_count, start_layer, end_layer);

    if pad.primitives.is_empty() {
        return find_or_add_padstack(board, name, shapes, drillable);
    }

    let pieces = primitive_pieces(&pad.primitives, sf);
    let mut auxiliary = vec![None; layer_count];

    for layer in &mut auxiliary[start_layer..=end_layer] {
        *layer = Some(pieces.clone());
    }

    let name = format!("{name}_custom_{:016x}", primitives_hash(&pad.primitives));
    let padstacks = Arc::make_mut(&mut board.library)
        .padstacks
        .get_or_insert_with(|| Padstacks::new(layer_count));

    if let Some(existing) = padstacks.get_by_name(&name) {
        return existing.id;
    }

    let padstack = padstacks.add(name, shapes, Some(auxiliary), drillable, true);
    padstack.has_non_convex_geometry = true;

    padstack.id
}

fn descriptive_padstack_name(
    pad: &PadJson,
    layer_count: usize,
    start_layer: usize,
    end_layer: usize,
) -> String {
    let shape = match pad.shape.as_deref() {
        None => "Round".to_string(),
        Some(s) if equals_ignore_case("circle", s) || equals_ignore_case("round", s) => {
            "Round".to_string()
        }
        Some(s) if equals_ignore_case("rect", s) || equals_ignore_case("rectangle", s) => {
            "Rect".to_string()
        }
        Some(s) if equals_ignore_case("oval", s) => "Oval".to_string(),
        Some(s) => {
            let mut chars = s.chars();
            let first: String = chars
                .next()
                .into_iter()
                .flat_map(char::to_uppercase)
                .collect();

            first + &chars.as_str().to_lowercase()
        }
    };

    let layer_type = if start_layer == 0 && end_layer == layer_count - 1 {
        "A".to_string()
    } else if start_layer == 0 && end_layer == 0 {
        "T".to_string()
    } else if start_layer == layer_count - 1 && end_layer == layer_count - 1 {
        "B".to_string()
    } else if start_layer == end_layer {
        format!("L{}", start_layer + 1)
    } else {
        format!("L{}-L{}", start_layer + 1, end_layer + 1)
    };

    let drill = if pad.drill > 0.0 {
        format!(":{}", fixed(pad.drill * 1000.0, 0))
    } else {
        String::new()
    };

    if shape == "Round" {
        format!(
            "{shape}[{layer_type}]Pad_{}{drill}_um",
            fixed(pad.size.x * 1000.0, 0)
        )
    } else {
        format!(
            "{shape}[{layer_type}]Pad_{}x{}{drill}_um",
            fixed(pad.size.x * 1000.0, 0),
            fixed(pad.size.y * 1000.0, 0)
        )
    }
}

fn package_for(
    board: &mut BasicBoard,
    base_name: &str,
    pins: Vec<PackagePin>,
    is_front: bool,
) -> i32 {
    let packages = Arc::make_mut(&mut board.library)
        .packages
        .get_or_insert_with(Packages::new);
    let mut suffix = 0;

    loop {
        let name = if suffix == 0 {
            base_name.to_string()
        } else {
            format!("{base_name}::{suffix}")
        };
        let existing = packages
            .get_by_name(&name, is_front)
            .filter(|p| equals_ignore_case(&p.name, &name));

        match existing {
            None => {
                return packages
                    .add(
                        name,
                        PackageParts {
                            pins,
                            outline: None,
                            outline_widths: None,
                            outline_is_closed: None,
                            keepouts: Vec::new(),
                            via_keepouts: Vec::new(),
                            place_keepouts: Vec::new(),
                            is_front,
                        },
                    )
                    .id;
            }
            Some(package) if package_pins_identical(package, &pins) => return package.id,
            Some(_) => suffix += 1,
        }
    }
}

fn package_pins_identical(package: &oxitrace_board::library::Package, pins: &[PackagePin]) -> bool {
    package.pin_count() == pins.len()
        && pins.iter().enumerate().all(|(i, new_pin)| {
            package.pin(i).is_some_and(|pin| {
                let a = pin.exact_relative_location();
                let b = new_pin.exact_relative_location();

                pin.name == new_pin.name
                    && pin.padstack_id == new_pin.padstack_id
                    && a.x == b.x
                    && a.y == b.y
                    && pin.rotation_in_degree == new_pin.rotation_in_degree
            })
        })
}

fn resolve_net_class_index(class_index: &[(String, usize)], class_name: Option<&str>) -> usize {
    if is_kicad_default_net_class_name(class_name) {
        return 1;
    }

    let Some(class_name) = class_name else {
        return 1;
    };

    class_index
        .iter()
        .rev()
        .find(|(name, _)| name == class_name)
        .or_else(|| {
            class_index
                .iter()
                .find(|(name, _)| equals_ignore_case(name, class_name))
        })
        .map_or(1, |(_, index)| *index)
}

fn referenced_net_names(json: &KiCadBoardJson) -> Vec<String> {
    let pads = json
        .components
        .iter()
        .flat_map(|c| &c.pads)
        .map(|p| p.net_name.as_deref());
    let zones = json.conduction_areas.iter().map(|z| z.net_name.as_deref());
    let traces = json.traces.iter().map(|t| t.net_name.as_deref());
    let vias = json.vias.iter().map(|v| v.net_name.as_deref());

    pads.chain(zones)
        .chain(traces)
        .chain(vias)
        .flatten()
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .collect()
}

fn java_string_hash(s: &str) -> i32 {
    s.encode_utf16()
        .fold(0i32, |h, c| h.wrapping_mul(31).wrapping_add(i32::from(c)))
}

fn java_hash_set_order(names: Vec<String>) -> Vec<String> {
    let mut unique: Vec<String> = Vec::new();

    for name in names {
        if !unique.contains(&name) {
            unique.push(name);
        }
    }

    let mut capacity = 16usize;

    while unique.len() * 4 > capacity * 3 {
        capacity *= 2;
    }

    let bucket = |s: &String| {
        let h = java_string_hash(s) as u32;

        ((h ^ (h >> 16)) as usize) & (capacity - 1)
    };
    let mut ordered: Vec<(usize, usize, String)> = unique
        .into_iter()
        .enumerate()
        .map(|(i, s)| (bucket(&s), i, s))
        .collect();
    ordered.sort_by_key(|(b, i, _)| (*b, *i));

    ordered.into_iter().map(|(_, _, s)| s).collect()
}

fn sorted_outline(corners: &[Point2D], sf: f64) -> Vec<Point> {
    let mut corners = corners.to_vec();
    let count = corners.len() as f64;
    let cx = corners.iter().map(|p| p.x).sum::<f64>() / count;
    let cy = corners.iter().map(|p| p.y).sum::<f64>() / count;
    corners.sort_by(|a, b| {
        let angle_a = (a.y - cy).atan2(a.x - cx);
        let angle_b = (b.y - cy).atan2(b.x - cx);

        angle_a.total_cmp(&angle_b)
    });

    corners.iter().map(|p| board_point(p, sf)).collect()
}

fn generated_outline(json: &KiCadBoardJson, unit: Unit, sf: f64) -> Vec<Point> {
    let mut points: Vec<Point2D> = Vec::new();

    for comp in &json.components {
        points.push(comp.position);
        points.extend(comp.pads.iter().filter_map(|p| p.position));
    }

    points.extend(json.vias.iter().map(|v| v.position));
    points.extend(json.traces.iter().flat_map(|t| t.points.iter().copied()));
    points.extend(
        json.conduction_areas
            .iter()
            .flat_map(|z| z.polygon.iter().copied()),
    );

    let (mut min_x, mut max_x, mut min_y, mut max_y) = if points.is_empty() {
        (0.0, 1000.0 / sf, -1000.0 / sf, 0.0)
    } else {
        points.iter().fold(
            (f64::MAX, -f64::MAX, f64::MAX, -f64::MAX),
            |(min_x, max_x, min_y, max_y), p| {
                (
                    java_min(min_x, p.x),
                    java_max(max_x, p.x),
                    java_min(min_y, p.y),
                    java_max(max_y, p.y),
                )
            },
        )
    };

    let padding = Unit::scale(5.0, Unit::Mm, unit);
    min_x -= padding;
    max_x += padding;
    min_y -= padding;
    max_y += padding;

    [
        (min_x, min_y),
        (min_x, max_y),
        (max_x, max_y),
        (max_x, min_y),
    ]
    .iter()
    .map(|(x, y)| board_point(&Point2D::new(*x, *y), sf))
    .collect()
}

fn point_bounding_box(points: &[Point]) -> IntBox {
    if points.is_empty() {
        return IntBox::EMPTY;
    }

    let floats: Vec<FloatPoint> = points.iter().map(|p| p.to_float()).collect();
    let fold = |init: f64, pick: fn(&FloatPoint) -> f64, f: fn(f64, f64) -> f64| {
        floats.iter().map(pick).fold(init, f)
    };

    IntBox::new(
        round_i32(fold(f64::MAX, |p| p.x, java_min)),
        round_i32(fold(f64::MAX, |p| p.y, java_min)),
        round_i32(fold(-f64::MAX, |p| p.x, java_max)),
        round_i32(fold(-f64::MAX, |p| p.y, java_max)),
    )
}

fn java_min(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.min(b)
    }
}

fn java_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}
