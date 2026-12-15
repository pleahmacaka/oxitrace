use std::io::{self, BufRead, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub mod transport;

pub type JobId = u64;

pub type SessionId = u64;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RouteOptions {
    pub optimizer_enabled: Option<bool>,
    pub fanout_enabled: Option<bool>,
    pub max_passes: Option<i32>,
    pub job_timeout_seconds: Option<u64>,
    pub deterministic: bool,
    #[serde(default)]
    pub optimizer_threads: Option<usize>,
    #[serde(default)]
    pub autoroute_threads: Option<usize>,
    #[serde(default)]
    pub settings: Vec<String>,
    #[serde(default)]
    pub pairs: Vec<PairSpec>,
    #[serde(default)]
    pub pair_skew_mm: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PairSpec {
    pub p: String,
    pub n: String,
    #[serde(default)]
    pub gap_mm: Option<f64>,
    #[serde(default)]
    pub skew_mm: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Ping,
    Shutdown,
    Submit {
        file_name: String,
        dsn: Vec<u8>,
        options: RouteOptions,
    },
    Jobs,
    Status {
        job: JobId,
    },
    Cancel {
        job: JobId,
    },
    Pause {
        job: JobId,
    },
    Resume {
        job: JobId,
    },
    Result {
        job: JobId,
    },
    Subscribe {
        job: JobId,
    },
    SessionLoad {
        file_name: String,
        dsn: Vec<u8>,
        options: RouteOptions,
    },
    Sessions,
    Session {
        session: SessionId,
        op: SessionOp,
    },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Pong {
        version: String,
    },
    Ok,
    Submitted {
        job: JobId,
    },
    Jobs {
        jobs: Vec<JobInfo>,
    },
    Job {
        job: JobInfo,
    },
    Result {
        job: JobInfo,
        ses: Vec<u8>,
    },
    Subscribed {
        job: JobInfo,
    },
    Event {
        event: Event,
    },
    Error {
        message: String,
    },
    Session {
        session: SessionId,
        summary: BoardSummary,
    },
    Sessions {
        sessions: Vec<SessionInfo>,
    },
    Summary {
        summary: BoardSummary,
    },
    Items {
        total: usize,
        items: Vec<ItemSummary>,
    },
    Components {
        total: usize,
        components: Vec<ComponentSummary>,
    },
    Edited {
        diff: DiffCounts,
        unrouted: i32,
        #[serde(default)]
        changes: DiffView,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        route: Option<RouteStep>,
    },
    Routed {
        attempts: Vec<AttemptSummary>,
        diff: DiffCounts,
        unrouted: i32,
    },
    Drc {
        total: usize,
        violations: Vec<ViolationSummary>,
        #[serde(default)]
        zone_islands: Vec<ZoneIslandSummary>,
    },
    Metrics {
        metrics: BoardMetrics,
    },
    Unrouted {
        total: usize,
        connections: Vec<UnroutedSummary>,
    },
    NetLengths {
        total: usize,
        nets: Vec<NetLength>,
    },
    Tuned {
        results: Vec<TunedNet>,
        diff: DiffCounts,
    },
    ReturnPath {
        summary: ReturnPathSummary,
        diff: DiffCounts,
    },
    File {
        name: String,
        bytes: Vec<u8>,
    },
    Board {
        board: BoardView,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl JobState {
    pub fn is_finished(self) -> bool {
        matches!(
            self,
            JobState::Completed | JobState::Failed | JobState::Cancelled
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Autoroute,
    Optimize,
    Done,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct JobInfo {
    pub id: JobId,
    pub name: String,
    pub state: JobState,
    pub phase: Option<Phase>,
    pub pass: i32,
    pub unrouted: Option<i32>,
    pub stop_reason: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub seq: u64,
    pub job: JobId,
    #[serde(flatten)]
    pub kind: EventKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum EventKind {
    JobState {
        state: JobState,
    },
    PassStarted {
        phase: Phase,
        pass: i32,
        unrouted: i32,
    },
    Diff {
        diff: DiffView,
    },
    Snapshot {
        board: BoardView,
    },
    Log {
        message: String,
    },
    Metrics {
        unrouted: i32,
        vias: usize,
        trace_length: f64,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DiffView {
    pub added: Vec<ItemView>,
    pub removed: Vec<i32>,
    pub changed: Vec<ItemView>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay: Option<OverlayView>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct OverlayView {
    pub airlines: Vec<AirlineView>,
    pub violations: Vec<ViolationView>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AirlineView {
    pub net: i32,
    pub from: [i32; 2],
    pub to: [i32; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViolationView {
    pub layer: i32,
    pub items: [i32; 2],
    pub points: Vec<[i32; 2]>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BoardView {
    pub layers: Vec<String>,
    pub bounds: [i32; 4],
    pub outline: Vec<Vec<[i32; 2]>>,
    pub items: Vec<ItemView>,
    #[serde(default)]
    pub net_names: Vec<String>,
    #[serde(default)]
    pub overlay: OverlayView,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemView {
    pub id: i32,
    pub kind: String,
    pub nets: Vec<i32>,
    pub fixed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub component: Option<String>,
    #[serde(flatten)]
    pub geometry: Geometry,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "geometry", rename_all = "snake_case")]
pub enum Geometry {
    Trace {
        layer: i32,
        width: i32,
        corners: Vec<[i32; 2]>,
    },
    Shapes {
        shapes: Vec<LayerShape>,
    },
    None,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayerShape {
    pub layer: i32,
    pub points: Vec<[i32; 2]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SessionOp {
    Summary,
    Query {
        net: Option<String>,
        area: Option<[i32; 4]>,
        limit: Option<usize>,
    },
    Components {
        limit: Option<usize>,
    },
    Edit {
        command: EditCommand,
    },
    RouteConnection {
        item: i32,
        net: Option<String>,
    },
    RouteNet {
        net: String,
    },
    Autoroute {
        options: RouteOptions,
    },
    Drc {
        limit: Option<usize>,
    },
    Metrics,
    Unrouted {
        limit: Option<usize>,
        #[serde(default)]
        diagnose: bool,
    },
    NetLengths {
        net: Option<String>,
        limit: Option<usize>,
    },
    Tune {
        groups: Vec<TuneGroupSpec>,
        #[serde(default)]
        layer_heights_mm: Vec<f64>,
        #[serde(default)]
        layer_delays_ps_per_mm: Vec<f64>,
    },
    ReturnPath {
        #[serde(default)]
        nets: Vec<String>,
        #[serde(default)]
        return_net: Option<String>,
        #[serde(default)]
        place: bool,
        #[serde(default)]
        max_distance_mm: Option<f64>,
        #[serde(default)]
        avoid_gaps: bool,
    },
    Export {
        format: ExportFormat,
    },
    Render {
        width: u32,
        height: u32,
    },
    View,
    Close,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum EditCommand {
    AddTrace {
        net: String,
        points: Vec<[i32; 2]>,
        layer: i32,
        width: Option<i32>,
    },
    DeleteItems {
        ids: Vec<i32>,
    },
    RipupNet {
        net: String,
    },
    RouteSegment {
        from: [i32; 2],
        to: [i32; 2],
        layer: i32,
    },
    InsertVia {
        at: [i32; 2],
        from_layer: i32,
        to_layer: i32,
    },
    MoveComponent {
        component: String,
        to: [i32; 2],
        #[serde(default)]
        rotation: f64,
        #[serde(default)]
        flip: bool,
    },
    SwapPins {
        first: i32,
        second: i32,
    },
    Undo,
    Redo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteStep {
    pub end: [i32; 2],
    pub layer: i32,
    pub completed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    Ses,
    Kicad,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: SessionId,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoardSummary {
    pub name: String,
    pub layers: Vec<String>,
    pub nets: usize,
    pub components: usize,
    pub items: usize,
    pub bounds: [i32; 4],
    pub um_per_unit: f64,
    pub metrics: BoardMetrics,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BoardMetrics {
    pub connections: i32,
    pub unrouted: i32,
    pub completion: f64,
    pub vias: usize,
    pub traces: usize,
    pub trace_length_mm: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemSummary {
    pub id: i32,
    pub kind: String,
    pub nets: Vec<String>,
    pub layers: [i32; 2],
    pub bounds: [i32; 4],
    pub fixed: bool,
    pub component: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ComponentSummary {
    pub name: String,
    pub location: Option<[i32; 2]>,
    pub rotation: f64,
    pub front: bool,
    pub fixed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffCounts {
    pub added: usize,
    pub removed: usize,
    pub changed: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AttemptSummary {
    pub item: i32,
    pub net: String,
    pub state: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct UnroutedSummary {
    pub net: String,
    pub from_item: i32,
    pub from: [f64; 2],
    pub to_item: i32,
    pub to: [f64; 2],
    pub distance_mm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TuneGroupSpec {
    pub name: String,
    pub nets: Vec<String>,
    #[serde(default)]
    pub tolerance_mm: Option<f64>,
    #[serde(default)]
    pub target_mm: Option<f64>,
    #[serde(default)]
    pub style: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TunedNet {
    pub group: String,
    pub net: String,
    #[serde(default)]
    pub unit: String,
    pub target_mm: f64,
    pub before_mm: f64,
    pub after_mm: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NetLength {
    pub net: String,
    pub length_mm: f64,
    pub traces: usize,
    pub vias: usize,
    pub unrouted: i32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PlaneCrossingSummary {
    pub net: String,
    pub trace: i32,
    pub layer: String,
    pub reference_layer: String,
    pub reference_nets: Vec<String>,
    pub uncovered_mm: f64,
    pub location: [f64; 2],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayerChangeSummary {
    pub net: String,
    pub via: i32,
    pub layers: Vec<String>,
    pub return_nets: Vec<String>,
    #[serde(default)]
    pub over_gap: bool,
    pub nearest_return_mm: Option<f64>,
    pub location: [f64; 2],
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReturnPathSummary {
    #[serde(default)]
    pub rerouted: usize,
    pub placed: usize,
    pub plane_crossings: Vec<PlaneCrossingSummary>,
    pub layer_changes: Vec<LayerChangeSummary>,
    #[serde(default)]
    pub unavoidable: std::collections::BTreeMap<String, usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViolationSummary {
    pub items: [i32; 2],
    pub layer: i32,
    pub expected_clearance: f64,
    pub actual_clearance: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ZoneIslandSummary {
    pub area: i32,
    pub layer: i32,
    pub net: i32,
    pub kind: String,
    pub items: Vec<i32>,
    pub location: [f64; 2],
}

pub fn write_message<W: Write + ?Sized, T: Serialize>(
    writer: &mut W,
    message: &T,
) -> io::Result<()> {
    let mut line = serde_json::to_vec(message).map_err(io::Error::other)?;
    line.push(b'\n');
    writer.write_all(&line)?;

    writer.flush()
}

pub fn read_message<R: BufRead + ?Sized, T: DeserializeOwned>(
    reader: &mut R,
) -> io::Result<Option<T>> {
    let mut line = String::new();

    if reader.read_line(&mut line)? == 0 {
        return Ok(None);
    }

    serde_json::from_str(&line)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}
