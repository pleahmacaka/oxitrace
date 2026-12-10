// ported from: autoroute/fanout/BgaFootprintDetector.java, autoroute/fanout/BgaEscapeDescriptor.java, autoroute/fanout/BgaEscapeSolver.java, autoroute/fanout/BgaEscapeCommitter.java

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use oxitrace_board::facade::{BasicBoard, TraceSegmentCheck};
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_board::library::Padstack;
use oxitrace_board::library::convex_shape::ConvexShape;
use oxitrace_board::rules::default_item_clearance_classes::ItemClass;
use oxitrace_board::rules::hole_spacing;
use oxitrace_board::structure::{FixedState, Unit};
use oxitrace_geometry::java::round_i32;
use oxitrace_geometry::{FloatPoint, IntBox, IntPoint, Point, Polyline, TileShape, Vector};

use super::batch_autorouter::has_ignored_nets;
use super::batch_fanout::{pin_center, pin_index, smd_pins};
use crate::connectable::is_drillable;
use crate::settings::RouterSettings;
use crate::step_slider::clear_transient_autoroute_state;

const MIN_PINS: usize = 9;
const MIN_COMMON_PADSTACK_SHARE: f64 = 0.9;
const MAX_BALL_PAD_ASPECT_RATIO: f64 = 1.2;
const MIN_ESCAPED_PIN_SHARE: f64 = 0.5;
const NO_COST: i32 = 999_999;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Disposition {
    PassiveObstacle,
    PlaneDrop,
    SignalEscape,
}

struct BgaPin {
    pin: Arc<Item>,
    local_u: f64,
    local_v: f64,
    ring: i32,
    disposition: Disposition,
    net_no: i32,
    clearance_class: i32,
    target_layer: i32,
    sector: i32,
}

struct Bga {
    rotation_deg: f64,
    pitch_um: f64,
    pitch: f64,
    pins: Vec<BgaPin>,
    min_u: f64,
    max_u: f64,
    min_v: f64,
    max_v: f64,
    max_ring: i32,
}

impl Bga {
    fn centre(&self) -> (f64, f64) {
        (
            (self.min_u + self.max_u) / 2.0,
            (self.min_v + self.max_v) / 2.0,
        )
    }

    fn dist_to_perimeter(&self, pd: &BgaPin) -> f64 {
        let d = match pd.sector {
            0 => self.max_u - pd.local_u,
            1 => self.max_v - pd.local_v,
            2 => pd.local_u - self.min_u,
            _ => pd.local_v - self.min_v,
        };

        d.max(0.0)
    }

    fn dogbone_offsets(&self, pd: &BgaPin, half_pitch: i32) -> ([i32; 4], [i32; 4]) {
        let (centre_u, centre_v) = self.centre();
        let q_u = if pd.local_u >= centre_u { 1 } else { -1 };
        let q_v = if pd.local_v >= centre_v { 1 } else { -1 };
        let u = q_u * half_pitch;
        let v = q_v * half_pitch;

        if pd.sector == 0 || pd.sector == 2 {
            ([u, u, -u, -u], [v, -v, v, -v])
        } else {
            ([u, -u, u, -u], [v, v, -v, -v])
        }
    }
}

struct Proposal {
    pin: usize,
    escaped: bool,
}

pub fn escape(board: &mut BasicBoard, settings: &RouterSettings) -> HashSet<i32> {
    let mut committed = HashSet::new();

    if board.components.count() == 0 {
        return committed;
    }

    for bga in detect(board, settings) {
        let proposals = solve(board, &bga);

        if !proposals.is_empty() {
            committed.extend(commit(board, &bga, &proposals));
        }
    }

    committed
}

fn centre(board: &BasicBoard, pin: &Item) -> FloatPoint {
    pin_center(board, pin).map_or(FloatPoint::new(0.0, 0.0), |c| c.to_float())
}

fn resolution_um(board: &BasicBoard) -> f64 {
    Unit::scale(
        f64::from(board.communication.resolution),
        Unit::Um,
        board.communication.unit,
    )
}

fn padstack_of<'a>(board: &'a BasicBoard, pin: &Item) -> Option<&'a Padstack> {
    match &pin.kind {
        ItemKind::Pin(p) => p.padstack(pin, board),
        _ => None,
    }
}

fn base_pin_name(board: &BasicBoard, pin: &Item) -> String {
    let name = match &pin.kind {
        ItemKind::Pin(p) => p.name(pin, board).unwrap_or(""),
        _ => "",
    };

    match name.find('@') {
        Some(suffix) if suffix > 0 => name[..suffix].to_string(),
        _ => name.to_string(),
    }
}

