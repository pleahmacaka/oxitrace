// ported from: io/specctra/parser/Package.java

use oxitrace_board::library::{Keepout, Package as BoardPackage};

use crate::DsnError;
use crate::component;
use crate::java_double;
use crate::keyword::Keyword;
use crate::lexer::{LexState, Lexer, Token, parse_java_double};
use crate::scope_keyword::skip_scope;
use crate::shape::{Layer, LayerStructure, ReadAreaScopeResult, Shape};
use crate::write_scope_parameter::WriteScopeParameter;

pub struct PinInfo {
    pub padstack_name: String,
    pub pin_name: String,
    pub rel_coor: [f64; 2],
    pub rotation: f64,
}

pub struct Package {
    pub name: String,
    pub pin_info_arr: Vec<PinInfo>,
    pub outline: Vec<Shape>,
    pub keepouts: Vec<ReadAreaScopeResult>,
    pub via_keepouts: Vec<ReadAreaScopeResult>,
    pub place_keepouts: Vec<ReadAreaScopeResult>,
    pub is_front: bool,
}

pub fn read_scope(
    lexer: &mut Lexer,
    layer_structure: Option<&LayerStructure>,
) -> Result<Option<Package>, DsnError> {
    let mut is_front = true;
    let mut outline = Vec::new();
    let mut keepouts = Vec::new();
    let mut via_keepouts = Vec::new();
    let mut place_keepouts = Vec::new();
    let mut next_token = lexer.next_token()?;
    let Token::Str(package_name) = &next_token else {
        return Ok(None);
    };
    let package_name = package_name.clone();
    lexer.set_scope_identifier(&package_name);
    let mut pin_info_arr = Vec::new();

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

        match &next_token {
            Token::Keyword(Keyword::Pin) => {
                let Some(pin) = read_pin_info(lexer)? else {
                    return Ok(None);
                };
                pin_info_arr.push(pin);
            }
            Token::Keyword(Keyword::Side) => is_front = read_placement_side(lexer)?,
            Token::Keyword(Keyword::Outline) => {
                outline.extend(Shape::read_scope(lexer, layer_structure)?);
                next_token = lexer.next_token()?;

                if !next_token.is(Keyword::ClosedBracket) {
                    return Ok(None);
                }
            }
            Token::Keyword(Keyword::Keepout) => {
                keepouts.extend(Shape::read_area_scope(lexer, layer_structure, false)?);
            }
            Token::Keyword(Keyword::ViaKeepout) => {
                via_keepouts.extend(Shape::read_area_scope(lexer, layer_structure, false)?);
            }
            Token::Keyword(Keyword::PlaceKeepout) => {
                place_keepouts.extend(Shape::read_area_scope(lexer, layer_structure, false)?);
            }
            _ => {
                skip_scope(lexer);
            }
        }
    }

    Ok(Some(Package {
        name: package_name,
        pin_info_arr,
        outline,
        keepouts,
        via_keepouts,
        place_keepouts,
        is_front,
    }))
}

fn name_token(token: &Token) -> Option<String> {
    match token {
        Token::Str(s) => Some(s.clone()),
        Token::Int(i) => Some(i.to_string()),
        _ => None,
    }
}

fn read_pin_info(lexer: &mut Lexer) -> Result<Option<PinInfo>, DsnError> {
    lexer.yybegin(LexState::Name);

    let Some(padstack_name) = name_token(&lexer.next_token()?) else {
        return Ok(None);
    };
    let mut rotation = 0.0;
    lexer.yybegin(LexState::Name);
    let mut next_token = lexer.next_token()?;

    if next_token.is(Keyword::OpenBracket) {
        next_token = lexer.next_token()?;

        if next_token.is(Keyword::Rotate) {
            rotation = read_rotation(lexer)?;
        } else {
            skip_scope(lexer);
        }

        lexer.yybegin(LexState::Name);
        next_token = lexer.next_token()?;
    }

    let Some(pin_name) = name_token(&next_token) else {
        return Ok(None);
    };
    let mut pin_coor = [0.0; 2];

    for coor in &mut pin_coor {
        next_token = lexer.next_token()?;

        let Some(value) = next_token.number() else {
            return Ok(None);
        };
        *coor = value;
    }

    loop {
        let prev_token = next_token;
        next_token = lexer.next_token()?;

        match &next_token {
            Token::Eof => return Ok(None),
            Token::Keyword(Keyword::ClosedBracket) => break,
            _ => {}
        }

        if prev_token.is(Keyword::OpenBracket) {
            if next_token.is(Keyword::Rotate) {
                rotation = read_rotation(lexer)?;
            } else {
                skip_scope(lexer);
            }
        }
    }

    Ok(Some(PinInfo {
        padstack_name,
        pin_name,
        rel_coor: pin_coor,
        rotation,
    }))
}

