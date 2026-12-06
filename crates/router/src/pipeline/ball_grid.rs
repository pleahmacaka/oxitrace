// ported from: autoroute/pipeline/BallFields.java, autoroute/pipeline/BallEscapeOrder.java, autoroute/pipeline/TwoLayerBga.java

use std::collections::HashMap;
use std::sync::Arc;

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_board::library::convex_shape::ConvexShape;
use oxitrace_geometry::FloatPoint;

use super::batch_fanout::pin_center;
use crate::settings::RouterSettings;

pub const MIN_BALLS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Field {
    pub layer: i32,
    pub x0: f64,
    pub y0: f64,
    pub x1: f64,
    pub y1: f64,
}

fn centre(board: &BasicBoard, pin: &Item) -> FloatPoint {
    pin_center(board, pin).map_or(FloatPoint::new(0.0, 0.0), |c| c.to_float())
}

pub fn component_pins(board: &BasicBoard, component_id: i32) -> Vec<Arc<Item>> {
    board
        .items()
        .filter(|item| item.is_pin() && item.component_id == component_id)
        .cloned()
        .collect()
}

fn min_pitch(centres: &[FloatPoint]) -> f64 {
    let mut pitch = f64::MAX;

    for (i, a) in centres.iter().enumerate() {
        for b in &centres[i + 1..] {
            let d = a.distance(*b);

            if d > 0.0 && d < pitch {
                pitch = d;
            }
        }
    }

    pitch
}

struct Extent {
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
}

fn extent(centres: &[FloatPoint]) -> Extent {
    centres.iter().fold(
        Extent {
            min_x: f64::MAX,
            max_x: -f64::MAX,
            min_y: f64::MAX,
            max_y: -f64::MAX,
        },
        |e, c| Extent {
            min_x: e.min_x.min(c.x),
            max_x: e.max_x.max(c.x),
            min_y: e.min_y.min(c.y),
            max_y: e.max_y.max(c.y),
        },
    )
}

pub fn field_of_pins(board: &BasicBoard, pins: &[Arc<Item>]) -> Option<Field> {
    if pins.len() < MIN_BALLS {
        return None;
    }

    let layer = pins[0].first_layer(board);
    let mut centres = Vec::with_capacity(pins.len());

    for pin in pins {
        if pin.first_layer(board) != layer || pin.last_layer(board) != layer {
            return None;
        }

        centres.push(centre(board, pin));
    }

    field_of(&centres, layer)
}

pub fn field_of(centres: &[FloatPoint], layer: i32) -> Option<Field> {
    if centres.len() < MIN_BALLS {
        return None;
    }

    let pitch = min_pitch(centres);

    if pitch == f64::MAX {
        return None;
    }

    let e = extent(centres);
    let rows = distinct(centres.iter().map(|c| c.y).collect(), pitch / 4.0);
    let columns = distinct(centres.iter().map(|c| c.x).collect(), pitch / 4.0);

    if rows < 3 || columns < 3 || centres.len() * 2 < rows * columns {
        return None;
    }

    Some(Field {
        layer,
        x0: e.min_x - pitch,
        y0: e.min_y - pitch,
        x1: e.max_x + pitch,
        y1: e.max_y + pitch,
    })
}

pub fn distinct(mut values: Vec<f64>, tolerance: f64) -> usize {
    values.sort_by(f64::total_cmp);
    let mut count = 0;
    let mut last = f64::NEG_INFINITY;

    for v in values {
        if v - last > tolerance {
            count += 1;
        }

        last = v;
    }

    count
}

pub fn is_ball_grid(board: &BasicBoard, pins: &[Arc<Item>]) -> bool {
    let Some(field) = field_of_pins(board, pins) else {
        return false;
    };
    let round = pins
        .iter()
        .filter(|pin| match &pin.kind {
            ItemKind::Pin(p) => p
                .padstack(pin, board)
                .and_then(|padstack| padstack.shape(field.layer))
                .is_some_and(|shape| matches!(shape, ConvexShape::Circle(_))),
            _ => false,
        })
        .count();

    round >= MIN_BALLS && round * 4 >= pins.len() * 3
}

pub fn ball_grid_parts(board: &BasicBoard) -> Vec<String> {
    (1..=board.components.count() as i32)
        .filter(|&id| is_ball_grid(board, &component_pins(board, id)))
        .map(|id| board.components.get(id).name.clone())
        .collect()
}

pub fn apply_two_layer_bga(settings: &mut RouterSettings, board: &BasicBoard) -> bool {
    let mode = settings.fanout_two_layer_bga.as_str();

    if mode == "off"
        || !settings.fanout_enabled
        || settings.uses_direct_pin_routing()
        || board.layer_structure.signal_layer_count() != 2
        || ball_grid_parts(board).is_empty()
    {
        return false;
    }

    if mode == "no_fanout" {
        settings.fanout_enabled = false;
    } else {
        settings.fanout_strategy = "direct_first".to_string();
    }

    true
}

pub struct BallEscapeOrder {
    ring_by_pin: HashMap<i32, i32>,
    outer_first: bool,
}

impl BallEscapeOrder {
    pub fn of(board: &BasicBoard, mode: &str) -> Option<BallEscapeOrder> {
        let mode = if mode == "auto" {
            if board.layer_structure.signal_layer_count() == 2 {
                "inner_first"
            } else {
                "off"
            }
        } else {
            mode
        };

        if mode == "off" {
            return None;
        }

        let mut by_part: HashMap<i32, Vec<Arc<Item>>> = HashMap::new();

        for pin in board.pins() {
            if pin.component_id > 0 {
                by_part.entry(pin.component_id).or_default().push(pin);
            }
        }

        let mut ring_by_pin = HashMap::new();

        for pins in by_part.values() {
            if pins.len() < MIN_BALLS || !is_ball_grid(board, pins) {
                continue;
            }

            let centres: Vec<FloatPoint> = pins.iter().map(|p| centre(board, p)).collect();

            for (pin, ring) in pins.iter().zip(rings(&centres)) {
                ring_by_pin.insert(pin.id, ring);
            }
        }

        (!ring_by_pin.is_empty()).then_some(BallEscapeOrder {
            ring_by_pin,
            outer_first: mode == "outer_first",
        })
    }

    pub fn move_to_front(&self, items: &mut Vec<Arc<Item>>) -> usize {
        let mut front: Vec<(i32, usize, Arc<Item>)> = Vec::new();
        let mut rest = Vec::with_capacity(items.len());

        for (position, item) in items.drain(..).enumerate() {
            match item
                .is_pin()
                .then(|| self.ring_by_pin.get(&item.id))
                .flatten()
            {
                Some(&ring) => {
                    let key = if self.outer_first { ring } else { -ring };
                    front.push((key, position, item));
                }
                None => rest.push(item),
            }
        }

        front.sort_by_key(|(key, position, _)| (*key, *position));
        let moved = front.len();
        items.extend(front.into_iter().map(|(_, _, item)| item));
        items.extend(rest);

        moved
    }
}

pub fn rings(centres: &[FloatPoint]) -> Vec<i32> {
    let pitch = min_pitch(centres);
    let e = extent(centres);

    centres
        .iter()
        .map(|c| {
            let edge = (c.x - e.min_x)
                .min(e.max_x - c.x)
                .min((c.y - e.min_y).min(e.max_y - c.y));

            if pitch == f64::MAX {
                0
            } else {
                oxitrace_geometry::java::round(edge / pitch) as i32
            }
        })
        .collect()
}
