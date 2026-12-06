// ported from: rules/HoleSpacing.java

use oxitrace_geometry::FloatPoint;

use crate::library::Padstack;

pub fn has_hole(padstack: &Padstack) -> bool {
    (padstack.hole_only || padstack.from_layer() < padstack.to_layer())
        && padstack.drill_radius() > 0.0
}

pub fn gap(center1: FloatPoint, radius1: f64, center2: FloatPoint, radius2: f64) -> f64 {
    center1.distance(center2) - radius1 - radius2
}

pub fn clear(
    board: &crate::facade::BasicBoard,
    padstack: &Padstack,
    location: &oxitrace_geometry::Point,
    self_id: Option<i32>,
    ignore: Option<&[i32]>,
) -> bool {
    let minimum = board.rules.min_hole_to_hole();

    if minimum <= 0 || !has_hole(padstack) {
        return true;
    }

    let mut found = false;
    visit(
        board,
        location.to_float(),
        padstack.drill_radius(),
        (padstack.from_layer(), padstack.to_layer()),
        f64::from(minimum),
        self_id,
        ignore,
        |_, _| {
            found = true;

            false
        },
    );

    !found
}

pub fn too_close(
    board: &crate::facade::BasicBoard,
    center: FloatPoint,
    radius: f64,
    layers: (i32, i32),
    minimum: f64,
    self_id: i32,
) -> Vec<(std::sync::Arc<crate::items::Item>, f64)> {
    let mut result = Vec::new();
    visit(
        board,
        center,
        radius,
        layers,
        minimum,
        Some(self_id),
        None,
        |item, gap| {
            result.push((std::sync::Arc::clone(item), gap));

            true
        },
    );

    result
}

fn visit(
    board: &crate::facade::BasicBoard,
    center: FloatPoint,
    radius: f64,
    (from_layer, to_layer): (i32, i32),
    minimum: f64,
    self_id: Option<i32>,
    ignore: Option<&[i32]>,
    mut found: impl FnMut(&std::sync::Arc<crate::items::Item>, f64) -> bool,
) {
    let max_other_drill = board
        .library
        .padstacks
        .as_ref()
        .map_or(0.0, |p| p.max_drill_radius());
    let reach = (radius + minimum + max_other_drill).ceil() as i32 + 1;
    let c = center.round();
    let search_box = oxitrace_geometry::TileShape::Box(oxitrace_geometry::IntBox::new(
        c.x - reach,
        c.y - reach,
        c.x + reach,
        c.y + reach,
    ));

    for entry in board
        .search_tree_manager
        .default_tree()
        .overlapping_tree_entries(board, &search_box, -1, &[])
    {
        let other = &entry.item;

        if !other.is_drill_item()
            || Some(other.id) == self_id
            || other.last_layer(board) < from_layer
            || other.first_layer(board) > to_layer
        {
            continue;
        }

        let Some(other_padstack) = other.padstack(board) else {
            continue;
        };

        if !has_hole(other_padstack) || ignore.is_some_and(|i| i.contains(&other.id)) {
            continue;
        }

        let Some(other_center) = other.drill_center(board) else {
            continue;
        };

        let gap = gap(
            center,
            radius,
            other_center.to_float(),
            other_padstack.drill_radius(),
        );

        if gap < minimum && !found(other, gap) {
            return;
        }
    }
}
