use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::TAU;
use std::ops::RangeInclusive;

use geo::{
    Area as _, BooleanOps, Buffer, Coord, Distance, Euclidean, Intersects, Length, LineString,
    MultiLineString, MultiPolygon, Rect,
};
use oxitrace_geometry::{
    Area, FloatPoint, IntBox, IntPoint, Point, PolygonShape, PolylineArea, PolylineShape, Shape,
};

use crate::actions::forced_via_inserter::{self, ViaRequest};
use crate::drc::board_unit_to_um;
use crate::facade::BasicBoard;
use crate::items::{Item, ItemKind, ItemSet};
use crate::optimize::trace_shover::ShoveDepths;
use crate::rules::via_info::ViaInfo;
use crate::zone_islands::{area_polygon, shape_polygon};

const PLACEMENT_ANGLES: usize = 16;
const PLACEMENT_STEP_UM: f64 = 50.0;
const BRIDGE_CORRIDOR_UM: f64 = 1000.0;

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
    pub over_gap: bool,
    pub nearest_return_mm: Option<f64>,
    pub location: [f64; 2],
}

#[derive(Clone, Debug, Default)]
pub struct ReturnPathReport {
    pub plane_crossings: Vec<PlaneCrossing>,
    pub layer_changes: Vec<LayerChange>,
    pub unavoidable: BTreeMap<String, usize>,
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

        let references: Vec<i32> = self
            .by_layer
            .keys()
            .copied()
            .filter(|&l| l != layer && distance(l) <= nearest + 1e-9)
            .collect();

        if references.is_empty() && self.by_layer.contains_key(&layer) {
            return vec![layer];
        }

