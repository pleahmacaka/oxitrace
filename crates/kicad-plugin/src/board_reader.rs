// ported from: integrations/KiCad/kicad-freerouting/plugins/ipc_bridge/ipc_board_reader.py

use std::collections::{HashMap, HashSet};
use std::path::Path;

use oxitrace_io::kicad::{
    ComponentJson, ConductionAreaJson, KiCadBoardJson, KiCadProject, LayerJson, NetClassJson,
    NetJson, OutlineJson, PadJson, PadPrimitive, Point2D, TraceJson, ViaJson, arc_points,
    pad_offset, pad_rotation, primitive_outlines, read_kicad_pcb,
};
use prost::Name;
use prost_types::Any;

use crate::ipc::KiCadClient;
use crate::proto::kiapi::board::BoardStackupLayerType;
use crate::proto::kiapi::board::commands::{
    BoardStackupResponse, GetBoardStackup, GetNets, NetsResponse,
};
use crate::proto::kiapi::board::types::{
    Arc as ArcTrack, BoardGraphicShape, BoardLayer, Field, FootprintInstance, Pad, PadStack,
    PadStackShape, Track, Via, Zone, ZoneType,
};
use crate::proto::kiapi::common::commands::{
    GetItems, GetItemsResponse, GetNetClasses, GetOpenDocuments, GetOpenDocumentsResponse,
    GetVersion, GetVersionResponse, NetClassesResponse, SaveDocumentToString,
    SavedDocumentResponse,
};
use crate::proto::kiapi::common::types::graphic_shape::Geometry;
use crate::proto::kiapi::common::types::{
    DocumentSpecifier, DocumentType, ItemHeader, KiCadObjectType, Vector2, document_specifier,
};

const DEFAULT_EDGE_CLEARANCE_MM: f64 = 0.5;

pub struct OpenBoard {
    pub document: DocumentSpecifier,
    pub layers: Vec<BoardLayer>,
    pub json: KiCadBoardJson,
}

impl OpenBoard {
    pub fn header(&self) -> ItemHeader {
        ItemHeader {
            document: Some(self.document.clone()),
            container: None,
            field_mask: None,
        }
    }
}

pub fn read_open_board(client: &mut KiCadClient) -> Result<OpenBoard, String> {
    let documents: GetOpenDocumentsResponse = client.call(&GetOpenDocuments {
        r#type: DocumentType::DoctypePcb as i32,
    })?;
    let document = documents
        .documents
        .into_iter()
        .next()
        .ok_or_else(|| "no board is open in the KiCad PCB editor".to_string())?;
    let version = client
        .call::<_, GetVersionResponse>(&GetVersion {})
        .ok()
        .and_then(|r| r.version)
        .map_or_else(|| "Unknown".to_string(), |v| v.full_version);

    let mut reader = Reader {
        client,
        header: ItemHeader {
            document: Some(document.clone()),
            container: None,
            field_mask: None,
        },
        document: document.clone(),
        layers: Vec::new(),
    };
    let ipc_json = reader.read(version)?;
    let project = reader.project();
    let saved: Result<SavedDocumentResponse, String> = reader.client.call(&SaveDocumentToString {
        document: Some(document.clone()),
    });
    let json = match saved.and_then(|s| {
        read_kicad_pcb(
            &s.contents,
            Some(&project),
            ipc_json.design_name.as_deref().unwrap_or("board"),
        )
    }) {
        Ok(mut json) => {
            json.host_version = ipc_json.host_version;
            json
        }
        Err(_) => {
            let mut json = ipc_json;
            project.apply(&mut json);
            json
        }
    };

    Ok(OpenBoard {
        document,
        layers: reader.layers,
        json,
    })
}

pub fn layer_name(layer: BoardLayer) -> String {
    let name = layer.as_str_name();

    name.strip_prefix("BL_").unwrap_or(name).replace('_', ".")
}

pub fn mm(nm: i64) -> f64 {
    round6(nm as f64 / 1e6)
}

fn round6(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

pub(crate) fn arc_samples(arc: &ArcTrack) -> Vec<Point2D> {
    arc_points(
        point(arc.start.as_ref()),
        point(arc.mid.as_ref()),
        point(arc.end.as_ref()),
    )
}

fn point(v: Option<&Vector2>) -> Point2D {
    v.map_or_else(Point2D::default, |v| Point2D::new(mm(v.x_nm), mm(v.y_nm)))
}

struct Reader<'a> {
    client: &'a mut KiCadClient,
    header: ItemHeader,
    document: DocumentSpecifier,
    layers: Vec<BoardLayer>,
}

