use std::collections::BTreeSet;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::return_path::{place_return_vias, return_path_report};
use oxitrace_protocol::{LayerChangeSummary, PlaneCrossingSummary, ReturnPathSummary};
use oxitrace_router::tune::matches_pattern;

pub const DEFAULT_RETURN_VIA_DISTANCE_MM: f64 = 2.0;

pub fn si_nets(board: &BasicBoard, patterns: &[String]) -> BTreeSet<i32> {
    board
        .rules
        .nets
        .all()
        .iter()
        .filter(|n| patterns.is_empty() || patterns.iter().any(|p| matches_pattern(p, &n.name)))
        .map(|n| n.net_number)
        .collect()
}

pub fn check_return_path(
    board: &mut BasicBoard,
    patterns: &[String],
    return_net: Option<&str>,
    place: bool,
    max_distance_mm: f64,
) -> Result<ReturnPathSummary, String> {
    let nets = si_nets(board, patterns);
    let return_net = return_net
        .map(|name| {
            board
                .rules
                .nets
                .get_by_name(name)
                .first()
                .map(|n| n.net_number)
                .ok_or_else(|| format!("no net named {name}"))
        })
        .transpose()?;
    let placed = match return_net {
        Some(net) if place => place_return_vias(board, &nets, net, max_distance_mm),
        _ => 0,
    };
    let report = return_path_report(board, &nets, return_net, max_distance_mm);

    Ok(ReturnPathSummary {
        rerouted: 0,
        placed,
        plane_crossings: report
            .plane_crossings
            .into_iter()
            .map(|c| PlaneCrossingSummary {
                net: c.net,
                trace: c.trace,
                layer: c.layer,
                reference_layer: c.reference_layer,
                reference_nets: c.reference_nets,
                uncovered_mm: c.uncovered_mm,
                location: c.location,
            })
            .collect(),
        layer_changes: report
            .layer_changes
            .into_iter()
            .map(|c| LayerChangeSummary {
                net: c.net,
                via: c.via,
                layers: c.layers,
                return_nets: c.return_nets,
                over_gap: c.over_gap,
                nearest_return_mm: c.nearest_return_mm,
                location: c.location,
            })
            .collect(),
        unavoidable: report.unavoidable,
    })
}
