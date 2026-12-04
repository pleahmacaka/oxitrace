// ported from: autoroute/pipeline/AutorouteAirlineCalculator.java

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::ItemSet;
use oxitrace_geometry::{FloatLine, FloatPoint};

fn drill_centers(board: &BasicBoard, items: &ItemSet) -> Vec<FloatPoint> {
    items
        .values()
        .filter(|item| item.is_drill_item())
        .filter_map(|item| item.drill_center_point(board))
        .map(|center| center.to_float())
        .collect()
}

pub fn calculate_airline(
    board: &BasicBoard,
    from_items: &ItemSet,
    to_items: &ItemSet,
) -> Option<FloatLine> {
    let to_corners = drill_centers(board, to_items);
    let mut result = None;
    let mut min_distance = f64::MAX;

    for from_corner in drill_centers(board, from_items) {
        for &to_corner in &to_corners {
            let distance = from_corner.distance_square(to_corner);

            if distance < min_distance {
                min_distance = distance;
                result = Some(FloatLine {
                    a: from_corner,
                    b: to_corner,
                });
            }
        }
    }

    result
}
