use oxitrace_board::facade::BasicBoard;
use oxitrace_board::rules::ItemClass;
use oxitrace_board::structure::{FixedState, Unit};
use oxitrace_geometry::java::round_i32;
use oxitrace_geometry::{IntPoint, Point, Polygon, Polyline};

use crate::keyword::Keyword;
use crate::lexer::{Lexer, Token};
use crate::parser::{ParserInfo, read_parser_scope};
use crate::scope_keyword::skip_scope;
use crate::ses_numbers::session_scale;
use crate::wiring::{calc_fixed, item_class_index};

struct Wire {
    layer: String,
    width: f64,
    coordinates: Vec<f64>,
    fixed: FixedState,
}

struct Reader<'a> {
    board: &'a mut BasicBoard,
    lexer: Lexer,
    scale: f64,
    net: Option<(i32, usize)>,
    wires: Vec<(Wire, (i32, usize))>,
}

pub fn replace_routes_with_session(board: &mut BasicBoard, ses: &[u8]) -> Result<(), String> {
    let routed: Vec<i32> = board
        .items()
        .filter(|i| (i.is_via() || i.trace().is_some()) && !i.fixed_state.is_fix())
        .map(|i| i.id)
        .collect();

    for id in routed {
        board.set_fixed_state(id, FixedState::Unfixed);
        board.remove_item(id);
    }

    let mut reader = Reader {
        board,
        lexer: Lexer::from_bytes(ses),
        scale: 1.0,
        net: None,
        wires: Vec::new(),
    };

    reader.read().map_err(|e| format!("session: {e}"))?;

    for (wire, net) in std::mem::take(&mut reader.wires) {
        reader.insert_wire(&wire, net);
    }

    Ok(())
}

impl Reader<'_> {
    fn read(&mut self) -> Result<(), crate::DsnError> {
        let mut prev = Token::Eof;

        loop {
            let token = self.lexer.next_token()?;

            if token == Token::Eof {
                return Ok(());
            }

            if prev.is(Keyword::OpenBracket) {
                match token {
                    Token::Keyword(Keyword::ResolutionScope) => self.read_resolution()?,
                    Token::Keyword(Keyword::ParserScope) => {
                        read_parser_scope(&mut self.lexer, &mut ParserInfo::default())?;
                    }
                    Token::Keyword(Keyword::Net) => self.read_net()?,
                    Token::Keyword(Keyword::Wire) => self.read_wire()?,
                    Token::Keyword(Keyword::Via) => self.read_via()?,
                    Token::Keyword(Keyword::LibraryScope | Keyword::PlacementScope) => {
                        skip_scope(&mut self.lexer);
                    }
                    _ => {}
                }
            }

            prev = token;
        }
    }

    fn read_resolution(&mut self) -> Result<(), crate::DsnError> {
        let unit = match self.lexer.next_token()? {
            Token::Str(name) => Unit::from_string(&name),
            _ => None,
        };
        let resolution = self.lexer.next_token()?;

        if let (Some(unit), Token::Int(resolution)) = (unit, resolution)
            && let Ok(scale) = session_scale(self.board, unit, resolution)
        {
            self.scale = scale.to_f64();
        }

        self.lexer.next_token()?;

        Ok(())
    }

    fn read_net(&mut self) -> Result<(), crate::DsnError> {
        let name = self.lexer.next_string();
        self.net = self
            .board
            .rules
            .nets
            .get_by_name(&name)
            .first()
            .map(|n| (n.net_number, n.net_class()));

        Ok(())
    }

    fn read_wire(&mut self) -> Result<(), crate::DsnError> {
        let mut wire = None;
        let mut fixed = FixedState::Unfixed;
        let mut prev = Token::Eof;

        loop {
            let token = self.lexer.next_token()?;

            match &token {
                Token::Eof | Token::Keyword(Keyword::ClosedBracket) => break,
                Token::Keyword(Keyword::PolygonPath) if prev.is(Keyword::OpenBracket) => {
                    wire = Some(self.read_path()?);
                }
                Token::Keyword(Keyword::Type) if prev.is(Keyword::OpenBracket) => {
                    fixed = calc_fixed(&mut self.lexer)?;
                }
                Token::Keyword(_) if prev.is(Keyword::OpenBracket) => {
                    skip_scope(&mut self.lexer);
                }
                _ => {}
            }

            prev = token;
        }

        if let (Some(mut wire), Some(net)) = (wire, self.net) {
            wire.fixed = fixed;
            self.wires.push((wire, net));
        }

        Ok(())
    }

    fn read_path(&mut self) -> Result<Wire, crate::DsnError> {
        let layer = self.lexer.next_string();
        let mut values = Vec::new();

        loop {
            match self.lexer.next_token()? {
                Token::Eof | Token::Keyword(Keyword::ClosedBracket) => break,
                token => values.extend(token.number()),
            }
        }

        let width = values.first().copied().unwrap_or_default();
        let coordinates = values.get(1..).unwrap_or_default().to_vec();

        Ok(Wire {
            layer,
            width,
            coordinates,
            fixed: FixedState::Unfixed,
        })
    }

    fn read_via(&mut self) -> Result<(), crate::DsnError> {
        let Token::Str(padstack) = self.lexer.next_token()? else {
            return Ok(());
        };
        let x = self.lexer.next_token()?.number();
        let y = self.lexer.next_token()?.number();
        let mut fixed = FixedState::Unfixed;
        let mut prev = Token::Eof;

        loop {
            let token = self.lexer.next_token()?;

            match &token {
                Token::Eof | Token::Keyword(Keyword::ClosedBracket) => break,
                Token::Keyword(Keyword::Type) if prev.is(Keyword::OpenBracket) => {
                    fixed = calc_fixed(&mut self.lexer)?;
                }
                Token::Keyword(_) if prev.is(Keyword::OpenBracket) => {
                    skip_scope(&mut self.lexer);
                }
                _ => {}
            }

            prev = token;
        }

        let (Some(x), Some(y), Some((net, net_class))) = (x, y, self.net) else {
            return Ok(());
        };
        let Some(padstack) = self
            .board
            .library
            .padstacks
            .as_ref()
            .and_then(|p| p.get_by_name(&padstack))
            .cloned()
        else {
            return Ok(());
        };
        let clearance = item_class_index(&self.board.rules, net_class, ItemClass::Via).max(0);

        self.board.insert_via(
            padstack.id,
            self.to_board(x, y),
            &[net],
            clearance as usize,
            fixed,
            padstack.attach_allowed,
        );

        Ok(())
    }

    fn insert_wire(&mut self, wire: &Wire, (net, net_class): (i32, usize)) {
        let Some(layer) = self
            .board
            .layer_structure
            .layers
            .iter()
            .position(|l| l.name == wire.layer)
        else {
            return;
        };
        let corners: Vec<Point> = wire
            .coordinates
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| Point::Int(self.to_board(c[0], c[1])))
            .collect();
        let polygon = Polygon::new(&corners);

        if polygon.corner_array().len() < 2 {
            return;
        }

        let Ok(polyline) = Polyline::from_polygon(&polygon) else {
            return;
        };
        let clearance = item_class_index(&self.board.rules, net_class, ItemClass::Trace).max(0);

        self.board.insert_trace_without_cleaning(
            polyline,
            layer as i32,
            round_i32(wire.width * self.scale / 2.0),
            &[net],
            clearance as usize,
            wire.fixed,
        );
    }

    fn to_board(&self, x: f64, y: f64) -> IntPoint {
        IntPoint::new(round_i32(x * self.scale), round_i32(y * self.scale))
    }
}
