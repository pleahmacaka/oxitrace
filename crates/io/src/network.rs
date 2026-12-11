// ported from: io/specctra/parser/Network.java

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use oxitrace_board::facade::{BasicBoard, ObstacleKind};
use oxitrace_board::items::{ComponentOutline, ItemKind, ObstacleArea, Pin};
use oxitrace_board::library::{Keepout, PartPin as BoardPartPin};
use oxitrace_board::rules::{
    BoardRules, ClearanceMatrix, ItemClass, MeanderPatternType, NetClass as BoardNetClass,
    NetLengthConstraint, ViaInfo, ViaRule,
};
use oxitrace_board::structure::FixedState;
use oxitrace_geometry::java::round_i32;
use oxitrace_geometry::{Area, Point, PolylineArea, Vector};

use crate::DsnError;
use crate::circuit::{self, CircuitReadScopeResult};
use crate::component_placement::{ClearanceInfos, ComponentLocation};
use crate::coordinate_transform::CoordinateTransform;
use crate::dsn_file::{CLASS_CLEARANCE_SEPARATOR, strip_dot_digits};
use crate::identifier_type::IdentifierType;
use crate::indent_file_writer::IndentFileWriter;
use crate::keyword::Keyword;
use crate::lexer::{LexState, Lexer, Token};
use crate::net::{self, NetId, NetPin, java_compare};
use crate::net_class::{self, ClassClass, NetClass};

use crate::read_scope_parameter::ReadScopeParameter;
use crate::rule::{self, Rule};
use crate::scope_keyword::skip_scope;
use crate::shape::LayerStructure;
use crate::structure::contains_wire_clearance_pair;
use crate::write_scope_parameter::WriteScopeParameter;

const NON_WIRE_ITEM_CLASS_NAMES: [&str; 4] = ["via", "smd", "pin", "area"];

pub fn read_scope(p: &mut ReadScopeParameter) -> Result<bool, DsnError> {
    let mut classes = Vec::new();
    let mut class_class_list = Vec::new();
    let mut via_infos = Vec::new();
    let mut via_rules = Vec::new();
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

        match next_token {
            Token::Keyword(Keyword::Net) => {
                read_net_scope(p)?;
            }
            Token::Keyword(Keyword::Via) => {
                let board = p.board.as_mut().expect("board created");
                let Some(info) = read_via_info(&mut p.lexer, board)? else {
                    return Ok(false);
                };
                via_infos.push(info);
            }
            Token::Keyword(Keyword::ViaRule) => {
                let Some(rule) = read_via_rule(&mut p.lexer)? else {
                    return Ok(false);
                };
                via_rules.push(rule);
            }
            Token::Keyword(Keyword::Class) => {
                let Some(class) = net_class::read_scope(&mut p.lexer)? else {
                    return Ok(false);
                };
                classes.push(class);
            }
            Token::Keyword(Keyword::ClassClass) => {
                let Some(class_class) = net_class::read_class_class_scope(&mut p.lexer)? else {
                    return Ok(false);
                };
                class_class_list.push(class_class);
            }
            _ => {
                skip_scope(&mut p.lexer);
            }
        }
    }

    for class in &classes {
        p.via_padstack_names
            .get_or_insert_with(Vec::new)
            .extend(class.use_via.iter().cloned());
    }

    let board = p.board.as_mut().expect("board created");

    if let Some(names) = &p.via_padstack_names {
        let padstacks = board.library.padstacks.as_ref();
        let ids = names
            .iter()
            .filter_map(|name| {
                padstacks
                    .and_then(|ps| ps.get_by_name(name))
                    .or_else(|| padstacks.and_then(|ps| ps.get_by_name(&strip_dot_digits(name))))
                    .map(|p| p.id)
            })
            .collect();
        Arc::make_mut(&mut board.library).set_via_padstacks(ids);
    }

    insert_via_infos(via_infos, board, p.via_at_smd_allowed);
    insert_via_rules(&via_rules, board);

    for class in &classes {
        insert_net_class(
            class,
            p.layer_structure.as_ref().expect("layer structure"),
            board,
            &p.coordinate_transform,
            p.via_at_smd_allowed,
        );
    }

    insert_class_pairs(
        &class_class_list,
        board,
        &p.coordinate_transform,
        &p.planes_with_inherited_clearance,
    );
    insert_components(p);
    insert_logical_parts(p);
    p.board
        .as_mut()
        .expect("board created")
        .update_outline_slices();

    Ok(true)
}

fn read_net_pins(lexer: &mut Lexer, pin_list: &mut Vec<NetPin>) -> Result<bool, DsnError> {
    loop {
        let component_name = lexer.next_string_with(true, '-');

        if component_name.is_empty() {
            break;
        }

        lexer.yybegin(LexState::SpecChar);
        lexer.next_token()?;
        let pin_name = lexer.next_string_ignoring_newline();
        pin_list.push(NetPin::new(component_name, pin_name));
    }

    Ok(lexer.next_token()? != Token::Eof)
}

fn create_ordered_subnets(pin_list: &[NetPin]) -> Vec<Vec<NetPin>> {
    pin_list
        .windows(2)
        .map(|w| {
            let set: BTreeSet<NetPin> = w.iter().cloned().collect();

            set.into_iter().collect()
        })
        .collect()
}

