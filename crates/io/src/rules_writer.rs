// ported from: io/specctra/RulesWriter.java

use oxitrace_board::facade::BasicBoard;

use crate::autoroute_settings::{self, RulesAutorouteSettings};
use crate::parser::ParserInfo;
use crate::write_scope_parameter::WriteScopeParameter;
use crate::{library, network, rule, structure};

pub fn write_rules(
    board: &BasicBoard,
    parser_info: &ParserInfo,
    settings: Option<&RulesAutorouteSettings>,
    design_name: &str,
) -> Vec<u8> {
    let mut p = WriteScopeParameter::new(board, &parser_info.string_quote, false);

    p.file.start_scope();
    p.file.write("rules PCB ");
    p.file.write(design_name);
    structure::write_snap_angle(&mut p.file, board.rules.trace_angle_restriction());

    if let Some(settings) = settings {
        autoroute_settings::write_scope(
            &mut p.file,
            settings,
            &board.layer_structure,
            &p.identifier,
        );
    }

    rule::write_default_rule(&mut p, 0);

    if let Some(padstacks) = &board.library.padstacks {
        for padstack_id in 1..=padstacks.count() as i32 {
            let Some(padstack) = padstacks.get(padstack_id) else {
                continue;
            };

            if board.library.via_padstack_by_name(&padstack.name).is_some() {
                library::write_padstack_scope(&mut p, padstack);
            }
        }
    }

    network::write_via_infos(board, &mut p.file, &p.identifier);
    network::write_via_rules(&board.rules, &mut p.file, &p.identifier);
    network::write_net_classes(&mut p);
    p.file.end_scope();

    p.file.into_bytes()
}
