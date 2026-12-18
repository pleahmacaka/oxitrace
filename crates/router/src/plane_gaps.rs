use std::collections::{BTreeMap, BTreeSet};

use oxitrace_board::facade::{BasicBoard, ObstacleKind};
use oxitrace_board::items::ItemSet;
use oxitrace_board::return_path::{
    bridge_keepouts, plane_gap_keepouts, return_path_report, split_via_keepouts,
};
use oxitrace_board::structure::FixedState;
use oxitrace_geometry::{Area, TileShape};

use crate::net_incompletes::{all_airlines, incomplete_counts};
use crate::pipeline::{ConnectionAttempt, ConnectionRouter};
use crate::settings::RouterSettings;

const MAX_ROUTE_ATTEMPTS: usize = 64;
const MAX_PASSES: usize = 3;
const MAX_TRIES: usize = 3;
const MAX_DETOURS: usize = 4;

type Keepout = (ObstacleKind, i32, Area);

type Path = Vec<(i32, TileShape)>;

#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
struct Issues {
    events: usize,
    count: usize,
    uncovered_mm: f64,
    crossings: usize,
    split_vias: usize,
    unavoidable: usize,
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
    let tries = if settings.deterministic { 1 } else { MAX_TRIES };

    for _ in 0..MAX_PASSES {
        let mut progress = false;

        for (net, crossed) in pass.issues(board) {
            let excess = crossed.events > crossed.unavoidable;
            let movable = excess
                && (crossed.crossings > 0
                    || crossed.split_vias > 0 && !pass.via_keepouts.is_empty());

            if movable && (0..tries).any(|_| move_off_gaps(board, &pass, net, crossed)) {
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
    let issues_before = pass.issues(board);
    let before = total(&issues_before);
    let keep = all_except(&pass.all_nets, net);
    let vias: Vec<Keepout> = pass
        .via_keepouts
        .iter()
        .map(|(layer, area)| (ObstacleKind::Via, *layer, area.clone()))
        .collect();
    let keepouts: Vec<Vec<Keepout>> = plane_gap_keepouts(board, net)
        .into_iter()
        .map(|phase| {
            phase
                .into_iter()
                .map(|(layer, area)| (ObstacleKind::Obstacle, layer, area))
                .chain(vias.iter().cloned())
                .collect()
        })
        .collect();

    for variant in via_cost_variants(pass.settings) {
        let snapshot = board.deep_copy();
        let complete = reroute(board, &variant, net, &keep, &keepouts, &vias);
        reconnect(board, pass.settings, &open_before, &pass.all_nets);

        let after = pass.issues(board);
        let still = after.get(&net).copied().unwrap_or_default();

        if still < crossed && total_open(board) <= open && total(&after) < before {
            return true;
        }

        *board = snapshot;

        if complete && still >= crossed {
            break;
        }
    }

    let mut held = BTreeSet::new();

    for _ in 0..MAX_DETOURS {
        let Some(blockers) = detour(board, pass, net, &held, (&keepouts, &vias), crossed) else {
            return false;
        };

        let snapshot = board.deep_copy();
        rip_nets(board, &blockers);
        reroute(board, pass.settings, net, &keep, &keepouts, &vias);
        reconnect(board, pass.settings, &open_before, &pass.all_nets);

        let after = pass.issues(board);
        let still = after.get(&net).copied().unwrap_or_default();

        if still < crossed && total_open(board) <= open && total(&after) < before {
            return true;
        }

        let worse = worsened(board, net, (&issues_before, &after), &open_before);
        *board = snapshot;

        if worse.is_subset(&held) {
            return false;
        }

        held.extend(worse);
    }

    false
}

fn detour(
    board: &mut BasicBoard,
    pass: &Pass,
    net: i32,
    held: &BTreeSet<i32>,
    keepouts: (&[Vec<Keepout>], &[Keepout]),
    crossed: Issues,
) -> Option<BTreeSet<i32>> {
    let loose: Vec<(i32, FixedState)> = board
        .items()
        .filter(|i| {
            (i.trace().is_some() || i.is_via())
                && !i.is_user_fixed()
                && matches!(i.net_numbers[..], [n] if held.contains(&n))
        })
        .map(|i| (i.id, i.fixed_state))
        .collect();

    for (id, _) in &loose {
        board.set_fixed_state(*id, FixedState::UserFixed);
    }

    let blockers = alone_path(board, pass, net, keepouts, crossed)
        .map(|path| blocking_nets(board, net, &path));

    for (id, state) in loose {
        board.set_fixed_state(id, state);
    }

    blockers.filter(|b| !b.is_empty())
}

fn worsened(
    board: &BasicBoard,
    net: i32,
    (before, after): (&BTreeMap<i32, Issues>, &BTreeMap<i32, Issues>),
    open_before: &BTreeMap<i32, i32>,
) -> BTreeSet<i32> {
    let planes: BTreeSet<i32> = board
        .items()
        .filter(|i| i.is_conduction_area())
        .flat_map(|i| i.net_numbers.clone())
        .collect();
    let crossed_more = after
        .iter()
        .filter(|(n, i)| i.events > before.get(n).map_or(0, |b| b.events))
        .map(|(n, _)| *n);
    let split = incomplete_counts(board)
        .into_iter()
        .filter(|(n, count)| *count > open_before.get(n).copied().unwrap_or(0))
        .map(|(n, _)| n);

    crossed_more
        .chain(split)
        .filter(|n| *n != net && !planes.contains(n))
        .collect()
}

fn alone_path(
    board: &BasicBoard,
    pass: &Pass,
    net: i32,
    (keepouts, vias): (&[Vec<Keepout>], &[Keepout]),
    crossed: Issues,
) -> Option<Path> {
    let mut alone = board.deep_copy();
    rip_nets(&mut alone, &pass.all_nets.iter().copied().collect());
    reroute(&mut alone, pass.settings, net, &[], keepouts, vias);
    route_net(&mut alone, pass.settings, net, &[]);

    let issues = pass.issues(&alone).get(&net).copied().unwrap_or_default();

    if issues.events >= crossed.events || incomplete(&alone, net) {
        return None;
    }

    Some(
        alone
            .items()
            .filter(|i| (i.trace().is_some() || i.is_via()) && i.net_numbers == [net])
            .flat_map(|i| {
                (0..i.tile_shape_count(&alone))
                    .filter_map(|k| Some((i.shape_layer(&alone, k), i.tile_shape(&alone, k)?)))
                    .collect::<Vec<_>>()
            })
            .collect(),
    )
}

fn blocking_nets(board: &BasicBoard, net: i32, path: &Path) -> BTreeSet<i32> {
    let clearance_class = board.rules.clearance_matrix.get_no("default").unwrap_or(1);

    path.iter()
        .flat_map(|(layer, shape)| {
            board
                .overlapping_items_with_clearance(shape, *layer, &[net], clearance_class as i32)
                .into_values()
        })
        .filter(|i| (i.trace().is_some() || i.is_via()) && !i.is_user_fixed())
        .flat_map(|i| i.net_numbers.clone())
        .collect()
}

fn incomplete(board: &BasicBoard, net: i32) -> bool {
    incomplete_counts(board).get(&net).copied().unwrap_or(0) > 0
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
                entry.events += 1;
                entry.count += 1;
                entry.uncovered_mm += crossing.uncovered_mm;
                entry.crossings += 1;
            }
        }

        for change in &report.layer_changes {
            if let Some(&net) = numbers.get(change.net.as_str()) {
                let entry = issues.entry(net).or_default();
                entry.count += 1;

                if change.over_gap || change.return_nets.len() > 1 {
                    entry.events += 1;
                    entry.split_vias += 1;
                }
            }
        }

        for (name, count) in &report.unavoidable {
            if let Some(entry) = numbers.get(name.as_str()).and_then(|n| issues.get_mut(n)) {
                entry.unavoidable = *count;
            }
        }

        issues
    }
}

