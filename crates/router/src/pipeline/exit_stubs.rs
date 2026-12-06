// ported from: autoroute/pipeline/ExitStubs.java

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use oxitrace_board::drc::is_same_logical_pad;
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_board::rules::clearance_matrix::ClearanceMatrix;
use oxitrace_board::structure::{FixedState, Unit};
use oxitrace_geometry::{
    FloatPoint, IntBox, IntPoint, Point, Polyline, PolylineShapeOps, TileShape,
};

use super::batch_fanout::pin_center;
use crate::maze::connectable_items;
use crate::net_incompletes::net_incomplete_count;
use crate::settings::RouterSettings;

pub const PLACED_STATE: FixedState = FixedState::UserFixed;

pub const MIN_PINS: usize = 8;

const MARGIN: i32 = ClearanceMatrix::CLEARANCE_SAFETY_MARGIN;

pub const TIGHT_SLACK: i32 = 2 * MARGIN;

const TIGHT: f64 = TIGHT_SLACK as f64;

pub const INWARD_REACH_PAD_LENGTHS: f64 = 3.0;

const ROOT2: f64 = std::f64::consts::SQRT_2;

type Planner<'a> = &'a mut dyn FnMut(&mut BasicBoard) -> Vec<Stub>;

#[derive(Clone, Debug)]
pub struct Stub {
    pub pin: Arc<Item>,
    pub end: IntPoint,
    pub half_width: i32,
    pub inward: bool,
    pub slack: f64,
    pub bend: Option<IntPoint>,
    pub mirror: Option<(IntPoint, IntPoint)>,
}

impl Stub {
    fn straight(pin: &Arc<Item>, end: IntPoint, half_width: i32, inward: bool, slack: f64) -> Stub {
        Stub {
            pin: Arc::clone(pin),
            end,
            half_width,
            inward,
            slack,
            bend: None,
            mirror: None,
        }
    }

    fn with_end(&self, end: IntPoint, bend: Option<IntPoint>) -> Stub {
        Stub {
            pin: Arc::clone(&self.pin),
            end,
            half_width: self.half_width,
            inward: false,
            slack: self.slack,
            bend,
            mirror: None,
        }
    }

    pub fn corners(&self, centre: IntPoint) -> Vec<IntPoint> {
        match self.bend {
            Some(bend) => vec![centre, bend, self.end],
            None => vec![centre, self.end],
        }
    }

    pub fn mirrored(&self) -> Option<Stub> {
        self.mirror.map(|(bend, end)| Stub {
            pin: Arc::clone(&self.pin),
            end,
            half_width: self.half_width,
            inward: self.inward,
            slack: self.slack,
            bend: Some(bend),
            mirror: None,
        })
    }
}

fn signum(v: i32) -> i32 {
    v.signum()
}

fn ip(x: i32, y: i32) -> IntPoint {
    IntPoint::new(x, y)
}

fn polyline(points: &[IntPoint]) -> Option<Polyline> {
    let corners: Vec<Point> = points.iter().map(|p| Point::Int(*p)).collect();

    Polyline::from_corners(&corners).ok()
}

fn check_trace(
    board: &mut BasicBoard,
    points: &[IntPoint],
    layer: i32,
    half: i32,
    net: i32,
    trace_class: i32,
) -> bool {
    polyline(points).is_some_and(|line| {
        board.check_polyline_trace(&line, layer, half, &[net], trace_class as usize)
    })
}

pub fn centre(board: &BasicBoard, pin: &Item) -> IntPoint {
    pin_center(board, pin).unwrap_or(IntPoint::new(0, 0))
}

fn first_tile(board: &BasicBoard, pin: &Item) -> Option<TileShape> {
    pin.tile_shape(board, 0)
}

fn trace_class(board: &BasicBoard, pin: &Item) -> i32 {
    let net = board
        .rules
        .nets
        .get(pin.net_numbers[0])
        .expect("net of pin");

    board
        .rules
        .net_classes
        .get(net.net_class())
        .trace_clearance_class()
}

fn box_contains(b: &IntBox, p: IntPoint) -> bool {
    p.x >= b.ll.x && p.y >= b.ll.y && p.x <= b.ur.x && p.y <= b.ur.y
}

struct PlacedStub {
    stub: Stub,
    traces: Vec<i32>,
}

pub fn apply(settings: &RouterSettings, board: &mut BasicBoard) -> Vec<i32> {
    if !settings.exit_stubs {
        return Vec::new();
    }

    let before: HashSet<i32> = board.items().map(|i| i.id).collect();
    let stubs = plan(board, Some(settings));
    let mut inserted: Vec<PlacedStub> = Vec::new();

    for planned in stubs {
        let mut stub = planned;
        let net = stub.pin.net_numbers[0];
        let layer = stub.pin.first_layer(board);
        let class = trace_class(board, &stub.pin);
        let centre = centre(board, &stub.pin);

        if path_slack(
            board,
            &stub.corners(centre),
            layer,
            stub.half_width,
            net,
            class,
        ) < 0.0
        {
            match stub.mirrored() {
                Some(mirrored)
                    if path_slack(
                        board,
                        &mirrored.corners(centre),
                        layer,
                        mirrored.half_width,
                        net,
                        class,
                    ) >= 0.0 =>
                {
                    stub = mirrored;
                }
                _ => continue,
            }
        }

        let before_stub: HashSet<i32> = board.items().map(|i| i.id).collect();

        if let Some(line) = polyline(&stub.corners(centre)) {
            board.insert_trace(
                line,
                layer,
                stub.half_width,
                &[net],
                class as usize,
                PLACED_STATE,
            );
        }

        let traces = board
            .items()
            .filter(|i| i.trace().is_some() && !before_stub.contains(&i.id))
            .map(|i| i.id)
            .collect();
        inserted.push(PlacedStub { stub, traces });
    }

    let mut removed = true;

    while removed {
        removed = false;
        let mut index = 0;

        while index < inserted.len() {
            let entry = &inserted[index];

            if entry.stub.inward || end_reachable(board, &entry.stub) {
                index += 1;
                continue;
            }

            for &trace in &entry.traces {
                if board.is_on_board(trace) {
                    board.set_fixed_state(trace, FixedState::Unfixed);
                    board.remove_item(trace);
                }
            }

            inserted.remove(index);
            removed = true;
        }
    }

    let mut new_ids: Vec<i32> = board
        .items()
        .filter(|i| i.trace().is_some() && i.fixed_state == PLACED_STATE && !before.contains(&i.id))
        .map(|i| i.id)
        .collect();
    new_ids.sort_unstable();

    new_ids
}

