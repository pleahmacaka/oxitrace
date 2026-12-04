// ported from: io/specctra/DsnReader.java

use oxitrace_board::facade::BasicBoard;

use crate::autoroute_settings::AutorouteSettings;
use crate::dsn_file::{
    adjust_plane_autoroute_settings, convert_plated_slot_keepouts, remove_pin_enclosing_keepouts,
};
use crate::keyword::Keyword;
use crate::lexer::{LexState, Lexer, Token};
use crate::parser::ParserInfo;
use crate::polygon_wire_scan::nets_by_layer;
use crate::read_scope_parameter::ReadScopeParameter;
use crate::scope_keyword::read_keyword_scope;

pub enum BoardReadResult {
    Success {
        board: Box<BasicBoard>,
        parser: ParserInfo,
        design_name: String,
        warnings: Vec<String>,
        autoroute_settings: Option<AutorouteSettings>,
    },
    OutlineMissing {
        board: Option<Box<BasicBoard>>,
        design_name: String,
        warnings: Vec<String>,
    },
    ParseError {
        location: String,
        detail: String,
    },
}

fn parse_error(detail: &str) -> BoardReadResult {
    BoardReadResult::ParseError {
        location: "(pcb".to_string(),
        detail: detail.to_string(),
    }
}

pub fn read_board(bytes: &[u8], design_name: Option<&str>) -> BoardReadResult {
    if bytes.is_empty() {
        return parse_error("dsnBytes must not be null or empty");
    }

    let mut lexer = Lexer::from_bytes(bytes);
    let header_ok = (|| -> Result<Option<String>, crate::DsnError> {
        if !lexer.next_token()?.is(Keyword::OpenBracket) {
            return Ok(None);
        }

        if !lexer.next_token()?.is(Keyword::PcbScope) {
            return Ok(None);
        }

        lexer.yybegin(LexState::Name);

        Ok(Some(match lexer.next_token()? {
            Token::Str(s) => s,
            _ => String::new(),
        }))
    })();
    let Ok(Some(pcb_token_name)) = header_ok else {
        return parse_error("Not a Specctra DSN file: expected '(pcb <name>' header");
    };
    let design_name = match design_name.filter(|d| !d.trim().is_empty()) {
        Some(name) => std::path::Path::new(name)
            .file_name()
            .map_or_else(|| name.to_string(), |f| f.to_string_lossy().into_owned()),
        None if !pcb_token_name.trim().is_empty() => pcb_token_name,
        None => "unknown".to_string(),
    };
    let mut p = ReadScopeParameter::new(lexer, true);
    p.polygon_wire_nets_by_layer = nets_by_layer(&String::from_utf8_lossy(bytes));

    let Ok(read_ok) = read_keyword_scope(&mut p, Keyword::PcbScope) else {
        return parse_error("DSN structure parsing failed");
    };

    if read_ok && let Some(board) = p.board.as_mut() {
        convert_plated_slot_keepouts(board);
        remove_pin_enclosing_keepouts(board);

        if p.autoroute_settings.is_none() {
            adjust_plane_autoroute_settings(board);
        }

        return BoardReadResult::Success {
            board: Box::new(p.board.take().expect("board")),
            parser: p.board_parser.take().unwrap_or_default(),
            autoroute_settings: p.autoroute_settings.take(),
            design_name,
            warnings: p.warnings,
        };
    }

    if !p.board_outline_ok {
        return BoardReadResult::OutlineMissing {
            board: p.board.take().map(Box::new),
            design_name,
            warnings: p.warnings,
        };
    }

    parse_error("DSN structure parsing failed")
}
