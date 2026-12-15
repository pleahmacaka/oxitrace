// ported from: integrations/KiCad/kicad-freerouting/plugins/board_json_helpers.py, io/kicad/KiCadBoardZones.java

use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

use super::board_json::{
    ComponentJson, ConductionAreaJson, KiCadBoardJson, LayerJson, NetClassJson, NetJson,
    OutlineJson, PadJson, Point2D, TraceJson, ViaJson,
};
use super::kicad_project::KiCadProject;
use super::sexpr::SexprNode;

const ENDPOINT_TOLERANCE_MM: f64 = 0.001;
const ARC_MAX_SAGITTA_MM: f64 = 0.005;
const TEXT_LINE_SPACING: f64 = 1.62;
const TEXT_ADVANCE: f64 = 1.1;
const TEXT_DESCENT: f64 = 0.25;

pub fn is_kicad_pcb(bytes: &[u8]) -> bool {
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());

    bytes[start..].starts_with(b"(kicad_pcb")
}

pub fn read_kicad_pcb(
    text: &str,
    project: Option<&KiCadProject>,
    design_name: &str,
) -> Result<KiCadBoardJson, String> {
    let root = SexprNode::parse(text)?;

    if root.keyword != "kicad_pcb" {
        return Err("not a KiCad board file".to_string());
    }

    let setup_project;
    let project = match project {
        Some(p) => p,
        None => {
            setup_project = KiCadProject::from_board_setup(design_name, trace_min_um(&root));
            &setup_project
        }
    };
    let copper = copper_layers(&root);
    let net_table = net_table(&root);
    let mut json = KiCadBoardJson {
        design_name: Some(design_name.to_string()),
        host_cad: Some("KiCad".to_string()),
        host_version: Some(format!(
            "v{}",
            root.child("version").map_or("", |v| v.atom(0))
        )),
        unit: Some("MM".to_string()),
        resolution: 1.0,
        layers: copper
            .iter()
            .enumerate()
            .map(|(i, (name, plane))| LayerJson {
                index: i as i32,
                name: Some(name.clone()),
                layer_type: Some(if *plane { "plane" } else { "signal" }.to_string()),
            })
            .collect(),
        ..KiCadBoardJson::default()
    };
    let copper_names: Vec<String> = copper.iter().map(|(n, _)| n.clone()).collect();
    let default_clearance = net_classes(project)
        .iter()
        .find(|c| c.name.as_deref() == Some("Default"))
        .map_or(0.2, |c| c.clearance)
        .max(project.min_clearance_um.unwrap_or(0.0) / 1000.0);
    let hole_margin = (project.hole_clearance_um() / 1000.0 - default_clearance).max(0.0);
    let mut reader = BoardReader {
        copper: &copper_names,
        nets: &net_table,
        json: &mut json,
        net_names: Vec::new(),
        hole_margin,
    };

    for node in root.lists() {
        match node.keyword.as_str() {
            "footprint" | "module" => reader.footprint(node),
            "segment" => reader.segment(node),
            "arc" => reader.arc_track(node),
            "via" => reader.via(node),
            "zone" => reader.zone(node),
            "gr_text" => reader.copper_obstacle(node, || vec![text_outline(node)]),
            "gr_text_box" => reader.copper_obstacle(node, || vec![text_box_outline(node)]),
            "gr_line" | "gr_arc" | "gr_circle" | "gr_rect" | "gr_poly" => {
                reader.copper_obstacle(node, || primitive_outlines(primitives(node), false))
            }
            _ => {}
        }
    }

    let mut net_names = net_table.values().cloned().collect::<Vec<_>>();
    net_names.sort();
    net_names.append(&mut reader.net_names);
    join_track_junctions(&mut json);
    let mut seen = std::collections::HashSet::new();
    net_names.retain(|n| !n.is_empty() && seen.insert(n.clone()));

    json.net_classes = net_classes(project);
    json.nets = net_names
        .into_iter()
        .enumerate()
        .map(|(i, name)| NetJson {
            id: i as i32 + 1,
            class_name: Some(project.class_of_net(&name).unwrap_or("Default").to_string()),
            name: Some(name),
            contains_plane: false,
        })
        .collect();

    for class in &mut json.net_classes {
        let name = class.name.clone().unwrap_or_default();
        class.net_names = json
            .nets
            .iter()
            .filter(|n| n.class_name.as_deref() == Some(name.as_str()))
            .filter_map(|n| n.name.clone())
            .collect();
    }

    let (outline, holes) = outline_loops(&root);
    let layer_count = copper_names.len() as i32;

    for hole in holes {
        for layer_index in 0..layer_count {
            json.conduction_areas.push(ConductionAreaJson {
                id: json.conduction_areas.len() as i32 + 1,
                net_name: None,
                layer_index,
                is_obstacle: true,
                polygon: hole.clone(),
            });
        }
    }

    json.outline = Some(OutlineJson {
        corners: outline,
        clearance: 0.0,
    });

    let plane_nets: Vec<String> = json
        .conduction_areas
        .iter()
        .filter(|a| !a.is_obstacle)
        .filter_map(|a| a.net_name.clone())
        .filter(|n| !n.is_empty())
        .collect();

    for net in &mut json.nets {
        net.contains_plane = net.name.as_ref().is_some_and(|n| plane_nets.contains(n));
    }

    project.apply(&mut json);

    Ok(json)
}

