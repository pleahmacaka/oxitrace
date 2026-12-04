// ported from: io/specctra/parser/Circuit.java

use oxitrace_board::rules::{
    CornerStyle, MeanderOverrides, MeanderPatternType, NetMeanderConstraint,
};

use crate::DsnError;
use crate::coordinate_transform::CoordinateTransform;
use crate::dsn_file::read_string_list_scope;
use crate::keyword::Keyword;
use crate::lexer::{Lexer, Token, parse_java_double};
use crate::rule::MeanderRule;
use crate::scope_keyword::skip_scope;
use crate::structure::read_via_padstacks;

#[derive(Clone, Debug, Default)]
pub struct MeanderDescriptorBuilder {
    pub min_amplitude: Option<f64>,
    pub max_amplitude: Option<f64>,
    pub spacing: Option<f64>,
    pub corner_style: Option<CornerStyle>,
    pub radius_percentage: Option<f64>,
    pub single_sided: Option<bool>,
    pub pattern_type: Option<MeanderPatternType>,
}

impl MeanderDescriptorBuilder {
    pub fn read_descriptor(&mut self, token: &Token, lexer: &mut Lexer) -> Result<bool, DsnError> {
        if token.matches(Keyword::LengthAmplitude) {
            if let Some((max, min)) = read_length_amplitude_scope(lexer)? {
                self.max_amplitude = Some(max);
                self.min_amplitude = Some(min);
            }

            return Ok(true);
        }

        if token.matches(Keyword::LengthGap) {
            if let Some(gap) = read_number_scope(lexer)? {
                self.spacing = Some(gap);
            }

            return Ok(true);
        }

        if token.matches(Keyword::CornerStyle) {
            if let Some(style) = read_string_scope(lexer)? {
                self.corner_style = Some(CornerStyle::parse(Some(&style)));
            }

            return Ok(true);
        }

        if token.matches(Keyword::Radius) {
            if let Some(radius) = read_number_scope(lexer)? {
                self.radius_percentage = Some(radius);
            }

            return Ok(true);
        }

        if token.matches(Keyword::SingleSided) {
            if let Some(single_sided) = read_boolean_scope(lexer)? {
                self.single_sided = Some(single_sided);
            }

            return Ok(true);
        }

        if token.matches(Keyword::MeanderPattern) {
            read_meander_pattern_scope_into(lexer, self)?;

            return Ok(true);
        }

        Ok(false)
    }

    pub fn has_attributes(&self) -> bool {
        self.max_amplitude.is_some()
            || self.min_amplitude.is_some()
            || self.spacing.is_some()
            || self.corner_style.is_some()
            || self.radius_percentage.is_some()
            || self.single_sided.is_some()
            || self.pattern_type.is_some()
    }

    pub fn to_meander_rule(&self) -> MeanderRule {
        MeanderRule {
            descriptor: self.clone(),
        }
    }

    pub fn overrides(&self) -> MeanderOverrides {
        MeanderOverrides {
            min_amplitude: self.min_amplitude,
            max_amplitude: self.max_amplitude,
            spacing: self.spacing,
            corner_style: self.corner_style,
            radius_percentage: self.radius_percentage,
            single_sided: self.single_sided,
        }
    }

    pub fn constraint_from(
        &self,
        transform: &CoordinateTransform,
        base: &NetMeanderConstraint,
    ) -> NetMeanderConstraint {
        let to_board = |v: f64| transform.dsn_to_board(v);

        NetMeanderConstraint::from_dsn(&self.overrides(), Some(&to_board), Some(base))
    }
}

#[derive(Clone, Debug)]
pub struct CircuitReadScopeResult {
    pub max_length: f64,
    pub min_length: f64,
    pub use_via: Vec<String>,
    pub use_layer: Vec<String>,
    pub meander: MeanderDescriptorBuilder,
}

impl CircuitReadScopeResult {
    pub fn has_meander_constraint(&self) -> bool {
        self.meander.max_amplitude.is_some_and(|v| v > 0.0)
            || self.meander.spacing.is_some_and(|v| v > 0.0)
            || self.meander.corner_style.is_some()
            || self.meander.single_sided.is_some()
    }

    pub fn to_meander_constraint(
        &self,
        default_type: MeanderPatternType,
        transform: &CoordinateTransform,
    ) -> Option<NetMeanderConstraint> {
        if !self.has_meander_constraint() {
            return None;
        }

        let pattern = self.meander.pattern_type.unwrap_or(default_type);
        let preset = NetMeanderConstraint::create_default_preset(pattern, 1.0);

        Some(self.meander.constraint_from(transform, &preset))
    }
}

