// ported from: board/optimize/TraceShover.java

use std::sync::Arc;

use oxitrace_geometry::{Direction, IntBox, LineSegment, Polyline, PolylineShapeOps, TileShape};

use crate::actions::drill_item_mover;
use crate::datastructures::TimeBudget;
use crate::facade::BasicBoard;
use crate::items::{Item, ItemKind, ItemSet, StopConnectionOption, insert_into};
use crate::optimize::shove_check_cache::{ShoveEntry, ShoveKey, ShoveQuery};
use crate::searchtree::shape_trace_entries::ShapeTraceEntries;
use crate::structure::{AngleRestriction, ShapeAndEntrySide, ShapeEntrySide};

#[derive(Clone, Copy, Debug)]
pub struct ShoveTarget<'a> {
    pub layer: i32,
    pub net_numbers: &'a [i32],
    pub clearance_class: i32,
}

#[derive(Clone, Copy, Debug)]
pub struct ShoveDepths {
    pub max_recursion_depth: i32,
    pub max_via_recursion_depth: i32,
    pub max_spring_over_recursion_depth: i32,
}

impl ShoveDepths {
    pub fn new(max_recursion_depth: i32, max_via_recursion_depth: i32) -> ShoveDepths {
        ShoveDepths {
            max_recursion_depth,
            max_via_recursion_depth,
            max_spring_over_recursion_depth: 0,
        }
    }

    pub fn with_spring_over(self, max_spring_over_recursion_depth: i32) -> ShoveDepths {
        ShoveDepths {
            max_spring_over_recursion_depth,
            ..self
        }
    }
}

#[derive(Clone, Debug)]
pub enum SpringOver {
    Unchanged,
    Changed(Polyline),
    Failed,
}

#[derive(Clone, Copy)]
struct SpringOverInput<'a> {
    half_width: i32,
    layer: i32,
    net_numbers: &'a [i32],
    clearance_class: i32,
    over_connected_pins: bool,
    contact_pins: Option<&'a ItemSet>,
}

pub(crate) fn box_contains(outer: &IntBox, inner: &IntBox) -> bool {
    inner.ll.x >= outer.ll.x
        && inner.ll.y >= outer.ll.y
        && inner.ur.x <= outer.ur.x
        && inner.ur.y <= outer.ur.y
}

pub(crate) fn compensated_half_width(board: &BasicBoard, trace_item: &Item) -> i32 {
    let trace = trace_item.trace().expect("trace item");

    trace.half_width
        + board
            .search_tree_manager
            .default_tree()
            .clearance_compensation_value(board, trace_item.clearance_class as i32, trace.layer)
}

fn obstacle_list(
    board: &BasicBoard,
    shape: &TileShape,
    layer: i32,
    clearance_class: i32,
) -> ItemSet {
    board.overlapping_items_with_clearance(shape, layer, &[], clearance_class)
}

fn substitute_target(substitute: &Item, layer: i32) -> (Vec<i32>, i32, i32) {
    (
        substitute.net_numbers.clone(),
        substitute.clearance_class as i32,
        layer,
    )
}

