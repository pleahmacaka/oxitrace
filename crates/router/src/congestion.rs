use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use oxitrace_board::drc::board_unit_to_um;
use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_geometry::FloatPoint;

const CELL_UM: f64 = 1000.0;
pub const TRAVERSAL_WEIGHT: f64 = 0.5;
pub const RIPUP_WEIGHT: f64 = 1.0;
pub const LONE_CONGESTION_PASSES: i32 = 4;

#[derive(Clone, Debug)]
pub struct Congestion {
    cell: f64,
    counts: HashMap<(i32, i64, i64), f64>,
}

impl Congestion {
    pub fn new(board: &BasicBoard) -> Congestion {
        Congestion {
            cell: CELL_UM / board_unit_to_um(board),
            counts: HashMap::new(),
        }
    }

    pub fn at(&self, layer: i32, point: FloatPoint) -> f64 {
        self.counts
            .get(&self.key(layer, point))
            .copied()
            .unwrap_or(0.0)
    }

    pub fn record(&mut self, board: &BasicBoard, ripped: &[Arc<Item>]) {
        for item in ripped {
            let mut cells = HashSet::new();

            match &item.kind {
                ItemKind::PolylineTrace(trace) => {
                    let corners = trace.polyline.corner_approx_arr();

                    for pair in corners.windows(2) {
                        let steps = (pair[0].distance(pair[1]) / (self.cell / 2.0))
                            .ceil()
                            .max(1.0);

                        for step in 0..=steps as usize {
                            let t = step as f64 / steps;
                            let point = FloatPoint::new(
                                pair[0].x + (pair[1].x - pair[0].x) * t,
                                pair[0].y + (pair[1].y - pair[0].y) * t,
                            );
                            cells.insert(self.key(trace.layer, point));
                        }
                    }
                }
                ItemKind::Via(_) => {
                    let b = item.bounding_box(board);
                    let center = FloatPoint::new(
                        (f64::from(b.ll.x) + f64::from(b.ur.x)) / 2.0,
                        (f64::from(b.ll.y) + f64::from(b.ur.y)) / 2.0,
                    );

                    for layer in item.first_layer(board)..=item.last_layer(board) {
                        cells.insert(self.key(layer, center));
                    }
                }
                _ => {}
            }

            for cell in cells {
                *self.counts.entry(cell).or_default() += 1.0;
            }
        }
    }

    fn key(&self, layer: i32, point: FloatPoint) -> (i32, i64, i64) {
        (
            layer,
            (point.x / self.cell).floor() as i64,
            (point.y / self.cell).floor() as i64,
        )
    }
}
