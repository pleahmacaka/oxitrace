// ported from: autoroute/plane/FastPlaneConnectivityGrid.java

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use oxitrace_geometry::java::round;
use oxitrace_geometry::{Area, IntBox, IntPoint, Point, PolylineShapeOps, TileShape};

use crate::facade::BasicBoard;
use crate::items::{Item, ItemKind, ItemSet};

const MAX_GRID_DIM: i32 = 512;
const MIN_CELL_SIZE: i32 = 100;
const DEFAULT_CELL_SIZE: i32 = 1_000;
const SEED_UNKNOWN: i32 = -2;
const SEED_NONE: i32 = -1;

#[derive(Debug, Default)]
pub struct PlaneFractureResult {
    pub island_items: Vec<Vec<Arc<Item>>>,
    pub trace_end_islands: HashMap<i32, [Vec<i32>; 2]>,
}

impl PlaneFractureResult {
    fn single(items: Vec<Arc<Item>>, trace_end_islands: HashMap<i32, [Vec<i32>; 2]>) -> Self {
        PlaneFractureResult {
            island_items: vec![items],
            trace_end_islands,
        }
    }

    pub fn is_fractured(&self) -> bool {
        self.island_items.len() > 1
    }

    pub fn end_islands(&self, trace_id: i32, first: bool) -> Option<&[i32]> {
        self.trace_end_islands
            .get(&trace_id)
            .map(|ends| ends[usize::from(!first)].as_slice())
    }

    pub fn island_contains(&self, island: i32, item_id: i32) -> bool {
        usize::try_from(island)
            .ok()
            .and_then(|i| self.island_items.get(i))
            .is_some_and(|items| items.iter().any(|i| i.id == item_id))
    }

    pub fn islands_of(&self, item_id: i32) -> Vec<i32> {
        (0..self.island_items.len() as i32)
            .filter(|&i| self.island_contains(i, item_id))
            .collect()
    }
}

#[derive(Clone, Copy)]
enum Mask {
    Copper,
    Obstacle,
}

struct Grid {
    origin_x: i32,
    origin_y: i32,
    cell_size: i32,
    cols: i32,
    rows: i32,
    words_per_row: i32,
    copper: Vec<u64>,
    obstacle: Vec<u64>,
    visited: Vec<u64>,
    island_of_cell: Vec<i32>,
    queue: Vec<i32>,
}

fn fill_keepout(clearance: f64) -> f64 {
    clearance.max(0.0)
}

fn to_int_point(p: &Point) -> IntPoint {
    match p {
        Point::Int(ip) => *ip,
        _ => p.to_float().round(),
    }
}

fn box_contains(b: &IntBox, p: IntPoint) -> bool {
    TileShape::Box(*b).contains(&Point::Int(p))
}