pub fn check_shove_trace_line(
    board: &mut BasicBoard,
    line_segment: &LineSegment,
    shove_to_the_left: bool,
    target: ShoveTarget,
    trace_half_width: i32,
    depths: ShoveDepths,
) -> f64 {
    let search_tree = board.search_tree_manager.default_tree();
    let mut trace_half_width = trace_half_width;

    if search_tree.is_clearance_compensation_used() {
        trace_half_width +=
            search_tree.clearance_compensation_value(board, target.clearance_class, target.layer);
    }

    let trace_shapes = line_segment.to_polyline().offset_shapes(trace_half_width);

    if trace_shapes.len() != 1 {
        return 0.0;
    }

    let trace_shape = trace_shapes.into_iter().next().expect("one shape");

    if trace_shape.is_empty() || !trace_shape.is_contained_in(&board.bounding_box) {
        return 0.0;
    }

    let from_side =
        ShapeEntrySide::from_line_segment(line_segment, &trace_shape, shove_to_the_left);
    let mut shape_entries = ShapeTraceEntries::new(
        trace_shape.clone(),
        target.layer,
        target.net_numbers,
        target.clearance_class,
        Some(from_side),
    );
    let obstacles: Vec<Arc<Item>> =
        obstacle_list(board, &trace_shape, target.layer, target.clearance_class)
            .into_values()
            .collect();
    let obstacles_shovable = shape_entries.store_items(board, &obstacles, false, true, false);

    if !obstacles_shovable || shape_entries.trace_tails_in_shape() {
        return 0.0;
    }

    let trace_piece_count = shape_entries.substitute_trace_count();

    if shape_entries.stack_depth() > 1 {
        return 0.0;
    }

    let start_corner_approx = line_segment.start_point_approx();
    let end_corner_approx = line_segment.end_point_approx();
    let segment_length = end_corner_approx.distance(start_corner_approx);
    let mut result = f64::from(i32::MAX);

    for current_shove_via in shape_entries.shove_via_list.clone() {
        if current_shove_via.shares_net_no(target.net_numbers) {
            continue;
        }

        let mut shove_via_ok = false;
        let via_center = current_shove_via.drill_center(board).expect("via center");

        if depths.max_via_recursion_depth > 0 {
            let new_via_center = drill_item_mover::try_shove_via_points(
                board,
                &trace_shape,
                target.layer,
                &current_shove_via,
                target.clearance_class,
                false,
            );

            let Some(first_center) = new_via_center.first() else {
                return 0.0;
            };

            let mut ignore_items = Vec::new();
            shove_via_ok = drill_item_mover::check(
                board,
                &current_shove_via,
                first_center.difference_by(via_center),
                ShoveDepths::new(
                    depths.max_recursion_depth,
                    depths.max_via_recursion_depth - 1,
                ),
                &mut ignore_items,
                None,
            );
        }

        if !shove_via_ok {
            let search_tree = board.search_tree_manager.default_tree();
            let projection = start_corner_approx
                .scalar_product(end_corner_approx, via_center.to_float())
                / segment_length;
            let via_box = current_shove_via
                .drill_tree_shape_on_layer(board, target.layer)
                .map_or(IntBox::EMPTY, |s| s.bounding_box());
            let via_radius = 0.5 * via_box.max_width();
            let mut current_ok_length = projection - via_radius - f64::from(trace_half_width);
            current_ok_length -= f64::from(search_tree.additional_clearance(
                board,
                target.clearance_class,
                current_shove_via.clearance_class as i32,
                target.layer,
            ));

            if current_ok_length <= 0.0 {
                return 0.0;
            }

            result = result.min(current_ok_length);
        }
    }

    if trace_piece_count == 0 {
        return result;
    }

    if depths.max_recursion_depth <= 0 {
        return 0.0;
    }

    let line_direction = line_segment.line().direction();

    while let Some(substitute) = shape_entries.next_substitute_trace_piece(board) {
        let substitute_trace = substitute.trace().expect("trace item");
        let (substitute_nets, substitute_class, layer) =
            substitute_target(&substitute, target.layer);

        for i in 0..substitute_trace.tile_shape_count() {
            let mut current_line_segment = LineSegment::new(&substitute_trace.polyline, i + 1);

            if shove_to_the_left {
                current_line_segment = current_line_segment.opposite();
            }

            if current_line_segment.line().direction() != line_direction {
                continue;
            }

            let shove_ok_length = check_shove_trace_line(
                board,
                &current_line_segment,
                shove_to_the_left,
                ShoveTarget {
                    layer,
                    net_numbers: &substitute_nets,
                    clearance_class: substitute_class,
                },
                substitute_trace.half_width,
                ShoveDepths::new(
                    depths.max_recursion_depth - 1,
                    depths.max_via_recursion_depth,
                ),
            );

            if shove_ok_length < f64::from(i32::MAX) {
                if shove_ok_length <= 0.0 {
                    return 0.0;
                }

                let projection = start_corner_approx
                    .scalar_product(end_corner_approx, current_line_segment.start_point_approx())
                    .min(start_corner_approx.scalar_product(
                        end_corner_approx,
                        current_line_segment.end_point_approx(),
                    ))
                    / segment_length;
                let mut current_ok_length = shove_ok_length + projection
                    - f64::from(trace_half_width)
                    - f64::from(substitute_trace.half_width);
                let search_tree = board.search_tree_manager.default_tree();

                if search_tree.is_clearance_compensation_used() {
                    current_ok_length -= f64::from(
                        search_tree.clearance_compensation_value(board, substitute_class, layer)
                            + search_tree.additional_clearance(
                                board,
                                target.clearance_class,
                                substitute_class,
                                layer,
                            ),
                    );
                } else {
                    current_ok_length -= f64::from(board.rules.clearance_matrix.value(
                        target.clearance_class,
                        substitute_class,
                        layer,
                        true,
                    ));
                }

                if current_ok_length <= 0.0 {
                    return 0.0;
                }

                result = current_ok_length.min(result);
            }

            break;
        }
    }

    result
}

