// ported from: board/model/structure/BoardOutline.java

use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

use rustc_hash::FxHashMap;

use oxitrace_geometry::{
    FloatLine, FloatPoint, IntBox, Point, Polyline, PolylineArea, PolylineShape, PolylineShapeOps,
    RegularTileShape, Shape, TileShape,
};

use crate::facade::BasicBoard;
use crate::items::Item;

const HALF_WIDTH: i32 = 100;
const MAX_LINE_SLICES: f64 = 256.0;

#[derive(Clone, Debug, PartialEq, Eq)]
struct EdgeWindow {
    bounds: IntBox,
    layer: i32,
    nets: Vec<i32>,
}

#[derive(Clone, Debug, Default)]
struct SliceCache {
    line_slices: Option<Vec<usize>>,
    slice_tolerance: i32,
    edge_windows: Option<Vec<EdgeWindow>>,
    line_cuts: Vec<Option<Vec<i32>>>,
    line_cut_along_x: Vec<bool>,
    piece_windows: Option<Vec<Option<Vec<usize>>>>,
    line_slice_total: Option<usize>,
    keepout_tiles: Option<Vec<TileShape>>,
}

#[derive(Clone, Debug)]
struct PinGeometry {
    center: Option<Point>,
    shapes: Vec<Option<Shape>>,
    edge_pin: bool,
    gaps: Vec<f64>,
}

#[derive(Debug)]
pub struct BoardOutline {
    pub shapes: Vec<PolylineShape>,
    keepout_outside: bool,
    edge_pin_nets_cross: bool,
    edge_pin_nets: BTreeSet<i32>,
    cache: Mutex<SliceCache>,
    pin_geometry: Mutex<FxHashMap<i32, PinGeometry>>,
}

impl Clone for BoardOutline {
    fn clone(&self) -> Self {
        BoardOutline {
            shapes: self.shapes.clone(),
            keepout_outside: self.keepout_outside,
            edge_pin_nets_cross: self.edge_pin_nets_cross,
            edge_pin_nets: self.edge_pin_nets.clone(),
            cache: Mutex::new(self.cache().clone()),
            pin_geometry: Mutex::new(
                self.pin_geometry
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone(),
            ),
        }
    }
}

impl BoardOutline {
    pub fn new(shapes: Vec<PolylineShape>) -> BoardOutline {
        BoardOutline {
            shapes,
            keepout_outside: false,
            edge_pin_nets_cross: false,
            edge_pin_nets: BTreeSet::new(),
            cache: Mutex::new(SliceCache::default()),
            pin_geometry: Mutex::new(FxHashMap::default()),
        }
    }

