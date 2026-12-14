use std::sync::Arc;

use oxitrace_board::drc::board_unit_to_um;
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind, ItemSet};
use oxitrace_board::structure::FixedState;
use oxitrace_geometry::{FloatPoint, IntBox, IntPoint, Point, Polyline};

use crate::net_incompletes::{all_airlines, incomplete_count, incomplete_counts};
use crate::pipeline::dangling_copper::remove_dangling_copper;
use crate::pipeline::{
    ConnectionAttempt, ConnectionRouter, JobControl, RoutingSummary, route_board_with,
};
use crate::settings::RouterSettings;
use crate::tune::{MeanderStyle, Measure, TuneGroup, net_length_mm, tune};

const PIECE_MM: f64 = 0.2;
const MIN_RUN_MM: f64 = 0.6;
const SAMPLE_MM: f64 = 0.1;
const PROBE_MARGIN_UM: f64 = 5.0;
const ROUTE_ROUNDS: usize = 3;
const HELD_PASSES: i32 = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct DiffPair {
    pub p: String,
    pub n: String,
    pub gap_mm: Option<f64>,
    pub layer_gaps_mm: Vec<(String, f64)>,
    pub skew_mm: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct PairResult {
    pub p: String,
    pub n: String,
    pub coupled_mm: f64,
    pub length_mm: f64,
    pub skew_before_mm: f64,
    pub skew_after_mm: f64,
}

pub fn parse_pairs_file(text: &str) -> Result<Vec<DiffPair>, String> {
    let mut pairs = Vec::new();

    for (number, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or_default().trim();

        if line.is_empty() {
            continue;
        }

        let words: Vec<&str> = line.split_whitespace().collect();

        if words.len() < 3 || words[0] != "pair" {
            return Err(format!(
                "line {}: expected 'pair P N [gap=MM] [gap@LAYER=MM] [skew=MM]'",
                number + 1
            ));
        }

        let mut pair = DiffPair {
            p: words[1].to_string(),
            n: words[2].to_string(),
            gap_mm: None,
            layer_gaps_mm: Vec::new(),
            skew_mm: None,
        };

        for word in &words[3..] {
            let (key, value) = word
                .split_once('=')
                .ok_or_else(|| format!("line {}: expected KEY=MM, got {word}", number + 1))?;
            let mm: f64 = value
                .parse()
                .map_err(|_| format!("line {}: invalid number {value}", number + 1))?;

            match key {
                "gap" => pair.gap_mm = Some(mm),
                "skew" => pair.skew_mm = Some(mm),
                _ => match key.strip_prefix("gap@") {
                    Some(layer) => pair.layer_gaps_mm.push((layer.to_string(), mm)),
                    None => return Err(format!("line {}: unknown key {key}", number + 1)),
                },
            }
        }

        pairs.push(pair);
    }

    Ok(pairs)
}

pub fn route_with_pairs(
    board: &mut BasicBoard,
    settings: &RouterSettings,
    control: Option<Arc<dyn JobControl>>,
    pairs: &[DiffPair],
    default_skew_mm: f64,
) -> (RoutingSummary, Vec<PairResult>) {
    let resolved: Vec<(DiffPair, i32, i32)> = pairs
        .iter()
        .filter_map(|p| {
            Some((
                p.clone(),
                net_number(board, &p.p)?,
                net_number(board, &p.n)?,
            ))
        })
        .collect();

    let protected: Vec<i32> = resolved.iter().flat_map(|(_, p, n)| [*p, *n]).collect();

    for (pair, p, n) in &resolved {
        route_nets(board, settings, &[*p, *n], &protected);
        couple(board, settings, pair, (*p, *n), &protected, false);
    }

    let mut routing = settings.clone();
    routing.optimizer_enabled = false;
    routing.max_passes = HELD_PASSES;

    let mut held: Vec<(i32, i32)> = resolved
        .iter()
        .map(|(_, p, n)| (*p, *n))
        .filter(|(p, n)| complete(board, *p) && complete(board, *n))
        .collect();
    let all_nets =
        |held: &[(i32, i32)]| -> Vec<i32> { held.iter().flat_map(|(p, n)| [*p, *n]).collect() };
    let fixed = route_items(board, &all_nets(&held));
    set_fixed(board, &fixed, FixedState::UserFixed);
    route_board_with(board, &routing, control.clone());

    while incomplete_count(board) > 0 && !held.is_empty() {
        let blocking = blocking_pairs(board, &held);
        let released: Vec<(i32, i32)> = if blocking.is_empty() {
            held.clone()
        } else {
            blocking
        };
        held.retain(|h| !released.contains(h));
        let ids = route_items(board, &all_nets(&released));
        set_fixed(board, &ids, FixedState::Unfixed);
        route_board_with(board, &routing, control.clone());
    }

    let summary = route_board_with(board, settings, control);
    let ids = route_items(board, &all_nets(&held));
    set_fixed(board, &ids, FixedState::Unfixed);

    for (pair, p, n) in &resolved {
        couple(board, settings, pair, (*p, *n), &protected, true);
    }

    let results = resolved
        .iter()
        .map(|(pair, p, n)| balance(board, pair, *p, *n, default_skew_mm))
        .collect();

    (summary, results)
}

fn balance(
    board: &mut BasicBoard,
    pair: &DiffPair,
    p: i32,
    n: i32,
    default_skew_mm: f64,
) -> PairResult {
    let skew = |board: &BasicBoard| net_length_mm(board, p, &[]) - net_length_mm(board, n, &[]);
    let skew_before_mm = skew(board);
    let tolerance_mm = pair.skew_mm.unwrap_or(default_skew_mm);

    if tolerance_mm > 0.0 {
        let group = TuneGroup {
            name: format!("{}/{}", pair.p, pair.n),
            tolerance_mm,
            target_mm: None,
            patterns: vec![pair.p.clone(), pair.n.clone()],
            style: MeanderStyle::Square,
            reserve_mm: 0.0,
        };
        tune(board, &[group], &Measure::default());
    }

    PairResult {
        p: pair.p.clone(),
        n: pair.n.clone(),
        coupled_mm: coupled_mm(board, pair, p, n).max(coupled_mm(board, pair, n, p)),
        length_mm: net_length_mm(board, p, &[]).max(net_length_mm(board, n, &[])),
        skew_before_mm,
        skew_after_mm: skew(board),
    }
}

fn couple(
    board: &mut BasicBoard,
    settings: &RouterSettings,
    pair: &DiffPair,
    (p, n): (i32, i32),
    protected: &[i32],
    keep_other_nets: bool,
) {
    if !complete(board, p) || !complete(board, n) {
        return;
    }

    let unrouted = incomplete_count(board);
    let mut best = score(board, pair, p, n);
    let mut best_board = None;

    for (lead, follower) in [(p, n), (n, p)] {
        for side in [1.0, -1.0] {
            let mut trial = board.clone();

            if !follow(
                &mut trial,
                settings,
                pair,
                (lead, follower),
                protected,
                side,
            ) {
                continue;
            }

            if keep_other_nets && incomplete_count(&trial) > unrouted {
                continue;
            }

            let trial_score = score(&trial, pair, p, n);

            if trial_score > best {
                best = trial_score;
                best_board = Some(trial);
            }
        }
    }

    if let Some(better) = best_board {
        *board = better;
    }
}

fn score(board: &BasicBoard, pair: &DiffPair, p: i32, n: i32) -> f64 {
    let difference = (net_length_mm(board, p, &[]) - net_length_mm(board, n, &[])).abs();

    coupled_mm(board, pair, p, n).max(coupled_mm(board, pair, n, p)) - 0.5 * difference
}

fn follow(
    board: &mut BasicBoard,
    settings: &RouterSettings,
    pair: &DiffPair,
    (lead, follower): (i32, i32),
    protected: &[i32],
    side: f64,
) -> bool {
    let Some(template) = traces_of(board, follower).into_iter().next() else {
        return false;
    };
    let follower_items = route_items(board, &[follower]);

    for id in &follower_items {
        board.remove_item(*id);
    }

    let unit_mm = board_unit_to_um(board) / 1000.0;
    let margin = (PROBE_MARGIN_UM / board_unit_to_um(board)).ceil() as i32;

    for lead_trace in traces_of(board, lead) {
        let ItemKind::PolylineTrace(trace) = &lead_trace.kind else {
            continue;
        };
        let ItemKind::PolylineTrace(model) = &template.kind else {
            continue;
        };
        let distance = f64::from(trace.half_width + model.half_width + 2 * margin)
            + gap_units(board, pair, &lead_trace, &template, trace.layer);
        let path = offset(&trace.polyline.corner_approx_arr(), distance * side);

        for run in free_runs(board, &path, &template, trace.layer, margin, unit_mm) {
            insert(board, &template, trace.layer, model.half_width, &run);
        }
    }

    route_nets(board, settings, &[follower], protected);
    remove_dangling_copper(board);

    complete(board, follower)
        && complete(board, lead)
        && traces_of(board, follower)
            .iter()
            .all(|t| t.clearance_violations(board).is_empty())
}

fn gap_units(board: &BasicBoard, pair: &DiffPair, lead: &Item, follower: &Item, layer: i32) -> f64 {
    let layer_name = board
        .layer_structure
        .layers
        .get(layer as usize)
        .map(|l| l.name.as_str())
        .unwrap_or_default();
    let gap_mm = pair
        .layer_gaps_mm
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(layer_name))
        .map(|(_, mm)| *mm)
        .or(pair.gap_mm);

    match gap_mm {
        Some(mm) => mm * 1000.0 / board_unit_to_um(board),
        None => f64::from(board.rules.clearance_matrix.value(
            lead.clearance_class as i32,
            follower.clearance_class as i32,
            layer,
            false,
        )),
    }
}