fn read_net_scope(p: &mut ReadScopeParameter) -> Result<bool, DsnError> {
    let lexer = &mut p.lexer;
    let net_name = lexer.next_string();
    let mut next_token = lexer.next_token()?;
    let scope_is_empty = next_token.is(Keyword::ClosedBracket);
    let mut subnet_number = match next_token {
        Token::Int(i) => i,
        _ => 1,
    };
    let mut pin_order_found = false;
    let mut pin_list = Vec::new();
    let mut net_rules = Vec::new();
    let mut net_circuit: Option<CircuitReadScopeResult> = None;
    let mut subnet_pin_lists: Vec<Vec<NetPin>> = Vec::new();

    if !scope_is_empty {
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
                Token::Keyword(Keyword::Pins) => {
                    if !read_net_pins(lexer, &mut pin_list)? {
                        return Ok(false);
                    }
                }
                Token::Keyword(Keyword::Order) => {
                    pin_order_found = true;

                    if !read_net_pins(lexer, &mut pin_list)? {
                        return Ok(false);
                    }
                }
                Token::Keyword(Keyword::Fromto) => {
                    let mut pins = Vec::new();

                    if !read_net_pins(lexer, &mut pins)? {
                        return Ok(false);
                    }

                    let set: BTreeSet<NetPin> = pins.into_iter().collect();
                    subnet_pin_lists.push(set.into_iter().collect());
                }
                Token::Keyword(Keyword::Rule) => net_rules.extend(rule::read_scope(lexer)?),
                Token::Keyword(Keyword::Circuit) => {
                    if let Some(result) = circuit::read_scope(lexer)? {
                        net_circuit = Some(result);
                    }
                }
                _ => {
                    skip_scope(lexer);
                }
            }
        }
    }

    if subnet_pin_lists.is_empty() {
        if pin_order_found {
            subnet_pin_lists = create_ordered_subnets(&pin_list);
        } else {
            subnet_pin_lists.push(pin_list);
        }
    }

    let board = p.board.as_mut().expect("board created");
    let layer_structure = p.layer_structure.as_ref().expect("layer structure");
    let transform = &p.coordinate_transform;

    for current_pin_list in subnet_pin_lists {
        let net_id = NetId::new(&net_name, subnet_number);

        if !p.netlist.contains(&net_id) && p.netlist.add_net(net_id.clone()).is_some() {
            let contains_plane = layer_structure.contains_plane(&net_name);
            board
                .rules
                .add_net(net_name.clone(), subnet_number, contains_plane);
        }

        let Some(current_subnet) = p.netlist.get_net_mut(&net_id) else {
            return Ok(false);
        };
        current_subnet.set_pins(current_pin_list);

        let board_net_number = board
            .rules
            .nets
            .get_subnet(&net_name, subnet_number)
            .map(|n| n.net_number);

        if let (Some(net_number), Some(circuit)) = (board_net_number, &net_circuit) {
            set_length_constraint(
                board,
                net_number,
                circuit.max_length,
                circuit.min_length,
                transform,
            );

            if circuit.has_meander_constraint() {
                let constraint =
                    circuit.to_meander_constraint(MeanderPatternType::SingleTrack, transform);
                net_mut(board, net_number).set_meander_constraint(constraint);
            }
        }

        if !net_rules.is_empty() {
            let Some(net_number) = board_net_number else {
                return Ok(false);
            };

            for current_rule in &net_rules {
                match current_rule {
                    Rule::Width(width) => {
                        let rules = &mut board.rules;
                        let default_class = rules.default_net_class();
                        let trace_half_width = round_i32(transform.dsn_to_board(*width) / 2.0);
                        let default = rules.net_classes.get(default_class);
                        let found = rules.net_classes.find(
                            trace_half_width,
                            default.trace_clearance_class(),
                            default.via_rule(),
                        );
                        let class = match found {
                            Some(class) => class,
                            None => rules.new_net_class(),
                        };
                        rules
                            .net_classes
                            .get_mut(class)
                            .set_trace_half_width(trace_half_width);
                        net_mut(board, net_number).set_class(class);
                    }
                    Rule::Length {
                        max_length,
                        min_length,
                    } => {
                        set_length_constraint(
                            board,
                            net_number,
                            *max_length,
                            *min_length,
                            transform,
                        );
                    }
                    Rule::Meander(meander) => {
                        let net = board.rules.nets.get(net_number).expect("net");
                        let current = net.meander_constraint(&board.rules);
                        let updated = meander.apply_to(Some(current), transform);
                        net_mut(board, net_number).set_meander_constraint(Some(updated));
                    }
                    Rule::Clearance { .. } => {}
                }
            }
        }

        subnet_number += 1;
    }

    Ok(true)
}

fn net_mut(board: &mut BasicBoard, net_number: i32) -> &mut oxitrace_board::rules::Net {
    board.rules.nets.get_mut(net_number).expect("net")
}

fn set_length_constraint(
    board: &mut BasicBoard,
    net_number: i32,
    max_length: f64,
    min_length: f64,
    transform: &CoordinateTransform,
) {
    let max = if max_length > 0.0 {
        transform.dsn_to_board(max_length)
    } else {
        0.0
    };
    let min = if min_length > 0.0 {
        transform.dsn_to_board(min_length)
    } else {
        0.0
    };

    if max > 0.0 || min > 0.0 {
        net_mut(board, net_number).set_length_constraint(Some(NetLengthConstraint::new(min, max)));
    }
}

fn read_name(lexer: &mut Lexer) -> Result<Option<String>, DsnError> {
    lexer.yybegin(LexState::Name);

    match lexer.next_token()? {
        Token::Str(s) => Ok(Some(s)),
        _ => Ok(None),
    }
}

pub(crate) fn read_via_info(
    lexer: &mut Lexer,
    board: &mut BasicBoard,
) -> Result<Option<ViaInfo>, DsnError> {
    let Some(name) = read_name(lexer)? else {
        return Ok(None);
    };
    let Some(padstack_name) = read_name(lexer)? else {
        return Ok(None);
    };
    lexer.set_scope_identifier(&padstack_name);

    let library = &board.library;
    let stripped = strip_dot_digits(&padstack_name);
    let via_padstack = library
        .via_padstack_by_name(&padstack_name)
        .or_else(|| library.via_padstack_by_name(&stripped))
        .map(|p| p.id);
    let padstack_id = match via_padstack {
        Some(id) => id,
        None => {
            let found = library
                .padstacks
                .as_ref()
                .and_then(|ps| ps.get_by_name(&padstack_name))
                .or_else(|| {
                    library
                        .padstacks
                        .as_ref()
                        .and_then(|ps| ps.get_by_name(&stripped))
                })
                .map(|p| p.id);
            let Some(id) = found else {
                return Ok(None);
            };
            Arc::make_mut(&mut board.library).add_via_padstack(id);
            id
        }
    };
    let Some(class_name) = read_name(lexer)? else {
        return Ok(None);
    };
    let clearance_class = board
        .rules
        .clearance_matrix
        .get_no(&class_name)
        .map_or(1, |c| c as i32);
    let mut attach_allowed = false;
    let next_token = lexer.next_token()?;

    if !next_token.is(Keyword::ClosedBracket) {
        if !next_token.is(Keyword::Attach) {
            return Ok(None);
        }

        attach_allowed = true;

        if !lexer.next_token()?.is(Keyword::ClosedBracket) {
            return Ok(None);
        }
    }

    Ok(Some(ViaInfo::new(
        name,
        padstack_id,
        clearance_class,
        attach_allowed,
    )))
}