pub fn pad_offset(
    pad: Point2D,
    footprint: Point2D,
    footprint_rotation: f64,
    back: bool,
) -> Point2D {
    let dx = pad.x - footprint.x;
    let dy = footprint.y - pad.y;
    let angle = -footprint_rotation.to_radians();
    // un-rotate in the y-up frame the reader places pins in, then undo the mirror of back-side parts
    let local_x = dx * angle.cos() - dy * angle.sin();
    let local_y = dx * angle.sin() + dy * angle.cos();
    let local_x = if back { -local_x } else { local_x };

    Point2D::new(round6(local_x), round6(-local_y))
}

pub fn pad_rotation(pad_angle: f64, footprint_rotation: f64, back: bool) -> f64 {
    let relative = if back {
        footprint_rotation - pad_angle
    } else {
        pad_angle - footprint_rotation
    };

    round6(relative.rem_euclid(360.0))
}

fn round6(value: f64) -> f64 {
    let rounded = (value * 1e6).round() / 1e6;

    if rounded == 0.0 { 0.0 } else { rounded }
}

fn trace_min_um(root: &SexprNode) -> Option<f64> {
    root.child("setup")
        .and_then(|s| s.child("trace_min"))
        .map(|t| t.number(0, 0.0) * 1000.0)
        .filter(|v| *v > 0.0)
}

fn copper_layers(root: &SexprNode) -> Vec<(String, bool)> {
    let mut layers: Vec<(String, bool)> = root
        .child("layers")
        .map(|l| {
            l.lists()
                .filter(|n| n.atom(0).ends_with(".Cu"))
                .map(|n| (n.atom(0).to_string(), n.atom(1) == "power"))
                .collect()
        })
        .unwrap_or_default();

    layers.sort_by_key(|(name, _)| match name.as_str() {
        "F.Cu" => 0,
        "B.Cu" => i32::MAX,
        inner => inner
            .strip_prefix("In")
            .and_then(|n| n.strip_suffix(".Cu"))
            .and_then(|n| n.parse().ok())
            .unwrap_or(i32::MAX - 1),
    });

    if layers.is_empty() {
        layers = vec![("F.Cu".to_string(), false), ("B.Cu".to_string(), false)];
    }

    layers
}

fn net_table(root: &SexprNode) -> HashMap<String, String> {
    root.children_named("net")
        .map(|n| (n.atom(0).to_string(), n.atom(1).to_string()))
        .collect()
}

fn net_classes(project: &KiCadProject) -> Vec<NetClassJson> {
    let class = |name: &str, c: Option<&super::kicad_project::ProjectNetClass>| NetClassJson {
        name: Some(name.to_string()),
        clearance: c.and_then(|c| c.clearance_mm).unwrap_or(0.2),
        trace_width: c.and_then(|c| c.track_width_mm).unwrap_or(0.25),
        via_diameter: c.and_then(|c| c.via_diameter_mm).unwrap_or(0.8),
        via_drill: c.and_then(|c| c.via_drill_mm).unwrap_or(0.4),
        net_names: Vec::new(),
    };
    let mut classes: Vec<NetClassJson> = project
        .net_classes
        .iter()
        .map(|c| class(&c.name, Some(c)))
        .collect();

    if !classes.iter().any(|c| c.name.as_deref() == Some("Default")) {
        classes.insert(0, class("Default", None));
    }

    classes
}

struct BoardReader<'a> {
    copper: &'a [String],
    nets: &'a HashMap<String, String>,
    json: &'a mut KiCadBoardJson,
    net_names: Vec<String>,
    hole_margin: f64,
}