fn detect(board: &mut BasicBoard, settings: &RouterSettings) -> Vec<Bga> {
    let default_class = board.rules.default_net_class();
    let board = &*board;
    let mut by_component: HashMap<i32, Vec<Arc<Item>>> = HashMap::new();

    for pin in smd_pins(board) {
        if pin.component_id > 0 {
            by_component.entry(pin.component_id).or_default().push(pin);
        }
    }

    let mut result = Vec::new();

    for component_id in 1..=board.components.count() as i32 {
        let pins = one_pad_per_pin(board, by_component.get(&component_id));

        if pins.len() < MIN_PINS {
            continue;
        }

        let unescaped = pins.iter().any(|p| {
            p.net_count() > 0 && !has_ignored_nets(board, p) && p.normal_contacts(board).is_empty()
        });

        if !unescaped {
            continue;
        }

        if let Some(bga) = analyze_component(board, component_id, &pins, settings, default_class) {
            result.push(bga);
        }
    }

    result
}

fn one_pad_per_pin(board: &BasicBoard, pads: Option<&Vec<Arc<Item>>>) -> Vec<Arc<Item>> {
    let mut kept: Vec<Arc<Item>> = Vec::new();
    let mut slot: HashMap<String, usize> = HashMap::new();

    for pad in pads.into_iter().flatten() {
        let name = base_pin_name(board, pad);

        match slot.get(&name) {
            Some(&i) => {
                if pin_index(pad) < pin_index(&kept[i]) {
                    kept[i] = Arc::clone(pad);
                }
            }
            None => {
                slot.insert(name, kept.len());
                kept.push(Arc::clone(pad));
            }
        }
    }

    kept
}

fn has_uniform_ball_pads(board: &BasicBoard, pins: &[Arc<Item>]) -> bool {
    let mut groups: Vec<(&Padstack, usize, &Arc<Item>)> = Vec::new();

    for pin in pins {
        let Some(padstack) = padstack_of(board, pin) else {
            return false;
        };

        match groups.iter_mut().find(|g| std::ptr::eq(g.0, padstack)) {
            Some(group) => group.1 += 1,
            None => groups.push((padstack, 1, pin)),
        }
    }

    let mut common = None;
    let mut common_count = 0;

    for group in &groups {
        if group.1 > common_count {
            common = Some(group);
            common_count = group.1;
        }
    }

    let Some(&(padstack, _, sample)) = common else {
        return false;
    };

    if (common_count as f64) < MIN_COMMON_PADSTACK_SHARE * pins.len() as f64 {
        return false;
    }

    let Some(shape) = padstack.shape(sample.first_layer(board)) else {
        return false;
    };
    let bounds = shape.bounding_box();
    let short_side = f64::from(bounds.width().min(bounds.height()));
    let long_side = f64::from(bounds.width().max(bounds.height()));

    short_side > 0.0 && long_side <= MAX_BALL_PAD_ASPECT_RATIO * short_side
}

fn count_distinct(values: &[f64], tolerance: f64) -> usize {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let Some(&first) = sorted.first() else {
        return 0;
    };
    let mut count = 1;
    let mut current = first;

    for &value in &sorted[1..] {
        if value - current > tolerance {
            count += 1;
            current = value;
        }
    }

    count
}

