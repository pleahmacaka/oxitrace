// ported from: io/specctra/parser/PartLibrary.java

use std::collections::BTreeSet;

use crate::DsnError;
use crate::keyword::Keyword;
use crate::lexer::{LexState, Lexer, Token};
use crate::net::java_compare;
use crate::read_scope_parameter::ReadScopeParameter;
use crate::scope_keyword::skip_scope;
use crate::write_scope_parameter::WriteScopeParameter;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JavaString(pub String);

impl Ord for JavaString {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        java_compare(&self.0, &other.0)
    }
}

impl PartialOrd for JavaString {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Debug)]
pub struct LogicalPartMapping {
    pub name: String,
    pub components: BTreeSet<JavaString>,
}

#[derive(Clone, Debug)]
pub struct PartPin {
    pub pin_name: String,
    pub gate_name: String,
    pub gate_swap_code: i32,
    pub gate_pin_name: String,
    pub gate_pin_swap_code: i32,
}

#[derive(Clone, Debug)]
pub struct LogicalPart {
    pub name: String,
    pub part_pins: Vec<PartPin>,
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

        let is_logical_part = match &next_token {
            Token::Keyword(k) => *k == Keyword::LogicalPart || k.name() == "logicalPart",
            Token::Str(s) => s == "logicalPart",
            _ => false,
        };

        if next_token.is(Keyword::LogicalPartMapping) {
            let Some(mapping) = read_logical_part_mapping(&mut p.lexer)? else {
                return Ok(false);
            };
            p.logical_part_mappings.push(mapping);
        } else if is_logical_part {
            let Some(part) = read_logical_part(&mut p.lexer)? else {
                return Ok(false);
            };
            p.logical_parts.push(part);
        } else {
            skip_scope(&mut p.lexer);
        }
    }

    Ok(true)
}

fn read_logical_part_mapping(lexer: &mut Lexer) -> Result<Option<LogicalPartMapping>, DsnError> {
    let Token::Str(name) = lexer.next_token()? else {
        return Ok(None);
    };

    if !lexer.next_token()?.is(Keyword::OpenBracket)
        || !lexer.next_token()?.is(Keyword::ComponentScope)
    {
        return Ok(None);
    }

    let mut components = BTreeSet::new();

    loop {
        lexer.yybegin(LexState::Name);

        match lexer.next_token()? {
            Token::Keyword(Keyword::ClosedBracket) => break,
            Token::Str(component) => {
                components.insert(JavaString(component));
            }
            _ => return Ok(None),
        }
    }

    if !lexer.next_token()?.is(Keyword::ClosedBracket) {
        return Ok(None);
    }

    Ok(Some(LogicalPartMapping { name, components }))
}

fn read_logical_part(lexer: &mut Lexer) -> Result<Option<LogicalPart>, DsnError> {
    let mut part_pins = Vec::new();
    let mut next_token = lexer.next_token()?;
    let Token::Str(name) = &next_token else {
        return Ok(None);
    };
    let name = name.clone();
    lexer.set_scope_identifier(&name);

    loop {
        let prev_token = next_token;
        next_token = lexer.next_token()?;

        match &next_token {
            Token::Eof => return Ok(None),
            Token::Keyword(Keyword::ClosedBracket) => break,
            _ => {}
        }

        if !prev_token.is(Keyword::OpenBracket) {
            continue;
        }

        if next_token.is(Keyword::Pin) {
            let Some(pin) = read_part_pin(lexer)? else {
                return Ok(None);
            };
            part_pins.push(pin);
        } else {
            skip_scope(lexer);
        }
    }

    Ok(Some(LogicalPart { name, part_pins }))
}

fn read_name(lexer: &mut Lexer) -> Result<Option<String>, DsnError> {
    lexer.yybegin(LexState::Name);

    let Token::Str(name) = lexer.next_token()? else {
        return Ok(None);
    };
    lexer.set_scope_identifier(&name);

    Ok(Some(name))
}

fn read_part_pin(lexer: &mut Lexer) -> Result<Option<PartPin>, DsnError> {
    let Some(pin_name) = read_name(lexer)? else {
        return Ok(None);
    };

    if !matches!(lexer.next_token()?, Token::Int(_)) {
        return Ok(None);
    }

    let Some(gate_name) = read_name(lexer)? else {
        return Ok(None);
    };
    let Token::Int(gate_swap_code) = lexer.next_token()? else {
        return Ok(None);
    };
    let Some(gate_pin_name) = read_name(lexer)? else {
        return Ok(None);
    };
    let Token::Int(gate_pin_swap_code) = lexer.next_token()? else {
        return Ok(None);
    };

    loop {
        let next_token = lexer.next_token()?;

        if next_token.is(Keyword::ClosedBracket) || next_token == Token::Eof {
            break;
        }
    }

    Ok(Some(PartPin {
        pin_name,
        gate_name,
        gate_swap_code,
        gate_pin_name,
        gate_pin_swap_code,
    }))
}

pub(crate) fn write_scope(p: &mut WriteScopeParameter) {
    let board = p.board;
    let logical_parts = &board.library.logical_parts;

    if logical_parts.count() == 0 {
        return;
    }

    let parts: Vec<_> = (1..=logical_parts.count() as i32)
        .filter_map(|id| logical_parts.get(id))
        .collect();

    p.file.start_scope();
    p.file.write("part_library");

    for part in &parts {
        p.file.start_scope();
        p.file.write("logical_part_mapping ");
        p.write_identifier(&part.name);
        p.file.new_line();
        p.file.write("(comp");

        for component in board.components.all() {
            if component.logical_part() == Some(part.id) {
                p.file.write(" ");
                p.file.write(&component.name);
            }
        }

        p.file.write(")");
        p.file.end_scope();
    }

    for part in &parts {
        p.file.start_scope();
        p.file.write("logical_part ");
        p.write_identifier(&part.name);
        p.file.new_line();

        for pin in (0..part.pin_count()).filter_map(|i| part.pin(i)) {
            p.file.new_line();
            p.file.write("(pin ");
            p.write_identifier(&pin.pin_name);
            p.file.write(" 0 ");
            p.write_identifier(&pin.gate_name);
            p.file.write(&format!(" {} ", pin.gate_swap_code));
            p.write_identifier(&pin.gate_pin_name);
            p.file.write(&format!(" {})", pin.gate_pin_swap_code));
        }

        p.file.end_scope();
    }

    p.file.end_scope();
}
