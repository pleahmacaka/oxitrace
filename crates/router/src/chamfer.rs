use oxitrace_board::drc::board_unit_to_um;
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_geometry::IntPoint;

use crate::tune::{replace_if_clear, rounded, step};

const CHAMFER_LENGTHS_MM: [f64; 3] = [1.0, 0.5, 0.25];

pub fn chamfer_right_angles(board: &mut BasicBoard) -> usize {
    let traces: Vec<i32> = board
        .items()
        .filter(|i| i.is_routable() && matches!(i.kind, ItemKind::PolylineTrace(_)))
        .map(|i| i.id)
        .collect();
    let mm = board_unit_to_um(board) / 1000.0;
    let mut chamfered = 0;

    for id in traces {
        let Some(mut item) = board.item(id).cloned() else {
            continue;
        };
        let mut corner = 1;

        while corner + 1 < corner_count(&item) {
            match chamfer_corner(board, &item, corner, mm) {
                Some(next) => {
                    item = next;
                    chamfered += 1;
                    corner += 2;
                }
                None => corner += 1,
            }
        }
    }

    chamfered
}

fn corner_count(item: &Item) -> usize {
    match &item.kind {
        ItemKind::PolylineTrace(t) => t.polyline.corner_count(),
        _ => 0,
    }
}

fn chamfer_corner(
    board: &mut BasicBoard,
    item: &Item,
    corner: usize,
    mm: f64,
) -> Option<std::sync::Arc<Item>> {
    let ItemKind::PolylineTrace(trace) = &item.kind else {
        return None;
    };
    let corners = trace.polyline.corner_approx_arr();
    let (before, at, after) = (corners[corner - 1], corners[corner], corners[corner + 1]);
    let (ax, ay) = step(before, at)?;
    let (bx, by) = step(at, after)?;

    if ax * bx + ay * by != 0 {
        return None;
    }

    let unit = |x: i32, y: i32| f64::from(x * x + y * y).sqrt();
    let room = (before.distance(at) / unit(ax, ay)).min(at.distance(after) / unit(bx, by)) / 2.0;
    let center = rounded(at);

    for length_mm in CHAMFER_LENGTHS_MM {
        let steps = (length_mm / mm / unit(ax, ay)).min(room).floor() as i32;

        if steps < 1 {
            continue;
        }

        let mut new_corners: Vec<IntPoint> =
            corners[..corner].iter().map(|c| rounded(*c)).collect();
        new_corners.push(IntPoint::new(center.x - ax * steps, center.y - ay * steps));
        new_corners.push(IntPoint::new(center.x + bx * steps, center.y + by * steps));
        new_corners.extend(corners[corner + 1..].iter().map(|c| rounded(*c)));

        if let Some(replaced) = replace_if_clear(board, item, &new_corners) {
            return Some(replaced);
        }
    }

    None
}