fn read_rotation(lexer: &mut Lexer) -> Result<f64, DsnError> {
    let next_string = lexer.next_string();
    let result =
        parse_java_double(&next_string).ok_or(DsnError::NumberFormat(next_string.clone()))?;
    lexer.next_token()?;

    Ok(result)
}

fn read_placement_side(lexer: &mut Lexer) -> Result<bool, DsnError> {
    let result = !lexer.next_token()?.is(Keyword::Back);
    lexer.next_token()?;

    Ok(result)
}

pub(crate) fn write_scope(p: &mut WriteScopeParameter, package: &BoardPackage) {
    let board = p.board;

    p.file.start_scope();
    p.file.write("image ");
    p.write_identifier(&package.name);
    p.file.new_line();
    p.file.write(if package.is_front {
        "(side front)"
    } else {
        "(side back)"
    });

    for pin in (0..package.pin_count()).filter_map(|i| package.pin(i)) {
        let padstack_name = board
            .library
            .padstacks
            .as_ref()
            .and_then(|padstacks| padstacks.get(pin.padstack_id))
            .map_or("", |padstack| padstack.name.as_str());

        p.file.new_line();
        p.file.write("(pin ");
        p.write_identifier(padstack_name);
        p.file.write(" ");
        p.write_identifier(&pin.name);

        for value in p
            .coordinate_transform
            .board_to_dsn_rel_point(pin.exact_relative_location())
        {
            p.file.write(" ");
            p.file.write(&java_double::to_string(value));
        }

        if pin.rotation_in_degree != 0.0 {
            p.file.write("(rotate ");
            p.file
                .write(&java_double::to_string(pin.rotation_in_degree));
            p.file.write(")");
        }

        p.file.write(")");
    }

    for keepout in &package.keepouts {
        write_package_keepout(keepout, p, false);
    }

    for keepout in &package.via_keepouts {
        write_package_keepout(keepout, p, true);
    }

    for outline in package.outline.iter().flatten().flatten() {
        let dsn_outline = p
            .coordinate_transform
            .board_to_dsn_shape_rel(outline, Layer::signal());

        p.file.start_scope();
        p.file.write("outline");
        dsn_outline.write_scope(&mut p.file, &p.identifier);
        p.file.end_scope();
    }

    p.file.end_scope();
}

fn write_package_keepout(keepout: &Keepout, p: &mut WriteScopeParameter, is_via_keepout: bool) {
    let layer = if keepout.layer >= 0 {
        p.dsn_layer(keepout.layer)
    } else {
        Layer::signal()
    };

    p.file.start_scope();
    p.file.write(if is_via_keepout {
        "via_keepout"
    } else {
        "keepout"
    });

    if let Some(area) = &keepout.area {
        p.write_area(area, layer);
    }

    p.file.end_scope();
}

pub(crate) fn write_placement_scope(p: &mut WriteScopeParameter, package: &BoardPackage) {
    let board = p.board;
    let mut component_found = false;

    for component_id in 1..=board.components.count() as i32 {
        let component = board.components.get(component_id);

        if component.package() != Some(package.id) {
            continue;
        }

        let undeleted_item_found = board.items().any(|i| i.component_id == component.id);

        if !undeleted_item_found && component.is_placed() {
            continue;
        }

        if !component_found {
            p.file.start_scope();
            p.file.write("component ");
            p.write_identifier(&package.name);
            component_found = true;
        }

        component::write_scope(p, component);
    }

    if component_found {
        p.file.end_scope();
    }
}