pub(crate) fn read_via_rule(lexer: &mut Lexer) -> Result<Option<Vec<String>>, DsnError> {
    let mut result = Vec::new();

    loop {
        lexer.yybegin(LexState::Name);

        match lexer.next_token()? {
            Token::Keyword(Keyword::ClosedBracket) => break,
            Token::Str(s) => result.push(s),
            _ => return Ok(None),
        }
    }

    Ok(Some(result))
}

fn insert_via_infos(via_infos: Vec<ViaInfo>, board: &mut BasicBoard, attach_allowed: bool) {
    if via_infos.is_empty() {
        let default_class = board.rules.default_net_class();
        create_default_via_infos(board, default_class, attach_allowed);
        return;
    }

    for info in via_infos {
        board.rules.via_infos.add(info);
    }
}

fn create_default_via_infos(board: &mut BasicBoard, net_class: usize, attach_allowed: bool) {
    let is_default_class = net_class == board.rules.default_net_class();
    let class = board.rules.net_classes.get(net_class);
    let clearance_class_index = class.default_item_clearance_classes.get(ItemClass::Via);
    let class_name = class.name().to_string();

    for i in 0..board.library.via_padstack_count() {
        let Some(padstack) = board.library.via_padstack(i) else {
            continue;
        };
        let via_name = if is_default_class {
            padstack.name.clone()
        } else {
            format!("{}{CLASS_CLEARANCE_SEPARATOR}{class_name}", padstack.name)
        };
        let info = ViaInfo::new(
            via_name,
            padstack.id,
            clearance_class_index,
            attach_allowed && padstack.attach_allowed,
        );
        board.rules.via_infos.add(info);
    }
}

fn insert_via_rules(via_rules: &[Vec<String>], board: &mut BasicBoard) {
    let mut rule_found = false;

    for current_list in via_rules {
        if current_list.len() >= 2 && add_via_rule(current_list, &mut board.rules) {
            rule_found = true;
        }
    }

    if !rule_found {
        let default_class = board.rules.default_net_class();
        board.rules.create_default_via_rule(
            default_class,
            "default".to_string(),
            board.library.padstacks.as_ref(),
        );
    }

    let default_via_rule = board.rules.default_via_rule();

    for i in 0..board.rules.net_classes.count() {
        let id = board.rules.net_classes.id_at(i);
        board
            .rules
            .net_classes
            .get_mut(id)
            .set_via_rule(default_via_rule);
    }
}

pub(crate) fn add_via_rule(name_list: &[String], rules: &mut BoardRules) -> bool {
    let rule_name = &name_list[0];
    let existing_rule = rules.via_rule_by_name(rule_name);
    let mut current_rule = ViaRule::new(rule_name.clone());
    let mut rule_ok = true;

    for name in &name_list[1..] {
        match rules.via_infos.find(name) {
            Some(via) => current_rule.append_via(via),
            None => rule_ok = false,
        }
    }

    if rule_ok {
        if let Some(existing) = existing_rule {
            rules.via_rules.remove(existing);
        }

        rules.via_rules.push(current_rule);
    }

    rule_ok
}

fn is_kicad_default_net_class_name(name: &str) -> bool {
    !name.is_empty()
        && (name.eq_ignore_ascii_case("default") || name.eq_ignore_ascii_case("kicad_default"))
}

fn resolve_net_class(rules: &mut BoardRules, name: &str) -> Option<usize> {
    if is_kicad_default_net_class_name(name) {
        return Some(rules.default_net_class());
    }

    rules.net_classes.find_by_name(name)
}

pub(crate) fn insert_net_class(
    net_class: &NetClass,
    layer_structure: &LayerStructure,
    board: &mut BasicBoard,
    transform: &CoordinateTransform,
    via_at_smd_allowed: bool,
) {
    let rules = &mut board.rules;
    let class = if is_kicad_default_net_class_name(&net_class.name) {
        rules.default_net_class()
    } else {
        rules.append_named_net_class(net_class.name.clone())
    };

    if let Some(name) = &net_class.trace_clearance_class
        && let Some(no) = rules.clearance_matrix.get_no(name)
    {
        rules
            .net_classes
            .get_mut(class)
            .set_trace_clearance_class(no as i32);
    }

    if let Some(name) = &net_class.via_rule
        && let Some(via_rule) = rules.via_rule_by_name(name)
    {
        rules
            .net_classes
            .get_mut(class)
            .set_via_rule(Some(via_rule));
    }

    if net_class.max_trace_length > 0.0 {
        rules
            .net_classes
            .get_mut(class)
            .set_maximum_trace_length(transform.dsn_to_board(net_class.max_trace_length));
    }

    if net_class.min_trace_length > 0.0 {
        rules
            .net_classes
            .get_mut(class)
            .set_minimum_trace_length(transform.dsn_to_board(net_class.min_trace_length));
    }

    for net_name in &net_class.net_list {
        let numbers: Vec<i32> = rules
            .nets
            .get_by_name(net_name)
            .iter()
            .map(|n| n.net_number)
            .collect();

        for number in numbers {
            rules.nets.get_mut(number).expect("net").set_class(class);
        }
    }

    let mut clearance_rule_found = false;

    for current_rule in &net_class.rules {
        match current_rule {
            Rule::Width(width) => {
                let half_width = round_i32(transform.dsn_to_board(width / 2.0));
                rules
                    .net_classes
                    .get_mut(class)
                    .set_trace_half_width(half_width);
            }
            Rule::Clearance { value, class_pairs } => {
                add_clearance_rule(rules, class, *value, class_pairs, -1, transform);
                clearance_rule_found = true;
            }
            Rule::Length {
                max_length,
                min_length,
            } => {
                let target = rules.net_classes.get_mut(class);

                if *max_length > 0.0 {
                    target.set_maximum_trace_length(transform.dsn_to_board(*max_length));
                }

                if *min_length > 0.0 {
                    target.set_minimum_trace_length(transform.dsn_to_board(*min_length));
                }
            }
            Rule::Meander(meander) => {
                let target = rules.net_classes.get_mut(class);
                let updated = meander.apply_to(Some(target.meander_constraint()), transform);
                target.set_meander_constraint(Some(updated));
            }
        }
    }

    for layer_rule in &net_class.layer_rules {
        for layer_name in &layer_rule.layer_names {
            let Some(layer) = board.layer_structure.get_no(layer_name) else {
                continue;
            };
            let rules = &mut board.rules;

            for current_rule in &layer_rule.rules {
                match current_rule {
                    Rule::Width(width) => {
                        let half_width = round_i32(transform.dsn_to_board(width / 2.0));
                        rules
                            .net_classes
                            .get_mut(class)
                            .set_trace_half_width_on_layer(layer, half_width);
                    }
                    Rule::Clearance { value, class_pairs } => {
                        add_clearance_rule(
                            rules,
                            class,
                            *value,
                            class_pairs,
                            layer as i32,
                            transform,
                        );
                        clearance_rule_found = true;
                    }
                    _ => {}
                }
            }
        }
    }

    let rules = &mut board.rules;
    let target = rules.net_classes.get_mut(class);
    target.set_pull_tight(net_class.pull_tight);
    target.set_shove_fixed(net_class.shove_fixed);

    if let Some(circuit) = &net_class.circuit
        && circuit.has_meander_constraint()
    {
        target.set_meander_constraint(
            circuit.to_meander_constraint(MeanderPatternType::SingleTrack, transform),
        );
    }

    let mut via_infos_created = false;

    if clearance_rule_found && class != rules.default_net_class() {
        create_default_via_infos(board, class, via_at_smd_allowed);
        via_infos_created = true;
    }

    if !net_class.use_via.is_empty() {
        create_via_rule(&net_class.use_via, class, board);
    } else if via_infos_created {
        let name = board.rules.net_classes.get(class).name().to_string();
        board
            .rules
            .create_default_via_rule(class, name, board.library.padstacks.as_ref());
    }

    if !net_class.use_layer.is_empty() {
        create_active_trace_layers(&net_class.use_layer, layer_structure, board, class);
    }
}

