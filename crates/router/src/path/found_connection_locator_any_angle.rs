// ported from: autoroute/path/FoundConnectionLocatorAnyAngle.java

use oxitrace_geometry::{FloatLine, FloatPoint, PolylineShapeOps, Side};

use super::found_connection_locator::{BacktrackElement, Corner, Locator};

const TOLERANCE: f64 = 1.0;

fn line(a: FloatPoint, b: FloatPoint) -> FloatLine {
    FloatLine { a, b }
}

fn right_turn_next_corner(
    from: FloatPoint,
    dist: f64,
    to: FloatPoint,
    next: FloatPoint,
) -> Option<Corner> {
    let Some(tangent) = from.left_tangential_point(to, dist) else {
        return Some(Corner::Current);
    };
    let first_line = line(from, tangent);
    let Some(tangent) = to.right_tangential_point(next, 2.0 * dist + TOLERANCE) else {
        return Some(Corner::Current);
    };
    let second_line = line(to, tangent).translate(dist);

    first_line.intersection(second_line).map(Corner::New)
}

fn left_turn_next_corner(
    from: FloatPoint,
    dist: f64,
    to: FloatPoint,
    next: FloatPoint,
) -> Option<Corner> {
    let Some(tangent) = from.right_tangential_point(to, dist) else {
        return Some(Corner::Current);
    };
    let first_line = line(from, tangent);
    let Some(tangent) = to.left_tangential_point(next, 2.0 * dist + TOLERANCE) else {
        return Some(Corner::Current);
    };
    let second_line = line(to, tangent).translate(-dist);

    first_line.intersection(second_line).map(Corner::New)
}

fn right_left_tangential_point(
    from: FloatPoint,
    to: FloatPoint,
    center: FloatPoint,
    dist: f64,
) -> Option<FloatPoint> {
    let first_line = line(from, from.right_tangential_point(center, dist)?);
    let second_line = line(to, to.left_tangential_point(center, dist)?);

    first_line.intersection(second_line)
}

fn left_right_tangential_point(
    from: FloatPoint,
    to: FloatPoint,
    center: FloatPoint,
    dist: f64,
) -> Option<FloatPoint> {
    let first_line = line(from, from.left_tangential_point(center, dist)?);
    let second_line = line(to, to.right_tangential_point(center, dist)?);

    first_line.intersection(second_line)
}

