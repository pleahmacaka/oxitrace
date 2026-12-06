use oxitrace_board::facade::BasicBoard;
use oxitrace_board::items::{Item, ItemKind};
use oxitrace_board::library::ConvexShape;
use oxitrace_board::rules::{BoardRules, ItemClass};
use oxitrace_board::searchtree::ShapeSearchTree;
use oxitrace_board::structure::{AngleRestriction, FixedState};
use oxitrace_geometry::{
    Area, IntBox, Line, Point, PolylineShape, PolylineShapeOps, Shape, TileShape, Vector,
};
use oxitrace_io::BoardReadResult;
use serde_json::{Map, Value, json};

const QUERY_ITEMS: usize = 200;

fn d(value: f64) -> Value {
    json!(format!("{:x}", value.to_bits()))
}

fn p(point: &Point) -> Value {
    match point {
        Point::Int(q) => json!([q.x, q.y]),
        Point::Rational(r) => {
            let (x, y, z) = r.coordinates();

            json!([x.to_string(), y.to_string(), z.to_string()])
        }
    }
}

fn vec(v: &Vector) -> Value {
    p(&Point::ZERO.translate_by(v))
}

fn bx(b: &IntBox) -> Value {
    json!([b.ll.x, b.ll.y, b.ur.x, b.ur.y])
}

fn l(line: &Line) -> Value {
    json!([[line.a.x, line.a.y], [line.b.x, line.b.y]])
}

fn tile(t: &TileShape) -> Value {
    match t {
        TileShape::Box(b) => json!({ "box": bx(b) }),
        TileShape::Octagon(o) => {
            json!({ "oct": [o.lx, o.ly, o.rx, o.uy, o.ulx, o.lrx, o.llx, o.urx] })
        }
        TileShape::Simplex(_) => {
            let borders: Vec<Value> = (0..t.border_line_count())
                .map(|i| l(&t.border_line(i)))
                .collect();

            json!({ "simplex": borders })
        }
    }
}

fn shape(s: &Shape) -> Value {
    match s {
        Shape::Tile(t) => tile(t),
        Shape::Circle(c) => json!({ "circle": [c.center.x, c.center.y, c.radius] }),
        Shape::Polygon(polygon) => {
            json!({ "polygon": polygon.corners.iter().map(p).collect::<Vec<_>>() })
        }
    }
}

fn opt_shape(s: Option<&Shape>) -> Value {
    s.map_or(Value::Null, shape)
}

fn polyline_shape(s: &PolylineShape) -> Value {
    match s {
        PolylineShape::Tile(t) => tile(t),
        PolylineShape::Polygon(polygon) => {
            json!({ "polygon": polygon.corners.iter().map(p).collect::<Vec<_>>() })
        }
    }
}

fn area(a: Option<&Area>) -> Value {
    match a {
        None => Value::Null,
        Some(Area::Shape(s)) => shape(s),
        Some(Area::Polyline(pa)) => json!({
            "area": {
                "border": polyline_shape(&pa.border),
                "holes": pa.holes.iter().map(polyline_shape).collect::<Vec<_>>(),
            }
        }),
    }
}

fn convex(s: Option<&ConvexShape>) -> Value {
    s.map_or(Value::Null, |s| shape(&s.shape()))
}

fn fixed_name(f: FixedState) -> &'static str {
    match f {
        FixedState::Unfixed => "UNFIXED",
        FixedState::ShoveFixed => "SHOVE_FIXED",
        FixedState::UserFixed => "USER_FIXED",
        FixedState::SystemFixed => "SYSTEM_FIXED",
        FixedState::InputFixed => "INPUT_FIXED",
    }
}

fn angle_name(a: AngleRestriction) -> &'static str {
    match a {
        AngleRestriction::None => "NONE",
        AngleRestriction::FortyfiveDegree => "FORTYFIVE_DEGREE",
        AngleRestriction::NinetyDegree => "NINETY_DEGREE",
    }
}

pub fn encode(result: &BoardReadResult) -> Value {
    let (name, board) = match result {
        BoardReadResult::Success { board, .. } => ("Success", Some(board.as_ref())),
        BoardReadResult::OutlineMissing { board, .. } => ("OutlineMissing", board.as_deref()),
        BoardReadResult::ParseError { location, detail } => {
            return json!({
                "result": "ParseError",
                "detail": format!("ParseError[location={location}, detail={detail}]"),
            });
        }
    };
    let Some(board) = board else {
        return json!({ "result": name, "board": Value::Null });
    };
    let tree = board.search_tree_manager.default_tree();
    let items: Vec<&std::sync::Arc<Item>> = board.items().collect();
    let mut o = Map::new();
    o.insert("result".into(), json!(name));
    o.insert("board".into(), json!("RoutingBoard"));
    o.insert("bounding_box".into(), bx(&board.bounding_box));
    o.insert("unit".into(), json!(board.communication.unit.to_string()));
    o.insert("resolution".into(), json!(board.communication.resolution));
    o.insert("layers".into(), layers(board));
    o.insert("rules".into(), rules(board));
    o.insert("padstacks".into(), padstacks(board));
    o.insert("packages".into(), packages(board));
    o.insert("logical_parts".into(), logical_parts(board));
    o.insert("components".into(), components(board));
    o.insert(
        "items".into(),
        Value::Array(items.iter().map(|i| item(i, board, tree)).collect()),
    );
    o.insert("tree".into(), tree_value(board, tree));

    Value::Object(o)
}

