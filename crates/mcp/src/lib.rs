use std::io;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use oxitrace_daemon::{Client, Endpoint};
use oxitrace_protocol::{
    EditCommand, ExportFormat, JobId, PairSpec, Request, Response, RouteOptions, SessionId,
    SessionOp, TuneGroupSpec,
};
use oxitrace_router::impedance::{Stackup, Target, geometry};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone)]
pub struct OxtServer {
    endpoint: Endpoint,
    current: Arc<Mutex<Option<SessionId>>>,
}

#[derive(Deserialize, JsonSchema)]
pub struct LoadParams {
    #[schemars(
        description = "Path of a Specctra DSN file or a KiCad board JSON file on this machine"
    )]
    pub path: String,
    #[serde(flatten)]
    pub options: RouteParams,
}

#[derive(Default, Deserialize, JsonSchema)]
pub struct RouteParams {
    #[schemars(
        description = "Use work limits instead of wall-clock limits for reproducible results"
    )]
    pub deterministic: Option<bool>,
    pub optimizer: Option<bool>,
    pub fanout: Option<bool>,
    pub max_passes: Option<i32>,
    pub timeout_seconds: Option<u64>,
    #[schemars(
        description = "Router settings as key=value, e.g. autorouter.min_passes=20 or autorouter.ignore_net_classes=PWR"
    )]
    pub settings: Option<Vec<String>>,
    #[schemars(
        description = "Differential pairs: routed first, the second net following the first at the pair gap, then held while the rest is routed and length matched within skew_mm"
    )]
    pub pairs: Option<Vec<PairParams>>,
    #[schemars(
        description = "Allowed length difference inside a pair in mm when a pair gives none (default 0.1)"
    )]
    pub pair_skew_mm: Option<f64>,
}

#[derive(Clone, Deserialize, JsonSchema)]
pub struct PairParams {
    #[schemars(description = "Positive net name")]
    pub p: String,
    #[schemars(description = "Negative net name")]
    pub n: String,
    #[schemars(
        description = "Gap between the two traces in mm (default: the clearance between them)"
    )]
    pub gap_mm: Option<f64>,
    #[schemars(description = "Allowed length difference in mm")]
    pub skew_mm: Option<f64>,
}

impl RouteParams {
    fn options(&self) -> RouteOptions {
        RouteOptions {
            optimizer_enabled: self.optimizer,
            fanout_enabled: self.fanout,
            max_passes: self.max_passes,
            job_timeout_seconds: self.timeout_seconds,
            deterministic: self.deterministic.unwrap_or(false),
            optimizer_threads: None,
            autoroute_threads: None,
            settings: self.settings.clone().unwrap_or_default(),
            pairs: self
                .pairs
                .iter()
                .flatten()
                .map(|p| PairSpec {
                    p: p.p.clone(),
                    n: p.n.clone(),
                    gap_mm: p.gap_mm,
                    skew_mm: p.skew_mm,
                })
                .collect(),
            pair_skew_mm: self.pair_skew_mm,
        }
    }
}

#[derive(Default, Deserialize, JsonSchema)]
pub struct SessionParams {
    #[schemars(description = "Session id from board_load; defaults to the last loaded board")]
    pub session: Option<SessionId>,
}

