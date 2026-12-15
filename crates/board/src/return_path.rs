use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::TAU;

use geo::{
    Area as _, BooleanOps, Buffer, Coord, Distance, Euclidean, Intersects, Length, LineString,
    MultiLineString, MultiPolygon, Rect,
};
use oxitrace_geometry::{
    Area, FloatPoint, IntPoint, Point, PolygonShape, PolylineArea, PolylineShape, Shape,
};

use crate::actions::forced_via_inserter::{self, ViaRequest};
use crate::drc::board_unit_to_um;
use crate::facade::BasicBoard;
use crate::items::{Item, ItemKind};
use crate::optimize::trace_shover::ShoveDepths;
use crate::rules::via_info::ViaInfo;
use crate::zone_islands::area_polygon;

const PLACEMENT_ANGLES: usize = 16;
const PLACEMENT_STEP_UM: f64 = 50.0;

#[derive(Clone, Debug)]
pub struct PlaneCrossing {
    pub net: String,
    pub trace: i32,
    pub layer: String,
    pub reference_layer: String,
    pub reference_nets: Vec<String>,
    pub uncovered_mm: f64,
    pub location: [f64; 2],
}

#[derive(Clone, Debug)]
pub struct LayerChange {
    pub net: String,
    pub via: i32,
    pub layers: Vec<String>,
    pub return_nets: Vec<String>,
    pub nearest_return_mm: Option<f64>,
    pub location: [f64; 2],
}

#[derive(Clone, Debug, Default)]
pub struct ReturnPathReport {
    pub plane_crossings: Vec<PlaneCrossing>,
    pub layer_changes: Vec<LayerChange>,
}

struct Planes {
    by_layer: BTreeMap<i32, Vec<(i32, MultiPolygon)>>,
    copper: BTreeMap<i32, MultiPolygon>,
}

impl Planes {
    fn of(board: &BasicBoard) -> Planes {
        let mut zones: BTreeMap<i32, Vec<(i32, geo::Polygon)>> = BTreeMap::new();

        for item in board.items().filter(|i| i.is_conduction_area()) {
            let ItemKind::ConductionArea(conduction) = &item.kind else {
                continue;
            };
            let Some(polygon) = conduction.area.area(item, board).and_then(area_polygon) else {
                continue;
            };
            let net = item.net_numbers.first().copied().unwrap_or(0);

            zones
                .entry(item.first_layer(board))
                .or_default()
                .push((net, polygon));
        }

        let by_layer: BTreeMap<i32, Vec<(i32, MultiPolygon)>> = zones
            .into_iter()
            .map(|(layer, zones)| (layer, nested_zones_first(zones)))
            .collect();

        let copper = by_layer
            .iter()
            .map(|(&layer, planes)| {
                let all = planes
                    .iter()
                    .fold(MultiPolygon(Vec::new()), |all, (_, c)| all.union(c));

                (layer, all)
            })
            .collect();

        Planes { by_layer, copper }
    }

    fn nets(&self) -> BTreeSet<i32> {
        self.by_layer
            .values()
            .flatten()
            .map(|(net, _)| *net)
            .collect()
    }

    fn references(&self, board: &BasicBoard, layer: i32) -> Vec<i32> {
        let distance = |other: i32| layer_distance(board, layer, other);
        let nearest = self
            .by_layer
            .keys()
            .filter(|&&l| l != layer)
            .map(|&l| distance(l))
            .fold(f64::INFINITY, f64::min);

        self.by_layer
            .keys()
            .copied()
            .filter(|&l| l != layer && distance(l) <= nearest + 1e-9)
            .collect()
    }

    fn nets_at(&self, layer: i32, at: FloatPoint) -> Vec<i32> {
        let point = Coord { x: at.x, y: at.y };

        self.by_layer
            .get(&layer)
            .into_iter()
            .flatten()
            .filter(|(_, copper)| copper.intersects(&point))
            .map(|(net, _)| *net)
            .collect()
    }
}