fn create_via_rule(use_via: &[String], class: usize, board: &mut BasicBoard) {
    let rules = &mut board.rules;
    let net_class = rules.net_classes.get(class);
    let mut new_via_rule = ViaRule::new(net_class.name().to_string());
    let default_via_cl_class = net_class.default_item_clearance_classes.get(ItemClass::Via);

    for via_name in use_via {
        let cleaned = strip_dot_digits(via_name);

        for i in 0..rules.via_infos.count() {
            let id = rules.via_infos.id_at(i);
            let info = rules.via_infos.get(id);

            if info.clearance_class_index() != default_via_cl_class {
                continue;
            }

            let Some(padstack) = board
                .library
                .padstacks
                .as_ref()
                .and_then(|ps| ps.get(info.padstack()))
            else {
                continue;
            };

            if padstack.name == *via_name || padstack.name == cleaned {
                new_via_rule.append_via(id);
            }
        }
    }

    let rule = rules.via_rules.push(new_via_rule);
    rules.net_classes.get_mut(class).set_via_rule(Some(rule));
}

fn create_active_trace_layers(
    use_layer: &[String],
    layer_structure: &LayerStructure,
    board: &mut BasicBoard,
    class: usize,
) {
    let net_class = board.rules.net_classes.get_mut(class);
    let layer_count = layer_structure.layers.len();

    for i in 0..layer_count {
        net_class.set_active_routing_layer(i as i32, false);
    }

    for layer_name in use_layer {
        net_class.set_active_routing_layer(layer_structure.get_no(layer_name), true);
    }

    for i in 0..layer_count {
        if !net_class.is_active_routing_layer(i as i32) {
            net_class.set_trace_half_width_on_layer(i, 0);
        }
    }
}

fn java_split_underscore(s: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = s.split('_').collect();

    while parts.last() == Some(&"") {
        parts.pop();
    }

    parts
}

fn add_clearance_rule(
    rules: &mut BoardRules,
    class: usize,
    value: f64,
    class_pairs: &[String],
    layer: i32,
    transform: &CoordinateTransform,
) {
    let current_clearance = round_i32(transform.dsn_to_board(value));
    let class_name = rules.net_classes.get(class).name().to_string();
    let existing = rules.clearance_matrix.get_no(&class_name);
    let is_new_class = existing.is_none();
    let class_no = match existing {
        Some(no) => no,
        None => {
            rules.clearance_matrix.append_class(&class_name);
            let no = rules
                .clearance_matrix
                .get_no(&class_name)
                .unwrap_or_default();
            rules
                .net_classes
                .get_mut(class)
                .default_item_clearance_classes
                .set_all(no as i32);
            no
        }
    };
    rules
        .net_classes
        .get_mut(class)
        .set_trace_clearance_class(class_no as i32);

    if class_pairs.is_empty() {
        let matrix = &mut rules.clearance_matrix;

        if layer < 0 {
            matrix.set_value(class_no, class_no, current_clearance);
        } else {
            matrix.set_value_on_layer(class_no, class_no, layer as usize, current_clearance);
        }

        let net_class_clearance_classes: Vec<i32> = (0..rules.net_classes.count())
            .map(|i| {
                rules
                    .net_classes
                    .get(rules.net_classes.id_at(i))
                    .trace_clearance_class()
            })
            .collect();
        let matrix = &mut rules.clearance_matrix;
        let whole = layer < 0 || is_new_class;
        let start_layer = if whole { 0 } else { layer as usize };
        let end_layer = if whole {
            matrix.layer_count()
        } else {
            layer as usize + 1
        };
        let own = class_no as i32;

        for i in 1..matrix.class_count() {
            if i == class_no {
                continue;
            }

            let other_net_class = net_class_clearance_classes.contains(&(i as i32));

            if !other_net_class && !is_new_class {
                continue;
            }

            for j in start_layer..end_layer {
                let jl = j as i32;
                let own_value = matrix.value(own, own, jl, false);
                let other_value = if other_net_class {
                    matrix.value(i as i32, i as i32, jl, false)
                } else {
                    matrix.value(own, i as i32, jl, false)
                };
                let current_value = other_value.max(own_value);
                matrix.set_value_on_layer(class_no, i, j, current_value);
                matrix.set_value_on_layer(i, class_no, j, current_value);
            }
        }

        return;
    }

    if contains_wire_clearance_pair(class_pairs) {
        for name in NON_WIRE_ITEM_CLASS_NAMES {
            get_clearance_class(rules, class, name);
        }
    }

    for current_string in class_pairs {
        let pair = java_split_underscore(current_string);

        if pair.len() != 2 {
            continue;
        }

        let first = get_clearance_class(rules, class, pair[0]) as usize;
        let second = get_clearance_class(rules, class, pair[1]) as usize;
        set_pair_value(
            &mut rules.clearance_matrix,
            first,
            second,
            layer,
            current_clearance,
        );
    }
}

