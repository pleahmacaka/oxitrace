// ported from: drc/ClearanceViolation.java, drc/DesignRulesChecker.java, drc/ClearanceBaseline.java, board/model/items/Item.java, board/model/items/Pin.java, board/model/items/Via.java, board/model/items/Trace.java, board/model/items/ObstacleArea.java, board/model/items/ViaObstacleArea.java, board/model/items/WireObstacleArea.java, board/model/items/ComponentObstacleArea.java, board/model/items/ConductionArea.java, board/model/structure/BoardOutline.java

use std::collections::{HashMap, HashSet};
use std::num::NonZeroUsize;
use std::sync::Arc;
use std::thread;

use oxitrace_geometry::{Circle, IntBox, IntPoint, Point, PolylineShapeOps, Shape, TileShape};

use crate::facade::BasicBoard;
use crate::items::{Item, ItemKind};
use crate::rules::hole_spacing;
use crate::searchtree::exact_copper::ExactCopper;
use crate::searchtree::{ShapeSearchTree, TreeVariant};
use crate::structure::Unit;

#[derive(Clone, Debug)]
pub struct ClearanceViolation {
    pub first_item: Arc<Item>,
    pub second_item: Arc<Item>,
    pub shape: TileShape,
    pub layer: i32,
    pub expected_clearance: f64,
    pub actual_clearance: f64,
    pub hole_to_hole: bool,
}

impl ClearanceViolation {
    pub fn is_unfixable(&self) -> bool {
        !self.first_item.is_routable() && !self.second_item.is_routable()
    }
}

fn is_plain_obstacle_area(item: &Item) -> bool {
    item.obstacle_area().is_some()
}

impl Item {
    pub fn is_obstacle(&self, other: &Item, board: &BasicBoard) -> bool {
        let non_obstacle_plane =
            matches!(&other.kind, ItemKind::ConductionArea(c) if !c.is_obstacle);

        match &self.kind {
            ItemKind::Pin(pin) => {
                if other.id == self.id || non_obstacle_plane {
                    return false;
                }

                if is_plain_obstacle_area(other) {
                    return !self.shares_net(other) && other.net_count() > 0;
                }

                if !other.shares_net(self) {
                    if let ItemKind::Pin(other_pin) = &other.kind {
                        if pin.net_tie_cluster_id > 0
                            && pin.net_tie_cluster_id == other_pin.net_tie_cluster_id
                        {
                            return false;
                        }

                        if self.component_id > 0
                            && self.component_id == other.component_id
                            && self.net_count() == 0
                            && other.net_count() == 0
                            && is_same_logical_pad(board, self, other)
                        {
                            return false;
                        }
                    }

                    return true;
                }

                if other.trace().is_some() || other.is_pin() {
                    return false;
                }

                !crate::items::Pin::drill_allowed(self, board) || !other.is_via()
            }
            ItemKind::Via(via) => {
                if other.id == self.id
                    || matches!(
                        other.kind,
                        ItemKind::ComponentObstacleArea(_) | ItemKind::WireObstacleArea(_)
                    )
                    || non_obstacle_plane
                {
                    return false;
                }

                if !other.shares_net(self) {
                    return true;
                }

                if !other.is_pin() {
                    return false;
                }

                !crate::items::Pin::drill_allowed(other, board)
                    || (!via.attach_allowed && !own_pad_allowed_by_rules(board, self, other))
            }
            ItemKind::PolylineTrace(_) => {
                if other.id == self.id
                    || matches!(
                        other.kind,
                        ItemKind::ViaObstacleArea(_) | ItemKind::ComponentObstacleArea(_)
                    )
                    || non_obstacle_plane
                {
                    return false;
                }

                !other.shares_net(self)
            }
            ItemKind::ObstacleArea(area) => {
                !(area.pad_copper && non_obstacle_plane) && self.obstacle_area_is_obstacle(other)
            }
            ItemKind::ConductionArea(c) => c.is_obstacle && self.obstacle_area_is_obstacle(other),
            ItemKind::ViaObstacleArea(_) => !other.shares_net(self) && other.is_via(),
            ItemKind::WireObstacleArea(_) => {
                other.id != self.id && !other.shares_net(self) && other.trace().is_some()
            }
            ItemKind::ComponentObstacleArea(_) => {
                other.id != self.id
                    && matches!(other.kind, ItemKind::ComponentObstacleArea(_))
                    && other.component_id != self.component_id
            }
            ItemKind::ComponentOutline(_) => false,
            ItemKind::BoardOutline(outline) => {
                if matches!(other.kind, ItemKind::BoardOutline(_)) || is_plain_obstacle_area(other)
                {
                    return false;
                }

                other.trace().is_none() || outline.blocks_nets(self, &other.net_numbers)
            }
        }
    }

