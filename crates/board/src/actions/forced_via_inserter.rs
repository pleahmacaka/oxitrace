// ported from: board/actions/ForcedViaInserter.java

use oxitrace_geometry::{
    Circle, FloatPoint, IntPoint, Point, PolylineShapeOps, SQRT2, Shape, TileShape,
};

use crate::actions::forced_pad_router::{self, CheckDrillResult, PadOptions};
use crate::facade::BasicBoard;
use crate::library::Padstack;
use crate::optimize::trace_shover::{ShoveDepths, ShoveTarget};
use crate::rules::{ViaInfo, hole_spacing};
use crate::structure::{AngleRestriction, FixedState, ShapeEntrySide};

#[derive(Clone, Copy, Debug)]
pub struct ViaLayerCheck<'a> {
    pub via_radius: f64,
    pub clearance_class: i32,
    pub attach_smd_allowed: bool,
    pub room_shape: &'a TileShape,
    pub location: &'a Point,
    pub trace_half_width: i32,
    pub trace_clearance_class: i32,
    pub circular_copper: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct ViaRequest<'a> {
    pub via_info: &'a ViaInfo,
    pub location: &'a Point,
    pub net_numbers: &'a [i32],
    pub trace_pen_half_width_arr: Option<&'a [i32]>,
    pub trace_clearance_class: i32,
    pub attach_smd_allowed: Option<bool>,
}

fn is_ninety_degree(board: &BasicBoard) -> bool {
    board.rules.trace_angle_restriction() == AngleRestriction::NinetyDegree
}

fn tile_of_box_or_octagon(board: &BasicBoard, shape: &Shape) -> TileShape {
    if is_ninety_degree(board) {
        TileShape::Box(shape.bounding_box())
    } else {
        shape
            .bounding_octagon()
            .map_or(TileShape::Box(shape.bounding_box()), TileShape::Octagon)
    }
}

fn compensate_pad_shape(
    board: &BasicBoard,
    shape: TileShape,
    clearance_class: i32,
    layer: i32,
) -> TileShape {
    let compensation = board
        .search_tree_manager
        .default_tree()
        .clearance_compensation_value(board, clearance_class, layer);

    if compensation == 0 {
        return shape;
    }

    match shape {
        TileShape::Box(b) => TileShape::Box(b.offset(f64::from(compensation))),
        other => other.enlarge(f64::from(compensation)),
    }
}

fn hole_check_shape(board: &BasicBoard, padstack: &Padstack, location: &Point) -> Option<Shape> {
    let hole_clearance = board.rules.hole_clearance();
    let Point::Int(center) = location else {
        return None;
    };

    if hole_clearance <= 0 {
        return None;
    }

    let drill_radius = padstack.drill_radius();

    if drill_radius <= 0.0 {
        return None;
    }

    Some(Shape::Circle(Circle::new(
        *center,
        (drill_radius + f64::from(hole_clearance) + 10.0).ceil() as i32,
    )))
}

fn calculate_from_side(
    via_location: FloatPoint,
    via_shape: &TileShape,
    room_shape: &TileShape,
    dist: f64,
    is_90_degree: bool,
) -> Option<ShapeEntrySide> {
    let via_box = via_shape.bounding_box();

    for i in 0..4 {
        let (check_point, border_x, border_y) = match i {
            0 => (
                FloatPoint::new(via_location.x, via_location.y - dist),
                via_location.x,
                f64::from(via_box.ll.y),
            ),
            1 => (
                FloatPoint::new(via_location.x + dist, via_location.y),
                f64::from(via_box.ur.x),
                via_location.y,
            ),
            2 => (
                FloatPoint::new(via_location.x, via_location.y + dist),
                via_location.x,
                f64::from(via_box.ur.y),
            ),
            _ => (
                FloatPoint::new(via_location.x - dist, via_location.y),
                f64::from(via_box.ll.x),
                via_location.y,
            ),
        };

        if room_shape.contains_float_tolerance(check_point, 0.0) {
            let from_side_index = if is_90_degree { i } else { 2 * i };

            return Some(ShapeEntrySide::new(
                from_side_index,
                FloatPoint::new(border_x, border_y),
            ));
        }
    }

    if is_90_degree {
        return None;
    }

    let dist = dist / SQRT2;
    let border_dist = via_box.max_width() / (2.0 * SQRT2);

    for i in 0..4 {
        let (dx, dy) = match i {
            0 => (1.0, -1.0),
            1 => (1.0, 1.0),
            2 => (-1.0, 1.0),
            _ => (-1.0, -1.0),
        };
        let check_point = FloatPoint::new(via_location.x + dx * dist, via_location.y + dy * dist);

        if room_shape.contains_float_tolerance(check_point, 0.0) {
            return Some(ShapeEntrySide::new(
                2 * i + 1,
                FloatPoint::new(
                    via_location.x + dx * border_dist,
                    via_location.y + dy * border_dist,
                ),
            ));
        }
    }

    None
}

