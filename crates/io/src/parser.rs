// ported from: io/specctra/parser/Parser.java

use crate::DsnError;
use crate::dsn_file::read_string_scope;
use crate::identifier_type::IdentifierType;
use crate::indent_file_writer::IndentFileWriter;
use crate::keyword::Keyword;
use crate::lexer::{LexState, Lexer, Token};
use crate::scope_keyword::skip_scope;

#[derive(Clone, Debug, PartialEq)]
pub struct WriteResolution {
    pub char_name: String,
    pub positive_int: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParserInfo {
    pub string_quote: String,
    pub host_cad: Option<String>,
    pub host_version: Option<String>,
    pub constants: Vec<[String; 2]>,
    pub write_resolution: Option<WriteResolution>,
    pub dsn_file_generated_by_host: bool,
}

impl Default for ParserInfo {
    fn default() -> ParserInfo {
        ParserInfo {
            string_quote: "\"".to_string(),
            host_cad: None,
            host_version: None,
            constants: Vec::new(),
            write_resolution: None,
            dsn_file_generated_by_host: true,
        }
    }
}

fn read_write_resolution(lexer: &mut Lexer) -> Result<Option<WriteResolution>, DsnError> {
    let Token::Str(char_name) = lexer.next_token()? else {
        return Ok(None);
    };

    let Token::Int(positive_int) = lexer.next_token()? else {
        return Ok(None);
    };

    if !lexer.next_token()?.is(Keyword::ClosedBracket) {
        return Ok(None);
    }

    Ok(Some(WriteResolution {
        char_name,
        positive_int,
    }))
}

fn read_constant(lexer: &mut Lexer) -> Result<Option<[String; 2]>, DsnError> {
    lexer.yybegin(LexState::Name);

    let Token::Str(name) = lexer.next_token()? else {
        return Ok(None);
    };

    lexer.yybegin(LexState::Name);

    let Token::Str(value) = lexer.next_token()? else {
        return Ok(None);
    };

    if !lexer.next_token()?.is(Keyword::ClosedBracket) {
        return Ok(None);
    }

    Ok(Some([name, value]))
}

fn read_quote_char(lexer: &mut Lexer) -> Result<Option<String>, DsnError> {
    let Token::Str(result) = lexer.next_token()? else {
        return Ok(None);
    };

    if !lexer.next_token()?.is(Keyword::ClosedBracket) {
        return Ok(None);
    }

    Ok(Some(result))
}

pub fn read_parser_scope(lexer: &mut Lexer, info: &mut ParserInfo) -> Result<bool, DsnError> {
    let mut next_token = Token::Eof;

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

        match next_token {
            Token::Keyword(Keyword::StringQuote) => match read_quote_char(lexer)? {
                Some(quote) => info.string_quote = quote,
                None => return Ok(false),
            },
            Token::Keyword(Keyword::HostCad) => info.host_cad = Some(read_string_scope(lexer)?),
            Token::Keyword(Keyword::HostVersion) => {
                info.host_version = Some(read_string_scope(lexer)?);
            }
            Token::Keyword(Keyword::Constant) => {
                if let Some(constant) = read_constant(lexer)? {
                    info.constants.push(constant);
                }
            }
            Token::Keyword(Keyword::WriteResolution) => {
                info.write_resolution = read_write_resolution(lexer)?;
            }
            Token::Keyword(Keyword::GeneratedByFreerouting) => {
                info.dsn_file_generated_by_host = false;
                skip_scope(lexer);
            }
            _ => {
                skip_scope(lexer);
            }
        }
    }

    Ok(true)
}

pub fn write_scope(
    file: &mut IndentFileWriter,
    parser_info: &ParserInfo,
    identifier: &IdentifierType,
    reduced: bool,
) {
    file.start_scope();
    file.write("parser");

    if !reduced {
        file.new_line();
        file.write("(string_quote ");
        file.write(&parser_info.string_quote);
        file.write(")");
        file.new_line();
        file.write("(space_in_quoted_tokens on)");
    }

    if let Some(host_cad) = &parser_info.host_cad {
        file.new_line();
        file.write("(host_cad ");
        identifier.write(host_cad, file);
        file.write(")");
    }

    if let Some(host_version) = &parser_info.host_version {
        file.new_line();
        file.write("(host_version ");
        identifier.write(host_version, file);
        file.write(")");
    }

    for constant in &parser_info.constants {
        file.new_line();
        file.write("(constant ");

        for part in constant {
            identifier.write(part, file);
            file.write(" ");
        }

        file.write(")");
    }

    if let Some(write_resolution) = &parser_info.write_resolution {
        file.new_line();
        file.write("(write_resolution ");
        file.write(
            &write_resolution
                .char_name
                .chars()
                .next()
                .map(String::from)
                .unwrap_or_default(),
        );
        file.write(&format!(" {})", write_resolution.positive_int));
    }

    if !reduced {
        file.new_line();
        file.write("(generated_by_freerouting)");
    }

    file.end_scope();
}
