// ported from: io/specctra/parser/Plane.java

use oxitrace_board::items::{Item, ItemKind};

use crate::DsnError;
use crate::lexer::Token;
use crate::read_scope_parameter::{PlaneInfo, ReadScopeParameter};
use crate::shape::Shape;
use crate::write_scope_parameter::WriteScopeParameter;

pub(crate) fn write_scope(p: &mut WriteScopeParameter, item: &Item) {
    let ItemKind::ConductionArea(conduction) = &item.kind else {
        return;
    };

    if item.net_count() != 1 {
        return;
    }

    let board = p.board;
    let Some(net) = board.rules.nets.get(item.net_numbers[0]) else {
        return;
    };
    let layer = p.dsn_layer(conduction.area.layer);

    p.file.start_scope();
    p.file.write("plane ");
    p.write_identifier(&net.name);

    if let Some(area) = conduction.area.area(item, board) {
        p.write_area(area, layer);
    }

    p.file.end_scope();
}

pub fn read_scope(p: &mut ReadScopeParameter) -> Result<bool, DsnError> {
    let skip_window_scopes = p
        .parser
        .host_cad
        .as_deref()
        .is_some_and(|h| h.eq_ignore_ascii_case("allegro"));

    let Token::Str(net_name) = p.lexer.next_token()? else {
        return Ok(false);
    };
    p.lexer.set_scope_identifier(&net_name);

    let area =
        Shape::read_area_scope(&mut p.lexer, p.layer_structure.as_ref(), skip_window_scopes)?;

    if let Some(area) = area {
        p.plane_list.push(PlaneInfo { area, net_name });
    }

    Ok(true)
}