    fn obstacle_area_is_obstacle(&self, other: &Item) -> bool {
        if other.shares_net(self) {
            return false;
        }

        if other.is_pin() {
            return self.net_count() > 0;
        }

        if is_plain_obstacle_area(other) {
            return self.net_count() > 0 && other.net_count() > 0;
        }

        other.trace().is_some() || other.is_via()
    }

    pub fn clearance_violations(&self, board: &BasicBoard) -> Vec<ClearanceViolation> {
        with_drc_tree(board, |tree| self.clearance_violations_in(board, tree))
    }

    pub fn clearance_violations_in(
        &self,
        board: &BasicBoard,
        drc_tree: &ShapeSearchTree,
    ) -> Vec<ClearanceViolation> {
        let mut result = self.raw_clearance_violations(board, drc_tree);

        if self.is_via() {
            self.add_hole_to_hole_violations(board, &mut result);
        }

        result
    }

    fn raw_clearance_violations(
        &self,
        board: &BasicBoard,
        drc_tree: &ShapeSearchTree,
    ) -> Vec<ClearanceViolation> {
        let mut result = Vec::new();
        let exact_copper =
            board.rules.is_exact_copper() && !drc_tree.is_clearance_compensation_used();

        for i in 0..drc_tree.tree_shape_count(board, self) {
            let Some(shape1) = drc_tree.tree_shape(board, self, i) else {
                continue;
            };
            let layer = self.shape_layer(board, i);
            let exact_this = if exact_copper {
                drc_tree.exact_copper_of(board, self, i)
            } else {
                None
            };
            let entries = drc_tree.overlapping_tree_entries_with_clearance_copper(
                board,
                &shape1,
                layer,
                self.clearance_class as i32,
                exact_this.clone(),
                &|other| other.id != self.id && other.is_obstacle(self, board),
            );

            for entry in entries {
                let current = &entry.item;

                if current.id == self.id || !current.is_obstacle(self, board) {
                    continue;
                }

                let Some(shape2) = drc_tree.tree_shape(board, current, entry.shape_index) else {
                    continue;
                };

                if !self.violation_exemptions_allow(
                    board,
                    current,
                    i,
                    entry.shape_index,
                    &shape1,
                    &shape2,
                ) {
                    continue;
                }

                let same_net = self.shares_net(current);
                let minimum_clearance = if same_net {
                    0.0
                } else {
                    f64::from(board.rules.clearance_matrix.value(
                        current.clearance_class as i32,
                        self.clearance_class as i32,
                        layer,
                        false,
                    ))
                };
                let cl_comp1 = oxitrace_geometry::java::round(0.5 * minimum_clearance) as i32;
                let cl_comp2 =
                    oxitrace_geometry::java::round(minimum_clearance - f64::from(cl_comp1)) as i32;
                let enlarged1 = if cl_comp1 > 0 {
                    shape1.enlarge(f64::from(cl_comp1))
                } else {
                    shape1.clone()
                };
                let enlarged2 = if cl_comp2 > 0 {
                    shape2.enlarge(f64::from(cl_comp2))
                } else {
                    shape2.clone()
                };
                let intersection = enlarged1.intersection(&enlarged2);

                if intersection.dimension() != 2 {
                    continue;
                }

                let default_tree = board.search_tree_manager.default_tree();
                let exact_circles = match (
                    exact_circle(board, default_tree, self, layer),
                    exact_circle(board, default_tree, current, layer),
                ) {
                    (Some(a), Some(b)) => Some((a, b)),
                    _ => None,
                };
                let circle_gap = exact_circles.map_or(0.0, |(a, b)| {
                    a.center.distance(b.center) - f64::from(a.radius) - f64::from(b.radius)
                });
                let exact_other = if exact_copper {
                    drc_tree.exact_copper_of(board, current, entry.shape_index)
                } else {
                    None
                };
                let copper_gap = if exact_this.is_some() || exact_other.is_some() {
                    let copper1 = exact_this
                        .clone()
                        .or_else(|| ExactCopper::of_tile(&shape1, 0.0));
                    let copper2 = exact_other.or_else(|| ExactCopper::of_tile(&shape2, 0.0));

                    match (copper1, copper2) {
                        (Some(a), Some(b)) => Some(ExactCopper::distance(&a, &b)),
                        _ => None,
                    }
                } else {
                    None
                };
                let actual_clearance = match (copper_gap, exact_circles) {
                    (Some(gap), _) => gap,
                    (None, Some(_)) => circle_gap.max(0.0),
                    (None, None) => clearance_between_two_shapes(
                        &shape1,
                        &shape2,
                        minimum_clearance,
                        cl_comp1,
                        cl_comp2,
                    ),
                };
                let shortfall = minimum_clearance - actual_clearance;
                let to_um = board_unit_to_um(board);
                let mut tolerance_um = board.rules.clearance_tolerance_um;

                if !tolerance_um.is_finite() || tolerance_um < 0.0 {
                    tolerance_um = 0.0;
                }

                let overlap_violates = minimum_clearance <= 0.0
                    && if exact_circles.is_some() {
                        -circle_gap * to_um > tolerance_um
                    } else {
                        overlaps_beyond(&shape1, &shape2, tolerance_um / to_um)
                    };

                if shortfall * to_um > tolerance_um || overlap_violates {
                    result.push(ClearanceViolation {
                        first_item: board
                            .item(self.id)
                            .cloned()
                            .unwrap_or_else(|| Arc::new(self.clone())),
                        second_item: Arc::clone(current),
                        shape: intersection,
                        layer,
                        expected_clearance: minimum_clearance,
                        actual_clearance,
                        hole_to_hole: false,
                    });
                }
            }
        }

        result
    }