impl Reader<'_> {
    fn read(&mut self, version: String) -> Result<KiCadBoardJson, String> {
        let design_name = match &self.document.identifier {
            Some(document_specifier::Identifier::BoardFilename(name)) if !name.is_empty() => {
                Path::new(name)
                    .file_stem()
                    .map_or_else(|| name.clone(), |s| s.to_string_lossy().into_owned())
            }
            _ => "Untitled".to_string(),
        };

        let mut json = KiCadBoardJson {
            design_name: Some(design_name),
            host_cad: Some("KiCad".to_string()),
            host_version: Some(version),
            unit: Some("MM".to_string()),
            resolution: 1.0,
            outline: Some(OutlineJson {
                corners: Vec::new(),
                clearance: DEFAULT_EDGE_CLEARANCE_MM,
            }),
            ..KiCadBoardJson::default()
        };

        self.collect_layers(&mut json)?;
        self.collect_net_classes(&mut json);
        self.collect_nets(&mut json)?;
        self.collect_outline(&mut json)?;
        self.collect_components(&mut json)?;
        self.collect_traces(&mut json)?;
        self.collect_vias(&mut json)?;
        self.collect_zones(&mut json)?;

        let plane_nets: HashSet<String> = json
            .conduction_areas
            .iter()
            .filter(|a| !a.is_obstacle)
            .filter_map(|a| a.net_name.clone())
            .filter(|n| !n.is_empty())
            .collect();

        for net in &mut json.nets {
            if net.name.as_ref().is_some_and(|n| plane_nets.contains(n)) {
                net.contains_plane = true;
            }
        }

        Ok(json)
    }

    fn items<M: Name + Default>(&mut self, kind: KiCadObjectType) -> Result<Vec<M>, String> {
        let response: GetItemsResponse = self.client.call(&GetItems {
            header: Some(self.header.clone()),
            types: vec![kind as i32],
        })?;

        Ok(decode_all(&response.items))
    }

    fn layer_index(&self, layer: i32) -> Option<i32> {
        self.layers
            .iter()
            .position(|l| *l as i32 == layer)
            .map(|i| i as i32)
    }

    fn collect_layers(&mut self, json: &mut KiCadBoardJson) -> Result<(), String> {
        let stackup: BoardStackupResponse = self.client.call(&GetBoardStackup {
            board: Some(self.document.clone()),
        })?;

        self.layers = stackup
            .stackup
            .map(|s| s.layers)
            .unwrap_or_default()
            .iter()
            .filter(|l| l.enabled && l.r#type == BoardStackupLayerType::BsltCopper as i32)
            .filter_map(|l| BoardLayer::try_from(l.layer).ok())
            .collect();

        if self.layers.is_empty() {
            self.layers = vec![BoardLayer::BlFCu, BoardLayer::BlBCu];
        }

        json.layers = self
            .layers
            .iter()
            .enumerate()
            .map(|(i, l)| LayerJson {
                index: i as i32,
                name: Some(layer_name(*l)),
                layer_type: Some("signal".to_string()),
            })
            .collect();

        Ok(())
    }

    fn collect_net_classes(&mut self, json: &mut KiCadBoardJson) {
        let Ok(response) = self.client.call::<_, NetClassesResponse>(&GetNetClasses {}) else {
            return;
        };

        for class in response.net_classes {
            let board = class.board.unwrap_or_default();
            let distance = |d: Option<crate::proto::kiapi::common::types::Distance>, default| {
                d.map(|d| d.value_nm)
                    .filter(|v| *v != 0)
                    .map_or(default, mm)
            };
            let via = board.via_stack.as_ref();

            json.net_classes.push(NetClassJson {
                name: Some(class.name),
                clearance: distance(board.clearance, 0.2),
                trace_width: distance(board.track_width, 0.2),
                via_diameter: via.and_then(via_diameter_nm).map_or(0.6, mm),
                via_drill: via.and_then(drill_nm).map_or(0.3, mm),
                net_names: class.constituents,
            });
        }
    }

    fn collect_nets(&mut self, json: &mut KiCadBoardJson) -> Result<(), String> {
        let net_to_class: HashMap<&String, &String> = json
            .net_classes
            .iter()
            .flat_map(|c| {
                c.net_names
                    .iter()
                    .filter_map(move |n| Some((n, c.name.as_ref()?)))
            })
            .collect();
        let response: NetsResponse = self.client.call(&GetNets {
            board: Some(self.document.clone()),
            netclass_filter: Vec::new(),
        })?;
        let mut nets = Vec::new();

        for net in response.nets.into_iter().filter(|n| !n.name.is_empty()) {
            let class_name = net_to_class
                .get(&net.name)
                .map_or_else(|| "Default".to_string(), |c| (*c).clone());

            nets.push(NetJson {
                id: nets.len() as i32 + 1,
                name: Some(net.name),
                class_name: Some(class_name),
                contains_plane: false,
            });
        }

        json.nets = nets;

        Ok(())
    }

    fn collect_outline(&mut self, json: &mut KiCadBoardJson) -> Result<(), String> {
        let clearance = DEFAULT_EDGE_CLEARANCE_MM;
        let mut corners = Vec::new();
        let mut cutouts = Vec::new();

        for shape in self.items::<BoardGraphicShape>(KiCadObjectType::KotPcbShape)? {
            if shape.layer != BoardLayer::BlEdgeCuts as i32 {
                continue;
            }

            match shape.shape.and_then(|s| s.geometry) {
                Some(Geometry::Rectangle(r)) => {
                    let tl = point(r.top_left.as_ref());
                    let br = point(r.bottom_right.as_ref());
                    corners.extend([
                        Point2D::new(tl.x, tl.y),
                        Point2D::new(br.x, tl.y),
                        Point2D::new(br.x, br.y),
                        Point2D::new(tl.x, br.y),
                    ]);
                }
                Some(Geometry::Segment(s)) => {
                    corners.push(point(s.start.as_ref()));
                    corners.push(point(s.end.as_ref()));
                }
                Some(Geometry::Polygon(set)) => {
                    for polygon in set.polygons {
                        corners.extend(polyline_points(polygon.outline.as_ref()));
                    }
                }
                Some(Geometry::Circle(c)) => {
                    cutouts.push(circle_points(
                        point(c.center.as_ref()),
                        point(c.radius_point.as_ref()),
                    ));
                }
                _ => {}
            }
        }

        if corners.is_empty() && cutouts.len() == 1 {
            corners = cutouts.remove(0);
        }

        for polygon in cutouts {
            for layer_index in 0..self.layers.len() as i32 {
                json.conduction_areas.push(ConductionAreaJson {
                    id: json.conduction_areas.len() as i32 + 1,
                    net_name: None,
                    layer_index,
                    is_obstacle: true,
                    polygon: polygon.clone(),
                });
            }
        }

        json.outline = Some(OutlineJson { corners, clearance });

        Ok(())
    }

    fn project(&self) -> KiCadProject {
        let Some(project) = &self.document.project else {
            return KiCadProject::default();
        };
        let file = |extension: &str| {
            Path::new(&project.path).join(format!("{}.{extension}", project.name))
        };

        std::fs::read_to_string(file("kicad_pro"))
            .ok()
            .and_then(|text| KiCadProject::parse(&text, &project.name).ok())
            .and_then(|p| p.with_custom_rules_from(&file("kicad_dru")).ok())
            .unwrap_or_default()
    }

    fn collect_components(&mut self, json: &mut KiCadBoardJson) -> Result<(), String> {
        let copper_names: Vec<String> = self.layers.iter().map(|l| layer_name(*l)).collect();

        for footprint in self.items::<FootprintInstance>(KiCadObjectType::KotPcbFootprint)? {
            let position = footprint.position.unwrap_or_default();
            let rotation = footprint
                .orientation
                .as_ref()
                .map_or(0.0, |a| a.value_degrees);
            let definition = footprint.definition.unwrap_or_default();
            let library_id = definition
                .id
                .as_ref()
                .map(|id| format!("{}:{}", id.library_nickname, id.entry_name))
                .filter(|id| id != ":")
                .unwrap_or_else(|| "Package".to_string());
            let layer = BoardLayer::try_from(footprint.layer)
                .map_or_else(|_| "F.Cu".to_string(), layer_name);
            let pads: Vec<Pad> = decode_all(&definition.items);
            let back = footprint.layer == BoardLayer::BlBCu as i32;

            json.components.push(ComponentJson {
                reference: Some(field_text(footprint.reference_field.as_ref())),
                value: Some(field_text(footprint.value_field.as_ref())),
                footprint: Some(library_id),
                position: point(Some(&position)),
                rotation: (rotation * 1e4).round() / 1e4,
                layer: Some(layer),
                pads: pads
                    .iter()
                    .map(|pad| serialize_pad(pad, &position, rotation, back, &copper_names))
                    .collect(),
            });
        }

        Ok(())
    }

    fn collect_traces(&mut self, json: &mut KiCadBoardJson) -> Result<(), String> {
        for track in self.items::<Track>(KiCadObjectType::KotPcbTrace)? {
            let width = track.width.map(|w| w.value_nm).filter(|w| *w != 0);

            json.traces.push(TraceJson {
                id: json.traces.len() as i32 + 1,
                net_name: Some(track.net.map(|n| n.name).unwrap_or_default()),
                width: width.map_or(0.25, mm),
                layer_index: self.layer_index(track.layer).unwrap_or(0),
                points: vec![point(track.start.as_ref()), point(track.end.as_ref())],
            });
        }

        for arc in self.items::<ArcTrack>(KiCadObjectType::KotPcbArc)? {
            let width = arc.width.map(|w| w.value_nm).filter(|w| *w != 0);

            json.traces.push(TraceJson {
                id: json.traces.len() as i32 + 1,
                net_name: Some(arc.net.as_ref().map(|n| n.name.clone()).unwrap_or_default()),
                width: width.map_or(0.25, mm),
                layer_index: self.layer_index(arc.layer).unwrap_or(0),
                points: arc_samples(&arc),
            });
        }

        Ok(())
    }

    fn collect_vias(&mut self, json: &mut KiCadBoardJson) -> Result<(), String> {
        let last_layer = (json.layers.len() as i32 - 1).max(1);

        for via in self.items::<Via>(KiCadObjectType::KotPcbVia)? {
            let stack = via.pad_stack.as_ref();
            let indices: Vec<i32> = stack
                .map(|s| {
                    s.layers
                        .iter()
                        .filter_map(|l| self.layer_index(*l))
                        .collect()
                })
                .unwrap_or_default();

            json.vias.push(ViaJson {
                id: json.vias.len() as i32 + 1,
                net_name: Some(via.net.map(|n| n.name).unwrap_or_default()),
                position: point(via.position.as_ref()),
                diameter: stack.and_then(via_diameter_nm).map_or(0.6, mm),
                drill: stack.and_then(drill_nm).map_or(0.3, mm),
                start_layer_index: indices.iter().copied().min().unwrap_or(0),
                end_layer_index: indices.iter().copied().max().unwrap_or(last_layer),
            });
        }

        Ok(())
    }

    fn collect_zones(&mut self, json: &mut KiCadBoardJson) -> Result<(), String> {
        use crate::proto::kiapi::board::types::zone::Settings;

        for zone in self.items::<Zone>(KiCadObjectType::KotPcbZone)? {
            let net_name = match &zone.settings {
                Some(Settings::CopperSettings(s)) => s.net.as_ref().map(|n| n.name.clone()),
                _ => None,
            };
            let polygon = zone
                .outline
                .as_ref()
                .and_then(|o| o.polygons.first())
                .map(|p| polyline_points(p.outline.as_ref()))
                .unwrap_or_default();

            json.conduction_areas.push(ConductionAreaJson {
                id: json.conduction_areas.len() as i32 + 1,
                net_name: Some(net_name.unwrap_or_default()),
                layer_index: zone
                    .layers
                    .first()
                    .and_then(|l| self.layer_index(*l))
                    .unwrap_or(0),
                is_obstacle: zone.r#type == ZoneType::ZtRuleArea as i32,
                polygon,
            });
        }

        Ok(())
    }
}