fn offset(corners: &[FloatPoint], distance: f64) -> Vec<FloatPoint> {
    let lines: Vec<(f64, f64, f64)> = corners
        .windows(2)
        .map(|w| shifted_line(w[0], w[1], distance))
        .collect();

    if lines.is_empty() {
        return Vec::new();
    }

    let mut points = vec![project(corners[0], lines[0])];

    for (i, pair) in lines.windows(2).enumerate() {
        points.push(
            intersection(pair[0], pair[1]).unwrap_or_else(|| project(corners[i + 1], pair[1])),
        );
    }

    points.push(project(corners[corners.len() - 1], lines[lines.len() - 1]));

    points
        .into_iter()
        .map(|p| FloatPoint::new(p.x.round(), p.y.round()))
        .collect()
}

fn shifted_line(from: FloatPoint, to: FloatPoint, distance: f64) -> (f64, f64, f64) {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    let straight = dx.abs() < 0.5 || dy.abs() < 0.5 || (dx.abs() - dy.abs()).abs() < 1.0;
    let (a, b) = if straight {
        (
            -dy.signum() * f64::from(dy.abs() >= 0.5),
            dx.signum() * f64::from(dx.abs() >= 0.5),
        )
    } else {
        let length = dx.hypot(dy);
        (-dy / length, dx / length)
    };
    let shift = distance * a.hypot(b);
    let shift = if straight { shift.round() } else { shift };

    (a, b, a * from.x + b * from.y + shift)
}

