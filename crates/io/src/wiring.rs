// ported from: io/specctra/parser/Wiring.java

use std::sync::Arc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{ConductionArea, Item, ItemKind, Via};
use oxitrace_board::library::Padstack;
use oxitrace_board::rules::{BoardRules, ItemClass, Net as BoardNet};
use oxitrace_board::structure::FixedState;
use oxitrace_board::trace::PolylineTrace;
use oxitrace_geometry::java::round_i32;
use oxitrace_geometry::{IntPoint, Line, Point, Polygon, Polyline, TileShape};

use crate::DsnError;
use crate::dsn_file::{read_string_scope, strip_dot_digits};
use crate::identifier_type::IdentifierType;
use crate::indent_file_writer::IndentFileWriter;
use crate::java_double;
use crate::keyword::Keyword;
use crate::lexer::{Lexer, Token};
use crate::net::{self, NetId};
use crate::read_scope_parameter::ReadScopeParameter;
use crate::rule;
use crate::scope_keyword::skip_scope;
use crate::shape::{PolygonPath, PolylinePath, Shape};
use crate::write_scope_parameter::WriteScopeParameter;

enum WirePath {
    Polygon(PolygonPath),
    Polyline(PolylinePath),
}

pub fn read_scope(p: &mut ReadScopeParameter) -> Result<bool, DsnError> {
    let mut next_token = Token::Eof;

    loop {
        let prev_token = next_token;
        next_token = p.lexer.next_token()?;

        match &next_token {
            Token::Eof => return Ok(false),
            Token::Keyword(Keyword::ClosedBracket) => break,
            _ => {}
        }

        if !prev_token.is(Keyword::OpenBracket) {
            continue;
        }

        if next_token.is(Keyword::Wire) {
            read_wire_scope(p)?;
        } else if next_token.is(Keyword::Via) {
            if !read_via_scope(p)? {
                return Ok(false);
            }
        } else {
            skip_scope(&mut p.lexer);
        }
    }

    let board = p.board.as_mut().expect("board created");
    connect_wire_ends_inside_pads(board);
    board.normalize_all_traces();

    Ok(true)
}

fn connect_wire_ends_inside_pads(board: &mut BasicBoard) {
    for wire in board.traces() {
        let Some(trace) = wire.trace() else {
            continue;
        };
        let (first, last) = (trace.first_corner(), trace.last_corner());
        connect_end_to_enclosing_pad(board, &wire, &first);
        connect_end_to_enclosing_pad(board, &wire, &last);
    }
}

fn connect_end_to_enclosing_pad(board: &mut BasicBoard, wire: &Arc<Item>, end: &Point) {
    let Some(pad) = enclosing_pad(board, wire, end) else {
        return;
    };
    let Some(center) = pad.drill_center(board) else {
        return;
    };

    if Point::Int(center) == *end || is_connected(board, wire, &pad) {
        return;
    }

    let Ok(stub) = Polyline::between(end, &Point::Int(center)) else {
        return;
    };
    let trace = wire.trace().expect("wire trace");
    let (layer, half_width) = (trace.layer, trace.half_width);

    if !board.check_polyline_trace(
        &stub,
        layer,
        half_width,
        &wire.net_numbers,
        wire.clearance_class,
    ) {
        return;
    }

    board.insert_trace_without_cleaning(
        stub,
        layer,
        half_width,
        &wire.net_numbers,
        wire.clearance_class,
        wire.fixed_state,
    );
}

fn is_connected(board: &BasicBoard, wire: &Arc<Item>, pad: &Arc<Item>) -> bool {
    wire.net_numbers.iter().any(|&net| {
        pad.contains_net(net) && wire.connected_set(board, net).contains_key(&pad.key())
    })
}

fn enclosing_pad(board: &BasicBoard, wire: &Item, end: &Point) -> Option<Arc<Item>> {
    let layer = wire.trace()?.layer;

    board.pick_items(end, layer).into_values().find(|item| {
        item.is_drill_item() && item.shares_net(wire) && item.contains_copper(board, end, layer)
    })
}

