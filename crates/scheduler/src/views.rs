use oxitrace_board::command::{BoardDiff, ItemSnapshot};
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_board::structure::FixedState;
use oxitrace_protocol::{BoardView, DiffView, EventKind, Geometry, ItemView};
use oxitrace_router::net_incompletes::incomplete_count;

pub fn item_view(item: &Item) -> ItemView {
    let geometry = match &item.kind {
        ItemKind::PolylineTrace(trace) => Geometry::Trace {
            layer: trace.layer,
            width: trace.half_width * 2,
            corners: trace
                .polyline
                .corner_approx_arr()
                .iter()
                .map(|p| [p.x, p.y])
                .collect(),
        },
        ItemKind::Via(via) => Geometry::Via {
            center: [via.center.x, via.center.y],
            padstack: via.padstack_id,
        },
        ItemKind::Pin(pin) => Geometry::Pin {
            component: item.component_id,
            pin: pin.pin_index,
        },
        _ => Geometry::Other,
    };

    ItemView {
        id: item.id,
        kind: item.class_name().to_string(),
        nets: item.net_numbers.clone(),
        fixed: item.fixed_state != FixedState::Unfixed,
        geometry,
    }
}

pub fn board_view(board: &BasicBoard, snapshot: &ItemSnapshot) -> BoardView {
    BoardView {
        layer_count: board.layer_count(),
        items: snapshot.items().map(|i| item_view(i)).collect(),
    }
}

pub fn diff_view(diff: &BoardDiff) -> DiffView {
    DiffView {
        added: diff.added.iter().map(|i| item_view(i)).collect(),
        removed: diff.removed.clone(),
        changed: diff.changed.iter().map(|i| item_view(i)).collect(),
    }
}

pub fn metrics(board: &BasicBoard) -> EventKind {
    let mut vias = 0;
    let mut trace_length = 0.0;

    for item in board.items() {
        match &item.kind {
            ItemKind::Via(_) => vias += 1,
            ItemKind::PolylineTrace(trace) => trace_length += trace.polyline.length_approx(),
            _ => {}
        }
    }

    EventKind::Metrics {
        unrouted: incomplete_count(board),
        vias,
        trace_length,
    }
}
