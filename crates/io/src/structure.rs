// ported from: io/specctra/parser/Structure.java

use std::collections::HashSet;
use std::sync::Arc;

use indexmap::IndexSet;
use oxitrace_board::facade::{BasicBoard, ObstacleKind};
use oxitrace_board::items::{Item, ItemKind, ObstacleArea};
use oxitrace_board::rules::{BoardRules, ClearanceMatrix, ItemClass, MeanderPatternType};
use oxitrace_board::state::Communication;
use oxitrace_board::structure::{
    AngleRestriction, FixedState, Layer as BoardLayer, LayerStructure as BoardLayerStructure,
};
use oxitrace_geometry::java::round_i32;
use oxitrace_geometry::{
    Area, CRIT_INT, IntBox, PolylineShape, PolylineShapeOps, Shape as BoardShape, TileShape, Vector,
};

use crate::DsnError;
use crate::autoroute_settings;
use crate::circuit::parse_double;
use crate::coordinate_transform::CoordinateTransform;
use crate::dsn_file::{read_on_off_scope, read_string_scope};
use crate::indent_file_writer::IndentFileWriter;
use crate::java_double;
use crate::keyword::Keyword;
use crate::lexer::{LexState, Lexer, Token};
use crate::net::NetId;
use crate::net_list::NetList;
use crate::place_control::read_flip_style_rotate_first;
use crate::plane;
use crate::read_scope_parameter::ReadScopeParameter;
use crate::rule::{self, Rule};
use crate::scope_keyword::skip_scope;
use crate::shape::{Layer, LayerStructure, PolygonPath, ReadAreaScopeResult, Rectangle, Shape};
use crate::write_scope_parameter::WriteScopeParameter;

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeepoutType {
    Keepout,
    ViaKeepout,
    WireKeepout,
    PlaceKeepout,
}

#[derive(Default)]
struct BoardConstructionInfo {
    layer_info: Vec<Arc<Layer>>,
    bounding_shape: Option<Shape>,
    outline_shapes: Vec<Shape>,
    outline_clearance_class_name: Option<String>,
    found_layer_count: i32,
    default_rules: Vec<Rule>,
    layer_dependent_rules: Vec<(String, Vec<Rule>)>,
}

pub fn read_scope(p: &mut ReadScopeParameter) -> Result<bool, DsnError> {
    let mut info = BoardConstructionInfo::default();
    let mut flip_style_rotate_first = false;
    let mut keepouts: Vec<(KeepoutType, Option<ReadAreaScopeResult>)> = Vec::new();
    let mut next_token = Token::Eof;

    loop {
        let prev_token = next_token;
        next_token = p.lexer.next_token()?;

        match &next_token {
            Token::Eof => return Ok(false),
            Token::Keyword(Keyword::ClosedBracket) => break,
            _ => {}
        }

        let mut read_ok = true;

        if prev_token.is(Keyword::OpenBracket) {
            let Token::Keyword(keyword) = next_token else {
                skip_scope(&mut p.lexer);
                continue;
            };

            match keyword {
                Keyword::Boundary => {
                    read_boundary_scope(&mut p.lexer, &mut info)?;
                }
                Keyword::Layer => {
                    read_ok = read_layer_scope(&mut p.lexer, &mut info)?;

                    if p.layer_structure.is_some() {
                        p.layer_structure = Some(LayerStructure::new(info.layer_info.clone()));
                    }
                }
                Keyword::Via => p.via_padstack_names = read_via_padstacks(&mut p.lexer)?,
                Keyword::Rule => info.default_rules.extend(rule::read_scope(&mut p.lexer)?),
                Keyword::Keepout
                | Keyword::ViaKeepout
                | Keyword::WireKeepout
                | Keyword::PlaceKeepout => {
                    ensure_layer_structure(p, &info);
                    let area =
                        Shape::read_area_scope(&mut p.lexer, p.layer_structure.as_ref(), false)?;
                    let kind = match keyword {
                        Keyword::Keepout => KeepoutType::Keepout,
                        Keyword::ViaKeepout => KeepoutType::ViaKeepout,
                        Keyword::WireKeepout => KeepoutType::WireKeepout,
                        _ => KeepoutType::PlaceKeepout,
                    };
                    keepouts.push((kind, area));
                }
                Keyword::PlaneScope => {
                    ensure_layer_structure(p, &info);
                    plane::read_scope(p)?;
                }
                Keyword::AutorouteSettings => {
                    ensure_layer_structure(p, &info);
                    let layer_structure = p.layer_structure.as_ref().expect("layer structure");
                    p.autoroute_settings =
                        autoroute_settings::read_scope(&mut p.lexer, layer_structure)?;
                }
                Keyword::Control => read_ok = read_control_scope(p)?,
                Keyword::FlipStyle => {
                    flip_style_rotate_first = read_flip_style_rotate_first(&mut p.lexer)?;
                }
                Keyword::SnapAngle => {
                    if let Some(snap_angle) = read_snap_angle(&mut p.lexer)? {
                        p.snap_angle = snap_angle;
                    }
                }
                _ => {
                    skip_scope(&mut p.lexer);
                }
            }
        }

        if !read_ok {
            return Ok(false);
        }
    }

    let mut result = true;

    if p.board.is_none() {
        result = create_board(p, &mut info)?;
    }

    let Some(board) = p.board.as_mut() else {
        return Ok(false);
    };

    if flip_style_rotate_first {
        board.components.set_flip_style_rotate_first(true);
    }

    for kind in [
        KeepoutType::Keepout,
        KeepoutType::ViaKeepout,
        KeepoutType::WireKeepout,
        KeepoutType::PlaceKeepout,
    ] {
        for (_, area) in keepouts.iter().filter(|(k, _)| *k == kind) {
            if !insert_keepout(area.as_ref(), p, kind, FixedState::SystemFixed)? {
                return Ok(false);
            }
        }
    }

    if !insert_planes(p)? {
        return Ok(false);
    }

    let wire_layers: IndexSet<String> = p.polygon_wire_nets_by_layer.keys().cloned().collect();
    let board = p.board.as_mut().expect("board created");
    insert_missing_power_planes(&info.layer_info, &mut p.netlist, board, &wire_layers);

    Ok(result)
}