fn nested_zones_first(mut zones: Vec<(i32, geo::Polygon)>) -> Vec<(i32, MultiPolygon)> {
    let mut planes: Vec<(i32, MultiPolygon)> = Vec::new();

    for (net, _) in &zones {
        if !planes.iter().any(|(n, _)| n == net) {
            planes.push((*net, MultiPolygon(Vec::new())));
        }
    }

    zones.sort_by(|a, b| a.1.unsigned_area().total_cmp(&b.1.unsigned_area()));
    let mut taken = MultiPolygon(Vec::new());

    for (net, polygon) in zones {
        let zone = MultiPolygon(vec![polygon]);
        let free = zone.difference(&taken);
        taken = taken.union(&zone);

        if let Some((_, copper)) = planes.iter_mut().find(|(n, _)| *n == net) {
            *copper = copper.union(&free);
        }
    }

    planes
}

fn layer_distance(board: &BasicBoard, a: i32, b: i32) -> f64 {
    let z = |l: i32| {
        board
            .layer_structure
            .layers
            .get(l as usize)
            .and_then(|l| l.z_mm)
    };

    match (z(a), z(b)) {
        (Some(za), Some(zb)) => (za - zb).abs(),
        _ => f64::from((a - b).abs()),
    }
}

fn net_name(board: &BasicBoard, net: i32) -> String {
    board
        .rules
        .nets
        .get(net)
        .map_or_else(|| net.to_string(), |n| n.name.clone())
}

fn layer_name(board: &BasicBoard, layer: i32) -> String {
    board
        .layer_structure
        .layers
        .get(layer as usize)
        .map_or_else(|| layer.to_string(), |l| l.name.clone())
}

fn trace_line(item: &Item) -> Option<(i32, LineString)> {
    let ItemKind::PolylineTrace(trace) = &item.kind else {
        return None;
    };
    let corners: Vec<(f64, f64)> = trace
        .polyline
        .corner_approx_arr()
        .iter()
        .map(|c| (c.x, c.y))
        .collect();

    Some((trace.layer, LineString::from(corners)))
}

fn signal_nets(nets: &BTreeSet<i32>, excluded: &BTreeSet<i32>) -> BTreeSet<i32> {
    nets.iter()
        .copied()
        .filter(|n| !excluded.contains(n))
        .collect()
}

pub fn plane_gap_keepouts(board: &BasicBoard, net: i32) -> Vec<(i32, Area)> {
    let planes = Planes::of(board);
    let margin = 500.0 / board_unit_to_um(board);
    let bounds = board.bounding_box;
    let everything = MultiPolygon(vec![
        Rect::new(
            Coord {
                x: f64::from(bounds.ll.x),
                y: f64::from(bounds.ll.y),
            },
            Coord {
                x: f64::from(bounds.ur.x),
                y: f64::from(bounds.ur.y),
            },
        )
        .to_polygon(),
    ]);
    let pins: Vec<PinEscape> = board
        .items()
        .filter(|i| i.is_pin() && i.contains_net(net))
        .map(|i| {
            let b = i.bounding_box(board);
            let pad = Rect::new(
                Coord {
                    x: f64::from(b.ll.x),
                    y: f64::from(b.ll.y),
                },
                Coord {
                    x: f64::from(b.ur.x),
                    y: f64::from(b.ur.y),
                },
            );

            PinEscape {
                center: pad.center().into(),
                half_size: pad.width().max(pad.height()) / 2.0,
                pad: MultiPolygon(vec![pad.to_polygon()]),
            }
        })
        .collect();

    (0..board.layer_structure.layers.len() as i32)
        .flat_map(|layer| {
            let gaps = planes
                .references(board, layer)
                .into_iter()
                .map(|reference| reference_gaps(&planes, reference, &everything, &pins, margin))
                .reduce(|all, gaps| all.intersection(&gaps))
                .unwrap_or(MultiPolygon(Vec::new()));

            gaps.0
                .into_iter()
                .filter(|p| p.unsigned_area() > margin * margin)
                .filter_map(|p| polygon_area(&p))
                .map(move |area| (layer, area))
                .collect::<Vec<_>>()
        })
        .collect()
}