pub fn check(
    board: &mut BasicBoard,
    trace_shape: &TileShape,
    from_side: Option<ShapeEntrySide>,
    dir: Option<&Direction>,
    target: ShoveTarget,
    depths: ShoveDepths,
    time_limit: Option<&dyn TimeBudget>,
) -> bool {
    let key = (time_limit.is_none() && !trace_shape.is_empty())
        .then(|| {
            ShoveKey::new(&ShoveQuery {
                shape: trace_shape,
                from_side: from_side.as_ref(),
                dir,
                layer: target.layer,
                nets: target.net_numbers,
                clearance_class: target.clearance_class,
                depths: [
                    depths.max_recursion_depth,
                    depths.max_via_recursion_depth,
                    depths.max_spring_over_recursion_depth,
                ],
            })
        })
        .flatten();
    let Some(key) = key else {
        return check_uncached(
            board,
            trace_shape,
            from_side,
            dir,
            target,
            depths,
            time_limit,
        );
    };
    let stamp = board.item_list.content_version();

    if let Some(hit) = board.shove_checks.get(stamp, &key) {
        for _ in 0..hit.ids {
            board.id_generator.new_id();
        }

        if hit.wrote_obstacle {
            let obstacle = hit.obstacle.and_then(|i| board.shove_checks.obstacle(i));
            board.set_shove_failing_obstacle(obstacle);
        }

        if hit.wrote_layer {
            board.set_shove_failing_layer(hit.layer);
        }

        return hit.result;
    }

    let ids = board.id_generator.max_generated_id();
    let obstacle_writes = board.shove_failing_obstacle_writes;
    let layer_writes = board.shove_failing_layer_writes;
    let result = check_uncached(board, trace_shape, from_side, dir, target, depths, None);
    let ids_used = board.id_generator.max_generated_id() - ids;
    let wrote_obstacle = board.shove_failing_obstacle_writes != obstacle_writes;
    let obstacle = if wrote_obstacle {
        board.shove_failing_obstacle.clone()
    } else {
        None
    };
    let obstacle_gone = obstacle
        .as_ref()
        .is_some_and(|o| !board.item(o.id).is_some_and(|on| Arc::ptr_eq(on, o)));

    if board.item_list.content_version() != stamp || ids_used < 0 || obstacle_gone {
        return result;
    }

    let wrote_layer = board.shove_failing_layer_writes != layer_writes;
    let obstacle_index = obstacle.map(|o| board.shove_checks.obstacle_index(&o));
    board.shove_checks.put(
        stamp,
        key,
        ShoveEntry {
            result,
            ids: ids_used,
            wrote_obstacle,
            obstacle: obstacle_index,
            wrote_layer,
            layer: if wrote_layer {
                board.shove_failing_layer
            } else {
                -1
            },
        },
    );

    result
}

