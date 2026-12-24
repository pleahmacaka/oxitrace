// ported from: drc/NetIncompletes.java, drc/NetRoutingLedger.java, drc/DesignRulesChecker.java, drc/AirLine.java, board/model/items/Item.java, board/model/items/Trace.java, board/model/items/DrillItem.java, board/model/items/ConductionArea.java

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind, ItemSet};
use oxitrace_geometry::{FloatPoint, Point};

use crate::connectable::is_connectable;
use crate::delaunay_triangulation;

#[derive(Clone, Debug)]
pub struct AirLine {
    pub net: i32,
    pub from_item: Arc<Item>,
    pub from_corner: FloatPoint,
    pub to_item: Arc<Item>,
    pub to_corner: FloatPoint,
}

pub fn items_by_net(board: &BasicBoard) -> BTreeMap<i32, Vec<Arc<Item>>> {
    let max_net = board.rules.nets.max_net_number();
    let mut result: BTreeMap<i32, Vec<Arc<Item>>> = BTreeMap::new();

    for item in board.items().filter(|i| is_connectable(i)) {
        for &net in &item.net_numbers {
            if net >= 1 && net <= max_net {
                result.entry(net).or_default().push(Arc::clone(item));
            }
        }
    }

    result
}

fn reaches_pin_of_net(board: &BasicBoard, item: &Arc<Item>, net: i32) -> bool {
    item.connected_set(board, net).values().any(|i| i.is_pin())
}

fn is_unconnected(board: &BasicBoard, item: &Arc<Item>, net: i32) -> bool {
    match &item.kind {
        ItemKind::ConductionArea(_) => {
            item.normal_contacts(board).is_empty() || !reaches_pin_of_net(board, item, net)
        }
        _ => !item.is_drill_item() && item.normal_contacts(board).is_empty(),
    }
}

fn filtered_items(board: &BasicBoard, net: i32, items: &[Arc<Item>]) -> ItemSet {
    items
        .iter()
        .filter(|i| !i.is_tail(board) && !is_unconnected(board, i, net))
        .map(|i| (i.key(), Arc::clone(i)))
        .collect()
}

fn connected_groups(board: &BasicBoard, net: i32, mut unique: ItemSet) -> Vec<Vec<Arc<Item>>> {
    let mut groups = Vec::new();

    while let Some((_, start)) = unique.pop_first() {
        let connected = start.connected_set(board, net);
        let mut group = vec![start];

        for key in connected.keys() {
            if let Some(item) = unique.remove(key) {
                group.push(item);
            }
        }

        groups.push(group);
    }

    groups
}

pub fn net_incomplete_count(board: &BasicBoard, net: i32, items: &[Arc<Item>]) -> i32 {
    let groups = connected_groups(board, net, filtered_items(board, net, items)).len();

    groups.saturating_sub(1) as i32
}

pub fn incomplete_counts(board: &BasicBoard) -> BTreeMap<i32, i32> {
    let area_nets: BTreeSet<i32> = board
        .items()
        .filter(|i| i.is_conduction_area())
        .flat_map(|i| i.net_numbers.iter().copied())
        .collect();

    items_by_net(board)
        .iter()
        .map(|(&net, items)| {
            let count = if area_nets.contains(&net) {
                net_incomplete_count(board, net, items)
            } else {
                cached_net_incomplete_count(board, net, items)
            };

            (net, count)
        })
        .filter(|&(_, count)| count > 0)
        .collect()
}

fn cached_net_incomplete_count(board: &BasicBoard, net: i32, items: &[Arc<Item>]) -> i32 {
    if let Some((cached_items, count)) = board.net_incomplete_cache.lock().get(&net)
        && cached_items.len() == items.len()
        && cached_items
            .iter()
            .zip(items)
            .all(|(a, b)| Arc::ptr_eq(a, b))
    {
        return *count;
    }

    let count = net_incomplete_count(board, net, items);
    board
        .net_incomplete_cache
        .lock()
        .insert(net, (items.to_vec(), count));

    count
}

pub fn incomplete_count(board: &BasicBoard) -> i32 {
    incomplete_counts(board).values().sum()
}