fn ensure_layer_structure(p: &mut ReadScopeParameter, info: &BoardConstructionInfo) {
    if p.layer_structure.is_none() {
        p.layer_structure = Some(LayerStructure::new(info.layer_info.clone()));
    }
}

fn add_boundary_shape(info: &mut BoardConstructionInfo, shape: Option<Shape>) {
    let Some(shape) = shape else {
        return;
    };

    if matches!(shape, Shape::PolylinePath(_) | Shape::PolygonPath(_)) {
        info.outline_shapes.push(shape);
        return;
    }

    let Some(layer) = shape.layer() else {
        return;
    };

    if layer.is_pcb_layer() {
        if info.bounding_shape.is_none() {
            info.bounding_shape = Some(shape);
        } else {
            info.outline_shapes.push(shape);
        }
    } else if layer.is_signal_layer() {
        info.outline_shapes.push(shape);
    }
}

fn read_boundary_scope(
    lexer: &mut Lexer,
    info: &mut BoardConstructionInfo,
) -> Result<bool, DsnError> {
    let current_shape = Shape::read_scope(lexer, None)?;
    let mut prev_token = Token::Eof;

    loop {
        let next_token = lexer.next_token()?;

        if next_token.is(Keyword::ClosedBracket) {
            break;
        }

        if next_token == Token::Eof {
            return Ok(false);
        }

        if prev_token.is(Keyword::OpenBracket) {
            if next_token.is(Keyword::ClearanceClass) {
                info.outline_clearance_class_name = Some(read_string_scope(lexer)?);
            } else {
                let additional_shape = Shape::read_scope_from_keyword(lexer, &next_token, None)?;
                add_boundary_shape(info, additional_shape);
            }
        }

        prev_token = next_token;
    }

    add_boundary_shape(info, current_shape);

    Ok(true)
}

fn read_layer_scope(lexer: &mut Lexer, info: &mut BoardConstructionInfo) -> Result<bool, DsnError> {
    let mut layer_ok = true;
    let mut is_signal = true;
    let mut z_mm = None;
    let layer_string = lexer.next_string();
    let mut net_names = Vec::new();
    let mut next_token = lexer.next_token()?;

    while !next_token.is(Keyword::ClosedBracket) {
        if !next_token.is(Keyword::OpenBracket) {
            return Ok(false);
        }

        next_token = lexer.next_token()?;

        if next_token.is(Keyword::Type) {
            next_token = lexer.next_token()?;

            if next_token.is(Keyword::Power) {
                is_signal = false;
            } else if !next_token.is(Keyword::Signal) && !next_token.is(Keyword::Jumper) {
                layer_ok = false;
            }

            if !lexer.next_token()?.is(Keyword::ClosedBracket) {
                return Ok(false);
            }
        } else if next_token.is(Keyword::Rule) {
            let rules = rule::read_scope(lexer)?;
            info.layer_dependent_rules
                .push((layer_string.clone(), rules));
        } else if next_token.is(Keyword::UseNet) {
            loop {
                lexer.yybegin(LexState::Name);

                match lexer.next_token()? {
                    Token::Keyword(Keyword::ClosedBracket) | Token::Eof => break,
                    Token::Str(name) => net_names.push(name),
                    _ => {}
                }
            }
        } else if next_token.matches(Keyword::Property) {
            if let Some(parsed) = read_layer_property_scope(lexer)? {
                z_mm = Some(parsed);
            }
        } else {
            skip_scope(lexer);
        }

        next_token = lexer.next_token()?;
    }

    if layer_ok {
        let mut layer = Layer::new(&layer_string, info.found_layer_count, is_signal);
        layer.net_names = net_names;
        layer.z_mm = z_mm;
        info.layer_info.push(Arc::new(layer));
        info.found_layer_count += 1;
    }

    Ok(true)
}

