// ported from: management/HeadlessBoardManager.java, core/BoardSettingsApplier.java

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::rules::differential_pair_detector;
use oxitrace_board::structure::Unit;

use crate::settings::{DEFAULT_COPPER_TO_EDGE_CLEARANCE_UM, RouterSettings};

fn valid_um(value: Option<f64>) -> Option<f64> {
    value.filter(|v| v.is_finite() && *v >= 0.0)
}

fn apply_via_in_pad_auto_detection(board: &mut BasicBoard, settings: &mut RouterSettings) {
    if settings.via_in_pad.is_none() || settings.via_touching_pad.is_none() {
        let (in_pad_detected, touching_detected) = board.detect_via_in_pad();

        if settings.via_in_pad.is_none() {
            if in_pad_detected && settings.via_touching_pad != Some(false) {
                settings.via_in_pad = Some(true);
                settings.via_touching_pad.get_or_insert(true);
            } else if touching_detected && settings.via_touching_pad.is_none() {
                settings.via_in_pad = Some(false);
                settings.via_touching_pad = Some(true);
            } else {
                settings.via_in_pad = Some(false);
            }
        }

        settings.via_touching_pad.get_or_insert(touching_detected);
    }

    board.rules.set_via_in_pad(
        settings.via_in_pad == Some(true),
        settings.via_touching_pad == Some(true),
    );
}

fn apply_plane_nets(board: &mut BasicBoard, settings: &RouterSettings) {
    for name in settings.plane_nets.iter().map(|n| n.trim()) {
        if name.is_empty() {
            continue;
        }

        let numbers: Vec<i32> = board
            .rules
            .nets
            .get_by_name(name)
            .iter()
            .map(|net| net.net_number)
            .collect();

        for number in numbers {
            if let Some(net) = board.rules.nets.get_mut(number) {
                net.set_contains_plane(true);
            }
        }
    }
}

pub fn apply_router_settings_for_loaded_board(
    board: &mut BasicBoard,
    settings: &mut RouterSettings,
) {
    settings.set_layer_count(board.layer_count().max(0) as usize);
    settings.apply_board_specific_optimizations(board);
    settings.apply_net_class_exclusions(board);

    if let Some(um) = valid_um(settings.copper_to_edge_clearance_um) {
        let uses_default_value = (um - DEFAULT_COPPER_TO_EDGE_CLEARANCE_UM).abs() < 1e-9;
        board.apply_copper_to_edge_clearance(um, uses_default_value);
    }

    if let Some(um) = valid_um(settings.hole_clearance_um) {
        let clearance = board.communication.physical_to_board(um, Unit::Um).round() as i32;
        let changed = clearance != board.rules.hole_clearance();
        board.rules.set_hole_clearance(clearance);

        if changed {
            board.reinsert_tree_items();
        }
    }

    if let Some(um) = valid_um(settings.hole_to_hole_um) {
        let value = (board.communication.physical_to_board(um, Unit::Um) + 0.5).floor() as i32;
        board.rules.set_min_hole_to_hole(value);
    }

    if let Some(exact_copper) = settings.exact_copper {
        board.rules.set_exact_copper(exact_copper);
    }

    apply_via_in_pad_auto_detection(board, settings);
    apply_plane_nets(board, settings);

    if let Some(as_obstacle) = settings.plane_as_obstacle {
        board.change_plane_as_obstacle(as_obstacle);
    }

    if let Some(tolerance) = valid_um(settings.clearance_tolerance_um) {
        board.rules.clearance_tolerance_um = tolerance;
    }

    let resolution = f64::from(board.communication.resolution.max(1));
    let mm_to_board_scale = Unit::scale(resolution, Unit::Mm, board.communication.unit);
    board
        .rules
        .init_default_meander_constraints(mm_to_board_scale);
}

pub fn apply_immediate_post_load_processing(board: &mut BasicBoard) {
    post_load_connectivity(board, false);
}

fn post_load_connectivity(board: &mut BasicBoard, kicad_board: bool) {
    board.expand_bounding_box_to_include_all_items();
    board.reduce_nets_of_route_items();

    if !kicad_board {
        board.connect_netless_pads_to_their_footprints_net();
    }

    board.cluster_net_ties();
    differential_pair_detector::detect_and_register(&mut board.rules);
}

pub fn prepare_loaded_board(board: &mut BasicBoard, settings: &mut RouterSettings) {
    apply_router_settings_for_loaded_board(board, settings);
    apply_immediate_post_load_processing(board);
}

pub fn prepare_loaded_kicad_board(board: &mut BasicBoard, settings: &mut RouterSettings) {
    apply_router_settings_for_loaded_board(board, settings);
    post_load_connectivity(board, true);
}
