// ported from: io/specctra/parser/SpecctraDsnStreamReader.java

use crate::DsnError;
use crate::keyword::Keyword;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LexState {
    Initial,
    String1,
    String2,
    Name,
    LayerName,
    ComponentName,
    SpecChar,
    IgnoreQuote,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Keyword(Keyword),
    Str(String),
    Int(i32),
    Double(f64),
    Eof,
}

impl Token {
    pub fn is(&self, keyword: Keyword) -> bool {
        matches!(self, Token::Keyword(k) if *k == keyword)
    }

    pub fn matches(&self, keyword: Keyword) -> bool {
        match self {
            Token::Keyword(k) => *k == keyword,
            Token::Str(s) => s.eq_ignore_ascii_case(keyword.name()),
            _ => false,
        }
    }

    pub fn number(&self) -> Option<f64> {
        match self {
            Token::Int(i) => Some(f64::from(*i)),
            Token::Double(d) => Some(*d),
            _ => None,
        }
    }
}

pub struct Lexer {
    buf: Vec<char>,
    start_read: usize,
    marked_pos: usize,
    state: LexState,
    string_buffer: String,
    scope_identifier: String,
}

fn is_letter(c: char) -> bool {
    c.is_ascii_alphabetic()
}

fn is_digit(c: char) -> bool {
    c.is_ascii_digit()
}

fn is_whitespace(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\u{c}' | '\n' | '\r')
}

fn is_spec1(c: char) -> bool {
    matches!(
        c,
        '_' | '.'
            | '/'
            | '\\'
            | '#'
            | '*'
            | '\u{1f}'
            | '!'
            | '$'
            | '%'
            | '&'
            | ','
            | ':'
            | ';'
            | '<'
            | '='
            | '>'
            | '?'
            | '@'
            | '['
            | ']'
            | '^'
            | '~'
            | '\u{a1}'..='\u{ff}'
            | '\u{152}'
            | '\u{153}'
            | '\u{160}'
            | '\u{161}'
            | '\u{178}'
            | '\u{17d}'
            | '\u{17e}'
            | '\u{191}'
            | '\u{192}'
            | '\u{2c6}'
            | '\u{2dc}'
            | '\u{2013}'
            | '\u{2014}'
            | '\u{2018}'..='\u{201a}'
            | '\u{201c}'..='\u{201e}'
            | '\u{2020}'..='\u{2022}'
            | '\u{2026}'
            | '\u{2030}'
            | '\u{2039}'
            | '\u{203a}'
            | '\u{20ac}'
            | '\u{2122}'
    )
}

fn is_quote(c: char) -> bool {
    c == '"' || c == '\''
}

fn is_spec2(c: char) -> bool {
    is_spec1(c) || c == '-' || c == '+'
}

fn is_spec3(c: char) -> bool {
    is_spec2(c) || is_quote(c)
}

fn is_spec4(c: char) -> bool {
    is_spec1(c) || c == '+'
}

fn is_spec5(c: char) -> bool {
    is_spec4(c) || is_quote(c)
}