pub fn read_scope(lexer: &mut Lexer) -> Result<Option<CircuitReadScopeResult>, DsnError> {
    let mut next_token = Token::Eof;
    let mut min_trace_length = 0.0;
    let mut max_trace_length = 0.0;
    let mut use_via = Vec::new();
    let mut use_layer = Vec::new();
    let mut meander = MeanderDescriptorBuilder::default();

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

        if meander.read_descriptor(&next_token, lexer)? {
            continue;
        }

        if next_token.matches(Keyword::Length) {
            if let Some((max, min)) = read_length_scope(lexer)? {
                min_trace_length = min;
                max_trace_length = max;
            }
        } else if next_token.is(Keyword::UseVia) {
            use_via.extend(read_via_padstacks(lexer)?.unwrap_or_default());
        } else if next_token.is(Keyword::UseLayer) {
            use_layer.extend(read_string_list_scope(lexer)?.unwrap_or_default());
        } else {
            skip_scope(lexer);
        }
    }

    Ok(Some(CircuitReadScopeResult {
        max_length: max_trace_length,
        min_length: min_trace_length,
        use_via,
        use_layer,
        meander,
    }))
}

pub fn read_length_scope(lexer: &mut Lexer) -> Result<Option<(f64, f64)>, DsnError> {
    let mut next_token = lexer.next_token()?;
    let Some(max_length) = next_token.number() else {
        return Ok(None);
    };
    let mut min_length = 0.0;
    let mut min_length_read = false;

    loop {
        let prev_token = next_token;
        next_token = lexer.next_token()?;

        match &next_token {
            Token::Eof => return Ok(None),
            Token::Keyword(Keyword::ClosedBracket) => break,
            _ => {}
        }

        if !min_length_read
            && !prev_token.is(Keyword::OpenBracket)
            && let Some(value) = next_token.number()
        {
            min_length = value;
            min_length_read = true;
            continue;
        }

        if prev_token.is(Keyword::OpenBracket) {
            skip_scope(lexer);
        }
    }

    Ok(Some((max_length, min_length)))
}

pub fn parse_double(token: &Token) -> Option<f64> {
    match token {
        Token::Double(d) => Some(*d),
        Token::Int(i) => Some(f64::from(*i)),
        Token::Str(s) => parse_java_double(s),
        _ => None,
    }
}

fn read_length_amplitude_scope(lexer: &mut Lexer) -> Result<Option<(f64, f64)>, DsnError> {
    let mut next_token = lexer.next_token()?;
    let Some(mut max_amplitude) = parse_double(&next_token) else {
        skip_to_closed_bracket(lexer);
        return Ok(None);
    };
    let mut min_amplitude = 0.0;
    let mut min_read = false;

    loop {
        let prev_token = next_token;
        next_token = lexer.next_token()?;

        if next_token == Token::Eof || next_token.is(Keyword::ClosedBracket) {
            break;
        }

        if !min_read
            && !prev_token.is(Keyword::OpenBracket)
            && let Some(value) = parse_double(&next_token)
        {
            min_amplitude = value;
            min_read = true;
            continue;
        }

        if prev_token.is(Keyword::OpenBracket) {
            skip_scope(lexer);
        }
    }

    if max_amplitude > 0.0 && min_amplitude > 0.0 && min_amplitude > max_amplitude {
        std::mem::swap(&mut min_amplitude, &mut max_amplitude);
    }

    Ok(Some((max_amplitude, min_amplitude)))
}

fn read_number_scope(lexer: &mut Lexer) -> Result<Option<f64>, DsnError> {
    let result = parse_double(&lexer.next_token()?);
    skip_to_closed_bracket(lexer);

    Ok(result)
}

fn read_string_scope(lexer: &mut Lexer) -> Result<Option<String>, DsnError> {
    let result = match lexer.next_token()? {
        Token::Str(s) => Some(s),
        Token::Keyword(k) => Some(k.name().to_string()),
        _ => None,
    };
    skip_to_closed_bracket(lexer);

    Ok(result)
}

fn read_boolean_scope(lexer: &mut Lexer) -> Result<Option<bool>, DsnError> {
    Ok(read_string_scope(lexer)?.map(|s| {
        ["on", "true", "yes", "1"]
            .iter()
            .any(|v| s.eq_ignore_ascii_case(v))
    }))
}

fn read_meander_pattern_scope_into(
    lexer: &mut Lexer,
    builder: &mut MeanderDescriptorBuilder,
) -> Result<(), DsnError> {
    let mut next_token = Token::Eof;

    loop {
        let prev_token = next_token;
        next_token = lexer.next_token()?;

        if next_token == Token::Eof || next_token.is(Keyword::ClosedBracket) {
            break;
        }

        if !prev_token.is(Keyword::OpenBracket) {
            continue;
        }

        if next_token.matches(Keyword::Type) || next_token.matches(Keyword::PatternType) {
            if let Some(type_name) = read_string_scope(lexer)? {
                builder.pattern_type = Some(MeanderPatternType::parse(Some(&type_name)));
            }
        } else if !builder.read_descriptor(&next_token, lexer)? {
            skip_scope(lexer);
        }
    }

    Ok(())
}

fn skip_to_closed_bracket(lexer: &mut Lexer) {
    loop {
        match lexer.next_token() {
            Err(_) | Ok(Token::Eof) | Ok(Token::Keyword(Keyword::ClosedBracket)) => break,
            Ok(Token::Keyword(Keyword::OpenBracket)) => {
                skip_scope(lexer);
            }
            Ok(_) => {}
        }
    }
}