fn layers(board: &BasicBoard) -> Value {
    Value::Array(
        board
            .layer_structure
            .layers
            .iter()
            .map(|layer| {
                json!([
                    layer.name,
                    layer.is_signal,
                    layer.z_mm.map_or(Value::Null, d)
                ])
            })
            .collect(),
    )
}

fn rules(board: &BasicBoard) -> Value {
    let rules: &BoardRules = &board.rules;
    let matrix = &rules.clearance_matrix;
    let classes = matrix.class_count();
    let layer_count = board.layer_count();
    let names: Vec<Value> = (0..classes)
        .map(|i| json!(matrix.name(i).unwrap_or("null")))
        .collect();
    let per_layer: Vec<Value> = (0..layer_count)
        .map(|layer| {
            Value::Array(
                (0..classes)
                    .map(|i| {
                        json!(
                            (0..classes)
                                .map(|j| matrix.value(i as i32, j as i32, layer, false))
                                .collect::<Vec<_>>()
                        )
                    })
                    .collect(),
            )
        })
        .collect();
    let net_classes: Vec<Value> = (0..rules.net_classes.count())
        .map(|i| {
            let c = rules.net_classes.get(rules.net_classes.id_at(i));
            let n = c.layer_count() as i32;

            json!({
                "name": c.name(),
                "trace_half_widths": (0..n).map(|l| c.trace_half_width(l)).collect::<Vec<_>>(),
                "active_layers": (0..n).map(|l| c.is_active_routing_layer(l)).collect::<Vec<_>>(),
                "trace_clearance_class": c.trace_clearance_class(),
                "via_rule": c.via_rule().map_or(Value::Null, |r| json!(rules.via_rules.get(r).name)),
                "default_item_clearance_classes": ItemClass::VALUES
                    .iter()
                    .map(|k| c.default_item_clearance_classes.get(*k))
                    .collect::<Vec<_>>(),
                "shove_fixed": c.is_shove_fixed(),
                "pull_tight": c.pull_tight(),
                "ignore_cycles_with_areas": c.ignore_cycles_with_areas(),
                "min_trace_length": d(c.minimum_trace_length()),
                "max_trace_length": d(c.maximum_trace_length()),
                "ignored_by_autorouter": c.is_ignored_by_autorouter,
                "routed_first": c.is_routed_first,
            })
        })
        .collect();
    let nets: Vec<Value> = (1..=rules.nets.max_net_number())
        .map(|i| match rules.nets.get(i) {
            None => Value::Null,
            Some(net) => json!([
                net.name,
                net.subnet_number,
                net.net_number,
                rules.net_classes.get(net.net_class()).name(),
                net.contains_plane(),
            ]),
        })
        .collect();
    let via_infos: Vec<Value> = (0..rules.via_infos.count())
        .map(|i| {
            let v = rules.via_infos.get(rules.via_infos.id_at(i));
            let padstack = board
                .library
                .padstacks
                .as_ref()
                .and_then(|ps| ps.get(v.padstack()))
                .map_or(Value::Null, |p| json!(p.name));

            json!([
                v.name(),
                padstack,
                v.clearance_class_index(),
                v.attach_smd_allowed()
            ])
        })
        .collect();
    let via_rules: Vec<Value> = rules
        .via_rules
        .iter()
        .map(|(_, r)| {
            let vias: Vec<Value> = r
                .vias()
                .iter()
                .map(|&v| json!(rules.via_infos.get(v).name()))
                .collect();

            json!([r.name, vias])
        })
        .collect();

    json!({
        "clearance_classes": names,
        "clearance_matrix": per_layer,
        "net_classes": net_classes,
        "nets": nets,
        "via_infos": via_infos,
        "via_rules": via_rules,
        "min_trace_half_width": rules.min_trace_half_width(),
        "max_trace_half_width": rules.max_trace_half_width(),
        "min_net_class_trace_half_width": rules.min_net_class_trace_half_width(),
        "min_allowed_trace_half_width": rules.min_allowed_trace_half_width(),
        "hole_clearance": rules.hole_clearance(),
        "min_hole_to_hole": rules.min_hole_to_hole(),
        "exact_copper": rules.is_exact_copper(),
        "via_in_pad": rules.is_via_in_pad(),
        "via_touching_pad": rules.is_via_touching_pad(),
        "pin_edge_to_turn_dist": d(rules.pin_edge_to_turn_dist()),
        "ignore_conduction": rules.ignore_conduction(),
        "trace_angle_restriction": angle_name(rules.trace_angle_restriction()),
        "slow_autoroute_algorithm": rules.use_slow_autoroute_algorithm(),
        "default_via_diameter": d(rules.default_via_diameter(board.library.padstacks.as_ref())),
    })
}