pub fn evaluate_fracture(board: &BasicBoard, ca: &Item, contacts: &ItemSet) -> PlaneFractureResult {
    let items: Vec<Arc<Item>> = contacts.values().cloned().collect();

    if items.is_empty() {
        return PlaneFractureResult::default();
    }

    if items.len() <= 1 {
        return PlaneFractureResult::single(items, HashMap::new());
    }

    let Some(obstacle_area) = ca.obstacle_area() else {
        return PlaneFractureResult::single(items, HashMap::new());
    };
    let layer = obstacle_area.layer;
    let area = obstacle_area.area(ca, board);
    let bbox = ca.bounding_box(board);
    let clearance_class = ca.clearance_class as i32;
    let mut base_clearance =
        f64::from(board.clearance_value(clearance_class, clearance_class, layer));

    if base_clearance <= 0.0 {
        base_clearance = f64::from(DEFAULT_CELL_SIZE);
    }

    let max_clearance = base_clearance.max(f64::from(
        board
            .rules
            .clearance_matrix
            .max_value(clearance_class, layer),
    ));
    let inflate = fill_keepout(max_clearance).ceil() as i32;
    let query = IntBox::new(
        bbox.ll.x - inflate,
        bbox.ll.y - inflate,
        bbox.ur.x + inflate,
        bbox.ur.y + inflate,
    );
    let max_dim = bbox.width().max(bbox.height());
    let mut desired_cell = i64::from(MIN_CELL_SIZE).max(round(base_clearance / 2.0)) as i32;

    if max_dim > 0 && max_dim / 64 < desired_cell {
        desired_cell = MIN_CELL_SIZE.max(max_dim / 64);
    }

    let mut grid = Grid::new(&bbox, desired_cell);

    if let Some(area) = area {
        grid.rasterize_conduction_area(area);
    }

    let half_cell = (f64::from(grid.cell_size) + 1.0) / 2.0;
    let mut has_foreign_obstacles = false;

    for item in board
        .overlapping_objects(&TileShape::Box(query), layer)
        .values()
    {
        if item.id == ca.id || !item.shares_layer(ca, board) || item.shares_net(ca) {
            continue;
        }

        if let ItemKind::ConductionArea(c) = &item.kind
            && !c.is_obstacle
        {
            continue;
        }

        has_foreign_obstacles = true;
        let raw_clearance =
            f64::from(board.clearance_value(clearance_class, item.clearance_class as i32, layer));
        let clearance = fill_keepout(raw_clearance);

        match &item.kind {
            ItemKind::PolylineTrace(trace) => {
                let radius = round(f64::from(trace.half_width) + clearance) as i32;
                let corners = trace.polyline.corners();

                for pair in corners.windows(2) {
                    let p1 = to_int_point(&pair[0]);
                    let p2 = to_int_point(&pair[1]);
                    grid.rasterize_thick_segment(p1.x, p1.y, p2.x, p2.y, radius);
                }
            }
            ItemKind::Pin(_) | ItemKind::Via(_) => {
                let Some(center) = item.drill_center_point(board) else {
                    continue;
                };
                let center = to_int_point(&center);
                let item_box = item.bounding_box(board);
                let radius =
                    round(f64::from(item_box.width().max(item_box.height())) / 2.0 + clearance)
                        as i32;
                grid.rasterize_thick_segment(center.x, center.y, center.x, center.y, radius);
            }
            ItemKind::BoardOutline(_) => {
                grid.rasterize_item_shapes(board, item, layer, raw_clearance + half_cell);
            }
            _ if item.obstacle_area().is_some() => {
                grid.rasterize_item_shapes(board, item, layer, clearance + half_cell);
            }
            _ => {}
        }
    }

    if !has_foreign_obstacles && area.is_none_or(|a| a.holes().is_empty()) {
        return PlaneFractureResult::single(items, HashMap::new());
    }

    grid.partition_items_by_island(board, area, items)
}

fn item_location(board: &BasicBoard, item: &Item, area: Option<&Area>) -> Option<IntPoint> {
    if item.is_drill_item() {
        let center = to_int_point(&item.drill_center_point(board)?);

        if let Some(area) = area
            && !area.contains(&Point::Int(center))
        {
            let b = item.bounding_box(board);
            let corners = [
                b.ll,
                b.ur,
                IntPoint::new(b.ll.x, b.ur.y),
                IntPoint::new(b.ur.x, b.ll.y),
            ];

            if let Some(corner) = corners.into_iter().find(|c| area.contains(&Point::Int(*c))) {
                return Some(corner);
            }
        }

        return Some(center);
    }

    let trace = item.trace()?;

    if let Some(area) = area {
        let first = trace.first_corner();
        let last = trace.last_corner();

        if area.contains(&first) {
            return Some(to_int_point(&first));
        }

        if area.contains(&last) {
            return Some(to_int_point(&last));
        }

        if let Some(corner) = trace.polyline.corners().iter().find(|c| area.contains(c)) {
            return Some(to_int_point(corner));
        }
    }

    Some(to_int_point(&trace.first_corner()))
}

fn drill_item_at<'a>(
    board: &BasicBoard,
    point: &Point,
    islands_of_item: &'a HashMap<i32, (Arc<Item>, Vec<i32>)>,
) -> Option<&'a Vec<i32>> {
    let mut centred: Option<i32> = None;
    let mut containing: Option<i32> = None;
    let p = to_int_point(point);

    for (item, _) in islands_of_item.values() {
        if !item.is_drill_item() {
            continue;
        }

        if item.drill_center_point(board).as_ref() == Some(point) {
            if centred.is_none_or(|c| item.id < c) {
                centred = Some(item.id);
            }
        } else if box_contains(&item.bounding_box(board), p)
            && containing.is_none_or(|c| item.id < c)
        {
            containing = Some(item.id);
        }
    }

    centred
        .or(containing)
        .and_then(|id| islands_of_item.get(&id).map(|(_, islands)| islands))
}