pub fn check_layer(
    board: &mut BasicBoard,
    check: ViaLayerCheck,
    layer: i32,
    net_numbers: &[i32],
    depths: ShoveDepths,
) -> CheckDrillResult {
    if check.via_radius <= 0.0 {
        return CheckDrillResult::Drillable;
    }

    let Point::Int(int_location) = check.location else {
        return CheckDrillResult::NotDrillable;
    };

    let via_shape = Shape::Circle(Circle::new(*int_location, check.via_radius.ceil() as i32));
    let check_radius = check.via_radius
        + 0.5
            * f64::from(board.clearance_value(check.clearance_class, check.clearance_class, layer))
        + f64::from(board.min_trace_half_width());
    let is_90_degree = is_ninety_degree(board);
    let tile_shape = compensate_pad_shape(
        board,
        tile_of_box_or_octagon(board, &via_shape),
        check.clearance_class,
        layer,
    );

    let Some(from_side) = calculate_from_side(
        check.location.to_float(),
        &tile_shape,
        &TileShape::Simplex(check.room_shape.to_simplex()),
        check_radius,
        is_90_degree,
    ) else {
        return CheckDrillResult::NotDrillable;
    };

    let via_result = forced_pad_router::check_forced_pad(
        board,
        &tile_shape,
        Some(from_side),
        ShoveTarget {
            layer,
            net_numbers,
            clearance_class: check.clearance_class,
        },
        PadOptions {
            copper_sharing_allowed: check.attach_smd_allowed,
            exact_pad_shape: check.circular_copper.then_some(&via_shape),
            ..PadOptions::default()
        },
        depths,
        None,
    );

    if via_result == CheckDrillResult::NotDrillable || check.trace_half_width <= 0 {
        return via_result;
    }

    let start_trace_circle = Shape::Circle(Circle::new(*int_location, check.trace_half_width));
    let start_trace_shape = compensate_pad_shape(
        board,
        tile_of_box_or_octagon(board, &start_trace_circle),
        check.trace_clearance_class,
        layer,
    );
    let trace_result = forced_pad_router::check_forced_pad(
        board,
        &start_trace_shape,
        Some(from_side),
        ShoveTarget {
            layer,
            net_numbers,
            clearance_class: check.trace_clearance_class,
        },
        PadOptions {
            copper_sharing_allowed: true,
            exact_pad_shape: Some(&start_trace_circle),
            ..PadOptions::default()
        },
        depths,
        None,
    );

    if trace_result == CheckDrillResult::NotDrillable {
        return trace_result;
    }

    if via_result == CheckDrillResult::DrillableWithAttachSmd
        || trace_result == CheckDrillResult::DrillableWithAttachSmd
    {
        return CheckDrillResult::DrillableWithAttachSmd;
    }

    CheckDrillResult::Drillable
}

struct LayerPad {
    tile_shape: TileShape,
    pad_shape: Shape,
    clearance_class: i32,
    hole_layer: bool,
}

fn layer_pad(
    board: &BasicBoard,
    padstack: &Padstack,
    via_info: &ViaInfo,
    location: &Point,
    hole_shape: Option<&Shape>,
    layer: i32,
) -> Option<LayerPad> {
    let translate_vector = location.difference_by(&Point::Int(IntPoint::new(0, 0)));
    let (pad_shape, clearance_class, hole_layer) = match padstack.shape(layer) {
        Some(shape) => (
            shape
                .shape()
                .translate_by(&translate_vector)
                .unwrap_or_else(|_| shape.shape()),
            via_info.clearance_class_index(),
            false,
        ),
        None => (hole_shape?.clone(), 0, true),
    };
    let tile_shape = compensate_pad_shape(
        board,
        tile_of_box_or_octagon(board, &pad_shape),
        clearance_class,
        layer,
    );

    Some(LayerPad {
        tile_shape,
        pad_shape,
        clearance_class,
        hole_layer,
    })
}

fn start_trace_circle(request: &ViaRequest, layer: i32) -> Option<Shape> {
    let half_width = *request.trace_pen_half_width_arr?.get(layer as usize)?;
    let Point::Int(point) = request.location else {
        return None;
    };

    (half_width > 0).then(|| Shape::Circle(Circle::new(*point, half_width)))
}

