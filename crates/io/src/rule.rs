// ported from: io/specctra/parser/Rule.java

use oxitrace_board::rules::{
    BoardRules, MeanderPatternType, NetClass as BoardNetClass, NetMeanderConstraint,
};

use crate::DsnError;
use crate::circuit::{MeanderDescriptorBuilder, read_length_scope};
use crate::coordinate_transform::CoordinateTransform;
use crate::dsn_file::CLASS_CLEARANCE_SEPARATOR;
use crate::identifier_type::IdentifierType;
use crate::indent_file_writer::IndentFileWriter;
use crate::java_double;
use crate::keyword::Keyword;
use crate::lexer::{LexState, Lexer, Token};
use crate::scope_keyword::skip_scope;
use crate::write_scope_parameter::WriteScopeParameter;

#[derive(Clone, Debug)]
pub struct MeanderRule {
    pub descriptor: MeanderDescriptorBuilder,
}

impl MeanderRule {
    pub fn apply_to(
        &self,
        existing: Option<NetMeanderConstraint>,
        transform: &CoordinateTransform,
    ) -> NetMeanderConstraint {
        let base = existing.unwrap_or_else(|| {
            NetMeanderConstraint::create_default_preset(
                self.descriptor
                    .pattern_type
                    .unwrap_or(MeanderPatternType::SingleTrack),
                1.0,
            )
        });

        self.descriptor.constraint_from(transform, &base)
    }
}

#[derive(Clone, Debug)]
pub enum Rule {
    Width(f64),
    Clearance {
        value: f64,
        class_pairs: Vec<String>,
    },
    Length {
        max_length: f64,
        min_length: f64,
    },
    Meander(MeanderRule),
}

#[derive(Clone, Debug)]
pub struct LayerRule {
    pub layer_names: Vec<String>,
    pub rules: Vec<Rule>,
}

pub fn read_scope(lexer: &mut Lexer) -> Result<Vec<Rule>, DsnError> {
    let mut result = Vec::new();
    let mut current_token = Token::Eof;
    let mut meander = MeanderDescriptorBuilder::default();

    loop {
        let prev_token = current_token;
        current_token = lexer.next_token()?;

        match &current_token {
            Token::Eof => return Ok(Vec::new()),
            Token::Keyword(Keyword::ClosedBracket) => break,
            _ => {}
        }

        if !prev_token.is(Keyword::OpenBracket) {
            continue;
        }

        let current_rule = if meander.read_descriptor(&current_token, lexer)? {
            None
        } else if current_token.is(Keyword::Width) {
            read_width_rule(lexer)?
        } else if current_token.is(Keyword::Clearance) {
            read_clearance_rule(lexer)?
        } else if current_token.is(Keyword::Length) {
            read_length_scope(lexer)?.map(|(max_length, min_length)| Rule::Length {
                max_length,
                min_length,
            })
        } else {
            skip_scope(lexer);
            None
        };

        result.extend(current_rule);
    }

    if meander.has_attributes() {
        result.push(Rule::Meander(meander.to_meander_rule()));
    }

    Ok(result)
}

pub fn read_layer_rule_scope(lexer: &mut Lexer) -> Result<Option<LayerRule>, DsnError> {
    let mut layer_names = Vec::new();
    let mut rules = Vec::new();

    loop {
        lexer.yybegin(LexState::LayerName);

        match lexer.next_token()? {
            Token::Keyword(Keyword::OpenBracket) => break,
            Token::Str(name) => layer_names.push(name),
            _ => return Ok(None),
        }
    }

    loop {
        let next_token = lexer.next_token()?;

        if next_token.is(Keyword::ClosedBracket) {
            break;
        }

        if !next_token.is(Keyword::Rule) {
            return Ok(None);
        }

        rules.extend(read_scope(lexer)?);
    }

    Ok(Some(LayerRule { layer_names, rules }))
}

fn read_width_rule(lexer: &mut Lexer) -> Result<Option<Rule>, DsnError> {
    let value = lexer.next_double();

    if !lexer.next_closing_bracket()? {
        return Ok(None);
    }

    Ok(value.map(Rule::Width))
}

