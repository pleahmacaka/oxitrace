// ported from: drc/DesignRulesChecker.java, board/model/items/ConductionArea.java

use std::collections::HashSet;
use std::f64::consts::FRAC_PI_4;
use std::sync::Arc;

use geo::{Area as _, BooleanOps, Coord, Intersects, LineString, MultiPolygon, Polygon};
use oxitrace_geometry::{Area, FloatPoint, IntBox, Point, PolylineShapeOps, Shape};

use crate::drc::board_unit_to_um;
use crate::facade::BasicBoard;
use crate::items::{Item, ItemKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IslandKind {
    Unconnected,
    DeadCopper,
}

#[derive(Clone, Debug)]
pub struct ZoneIslandViolation {
    pub area_id: i32,
    pub layer: i32,
    pub net: i32,
    pub kind: IslandKind,
    pub items: Vec<i32>,
    pub location: [f64; 2],
}

const SPOKE_WIDTH_UM: f64 = 400.0;
const MIN_LOOKUP_UM: f64 = 2000.0;
const LOOKUP_MARGIN_UM: f64 = 100.0;
const MIN_DEAD_COPPER_MM2: f64 = 1.0;

pub fn zone_island_violations(board: &BasicBoard) -> Vec<ZoneIslandViolation> {
    let units_per_um = 1.0 / board_unit_to_um(board);
    let units_per_mm = 1000.0 * units_per_um;
    let min_dead_copper = MIN_DEAD_COPPER_MM2 * units_per_mm * units_per_mm;
    let mut violations = Vec::new();

    for area in board.items().filter(|i| i.is_conduction_area()) {
        let islands = detailed_fill(board, area, units_per_um).0;

        if islands.len() <= 1 {
            continue;
        }

        let net = area.net_numbers.first().copied().unwrap_or(0);
        let layer = area.first_layer(board);
        let candidates: Vec<(&Arc<Item>, Point)> = board
            .items()
            .filter(|i| {
                i.id != area.id
                    && i.is_connectable()
                    && i.shares_net(area)
                    && i.shares_layer(area, board)
            })
            .filter_map(|i| contact_point(board, i).map(|p| (i, p)))
            .collect();
        let island_items: Vec<Vec<&Arc<Item>>> = islands
            .iter()
            .map(|island| {
                candidates
                    .iter()
                    .filter(|(_, p)| {
                        let p = p.to_float();
                        island.intersects(&Coord { x: p.x, y: p.y })
                    })
                    .map(|(i, _)| *i)
                    .collect()
            })
            .collect();
        let primary = (0..islands.len())
            .rev()
            .max_by_key(|&i| island_items[i].len())
            .unwrap_or(0);
        let primary_set: HashSet<i32> = island_items[primary]
            .first()
            .map(|item| {
                item.connected_set_stopping_at_planes(board, net)
                    .values()
                    .map(|i| i.id)
                    .collect()
            })
            .unwrap_or_default();

        for (index, island) in islands.iter().enumerate() {
            let items = &island_items[index];
            let kind = if items.is_empty() {
                (island.unsigned_area() >= min_dead_copper).then_some(IslandKind::DeadCopper)
            } else {
                (index != primary && !items.iter().any(|i| primary_set.contains(&i.id)))
                    .then_some(IslandKind::Unconnected)
            };
            let Some(kind) = kind else {
                continue;
            };
            let first = island
                .exterior()
                .0
                .first()
                .copied()
                .unwrap_or(Coord { x: 0.0, y: 0.0 });

            violations.push(ZoneIslandViolation {
                area_id: area.id,
                layer,
                net,
                kind,
                items: items.iter().map(|i| i.id).collect(),
                location: [first.x, first.y],
            });
        }
    }

    violations
}

fn contact_point(board: &BasicBoard, item: &Item) -> Option<Point> {
    match &item.kind {
        ItemKind::Pin(_) | ItemKind::Via(_) => item.drill_center_point(board),
        ItemKind::PolylineTrace(trace) => Some(trace.first_corner()),
        _ => None,
    }
}

fn detailed_fill(board: &BasicBoard, area: &Arc<Item>, units_per_um: f64) -> MultiPolygon {
    let ItemKind::ConductionArea(conduction) = &area.kind else {
        return MultiPolygon(Vec::new());
    };
    let Some(fill) = conduction.area.area(area, board).and_then(area_polygon) else {
        return MultiPolygon(Vec::new());
    };
    let layer = area.first_layer(board);
    let class = area.clearance_class as i32;
    let lookup = (MIN_LOOKUP_UM * units_per_um).max(
        f64::from(board.rules.clearance_matrix.max_value(class, layer))
            + LOOKUP_MARGIN_UM * units_per_um,
    );
    let spoke_width = SPOKE_WIDTH_UM * units_per_um;
    let window = inflate(&area.bounding_box(board), lookup);
    let mut cutouts = Vec::new();

    for item in board.items() {
        if item.id == area.id
            || !item.shares_layer(area, board)
            || !window.intersects(&item.bounding_box(board))
        {
            continue;
        }

        let same_net = item.shares_net(area);

        if same_net && (item.trace().is_some() || item.is_conduction_area()) {
            continue;
        }

        let clearance = f64::from(board.clearance_value(class, item.clearance_class as i32, layer));
        let drill = matches!(item.kind, ItemKind::Pin(_) | ItemKind::Via(_));

        if drill {
            let Some(cutout) = item
                .drill_shape_on_layer(board, layer)
                .and_then(|s| s.enlarge(clearance))
                .and_then(|s| shape_polygon(&s))
            else {
                continue;
            };

            if same_net {
                let Some(center) = item.drill_center_point(board).map(|c| c.to_float()) else {
                    continue;
                };
                let b = item.bounding_box(board);
                let radius = (f64::from(b.width()) / 2.0).hypot(f64::from(b.height()) / 2.0)
                    + clearance
                    + spoke_width;
                let spokes = spoke(center, spoke_width, 2.0 * radius, FRAC_PI_4).union(&spoke(
                    center,
                    spoke_width,
                    2.0 * radius,
                    -FRAC_PI_4,
                ));

                cutouts.extend(cutout.difference(&spokes).0);
            } else {
                cutouts.push(cutout);
            }
        } else if !same_net {
            for index in 0..item.tile_shape_count(board) {
                if item.shape_layer(board, index) != layer {
                    continue;
                }

                let enlarged = item
                    .tile_shape(board, index)
                    .and_then(|t| Shape::Tile(t).enlarge(clearance))
                    .and_then(|s| shape_polygon(&s));
                cutouts.extend(enlarged);
            }
        }
    }

    let cutouts = geo::unary_union(&cutouts);

    MultiPolygon(vec![fill]).difference(&cutouts)
}

fn inflate(b: &IntBox, by: f64) -> IntBox {
    let by = by.round() as i32;

    IntBox::new(b.ll.x - by, b.ll.y - by, b.ur.x + by, b.ur.y + by)
}

fn ring(points: &[FloatPoint]) -> LineString {
    LineString::from(points.iter().map(|p| (p.x, p.y)).collect::<Vec<_>>())
}

pub(crate) fn shape_polygon(shape: &Shape) -> Option<Polygon> {
    let points = shape.corner_approx_arr();

    (points.len() >= 3).then(|| Polygon::new(ring(&points), Vec::new()))
}

pub(crate) fn area_polygon(area: &Area) -> Option<Polygon> {
    match area {
        Area::Shape(shape) => shape_polygon(shape),
        Area::Polyline(polyline) => {
            let border = polyline.border.corner_approx_arr();

            (border.len() >= 3).then(|| {
                Polygon::new(
                    ring(&border),
                    polyline
                        .holes
                        .iter()
                        .map(|h| ring(&h.corner_approx_arr()))
                        .collect(),
                )
            })
        }
    }
}

fn spoke(center: FloatPoint, width: f64, length: f64, angle: f64) -> Polygon {
    let (sin, cos) = angle.sin_cos();
    let (hl, hw) = (length / 2.0, width / 2.0);
    let corner = |u: f64, v: f64| (center.x + u * cos - v * sin, center.y + u * sin + v * cos);

    Polygon::new(
        LineString::from(vec![
            corner(-hl, -hw),
            corner(hl, -hw),
            corner(hl, hw),
            corner(-hl, hw),
        ]),
        Vec::new(),
    )
}
