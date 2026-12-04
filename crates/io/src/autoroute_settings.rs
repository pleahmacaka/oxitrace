// ported from: io/specctra/parser/AutorouteSettings.java

use crate::DsnError;
use crate::dsn_file::{read_float_scope, read_integer_scope, read_on_off_scope};
use crate::keyword::Keyword;
use crate::lexer::{LexState, Lexer, Token};
use crate::scope_keyword::skip_scope;
use crate::shape::LayerStructure;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LayerSettings {
    pub active: Option<bool>,
    pub preferred_direction_is_horizontal: Option<bool>,
    pub preferred_direction_trace_costs: Option<f64>,
    pub against_preferred_direction_trace_costs: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AutorouteSettings {
    pub run_router: bool,
    pub run_optimizer: bool,
    pub vias_allowed: Option<bool>,
    pub via_costs: Option<i32>,
    pub plane_via_costs: Option<i32>,
    pub start_ripup_costs: Option<i32>,
    pub layers: Vec<LayerSettings>,
}

pub fn read_scope(
    lexer: &mut Lexer,
    layer_structure: &LayerStructure,
) -> Result<Option<AutorouteSettings>, DsnError> {
    let mut result = AutorouteSettings {
        run_router: true,
        run_optimizer: true,
        vias_allowed: None,
        via_costs: None,
        plane_via_costs: None,
        start_ripup_costs: None,
        layers: vec![LayerSettings::default(); layer_structure.layers.len()],
    };
    let mut with_autoroute = true;
    let mut with_postroute = true;
    let mut next_token = Token::Eof;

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

        match next_token {
            Token::Keyword(Keyword::Fanout) => {
                read_on_off_scope(lexer)?;
            }
            Token::Keyword(Keyword::Autoroute) => with_autoroute = read_on_off_scope(lexer)?,
            Token::Keyword(Keyword::Postroute) => with_postroute = read_on_off_scope(lexer)?,
            Token::Keyword(Keyword::Vias) => result.vias_allowed = Some(read_on_off_scope(lexer)?),
            Token::Keyword(Keyword::ViaCosts) => {
                result.via_costs = Some(read_integer_scope(lexer)?);
            }
            Token::Keyword(Keyword::PlaneViaCosts) => {
                result.plane_via_costs = Some(read_integer_scope(lexer)?);
            }
            Token::Keyword(Keyword::StartRipupCosts) => {
                result.start_ripup_costs = Some(read_integer_scope(lexer)?);
            }
            Token::Keyword(Keyword::LayerRule) => {
                if !read_layer_rule(lexer, layer_structure, &mut result)? {
                    return Ok(None);
                }
            }
            _ => {
                skip_scope(lexer);
            }
        }
    }

    result.run_router = with_autoroute;
    result.run_optimizer = with_postroute;

    Ok(Some(result))
}

fn read_layer_rule(
    lexer: &mut Lexer,
    layer_structure: &LayerStructure,
    settings: &mut AutorouteSettings,
) -> Result<bool, DsnError> {
    lexer.yybegin(LexState::Name);

    let mut next_token = lexer.next_token()?;
    let Token::Str(layer_name) = &next_token else {
        return Ok(false);
    };
    let Ok(layer_index) = usize::try_from(layer_structure.get_no(layer_name)) else {
        return Ok(false);
    };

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

        let layer = &mut settings.layers[layer_index];

        match next_token {
            Token::Keyword(Keyword::Active) => layer.active = Some(read_on_off_scope(lexer)?),
            Token::Keyword(Keyword::PreferredDirection) => {
                let horizontal = match lexer.next_token()? {
                    Token::Keyword(Keyword::Vertical) => false,
                    Token::Keyword(Keyword::Horizontal) => true,
                    _ => return Ok(false),
                };
                layer.preferred_direction_is_horizontal = Some(horizontal);

                if !lexer.next_token()?.is(Keyword::ClosedBracket) {
                    return Ok(false);
                }
            }
            Token::Keyword(Keyword::PreferredDirectionTraceCosts) => {
                layer.preferred_direction_trace_costs = Some(read_float_scope(lexer)?);
            }
            Token::Keyword(Keyword::AgainstPreferredDirectionTraceCosts) => {
                layer.against_preferred_direction_trace_costs = Some(read_float_scope(lexer)?);
            }
            _ => {
                skip_scope(lexer);
            }
        }
    }

    Ok(true)
}
