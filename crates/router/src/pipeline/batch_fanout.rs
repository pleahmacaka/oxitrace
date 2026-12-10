// ported from: autoroute/pipeline/BatchFanout.java, board/facade/RoutingBoard.java

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use oxitrace_board::datastructures::TimeBudget;
use oxitrace_board::facade::{BasicBoard, OptChangedAreaRequest};
use oxitrace_board::items::{Item, ItemKind, ItemSet};
use oxitrace_board::rules::default_item_clearance_classes::ItemClass;
use oxitrace_board::rules::via_info::ViaInfo;
use oxitrace_board::rules::via_rule::ViaRule;
use oxitrace_board::structure::Unit;
use oxitrace_geometry::{FloatPoint, IntPoint, Point};

use super::autoroute_connection_router::{plane_escape_obstacles, time_budget, unconnected_set};
use super::batch_autorouter::{BatchAutorouter, board_hash, has_ignored_nets};
use super::{bga_escape, direct_pin_routing};
use crate::autoroute_attempt_result::{AutorouteAttemptResult, AutorouteAttemptState};
use crate::failure_reason::{FailureReason, FailureType};
use crate::maze::{AutorouteControl, AutorouteDatabase, AutorouteEngine, ConnectionRequest};
use crate::settings::RouterSettings;

const STAGNATION_PASS_LIMIT: i32 = 3;
const CHURN_PASS_LIMIT: i32 = 2;

#[derive(Clone, Copy, Debug, Default)]
pub struct FanoutRunSummary {
    pub completed_passes: i32,
    pub timed_out: bool,
}

pub fn smd_pins(board: &BasicBoard) -> Vec<Arc<Item>> {
    board
        .items()
        .filter(|item| item.is_pin() && item.first_layer(board) == item.last_layer(board))
        .cloned()
        .collect()
}

pub fn pin_center(board: &BasicBoard, pin: &Item) -> Option<IntPoint> {
    match &pin.kind {
        ItemKind::Pin(p) => p.center(pin, board),
        _ => None,
    }
}

fn pin_float_center(board: &BasicBoard, pin: &Item) -> FloatPoint {
    pin_center(board, pin).map_or(FloatPoint::new(0.0, 0.0), |c| c.to_float())
}

pub fn pin_index(pin: &Item) -> usize {
    match &pin.kind {
        ItemKind::Pin(p) => p.pin_index,
        _ => 0,
    }
}

struct FanoutPin {
    pin: Arc<Item>,
    distance_to_component_center: f64,
    distance_to_closest_on_net: f64,
    surroundings_density: i32,
}

struct FanoutComponent {
    id: i32,
    smd_pin_count: usize,
    smd_pins: Vec<FanoutPin>,
}

fn compare_pins(order: &str, a: &FanoutPin, b: &FanoutPin) -> std::cmp::Ordering {
    let by_delta = |delta: f64| {
        if delta > 0.0 {
            1
        } else if delta < 0.0 {
            -1
        } else {
            0
        }
    };
    let result = match order {
        "inner_first" => by_delta(a.distance_to_component_center - b.distance_to_component_center),
        "outer_first" => -by_delta(a.distance_to_component_center - b.distance_to_component_center),
        "distanceToClosestOnNet" => {
            by_delta(a.distance_to_closest_on_net - b.distance_to_closest_on_net)
        }
        "surroundingsDensity" => {
            by_delta(f64::from(b.surroundings_density - a.surroundings_density))
        }
        _ => 0,
    };

    if result != 0 {
        return result.cmp(&0);
    }

    pin_index(&a.pin).cmp(&pin_index(&b.pin))
}