fn probe_directions(dx: i32, dy: i32) -> [(i32, i32); 3] {
    [
        (dx, dy),
        (signum(dx - dy), signum(dx + dy)),
        (signum(dx + dy), signum(dy - dx)),
    ]
}

pub fn end_reachable(board: &mut BasicBoard, stub: &Stub) -> bool {
    let net = stub.pin.net_numbers[0];
    let layer = stub.pin.first_layer(board);
    let class = trace_class(board, &stub.pin);
    let from = stub.bend.unwrap_or_else(|| centre(board, &stub.pin));
    let dx = signum(stub.end.x - from.x);
    let dy = signum(stub.end.y - from.y);
    let length = end_probe_length(board, stub.end, layer, stub.half_width, net, class);

    probe_directions(dx, dy).into_iter().any(|(px, py)| {
        let far = ip(stub.end.x + px * length, stub.end.y + py * length);

        check_trace(board, &[stub.end, far], layer, stub.half_width, net, class)
    })
}

pub fn end_probe_length(
    board: &BasicBoard,
    end: IntPoint,
    layer: i32,
    half: i32,
    net: i32,
    class: i32,
) -> i32 {
    let matrix = &board.rules.clearance_matrix;
    let mut length = half + matrix.value(class, class, layer, false) + MARGIN;
    let widest = half + matrix.max_value(class, layer) + MARGIN;

    if widest <= length {
        return length;
    }

    let reach = length;
    let search = widest + reach;
    let area = IntBox::new(
        end.x - search,
        end.y - search,
        end.x + search,
        end.y + search,
    );
    let at = end.to_float();

    for item in board
        .overlapping_objects(&TileShape::Box(area), layer)
        .values()
    {
        if !item.is_trace_obstacle(net) {
            continue;
        }

        let needed = half + matrix.value(item.clearance_class as i32, class, layer, false) + MARGIN;

        if needed <= length {
            continue;
        }

        for i in 0..item.tile_shape_count(board) {
            if item.shape_layer(board, i) != layer || !item.is_trace_obstacle_at(board, net, i) {
                continue;
            }

            let Some(shape) = item.tile_shape(board, i) else {
                continue;
            };

            if !shape.is_empty() && segment_distance(at, at, &shape) <= f64::from(needed + reach) {
                length = needed;
                break;
            }
        }
    }

    length
}

pub fn plan(board: &mut BasicBoard, settings: Option<&RouterSettings>) -> Vec<Stub> {
    let mut pins_of_net: HashMap<i32, i32> = HashMap::new();

    for pin in board.pins() {
        for &net in &pin.net_numbers {
            *pins_of_net.entry(net).or_insert(0) += 1;
        }
    }

    let mut result = Vec::new();

    for component_id in 1..=board.components.count() as i32 {
        let pins = super::ball_grid::component_pins(board, component_id);

        if pins.len() < MIN_PINS {
            continue;
        }

        let count = pins.len() as f64;
        let cx = pins
            .iter()
            .map(|p| f64::from(centre(board, p).x))
            .sum::<f64>()
            / count;
        let cy = pins
            .iter()
            .map(|p| f64::from(centre(board, p).y))
            .sum::<f64>()
            / count;
        let mut sorted = pins.clone();
        sorted.sort_by_key(|p| p.id);
        let mut part = Vec::new();

        for pin in &sorted {
            let (outward, inward) = outward(board, settings, pin, &pins, &pins_of_net, cx, cy);
            part.extend(outward);
            part.extend(inward);
        }

        result.extend(fans(board, part));
    }

    result
}

struct RowEntry {
    stub: Stub,
    centre: IntPoint,
    lateral: i32,
}

fn row_pitch(laterals: impl Iterator<Item = i32> + Clone) -> i32 {
    let values: Vec<i32> = laterals.collect();

    if values.len() < 2 {
        return 0;
    }

    values.windows(2).map(|w| w[1] - w[0]).min().unwrap_or(0)
}

fn compute_if_absent_order(hashes: &[i32]) -> Vec<usize> {
    let spread = |h: i32| (h ^ ((h as u32) >> 16) as i32) as u32 as usize;
    let mut table: Vec<Vec<usize>> = Vec::new();

    for (position, &hash) in hashes.iter().enumerate() {
        if table.is_empty() || position > table.len() * 3 / 4 {
            let capacity = (table.len() * 2).max(16);
            let mut grown = vec![Vec::new(); capacity];

            for p in table.into_iter().flatten() {
                grown[spread(hashes[p]) & (capacity - 1)].push(p);
            }

            table = grown;
        }

        let index = spread(hash) & (table.len() - 1);
        // HashMap.computeIfAbsent links a new key at the head of its bucket, unlike put
        table[index].insert(0, position);
    }

    table.into_iter().flatten().collect()
}

fn fans(board: &mut BasicBoard, stubs: Vec<Stub>) -> Vec<Stub> {
    let inward_pins: HashSet<i32> = stubs
        .iter()
        .filter(|s| s.inward)
        .map(|s| s.pin.id)
        .collect();
    let mut result = Vec::new();
    let mut diagonal = Vec::new();
    let mut keys: Vec<(i32, i32, i32)> = Vec::new();
    let mut rows: Vec<Vec<RowEntry>> = Vec::new();

    for stub in stubs {
        if stub.inward || stub.bend.is_some() {
            result.push(stub);
            continue;
        }

        let centre = centre(board, &stub.pin);
        let dx = signum(stub.end.x - centre.x);
        let dy = signum(stub.end.y - centre.y);

        if dx != 0 && dy != 0 {
            diagonal.push(stub);
            continue;
        }

        let pad = first_tile(board, &stub.pin).map_or(IntBox::EMPTY, |t| t.bounding_box());
        let line = if dx != 0 {
            if dx > 0 { pad.ur.x } else { pad.ll.x }
        } else if dy > 0 {
            pad.ur.y
        } else {
            pad.ll.y
        };
        let key = (dx, dy, line);
        let lateral = if dx != 0 { centre.y } else { centre.x };
        let entry = RowEntry {
            stub,
            centre,
            lateral,
        };

        match keys.iter().position(|k| *k == key) {
            Some(index) => rows[index].push(entry),
            None => {
                keys.push(key);
                rows.push(vec![entry]);
            }
        }
    }

    let hashes: Vec<i32> = keys
        .iter()
        .map(|&(dx, dy, line)| {
            31i32
                .wrapping_mul(31i32.wrapping_mul(dx).wrapping_add(dy))
                .wrapping_add(line)
        })
        .collect();
    let mut rows: Vec<Option<Vec<RowEntry>>> = rows.into_iter().map(Some).collect();

    for position in compute_if_absent_order(&hashes) {
        let (dx, dy, line) = keys[position];
        let mut all = rows[position].take().expect("row visited once");
        all.sort_by_key(|e| e.lateral);
        let pitch = row_pitch(all.iter().map(|e| e.lateral));
        let mut runs: Vec<Vec<RowEntry>> = Vec::new();

        for entry in all {
            let split = runs.last().is_none_or(|run: &Vec<RowEntry>| {
                entry.lateral - run.last().expect("run not empty").lateral > pitch * 3 / 2
            });

            if split {
                runs.push(Vec::new());
            }

            runs.last_mut().expect("run").push(entry);
        }

        for run in &runs {
            let planned = fan_out(board, run, dx, dy, line, false);
            result.extend(reachable(
                board,
                planned,
                &mut |b| fan_out(b, run, dx, dy, line, true),
                Some(&mut |b: &mut BasicBoard| staircase(b, run, dx, dy, line)),
                run.len(),
                Some(&inward_pins),
            ));
        }
    }

    result.extend(diagonal_fans(board, diagonal));

    result
}