fn subnets(net_id: Option<&NetId>, rules: &BoardRules) -> Vec<(i32, usize)> {
    let Some(net_id) = net_id else {
        return Vec::new();
    };

    if net_id.subnet_number > 0 {
        return rules
            .nets
            .get_subnet(&net_id.name, net_id.subnet_number)
            .map(|n| (n.net_number, n.net_class()))
            .into_iter()
            .collect();
    }

    rules
        .nets
        .get_by_name(&net_id.name)
        .iter()
        .map(|n| (n.net_number, n.net_class()))
        .collect()
}

pub(crate) fn calc_fixed(lexer: &mut Lexer) -> Result<FixedState, DsnError> {
    let result = match lexer.next_token()? {
        Token::Keyword(Keyword::ShoveFixed) => FixedState::ShoveFixed,
        Token::Keyword(Keyword::Fix) => FixedState::InputFixed,
        Token::Keyword(Keyword::Normal) => FixedState::Unfixed,
        _ => FixedState::UserFixed,
    };

    if !lexer.next_token()?.is(Keyword::ClosedBracket) {
        return Ok(FixedState::Unfixed);
    }

    Ok(result)
}

fn read_net_id(lexer: &mut Lexer) -> Result<NetId, DsnError> {
    let net_name = lexer.next_string();
    lexer.set_scope_identifier(&net_name);

    let mut subnet_number = 0;

    if let Token::Int(i) = lexer.next_token()? {
        subnet_number = i;
        lexer.next_token()?;
    }

    Ok(NetId::new(&net_name, subnet_number))
}

pub(crate) fn item_class_index(rules: &BoardRules, net_class: usize, item: ItemClass) -> i32 {
    rules
        .net_classes
        .get(net_class)
        .default_item_clearance_classes
        .get(item)
}

