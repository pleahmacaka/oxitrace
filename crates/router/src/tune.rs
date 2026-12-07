use std::collections::BTreeMap;
use std::sync::Arc;

use oxitrace_board::drc::board_unit_to_um;
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_geometry::{FloatPoint, IntPoint, Point, Polyline};
use rustc_hash::FxHashMap;

const AMPLITUDES_MM: [f64; 8] = [2.0, 1.5, 1.0, 0.75, 0.45, 0.3, 0.2, 0.15];
const PROBE_MARGIN_UM: f64 = 5.0;
const START_POSITIONS: usize = 6;

#[derive(Clone, Debug, PartialEq)]
pub struct TuneGroup {
    pub name: String,
    pub tolerance_mm: f64,
    pub target_mm: Option<f64>,
    pub patterns: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TuneResult {
    pub group: String,
    pub net: String,
    pub target_mm: f64,
    pub before_mm: f64,
    pub after_mm: f64,
}

impl TuneResult {
    pub fn missing_mm(&self, tolerance_mm: f64) -> f64 {
        (self.target_mm - tolerance_mm - self.after_mm).max(0.0)
    }
}

pub fn parse_tune_file(text: &str) -> Result<Vec<TuneGroup>, String> {
    let mut groups: Vec<TuneGroup> = Vec::new();

    for (number, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or_default().trim();

        if line.is_empty() {
            continue;
        }

        let mut words = line.split_whitespace();

        if line.starts_with("group ") {
            words.next();
            let name = words
                .next()
                .ok_or_else(|| format!("line {}: group without a name", number + 1))?;
            let mut group = TuneGroup {
                name: name.to_string(),
                tolerance_mm: 0.5,
                target_mm: None,
                patterns: Vec::new(),
            };

            for option in words {
                let (key, value) = option
                    .split_once('=')
                    .ok_or_else(|| format!("line {}: expected key=value", number + 1))?;
                let value: f64 = value
                    .parse()
                    .map_err(|_| format!("line {}: invalid number {value}", number + 1))?;

                match key {
                    "tolerance" => group.tolerance_mm = value.abs(),
                    "target" => group.target_mm = Some(value),
                    _ => return Err(format!("line {}: unknown option {key}", number + 1)),
                }
            }

            groups.push(group);
        } else {
            let group = groups
                .last_mut()
                .ok_or_else(|| format!("line {}: net pattern before any group", number + 1))?;
            group.patterns.extend(words.map(str::to_string));
        }
    }

    Ok(groups)
}

pub fn parse_layer_heights(text: &str) -> Result<Vec<f64>, String> {
    text.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().map_err(|_| format!("invalid layer height {s}")))
        .collect()
}

pub fn matches_pattern(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();

    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };

    let parts: Vec<&str> = parts.collect();

    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };

    for part in middle {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }

    rest.len() >= last.len() && rest.ends_with(last)
}

pub fn net_length_mm(board: &BasicBoard, net: i32, layer_heights_mm: &[f64]) -> f64 {
    let mm = board_unit_to_um(board) / 1000.0;
    let mut length = 0.0;
    let mut trace_ends: Vec<(IntPoint, i32)> = Vec::new();

    for item in board.items().filter(|i| i.contains_net(net)) {
        if let ItemKind::PolylineTrace(trace) = &item.kind {
            length += trace.polyline.length_approx() * mm;

            for corner in [0, trace.polyline.corner_count() - 1] {
                trace_ends.push((rounded(trace.polyline.corner_approx(corner)), trace.layer));
            }
        }
    }

    if layer_heights_mm.is_empty() {
        return length;
    }

    for item in board.items().filter(|i| i.contains_net(net) && i.is_via()) {
        let Some(center) = item.drill_center_point(board) else {
            continue;
        };
        let heights: Vec<f64> = trace_ends
            .iter()
            .filter(|(end, _)| *end == rounded(center.to_float()))
            .filter_map(|(_, layer)| layer_heights_mm.get(*layer as usize).copied())
            .collect();
        let top = heights.iter().copied().fold(f64::INFINITY, f64::min);
        let bottom = heights.iter().copied().fold(f64::NEG_INFINITY, f64::max);

        if bottom > top {
            length += bottom - top;
        }
    }

    length
}