fn analyze_component(
    board: &BasicBoard,
    component_id: i32,
    pins: &[Arc<Item>],
    settings: &RouterSettings,
    default_class: usize,
) -> Option<Bga> {
    if pins.is_empty() || !has_uniform_ball_pads(board, pins) {
        return None;
    }

    let centres: Vec<FloatPoint> = pins.iter().map(|p| centre(board, p)).collect();
    let centroid_x = centres.iter().map(|c| c.x).sum::<f64>() / pins.len() as f64;
    let centroid_y = centres.iter().map(|c| c.y).sum::<f64>() / pins.len() as f64;
    let rotation_deg = board.components.get(component_id).rotation_in_degree();
    let rad = (-rotation_deg).to_radians();
    let (cos, sin) = (rad.cos(), rad.sin());

    let mut local: Vec<(Arc<Item>, f64, f64)> = Vec::with_capacity(pins.len());
    let (mut min_u, mut max_u) = (f64::MAX, -f64::MAX);
    let (mut min_v, mut max_v) = (f64::MAX, -f64::MAX);

    for (pin, c) in pins.iter().zip(&centres) {
        let dx = c.x - centroid_x;
        let dy = c.y - centroid_y;
        let u = dx * cos - dy * sin;
        let v = dx * sin + dy * cos;
        min_u = min_u.min(u);
        max_u = max_u.max(u);
        min_v = min_v.min(v);
        max_v = max_v.max(v);
        local.push((Arc::clone(pin), u, v));
    }

    let mut min_pitch = f64::MAX;

    for (i, a) in local.iter().enumerate() {
        for b in &local[i + 1..] {
            let dist = (a.1 - b.1).abs().hypot((a.2 - b.2).abs());

            if dist > 1.0 && dist < min_pitch {
                min_pitch = dist;
            }
        }
    }

    if min_pitch == f64::MAX || min_pitch <= 0.0 {
        return None;
    }

    let pitch_um = min_pitch / resolution_um(board);

    if pitch_um > 1270.0 {
        return None;
    }

    let pitch_tol = min_pitch * 0.35;
    let u_coords: Vec<f64> = local.iter().map(|l| l.1).collect();
    let v_coords: Vec<f64> = local.iter().map(|l| l.2).collect();
    let cols = count_distinct(&u_coords, pitch_tol);
    let rows = count_distinct(&v_coords, pitch_tol);

    if rows < 3 || cols < 3 {
        return None;
    }

    let perimeter_slots = (2 * (rows + cols - 2)).max(1);
    let interior_count = pins.len().saturating_sub(perimeter_slots);
    let interior_ratio = interior_count as f64 / pins.len() as f64;

    if interior_ratio < 0.20 && (pins.len() as f64) < (rows * cols) as f64 * 0.5 {
        return None;
    }

    let pin_layer = pins[0].first_layer(board);
    let bga_box = pin_box(board, pins);
    let conduction_areas = board.conduction_areas();
    let mut poured_layers = HashSet::new();

    for area_item in &conduction_areas {
        let Some(area) = area_item.obstacle_area() else {
            continue;
        };

        if area.layer == pin_layer || area.area(area_item, board).is_none() {
            continue;
        }

        let area_box = area_item.bounding_box(board);

        if !area_box.intersects(&bga_box) {
            continue;
        }

        let inter = area_box.intersection(&bga_box);
        let inter_area = f64::from(inter.ur.x - inter.ll.x) * f64::from(inter.ur.y - inter.ll.y);
        let bga_area =
            f64::from(bga_box.ur.x - bga_box.ll.x) * f64::from(bga_box.ur.y - bga_box.ll.y);

        if bga_box.is_contained_in(&area_box) || (bga_area > 0.0 && inter_area / bga_area >= 0.5) {
            poured_layers.insert(area.layer);
        }
    }

    let layer_usable = |l: i32| {
        let active = l as usize >= settings.layers.len() || settings.layer_active(l as usize);

        board.layer_structure.layers[l as usize].is_signal && active && !poured_layers.contains(&l)
    };
    let mut signal_layers: Vec<i32> = if pin_layer == 0 {
        (0..board.layer_count())
            .filter(|&l| layer_usable(l))
            .collect()
    } else {
        (0..board.layer_count())
            .rev()
            .filter(|&l| layer_usable(l))
            .collect()
    };

    if signal_layers.is_empty() {
        signal_layers.push(pin_layer);
    }

    let pad_radius = match &pins[0].kind {
        ItemKind::Pin(p) => p.shapes(&pins[0], board).first().cloned().flatten(),
        _ => None,
    }
    .map_or(min_pitch * 0.25, |s| s.smallest_radius());
    let pad_gap = min_pitch - 2.0 * pad_radius;
    let trace_width = board
        .rules
        .net_classes
        .get(default_class)
        .trace_half_width(pin_layer)
        * 2;
    let clearance = board.rules.clearance_matrix.value(0, 0, pin_layer, false);
    let surface_channels_fit = pad_gap >= f64::from(trace_width + 2 * clearance);

    let mut areas_by_net: HashMap<i32, Vec<Arc<Item>>> = HashMap::new();

    for area_item in &conduction_areas {
        let has_area = area_item
            .obstacle_area()
            .is_some_and(|a| a.area(area_item, board).is_some());

        if !has_area || !area_item.bounding_box(board).intersects(&bga_box) {
            continue;
        }

        for &net in &area_item.net_numbers {
            if net > 0 {
                areas_by_net
                    .entry(net)
                    .or_default()
                    .push(Arc::clone(area_item));
            }
        }
    }

    local.sort_by(|a, b| a.2.total_cmp(&b.2).then(a.1.total_cmp(&b.1)));
    let centre_u = (min_u + max_u) / 2.0;
    let centre_v = (min_v + max_v) / 2.0;
    let mut max_ring = 0;
    let mut descriptors = Vec::with_capacity(local.len());

    for (pin, u, v) in local {
        let min_edge_dist = (u - min_u)
            .abs()
            .min((max_u - u).abs())
            .min((v - min_v).abs().min((max_v - v).abs()));
        let ring = round_i32(min_edge_dist / min_pitch);
        max_ring = max_ring.max(ring);

        let net_no = if pin.net_count() > 0 {
            pin.net_numbers[0]
        } else {
            0
        };
        let mut plane_layer = -1;
        let disposition = if net_no <= 0 || has_ignored_nets(board, &pin) {
            Disposition::PassiveObstacle
        } else {
            if let (Some(net_areas), Some(pin_centre)) =
                (areas_by_net.get(&net_no), pin_center(board, &pin))
            {
                let point = pin_centre.to_float();
                let mut best_dist = i32::MAX;

                for area_item in net_areas {
                    let contains = area_item
                        .obstacle_area()
                        .and_then(|a| a.area(area_item, board))
                        .is_some_and(|a| a.contains_float(point));

                    if contains {
                        let area_layer = area_item.obstacle_area().map_or(0, |a| a.layer);
                        let layer_dist = if area_layer == pin_layer {
                            i32::MAX - 1
                        } else {
                            (area_layer - pin_layer).abs()
                        };

                        if layer_dist < best_dist {
                            best_dist = layer_dist;
                            plane_layer = area_layer;
                        }
                    }
                }
            }

            if plane_layer >= 0 {
                Disposition::PlaneDrop
            } else {
                Disposition::SignalEscape
            }
        };

        let delta_u = u - centre_u;
        let delta_v = v - centre_v;
        let sector = if delta_u.abs() > delta_v.abs() {
            if delta_u >= 0.0 { 0 } else { 2 }
        } else if delta_v >= 0.0 {
            1
        } else {
            3
        };

        let target_layer = if disposition == Disposition::PlaneDrop {
            plane_layer
        } else if surface_channels_fit {
            if ring <= 1 {
                pin_layer
            } else {
                signal_layers[(ring - 1).min(signal_layers.len() as i32 - 1) as usize]
            }
        } else if ring == 0 {
            pin_layer
        } else {
            signal_layers[ring.min(signal_layers.len() as i32 - 1) as usize]
        };

        let clearance_class = pin.clearance_class as i32;
        descriptors.push(BgaPin {
            pin,
            local_u: u,
            local_v: v,
            ring,
            disposition,
            net_no,
            clearance_class,
            target_layer,
            sector,
        });
    }

    Some(Bga {
        rotation_deg,
        pitch_um,
        pitch: min_pitch,
        pins: descriptors,
        min_u,
        max_u,
        min_v,
        max_v,
        max_ring,
    })
}