impl BoardReader<'_> {
    fn net_name(&mut self, node: &SexprNode) -> String {
        let Some(net) = node.child("net") else {
            return node
                .child("net_name")
                .map(|n| n.atom(0).to_string())
                .unwrap_or_default();
        };
        let name = match net.atoms().count() {
            0 => String::new(),
            1 => {
                let atom = net.atom(0);

                self.nets
                    .get(atom)
                    .cloned()
                    .unwrap_or_else(|| atom.to_string())
            }
            _ => net.atom(1).to_string(),
        };

        if !name.is_empty() && !self.net_names.contains(&name) {
            self.net_names.push(name.clone());
        }

        name
    }

    fn layer_index(&self, name: &str) -> Option<i32> {
        self.copper.iter().position(|l| l == name).map(|i| i as i32)
    }

    fn copper_of(&self, node: Option<&SexprNode>) -> Vec<String> {
        let mut result = Vec::new();

        for layer in node
            .map(|n| n.atoms().collect::<Vec<_>>())
            .unwrap_or_default()
        {
            let matches: Vec<&String> = match layer {
                "*.Cu" => self.copper.iter().collect(),
                "F&B.Cu" => self
                    .copper
                    .iter()
                    .filter(|l| *l == "F.Cu" || *l == "B.Cu")
                    .collect(),
                name => self.copper.iter().filter(|l| *l == name).collect(),
            };

            for m in matches {
                if !result.contains(m) {
                    result.push(m.clone());
                }
            }
        }

        result.sort_by_key(|l| self.layer_index(l));
        result
    }

    fn footprint(&mut self, node: &SexprNode) {
        let at = node.child("at");
        let position = at.map_or_else(Point2D::default, |a| {
            Point2D::new(a.number(0, 0.0), a.number(1, 0.0))
        });
        let rotation = at.map_or(0.0, |a| a.number(2, 0.0));
        let layer = node
            .child("layer")
            .map_or("F.Cu", |l| l.atom(0))
            .to_string();
        let back = layer == "B.Cu";
        let (cos, sin) = (rotation.to_radians().cos(), rotation.to_radians().sin());
        let mut pads = Vec::new();

        for pad in node.children_named("pad") {
            let pad_at = pad.child("at");
            let (px, py) = pad_at.map_or((0.0, 0.0), |a| (a.number(0, 0.0), a.number(1, 0.0)));
            let pad_angle = pad_at.map_or(0.0, |a| a.number(2, 0.0));
            // RotatePoint of KiCad: the y axis points down, a positive angle turns counter-clockwise
            let absolute = Point2D::new(
                position.x + px * cos + py * sin,
                position.y - px * sin + py * cos,
            );
            let size = pad.child("size").map_or(Point2D::new(1.0, 1.0), |s| {
                Point2D::new(s.number(0, 1.0), s.number(1, 1.0))
            });
            let drill = pad.child("drill").map_or(0.0, |d| {
                let first = usize::from(d.atom(0) == "oval");

                d.number(first, 0.0)
            });
            let mut layers = self.copper_of(pad.child("layers"));
            let anchor = pad
                .child("options")
                .and_then(|o| o.child("anchor"))
                .map_or("rect", |a| a.atom(0));
            let mut shape = match (pad.atom(2), anchor) {
                ("circle", _) | ("custom", "circle") => "circle",
                ("oval", _) => "oval",
                _ => "rect",
            };
            let primitives = pad
                .child("primitives")
                .map(|p| pad_primitives(p, back))
                .unwrap_or_default();
            let mut size = size;

            if drill > 0.0 && layers.is_empty() {
                layers = self.copper.to_vec();
                shape = "circle";
                let hole = drill + 2.0 * self.hole_margin;
                size = Point2D::new(hole, hole);
            }

            if layers.is_empty() {
                continue;
            }

            pads.push(PadJson {
                name: Some(pad.atom(0).to_string()),
                net_name: Some(self.net_name(pad)),
                shape: Some(shape.to_string()),
                size,
                offset: pad_offset(absolute, position, rotation, back),
                rotation: pad_rotation(pad_angle, rotation, back),
                position: Some(Point2D::new(round6(absolute.x), round6(absolute.y))),
                drill,
                layers,
                primitives,
            });
        }

        let property = |name: &str, legacy: &str| {
            node.children_named("property")
                .find(|p| p.atom(0) == name)
                .map(|p| p.atom(1).to_string())
                .or_else(|| {
                    node.children_named("fp_text")
                        .find(|t| t.atom(0) == legacy)
                        .and_then(|t| t.atoms().skip(1).find(|a| *a != "locked"))
                        .map(str::to_string)
                })
                .unwrap_or_default()
        };

        self.json.components.push(ComponentJson {
            reference: Some(property("Reference", "reference")),
            value: Some(property("Value", "value")),
            footprint: Some(node.atom(0).to_string()).filter(|f| !f.is_empty()),
            position,
            rotation: (rotation * 1e4).round() / 1e4,
            layer: Some(if back { "B.Cu" } else { "F.Cu" }.to_string()),
            pads,
        });
    }

    fn segment(&mut self, node: &SexprNode) {
        let points = vec![xy(node.child("start")), xy(node.child("end"))];

        self.push_trace(node, points);
    }

    fn arc_track(&mut self, node: &SexprNode) {
        let points = arc_points(
            xy(node.child("start")),
            xy(node.child("mid")),
            xy(node.child("end")),
        );

        self.push_trace(node, points);
    }

    fn push_trace(&mut self, node: &SexprNode, points: Vec<Point2D>) {
        let Some(layer_index) = node
            .child("layer")
            .and_then(|l| self.layer_index(l.atom(0)))
        else {
            return;
        };
        let net_name = self.net_name(node);

        self.json.traces.push(TraceJson {
            id: self.json.traces.len() as i32 + 1,
            net_name: Some(net_name),
            width: node.child("width").map_or(0.25, |w| w.number(0, 0.25)),
            layer_index,
            points,
        });
    }

    fn via(&mut self, node: &SexprNode) {
        let layers: Vec<i32> = node
            .child("layers")
            .map(|l| l.atoms().filter_map(|a| self.layer_index(a)).collect())
            .unwrap_or_default();
        let net_name = self.net_name(node);
        let last = (self.copper.len() as i32 - 1).max(1);

        self.json.vias.push(ViaJson {
            id: self.json.vias.len() as i32 + 1,
            net_name: Some(net_name),
            position: xy(node.child("at")),
            diameter: node.child("size").map_or(0.6, |s| s.number(0, 0.6)),
            drill: node.child("drill").map_or(0.3, |d| d.number(0, 0.3)),
            start_layer_index: layers.iter().copied().min().unwrap_or(0),
            end_layer_index: layers.iter().copied().max().unwrap_or(last),
        });
    }

    fn zone(&mut self, node: &SexprNode) {
        let mut layers = self.copper_of(node.child("layers"));

        if let Some(layer) = node.child("layer") {
            layers.extend(self.copper_of(Some(layer)));
        }

        let net_name = self.net_name(node);
        let is_obstacle = node.child("keepout").is_some();

        for polygon in node.children_named("polygon") {
            let points = pts(polygon.child("pts"));

            for layer in &layers {
                let Some(layer_index) = self.layer_index(layer) else {
                    continue;
                };

                self.json.conduction_areas.push(ConductionAreaJson {
                    id: self.json.conduction_areas.len() as i32 + 1,
                    net_name: Some(net_name.clone()),
                    layer_index,
                    is_obstacle,
                    polygon: points.clone(),
                });
            }
        }
    }

    fn copper_obstacle(&mut self, node: &SexprNode, outlines: impl FnOnce() -> Vec<Vec<Point2D>>) {
        let layers: Vec<i32> = self
            .copper_of(node.child("layer"))
            .iter()
            .filter_map(|l| self.layer_index(l))
            .collect();

        if layers.is_empty() {
            return;
        }

        let outlines = outlines();

        for layer_index in layers {
            for polygon in &outlines {
                self.json.conduction_areas.push(ConductionAreaJson {
                    id: self.json.conduction_areas.len() as i32 + 1,
                    net_name: None,
                    layer_index,
                    is_obstacle: true,
                    polygon: polygon.clone(),
                });
            }
        }
    }
}