    fn violation_exemptions_allow(
        &self,
        board: &BasicBoard,
        current: &Item,
        own_index: usize,
        other_index: usize,
        own_shape: &TileShape,
        other_shape: &TileShape,
    ) -> bool {
        if let (Some(_), ItemKind::BoardOutline(outline)) = (self.trace(), &current.kind)
            && outline.exempts_trace(current, board, other_index, &self.net_numbers)
        {
            return false;
        }

        if let (ItemKind::BoardOutline(outline), Some(_)) = (&self.kind, current.trace())
            && outline.exempts_trace(self, board, own_index, &current.net_numbers)
        {
            return false;
        }

        if self.trace().is_some()
            && current.trace().is_some()
            && self.trace_contact_exempts(board, current)
        {
            return false;
        }

        if self.net_tie_junction_exempts(board, current) {
            return false;
        }

        match (&self.kind, &current.kind) {
            (ItemKind::BoardOutline(outline), ItemKind::PolylineTrace(_)) => {
                outline.blocks_nets(self, &current.net_numbers)
            }
            (ItemKind::PolylineTrace(_), ItemKind::BoardOutline(outline)) => {
                outline.blocks_nets(current, &self.net_numbers)
            }
            (ItemKind::BoardOutline(outline), ItemKind::Pin(_)) => {
                !outline_contains_tile_shape(outline, other_shape)
            }
            (ItemKind::Pin(_), ItemKind::BoardOutline(outline)) => {
                !outline_contains_tile_shape(outline, own_shape)
            }
            _ => true,
        }
    }

    fn trace_contact_exempts(&self, board: &BasicBoard, current: &Item) -> bool {
        let Some(trace) = self.trace() else {
            return false;
        };
        let mut contacts = self.trace_normal_contacts_at(board, &trace.first_corner(), true);

        if !contacts.contains_key(&current.key()) {
            contacts = self.trace_normal_contacts_at(board, &trace.last_corner(), true);

            if !contacts.contains_key(&current.key()) {
                return false;
            }
        }

        for contact in contacts.values() {
            if let ItemKind::Pin(pin) = &contact.kind {
                if contact.shares_net(self) && contact.shares_net(current) {
                    return true;
                }

                if pin.net_tie_cluster_id > 0 {
                    return true;
                }
            }
        }

        false
    }