struct DiagEntry {
    stub: Stub,
    centre: IntPoint,
    lateral: f64,
}

fn diagonal_fans(board: &mut BasicBoard, stubs: Vec<Stub>) -> Vec<Stub> {
    let mut result = Vec::new();
    let mut rows: Vec<(i32, i32, f64, Vec<DiagEntry>)> = Vec::new();

    for stub in stubs {
        let centre = centre(board, &stub.pin);
        let dx = signum(stub.end.x - centre.x);
        let dy = signum(stub.end.y - centre.y);
        let corners = first_tile(board, &stub.pin).map_or_else(Vec::new, |t| t.corner_approx_arr());
        let mut line = -f64::MAX;

        for c in corners {
            let value = (c.x * f64::from(dx) + c.y * f64::from(dy)) / ROOT2;

            if value > line {
                line = value;
            }
        }

        let lateral =
            (f64::from(centre.x) * f64::from(-dy) + f64::from(centre.y) * f64::from(dx)) / ROOT2;
        let entry = DiagEntry {
            stub,
            centre,
            lateral,
        };

        match rows
            .iter_mut()
            .find(|r| r.0 == dx && r.1 == dy && (r.2 - line).abs() <= 4.0)
        {
            Some(row) => row.3.push(entry),
            None => rows.push((dx, dy, line, vec![entry])),
        }
    }

    for (dx, dy, _, mut all) in rows {
        all.sort_by(|a, b| a.lateral.total_cmp(&b.lateral));
        let pitch = if all.len() > 1 {
            all.windows(2)
                .map(|w| w[1].lateral - w[0].lateral)
                .fold(f64::MAX, f64::min)
        } else {
            0.0
        };
        let mut runs: Vec<Vec<DiagEntry>> = Vec::new();

        for entry in all {
            let split = runs.last().is_none_or(|run: &Vec<DiagEntry>| {
                entry.lateral - run.last().expect("run not empty").lateral > pitch * 1.5
            });

            if split {
                runs.push(Vec::new());
            }

            runs.last_mut().expect("run").push(entry);
        }

        for run in &runs {
            let planned = diagonal_fan_out(board, run, dx, dy, false);
            result.extend(reachable(
                board,
                planned,
                &mut |b| diagonal_fan_out(b, run, dx, dy, true),
                None,
                0,
                None,
            ));
        }
    }

    result
}

fn run_spacing(board: &BasicBoard, pins: &[&Arc<Item>], layer: i32) -> i32 {
    let matrix = &board.rules.clearance_matrix;

    pins.windows(2)
        .map(|w| {
            matrix.value(
                trace_class(board, w[0]),
                trace_class(board, w[1]),
                layer,
                true,
            )
        })
        .max()
        .unwrap_or(0)
        .max(0)
}

fn side_of(i: usize, n: usize) -> i32 {
    match (2 * i + 1).cmp(&n) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Greater => 1,
        std::cmp::Ordering::Equal => 0,
    }
}

fn diagonal_fan_out(
    board: &mut BasicBoard,
    run: &[DiagEntry],
    dx: i32,
    dy: i32,
    force: bool,
) -> Vec<Stub> {
    let straight: Vec<Stub> = run.iter().map(|e| e.stub.clone()).collect();

    if run.len() < 2 {
        return straight;
    }

    let layer = run[0].stub.pin.first_layer(board);
    let half = run.iter().map(|e| e.stub.half_width).max().unwrap_or(0);
    let pitch = run
        .windows(2)
        .map(|w| w[1].lateral - w[0].lateral)
        .fold(f64::MAX, f64::min);
    let pins: Vec<&Arc<Item>> = run.iter().map(|e| &e.stub.pin).collect();
    let between = run_spacing(board, &pins, layer);

    if !force && pitch - f64::from(2 * half) >= f64::from(between + TIGHT_SLACK) {
        return straight;
    }

    let Some(diag) = first_tile(board, &run[0].stub.pin).and_then(|t| diagonal(&t)) else {
        return straight;
    };
    let spread = 2 * half + between + TIGHT_SLACK;
    let rise = f64::from(MARGIN).max((f64::from(spread) * ROOT2 - pitch).ceil());
    let tip_steps = (diag.half_length / ROOT2).ceil() as i32;
    let c0 = run[0].centre;
    let (_, required) = slack(
        board,
        c0,
        ip(c0.x + dx * tip_steps, c0.y + dy * tip_steps),
        layer,
        half,
        run[0].stub.pin.net_numbers[0],
        trace_class(board, &run[0].stub.pin),
    );
    let first = f64::from(MARGIN)
        .max((f64::from(half + required) * ROOT2).ceil() - (pitch - diag.half_width))
        + f64::from(MARGIN);
    let reach = (f64::from(half + between) + f64::from(MARGIN) * ROOT2).ceil();
    let n = run.len();
    let mut result = Vec::new();

    for (i, entry) in run.iter().enumerate() {
        let stub = &entry.stub;
        let centre = entry.centre;
        let net = stub.pin.net_numbers[0];
        let class = trace_class(board, &stub.pin);
        let side = side_of(i, n);
        let level = if side < 0 {
            i
        } else if side > 0 {
            n - 1 - i
        } else {
            (n - 1) / 2
        };
        let bend_steps = tip_steps + ((first + level as f64 * rise) / ROOT2).ceil() as i32;
        let bend_at = ip(centre.x + dx * bend_steps, centre.y + dy * bend_steps);
        let fan = if side == 0 {
            let end_steps = bend_steps + (2.0 * reach / ROOT2).ceil() as i32;
            stub.with_end(
                ip(centre.x + dx * end_steps, centre.y + dy * end_steps),
                None,
            )
        } else {
            let a = (dx, 0);
            let b = (0, dy);
            let turn = if signum(a.0 * -dy + a.1 * dx) == side {
                a
            } else {
                b
            };
            let reach = reach as i32;
            stub.with_end(
                ip(bend_at.x + turn.0 * reach, bend_at.y + turn.1 * reach),
                Some(bend_at),
            )
        };

        if path_slack(
            board,
            &fan.corners(centre),
            layer,
            fan.half_width,
            net,
            class,
        ) >= 0.0
        {
            result.push(fan);
        }
    }

    result
}