fn initial_keyword(text: &str) -> Option<(Keyword, Option<LexState>)> {
    if !text.chars().all(|c| is_letter(c) || c == '_') {
        return None;
    }

    Some(match text.to_ascii_lowercase().as_str() {
        "absolute" => (Keyword::Absolute, None),
        "active" => (Keyword::Active, None),
        "against_prefered_direction_trace_costs" => {
            (Keyword::AgainstPreferredDirectionTraceCosts, None)
        }
        "against_preferred_direction_trace_costs" => {
            (Keyword::AgainstPreferredDirectionTraceCosts, None)
        }
        "attach" => (Keyword::Attach, None),
        "autoroute" => (Keyword::Autoroute, None),
        "autoroute_settings" => (Keyword::AutorouteSettings, None),
        "back" => (Keyword::Back, None),
        "boundary" => (Keyword::Boundary, None),
        "circ" => (Keyword::Circle, Some(LexState::LayerName)),
        "circle" => (Keyword::Circle, Some(LexState::LayerName)),
        "circuit" => (Keyword::Circuit, None),
        "class" => (Keyword::Class, Some(LexState::Name)),
        "class_class" => (Keyword::ClassClass, None),
        "classes" => (Keyword::Classes, None),
        "clear" => (Keyword::Clearance, None),
        "clearance" => (Keyword::Clearance, None),
        "clearance_class" => (Keyword::ClearanceClass, Some(LexState::Name)),
        "comp" => (Keyword::ComponentScope, Some(LexState::Name)),
        "component" => (Keyword::ComponentScope, Some(LexState::Name)),
        "constant" => (Keyword::Constant, None),
        "control" => (Keyword::Control, None),
        "fanout" => (Keyword::Fanout, None),
        "fix" => (Keyword::Fix, None),
        "flip_style" => (Keyword::FlipStyle, None),
        "fortyfive_degree" => (Keyword::FortyfiveDegree, None),
        "fromto" => (Keyword::Fromto, None),
        "front" => (Keyword::Front, None),
        "generated_by_freeroute" => (Keyword::GeneratedByFreerouting, None),
        "horizontal" => (Keyword::Horizontal, None),
        "host_cad" => (Keyword::HostCad, Some(LexState::Name)),
        "host_version" => (Keyword::HostVersion, Some(LexState::Name)),
        "image" => (Keyword::Image, Some(LexState::Name)),
        "keepout" => (Keyword::Keepout, Some(LexState::Name)),
        "layer" => (Keyword::Layer, Some(LexState::Name)),
        "layer_rule" => (Keyword::LayerRule, Some(LexState::Name)),
        "length" => (Keyword::Length, None),
        "library" => (Keyword::LibraryScope, None),
        "lock_type" => (Keyword::LockType, None),
        "logical_part" => (Keyword::LogicalPart, Some(LexState::Name)),
        "logical_part_mapping" => (Keyword::LogicalPartMapping, Some(LexState::Name)),
        "net" => (Keyword::Net, Some(LexState::Name)),
        "network" => (Keyword::NetworkScope, None),
        "network_out" => (Keyword::NetworkOut, None),
        "ninety_degree" => (Keyword::NinetyDegree, None),
        "none" => (Keyword::None, None),
        "normal" => (Keyword::Normal, None),
        "off" => (Keyword::Off, None),
        "on" => (Keyword::On, None),
        "order" => (Keyword::Order, None),
        "outline" => (Keyword::Outline, None),
        "padstack" => (Keyword::Padstack, Some(LexState::Name)),
        "parser" => (Keyword::ParserScope, None),
        "part_library" => (Keyword::PartLibraryScope, None),
        "path" => (Keyword::PolygonPath, Some(LexState::LayerName)),
        "pcb" => (Keyword::PcbScope, None),
        "pin" => (Keyword::Pin, None),
        "pins" => (Keyword::Pins, None),
        "place" => (Keyword::Place, Some(LexState::Name)),
        "place_control" => (Keyword::PlaceControl, None),
        "place_keepout" => (Keyword::PlaceKeepout, Some(LexState::Name)),
        "placement" => (Keyword::PlacementScope, None),
        "plane" => (Keyword::PlaneScope, Some(LexState::Name)),
        "plane_via_costs" => (Keyword::PlaneViaCosts, None),
        "poly" => (Keyword::Polygon, Some(LexState::LayerName)),
        "polygon" => (Keyword::Polygon, Some(LexState::LayerName)),
        "polyline_path" => (Keyword::PolylinePath, Some(LexState::LayerName)),
        "position" => (Keyword::Position, None),
        "postroute" => (Keyword::Postroute, None),
        "power" => (Keyword::Power, None),
        "prefered_direction" => (Keyword::PreferredDirection, None),
        "prefered_direction_trace_costs" => (Keyword::PreferredDirectionTraceCosts, None),
        "preferred_direction" => (Keyword::PreferredDirection, None),
        "preferred_direction_trace_costs" => (Keyword::PreferredDirectionTraceCosts, None),
        "pull_tight" => (Keyword::PullTight, None),
        "rect" => (Keyword::Rectangle, Some(LexState::LayerName)),
        "rectangle" => (Keyword::Rectangle, Some(LexState::LayerName)),
        "resolution" => (Keyword::ResolutionScope, None),
        "rotate" => (Keyword::Rotate, None),
        "rotate_first" => (Keyword::RotateFirst, None),
        "routes" => (Keyword::Routes, None),
        "rule" => (Keyword::Rule, None),
        "rules" => (Keyword::Rules, None),
        "session" => (Keyword::Session, None),
        "shape" => (Keyword::Shape, None),
        "shove_fixed" => (Keyword::ShoveFixed, None),
        "side" => (Keyword::Side, None),
        "signal" => (Keyword::Signal, None),
        "snap_angle" => (Keyword::SnapAngle, None),
        "spare" => (Keyword::Spare, None),
        "start_pass_no" => (Keyword::StartPassNo, None),
        "start_ripup_costs" => (Keyword::StartRipupCosts, None),
        "string_quote" => (Keyword::StringQuote, Some(LexState::IgnoreQuote)),
        "structure" => (Keyword::StructureScope, None),
        "type" => (Keyword::Type, None),
        "use_layer" => (Keyword::UseLayer, Some(LexState::Name)),
        "use_net" => (Keyword::UseNet, Some(LexState::Name)),
        "use_via" => (Keyword::UseVia, Some(LexState::Name)),
        "vertical" => (Keyword::Vertical, None),
        "via" => (Keyword::Via, Some(LexState::Name)),
        "via_at_smd" => (Keyword::ViaAtSmd, None),
        "via_costs" => (Keyword::ViaCosts, None),
        "via_keepout" => (Keyword::ViaKeepout, Some(LexState::Name)),
        "via_rule" => (Keyword::ViaRule, None),
        "vias" => (Keyword::Vias, None),
        "width" => (Keyword::Width, None),
        "window" => (Keyword::Window, None),
        "wire" => (Keyword::Wire, Some(LexState::Name)),
        "wire_keepout" => (Keyword::WireKeepout, Some(LexState::Name)),
        "wiring" => (Keyword::WiringScope, None),
        "write_resolution" => (Keyword::WriteResolution, None),
        _ => return None,
    })
}

