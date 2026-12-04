// ported from: autoroute/path/FoundConnectionLocator45Degree.java

use oxitrace_geometry::{FloatPoint, PolylineShapeOps, Signum, TileShape};

use super::found_connection_locator::{
    Corner, Locator, calculate_additional_corner, round_to_integer,
};
use crate::expansion::ExpandableObject;

fn calc_horizontal_first(
    door_shape: &TileShape,
    dimension: i32,
    from: FloatPoint,
    to: FloatPoint,
    to_door: bool,
) -> bool {
    let door_box = door_shape.bounding_box();

    if dimension != 1 {
        return if to_door {
            door_box.height() <= door_box.width()
        } else {
            door_box.height() >= door_box.width()
        };
    }

    let Some(segment) = door_shape.diagonal_corner_segment() else {
        return false;
    };
    let (left_corner, right_corner) = if segment.a.x < segment.b.x
        || (segment.a.x == segment.b.x && segment.a.y <= segment.b.y)
    {
        (segment.a, segment.b)
    } else {
        (segment.b, segment.a)
    };
    let door_dx = right_corner.x - left_corner.x;
    let door_dy = right_corner.y - left_corner.y;
    let door_half_max_width = 0.5 * door_dx.max(door_dy.abs());

    if f64::from(door_box.width()) <= door_half_max_width {
        return !to_door;
    }

    if f64::from(door_box.height()) <= door_half_max_width {
        return to_door;
    }

    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let ascending = left_corner.y < right_corner.y;
    let same_sign = Signum::of(dx) == Signum::of(dy);

    if (ascending == same_sign) != to_door {
        dx.abs() > dy.abs()
    } else {
        dx.abs() < dy.abs()
    }
}

fn second_border_point_clear(
    shape: &TileShape,
    point: FloatPoint,
    min_distance: f64,
) -> Option<bool> {
    let nearest_points =
        TileShape::Simplex(shape.to_simplex()).nearest_border_points_approx(point, 2);

    (nearest_points.len() >= 2).then(|| nearest_points[1].distance(point) >= min_distance)
}

impl Locator<'_> {
    pub(super) fn calculate_next_trace_corners_45_degree(&mut self) -> Vec<Corner> {
        let mut result = Vec::new();

        if self.current_to_door_index > self.current_target_door_index {
            return result;
        }

        let current_from_info = self.backtrack_array[self.current_to_door_index - 1];
        let Some(from_room) = current_from_info.next_room else {
            return result;
        };
        let room_shape = self.engine.rooms[from_room].shape.clone();
        let trace_half_width =
            self.ctrl.compensated_trace_half_width[self.current_trace_layer as usize];
        let trace_half_width_add = f64::from(self.shrink_offset(from_room));
        let mut shrinked_room_shape = room_shape.offset(-trace_half_width_add);

        if shrinked_room_shape.is_empty() {
            shrinked_room_shape = room_shape.clone();
        } else {
            let nearest_room_point =
                shrinked_room_shape.nearest_point_approx(self.current_from_point);
            let horizontal_first = calc_horizontal_first(
                &self.engine.expandable_shape(current_from_info.door),
                self.engine.expandable_dimension(current_from_info.door),
                self.current_from_point,
                nearest_room_point,
                false,
            );
            let nearest_room_point = round_to_integer(nearest_room_point);
            result.push(Corner::New(calculate_additional_corner(
                self.current_from_point,
                nearest_room_point,
                horizontal_first,
                self.angle_restriction,
            )));
            result.push(Corner::New(nearest_room_point));
            self.current_from_point = nearest_room_point;
        }

        if self.current_to_door_index == self.current_target_door_index {
            let nearest_point = round_to_integer(
                self.current_target_shape
                    .nearest_point_approx(self.current_from_point),
            );
            let mut add_corner = calculate_additional_corner(
                self.current_from_point,
                nearest_point,
                true,
                self.angle_restriction,
            );

            if !shrinked_room_shape.contains_float(add_corner) {
                add_corner = calculate_additional_corner(
                    self.current_from_point,
                    nearest_point,
                    false,
                    self.angle_restriction,
                );
            }

            result.push(Corner::New(add_corner));
            result.push(Corner::New(nearest_point));
            self.current_to_door_index += 1;

            return result;
        }

        let current_to_info = self.backtrack_array[self.current_to_door_index];
        let ExpandableObject::Door(current_to_door) = current_to_info.door else {
            return result;
        };
        let to_door_shape = self.engine.door_shape(current_to_door);
        let to_door_dimension = self.engine.doors[current_to_door].dimension;

        let nearest_to_door_point = if to_door_dimension == 2 {
            to_door_shape
                .shrink(trace_half_width_add)
                .nearest_point_approx(self.current_from_point)
        } else {
            let line_sections = self
                .engine
                .door_section_segments(current_to_door, f64::from(trace_half_width));
            let Some(&section) = line_sections.get(current_to_info.section_no_of_door) else {
                return result;
            };
            let middle = section.a.middle_point(section.b);
            let point = if section.b.distance(section.a) <= 2.5 * trace_half_width_add {
                middle
            } else {
                section
                    .shrink_segment(trace_half_width_add)
                    .nearest_segment_point(self.current_from_point)
            };
            let mut point_ok = current_to_info
                .next_room
                .and_then(|room| {
                    second_border_point_clear(
                        &self.engine.rooms[room].shape,
                        point,
                        trace_half_width_add,
                    )
                })
                .unwrap_or(true);

            if point_ok {
                point_ok = second_border_point_clear(&room_shape, point, trace_half_width_add)
                    .unwrap_or(true);
            }

            if point_ok { point } else { middle }
        };

        let nearest_to_door_point = round_to_integer(nearest_to_door_point);
        let horizontal_first = calc_horizontal_first(
            &to_door_shape,
            to_door_dimension,
            self.current_from_point,
            nearest_to_door_point,
            true,
        );
        result.push(Corner::New(calculate_additional_corner(
            self.current_from_point,
            nearest_to_door_point,
            horizontal_first,
            self.angle_restriction,
        )));
        result.push(Corner::New(nearest_to_door_point));
        self.current_to_door_index += 1;

        result
    }
}