fn check_uncached(
    board: &mut BasicBoard,
    trace_shape: &TileShape,
    from_side: Option<ShapeEntrySide>,
    dir: Option<&Direction>,
    target: ShoveTarget,
    depths: ShoveDepths,
    time_limit: Option<&dyn TimeBudget>,
) -> bool {
    if time_limit.is_some_and(|t| t.limit_exceeded()) {
        return false;
    }

    if trace_shape.is_empty() {
        return true;
    }

    if !trace_shape.is_contained_in(&board.bounding_box) {
        board.set_shove_failing_obstacle(board.outline().cloned());
        return false;
    }

    let mut shape_entries = ShapeTraceEntries::new(
        trace_shape.clone(),
        target.layer,
        target.net_numbers,
        target.clearance_class,
        from_side,
    );
    let obstacles = shove_obstacles(board, trace_shape, target);

    if !shape_entries.store_items(board, &obstacles, false, true, false) {
        board.set_shove_failing_obstacle(shape_entries.found_obstacle().cloned());
        return false;
    }

    let trace_piece_count = shape_entries.substitute_trace_count();

    if shape_entries.stack_depth() > 1 {
        board.set_shove_failing_obstacle(shape_entries.found_obstacle().cloned());
        return false;
    }

    let shape_radius = 0.5 * trace_shape.bounding_box().min_width();

    for current_shove_via in shape_entries.shove_via_list.clone() {
        if current_shove_via.shares_net_no(target.net_numbers) {
            continue;
        }

        if depths.max_via_recursion_depth <= 0 {
            board.set_shove_failing_obstacle(Some(current_shove_via));
            return false;
        }

        if !drill_item_mover::try_shove_via_somewhere(
            board,
            &current_shove_via,
            trace_shape,
            target,
            shape_radius,
            depths,
            time_limit,
        ) {
            return false;
        }
    }

    if trace_piece_count == 0 {
        return true;
    }

    if depths.max_recursion_depth <= 0 {
        board.set_shove_failing_obstacle(shape_entries.found_obstacle().cloned());
        return false;
    }

    let is_orthogonal_mode = matches!(trace_shape, TileShape::Box(_));
    let mut max_spring_over_recursion_depth = depths.max_spring_over_recursion_depth;

    while let Some(mut substitute) = shape_entries.next_substitute_trace_piece(board) {
        if max_spring_over_recursion_depth > 0 {
            match spring_over_substitute(
                board,
                &substitute,
                target.layer,
                max_spring_over_recursion_depth,
            ) {
                SpringOver::Failed => return false,
                SpringOver::Changed(new_polyline) => {
                    max_spring_over_recursion_depth -= 1;
                    substitute.trace_mut().expect("trace item").polyline = new_polyline;
                }
                SpringOver::Unchanged => {}
            }
        }

        let substitute_trace = substitute.trace().expect("trace item");
        let (substitute_nets, substitute_class, layer) =
            substitute_target(&substitute, target.layer);

        for i in 0..substitute_trace.tile_shape_count() {
            let current_direction = substitute_trace.polyline.lines[i + 1].direction();

            if dir.is_some_and(|d| *d != current_direction) {
                continue;
            }

            let current = ShapeAndEntrySide::new(board, &substitute, i, is_orthogonal_mode, true);

            if !check(
                board,
                &current.shape,
                current.from_side,
                Some(&current_direction),
                ShoveTarget {
                    layer,
                    net_numbers: &substitute_nets,
                    clearance_class: substitute_class,
                },
                ShoveDepths {
                    max_recursion_depth: depths.max_recursion_depth - 1,
                    max_via_recursion_depth: depths.max_via_recursion_depth,
                    max_spring_over_recursion_depth,
                },
                time_limit,
            ) {
                return false;
            }
        }
    }

    true
}

fn shove_obstacles(
    board: &BasicBoard,
    trace_shape: &TileShape,
    target: ShoveTarget,
) -> Vec<Arc<Item>> {
    let mut obstacles = obstacle_list(board, trace_shape, target.layer, target.clearance_class);

    for key in ignore_items_at_tie_pins(board, trace_shape, target.layer, target.net_numbers).keys()
    {
        obstacles.remove(key);
    }

    obstacles.into_values().collect()
}

fn spring_over_substitute(
    board: &mut BasicBoard,
    substitute: &Item,
    layer: i32,
    recursion_depth: i32,
) -> SpringOver {
    let half_width = compensated_half_width(board, substitute);
    let polyline = substitute.trace().expect("trace item").polyline.clone();

    spring_over(
        board,
        &polyline,
        SpringOverInput {
            half_width,
            layer,
            net_numbers: &substitute.net_numbers,
            clearance_class: substitute.clearance_class as i32,
            over_connected_pins: false,
            contact_pins: None,
        },
        recursion_depth,
    )
}