impl Grid {
    fn new(bbox: &IntBox, requested_cell_size: i32) -> Grid {
        let width = (bbox.ur.x - bbox.ll.x).max(1);
        let height = (bbox.ur.y - bbox.ll.y).max(1);
        let max_allowed_cell = (width.min(height) / 2).max(1);
        let mut cell_size = requested_cell_size.min(max_allowed_cell).max(1);
        let mut c = (width + cell_size - 1) / cell_size + 1;
        let mut r = (height + cell_size - 1) / cell_size + 1;

        if c > MAX_GRID_DIM || r > MAX_GRID_DIM {
            let max_dim = f64::from(width.max(height));
            cell_size = (max_dim / f64::from(MAX_GRID_DIM - 2)).ceil() as i32;
            c = (width + cell_size - 1) / cell_size + 1;
            r = (height + cell_size - 1) / cell_size + 1;
        }

        let cols = c.min(MAX_GRID_DIM);
        let rows = r.min(MAX_GRID_DIM);
        let words_per_row = (cols + 63) / 64;
        let total_words = (rows * words_per_row) as usize;
        let total_cells = (cols * rows) as usize;

        Grid {
            origin_x: bbox.ll.x,
            origin_y: bbox.ll.y,
            cell_size,
            cols,
            rows,
            words_per_row,
            copper: vec![0; total_words],
            obstacle: vec![0; total_words],
            visited: vec![0; total_words],
            island_of_cell: vec![-1; total_cells],
            queue: vec![0; total_cells],
        }
    }

    fn mask_mut(&mut self, mask: Mask) -> &mut Vec<u64> {
        match mask {
            Mask::Copper => &mut self.copper,
            Mask::Obstacle => &mut self.obstacle,
        }
    }

    fn word_index(&self, row: i32, col: i32) -> usize {
        (row * self.words_per_row + (col >> 6)) as usize
    }

    fn cell_center_x(&self, col: i32) -> i32 {
        self.origin_x + col * self.cell_size + self.cell_size / 2
    }

    fn cell_center_y(&self, row: i32) -> i32 {
        self.origin_y + row * self.cell_size + self.cell_size / 2
    }

    fn col_range(&self, low_x: i32, high_x: i32) -> (i32, i32) {
        (
            ((low_x - self.origin_x) / self.cell_size).max(0),
            ((high_x - self.origin_x) / self.cell_size).min(self.cols - 1),
        )
    }

    fn row_range(&self, low_y: i32, high_y: i32) -> (i32, i32) {
        (
            ((low_y - self.origin_y) / self.cell_size).max(0),
            ((high_y - self.origin_y) / self.cell_size).min(self.rows - 1),
        )
    }

    fn clamped_cell(&self, x: f64, origin: i32, count: i32) -> i32 {
        ((x - f64::from(origin)) / f64::from(self.cell_size))
            .floor()
            .clamp(0.0, f64::from(count - 1)) as i32
    }

    fn is_conductive(&self, col: i32, row: i32) -> bool {
        if col < 0 || col >= self.cols || row < 0 || row >= self.rows {
            return false;
        }

        let word = self.word_index(row, col);
        let bit = 1u64 << (col & 63);

        self.copper[word] & bit != 0 && self.obstacle[word] & bit == 0
    }

    fn set_bit(&mut self, mask: Mask, row: i32, col: i32) {
        if col >= 0 && col < self.cols && row >= 0 && row < self.rows {
            let word = self.word_index(row, col);
            self.mask_mut(mask)[word] |= 1u64 << (col & 63);
        }
    }

