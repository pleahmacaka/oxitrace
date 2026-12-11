// ported from: io/specctra/DsnWriter.java

use oxitrace_board::facade::BasicBoard;

use crate::parser::{self, ParserInfo};
use crate::write_scope_parameter::WriteScopeParameter;
use crate::{library, network, package, part_library, resolution, structure, wiring};

pub fn write_dsn(
    board: &BasicBoard,
    parser_info: &ParserInfo,
    design_name: &str,
    compat_mode: bool,
) -> Vec<u8> {
    let mut p = WriteScopeParameter::new(board, &parser_info.string_quote, compat_mode);
    let communication = &board.communication;

    p.file.start_scope_with(false);
    p.file.write("pcb ");
    p.write_identifier(design_name);
    parser::write_scope(&mut p.file, parser_info, &p.identifier, false);
    resolution::write_scope(&mut p.file, communication.unit, communication.resolution);
    p.file.new_line();
    p.file.write(&format!("(unit {})", communication.unit));
    structure::write_scope(&mut p);
    write_placement_scope(&mut p);
    library::write_scope(&mut p);
    part_library::write_scope(&mut p);
    network::write_scope(&mut p);
    wiring::write_scope(&mut p);
    p.file.end_scope();

    p.file.into_bytes()
}

fn write_placement_scope(p: &mut WriteScopeParameter) {
    let board = p.board;

    p.file.start_scope();
    p.file.write("placement");

    if board.components.flip_style_rotate_first() {
        p.file.new_line();
        p.file.write("(place_control (flip_style rotate_first))");
    }

    if let Some(packages) = &board.library.packages {
        for package_id in 1..=packages.count() as i32 {
            package::write_placement_scope(p, packages.get(package_id));
        }
    }

    p.file.end_scope();
}
