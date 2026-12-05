mod json_reader;
mod json_writer;
mod pcb_file;

use std::path::{Path, PathBuf};

use oxitrace_board::facade::BasicBoard;
use oxitrace_io::BoardReadResult;
use oxitrace_io::kicad::read_board;

pub const DESIGNS: [&str; 6] = [
    "Issue368-CorneyIslandWireless_input_design.json",
    "Issue733-kicad_complex_hierarchy_input_design.json",
    "Issue733-kicad_interf_u_input_design.json",
    "Issue649-kicad_ecc83-pp_input_board_v1.json",
    "Issue649-kicad_ecc83-pp_input_board_v2.json",
    "Issue787-kicad-ipc/dev-board-ipc.json",
];

pub fn fixture(name: &str) -> Vec<u8> {
    let path: PathBuf = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../vendor/freerouting/fixtures")
        .join(name);

    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

pub fn load(bytes: &[u8]) -> Box<BasicBoard> {
    match read_board(bytes, None) {
        BoardReadResult::Success { board, .. } => board,
        BoardReadResult::OutlineMissing { .. } => panic!("outline missing"),
        BoardReadResult::ParseError { location, detail } => panic!("{location}: {detail}"),
    }
}

pub fn count(board: &BasicBoard, pick: fn(&oxitrace_board::items::Item) -> bool) -> usize {
    board.items().filter(|i| pick(i)).count()
}