#[derive(Deserialize, JsonSchema)]
pub struct QueryParams {
    pub session: Option<SessionId>,
    #[schemars(description = "Net name")]
    pub net: Option<String>,
    #[schemars(description = "Area [x0, y0, x1, y1] in board units")]
    pub area: Option<[i32; 4]>,
    #[schemars(description = "Maximum items listed, default 50")]
    pub limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
pub struct LimitParams {
    pub session: Option<SessionId>,
    pub limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
pub struct MoveParams {
    pub session: Option<SessionId>,
    #[schemars(description = "Component name, as in component_list")]
    pub component: String,
    pub x: i32,
    pub y: i32,
    #[schemars(description = "Rotation in degrees around the new location")]
    pub rotation: Option<f64>,
    #[schemars(description = "Move the component to the other board side")]
    pub flip: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct SwapParams {
    pub session: Option<SessionId>,
    #[schemars(description = "Id of the first pin")]
    pub first: i32,
    #[schemars(description = "Id of the second pin, in the same gate with the same pin swap code")]
    pub second: i32,
}

#[derive(Deserialize, JsonSchema)]
pub struct ConnectionParams {
    pub session: Option<SessionId>,
    #[schemars(description = "Id of a pin, via or trace to connect to the rest of its net")]
    pub item: i32,
    #[schemars(description = "Net name, when the item belongs to several nets")]
    pub net: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct NetParams {
    pub session: Option<SessionId>,
    pub net: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct AutorouteParams {
    pub session: Option<SessionId>,
    #[serde(flatten)]
    pub options: RouteParams,
}

#[derive(Deserialize, JsonSchema)]
pub struct JobParams {
    pub job: JobId,
}

#[derive(Deserialize, JsonSchema)]
pub struct ExportParams {
    pub session: Option<SessionId>,
    #[schemars(description = "ses (default) or kicad")]
    pub format: Option<Format>,
    #[schemars(description = "Write the file here instead of returning its text")]
    pub path: Option<String>,
}

#[derive(Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Ses,
    Kicad,
}

#[derive(Deserialize, JsonSchema)]
pub struct UnroutedParams {
    pub session: Option<SessionId>,
    #[schemars(description = "Maximum connections listed, default 50")]
    pub limit: Option<usize>,
    #[schemars(
        description = "Classify why each listed connection is open: pin_blocked, congestion (routes once the other nets are removed) or geometry (no path even then). Slower: routes each listed connection on a copy of the board"
    )]
    pub diagnose: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct LengthParams {
    pub session: Option<SessionId>,
    #[schemars(description = "Only this net")]
    pub net: Option<String>,
    #[schemars(description = "Maximum nets listed, longest first, default 50")]
    pub limit: Option<usize>,
}

#[derive(Deserialize, JsonSchema)]
pub struct TuneGroupParams {
    pub name: String,
    pub nets: Vec<String>,
    pub tolerance_mm: Option<f64>,
    pub target_mm: Option<f64>,
    #[schemars(
        description = "Meander shape: square (default, one-sided bumps) or mitered (45 degree corners, alternating both sides of the trace)"
    )]
    pub style: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ImpedanceParams {
    #[schemars(description = "Relative permittivity of the dielectric, for example 4.3 for FR4")]
    pub er: f64,
    #[schemars(
        description = "Microstrip: dielectric height between the trace and its plane in mm"
    )]
    pub height_mm: Option<f64>,
    #[schemars(description = "Stripline: dielectric between the trace and the plane above in mm")]
    pub above_mm: Option<f64>,
    #[schemars(description = "Stripline: dielectric between the trace and the plane below in mm")]
    pub below_mm: Option<f64>,
    #[schemars(description = "Copper thickness in mm (default 0.035, 1 oz)")]
    pub thickness_mm: Option<f64>,
    #[schemars(description = "Target single-ended impedance in ohms")]
    pub ohms: Option<f64>,
    #[schemars(description = "Target differential impedance in ohms")]
    pub diff_ohms: Option<f64>,
    #[schemars(description = "Fixed trace width in mm; the result then reports its impedance")]
    pub width_mm: Option<f64>,
    #[schemars(
        description = "Fixed pair gap in mm; with diff_ohms the width is solved for this gap"
    )]
    pub gap_mm: Option<f64>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ReturnPathParams {
    pub session: Option<SessionId>,
    #[schemars(description = "Signal nets to check (names, * matches any text); default all nets")]
    pub nets: Option<Vec<String>>,
    #[schemars(
        description = "Net of the return vias, for example GND. Without it the return nets are the plane nets under each via"
    )]
    pub return_net: Option<String>,
    #[schemars(
        description = "Place a via of return_net next to each signal via that changes layers without one nearby"
    )]
    pub place: Option<bool>,
    #[schemars(
        description = "Largest distance from a signal via to its return via in mm (default 2)"
    )]
    pub max_distance_mm: Option<f64>,
    #[schemars(
        description = "Reroute each checked net that runs over a plane gap or split, keeping the new route only when it crosses less"
    )]
    pub avoid_gaps: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