fn total(issues: &BTreeMap<i32, Issues>) -> Issues {
    issues.values().fold(Issues::default(), |all, i| Issues {
        events: all.events + i.events,
        count: all.count + i.count,
        uncovered_mm: all.uncovered_mm + i.uncovered_mm,
        crossings: all.crossings + i.crossings,
        split_vias: all.split_vias + i.split_vias,
        unavoidable: all.unavoidable + i.unavoidable,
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
    phases: &[Vec<Keepout>],
    vias: &[Keepout],
) -> bool {
    let clearance_class = board.rules.clearance_matrix.get_no("null").unwrap_or(0);

    let insert = |board: &mut BasicBoard, keepouts: &[Keepout]| -> ItemSet {
        keepouts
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
            .collect()
    };

    rip_nets(board, &BTreeSet::from([net]));

    for keepouts in phases {
        let inserted = insert(board, keepouts);
        route_net(board, settings, net, keep);
        board.remove_items(&inserted);
    }

    if incomplete(board, net) {
        let corridors: Vec<Keepout> = bridge_keepouts(board, net)
            .into_iter()
            .map(|(layer, area)| (ObstacleKind::Obstacle, layer, area))
            .chain(vias.iter().cloned())
            .collect();
        let inserted = insert(board, &corridors);
        route_net(board, settings, net, keep);
        board.remove_items(&inserted);
    }

    !incomplete(board, net)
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

fn rip_nets(board: &mut BasicBoard, nets: &BTreeSet<i32>) {
    let items: ItemSet = board
        .items()
        .filter(|i| {
            (i.trace().is_some() || i.is_via())
                && !i.is_user_fixed()
                && matches!(i.net_numbers[..], [n] if nets.contains(&n))
        })
        .map(|i| (i.key(), i.clone()))
        .collect();

    board.remove_items(&items);
}

fn route_net(board: &mut BasicBoard, settings: &RouterSettings, net: i32, keep: &[i32]) {
    let mut router = ConnectionRouter::new(board, settings.clone());
    let mut tried = BTreeSet::new();
    let mut progress = false;

    for _ in 0..MAX_ROUTE_ATTEMPTS {
        let pending = |tried: &BTreeSet<(i32, i32)>| {
            all_airlines(board)
                .into_iter()
                .find(|a| a.net == net && !tried.contains(&(a.from_item.id, a.to_item.id)))
        };
        let airline = match pending(&tried) {
            Some(airline) => airline,
            None if progress => {
                tried.clear();
                progress = false;

                match pending(&tried) {
                    Some(airline) => airline,
                    None => return,
                }
            }
            None => return,
        };
        let open = incomplete_counts(board).get(&net).copied().unwrap_or(0);

        for start in [airline.from_item.id, airline.to_item.id] {
            if incomplete_counts(board).get(&net).copied().unwrap_or(0) < open {
                break;
            }

            let Some(item) = board.item(start).cloned() else {
                continue;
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
        }

        progress |= incomplete_counts(board).get(&net).copied().unwrap_or(0) < open;
        tried.insert((airline.from_item.id, airline.to_item.id));
    }
}
