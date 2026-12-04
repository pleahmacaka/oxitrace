use std::sync::{Arc, Mutex};

use nng::{Protocol, Socket};
use oxitrace_io::kicad::{KiCadBoardJson, Point2D};
use oxitrace_kicad_plugin::proto::kiapi::board::commands::{
    BoardStackupResponse, GetBoardStackup, GetNets, NetsResponse,
};
use oxitrace_kicad_plugin::proto::kiapi::board::types::{
    BoardGraphicShape, BoardLayer, BoardText, DrillProperties, Field, Footprint, FootprintInstance,
    Net, NetCode, Pad, PadStack, PadStackLayer, PadStackShape, Track, Via,
};
use oxitrace_kicad_plugin::proto::kiapi::board::{
    BoardStackup, BoardStackupLayer, BoardStackupLayerType,
};
use oxitrace_kicad_plugin::proto::kiapi::common::commands::{
    BeginCommit, BeginCommitResponse, CommitAction, CreateItems, CreateItemsResponse, DeleteItems,
    DeleteItemsResponse, EndCommit, EndCommitResponse, GetItems, GetItemsResponse, GetNetClasses,
    GetOpenDocuments, GetOpenDocumentsResponse, GetVersion, GetVersionResponse, ItemCreationResult,
    ItemStatus, ItemStatusCode, NetClassesResponse,
};
use oxitrace_kicad_plugin::proto::kiapi::common::project::{NetClass, NetClassBoardSettings};
use oxitrace_kicad_plugin::proto::kiapi::common::types::{
    Angle, Distance, DocumentSpecifier, DocumentType, GraphicSegmentAttributes, GraphicShape,
    ItemRequestStatus, KiCadObjectType, KiCadVersion, Kiid, LibraryIdentifier, ProjectSpecifier,
    Text, Vector2, document_specifier, graphic_shape,
};
use oxitrace_kicad_plugin::proto::kiapi::common::{
    ApiRequest, ApiResponse, ApiResponseHeader, ApiResponseStatus, ApiStatusCode,
};
use prost::{Message, Name};
use prost_types::Any;

pub type CommittedTrack = (i64, i64, i64, i64, i32, i64, String);
pub type CommittedVia = (i64, i64, i64, i64, String);

#[derive(Clone, Default)]
pub struct State {
    pub begun: usize,
    pub committed: Vec<String>,
    pub dropped: usize,
    pub tracks: Vec<CommittedTrack>,
    pub vias: Vec<CommittedVia>,
    pending: Vec<Any>,
}

pub struct FakeKiCad {
    pub uri: String,
    state: Arc<Mutex<State>>,
}

impl FakeKiCad {
    pub fn start(name: &str, board: &KiCadBoardJson) -> FakeKiCad {
        let project_dir = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&project_dir).expect("project directory");
        std::fs::write(
            project_dir.join("dev-board.kicad_pro"),
            r#"{"board":{"design_settings":{"rules":{"min_copper_edge_clearance":0.5}}}}"#,
        )
        .expect("project file");

        let uri = if cfg!(windows) {
            format!("ipc://{name}")
        } else {
            format!("ipc://{}", project_dir.join("api.sock").display())
        };
        let socket = Socket::new(Protocol::Rep0).expect("socket");
        socket.listen(&uri).expect("listens");

        let state = Arc::new(Mutex::new(State::default()));
        let server = Server {
            board: board.clone(),
            document: DocumentSpecifier {
                r#type: DocumentType::DoctypePcb as i32,
                identifier: Some(document_specifier::Identifier::BoardFilename(
                    "dev-board.kicad_pcb".to_string(),
                )),
                project: Some(ProjectSpecifier {
                    name: "dev-board".to_string(),
                    path: project_dir.to_string_lossy().into_owned(),
                }),
            },
            state: Arc::clone(&state),
        };

        std::thread::spawn(move || {
            while let Ok(message) = socket.recv() {
                let reply = server.handle(message.as_slice());

                if socket.send(reply.encode_to_vec().as_slice()).is_err() {
                    break;
                }
            }
        });