impl Lexer {
    pub fn new(text: &str) -> Lexer {
        Lexer {
            buf: text.chars().collect(),
            start_read: 0,
            marked_pos: 0,
            state: LexState::Initial,
            string_buffer: String::new(),
            scope_identifier: String::new(),
        }
    }

    pub fn from_bytes(bytes: &[u8]) -> Lexer {
        Lexer::new(&String::from_utf8_lossy(bytes))
    }

    pub fn yybegin(&mut self, state: LexState) {
        self.state = state;
    }

    pub fn state(&self) -> LexState {
        self.state
    }

    pub fn yytext(&self) -> String {
        self.buf[self.start_read..self.marked_pos].iter().collect()
    }

    pub fn scope_identifier(&self) -> &str {
        &self.scope_identifier
    }

    pub fn set_scope_identifier(&mut self, identifier: &str) {
        self.scope_identifier = identifier.to_string();
    }

    fn at(&self, pos: usize) -> Option<char> {
        self.buf.get(pos).copied()
    }

    fn run(&self, from: usize, first: fn(char) -> bool, rest: fn(char) -> bool) -> usize {
        match self.at(from) {
            Some(c) if first(c) => {
                1 + self.buf[from + 1..]
                    .iter()
                    .take_while(|&&c| rest(c))
                    .count()
            }
            _ => 0,
        }
    }