fn project(point: FloatPoint, (a, b, c): (f64, f64, f64)) -> FloatPoint {
    let t = (c - a * point.x - b * point.y) / (a * a + b * b);

    FloatPoint::new(point.x + a * t, point.y + b * t)
}

fn intersection(
    (a1, b1, c1): (f64, f64, f64),
    (a2, b2, c2): (f64, f64, f64),
) -> Option<FloatPoint> {
    let det = a1 * b2 - a2 * b1;

    (det.abs() > 1e-9)
        .then(|| FloatPoint::new((c1 * b2 - c2 * b1) / det, (a1 * c2 - a2 * c1) / det))
}

fn free_runs(
    board: &mut BasicBoard,
    path: &[FloatPoint],
    template: &Item,
    layer: i32,
    margin: i32,
    unit_mm: f64,
) -> Vec<Vec<IntPoint>> {
    let ItemKind::PolylineTrace(model) = &template.kind else {
        return Vec::new();
    };
    let piece = PIECE_MM / unit_mm;
    let mut runs = Vec::new();
    let mut run: Vec<FloatPoint> = Vec::new();

    for w in path.windows(2) {
        let pieces = (w[0].distance(w[1]) / piece).ceil().max(1.0) as usize;

        for k in 0..pieces {
            let at = |t: f64| {
                FloatPoint::new(
                    w[0].x + (w[1].x - w[0].x) * t,
                    w[0].y + (w[1].y - w[0].y) * t,
                )
            };
            let (from, to) = (
                at(k as f64 / pieces as f64),
                at((k + 1) as f64 / pieces as f64),
            );
            let probe = [
                FloatPoint::new(from.x.round(), from.y.round()),
                FloatPoint::new(to.x.round(), to.y.round()),
            ];

            if is_clear(board, template, layer, model.half_width + margin, &probe) {
                if run.is_empty() {
                    run.push(probe[0]);
                }

                run.push(probe[1]);
            } else {
                close_run(&mut runs, &mut run, unit_mm);
            }
        }
    }

    close_run(&mut runs, &mut run, unit_mm);

    runs
}