fn sorted_components(
    board: &BasicBoard,
    pins_with_nets: &[Arc<Item>],
    order: &str,
) -> Vec<FanoutComponent> {
    let resolution_um = Unit::scale(
        f64::from(board.communication.resolution),
        Unit::Um,
        board.communication.unit,
    );
    let max_density_distance = 20_000.0 * resolution_um;
    let all_pins = board.pins();
    let mut result = Vec::new();

    for component_id in 1..=board.components.count() as i32 {
        let pins: Vec<&Arc<Item>> = pins_with_nets
            .iter()
            .filter(|p| p.component_id == component_id)
            .collect();

        if pins.is_empty() {
            continue;
        }

        let mut x = 0.0;
        let mut y = 0.0;

        for pin in &pins {
            let c = pin_float_center(board, pin);
            x += c.x;
            y += c.y;
        }

        let gravity_center = FloatPoint::new(x / pins.len() as f64, y / pins.len() as f64);
        let mut smd_pins: Vec<FanoutPin> = pins
            .iter()
            .map(|pin| {
                let location = pin_float_center(board, pin);
                let net = pin.net_numbers.first().copied().unwrap_or(0);
                let mut closest = f64::MAX;

                if net > 0 && order == "distanceToClosestOnNet" {
                    for other in &all_pins {
                        if other.id != pin.id && other.contains_net(net) {
                            closest =
                                closest.min(location.distance(pin_float_center(board, other)));
                        }
                    }
                }

                let density = if order == "surroundingsDensity" {
                    pins_with_nets
                        .iter()
                        .filter(|other| {
                            other.id != pin.id
                                && location.distance(pin_float_center(board, other))
                                    <= max_density_distance
                        })
                        .count() as i32
                } else {
                    0
                };

                FanoutPin {
                    pin: Arc::clone(pin),
                    distance_to_component_center: location.distance(gravity_center),
                    distance_to_closest_on_net: closest,
                    surroundings_density: density,
                }
            })
            .collect();
        smd_pins.sort_by(|a, b| compare_pins(order, a, b));
        smd_pins.dedup_by(|a, b| compare_pins(order, a, b).is_eq());

        result.push(FanoutComponent {
            id: component_id,
            smd_pin_count: pins.len(),
            smd_pins,
        });
    }

    result.sort_by(|a, b| {
        b.smd_pin_count
            .cmp(&a.smd_pin_count)
            .then_with(|| a.id.cmp(&b.id))
    });

    result
}

fn can_use_vias(board: &BasicBoard, settings: &RouterSettings, net_number: i32) -> bool {
    let Some(net) = board.rules.nets.get(net_number) else {
        return true;
    };
    let rules = &board.rules;
    let net_rule_has_vias = rules
        .net_classes
        .get(net.net_class())
        .via_rule()
        .is_some_and(|rule| rules.via_rules.get(rule).via_count() > 0);
    let has_board_vias = !rules.via_rules.is_empty()
        && rules.via_rules.get(rules.via_rules.id_at(0)).via_count() > 0;

    net_rule_has_vias || (settings.fanout_fallback_to_board_vias && has_board_vias)
}

fn left_to_plane_routing(board: &BasicBoard, settings: &RouterSettings, pin: &Item) -> bool {
    if !settings.plane_as_priority || pin.net_count() != 1 {
        return false;
    }

    let net_number = pin.net_numbers[0];
    let power_plane = board.items().any(|area| {
        area.is_conduction_area()
            && area.contains_net(net_number)
            && !board.layer_structure.layers[area.first_layer(board) as usize].is_signal
    });

    power_plane && !is_fine_pitch(board, pin, net_number)
}

fn is_fine_pitch(board: &BasicBoard, pin: &Item, net_number: i32) -> bool {
    let Some(net) = board.rules.nets.get(net_number) else {
        return true;
    };
    let rules = &board.rules;
    let Some(rule) = rules.net_classes.get(net.net_class()).via_rule() else {
        return true;
    };
    let rule = rules.via_rules.get(rule);

    if rule.via_count() == 0 {
        return true;
    }

    let layer = pin.first_layer(board);
    let padstack = rules.via_infos.get(rule.via(0)).padstack();
    let Some(via_shape) = board
        .library
        .padstacks
        .as_ref()
        .and_then(|p| p.get(padstack))
        .and_then(|p| p.shape(layer))
    else {
        return true;
    };
    let class = pin.clearance_class as i32;
    let clearance = f64::from(board.clearance_value(class, class, layer));
    let limit = via_shape.max_width() + 2.0 * clearance;
    let center = pin_float_center(board, pin);

    board.pins().iter().any(|other| {
        other.id != pin.id
            && other.component_id == pin.component_id
            && pin_float_center(board, other).distance(center) < limit
    })
}

fn retry_fanout(failed_generation: Option<i32>, current_generation: i32) -> bool {
    failed_generation.is_none_or(|g| g != current_generation)
}