fn reached_count(board: &mut BasicBoard, stubs: &[Stub], excluded: Option<&HashSet<i32>>) -> usize {
    stubs
        .iter()
        .filter(|s| {
            excluded.is_none_or(|pins| !pins.contains(&s.pin.id))
                && reachable_among(board, s, stubs)
        })
        .count()
}

fn reachable(
    board: &mut BasicBoard,
    planned: Vec<Stub>,
    fanned: Planner,
    staircase: Option<Planner>,
    run_count: usize,
    inward_pins: Option<&HashSet<i32>>,
) -> Vec<Stub> {
    if planned.iter().any(|s| s.inward) {
        return planned;
    }

    let mut reached = reached_count(board, &planned, None);
    let mut best = planned;

    if best.len() >= 2 && best.iter().all(|s| s.bend.is_none()) && reached < best.len() {
        let fan = fanned(board);
        let fan_reached = reached_count(board, &fan, None);

        if fan_reached > reached {
            best = fan;
            reached = fan_reached;
        }
    }

    if let Some(staircase) = staircase
        && run_count >= 2
        && reached < run_count
    {
        let stairs = staircase(board);
        let stairs_score = reached_count(board, &stairs, inward_pins);
        let best_score = reached_count(board, &best, inward_pins);

        if stairs_score > best_score {
            best = stairs;
        }
    }

    best
}

fn staircase(board: &mut BasicBoard, run: &[RowEntry], dx: i32, dy: i32, line: i32) -> Vec<Stub> {
    let n = run.len();

    if n < 2 {
        return run.iter().map(|e| e.stub.clone()).collect();
    }

    let layer = run[0].stub.pin.first_layer(board);
    let half = run.iter().map(|e| e.stub.half_width).max().unwrap_or(0);
    let pitch = row_pitch(run.iter().map(|e| e.lateral));
    let pins: Vec<&Arc<Item>> = run.iter().map(|e| &e.stub.pin).collect();
    let between = run_spacing(board, &pins, layer);
    let c0 = run[0].centre;
    let (_, required) = slack(
        board,
        c0,
        ip(
            if dx != 0 { line } else { c0.x },
            if dy != 0 { line } else { c0.y },
        ),
        layer,
        half,
        run[0].stub.pin.net_numbers[0],
        trace_class(board, &run[0].stub.pin),
    );
    let clear_tips = half + required + MARGIN;
    let rise = 2 * half + between + TIGHT_SLACK;
    let build = |board: &mut BasicBoard, i: usize, base_at: i32| -> Option<Stub> {
        let entry = &run[i];
        let stub = &entry.stub;
        let centre = entry.centre;
        let net = stub.pin.net_numbers[0];
        let class = trace_class(board, &stub.pin);
        let side = side_of(i, n);
        let level = if side < 0 {
            i
        } else if side > 0 {
            n - 1 - i
        } else {
            n / 2
        } as i32;
        let lx = if dx != 0 { 0 } else { side };
        let ly = if dx != 0 { side } else { 0 };
        let at = MARGIN + (base_at + level * rise).max(if level == 0 { 0 } else { clear_tips });
        let bend_at = if dx != 0 {
            ip(line + dx * at, centre.y)
        } else {
            ip(centre.x, line + dy * at)
        };

        if side == 0 {
            let up = stub.with_end(ip(bend_at.x + dx * rise, bend_at.y + dy * rise), None);

            return (path_slack(board, &up.corners(centre), layer, up.half_width, net, class)
                >= 0.0)
                .then_some(up);
        }

        let mut length = half + between + MARGIN;
        let onward = half + board.rules.clearance_matrix.max_value(class, layer) + MARGIN;

        for _ in 0..=8 {
            let end = ip(bend_at.x + lx * length, bend_at.y + ly * length);
            let turned = stub.with_end(end, Some(bend_at));

            if path_slack(
                board,
                &turned.corners(centre),
                layer,
                turned.half_width,
                net,
                class,
            ) < 0.0
            {
                return None;
            }

            let past = ip(end.x + lx * onward, end.y + ly * onward);

            if check_trace(board, &[end, past], layer, turned.half_width, net, class) {
                return Some(turned);
            }

            length += pitch;
        }

        None
    };
    let lower: Vec<usize> = (0..n / 2).collect();
    let upper: Vec<usize> = (n.div_ceil(2)..n).rev().collect();
    let mut result = Vec::new();

    for half_indices in [lower, upper] {
        let Some(&first) = half_indices.first() else {
            continue;
        };
        let base_at = if build(board, first, 0).is_none() {
            clear_tips
        } else {
            0
        };

        for i in half_indices {
            result.extend(build(board, i, base_at));
        }
    }

    if n % 2 == 1 {
        result.extend(build(board, n / 2, 0));
    }

    result
}

pub fn reachable_among(board: &mut BasicBoard, stub: &Stub, run: &[Stub]) -> bool {
    let net = stub.pin.net_numbers[0];
    let layer = stub.pin.first_layer(board);
    let class = trace_class(board, &stub.pin);
    let from = stub.bend.unwrap_or_else(|| centre(board, &stub.pin));
    let dx = signum(stub.end.x - from.x);
    let dy = signum(stub.end.y - from.y);
    let length = end_probe_length(board, stub.end, layer, stub.half_width, net, class);

    for (px, py) in probe_directions(dx, dy) {
        let b = ip(stub.end.x + px * length, stub.end.y + py * length);

        if !check_trace(board, &[stub.end, b], layer, stub.half_width, net, class) {
            continue;
        }

        let clear = run
            .iter()
            .filter(|other| other.pin.id != stub.pin.id)
            .all(|other| {
                let corners = other.corners(centre(board, &other.pin));
                let required = f64::from(
                    stub.half_width
                        + other.half_width
                        + board.rules.clearance_matrix.value(
                            trace_class(board, &other.pin),
                            class,
                            layer,
                            true,
                        ),
                );

                corners.windows(2).all(|w| {
                    segments_distance(
                        stub.end.to_float(),
                        b.to_float(),
                        w[0].to_float(),
                        w[1].to_float(),
                    ) >= required
                })
            });

        if clear {
            return true;
        }
    }

    false
}

