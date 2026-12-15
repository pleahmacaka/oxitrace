use std::collections::{BTreeMap, BTreeSet};

use oxitrace_board::facade::{BasicBoard, ObstacleKind};
use oxitrace_board::items::ItemSet;
use oxitrace_board::return_path::{plane_gap_keepouts, return_path_report, split_via_keepouts};
use oxitrace_board::structure::FixedState;
use oxitrace_geometry::Area;

use crate::net_incompletes::{all_airlines, incomplete_counts};
use crate::pipeline::{ConnectionAttempt, ConnectionRouter};
use crate::settings::RouterSettings;

const MAX_ROUTE_ATTEMPTS: usize = 64;
const MAX_PASSES: usize = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
struct Issues {
    count: usize,
    uncovered_mm: f64,
    crossings: usize,
    split_vias: usize,
}

struct Pass<'a> {
    settings: &'a RouterSettings,
    nets: &'a BTreeSet<i32>,
    all_nets: Vec<i32>,
    via_keepouts: Vec<(i32, Area)>,
    return_via_mm: f64,
}

pub fn avoid_plane_gaps(
    board: &mut BasicBoard,
    settings: &RouterSettings,
    nets: &BTreeSet<i32>,
    return_via_mm: f64,
) -> usize {
    let pass = Pass {
        settings,
        nets,
        all_nets: board
            .rules
            .nets
            .all()
            .iter()
            .map(|n| n.net_number)
            .collect(),
        via_keepouts: split_via_keepouts(board),
        return_via_mm,
    };
    let mut moved = BTreeSet::new();

    for _ in 0..MAX_PASSES {
        let mut progress = false;

        for (net, crossed) in pass.issues(board) {
            let movable =
                crossed.crossings > 0 || crossed.split_vias > 0 && !pass.via_keepouts.is_empty();

            if movable && move_off_gaps(board, &pass, net, crossed) {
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

fn move_off_gaps(board: &mut BasicBoard, pass: &Pass, net: i32, crossed: Issues) -> bool {
    let open_before = incomplete_counts(board);
    let open: i32 = open_before.values().sum();
    let before = total(&pass.issues(board));
    let keep = all_except(&pass.all_nets, net);
    let keepouts: Vec<(ObstacleKind, i32, Area)> = plane_gap_keepouts(board, net)
        .into_iter()
        .map(|(layer, area)| (ObstacleKind::Obstacle, layer, area))
        .chain(
            pass.via_keepouts
                .iter()
                .map(|(layer, area)| (ObstacleKind::Via, *layer, area.clone())),
        )
        .collect();

    for variant in via_cost_variants(pass.settings) {
        let snapshot = board.deep_copy();
        let complete = reroute(board, &variant, net, &keep, &keepouts);
        reconnect(board, pass.settings, &open_before, &pass.all_nets);

        let after = pass.issues(board);
        let still = after.get(&net).copied().unwrap_or_default();

        if still < crossed && total_open(board) <= open && total(&after) < before {
            return true;
        }

        *board = snapshot;

        if complete && still >= crossed {
            return false;
        }
    }

    false
}

impl Pass<'_> {
    fn issues(&self, board: &BasicBoard) -> BTreeMap<i32, Issues> {
        let numbers: BTreeMap<&str, i32> = board
            .rules
            .nets
            .all()
            .iter()
            .map(|n| (n.name.as_str(), n.net_number))
            .collect();
        let report = return_path_report(board, self.nets, None, self.return_via_mm);
        let mut issues: BTreeMap<i32, Issues> = BTreeMap::new();

        for crossing in &report.plane_crossings {
            if let Some(&net) = numbers.get(crossing.net.as_str()) {
                let entry = issues.entry(net).or_default();
                entry.count += 1;
                entry.uncovered_mm += crossing.uncovered_mm;
                entry.crossings += 1;
            }
        }

        for change in &report.layer_changes {
            if let Some(&net) = numbers.get(change.net.as_str()) {
                let entry = issues.entry(net).or_default();
                entry.count += 1;

                if change.return_nets.len() > 1 {
                    entry.split_vias += 1;
                }
            }
        }

        issues
    }
}

fn total(issues: &BTreeMap<i32, Issues>) -> Issues {
    issues.values().fold(Issues::default(), |all, i| Issues {
        count: all.count + i.count,
        uncovered_mm: all.uncovered_mm + i.uncovered_mm,
        crossings: all.crossings + i.crossings,
        split_vias: all.split_vias + i.split_vias,
    })
}

fn via_cost_variants(settings: &RouterSettings) -> [RouterSettings; 3] {
    let mut cheap = settings.clone();
    cheap.via_costs = (settings.via_costs / 4).max(1);
    let mut dear = settings.clone();
    dear.via_costs = settings.via_costs * 4;

    [settings.clone(), cheap, dear]
}

fn reroute(
    board: &mut BasicBoard,
    settings: &RouterSettings,
    net: i32,
    keep: &[i32],
    keepouts: &[(ObstacleKind, i32, Area)],
) -> bool {
    let clearance_class = board.rules.clearance_matrix.get_no("default").unwrap_or(1);
    let keepouts: ItemSet = keepouts
        .iter()
        .filter_map(|(kind, layer, area)| {
            board.insert_simple_obstacle(
                *kind,
                Some(area.clone()),
                *layer,
                clearance_class,
                FixedState::Unfixed,
            )
        })
        .map(|item| (item.key(), item))
        .collect();

    rip_net(board, net);
    route_net(board, settings, net, keep);
    let complete = incomplete_counts(board).get(&net).copied().unwrap_or(0) == 0;
    board.remove_items(&keepouts);

    complete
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
    let mut tried = BTreeSet::new();

    for _ in 0..MAX_ROUTE_ATTEMPTS {
        let Some(airline) = all_airlines(board)
            .into_iter()
            .find(|a| a.net == net && !tried.contains(&(a.from_item.id, a.to_item.id)))
        else {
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
        router.route(board, &mut attempt);
        tried.insert((airline.from_item.id, airline.to_item.id));
    }
}
