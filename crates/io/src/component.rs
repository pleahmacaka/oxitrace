// ported from: io/specctra/parser/Component.java

use crate::DsnError;
use crate::component_placement::{
    ClearanceInfos, ComponentLocation, ComponentPlacement, ItemClearanceInfo,
};
use crate::dsn_file::read_string_scope;
use crate::keyword::Keyword;
use crate::lexer::{LexState, Lexer, Token};
use crate::read_scope_parameter::ReadScopeParameter;
use crate::scope_keyword::skip_scope;

pub fn read_scope(p: &mut ReadScopeParameter) -> Result<bool, DsnError> {
    let Some(placement) = read_component_scope(&mut p.lexer)? else {
        return Ok(false);
    };
    p.placement_list.push(placement);

    Ok(true)
}

fn read_component_scope(lexer: &mut Lexer) -> Result<Option<ComponentPlacement>, DsnError> {
    let Token::Str(lib_name) = lexer.next_token()? else {
        return Ok(None);
    };
    let mut placement = ComponentPlacement {
        lib_name,
        locations: Vec::new(),
    };
    let mut prev_token = Token::Eof;
    let mut next_token = lexer.next_token()?;

    while !next_token.is(Keyword::ClosedBracket) && next_token != Token::Eof {
        if prev_token.is(Keyword::OpenBracket) && next_token.is(Keyword::Place) {
            let Some(location) = read_place_scope(lexer)? else {
                return Ok(None);
            };
            placement.locations.push(location);
        }

        prev_token = next_token;
        next_token = lexer.next_token()?;
    }

    Ok(Some(placement))
}

fn read_place_scope(lexer: &mut Lexer) -> Result<Option<ComponentLocation>, DsnError> {
    let mut pin_infos = ClearanceInfos::new();
    let mut keepout_infos = ClearanceInfos::new();
    let mut via_keepout_infos = ClearanceInfos::new();
    let mut place_keepout_infos = ClearanceInfos::new();
    let name = lexer.next_string_ignoring_newline();
    let mut location = [0.0; 2];

    for coordinate in &mut location {
        let next_token = lexer.next_token()?;

        if let Some(value) = next_token.number() {
            *coordinate = value;
        } else if next_token.is(Keyword::ClosedBracket) {
            return Ok(Some(ComponentLocation {
                name,
                coor: None,
                is_front: true,
                rotation: 0.0,
                position_fixed: false,
                pin_infos,
                keepout_infos,
                via_keepout_infos,
                place_keepout_infos,
                part_number: None,
            }));
        } else {
            return Ok(None);
        }
    }

    let is_front = !lexer.next_token()?.is(Keyword::Back);
    let Some(rotation) = lexer.next_token()?.number() else {
        return Ok(None);
    };
    let mut position_fixed = false;
    let mut part_number = None;
    let mut next_token = lexer.next_token()?;

    while next_token.is(Keyword::OpenBracket) {
        next_token = lexer.next_token()?;
        let target = match &next_token {
            Token::Keyword(Keyword::LockType) => {
                position_fixed = read_lock_type(lexer)?;
                None
            }
            Token::Keyword(Keyword::Pin) => Some(&mut pin_infos),
            Token::Keyword(Keyword::Keepout) => Some(&mut keepout_infos),
            Token::Keyword(Keyword::ViaKeepout) => Some(&mut via_keepout_infos),
            Token::Keyword(Keyword::PlaceKeepout) => Some(&mut place_keepout_infos),
            Token::Keyword(Keyword::Pn) => {
                part_number = Some(read_string_scope(lexer)?);
                None
            }
            Token::Str(s) if s.eq_ignore_ascii_case("PN") => {
                part_number = Some(read_string_scope(lexer)?);
                None
            }
            _ => {
                skip_scope(lexer);
                None
            }
        };

        if let Some(infos) = target {
            let Some(info) = read_item_clearance_info(lexer)? else {
                return Ok(None);
            };
            infos.insert(info.name.clone(), info);
        }

        next_token = lexer.next_token()?;
    }

    if !next_token.is(Keyword::ClosedBracket) {
        return Ok(None);
    }

    Ok(Some(ComponentLocation {
        name,
        coor: Some(location),
        is_front,
        rotation,
        position_fixed,
        pin_infos,
        keepout_infos,
        via_keepout_infos,
        place_keepout_infos,
        part_number,
    }))
}

fn read_item_clearance_info(lexer: &mut Lexer) -> Result<Option<ItemClearanceInfo>, DsnError> {
    lexer.yybegin(LexState::Name);

    let Token::Str(name) = lexer.next_token()? else {
        return Ok(None);
    };
    let mut clearance_class = None;
    let mut next_token = lexer.next_token()?;

    while next_token.is(Keyword::OpenBracket) {
        next_token = lexer.next_token()?;
        let is_clearance_class = match &next_token {
            Token::Keyword(Keyword::ClearanceClass) => true,
            Token::Str(s) => {
                s.eq_ignore_ascii_case("clearance_class")
                    || s.eq_ignore_ascii_case("clearanceClass")
            }
            _ => false,
        };

        if is_clearance_class {
            clearance_class = Some(read_string_scope(lexer)?);
        } else {
            skip_scope(lexer);
        }

        next_token = lexer.next_token()?;
    }

    if !next_token.is(Keyword::ClosedBracket) {
        return Ok(None);
    }

    Ok(clearance_class.map(|clearance_class| ItemClearanceInfo {
        name,
        clearance_class,
    }))
}

fn read_lock_type(lexer: &mut Lexer) -> Result<bool, DsnError> {
    let mut result = false;

    loop {
        let next_token = lexer.next_token()?;

        if next_token == Token::Eof || next_token.is(Keyword::ClosedBracket) {
            break;
        }

        if next_token.is(Keyword::Position) {
            result = true;
        }
    }

    Ok(result)
}