fn pin_box(board: &BasicBoard, pins: &[Arc<Item>]) -> IntBox {
    let (mut min_x, mut max_x) = (i32::MAX, i32::MIN);
    let (mut min_y, mut max_y) = (i32::MAX, i32::MIN);

    for c in pins.iter().filter_map(|p| pin_center(board, p)) {
        min_x = min_x.min(c.x);
        max_x = max_x.max(c.x);
        min_y = min_y.min(c.y);
        max_y = max_y.max(c.y);
    }

    IntBox::new(min_x, min_y, max_x, max_y)
}

fn grid_step(board: &BasicBoard, pitch_um: f64, pitch: f64) -> i32 {
    let res = resolution_um(board);
    let p = round_i32(pitch);
    let min_width = board.rules.min_allowed_trace_half_width() * 2;
    let mut min_clearance = board.rules.clearance_matrix.value(0, 0, 0, false);

    if min_clearance <= 0 {
        min_clearance = round_i32(100.0 * res);
    }

    let candidate = (p / 8).min((min_width + min_clearance) / 2);
    let delta_min = if pitch_um <= 500.0 {
        round_i32(5.0 * res).max(1).max(p / 32)
    } else {
        round_i32(10.0 * res).max(1).max(p / 16)
    }
    .max(1);
    let delta_max = delta_min.max(p / 4);

    candidate.clamp(delta_min, delta_max)
}