    fn set_row_span(&mut self, mask: Mask, row: i32, start_col: i32, end_col: i32) {
        if row < 0
            || row >= self.rows
            || start_col > end_col
            || start_col >= self.cols
            || end_col < 0
        {
            return;
        }

        let s = start_col.max(0);
        let e = end_col.min(self.cols - 1);
        let start_word = self.word_index(row, s);
        let end_word = self.word_index(row, e);
        let start_bit = s & 63;
        let end_bit = e & 63;
        let words = self.mask_mut(mask);

        if start_word == end_word {
            words[start_word] |= (u64::MAX >> (63 - (end_bit - start_bit))) << start_bit;
        } else {
            words[start_word] |= u64::MAX << start_bit;

            for w in &mut words[start_word + 1..end_word] {
                *w = u64::MAX;
            }

            words[end_word] |= u64::MAX >> (63 - end_bit);
        }
    }

    fn rasterize_tile(&mut self, mask: Mask, tile: &TileShape, int_box: bool) -> bool {
        let b = tile.bounding_box();
        let (start_col, end_col) = self.col_range(b.ll.x, b.ur.x);
        let (start_row, end_row) = self.row_range(b.ll.y, b.ur.y);

        if start_col > end_col || start_row > end_row {
            return true;
        }

        let mut marked = false;

        if int_box {
            for r in start_row..=end_row {
                self.set_row_span(mask, r, start_col, end_col);
                marked = true;
            }

            return marked;
        }

        for r in start_row..=end_row {
            let cell_y = self.cell_center_y(r);
            let inside =
                |c| tile.contains(&Point::Int(IntPoint::new(self.cell_center_x(c), cell_y)));

            // a tile is convex, so the cells it contains in one row form a single span
            let Some(first) = (start_col..=end_col).find(|&c| inside(c)) else {
                continue;
            };
            let last = (first..=end_col)
                .rev()
                .find(|&c| inside(c))
                .unwrap_or(first);

            self.set_row_span(mask, r, first, last);
            marked = true;
        }

        marked
    }

    fn rasterize_conduction_area(&mut self, area: &Area) {
        let Some(pieces) = area.split_to_convex() else {
            return;
        };

        for tile in &pieces {
            if self.rasterize_tile(Mask::Copper, tile, tile.is_int_box()) {
                continue;
            }

            for corner in tile.corner_approx_arr() {
                let c = self.clamped_cell(corner.x, self.origin_x, self.cols);
                let r = self.clamped_cell(corner.y, self.origin_y, self.rows);
                self.set_bit(Mask::Copper, r, c);
            }

            let cog = tile.centre_of_gravity();
            let c = self.clamped_cell(cog.x, self.origin_x, self.cols);
            let r = self.clamped_cell(cog.y, self.origin_y, self.rows);
            self.set_bit(Mask::Copper, r, c);
        }
    }

    fn rasterize_item_shapes(&mut self, board: &BasicBoard, item: &Item, layer: i32, offset: f64) {
        for i in 0..item.tile_shape_count(board) {
            if item.shape_layer(board, i) != layer {
                continue;
            }

            if let Some(tile) = item.tile_shape(board, i) {
                self.rasterize_obstacle_shape(&tile.enlarge(offset));
            }
        }
    }

    fn rasterize_obstacle_shape(&mut self, shape: &TileShape) {
        if shape.is_empty() {
            return;
        }

        self.rasterize_tile(Mask::Obstacle, shape, matches!(shape, TileShape::Box(_)));
    }