fn read_layer_property_scope(lexer: &mut Lexer) -> Result<Option<f64>, DsnError> {
    let mut z_mm = None;
    let mut next_token = lexer.next_token()?;

    while !next_token.is(Keyword::ClosedBracket) {
        if next_token == Token::Eof {
            return Ok(z_mm);
        }

        if next_token.is(Keyword::OpenBracket) {
            let prop_token = lexer.next_token()?;

            if prop_token.matches(Keyword::ZMm) {
                let value_token = lexer.next_token()?;

                if !value_token.is(Keyword::ClosedBracket) {
                    if let Some(parsed) = parse_double(&value_token).filter(|v| v.is_finite()) {
                        z_mm = Some(parsed);
                    }

                    if value_token.is(Keyword::OpenBracket) {
                        skip_scope(lexer);
                    }

                    let close_token = lexer.next_token()?;

                    if !close_token.is(Keyword::ClosedBracket) {
                        if close_token.is(Keyword::OpenBracket) {
                            skip_scope(lexer);
                        }

                        skip_scope(lexer);
                    }
                }
            } else if !prop_token.is(Keyword::ClosedBracket) {
                skip_scope(lexer);
            }
        }

        next_token = lexer.next_token()?;
    }

    Ok(z_mm)
}

pub fn read_via_padstacks(lexer: &mut Lexer) -> Result<Option<Vec<String>>, DsnError> {
    let mut normal_vias = Vec::new();
    let mut spare_vias = Vec::new();

    loop {
        let next_token = lexer.next_token()?;

        match next_token {
            Token::Keyword(Keyword::ClosedBracket) => break,
            Token::Keyword(Keyword::OpenBracket) => {
                if lexer.next_token()?.is(Keyword::Spare) {
                    spare_vias = read_via_padstacks(lexer)?.unwrap_or_default();
                } else {
                    skip_scope(lexer);
                }
            }
            Token::Str(name) => normal_vias.push(name),
            _ => return Ok(None),
        }
    }

    normal_vias.extend(spare_vias);

    Ok(Some(normal_vias))
}

fn read_control_scope(p: &mut ReadScopeParameter) -> Result<bool, DsnError> {
    let mut next_token = Token::Eof;

    loop {
        let prev_token = next_token;
        next_token = p.lexer.next_token()?;

        match &next_token {
            Token::Eof => return Ok(false),
            Token::Keyword(Keyword::ClosedBracket) => break,
            _ => {}
        }

        if prev_token.is(Keyword::OpenBracket) {
            if next_token.is(Keyword::ViaAtSmd) {
                p.via_at_smd_allowed = read_on_off_scope(&mut p.lexer)?;
            } else {
                skip_scope(&mut p.lexer);
            }
        }
    }

    Ok(true)
}

pub(crate) fn read_snap_angle(lexer: &mut Lexer) -> Result<Option<AngleRestriction>, DsnError> {
    let snap_angle = match lexer.next_token()? {
        Token::Keyword(Keyword::NinetyDegree) => AngleRestriction::NinetyDegree,
        Token::Keyword(Keyword::FortyfiveDegree) => AngleRestriction::FortyfiveDegree,
        Token::Keyword(Keyword::None) => AngleRestriction::None,
        _ => return Ok(None),
    };

    if !lexer.next_token()?.is(Keyword::ClosedBracket) {
        return Ok(None);
    }

    Ok(Some(snap_angle))
}

fn insert_keepout(
    area: Option<&ReadAreaScopeResult>,
    p: &mut ReadScopeParameter,
    kind: KeepoutType,
    fixed_state: FixedState,
) -> Result<bool, DsnError> {
    let Some(area) = area.filter(|a| !a.shape_list.is_empty()) else {
        return Ok(true);
    };
    let keepout_area = Shape::transform_area_to_board(&area.shape_list, &p.coordinate_transform)?;
    let Some(keepout_area) = keepout_area.filter(|a| a.dimension() >= 2) else {
        return Ok(true);
    };
    let Some(board) = p.board.as_mut() else {
        return Ok(false);
    };
    let Some(current_layer) = area.shape_list[0].as_ref().and_then(Shape::layer) else {
        return Ok(false);
    };
    let name = area.area_name.as_deref();
    let class_name = area.clearance_class_name.as_deref();

    if current_layer.is_signal_layer() {
        let layer_structure = p.layer_structure.as_ref().expect("layer structure");

        for i in 0..board.layer_count() {
            if layer_structure.layers[i as usize].is_signal {
                insert_keepout_on_layer(
                    board,
                    &keepout_area,
                    i,
                    class_name,
                    kind,
                    fixed_state,
                    name,
                );
            }
        }
    } else if current_layer.no >= 0 {
        let layer = current_layer.no;
        insert_keepout_on_layer(
            board,
            &keepout_area,
            layer,
            class_name,
            kind,
            fixed_state,
            name,
        );
    } else {
        return Ok(false);
    }

    Ok(true)
}