fn text_outline(node: &SexprNode) -> Vec<Point2D> {
    let at = node.child("at");
    let anchor = xy(at);
    let angle = at.map_or(0.0, |a| a.number(2, 0.0));
    let effects = node.child("effects");
    let font = effects.and_then(|e| e.child("font"));
    let (height, width) = font
        .and_then(|f| f.child("size"))
        .map_or((1.0, 1.0), |s| (s.number(0, 1.0), s.number(1, 1.0)));
    let thickness = font
        .and_then(|f| f.child("thickness"))
        .map_or(height * 0.15, |t| t.number(0, 0.0));
    let justify: Vec<&str> = effects
        .and_then(|e| e.child("justify"))
        .map(|j| j.atoms().collect())
        .unwrap_or_default();
    let lines: Vec<&str> = node.atom(0).split('\n').collect();
    let columns = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let w = columns as f64 * width * TEXT_ADVANCE;
    let h = height * (1.0 + TEXT_LINE_SPACING * (lines.len() - 1) as f64);
    let mirrored = justify.contains(&"mirror");
    let x0 = match (justify.contains(&"left"), justify.contains(&"right")) {
        (true, _) if mirrored => -w,
        (true, _) => 0.0,
        (_, true) if mirrored => 0.0,
        (_, true) => -w,
        _ => -w / 2.0,
    };
    let y0 = match (justify.contains(&"top"), justify.contains(&"bottom")) {
        (true, _) => 0.0,
        (_, true) => -h,
        _ => -h / 2.0,
    };
    let half = thickness / 2.0;
    let descent = half + height * TEXT_DESCENT;
    let (cos, sin) = (angle.to_radians().cos(), angle.to_radians().sin());

    [
        (x0 - half, y0 - descent),
        (x0 + w + half, y0 - descent),
        (x0 + w + half, y0 + h + descent),
        (x0 - half, y0 + h + descent),
    ]
    .into_iter()
    .map(|(dx, dy)| {
        Point2D::new(
            anchor.x + dx * cos + dy * sin,
            anchor.y - dx * sin + dy * cos,
        )
    })
    .collect()
}