fn decode_all<M: Name + Default>(items: &[Any]) -> Vec<M> {
    items.iter().filter_map(|a| a.to_msg::<M>().ok()).collect()
}

fn polyline_points(
    polyline: Option<&crate::proto::kiapi::common::types::PolyLine>,
) -> Vec<Point2D> {
    use crate::proto::kiapi::common::types::poly_line_node::Geometry as Node;

    polyline
        .map(|p| p.nodes.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|n| match &n.geometry {
            Some(Node::Point(v)) => Some(point(Some(v))),
            _ => None,
        })
        .collect()
}

fn custom_primitives(shapes: &[BoardGraphicShape], back: bool) -> Vec<Vec<Point2D>> {
    let primitives = shapes
        .iter()
        .filter_map(|s| s.shape.as_ref())
        .flat_map(|shape| {
            let width = shape
                .attributes
                .as_ref()
                .and_then(|a| a.stroke.as_ref())
                .and_then(|s| s.width.as_ref())
                .map_or(0.0, |w| mm(w.value_nm));

            match &shape.geometry {
                Some(Geometry::Segment(s)) => vec![PadPrimitive::Segment(
                    point(s.start.as_ref()),
                    point(s.end.as_ref()),
                    width,
                )],
                Some(Geometry::Arc(a)) => vec![PadPrimitive::Arc(
                    arc_points(
                        point(a.start.as_ref()),
                        point(a.mid.as_ref()),
                        point(a.end.as_ref()),
                    ),
                    width,
                )],
                Some(Geometry::Circle(c)) => vec![PadPrimitive::Circle(
                    point(c.center.as_ref()),
                    point(c.radius_point.as_ref()),
                    width,
                )],
                Some(Geometry::Rectangle(r)) => vec![PadPrimitive::Rect(
                    point(r.top_left.as_ref()),
                    point(r.bottom_right.as_ref()),
                    width,
                )],
                Some(Geometry::Polygon(set)) => set
                    .polygons
                    .iter()
                    .map(|p| PadPrimitive::Polygon(polyline_points(p.outline.as_ref()), width))
                    .collect(),
                _ => Vec::new(),
            }
        });

    primitive_outlines(primitives, back)
}