        references
    }

    fn nets_near(&self, layer: i32, at: FloatPoint, radius: f64) -> BTreeSet<i32> {
        let point = geo::Point::new(at.x, at.y);

        self.by_layer
            .get(&layer)
            .into_iter()
            .flatten()
            .filter(|(_, copper)| Euclidean.distance(copper, &point) <= radius)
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

fn pin_exit(board: &BasicBoard, net: i32, layer: i32) -> f64 {
    let keepout_class = board.rules.clearance_matrix.get_no("null").unwrap_or(0) as i32;

    board.rules.nets.get(net).map_or(0.0, |n| {
        let class = board.rules.net_classes.get(n.net_class());
        let clearance = board.rules.clearance_matrix.value(
            class.trace_clearance_class(),
            keepout_class,
            layer,
            true,
        );

        f64::from(class.trace_half_width(layer) + clearance)
    }) + split_tolerance(board)
}

fn pin_clearings(pins: &[&PinEscape], reach: f64) -> MultiPolygon {
    pins.iter().fold(MultiPolygon(Vec::new()), |all, p| {
        let square = Rect::new(
            Coord {
                x: p.center.x() - reach,
                y: p.center.y() - reach,
            },
            Coord {
                x: p.center.x() + reach,
                y: p.center.y() + reach,
            },
        );

        all.union(&p.pad).union(&square.to_polygon())
    })
}

pub fn bridge_keepouts(board: &BasicBoard, net: i32) -> Vec<(i32, Area)> {
    let planes = Planes::of(board);
    let margin = 500.0 / board_unit_to_um(board);
    let width = BRIDGE_CORRIDOR_UM / board_unit_to_um(board);
    let tolerance = split_tolerance(board);
    let pins = pin_escapes(board, net);
    let mut corridors: BTreeMap<i32, MultiPolygon> = BTreeMap::new();

    for item in board
        .items()
        .filter(|i| i.trace().is_some() && i.net_numbers == [net])
    {
        let Some((layer, line)) = trace_line(item) else {
            continue;
        };
        let lines = MultiLineString(vec![line.clone()]);
        let corridor = planes
            .references(board, layer)
            .into_iter()
            .map(|reference| {
                let over: Vec<i32> = planes.by_layer[&reference]
                    .iter()
                    .filter(|(_, c)| Euclidean.length(&c.clip(&lines, false)) > tolerance)
                    .map(|(n, _)| *n)
                    .collect();
                let [own] = over[..] else {
                    return MultiPolygon(Vec::new());
                };

                planes.by_layer[&reference]
                    .iter()
                    .filter(|(n, _)| *n != own)
                    .fold(MultiPolygon(Vec::new()), |all, (_, c)| all.union(c))
                    .intersection(&line.buffer(width))
            })
            .reduce(|all, c| all.intersection(&c))
            .unwrap_or(MultiPolygon(Vec::new()));
        let entry = corridors.entry(layer).or_insert(MultiPolygon(Vec::new()));

        *entry = entry.union(&corridor);
    }

    corridors
        .into_iter()
        .flat_map(|(layer, corridor)| {
            let on_layer: Vec<&PinEscape> =
                pins.iter().filter(|p| p.layers.contains(&layer)).collect();

            corridor
                .difference(&pin_clearings(&on_layer, pin_exit(board, net, layer)))
                .0
                .into_iter()
                .filter(|p| p.unsigned_area() > margin * margin)
                .filter_map(|p| polygon_area(&p))
                .map(move |area| (layer, area))
                .collect::<Vec<_>>()
        })
        .collect()
}

pub fn plane_gap_keepouts(board: &BasicBoard, net: i32) -> Vec<Vec<(i32, Area)>> {
    let planes = Planes::of(board);
    let margin = 500.0 / board_unit_to_um(board);
    let tolerance = split_tolerance(board);
    let everything = board_rect(board);
    let pins = pin_escapes(board, net);
    let layers = board.layer_structure.layers.len() as i32;
    let state = |pin: &PinEscape, layer: i32| -> BTreeSet<i32> {
        let at = FloatPoint {
            x: pin.center.x(),
            y: pin.center.y(),
        };

        planes
            .references(board, layer)
            .into_iter()
            .flat_map(|r| planes.nets_near(r, at, tolerance))
            .collect()
    };
    let mut states: Vec<Option<i32>> = pins
        .iter()
        .flat_map(|p| p.layers.clone().flat_map(|l| state(p, l)))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(Some)
        .collect();

    if states.is_empty() {
        states.push(None);
    }

    states
        .into_iter()
        .map(|own| {
            (0..layers)
                .flat_map(|layer| {
                    let on_layer: Vec<&PinEscape> =
                        pins.iter().filter(|p| p.layers.contains(&layer)).collect();
                    let (free, blocked): (Vec<&PinEscape>, Vec<&PinEscape>) =
                        on_layer.iter().partition(|p| {
                            let at = state(p, layer);

                            at.is_empty() || own.is_none_or(|n| at.contains(&n))
                        });
                    let reach = pin_exit(board, net, layer);
                    let (free, blocked) =
                        (pin_clearings(&free, reach), pin_clearings(&blocked, reach));
                    let gaps = planes
                        .references(board, layer)
                        .into_iter()
                        .map(|reference| {
                            let foreign = planes.by_layer[&reference]
                                .iter()
                                .filter(|(n, _)| own.is_some_and(|o| o != *n))
                                .fold(MultiPolygon(Vec::new()), |all, (_, c)| all.union(c));

                            reference_gaps(&planes, reference, &everything, &on_layer, margin)
                                .union(&foreign)
                                .union(&blocked)
                                .difference(&free)
                        })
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
    layers: RangeInclusive<i32>,
}

fn pin_escapes(board: &BasicBoard, net: i32) -> Vec<PinEscape> {
    board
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
                center: {
                    let at = item_center(i, board);

                    geo::Point::new(at.x, at.y)
                },
                half_size: pad.width().max(pad.height()) / 2.0,
                pad: MultiPolygon(vec![pad.to_polygon()]),
                layers: i.first_layer(board)..=i.last_layer(board),
            }
        })
        .collect()
}

fn reference_gaps(
    planes: &Planes,
    reference: i32,
    everything: &MultiPolygon,
    pins: &[&PinEscape],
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
            Some((_, own)) => square.union(&pin.pad).intersection(own),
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

    let pads = pins
        .iter()
        .fold(MultiPolygon(Vec::new()), |all, pin| all.union(&pin.pad));

    everything
        .difference(copper)
        .difference(&escapes)
        .union(&splits)
        .difference(&pads)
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
    let mut report = ReturnPathReport {
        plane_crossings: plane_crossings(board, &planes, &nets),
        ..ReturnPathReport::default()
    };

    for change in layer_changes(board, &planes, &nets, return_net) {
        let nearest = nearest_return(board, change.center, &change.return_nets);
        let transition = change.over_gap || (return_net.is_none() && change.return_nets.len() > 1);

        if !transition && nearest.is_some_and(|d| d * mm <= max_distance_mm) {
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
            over_gap: change.over_gap,
            nearest_return_mm: nearest.map(|d| d * mm),
            location: [change.center.x, change.center.y],
        });
    }

    report.unavoidable = unavoidable_transitions(board, &planes, &nets)
        .into_iter()
        .filter(|(_, count)| *count > 0)
        .map(|(net, count)| (net_name(board, net), count))
        .collect();

    report
}

type PieceKey = (usize, usize, usize);

type SplitEnds = (bool, Vec<FloatPoint>);

struct Measured {
    trace: i32,
    net: i32,
    layer: i32,
    minimum: f64,
    references: Vec<i32>,
    split: Vec<Vec<i32>>,
    junction_only: Vec<bool>,
    ends: Vec<Vec<FloatPoint>>,
    pieces: Vec<Vec<LineString>>,
    void_pins: Vec<Vec<(i64, i64)>>,
    start: [f64; 2],
}

fn plane_crossings(
    board: &BasicBoard,
    planes: &Planes,
    nets: &BTreeSet<i32>,
) -> Vec<PlaneCrossing> {
    let mm = board_unit_to_um(board) / 1000.0;
    let tolerance = split_tolerance(board);
    let mut anchors: BTreeMap<i32, Vec<(IntBox, FloatPoint, bool)>> = BTreeMap::new();

    for item in board.items().filter(|i| i.is_pin() || i.is_via()) {
        let anchor = (
            item.bounding_box(board),
            item_center(item, board),
            item.is_pin(),
        );

        for net in item.net_numbers.iter().filter(|n| nets.contains(n)) {
            anchors.entry(*net).or_default().push(anchor);
        }
    }

    let mut measured: Vec<Measured> = Vec::new();

    for item in board
        .items()
        .filter(|i| i.net_numbers.iter().any(|n| nets.contains(n)))
    {
        let ItemKind::PolylineTrace(trace) = &item.kind else {
            continue;
        };
        let Some((layer, line)) = trace_line(item) else {
            continue;
        };
        let net = item.net_numbers[0];
        let own = anchors.get(&net).map(Vec::as_slice).unwrap_or_default();
        let anchor_of = |at: Coord| {
            let at = FloatPoint { x: at.x, y: at.y };

            own.iter()
                .filter(|(b, _, _)| contains(b, at))
                .map(|(_, c, pin)| (*c, *pin))
                .min_by(|a, b| a.0.distance(at).total_cmp(&b.0.distance(at)))
        };
        let mut coords = line.0;
        let (Some(&first), Some(&last)) = (coords.first(), coords.last()) else {
            continue;
        };
        let mut free_ends = Vec::new();
        let mut pin_ends = Vec::new();

        match anchor_of(first) {
            Some((c, pin)) => {
                coords.insert(0, Coord { x: c.x, y: c.y });
                pin_ends.extend(pin.then_some(c));
            }
            None => free_ends.push(FloatPoint {
                x: first.x,
                y: first.y,
            }),
        }

        match anchor_of(last) {
            Some((c, pin)) => {
                coords.push(Coord { x: c.x, y: c.y });
                pin_ends.extend(pin.then_some(c));
            }
            None => free_ends.push(FloatPoint {
                x: last.x,
                y: last.y,
            }),
        }

        coords.dedup();

        let lines = MultiLineString(vec![LineString(coords)]);
        let half_width = f64::from(trace.half_width);
        let references = planes.references(board, layer);
        let (split, ends): (Vec<Vec<i32>>, Vec<SplitEnds>) = references
            .iter()
            .map(|&reference| {
                let body: BTreeSet<i32> = planes.by_layer[&reference]
                    .iter()
                    .filter(|(_, c)| Euclidean.length(&c.clip(&lines, false)) > tolerance)
                    .map(|(n, _)| *n)
                    .collect();

                if body.is_empty() {
                    return (Vec::new(), (false, Vec::new()));
                }

                let mut touched = body.clone();
                let mut junctions = Vec::new();

                for &end in &free_ends {
                    let near = planes.nets_near(reference, end, half_width);

                    if body.len() < 2 && !near.is_subset(&body) {
                        junctions.push(end);
                    }

                    touched.extend(near);
                }

                if touched.len() < 2 {
                    return (Vec::new(), (false, Vec::new()));
                }

                let ends = if body.len() < 2 {
                    (true, junctions)
                } else {
                    (false, free_ends.clone())
                };

                (touched.into_iter().collect(), ends)
            })
            .unzip();
        let (junction_only, ends) = ends.into_iter().unzip();
        let pieces = references
            .iter()
            .map(|reference| planes.copper[reference].clip(&lines, true).0)
            .collect();
        let void_pins = references
            .iter()
            .map(|reference| {
                pin_ends
                    .iter()
                    .filter(|c| {
                        let point = geo::Point::new(c.x, c.y);

                        Euclidean.distance(&planes.copper[reference], &point)
                            > 4.0 * half_width + 2.0 * tolerance
                    })
                    .map(|c| (c.x.round() as i64, c.y.round() as i64))
                    .collect()
            })
            .collect();
        let start = lines.0[0].0.first().map_or([0.0, 0.0], |c| [c.x, c.y]);

        measured.push(Measured {
            trace: item.id,
            net,
            layer,
            minimum: 4.0 * half_width,
            references,
            split,
            junction_only,
            ends,
            pieces,
            void_pins,
            start,
        });
    }

    let mut owner: BTreeMap<PieceKey, i32> = BTreeMap::new();
    let mut components: BTreeMap<i32, i32> = BTreeMap::new();
    let mut keys: BTreeMap<(i32, i32, i32), Vec<PieceKey>> = BTreeMap::new();

    for (m, trace) in measured.iter().enumerate() {
        for (r, pieces) in trace.pieces.iter().enumerate() {
            for p in 0..pieces.len() {
                owner.insert((m, r, p), owner.len() as i32);
                keys.entry((trace.net, trace.layer, trace.references[r]))
                    .or_default()
                    .push((m, r, p));
            }
        }
    }

    let ends = |(m, r, p): PieceKey| {
        let piece = &measured[m].pieces[r][p];

        [piece.0.first().copied(), piece.0.last().copied()]
    };

    for list in keys.values() {
        for (a, &i) in list.iter().enumerate() {
            for &j in &list[a + 1..] {
                let touching = ends(i).into_iter().flatten().any(|x| {
                    ends(j)
                        .into_iter()
                        .flatten()
                        .any(|y| (x.x - y.x).hypot(x.y - y.y) <= 2.0 * tolerance)
                });

                if touching {
                    unite(&mut components, owner[&i], owner[&j]);
                }
            }
        }
    }

    let mut lengths: BTreeMap<i32, (f64, f64)> = BTreeMap::new();

    for (&(m, r, p), &id) in &owner {
        let root = find(&mut components, id);
        let entry = lengths.entry(root).or_insert((0.0, 0.0));
        entry.0 += Euclidean.length(&measured[m].pieces[r][p]);
        entry.1 = entry.1.max(measured[m].minimum);
    }

    let mut claimed = BTreeSet::new();
    let mut claimed_pins = BTreeSet::new();
    let mut crossings = Vec::new();
    let mut pinned = BTreeSet::new();
    let mut claimed_ends: Vec<(i32, i32, FloatPoint)> = Vec::new();
    let near_claimed =
        |claimed: &[(i32, i32, FloatPoint)], net: i32, reference: i32, at: FloatPoint| {
            claimed
                .iter()
                .any(|&(n, r, c)| n == net && r == reference && c.distance(at) <= 2.0 * tolerance)
        };

    for trace in &measured {
        for (r, &reference) in trace.references.iter().enumerate() {
            if !trace.split[r].is_empty() && !trace.junction_only[r] {
                claimed_ends.extend(trace.ends[r].iter().map(|&end| (trace.net, reference, end)));
            }
        }
    }

    for (m, trace) in measured.iter().enumerate() {
        for r in 0..trace.references.len() {
            if trace.void_pins[r].is_empty() {
                continue;
            }

            for (p, piece) in trace.pieces[r].iter().enumerate() {
                let at_pin = [piece.0.first(), piece.0.last()]
                    .into_iter()
                    .flatten()
                    .any(|c| {
                        trace.void_pins[r].iter().any(|&(x, y)| {
                            (c.x - x as f64).hypot(c.y - y as f64) <= 2.0 * tolerance
                        })
                    });

                if at_pin {
                    pinned.insert(find(&mut components, owner[&(m, r, p)]));
                }
            }
        }
    }

    for (m, trace) in measured.iter().enumerate() {
        let over: Vec<Vec<i32>> = (0..trace.references.len())
            .map(|r| {
                (0..trace.pieces[r].len())
                    .map(|p| find(&mut components, owner[&(m, r, p)]))
                    .filter(|root| lengths[root].0 > lengths[root].1)
                    .collect()
            })
            .collect();
        let broken =
            (0..trace.references.len()).all(|r| !trace.split[r].is_empty() || !over[r].is_empty());

        if !broken {
            continue;
        }

        for (r, &reference) in trace.references.iter().enumerate() {
            let mut units = 0;

            if !over[r].is_empty() {
                for &pin in &trace.void_pins[r] {
                    units += usize::from(claimed_pins.insert((trace.net, reference, pin)));
                }

                for &root in &over[r] {
                    if !pinned.contains(&root) {
                        units += usize::from(claimed.insert(root));
                    }
                }
            }

            let fresh = !trace.junction_only[r]
                || trace.ends[r]
                    .iter()
                    .any(|&end| !near_claimed(&claimed_ends, trace.net, reference, end));

            if !trace.split[r].is_empty() && fresh {
                units = units.max(1);

                if trace.junction_only[r] {
                    claimed_ends
                        .extend(trace.ends[r].iter().map(|&end| (trace.net, reference, end)));
                }
            }

            let uncovered = trace.pieces[r]
                .iter()
                .map(|l| Euclidean.length(l))
                .sum::<f64>();
            let at = trace.pieces[r]
                .first()
                .and_then(|l| l.0.first())
                .map_or(trace.start, |c| [c.x, c.y]);

            crossings.extend((0..units).map(|_| PlaneCrossing {
                net: net_name(board, trace.net),
                trace: trace.trace,
                layer: layer_name(board, trace.layer),
                reference_layer: layer_name(board, reference),
                reference_nets: trace.split[r].iter().map(|&n| net_name(board, n)).collect(),
                uncovered_mm: uncovered * mm,
                location: at,
            }));
        }
    }

    crossings
}

fn item_center(item: &Item, board: &BasicBoard) -> FloatPoint {
    item.drill_center_point(board)
        .map(|p| p.to_float())
        .unwrap_or_else(|| {
            let b = item.bounding_box(board);

            FloatPoint {
                x: (f64::from(b.ll.x) + f64::from(b.ur.x)) / 2.0,
                y: (f64::from(b.ll.y) + f64::from(b.ur.y)) / 2.0,
            }
        })
}

fn contains(b: &IntBox, at: FloatPoint) -> bool {
    at.x >= f64::from(b.ll.x)
        && at.x <= f64::from(b.ur.x)
        && at.y >= f64::from(b.ll.y)
        && at.y <= f64::from(b.ur.y)
}

fn split_tolerance(board: &BasicBoard) -> f64 {
    1.0 / board_unit_to_um(board)
}

fn board_rect(board: &BasicBoard) -> MultiPolygon {
    let b = board.bounding_box;

    MultiPolygon(vec![
        Rect::new(
            Coord {
                x: f64::from(b.ll.x),
                y: f64::from(b.ll.y),
            },
            Coord {
                x: f64::from(b.ur.x),
                y: f64::from(b.ur.y),
            },
        )
        .to_polygon(),
    ])
}

fn unavoidable_transitions(
    board: &BasicBoard,
    planes: &Planes,
    nets: &BTreeSet<i32>,
) -> BTreeMap<i32, usize> {
    let mut reference_of = BTreeMap::new();

    for (layer, info) in board.layer_structure.layers.iter().enumerate() {
        if !info.is_signal {
            continue;
        }

        match planes.references(board, layer as i32).as_slice() {
            [reference] => reference_of.insert(layer as i32, *reference),
            _ => return BTreeMap::new(),
        };
    }

    let everything = board_rect(board);
    let voids: BTreeMap<i32, MultiPolygon> = reference_of
        .values()
        .map(|&r| (r, everything.difference(&planes.copper[&r])))
        .collect();

    nets.iter()
        .map(|&net| {
            let count = net_transitions(board, planes, &reference_of, &voids, net);

            (net, count)
        })
        .collect()
}

fn net_transitions(
    board: &BasicBoard,
    planes: &Planes,
    reference_of: &BTreeMap<i32, i32>,
    voids: &BTreeMap<i32, MultiPolygon>,
    net: i32,
) -> usize {
    let Some(class) = board
        .rules
        .nets
        .get(net)
        .map(|n| board.rules.net_classes.get(n.net_class()))
    else {
        return 0;
    };
    let pins = pin_escapes(board, net);
    let tolerance = split_tolerance(board);
    let half = |layer: i32| f64::from(class.trace_half_width(layer));
    let mut groups: BTreeMap<i32, i32> = BTreeMap::new();

    for i in 0..pins.len() {
        for j in i + 1..pins.len() {
            if pins[i].pad.intersects(&pins[j].pad) {
                unite(&mut groups, i as i32, j as i32);
            }
        }
    }

    let mut members: BTreeMap<i32, Vec<usize>> = BTreeMap::new();

    for i in 0..pins.len() {
        members
            .entry(find(&mut groups, i as i32))
            .or_default()
            .push(i);
    }

    if members.len() < 2 {
        return 0;
    }

    let mut labels: BTreeMap<i32, i32> = BTreeMap::new();

    for (&reference, void) in voids.iter().filter(|_| members.len() > 2) {
        let grow = reference_of
            .iter()
            .filter(|(_, r)| **r == reference)
            .map(|(&layer, _)| 2.0 * half(layer) + 2.0 * tolerance)
            .fold(0.0, f64::max);
        let zones = &planes.by_layer[&reference];
        let grown: Vec<MultiPolygon> = zones.iter().map(|(_, c)| c.buffer(grow)).collect();

        for i in 0..zones.len() {
            for j in i + 1..zones.len() {
                let bridge = grown[i].intersection(&grown[j]).intersection(void);

                if bridge.unsigned_area() > tolerance * tolerance {
                    unite(&mut labels, zones[i].0, zones[j].0);
                }
            }
        }
    }

    let mut labelled: Vec<BTreeSet<i32>> = Vec::new();
    let mut void_groups: Vec<Vec<usize>> = Vec::new();

    for list in members.values() {
        let mut found = BTreeSet::new();

        for &i in list {
            let at = FloatPoint {
                x: pins[i].center.x(),
                y: pins[i].center.y(),
            };

            for layer in pins[i].layers.clone() {
                let Some(&reference) = reference_of.get(&layer) else {
                    continue;
                };

                found.extend(planes.nets_near(reference, at, tolerance));

                if Euclidean.distance(&voids[&reference], &pins[i].center) <= tolerance {
                    found.extend(planes.nets_near(
                        reference,
                        at,
                        4.0 * half(layer) + 2.0 * tolerance,
                    ));
                }
            }
        }

        for pair in found.iter().copied().collect::<Vec<_>>().windows(2) {
            unite(&mut labels, pair[0], pair[1]);
        }

        let own: Vec<&PinEscape> = (0..pins.len())
            .filter(|i| !list.contains(i))
            .map(|i| &pins[i])
            .collect();
        let private = found.len() == 1
            && list.iter().all(|&i| {
                pins[i].layers.clone().all(|layer| {
                    reference_of.get(&layer).is_some_and(|&reference| {
                        let state = *found.first().unwrap_or(&0);

                        pocket_vias(
                            board,
                            planes,
                            net,
                            &own,
                            &pins[i],
                            (layer, reference),
                            state,
                        )
                        .is_some_and(|sites| !via_fits(board, net, &sites))
                    })
                })
            });

        if found.is_empty() {
            void_groups.push(list.clone());
        } else if private {
            labelled.push(BTreeSet::from([-1 - labelled.len() as i32]));
        } else {
            labelled.push(found);
        }
    }

    let reach = pins
        .iter()
        .flat_map(|p| p.layers.clone())
        .map(|layer| 4.0 * half(layer) + 2.0 * tolerance)
        .fold(0.0, f64::max);
    let mut clusters: BTreeMap<i32, i32> = BTreeMap::new();

    for (a, first) in void_groups.iter().enumerate() {
        for (b, second) in void_groups.iter().enumerate().skip(a + 1) {
            let near = first.iter().any(|&i| {
                second
                    .iter()
                    .any(|&j| Euclidean.distance(&pins[i].center, &pins[j].center) <= reach)
            });

            if near {
                unite(&mut clusters, a as i32, b as i32);
            }
        }
    }

    let cluster_count = (0..void_groups.len())
        .map(|g| find(&mut clusters, g as i32))
        .collect::<BTreeSet<_>>()
        .len();
    let labelled: Vec<BTreeSet<i32>> = labelled
        .into_iter()
        .map(|s| s.iter().map(|&n| find(&mut labels, n)).collect())
        .collect();
    let void_bound = if labelled.is_empty() && cluster_count < 2 {
        0
    } else {
        cluster_count
    };

    void_bound.max(hitting_set(&labelled).saturating_sub(1))
}

fn pocket_vias(
    board: &BasicBoard,
    planes: &Planes,
    net: i32,
    own: &[&PinEscape],
    pin: &PinEscape,
    (layer, reference): (i32, i32),
    state: i32,
) -> Option<MultiPolygon> {
    let class = board
        .rules
        .nets
        .get(net)
        .map(|n| board.rules.net_classes.get(n.net_class()))?;
    let via_radius = smallest_via_radius(board, net)?;
    let tolerance = split_tolerance(board);
    let window = 2000.0 / board_unit_to_um(board);
    let center = pin.center;
    let frame = Rect::new(
        Coord {
            x: center.x() - window,
            y: center.y() - window,
        },
        Coord {
            x: center.x() + window,
            y: center.y() + window,
        },
    );
    let foreign = planes.by_layer[&reference]
        .iter()
        .filter(|(n, _)| *n != state)
        .fold(MultiPolygon(Vec::new()), |all, (_, c)| all.union(c));
    let passable = MultiPolygon(vec![frame.to_polygon()]).difference(&foreign);
    let trace_class = class.trace_clearance_class();
    let half_width = f64::from(class.trace_half_width(layer));
    let pads: Vec<(geo::Polygon, f64)> = board
        .items()
        .filter(|i| i.is_pin() && !i.contains_net(net))
        .filter_map(|i| {
            let shape = i.drill_shape_on_layer(board, layer)?;
            let polygon = shape_polygon(&shape)?;

            if !polygon.intersects(&frame) {
                return None;
            }

            let clearance = board.rules.clearance_matrix.value(
                trace_class,
                i.clearance_class as i32,
                layer,
                false,
            );

            Some((polygon, f64::from(clearance)))
        })
        .collect();
    let blocked = |by: f64| {
        pads.iter()
            .fold(MultiPolygon(Vec::new()), |all, (pad, clearance)| {
                all.union(&pad.buffer(by + clearance))
            })
    };
    let free = passable.difference(&blocked(half_width));
    let pocket = free
        .0
        .iter()
        .find(|p| Euclidean.distance(*p, &center) <= tolerance)?;
    let bounds = geo::BoundingRect::bounding_rect(pocket)?;
    let inside = bounds.min().x > frame.min().x + tolerance
        && bounds.min().y > frame.min().y + tolerance
        && bounds.max().x < frame.max().x - tolerance
        && bounds.max().y < frame.max().y - tolerance;

    if !inside
        || own
            .iter()
            .any(|p| Euclidean.distance(pocket, &p.center) <= tolerance)
    {
        return None;
    }

    Some(
        MultiPolygon(vec![pocket.clone()])
            .difference(&foreign.buffer(4.0 * half_width + tolerance))
            .difference(&blocked(via_radius)),
    )
}

fn site_points(board: &BasicBoard, sites: &MultiPolygon) -> Option<Vec<geo::Point>> {
    let tolerance = split_tolerance(board);

    if sites.unsigned_area() <= tolerance * tolerance {
        return Some(Vec::new());
    }

    let bounds = geo::BoundingRect::bounding_rect(sites)?;
    let step = 20.0 / board_unit_to_um(board);
    let columns = ((bounds.width() / step).ceil() as usize).max(1);
    let rows = ((bounds.height() / step).ceil() as usize).max(1);

    if columns * rows > 4096 {
        return None;
    }

    Some(
        (0..=columns)
            .flat_map(|c| (0..=rows).map(move |r| (c, r)))
            .map(|(c, r)| {
                geo::Point::new(
                    bounds.min().x + c as f64 * step,
                    bounds.min().y + r as f64 * step,
                )
            })
            .filter(|p| sites.intersects(p))
            .collect(),
    )
}

fn through_via(board: &BasicBoard, net: i32) -> Option<(ViaInfo, i32)> {
    let layer_count = board.layer_structure.layers.len() as i32;
    let info = return_via_info(board, net, &BTreeSet::from([0, layer_count - 1]))?;
    let clearance_class = board
        .rules
        .nets
        .get(net)
        .map(|n| board.rules.net_classes.get(n.net_class()))?
        .trace_clearance_class();

    Some((info, clearance_class))
}

fn via_allowed(board: &mut BasicBoard, net: i32, via: &(ViaInfo, i32), at: geo::Point) -> bool {
    let location = Point::Int(IntPoint::new(at.x().round() as i32, at.y().round() as i32));
    let request = || ViaRequest {
        via_info: &via.0,
        location: &location,
        net_numbers: std::slice::from_ref(&net),
        trace_pen_half_width_arr: None,
        trace_clearance_class: via.1,
        attach_smd_allowed: None,
    };

    forced_via_inserter::check(board, request(), ShoveDepths::new(0, 0))
}

fn via_fits(board: &BasicBoard, net: i32, sites: &MultiPolygon) -> bool {
    let (Some(points), Some(via)) = (site_points(board, sites), through_via(board, net)) else {
        return true;
    };

    if points.is_empty() {
        return false;
    }

    let mut scratch = board.deep_copy();
    let routes: ItemSet = scratch
        .items()
        .filter(|i| (i.trace().is_some() || i.is_via()) && !i.is_user_fixed())
        .map(|i| (i.key(), i.clone()))
        .collect();

    scratch.remove_items(&routes);

    points
        .into_iter()
        .any(|p| via_allowed(&mut scratch, net, &via, p))
}

fn smallest_via_radius(board: &BasicBoard, net: i32) -> Option<f64> {
    let padstacks = board.library.padstacks.as_ref()?;
    let rule = board
        .rules
        .nets
        .get(net)
        .and_then(|n| board.rules.net_classes.get(n.net_class()).via_rule())
        .or_else(|| board.rules.default_via_rule())?;

    board
        .rules
        .via_rules
        .get(rule)
        .vias()
        .iter()
        .filter_map(|&v| padstacks.get(board.rules.via_infos.get(v).padstack()))
        .map(|p| p.smallest_radius())
        .min_by(f64::total_cmp)
}

fn hitting_set(sets: &[BTreeSet<i32>]) -> usize {
    let universe: Vec<i32> = sets
        .iter()
        .flatten()
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    if sets.is_empty() || universe.len() > 16 {
        return usize::from(!sets.is_empty());
    }

    (1u32..1 << universe.len())
        .filter(|mask| {
            sets.iter().all(|s| {
                universe
                    .iter()
                    .enumerate()
                    .any(|(bit, n)| mask & (1 << bit) != 0 && s.contains(n))
            })
        })
        .map(u32::count_ones)
        .min()
        .unwrap_or(1) as usize
}

fn find(parent: &mut BTreeMap<i32, i32>, x: i32) -> i32 {
    let up = *parent.entry(x).or_insert(x);

    if up == x {
        return x;
    }

    let top = find(parent, up);
    parent.insert(x, top);

    top
}

fn unite(parent: &mut BTreeMap<i32, i32>, a: i32, b: i32) {
    let (a, b) = (find(parent, a), find(parent, b));

    if a != b {
        parent.insert(a.max(b), a.min(b));
    }
}

struct Change {
    over_gap: bool,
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
    let tolerance = split_tolerance(board);
    let radius = |net: i32, layer: i32| {
        board.rules.nets.get(net).map_or(0.0, |n| {
            let class = board.rules.net_classes.get(n.net_class());

            4.0 * f64::from(class.trace_half_width(layer))
        }) + tolerance
    };

    for via in board
        .items()
        .filter(|i| i.is_via() || (i.is_pin() && spans_layers(i, board)))
    {
        let Some(&net) = via.net_numbers.iter().find(|n| nets.contains(n)) else {
            continue;
        };
        let Some(center) = via.drill_center_point(board).map(|p| p.to_float()) else {
            continue;
        };
        let reach = via.bounding_box(board);
        let layers: BTreeSet<i32> = board
            .items()
            .filter(|i| i.contains_net(net))
            .filter_map(|i| match &i.kind {
                ItemKind::PolylineTrace(t) => {
                    let corners = t.polyline.corner_approx_arr();
                    let ends = [corners.first(), corners.last()];

                    ends.into_iter()
                        .flatten()
                        .any(|c| contains(&reach, *c))
                        .then_some(t.layer)
                }
                _ => None,
            })
            .collect();

        if layers.len() < 2 {
            continue;
        }

        let sides: Vec<BTreeSet<i32>> = layers
            .iter()
            .map(|&l| (planes.references(board, l), radius(net, l)))
            .filter(|(references, _)| !references.is_empty())
            .map(|(references, within)| {
                references
                    .into_iter()
                    .flat_map(|r| planes.nets_near(r, center, within))
                    .collect()
            })
            .collect();
        let over_gap = sides.iter().any(BTreeSet::is_empty);
        let return_nets: BTreeSet<i32> = match return_net {
            Some(n) => BTreeSet::from([n]),
            None => sides.into_iter().flatten().collect(),
        };

        if return_nets.is_empty() && !over_gap {
            continue;
        }

        changes.push(Change {
            over_gap,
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