pub(crate) fn enforce_strict_drc(
    board: &mut BasicBoard,
    net_number: i32,
    max_item_id_before: i32,
) -> Option<AutorouteAttemptResult> {
    let mut new_items = ItemSet::new();
    let mut has_violation = false;

    for item in board.items() {
        if !crate::connectable::is_connectable(item)
            || !item.contains_net(net_number)
            || item.id <= max_item_id_before
            || !(item.trace().is_some() || item.is_via())
        {
            continue;
        }

        new_items.insert(item.key(), Arc::clone(item));

        if !has_violation && !item.clearance_violations(board).is_empty() {
            has_violation = true;
        }
    }

    if !has_violation {
        return None;
    }

    let count = new_items.len();
    board.remove_items(&new_items);

    Some(AutorouteAttemptResult::failed(
        format!(
            "strict_drc: connection ripped because {count} new item(s) included clearance violations"
        ),
        FailureReason::new(
            FailureType::StrictDrcRejected,
            format!(
                "The routed connection was ripped because {count} new item(s) included clearance violations."
            ),
        ),
    ))
}

struct BatchFanout {
    components: Vec<FanoutComponent>,
    total_items_fanouted: i32,
    timed_out: bool,
    failed_pin_generation: HashMap<i32, i32>,
    component_generation: HashMap<i32, i32>,
}

pub fn fanout_board(router: &mut BatchAutorouter, board: &mut BasicBoard) -> FanoutRunSummary {
    if router.settings.uses_direct_pin_routing() {
        return direct_pin_routing::run(router, board);
    }

    let settings = router.settings.clone();
    let escaped = if settings.fanout_bga_escape_enabled {
        bga_escape::escape(board, &settings)
    } else {
        HashSet::new()
    };
    let pins_with_nets: Vec<Arc<Item>> = smd_pins(board)
        .into_iter()
        .filter(|pin| {
            pin.net_count() > 0
                && !has_ignored_nets(board, pin)
                && !escaped.contains(&pin.id)
                && !left_to_plane_routing(board, &settings, pin)
        })
        .collect();
    let mut fanout = BatchFanout {
        components: sorted_components(board, &pins_with_nets, &settings.fanout_pin_sorting_order),
        total_items_fanouted: 0,
        timed_out: false,
        failed_pin_generation: HashMap::new(),
        component_generation: HashMap::new(),
    };
    let deadline = settings.fanout_timeout_seconds.map(|s| {
        time_budget(
            i32::try_from(s.saturating_mul(1000)).unwrap_or(i32::MAX),
            settings.deterministic,
        )
    });
    let max_items = settings.fanout_max_items;
    let mut completed_passes = 0;
    let mut previous_board_state = i64::MIN;
    let mut identical_passes = 0;
    let mut last_board_hash = board_hash(board);
    let mut fewest_routed = i32::MAX;
    let mut churn_passes = 0;

    for pass_no in 0..settings.fanout_max_passes {
        if deadline.as_ref().is_some_and(|d| d.limit_exceeded()) {
            fanout.timed_out = true;
            break;
        }

        if max_items > 0 && fanout.total_items_fanouted >= max_items {
            break;
        }

        let routed_count = fanout.pass(router, board, pass_no, deadline.as_deref());
        completed_passes += 1;

        if routed_count == 0 {
            break;
        }

        if routed_count < fewest_routed {
            fewest_routed = routed_count;
            churn_passes = 0;
        } else {
            churn_passes += 1;

            if !settings.deterministic && churn_passes >= CHURN_PASS_LIMIT {
                break;
            }
        }

        let via_count = board.items().filter(|i| i.is_via()).count() as i64;
        let board_state = (i64::from(routed_count) << 32) ^ via_count;

        if board_state == previous_board_state {
            identical_passes += 1;

            if identical_passes >= STAGNATION_PASS_LIMIT {
                break;
            }
        } else {
            identical_passes = 0;
            previous_board_state = board_state;
        }

        if fanout.timed_out {
            break;
        }

        let current_board_hash = board_hash(board);

        if current_board_hash == last_board_hash {
            break;
        }

        last_board_hash = current_board_hash;
    }

    FanoutRunSummary {
        completed_passes,
        timed_out: fanout.timed_out,
    }
}

