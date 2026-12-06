// ported from: core/scoring/BoardStatistics.java, core/scoring/BoardStatisticsBoundsCalculator.java

use std::collections::{BTreeMap, BTreeSet};

use oxitrace_board::drc::all_clearance_violations;
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_board::rules::BoardRules;
use oxitrace_board::structure::{AngleRestriction, FixedState, Unit};
use oxitrace_geometry::{Area, FloatPoint, Shape};

use crate::connectable::is_connectable;
use crate::net_incompletes::incomplete_count;

const EXCESS_WIRE_LENGTH_WEIGHT: f64 = 1000.0;
const EXCESS_VIA_WEIGHT: f64 = 2000.0;
const EXCESS_BEND_WEIGHT: f64 = 500.0;
const LENGTH_FLOOR: f64 = 1.0;
const DIFFICULTY_SCALE_FLOOR: f64 = 1.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bounds {
    pub min_trace_length_mm: f32,
    pub min_via_count: i32,
    pub min_bend_count: i32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OptimizerMetrics {
    pub via_count: i32,
    pub total_weighted_length: f32,
}

impl OptimizerMetrics {
    pub fn of(board: &BasicBoard) -> OptimizerMetrics {
        OptimizerMetrics {
            via_count: board.items().filter(|i| i.is_via()).count() as i32,
            total_weighted_length: total_weighted_length_mm(board),
        }
    }
}

#[derive(Clone, Debug)]
pub struct BoardStatistics {
    pub via_count: i32,
    pub trace_length_mm: f32,
    pub total_weighted_length: f32,
    pub bend_count: i32,
    pub incomplete_count: i32,
    pub violation_count: i32,
    pub difficulty: f32,
    pub bounds: Bounds,
}

impl BoardStatistics {
    pub fn new(board: &BasicBoard, bounds: Bounds) -> BoardStatistics {
        BoardStatistics {
            incomplete_count: incomplete_count(board),
            violation_count: all_clearance_violations(board).len() as i32,
            ..BoardStatistics::without_checks(board, bounds)
        }
    }

    pub fn without_checks(board: &BasicBoard, bounds: Bounds) -> BoardStatistics {
        let to_mm = board_unit_to_mm(board);
        let traces = board.traces();
        let trace_length = java_double_sum(traces.iter().map(|t| trace_length(t))) as f32;
        let pins = board.items().filter(|i| i.is_pin()).count() as i32;
        let signal_layers = board.layer_structure.signal_layer_count() as i32;
        let bend_count = traces
            .iter()
            .filter_map(|t| t.trace())
            .map(|t| (t.polyline.corner_count() as i32 - 2).max(0))
            .sum();

        BoardStatistics {
            via_count: board.items().filter(|i| i.is_via()).count() as i32,
            trace_length_mm: (f64::from(trace_length) * to_mm) as f32,
            total_weighted_length: total_weighted_length_mm(board),
            bend_count,
            incomplete_count: 0,
            violation_count: 0,
            difficulty: (pins * signal_layers).max(1) as f32,
            bounds,
        }
    }

    pub fn optimizer_rank(&self) -> f32 {
        let difficulty = f64::from(self.difficulty).max(1.0);
        let min_trace_length = f64::from(self.bounds.min_trace_length_mm).max(0.0);
        let min_via_count = f64::from(self.bounds.min_via_count.max(0));
        let min_bend_count = f64::from(self.bounds.min_bend_count.max(0));
        let actual_trace_length = f64::from(self.trace_length_mm).max(0.0);
        let actual_via_count = f64::from(self.via_count.max(0));
        let actual_bend_count = f64::from(self.bend_count.max(0));
        let length_penalty = EXCESS_WIRE_LENGTH_WEIGHT
            * (actual_trace_length - min_trace_length).max(0.0)
            / min_trace_length.max(LENGTH_FLOOR);
        let via_penalty = EXCESS_VIA_WEIGHT * (actual_via_count - min_via_count).max(0.0)
            / difficulty.max(DIFFICULTY_SCALE_FLOOR);
        let bend_penalty = EXCESS_BEND_WEIGHT * (actual_bend_count - min_bend_count).max(0.0)
            / difficulty.max(DIFFICULTY_SCALE_FLOOR);

        (1000.0 - length_penalty - via_penalty - bend_penalty) as f32
    }

    pub fn optimizer_score(&self) -> f32 {
        f64::from(self.optimizer_rank()).max(0.0) as f32
    }
}

pub fn trace_length(item: &Item) -> f64 {
    item.trace().map_or(0.0, |t| t.polyline.length_approx())
}

fn total_weighted_length_mm(board: &BasicBoard) -> f32 {
    let mut total = 0.0f32;

    for item in board.items() {
        if let Some(weighted) = weighted_length(board, item) {
            total += weighted as f32;
        }
    }

    if board.communication.unit == Unit::Mm {
        return total;
    }

    Unit::scale(f64::from(total), board.communication.unit, Unit::Mm) as f32
}

fn weighted_length(board: &BasicBoard, item: &Item) -> Option<f64> {
    let trace = item.trace()?;

    if !matches!(
        item.fixed_state,
        FixedState::Unfixed | FixedState::ShoveFixed
    ) {
        return None;
    }

    let clearance = board.clearance_value(
        item.clearance_class as i32,
        BoardRules::default_clearance_class(),
        trace.layer,
    );
    let mut weighted = trace.polyline.length_approx() * f64::from(trace.half_width + clearance);

    if item.fixed_state == FixedState::ShoveFixed {
        weighted /= 2.0;
    }

    Some(weighted)
}

pub fn board_unit_to_mm(board: &BasicBoard) -> f64 {
    Unit::scale(1.0, board.communication.unit, Unit::Mm)
        / f64::from(board.communication.resolution.max(1))
}

fn java_double_sum(values: impl Iterator<Item = f64>) -> f64 {
    let mut sum = 0.0;
    let mut compensation = 0.0;
    let mut simple_sum = 0.0;

    for value in values {
        let tmp = value - compensation;
        let velvel = sum + tmp;
        compensation = (velvel - sum) - tmp;
        sum = velvel;
        simple_sum += value;
    }

    let tmp = sum - compensation;

    if tmp.is_nan() && simple_sum.is_infinite() {
        simple_sum
    } else {
        tmp
    }
}

struct Terminal {
    x: f64,
    y: f64,
    signal_layers: BTreeSet<i32>,
    area: Option<Area>,
}

pub fn bounds(board: &BasicBoard) -> Bounds {
    let angle_restriction = board.rules.trace_angle_restriction();
    let to_mm = board_unit_to_mm(board);
    let mut min_trace_length = 0.0;
    let mut min_via_count = 0;
    let mut min_bend_count = 0;

    for net_number in 1..=board.rules.nets.max_net_number() {
        if board.rules.nets.get(net_number).is_none() {
            continue;
        }

        let terminals: Vec<Terminal> = board
            .items()
            .filter(|i| is_connectable(i) && i.contains_net(net_number) && !i.is_routable())
            .filter_map(|i| terminal(board, i))
            .filter(|t| !t.signal_layers.is_empty())
            .collect();

        if terminals.len() < 2 {
            continue;
        }

        let (length, bends) = minimum_spanning_tree(&terminals, angle_restriction);
        min_trace_length += length * to_mm;
        min_bend_count += bends;
        min_via_count += minimum_via_count(board, net_number, &terminals);
    }

    Bounds {
        min_trace_length_mm: min_trace_length as f32,
        min_via_count,
        min_bend_count,
    }
}

fn terminal(board: &BasicBoard, item: &Item) -> Option<Terminal> {
    let mut signal_layers = BTreeSet::new();

    match &item.kind {
        ItemKind::Pin(_) => {
            let center = item.drill_center(board)?.to_float();
            let first = item.first_layer(board);

            for layer in first..=item.last_layer(board) {
                if item.drill_shape(board, (layer - first) as usize).is_some() {
                    add_signal_layer(board, layer, &mut signal_layers);
                }
            }

            Some(Terminal {
                x: center.x,
                y: center.y,
                signal_layers,
                area: None,
            })
        }
        ItemKind::ConductionArea(conduction) => {
            let area = conduction.area.area(item, board)?.clone();
            let center = area.border().centre_of_gravity();
            add_signal_layer(board, conduction.area.layer, &mut signal_layers);

            Some(Terminal {
                x: center.x,
                y: center.y,
                signal_layers,
                area: Some(area),
            })
        }
        _ => None,
    }
}

fn add_signal_layer(board: &BasicBoard, layer: i32, signal_layers: &mut BTreeSet<i32>) {
    let layers = &board.layer_structure.layers;

    if layer >= 0 && (layer as usize) < layers.len() && layers[layer as usize].is_signal {
        signal_layers.insert(layer);
    }
}

fn minimum_spanning_tree(terminals: &[Terminal], restriction: AngleRestriction) -> (f64, i32) {
    let (pins, areas): (Vec<&Terminal>, Vec<&Terminal>) =
        terminals.iter().partition(|t| t.area.is_none());
    let areas: Vec<&Area> = areas.iter().filter_map(|t| t.area.as_ref()).collect();
    let node_count = pins.len() + usize::from(!areas.is_empty());
    let mut used = vec![false; node_count];
    let mut distances = vec![f64::INFINITY; node_count];
    let mut parents: Vec<Option<usize>> = vec![None; node_count];
    distances[0] = 0.0;
    let mut length = 0.0;
    let mut bend_count = 0;

    for _ in 0..node_count {
        let mut current: Option<usize> = None;

        for index in 0..node_count {
            if !used[index] && current.is_none_or(|c| distances[index] < distances[c]) {
                current = Some(index);
            }
        }

        let Some(current) = current else {
            break;
        };

        used[current] = true;

        if let Some(parent) = parents[current] {
            length += distances[current];

            if current < pins.len() && parent < pins.len() {
                let (from, to) = (pins[parent], pins[current]);

                if from.x != to.x && from.y != to.y {
                    bend_count += 1;
                }
            }
        }

        for index in 0..node_count {
            if used[index] {
                continue;
            }

            let distance = if current < pins.len() && index < pins.len() {
                distance(pins[current], pins[index], restriction)
            } else {
                distance_to_areas(pins[current.min(index)], &areas)
            };

            if distance < distances[index] {
                distances[index] = distance;
                parents[index] = Some(current);
            }
        }
    }

    (length, bend_count)
}

fn distance(first: &Terminal, second: &Terminal, restriction: AngleRestriction) -> f64 {
    let dx = (first.x - second.x).abs();
    let dy = (first.y - second.y).abs();

    match restriction {
        AngleRestriction::NinetyDegree => dx + dy,
        AngleRestriction::FortyfiveDegree => dx.max(dy) + (2f64.sqrt() - 1.0) * dx.min(dy),
        AngleRestriction::None => dx.hypot(dy),
    }
}

fn distance_to_areas(pin: &Terminal, areas: &[&Area]) -> f64 {
    let point = FloatPoint::new(pin.x, pin.y);
    let mut result = f64::INFINITY;

    for area in areas {
        let circle = match area {
            Area::Shape(Shape::Circle(c)) => Some(c),
            _ => None,
        };

        if circle.is_none() && area.split_to_convex().is_none() {
            return 0.0;
        }

        if area.contains_float(point) {
            return 0.0;
        }

        match circle {
            Some(c) => {
                let gap = point.distance(c.center.to_float()) - f64::from(c.radius);
                result = result.min(gap.max(0.0));
            }
            None => {
                let Some(nearest) = area.nearest_point_approx(point) else {
                    return 0.0;
                };
                result = result.min(point.distance(nearest));
            }
        }
    }

    result
}

fn minimum_via_count(board: &BasicBoard, net_number: i32, terminals: &[Terminal]) -> i32 {
    let mut groups = LayerGroups::default();

    for terminal in terminals {
        groups.add_layers(&terminal.signal_layers);
    }

    if groups.roots().len() <= 1 {
        return 0;
    }

    let Some(net) = board.rules.nets.get(net_number) else {
        return 0;
    };
    let Some(via_rule) = board.rules.net_classes.get(net.net_class()).via_rule() else {
        return 0;
    };
    let via_rule = board.rules.via_rules.get(via_rule);
    let spans: Vec<(i32, i32)> = via_rule
        .vias()
        .iter()
        .filter_map(|&v| {
            let padstack = board
                .library
                .padstacks
                .as_ref()?
                .get(board.rules.via_infos.get(v).padstack())?;
            let (first, last) = (padstack.from_layer(), padstack.to_layer());

            Some((first.min(last), first.max(last)))
        })
        .collect();
    let mut remaining = groups.roots();
    let mut via_count = 0;

    while !remaining.is_empty() {
        let mut best: BTreeSet<i32> = BTreeSet::new();

        for &span in &spans {
            let covered: BTreeSet<i32> = groups
                .covered_by(span)
                .intersection(&remaining)
                .copied()
                .collect();

            if covered.len() > best.len() {
                best = covered;
            }
        }

        if best.is_empty() {
            break;
        }

        remaining.retain(|g| !best.contains(g));
        via_count += 1;
    }

    via_count
}

#[derive(Default)]
struct LayerGroups {
    parent: BTreeMap<i32, i32>,
}

impl LayerGroups {
    fn add_layers(&mut self, layers: &BTreeSet<i32>) {
        let mut first_layer = None;

        for &layer in layers {
            self.parent.entry(layer).or_insert(layer);

            match first_layer {
                None => first_layer = Some(layer),
                Some(first) => self.union(first, layer),
            }
        }
    }

    fn roots(&mut self) -> BTreeSet<i32> {
        let layers: Vec<i32> = self.parent.keys().copied().collect();

        layers.into_iter().map(|l| self.find(l)).collect()
    }

    fn covered_by(&mut self, (first, last): (i32, i32)) -> BTreeSet<i32> {
        let layers: Vec<i32> = self
            .parent
            .keys()
            .copied()
            .filter(|&l| l >= first && l <= last)
            .collect();

        layers.into_iter().map(|l| self.find(l)).collect()
    }

    fn find(&mut self, layer: i32) -> i32 {
        let parent = self.parent[&layer];

        if parent == layer {
            return layer;
        }

        let root = self.find(parent);
        self.parent.insert(layer, root);

        root
    }

    fn union(&mut self, first: i32, second: i32) {
        let first_root = self.find(first);
        let second_root = self.find(second);

        if first_root != second_root {
            self.parent.insert(second_root, first_root);
        }
    }
}
