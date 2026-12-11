mod autoroute_settings;
mod circuit;
mod component;
mod component_placement;
mod coordinate_transform;
mod dsn_file;
mod dsn_reader;
mod dsn_writer;
mod identifier_type;
mod indent_file_writer;
mod java_double;
mod keyword;
pub mod kicad;
mod kicad_round_rect_pad;
mod lexer;
mod library;
mod net;
mod net_class;
mod net_list;
mod network;
mod package;
mod parser;
mod part_library;
mod place_control;
mod plane;
mod polygon_wire_scan;
mod read_scope_parameter;
mod resolution;
mod rule;
mod rules_reader;
mod rules_writer;
mod scope_keyword;
mod ses_numbers;
mod ses_reader;
mod ses_trace_path;
mod ses_writer;
mod session_to_fusion;
mod shape;
mod structure;
mod wiring;
mod write_scope_parameter;

pub use autoroute_settings::{
    AutorouteSettings, LayerSettings as AutorouteLayerSettings, RulesAutorouteSettings,
    RulesLayerSettings,
};
pub use dsn_reader::{BoardReadResult, read_board};
pub use dsn_writer::write_dsn;

pub use coordinate_transform::CoordinateTransform;
pub use dsn_file::{
    CLASS_CLEARANCE_SEPARATOR, read_float_scope, read_integer_scope, read_on_off_scope,
    read_string_list_scope, read_string_scope,
};
pub use keyword::Keyword;
pub use lexer::{LexState, Lexer, Token};
pub use parser::{ParserInfo, WriteResolution, read_parser_scope};
pub use polygon_wire_scan::nets_by_layer;
pub use rules_reader::{read_rules, read_rules_router_settings};
pub use rules_writer::write_rules;
pub use scope_keyword::{read_scope, skip_scope};
pub use ses_reader::replace_routes_with_session;
pub use ses_writer::{SesError, write_ses};
pub use session_to_fusion::write_scr;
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