impl BatchFanout {
    fn pass(
        &mut self,
        router: &mut BatchAutorouter,
        board: &mut BasicBoard,
        pass_no: i32,
        deadline: Option<&dyn TimeBudget>,
    ) -> i32 {
        let settings = router.settings.clone();
        let mut routed_count = 0;
        let ripup_costs = settings.start_ripup_costs * (pass_no + 1);
        let effective_ripup_costs = if settings.fanout_ripup_allowed {
            ripup_costs
        } else {
            -1
        };
        let max_items = settings.fanout_max_items;
        let max_milliseconds = settings.fanout_max_milliseconds_per_pin * i64::from(pass_no + 1);
        let max_milliseconds = i32::try_from(max_milliseconds).unwrap_or(i32::MAX);
        let components: Vec<(i32, Vec<Arc<Item>>)> = self
            .components
            .iter()
            .map(|c| {
                (
                    c.id,
                    c.smd_pins.iter().map(|p| Arc::clone(&p.pin)).collect(),
                )
            })
            .collect();

        for (component_id, pins) in components {
            let mut max_limit_reached = false;

            for pin in pins {
                if max_items > 0 && self.total_items_fanouted >= max_items {
                    max_limit_reached = true;
                    break;
                }

                if !board.is_on_board(pin.id) {
                    continue;
                }

                let pin = Arc::clone(board.item(pin.id).expect("pin on board"));

                if has_ignored_nets(board, &pin) {
                    continue;
                }

                let net_number = pin.net_numbers[0];

                if !can_use_vias(board, &settings, net_number) {
                    continue;
                }

                if !retry_fanout(
                    self.failed_pin_generation.get(&pin.id).copied(),
                    self.component_generation
                        .get(&component_id)
                        .copied()
                        .unwrap_or(0),
                ) {
                    continue;
                }

                let max_item_id_before = board.id_generator.max_generated_id();
                board.start_marking_changed_area();
                let time_limit = time_budget(max_milliseconds, settings.deterministic);
                let mut result = fanout_pin(
                    board,
                    &mut router.connection_router.database,
                    &pin,
                    &settings,
                    effective_ripup_costs,
                    time_limit.as_ref(),
                );

                if result.state == AutorouteAttemptState::Routed
                    && let Some(rejection) =
                        enforce_strict_drc(board, net_number, max_item_id_before)
                {
                    result = rejection;
                }

                let generation = self
                    .component_generation
                    .get(&component_id)
                    .copied()
                    .unwrap_or(0);

                match result.state {
                    AutorouteAttemptState::Routed => {
                        routed_count += 1;
                        self.total_items_fanouted += 1;
                        *self.component_generation.entry(component_id).or_insert(0) += 1;
                    }
                    AutorouteAttemptState::Failed | AutorouteAttemptState::InsertError => {
                        self.total_items_fanouted += 1;
                        self.failed_pin_generation.insert(pin.id, generation);
                    }
                    _ => {}
                }

                if deadline.is_some_and(|d| d.limit_exceeded()) {
                    self.timed_out = true;
                    return routed_count;
                }

                if router.is_stop_requested() {
                    return routed_count;
                }
            }

            if max_limit_reached {
                break;
            }
        }

        routed_count
    }
}

fn is_plane_on_power_layer(board: &BasicBoard, item: &Item) -> bool {
    item.is_conduction_area()
        && !board.layer_structure.layers[item.first_layer(board) as usize].is_signal
}

fn box_center_distance_sq(board: &BasicBoard, item: &Item, center: &FloatPoint) -> f64 {
    let b = item.bounding_box(board);
    let dx = (f64::from(b.ll.x) + f64::from(b.ur.x)) / 2.0 - center.x;
    let dy = (f64::from(b.ll.y) + f64::from(b.ur.y)) / 2.0 - center.y;

    dx * dx + dy * dy
}

struct FallbackViaRule {
    rule: usize,
    added_via_infos: Vec<usize>,
}