fn via_padstack(board: &BasicBoard, via_info: &ViaInfo) -> Option<Padstack> {
    board
        .library
        .padstacks
        .as_ref()
        .and_then(|p| p.get(via_info.padstack()))
        .cloned()
}

pub fn check(board: &mut BasicBoard, request: ViaRequest, depths: ShoveDepths) -> bool {
    let attach = request
        .attach_smd_allowed
        .unwrap_or_else(|| request.via_info.attach_smd_allowed());
    let calc_from_side_offset = board.min_trace_half_width();
    let Some(via_padstack) = via_padstack(board, request.via_info) else {
        return false;
    };

    if !hole_spacing::clear(board, &via_padstack, request.location, None, None) {
        return false;
    }

    let hole_shape = hole_check_shape(board, &via_padstack, request.location);

    for i in via_padstack.from_layer()..=via_padstack.to_layer() {
        let Some(pad) = layer_pad(
            board,
            &via_padstack,
            request.via_info,
            request.location,
            hole_shape.as_ref(),
            i,
        ) else {
            continue;
        };
        let from_side = forced_pad_router::calc_from_side(
            board,
            &pad.tile_shape,
            request.location,
            i,
            calc_from_side_offset,
            pad.clearance_class,
        );
        let target = |clearance_class| ShoveTarget {
            layer: i,
            net_numbers: request.net_numbers,
            clearance_class,
        };

        if forced_pad_router::check_forced_pad(
            board,
            &pad.tile_shape,
            Some(from_side),
            target(pad.clearance_class),
            PadOptions {
                copper_sharing_allowed: attach,
                hole_only: pad.hole_layer,
                exact_pad_shape: Some(&pad.pad_shape),
                ..PadOptions::default()
            },
            depths,
            None,
        ) == CheckDrillResult::NotDrillable
        {
            board.set_shove_failing_layer(i);
            return false;
        }

        if pad.clearance_class != 0
            && let Some(hole) = hole_shape.as_ref()
        {
            let hole_tile = tile_of_box_or_octagon(board, hole);

            if forced_pad_router::check_forced_pad(
                board,
                &hole_tile,
                Some(from_side),
                target(0),
                PadOptions {
                    copper_sharing_allowed: attach,
                    hole_only: true,
                    exact_pad_shape: Some(hole),
                    ..PadOptions::default()
                },
                depths,
                None,
            ) == CheckDrillResult::NotDrillable
            {
                board.set_shove_failing_layer(i);
                return false;
            }
        }

        if let Some(circle) = start_trace_circle(&request, i) {
            let start_trace_shape = compensate_pad_shape(
                board,
                tile_of_box_or_octagon(board, &circle),
                request.trace_clearance_class,
                i,
            );

            if forced_pad_router::check_forced_pad(
                board,
                &start_trace_shape,
                Some(from_side),
                target(request.trace_clearance_class),
                PadOptions {
                    copper_sharing_allowed: true,
                    exact_pad_shape: Some(&circle),
                    ..PadOptions::default()
                },
                depths,
                None,
            ) == CheckDrillResult::NotDrillable
            {
                board.set_shove_failing_layer(i);
                return false;
            }
        }
    }

    true
}