fn text_box_outline(node: &SexprNode) -> Vec<Point2D> {
    if let Some(points) = node.child("pts") {
        return pts(Some(points));
    }

    let (start, end) = (xy(node.child("start")), xy(node.child("end")));

    vec![
        start,
        Point2D::new(end.x, start.y),
        end,
        Point2D::new(start.x, end.y),
    ]
}

pub enum PadPrimitive {
    Segment(Point2D, Point2D, f64),
    Arc(Vec<Point2D>, f64),
    Circle(Point2D, Point2D, f64),
    Rect(Point2D, Point2D, f64),
    Polygon(Vec<Point2D>, f64),
}

fn pad_primitives(node: &SexprNode, back: bool) -> Vec<Vec<Point2D>> {
    primitive_outlines(node.lists().flat_map(primitives), back)
}

fn primitives(node: &SexprNode) -> Vec<PadPrimitive> {
    let width = node
        .child("width")
        .or_else(|| node.child("stroke").and_then(|s| s.child("width")))
        .map_or(0.0, |w| w.number(0, 0.0));
    let filled = node
        .child("fill")
        .is_none_or(|f| !matches!(f.atom(0), "none" | "no"));
    let start = xy(node.child("start"));
    let end = xy(node.child("end"));
    let ring = |mut points: Vec<Point2D>| {
        if let Some(&first) = points.first() {
            points.push(first);
        }

        vec![PadPrimitive::Arc(points, width)]
    };

    match node.keyword.as_str() {
        "gr_line" => vec![PadPrimitive::Segment(start, end, width)],
        "gr_arc" => {
            let points = match node.child("mid") {
                Some(mid) => arc_points(start, xy(Some(mid)), end),
                None => legacy_arc(node),
            };

            vec![PadPrimitive::Arc(points, width)]
        }
        "gr_circle" => {
            let center = node.child("center").map_or(start, |c| xy(Some(c)));

            if filled {
                vec![PadPrimitive::Circle(center, end, width)]
            } else {
                ring(circle_polygon(
                    center,
                    (end.x - center.x).hypot(end.y - center.y),
                ))
            }
        }
        "gr_rect" if filled => vec![PadPrimitive::Rect(start, end, width)],
        "gr_rect" => ring(vec![
            start,
            Point2D::new(end.x, start.y),
            end,
            Point2D::new(start.x, end.y),
        ]),
        "gr_poly" if filled => vec![PadPrimitive::Polygon(pts(node.child("pts")), width)],
        "gr_poly" => ring(pts(node.child("pts"))),
        _ => Vec::new(),
    }
}

pub fn primitive_outlines(
    primitives: impl IntoIterator<Item = PadPrimitive>,
    back: bool,
) -> Vec<Vec<Point2D>> {
    let mut result = Vec::new();

    for primitive in primitives {
        match primitive {
            PadPrimitive::Segment(start, end, width) => result.push(capsule(start, end, width)),
            PadPrimitive::Arc(points, width) => {
                result.extend(points.windows(2).map(|w| capsule(w[0], w[1], width)));
            }
            PadPrimitive::Circle(center, rim, width) => {
                let radius = (rim.x - center.x).hypot(rim.y - center.y) + width / 2.0;

                result.push(circle_polygon(center, radius));
            }
            PadPrimitive::Rect(start, end, width) => {
                let half = width / 2.0;
                let (x0, x1) = (start.x.min(end.x) - half, start.x.max(end.x) + half);
                let (y0, y1) = (start.y.min(end.y) - half, start.y.max(end.y) + half);

                result.push(vec![
                    Point2D::new(x0, y0),
                    Point2D::new(x1, y0),
                    Point2D::new(x1, y1),
                    Point2D::new(x0, y1),
                ]);
            }
            PadPrimitive::Polygon(points, width) => {
                if width > 0.0 {
                    let closed = points.iter().zip(points.iter().cycle().skip(1));

                    result.extend(closed.map(|(a, b)| capsule(*a, *b, width)));
                }

                if points.len() > 2 {
                    result.push(points);
                }
            }
        }
    }

    if back {
        for point in result.iter_mut().flatten() {
            point.x = -point.x;
        }
    }

    result
}