pub struct TuneParams {
    pub session: Option<SessionId>,
    #[schemars(
        description = "Groups of nets to match: name, nets (names, * matches any text), tolerance_mm (default 0.5), target_mm (default: the longest net of the group)"
    )]
    pub groups: Vec<TuneGroupParams>,
    #[schemars(
        description = "Height of each copper layer from the top in mm, so via lengths count as in KiCad"
    )]
    pub layer_heights_mm: Option<Vec<f64>>,
    #[schemars(
        description = "Propagation delay of each copper layer in ps/mm (the impedance tool reports it). When given, nets are matched by delay: tolerance and target are then in ps"
    )]
    pub layer_delays_ps_per_mm: Option<Vec<f64>>,
}

#[derive(Deserialize, JsonSchema)]
pub struct TraceParams {
    pub session: Option<SessionId>,
    pub net: String,
    #[schemars(description = "Corner points [x, y] in board units, at least two")]
    pub points: Vec<[i32; 2]>,
    #[schemars(description = "Layer index, 0 is the top layer")]
    pub layer: i32,
    #[schemars(description = "Trace width in board units; defaults to the net class width")]
    pub width: Option<i32>,
}

#[derive(Deserialize, JsonSchema)]
pub struct ViaParams {
    pub session: Option<SessionId>,
    pub x: i32,
    pub y: i32,
    #[schemars(description = "First layer index of the via")]
    pub from_layer: i32,
    #[schemars(description = "Last layer index of the via")]
    pub to_layer: i32,
}

#[derive(Deserialize, JsonSchema)]
pub struct DeleteParams {
    pub session: Option<SessionId>,
    #[schemars(description = "Item ids from board_query")]
    pub ids: Vec<i32>,
}

#[derive(Deserialize, JsonSchema)]
pub struct RenderParams {
    pub session: Option<SessionId>,
    #[schemars(description = "Image width in pixels, default 800")]
    pub width: Option<u32>,
    #[schemars(description = "Image height in pixels, default 600")]
    pub height: Option<u32>,
}

type ToolResult = Result<CallToolResult, ErrorData>;

fn text(value: &impl Serialize) -> ToolResult {
    let json =
        serde_json::to_string(value).map_err(|e| ErrorData::internal_error(e.to_string(), None))?;

    Ok(CallToolResult::success(vec![ContentBlock::text(json)]))
}

fn failure(message: impl Into<String>) -> ToolResult {
    Ok(CallToolResult::error(vec![ContentBlock::text(message)]))
}

fn payload(response: Response) -> ToolResult {
    match response {
        Response::Error { message } => failure(message),
        Response::Ok => text(&serde_json::json!({ "ok": true })),
        Response::Session { session, summary } => {
            text(&serde_json::json!({ "session": session, "summary": summary }))
        }
        Response::Summary { summary } => text(&summary),
        Response::Items { total, items } => {
            text(&serde_json::json!({ "total": total, "items": items }))
        }
        Response::Components { total, components } => {
            text(&serde_json::json!({ "total": total, "components": components }))
        }
        Response::Edited { diff, unrouted, .. } => {
            text(&serde_json::json!({ "diff": diff, "unrouted": unrouted }))
        }
        Response::Routed {
            attempts,
            diff,
            unrouted,
        } => text(&serde_json::json!({ "attempts": attempts, "diff": diff, "unrouted": unrouted })),
        Response::Drc {
            total,
            violations,
            zone_islands,
        } => text(&serde_json::json!({
            "total": total,
            "violations": violations,
            "zone_islands": zone_islands,
        })),
        Response::Metrics { metrics } => text(&metrics),
        Response::Unrouted { total, connections } => {
            text(&serde_json::json!({ "total": total, "connections": connections }))
        }
        Response::NetLengths { total, nets } => {
            text(&serde_json::json!({ "total": total, "nets": nets }))
        }
        Response::Tuned { results, diff } => {
            text(&serde_json::json!({ "results": results, "diff": diff }))
        }
        Response::Submitted { job } => text(&serde_json::json!({ "job": job })),
        Response::Job { job } => text(&job),
        other => failure(format!("unexpected daemon response {other:?}")),
    }
}