pub(crate) fn default_item_class(rules: &mut BoardRules, item_class: ItemClass) -> usize {
    let class = rules.default_net_class();

    rules
        .net_classes
        .get(class)
        .default_item_clearance_classes
        .get(item_class)
        .max(0) as usize
}

fn insert_keepout_on_layer(
    board: &mut BasicBoard,
    area: &Area,
    layer: i32,
    clearance_class_name: Option<&str>,
    kind: KeepoutType,
    fixed_state: FixedState,
    name: Option<&str>,
) {
    let clearance_class = match clearance_class_name {
        None => default_item_class(&mut board.rules, ItemClass::Area),
        Some(name) => board.rules.clearance_matrix.get_no(name).unwrap_or(0),
    };
    let name = name.filter(|n| !n.is_empty()).map(str::to_string);
    let (obstacle_kind, name) = match kind {
        KeepoutType::ViaKeepout => (ObstacleKind::Via, name),
        KeepoutType::WireKeepout => (ObstacleKind::Wire, None),
        KeepoutType::PlaceKeepout => (ObstacleKind::Component, None),
        KeepoutType::Keepout => (ObstacleKind::Obstacle, name),
    };
    let obstacle = ObstacleArea::new(area.clone(), layer, Vector::ZERO, 0.0, false, name);
    board.insert_obstacle_area(
        obstacle_kind,
        obstacle,
        &[],
        clearance_class,
        0,
        fixed_state,
    );
}

fn add_plane_net(netlist: &mut NetList, board: &mut BasicBoard, name: &str) {
    let net_id = NetId::new(name, 1);

    if !netlist.contains(&net_id) && netlist.add_net(net_id).is_some() {
        board.rules.add_net(name.to_string(), 1, true);
    }
}

fn insert_planes(p: &mut ReadScopeParameter) -> Result<bool, DsnError> {
    let board = p.board.as_mut().expect("board created");

    for plane_info in &p.plane_list {
        add_plane_net(&mut p.netlist, board, &plane_info.net_name);

        let Some(net) = board.rules.nets.get_subnet(&plane_info.net_name, 1) else {
            continue;
        };
        let net_number = net.net_number;
        let net_class = net.net_class();
        let plane_area =
            Shape::transform_area_to_board(&plane_info.area.shape_list, &p.coordinate_transform)?;
        let Some(current_layer) = plane_info.area.shape_list[0]
            .as_ref()
            .and_then(Shape::layer)
        else {
            return Ok(false);
        };

        if current_layer.no < 0 {
            return Ok(false);
        }

        let class_name = plane_info.area.clearance_class_name.as_deref();
        let clearance_class = match class_name {
            Some(name) => board.rules.clearance_matrix.get_no(name).unwrap_or(0),
            None => board
                .rules
                .net_classes
                .get(net_class)
                .default_item_clearance_classes
                .get(ItemClass::Area)
                .max(0) as usize,
        };
        let inserted = board.insert_conduction_area(
            plane_area,
            current_layer.no,
            &[net_number],
            clearance_class,
            false,
            FixedState::SystemFixed,
        );

        if let Some(inserted) = inserted
            && class_name.is_none()
        {
            p.planes_with_inherited_clearance.push(inserted.id);
        }
    }

    Ok(true)
}

fn insert_missing_power_planes(
    layer_info: &[Arc<Layer>],
    netlist: &mut NetList,
    board: &mut BasicBoard,
    layers_with_wire_copper: &IndexSet<String>,
) {
    for layer in layer_info {
        if layer.is_signal || layers_with_wire_copper.contains(&layer.name) {
            continue;
        }

        let found = board
            .items()
            .any(|i| i.is_conduction_area() && i.first_layer(board) == layer.no);

        if found || layer.net_names.is_empty() {
            continue;
        }

        let net_name = &layer.net_names[0];
        add_plane_net(netlist, board, net_name);

        let Some(net) = board.rules.nets.get_subnet(net_name, 1) else {
            continue;
        };
        let net_number = net.net_number;
        let area = Area::Shape(BoardShape::Tile(TileShape::Box(board.bounding_box)));
        board.insert_conduction_area(
            Some(area),
            layer.no,
            &[net_number],
            0,
            false,
            FixedState::SystemFixed,
        );
    }
}