fn set_pair_value(
    matrix: &mut ClearanceMatrix,
    first: usize,
    second: usize,
    layer: i32,
    value: i32,
) {
    if layer < 0 {
        matrix.set_value(first, second, value);
        matrix.set_value(second, first, value);
    } else {
        matrix.set_value_on_layer(first, second, layer as usize, value);
        matrix.set_value_on_layer(second, first, layer as usize, value);
    }
}

fn item_class_of(name: &str) -> Option<ItemClass> {
    match name {
        "via" => Some(ItemClass::Via),
        "pin" => Some(ItemClass::Pin),
        "smd" => Some(ItemClass::Smd),
        "area" => Some(ItemClass::Area),
        _ => None,
    }
}

fn get_clearance_class(rules: &mut BoardRules, class: usize, item_class_name: &str) -> i32 {
    let net_class = rules.net_classes.get(class);

    if item_class_name == "wire" {
        return net_class.trace_clearance_class();
    }

    let item_class = item_class_of(item_class_name);
    let name = format!(
        "{}{CLASS_CLEARANCE_SEPARATOR}{item_class_name}",
        net_class.name()
    );
    let source = match item_class {
        Some(item) => net_class.default_item_clearance_classes.get(item),
        None => net_class.trace_clearance_class(),
    };
    let result = copy_clearance_class(&mut rules.clearance_matrix, &name, source);

    if let Some(item) = item_class {
        rules
            .net_classes
            .get_mut(class)
            .default_item_clearance_classes
            .set(item, result);
    }

    result
}

fn copy_private_clearance_class(matrix: &mut ClearanceMatrix, name: &str, source: i32) -> i32 {
    let mut name = name.to_string();

    while matrix.get_no(&name).is_some() {
        name.push('_');
    }

    copy_clearance_class(matrix, &name, source)
}

fn copy_clearance_class(matrix: &mut ClearanceMatrix, name: &str, source: i32) -> i32 {
    if !matrix.append_class(name) {
        return matrix.get_no(name).map_or(-1, |n| n as i32);
    }

    let result = matrix.get_no(name).unwrap_or_default();

    for layer in 0..matrix.layer_count() {
        let l = layer as i32;

        for other in 1..result {
            let value = matrix.value(source, other as i32, l, false);
            matrix.set_value_on_layer(result, other, layer, value);
            matrix.set_value_on_layer(other, result, layer, value);
        }

        let value = matrix.value(source, source, l, false);
        matrix.set_value_on_layer(result, result, layer, value);
    }

    result as i32
}

fn prepare_class_pair_clearances(rules: &mut BoardRules, class: usize) {
    let old_via_class = rules
        .net_classes
        .get(class)
        .default_item_clearance_classes
        .get(ItemClass::Via);
    let class_name = rules.net_classes.get(class).name().to_string();

    for item in ItemClass::VALUES {
        if item == ItemClass::None {
            continue;
        }

        let net_class = rules.net_classes.get(class);
        let (source, suffix) = match item {
            ItemClass::Trace => (net_class.trace_clearance_class(), "wire"),
            ItemClass::Via => (net_class.default_item_clearance_classes.get(item), "via"),
            ItemClass::Pin => (net_class.default_item_clearance_classes.get(item), "pin"),
            ItemClass::Smd => (net_class.default_item_clearance_classes.get(item), "smd"),
            _ => (net_class.default_item_clearance_classes.get(item), "area"),
        };
        let localized = copy_private_clearance_class(
            &mut rules.clearance_matrix,
            &format!("{class_name}{CLASS_CLEARANCE_SEPARATOR}{suffix}"),
            source,
        );
        let net_class = rules.net_classes.get_mut(class);
        net_class
            .default_item_clearance_classes
            .set(item, localized);

        if item == ItemClass::Trace {
            net_class.set_trace_clearance_class(localized);
        }
    }

    let Some(old_rule) = rules.net_classes.get(class).via_rule() else {
        return;
    };
    let mut via_classes: HashMap<i32, i32> = HashMap::new();
    via_classes.insert(
        old_via_class,
        rules
            .net_classes
            .get(class)
            .default_item_clearance_classes
            .get(ItemClass::Via),
    );
    let mut rule_name = format!("{class_name}_class_class");

    while rules.via_rule_by_name(&rule_name).is_some() {
        rule_name.push('_');
    }

    let mut new_rule = ViaRule::new(rule_name.clone());
    let old_vias = rules.via_rules.get(old_rule).vias().to_vec();

    for via_id in old_vias {
        let via = rules.via_infos.get(via_id).clone();
        let localized = match via_classes.get(&via.clearance_class_index()) {
            Some(v) => *v,
            None => {
                let v = copy_private_clearance_class(
                    &mut rules.clearance_matrix,
                    &format!("{class_name}{CLASS_CLEARANCE_SEPARATOR}via"),
                    via.clearance_class_index(),
                );
                via_classes.insert(via.clearance_class_index(), v);
                v
            }
        };
        let mut via_name = format!("{}_{rule_name}", via.name());

        while rules.via_infos.name_exists(&via_name) {
            via_name.push('_');
        }

        let new_via = ViaInfo::new(
            via_name,
            via.padstack(),
            localized,
            via.attach_smd_allowed(),
        );

        if let Some(id) = rules.via_infos.add(new_via) {
            new_rule.append_via(id);
        }
    }

    let rule = rules.via_rules.push(new_rule);
    rules.net_classes.get_mut(class).set_via_rule(Some(rule));
}

struct ClassPairRule {
    first_class: usize,
    second_class: usize,
    value: f64,
    class_pairs: Vec<String>,
    layer: i32,
}

impl ClassPairRule {
    fn specificity(&self) -> i32 {
        (if self.layer < 0 { 0 } else { 2 }) + i32::from(!self.class_pairs.is_empty())
    }
}