fn capsule(a: Point2D, b: Point2D, width: f64) -> Vec<Point2D> {
    let radius = (width / 2.0).max(ENDPOINT_TOLERANCE_MM);
    let heading = (b.y - a.y).atan2(b.x - a.x);
    let steps = 8;
    let mut points = Vec::with_capacity(2 * (steps + 1));

    for (center, from) in [(b, heading - PI / 2.0), (a, heading + PI / 2.0)] {
        for i in 0..=steps {
            let angle = from + PI * i as f64 / steps as f64;

            points.push(Point2D::new(
                center.x + radius * angle.cos(),
                center.y + radius * angle.sin(),
            ));
        }
    }

    points
}

fn xy(node: Option<&SexprNode>) -> Point2D {
    node.map_or_else(Point2D::default, |n| {
        Point2D::new(n.number(0, 0.0), n.number(1, 0.0))
    })
}

fn pts(node: Option<&SexprNode>) -> Vec<Point2D> {
    let Some(node) = node else {
        return Vec::new();
    };
    let mut points = Vec::new();

    for item in node.lists() {
        match item.keyword.as_str() {
            "xy" => points.push(xy(Some(item))),
            "arc" => {
                let arc = arc_points(
                    xy(item.child("start")),
                    xy(item.child("mid")),
                    xy(item.child("end")),
                );
                points.extend(arc);
            }
            _ => {}
        }
    }

    points
}

pub fn arc_points(start: Point2D, mid: Point2D, end: Point2D) -> Vec<Point2D> {
    let Some((center, radius)) = circle_through(start, mid, end) else {
        return vec![start, end];
    };
    let angle_of = |p: Point2D| (p.y - center.y).atan2(p.x - center.x);
    let a0 = angle_of(start);
    let mut sweep = (angle_of(end) - a0).rem_euclid(TAU);
    let mid_sweep = (angle_of(mid) - a0).rem_euclid(TAU);

    if mid_sweep > sweep {
        sweep -= TAU;
    }

    let steps = arc_steps(radius, sweep.abs());

    (0..=steps)
        .map(|i| {
            let a = a0 + sweep * i as f64 / steps as f64;

            Point2D::new(center.x + radius * a.cos(), center.y + radius * a.sin())
        })
        .collect()
}

fn arc_steps(radius: f64, sweep: f64) -> usize {
    let max_step = 2.0 * (1.0 - ARC_MAX_SAGITTA_MM / radius).clamp(-1.0, 1.0).acos();

    ((sweep / max_step.max(1e-3)).ceil() as usize).clamp(1, 720)
}

fn circle_through(a: Point2D, b: Point2D, c: Point2D) -> Option<(Point2D, f64)> {
    let d = 2.0 * (a.x * (b.y - c.y) + b.x * (c.y - a.y) + c.x * (a.y - b.y));

    if d.abs() < 1e-12 {
        return None;
    }

    let sq = |p: Point2D| p.x * p.x + p.y * p.y;
    let ux = (sq(a) * (b.y - c.y) + sq(b) * (c.y - a.y) + sq(c) * (a.y - b.y)) / d;
    let uy = (sq(a) * (c.x - b.x) + sq(b) * (a.x - c.x) + sq(c) * (b.x - a.x)) / d;
    let center = Point2D::new(ux, uy);

    Some((center, (a.x - ux).hypot(a.y - uy)))
}

fn circle_polygon(center: Point2D, radius: f64) -> Vec<Point2D> {
    let steps = arc_steps(radius, TAU).max(16);
    let outer = radius / (PI / steps as f64).cos();

    (0..steps)
        .map(|i| {
            let a = TAU * i as f64 / steps as f64;

            Point2D::new(center.x + outer * a.cos(), center.y + outer * a.sin())
        })
        .collect()
}

fn outline_loops(root: &SexprNode) -> (Vec<Point2D>, Vec<Vec<Point2D>>) {
    let mut closed: Vec<Vec<Point2D>> = Vec::new();
    let mut open: Vec<Vec<Point2D>> = Vec::new();

    for node in root.lists() {
        edge_shape(node, &|p| p, &mut closed, &mut open);

        if node.keyword == "footprint" || node.keyword == "module" {
            let at = node.child("at");
            let origin = xy(at);
            let rotation = at.map_or(0.0, |a| a.number(2, 0.0)).to_radians();
            let (cos, sin) = (rotation.cos(), rotation.sin());
            let place = move |p: Point2D| {
                Point2D::new(
                    origin.x + p.x * cos + p.y * sin,
                    origin.y - p.x * sin + p.y * cos,
                )
            };

            for shape in node.lists() {
                edge_shape(shape, &place, &mut closed, &mut open);
            }
        }
    }

    closed.extend(chain(open));

    let area = |l: &Vec<Point2D>| {
        l.iter()
            .zip(l.iter().cycle().skip(1))
            .map(|(a, b)| a.x * b.y - b.x * a.y)
            .sum::<f64>()
            .abs()
    };
    let Some(outer_index) =
        (0..closed.len()).max_by(|a, b| area(&closed[*a]).total_cmp(&area(&closed[*b])))
    else {
        return (Vec::new(), Vec::new());
    };
    let outer = closed.remove(outer_index);

    (outer, closed)
}