fn close_run(runs: &mut Vec<Vec<IntPoint>>, run: &mut Vec<FloatPoint>, unit_mm: f64) {
    let length: f64 = run.windows(2).map(|w| w[0].distance(w[1])).sum();
    let mut corners: Vec<IntPoint> = run
        .drain(..)
        .map(|p| IntPoint::new(p.x as i32, p.y as i32))
        .collect();
    corners.dedup();
    let mut i = 1;

    while i + 1 < corners.len() {
        let (a, b, c) = (corners[i - 1], corners[i], corners[i + 1]);
        let cross = i64::from(b.x - a.x) * i64::from(c.y - b.y)
            - i64::from(b.y - a.y) * i64::from(c.x - b.x);

        if cross == 0 {
            corners.remove(i);
        } else {
            i += 1;
        }
    }

    if length * unit_mm >= MIN_RUN_MM && corners.len() >= 2 {
        runs.push(corners);
    }
}

fn is_clear(
    board: &mut BasicBoard,
    template: &Item,
    layer: i32,
    half_width: i32,
    corners: &[FloatPoint],
) -> bool {
    let points: Vec<IntPoint> = corners
        .iter()
        .map(|p| IntPoint::new(p.x as i32, p.y as i32))
        .collect();

    match insert(board, template, layer, half_width, &points) {
        Some(probe) => {
            let clear = probe.clearance_violations(board).is_empty();
            board.remove_item(probe.id);

            clear
        }
        None => false,
    }
}

fn insert(
    board: &mut BasicBoard,
    template: &Item,
    layer: i32,
    half_width: i32,
    corners: &[IntPoint],
) -> Option<Arc<Item>> {
    let points: Vec<Point> = corners.iter().map(|c| Point::Int(*c)).collect();
    let polyline = Polyline::from_corners(&points).ok()?;

    board.insert_trace_without_cleaning(
        polyline,
        layer,
        half_width,
        &template.net_numbers,
        template.clearance_class,
        FixedState::Unfixed,
    )
}

fn coupled_mm(board: &BasicBoard, pair: &DiffPair, lead: i32, follower: i32) -> f64 {
    let unit_mm = board_unit_to_um(board) / 1000.0;
    let step = SAMPLE_MM / unit_mm;
    let lead_traces = traces_of(board, lead);
    let mut coupled = 0.0;

    for f in traces_of(board, follower) {
        let ItemKind::PolylineTrace(ft) = &f.kind else {
            continue;
        };
        let partners: Vec<(&Item, f64)> = lead_traces
            .iter()
            .filter_map(|l| match &l.kind {
                ItemKind::PolylineTrace(lt) if lt.layer == ft.layer => Some((
                    l.as_ref(),
                    f64::from(lt.half_width + ft.half_width)
                        + gap_units(board, pair, l, &f, ft.layer),
                )),
                _ => None,
            })
            .collect();

        for w in ft.polyline.corner_approx_arr().windows(2) {
            let samples = (w[0].distance(w[1]) / step).floor() as usize;

            for k in 0..samples {
                let t = (k as f64 + 0.5) / samples as f64;
                let point = FloatPoint::new(
                    w[0].x + (w[1].x - w[0].x) * t,
                    w[0].y + (w[1].y - w[0].y) * t,
                );
                let near = partners.iter().any(|(l, distance)| {
                    let d = distance_to_trace(point, l);

                    (d - distance).abs() <= 0.1 * distance
                });

                if near {
                    coupled += step * unit_mm;
                }
            }
        }
    }

    coupled
}

fn distance_to_trace(point: FloatPoint, item: &Item) -> f64 {
    let ItemKind::PolylineTrace(trace) = &item.kind else {
        return f64::INFINITY;
    };

    trace
        .polyline
        .corner_approx_arr()
        .windows(2)
        .map(|w| distance_to_segment(point, w[0], w[1]))
        .fold(f64::INFINITY, f64::min)
}