pub fn split_via_keepouts(board: &BasicBoard) -> Vec<(i32, Area)> {
    let planes = Planes::of(board);
    let margin = 500.0 / board_unit_to_um(board);
    let layers = board.layer_structure.layers.len() as i32;
    let references: BTreeSet<i32> = (0..layers)
        .flat_map(|layer| planes.references(board, layer))
        .collect();
    let mut by_net: BTreeMap<i32, MultiPolygon> = BTreeMap::new();

    for reference in references {
        for (net, copper) in &planes.by_layer[&reference] {
            let all = by_net.entry(*net).or_insert(MultiPolygon(Vec::new()));
            *all = all.union(copper);
        }
    }

    let coppers: Vec<&MultiPolygon> = by_net.values().collect();
    let mut split = MultiPolygon(Vec::new());

    for (i, a) in coppers.iter().enumerate() {
        for b in &coppers[i + 1..] {
            split = split.union(&a.intersection(*b));
        }
    }

    let covered = coppers
        .iter()
        .fold(MultiPolygon(Vec::new()), |all, c| all.union(*c));

    if split.unsigned_area() * 2.0 >= covered.unsigned_area() {
        return Vec::new();
    }

    let areas: Vec<Area> = split
        .0
        .iter()
        .filter(|p| p.unsigned_area() > margin * margin)
        .filter_map(polygon_area)
        .collect();

    (0..layers)
        .flat_map(|layer| areas.iter().map(move |area| (layer, area.clone())))
        .collect()
}

struct PinEscape {
    center: geo::Point,
    half_size: f64,
    pad: MultiPolygon,
}

fn reference_gaps(
    planes: &Planes,
    reference: i32,
    everything: &MultiPolygon,
    pins: &[PinEscape],
    margin: f64,
) -> MultiPolygon {
    let copper = &planes.copper[&reference];
    let escapes = pins.iter().fold(MultiPolygon(Vec::new()), |all, pin| {
        let reach = Euclidean.distance(copper, &pin.center) + margin + pin.half_size;
        let square = MultiPolygon(vec![
            Rect::new(
                Coord {
                    x: pin.center.x() - reach,
                    y: pin.center.y() - reach,
                },
                Coord {
                    x: pin.center.x() + reach,
                    y: pin.center.y() + reach,
                },
            )
            .to_polygon(),
        ]);
        let own_plane = planes.by_layer[&reference]
            .iter()
            .find(|(_, c)| c.intersects(&pin.center));
        let reachable = match own_plane {
            Some((_, own)) => square.intersection(own).union(&pin.pad),
            None => square,
        };

        all.union(&reachable)
    });
    let splits = planes.by_layer[&reference]
        .iter()
        .filter(|_| planes.by_layer[&reference].len() > 1)
        .flat_map(|(_, c)| &c.0)
        .fold(MultiPolygon(Vec::new()), |all, p| {
            all.union(&p.exterior().buffer(margin / 10.0))
        });

    everything
        .difference(copper)
        .union(&splits)
        .difference(&escapes)
}

fn polyline(ring: &LineString) -> Option<PolylineShape> {
    let corners: Vec<Point> = ring
        .0
        .iter()
        .skip(1)
        .map(|c| Point::Int(IntPoint::new(c.x.round() as i32, c.y.round() as i32)))
        .collect();

    (corners.len() >= 3)
        .then(|| Shape::Polygon(PolygonShape::from_corners(&corners)).polyline_shape())
        .flatten()
}

fn polygon_area(polygon: &geo::Polygon) -> Option<Area> {
    let border = polyline(polygon.exterior())?;
    let holes: Vec<PolylineShape> = polygon.interiors().iter().filter_map(polyline).collect();

    Some(Area::Polyline(PolylineArea::new(border, holes)))
}