fn edge_shape(
    node: &SexprNode,
    place: &dyn Fn(Point2D) -> Point2D,
    closed: &mut Vec<Vec<Point2D>>,
    open: &mut Vec<Vec<Point2D>>,
) {
    if node.child("layer").map(|l| l.atom(0)) != Some("Edge.Cuts") {
        return;
    }

    let kind = node
        .keyword
        .strip_prefix("gr_")
        .or_else(|| node.keyword.strip_prefix("fp_"));

    match kind {
        Some("line") => open.push(vec![
            place(xy(node.child("start"))),
            place(xy(node.child("end"))),
        ]),
        Some("arc") => {
            let points = match node.child("mid") {
                Some(mid) => arc_points(
                    xy(node.child("start")),
                    xy(Some(mid)),
                    xy(node.child("end")),
                ),
                None => legacy_arc(node),
            };
            open.push(points.into_iter().map(place).collect());
        }
        Some("rect") => {
            let (s, e) = (xy(node.child("start")), xy(node.child("end")));
            closed.push(
                [
                    Point2D::new(s.x, s.y),
                    Point2D::new(e.x, s.y),
                    Point2D::new(e.x, e.y),
                    Point2D::new(s.x, e.y),
                ]
                .into_iter()
                .map(place)
                .collect(),
            );
        }
        Some("circle") => {
            let center = xy(node.child("center"));
            let rim = xy(node.child("end"));
            let radius = (rim.x - center.x).hypot(rim.y - center.y);
            closed.push(
                circle_polygon(center, radius)
                    .into_iter()
                    .map(place)
                    .collect(),
            );
        }
        Some("poly") => closed.push(pts(node.child("pts")).into_iter().map(place).collect()),
        _ => {}
    }
}

fn legacy_arc(node: &SexprNode) -> Vec<Point2D> {
    let center = xy(node.child("start"));
    let start = xy(node.child("end"));
    let sweep = node
        .child("angle")
        .map_or(0.0, |a| a.number(0, 0.0))
        .to_radians();
    let radius = (start.x - center.x).hypot(start.y - center.y);
    let a0 = (start.y - center.y).atan2(start.x - center.x);
    let steps = arc_steps(radius, sweep.abs());

    (0..=steps)
        .map(|i| {
            let a = a0 + sweep * i as f64 / steps as f64;

            Point2D::new(center.x + radius * a.cos(), center.y + radius * a.sin())
        })
        .collect()
}

struct Anchor {
    first_layer: i32,
    last_layer: i32,
    point: Point2D,
}

fn near(a: Point2D, b: Point2D) -> bool {
    (a.x - b.x).hypot(a.y - b.y) <= ENDPOINT_TOLERANCE_MM
}

fn join_track_junctions(json: &mut KiCadBoardJson) {
    let vias = &json.vias;

    for trace in &mut json.traces {
        let last = trace.points.len().saturating_sub(1);

        for end in [0, last] {
            let Some(&point) = trace.points.get(end) else {
                continue;
            };
            let via = vias.iter().find(|v| {
                v.net_name == trace.net_name
                    && (v.start_layer_index..=v.end_layer_index).contains(&trace.layer_index)
                    && near(v.position, point)
            });

            if let Some(via) = via {
                trace.points[end] = via.position;
            }
        }
    }

    let mut anchors: HashMap<String, Vec<Anchor>> = HashMap::new();

    for trace in &json.traces {
        let net = trace.net_name.clone().unwrap_or_default();

        for point in [trace.points.first(), trace.points.last()]
            .into_iter()
            .flatten()
        {
            anchors.entry(net.clone()).or_default().push(Anchor {
                first_layer: trace.layer_index,
                last_layer: trace.layer_index,
                point: *point,
            });
        }
    }

    for via in vias {
        anchors
            .entry(via.net_name.clone().unwrap_or_default())
            .or_default()
            .push(Anchor {
                first_layer: via.start_layer_index,
                last_layer: via.end_layer_index,
                point: via.position,
            });
    }

    let traces = std::mem::take(&mut json.traces);

    for trace in traces {
        let net_anchors = anchors
            .get(trace.net_name.as_deref().unwrap_or_default())
            .map_or(&[][..], Vec::as_slice);

        for points in split_at_anchors(&trace, net_anchors) {
            json.traces.push(TraceJson {
                id: json.traces.len() as i32 + 1,
                points,
                ..trace.clone()
            });
        }
    }
}