fn read_wire_scope(p: &mut ReadScopeParameter) -> Result<(), DsnError> {
    let mut net_id = None;
    let mut clearance_class_name = None;
    let mut fixed = FixedState::Unfixed;
    let mut path: Option<WirePath> = None;
    let mut border_shape: Option<Shape> = None;
    let mut hole_list: Vec<Option<Shape>> = Vec::new();
    let layer_structure = p.layer_structure.as_ref();
    let lexer = &mut p.lexer;
    let mut next_token = Token::Eof;

    loop {
        let prev_token = next_token;
        next_token = lexer.next_token()?;

        match &next_token {
            Token::Eof => return Ok(()),
            Token::Keyword(Keyword::ClosedBracket) => break,
            _ => {}
        }

        if !prev_token.is(Keyword::OpenBracket) {
            continue;
        }

        match next_token {
            Token::Keyword(Keyword::PolygonPath) => {
                path =
                    Shape::read_polygon_path_scope(lexer, layer_structure)?.map(WirePath::Polygon);
            }
            Token::Keyword(Keyword::PolylinePath) => {
                path = Shape::read_polyline_path_scope(lexer, layer_structure)?
                    .map(WirePath::Polyline);
            }
            Token::Keyword(Keyword::Rectangle) => {
                border_shape =
                    Shape::read_rectangle_scope(lexer, layer_structure)?.map(Shape::Rectangle);
            }
            Token::Keyword(Keyword::Polygon) => {
                border_shape =
                    Shape::read_polygon_scope(lexer, layer_structure)?.map(Shape::Polygon);
            }
            Token::Keyword(Keyword::Circle) => {
                border_shape = Shape::read_circle_scope(lexer, layer_structure)?.map(Shape::Circle);
            }
            Token::Keyword(Keyword::Window) => {
                hole_list.push(Shape::read_scope(lexer, layer_structure)?);
                next_token = lexer.next_token()?;

                if !next_token.is(Keyword::ClosedBracket) {
                    return Ok(());
                }
            }
            Token::Keyword(Keyword::Net) => net_id = Some(read_net_id(lexer)?),
            Token::Keyword(Keyword::ClearanceClass) => {
                clearance_class_name = Some(read_string_scope(lexer)?);
            }
            Token::Keyword(Keyword::Type) => fixed = calc_fixed(lexer)?,
            _ => {
                skip_scope(lexer);
            }
        }
    }

    if path.is_none() && border_shape.is_none() {
        return Ok(());
    }

    let board = p.board.as_mut().expect("board created");
    let transform = &p.coordinate_transform;
    let found_nets = subnets(net_id.as_ref(), &board.rules);
    let net_numbers: Vec<i32> = found_nets.iter().map(|n| n.0).collect();
    let net_class = match found_nets.last() {
        Some(n) => n.1,
        None => board.rules.default_net_class(),
    };
    let mut clearance_class = clearance_class_name
        .as_deref()
        .and_then(|name| board.rules.clearance_matrix.get_no(name))
        .map_or(-1, |c| c as i32);
    let (layer, half_width) = match (&path, &border_shape) {
        (Some(WirePath::Polygon(path)), _) => (
            path.layer.no,
            round_i32(transform.dsn_to_board(path.width / 2.0)),
        ),
        (Some(WirePath::Polyline(path)), _) => {
            let Some(layer) = &path.layer else {
                return Ok(());
            };

            (
                layer.no,
                round_i32(transform.dsn_to_board(path.width / 2.0)),
            )
        }
        (None, Some(border)) => {
            let Some(layer) = border.layer() else {
                return Ok(());
            };

            (layer.no, 0)
        }
        (None, None) => return Ok(()),
    };

    if layer < 0 || layer >= board.layer_count() {
        return Ok(());
    }

    if let Some(border) = border_shape {
        if clearance_class < 0 {
            clearance_class = item_class_index(&board.rules, net_class, ItemClass::Area);
        }

        let mut area = vec![Some(border)];
        area.extend(hole_list);
        let conduction_area = Shape::transform_area_to_board(&area, transform)?;
        board.insert_conduction_area(
            conduction_area,
            layer,
            &net_numbers,
            clearance_class.max(0) as usize,
            false,
            fixed,
        );

        return Ok(());
    }

    if clearance_class < 0 {
        clearance_class = item_class_index(&board.rules, net_class, ItemClass::Trace);
    }

    let clearance_class = clearance_class.max(0) as usize;
    let polyline = match path {
        Some(WirePath::Polygon(path)) => {
            let bounding_box = TileShape::Box(board.bounding_box);
            let mut corners = Vec::with_capacity(path.coordinate_arr.len() / 2);

            for pair in path.coordinate_arr.as_chunks::<2>().0 {
                let corner = transform.dsn_to_board_point([pair[0], pair[1]]);

                if !bounding_box.contains_float(corner) {
                    return Ok(());
                }

                corners.push(Point::Int(corner.round()));
            }

            let polygon = Polygon::new(&corners);
            let polygon_corners = polygon.corner_array();
            let has_distinct_corner = polygon_corners
                .iter()
                .skip(1)
                .any(|c| *c != polygon_corners[0]);

            if polygon_corners.len() < 2 || !has_distinct_corner {
                return Ok(());
            }

            let Ok(polyline) = Polyline::from_polygon(&polygon) else {
                return Ok(());
            };

            polyline
        }
        Some(WirePath::Polyline(path)) => {
            let lines = path
                .coordinate_arr
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| {
                    let a = transform.dsn_to_board_point([c[0], c[1]]).round();
                    let b = transform.dsn_to_board_point([c[2], c[3]]).round();

                    Line::new(a, b)
                })
                .collect();

            Polyline::from_lines(lines)
        }
        None => return Ok(()),
    };
    let inserted = board.insert_trace_without_cleaning(
        polyline,
        layer,
        half_width,
        &net_numbers,
        clearance_class,
        fixed,
    );

    if let Some(trace) = inserted.filter(|t| t.net_numbers.is_empty()) {
        try_correct_net(board, &trace);
    }

    Ok(())
}

fn try_correct_net(board: &mut BasicBoard, trace: &Arc<Item>) {
    let Some(polyline) = trace.trace() else {
        return;
    };
    let mut contacts = trace.trace_normal_contacts_at(board, &polyline.first_corner(), true);
    contacts.extend(trace.trace_normal_contacts_at(board, &polyline.last_corner(), true));

    if let Some(net) = contacts
        .values()
        .find(|c| c.net_numbers.len() == 1)
        .map(|c| c.net_numbers[0])
    {
        board.assign_net_no(trace.id, net);
    }
}

