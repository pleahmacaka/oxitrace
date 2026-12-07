use oxitrace_board::command::Command;
use oxitrace_board::drc::board_unit_to_um;
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::ItemSet;
use oxitrace_protocol::UnroutedSummary;
use oxitrace_router::autoroute_attempt_result::{AutorouteAttemptResult, AutorouteAttemptState};
use oxitrace_router::net_incompletes::{AirLine, all_airlines};
use oxitrace_router::pipeline::design_blocks::blocked_airline_count;
use oxitrace_router::pipeline::{ConnectionAttempt, ConnectionRouter};
use oxitrace_router::settings::RouterSettings;

pub fn net_name(board: &BasicBoard, net: i32) -> String {
    board
        .rules
        .nets
        .get(net)
        .map_or_else(|| net.to_string(), |n| n.name.clone())
}

pub fn unrouted_connections(
    board: &BasicBoard,
    settings: &RouterSettings,
    limit: usize,
    diagnose: bool,
) -> (usize, Vec<UnroutedSummary>) {
    let airlines = all_airlines(board);
    let mm = board_unit_to_um(board) / 1000.0;
    let connections = airlines
        .iter()
        .take(limit)
        .map(|a| UnroutedSummary {
            net: net_name(board, a.net),
            from_item: a.from_item.id,
            from: [a.from_corner.x, a.from_corner.y],
            to_item: a.to_item.id,
            to: [a.to_corner.x, a.to_corner.y],
            distance_mm: a.from_corner.distance(a.to_corner) * mm,
            reason: diagnose.then(|| reason(board, settings, a)),
        })
        .collect();

    (airlines.len(), connections)
}

fn reason(board: &BasicBoard, settings: &RouterSettings, airline: &AirLine) -> String {
    if blocked_airline_count(board, std::slice::from_ref(airline)) > 0 {
        return "pin_blocked: a pin of this connection has no free side".to_string();
    }

    if routed(route(&mut board.deep_copy(), settings, airline).as_ref()) {
        return "routable: the router connects it on the current board".to_string();
    }

    let mut alone = board.deep_copy();
    let others = board
        .items()
        .filter(|i| i.is_routable() && !i.contains_net(airline.net))
        .map(|i| i.id)
        .collect();

    if (Command::DeleteItems { ids: others })
        .apply(&mut alone)
        .is_err()
    {
        return "unknown".to_string();
    }

    let result = route(&mut alone, settings, airline);

    if routed(result.as_ref()) {
        return "congestion: routes only when the other nets are removed".to_string();
    }

    match result.and_then(|r| r.failure_reason) {
        Some(reason) => format!(
            "geometry: {}: {}",
            reason.failure_type.name(),
            reason.description
        ),
        None => "geometry: no path even with the other nets removed".to_string(),
    }
}

fn routed(result: Option<&AutorouteAttemptResult>) -> bool {
    matches!(
        result.map(|r| r.state),
        Some(AutorouteAttemptState::Routed | AutorouteAttemptState::AlreadyConnected)
    )
}

fn route(
    board: &mut BasicBoard,
    settings: &RouterSettings,
    airline: &AirLine,
) -> Option<AutorouteAttemptResult> {
    let item = board.item(airline.from_item.id).cloned()?;
    let mut router = ConnectionRouter::new(board, settings.clone());
    let mut ripped = ItemSet::new();
    let mut attempt = ConnectionAttempt {
        item: &item,
        net_number: airline.net,
        ripped_items: &mut ripped,
        ripup_costs: None,
        pass_no: 1,
        nets_not_to_rip: &[],
    };

    Some(router.route(board, &mut attempt))
}