fn solve(board: &BasicBoard, bga: &Bga) -> Vec<Proposal> {
    if bga.pins.is_empty() {
        return Vec::new();
    }

    let cell_step = (grid_step(board, bga.pitch_um, bga.pitch) * 2).max(1);
    let half_pitch = round_i32(bga.pitch) / 2;
    let pin_layer = bga.pins[0].pin.first_layer(board);
    let mut proposals = Vec::with_capacity(bga.pins.len());
    let mut cell_winners: HashSet<i64> = HashSet::new();

    for ring in 0..=bga.max_ring {
        for (i, pd) in bga.pins.iter().enumerate() {
            if pd.ring != ring || pd.disposition == Disposition::PassiveObstacle {
                continue;
            }

            if pd.target_layer == pin_layer && pd.disposition == Disposition::SignalEscape {
                proposals.push(Proposal {
                    pin: i,
                    escaped: true,
                });
                continue;
            }

            let pin_u = round_i32(pd.local_u);
            let pin_v = round_i32(pd.local_v);
            let (dx, dy) = bga.dogbone_offsets(pd, half_pitch);
            let site_costs = [1000, 1500, 1500, 2500];
            let mut best_cost = NO_COST;
            let mut best_cell = None;

            for s in 0..4 {
                let vx = pin_u + dx[s];
                let vy = pin_v + dy[s];
                let mut cost = site_costs[s];

                if pd.disposition == Disposition::PlaneDrop {
                    cost /= 2;
                }

                let cell = (i64::from(vx.div_euclid(cell_step)) << 32)
                    | (i64::from(vy.div_euclid(cell_step)) & 0xFFFF_FFFF);

                if !cell_winners.contains(&cell) && cost < best_cost {
                    best_cost = cost;
                    best_cell = Some(cell);
                }
            }

            let escaped = match best_cell {
                Some(cell) if cell != -1 => {
                    cell_winners.insert(cell);
                    true
                }
                _ => false,
            };
            proposals.push(Proposal { pin: i, escaped });
        }
    }

    proposals
}

fn to_global(
    pin_centre: IntPoint,
    pd: &BgaPin,
    target_u: f64,
    target_v: f64,
    rotation: (f64, f64),
) -> IntPoint {
    let (cos, sin) = rotation;
    let du = target_u - pd.local_u;
    let dv = target_v - pd.local_v;
    let c = pin_centre.to_float();

    IntPoint::new(
        round_i32(c.x + (du * cos - dv * sin)),
        round_i32(c.y + (du * sin + dv * cos)),
    )
}

fn interpolate(from: IntPoint, to: IntPoint, ratio: f64) -> IntPoint {
    let f1 = from.to_float();
    let f2 = to.to_float();
    let r = ratio.clamp(0.0, 1.0);

    IntPoint::new(
        round_i32(f1.x + (f2.x - f1.x) * r),
        round_i32(f1.y + (f2.y - f1.y) * r),
    )
}

fn distance(a: IntPoint, b: IntPoint) -> f64 {
    a.to_float().distance(b.to_float())
}

struct TraceRule<'a> {
    nets: &'a [i32],
    half_width: i32,
    clearance_class: i32,
}

impl TraceRule<'_> {
    fn ok_length(&self, board: &mut BasicBoard, from: IntPoint, to: IntPoint, layer: i32) -> f64 {
        board.check_trace_segment_points(
            &Point::Int(from),
            &Point::Int(to),
            TraceSegmentCheck {
                layer,
                net_numbers: self.nets,
                trace_half_width: self.half_width,
                clearance_class: self.clearance_class,
                only_not_shovable_obstacles: false,
            },
        )
    }

    fn insert(&self, board: &mut BasicBoard, corners: &[IntPoint], layer: i32) {
        let points: Vec<Point> = corners.iter().map(|c| Point::Int(*c)).collect();

        if let Ok(polyline) = Polyline::from_corners(&points) {
            board.insert_trace(
                polyline,
                layer,
                self.half_width,
                self.nets,
                self.clearance_class.max(0) as usize,
                FixedState::UserFixed,
            );
        }
    }
}

fn shortened_exit(
    board: &mut BasicBoard,
    rule: &TraceRule,
    from: IntPoint,
    exit: IntPoint,
    layer: i32,
    perimeter: (f64, f64, f64),
) -> Option<IntPoint> {
    let (dist_to_perimeter, min_perimeter_clearance, safety_margin) = perimeter;
    let max_allowed = rule.ok_length(board, from, exit, layer);
    let full = distance(from, exit);

    if max_allowed >= full {
        return Some(exit);
    }

    if max_allowed < dist_to_perimeter + min_perimeter_clearance {
        return None;
    }

    let safe = (dist_to_perimeter + min_perimeter_clearance).max(max_allowed - safety_margin);

    Some(interpolate(from, exit, safe / full))
}

