// ported from: io/specctra/parser/SessionToFusion.java

use std::sync::Arc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::library::ConvexShape;
use oxitrace_board::structure::Unit;
use oxitrace_geometry::TileShape;

use crate::DsnError;
use crate::coordinate_transform::CoordinateTransform;
use crate::dsn_file::strip_dot_digits;
use crate::keyword::Keyword;
use crate::kicad::java_format;
use crate::lexer::{LexState, Lexer, Token, parse_java_double};
use crate::scope_keyword::skip_scope;
use crate::shape::{Layer, LayerStructure, Shape};

struct SessionToFusion<'a> {
    lexer: Lexer,
    out: String,
    board: &'a BasicBoard,
    layer_structure: LayerStructure,
    unit: Unit,
    session_file_scale_denominator: f64,
    board_scale_factor: f64,
}

pub fn write_scr(session: &[u8], board: &BasicBoard) -> Option<Vec<u8>> {
    let communication = &board.communication;
    let transform =
        CoordinateTransform::new(communication.dsn_scale_factor.unwrap_or(1.0), 0.0, 0.0);
    let layer_structure = LayerStructure::new(
        board
            .layer_structure
            .layers
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let mut layer = Layer::new(&l.name, i as i32, l.is_signal);
                layer.z_mm = l.z_mm;

                Arc::new(layer)
            })
            .collect(),
    );
    let mut converter = SessionToFusion {
        lexer: Lexer::from_bytes(session),
        out: String::new(),
        board,
        layer_structure,
        unit: communication.unit,
        session_file_scale_denominator: f64::from(communication.resolution),
        board_scale_factor: transform.board_to_dsn(1.0),
    };

    match converter.process_session_scope() {
        Ok(true) => Some(converter.out.into_bytes()),
        _ => None,
    }
}

