// ported from: io/specctra/parser/NetClass.java

use crate::DsnError;
use crate::circuit::{self, CircuitReadScopeResult};
use crate::dsn_file::{read_on_off_scope, read_string_list_scope, read_string_scope};
use crate::keyword::Keyword;
use crate::lexer::{LexState, Lexer, Token};
use crate::rule::{self, LayerRule, Rule};
use crate::scope_keyword::skip_scope;

#[derive(Clone, Debug)]
pub struct NetClass {
    pub name: String,
    pub trace_clearance_class: Option<String>,
    pub net_list: Vec<String>,
    pub rules: Vec<Rule>,
    pub layer_rules: Vec<LayerRule>,
    pub use_via: Vec<String>,
    pub use_layer: Vec<String>,
    pub via_rule: Option<String>,
    pub shove_fixed: bool,
    pub pull_tight: bool,
    pub min_trace_length: f64,
    pub max_trace_length: f64,
    pub circuit: Option<CircuitReadScopeResult>,
}

#[derive(Clone, Debug)]
pub struct ClassClass {
    pub class_names: Vec<String>,
    pub rules: Vec<Rule>,
    pub layer_rules: Vec<LayerRule>,
}

pub fn read_scope(lexer: &mut Lexer) -> Result<Option<NetClass>, DsnError> {
    lexer.yybegin(LexState::Name);
    let name = lexer.next_string();
    let mut result = NetClass {
        name,
        trace_clearance_class: None,
        net_list: lexer.next_string_list(),
        rules: Vec::new(),
        layer_rules: Vec::new(),
        use_via: Vec::new(),
        use_layer: Vec::new(),
        via_rule: None,
        shove_fixed: false,
        pull_tight: true,
        min_trace_length: 0.0,
        max_trace_length: 0.0,
        circuit: None,
    };
    let mut next_token = lexer.next_token()?;

    if next_token.is(Keyword::ClosedBracket) {
        return Ok(Some(result));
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
            match next_token {
                Token::Keyword(Keyword::Rule) => result.rules.extend(rule::read_scope(lexer)?),
                Token::Keyword(Keyword::LayerRule) => {
                    result
                        .layer_rules
                        .extend(rule::read_layer_rule_scope(lexer)?);
                }
                Token::Keyword(Keyword::ViaRule) => {
                    result.via_rule = Some(read_string_scope(lexer)?);
                }
                Token::Keyword(Keyword::Circuit) => {
                    if let Some(current) = circuit::read_scope(lexer)? {
                        result.max_trace_length = current.max_length;
                        result.min_trace_length = current.min_length;
                        result.use_via.extend(current.use_via.iter().cloned());
                        result.use_layer.extend(current.use_layer.iter().cloned());
                        result.circuit = Some(current);
                    }
                }
                Token::Keyword(Keyword::ClearanceClass) => {
                    result.trace_clearance_class = Some(read_string_scope(lexer)?);
                }
                Token::Keyword(Keyword::ShoveFixed) => {
                    result.shove_fixed = read_on_off_scope(lexer)?;
                }
                Token::Keyword(Keyword::PullTight) => {
                    result.pull_tight = read_on_off_scope(lexer)?;
                }
                _ => {
                    skip_scope(lexer);
                }
            }
        }
    }

    Ok(Some(result))
}

pub fn read_class_class_scope(lexer: &mut Lexer) -> Result<Option<ClassClass>, DsnError> {
    let mut result = ClassClass {
        class_names: Vec::new(),
        rules: Vec::new(),
        layer_rules: Vec::new(),
    };
    let mut prev_token = Token::Eof;

    loop {
        let next_token = lexer.next_token()?;

        match &next_token {
            Token::Eof => return Ok(None),
            Token::Keyword(Keyword::ClosedBracket) => break,
            _ => {}
        }

        if prev_token.is(Keyword::OpenBracket) {
            if next_token.is(Keyword::Classes) {
                result
                    .class_names
                    .extend(read_string_list_scope(lexer)?.unwrap_or_default());
            } else if next_token.is(Keyword::Rule) {
                result.rules.extend(rule::read_scope(lexer)?);
            } else if next_token.is(Keyword::LayerRule) {
                result
                    .layer_rules
                    .extend(rule::read_layer_rule_scope(lexer)?);
            }
        }

        prev_token = next_token;
    }

    Ok(Some(result))
}