pub fn segments_distance(a: FloatPoint, b: FloatPoint, c: FloatPoint, d: FloatPoint) -> f64 {
    if cross(a, b, c, d) {
        return 0.0;
    }

    point_segment(a, c, d)
        .min(point_segment(b, c, d))
        .min(point_segment(c, a, b).min(point_segment(d, a, b)))
}

fn fan_out(
    board: &mut BasicBoard,
    run: &[RowEntry],
    dx: i32,
    dy: i32,
    line: i32,
    force: bool,
) -> Vec<Stub> {
    let straight: Vec<Stub> = run.iter().map(|e| e.stub.clone()).collect();

    if run.len() < 2 {
        return straight;
    }

    let layer = run[0].stub.pin.first_layer(board);
    let half = run.iter().map(|e| e.stub.half_width).max().unwrap_or(0);
    let pitch = row_pitch(run.iter().map(|e| e.lateral));
    let pins: Vec<&Arc<Item>> = run.iter().map(|e| &e.stub.pin).collect();
    let between = run_spacing(board, &pins, layer);

    if !force && pitch - 2 * half >= between + TIGHT_SLACK {
        return straight;
    }

    let spread = 2 * half + between + TIGHT_SLACK;
    let rise = MARGIN.max((f64::from(spread) * ROOT2 - f64::from(pitch)).ceil() as i32);
    let pad = first_tile(board, &run[0].stub.pin).map_or(IntBox::EMPTY, |t| t.bounding_box());
    let pad_half = (if dx != 0 { pad.height() } else { pad.width() }) / 2;
    let c0 = run[0].centre;
    let (_, required) = slack(
        board,
        c0,
        ip(
            if dx != 0 { line } else { c0.x },
            if dy != 0 { line } else { c0.y },
        ),
        layer,
        half,
        run[0].stub.pin.net_numbers[0],
        trace_class(board, &run[0].stub.pin),
    );
    let first = MARGIN.max((f64::from(half + required) * ROOT2).ceil() as i32 - (pitch - pad_half))
        + MARGIN;
    let reach = (f64::from(half + between) / ROOT2).ceil() as i32 + MARGIN;
    let n = run.len();
    let mut result = Vec::new();

    for (i, entry) in run.iter().enumerate() {
        let stub = &entry.stub;
        let centre = entry.centre;
        let net = stub.pin.net_numbers[0];
        let class = trace_class(board, &stub.pin);
        let side = side_of(i, n);
        let level = if side < 0 {
            i
        } else if side > 0 {
            n - 1 - i
        } else {
            (n - 1) / 2
        } as i32;
        let lx = if dx != 0 { 0 } else { side };
        let ly = if dx != 0 { side } else { 0 };
        let at = first + level * rise;
        let bend_at = if dx != 0 {
            ip(line + dx * at, centre.y)
        } else {
            ip(centre.x, line + dy * at)
        };
        let mut fan = if side == 0 {
            stub.with_end(
                ip(bend_at.x + dx * reach * 2, bend_at.y + dy * reach * 2),
                None,
            )
        } else {
            stub.with_end(
                ip(bend_at.x + (dx + lx) * reach, bend_at.y + (dy + ly) * reach),
                Some(bend_at),
            )
        };

        if side != 0 {
            let other = -side;
            let other_level = if other < 0 { i } else { n - 1 - i } as i32;
            let mx = if dx != 0 { 0 } else { other };
            let my = if dx != 0 { other } else { 0 };
            let mat = first + other_level * rise;
            let mirror_bend = if dx != 0 {
                ip(line + dx * mat, centre.y)
            } else {
                ip(centre.x, line + dy * mat)
            };
            fan.mirror = Some((
                mirror_bend,
                ip(
                    mirror_bend.x + (dx + mx) * reach,
                    mirror_bend.y + (dy + my) * reach,
                ),
            ));
        }

        if path_slack(
            board,
            &fan.corners(centre),
            layer,
            fan.half_width,
            net,
            class,
        ) >= 0.0
        {
            result.push(fan);
        }
    }

    result
}

fn pad_number(board: &BasicBoard, pin: &Item) -> String {
    let ItemKind::Pin(p) = &pin.kind else {
        return String::new();
    };
    let Some(name) = p.name(pin, board) else {
        return String::new();
    };

    match name.find(['@', '#']) {
        Some(at) if at > 0 => name[..at].to_string(),
        _ => name.to_string(),
    }
}