fn distance_to_segment(p: FloatPoint, a: FloatPoint, b: FloatPoint) -> f64 {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length2 = dx * dx + dy * dy;
    let t = if length2 == 0.0 {
        0.0
    } else {
        (((p.x - a.x) * dx + (p.y - a.y) * dy) / length2).clamp(0.0, 1.0)
    };

    p.distance(FloatPoint::new(a.x + dx * t, a.y + dy * t))
}

fn route_nets(board: &mut BasicBoard, settings: &RouterSettings, nets: &[i32], protected: &[i32]) {
    let mut router = ConnectionRouter::new(board, settings.clone());

    for _ in 0..ROUTE_ROUNDS {
        if nets.iter().all(|n| complete(board, *n)) {
            return;
        }

        route_round(board, &mut router, nets, protected);
    }
}

fn route_round(
    board: &mut BasicBoard,
    router: &mut ConnectionRouter,
    nets: &[i32],
    protected: &[i32],
) {
    let mut targets: Vec<(bool, i32, i32)> = board
        .items()
        .filter(|i| i.is_connectable())
        .flat_map(|i| {
            let pin = matches!(i.kind, ItemKind::Pin(_));

            nets.iter()
                .filter(|n| i.contains_net(**n))
                .map(move |n| (!pin, i.id, *n))
        })
        .collect();
    targets.sort();

    for (_, id, net) in targets {
        if complete(board, net) {
            continue;
        }

        let Some(item) = board.item(id).cloned() else {
            continue;
        };
        let mut ripped = ItemSet::new();
        let mut attempt = ConnectionAttempt {
            item: &item,
            net_number: net,
            ripped_items: &mut ripped,
            ripup_costs: None,
            pass_no: 1,
            nets_not_to_rip: protected,
        };
        board.start_marking_changed_area();
        router.route(board, &mut attempt);
    }
}

fn complete(board: &BasicBoard, net: i32) -> bool {
    incomplete_counts(board).get(&net).copied().unwrap_or(0) == 0
}

fn net_number(board: &BasicBoard, name: &str) -> Option<i32> {
    board
        .rules
        .nets
        .get_by_name(name)
        .first()
        .map(|n| n.net_number)
}

fn traces_of(board: &BasicBoard, net: i32) -> Vec<Arc<Item>> {
    board
        .items()
        .filter(|i| matches!(i.kind, ItemKind::PolylineTrace(_)) && i.contains_net(net))
        .cloned()
        .collect()
}

fn route_items(board: &BasicBoard, nets: &[i32]) -> Vec<i32> {
    board
        .items()
        .filter(|i| {
            matches!(i.kind, ItemKind::PolylineTrace(_) | ItemKind::Via(_))
                && !i.fixed_state.is_fix()
                && nets.iter().any(|n| i.contains_net(*n))
        })
        .map(|i| i.id)
        .collect()
}

fn blocking_pairs(board: &BasicBoard, held: &[(i32, i32)]) -> Vec<(i32, i32)> {
    let min_margin = 1000.0 / board_unit_to_um(board);
    let corridors: Vec<IntBox> = all_airlines(board)
        .iter()
        .map(|a| {
            let (from, to) = (a.from_corner, a.to_corner);
            let margin = (from.distance(to) / 2.0).max(min_margin);

            IntBox::new(
                from.x.min(to.x) as i32,
                from.y.min(to.y) as i32,
                from.x.max(to.x).ceil() as i32,
                from.y.max(to.y).ceil() as i32,
            )
            .offset(margin)
        })
        .collect();

    let blocked = |(p, n): (i32, i32)| {
        let boxes: Vec<IntBox> = board
            .items()
            .filter(|i| {
                (i.contains_net(p) || i.contains_net(n))
                    && matches!(i.kind, ItemKind::PolylineTrace(_) | ItemKind::Via(_))
            })
            .map(|i| i.bounding_box(board))
            .collect();

        corridors
            .iter()
            .filter(|c| boxes.iter().any(|b| c.intersects(b)))
            .count()
    };

    held.iter()
        .copied()
        .map(|pair| (blocked(pair), pair))
        .filter(|(count, _)| *count > 0)
        .max_by_key(|(count, _)| *count)
        .map(|(_, pair)| pair)
        .into_iter()
        .collect()
}

fn set_fixed(board: &mut BasicBoard, ids: &[i32], state: FixedState) {
    for id in ids {
        board.set_fixed_state(*id, state);
    }
}