    fn net_tie_junction_exempts(&self, board: &BasicBoard, current: &Item) -> bool {
        let (trace_item, pin_item) = match (&self.kind, &current.kind) {
            (ItemKind::PolylineTrace(_), ItemKind::Pin(_)) => (self, current),
            (ItemKind::Pin(_), ItemKind::PolylineTrace(_)) => (current, self),
            _ => return false,
        };
        let (Some(trace), ItemKind::Pin(pin)) = (trace_item.trace(), &pin_item.kind) else {
            return false;
        };

        if pin.net_tie_cluster_id <= 0 {
            return false;
        }

        [trace.first_corner(), trace.last_corner()].iter().any(|end| {
            trace_item
                .trace_normal_contacts_at(board, end, true)
                .values()
                .any(|c| matches!(&c.kind, ItemKind::Pin(cp) if cp.net_tie_cluster_id == pin.net_tie_cluster_id))
        })
    }

    fn add_hole_to_hole_violations(
        &self,
        board: &BasicBoard,
        violations: &mut Vec<ClearanceViolation>,
    ) {
        let minimum = board.rules.min_hole_to_hole();
        let Some(padstack) = self.padstack(board) else {
            return;
        };

        if minimum <= 0 || !hole_spacing::has_hole(padstack) {
            return;
        }

        let tolerance_um = board.rules.clearance_tolerance_um;
        let tolerance = if tolerance_um.is_finite() && tolerance_um > 0.0 {
            tolerance_um / board_unit_to_um(board)
        } else {
            0.0
        };
        let radius = padstack.drill_radius();
        let Some(center) = self.drill_center(board) else {
            return;
        };
        let center = center.to_float();
        let first_layer = self.first_layer(board);

        for (other, gap) in hole_spacing::too_close(
            board,
            center,
            radius,
            (first_layer, self.last_layer(board)),
            f64::from(minimum) - tolerance,
            self.id,
        ) {
            let c = center.round();
            let r = radius.ceil() as i32;
            violations.push(ClearanceViolation {
                first_item: board
                    .item(self.id)
                    .cloned()
                    .unwrap_or_else(|| Arc::new(self.clone())),
                layer: first_layer.max(other.first_layer(board)),
                second_item: other,
                shape: TileShape::Box(IntBox::new(c.x - r, c.y - r, c.x + r, c.y + r)),
                expected_clearance: f64::from(minimum),
                actual_clearance: gap.max(0.0),
                hole_to_hole: true,
            });
        }
    }
}

pub fn is_same_logical_pad(board: &BasicBoard, pin1: &Item, pin2: &Item) -> bool {
    let (ItemKind::Pin(p1), ItemKind::Pin(p2)) = (&pin1.kind, &pin2.kind) else {
        return false;
    };
    let Some(package) = crate::items::Pin::package(pin1, board) else {
        return false;
    };
    let (Some(a), Some(b)) = (package.pin(p1.pin_index), package.pin(p2.pin_index)) else {
        return false;
    };
    let base1 = crate::items::Pin::base_pin_name(&a.name);

    !base1.is_empty() && base1 == crate::items::Pin::base_pin_name(&b.name)
}

fn own_pad_allowed_by_rules(board: &BasicBoard, via: &Item, pin: &Item) -> bool {
    if board.rules.is_via_in_pad() {
        return true;
    }

    board.rules.is_via_touching_pad() && !hole_in_pad(board, via, pin)
}

fn hole_in_pad(board: &BasicBoard, via: &Item, pin: &Item) -> bool {
    let Some(padstack) = via.padstack(board) else {
        return false;
    };
    let drill_radius = padstack.drill_radius();
    let Some(center) = via.drill_center(board) else {
        return false;
    };

    if drill_radius <= 0.0 {
        return false;
    }

    let hole = Circle::new(center, drill_radius.ceil() as i32);
    let from = via.first_layer(board).max(pin.first_layer(board));
    let to = via.last_layer(board).min(pin.last_layer(board));

    (from..=to).any(|layer| {
        pin.drill_shape_on_layer(board, layer)
            .is_some_and(|pad| pad.intersects_circle(&hole))
    })
}