pub fn tune(
    board: &mut BasicBoard,
    groups: &[TuneGroup],
    layer_heights_mm: &[f64],
) -> Vec<TuneResult> {
    let mut results = Vec::new();

    for group in groups {
        let nets: Vec<(i32, String)> = board
            .rules
            .nets
            .all()
            .iter()
            .filter(|n| group.patterns.iter().any(|p| matches_pattern(p, &n.name)))
            .map(|n| (n.net_number, n.name.clone()))
            .collect();
        let lengths: BTreeMap<i32, f64> = nets
            .iter()
            .map(|(n, _)| (*n, net_length_mm(board, *n, layer_heights_mm)))
            .collect();
        let target = group
            .target_mm
            .unwrap_or_else(|| lengths.values().copied().fold(0.0, f64::max));

        for (net, name) in nets {
            let before = lengths[&net];
            let wanted = target - group.tolerance_mm / 2.0 - before;

            if before < target - group.tolerance_mm && wanted > 0.0 {
                lengthen_net(board, net, wanted);
            }

            results.push(TuneResult {
                group: group.name.clone(),
                net: name,
                target_mm: target,
                before_mm: before,
                after_mm: net_length_mm(board, net, layer_heights_mm),
            });
        }
    }

    results
}

fn lengthen_net(board: &mut BasicBoard, net: i32, mut missing_mm: f64) {
    let mut tried = Vec::new();

    while missing_mm > 0.01 {
        let Some(trace) = longest_untried_trace(board, net, &tried) else {
            return;
        };
        tried.push(trace.id);
        let before = net_length_mm(board, net, &[]);
        meander(board, &trace, missing_mm);
        missing_mm -= net_length_mm(board, net, &[]) - before;
    }
}