        FakeKiCad { uri, state }
    }

    pub fn state(&self) -> State {
        self.state.lock().expect("state").clone()
    }
}

pub fn millimeters_to_nm(value: f64) -> i64 {
    (value * 1e6).round() as i64
}

fn vector(p: &Point2D) -> Vector2 {
    Vector2 {
        x_nm: millimeters_to_nm(p.x),
        y_nm: millimeters_to_nm(p.y),
    }
}

fn layer(name: &str) -> Vec<BoardLayer> {
    if name == "*.Cu" {
        return vec![BoardLayer::BlFCu, BoardLayer::BlBCu];
    }

    BoardLayer::from_str_name(&format!("BL_{}", name.replace('.', "_")))
        .into_iter()
        .collect()
}

fn any<M: Name>(message: &M) -> Any {
    Any::from_msg(message).expect("encodes")
}

fn field(text: &str) -> Field {
    Field {
        text: Some(BoardText {
            text: Some(Text {
                text: text.to_string(),
                ..Text::default()
            }),
            ..BoardText::default()
        }),
        ..Field::default()
    }
}

struct Server {
    board: KiCadBoardJson,
    document: DocumentSpecifier,
    state: Arc<Mutex<State>>,
}

impl Server {
    fn handle(&self, bytes: &[u8]) -> ApiResponse {
        let request = ApiRequest::decode(bytes).expect("request decodes");
        let message = request.message.unwrap_or_default();
        let name = message.type_url.rsplit('/').next().unwrap_or_default();

        match self.respond(name, &message) {
            Some(payload) => ApiResponse {
                header: Some(ApiResponseHeader {
                    kicad_token: "fake-token".to_string(),
                }),
                status: Some(ApiResponseStatus {
                    status: ApiStatusCode::AsOk as i32,
                    error_message: String::new(),
                }),
                message: Some(payload),
            },
            None => ApiResponse {
                header: None,
                status: Some(ApiResponseStatus {
                    status: ApiStatusCode::AsUnhandled as i32,
                    error_message: format!("{name} is not handled"),
                }),
                message: None,
            },
        }
    }

    fn respond(&self, name: &str, message: &Any) -> Option<Any> {
        let mut state = self.state.lock().expect("state");

        Some(match name {
            n if n == GetOpenDocuments::full_name() => any(&GetOpenDocumentsResponse {
                documents: vec![self.document.clone()],
            }),
            n if n == GetVersion::full_name() => any(&GetVersionResponse {
                version: Some(KiCadVersion {
                    major: 9,
                    minor: 0,
                    patch: 0,
                    full_version: "9.0.0".to_string(),
                }),
            }),
            n if n == GetBoardStackup::full_name() => any(&BoardStackupResponse {
                stackup: Some(BoardStackup {
                    layers: [BoardLayer::BlFCu, BoardLayer::BlBCu]
                        .iter()
                        .map(|l| BoardStackupLayer {
                            layer: *l as i32,
                            enabled: true,
                            r#type: BoardStackupLayerType::BsltCopper as i32,
                            ..BoardStackupLayer::default()
                        })
                        .collect(),
                    ..BoardStackup::default()
                }),
            }),
            n if n == GetNetClasses::full_name() => any(&NetClassesResponse {
                net_classes: self.net_classes(),
            }),
            n if n == GetNets::full_name() => any(&NetsResponse { nets: self.nets() }),
            n if n == GetItems::full_name() => {
                let request: GetItems = message.to_msg().ok()?;

                any(&GetItemsResponse {
                    header: request.header,
                    status: ItemRequestStatus::IrsOk as i32,
                    items: request
                        .types
                        .iter()
                        .flat_map(|t| self.items(*t, &state))
                        .collect(),
                })
            }
            n if n == BeginCommit::full_name() => {
                state.begun += 1;

                any(&BeginCommitResponse {
                    id: Some(Kiid {
                        value: format!("commit-{}", state.begun),
                    }),
                })
            }
            n if n == DeleteItems::full_name() => {
                let request: DeleteItems = message.to_msg().ok()?;

                any(&DeleteItemsResponse {
                    header: request.header,
                    status: ItemRequestStatus::IrsOk as i32,
                    ..DeleteItemsResponse::default()
                })
            }
            n if n == CreateItems::full_name() => {
                let request: CreateItems = message.to_msg().ok()?;
                let created = request
                    .items
                    .iter()
                    .map(|item| ItemCreationResult {
                        status: Some(ItemStatus {
                            code: ItemStatusCode::IscOk as i32,
                            error_message: String::new(),
                        }),
                        item: Some(item.clone()),
                    })
                    .collect();
                state.pending.extend(request.items);

                any(&CreateItemsResponse {
                    header: request.header,
                    status: ItemRequestStatus::IrsOk as i32,
                    created_items: created,
                })
            }
            n if n == EndCommit::full_name() => {
                let request: EndCommit = message.to_msg().ok()?;
                let pending = std::mem::take(&mut state.pending);

                if request.action == CommitAction::CmaCommit as i32 {
                    state.committed.push(request.message);
                    self.apply(&pending, &mut state);
                } else {
                    state.dropped += 1;
                }

                any(&EndCommitResponse {})
            }
            _ => return None,
        })
    }