    fn rasterize_thick_segment(&mut self, x1: i32, y1: i32, x2: i32, y2: i32, radius: i32) {
        let dilated_radius = radius + (self.cell_size + 1) / 2;
        let (start_col, end_col) =
            self.col_range(x1.min(x2) - dilated_radius, x1.max(x2) + dilated_radius);
        let (start_row, end_row) =
            self.row_range(y1.min(y2) - dilated_radius, y1.max(y2) + dilated_radius);

        if start_col > end_col || start_row > end_row {
            return;
        }

        let radius_sq = i64::from(dilated_radius) * i64::from(dilated_radius);
        let dx = i64::from(x2 - x1);
        let dy = i64::from(y2 - y1);
        let delta_x = |dist: i64| ((radius_sq - dist * dist) as f64).sqrt() as i32;

        if dy == 0 {
            let seg_min_x = x1.min(x2);
            let seg_max_x = x1.max(x2);

            for r in start_row..=end_row {
                let dist_y = i64::from(self.cell_center_y(r) - y1).abs();

                if dist_y <= i64::from(dilated_radius) {
                    let d = delta_x(dist_y);
                    let s = start_col.max((seg_min_x - d - self.origin_x) / self.cell_size);
                    let e = end_col.min((seg_max_x + d - self.origin_x) / self.cell_size);

                    if s <= e {
                        self.set_row_span(Mask::Obstacle, r, s, e);
                    }
                }
            }

            return;
        }

        if dx == 0 {
            let seg_min_y = y1.min(y2);
            let seg_max_y = y1.max(y2);

            for r in start_row..=end_row {
                let cell_y = self.cell_center_y(r);
                let clamped_y = seg_min_y.max(seg_max_y.min(cell_y));
                let dist_y = i64::from(cell_y - clamped_y).abs();

                if dist_y <= i64::from(dilated_radius) {
                    let d = delta_x(dist_y);
                    let s = start_col.max((x1 - d - self.origin_x) / self.cell_size);
                    let e = end_col.min((x1 + d - self.origin_x) / self.cell_size);

                    if s <= e {
                        self.set_row_span(Mask::Obstacle, r, s, e);
                    }
                }
            }

            return;
        }

        let len_sq = dx * dx + dy * dy;
        let within = |px: i64, py: i64| px * px + py * py <= radius_sq;

        for r in start_row..=end_row {
            let cell_y = self.cell_center_y(r);
            let mut span_start = -1;
            let mut span_end = -1;

            for c in start_col..=end_col {
                let cell_x = self.cell_center_x(c);
                let dot = i64::from(cell_x - x1) * dx + i64::from(cell_y - y1) * dy;
                let inside = if dot <= 0 {
                    within(i64::from(cell_x - x1), i64::from(cell_y - y1))
                } else if dot >= len_sq {
                    within(i64::from(cell_x - x2), i64::from(cell_y - y2))
                } else {
                    let t = dot as f64 / len_sq as f64;
                    let proj_x = f64::from(x1) + t * dx as f64;
                    let proj_y = f64::from(y1) + t * dy as f64;
                    let ex = f64::from(cell_x) - proj_x;
                    let ey = f64::from(cell_y) - proj_y;

                    ex * ex + ey * ey <= radius_sq as f64
                };

                if inside {
                    if span_start == -1 {
                        span_start = c;
                    }

                    span_end = c;
                } else if span_start != -1 {
                    self.set_row_span(Mask::Obstacle, r, span_start, span_end);
                    span_start = -1;
                    span_end = -1;
                }
            }

            if span_start != -1 {
                self.set_row_span(Mask::Obstacle, r, span_start, span_end);
            }
        }
    }

    fn find_nearest_conductive_cell(&self, col: i32, row: i32, max_radius: i32) -> Option<i32> {
        if self.is_conductive(col, row) {
            return Some(row * self.cols + col);
        }

        for radius in 1..=max_radius {
            for dr in -radius..=radius {
                for dc in -radius..=radius {
                    if self.is_conductive(col + dc, row + dr) {
                        return Some((row + dr) * self.cols + col + dc);
                    }
                }
            }
        }

        None
    }

    fn find_nearest_mapped_island(&self, col: i32, row: i32, max_radius: i32) -> i32 {
        for r in 1..=max_radius {
            for dr in -r..=r {
                for dc in -r..=r {
                    let nc = col + dc;
                    let nr = row + dr;

                    if nc >= 0 && nc < self.cols && nr >= 0 && nr < self.rows {
                        let island = self.island_of_cell[(nr * self.cols + nc) as usize];

                        if island >= 0 {
                            return island;
                        }
                    }
                }
            }
        }

        -1
    }

    fn largest_island(&self, island_count: usize) -> usize {
        let mut sizes = vec![0usize; island_count];
        let mut first_cell = vec![usize::MAX; island_count];

        for (cell, &island) in self.island_of_cell.iter().enumerate() {
            if let Ok(island) = usize::try_from(island) {
                sizes[island] += 1;
                first_cell[island] = first_cell[island].min(cell);
            }
        }

        (0..island_count)
            .max_by_key(|&i| (sizes[i], Reverse(first_cell[i])))
            .unwrap_or(0)
    }

