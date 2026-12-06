// ported from: io/specctra/parser/DsnFile.java

use crate::DsnError;
use crate::keyword::Keyword;
use crate::lexer::{Lexer, Token};
use crate::scope_keyword::skip_scope;
use std::sync::Arc;

use oxitrace_board::facade::{BasicBoard, ObstacleKind};
use oxitrace_board::items::{Item, ItemKind, ObstacleArea};
use oxitrace_board::structure::FixedState;
use oxitrace_geometry::{Area, IntBox, Point, TileShape};

pub const CLASS_CLEARANCE_SEPARATOR: char = '-';

pub fn read_on_off_scope(lexer: &mut Lexer) -> Result<bool, DsnError> {
    let result = lexer.next_token()?.is(Keyword::On);
    skip_scope(lexer);

    Ok(result)
}

pub fn read_integer_scope(lexer: &mut Lexer) -> Result<i32, DsnError> {
    let Token::Int(value) = lexer.next_token()? else {
        return Ok(0);
    };

    if !lexer.next_token()?.is(Keyword::ClosedBracket) {
        return Ok(0);
    }

    Ok(value)
}

pub fn read_float_scope(lexer: &mut Lexer) -> Result<f64, DsnError> {
    let Some(value) = lexer.next_token()?.number() else {
        return Ok(0.0);
    };

    if !lexer.next_token()?.is(Keyword::ClosedBracket) {
        return Ok(0.0);
    }

    Ok(value)
}

pub fn read_string_scope(lexer: &mut Lexer) -> Result<String, DsnError> {
    let result = lexer.next_string_ignoring_newline();
    let mut next_token = lexer.next_token()?;

    while next_token != Token::Eof && !next_token.is(Keyword::ClosedBracket) {
        next_token = lexer.next_token()?;
    }

    Ok(result)
}

pub fn read_string_list_scope(lexer: &mut Lexer) -> Result<Option<Vec<String>>, DsnError> {
    let result = lexer.next_string_list();

    if !lexer.next_closing_bracket()? {
        return Ok(None);
    }

    Ok(Some(result))
}

pub(crate) fn strip_dot_digits(name: &str) -> String {
    let mut result = String::with_capacity(name.len());
    let mut chars = name.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '.' && chars.peek().is_some_and(char::is_ascii_digit) {
            while chars.peek().is_some_and(char::is_ascii_digit) {
                chars.next();
            }
        } else {
            result.push(c);
        }
    }

    result
}

fn exact_obstacle_area(item: &Item) -> Option<&ObstacleArea> {
    match &item.kind {
        ItemKind::ObstacleArea(area) => Some(area),
        _ => None,
    }
}

fn box_contains_box(outer: &IntBox, inner: &IntBox) -> bool {
    outer.ll.x <= inner.ll.x
        && outer.ll.y <= inner.ll.y
        && outer.ur.x >= inner.ur.x
        && outer.ur.y >= inner.ur.y
}

fn is_inside_through_hole_pad(
    item: &Item,
    keepout: &ObstacleArea,
    board: &BasicBoard,
    pins: &[Arc<Item>],
) -> bool {
    let layer = keepout.layer;
    let Some(area) = keepout.area(item, board) else {
        return false;
    };
    let corners = area.corner_approx_arr();

    if corners.is_empty() {
        return false;
    }

    let keepout_box = item.bounding_box(board);

    for pin_item in pins {
        let ItemKind::Pin(pin) = &pin_item.kind else {
            continue;
        };
        let first = pin_item.first_layer(board);
        let last = pin_item.last_layer(board);

        if first == last || layer < first || layer > last {
            continue;
        }

        let Some(Some(pad_shape)) = pin.shapes(pin_item, board).get((layer - first) as usize)
        else {
            continue;
        };

        if !box_contains_box(&pad_shape.bounding_box(), &keepout_box) {
            continue;
        }

        if corners.iter().all(|c| pad_shape.contains_float(*c)) {
            return true;
        }
    }

    false
}