fn insert_class_pairs(
    class_classes: &[ClassClass],
    board: &mut BasicBoard,
    transform: &CoordinateTransform,
    planes_with_inherited_clearance: &[i32],
) {
    let mut prepared: Vec<usize> = Vec::new();

    for class_class in class_classes {
        for name in &class_class.class_names {
            if let Some(class) = resolve_net_class(&mut board.rules, name)
                && !prepared.contains(&class)
            {
                prepared.push(class);
                prepare_class_pair_clearances(&mut board.rules, class);
            }
        }
    }

    let mut pair_rules = Vec::new();

    for class_class in class_classes {
        let classes: Vec<usize> = class_class
            .class_names
            .iter()
            .filter_map(|name| resolve_net_class(&mut board.rules, name))
            .collect();

        for i in 0..classes.len() {
            for j in i + 1..classes.len() {
                collect_class_pair_rules(
                    class_class,
                    classes[i],
                    classes[j],
                    board,
                    &mut pair_rules,
                );
            }
        }
    }

    pair_rules.sort_by_key(ClassPairRule::specificity);

    for rule in &pair_rules {
        add_mixed_clearance_rule(&mut board.rules, rule, transform);
    }

    for &plane in planes_with_inherited_clearance {
        let Some(item) = board.item(plane) else {
            continue;
        };
        let Some(&net_number) = item.net_numbers.first() else {
            continue;
        };
        let Some(net) = board.rules.nets.get(net_number) else {
            continue;
        };
        let area_class = board
            .rules
            .net_classes
            .get(net.net_class())
            .default_item_clearance_classes
            .get(ItemClass::Area);
        board.change_clearance_class_index(plane, area_class.max(0) as usize);
    }
}

fn collect_class_pair_rules(
    class_class: &ClassClass,
    first_class: usize,
    second_class: usize,
    board: &BasicBoard,
    rules: &mut Vec<ClassPairRule>,
) {
    for current_rule in &class_class.rules {
        if let Rule::Clearance { value, class_pairs } = current_rule {
            rules.push(ClassPairRule {
                first_class,
                second_class,
                value: *value,
                class_pairs: class_pairs.clone(),
                layer: -1,
            });
        }
    }

    for layer_rule in &class_class.layer_rules {
        for layer_name in &layer_rule.layer_names {
            let Some(layer) = board.layer_structure.get_no(layer_name) else {
                continue;
            };

            for current_rule in &layer_rule.rules {
                if let Rule::Clearance { value, class_pairs } = current_rule {
                    rules.push(ClassPairRule {
                        first_class,
                        second_class,
                        value: *value,
                        class_pairs: class_pairs.clone(),
                        layer: layer as i32,
                    });
                }
            }
        }
    }
}

fn push_unique(result: &mut Vec<i32>, value: i32) {
    if !result.contains(&value) {
        result.push(value);
    }
}

fn effective_clearance_classes(
    rules: &BoardRules,
    class: usize,
    item: Option<ItemClass>,
) -> Vec<i32> {
    let net_class = rules.net_classes.get(class);
    let mut result = Vec::new();

    match item {
        None => {
            for item in ItemClass::VALUES {
                if item != ItemClass::None {
                    push_unique(
                        &mut result,
                        net_class.default_item_clearance_classes.get(item),
                    );
                }
            }
        }
        Some(item) => push_unique(
            &mut result,
            net_class.default_item_clearance_classes.get(item),
        ),
    }

    if matches!(item, None | Some(ItemClass::Via))
        && let Some(via_rule) = net_class.via_rule()
    {
        for &via in rules.via_rules.get(via_rule).vias() {
            push_unique(
                &mut result,
                rules.via_infos.get(via).clearance_class_index(),
            );
        }
    }

    result
}

fn mixed_clearance_classes(rules: &mut BoardRules, class: usize, item_name: &str) -> Vec<i32> {
    let item = match item_name {
        "wire" => Some(ItemClass::Trace),
        other => item_class_of(other),
    };

    match item {
        Some(item) => effective_clearance_classes(rules, class, Some(item)),
        None => vec![get_clearance_class(rules, class, item_name)],
    }
}

fn set_mixed_clearance(
    matrix: &mut ClearanceMatrix,
    first: &[i32],
    second: &[i32],
    layer: i32,
    value: i32,
) {
    for &f in first {
        for &s in second {
            set_pair_value(matrix, f as usize, s as usize, layer, value);
        }
    }
}

fn add_mixed_clearance_rule(
    rules: &mut BoardRules,
    rule: &ClassPairRule,
    transform: &CoordinateTransform,
) {
    let current_clearance = round_i32(transform.dsn_to_board(rule.value));

    if rule.class_pairs.is_empty() {
        let first = effective_clearance_classes(rules, rule.first_class, None);
        let second = effective_clearance_classes(rules, rule.second_class, None);
        set_mixed_clearance(
            &mut rules.clearance_matrix,
            &first,
            &second,
            rule.layer,
            current_clearance,
        );
        return;
    }

    for pair_name in &rule.class_pairs {
        let pair = java_split_underscore(pair_name);

        if pair.len() != 2 {
            continue;
        }

        let a = mixed_clearance_classes(rules, rule.first_class, pair[0]);
        let b = mixed_clearance_classes(rules, rule.second_class, pair[1]);
        set_mixed_clearance(
            &mut rules.clearance_matrix,
            &a,
            &b,
            rule.layer,
            current_clearance,
        );
        let a = mixed_clearance_classes(rules, rule.second_class, pair[0]);
        let b = mixed_clearance_classes(rules, rule.first_class, pair[1]);
        set_mixed_clearance(
            &mut rules.clearance_matrix,
            &a,
            &b,
            rule.layer,
            current_clearance,
        );
    }
}

fn insert_components(p: &mut ReadScopeParameter) {
    let mut components: Vec<(String, ComponentLocation)> = p
        .placement_list
        .iter()
        .flat_map(|placement| {
            placement
                .locations
                .iter()
                .map(|l| (placement.lib_name.clone(), l.clone()))
        })
        .collect();

    if p.canonical_placement_order {
        components.sort_by(|a, b| java_compare(&a.1.name, &b.1.name));
    }

    for (lib_name, location) in &components {
        insert_component(location, lib_name, p);
    }
}