    fn apply(&self, items: &[Any], state: &mut State) {
        let index = |layer: i32| {
            if layer == BoardLayer::BlBCu as i32 {
                1
            } else {
                0
            }
        };

        for item in items {
            if let Ok(track) = item.to_msg::<Track>() {
                let start = track.start.unwrap_or_default();
                let end = track.end.unwrap_or_default();
                state.tracks.push((
                    start.x_nm,
                    start.y_nm,
                    end.x_nm,
                    end.y_nm,
                    index(track.layer),
                    track.width.map_or(0, |w| w.value_nm),
                    track.net.map(|n| n.name).unwrap_or_default(),
                ));
            } else if let Ok(via) = item.to_msg::<Via>() {
                let position = via.position.unwrap_or_default();
                let stack = via.pad_stack.unwrap_or_default();
                let diameter = stack
                    .copper_layers
                    .first()
                    .and_then(|l| l.size)
                    .map_or(0, |s| s.x_nm);
                let drill = stack.drill.and_then(|d| d.diameter).map_or(0, |d| d.x_nm);
                state.vias.push((
                    position.x_nm,
                    position.y_nm,
                    diameter,
                    drill,
                    via.net.map(|n| n.name).unwrap_or_default(),
                ));
            }
        }
    }

    fn net(&self, name: Option<&str>) -> Option<Net> {
        let name = name.filter(|n| !n.is_empty())?;
        let code = self
            .board
            .nets
            .iter()
            .position(|n| n.name.as_deref() == Some(name))?;

        Some(Net {
            code: Some(NetCode {
                value: code as i32 + 1,
            }),
            name: name.to_string(),
        })
    }

    fn nets(&self) -> Vec<Net> {
        let mut nets = vec![Net {
            code: Some(NetCode { value: 0 }),
            name: String::new(),
        }];
        nets.extend(
            self.board
                .nets
                .iter()
                .filter_map(|n| self.net(n.name.as_deref())),
        );

        nets
    }

    fn net_classes(&self) -> Vec<NetClass> {
        self.board
            .net_classes
            .iter()
            .map(|c| NetClass {
                name: c.name.clone().unwrap_or_default(),
                board: Some(NetClassBoardSettings {
                    clearance: Some(Distance {
                        value_nm: millimeters_to_nm(c.clearance),
                    }),
                    track_width: Some(Distance {
                        value_nm: millimeters_to_nm(c.trace_width),
                    }),
                    via_stack: Some(round_stack(c.via_diameter, c.via_drill)),
                    ..NetClassBoardSettings::default()
                }),
                constituents: c.net_names.clone(),
                ..NetClass::default()
            })
            .collect()
    }

