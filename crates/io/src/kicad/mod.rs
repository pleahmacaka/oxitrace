mod board_json;
pub(crate) mod java_format;
mod json_reader;
mod json_writer;
mod kicad_project;
mod net_class_names;
mod pcb_file;
mod sexpr;

pub use board_json::{
    ComponentJson, ConductionAreaJson, CustomClearanceRuleJson, KiCadBoardJson, LayerJson,
    NetClassJson, NetJson, OutlineJson, PadJson, Point2D, TraceJson, ViaJson,
};
pub use json_reader::{BOARD_EDGE_CLEARANCE_CLASS_NAME, import_session, read_board};
pub use json_writer::{write, write_json};
pub use kicad_project::{KiCadProject, ProjectNetClass};
pub use net_class_names::{KICAD_DSN_DEFAULT, is_kicad_default_net_class_name};
pub use pcb_file::{
    PadPrimitive, append_routing, arc_points, is_kicad_pcb, pad_offset, pad_rotation,
    primitive_outlines, read_kicad_pcb,
};
pub use sexpr::{Sexpr, SexprNode};

pub fn is_json_payload(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| *b == b'{')
}