fn commit(board: &mut BasicBoard, bga: &Bga, proposals: &[Proposal]) -> HashSet<i32> {
    let rad = bga.rotation_deg.to_radians();
    let rotation = (rad.cos(), rad.sin());
    let mut placed_plane_vias: HashSet<(IntPoint, i32)> = HashSet::new();
    let mut committed_via_locations: HashSet<IntPoint> = HashSet::new();
    let mut committed: HashSet<i32> = HashSet::new();
    let mut connected_before: HashSet<i32> = HashSet::new();
    let mut needing_escape: HashSet<i32> = HashSet::new();

    for proposal in proposals {
        let pin = &bga.pins[proposal.pin].pin;

        if pin.normal_contacts(board).is_empty() {
            needing_escape.insert(pin.id);
        } else {
            connected_before.insert(pin.id);
        }
    }

    board.generate_snapshot();

    for proposal in proposals {
        if !proposal.escaped {
            continue;
        }

        let pd = &bga.pins[proposal.pin];
        let pin = &pd.pin;

        if committed.contains(&pin.id) || connected_before.contains(&pin.id) {
            continue;
        }

        if !pin.normal_contacts(board).is_empty() {
            committed.insert(pin.id);
            continue;
        }

        let Some(pin_centre) = pin_center(board, pin) else {
            continue;
        };

        if commit_pin(
            board,
            bga,
            pd,
            pin_centre,
            rotation,
            &mut placed_plane_vias,
            &mut committed_via_locations,
        ) {
            committed.insert(pin.id);
        }
    }

    if (committed.len() as f64) < MIN_ESCAPED_PIN_SHARE * needing_escape.len() as f64 {
        board.undo(None);
        clear_transient_autoroute_state(board);

        return HashSet::new();
    }

    board.pop_snapshot();

    committed
}