fn promote_power_layers_without_plane(p: &ReadScopeParameter, info: &mut BoardConstructionInfo) {
    let layers_with_plane: HashSet<i32> = p
        .plane_list
        .iter()
        .flat_map(|plane| plane.area.shape_list.iter().flatten())
        .filter_map(|s| s.layer().map(|l| l.no))
        .collect();
    let mut updated_layers = Vec::with_capacity(info.layer_info.len());
    let mut changed = false;

    for layer in &info.layer_info {
        if layer.is_signal || !layer.net_names.is_empty() || layers_with_plane.contains(&layer.no) {
            updated_layers.push(Arc::clone(layer));
            continue;
        }

        let wire_nets = p
            .polygon_wire_nets_by_layer
            .get(&layer.name)
            .filter(|n| !n.is_empty());
        let mut updated = Layer::new(&layer.name, layer.no, wire_nets.is_none());
        updated.z_mm = layer.z_mm;
        updated.net_names = match wire_nets {
            Some(nets) => nets.iter().cloned().collect(),
            None => layer.net_names.clone(),
        };
        updated_layers.push(Arc::new(updated));
        changed = true;
    }

    if changed {
        info.layer_info = updated_layers;
    }
}

fn polyline_to_shape(shape: PolylineShape) -> BoardShape {
    match shape {
        PolylineShape::Tile(t) => BoardShape::Tile(t),
        PolylineShape::Polygon(p) => BoardShape::Polygon(p),
    }
}

fn create_board(
    p: &mut ReadScopeParameter,
    info: &mut BoardConstructionInfo,
) -> Result<bool, DsnError> {
    let layer_count = info.layer_info.len();

    if layer_count == 0 {
        return Ok(false);
    }

    promote_power_layers_without_plane(p, info);

    if info.bounding_shape.is_none() {
        let Some((first, rest)) = info.outline_shapes.split_first() else {
            p.board_outline_ok = false;
            return Ok(false);
        };
        let mut bounding_box = first.bounding_box();

        for shape in rest {
            bounding_box = match (bounding_box, shape.bounding_box()) {
                (Some(a), Some(b)) => Some(a.union(&b)),
                _ => None,
            };
        }

        info.bounding_shape = bounding_box.map(Shape::Rectangle);
    }

    let Some(bounding_box) = info.bounding_shape.as_ref().and_then(Shape::bounding_box) else {
        return Ok(false);
    };
    let mut board_layers = Vec::with_capacity(layer_count);

    for layer in &info.layer_info {
        if layer.no < 0 || layer.no >= layer_count as i32 {
            return Ok(false);
        }

        board_layers.push(BoardLayer::with_z(
            layer.name.clone(),
            layer.is_signal,
            layer.z_mm,
        ));
    }

    let board_layer_structure = BoardLayerStructure::new(board_layers);
    p.layer_structure = Some(LayerStructure::new(info.layer_info.clone()));

    let mut scale_factor = f64::from(p.resolution.max(1));
    let mut max_coor: f64 = 0.0;

    for c in bounding_box.coor {
        max_coor = java_max(max_coor, (c * scale_factor).abs());
    }

    if max_coor == 0.0 {
        p.board_outline_ok = false;
        return Ok(false);
    }

    while 5.0 * max_coor >= f64::from(CRIT_INT) {
        scale_factor /= 10.0;
        max_coor /= 10.0;
    }

    p.coordinate_transform = CoordinateTransform::new(scale_factor, 0.0, 0.0);
    let bounds = match Shape::Rectangle(bounding_box).transform_to_board(&p.coordinate_transform) {
        Some(BoardShape::Tile(TileShape::Box(b))) => b,
        _ => return Ok(false),
    };
    let bounds = bounds.offset(1000.0);
    let mut board_outline_shapes = Vec::new();

    for shape in &info.outline_shapes {
        let shape = match shape {
            Shape::PolygonPath(path) if path.width != 0.0 => Shape::PolygonPath(PolygonPath {
                layer: Arc::clone(&path.layer),
                width: 0.0,
                coordinate_arr: path.coordinate_arr.clone(),
            }),
            _ => shape.clone(),
        };
        let board_shape = shape
            .transform_to_board(&p.coordinate_transform)
            .and_then(|s| s.polyline_shape());

        if let Some(board_shape) = board_shape.filter(|s| s.dimension() > 0) {
            board_outline_shapes.push(board_shape);
        }
    }

    if board_outline_shapes.is_empty() {
        let board_shape = info
            .bounding_shape
            .as_ref()
            .and_then(|s| s.transform_to_board(&p.coordinate_transform))
            .and_then(|s| s.polyline_shape());
        board_outline_shapes.extend(board_shape);
    }

    let hole_shapes = separate_holes(&mut board_outline_shapes);
    let clearance_matrix = ClearanceMatrix::default_instance(layer_count, 0);
    let mut board_rules = BoardRules::new(board_layer_structure.clone(), clearance_matrix);
    p.board_parser = Some(p.parser.clone());
    let communication = Communication {
        unit: p.unit,
        resolution: p.resolution,
        host_cad: p.parser.host_cad.clone(),
        host_version: p.parser.host_version.clone(),
        dsn_scale_factor: Some(scale_factor),
        observers: Default::default(),
    };

    update_board_rules(p, info, &mut board_rules);
    board_rules.set_trace_angle_restriction(p.snap_angle);
    p.create_board(
        bounds,
        board_layer_structure,
        board_outline_shapes,
        info.outline_clearance_class_name.as_deref(),
        board_rules,
        communication,
    );

    let board = p.board.as_mut().expect("board created");

    for hole in hole_shapes {
        for i in 0..board.layer_count() {
            let area = Area::Shape(polyline_to_shape(hole.clone()));
            board.insert_simple_obstacle(
                ObstacleKind::Obstacle,
                Some(area),
                i,
                0,
                FixedState::SystemFixed,
            );
        }
    }

    Ok(true)
}

