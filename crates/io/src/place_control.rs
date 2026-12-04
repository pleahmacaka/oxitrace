// ported from: io/specctra/parser/PlaceControl.java

use crate::DsnError;
use crate::keyword::Keyword;
use crate::lexer::{Lexer, Token};
use crate::read_scope_parameter::ReadScopeParameter;

pub fn read_flip_style_rotate_first(lexer: &mut Lexer) -> Result<bool, DsnError> {
    let result = lexer.next_token()?.is(Keyword::RotateFirst);

    if !lexer.next_token()?.is(Keyword::ClosedBracket) {
        return Ok(false);
    }

    Ok(result)
}

pub fn read_scope(p: &mut ReadScopeParameter) -> Result<bool, DsnError> {
    let mut flip_style_rotate_first = false;
    let mut next_token = Token::Eof;

    loop {
        let prev_token = next_token;
        next_token = p.lexer.next_token()?;

        match &next_token {
            Token::Eof => return Ok(false),
            Token::Keyword(Keyword::ClosedBracket) => break,
            _ => {}
        }

        if prev_token.is(Keyword::OpenBracket) && next_token.is(Keyword::FlipStyle) {
            flip_style_rotate_first = read_flip_style_rotate_first(&mut p.lexer)?;
        }
    }

    if flip_style_rotate_first && let Some(board) = p.board.as_mut() {
        board.components.set_flip_style_rotate_first(true);
    }

    Ok(true)
}
