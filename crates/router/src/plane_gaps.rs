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

pub fn avoid_plane_gaps(
    board: &mut BasicBoard,
    settings: &RouterSettings,
    nets: &BTreeSet<i32>,
) -> usize {
    let before = crossings(board, nets);

    if before.is_empty() {
        return 0;
    }

    let clearance_class = board.rules.clearance_matrix.get_no("default").unwrap_or(1);
    let all_nets: Vec<i32> = board
        .rules
        .nets
        .all()
        .iter()
        .map(|n| n.net_number)
        .collect();
    let mut moved = 0;

    for (&net, &crossed) in &before {
        let snapshot = board.deep_copy();
        let open = open_count(board, net);
        let keep: Vec<i32> = all_nets.iter().copied().filter(|&n| n != net).collect();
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

        let still = crossings(board, &BTreeSet::from([net]));

        if open_count(board, net) > open || still.get(&net).copied().unwrap_or_default() >= crossed
        {
            *board = snapshot;
        } else {
            moved += 1;
        }
    }

    moved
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

fn open_count(board: &BasicBoard, net: i32) -> i32 {
    incomplete_counts(board).get(&net).copied().unwrap_or(0)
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