fn java_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        return f64::NAN;
    }

    a.max(b)
}

fn separate_holes(outline_shapes: &mut Vec<PolylineShape>) -> Vec<PolylineShape> {
    let boxes: Vec<IntBox> = outline_shapes.iter().map(|s| s.bounding_box()).collect();
    let convex: Vec<Option<Vec<TileShape>>> =
        outline_shapes.iter().map(|s| s.split_to_convex()).collect();
    let mut is_hole = vec![false; outline_shapes.len()];

    for i in 0..outline_shapes.len() {
        for j in 0..outline_shapes.len() {
            if i == j || is_hole[j] {
                continue;
            }

            if !boxes[i].is_contained_in(&boxes[j]) {
                continue;
            }

            is_hole[i] = contains_all_corners(convex[j].as_deref(), &outline_shapes[i]);
        }
    }

    let mut holes = Vec::new();
    let mut kept = Vec::new();

    for (shape, hole) in outline_shapes.drain(..).zip(is_hole) {
        if hole {
            holes.push(shape);
        } else {
            kept.push(shape);
        }
    }

    *outline_shapes = kept;

    holes
}

fn contains_all_corners(convex_shapes: Option<&[TileShape]>, other: &PolylineShape) -> bool {
    let Some(convex_shapes) = convex_shapes else {
        return false;
    };

    (0..other.border_line_count()).all(|i| {
        let corner = other.corner(i);

        convex_shapes.iter().any(|s| s.contains(&corner))
    })
}

fn update_board_rules(
    p: &ReadScopeParameter,
    info: &BoardConstructionInfo,
    rules: &mut BoardRules,
) {
    let transform = &p.coordinate_transform;
    let string_quote = &p.parser.string_quote;
    let mut smd_to_turn_gap_found = false;

    for rule in &info.default_rules {
        if let Rule::Clearance { value, class_pairs } = rule
            && set_clearance_rule(*value, class_pairs, -1, transform, rules, string_quote)
        {
            smd_to_turn_gap_found = true;
        }
    }

    for rule in &info.default_rules {
        match rule {
            Rule::Width(width) => {
                let half_width = round_i32(transform.dsn_to_board(*width) / 2.0);
                rules.set_default_trace_half_widths(half_width);
            }
            Rule::Meander(meander) => {
                let current =
                    rules.default_meander_constraint(Some(MeanderPatternType::SingleTrack));
                let updated = meander.apply_to(Some(current), transform);
                rules.set_default_meander_constraint(MeanderPatternType::SingleTrack, updated);
            }
            _ => {}
        }
    }

    let layer_structure = p.layer_structure.as_ref().expect("layer structure");

    for (layer_name, layer_rules) in &info.layer_dependent_rules {
        let Ok(layer) = usize::try_from(layer_structure.get_no(layer_name)) else {
            continue;
        };

        for rule in layer_rules {
            match rule {
                Rule::Width(width) => {
                    let half_width = round_i32(transform.dsn_to_board(*width) / 2.0);
                    rules.set_default_trace_half_width(layer, half_width);
                }
                Rule::Clearance { value, class_pairs } => {
                    set_clearance_rule(
                        *value,
                        class_pairs,
                        layer as i32,
                        transform,
                        rules,
                        string_quote,
                    );
                }
                _ => {}
            }
        }
    }

    if !smd_to_turn_gap_found {
        let min_half_width = rules.min_trace_half_width();
        rules.set_pin_edge_to_turn_dist(f64::from(min_half_width));
    }
}