impl OxtServer {
    pub fn new(endpoint: Endpoint) -> OxtServer {
        OxtServer {
            endpoint,
            current: Arc::new(Mutex::new(None)),
        }
    }

    async fn call(&self, request: Request) -> Result<Response, ErrorData> {
        let endpoint = self.endpoint.clone();

        tokio::task::spawn_blocking(move || {
            Client::connect(&endpoint)
                .and_then(|mut c| c.request(&request))
                .map_err(|e| {
                    ErrorData::internal_error(
                        format!("cannot reach the oxitrace daemon at {endpoint}: {e}"),
                        None,
                    )
                })
        })
        .await
        .map_err(|e| ErrorData::internal_error(e.to_string(), None))?
    }

    fn session(&self, explicit: Option<SessionId>) -> Result<SessionId, ErrorData> {
        explicit
            .or(*self.current.lock().unwrap_or_else(|e| e.into_inner()))
            .ok_or_else(|| {
                ErrorData::invalid_params("no board loaded; call board_load first", None)
            })
    }

    async fn session_call(
        &self,
        session: Option<SessionId>,
        op: SessionOp,
    ) -> Result<Response, ErrorData> {
        let session = self.session(session)?;

        self.call(Request::Session { session, op }).await
    }

    async fn session_tool(&self, session: Option<SessionId>, op: SessionOp) -> ToolResult {
        payload(self.session_call(session, op).await?)
    }
}