fn via_exists(
    location: IntPoint,
    padstack: &Padstack,
    net_numbers: &[i32],
    board: &BasicBoard,
) -> bool {
    let from_layer = padstack.from_layer();
    let to_layer = padstack.to_layer();

    board
        .pick_items(&Point::Int(location), from_layer)
        .into_values()
        .filter(|i| i.is_via())
        .any(|via| {
            via.nets_equal(net_numbers)
                && via.drill_center(board) == Some(location)
                && via.first_layer(board) == from_layer
                && via.last_layer(board) == to_layer
        })
}

fn read_via_scope(p: &mut ReadScopeParameter) -> Result<bool, DsnError> {
    let lexer = &mut p.lexer;
    let mut fixed = FixedState::Unfixed;
    let mut next_token = lexer.next_token()?;
    let Token::Str(padstack_name) = &next_token else {
        return Ok(false);
    };
    let padstack_name = padstack_name.clone();
    lexer.set_scope_identifier(&padstack_name);
    let mut location = [0.0; 2];

    for coor in &mut location {
        next_token = lexer.next_token()?;

        let Some(value) = next_token.number() else {
            return Ok(false);
        };
        *coor = value;
    }

    let mut net_id = None;
    let mut clearance_class_name = None;

    loop {
        let prev_token = next_token;
        next_token = lexer.next_token()?;

        match &next_token {
            Token::Eof => return Ok(false),
            Token::Keyword(Keyword::ClosedBracket) => break,
            _ => {}
        }

        if !prev_token.is(Keyword::OpenBracket) {
            continue;
        }

        match next_token {
            Token::Keyword(Keyword::Net) => net_id = Some(read_net_id(lexer)?),
            Token::Keyword(Keyword::ClearanceClass) => {
                clearance_class_name = Some(read_string_scope(lexer)?);
            }
            Token::Keyword(Keyword::Type) => fixed = calc_fixed(lexer)?,
            _ => {
                skip_scope(lexer);
            }
        }
    }

    let board = p.board.as_mut().expect("board created");
    let padstacks = board.library.padstacks.as_ref();
    let Some(padstack) = padstacks
        .and_then(|ps| ps.get_by_name(&padstack_name))
        .or_else(|| padstacks.and_then(|ps| ps.get_by_name(&strip_dot_digits(&padstack_name))))
        .cloned()
    else {
        return Ok(false);
    };
    let found_nets = subnets(net_id.as_ref(), &board.rules);
    let net_numbers: Vec<i32> = found_nets.iter().map(|n| n.0).collect();
    let net_class = match found_nets.last() {
        Some(n) => n.1,
        None => board.rules.default_net_class(),
    };
    let mut clearance_class = clearance_class_name
        .as_deref()
        .and_then(|name| board.rules.clearance_matrix.get_no(name))
        .map_or(-1, |c| c as i32);

    if clearance_class < 0 {
        clearance_class = item_class_index(&board.rules, net_class, ItemClass::Via);
    }

    let board_location = p.coordinate_transform.dsn_to_board_point(location).round();

    if !via_exists(board_location, &padstack, &net_numbers, board) {
        let attach_allowed = p.via_at_smd_allowed && padstack.attach_allowed;
        board.insert_via(
            padstack.id,
            board_location,
            &net_numbers,
            clearance_class.max(0) as usize,
            fixed,
            attach_allowed,
        );
    }

    Ok(true)
}

pub(crate) fn write_scope(p: &mut WriteScopeParameter) {
    let board = p.board;

    p.file.start_scope();
    p.file.write("wiring");

    for item in board.items() {
        if let ItemKind::PolylineTrace(trace) = &item.kind {
            write_wire_scope(p, item, trace);
        }
    }

    for item in board.items() {
        if let ItemKind::Via(via) = &item.kind {
            write_via_scope(p, item, via);
        }
    }

    for item in board.items() {
        if let ItemKind::ConductionArea(area) = &item.kind
            && board.layer_structure.layers[area.area.layer as usize].is_signal
        {
            write_conduction_area_scope(p, item, area);
        }
    }

    p.file.end_scope();
}