    fn items(&self, kind: i32, state: &State) -> Vec<Any> {
        match KiCadObjectType::try_from(kind) {
            Ok(KiCadObjectType::KotPcbShape) => self.edge_cuts(),
            Ok(KiCadObjectType::KotPcbFootprint) => self.footprints(),
            Ok(KiCadObjectType::KotPcbTrace) => state
                .tracks
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    any(&Track {
                        id: Some(Kiid {
                            value: format!("track-{i}"),
                        }),
                        start: Some(Vector2 {
                            x_nm: t.0,
                            y_nm: t.1,
                        }),
                        end: Some(Vector2 {
                            x_nm: t.2,
                            y_nm: t.3,
                        }),
                        ..Track::default()
                    })
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    fn edge_cuts(&self) -> Vec<Any> {
        let corners = self
            .board
            .outline
            .as_ref()
            .map(|o| o.corners.clone())
            .unwrap_or_default();

        (0..corners.len())
            .map(|i| {
                let next = &corners[(i + 1) % corners.len()];

                any(&BoardGraphicShape {
                    shape: Some(GraphicShape {
                        geometry: Some(graphic_shape::Geometry::Segment(
                            GraphicSegmentAttributes {
                                start: Some(vector(&corners[i])),
                                end: Some(vector(next)),
                            },
                        )),
                        ..GraphicShape::default()
                    }),
                    layer: BoardLayer::BlEdgeCuts as i32,
                    ..BoardGraphicShape::default()
                })
            })
            .collect()
    }

    fn footprints(&self) -> Vec<Any> {
        self.board
            .components
            .iter()
            .map(|c| {
                let (sin, cos) = c.rotation.to_radians().sin_cos();
                let pads = c.pads.iter().map(|p| {
                    let absolute = Point2D::new(
                        c.position.x + p.offset.x * cos - p.offset.y * sin,
                        c.position.y + p.offset.x * sin + p.offset.y * cos,
                    );
                    let shape = match p.shape.as_deref() {
                        Some("circle") => PadStackShape::PssCircle,
                        Some("oval") => PadStackShape::PssOval,
                        _ => PadStackShape::PssRectangle,
                    };

                    any(&Pad {
                        number: p.name.clone().unwrap_or_default(),
                        net: self.net(p.net_name.as_deref()),
                        position: Some(vector(&absolute)),
                        pad_stack: Some(PadStack {
                            layers: p
                                .layers
                                .iter()
                                .flat_map(|l| layer(l))
                                .map(|l| l as i32)
                                .collect(),
                            drill: (p.drill > 0.0).then(|| DrillProperties {
                                diameter: Some(vector(&Point2D::new(p.drill, p.drill))),
                                ..DrillProperties::default()
                            }),
                            copper_layers: vec![PadStackLayer {
                                layer: BoardLayer::BlFCu as i32,
                                shape: shape as i32,
                                size: Some(vector(&p.size)),
                                ..PadStackLayer::default()
                            }],
                            ..PadStack::default()
                        }),
                        ..Pad::default()
                    })
                });
                let (library, entry) = c
                    .footprint
                    .as_deref()
                    .and_then(|f| f.split_once(':'))
                    .unwrap_or(("", ""));

                any(&FootprintInstance {
                    position: Some(vector(&c.position)),
                    orientation: Some(Angle {
                        value_degrees: c.rotation,
                    }),
                    layer: layer(c.layer.as_deref().unwrap_or("F.Cu"))
                        .first()
                        .map_or(BoardLayer::BlFCu as i32, |l| *l as i32),
                    reference_field: Some(field(c.reference.as_deref().unwrap_or_default())),
                    value_field: Some(field(c.value.as_deref().unwrap_or_default())),
                    definition: Some(Footprint {
                        id: Some(LibraryIdentifier {
                            library_nickname: library.to_string(),
                            entry_name: entry.to_string(),
                        }),
                        items: pads.collect(),
                        ..Footprint::default()
                    }),
                    ..FootprintInstance::default()
                })
            })
            .collect()
    }
}

fn round_stack(diameter: f64, drill: f64) -> PadStack {
    PadStack {
        drill: Some(DrillProperties {
            diameter: Some(vector(&Point2D::new(drill, drill))),
            ..DrillProperties::default()
        }),
        copper_layers: vec![PadStackLayer {
            size: Some(vector(&Point2D::new(diameter, diameter))),
            shape: PadStackShape::PssCircle as i32,
            ..PadStackLayer::default()
        }],
        ..PadStack::default()
    }
}