pub fn return_path_report(
    board: &BasicBoard,
    nets: &BTreeSet<i32>,
    return_net: Option<i32>,
    max_distance_mm: f64,
) -> ReturnPathReport {
    let planes = Planes::of(board);
    let mm = board_unit_to_um(board) / 1000.0;
    let mut excluded = planes.nets();
    excluded.extend(return_net);
    let nets = signal_nets(nets, &excluded);
    let mut report = ReturnPathReport::default();

    for item in board
        .items()
        .filter(|i| i.net_numbers.iter().any(|n| nets.contains(n)))
    {
        let Some((layer, line)) = trace_line(item) else {
            continue;
        };
        let ItemKind::PolylineTrace(trace) = &item.kind else {
            continue;
        };
        let lines = MultiLineString(vec![line]);
        let minimum = 4.0 * f64::from(trace.half_width);

        let references = planes.references(board, layer);
        let broken: Vec<(i32, f64, Vec<i32>, [f64; 2])> = references
            .iter()
            .filter_map(|&reference| {
                let uncovered = planes.copper[&reference].clip(&lines, true);
                let length = Euclidean.length(&uncovered);
                let reference_nets: Vec<i32> = planes.by_layer[&reference]
                    .iter()
                    .filter(|(_, c)| Euclidean.length(&c.clip(&lines, false)) > minimum)
                    .map(|(net, _)| *net)
                    .collect();

                if length <= minimum && reference_nets.len() < 2 {
                    return None;
                }

                let at = uncovered
                    .0
                    .first()
                    .and_then(|l| l.0.first())
                    .or_else(|| lines.0[0].0.first())
                    .map_or([0.0, 0.0], |c| [c.x, c.y]);

                Some((reference, length, reference_nets, at))
            })
            .collect();

        if broken.len() < references.len() {
            continue;
        }

        for (reference, length, reference_nets, at) in broken {
            report.plane_crossings.push(PlaneCrossing {
                net: net_name(board, item.net_numbers[0]),
                trace: item.id,
                layer: layer_name(board, layer),
                reference_layer: layer_name(board, reference),
                reference_nets: reference_nets.iter().map(|&n| net_name(board, n)).collect(),
                uncovered_mm: length * mm,
                location: at,
            });
        }
    }

    for change in layer_changes(board, &planes, &nets, return_net) {
        let nearest = nearest_return(board, change.center, &change.return_nets);

        if nearest.is_some_and(|d| d * mm <= max_distance_mm) {
            continue;
        }

        report.layer_changes.push(LayerChange {
            net: net_name(board, change.net),
            via: change.via,
            layers: change
                .layers
                .iter()
                .map(|&l| layer_name(board, l))
                .collect(),
            return_nets: change
                .return_nets
                .iter()
                .map(|&n| net_name(board, n))
                .collect(),
            nearest_return_mm: nearest.map(|d| d * mm),
            location: [change.center.x, change.center.y],
        });
    }

    report
}

struct Change {
    net: i32,
    via: i32,
    center: FloatPoint,
    layers: BTreeSet<i32>,
    return_nets: BTreeSet<i32>,
}

fn layer_changes(
    board: &BasicBoard,
    planes: &Planes,
    nets: &BTreeSet<i32>,
    return_net: Option<i32>,
) -> Vec<Change> {
    let mut changes = Vec::new();

    for via in board.items().filter(|i| i.is_via()) {
        let Some(&net) = via.net_numbers.iter().find(|n| nets.contains(n)) else {
            continue;
        };
        let Some(center) = via.drill_center_point(board).map(|p| p.to_float()) else {
            continue;
        };
        let layers: BTreeSet<i32> = board
            .items()
            .filter(|i| i.contains_net(net))
            .filter_map(|i| match &i.kind {
                ItemKind::PolylineTrace(t) => {
                    let corners = t.polyline.corner_approx_arr();
                    let ends = [corners.first(), corners.last()];

                    ends.into_iter()
                        .flatten()
                        .any(|c| c.distance(center) < 1.0)
                        .then_some(t.layer)
                }
                _ => None,
            })
            .collect();

        if layers.len() < 2 {
            continue;
        }

        let return_nets: BTreeSet<i32> = match return_net {
            Some(n) => BTreeSet::from([n]),
            None => layers
                .iter()
                .flat_map(|&l| planes.references(board, l))
                .flat_map(|r| planes.nets_at(r, center))
                .collect(),
        };

        if return_nets.is_empty() {
            continue;
        }

        changes.push(Change {
            net,
            via: via.id,
            center,
            layers,
            return_nets,
        });
    }

    changes
}