    fn seed_cell(&self, seeds: &mut [i32], index: usize, location: IntPoint) -> i32 {
        if seeds[index] == SEED_UNKNOWN {
            seeds[index] = self
                .find_nearest_conductive_cell(
                    (location.x - self.origin_x) / self.cell_size,
                    (location.y - self.origin_y) / self.cell_size,
                    4,
                )
                .unwrap_or(SEED_NONE);
        }

        seeds[index]
    }

    fn visit_cell(&mut self, r: i32, c: i32, cell: i32, island: i32, tail: usize) -> usize {
        let word = self.word_index(r, c);
        let bit = 1u64 << (c & 63);

        if self.visited[word] & bit == 0
            && self.copper[word] & bit != 0
            && self.obstacle[word] & bit == 0
        {
            self.visited[word] |= bit;
            self.island_of_cell[cell as usize] = island;
            self.queue[tail] = cell;

            return tail + 1;
        }

        tail
    }

    fn flood_fill(&mut self, start_cell: i32, island: i32) {
        let mut head = 0;
        let mut tail = 0;
        let start_row = start_cell / self.cols;
        let start_col = start_cell - start_row * self.cols;
        self.queue[tail] = start_cell;
        tail += 1;
        let word = self.word_index(start_row, start_col);
        self.visited[word] |= 1u64 << (start_col & 63);
        self.island_of_cell[start_cell as usize] = island;

        while head < tail {
            let cell = self.queue[head];
            head += 1;
            let r = cell / self.cols;
            let c = cell - r * self.cols;

            if c + 1 < self.cols {
                tail = self.visit_cell(r, c + 1, cell + 1, island, tail);
            }

            if c > 0 {
                tail = self.visit_cell(r, c - 1, cell - 1, island, tail);
            }

            if r + 1 < self.rows {
                tail = self.visit_cell(r + 1, c, cell + self.cols, island, tail);
            }

            if r > 0 {
                tail = self.visit_cell(r - 1, c, cell - self.cols, island, tail);
            }
        }
    }

    fn fill_cells_around(&self, point: IntPoint, half_width: f64) -> Vec<i32> {
        let cell = f64::from(self.cell_size);
        let reach = half_width + cell / 2.0;
        let px = f64::from(point.x);
        let py = f64::from(point.y);
        let ox = f64::from(self.origin_x);
        let oy = f64::from(self.origin_y);
        let min_col = 0.max(((px - reach - ox) / cell).floor() as i32);
        let max_col = (self.cols - 1).min(((px + reach - ox) / cell).floor() as i32);
        let min_row = 0.max(((py - reach - oy) / cell).floor() as i32);
        let max_row = (self.rows - 1).min(((py + reach - oy) / cell).floor() as i32);
        let mut result = Vec::new();

        for row in min_row..=max_row {
            let cell_y = oy + f64::from(row) * cell + cell / 2.0;

            for col in min_col..=max_col {
                let cell_x = ox + f64::from(col) * cell + cell / 2.0;

                if (cell_x - px).hypot(cell_y - py) <= reach && self.is_conductive(col, row) {
                    result.push(row * self.cols + col);
                }
            }
        }

        result
    }

    fn attach_traces(
        &mut self,
        board: &BasicBoard,
        area: Option<&Area>,
        traces: &[Arc<Item>],
        islands: &mut Vec<Vec<Arc<Item>>>,
    ) -> HashMap<i32, [Vec<i32>; 2]> {
        let mut result = HashMap::new();

        if traces.is_empty() {
            return result;
        }

        let mut islands_of_item: HashMap<i32, (Arc<Item>, Vec<i32>)> = HashMap::new();

        for (island, items) in islands.iter().enumerate() {
            for item in items {
                islands_of_item
                    .entry(item.id)
                    .or_insert_with(|| (Arc::clone(item), Vec::new()))
                    .1
                    .push(island as i32);
            }
        }

        for trace_item in traces {
            let Some(trace) = trace_item.trace() else {
                continue;
            };
            let mut ends: [Vec<i32>; 2] = [Vec::new(), Vec::new()];
            let mut all = BTreeSet::new();

            for (e, end) in [trace.first_corner(), trace.last_corner()]
                .iter()
                .enumerate()
            {
                let mut touched = BTreeSet::new();

                if area.is_some_and(|a| a.contains(end)) {
                    if let Some(drill_islands) = drill_item_at(board, end, &islands_of_item) {
                        touched.extend(drill_islands.iter().copied());
                    } else {
                        for cell in
                            self.fill_cells_around(to_int_point(end), f64::from(trace.half_width))
                        {
                            if self.island_of_cell[cell as usize] < 0 {
                                let id = islands.len() as i32;
                                islands.push(Vec::new());
                                self.flood_fill(cell, id);
                            }

                            touched.insert(self.island_of_cell[cell as usize]);
                        }
                    }
                }

                ends[e] = touched.iter().copied().collect();
                all.extend(touched);
            }

            for island in all {
                islands[island as usize].push(Arc::clone(trace_item));
            }

            result.insert(trace_item.id, ends);
        }

        result
    }