pub(crate) fn set_clearance_rule(
    value: f64,
    class_pairs: &[String],
    layer: i32,
    transform: &CoordinateTransform,
    rules: &mut BoardRules,
    string_quote: &str,
) -> bool {
    let mut result = false;
    let clearance = round_i32(transform.dsn_to_board(value));

    if class_pairs.is_empty() {
        if layer < 0 {
            rules.clearance_matrix.set_default_value(clearance);
        } else {
            rules
                .clearance_matrix
                .set_default_value_on_layer(layer as usize, clearance);
        }

        return result;
    }

    if contains_wire_clearance_pair(class_pairs) {
        for name in ["via", "smd", "pin", "area"] {
            append_clearance_class(rules, name);
        }
    }

    for current_string in class_pairs {
        if current_string.eq_ignore_ascii_case("smd_to_turn_gap") {
            rules.set_pin_edge_to_turn_dist(f64::from(clearance));
            result = true;
            continue;
        }

        let Some(pair) = split_class_pair(class_pairs, current_string, string_quote) else {
            continue;
        };
        let first_class = class_number(rules, &pair[0]);
        let second_class = class_number(rules, &pair[1]);

        if layer < 0 {
            let matrix = &mut rules.clearance_matrix;
            matrix.set_value(first_class, second_class, clearance);
            matrix.set_value(second_class, first_class, clearance);
        } else {
            let layer = layer as usize;
            let matrix = &mut rules.clearance_matrix;
            matrix.set_value_on_layer(first_class, second_class, layer, clearance);
            matrix.set_value_on_layer(second_class, first_class, layer, clearance);
        }
    }

    result
}

pub(crate) fn split_class_pair(
    class_pairs: &[String],
    current_string: &str,
    string_quote: &str,
) -> Option<[String; 2]> {
    if class_pairs.len() == 2 {
        let mut pair = [class_pairs[0].clone(), class_pairs[1].clone()];

        for i in 0..2 {
            pair[i] = pair[i].replace('"', "");

            if let Some(stripped) = pair[1].strip_prefix('_') {
                pair[1] = stripped.to_string();
            }
        }

        return Some(pair);
    }

    if let Some(rest) = current_string.strip_prefix(string_quote) {
        let (first, second) = rest.split_once(string_quote)?;
        let second = second.strip_prefix('_')?;

        return Some([first.to_string(), second.to_string()]);
    }

    let (first, second) = current_string.split_once('_')?;

    Some([first.to_string(), second.to_string()])
}

fn class_number(rules: &mut BoardRules, name: &str) -> usize {
    if name == "wire" {
        return 1;
    }

    match rules.clearance_matrix.get_no(name) {
        Some(no) => no,
        None => append_clearance_class(rules, name),
    }
}

pub(crate) fn contains_wire_clearance_pair(class_pairs: &[String]) -> bool {
    class_pairs
        .iter()
        .any(|p| p.starts_with("wire_") || p.ends_with("_wire"))
}

pub(crate) fn append_clearance_class(rules: &mut BoardRules, name: &str) -> usize {
    rules.clearance_matrix.append_class(name);

    let result = rules.clearance_matrix.get_no(name).unwrap_or_default();
    let item_class = match name {
        "via" => ItemClass::Via,
        "pin" => ItemClass::Pin,
        "smd" => ItemClass::Smd,
        "area" => ItemClass::Area,
        _ => return result,
    };
    let default_class = rules.default_net_class();
    rules
        .net_classes
        .get_mut(default_class)
        .default_item_clearance_classes
        .set(item_class, result as i32);

    result
}

pub(crate) fn write_scope(p: &mut WriteScopeParameter) {
    p.file.start_scope();
    p.file.write("structure");
    write_layers(p);
    write_boundaries(p);
    write_via_padstacks(p);
    rule::write_default_rule(p, 0);
    write_snap_angle(&mut p.file, p.board.rules.trace_angle_restriction());
    write_control_scope(p);
    write_conduction_areas(p);
    write_keepouts(p);
    p.file.end_scope();
}

fn write_conduction_areas(p: &mut WriteScopeParameter) {
    let board = p.board;

    for item in board.items() {
        let ItemKind::ConductionArea(area) = &item.kind else {
            continue;
        };

        if board.layer_structure.layers[area.area.layer as usize].is_signal {
            continue;
        }

        plane::write_scope(p, item);
    }
}

