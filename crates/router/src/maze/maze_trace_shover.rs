// ported from: autoroute/maze/MazeTraceShover.java

use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_geometry::{FloatLine, Line, LineSegment, PolylineShapeOps, Side};

use super::maze_list_element::MazeListElement;
use super::maze_search_engine::MazeSearchEngine;
use crate::expansion::{DoorId, ExpandableObject, RoomId};
use oxitrace_board::facade::TraceSegmentCheck;
use oxitrace_board::optimize::trace_shover::{self, ShoveDepths, ShoveTarget};

#[derive(Clone, Copy, Debug)]
pub struct DoorSection {
    pub door: DoorId,
    pub section_index: usize,
    pub section_line: FloatLine,
}

fn end_points_matching(board: &BasicBoard, trace_item: &Item, from_item: &Item) -> bool {
    if from_item.id == trace_item.id {
        return true;
    }

    if !trace_item.shares_net(from_item) {
        return false;
    }

    let Some(trace) = trace_item.trace() else {
        return false;
    };

    match &from_item.kind {
        ItemKind::Pin(_) | ItemKind::Via(_) => from_item
            .drill_center_point(board)
            .is_some_and(|center| center == trace.first_corner() || center == trace.last_corner()),
        ItemKind::PolylineTrace(from_trace) => {
            trace.first_corner() == from_trace.first_corner()
                || trace.first_corner() == from_trace.last_corner()
                || trace.last_corner() == from_trace.first_corner()
                || trace.last_corner() == from_trace.last_corner()
        }
        _ => false,
    }
}

