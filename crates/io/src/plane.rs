// ported from: io/specctra/parser/Plane.java

use crate::DsnError;
use crate::lexer::Token;
use crate::read_scope_parameter::{PlaneInfo, ReadScopeParameter};
use crate::shape::Shape;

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
