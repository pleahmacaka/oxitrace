mod coordinate_transform;
mod dsn_file;
mod keyword;
mod lexer;
mod parser;
mod polygon_wire_scan;
mod scope_keyword;
mod shape;

pub use coordinate_transform::CoordinateTransform;
pub use dsn_file::{
    CLASS_CLEARANCE_SEPARATOR, read_float_scope, read_integer_scope, read_on_off_scope,
    read_string_list_scope, read_string_scope,
};
pub use keyword::Keyword;
pub use lexer::{LexState, Lexer, Token};
pub use parser::{ParserInfo, WriteResolution, read_parser_scope};
pub use polygon_wire_scan::nets_by_layer;
pub use scope_keyword::{read_scope, skip_scope};
pub use shape::{
    Circle, Layer, LayerStructure, Polygon, PolygonPath, PolylinePath, ReadAreaScopeResult,
    Rectangle, Shape,
};

#[derive(Clone, Debug, PartialEq)]
pub enum DsnError {
    NumberFormat(String),
    NullShape,
}

impl std::fmt::Display for DsnError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DsnError::NumberFormat(text) => write!(f, "for input string: \"{text}\""),
            DsnError::NullShape => write!(f, "area contains an unreadable shape"),
        }
    }
}

impl std::error::Error for DsnError {}