    fn digits(&self, from: usize) -> usize {
        self.buf[from.min(self.buf.len())..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count()
    }

    fn sign(&self, from: usize) -> usize {
        usize::from(matches!(self.at(from), Some('+' | '-')))
    }

    fn integer_len(&self, from: usize) -> usize {
        let sign = self.sign(from);

        match self.at(from + sign) {
            Some('0') => sign + 1,
            Some('1'..='9') => sign + self.digits(from + sign),
            _ => 0,
        }
    }

    fn float_len(&self, from: usize) -> usize {
        let sign = self.sign(from);
        let whole = self.digits(from + sign);

        if whole == 0 {
            return 0;
        }

        let mut len = sign + whole;

        if self.at(from + len) == Some('.') {
            let fraction = self.digits(from + len + 1);

            if fraction > 0 {
                len += 1 + fraction;
            }
        }

        if matches!(self.at(from + len), Some('e' | 'E')) {
            let exponent = self.integer_len(from + len + 1);

            if exponent > 0 {
                len += 1 + exponent;
            }
        }

        len
    }

    fn comment_len(&self, from: usize) -> usize {
        match self.at(from) {
            Some('#') => {
                let line = self.buf[from + 1..]
                    .iter()
                    .take_while(|&&c| c != '\r' && c != '\n')
                    .count();
                let end = from + 1 + line;

                match self.at(end) {
                    Some('\r') if self.at(end + 1) == Some('\n') => line + 3,
                    Some(_) => line + 2,
                    None => 0,
                }
            }
            Some('/') if self.at(from + 1) == Some('*') => match self.at(from + 2) {
                Some('*') => {
                    let stars = self.buf[from + 2..]
                        .iter()
                        .take_while(|&&c| c == '*')
                        .count();

                    if self.at(from + 2 + stars) == Some('/') {
                        stars + 3
                    } else {
                        0
                    }
                }
                Some(_) => (from + 3..self.buf.len().saturating_sub(1))
                    .find(|&k| self.buf[k] == '*' && self.buf[k + 1] == '/')
                    .map_or(0, |k| k + 2 - from),
                None => 0,
            },
            _ => 0,
        }
    }

    fn text(&self, from: usize, len: usize) -> String {
        self.buf[from..from + len].iter().collect()
    }

    fn accept(&mut self, len: usize) -> String {
        self.marked_pos = self.start_read + len;

        self.yytext()
    }

    fn begin_string(&mut self, quote: char) {
        self.string_buffer.clear();
        self.state = if quote == '"' {
            LexState::String1
        } else {
            LexState::String2
        };
        self.marked_pos = self.start_read + 1;
    }

    fn number(&mut self) -> Result<Option<Token>, DsnError> {
        let p = self.start_read;
        let int_len = self.integer_len(p);
        let float_len = self.float_len(p);

        if int_len == 0 && float_len == 0 {
            return Ok(None);
        }

        if int_len >= float_len {
            let text = self.accept(int_len);

            return text
                .parse::<i32>()
                .map(|i| Some(Token::Int(i)))
                .map_err(|_| DsnError::NumberFormat(text));
        }

        let mut len = float_len;

        if self.text(p, len).contains(['e', 'E']) {
            len += self.digits(p + len);
        }

        let text = self.accept(len);

        text.parse::<f64>()
            .map(|d| Some(Token::Double(d)))
            .map_err(|_| DsnError::NumberFormat(text))
    }

    fn bracket(&mut self, c: char, next: LexState) -> Option<Token> {
        let keyword = match c {
            '(' => Keyword::OpenBracket,
            ')' => Keyword::ClosedBracket,
            _ => return None,
        };

        self.marked_pos = self.start_read + 1;
        self.state = next;

        Some(Token::Keyword(keyword))
    }

    fn skip(&mut self, len: usize) {
        self.marked_pos = self.start_read + len;
    }

    pub fn next_token(&mut self) -> Result<Token, DsnError> {
        loop {
            self.start_read = self.marked_pos;
            let p = self.start_read;

            let Some(c) = self.at(p) else {
                return Ok(Token::Eof);
            };

            match self.state {
                LexState::Initial => {
                    if let Some(token) = self.bracket(c, LexState::Initial) {
                        return Ok(token);
                    }

                    if is_letter(c) || is_spec1(c) {
                        let id_len =
                            self.run(p, |_| true, |c| is_letter(c) || is_digit(c) || is_spec3(c));

                        if self.comment_len(p) > id_len {
                            self.skip(self.comment_len(p));

                            continue;
                        }

                        let text = self.accept(id_len);

                        if let Some((keyword, next)) = initial_keyword(&text) {
                            if let Some(next) = next {
                                self.state = next;
                            }

                            return Ok(Token::Keyword(keyword));
                        }

                        return Ok(Token::Str(text));
                    }

                    if is_quote(c) {
                        self.begin_string(c);

                        continue;
                    }

                    if let Some(token) = self.number()? {
                        return Ok(token);
                    }

                    self.skip(1);
                }
                LexState::String1 | LexState::String2 => {
                    let quote = if self.state == LexState::String1 {
                        '"'
                    } else {
                        '\''
                    };
                    let content = self.buf[p..].iter().take_while(|&&c| c != quote).count();
                    let chunk = self.text(p, content);

                    self.string_buffer.push_str(&chunk);

                    if p + content == self.buf.len() {
                        self.skip(content);

                        continue;
                    }

                    self.start_read = p + content;
                    self.marked_pos = p + content + 1;
                    self.state = LexState::Initial;

                    return Ok(Token::Str(self.string_buffer.clone()));
                }
                LexState::Name | LexState::LayerName | LexState::ComponentName => {
                    if let Some(token) = self.bracket(c, LexState::Initial) {
                        return Ok(token);
                    }

                    if is_quote(c) {
                        self.begin_string(c);

                        continue;
                    }

                    if is_whitespace(c) {
                        self.skip(1);

                        continue;
                    }

                    let len = if self.state == LexState::ComponentName {
                        self.run(
                            p,
                            |c| is_letter(c) || is_digit(c) || is_spec4(c),
                            |c| is_letter(c) || is_digit(c) || is_spec5(c),
                        )
                    } else {
                        self.run(
                            p,
                            |c| is_letter(c) || is_digit(c) || is_spec2(c),
                            |c| is_letter(c) || is_digit(c) || is_spec3(c),
                        )
                    };

                    if len == 0 {
                        self.skip(1);

                        continue;
                    }

                    let layer_name = self.state == LexState::LayerName;
                    let text = self.accept(len);
                    self.state = LexState::Initial;

                    if layer_name {
                        if text.eq_ignore_ascii_case("pcb") {
                            return Ok(Token::Keyword(Keyword::PcbScope));
                        }

                        if text.eq_ignore_ascii_case("signal") {
                            return Ok(Token::Keyword(Keyword::Signal));
                        }
                    }

                    return Ok(Token::Str(text));
                }
                LexState::SpecChar => {
                    self.skip(1);

                    if is_spec2(c) {
                        return Ok(Token::Str(c.to_string()));
                    }
                }
                LexState::IgnoreQuote => {
                    if let Some(token) = self.bracket(c, LexState::Initial) {
                        return Ok(token);
                    }

                    let len = self.run(
                        p,
                        |c| is_letter(c) || is_digit(c) || is_spec3(c),
                        |c| is_letter(c) || is_digit(c) || is_spec3(c),
                    );

                    if len == 0 {
                        self.skip(1);

                        continue;
                    }

                    let text = self.accept(len);
                    self.state = LexState::Initial;

                    return Ok(Token::Str(text));
                }
            }
        }
    }

    fn has_string_char(&self, offset: usize) -> bool {
        self.marked_pos + offset < self.buf.len()
    }

    pub fn next_string(&mut self) -> String {
        self.next_string_with(false, ' ')
    }

    pub fn next_string_ignoring_newline(&mut self) -> String {
        self.next_string_with(true, ' ')
    }

    pub fn next_string_with(&mut self, ignore_newline: bool, leading: char) -> String {
        let mut result = String::new();
        let m = self.marked_pos;
        let mut i = 0;

        while self.has_string_char(i) {
            let c = self.buf[m + i];
            let skipped = matches!(c, ' ' | '\t' | '\u{8}')
                || c == leading
                || (ignore_newline && (c == '\n' || c == '\r'));

            if !skipped {
                break;
            }

            i += 1;
        }

        let quoted = self.has_string_char(i) && self.buf[m + i] == '"';

        if quoted {
            i += 1;
        }

        while self.has_string_char(i) {
            let c = self.buf[m + i];
            let stop = if quoted {
                matches!(c, '\n' | '\r' | '"')
            } else {
                matches!(c, ' ' | '\t' | '\u{8}' | '\n' | '\r' | '(' | ')') || c == leading
            };

            if stop {
                break;
            }

            result.push(c);
            i += 1;
        }

        if quoted && self.has_string_char(i) {
            i += 1;
        }

        if i > 0 {
            self.start_read += i - 1;
            self.marked_pos += i;
            self.state = LexState::Initial;

            if matches!(self.buf[self.marked_pos - 1], '(' | ')') {
                self.start_read = self.start_read.saturating_sub(1);
                self.marked_pos -= 1;
            }
        }

        result
    }

    pub fn next_string_list(&mut self) -> Vec<String> {
        self.next_string_list_with(' ')
    }

    pub fn next_string_list_with(&mut self, separator: char) -> Vec<String> {
        let mut result = Vec::new();
        let first = self.next_string_with(true, separator);

        if !first.is_empty() {
            result.push(first);
        }

        loop {
            let next = self.next_string_with(true, separator);

            if next.is_empty() {
                break;
            }

            result.push(next);
        }

        self.start_read = self.marked_pos.saturating_sub(1);

        result
    }

    pub fn next_double(&mut self) -> Option<f64> {
        let s = self.next_string();

        if s.contains(['e', 'E']) {
            return parse_java_double(&s).filter(|d| d.is_finite());
        }

        parse_us_number_prefix(&s)
    }

    pub fn next_closing_bracket(&mut self) -> Result<bool, DsnError> {
        Ok(self.next_token()?.is(Keyword::ClosedBracket))
    }
}

pub(crate) fn parse_java_double(s: &str) -> Option<f64> {
    let trimmed = s.trim_matches(|c: char| c <= ' ');
    let body = trimmed
        .strip_suffix(['d', 'D', 'f', 'F'])
        .unwrap_or(trimmed);

    body.parse::<f64>().ok()
}

fn parse_us_number_prefix(s: &str) -> Option<f64> {
    if s.starts_with("NaN") {
        return Some(f64::NAN);
    }

    let (negative, rest) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s),
    };

    if rest.starts_with('\u{221e}') {
        return Some(if negative {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        });
    }

    let mut number = String::from(if negative { "-" } else { "" });
    let mut digit_seen = false;
    let mut in_fraction = false;

    for c in rest.chars() {
        match c {
            '0'..='9' => {
                number.push(c);
                digit_seen = true;
            }
            ',' if digit_seen && !in_fraction => {}
            '.' if !in_fraction => {
                number.push(c);
                in_fraction = true;
            }
            _ => break,
        }
    }

    if !digit_seen {
        return None;
    }

    number.parse::<f64>().ok()
}