fn first_net<'a>(board: &'a BasicBoard, item: &Item) -> Option<&'a BoardNet> {
    board.rules.nets.get(*item.net_numbers.first()?)
}

fn write_via_scope(p: &mut WriteScopeParameter, item: &Item, via: &Via) {
    let board = p.board;
    let Some(padstack) = item.padstack(board) else {
        return;
    };
    let via_coor = p
        .coordinate_transform
        .board_to_dsn_point(via.center.to_float());

    p.file.start_scope();
    p.file.write("via ");
    p.write_identifier(&padstack.name);

    for value in via_coor {
        p.file.write(" ");
        p.file.write(&java_double::to_string(value));
    }

    if let Some(net) = first_net(board, item) {
        write_net(net, &mut p.file, &p.identifier);
    }

    write_item_clearance_class(p, item);
    write_fixed_state(&mut p.file, item.fixed_state);
    p.file.end_scope();
}

fn write_wire_scope(p: &mut WriteScopeParameter, item: &Item, trace: &PolylineTrace) {
    let board = p.board;
    let layer = p.dsn_layer(trace.layer);
    let transform = p.coordinate_transform;
    let wire_width = transform.board_to_dsn(f64::from(2 * trace.half_width));
    let Some(net) = first_net(board, item) else {
        return;
    };

    p.file.start_scope();
    p.file.write("wire");

    let path = if p.compat_mode {
        Shape::PolygonPath(PolygonPath {
            layer,
            width: wire_width,
            coordinate_arr: trace
                .polyline
                .corners()
                .iter()
                .flat_map(|c| transform.board_to_dsn_point(c.to_float()))
                .collect(),
        })
    } else {
        Shape::PolylinePath(PolylinePath {
            layer: Some(layer),
            width: wire_width,
            coordinate_arr: trace
                .polyline
                .lines
                .iter()
                .flat_map(|l| {
                    let [ax, ay] = transform.board_to_dsn_point(l.a.to_float());
                    let [bx, by] = transform.board_to_dsn_point(l.b.to_float());

                    [ax, ay, bx, by]
                })
                .collect(),
        })
    };

    path.write_scope(&mut p.file, &p.identifier);
    write_net(net, &mut p.file, &p.identifier);
    write_item_clearance_class(p, item);
    write_fixed_state(&mut p.file, item.fixed_state);
    p.file.end_scope();
}

fn write_conduction_area_scope(p: &mut WriteScopeParameter, item: &Item, area: &ConductionArea) {
    let board = p.board;

    if item.net_count() != 1 {
        return;
    }

    let Some(net) = first_net(board, item) else {
        return;
    };
    let layer = p.dsn_layer(area.area.layer);

    p.file.start_scope();
    p.file.write("wire ");

    if let Some(board_area) = area.area.area(item, board) {
        p.write_area(board_area, layer);
    }

    write_net(net, &mut p.file, &p.identifier);
    write_item_clearance_class(p, item);
    p.file.end_scope();
}

fn write_item_clearance_class(p: &mut WriteScopeParameter, item: &Item) {
    let name = p.clearance_class_name(item.clearance_class);

    rule::write_item_clearance_class(name, &mut p.file, &p.identifier);
}

fn write_net(net: &BoardNet, file: &mut IndentFileWriter, identifier: &IdentifierType) {
    file.new_line();
    file.write("(");
    net::write_net_id(net, file, identifier);
    file.write(")");
}

fn write_fixed_state(file: &mut IndentFileWriter, fixed_state: FixedState) {
    if fixed_state == FixedState::Unfixed {
        return;
    }

    file.new_line();
    file.write(if fixed_state == FixedState::ShoveFixed {
        "(type shoveFixed)"
    } else if fixed_state.is_fix() {
        "(type fix)"
    } else {
        "(type protect)"
    });
}