fn exact_circle(
    board: &BasicBoard,
    default_tree: &ShapeSearchTree,
    item: &Item,
    layer: i32,
) -> Option<Circle> {
    if !item.is_drill_item() {
        return None;
    }

    let shape = item.drill_shape_on_layer(board, layer)?;
    let Shape::Circle(circle) = &shape else {
        return None;
    };

    (default_tree.drill_hole_clearance_delta(board, item, &shape, layer) == 0).then_some(*circle)
}

pub fn board_unit_to_um(board: &BasicBoard) -> f64 {
    Unit::scale(1.0, board.communication.unit, Unit::Um)
        / f64::from(board.communication.resolution.max(1))
}

fn outline_contains_tile_shape(outline: &crate::structure::BoardOutline, tile: &TileShape) -> bool {
    (0..tile.border_line_count()).all(|i| outline.contains(&tile.corner(i)))
}

fn overlaps_beyond(shape1: &TileShape, shape2: &TileShape, depth: f64) -> bool {
    let shrunk = if depth > 0.0 {
        shape1.offset(-depth)
    } else {
        shape1.clone()
    };

    !shrunk.is_empty() && shrunk.intersection(shape2).dimension() == 2
}

fn clearance_between_two_shapes(
    shape1: &TileShape,
    shape2: &TileShape,
    minimum_clearance: f64,
    cl_comp1: i32,
    cl_comp2: i32,
) -> f64 {
    if shape1.intersection(shape2).dimension() == 2 {
        return 0.0;
    }

    let mut low = 0.0;
    let mut high = minimum_clearance;
    let sum = f64::from(cl_comp1 + cl_comp2);
    let (factor1, factor2) = if sum > 0.0 {
        (f64::from(cl_comp1) / sum, f64::from(cl_comp2) / sum)
    } else {
        (0.5, 0.5)
    };

    for _ in 0..16 {
        let mid = (low + high) * 0.5;

        if shape1
            .enlarge(mid * factor1)
            .intersection(&shape2.enlarge(mid * factor2))
            .dimension()
            == 2
        {
            high = mid;
        } else {
            low = mid;
        }
    }

    low
}

pub fn with_drc_tree<R>(board: &BasicBoard, f: impl FnOnce(&ShapeSearchTree) -> R) -> R {
    if let Some(tree) = board
        .search_tree_manager
        .trees()
        .iter()
        .find(|t| t.compensated_clearance_class == 0 && t.variant == TreeVariant::Plain)
    {
        return f(tree);
    }

    let mut tree = ShapeSearchTree::new(TreeVariant::Plain, 0);

    for item in board.items() {
        let shapes = tree.calculate_tree_shapes(board, item);
        let masks = crate::facade::shape_masks(board, item, shapes.len());
        tree.insert(item.id, shapes, &masks);
    }

    f(&tree)
}

pub fn all_clearance_violations(board: &BasicBoard) -> Vec<ClearanceViolation> {
    with_drc_tree(board, |tree| all_clearance_violations_in(board, tree))
}

fn all_clearance_violations_in(
    board: &BasicBoard,
    drc_tree: &ShapeSearchTree,
) -> Vec<ClearanceViolation> {
    let mut result = Vec::new();
    let mut seen: HashSet<(i32, i32, i32, bool)> = HashSet::new();

    for violation in per_item_violations(board, drc_tree).into_iter().flatten() {
        let id1 = violation.first_item.id;
        let id2 = violation.second_item.id;

        if seen.insert((
            id1.min(id2),
            id1.max(id2),
            violation.layer,
            violation.hole_to_hole,
        )) {
            result.push(violation);
        }
    }

    result
}

const ITEMS_PER_DRC_THREAD: usize = 64;