    fn cache(&self) -> MutexGuard<'_, SliceCache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn half_width(&self) -> i32 {
        HALF_WIDTH
    }

    pub fn tile_shape_count(&self, item: &Item, board: &BasicBoard) -> usize {
        let per_layer = if self.keepout_outside {
            self.keepout_tiles(board).len()
        } else {
            self.line_slice_count(item, board)
        };

        per_layer * board.layer_structure.layers.len()
    }

    pub fn keepout_outside(&self) -> bool {
        self.keepout_outside
    }

    pub fn edge_pin_nets_cross(&self) -> bool {
        self.edge_pin_nets_cross
    }

    pub(crate) fn set_keepout(
        &mut self,
        keepout_outside: bool,
        edge_pin_nets_cross: bool,
        edge_pin_nets: BTreeSet<i32>,
    ) {
        self.keepout_outside = keepout_outside;
        self.edge_pin_nets_cross = edge_pin_nets_cross;
        self.edge_pin_nets = edge_pin_nets;
        self.reset_slices();
    }

    pub fn is_trace_obstacle(&self, net_number: i32) -> bool {
        !((self.edge_pin_nets_cross || self.keepout_outside)
            && net_number > 0
            && self.edge_pin_nets.contains(&net_number))
    }

    pub fn edge_pin_nets(&self, board: &BasicBoard) -> BTreeSet<i32> {
        board
            .pins()
            .into_iter()
            .filter(|pin| self.is_edge_pin(pin, board))
            .flat_map(|pin| pin.net_numbers.clone())
            .collect()
    }

    pub fn keepout_tiles(&self, board: &BasicBoard) -> Vec<TileShape> {
        if let Some(tiles) = &self.cache().keepout_tiles {
            return tiles.clone();
        }

        let border = PolylineShape::Tile(TileShape::Box(board.bounding_box));
        let area = PolylineArea::new(border, self.shapes.clone());
        let tiles = area.split_to_convex().map_or_else(Vec::new, |convex| {
            TileShape::split_to_tight_octagons(convex, f64::from(self.slice_tolerance(board)))
        });
        self.cache().keepout_tiles = Some(tiles.clone());

        tiles
    }

    pub fn shape_layer(&self, item: &Item, board: &BasicBoard, index: usize) -> i32 {
        let shape_count = self.tile_shape_count(item, board);

        if shape_count == 0 {
            return 0;
        }

        (index * board.layer_structure.layers.len() / shape_count) as i32
    }

    pub fn bounding_box(&self) -> IntBox {
        self.shapes
            .iter()
            .fold(IntBox::EMPTY, |result, s| result.union(&s.bounding_box()))
    }

    pub fn line_count(&self) -> usize {
        self.shapes
            .iter()
            .map(PolylineShapeOps::border_line_count)
            .sum()
    }

    pub fn contains(&self, point: &Point) -> bool {
        self.shapes.iter().any(|s| s.contains(point))
    }

    pub fn contains_float(&self, point: FloatPoint) -> bool {
        self.shapes.iter().any(|s| s.contains_float(point))
    }

    pub fn line_shape(&self, line_index: usize, half_width: i32) -> Option<TileShape> {
        let mut index = line_index;

        for shape in &self.shapes {
            let count = shape.border_line_count();

            if index < count {
                let lines = vec![
                    shape.border_line((index + count - 1) % count),
                    shape.border_line(index),
                    shape.border_line((index + 1) % count),
                ];

                return Polyline::from_lines(lines).offset_shape(half_width, 0);
            }

            index -= count;
        }

        None
    }

    fn line_slices(&self, item: &Item, board: &BasicBoard, line_index: usize) -> usize {
        if self.cache().line_slices.is_none() {
            let tolerance = f64::from(self.slice_tolerance(board));
            let mut slices: Vec<usize> = (0..self.line_count())
                .map(|i| {
                    let excess = self
                        .line_shape(i, HALF_WIDTH)
                        .map_or(0.0, |s| s.bounding_octagon_excess());

                    (excess / tolerance).ceil().clamp(1.0, MAX_LINE_SLICES) as usize
                })
                .collect();
            let windows = self.compute_edge_windows(item, board);
            self.cut_at_edge_windows(&mut slices, windows);
            self.cache().line_slices = Some(slices);
        }

        self.cache()
            .line_slices
            .as_ref()
            .map_or(0, |s| s[line_index])
    }

    pub fn exempts_piece(
        &self,
        item: &Item,
        board: &BasicBoard,
        shape_index: usize,
        net_number: i32,
    ) -> bool {
        if net_number <= 0 || self.keepout_outside {
            return false;
        }

        let per_layer = self.line_slice_count(item, board);
        let cache = self.cache();
        let (Some(piece_windows), Some(edge_windows)) = (&cache.piece_windows, &cache.edge_windows)
        else {
            return false;
        };

        if per_layer == 0 {
            return false;
        }

        let layer = (shape_index / per_layer) as i32;
        let Some(Some(windows)) = piece_windows.get(shape_index % per_layer) else {
            return false;
        };

        windows.iter().any(|&w| {
            let window = &edge_windows[w];

            window.layer == layer && window.nets.contains(&net_number)
        })
    }

    pub fn exempts_trace(
        &self,
        item: &Item,
        board: &BasicBoard,
        shape_index: usize,
        net_numbers: &[i32],
    ) -> bool {
        !net_numbers.is_empty()
            && net_numbers
                .iter()
                .all(|&net| !item.is_trace_obstacle_at(board, net, shape_index))
    }

    pub fn line_slice_count(&self, item: &Item, board: &BasicBoard) -> usize {
        let cached = {
            let cache = self.cache();

            if cache.line_slices.is_some() {
                cache.line_slice_total
            } else {
                None
            }
        };

        if let Some(total) = cached {
            return total;
        }

        let total = (0..self.line_count())
            .map(|i| self.line_slices(item, board, i))
            .sum();
        self.cache().line_slice_total = Some(total);

        total
    }

    fn cut_at_edge_windows(&self, slices: &mut [usize], windows: Vec<EdgeWindow>) {
        let mut line_cuts = vec![None; slices.len()];
        let mut line_cut_along_x = vec![false; slices.len()];

        if windows.is_empty() {
            let mut cache = self.cache();
            cache.edge_windows = Some(windows);
            cache.line_cuts = line_cuts;
            cache.line_cut_along_x = line_cut_along_x;
            cache.piece_windows = None;

            return;
        }

        let mut pieces: Vec<Option<Vec<usize>>> = Vec::new();

        for (i, slice) in slices.iter_mut().enumerate() {
            let Some(base) = self.line_shape(i, HALF_WIDTH) else {
                pieces.extend((0..*slice).map(|_| None));

                continue;
            };
            let bounds = base.bounding_box();
            let along_x = bounds.width() >= bounds.height();
            let low = if along_x { bounds.ll.x } else { bounds.ll.y };
            let high = if along_x { bounds.ur.x } else { bounds.ur.y };
            let mut cuts = BTreeSet::new();

            for window in &windows {
                if !window.bounds.intersects(&bounds)
                    || base
                        .intersection_with_simplify(&TileShape::Box(window.bounds))
                        .dimension()
                        < 2
                {
                    continue;
                }

                cuts.insert(if along_x {
                    window.bounds.ll.x
                } else {
                    window.bounds.ll.y
                });
                cuts.insert(if along_x {
                    window.bounds.ur.x
                } else {
                    window.bounds.ur.y
                });
            }

            cuts.retain(|&c| c > low && c < high);

            if cuts.is_empty() {
                pieces.extend((0..*slice).map(|_| None));

                continue;
            }

            let extent = i64::from(high) - i64::from(low);

            for k in 1..*slice {
                cuts.insert((i64::from(low) + extent * k as i64 / *slice as i64) as i32);
            }

            let cut_array: Vec<i32> = cuts.into_iter().collect();
            *slice = cut_array.len() + 1;

            for k in 0..=cut_array.len() {
                let from = if k == 0 { low } else { cut_array[k - 1] };
                let to = if k == cut_array.len() {
                    high
                } else {
                    cut_array[k]
                };
                let slab = slab_box(along_x, &bounds, from, to);
                let piece = base.intersection_with_simplify(&TileShape::Box(slab));
                let mut inside = Vec::new();

                if !piece.is_empty() && piece.dimension() >= 2 {
                    let piece_box = piece.bounding_box();

                    for (w, window) in windows.iter().enumerate() {
                        if RegularTileShape::Box(window.bounds)
                            .contains(&RegularTileShape::Box(piece_box))
                        {
                            inside.push(w);
                        }
                    }
                }

                pieces.push((!inside.is_empty()).then_some(inside));
            }

            line_cuts[i] = Some(cut_array);
            line_cut_along_x[i] = along_x;
        }

        let mut cache = self.cache();
        cache.edge_windows = Some(windows);
        cache.line_cuts = line_cuts;
        cache.line_cut_along_x = line_cut_along_x;
        cache.piece_windows = Some(pieces);
    }

    pub fn split_line(
        &self,
        item: &Item,
        board: &BasicBoard,
        line_index: usize,
        line_shape: Option<&TileShape>,
        widening: i32,
    ) -> Vec<Option<TileShape>> {
        let count = self.line_slices(item, board, line_index);
        let Some(line_shape) = line_shape else {
            return vec![None; count];
        };
        let (cuts, along_x) = {
            let cache = self.cache();

            (
                cache.line_cuts.get(line_index).cloned().flatten(),
                cache
                    .line_cut_along_x
                    .get(line_index)
                    .copied()
                    .unwrap_or(false),
            )
        };
        let Some(cuts) = cuts else {
            return line_shape
                .split_into_slices(count as i32)
                .into_iter()
                .map(Some)
                .collect();
        };
        let bounds = line_shape.bounding_box();
        let low = if along_x { bounds.ll.x } else { bounds.ll.y };
        let high = if along_x { bounds.ur.x } else { bounds.ur.y };

        (0..count)
            .map(|k| {
                let from = if k == 0 {
                    low
                } else {
                    low.max(cuts[k - 1] - widening)
                };
                let to = if k == cuts.len() {
                    high
                } else {
                    high.min(cuts[k] + widening)
                };
                let piece = (to > from).then(|| {
                    line_shape.intersection_with_simplify(&TileShape::Box(slab_box(
                        along_x, &bounds, from, to,
                    )))
                });

                match piece {
                    Some(p) if !p.is_empty() && p.dimension() >= 2 => Some(p),
                    _ => Some(line_shape.clone()),
                }
            })
            .collect()
    }

    fn compute_edge_windows(&self, item: &Item, board: &BasicBoard) -> Vec<EdgeWindow> {
        let mut result = Vec::new();

        if self.keepout_outside {
            return result;
        }

        for pin in board.pins() {
            let nets: Vec<i32> = pin.net_numbers.iter().copied().filter(|&n| n > 0).collect();

            if nets.is_empty() {
                continue;
            }

            let first_layer = pin.first_layer(board);
            let geometry = self.pin_geometry(&pin, board);

            for (index, shape) in geometry.shapes.iter().enumerate() {
                let Some(shape) = shape else {
                    continue;
                };

                if shape.is_empty() || !shape.is_bounded() {
                    continue;
                }

                let layer = first_layer + index as i32;
                let gap = if geometry.edge_pin {
                    -1.0
                } else {
                    geometry.gaps[index]
                };
                let mut margin = 0;
                let mut window_nets = Vec::new();

                for &net in &nets {
                    let clearance = Self::outline_clearance_for_net(item, board, net, layer);

                    if clearance < 0 {
                        continue;
                    }

                    if geometry.edge_pin || gap < f64::from(clearance) {
                        window_nets.push(net);
                        margin = margin
                            .max(clearance + board.rules.trace_half_width(net, layer) + HALF_WIDTH);
                    }
                }

                if window_nets.is_empty() {
                    continue;
                }

                result.push(EdgeWindow {
                    bounds: shape.bounding_box().offset(f64::from(margin)),
                    layer,
                    nets: window_nets,
                });
            }
        }

        result
    }

    pub fn needs_edge_window(&self, item: &Item, board: &BasicBoard, pin: &Item) -> bool {
        let geometry = self.pin_geometry(pin, board);

        if geometry.edge_pin {
            return true;
        }

        let nets: Vec<i32> = pin.net_numbers.iter().copied().filter(|&n| n > 0).collect();

        if nets.is_empty() {
            return false;
        }

        let first_layer = pin.first_layer(board);

        for (index, shape) in geometry.shapes.iter().enumerate() {
            let Some(shape) = shape else {
                continue;
            };

            if shape.is_empty() || !shape.is_bounded() {
                continue;
            }

            let layer = first_layer + index as i32;
            let gap = geometry.gaps[index];

            for &net in &nets {
                let clearance = Self::outline_clearance_for_net(item, board, net, layer);

                if clearance >= 0 && gap < f64::from(clearance) {
                    return true;
                }
            }
        }

        false
    }

    fn outline_clearance_for_net(
        item: &Item,
        board: &BasicBoard,
        net_number: i32,
        layer: i32,
    ) -> i32 {
        let Some(net) = board.rules.nets.get(net_number) else {
            return -1;
        };
        let trace_class = board
            .rules
            .net_classes
            .get(net.net_class())
            .trace_clearance_class();

        board
            .rules
            .clearance_matrix
            .value(item.clearance_class as i32, trace_class, layer, false)
    }

    fn pin_geometry(&self, pin: &Item, board: &BasicBoard) -> PinGeometry {
        let first_layer = pin.first_layer(board);
        let center = pin.drill_center_point(board);
        let shapes: Vec<Option<Shape>> = (first_layer..=pin.last_layer(board))
            .map(|layer| pin.drill_shape(board, (layer - first_layer) as usize))
            .collect();
        let mut known = self
            .pin_geometry
            .lock()
            .unwrap_or_else(PoisonError::into_inner);

        if let Some(geometry) = known.get(&pin.id)
            && geometry.center == center
            && geometry.shapes == shapes
        {
            return geometry.clone();
        }

        let edge_pin = self.is_edge_pin(pin, board);
        let gaps = shapes
            .iter()
            .map(|shape| match shape {
                Some(shape) if !edge_pin => self.shape_gap(shape),
                _ => f64::INFINITY,
            })
            .collect();
        let geometry = PinGeometry {
            center,
            shapes,
            edge_pin,
            gaps,
        };
        known.insert(pin.id, geometry.clone());

        geometry
    }

    pub fn is_edge_pin(&self, pin: &Item, board: &BasicBoard) -> bool {
        if let Some(center) = pin.drill_center_point(board)
            && !self.contains(&center)
        {
            return true;
        }

        for layer in pin.first_layer(board)..=pin.last_layer(board) {
            if let Some(Shape::Tile(tile)) =
                pin.drill_shape(board, (layer - pin.first_layer(board)) as usize)
            {
                for c in 0..tile.border_line_count() {
                    if !self.contains(&tile.corner(c)) {
                        return true;
                    }
                }
            }
        }

        false
    }

    pub fn minimum_pin_gap(&self, board: &BasicBoard) -> f64 {
        let mut result = f64::INFINITY;

        for pin in board.pins() {
            let first_layer = pin.first_layer(board);

            for layer in first_layer..=pin.last_layer(board) {
                let Some(shape) = pin.drill_shape(board, (layer - first_layer) as usize) else {
                    continue;
                };
                result = result.min(self.corner_gap(&shape));

                if result <= 0.0 {
                    return 0.0;
                }
            }
        }

        result
    }

    fn shape_gap(&self, pad_shape: &Shape) -> f64 {
        if pad_shape.is_empty() || !pad_shape.is_bounded() {
            return f64::INFINITY;
        }

        if let Shape::Circle(circle) = pad_shape {
            return (self.distance_to_outline(circle.center.to_float()) - f64::from(circle.radius))
                .max(0.0);
        }

        self.corner_gap(pad_shape)
    }

    fn corner_gap(&self, pad_shape: &Shape) -> f64 {
        let mut result = f64::INFINITY;

        if pad_shape.is_empty() || !pad_shape.is_bounded() {
            return result;
        }

        match pad_shape {
            Shape::Tile(t) => {
                for c in 0..t.border_line_count() {
                    result = result.min(self.distance_to_outline(t.corner_approx(c)));
                }
            }
            Shape::Polygon(p) => {
                for c in 0..p.border_line_count() {
                    result = result.min(self.distance_to_outline(p.corner_approx(c)));
                }
            }
            Shape::Circle(_) => {
                let bounds = pad_shape.bounding_box();

                for c in 0..4 {
                    result = result.min(self.distance_to_outline(bounds.corner(c).to_float()));
                }
            }
        }

        result
    }

    fn distance_to_outline(&self, point: FloatPoint) -> f64 {
        if !self.contains_float(point) {
            return 0.0;
        }

        let mut result = f64::INFINITY;

        for shape in &self.shapes {
            let corner_count = shape.border_line_count();

            for i in 0..corner_count {
                let from = shape.corner(i).to_float();
                let to = shape.corner((i + 1) % corner_count).to_float();
                result = result.min(FloatLine::new(from, to).segment_distance(point));
            }
        }

        result
    }

    fn slice_tolerance(&self, board: &BasicBoard) -> i32 {
        let current = self.cache().slice_tolerance;

        if current != 0 {
            return current;
        }

        let tolerance = Self::current_slice_tolerance(board);
        self.cache().slice_tolerance = tolerance;

        tolerance
    }

    fn current_slice_tolerance(board: &BasicBoard) -> i32 {
        HALF_WIDTH.max(board.rules.min_net_class_trace_half_width())
    }

    pub(crate) fn slices_up_to_date(&self, item: &Item, board: &BasicBoard) -> bool {
        let cache = self.cache();

        if cache.line_slices.is_none() || cache.slice_tolerance == 0 {
            return true;
        }

        cache.slice_tolerance == Self::current_slice_tolerance(board)
            && cache.edge_windows.as_ref() == Some(&self.compute_edge_windows(item, board))
    }

    pub(crate) fn reset_slices(&self) {
        *self.cache() = SliceCache::default();
    }
}