fn padstacks(board: &BasicBoard) -> Value {
    let Some(padstacks) = &board.library.padstacks else {
        return Value::Null;
    };

    Value::Array(
        (1..=padstacks.count() as i32)
            .filter_map(|id| padstacks.get(id))
            .map(|p| {
                json!({
                    "id": p.id,
                    "name": p.name,
                    "shapes": (0..p.board_layer_count() as i32)
                        .map(|l| convex(p.shape(l)))
                        .collect::<Vec<_>>(),
                    "from_layer": p.from_layer(),
                    "to_layer": p.to_layer(),
                    "attach_allowed": p.attach_allowed,
                    "placed_absolute": p.placed_absolute,
                    "hole_only": p.hole_only,
                    "drill_radius": d(p.drill_radius()),
                })
            })
            .collect(),
    )
}

fn keepouts(keepouts: &[oxitrace_board::library::Keepout]) -> Value {
    Value::Array(
        keepouts
            .iter()
            .map(|k| json!([k.name, k.layer, area(k.area.as_ref())]))
            .collect(),
    )
}

fn packages(board: &BasicBoard) -> Value {
    let Some(packages) = &board.library.packages else {
        return Value::Null;
    };

    Value::Array(
        (1..=packages.count() as i32)
            .map(|id| {
                let pkg = packages.get(id);
                let pins: Vec<Value> = (0..pkg.pin_count())
                    .filter_map(|i| pkg.pin(i))
                    .map(|pin| {
                        json!([
                            pin.name,
                            pin.padstack_id,
                            vec(&pin.relative_location),
                            d(pin.rotation_in_degree)
                        ])
                    })
                    .collect();
                let outline: Vec<Value> = pkg
                    .outline
                    .iter()
                    .flatten()
                    .map(|s| opt_shape(s.as_ref()))
                    .collect();

                json!({
                    "id": pkg.id,
                    "name": pkg.name,
                    "is_front": pkg.is_front,
                    "pins": pins,
                    "outline": outline,
                    "keepouts": keepouts(&pkg.keepouts),
                    "via_keepouts": keepouts(&pkg.via_keepouts),
                    "place_keepouts": keepouts(&pkg.place_keepouts),
                })
            })
            .collect(),
    )
}

fn logical_parts(board: &BasicBoard) -> Value {
    let parts = &board.library.logical_parts;

    Value::Array(
        (1..=parts.count() as i32)
            .filter_map(|id| parts.get(id))
            .map(|part| {
                let pins: Vec<Value> = (0..part.pin_count())
                    .filter_map(|i| part.pin(i))
                    .map(|pin| {
                        json!([
                            pin.pin_index,
                            pin.pin_name,
                            pin.gate_name,
                            pin.gate_swap_code,
                            pin.gate_pin_name,
                            pin.gate_pin_swap_code
                        ])
                    })
                    .collect();

                json!([part.name, pins])
            })
            .collect(),
    )
}

fn components(board: &BasicBoard) -> Value {
    Value::Array(
        board
            .components
            .all()
            .iter()
            .map(|c| {
                let package = c
                    .package()
                    .zip(board.library.packages.as_ref())
                    .map_or(Value::Null, |(id, packages)| json!(packages.get(id).name));

                json!([
                    c.id,
                    c.name,
                    c.location().as_ref().map_or(Value::Null, p),
                    d(c.rotation_in_degree()),
                    c.placed_on_front(),
                    package,
                    c.position_fixed
                ])
            })
            .collect(),
    )
}

