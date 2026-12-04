mod board_json;
mod java_format;
mod json_reader;
mod json_writer;
mod net_class_names;

pub use board_json::{
    ComponentJson, ConductionAreaJson, CustomClearanceRuleJson, KiCadBoardJson, LayerJson,
    NetClassJson, NetJson, OutlineJson, PadJson, Point2D, TraceJson, ViaJson,
};
pub use json_reader::{BOARD_EDGE_CLEARANCE_CLASS_NAME, import_session, read_board};
pub use json_writer::{write, write_json};
pub use net_class_names::{KICAD_DSN_DEFAULT, is_kicad_default_net_class_name};

pub fn is_json_payload(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| *b == b'{')
}