fn commit_pin(
    board: &mut BasicBoard,
    bga: &Bga,
    pd: &BgaPin,
    pin_centre: IntPoint,
    rotation: (f64, f64),
    placed_plane_vias: &mut HashSet<(IntPoint, i32)>,
    committed_via_locations: &mut HashSet<IntPoint>,
) -> bool {
    let pin = &pd.pin;
    let net_no = pd.net_no;
    let nets: Vec<i32> = if net_no > 0 { vec![net_no] } else { Vec::new() };
    let pin_layer = pin.first_layer(board);
    let target_layer = pd.target_layer;
    let sector = pd.sector;
    let net_class = (net_no > 0)
        .then(|| board.rules.nets.get(net_no))
        .flatten()
        .map(|net| net.net_class());
    let min_half_width = board.rules.min_allowed_trace_half_width();
    let class = net_class.map(|c| board.rules.net_classes.get(c));
    let half_width_pin = class.map_or(min_half_width, |c| c.trace_half_width(pin_layer));
    let half_width_target = class.map_or(min_half_width, |c| c.trace_half_width(target_layer));
    let trace_class = class.map_or(pd.clearance_class, |c| {
        c.default_item_clearance_classes.get(ItemClass::Trace)
    });
    let via_class = class.map_or(pd.clearance_class, |c| {
        c.default_item_clearance_classes.get(ItemClass::Via)
    });
    let pin_rule = TraceRule {
        nets: &nets,
        half_width: half_width_pin,
        clearance_class: trace_class,
    };
    let target_rule = TraceRule {
        nets: &nets,
        half_width: half_width_target,
        clearance_class: trace_class,
    };

    let p = bga.pitch;
    let exit_margin = p * 1.5;
    let min_perimeter_clearance = p * 0.25;
    let safety_margin = (f64::from(half_width_pin) * 0.1).clamp(1.0, 10.0);
    let global = |u: f64, v: f64| to_global(pin_centre, pd, u, v, rotation);
    let (centre_u, centre_v) = bga.centre();

    if target_layer == pin_layer && pd.disposition == Disposition::SignalEscape && pd.ring <= 1 {
        let mut corners = vec![pin_centre];
        let mut from = pin_centre;
        let mut exit_u = pd.local_u;
        let mut exit_v = pd.local_v;
        let mut dist_to_perimeter = bga.dist_to_perimeter(pd);

        if pd.ring == 1 {
            let sgn_u = if pd.local_u >= centre_u { 1.0 } else { -1.0 };
            let sgn_v = if pd.local_v >= centre_v { 1.0 } else { -1.0 };
            let (jog_u, jog_v) = match sector {
                0 => (pd.local_u + p / 2.0, pd.local_v + sgn_v * (p / 2.0)),
                1 => (pd.local_u + sgn_u * (p / 2.0), pd.local_v + p / 2.0),
                2 => (pd.local_u - p / 2.0, pd.local_v + sgn_v * (p / 2.0)),
                _ => (pd.local_u + sgn_u * (p / 2.0), pd.local_v - p / 2.0),
            };
            exit_u = jog_u;
            exit_v = jog_v;
            let jog = global(jog_u, jog_v);

            if pin_rule.ok_length(board, pin_centre, jog, pin_layer) < distance(pin_centre, jog) {
                return false;
            }

            corners.push(jog);
            from = jog;
            dist_to_perimeter = (dist_to_perimeter - p / 2.0).max(0.0);
        }

        match sector {
            0 => exit_u = bga.max_u + exit_margin,
            1 => exit_v = bga.max_v + exit_margin,
            2 => exit_u = bga.min_u - exit_margin,
            _ => exit_v = bga.min_v - exit_margin,
        }

        let Some(exit) = shortened_exit(
            board,
            &pin_rule,
            from,
            global(exit_u, exit_v),
            pin_layer,
            (dist_to_perimeter, min_perimeter_clearance, safety_margin),
        ) else {
            return false;
        };

        corners.push(exit);
        pin_rule.insert(board, &corners, pin_layer);

        return !pin.normal_contacts(board).is_empty();
    }

    let Some((padstack_id, via_clearance_class)) =
        resolve_via(board, pin_layer, target_layer, net_class, via_class)
    else {
        return false;
    };
    let Some(padstack) = board
        .library
        .padstacks
        .as_ref()
        .and_then(|p| p.get(padstack_id))
        .cloned()
    else {
        return false;
    };

    let pin_u = round_i32(pd.local_u);
    let pin_v = round_i32(pd.local_v);
    let half_pitch = round_i32(p / 2.0);
    let (dx, dy) = bga.dogbone_offsets(pd, half_pitch);
    let is_plane_drop = pd.disposition == Disposition::PlaneDrop;

    for s in 0..4 {
        let via_u = pin_u + dx[s];
        let via_v = pin_v + dy[s];
        let via_centre = global(f64::from(via_u), f64::from(via_v));
        let via_key = (via_centre, net_no);
        let via_already_placed = is_plane_drop && placed_plane_vias.contains(&via_key);

        if !via_already_placed
            && (committed_via_locations.contains(&via_centre)
                || !via_clear(
                    board,
                    &padstack,
                    via_centre,
                    net_no,
                    &nets,
                    via_clearance_class,
                ))
        {
            continue;
        }

        if pin_rule.ok_length(board, pin_centre, via_centre, pin_layer)
            < distance(pin_centre, via_centre)
        {
            continue;
        }

        let mut breakout = None;

        if !is_plane_drop {
            let (corridor_u, corridor_v, exit_u, exit_v) = match sector {
                0 => (
                    via_u + (pin_v - via_v).abs(),
                    pin_v,
                    round_i32(bga.max_u + exit_margin),
                    pin_v,
                ),
                2 => (
                    via_u - (pin_v - via_v).abs(),
                    pin_v,
                    round_i32(bga.min_u - exit_margin),
                    pin_v,
                ),
                1 => (
                    pin_u,
                    via_v + (pin_u - via_u).abs(),
                    pin_u,
                    round_i32(bga.max_v + exit_margin),
                ),
                _ => (
                    pin_u,
                    via_v - (pin_u - via_u).abs(),
                    pin_u,
                    round_i32(bga.min_v - exit_margin),
                ),
            };
            let corridor = global(f64::from(corridor_u), f64::from(corridor_v));

            if target_rule.ok_length(board, via_centre, corridor, target_layer)
                < distance(via_centre, corridor)
            {
                continue;
            }

            let Some(exit) = shortened_exit(
                board,
                &target_rule,
                corridor,
                global(f64::from(exit_u), f64::from(exit_v)),
                target_layer,
                (
                    bga.dist_to_perimeter(pd),
                    min_perimeter_clearance,
                    safety_margin,
                ),
            ) else {
                continue;
            };
            breakout = Some((corridor, exit));
        }

        let inserted_via = (!via_already_placed).then(|| {
            board
                .insert_via(
                    padstack_id,
                    via_centre,
                    &nets,
                    via_clearance_class.max(0) as usize,
                    FixedState::UserFixed,
                    true,
                )
                .id
        });

        pin_rule.insert(board, &[pin_centre, via_centre], pin_layer);

        if pin.normal_contacts(board).is_empty() {
            if let Some(via) = inserted_via {
                board.remove_item(via);
            }

            continue;
        }

        if let Some((corridor, exit)) = breakout {
            let traces_before = board.traces().len();
            target_rule.insert(board, &[via_centre, corridor, exit], target_layer);

            if board.traces().len() <= traces_before {
                for contact in pin.normal_contacts(board).values() {
                    board.remove_item(contact.id);
                }

                if let Some(via) = inserted_via {
                    board.remove_item(via);
                }

                continue;
            }
        }

        if inserted_via.is_some() {
            committed_via_locations.insert(via_centre);

            if is_plane_drop {
                placed_plane_vias.insert(via_key);
            }
        }

        return true;
    }

    false
}