fn split_at_anchors(trace: &TraceJson, anchors: &[Anchor]) -> Vec<Vec<Point2D>> {
    let Some(&start) = trace.points.first() else {
        return Vec::new();
    };
    let mut pieces = Vec::new();
    let mut piece = vec![start];

    for w in trace.points.windows(2) {
        let mut cuts: Vec<(f64, Point2D)> = anchors
            .iter()
            .filter(|a| (a.first_layer..=a.last_layer).contains(&trace.layer_index))
            .filter_map(|a| interior_position(w[0], w[1], a.point).map(|t| (t, a.point)))
            .collect();

        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
        cuts.dedup_by(|a, b| near(a.1, b.1));

        for (_, point) in cuts {
            piece.push(point);
            pieces.push(std::mem::replace(&mut piece, vec![point]));
        }

        piece.push(w[1]);
    }

    pieces.push(piece);

    pieces
}

fn interior_position(a: Point2D, b: Point2D, p: Point2D) -> Option<f64> {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let length_squared = dx * dx + dy * dy;

    if length_squared == 0.0 || near(p, a) || near(p, b) {
        return None;
    }

    let t = ((p.x - a.x) * dx + (p.y - a.y) * dy) / length_squared;
    let foot = Point2D::new(a.x + t * dx, a.y + t * dy);

    (t > 0.0 && t < 1.0 && near(p, foot)).then_some(t)
}

fn chain(mut pieces: Vec<Vec<Point2D>>) -> Vec<Vec<Point2D>> {
    let mut loops = Vec::new();

    while let Some(mut path) = pieces.pop() {
        loop {
            let end = *path.last().unwrap_or(&Point2D::default());
            let next = pieces
                .iter()
                .position(|p| near(p[0], end) || near(*p.last().unwrap_or(&p[0]), end));
            let Some(index) = next else {
                break;
            };
            let mut piece = pieces.swap_remove(index);

            if !near(piece[0], end) {
                piece.reverse();
            }

            path.extend(piece.into_iter().skip(1));
        }

        if path.len() > 2 && near(path[0], *path.last().unwrap_or(&path[0])) {
            path.pop();
        }

        if path.len() > 2 {
            loops.push(path);
        }
    }

    loops
}

pub fn append_routing(
    text: &str,
    original: &KiCadBoardJson,
    routed: &KiCadBoardJson,
) -> Result<(String, usize, usize), String> {
    let root = SexprNode::parse(text)?;
    let net_numbers: HashMap<String, String> = net_table(&root)
        .into_iter()
        .map(|(number, name)| (name, number))
        .collect();
    let net = |name: Option<&str>| {
        let name = name.unwrap_or_default();

        match net_numbers.get(name) {
            Some(number) => format!("(net {number})"),
            None if net_numbers.is_empty() => format!("(net {})", quote(name)),
            None => "(net 0)".to_string(),
        }
    };
    let layer = |index: i32| {
        routed
            .layers
            .iter()
            .find(|l| l.index == index)
            .and_then(|l| l.name.clone())
            .unwrap_or_default()
    };
    let same = near;
    let existing_segment = |t: &TraceJson, a: Point2D, b: Point2D| {
        original.traces.iter().any(|o| {
            o.layer_index == t.layer_index
                && o.points
                    .windows(2)
                    .any(|w| (same(w[0], a) && same(w[1], b)) || (same(w[0], b) && same(w[1], a)))
        })
    };
    let mut items = String::new();
    let (mut segments, mut vias) = (0, 0);

    for trace in &routed.traces {
        for w in trace.points.windows(2) {
            if w[0] == w[1] || existing_segment(trace, w[0], w[1]) {
                continue;
            }

            items.push_str(&format!(
                "  (segment (start {} {}) (end {} {}) (width {}) (layer {}) {})\n",
                w[0].x,
                w[0].y,
                w[1].x,
                w[1].y,
                trace.width,
                quote(&layer(trace.layer_index)),
                net(trace.net_name.as_deref()),
            ));
            segments += 1;
        }
    }

    for via in &routed.vias {
        if original.vias.iter().any(|o| same(o.position, via.position)) {
            continue;
        }

        items.push_str(&format!(
            "  (via (at {} {}) (size {}) (drill {}) (layers {} {}) {})\n",
            via.position.x,
            via.position.y,
            via.diameter,
            via.drill,
            quote(&layer(via.start_layer_index)),
            quote(&layer(via.end_layer_index)),
            net(via.net_name.as_deref()),
        ));
        vias += 1;
    }

    let end = text.rfind(')').ok_or("not a KiCad board file")?;

    Ok((
        format!("{}{items}{}", &text[..end], &text[end..]),
        segments,
        vias,
    ))
}

fn quote(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}