fn slab_box(along_x: bool, bounds: &IntBox, from: i32, to: i32) -> IntBox {
    if along_x {
        IntBox::new(from, bounds.ll.y, to, bounds.ur.y)
    } else {
        IntBox::new(bounds.ll.x, from, bounds.ur.x, to)
    }
}

impl BoardOutline {
    pub fn blocks_nets(&self, item: &Item, net_numbers: &[i32]) -> bool {
        net_numbers.is_empty() || net_numbers.iter().any(|&n| item.is_trace_obstacle(n))
    }

    pub fn blocks_trace_at(
        &self,
        item: &Item,
        board: &BasicBoard,
        trace_shape: &TileShape,
        layer: i32,
        net_numbers: &[i32],
        clearance_class: i32,
    ) -> bool {
        if !self.blocks_nets(item, net_numbers) {
            return false;
        }

        if self.line_slice_count(item, board) == 0 || self.cache().piece_windows.is_none() {
            return true;
        }

        let mut reached = false;

        for entry in board
            .search_tree_manager
            .default_tree()
            .overlapping_tree_entries_with_clearance(
                board,
                trace_shape,
                layer,
                &[],
                clearance_class,
            )
        {
            if entry.item.id != item.id {
                continue;
            }

            reached = true;

            if !self.exempts_trace(item, board, entry.shape_index, net_numbers) {
                return true;
            }
        }

        !reached
    }
}
