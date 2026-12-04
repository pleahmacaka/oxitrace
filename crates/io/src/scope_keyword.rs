// ported from: io/specctra/parser/ScopeKeyword.java

use crate::DsnError;
use crate::keyword::Keyword;
use crate::lexer::{LexState, Lexer, Token};

pub fn skip_scope(lexer: &mut Lexer) -> bool {
    let mut open_bracket_count = 1;

    while open_bracket_count > 0 {
        lexer.yybegin(LexState::Name);

        match lexer.next_token() {
            Err(_) | Ok(Token::Eof) => return false,
            Ok(Token::Keyword(Keyword::OpenBracket)) => open_bracket_count += 1,
            Ok(Token::Keyword(Keyword::ClosedBracket)) => open_bracket_count -= 1,
            _ => {}
        }
    }

    lexer.yybegin(LexState::Initial);

    true
}

pub fn read_scope(
    lexer: &mut Lexer,
    mut read_sub_scope: impl FnMut(&mut Lexer, Keyword) -> Result<bool, DsnError>,
) -> Result<bool, DsnError> {
    let mut next_token = Token::Eof;

    loop {
        let prev_token = next_token;
        next_token = lexer.next_token()?;

        match &next_token {
            Token::Eof => return Ok(true),
            Token::Keyword(Keyword::ClosedBracket) => break,
            _ => {}
        }

        if prev_token.is(Keyword::OpenBracket) {
            match next_token {
                Token::Keyword(keyword) if keyword.is_scope() => {
                    if !read_sub_scope(lexer, keyword)? {
                        return Ok(false);
                    }
                }
                _ => {
                    skip_scope(lexer);
                }
            }
        }
    }

    Ok(true)
}
