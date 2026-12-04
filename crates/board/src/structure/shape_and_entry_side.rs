// ported from: board/model/structure/ShapeAndEntrySide.java

use oxitrace_geometry::{Line, PolylineShapeOps, Side, TileShape};

use crate::facade::BasicBoard;
use crate::items::Item;
use crate::structure::ShapeEntrySide;

#[derive(Clone, Debug)]
pub struct ShapeAndEntrySide {
    pub shape: TileShape,
    pub from_side: Option<ShapeEntrySide>,
}

impl ShapeAndEntrySide {
    pub fn new(
        board: &BasicBoard,
        trace_item: &Item,
        index: usize,
        orthogonal: bool,
        in_shove_check: bool,
    ) -> ShapeAndEntrySide {
        let trace = trace_item.trace().expect("trace item");
        let search_tree = board.search_tree_manager.default_tree();
        let mut current_shape = search_tree
            .tree_shape(board, trace_item, index)
            .expect("trace tree shape");
        let mut current_from_side = None;

        if orthogonal {
            current_shape = TileShape::Box(current_shape.bounding_box());
        } else {
            current_shape = TileShape::Simplex(current_shape.to_simplex());
            let compensated_half_width = trace.half_width
                + search_tree.clearance_compensation_value(
                    board,
                    trace_item.clearance_class as i32,
                    trace.layer,
                );
            let end_cutline = calc_cutline_at_end(index, &trace.polyline, compensated_half_width);
            let start_cutline =
                calc_cutline_at_start(index, &trace.polyline, compensated_half_width);
            let mut cut_off_at_end = false;
            let mut cut_off_at_start = false;

            if let Some(line) = end_cutline {
                let tmp_shape = current_shape.intersection(&TileShape::from_line(line));

                if !tmp_shape.is_empty() {
                    current_shape = TileShape::Simplex(tmp_shape.to_simplex());
                    cut_off_at_end = true;
                }
            }

            if let Some(line) = start_cutline {
                let tmp_shape = current_shape.intersection(&TileShape::from_line(line));

                if !tmp_shape.is_empty() {
                    current_shape = TileShape::Simplex(tmp_shape.to_simplex());
                    cut_off_at_start = true;
                }
            }

            let mut from_side_index = None;
            let mut current_cut_line = None;

            if cut_off_at_start {
                current_cut_line = start_cutline;
                from_side_index = start_cutline.and_then(|l| current_shape.border_line_index(&l));
            }

            if from_side_index.is_none() && cut_off_at_end {
                current_cut_line = end_cutline;
                from_side_index = end_cutline.and_then(|l| current_shape.border_line_index(&l));
            }

            if let (Some(index), Some(cut_line)) = (from_side_index, current_cut_line) {
                let border_intersection =
                    cut_line.intersection_approx(&current_shape.border_line(index));
                current_from_side = Some(ShapeEntrySide::new(index as i32, border_intersection));
            }
        }

        if current_from_side.is_none() && !in_shove_check {
            current_from_side = Some(ShapeEntrySide::from_polyline(
                &trace.polyline,
                index,
                &current_shape,
            ));
        }

        ShapeAndEntrySide {
            shape: current_shape,
            from_side: current_from_side,
        }
    }
}

fn oriented_cutline(current_line: Line, inside: oxitrace_geometry::FloatPoint) -> Line {
    if current_line.side_of_float(inside) == Side::OnTheLeft {
        current_line.opposite()
    } else {
        current_line
    }
}

fn calc_cutline_at_end(
    index: usize,
    lines: &oxitrace_geometry::Polyline,
    compensated_half_width: i32,
) -> Option<Line> {
    let n = lines.lines.len();

    if index + 3 == n
        || lines
            .corner_approx(n - 2)
            .distance(lines.corner_approx(index + 1))
            < f64::from(compensated_half_width)
    {
        return Some(oriented_cutline(
            lines.lines[n - 1],
            lines.corner_approx(n - 3),
        ));
    }

    None
}

fn calc_cutline_at_start(
    index: usize,
    lines: &oxitrace_geometry::Polyline,
    compensated_half_width: i32,
) -> Option<Line> {
    if index == 0
        || lines.corner_approx(0).distance(lines.corner_approx(index))
            < f64::from(compensated_half_width)
    {
        return Some(oriented_cutline(lines.lines[0], lines.corner_approx(1)));
    }

    None
}