fn spans_layers(item: &Item, board: &BasicBoard) -> bool {
    item.first_layer(board) < item.last_layer(board)
}

fn nearest_return(
    board: &BasicBoard,
    center: FloatPoint,
    return_nets: &BTreeSet<i32>,
) -> Option<f64> {
    board
        .items()
        .filter(|i| matches!(i.kind, ItemKind::Via(_) | ItemKind::Pin(_)))
        .filter(|i| i.net_numbers.iter().any(|n| return_nets.contains(n)))
        .filter(|i| spans_layers(i, board))
        .filter_map(|i| i.drill_center_point(board))
        .map(|p| p.to_float().distance(center))
        .min_by(f64::total_cmp)
}

fn return_via_info(board: &BasicBoard, net: i32, layers: &BTreeSet<i32>) -> Option<ViaInfo> {
    let padstacks = board.library.padstacks.as_ref()?;
    let rule = board
        .rules
        .nets
        .get(net)
        .and_then(|n| board.rules.net_classes.get(n.net_class()).via_rule())
        .or_else(|| board.rules.default_via_rule())?;
    let (low, high) = (*layers.first()?, *layers.last()?);

    board
        .rules
        .via_rules
        .get(rule)
        .vias()
        .iter()
        .map(|&v| board.rules.via_infos.get(v))
        .find(|info| {
            padstacks
                .get(info.padstack())
                .is_some_and(|p| p.from_layer() <= low && p.to_layer() >= high)
        })
        .cloned()
}

pub fn place_return_vias(
    board: &mut BasicBoard,
    nets: &BTreeSet<i32>,
    return_net: i32,
    max_distance_mm: f64,
) -> usize {
    let planes = Planes::of(board);
    let mut excluded = planes.nets();
    excluded.insert(return_net);
    let nets = signal_nets(nets, &excluded);
    let units_per_mm = 1000.0 / board_unit_to_um(board);
    let max_distance = max_distance_mm * units_per_mm;
    let step = PLACEMENT_STEP_UM * units_per_mm / 1000.0;
    let return_nets = BTreeSet::from([return_net]);
    let clearance_class = board.rules.nets.get(return_net).map_or(1, |n| {
        board
            .rules
            .net_classes
            .get(n.net_class())
            .trace_clearance_class()
    });
    let mut placed = 0;

    for change in layer_changes(board, &planes, &nets, Some(return_net)) {
        if nearest_return(board, change.center, &return_nets).is_some_and(|d| d <= max_distance) {
            continue;
        }

        let Some(info) = return_via_info(board, return_net, &change.layers) else {
            continue;
        };
        let mut radius = step;

        'search: while radius <= max_distance {
            for k in 0..PLACEMENT_ANGLES {
                let angle = TAU * k as f64 / PLACEMENT_ANGLES as f64;
                let at = Point::Int(IntPoint::new(
                    (change.center.x + radius * angle.cos()).round() as i32,
                    (change.center.y + radius * angle.sin()).round() as i32,
                ));
                let request = || ViaRequest {
                    via_info: &info,
                    location: &at,
                    net_numbers: std::slice::from_ref(&return_net),
                    trace_pen_half_width_arr: None,
                    trace_clearance_class: clearance_class,
                    attach_smd_allowed: Some(false),
                };

                if forced_via_inserter::check(board, request(), ShoveDepths::new(0, 0))
                    && forced_via_inserter::insert(board, request(), ShoveDepths::new(0, 0))
                {
                    placed += 1;
                    break 'search;
                }
            }

            radius += step;
        }
    }

    placed
}