fn read_clearance_rule(lexer: &mut Lexer) -> Result<Option<Rule>, DsnError> {
    let Some(value) = lexer.next_double() else {
        return Ok(None);
    };
    let mut class_pairs = Vec::new();
    let next_token = lexer.next_token()?;

    if !next_token.is(Keyword::ClosedBracket) {
        if !next_token.is(Keyword::OpenBracket) {
            return Ok(None);
        }

        if !lexer.next_token()?.is(Keyword::Type) {
            return Ok(None);
        }

        class_pairs.extend(lexer.next_string_list_with(CLASS_CLEARANCE_SEPARATOR));

        if !lexer.next_closing_bracket()? || !lexer.next_closing_bracket()? {
            return Ok(None);
        }
    }

    Ok(Some(Rule::Clearance { value, class_pairs }))
}

pub(crate) fn default_net_class(rules: &BoardRules) -> &BoardNetClass {
    rules.net_classes.get(rules.net_classes.id_at(0))
}

pub(crate) fn write_scope(net_class: &BoardNetClass, p: &mut WriteScopeParameter) {
    p.file.start_scope();
    p.file.write("rule");

    let default_trace_half_width = net_class.trace_half_width(0);
    let trace_width = 2.0
        * p.coordinate_transform
            .board_to_dsn(default_trace_half_width.into());

    p.file.new_line();
    p.file.write("(width ");
    p.file.write(&java_double::to_string(trace_width));
    p.file.write(")");
    p.file.end_scope();

    for i in 1..p.board.layer_count() {
        if net_class.trace_half_width(i) != default_trace_half_width {
            write_layer_rule(net_class, i, p);
        }
    }
}

fn write_layer_rule(net_class: &BoardNetClass, layer_index: i32, p: &mut WriteScopeParameter) {
    p.file.start_scope();
    p.file.write("layer_rule ");
    p.file
        .write(&p.board.layer_structure.layers[layer_index as usize].name);
    p.file.start_scope();
    p.file.write("rule ");

    let trace_half_width = net_class.trace_half_width(layer_index);
    let trace_width = 2.0 * p.coordinate_transform.board_to_dsn(trace_half_width.into());

    p.file.new_line();
    p.file.write("(width ");
    p.file.write(&java_double::to_string(trace_width));
    p.file.write(") ");
    p.file.end_scope();
    p.file.end_scope();
}

pub(crate) fn write_default_rule(p: &mut WriteScopeParameter, layer: i32) {
    let rules = &p.board.rules;

    p.file.start_scope();
    p.file.write("rule");

    let trace_half_width = default_net_class(rules).trace_half_width(0);
    let trace_width = 2.0 * p.coordinate_transform.board_to_dsn(trace_half_width.into());

    p.file.new_line();
    p.file.write("(width ");
    p.file.write(&java_double::to_string(trace_width));
    p.file.write(")");

    let default_class = BoardRules::default_clearance_class();
    let default_board_clearance =
        rules
            .clearance_matrix
            .value(default_class, default_class, layer, false);
    let default_clearance = p
        .coordinate_transform
        .board_to_dsn(default_board_clearance.into());

    p.file.new_line();
    p.file.write("(clearance ");
    p.file.write(&java_double::to_string(default_clearance));
    p.file.write(")");

    let smd_to_turn_dist = p
        .coordinate_transform
        .board_to_dsn(rules.pin_edge_to_turn_dist());

    p.file.new_line();
    p.file.write("(clearance ");
    p.file.write(&java_double::to_string(smd_to_turn_dist));
    p.file.write(" (type smd_to_turn_gap))");

    write_named_clearance_rules(p, layer);
    p.file.end_scope();
}

fn write_named_clearance_rules(p: &mut WriteScopeParameter, layer: i32) {
    let matrix = &p.board.rules.clearance_matrix;

    for i in 1..matrix.class_count() {
        let name = matrix.name(i).unwrap_or_default();

        if name == "default" {
            continue;
        }

        let class = i as i32;
        let clearance = p
            .coordinate_transform
            .board_to_dsn(matrix.value(class, class, layer, false).into());

        p.file.new_line();
        p.file.write("(clearance ");
        p.file.write(&java_double::to_string(clearance));
        p.file.write(" (type ");
        p.identifier.write(name, &mut p.file);
        p.file.write("))");
    }
}

pub(crate) fn write_item_clearance_class(
    name: &str,
    file: &mut IndentFileWriter,
    identifier: &IdentifierType,
) {
    file.new_line();
    file.write("(clearance_class ");
    identifier.write(name, file);
    file.write(")");
}