fn circle_points(center: Point2D, rim: Point2D) -> Vec<Point2D> {
    const SIDES: usize = 32;
    let radius = (rim.x - center.x).hypot(rim.y - center.y);

    (0..SIDES)
        .map(|i| {
            let angle = std::f64::consts::TAU * i as f64 / SIDES as f64;

            Point2D::new(
                round6(center.x + radius * angle.cos()),
                round6(center.y + radius * angle.sin()),
            )
        })
        .collect()
}

fn field_text(field: Option<&Field>) -> String {
    field
        .and_then(|f| f.text.as_ref())
        .and_then(|t| t.text.as_ref())
        .map(|t| t.text.clone())
        .unwrap_or_default()
}

fn via_diameter_nm(stack: &PadStack) -> Option<i64> {
    stack
        .copper_layers
        .first()
        .and_then(|l| l.size.as_ref())
        .map(|s| s.x_nm)
        .filter(|d| *d != 0)
}

fn drill_nm(stack: &PadStack) -> Option<i64> {
    stack
        .drill
        .as_ref()
        .and_then(|d| d.diameter.as_ref())
        .map(|d| d.x_nm)
        .filter(|d| *d != 0)
}

fn serialize_pad(
    pad: &Pad,
    footprint: &Vector2,
    rotation: f64,
    back: bool,
    copper: &[String],
) -> PadJson {
    let mut shape = "rect";
    let mut size = Point2D::new(1.0, 1.0);
    let mut drill = 0.0;
    let mut layers = vec!["F.Cu".to_string()];
    let mut primitives = Vec::new();

    if let Some(stack) = &pad.pad_stack {
        drill = drill_nm(stack).map_or(0.0, mm);
        layers = stack
            .layers
            .iter()
            .filter_map(|l| BoardLayer::try_from(*l).ok())
            .map(layer_name)
            .collect();
        let has_copper = layers.iter().any(|l| copper.contains(l));

        match stack.copper_layers.first() {
            Some(first) if has_copper => {
                let custom = first.shape == PadStackShape::PssCustom as i32;
                let anchor = if custom {
                    first.custom_anchor_shape
                } else {
                    first.shape
                };

                shape = match PadStackShape::try_from(anchor) {
                    Ok(PadStackShape::PssCircle) => "circle",
                    Ok(PadStackShape::PssOval) => "oval",
                    _ => "rect",
                };

                if custom {
                    primitives = custom_primitives(&first.custom_shapes, back);
                }

                if let Some(s) = &first.size {
                    size = Point2D::new(mm(s.x_nm), mm(s.y_nm));
                }
            }
            _ if drill > 0.0 => {
                shape = "circle";
                size = Point2D::new(drill, drill);
            }
            _ => {}
        }

        if drill > 0.0 && !has_copper {
            layers = copper.to_vec();
        } else if layers.is_empty() {
            layers = vec!["F.Cu".to_string()];
        }
    }

    let position = pad.position.unwrap_or_default();
    let pad_angle = pad
        .pad_stack
        .as_ref()
        .and_then(|s| s.angle.as_ref())
        .map_or(rotation, |a| a.value_degrees);

    PadJson {
        name: Some(pad.number.clone()),
        net_name: Some(pad.net.as_ref().map(|n| n.name.clone()).unwrap_or_default()),
        shape: Some(shape.to_string()),
        size,
        offset: pad_offset(
            point(Some(&position)),
            point(Some(footprint)),
            rotation,
            back,
        ),
        rotation: pad_rotation(pad_angle, rotation, back),
        position: Some(point(Some(&position))),
        drill,
        layers,
        primitives,
    }
}