fn fanout_fallback_via_rule(
    board: &mut BasicBoard,
    net_rule: usize,
    net_via_clearance: Option<i32>,
) -> Option<FallbackViaRule> {
    let rules = &board.rules;

    if rules.via_rules.is_empty() {
        return None;
    }

    let board_rule = rules.via_rules.get(rules.via_rules.id_at(0)).clone();
    let original = rules.via_rules.get(net_rule).clone();
    let mut combined = ViaRule::new(format!("{}_fallback", original.name));

    for &via in original.vias() {
        combined.append_via(via);
    }

    let mut new_infos: Vec<ViaInfo> = Vec::new();

    for &board_via in board_rule.vias() {
        let info = rules.via_infos.get(board_via);

        match net_via_clearance {
            Some(clearance) if clearance != info.clearance_class_index() => {
                let present = combined.vias().iter().any(|&existing| {
                    let e = rules.via_infos.get(existing);
                    e.padstack() == info.padstack() && e.clearance_class_index() == clearance
                }) || new_infos.iter().any(|e| {
                    e.padstack() == info.padstack() && e.clearance_class_index() == clearance
                });

                if !present {
                    new_infos.push(ViaInfo::new(
                        info.name().to_string(),
                        info.padstack(),
                        clearance,
                        info.attach_smd_allowed(),
                    ));
                }
            }
            _ => {
                if !combined.contains(board_via) {
                    combined.append_via(board_via);
                }
            }
        }
    }

    if new_infos.is_empty() && combined.vias() == original.vias() {
        return None;
    }

    let mut added_via_infos = Vec::new();

    for info in new_infos {
        let id = board.rules.via_infos.push(info);
        combined.append_via(id);
        added_via_infos.push(id);
    }

    let rule = board.rules.via_rules.push(combined);

    Some(FallbackViaRule {
        rule,
        added_via_infos,
    })
}

fn release_fallback_via_rule(board: &mut BasicBoard, fallback: Option<FallbackViaRule>) {
    let Some(fallback) = fallback else {
        return;
    };

    board.rules.via_rules.remove(fallback.rule);

    for id in fallback.added_via_infos {
        board.rules.via_infos.remove(id);
    }
}