pub fn check_shove_trace_line(
    search: &mut MazeSearchEngine,
    list_element: &MazeListElement,
    obstacle_room: RoomId,
    shove_to_the_left: bool,
) -> (bool, Vec<DoorSection>) {
    let mut to_door_list = Vec::new();
    let ExpandableObject::Door(from_door) = list_element.door else {
        return (true, to_door_list);
    };
    let ctrl = search.ctrl;
    let room = &search.engine.rooms[obstacle_room];
    let Some((item_id, trace_corner_no)) = room.obstacle_item() else {
        return (true, to_door_list);
    };
    let Some(obstacle_item) = search.board.item(item_id).cloned() else {
        return (true, to_door_list);
    };
    let Some(obstacle_trace) = obstacle_item.trace() else {
        return (true, to_door_list);
    };
    let trace_layer = room.layer;
    let layer_index = trace_layer as usize;

    if obstacle_trace.half_width != ctrl.trace_half_width[layer_index]
        || obstacle_item.clearance_class as i32 != ctrl.trace_clearance_class_index
    {
        return (true, to_door_list);
    }

    let compensated_trace_half_width = f64::from(ctrl.compensated_trace_half_width[layer_index]);
    let from_door_shape = search.engine.door_shape(from_door);

    if from_door_shape.max_width() < 2.0 * compensated_trace_half_width {
        return (true, to_door_list);
    }

    let trace_polyline = &obstacle_trace.polyline;

    if trace_corner_no + 2 >= trace_polyline.lines.len() {
        return (false, to_door_list);
    }

    let room_doors = room.doors.clone();
    let from_door_dimension = search.engine.doors[from_door].dimension;
    let other_room = search.engine.complete_other_room(from_door, obstacle_room);
    let lines = &trace_polyline.lines;

    let shove_line_segment = if from_door_dimension == 2 {
        let Some(other_item) = other_room
            .and_then(|room| search.engine.rooms[room].obstacle_item())
            .and_then(|(item_id, _)| search.board.item(item_id))
        else {
            return (false, to_door_list);
        };

        if !end_points_matching(search.board, &obstacle_item, other_item) {
            return (false, to_door_list);
        }

        let door_center = from_door_shape.centre_of_gravity();
        let corner1 = trace_polyline.corner_approx(trace_corner_no);
        let corner2 = trace_polyline.corner_approx(trace_corner_no + 1);

        if corner1.distance_square(corner2) < 1.0 {
            return (false, to_door_list);
        }

        let segment = LineSegment::new(trace_polyline, trace_corner_no + 1);

        if door_center.distance_square(corner2) < door_center.distance_square(corner1) {
            segment.opposite()
        } else {
            segment
        }
    } else {
        let Some(from_room) = other_room else {
            return (false, to_door_list);
        };
        let from_point = search.engine.rooms[from_room].shape.centre_of_gravity();
        let shove_trace_line = lines[trace_corner_no + 1];
        let (Some(door_line_segment), Some(polar_line_segment)) = (
            from_door_shape.diagonal_corner_segment(),
            from_door_shape.polar_line_segment(from_point),
        ) else {
            return (false, to_door_list);
        };
        let side_of_trace_line = shove_trace_line.side_of_float_tolerance(door_line_segment.a, 0.0);
        let door_line_swapped = polar_line_segment.b.distance_square(door_line_segment.a)
            < polar_line_segment.a.distance_square(door_line_segment.a);
        let shape_entry_check_distance = compensated_trace_half_width + 5.0;
        let check_dist_square = shape_entry_check_distance * shape_entry_check_distance;
        let entry = list_element.shape_entry;
        let section_count = search.engine.maze_search_element_count(list_element.door);
        let section_ok = if shove_to_the_left != door_line_swapped {
            list_element.section_no_of_door + 1 == section_count
                && (entry.a.distance_square(door_line_segment.b) <= check_dist_square
                    || entry.b.distance_square(door_line_segment.b) <= check_dist_square)
        } else {
            list_element.section_no_of_door == 0
                && (entry.a.distance_square(door_line_segment.a) <= check_dist_square
                    || entry.b.distance_square(door_line_segment.a) <= check_dist_square)
        };

        if !section_ok {
            return (false, to_door_list);
        }

        let shrinked_line_segment = polar_line_segment.shrink_segment(compensated_trace_half_width);
        let perpendicular_direction = shove_trace_line.direction().turn_45_degree(2);
        let start_corner = if shove_to_the_left {
            shrinked_line_segment.b
        } else {
            shrinked_line_segment.a
        };
        let Ok(start_closing_line) =
            Line::with_direction(&start_corner.round().point(), &perpendicular_direction)
        else {
            return (false, to_door_list);
        };
        let forward = (side_of_trace_line == Side::OnTheLeft) == shove_to_the_left;

        if forward {
            LineSegment::from_lines(
                start_closing_line,
                lines[trace_corner_no + 1],
                lines[trace_corner_no + 2],
            )
        } else {
            LineSegment::from_lines(
                start_closing_line,
                lines[trace_corner_no + 1].opposite(),
                lines[trace_corner_no].opposite(),
            )
        }
    };

    let net_numbers = [ctrl.net_number];
    let trace_half_width = ctrl.trace_half_width[layer_index];
    let target = ShoveTarget {
        layer: trace_layer,
        net_numbers: &net_numbers,
        clearance_class: ctrl.trace_clearance_class_index,
    };
    let mut shove_line_segment = shove_line_segment;
    let mut shove_width = search.board.check_trace_segment(
        &shove_line_segment,
        TraceSegmentCheck {
            layer: trace_layer,
            net_numbers: &net_numbers,
            trace_half_width,
            clearance_class: ctrl.trace_clearance_class_index,
            only_not_shovable_obstacles: true,
        },
    );
    let mut segment_shortened = false;

    if shove_width < f64::from(i32::MAX) {
        shove_width -= 1.0;

        if shove_width <= 0.0 {
            return (true, to_door_list);
        }

        let Ok(shortened) = shove_line_segment.change_length_approx(shove_width) else {
            return (true, to_door_list);
        };
        shove_line_segment = shortened;
        segment_shortened = true;
    }

    let from_corner = shove_line_segment.start_point_approx();
    let to_corner = shove_line_segment.end_point_approx();
    let segment_is_point = from_corner.distance_square(to_corner) < 0.1;

    if !segment_is_point {
        shove_width = trace_shover::check_shove_trace_line(
            search.board,
            &shove_line_segment,
            shove_to_the_left,
            target,
            trace_half_width,
            ShoveDepths::new(
                ctrl.max_shove_trace_recursion_depth,
                ctrl.max_shove_via_recursion_depth,
            ),
        );

        if shove_width <= 0.0 {
            return (true, to_door_list);
        }
    }

    if segment_shortened {
        shove_width = shove_width.min(from_corner.distance(to_corner));
    }

    let shove_line = shove_line_segment.line();
    let from_door_compare_distance = if from_door_dimension == 2 || segment_is_point {
        f64::MAX
    } else {
        to_corner.distance_square(from_door_shape.corner_approx(0))
    };

    for current_door in room_doors {
        if current_door == from_door {
            continue;
        }

        let door = &search.engine.doors[current_door];
        let first_item = search.engine.rooms[door.first_room].obstacle_item();
        let second_item = search.engine.rooms[door.second_room].obstacle_item();

        if let (Some((first, _)), Some((second, _))) = (first_item, second_item)
            && first != second
        {
            continue;
        }

        let current_dimension = door.dimension;
        let current_door_shape = search.engine.door_shape(current_door);

        if current_dimension == 2 && shove_width >= f64::from(i32::MAX) {
            if current_door_shape.contains_float(to_corner)
                && let Some(&section_line) = search
                    .engine
                    .door_section_segments(current_door, compensated_trace_half_width)
                    .first()
            {
                to_door_list.push(DoorSection {
                    door: current_door,
                    section_index: 0,
                    section_line,
                });
            }
        } else if !segment_is_point {
            let Some(current_door_segment) = current_door_shape.diagonal_corner_segment() else {
                continue;
            };
            let wanted_side = if shove_to_the_left {
                Side::OnTheLeft
            } else {
                Side::OnTheRight
            };

            if shove_line.side_of_float_tolerance(current_door_segment.a, 0.0) != wanted_side
                || shove_line.side_of_float_tolerance(current_door_segment.b, 0.0) != wanted_side
            {
                continue;
            }

            let Some(current_door_line) = current_door_shape.polar_line_segment(from_corner) else {
                continue;
            };
            let current_door_nearest_corner = if current_door_line.a.distance_square(from_corner)
                <= current_door_line.b.distance_square(from_corner)
            {
                current_door_line.a
            } else {
                current_door_line.b
            };

            if to_corner.distance_square(current_door_nearest_corner) >= from_door_compare_distance
            {
                continue;
            }

            let current_door_projection =
                current_door_nearest_corner.projection_approx(&shove_line);

            if current_door_projection.distance(from_corner) + compensated_trace_half_width
                <= shove_width
            {
                let line_sections = search
                    .engine
                    .door_section_segments(current_door, compensated_trace_half_width);

                for (i, current_line_section) in line_sections.into_iter().enumerate() {
                    let current_section_nearest_corner =
                        if current_line_section.a.distance_square(from_corner)
                            <= current_line_section.b.distance_square(from_corner)
                        {
                            current_line_section.a
                        } else {
                            current_line_section.b
                        };
                    let current_section_projection =
                        current_section_nearest_corner.projection_approx(&shove_line);

                    if current_section_projection.distance(from_corner) <= shove_width {
                        to_door_list.push(DoorSection {
                            door: current_door,
                            section_index: i,
                            section_line: current_line_section,
                        });
                    }
                }
            }
        }
    }

    (true, to_door_list)
}
