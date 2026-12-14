use std::collections::{BTreeMap, BTreeSet};

use oxitrace_board::facade::{BasicBoard, ObstacleKind};
use oxitrace_board::items::ItemSet;
use oxitrace_board::return_path::{plane_gap_keepouts, return_path_report};
use oxitrace_board::structure::FixedState;

use crate::autoroute_attempt_result::AutorouteAttemptState;
use crate::net_incompletes::{all_airlines, incomplete_counts};
use crate::pipeline::{ConnectionAttempt, ConnectionRouter};
use crate::settings::RouterSettings;

const MAX_ROUTE_ATTEMPTS: usize = 64;
const MAX_PASSES: usize = 3;

pub fn avoid_plane_gaps(
    board: &mut BasicBoard,
    settings: &RouterSettings,
    nets: &BTreeSet<i32>,
    return_via_mm: f64,
) -> usize {
    let all_nets: Vec<i32> = board
        .rules
        .nets
        .all()
        .iter()
        .map(|n| n.net_number)
        .collect();
    let mut moved = BTreeSet::new();

    for _ in 0..MAX_PASSES {
        let mut progress = false;

        for (net, crossed) in crossings(board, nets) {
            if move_off_gaps(
                board,
                settings,
                nets,
                return_via_mm,
                net,
                crossed,
                &all_nets,
            ) {
                moved.insert(net);
                progress = true;
            }
        }

        if !progress {
            break;
        }
    }

    moved.len()
}

fn move_off_gaps(
    board: &mut BasicBoard,
    settings: &RouterSettings,
    nets: &BTreeSet<i32>,
    return_via_mm: f64,
    net: i32,
    crossed: (usize, f64),
    all_nets: &[i32],
) -> bool {
    let open_before = incomplete_counts(board);
    let open: i32 = open_before.values().sum();
    let (total, splits) = return_path_issues(board, nets, return_via_mm);

    for variant in via_cost_variants(settings) {
        let snapshot = board.deep_copy();
        reroute(board, &variant, net, all_nets);
        reconnect(board, settings, &open_before, all_nets);

        let still = crossings(board, &BTreeSet::from([net]))
            .get(&net)
            .copied()
            .unwrap_or_default();

        if still >= crossed {
            *board = snapshot;

            return false;
        }

        let (total_after, splits_after) = return_path_issues(board, nets, return_via_mm);

        if total_open(board) <= open && total_after < total && splits_after <= splits {
            return true;
        }

        *board = snapshot;
    }

    false
}

fn via_cost_variants(settings: &RouterSettings) -> [RouterSettings; 3] {
    let mut cheap = settings.clone();
    cheap.via_costs = (settings.via_costs / 4).max(1);
    let mut dear = settings.clone();
    dear.via_costs = settings.via_costs * 4;

    [settings.clone(), cheap, dear]
}

fn reroute(board: &mut BasicBoard, settings: &RouterSettings, net: i32, all_nets: &[i32]) {
    let clearance_class = board.rules.clearance_matrix.get_no("default").unwrap_or(1);
    let keep = all_except(all_nets, net);
    let keepouts: ItemSet = plane_gap_keepouts(board, net)
        .into_iter()
        .filter_map(|(layer, area)| {
            board.insert_simple_obstacle(
                ObstacleKind::Obstacle,
                Some(area),
                layer,
                clearance_class,
                FixedState::Unfixed,
            )
        })
        .map(|item| (item.key(), item))
        .collect();

    rip_net(board, net);
    route_net(board, settings, net, &keep);
    board.remove_items(&keepouts);
}

fn return_path_issues(
    board: &BasicBoard,
    nets: &BTreeSet<i32>,
    return_via_mm: f64,
) -> (usize, usize) {
    let report = return_path_report(board, nets, None, return_via_mm);

    let split_changes = report
        .layer_changes
        .iter()
        .filter(|c| c.return_nets.len() > 1)
        .count();

    (report.plane_crossings.len(), split_changes)
}

fn crossings(board: &BasicBoard, nets: &BTreeSet<i32>) -> BTreeMap<i32, (usize, f64)> {
    let numbers: BTreeMap<&str, i32> = board
        .rules
        .nets
        .all()
        .iter()
        .map(|n| (n.name.as_str(), n.net_number))
        .collect();
    let mut crossed = BTreeMap::new();

    for crossing in return_path_report(board, nets, None, 0.0).plane_crossings {
        if let Some(&net) = numbers.get(crossing.net.as_str()) {
            let entry: &mut (usize, f64) = crossed.entry(net).or_default();
            entry.0 += 1;
            entry.1 += crossing.uncovered_mm;
        }
    }

    crossed
}

fn reconnect(
    board: &mut BasicBoard,
    settings: &RouterSettings,
    before: &BTreeMap<i32, i32>,
    all_nets: &[i32],
) {
    let split: Vec<i32> = incomplete_counts(board)
        .into_iter()
        .filter(|(net, count)| *count > before.get(net).copied().unwrap_or(0))
        .map(|(net, _)| net)
        .collect();

    for net in split {
        route_net(board, settings, net, &all_except(all_nets, net));
    }
}

fn all_except(all_nets: &[i32], net: i32) -> Vec<i32> {
    all_nets.iter().copied().filter(|&n| n != net).collect()
}

fn total_open(board: &BasicBoard) -> i32 {
    incomplete_counts(board).values().sum()
}

fn rip_net(board: &mut BasicBoard, net: i32) {
    let items: ItemSet = board
        .items()
        .filter(|i| {
            (i.trace().is_some() || i.is_via()) && !i.is_user_fixed() && i.net_numbers == [net]
        })
        .map(|i| (i.key(), i.clone()))
        .collect();

    board.remove_items(&items);
}

fn route_net(board: &mut BasicBoard, settings: &RouterSettings, net: i32, keep: &[i32]) {
    let mut router = ConnectionRouter::new(board, settings.clone());

    for _ in 0..MAX_ROUTE_ATTEMPTS {
        let Some(airline) = all_airlines(board).into_iter().find(|a| a.net == net) else {
            return;
        };
        let Some(item) = board.item(airline.from_item.id).cloned() else {
            return;
        };
        let mut ripped = ItemSet::new();
        let mut attempt = ConnectionAttempt {
            item: &item,
            net_number: net,
            ripped_items: &mut ripped,
            ripup_costs: None,
            pass_no: 1,
            nets_not_to_rip: keep,
        };
        let result = router.route(board, &mut attempt);

        if matches!(
            result.state,
            AutorouteAttemptState::Failed | AutorouteAttemptState::InsertError
        ) {
            return;
        }
    }
}