fn insert_component(location: &ComponentLocation, lib_key: &str, p: &mut ReadScopeParameter) {
    let board = p.board.as_mut().expect("board created");
    let Some(packages) = &board.library.packages else {
        return;
    };
    let (Some(front), Some(back)) = (
        packages.get_by_name(lib_key, true).map(|p| p.id),
        packages.get_by_name(lib_key, false).map(|p| p.id),
    ) else {
        return;
    };
    let exact_location = location
        .coor
        .map(|c| p.coordinate_transform.dsn_to_board_point(c));
    let rotation = location.rotation;
    let component = board.components.add_precise(
        location.name.clone(),
        exact_location,
        rotation,
        location.is_front,
        (Some(front), Some(back)),
        location.position_fixed,
        location.part_number.clone(),
    );

    if !component.is_placed() {
        return;
    }

    let component_id = component.id;
    let placed_on_front = component.placed_on_front();
    let translation = component
        .location()
        .expect("placed component")
        .difference_by(&Point::ZERO);
    let package_id = component.package().expect("package");
    let fixed_state = if location.position_fixed {
        FixedState::SystemFixed
    } else {
        FixedState::Unfixed
    };
    let package = board
        .library
        .packages
        .as_ref()
        .expect("packages")
        .get(package_id)
        .clone();

    for i in 0..package.pin_count() {
        let pin = package.pin(i).expect("pin");
        let Some(padstack) = board
            .library
            .padstacks
            .as_ref()
            .and_then(|ps| ps.get(pin.padstack_id))
            .cloned()
        else {
            return;
        };
        let net_numbers: Vec<i32> = p
            .netlist
            .get_nets(&location.name, &pin.name)
            .iter()
            .filter_map(|n| {
                board
                    .rules
                    .nets
                    .get_subnet(&n.id.name, n.id.subnet_number)
                    .map(|b| b.net_number)
            })
            .collect();
        let net_class = match net_numbers.first().and_then(|&n| board.rules.nets.get(n)) {
            Some(net) => net.net_class(),
            None => board.rules.default_net_class(),
        };
        let mut clearance_class = location
            .pin_infos
            .get(&pin.name)
            .and_then(|info| board.rules.clearance_matrix.get_no(&info.clearance_class))
            .map_or(-1, |c| c as i32);

        if clearance_class < 0 {
            let item = if padstack.from_layer() == padstack.to_layer() {
                ItemClass::Smd
            } else {
                ItemClass::Pin
            };
            clearance_class = board
                .rules
                .net_classes
                .get(net_class)
                .default_item_clearance_classes
                .get(item);
        }

        let clearance_class = clearance_class.max(0) as usize;
        let new_pin = board.insert_pin(component_id, i, &net_numbers, clearance_class, fixed_state);

        if !padstack.has_auxiliary_shapes() {
            continue;
        }

        let ItemKind::Pin(pin_kind) = &new_pin.kind else {
            continue;
        };
        let pin_kind: Pin = pin_kind.clone();
        let layer_count = padstack.board_layer_count();

        for pad_layer in 0..layer_count {
            let Some(aux_shapes) = padstack
                .auxiliary_shapes(pad_layer as i32)
                .filter(|a| !a.is_empty())
            else {
                continue;
            };
            let board_layer = if placed_on_front || padstack.placed_absolute {
                pad_layer as i32
            } else {
                layer_count as i32 - pad_layer as i32 - 1
            };

            if board_layer < 0 || board_layer >= board.layer_count() {
                continue;
            }

            for aux in aux_shapes {
                let transformed = pin_kind.transform_to_board(&new_pin, board, &aux.shape());
                let aux_area = transformed.map(|shape| match shape.polyline_shape() {
                    Some(poly) => Area::Polyline(PolylineArea::new(poly, Vec::new())),
                    None => Area::Shape(shape),
                });

                if let Some(aux_area) = aux_area.filter(|a| !a.is_empty()) {
                    let obstacle = ObstacleArea::new(
                        aux_area,
                        board_layer,
                        Vector::ZERO,
                        0.0,
                        false,
                        Some(format!("{}_aux", pin.name)),
                    );
                    board.insert_obstacle_area(
                        ObstacleKind::Obstacle,
                        obstacle,
                        &net_numbers,
                        clearance_class,
                        component_id,
                        fixed_state,
                    );
                }
            }
        }
    }

    let keepout_groups: [(&[Keepout], &ClearanceInfos, ObstacleKind); 3] = [
        (
            &package.keepouts,
            &location.keepout_infos,
            ObstacleKind::Obstacle,
        ),
        (
            &package.via_keepouts,
            &location.via_keepout_infos,
            ObstacleKind::Via,
        ),
        (
            &package.place_keepouts,
            &location.place_keepout_infos,
            ObstacleKind::Component,
        ),
    ];

    for (keepouts, infos, kind) in keepout_groups {
        for keepout in keepouts {
            let layer_count = board.layer_count();
            let mut layer = keepout.layer;

            if layer >= layer_count {
                continue;
            }

            if layer >= 0 && !location.is_front {
                layer = layer_count - keepout.layer - 1;
            }

            let mut clearance_class = {
                let default = board.rules.default_net_class();
                board
                    .rules
                    .net_classes
                    .get(default)
                    .default_item_clearance_classes
                    .get(ItemClass::Area)
            };

            if let Some(no) = infos
                .get(&keepout.name)
                .and_then(|info| board.rules.clearance_matrix.get_no(&info.clearance_class))
                .filter(|&no| no > 0)
            {
                clearance_class = no as i32;
            }

            let Some(area) = &keepout.area else {
                continue;
            };
            let layers: Vec<i32> = if layer >= 0 {
                vec![layer]
            } else {
                (0..layer_count)
                    .filter(|&j| board.layer_structure.layers[j as usize].is_signal)
                    .collect()
            };

            for j in layers {
                let obstacle = ObstacleArea::new(
                    area.clone(),
                    j,
                    translation.clone(),
                    rotation,
                    !location.is_front,
                    Some(keepout.name.clone()),
                );
                board.insert_obstacle_area(
                    kind,
                    obstacle,
                    &[],
                    clearance_class.max(0) as usize,
                    component_id,
                    fixed_state,
                );
            }
        }
    }

    let Some(outline) = &package.outline else {
        return;
    };
    let mut courtyard_idx = None;

    if outline.len() > 1 {
        let mut max_area = -1.0;

        for (i, shape) in outline.iter().enumerate() {
            if let Some(shape) = shape {
                let area = shape.bounding_box().area();

                if area > max_area {
                    max_area = area;
                    courtyard_idx = Some(i);
                }
            }
        }
    }

    for (i, shape) in outline.iter().enumerate() {
        let width = package
            .outline_widths
            .as_ref()
            .and_then(|w| w.get(i))
            .copied();
        let is_courtyard = courtyard_idx == Some(i) || width == Some(0.0);
        let is_fabrication = !is_courtyard && width.is_some_and(|w| w <= 110.0);
        let is_closed = package
            .outline_is_closed
            .as_ref()
            .and_then(|c| c.get(i))
            .copied()
            .unwrap_or(false);
        let Some(shape) = shape else {
            continue;
        };
        let outline = ComponentOutline::new(
            Area::Shape(shape.clone()),
            location.is_front,
            translation.clone(),
            rotation,
            is_courtyard,
            is_fabrication,
            is_closed,
        );
        board.insert_component_outline(outline, component_id, fixed_state);
    }
}

