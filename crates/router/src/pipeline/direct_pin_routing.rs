// ported from: autoroute/pipeline/DirectPinRouting.java

use std::sync::Arc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemSet};
use oxitrace_board::structure::FixedState;

use super::autoroute_connection_router::{time_budget, unconnected_set};
use super::batch_autorouter::{BatchAutorouter, has_ignored_nets};
use super::batch_fanout::{FanoutRunSummary, smd_pins};
use crate::autoroute_attempt_result::{AutorouteAttemptResult, AutorouteAttemptState};
use crate::failure_reason::{FailureReason, FailureType};
use crate::maze::{AutorouteControl, AutorouteEngine, ConnectionRequest};

fn pin_index(pin: &Item) -> usize {
    match &pin.kind {
        oxitrace_board::items::ItemKind::Pin(p) => p.pin_index,
        _ => 0,
    }
}

pub fn run(router: &mut BatchAutorouter, board: &mut BasicBoard) -> FanoutRunSummary {
    let settings = router.settings.clone();
    let mut pins: Vec<Arc<Item>> = smd_pins(board)
        .into_iter()
        .filter(|pin| pin.net_count() == 1 && !has_ignored_nets(board, pin))
        .collect();
    pins.sort_by(|a, b| {
        a.component_id
            .cmp(&b.component_id)
            .then_with(|| pin_index(a).cmp(&pin_index(b)))
    });

    let fixed: Vec<(i32, FixedState)> = board
        .items()
        .filter(|item| (item.trace().is_some() || item.is_via()) && !item.fixed_state.is_fix())
        .map(|item| (item.id, item.fixed_state))
        .collect();

    for (id, _) in &fixed {
        board.set_fixed_state(*id, FixedState::SystemFixed);
    }

    let max_items = if settings.fanout_max_items > 0 {
        settings.fanout_max_items
    } else {
        i32::MAX
    };
    let fanout_disabled = settings.fanout_max_passes <= 0;
    let mut attempts = 0;

    for pin in pins {
        if router.is_stop_requested() || attempts >= max_items || fanout_disabled {
            break;
        }

        let Some(pin) = board.item(pin.id).cloned() else {
            continue;
        };
        let net = pin.net_numbers[0];
        let layer = pin.first_layer(board);
        let source = pin.connected_set(board, net);
        let destinations = unconnected_set(board, &pin, net);

        if destinations.is_empty()
            || source.values().any(|item| item.is_conduction_area())
            || !destinations
                .values()
                .any(|item| item.first_layer(board) <= layer && item.last_layer(board) >= layer)
        {
            continue;
        }

        attempts += 1;
        let result = route_on_layer(router, board, &pin, net, layer, false);

        if result.state != AutorouteAttemptState::Routed
            && settings.neck_width_um() > 0.0
            && !router.is_stop_requested()
        {
            route_on_layer(router, board, &pin, net, layer, true);
        }
    }

    router.connection_router.database.finish_autoroute(board);
    board.changed_area = None;
    board.shove_failing_obstacle = None;
    board.shove_failing_layer = -1;

    for (id, state) in fixed {
        if board.is_on_board(id) {
            board.set_fixed_state(id, state);
        }
    }

    FanoutRunSummary {
        completed_passes: 1,
        timed_out: false,
    }
}

fn route_on_layer(
    router: &mut BatchAutorouter,
    board: &mut BasicBoard,
    pin: &Arc<Item>,
    net: i32,
    layer: i32,
    neck: bool,
) -> AutorouteAttemptResult {
    let settings = &router.settings;
    let mut control = AutorouteControl::new(board, net, settings.clone());
    control.vias_allowed = false;
    control.ripup_allowed = false;
    control.remove_unconnected_vias = false;

    for i in 0..control.layer_count {
        control.layer_active[i] = control.layer_active[i] && i as i32 == layer;
    }

    let layer_index = layer as usize;

    if !control.layer_active[layer_index] {
        return AutorouteAttemptResult::failed(
            "Pin layer is inactive.",
            FailureReason::new(
                FailureType::LayerRestrictionConflict,
                format!("Pin layer is inactive for net #{net}."),
            ),
        );
    }

    if neck && !settings.neckdown_allowed(board, net) {
        return AutorouteAttemptResult::failed(
            "Neck-down is disabled for this net class.",
            FailureReason::new(
                FailureType::TraceWidthTooWide,
                "Neck-down is disabled for this net class.",
            ),
        );
    }

    if neck {
        let neck_half_width = AutorouteControl::neck_half_width(board, settings);

        if neck_half_width >= control.trace_half_width[layer_index] {
            return AutorouteAttemptResult::failed(
                "Neck width is not narrower than the class width.",
                FailureReason::new(
                    FailureType::TraceWidthTooWide,
                    "Neck width is not narrower than the net class trace width.",
                ),
            );
        }

        let compensation = control.compensated_trace_half_width[layer_index]
            - control.trace_half_width[layer_index];
        control.trace_half_width[layer_index] = neck_half_width;
        control.compensated_trace_half_width[layer_index] = neck_half_width + compensation;
    }

    let per_pin_ms = i32::try_from(settings.fanout_max_milliseconds_per_pin).unwrap_or(i32::MAX);
    let budget = time_budget(per_pin_ms, settings.deterministic);
    let engine = router.connection_router.database.init_autoroute(
        board,
        net,
        control.trace_clearance_class_index,
        false,
    );
    let start_set = pin.connected_set(board, net);
    let dest_set = unconnected_set(board, pin, net);
    let mut ripped = ItemSet::new();

    AutorouteEngine::autoroute_connection(
        &engine,
        board,
        ConnectionRequest {
            start_set: &start_set,
            dest_set: &dest_set,
            ctrl: &control,
            budget: budget.as_ref(),
        },
        &mut ripped,
        None,
    )
}
