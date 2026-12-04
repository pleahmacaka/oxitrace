// ported from: io/specctra/parser/DsnFile.java

use crate::DsnError;
use crate::keyword::Keyword;
use crate::lexer::{Lexer, Token};
use crate::scope_keyword::skip_scope;

pub const CLASS_CLEARANCE_SEPARATOR: char = '-';

pub fn read_on_off_scope(lexer: &mut Lexer) -> Result<bool, DsnError> {
    let result = lexer.next_token()?.is(Keyword::On);
    skip_scope(lexer);

    Ok(result)
}

pub fn read_integer_scope(lexer: &mut Lexer) -> Result<i32, DsnError> {
    let Token::Int(value) = lexer.next_token()? else {
        return Ok(0);
    };

    if !lexer.next_token()?.is(Keyword::ClosedBracket) {
        return Ok(0);
    }

    Ok(value)
}

pub fn read_float_scope(lexer: &mut Lexer) -> Result<f64, DsnError> {
    let Some(value) = lexer.next_token()?.number() else {
        return Ok(0.0);
    };

    if !lexer.next_token()?.is(Keyword::ClosedBracket) {
        return Ok(0.0);
    }

    Ok(value)
}

pub fn read_string_scope(lexer: &mut Lexer) -> Result<String, DsnError> {
    let result = lexer.next_string_ignoring_newline();
    let mut next_token = lexer.next_token()?;

    while next_token != Token::Eof && !next_token.is(Keyword::ClosedBracket) {
        next_token = lexer.next_token()?;
    }

    Ok(result)
}

pub fn read_string_list_scope(lexer: &mut Lexer) -> Result<Option<Vec<String>>, DsnError> {
    let result = lexer.next_string_list();

    if !lexer.next_closing_bracket()? {
        return Ok(None);
    }

    Ok(Some(result))
}