impl SessionToFusion<'_> {
    fn process_session_scope(&mut self) -> Result<bool, DsnError> {
        let mut next_token = Token::Eof;

        for i in 0..3 {
            next_token = self.lexer.next_token()?;

            let keyword_ok = match i {
                0 => next_token.is(Keyword::OpenBracket),
                1 => {
                    let ok = next_token.is(Keyword::Session);
                    self.lexer.yybegin(LexState::Name);
                    ok
                }
                _ => true,
            };

            if !keyword_ok {
                return Ok(false);
            }
        }

        let fusion_unit = match self.unit {
            Unit::Um => "MIC".to_string(),
            unit => unit.to_string().to_uppercase(),
        };

        self.out.push_str(&format!("GRID {fusion_unit};\n"));
        self.out.push_str("SET WIRE_BEND 2;\n");
        self.out.push_str("SET OPTIMIZING OFF;\n");

        for i in 0..self.board.layer_count() {
            let layer = self.fusion_layer(i);
            self.out.push_str(&format!("LAYER {layer};\n"));
        }

        self.out.push_str("LAYER 17;\n");
        self.out.push_str("LAYER 18;\n");
        self.out.push_str("LAYER 19;\n");

        let bounds = self.board.bounding_box;
        let scale = self.board_scale_factor as f32;
        let corner = |v: i32| f64::from(scale * (v as f32));
        let min_x = corner(bounds.ll.x - 1);
        let min_y = corner(bounds.ll.y - 1);
        let max_x = corner(bounds.ur.x + 1);
        let max_y = corner(bounds.ur.y + 1);

        self.out.push_str(&format!(
            "GROUP ({} {}) ({} {});\n",
            format_coordinate(min_x),
            format_coordinate(min_y),
            format_coordinate(max_x),
            format_coordinate(max_y)
        ));
        self.out.push_str("RIPUP;\n");

        loop {
            let prev_token = next_token;
            next_token = self.lexer.next_token()?;

            match next_token {
                Token::Eof => return Ok(true),
                Token::Keyword(Keyword::ClosedBracket) => break,
                _ => {}
            }

            if !prev_token.is(Keyword::OpenBracket) {
                continue;
            }

            if next_token.is(Keyword::Routes) {
                if !self.process_routes_scope()? {
                    return Ok(false);
                }
            } else {
                skip_scope(&mut self.lexer);
            }
        }

        self.out.push_str("RATSNEST;\n");

        Ok(true)
    }

    fn process_routes_scope(&mut self) -> Result<bool, DsnError> {
        self.process_sub_scopes(Keyword::NetworkOut, Self::process_network_scope)
    }

    fn process_network_scope(&mut self) -> Result<bool, DsnError> {
        self.process_sub_scopes(Keyword::Net, Self::process_net_scope)
    }

    fn process_sub_scopes(
        &mut self,
        keyword: Keyword,
        process: fn(&mut Self) -> Result<bool, DsnError>,
    ) -> Result<bool, DsnError> {
        let mut result = true;
        let mut next_token = Token::Eof;

        loop {
            let prev_token = next_token;
            next_token = self.lexer.next_token()?;

            match next_token {
                Token::Eof => return Ok(false),
                Token::Keyword(Keyword::ClosedBracket) => break,
                _ => {}
            }

            if !prev_token.is(Keyword::OpenBracket) {
                continue;
            }

            if next_token.is(keyword) {
                result = process(self)?;
            } else {
                skip_scope(&mut self.lexer);
            }
        }

        Ok(result)
    }

    fn process_net_scope(&mut self) -> Result<bool, DsnError> {
        let mut next_token = self.lexer.next_token()?;
        let Token::Str(net_name) = &next_token else {
            return Ok(false);
        };
        let net_name = net_name.clone();
        self.lexer.set_scope_identifier(&net_name);

        loop {
            let prev_token = next_token;
            next_token = self.lexer.next_token()?;

            match next_token {
                Token::Eof => return Ok(true),
                Token::Keyword(Keyword::ClosedBracket) => break,
                _ => {}
            }

            if !prev_token.is(Keyword::OpenBracket) {
                continue;
            }

            let ok = if next_token.is(Keyword::Wire) {
                self.process_wire_scope(&net_name)?
            } else if next_token.is(Keyword::Via) {
                self.process_via_scope(&net_name)?
            } else {
                skip_scope(&mut self.lexer);
                true
            };

            if !ok {
                return Ok(false);
            }
        }

        Ok(true)
    }

    fn process_wire_scope(&mut self, net_name: &str) -> Result<bool, DsnError> {
        let mut wire_path = None;
        let mut next_token = Token::Eof;

        loop {
            let prev_token = next_token;
            next_token = self.lexer.next_token()?;

            match next_token {
                Token::Eof => return Ok(false),
                Token::Keyword(Keyword::ClosedBracket) => break,
                _ => {}
            }

            if !prev_token.is(Keyword::OpenBracket) {
                continue;
            }

            if next_token.is(Keyword::PolygonPath) {
                wire_path =
                    Shape::read_polygon_path_scope(&mut self.lexer, Some(&self.layer_structure))?;
            } else {
                skip_scope(&mut self.lexer);
            }
        }

        let Some(wire_path) = wire_path else {
            return Ok(true);
        };
        let layer_index = self.layer_structure.get_no(&wire_path.layer.name);
        let layer = if layer_index >= 0 {
            self.fusion_layer(layer_index)
        } else {
            self.fusion_layer_name(&wire_path.layer.name, -1)
        };
        let denominator = self.session_file_scale_denominator;

        self.out.push_str(&format!("CHANGE LAYER {layer};\n"));
        self.out.push_str(&format!(
            "WIRE '{net_name}' {} (",
            format_coordinate(wire_path.width / denominator)
        ));

        let coordinates = &wire_path.coordinate_arr;

        for (i, value) in coordinates.iter().enumerate() {
            self.out.push_str(&format_coordinate(value / denominator));

            if i % 2 == 0 {
                self.out.push(' ');
            } else if i == coordinates.len() - 1 {
                self.out.push(')');
            } else {
                self.out.push_str(") (");
            }
        }

        self.out.push_str(";\n");

        Ok(true)
    }

    fn process_via_scope(&mut self, net_name: &str) -> Result<bool, DsnError> {
        let Token::Str(padstack_name) = self.lexer.next_token()? else {
            return Ok(false);
        };
        self.lexer.set_scope_identifier(&padstack_name);

        let mut location = [0.0; 2];

        for value in &mut location {
            match self.lexer.next_token()? {
                Token::Double(d) => *value = d,
                Token::Int(i) => *value = f64::from(i),
                _ => return Ok(false),
            }
        }

        let mut next_token = self.lexer.next_token()?;

        while next_token.is(Keyword::OpenBracket) {
            skip_scope(&mut self.lexer);
            next_token = self.lexer.next_token()?;
        }

        if !next_token.is(Keyword::ClosedBracket) {
            return Ok(false);
        }

        let Some(padstacks) = &self.board.library.padstacks else {
            return Ok(false);
        };
        let Some(padstack) = padstacks
            .get_by_name(&padstack_name)
            .or_else(|| padstacks.get_by_name(&strip_dot_digits(&padstack_name)))
        else {
            return Ok(false);
        };
        let Some(via_shape) = padstack.shape(padstack.from_layer()) else {
            return Ok(false);
        };
        let via_diameter = via_shape.max_width() * self.board_scale_factor;
        let drill_from_name = padstack
            .name
            .split('$')
            .nth(1)
            .filter(|part| parse_java_double(part).is_some_and(|d| d.is_finite() && d > 0.0));
        let drill_string = match drill_from_name {
            Some(part) => part.to_string(),
            None => {
                let mut drill = padstack.drill_radius() * 2.0 * self.board_scale_factor;

                if drill <= 0.0 {
                    drill = via_diameter * 0.5;
                }

                if drill <= 0.0 {
                    drill = 0.1;
                }

                format_coordinate(drill)
            }
        };
        let shape_name = match via_shape {
            ConvexShape::Circle(_) => " round ",
            ConvexShape::Tile(TileShape::Octagon(_)) => " octagon ",
            ConvexShape::Tile(_) => " square ",
        };

        self.out
            .push_str(&format!("CHANGE DRILL {drill_string};\n"));
        self.out.push_str(&format!(
            "VIA '{net_name}' {}{shape_name}",
            format_coordinate(via_diameter)
        ));

        let is_through_via =
            padstack.from_layer() <= 0 && padstack.to_layer() >= self.board.layer_count() - 1;

        if !is_through_via {
            let from = self.fusion_layer(padstack.from_layer());
            let to = self.fusion_layer(padstack.to_layer());

            self.out.push_str(&format!("{from}-{to} "));
        }

        let denominator = self.session_file_scale_denominator;

        self.out.push_str(&format!(
            "({} {});\n",
            format_coordinate(location[0] / denominator),
            format_coordinate(location[1] / denominator)
        ));

        Ok(true)
    }

    fn fusion_layer(&self, layer_index: i32) -> String {
        let Some(layer) = usize::try_from(layer_index)
            .ok()
            .and_then(|i| self.layer_structure.layers.get(i))
        else {
            return "0".to_string();
        };

        self.fusion_layer_name(&layer.name, layer_index)
    }

    fn fusion_layer_name(&self, layer_name: &str, layer_index: i32) -> String {
        let raw_name = layer_name
            .split('#')
            .next()
            .unwrap_or_default()
            .trim_matches(|c: char| c <= ' ');

        if !raw_name.is_empty() && raw_name.bytes().all(|b| b.is_ascii_digit()) {
            return raw_name.to_string();
        }

        if raw_name.eq_ignore_ascii_case("Top") || raw_name.eq_ignore_ascii_case("F.Cu") {
            return "1".to_string();
        }

        if raw_name.eq_ignore_ascii_case("Bottom") || raw_name.eq_ignore_ascii_case("B.Cu") {
            return "16".to_string();
        }

        let lower = raw_name.to_lowercase();

        if lower.starts_with("route") || lower.starts_with("in") {
            let number: String = raw_name.chars().filter(char::is_ascii_digit).collect();

            if !number.is_empty() {
                return number;
            }
        }

        if layer_index >= 0 && layer_index as usize == self.layer_structure.layers.len() - 1 {
            return "16".to_string();
        }

        (layer_index + 1).to_string()
    }
}

fn format_coordinate(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }

    let text = java_format::fixed(value, 6);
    let text = text.trim_end_matches('0').trim_end_matches('.');

    if text.is_empty() {
        "0".to_string()
    } else {
        text.to_string()
    }
}
