use oxitrace_board::command::{BoardDiff, ItemSnapshot};
use oxitrace_board::drc::all_clearance_violations;
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_board::structure::FixedState;
use oxitrace_board::zone_islands::{IslandKind, zone_island_violations};
use oxitrace_geometry::{FloatPoint, PolylineShapeOps, Shape};
use oxitrace_protocol::{
    AirlineView, BoardView, DiffView, EventKind, Geometry, ItemView, LayerShape, OverlayView,
    ViolationView, ZoneIslandSummary,
};
use oxitrace_router::net_incompletes::{all_airlines, incomplete_count};

fn round(points: &[FloatPoint]) -> Vec<[i32; 2]> {
    points
        .iter()
        .map(|p| [p.x.round() as i32, p.y.round() as i32])
        .collect()
}

pub fn item_view(board: &BasicBoard, item: &Item) -> ItemView {
    let geometry = match &item.kind {
        ItemKind::PolylineTrace(trace) => Geometry::Trace {
            layer: trace.layer,
            width: trace.half_width * 2,
            corners: round(&trace.polyline.corner_approx_arr()),
        },
        ItemKind::BoardOutline(_) | ItemKind::ComponentOutline(_) => Geometry::None,
        _ => Geometry::Shapes {
            shapes: (0..item.tile_shape_count(board))
                .filter_map(|index| {
                    let tile = item.tile_shape(board, index)?;

                    Some(LayerShape {
                        layer: item.shape_layer(board, index),
                        points: round(&Shape::Tile(tile).corner_approx_arr()),
                    })
                })
                .collect(),
        },
    };

    ItemView {
        id: item.id,
        kind: item.class_name().to_string(),
        nets: item.net_numbers.clone(),
        fixed: item.fixed_state != FixedState::Unfixed,
        component: (item.component_id > 0)
            .then(|| board.components.get(item.component_id).name.clone()),
        geometry,
    }
}

pub fn board_view(board: &BasicBoard, snapshot: &ItemSnapshot) -> BoardView {
    let outline = board.outline();
    let bounds = outline
        .map(|o| o.bounding_box(board))
        .map_or([0; 4], |b| [b.ll.x, b.ll.y, b.ur.x, b.ur.y]);

    BoardView {
        layers: board
            .layer_structure
            .layers
            .iter()
            .map(|l| l.name.clone())
            .collect(),
        bounds,
        outline: outline
            .and_then(|o| o.board_outline())
            .map(|o| {
                o.shapes
                    .iter()
                    .map(|s| round(&s.corner_approx_arr()))
                    .collect()
            })
            .unwrap_or_default(),
        items: snapshot.items().map(|i| item_view(board, i)).collect(),
        net_names: (0..=board.rules.nets.max_net_number())
            .map(|n| {
                board
                    .rules
                    .nets
                    .get(n)
                    .map(|net| net.name.clone())
                    .unwrap_or_default()
            })
            .collect(),
        overlay: overlay_view(board),
    }
}

pub fn zone_island_summaries(board: &BasicBoard) -> Vec<ZoneIslandSummary> {
    zone_island_violations(board)
        .into_iter()
        .map(|v| ZoneIslandSummary {
            area: v.area_id,
            layer: v.layer,
            net: v.net,
            kind: match v.kind {
                IslandKind::Unconnected => "isolated_island_unconnected",
                IslandKind::DeadCopper => "isolated_island_dead_copper",
            }
            .to_string(),
            items: v.items,
            location: v.location,
        })
        .collect()
}

pub fn diff_view(board: &BasicBoard, diff: &BoardDiff) -> DiffView {
    DiffView {
        added: diff.added.iter().map(|i| item_view(board, i)).collect(),
        removed: diff.removed.clone(),
        changed: diff.changed.iter().map(|i| item_view(board, i)).collect(),
        overlay: Some(overlay_view(board)),
    }
}

pub fn overlay_view(board: &BasicBoard) -> OverlayView {
    let point = |p: FloatPoint| [p.x.round() as i32, p.y.round() as i32];

    OverlayView {
        airlines: all_airlines(board)
            .into_iter()
            .map(|a| AirlineView {
                net: a.net,
                from: point(a.from_corner),
                to: point(a.to_corner),
            })
            .collect(),
        violations: all_clearance_violations(board)
            .into_iter()
            .map(|v| ViolationView {
                layer: v.layer,
                items: [v.first_item.id, v.second_item.id],
                points: round(&Shape::Tile(v.shape).corner_approx_arr()),
            })
            .collect(),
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