fn write_keepouts(p: &mut WriteScopeParameter) {
    let board = p.board;

    for item in board.items() {
        let (keyword, keepout) = match &item.kind {
            ItemKind::ObstacleArea(a) | ItemKind::ComponentObstacleArea(a) => ("keepout", a),
            ItemKind::ViaObstacleArea(a) => ("via_keepout", a),
            ItemKind::WireObstacleArea(a) => ("wire_keepout", a),
            _ => continue,
        };

        if item.component_id != 0 {
            continue;
        }

        if keepout.name.as_ref().is_some_and(|n| n.ends_with("_aux")) {
            continue;
        }

        write_keepout_scope(p, item, keyword, keepout);
    }
}

fn write_keepout_scope(
    p: &mut WriteScopeParameter,
    item: &Item,
    keyword: &str,
    keepout: &ObstacleArea,
) {
    let board = p.board;
    let layer = p.dsn_layer(keepout.layer);

    p.file.start_scope();
    p.file.write(keyword);

    if let Some(area) = keepout.area(item, board) {
        p.write_area(area, layer);
    }

    if item.clearance_class > 0 {
        let name = p.clearance_class_name(item.clearance_class);

        if name != "default" {
            rule::write_item_clearance_class(name, &mut p.file, &p.identifier);
        }
    }

    p.file.end_scope();
}

fn write_boundaries(p: &mut WriteScopeParameter) {
    let board = p.board;
    let transform = p.coordinate_transform;
    let bounding_rectangle = Shape::Rectangle(Rectangle {
        layer: Layer::pcb(),
        coor: transform.board_to_dsn_int_box(&board.bounding_box),
    });

    p.file.start_scope();
    p.file.write("boundary");
    bounding_rectangle.write_scope(&mut p.file, &p.identifier);
    p.file.end_scope();

    let Some(outline) = board.outline().and_then(|i| i.board_outline()) else {
        return;
    };

    for shape in &outline.shapes {
        let outline_shape =
            transform.board_to_dsn_shape(&BoardShape::from(shape.clone()), Layer::signal());

        p.file.start_scope();
        p.file.write("boundary");
        outline_shape.write_scope(&mut p.file, &p.identifier);
        p.file.end_scope();
    }
}

fn write_layers(p: &mut WriteScopeParameter) {
    let rules = &p.board.rules;
    let default_class = rule::default_net_class(rules);

    for i in 0..p.board.layer_count() {
        let write_layer_rule = default_class.trace_half_width(i)
            != default_class.trace_half_width(0)
            || !clearance_equals(&rules.clearance_matrix, i, 0);

        write_layer_scope(p, i, write_layer_rule);
    }
}

fn write_layer_scope(p: &mut WriteScopeParameter, layer_index: i32, write_rule: bool) {
    let board_layer = &p.board.layer_structure.layers[layer_index as usize];

    p.file.start_scope();
    p.file.write("layer ");
    p.identifier.write(&board_layer.name, &mut p.file);
    p.file.new_line();
    p.file.write(if board_layer.is_signal {
        "(type signal)"
    } else {
        "(type power)"
    });

    if let Some(z_mm) = board_layer.z_mm {
        p.file.new_line();
        p.file.write("(property (z_mm ");
        p.file.write(&java_double::to_string(z_mm));
        p.file.write("))");
    }

    if write_rule {
        rule::write_default_rule(p, layer_index);
    }

    p.file.end_scope();
}

fn write_via_padstacks(p: &mut WriteScopeParameter) {
    let library = &p.board.library;

    p.file.new_line();
    p.file.write("(via");

    for i in 0..library.via_padstack_count() {
        if let Some(padstack) = library.via_padstack(i) {
            p.file.write(" ");
            p.identifier.write(&padstack.name, &mut p.file);
        }
    }

    p.file.write(")");
}

fn write_control_scope(p: &mut WriteScopeParameter) {
    let via_infos = &p.board.rules.via_infos;
    let via_at_smd_allowed = via_infos.iter().any(|(_, v)| v.attach_smd_allowed());

    p.file.start_scope();
    p.file.write("control");
    p.file.new_line();
    p.file.write("(via_at_smd ");
    p.file
        .write(if via_at_smd_allowed { "on)" } else { "off)" });
    p.file.end_scope();
}

pub(crate) fn write_snap_angle(file: &mut IndentFileWriter, angle_restriction: AngleRestriction) {
    file.start_scope();
    file.write("snapAngle ");
    file.new_line();
    file.write(match angle_restriction {
        AngleRestriction::NinetyDegree => "ninety_degree",
        AngleRestriction::FortyfiveDegree => "fortyfive_degree",
        AngleRestriction::None => "none",
    });
    file.end_scope();
}

fn clearance_equals(matrix: &ClearanceMatrix, layer_1: i32, layer_2: i32) -> bool {
    if layer_1 == layer_2 {
        return true;
    }

    let class_count = matrix.class_count() as i32;

    (1..class_count).all(|i| {
        (i..class_count)
            .all(|j| matrix.value(i, j, layer_1, false) == matrix.value(i, j, layer_2, false))
    })
}