impl Locator<'_> {
    fn door_corners(&self, info: BacktrackElement) -> Option<(FloatPoint, FloatPoint)> {
        let from_room = self
            .engine
            .expandable_other_room(info.door, info.next_room?)?;
        let pole = self.engine.rooms[from_room].shape.centre_of_gravity();
        let door_shape = self.engine.expandable_shape(info.door);

        Some((
            door_shape.corner_approx(door_shape.index_of_left_most_corner(pole)),
            door_shape.corner_approx(door_shape.index_of_right_most_corner(pole)),
        ))
    }

    pub(super) fn calculate_next_trace_corners_any_angle(&mut self) -> Vec<Corner> {
        self.any_angle_corners().unwrap_or_default()
    }

    fn any_angle_corners(&mut self) -> Option<Vec<Corner>> {
        let mut result = Vec::new();
        let from = self.current_from_point;

        if self.current_to_door_index >= self.current_target_door_index {
            if self.current_to_door_index == self.current_target_door_index {
                let nearest_point = self
                    .current_target_shape
                    .nearest_point(&from.round().point())?
                    .to_float();
                self.current_to_door_index += 1;
                result.push(Corner::New(nearest_point));
            }

            return Some(result);
        }

        let layer = self.current_trace_layer;
        let half_width_exact = f64::from(self.ctrl.compensated_trace_half_width[layer as usize]);
        let half_width_max = f64::from(self.ctrl.trace_clearance_offset(layer));
        let half_width_middle = half_width_exact + TOLERANCE;
        let previous = self.previous_from_point;
        let (left, right) = self.door_corners(self.backtrack_array[self.current_to_door_index])?;
        let mut door_left_corner = Some(left);
        let mut door_right_corner = Some(right);

        if from.side_of(left, right) != Side::OnTheRight {
            if from.scalar_product(previous, left) >= 0.0 {
                door_left_corner = None;
            }

            if from.scalar_product(previous, right) >= 0.0 {
                door_right_corner = None;
            }

            if door_left_corner.is_none() && door_right_corner.is_none() {
                self.current_to_door_index += 1;
                result.push(Corner::Current);

                return Some(result);
            }
        }

        let mut end_of_trace = false;
        let mut left_tangent_point;
        let mut right_tangent_point;
        let mut new_door_ind = self.current_to_door_index;
        let mut left_ind = new_door_ind;
        let mut right_ind = new_door_ind;
        let mut current_door_ind = self.current_to_door_index + 1;
        let mut result_corner = None;

        loop {
            left_tangent_point = door_left_corner.map(|corner| {
                from.right_tangential_point(corner, half_width_max)
                    .unwrap_or(corner)
            });
            right_tangent_point = door_right_corner.map(|corner| {
                from.left_tangential_point(corner, half_width_max)
                    .unwrap_or(corner)
            });

            if let (Some(left_tangent), Some(right_tangent), Some(door_left), Some(door_right)) = (
                left_tangent_point,
                right_tangent_point,
                door_left_corner,
                door_right_corner,
            ) && right_tangent.side_of(from, left_tangent) != Side::OnTheRight
            {
                if door_left.distance(from) <= door_right.distance(from) {
                    new_door_ind = left_ind;
                    result_corner =
                        left_turn_next_corner(from, half_width_max, door_left, door_right);
                } else {
                    new_door_ind = right_ind;
                    result_corner =
                        right_turn_next_corner(from, half_width_max, door_right, door_left);
                }

                break;
            }

            if current_door_ind >= self.current_target_door_index {
                end_of_trace = true;

                break;
            }

            let (next_left, next_right) =
                self.door_corners(self.backtrack_array[current_door_ind])?;
            let mut next_left_corner = Some(next_left);
            let mut next_right_corner = Some(next_right);

            if from.side_of(next_left, next_right) != Side::OnTheRight {
                if door_left_corner.is_none() && from.scalar_product(previous, next_left) >= 0.0 {
                    next_left_corner = None;
                }

                if door_right_corner.is_none() && from.scalar_product(previous, next_right) >= 0.0 {
                    next_right_corner = None;
                }

                if next_left_corner.is_none() && next_right_corner.is_none() {
                    self.current_to_door_index += 1;
                    result.push(Corner::Current);

                    return Some(result);
                }
            }

            if let (Some(door_left), Some(door_right)) = (door_left_corner, door_right_corner) {
                if next_left.side_of(from, door_right) == Side::OnTheRight {
                    new_door_ind = right_ind + 1;
                    result_corner =
                        right_turn_next_corner(from, half_width_max, door_right, next_left);

                    break;
                }

                if next_right.side_of(from, door_left) == Side::OnTheLeft {
                    new_door_ind = left_ind + 1;
                    result_corner =
                        left_turn_next_corner(from, half_width_max, door_left, next_right);

                    break;
                }
            }

            let mut smaller_on_the_right = door_right_corner.is_none();

            if let Some(door_right) = door_right_corner
                && next_right.side_of(from, door_right) != Side::OnTheRight
                && let Some(tangent) = from.left_tangential_point(next_right, half_width_max)
                && line(from, tangent).segment_distance(door_right) >= half_width_max
            {
                smaller_on_the_right = true;
            }

            if smaller_on_the_right {
                door_right_corner = next_right_corner;
                right_ind = current_door_ind;
            }

            let mut smaller_on_the_left = door_left_corner.is_none();

            if let Some(door_left) = door_left_corner
                && next_left.side_of(from, door_left) != Side::OnTheLeft
                && let Some(tangent) = from.right_tangential_point(next_left, half_width_max)
                && line(from, tangent).segment_distance(door_left) >= half_width_max
            {
                smaller_on_the_left = true;
            }

            if smaller_on_the_left {
                door_left_corner = next_left_corner;
                left_ind = current_door_ind;
            }

            current_door_ind += 1;
        }

        if end_of_trace {
            let target_shape = &self.current_target_shape;
            let nearest_point = target_shape
                .nearest_point(&from.round().point())?
                .to_float();
            result_corner = Some(Corner::New(nearest_point));

            if let Some(left_tangent) = left_tangent_point
                && nearest_point.side_of(from, left_tangent) == Side::OnTheLeft
            {
                new_door_ind = left_ind + 1;
                let target_right_corner =
                    target_shape.corner_approx(target_shape.index_of_right_most_corner(from));

                if let Some(corner) = door_left_corner.and_then(|door_left| {
                    right_left_tangential_point(
                        from,
                        target_right_corner,
                        door_left,
                        half_width_max,
                    )
                }) {
                    result_corner = Some(Corner::New(corner));
                    end_of_trace = false;
                }
            } else if let Some(right_tangent) = right_tangent_point
                && nearest_point.side_of(from, right_tangent) == Side::OnTheRight
            {
                let target_left_corner =
                    target_shape.corner_approx(target_shape.index_of_left_most_corner(from));
                new_door_ind = right_ind + 1;

                if let Some(corner) = door_right_corner.and_then(|door_right| {
                    left_right_tangential_point(
                        from,
                        target_left_corner,
                        door_right,
                        half_width_max,
                    )
                }) {
                    result_corner = Some(Corner::New(corner));
                    end_of_trace = false;
                }
            }
        }

        if end_of_trace {
            new_door_ind = self.current_target_door_index;
        }

        if let Some(corner) = result_corner {
            let check_line = line(from, corner.resolve(from));
            let check_from_door_index = self
                .current_to_door_index
                .saturating_sub(5)
                .max(self.current_from_door_index + 1);
            let mut corrected_result: Option<FloatPoint> = None;
            let mut corrected_door_ind = 0;

            for i in check_from_door_index..new_door_ind {
                let (current_left, current_right) = self.door_corners(self.backtrack_array[i])?;

                if check_line.segment_distance(current_left).abs() < half_width_middle
                    && let Some(candidate) = right_left_tangential_point(
                        check_line.a,
                        check_line.b,
                        current_left,
                        half_width_max,
                    )
                    && corrected_result.is_none_or(|corrected| {
                        candidate.side_of(from, corrected) == Side::OnTheRight
                    })
                {
                    corrected_door_ind = i;
                    corrected_result = Some(candidate);
                }

                if check_line.segment_distance(current_right).abs() < half_width_middle
                    && let Some(candidate) = left_right_tangential_point(
                        check_line.a,
                        check_line.b,
                        current_right,
                        half_width_max,
                    )
                    && corrected_result.is_none_or(|corrected| {
                        candidate.side_of(from, corrected) == Side::OnTheLeft
                    })
                {
                    corrected_door_ind = i;
                    corrected_result = Some(candidate);
                }
            }

            if let Some(corrected) = corrected_result {
                result_corner = Some(Corner::New(corrected));
                new_door_ind = corrected_door_ind.max(self.current_to_door_index);
            }
        }

        self.current_to_door_index = new_door_ind;

        if let Some(Corner::New(corner)) = result_corner {
            result.push(Corner::New(corner));
        }

        Some(result)
    }
}