pub fn incomplete_nets(board: &BasicBoard) -> BTreeSet<i32> {
    incomplete_counts(board).into_keys().collect()
}

pub fn maximum_connections(board: &BasicBoard) -> i32 {
    items_by_net(board)
        .values()
        .map(|items| {
            let endpoints = items
                .iter()
                .filter(|i| i.is_pin() || i.is_conduction_area())
                .count() as i32;

            (endpoints - 1).max(0)
        })
        .sum()
}

fn ratsnest_corners(board: &BasicBoard, item: &Item) -> Vec<Point> {
    match &item.kind {
        ItemKind::Pin(_) | ItemKind::Via(_) => item
            .drill_center(board)
            .map(|c| vec![c.point()])
            .unwrap_or_default(),
        ItemKind::ConductionArea(area) => area
            .area
            .area(item, board)
            .map(|a| {
                a.corner_approx_arr()
                    .into_iter()
                    .map(|c| c.round().point())
                    .collect()
            })
            .unwrap_or_default(),
        ItemKind::PolylineTrace(trace) => {
            let mut corners = Vec::new();

            if item.trace_start_contacts(board).is_empty() {
                corners.push(trace.first_corner().clone());
            }

            if item.trace_end_contacts(board).is_empty() {
                corners.push(trace.last_corner().clone());
            }

            corners
        }
        _ => Vec::new(),
    }
}

struct Corner {
    group: usize,
    item: Arc<Item>,
    point: FloatPoint,
}

struct Edge {
    from: usize,
    to: usize,
    length_square: f64,
}

fn compare_edges(corners: &[Corner], a: &Edge, b: &Edge) -> Ordering {
    let (af, at) = (corners[a.from].point, corners[a.to].point);
    let (bf, bt) = (corners[b.from].point, corners[b.to].point);

    [
        a.length_square - b.length_square,
        af.x - bf.x,
        af.y - bf.y,
        at.x - bt.x,
        at.y - bt.y,
    ]
    .into_iter()
    .find(|d| *d != 0.0)
    .map_or(Ordering::Equal, |d| d.total_cmp(&0.0))
}

fn find(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }

    i
}

fn net_airlines(board: &BasicBoard, net: i32, items: &[Arc<Item>]) -> Vec<AirLine> {
    let groups = connected_groups(board, net, filtered_items(board, net, items));

    if groups.len() <= 1 {
        return Vec::new();
    }

    let mut corners = Vec::new();
    let mut points = Vec::new();

    for (group, members) in groups.iter().enumerate() {
        for item in members {
            for point in ratsnest_corners(board, item) {
                corners.push(Corner {
                    group,
                    item: Arc::clone(item),
                    point: point.to_float(),
                });
                points.push(delaunay_triangulation::Corner {
                    object: item.id as usize,
                    point,
                });
            }
        }
    }

    let pairs = if board.deterministic_limits {
        delaunay_triangulation::edge_lines(&points)
    } else {
        (0..corners.len())
            .flat_map(|from| (from + 1..corners.len()).map(move |to| (from, to)))
            .collect()
    };
    let mut edges: Vec<Edge> = pairs
        .into_iter()
        .filter(|&(from, to)| corners[from].group != corners[to].group)
        .map(|(from, to)| Edge {
            from,
            to,
            length_square: corners[to].point.distance_square(corners[from].point),
        })
        .collect();

    edges.sort_by(|a, b| compare_edges(&corners, a, b));

    let mut parent: Vec<usize> = (0..groups.len()).collect();
    let mut result = Vec::new();

    for edge in edges {
        let from_root = find(&mut parent, corners[edge.from].group);
        let to_root = find(&mut parent, corners[edge.to].group);

        if from_root == to_root {
            continue;
        }

        parent[from_root] = to_root;
        result.push(AirLine {
            net,
            from_item: Arc::clone(&corners[edge.from].item),
            from_corner: corners[edge.from].point,
            to_item: Arc::clone(&corners[edge.to].item),
            to_corner: corners[edge.to].point,
        });
    }

    result
}

pub fn all_airlines(board: &BasicBoard) -> Vec<AirLine> {
    items_by_net(board)
        .iter()
        .flat_map(|(&net, items)| net_airlines(board, net, items))
        .collect()
}