fn insert_logical_parts(p: &mut ReadScopeParameter) -> bool {
    let board = p.board.as_mut().expect("board created");

    for part in &p.logical_parts {
        let package_id = p
            .logical_part_mappings
            .iter()
            .find(|m| m.name == part.name)
            .and_then(|m| m.components.first())
            .and_then(|c| board.components.get_by_name(&c.0))
            .and_then(|c| c.package());
        let Some(package_id) = package_id else {
            return false;
        };
        let Some(package) = board.library.packages.as_ref().map(|ps| ps.get(package_id)) else {
            return false;
        };
        let mut board_part_pins = Vec::with_capacity(part.part_pins.len());

        for pin in &part.part_pins {
            let Some(pin_index) = package.pin_index(&pin.pin_name) else {
                return false;
            };
            board_part_pins.push(BoardPartPin {
                pin_index: pin_index as i32,
                pin_name: pin.pin_name.clone(),
                gate_name: pin.gate_name.clone(),
                gate_swap_code: pin.gate_swap_code,
                gate_pin_name: pin.gate_pin_name.clone(),
                gate_pin_swap_code: pin.gate_pin_swap_code,
            });
        }

        Arc::make_mut(&mut board.library)
            .logical_parts
            .add(part.name.clone(), board_part_pins);
    }

    for mapping in &p.logical_part_mappings {
        let logical_part = board
            .library
            .logical_parts
            .get_by_name(&mapping.name)
            .map(|l| l.id);

        for component_name in &mapping.components {
            let component = board
                .components
                .get_by_name(&component_name.0)
                .map(|c| c.id);

            if let Some(component) = component {
                board.components.set_logical_part(component, logical_part);
            }
        }
    }

    true
}

pub(crate) fn write_scope(p: &mut WriteScopeParameter) {
    let board = p.board;
    let pins = board.pins();

    p.file.start_scope();
    p.file.write("network");

    for net_number in 1..=board.rules.nets.max_net_number() {
        if let Some(net) = board.rules.nets.get(net_number) {
            net::write_scope(p, net, &pins);
        }
    }

    write_via_infos(board, &mut p.file, &p.identifier);
    write_via_rules(&board.rules, &mut p.file, &p.identifier);
    write_net_classes(p);
    p.file.end_scope();
}

pub(crate) fn write_via_infos(
    board: &BasicBoard,
    file: &mut IndentFileWriter,
    identifier: &IdentifierType,
) {
    let rules = &board.rules;

    for (_, via) in rules.via_infos.iter() {
        let padstack_name = board
            .library
            .padstacks
            .as_ref()
            .and_then(|padstacks| padstacks.get(via.padstack()))
            .map_or("", |padstack| padstack.name.as_str());
        let clearance_class = usize::try_from(via.clearance_class_index())
            .ok()
            .and_then(|i| rules.clearance_matrix.name(i))
            .unwrap_or_default();

        file.start_scope();
        file.write("via ");
        file.new_line();
        identifier.write(via.name(), file);
        file.write(" ");
        identifier.write(padstack_name, file);
        file.write(" ");
        identifier.write(clearance_class, file);

        if via.attach_smd_allowed() {
            file.write(" attach");
        }

        file.end_scope();
    }
}

pub(crate) fn write_via_rules(
    rules: &BoardRules,
    file: &mut IndentFileWriter,
    identifier: &IdentifierType,
) {
    for (_, via_rule) in rules.via_rules.iter() {
        file.start_scope();
        file.write("viaRule");
        file.new_line();
        identifier.write(&via_rule.name, file);

        for &via in via_rule.vias() {
            file.write(" ");
            identifier.write(rules.via_infos.get(via).name(), file);
        }

        file.end_scope();
    }
}

pub(crate) fn write_net_classes(p: &mut WriteScopeParameter) {
    let board = p.board;

    for (class_id, net_class) in board.rules.net_classes.iter() {
        write_net_class(class_id, net_class, p);
    }
}

fn write_net_class(class_id: usize, net_class: &BoardNetClass, p: &mut WriteScopeParameter) {
    const NETS_PER_ROW: usize = 8;

    let board = p.board;
    let rules = &board.rules;

    p.file.start_scope();
    p.file.write("class ");
    p.write_identifier(net_class.name());

    let class_nets = (1..=rules.nets.max_net_number())
        .filter_map(|n| rules.nets.get(n))
        .filter(|n| n.net_class() == class_id);

    for (net_counter, net) in class_nets.enumerate() {
        if net_counter % NETS_PER_ROW == 0 {
            p.file.new_line();
        } else {
            p.file.write(" ");
        }

        p.write_identifier(&net.name);
    }

    let trace_clearance_class = usize::try_from(net_class.trace_clearance_class())
        .ok()
        .and_then(|i| rules.clearance_matrix.name(i))
        .unwrap_or_default();

    rule::write_item_clearance_class(trace_clearance_class, &mut p.file, &p.identifier);

    if let Some(via_rule) = net_class.via_rule() {
        p.file.new_line();
        p.file.write("(via_rule ");
        p.write_identifier(&rules.via_rules.get(via_rule).name);
        p.file.write(")");
    }

    rule::write_scope(net_class, p);
    write_circuit(net_class, p);

    if !net_class.pull_tight() {
        p.file.new_line();
        p.file.write("(pull_tight off)");
    }

    if net_class.is_shove_fixed() {
        p.file.new_line();
        p.file.write("(shove_fixed on)");
    }

    p.file.end_scope();
}

fn write_circuit(net_class: &BoardNetClass, p: &mut WriteScopeParameter) {
    let board = p.board;
    let min_trace_length = net_class.minimum_trace_length();
    let max_trace_length = net_class.maximum_trace_length();

    p.file.start_scope();
    p.file.write("circuit ");
    p.file.new_line();
    p.file.write("(use_layer");

    for layer in 0..net_class.layer_count() as i32 {
        if net_class.is_active_routing_layer(layer) {
            p.file.write(" ");
            p.file
                .write(&board.layer_structure.layers[layer as usize].name);
        }
    }

    p.file.write(")");

    if min_trace_length > 0.0 || max_trace_length > 0.0 {
        net::write_length(p, min_trace_length, max_trace_length);
    }

    if net_class.has_meander_constraint() {
        net::write_meander_properties(&net_class.meander_constraint(), p);
    }

    p.file.end_scope();
}
