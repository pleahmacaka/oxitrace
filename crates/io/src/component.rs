// ported from: io/specctra/parser/Component.java

use oxitrace_board::items::ItemKind;
use oxitrace_board::library::Package as BoardPackage;
use oxitrace_board::structure::Component as BoardComponent;

use crate::DsnError;
use crate::component_placement::{
    ClearanceInfos, ComponentLocation, ComponentPlacement, ItemClearanceInfo,
};
use crate::dsn_file::read_string_scope;
use crate::java_double;
use crate::keyword::Keyword;
use crate::lexer::{LexState, Lexer, Token};
use crate::read_scope_parameter::ReadScopeParameter;
use crate::scope_keyword::skip_scope;
use crate::write_scope_parameter::WriteScopeParameter;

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

pub(crate) fn write_scope(p: &mut WriteScopeParameter, component: &BoardComponent) {
    let board = p.board;

    p.file.start_scope();
    p.file.write("place ");
    p.file.new_line();
    p.write_identifier(&component.name);

    if let Some(location) = component.exact_location() {
        for value in p.coordinate_transform.board_to_dsn_point(location) {
            p.file.write(" ");
            p.file.write(&java_double::to_string(value));
        }

        p.file.write(if component.placed_on_front() {
            " front "
        } else {
            " back "
        });
        p.file
            .write(&java_double::to_string(component.rotation_in_degree()));
    }

    if component.position_fixed {
        p.file.new_line();
        p.file.write(" (lock_type position)");
    }

    let package = component
        .package()
        .zip(board.library.packages.as_ref())
        .map(|(id, packages)| packages.get(id));

    if let Some(package) = package {
        for pin_index in 0..package.pin_count() {
            write_pin_info(p, component, package, pin_index);
        }

        write_keepout_infos(p, component, package);
    }

    p.file.end_scope();
}

fn write_pin_info(
    p: &mut WriteScopeParameter,
    component: &BoardComponent,
    package: &BoardPackage,
    pin_index: usize,
) {
    if !component.is_placed() {
        return;
    }

    let Some(package_pin) = package.pin(pin_index) else {
        return;
    };
    let board = p.board;
    let component_pin = board.items().find(|i| {
        i.component_id == component.id
            && matches!(&i.kind, ItemKind::Pin(pin) if pin.pin_index == pin_index)
    });
    let Some(component_pin) = component_pin else {
        return;
    };
    let Some(class_name) = board
        .rules
        .clearance_matrix
        .name(component_pin.clearance_class)
    else {
        return;
    };

    p.file.new_line();
    p.file.write("(pin ");
    p.write_identifier(&package_pin.name);
    p.file.write(" (clearance_class ");
    p.write_identifier(class_name);
    p.file.write("))");
}

fn write_keepout_infos(
    p: &mut WriteScopeParameter,
    component: &BoardComponent,
    package: &BoardPackage,
) {
    if !component.is_placed() {
        return;
    }

    let board = p.board;
    let keepout_groups = [
        (&package.keepouts, "(keepout "),
        (&package.via_keepouts, "(via_keepout "),
        (&package.place_keepouts, "(place_keepout "),
    ];

    for (keepouts, keepout_type) in keepout_groups {
        for keepout in keepouts {
            let obstacle = board.items().find(|i| {
                i.component_id == component.id
                    && i.obstacle_area()
                        .is_some_and(|a| a.name.as_deref() == Some(keepout.name.as_str()))
            });
            let Some(obstacle) = obstacle.filter(|o| o.clearance_class != 0) else {
                continue;
            };
            let Some(class_name) = board.rules.clearance_matrix.name(obstacle.clearance_class)
            else {
                return;
            };

            p.file.new_line();
            p.file.write(keepout_type);
            p.write_identifier(&keepout.name);
            p.file.write(" (clearance_class ");
            p.write_identifier(class_name);
            p.file.write("))");
        }
    }
}
