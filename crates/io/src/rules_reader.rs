// ported from: io/specctra/RulesReader.java

use std::sync::Arc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_geometry::java::round_i32;

use crate::autoroute_settings::{self, AutorouteSettings};
use crate::coordinate_transform::CoordinateTransform;
use crate::keyword::Keyword;
use crate::lexer::{LexState, Lexer, Token};
use crate::rule::{self, Rule};
use crate::scope_keyword::skip_scope;
use crate::shape::{Layer, LayerStructure};
use crate::{DsnError, ParserInfo, library, net_class, network, structure};

pub fn read_rules(bytes: &[u8], board: &mut BasicBoard, parser: &ParserInfo) -> Result<(), String> {
    let result = apply_rules_file(bytes, board, parser);
    board.update_outline_slices();

    match result {
        Ok(true) => Ok(()),
        Ok(false) => Err("rules file is not a valid Specctra rules file".to_string()),
        Err(e) => Err(e.to_string()),
    }
}

fn read_header(lexer: &mut Lexer) -> Result<Option<String>, DsnError> {
    if !lexer.next_token()?.is(Keyword::OpenBracket)
        || !lexer.next_token()?.is(Keyword::Rules)
        || !lexer.next_token()?.is(Keyword::PcbScope)
    {
        return Ok(None);
    }

    lexer.yybegin(LexState::Name);

    Ok(Some(match lexer.next_token()? {
        Token::Str(s) => s,
        _ => String::new(),
    }))
}

fn apply_rules_file(
    bytes: &[u8],
    board: &mut BasicBoard,
    parser: &ParserInfo,
) -> Result<bool, DsnError> {
    let mut lexer = Lexer::from_bytes(bytes);

    if read_header(&mut lexer)?.is_none() {
        return Ok(false);
    }

    let layer_structure = LayerStructure::new(
        board
            .layer_structure
            .layers
            .iter()
            .enumerate()
            .map(|(i, l)| Arc::new(Layer::new(&l.name, i as i32, l.is_signal)))
            .collect(),
    );
    let transform = CoordinateTransform::new(
        board.communication.dsn_scale_factor.unwrap_or(1.0),
        0.0,
        0.0,
    );
    let string_quote = parser.string_quote.clone();
    let mut next_token = Token::Eof;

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
            Token::Keyword(Keyword::Rule) => {
                let rules = rule::read_scope(&mut lexer)?;
                apply_rules(&rules, board, None, &transform, &string_quote);
            }
            Token::Keyword(Keyword::Layer) => {
                apply_layer_rules(&mut lexer, board, &transform, &string_quote)?;
            }
            Token::Keyword(Keyword::Padstack) => {
                if let Some(padstacks) = Arc::make_mut(&mut board.library).padstacks.as_mut() {
                    library::read_padstack_scope(
                        &mut lexer,
                        &layer_structure,
                        &transform,
                        padstacks,
                        None,
                    )?;
                }
            }
            Token::Keyword(Keyword::Via) => {
                if let Some(via_info) = network::read_via_info(&mut lexer, board)? {
                    if let Some(existing) = board.rules.via_infos.find(via_info.name()) {
                        board.rules.via_infos.remove(existing);
                    }

                    board.rules.via_infos.push(via_info);
                }
            }
            Token::Keyword(Keyword::ViaRule) => {
                if let Some(via_rule) = network::read_via_rule(&mut lexer)? {
                    network::add_via_rule(&via_rule, &mut board.rules);
                }
            }
            Token::Keyword(Keyword::Class) => {
                if let Some(class) = net_class::read_scope(&mut lexer)? {
                    network::insert_net_class(&class, &layer_structure, board, &transform, false);
                }
            }
            Token::Keyword(Keyword::SnapAngle) => {
                if let Some(snap_angle) = structure::read_snap_angle(&mut lexer)? {
                    board.rules.set_trace_angle_restriction(snap_angle);
                }
            }
            _ => {
                skip_scope(&mut lexer);
            }
        }
    }

    Ok(true)
}

fn apply_rules(
    rules: &[Rule],
    board: &mut BasicBoard,
    layer_name: Option<&str>,
    transform: &CoordinateTransform,
    string_quote: &str,
) {
    let layer = layer_name
        .and_then(|name| board.layer_structure.get_no(name))
        .map_or(-1, |l| l as i32);

    for rule in rules {
        match rule {
            Rule::Width(width) => {
                let half_width = round_i32(transform.dsn_to_board(*width) / 2.0);

                if layer < 0 {
                    board.rules.set_default_trace_half_widths(half_width);
                } else {
                    board
                        .rules
                        .set_default_trace_half_width(layer as usize, half_width);
                }
            }
            Rule::Clearance { value, class_pairs } => {
                structure::set_clearance_rule(
                    *value,
                    class_pairs,
                    layer,
                    transform,
                    &mut board.rules,
                    string_quote,
                );
            }
            _ => {}
        }
    }
}

fn apply_layer_rules(
    lexer: &mut Lexer,
    board: &mut BasicBoard,
    transform: &CoordinateTransform,
    string_quote: &str,
) -> Result<(), DsnError> {
    let Token::Str(layer_name) = lexer.next_token()? else {
        return Ok(());
    };
    let mut next_token = lexer.next_token()?;

    while !next_token.is(Keyword::ClosedBracket) {
        if !next_token.is(Keyword::OpenBracket) {
            return Ok(());
        }

        if lexer.next_token()?.is(Keyword::Rule) {
            let rules = rule::read_scope(lexer)?;
            apply_rules(&rules, board, Some(&layer_name), transform, string_quote);
        } else {
            skip_scope(lexer);
        }

        next_token = lexer.next_token()?;
    }

    Ok(())
}

pub fn read_rules_router_settings(bytes: &[u8]) -> Option<AutorouteSettings> {
    if bytes.is_empty() {
        return None;
    }

    let layer_structure = discover_layer_structure(bytes);
    let mut lexer = Lexer::from_bytes(bytes);
    read_header(&mut lexer).ok().flatten()?;
    let mut next_token = Token::Eof;

    loop {
        let prev_token = next_token;
        next_token = lexer.next_token().ok()?;

        if matches!(
            next_token,
            Token::Eof | Token::Keyword(Keyword::ClosedBracket)
        ) {
            return None;
        }

        if prev_token.is(Keyword::OpenBracket) {
            if next_token.is(Keyword::AutorouteSettings) {
                return autoroute_settings::read_scope(&mut lexer, &layer_structure)
                    .ok()
                    .flatten();
            }

            skip_scope(&mut lexer);
        }
    }
}

fn discover_layer_structure(bytes: &[u8]) -> LayerStructure {
    let mut names: Vec<String> = Vec::new();
    let mut lexer = Lexer::from_bytes(bytes);
    let mut token = Token::Eof;

    loop {
        let prev = token;
        let Ok(next) = lexer.next_token() else {
            break;
        };
        token = next;

        if matches!(token, Token::Eof) {
            break;
        }

        if prev.is(Keyword::OpenBracket)
            && (token.is(Keyword::LayerRule) || token.is(Keyword::Layer))
        {
            lexer.yybegin(LexState::Name);

            if let Ok(Token::Str(name)) = lexer.next_token()
                && !name.trim().is_empty()
                && !names.contains(&name)
            {
                names.push(name);
            }
        }
    }

    if names.is_empty() {
        names = vec!["F.Cu".to_string(), "B.Cu".to_string()];
    }

    LayerStructure::new(
        names
            .iter()
            .enumerate()
            .map(|(i, name)| Arc::new(Layer::new(name, i as i32, true)))
            .collect(),
    )
}