pub fn fanout_pin(
    board: &mut BasicBoard,
    database: &mut AutorouteDatabase,
    pin: &Arc<Item>,
    settings: &RouterSettings,
    ripup_costs: i32,
    time_limit: &dyn TimeBudget,
) -> AutorouteAttemptResult {
    let already_connected = || {
        AutorouteAttemptResult::with_details(
            AutorouteAttemptState::AlreadyConnected,
            format!("The pin '{}' is already connected.", pin.id),
        )
    };

    if pin.first_layer(board) != pin.last_layer(board) || pin.net_count() != 1 {
        return already_connected();
    }

    if has_ignored_nets(board, pin) {
        return AutorouteAttemptResult::with_details(
            AutorouteAttemptState::Skipped,
            format!("The pin '{}' belongs to an ignored net class.", pin.id),
        );
    }

    let pin_net_no = pin.net_numbers[0];
    let pin_layer = pin.first_layer(board);
    let pin_connected_set = pin.connected_set(board, pin_net_no);

    if pin_connected_set
        .values()
        .any(|item| item.first_layer(board) != pin_layer || item.last_layer(board) != pin_layer)
    {
        return already_connected();
    }

    let unconnected = unconnected_set(board, pin, pin_net_no);

    if unconnected.is_empty() {
        return AutorouteAttemptResult::with_details(
            AutorouteAttemptState::NoUnconnectedNets,
            format!("The pin '{}' is already connected.", pin.id),
        );
    }

    let center = pin_float_center(board, pin);
    let mut sorted: Vec<Arc<Item>> = unconnected.values().cloned().collect();
    sorted.sort_by(|a, b| {
        box_center_distance_sq(board, a, &center)
            .total_cmp(&box_center_distance_sq(board, b, &center))
    });

    let pin_net = board.rules.nets.get(pin_net_no);
    let plane_net = pin_net.is_some_and(|net| net.contains_plane());

    if plane_net {
        sorted.sort_by_key(|item| !is_plane_on_power_layer(board, item));
    }

    let routed_first = pin_net.is_some_and(|net| net.is_routed_first(&board.rules));
    let fanout_via_costs = if plane_net {
        settings.plane_via_costs
    } else if routed_first {
        settings.priority_via_costs()
    } else {
        settings.via_costs
    };
    let net_class = pin_net.map(|net| board.rules.net_classes.get(net.net_class()));
    let net_rule = net_class.and_then(|class| class.via_rule());
    let net_via_clearance =
        net_class.map(|class| class.default_item_clearance_classes.get(ItemClass::Via));
    let mut ctrl = AutorouteControl::with_costs(
        board,
        pin_net_no,
        settings.clone(),
        fanout_via_costs,
        settings.trace_costs(),
    );
    ctrl.is_fanout = true;
    let fallback = match net_rule {
        Some(rule) if settings.fanout_fallback_to_board_vias => {
            fanout_fallback_via_rule(board, rule, net_via_clearance)
        }
        _ => None,
    };

    if let Some(fallback) = &fallback {
        ctrl.via_rule = fallback.rule;
        ctrl.rebuild_via_info(board, fanout_via_costs, pin_net_no);
    }

    ctrl.fanout_start_pin_name = Some(pin.id.to_string());
    ctrl.fanout_start_pin_center = pin_center(board, pin).map(Point::Int);
    ctrl.fanout_start_pin_layer = pin_layer;
    ctrl.remove_unconnected_vias = false;

    if ripup_costs >= 0 {
        ctrl.ripup_allowed = true;
        ctrl.ripup_costs = ripup_costs;
    }

    let mut ripped = ItemSet::new();

    if plane_net && settings.plane_as_priority {
        let planes: ItemSet = unconnected
            .iter()
            .filter(|(_, item)| is_plane_on_power_layer(board, item))
            .map(|(key, item)| (*key, Arc::clone(item)))
            .collect();

        if !planes.is_empty() {
            let engine =
                database.init_autoroute(board, pin_net_no, ctrl.trace_clearance_class_index, false);
            board.plane_escape_obstacles =
                plane_escape_obstacles(board, pin, pin_net_no, &pin_connected_set, &planes);
            let result = AutorouteEngine::autoroute_connection(
                &engine,
                board,
                ConnectionRequest {
                    start_set: &pin_connected_set,
                    dest_set: &planes,
                    ctrl: &ctrl,
                    budget: time_limit,
                },
                &mut ripped,
                None,
            );
            board.plane_escape_obstacles.clear();
            database.finish_autoroute(board);

            if matches!(
                result.state,
                AutorouteAttemptState::Routed | AutorouteAttemptState::AlreadyConnected
            ) {
                release_fallback_via_rule(board, fallback);

                if result.state == AutorouteAttemptState::Routed {
                    pull_tight_net(board, settings, &ctrl, pin_net_no);
                }

                return result;
            }
        }
    }

    let engine =
        database.init_autoroute(board, pin_net_no, ctrl.trace_clearance_class_index, false);
    let mut route = |board: &mut BasicBoard, ctrl: &AutorouteControl, dest: &ItemSet| {
        AutorouteEngine::autoroute_connection(
            &engine,
            board,
            ConnectionRequest {
                start_set: &pin_connected_set,
                dest_set: dest,
                ctrl,
                budget: time_limit,
            },
            &mut ripped,
            None,
        )
    };

    let mut result = if sorted.len() <= 4 {
        let closest: ItemSet = [(sorted[0].key(), Arc::clone(&sorted[0]))]
            .into_iter()
            .collect();
        let mut result = route(board, &ctrl, &closest);

        if result.state != AutorouteAttemptState::Routed
            && result.state != AutorouteAttemptState::AlreadyConnected
            && sorted.len() > 1
        {
            result = route(board, &ctrl, &unconnected);
        }

        result
    } else {
        route(board, &ctrl, &unconnected)
    };

    if result.state == AutorouteAttemptState::Failed && settings.fanout_retry_without_escape_window
    {
        ctrl.ignore_escape_window = true;
        result = route(board, &ctrl, &unconnected);
    }

    release_fallback_via_rule(board, fallback);

    if result.state == AutorouteAttemptState::Routed {
        pull_tight_net(board, settings, &ctrl, pin_net_no);
    }

    result
}

fn pull_tight_net(
    board: &mut BasicBoard,
    settings: &RouterSettings,
    ctrl: &AutorouteControl,
    net_number: i32,
) {
    board.opt_changed_area(OptChangedAreaRequest {
        only_net_no_arr: &[net_number],
        clip_shape: None,
        accuracy: settings.trace_pull_tight_accuracy,
        trace_costs: Some(&ctrl.trace_costs),
        stoppable: None,
        time_limit: 0,
        keep_point: None,
        keep_point_layer: 0,
    });
}