pub fn insert(board: &mut BasicBoard, request: ViaRequest, depths: ShoveDepths) -> bool {
    let attach = request
        .attach_smd_allowed
        .unwrap_or_else(|| request.via_info.attach_smd_allowed());
    let calc_from_side_offset = board.min_trace_half_width();
    let Some(via_padstack) = via_padstack(board, request.via_info) else {
        return false;
    };

    if !hole_spacing::clear(board, &via_padstack, request.location, None, None) {
        return false;
    }

    let hole_shape = hole_check_shape(board, &via_padstack, request.location);

    for i in via_padstack.from_layer()..=via_padstack.to_layer() {
        let Some(pad) = layer_pad(
            board,
            &via_padstack,
            request.via_info,
            request.location,
            hole_shape.as_ref(),
            i,
        ) else {
            continue;
        };
        let circle = start_trace_circle(&request, i);
        let from_side = forced_pad_router::calc_from_side(
            board,
            &pad.tile_shape,
            request.location,
            i,
            calc_from_side_offset,
            pad.clearance_class,
        );
        let target = |clearance_class| ShoveTarget {
            layer: i,
            net_numbers: request.net_numbers,
            clearance_class,
        };

        if !forced_pad_router::forced_pad(
            board,
            &pad.tile_shape,
            Some(from_side),
            target(pad.clearance_class),
            PadOptions {
                copper_sharing_allowed: attach,
                hole_only: pad.hole_layer,
                exact_pad_shape: Some(&pad.pad_shape),
                ..PadOptions::default()
            },
            depths,
        ) {
            board.set_shove_failing_layer(i);
            return false;
        }

        if pad.clearance_class != 0
            && let Some(hole) = hole_shape.as_ref()
        {
            let hole_tile = tile_of_box_or_octagon(board, hole);

            if !forced_pad_router::forced_pad(
                board,
                &hole_tile,
                Some(from_side),
                target(0),
                PadOptions {
                    copper_sharing_allowed: attach,
                    hole_only: true,
                    exact_pad_shape: Some(hole),
                    ..PadOptions::default()
                },
                depths,
            ) {
                board.set_shove_failing_layer(i);
                return false;
            }
        }

        if let Some(circle) = circle {
            let start_trace_shape = compensate_pad_shape(
                board,
                tile_of_box_or_octagon(board, &circle),
                request.trace_clearance_class,
                i,
            );

            if !forced_pad_router::forced_pad(
                board,
                &start_trace_shape,
                Some(from_side),
                target(request.trace_clearance_class),
                PadOptions {
                    copper_sharing_allowed: true,
                    exact_pad_shape: Some(&circle),
                    ..PadOptions::default()
                },
                depths,
            ) {
                board.set_shove_failing_layer(i);
                return false;
            }
        }
    }

    let Point::Int(center) = request.location else {
        return false;
    };

    board.insert_via(
        request.via_info.padstack(),
        *center,
        request.net_numbers,
        request.via_info.clearance_class_index().max(0) as usize,
        FixedState::Unfixed,
        attach,
    );

    true
}

fn pins_overlapping_circle(
    board: &BasicBoard,
    circle: &Circle,
    layer: i32,
) -> Vec<std::sync::Arc<crate::items::Item>> {
    let query = TileShape::Octagon(circle.bounding_octagon());

    board
        .overlapping_objects(&query, layer)
        .into_values()
        .filter(|i| i.is_pin())
        .collect()
}

pub fn hole_in_smd_pad(
    board: &BasicBoard,
    via_padstack: &Padstack,
    location: &Point,
    net_numbers: &[i32],
) -> bool {
    let drill_radius = via_padstack.drill_radius();
    let Point::Int(center) = location else {
        return false;
    };

    if drill_radius <= 0.0 {
        return false;
    }

    let hole = Circle::new(*center, drill_radius.ceil() as i32);

    for layer in via_padstack.from_layer()..=via_padstack.to_layer() {
        for pin in pins_overlapping_circle(board, &hole, layer) {
            if crate::items::Pin::drill_allowed(&pin, board)
                && !pin_via_may_attach(&pin)
                && pin.shares_net_no(net_numbers)
                && pin
                    .drill_shape_on_layer(board, layer)
                    .is_some_and(|pad| pad.intersects_circle(&hole))
            {
                return true;
            }
        }
    }

    false
}

fn pin_via_may_attach(pin: &crate::items::Item) -> bool {
    match &pin.kind {
        crate::items::ItemKind::Pin(p) => p.via_may_attach(),
        _ => false,
    }
}

pub fn crowds_own_pad(
    board: &BasicBoard,
    via_padstack: &Padstack,
    via_clearance_class: i32,
    location: &Point,
    net_number: i32,
) -> bool {
    let Point::Int(center) = location else {
        return false;
    };

    for layer in via_padstack.from_layer()..=via_padstack.to_layer() {
        let Some(via_shape) = via_padstack.shape(layer) else {
            continue;
        };
        let radius = (0.5 * via_shape.max_width()).ceil() as i32;
        let reach = board
            .rules
            .clearance_matrix
            .max_value(via_clearance_class, layer);

        if reach <= 0 {
            continue;
        }

        for pin in pins_overlapping_circle(board, &Circle::new(*center, radius + reach), layer) {
            if !pin.contains_net(net_number) || pin_via_may_attach(&pin) {
                continue;
            }

            let Some(pad) = pin.drill_shape_on_layer(board, layer) else {
                continue;
            };
            let clearance = board.rules.clearance_matrix.value(
                pin.clearance_class as i32,
                via_clearance_class,
                layer,
                false,
            );

            if clearance > 0 && pad.intersects_circle(&Circle::new(*center, radius + clearance)) {
                return true;
            }
        }
    }

    false
}