fn outward(
    board: &mut BasicBoard,
    settings: Option<&RouterSettings>,
    pin: &Arc<Item>,
    part_pins: &[Arc<Item>],
    pins_of_net: &HashMap<i32, i32>,
    cx: f64,
    cy: f64,
) -> (Option<Stub>, Option<Stub>) {
    if pin.net_count() != 1
        || pin.first_layer(board) != pin.last_layer(board)
        || pin.tile_shape_count(board) != 1
        || pins_of_net.get(&pin.net_numbers[0]).copied().unwrap_or(0) < 2
    {
        return (None, None);
    }

    let net = pin.net_numbers[0];
    let layer = pin.first_layer(board);

    if settings
        .is_some_and(|s| (layer as usize) < s.layer_count() && !s.layer_active(layer as usize))
    {
        return (None, None);
    }

    let Some(net_entry) = board.rules.nets.get(net) else {
        return (None, None);
    };
    let net_class = board.rules.net_classes.get(net_entry.net_class());

    if net_entry.is_ignored_by_autorouter()
        || net_class.is_ignored_by_autorouter
        || !net_class.is_active_routing_layer(layer)
    {
        return (None, None);
    }

    let Some(shape) = first_tile(board, pin) else {
        return (None, None);
    };
    let class_half = net_class.trace_half_width(layer);
    let class = net_class.trace_clearance_class();
    let b = shape.bounding_box();
    let w = b.width();
    let h = b.height();
    let centre = centre(board, pin);
    let min_half = board.rules.min_allowed_trace_half_width();
    let half = if min_half > 0 { min_half } else { class_half };

    if w == h || w.max(h) < 3 * w.min(h) / 2 {
        let stub = diagonal_outward(board, pin, &shape, centre, (half, class_half), (cx, cy));

        return (stub, None);
    }

    let along_x = w > h;
    let half_length = (if along_x { w } else { h }) / 2;
    let offset = if along_x {
        f64::from(centre.x) - cx
    } else {
        f64::from(centre.y) - cy
    };

    if offset.abs() < f64::from(half_length) {
        return (None, None);
    }

    let outward_sign = if offset > 0.0 { 1 } else { -1 };
    let ox = if along_x { outward_sign } else { 0 };
    let oy = if along_x { 0 } else { outward_sign };
    let ix = -ox;
    let iy = -oy;
    let mut target_distance = i32::MAX;
    let mut found_target = false;
    let reach = (INWARD_REACH_PAD_LENGTHS * 2.0 * f64::from(half_length)) as i64;
    let own_pad = pad_number(board, pin);

    for other in part_pins {
        if other.id == pin.id
            || !other.contains_net(net)
            || other.first_layer(board) > layer
            || other.last_layer(board) < layer
            || is_same_logical_pad(board, pin, other)
            || pad_number(board, other) == own_pad
        {
            continue;
        }

        for i in 0..other.tile_shape_count(board) {
            if other.shape_layer(board, i) != layer {
                continue;
            }

            let Some(other_shape) = other.tile_shape(board, i) else {
                continue;
            };
            let ob = other_shape.bounding_box();
            let on_line = if along_x {
                ob.ll.y <= centre.y && centre.y <= ob.ur.y
            } else {
                ob.ll.x <= centre.x && centre.x <= ob.ur.x
            };
            let distance = if along_x {
                if ix > 0 {
                    ob.ll.x - centre.x
                } else {
                    centre.x - ob.ur.x
                }
            } else if iy > 0 {
                ob.ll.y - centre.y
            } else {
                centre.y - ob.ur.y
            };

            if on_line
                && distance > half_length
                && i64::from(distance) <= reach
                && distance < target_distance
            {
                found_target = true;
                target_distance = distance;
            }
        }
    }

    let mut inward = None;

    if found_target {
        let length = target_distance + half;
        let end = ip(centre.x + ix * length, centre.y + iy * length);
        let (slack_value, _) = slack(board, centre, end, layer, half, net, class);

        if (0.0..TIGHT).contains(&slack_value)
            && !check_trace(board, &[centre, end], layer, half, net, class)
        {
            let width = widest(board, centre, end, layer, half, class_half, net, class);
            inward = Some(Stub::straight(pin, end, width, true, slack_value));
        }
    }

    let tip = ip(centre.x + ox * half_length, centre.y + oy * half_length);
    let (row_slack, largest) = slack(board, centre, tip, layer, half, net, class);

    if row_slack < 0.0 || row_slack >= TIGHT {
        return (None, inward);
    }

    let run = largest + half + MARGIN;
    let stub_end = ip(tip.x + ox * run, tip.y + oy * run);
    let (stub_slack, _) = slack(board, centre, stub_end, layer, half, net, class);

    if stub_slack < 0.0 || check_trace(board, &[centre, stub_end], layer, half, net, class) {
        return (None, inward);
    }

    let width = widest(board, centre, stub_end, layer, half, class_half, net, class);

    (
        Some(Stub::straight(pin, stub_end, width, false, stub_slack)),
        inward,
    )
}