fn via_clear(
    board: &BasicBoard,
    padstack: &Padstack,
    centre: IntPoint,
    net_no: i32,
    nets: &[i32],
    clearance_class: i32,
) -> bool {
    if !hole_spacing::clear(board, padstack, &Point::Int(centre), None, None) {
        return false;
    }

    let offset = Vector::Int(centre.difference_by(IntPoint::ZERO));

    for layer in padstack.from_layer()..=padstack.to_layer() {
        let tile = match padstack.shape(layer) {
            Some(ConvexShape::Tile(t)) => t.translate_by(&offset).ok(),
            Some(ConvexShape::Circle(c)) => c
                .translate_by(&offset)
                .ok()
                .map(|c| TileShape::Octagon(c.bounding_octagon())),
            None => None,
        };
        let Some(tile) = tile else {
            continue;
        };

        if board
            .overlapping_objects(&tile, layer)
            .values()
            .any(|i| i.is_pin())
        {
            return false;
        }

        let blocked = board
            .overlapping_items_with_clearance(&tile, layer, nets, clearance_class)
            .values()
            .any(|i| i.is_pin() || !is_drillable(board, i, net_no));

        if blocked {
            return false;
        }
    }

    true
}

fn covers_span(padstack: Option<&Padstack>, low: i32, high: i32) -> bool {
    padstack.is_some_and(|p| p.from_layer() <= low && p.to_layer() >= high)
}

fn resolve_via(
    board: &mut BasicBoard,
    from_layer: i32,
    to_layer: i32,
    net_class: Option<usize>,
    default_clearance_class: i32,
) -> Option<(i32, i32)> {
    let low = from_layer.min(to_layer);
    let high = from_layer.max(to_layer);
    let default_class = board.rules.default_net_class();
    let board = &*board;
    let rules = &board.rules;
    let padstack = |id: i32| board.library.padstacks.as_ref().and_then(|p| p.get(id));
    let rule_vias = |class: Option<usize>| -> Vec<usize> {
        class
            .and_then(|c| rules.net_classes.get(c).via_rule())
            .map(|r| rules.via_rules.get(r).vias().to_vec())
            .unwrap_or_default()
    };
    let board_vias: Vec<usize> = (0..rules.via_infos.count())
        .map(|i| rules.via_infos.id_at(i))
        .collect();
    let info = |id: usize| {
        let via = rules.via_infos.get(id);

        (via.padstack(), via.clearance_class_index())
    };
    let exact = |id: usize| {
        padstack(info(id).0).is_some_and(|p| p.from_layer() == low && p.to_layer() == high)
    };
    let covering = |id: usize| covers_span(padstack(info(id).0), low, high);

    let found = rule_vias(net_class)
        .into_iter()
        .find(|&id| exact(id))
        .or_else(|| board_vias.iter().copied().find(|&id| exact(id)))
        .or_else(|| {
            rule_vias(Some(default_class))
                .into_iter()
                .find(|&id| covering(id))
        })
        .or_else(|| board_vias.iter().copied().find(|&id| covering(id)));

    if let Some(id) = found {
        return Some(info(id));
    }

    let has_padstacks = board
        .library
        .padstacks
        .as_ref()
        .is_some_and(|p| p.count() > 0);

    (has_padstacks && covers_span(padstack(1), low, high)).then_some((1, default_clearance_class))
}