fn longest_untried_trace(board: &BasicBoard, net: i32, tried: &[i32]) -> Option<Arc<Item>> {
    board
        .items()
        .filter(|i| i.contains_net(net) && i.is_routable() && !tried.contains(&i.id))
        .filter_map(|i| longest_segment(i).map(|(_, length)| (i, length)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| Arc::clone(i))
}

fn longest_segment(item: &Item) -> Option<(usize, f64)> {
    let ItemKind::PolylineTrace(trace) = &item.kind else {
        return None;
    };
    let corners = trace.polyline.corner_approx_arr();

    (0..corners.len().saturating_sub(1))
        .filter(|&i| step(corners[i], corners[i + 1]).is_some())
        .map(|i| (i, corners[i].distance(corners[i + 1])))
        .max_by(|a, b| a.1.total_cmp(&b.1))
}

pub(crate) fn step(from: FloatPoint, to: FloatPoint) -> Option<(i32, i32)> {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let sign = |v: f64| if v.abs() < 0.5 { 0 } else { v.signum() as i32 };
    let (sx, sy) = (sign(dx), sign(dy));

    let straight = sx == 0 || sy == 0 || (dx.abs() - dy.abs()).abs() < 1.0;

    (straight && (sx, sy) != (0, 0)).then_some((sx, sy))
}

fn meander(board: &mut BasicBoard, trace_item: &Item, missing_mm: f64) -> f64 {
    let ItemKind::PolylineTrace(trace) = &trace_item.kind else {
        return 0.0;
    };
    let corners = trace.polyline.corner_approx_arr();
    let mut segments: Vec<(usize, f64)> = (0..corners.len().saturating_sub(1))
        .filter(|&i| step(corners[i], corners[i + 1]).is_some())
        .map(|i| (i, corners[i].distance(corners[i + 1])))
        .collect();
    segments.sort_by(|a, b| b.1.total_cmp(&a.1));

    for (segment, _) in segments {
        let added = meander_segment(board, trace_item, segment, missing_mm);

        if added > 0.0 {
            return added;
        }
    }

    0.0
}

fn meander_segment(
    board: &mut BasicBoard,
    trace_item: &Item,
    segment: usize,
    missing_mm: f64,
) -> f64 {
    let ItemKind::PolylineTrace(trace) = &trace_item.kind else {
        return 0.0;
    };
    let mm = board_unit_to_um(board) / 1000.0;
    let corners = trace.polyline.corner_approx_arr();
    let (from, to) = (corners[segment], corners[segment + 1]);
    let Some((sx, sy)) = step(from, to) else {
        return 0.0;
    };
    let unit = f64::from(sx * sx + sy * sy).sqrt();
    let width = 2.0 * f64::from(trace.half_width);
    let clearance = f64::from(board.rules.clearance_matrix.value(
        trace_item.clearance_class as i32,
        trace_item.clearance_class as i32,
        trace.layer,
        false,
    ));
    let pitch = (3.0 * width).max(width + clearance);
    let available = from.distance(to) - 2.0 * pitch;

    for amplitude_mm in AMPLITUDES_MM {
        let amplitude = amplitude_mm / mm;
        let most = ((missing_mm / (2.0 * amplitude_mm)).ceil() as usize)
            .min((available / (2.0 * pitch)).floor().max(0.0) as usize);
        let mut counts = vec![most, most / 2, 1];
        counts.retain(|&c| c > 0 && c <= most);
        counts.dedup();

        for bumps in counts {
            let last_mm = ((missing_mm - 2.0 * amplitude_mm * (bumps - 1) as f64) / 2.0)
                .clamp(0.0, amplitude_mm);
            let slack = (available - 2.0 * pitch * bumps as f64).max(0.0);

            for position in 0..START_POSITIONS {
                let start = slack * position as f64 / (START_POSITIONS - 1) as f64;

                for side in [1, -1] {
                    let normal = (-sy * side, sx * side);
                    let shape = Bumps {
                        base: rounded(from),
                        direction: (sx, sy),
                        unit,
                        normal,
                        pitch,
                        amplitude,
                        count: bumps,
                        last_amplitude: last_mm / mm,
                        start,
                    };
                    let mut new_corners: Vec<IntPoint> =
                        corners[..=segment].iter().map(|c| rounded(*c)).collect();
                    new_corners.extend(shape.points());
                    new_corners.extend(corners[segment + 1..].iter().map(|c| rounded(*c)));

                    if replace_if_clear(board, trace_item, &new_corners).is_some() {
                        return 2.0 * amplitude_mm * (bumps - 1) as f64 + 2.0 * last_mm;
                    }
                }
            }
        }
    }

    0.0
}

struct Bumps {
    base: IntPoint,
    direction: (i32, i32),
    unit: f64,
    normal: (i32, i32),
    pitch: f64,
    amplitude: f64,
    count: usize,
    last_amplitude: f64,
    start: f64,
}

impl Bumps {
    fn points(&self) -> Vec<IntPoint> {
        let (sx, sy) = self.direction;
        let (nx, ny) = self.normal;
        let along = (self.pitch / self.unit).round();
        let base = self.base;
        let bumps = self.count;
        let amplitude = self.amplitude;
        let last_amplitude = self.last_amplitude;
        let unit = self.unit;
        let mut points = Vec::new();
        let mut offset = along + (self.start / unit).round();

        for b in 0..bumps {
            let height = if b + 1 == bumps {
                last_amplitude
            } else {
                amplitude
            };
            let up = (height / unit).round();
            let at = |a: f64, h: f64| {
                IntPoint::new(
                    base.x + (a * f64::from(sx) + h * f64::from(nx)) as i32,
                    base.y + (a * f64::from(sy) + h * f64::from(ny)) as i32,
                )
            };

            points.push(at(offset, 0.0));
            points.push(at(offset, up));
            points.push(at(offset + along, up));
            points.push(at(offset + along, 0.0));
            offset += 2.0 * along;
        }

        points
    }
}

pub(crate) fn replace_if_clear(
    board: &mut BasicBoard,
    original: &Item,
    corners: &[IntPoint],
) -> Option<Arc<Item>> {
    let ItemKind::PolylineTrace(trace) = &original.kind else {
        return None;
    };
    let points: Vec<Point> = corners.iter().map(|c| Point::Int(*c)).collect();
    let Ok(polyline) = Polyline::from_corners(&points) else {
        return None;
    };
    let margin = (PROBE_MARGIN_UM / board_unit_to_um(board)).ceil() as i32;
    let insert = |board: &mut BasicBoard, polyline: Polyline, half_width: i32| {
        board.insert_trace_without_cleaning(
            polyline,
            trace.layer,
            half_width,
            &original.net_numbers,
            original.clearance_class,
            original.fixed_state,
        )
    };

    let probe_gaps = |board: &mut BasicBoard, polyline: Polyline| {
        let probe = insert(board, polyline, trace.half_width + margin)?;
        let mut gaps: FxHashMap<i32, f64> = FxHashMap::default();

        for v in probe.clearance_violations(board) {
            let other = if v.first_item.id == probe.id {
                &v.second_item
            } else {
                &v.first_item
            };
            let gap = gaps.entry(other.id).or_insert(f64::INFINITY);
            *gap = gap.min(v.actual_clearance);
        }

        board.remove_item(probe.id);

        Some(gaps)
    };
    let existing = probe_gaps(board, trace.polyline.clone()).unwrap_or_default();
    let clear = probe_gaps(board, polyline.clone()).is_some_and(|gaps| {
        gaps.iter()
            .all(|(id, gap)| existing.get(id).is_some_and(|before| *gap >= before - 1.0))
    });

    if !clear {
        return None;
    }

    board.remove_item(original.id);

    let replaced = insert(board, polyline, trace.half_width);

    if replaced.is_none() {
        insert(board, trace.polyline.clone(), trace.half_width);
    }

    replaced
}

pub(crate) fn rounded(point: FloatPoint) -> IntPoint {
    IntPoint::new(point.x.round() as i32, point.y.round() as i32)
}