pub fn insert(
    board: &mut BasicBoard,
    trace_shape: &TileShape,
    from_side: Option<ShapeEntrySide>,
    target: ShoveTarget,
    ignore_items: Option<&[i32]>,
    depths: ShoveDepths,
) -> bool {
    if trace_shape.is_empty() {
        return true;
    }

    if !trace_shape.is_contained_in(&board.bounding_box) {
        board.set_shove_failing_obstacle(board.outline().cloned());
        return false;
    }

    if !drill_item_mover::shove_vias(
        board,
        trace_shape,
        from_side,
        target,
        ignore_items,
        depths,
        true,
        None,
    ) {
        return false;
    }

    let mut shape_entries = ShapeTraceEntries::new(
        trace_shape.clone(),
        target.layer,
        target.net_numbers,
        target.clearance_class,
        from_side,
    );
    let obstacles = shove_obstacles(board, trace_shape, target);
    let obstacles_shovable = shape_entries.store_items(board, &obstacles, false, true, false);

    if let Some(first_via) = shape_entries.shove_via_list.first() {
        board.set_shove_failing_obstacle(Some(Arc::clone(first_via)));
        return false;
    }

    if !obstacles_shovable {
        board.set_shove_failing_obstacle(shape_entries.found_obstacle().cloned());
        return false;
    }

    if shape_entries.substitute_trace_count() == 0 {
        return true;
    }

    if depths.max_recursion_depth <= 0 {
        board.set_shove_failing_obstacle(shape_entries.found_obstacle().cloned());
        return false;
    }

    let tails_exist_before = board.contains_trace_tails(&obstacles, target.net_numbers);
    shape_entries.cutout_traces(board, &obstacles);
    let is_orthogonal_mode = matches!(trace_shape, TileShape::Box(_));
    let mut max_spring_over_recursion_depth = depths.max_spring_over_recursion_depth;

    while let Some(mut substitute) = shape_entries.next_substitute_trace_piece(board) {
        if substitute
            .trace()
            .is_some_and(|t| t.first_corner() == t.last_corner())
        {
            continue;
        }

        if max_spring_over_recursion_depth > 0 {
            match spring_over_substitute(
                board,
                &substitute,
                target.layer,
                max_spring_over_recursion_depth,
            ) {
                SpringOver::Failed => return false,
                SpringOver::Changed(new_polyline) => {
                    max_spring_over_recursion_depth -= 1;
                    substitute.trace_mut().expect("trace item").polyline = new_polyline;
                }
                SpringOver::Unchanged => {}
            }
        }

        if !insert_substitute_trace(
            board,
            substitute,
            target.layer,
            ignore_items,
            ShoveDepths {
                max_recursion_depth: depths.max_recursion_depth - 1,
                max_via_recursion_depth: depths.max_via_recursion_depth,
                max_spring_over_recursion_depth,
            },
            is_orthogonal_mode,
            tails_exist_before,
            false,
        ) {
            return false;
        }
    }

    true
}

pub(crate) fn insert_substitute_trace(
    board: &mut BasicBoard,
    substitute: Item,
    layer: i32,
    ignore_items: Option<&[i32]>,
    depths: ShoveDepths,
    is_orthogonal_mode: bool,
    tails_exist_before: bool,
    normalize_without_changed_area: bool,
) -> bool {
    let (current_net_numbers, substitute_class, _) = substitute_target(&substitute, layer);
    let polyline = substitute.trace().expect("trace item").polyline.clone();

    for i in 0..polyline.lines.len().saturating_sub(2) {
        let current = ShapeAndEntrySide::new(board, &substitute, i, is_orthogonal_mode, false);

        if !insert(
            board,
            &current.shape,
            current.from_side,
            ShoveTarget {
                layer,
                net_numbers: &current_net_numbers,
                clearance_class: substitute_class,
            },
            ignore_items,
            depths,
        ) {
            return false;
        }
    }

    for i in 0..polyline.corner_count() {
        board.join_changed_area(polyline.corner_approx(i), layer);
    }

    let end_corners = [polyline.first_corner(), polyline.last_corner()];
    let inserted = board.insert_item(substitute);

    match board.changed_area.as_ref().map(|a| a.area(layer)) {
        Some(area) => {
            board.normalize_trace(inserted.id, Some(&area));
        }
        None if normalize_without_changed_area => {
            board.normalize_trace(inserted.id, None);
        }
        None => {}
    }

    if !tails_exist_before {
        for end_corner in &end_corners {
            if let Some(tail) = board.trace_tail(end_corner, layer, &current_net_numbers) {
                let connection_items = tail.connection_items(board, StopConnectionOption::Via);
                board.remove_items(&connection_items);

                for &net_number in &current_net_numbers {
                    board.combine_traces(net_number);
                }
            }
        }
    }

    true
}