fn diagonal_outward(
    board: &mut BasicBoard,
    pin: &Arc<Item>,
    shape: &TileShape,
    centre: IntPoint,
    (half, class_half): (i32, i32),
    (cx, cy): (f64, f64),
) -> Option<Stub> {
    let diag = diagonal(shape)?;
    let net = pin.net_numbers[0];
    let layer = pin.first_layer(board);
    let class = trace_class(board, pin);
    let offset = ((f64::from(centre.x) - cx) * f64::from(diag.dx)
        + (f64::from(centre.y) - cy) * f64::from(diag.dy))
        / ROOT2;

    if offset.abs() < diag.half_length {
        return None;
    }

    let sign = if offset > 0.0 { 1 } else { -1 };
    let ox = sign * diag.dx;
    let oy = sign * diag.dy;
    let tip_steps = (diag.half_length / ROOT2).ceil() as i32;
    let tip = ip(centre.x + ox * tip_steps, centre.y + oy * tip_steps);
    let (row_slack, largest) = slack(board, centre, tip, layer, half, net, class);

    if row_slack < 0.0 || row_slack >= TIGHT {
        return None;
    }

    let run = largest + half + MARGIN;
    let end_steps = tip_steps + (f64::from(run) / ROOT2).ceil() as i32;
    let stub_end = ip(centre.x + ox * end_steps, centre.y + oy * end_steps);
    let (stub_slack, _) = slack(board, centre, stub_end, layer, half, net, class);

    if stub_slack < 0.0 || check_trace(board, &[centre, stub_end], layer, half, net, class) {
        return None;
    }

    let width = widest(board, centre, stub_end, layer, half, class_half, net, class);

    Some(Stub::straight(pin, stub_end, width, false, stub_slack))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DiagonalResult {
    pub dx: i32,
    pub dy: i32,
    pub half_length: f64,
    pub half_width: f64,
}

pub fn diagonal(shape: &TileShape) -> Option<DiagonalResult> {
    let corners = shape.corner_approx_arr();

    if corners.len() < 2 {
        return None;
    }

    let extent = |dx: f64, dy: f64| {
        let mut min = f64::MAX;
        let mut max = -f64::MAX;

        for c in &corners {
            let v = c.x * dx + c.y * dy;
            min = min.min(v);
            max = max.max(v);
        }

        (max - min) / ROOT2
    };
    let rising = extent(1.0, 1.0);
    let falling = extent(1.0, -1.0);
    let min_x = corners.iter().map(|c| c.x).fold(f64::MAX, f64::min);
    let max_x = corners.iter().map(|c| c.x).fold(-f64::MAX, f64::max);
    let min_y = corners.iter().map(|c| c.y).fold(f64::MAX, f64::min);
    let max_y = corners.iter().map(|c| c.y).fold(-f64::MAX, f64::max);

    if ((max_x - min_x) - (max_y - min_y)).abs() > 2.0
        || rising.max(falling) < 1.5 * rising.min(falling)
    {
        return None;
    }

    Some(if rising > falling {
        DiagonalResult {
            dx: 1,
            dy: 1,
            half_length: rising / 2.0,
            half_width: falling / 2.0,
        }
    } else {
        DiagonalResult {
            dx: 1,
            dy: -1,
            half_length: falling / 2.0,
            half_width: rising / 2.0,
        }
    })
}

fn widest(
    board: &BasicBoard,
    from: IntPoint,
    to: IntPoint,
    layer: i32,
    half: i32,
    class_half: i32,
    net: i32,
    class: i32,
) -> i32 {
    if class_half > half && slack(board, from, to, layer, class_half, net, class).0 >= 0.0 {
        class_half
    } else {
        half
    }
}

pub fn slack(
    board: &BasicBoard,
    from: IntPoint,
    to: IntPoint,
    layer: i32,
    half: i32,
    net: i32,
    class: i32,
) -> (f64, i32) {
    let mut largest = 0;
    let matrix = &board.rules.clearance_matrix;
    let search = half + matrix.max_value(class, layer) + 4 * MARGIN;
    let bounds = board.bounding_box;
    let area = IntBox::new(
        bounds.ll.x.max(from.x.min(to.x) - search),
        bounds.ll.y.max(from.y.min(to.y) - search),
        bounds.ur.x.min(from.x.max(to.x) + search),
        bounds.ur.y.min(from.y.max(to.y) + search),
    );

    if !box_contains(&bounds, from) || !box_contains(&bounds, to) {
        return (-1.0, largest);
    }

    let mut least = f64::INFINITY;
    let a = from.to_float();
    let b = to.to_float();

    for item in board
        .overlapping_objects(&TileShape::Box(area), layer)
        .values()
    {
        if !item.is_trace_obstacle(net) {
            continue;
        }

        let required = rule_clearance(board, class, item, layer);

        for i in 0..item.tile_shape_count(board) {
            if item.shape_layer(board, i) != layer || !item.is_trace_obstacle_at(board, net, i) {
                continue;
            }

            let Some(shape) = item.tile_shape(board, i) else {
                continue;
            };

            if shape.is_empty() {
                continue;
            }

            let room = segment_distance(a, b, &shape)
                + f64::from(model_excess(board, item, &shape))
                - f64::from(half)
                - f64::from(required);
            least = least.min(room);

            if room < TIGHT {
                largest = largest.max(required);
            }
        }
    }

    (least, largest)
}

pub fn path_slack(
    board: &BasicBoard,
    corners: &[IntPoint],
    layer: i32,
    half: i32,
    net: i32,
    class: i32,
) -> f64 {
    corners
        .windows(2)
        .map(|w| slack(board, w[0], w[1], layer, half, net, class).0)
        .fold(f64::INFINITY, f64::min)
}

fn tolerance_copy_original(name: &str) -> Option<&str> {
    let at = name.rfind("#tolerance")?;
    let digits = &name[at + "#tolerance".len()..];

    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then(|| &name[..at])
}

pub fn rule_clearance(board: &BasicBoard, class: i32, item: &Item, layer: i32) -> i32 {
    let matrix = &board.rules.clearance_matrix;
    let mut item_class = item.clearance_class as i32;

    if let Some(original) = matrix
        .name(item.clearance_class)
        .and_then(tolerance_copy_original)
        .and_then(|name| matrix.get_no(name))
    {
        item_class = original as i32;
    }

    if let Some(source) = board
        .rules
        .pin_clearance_sources
        .as_ref()
        .and_then(|sources| sources.get(&item_class))
    {
        let copper = source
            .local_clearance
            .unwrap_or_else(|| matrix.value(source.original_class, class, layer, false));
        let outer = layer == 0 || layer == board.layer_count() - 1;

        return copper.max(if outer { source.mask_clearance } else { 0 });
    }

    matrix.value(item_class, class, layer, false)
}

fn parse_decimal(text: &str) -> Option<(f64, usize)> {
    let bytes = text.as_bytes();
    let mut end = bytes.iter().take_while(|b| b.is_ascii_digit()).count();

    if end == 0 {
        return None;
    }

    if bytes.get(end) == Some(&b'.') {
        let fraction = bytes[end + 1..]
            .iter()
            .take_while(|b| b.is_ascii_digit())
            .count();

        if fraction > 0 {
            end += 1 + fraction;
        }
    }

    Some((text[..end].parse().ok()?, end))
}

fn kicad_pad_size(name: &str) -> Option<(f64, f64)> {
    name.match_indices("Pad_").find_map(|(start, _)| {
        let rest = &name[start + 4..];
        let (w, used) = parse_decimal(rest)?;
        let rest = rest[used..].strip_prefix('x')?;
        let (h, used) = parse_decimal(rest)?;

        rest[used..].starts_with('_').then_some((w, h))
    })
}

pub fn model_excess(board: &BasicBoard, item: &Item, shape: &TileShape) -> i32 {
    let ItemKind::Pin(pin) = &item.kind else {
        return 0;
    };
    let Some(padstack) = pin.padstack(item, board) else {
        return 0;
    };

    if !padstack.name.starts_with("RoundRect") {
        return 0;
    }

    let Some((w_um, h_um)) = kicad_pad_size(&padstack.name) else {
        return 0;
    };
    let to_board = |um: f64| {
        oxitrace_geometry::java::round(board.communication.physical_to_board(um, Unit::Um)) as i32
    };
    let w = to_board(w_um);
    let h = to_board(h_um);
    let b = shape.bounding_box();
    let excess = (b.width() - w)
        .min(b.height() - h)
        .max((b.width() - h).min(b.height() - w))
        / 2;
    let max_excess = to_board(2.0);

    if excess >= 0 && excess <= max_excess {
        excess
    } else {
        0
    }
}

pub fn segment_distance(a: FloatPoint, b: FloatPoint, shape: &TileShape) -> f64 {
    let corners = shape.corner_approx_arr();

    match corners.len() {
        0 => return f64::INFINITY,
        1 => return point_segment(corners[0], a, b),
        _ => {}
    }

    if shape.contains_float(a) || shape.contains_float(b) {
        return 0.0;
    }

    let mut least = f64::INFINITY;

    for (i, &c) in corners.iter().enumerate() {
        let d = corners[(i + 1) % corners.len()];

        if cross(a, b, c, d) {
            return 0.0;
        }

        least = least.min(point_segment(c, a, b).min(point_segment(d, a, b)));
        least = least.min(point_segment(a, c, d).min(point_segment(b, c, d)));
    }

    least
}

fn point_segment(p: FloatPoint, a: FloatPoint, b: FloatPoint) -> f64 {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = dx * dx + dy * dy;
    let t = if len > 0.0 {
        (((p.x - a.x) * dx + (p.y - a.y) * dy) / len).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let x = a.x + t * dx - p.x;
    let y = a.y + t * dy - p.y;

    (x * x + y * y).sqrt()
}

fn cross(a: FloatPoint, b: FloatPoint, c: FloatPoint, d: FloatPoint) -> bool {
    let d1 = side(c, d, a);
    let d2 = side(c, d, b);
    let d3 = side(a, b, c);
    let d4 = side(a, b, d);

    ((d1 > 0.0 && d2 < 0.0) || (d1 < 0.0 && d2 > 0.0))
        && ((d3 > 0.0 && d4 < 0.0) || (d3 < 0.0 && d4 > 0.0))
}

fn side(p: FloatPoint, q: FloatPoint, r: FloatPoint) -> f64 {
    (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x)
}

pub fn release(board: &mut BasicBoard, item_ids: &[i32]) {
    let traces: Vec<i32> = item_ids
        .iter()
        .copied()
        .filter(|&id| {
            board
                .item(id)
                .is_some_and(|i| i.trace().is_some() && i.fixed_state == PLACED_STATE)
        })
        .collect();

    if traces.is_empty() {
        return;
    }

    let nets: BTreeSet<i32> = traces
        .iter()
        .flat_map(|&id| board.item(id).expect("trace").net_numbers.clone())
        .collect();
    let open_before = open(board, &nets);
    board.generate_snapshot();

    for &trace in &traces {
        snap_near_joints(board, trace);
    }

    let joints: Vec<(i32, Vec<Point>)> = traces
        .iter()
        .filter(|&&id| board.is_on_board(id))
        .map(|&id| (id, joints(board, board.item(id).expect("trace"))))
        .collect();
    let mut released = Vec::new();

    for (trace, points) in joints {
        board.set_fixed_state(trace, FixedState::Unfixed);
        let mut pieces = vec![trace];

        for point in points {
            let found = pieces.iter().position(|&p| {
                board.item(p).and_then(|i| i.trace()).is_some_and(|t| {
                    point != t.first_corner()
                        && point != t.last_corner()
                        && t.centre_line_contains(&point)
                })
            });
            let Some(index) = found else {
                continue;
            };
            let piece = pieces.remove(index);

            match board.split_trace_at_point(piece, &point) {
                Some(halves) => {
                    pieces.extend(halves.into_iter().flatten().map(|h| h.id));
                }
                None => pieces.push(piece),
            }
        }

        released.extend(pieces.into_iter().filter(|&p| board.is_on_board(p)));
    }

    let mut changed = true;

    while changed {
        changed = false;

        for &piece in &released {
            let removable = board
                .item(piece)
                .is_some_and(|i| i.is_tail(board) && !i.trace_has_interior_contacts(board));

            if removable {
                board.remove_item(piece);
                changed = true;
            }
        }
    }

    if open(board, &nets) > open_before {
        board.undo(None);

        for &id in item_ids {
            if board.is_on_board(id) {
                board.set_fixed_state(id, PLACED_STATE);
            }
        }

        return;
    }

    board.pop_snapshot();
}

fn snap_near_joints(board: &mut BasicBoard, stub_id: i32) {
    let Some(stub_item) = board.item(stub_id).cloned() else {
        return;
    };
    let stub = stub_item.trace().expect("stub trace").clone();
    let line = stub.polyline.corners();
    let mut contacts: Vec<Arc<Item>> = Vec::new();

    for &net in &stub_item.net_numbers {
        for item in connectable_items(board, net) {
            if !contacts.iter().any(|c| c.id == item.id) {
                contacts.push(item);
            }
        }
    }

    for contact in contacts {
        let Some(other) = contact.trace() else {
            continue;
        };

        if contact.id == stub_id
            || other.layer != stub.layer
            || !board.is_on_board(contact.id)
            || contact.fixed_state != FixedState::Unfixed
        {
            continue;
        }

        let mut corners = other.polyline.corners();

        for end in 0..2 {
            let index = if end == 0 { 0 } else { corners.len() - 1 };
            let point = corners[index].clone();

            if let Point::Int(grid) = point
                && stub.centre_line_contains(&Point::Int(grid))
            {
                continue;
            }

            let at = match point {
                Point::Int(p) => p,
                ref other_point => other_point.to_float().round(),
            };
            let onto = if stub.centre_line_contains(&Point::Int(at)) {
                Some(at)
            } else {
                nearest_on_line(&line, at)
            };
            let Some(onto) = onto else {
                continue;
            };

            corners[index] = Point::Int(onto);
            let Ok(moved) = Polyline::from_corners(&corners) else {
                break;
            };
            board.remove_item(contact.id);
            board.insert_trace_without_cleaning(
                moved,
                other.layer,
                other.half_width,
                &contact.net_numbers,
                contact.clearance_class,
                FixedState::Unfixed,
            );
            break;
        }
    }
}

pub fn nearest_on_line(line: &[Point], at: IntPoint) -> Option<IntPoint> {
    let mut best = None;
    let mut best_distance = 2.0 + 1e-9;

    for w in line.windows(2) {
        let (Point::Int(a), Point::Int(b)) = (&w[0], &w[1]) else {
            continue;
        };
        let dx = signum(b.x - a.x);
        let dy = signum(b.y - a.y);
        let length = (b.x - a.x).abs().max((b.y - a.y).abs());

        if length == 0 || (dx != 0 && dy != 0 && (b.x - a.x).abs() != (b.y - a.y).abs()) {
            continue;
        }

        let t = (f64::from(at.x - a.x) * f64::from(dx) + f64::from(at.y - a.y) * f64::from(dy))
            / f64::from(dx * dx + dy * dy);
        let k = oxitrace_geometry::java::round(t).clamp(0, i64::from(length)) as i32;
        let q = ip(a.x + k * dx, a.y + k * dy);
        let distance = (f64::from(q.x - at.x).powi(2) + f64::from(q.y - at.y).powi(2)).sqrt();

        if distance > 0.0 && distance < best_distance {
            best = Some(q);
            best_distance = distance;
        }
    }

    best
}

pub fn joints(board: &BasicBoard, trace_item: &Item) -> Vec<Point> {
    let trace = trace_item.trace().expect("trace");
    let first = trace.first_corner();
    let last = trace.last_corner();
    let mut points: Vec<Point> = Vec::new();

    for contact in trace_item.normal_contacts(board).values() {
        let ends: Vec<Point> = match contact.trace() {
            Some(other) => vec![other.first_corner(), other.last_corner()],
            None if contact.is_drill_item() => {
                contact.drill_center_point(board).into_iter().collect()
            }
            None => Vec::new(),
        };

        for point in ends {
            if point != first
                && point != last
                && trace.centre_line_contains(&point)
                && !points.contains(&point)
            {
                points.push(point);
            }
        }
    }

    points
}

pub fn open(board: &BasicBoard, nets: &BTreeSet<i32>) -> i32 {
    nets.iter()
        .map(|&net| net_incomplete_count(board, net, &connectable_items(board, net)))
        .sum()
}