    fn partition_items_by_island(
        &mut self,
        board: &BasicBoard,
        area: Option<&Area>,
        items: Vec<Arc<Item>>,
    ) -> PlaneFractureResult {
        let locations: Vec<Option<IntPoint>> = items
            .iter()
            .map(|i| {
                if i.trace().is_some() {
                    None
                } else {
                    item_location(board, i, area)
                }
            })
            .collect();
        let mut islands: Vec<Vec<Arc<Item>>> = Vec::new();
        let mut island_of_item: HashMap<i32, usize> = HashMap::new();
        let mut unseeded: Vec<usize> = Vec::new();
        let mut unseeded_set: HashSet<i32> = HashSet::new();
        let mut seeds = vec![SEED_UNKNOWN; items.len()];
        let mut traces: Vec<Arc<Item>> = Vec::new();

        for (i, item) in items.iter().enumerate() {
            if item.trace().is_some() {
                traces.push(Arc::clone(item));
                continue;
            }

            if island_of_item.contains_key(&item.id) {
                continue;
            }

            let seed = match locations[i] {
                Some(location) => self.seed_cell(&mut seeds, i, location),
                None => SEED_NONE,
            };

            if seed == SEED_NONE {
                unseeded.push(i);
                unseeded_set.insert(item.id);
                continue;
            }

            let existing = self.island_of_cell[seed as usize];

            if existing >= 0 {
                islands[existing as usize].push(Arc::clone(item));
                island_of_item.insert(item.id, existing as usize);
                continue;
            }

            let current = islands.len();
            islands.push(vec![Arc::clone(item)]);
            island_of_item.insert(item.id, current);
            self.flood_fill(seed, current as i32);

            for (j, other) in items.iter().enumerate() {
                if other.trace().is_some()
                    || island_of_item.contains_key(&other.id)
                    || unseeded_set.contains(&other.id)
                {
                    continue;
                }

                let Some(location) = locations[j] else {
                    continue;
                };
                let other_seed = self.seed_cell(&mut seeds, j, location);

                if other_seed != SEED_NONE
                    && self.island_of_cell[other_seed as usize] == current as i32
                {
                    islands[current].push(Arc::clone(other));
                    island_of_item.insert(other.id, current);
                }
            }
        }

        if islands.is_empty() && traces.is_empty() {
            return PlaneFractureResult::single(items, HashMap::new());
        }

        let trace_ends = self.attach_traces(board, area, &traces, &mut islands);

        if islands.is_empty() {
            return PlaneFractureResult::single(items, trace_ends);
        }

        let main_island = if unseeded.is_empty() {
            0
        } else {
            self.largest_island(islands.len())
        };

        for &i in &unseeded {
            let item = &items[i];

            if island_of_item.contains_key(&item.id) {
                continue;
            }

            let mut assigned = main_island;

            if let Some(pt) = item_location(board, item, area) {
                let nearest = self.find_nearest_mapped_island(
                    (pt.x - self.origin_x) / self.cell_size,
                    (pt.y - self.origin_y) / self.cell_size,
                    10,
                );

                if nearest >= 0 {
                    assigned = nearest as usize;
                }
            }

            islands[assigned].push(Arc::clone(item));
            island_of_item.insert(item.id, assigned);
        }

        PlaneFractureResult {
            island_items: islands,
            trace_end_islands: trace_ends,
        }
    }
}