fn ignore_items_at_tie_pins(
    board: &BasicBoard,
    trace_shape: &TileShape,
    layer: i32,
    net_numbers: &[i32],
) -> ItemSet {
    let mut result = ItemSet::new();

    for current in board.overlapping_objects(trace_shape, layer).values() {
        if current.is_pin() && current.shares_net_no(net_numbers) {
            for contact in current.all_contacts(board, layer).values() {
                insert_into(&mut result, contact);
            }
        }
    }

    result
}

fn is_spring_over_obstacle(
    board: &BasicBoard,
    current_item: &Item,
    current_shape: &TileShape,
    input: SpringOverInput,
) -> bool {
    if current_item.shares_net_no(input.net_numbers) {
        return current_item.is_pin()
            && input
                .contact_pins
                .is_some_and(|p| !p.contains_key(&current_item.key()));
    }

    match &current_item.kind {
        ItemKind::ConductionArea(area) => area.is_obstacle,
        ItemKind::BoardOutline(outline) => outline.blocks_trace_at(
            current_item,
            board,
            current_shape,
            input.layer,
            input.net_numbers,
            input.clearance_class,
        ),
        ItemKind::ViaObstacleArea(_) | ItemKind::ComponentObstacleArea(_) => false,
        ItemKind::PolylineTrace(_) => {
            current_item.is_shove_fixed()
                && !current_item
                    .normal_contacts(board)
                    .values()
                    .any(|c| c.shares_net_no(input.net_numbers))
        }
        _ => !current_item.is_routable(),
    }
}

fn find_spring_over_obstacle(
    board: &BasicBoard,
    polyline: &Polyline,
    input: SpringOverInput,
) -> Result<Option<Arc<Item>>, ()> {
    let check_net_no_arr: &[i32] = if input.contact_pins.is_none() {
        input.net_numbers
    } else {
        &[]
    };
    let mut found_obstacle: Option<Arc<Item>> = None;
    let mut found_obstacle_bounding_box = IntBox::EMPTY;

    for i in 0..polyline.lines.len().saturating_sub(2) {
        let Some(current_shape) = polyline.offset_shape(input.half_width, i) else {
            continue;
        };
        let obstacles = board.overlapping_items_with_clearance(
            &current_shape,
            input.layer,
            check_net_no_arr,
            input.clearance_class,
        );

        for current_item in obstacles.values() {
            if !is_spring_over_obstacle(board, current_item, &current_shape, input) {
                continue;
            }

            match &found_obstacle {
                None => {
                    found_obstacle = Some(Arc::clone(current_item));
                    found_obstacle_bounding_box = current_item.bounding_box(board);
                }
                Some(found) if found.id != current_item.id => {
                    let current_item_bounding_box = current_item.bounding_box(board);

                    if found_obstacle_bounding_box.intersects(&current_item_bounding_box) {
                        if box_contains(&current_item_bounding_box, &found_obstacle_bounding_box) {
                            found_obstacle = Some(Arc::clone(current_item));
                            found_obstacle_bounding_box = current_item_bounding_box;
                        } else if !box_contains(
                            &found_obstacle_bounding_box,
                            &current_item_bounding_box,
                        ) {
                            return Err(());
                        }
                    }
                }
                Some(_) => {}
            }
        }

        if found_obstacle.is_some() {
            break;
        }
    }

    Ok(found_obstacle)
}