pub(crate) fn convert_plated_slot_keepouts(board: &mut BasicBoard) -> usize {
    let pins = board.pins();
    let slot_keepouts: Vec<i32> = board
        .items()
        .filter(|item| {
            item.component_id <= 0
                && exact_obstacle_area(item)
                    .is_some_and(|k| is_inside_through_hole_pad(item, k, board, &pins))
        })
        .map(|item| item.id)
        .collect();

    for &id in &slot_keepouts {
        let item = Arc::clone(board.item(id).expect("keepout"));
        let keepout = exact_obstacle_area(&item).expect("keepout");
        let area = keepout.area(&item, board).cloned();
        let layer = keepout.layer;
        board.set_fixed_state(id, FixedState::Unfixed);
        board.remove_item(id);
        board.insert_simple_obstacle(
            ObstacleKind::Via,
            area,
            layer,
            item.clearance_class,
            item.fixed_state,
        );
    }

    slot_keepouts.len()
}

fn has_ignored_nets(item: &Item, board: &BasicBoard) -> bool {
    item.net_numbers.iter().any(|&n| {
        board.rules.nets.get(n).is_some_and(|net| {
            net.is_ignored_by_autorouter()
                || board
                    .rules
                    .net_classes
                    .get(net.net_class())
                    .is_ignored_by_autorouter
        })
    })
}

fn encloses_routable_smd_pin_center(
    item: &Item,
    keepout: &ObstacleArea,
    board: &BasicBoard,
    pins: &[Arc<Item>],
) -> bool {
    let layer = keepout.layer;
    let keepout_box = TileShape::Box(item.bounding_box(board));
    let Some(area) = keepout.area(item, board) else {
        return false;
    };

    pins.iter().any(|pin_item| {
        let ItemKind::Pin(pin) = &pin_item.kind else {
            return false;
        };

        if pin_item.first_layer(board) != layer
            || pin_item.last_layer(board) != layer
            || pin_item.net_count() == 0
            || has_ignored_nets(pin_item, board)
        {
            return false;
        }

        pin.center(pin_item, board).is_some_and(|center| {
            let center = Point::Int(center);

            keepout_box.contains(&center) && area.contains(&center)
        })
    })
}

pub(crate) fn remove_pin_enclosing_keepouts(board: &mut BasicBoard) -> usize {
    let pins = board.pins();
    let keepouts: Vec<i32> = board
        .items()
        .filter(|item| {
            item.component_id <= 0
                && exact_obstacle_area(item).is_some_and(|k| {
                    k.name.as_deref().is_none_or(str::is_empty)
                        && encloses_routable_smd_pin_center(item, k, board, &pins)
                })
        })
        .map(|item| item.id)
        .collect();

    for &id in &keepouts {
        board.set_fixed_state(id, FixedState::Unfixed);
        board.remove_item(id);
    }

    keepouts.len()
}

fn convex_area(pieces: Option<Vec<TileShape>>) -> f64 {
    pieces.map_or(0.0, |p| p.iter().map(TileShape::area).sum())
}

type ConductionAreaInfo = (i32, i32, Vec<i32>, FixedState, Option<Vec<TileShape>>);

pub(crate) fn adjust_plane_autoroute_settings(board: &mut BasicBoard) -> bool {
    let layers = &board.layer_structure.layers;

    if layers.is_empty() || layers.iter().any(|l| !l.is_signal) {
        return false;
    }

    let mut board_area = 0.0;

    if let Some(outline) = board.outline().and_then(|o| o.board_outline()) {
        for shape in &outline.shapes {
            board_area += convex_area(shape.split_to_convex());
        }
    }

    if board_area <= 0.0 {
        return false;
    }

    let mut nothing_changed = true;
    let layer_count = layers.len() as i32;
    let areas: Vec<ConductionAreaInfo> = board
        .items()
        .filter_map(|item| match &item.kind {
            ItemKind::ConductionArea(c) => Some((
                item.id,
                item.first_layer(board),
                item.net_numbers.clone(),
                item.fixed_state,
                c.area.area(item, board).and_then(Area::split_to_convex),
            )),
            _ => None,
        })
        .collect();

    for (id, layer, net_numbers, fixed_state, pieces) in areas {
        if layer < 0
            || layer >= layer_count
            || !board.layer_structure.layers[layer as usize].is_signal
        {
            continue;
        }

        let Some(pieces) = pieces else {
            continue;
        };

        if convex_area(Some(pieces)) < 0.3 * board_area {
            continue;
        }

        for n in net_numbers {
            if let Some(net) = board.rules.nets.get_mut(n) {
                net.set_contains_plane(true);
                nothing_changed = false;
            }
        }

        if fixed_state < FixedState::UserFixed {
            board.set_fixed_state(id, FixedState::UserFixed);
        }
    }

    !nothing_changed
}