fn item(item: &Item, board: &BasicBoard, tree: &ShapeSearchTree) -> Value {
    let mut o = Map::new();
    o.insert("id".into(), json!(item.id));
    o.insert("type".into(), json!(item.class_name()));
    o.insert("nets".into(), json!(item.net_numbers));
    o.insert("clearance_class".into(), json!(item.clearance_class));
    o.insert("fixed".into(), json!(fixed_name(item.fixed_state)));
    o.insert("component".into(), json!(item.component_id));
    o.insert("first_layer".into(), json!(item.first_layer(board)));
    o.insert("last_layer".into(), json!(item.last_layer(board)));

    match &item.kind {
        ItemKind::Pin(pin) => {
            o.insert("pin_index".into(), json!(pin.pin_index));
            o.insert(
                "center".into(),
                pin.center(item, board)
                    .map_or(Value::Null, |c| p(&Point::Int(c))),
            );
            o.insert(
                "padstack".into(),
                json!(pin.padstack(item, board).map(|p| p.name.clone())),
            );
        }
        ItemKind::Via(via) => {
            o.insert("center".into(), p(&Point::Int(via.center)));
            o.insert(
                "padstack".into(),
                json!(
                    board
                        .library
                        .padstacks
                        .as_ref()
                        .and_then(|ps| ps.get(via.padstack_id))
                        .map(|p| p.name.clone())
                ),
            );
            o.insert("attach_allowed".into(), json!(via.attach_allowed));
        }
        ItemKind::PolylineTrace(trace) => {
            let corners: Vec<Value> = (0..trace.polyline.corner_count())
                .map(|i| p(&trace.polyline.corner(i)))
                .collect();
            o.insert("half_width".into(), json!(trace.half_width));
            o.insert("layer".into(), json!(trace.layer));
            o.insert("corners".into(), Value::Array(corners));
        }
        ItemKind::ObstacleArea(a)
        | ItemKind::ViaObstacleArea(a)
        | ItemKind::WireObstacleArea(a)
        | ItemKind::ComponentObstacleArea(a) => {
            obstacle_fields(&mut o, a, item, board);
        }
        ItemKind::ConductionArea(c) => {
            obstacle_fields(&mut o, &c.area, item, board);
            o.insert("is_obstacle".into(), json!(c.is_obstacle));
        }
        ItemKind::BoardOutline(outline) => {
            o.insert(
                "shapes".into(),
                Value::Array(outline.shapes.iter().map(polyline_shape).collect()),
            );
            o.insert("half_width".into(), json!(outline.half_width()));
        }
        ItemKind::ComponentOutline(outline) => {
            o.insert("layer".into(), json!(outline.layer(board)));
            o.insert("is_front".into(), json!(outline.is_front));
            o.insert("area".into(), area(outline.area(item, board)));
        }
    }

    let tree_shapes: Vec<Value> = (0..tree.tree_shape_count(board, item))
        .map(|i| {
            json!([
                item.shape_layer(board, i),
                tree.tree_shape(board, item, i)
                    .as_ref()
                    .map_or(Value::Null, tile)
            ])
        })
        .collect();
    o.insert("tree_shapes".into(), Value::Array(tree_shapes));

    Value::Object(o)
}

fn obstacle_fields(
    o: &mut Map<String, Value>,
    a: &oxitrace_board::items::ObstacleArea,
    item: &Item,
    board: &BasicBoard,
) {
    o.insert("layer".into(), json!(a.layer));
    o.insert("name".into(), json!(a.name));
    o.insert("relative_area".into(), area(Some(&a.relative_area)));
    o.insert("translation".into(), vec(&a.translation));
    o.insert("rotation".into(), d(a.rotation_in_degree));
    o.insert("side_changed".into(), json!(a.side_changed));
    o.insert("area".into(), area(a.area(item, board)));
}

fn tree_value(board: &BasicBoard, tree: &ShapeSearchTree) -> Value {
    let leaves = tree.tree.to_array();
    let mut leaf_parts = Vec::with_capacity(leaves.len());
    let mut queried: Vec<i32> = Vec::new();

    for &leaf in &leaves {
        let (key, index) = tree.tree.leaf(leaf);
        leaf_parts.push(json!([key.0, index, tree.tree.distance_to_root(leaf)]));

        if index == 0 && queried.len() < QUERY_ITEMS {
            queried.push(key.0);
        }
    }

    queried.sort_by(|a, b| b.cmp(a));

    let queries: Vec<Value> = queried
        .iter()
        .filter_map(|&id| board.item(id))
        .map(|item| {
            let layer = item.shape_layer(board, 0);
            let found: Vec<Value> = tree
                .tree_shape(board, item, 0)
                .map(|shape| {
                    tree.overlapping_tree_entries(board, &shape, layer, &[])
                        .iter()
                        .map(|e| json!([e.item.id, e.shape_index]))
                        .collect()
                })
                .unwrap_or_default();

            json!([item.id, layer, found])
        })
        .collect();

    json!({
        "compensated_clearance_class": tree.compensated_clearance_class,
        "clearance_compensation_used": tree.is_clearance_compensation_used(),
        "leaves": leaf_parts,
        "queries": queries,
    })
}