fn spring_over_obstacle_shape(
    board: &BasicBoard,
    found_obstacle: &Item,
    layer: i32,
    over_connected_pins: bool,
) -> Option<TileShape> {
    if !over_connected_pins
        && found_obstacle
            .all_contacts(board, layer)
            .values()
            .any(|c| c.trace().is_some())
    {
        return None;
    }

    let search_tree = board.search_tree_manager.default_tree();

    match &found_obstacle.kind {
        ItemKind::PolylineTrace(_)
        | ItemKind::ObstacleArea(_)
        | ItemKind::ViaObstacleArea(_)
        | ItemKind::WireObstacleArea(_)
        | ItemKind::ComponentObstacleArea(_) => {
            if search_tree.tree_shape_count(board, found_obstacle) == 1 {
                return search_tree.tree_shape(board, found_obstacle, 0);
            }

            let convex_shapes = found_obstacle.obstacle_area_convex_pieces(board)?;

            if convex_shapes.len() != 1 {
                return None;
            }

            Some(
                convex_shapes[0].enlarge(f64::from(search_tree.clearance_compensation_value(
                    board,
                    found_obstacle.clearance_class as i32,
                    layer,
                ))),
            )
        }
        ItemKind::Pin(_) | ItemKind::Via(_) => {
            found_obstacle.drill_tree_shape_on_layer(board, layer)
        }
        _ => None,
    }
}

fn spring_over_offset_shape(
    board: &BasicBoard,
    obstacle_shape: &TileShape,
    obstacle_class: i32,
    input: SpringOverInput,
) -> TileShape {
    let search_tree = board.search_tree_manager.default_tree();
    let offset_shape = if search_tree.is_clearance_compensation_used() {
        let offset = input.half_width
            + 1
            + search_tree.additional_clearance(
                board,
                input.clearance_class,
                obstacle_class,
                input.layer,
            );

        obstacle_shape.enlarge(f64::from(offset))
    } else {
        let offset = f64::from(input.half_width + 1);
        let half_cl_offset = 0.5
            * f64::from(board.clearance_value(obstacle_class, input.clearance_class, input.layer));

        if obstacle_shape.is_int_octagon() {
            obstacle_shape
                .enlarge(offset + half_cl_offset)
                .enlarge(half_cl_offset)
        } else {
            obstacle_shape
                .enlarge(half_cl_offset)
                .enlarge(half_cl_offset)
                .enlarge(offset)
        }
    };

    match board.rules.trace_angle_restriction() {
        AngleRestriction::NinetyDegree => TileShape::Box(offset_shape.bounding_box()),
        AngleRestriction::FortyfiveDegree => offset_shape
            .bounding_octagon()
            .map_or(offset_shape, TileShape::Octagon),
        _ => offset_shape,
    }
}