#[tool_router]
impl OxtServer {
    #[tool(
        description = "Load a Specctra DSN or KiCad board JSON file into a new session and make it the current board. Returns the session id and a summary."
    )]
    async fn board_load(&self, Parameters(p): Parameters<LoadParams>) -> ToolResult {
        let dsn = match std::fs::read(&p.path) {
            Ok(bytes) => bytes,
            Err(e) => return failure(format!("{}: {e}", p.path)),
        };
        let file_name = Path::new(&p.path)
            .file_name()
            .map_or_else(|| p.path.clone(), |n| n.to_string_lossy().into_owned());
        let response = self
            .call(Request::SessionLoad {
                file_name,
                dsn,
                options: p.options.options(),
            })
            .await?;

        if let Response::Session { session, .. } = &response {
            *self.current.lock().unwrap_or_else(|e| e.into_inner()) = Some(*session);
        }

        payload(response)
    }

    #[tool(
        description = "Board summary: layers, nets, components, size in board units, unit scale, and routing metrics."
    )]
    async fn board_summary(&self, Parameters(p): Parameters<SessionParams>) -> ToolResult {
        self.session_tool(p.session, SessionOp::Summary).await
    }

    #[tool(
        description = "List items (pins, vias, traces, areas) filtered by net and/or area. Short summaries with ids, nets, layers and bounds."
    )]
    async fn board_query(&self, Parameters(p): Parameters<QueryParams>) -> ToolResult {
        self.session_tool(
            p.session,
            SessionOp::Query {
                net: p.net,
                area: p.area,
                limit: p.limit,
            },
        )
        .await
    }

    #[tool(
        description = "List components with location, rotation, side and whether they are fixed."
    )]
    async fn component_list(&self, Parameters(p): Parameters<LimitParams>) -> ToolResult {
        self.session_tool(p.session, SessionOp::Components { limit: p.limit })
            .await
    }

    #[tool(
        description = "Move a component to a new location in board units, optionally rotating or flipping it. Rejected when it would cause clearance violations or the component is routed to others. Undoable."
    )]
    async fn component_move(&self, Parameters(p): Parameters<MoveParams>) -> ToolResult {
        let command = EditCommand::MoveComponent {
            component: p.component,
            to: [p.x, p.y],
            rotation: p.rotation.unwrap_or(0.0),
            flip: p.flip.unwrap_or(false),
        };

        self.session_tool(p.session, SessionOp::Edit { command })
            .await
    }

    #[tool(
        description = "Swap the nets of two equivalent pins of one component, as allowed by the library gate pin swap codes. Rejected when a pin is already connected. Undoable."
    )]
    async fn pin_swap(&self, Parameters(p): Parameters<SwapParams>) -> ToolResult {
        let command = EditCommand::SwapPins {
            first: p.first,
            second: p.second,
        };

        self.session_tool(p.session, SessionOp::Edit { command })
            .await
    }

    #[tool(
        description = "Route one item (usually a pin) to the rest of its net with the maze router. Undoable."
    )]
    async fn route_connection(&self, Parameters(p): Parameters<ConnectionParams>) -> ToolResult {
        self.session_tool(
            p.session,
            SessionOp::RouteConnection {
                item: p.item,
                net: p.net,
            },
        )
        .await
    }

    #[tool(description = "Route the open connections of one net. Undoable.")]
    async fn route_net(&self, Parameters(p): Parameters<NetParams>) -> ToolResult {
        self.session_tool(p.session, SessionOp::RouteNet { net: p.net })
            .await
    }

    #[tool(
        description = "Start the batch autorouter (fanout, routing passes, optimizer) on the session board. Returns a job id; poll job_status. The result lands in the session and is undoable."
    )]
    async fn autoroute_start(&self, Parameters(p): Parameters<AutorouteParams>) -> ToolResult {
        self.session_tool(
            p.session,
            SessionOp::Autoroute {
                options: p.options.options(),
            },
        )
        .await
    }

    #[tool(description = "Job state, phase, pass and unrouted count.")]
    async fn job_status(&self, Parameters(p): Parameters<JobParams>) -> ToolResult {
        payload(self.call(Request::Status { job: p.job }).await?)
    }

    #[tool(description = "Cancel a job; it stops at the next connection.")]
    async fn job_cancel(&self, Parameters(p): Parameters<JobParams>) -> ToolResult {
        payload(self.call(Request::Cancel { job: p.job }).await?)
    }

    #[tool(
        description = "Run the clearance check. Returns the violation count and the first violations."
    )]
    async fn drc_run(&self, Parameters(p): Parameters<LimitParams>) -> ToolResult {
        self.session_tool(p.session, SessionOp::Drc { limit: p.limit })
            .await
    }

    #[tool(
        description = "Routing metrics: connections, unrouted, completion, vias, traces, total trace length in mm."
    )]
    async fn metrics(&self, Parameters(p): Parameters<SessionParams>) -> ToolResult {
        self.session_tool(p.session, SessionOp::Metrics).await
    }

    #[tool(
        description = "List the open connections (airlines): net, the two items and their points, and the distance in mm. With diagnose, the reason each one is open."
    )]
    async fn unrouted_list(&self, Parameters(p): Parameters<UnroutedParams>) -> ToolResult {
        let op = SessionOp::Unrouted {
            limit: p.limit,
            diagnose: p.diagnose.unwrap_or(false),
        };

        self.session_tool(p.session, op).await
    }

    #[tool(
        description = "Routed length in mm, trace and via counts and open connections per net, longest first."
    )]
    async fn net_lengths(&self, Parameters(p): Parameters<LengthParams>) -> ToolResult {
        let op = SessionOp::NetLengths {
            net: p.net,
            limit: p.limit,
        };

        self.session_tool(p.session, op).await
    }

    #[tool(
        description = "Controlled impedance: trace width for a target single-ended impedance, and the gap (or width) for a differential target. Microstrip for outer layers (height above the plane), stripline for inner layers (dielectric above and below). Computes from the given stackup; does not touch a board."
    )]
    async fn impedance(&self, Parameters(p): Parameters<ImpedanceParams>) -> ToolResult {
        let geometry = match geometry(p.height_mm, p.above_mm, p.below_mm) {
            Ok(g) => g,
            Err(e) => return failure(e),
        };
        let stackup = Stackup {
            geometry,
            permittivity: p.er,
            thickness_mm: p.thickness_mm.unwrap_or(0.035),
        };
        let target = Target {
            width_mm: p.width_mm,
            ohms: p.ohms,
            diff_ohms: p.diff_ohms,
            gap_mm: p.gap_mm,
        };

        match stackup.design(&target) {
            Ok(d) => text(&serde_json::json!({
                "width_mm": d.width_mm,
                "ohms": d.ohms,
                "gap_mm": d.gap_mm,
                "diff_ohms": d.diff_ohms,
                "delay_ps_per_mm": d.delay_ps_per_mm,
            })),
            Err(e) => failure(e),
        }
    }

    #[tool(
        description = "Return path check: traces that run over a gap or a split in their reference plane, and signal vias that change layers over a gap or split or without a return via nearby. unavoidable gives per net how many gap or split crossings the pin positions force. With place, adds the missing return vias where they fit without clearance violations (undoable)."
    )]
    async fn return_path(&self, Parameters(p): Parameters<ReturnPathParams>) -> ToolResult {
        let op = SessionOp::ReturnPath {
            nets: p.nets.unwrap_or_default(),
            return_net: p.return_net,
            place: p.place.unwrap_or(false),
            max_distance_mm: p.max_distance_mm,
            avoid_gaps: p.avoid_gaps.unwrap_or(false),
        };

        self.session_tool(p.session, op).await
    }

    #[tool(
        description = "Length matching: add serpentine meanders to the shorter nets of each group until they reach the target length. Each meander is kept only when it has no clearance violation. Undoable."
    )]
    async fn length_tune(&self, Parameters(p): Parameters<TuneParams>) -> ToolResult {
        let op = SessionOp::Tune {
            groups: p
                .groups
                .into_iter()
                .map(|g| TuneGroupSpec {
                    name: g.name,
                    nets: g.nets,
                    tolerance_mm: g.tolerance_mm,
                    target_mm: g.target_mm,
                    style: g.style,
                })
                .collect(),
            layer_heights_mm: p.layer_heights_mm.unwrap_or_default(),
            layer_delays_ps_per_mm: p.layer_delays_ps_per_mm.unwrap_or_default(),
        };

        self.session_tool(p.session, op).await
    }

    #[tool(
        description = "Add a trace of a net through the given points on one layer. Rejected when it would cause clearance violations. Undoable."
    )]
    async fn trace_add(&self, Parameters(p): Parameters<TraceParams>) -> ToolResult {
        let command = EditCommand::AddTrace {
            net: p.net,
            points: p.points,
            layer: p.layer,
            width: p.width,
        };

        self.session_tool(p.session, SessionOp::Edit { command })
            .await
    }

    #[tool(
        description = "Add a via on existing copper (a pin or a trace end) at a point, from that copper's layer to another layer; the via takes the copper's net. Undoable."
    )]
    async fn via_add(&self, Parameters(p): Parameters<ViaParams>) -> ToolResult {
        let command = EditCommand::InsertVia {
            at: [p.x, p.y],
            from_layer: p.from_layer,
            to_layer: p.to_layer,
        };

        self.session_tool(p.session, SessionOp::Edit { command })
            .await
    }

    #[tool(
        description = "Delete traces and vias by id (rip-up). Pins and fixed items stay. Undoable."
    )]
    async fn items_delete(&self, Parameters(p): Parameters<DeleteParams>) -> ToolResult {
        let command = EditCommand::DeleteItems { ids: p.ids };

        self.session_tool(p.session, SessionOp::Edit { command })
            .await
    }

    #[tool(description = "Delete all unfixed traces and vias of one net (rip-up). Undoable.")]
    async fn net_ripup(&self, Parameters(p): Parameters<NetParams>) -> ToolResult {
        let command = EditCommand::RipupNet { net: p.net };

        self.session_tool(p.session, SessionOp::Edit { command })
            .await
    }

    #[tool(description = "Undo the last edit, routing call or autoroute job on the session board.")]
    async fn undo(&self, Parameters(p): Parameters<SessionParams>) -> ToolResult {
        let command = EditCommand::Undo;

        self.session_tool(p.session, SessionOp::Edit { command })
            .await
    }

    #[tool(description = "Redo the last undone change.")]
    async fn redo(&self, Parameters(p): Parameters<SessionParams>) -> ToolResult {
        let command = EditCommand::Redo;

        self.session_tool(p.session, SessionOp::Edit { command })
            .await
    }

    #[tool(
        description = "Export the routed board as a Specctra session (SES) file or a KiCad session JSON file with the routed tracks and vias."
    )]
    async fn export(&self, Parameters(p): Parameters<ExportParams>) -> ToolResult {
        let format = match p.format {
            Some(Format::Kicad) => ExportFormat::Kicad,
            _ => ExportFormat::Ses,
        };

        match self
            .session_call(p.session, SessionOp::Export { format })
            .await?
        {
            Response::File { bytes, .. } => match p.path {
                Some(path) => match std::fs::write(&path, &bytes) {
                    Ok(()) => text(&serde_json::json!({ "path": path, "bytes": bytes.len() })),
                    Err(e) => failure(format!("{path}: {e}")),
                },
                None => Ok(CallToolResult::success(vec![ContentBlock::text(
                    String::from_utf8_lossy(&bytes).into_owned(),
                )])),
            },
            other => payload(other),
        }
    }

    #[tool(description = "Render the current board as a PNG image, layers colored.")]
    async fn render_preview(&self, Parameters(p): Parameters<RenderParams>) -> ToolResult {
        let op = SessionOp::Render {
            width: p.width.unwrap_or(800),
            height: p.height.unwrap_or(600),
        };

        match self.session_call(p.session, op).await? {
            Response::File { bytes, .. } => Ok(CallToolResult::success(vec![ContentBlock::image(
                STANDARD.encode(bytes),
                "image/png",
            )])),
            other => payload(other),
        }
    }
}

#[tool_handler]
impl ServerHandler for OxtServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("oxitrace", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "PCB autorouter. Call board_load with a DSN or KiCad JSON path, inspect with board_summary, \
                 board_query and render_preview, route with autoroute_start (poll job_status) \
                 or route_net and route_connection, check with drc_run and metrics, then export.",
            )
    }
}

fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
}

pub fn run_stdio(endpoint: Endpoint) -> io::Result<()> {
    runtime()?.block_on(async {
        let service = OxtServer::new(endpoint)
            .serve(rmcp::transport::stdio())
            .await
            .map_err(io::Error::other)?;
        service.waiting().await.map_err(io::Error::other)?;

        Ok(())
    })
}

pub fn run_http(endpoint: Endpoint, addr: SocketAddr) -> io::Result<()> {
    runtime()?.block_on(async {
        let service = StreamableHttpService::new(
            move || Ok(OxtServer::new(endpoint.clone())),
            Arc::new(LocalSessionManager::default()),
            StreamableHttpServerConfig::default(),
        );
        let app = axum::Router::new().nest_service("/mcp", service);
        let listener = tokio::net::TcpListener::bind(addr).await?;

        axum::serve(listener, app).await
    })
}
