// ported from: rules/HoleSpacing.java

use rustc_hash::FxHashMap;

use oxitrace_geometry::FloatPoint;

use crate::datastructures::min_area_tree::DRILL_MASK;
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

    let probe = Probe {
        center: location.to_float(),
        radius: padstack.drill_radius(),
        layers: (padstack.from_layer(), padstack.to_layer()),
        minimum: f64::from(minimum),
        self_id,
        ignore,
    };

    let mut checked = FxHashMap::default();

    !board.search_tree_manager.default_tree().any_overlapping_item(
        board,
        &probe.search_box(board),
        DRILL_MASK,
        |other| {
            *checked
                .entry(other.id)
                .or_insert_with(|| probe.gap(board, other).is_some())
        },
    )
}

pub fn too_close(
    board: &crate::facade::BasicBoard,
    center: FloatPoint,
    radius: f64,
    layers: (i32, i32),
    minimum: f64,
    self_id: i32,
) -> Vec<(std::sync::Arc<crate::items::Item>, f64)> {
    let probe = Probe {
        center,
        radius,
        layers,
        minimum,
        self_id: Some(self_id),
        ignore: None,
    };

    board
        .search_tree_manager
        .default_tree()
        .overlapping_tree_entries(board, &probe.search_box(board), -1, &[])
        .into_iter()
        .filter_map(|entry| {
            probe
                .gap(board, &entry.item)
                .map(|gap| (entry.item, gap))
        })
        .collect()
}

struct Probe<'a> {
    center: FloatPoint,
    radius: f64,
    layers: (i32, i32),
    minimum: f64,
    self_id: Option<i32>,
    ignore: Option<&'a [i32]>,
}

impl Probe<'_> {
    fn search_box(&self, board: &crate::facade::BasicBoard) -> oxitrace_geometry::TileShape {
        let max_other_drill = board
            .library
            .padstacks
            .as_ref()
            .map_or(0.0, |p| p.max_drill_radius());
        let reach = (self.radius + self.minimum + max_other_drill).ceil() as i32 + 1;
        let c = self.center.round();

        oxitrace_geometry::TileShape::Box(oxitrace_geometry::IntBox::new(
            c.x - reach,
            c.y - reach,
            c.x + reach,
            c.y + reach,
        ))
    }

    fn gap(&self, board: &crate::facade::BasicBoard, other: &crate::items::Item) -> Option<f64> {
        let (from_layer, to_layer) = self.layers;

        if !other.is_drill_item()
            || Some(other.id) == self.self_id
            || other.last_layer(board) < from_layer
            || other.first_layer(board) > to_layer
        {
            return None;
        }

        let other_padstack = other.padstack(board)?;

        if !has_hole(other_padstack) || self.ignore.is_some_and(|i| i.contains(&other.id)) {
            return None;
        }

        let other_center = other.drill_center(board)?;
        let gap = gap(
            self.center,
            self.radius,
            other_center.to_float(),
            other_padstack.drill_radius(),
        );

        (gap < self.minimum).then_some(gap)
    }
}