fn spring_over(
    board: &mut BasicBoard,
    polyline: &Polyline,
    input: SpringOverInput,
    recursion_depth: i32,
) -> SpringOver {
    let found_obstacle = match find_spring_over_obstacle(board, polyline, input) {
        Ok(Some(found)) => found,
        Ok(None) => return SpringOver::Unchanged,
        Err(()) => return SpringOver::Failed,
    };

    let blocking_outline = found_obstacle
        .board_outline()
        .is_some_and(|o| o.blocks_nets(&found_obstacle, input.net_numbers));

    if recursion_depth <= 0
        || blocking_outline
        || (found_obstacle.trace().is_some() && !found_obstacle.is_shove_fixed())
    {
        board.set_shove_failing_obstacle(Some(found_obstacle));
        return SpringOver::Failed;
    }

    let Some(obstacle_shape) = spring_over_obstacle_shape(
        board,
        &found_obstacle,
        input.layer,
        input.over_connected_pins,
    ) else {
        board.set_shove_failing_obstacle(Some(found_obstacle));
        return SpringOver::Failed;
    };

    let offset_shape = spring_over_offset_shape(
        board,
        &obstacle_shape,
        found_obstacle.clearance_class as i32,
        input,
    );

    if offset_shape.contains_inside(&polyline.first_corner())
        || offset_shape.contains_inside(&polyline.last_corner())
    {
        board.set_shove_failing_obstacle(Some(found_obstacle));
        return SpringOver::Failed;
    }

    let entries = offset_shape.entrance_points(polyline);

    if entries.is_empty() {
        return SpringOver::Unchanged;
    }

    if entries.len() < 2 {
        board.set_shove_failing_obstacle(Some(found_obstacle));
        return SpringOver::Failed;
    }

    let border_line_count = offset_shape.border_line_count();
    let (first_intersection_line_no, first_intersection_side_no) = entries[0];
    let (last_intersection_line_no, last_intersection_side_no) = entries[entries.len() - 1];
    let mut side_diff = last_intersection_side_no as i64 - first_intersection_side_no as i64;

    if side_diff < 0 {
        side_diff += border_line_count as i64;
    } else if side_diff == 0 {
        let compare_corner = offset_shape.corner_approx(first_intersection_side_no);
        let first_intersection = polyline.lines[first_intersection_line_no]
            .intersection_approx(&offset_shape.border_line(first_intersection_side_no));
        let second_intersection = polyline.lines[last_intersection_line_no]
            .intersection_approx(&offset_shape.border_line(last_intersection_side_no));

        if compare_corner.distance(second_intersection)
            < compare_corner.distance(first_intersection)
        {
            side_diff += border_line_count as i64;
        }
    }

    let side_diff = side_diff as usize;
    let mut substitute_lines = Vec::with_capacity(side_diff + 3);
    substitute_lines.push(polyline.lines[first_intersection_line_no]);
    let mut current_edge_line_no = first_intersection_side_no;

    for _ in 1..=side_diff + 1 {
        substitute_lines.push(offset_shape.border_line(current_edge_line_no));
        current_edge_line_no = if current_edge_line_no == border_line_count - 1 {
            0
        } else {
            current_edge_line_no + 1
        };
    }

    substitute_lines.push(polyline.lines[last_intersection_line_no]);
    let substitute_polyline = Polyline::from_lines(substitute_lines);
    let pieces = offset_shape.cutout_polyline(polyline);
    let mut result = substitute_polyline.clone();

    if let Some(first_piece) = pieces.first() {
        result = first_piece.combine(Some(&substitute_polyline));
    }

    if let Some(second_piece) = pieces.get(1) {
        result = result.combine(Some(second_piece));
    }

    match spring_over(board, &result, input, recursion_depth - 1) {
        SpringOver::Unchanged => SpringOver::Changed(result),
        other => other,
    }
}

pub fn spring_over_obstacles(
    board: &mut BasicBoard,
    polyline: &Polyline,
    half_width: i32,
    layer: i32,
    net_numbers: &[i32],
    clearance_class: i32,
    contact_pins: Option<&ItemSet>,
) -> SpringOver {
    const MAX_SPRING_OVER_RECURSION_DEPTH: i32 = 20;

    let input = SpringOverInput {
        half_width,
        layer,
        net_numbers,
        clearance_class,
        over_connected_pins: true,
        contact_pins,
    };
    let counter_clock_wise_result =
        match spring_over(board, polyline, input, MAX_SPRING_OVER_RECURSION_DEPTH) {
            SpringOver::Unchanged => return SpringOver::Unchanged,
            SpringOver::Changed(p) => Some(p),
            SpringOver::Failed => None,
        };
    let reversed = polyline.reverse();
    let clock_wise_result =
        match spring_over(board, &reversed, input, MAX_SPRING_OVER_RECURSION_DEPTH) {
            SpringOver::Unchanged => Some(reversed),
            SpringOver::Changed(p) => Some(p),
            SpringOver::Failed => None,
        };

    match (clock_wise_result, counter_clock_wise_result) {
        (Some(clock_wise), Some(counter_clock_wise)) => {
            if clock_wise.length_approx() <= counter_clock_wise.length_approx() {
                SpringOver::Changed(clock_wise.reverse())
            } else {
                SpringOver::Changed(counter_clock_wise)
            }
        }
        (Some(clock_wise), None) => SpringOver::Changed(clock_wise.reverse()),
        (None, Some(counter_clock_wise)) => SpringOver::Changed(counter_clock_wise),
        (None, None) => SpringOver::Failed,
    }
}