fn per_item_violations(
    board: &BasicBoard,
    drc_tree: &ShapeSearchTree,
) -> Vec<Vec<ClearanceViolation>> {
    let items: Vec<&Arc<Item>> = board.items().collect();
    let threads = thread::available_parallelism()
        .map_or(1, NonZeroUsize::get)
        .min(items.len() / ITEMS_PER_DRC_THREAD)
        .max(1);
    let check = |chunk: &[&Arc<Item>]| {
        chunk
            .iter()
            .map(|item| item.clearance_violations_in(board, drc_tree))
            .collect::<Vec<_>>()
    };

    if threads == 1 {
        return check(&items);
    }

    thread::scope(|scope| {
        items
            .chunks(items.len().div_ceil(threads))
            .map(|chunk| scope.spawn(move || check(chunk)))
            .collect::<Vec<_>>()
            .into_iter()
            .flat_map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|e| std::panic::resume_unwind(e))
            })
            .collect()
    })
}

#[derive(Clone, Debug, PartialEq)]
struct ShapeGeometry {
    layer: i32,
    corners: Option<Vec<IntPoint>>,
}

#[derive(Clone, Debug, PartialEq)]
struct ItemGeometry {
    kind: &'static str,
    nets: Vec<i32>,
    shapes: Vec<ShapeGeometry>,
}

impl ItemGeometry {
    fn new(board: &BasicBoard, item: &Item) -> ItemGeometry {
        let mut nets = item.net_numbers.clone();
        nets.sort_unstable();
        let shapes = (0..item.tile_shape_count(board))
            .map(|i| ShapeGeometry {
                layer: item.shape_layer(board, i),
                corners: item.tile_shape(board, i).map(|shape| {
                    let mut corners: Vec<IntPoint> = (0..shape.border_line_count())
                        .flat_map(|n| {
                            let line = shape.border_line(n);

                            [line.a, line.b]
                        })
                        .collect();
                    corners.sort_by(|a, b| Point::Int(*a).compare_xy(&Point::Int(*b)));

                    corners
                }),
            })
            .collect();

        ItemGeometry {
            kind: item.class_name(),
            nets,
            shapes,
        }
    }
}

#[derive(Clone, Debug)]
struct BaselineEntry {
    first: ItemGeometry,
    second: ItemGeometry,
    layer: i32,
    expected: f64,
    actual: f64,
}

impl BaselineEntry {
    fn matches(&self, other: &BaselineEntry) -> bool {
        self.layer == other.layer
            && self.expected.total_cmp(&other.expected).is_eq()
            && self.actual.total_cmp(&other.actual).is_eq()
            && ((self.first == other.first && self.second == other.second)
                || (self.first == other.second && self.second == other.first))
    }
}

#[derive(Clone, Debug, Default)]
pub struct ClearanceBaseline {
    entries: Vec<BaselineEntry>,
}

fn capture(board: &BasicBoard, violations: &[ClearanceViolation]) -> Vec<BaselineEntry> {
    let mut cache: HashMap<i32, ItemGeometry> = HashMap::new();
    let mut geometry = |item: &Item| {
        cache
            .entry(item.id)
            .or_insert_with(|| ItemGeometry::new(board, item))
            .clone()
    };

    violations
        .iter()
        .map(|v| BaselineEntry {
            first: geometry(&v.first_item),
            second: geometry(&v.second_item),
            layer: v.layer,
            expected: v.expected_clearance,
            actual: v.actual_clearance,
        })
        .collect()
}

impl ClearanceBaseline {
    pub fn new(board: &BasicBoard, violations: &[ClearanceViolation]) -> ClearanceBaseline {
        ClearanceBaseline {
            entries: capture(board, violations),
        }
    }

    pub fn count_new_or_changed(
        &self,
        board: &BasicBoard,
        violations: &[ClearanceViolation],
    ) -> i32 {
        self.new_or_changed(board, violations).len() as i32
    }

    pub fn new_or_changed<'a>(
        &self,
        board: &BasicBoard,
        violations: &'a [ClearanceViolation],
    ) -> Vec<&'a ClearanceViolation> {
        if self.entries.is_empty() {
            return violations.iter().collect();
        }

        let mut used = vec![false; self.entries.len()];

        capture(board, violations)
            .into_iter()
            .zip(violations)
            .filter(|(current, _)| {
                match (0..self.entries.len())
                    .find(|&i| !used[i] && self.entries[i].matches(current))
                {
                    Some(i) => {
                        used[i] = true;

                        false
                    }
                    None => true,
                }
            })
            .map(|(_, violation)| violation)
            .collect()
    }
}
