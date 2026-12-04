// ported from: io/specctra/parser/PolygonWireScan.java

use indexmap::{IndexMap, IndexSet};

use crate::DsnError;
use crate::keyword::Keyword;
use crate::lexer::{Lexer, Token};

pub fn nets_by_layer(dsn: &str) -> IndexMap<String, IndexSet<String>> {
    scan(&mut Lexer::new(dsn)).unwrap_or_default()
}

fn scan(lexer: &mut Lexer) -> Result<IndexMap<String, IndexSet<String>>, DsnError> {
    let mut result: IndexMap<String, IndexSet<String>> = IndexMap::new();
    let mut depth = 0;
    let mut wire_depth = -1;
    let mut wire_layer: Option<String> = None;
    let mut wire_net: Option<String> = None;
    let mut prev_token = Token::Eof;

    loop {
        let token = lexer.next_token()?;

        match &token {
            Token::Eof => break,
            Token::Keyword(Keyword::OpenBracket) => depth += 1,
            Token::Keyword(Keyword::ClosedBracket) => {
                if depth == wire_depth {
                    if let Some(layer) = wire_layer.take() {
                        let nets = result.entry(layer).or_default();

                        if let Some(net) = wire_net.take() {
                            nets.insert(net);
                        }
                    }

                    wire_depth = -1;
                    wire_net = None;
                }

                depth -= 1;
            }
            _ if prev_token.is(Keyword::OpenBracket) => {
                if token.is(Keyword::Wire) && wire_depth < 0 {
                    wire_depth = depth;
                } else if wire_depth >= 0 && depth == wire_depth + 1 {
                    if token.is(Keyword::Polygon) {
                        if let Token::Str(layer_name) = lexer.next_token()? {
                            wire_layer = Some(layer_name);
                        }
                    } else if token.is(Keyword::Net) {
                        wire_net = Some(lexer.next_string());
                    }
                }
            }
            _ => {}
        }

        prev_token = token;
    }

    Ok(result)
}
