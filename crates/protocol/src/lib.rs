use std::io::{self, BufRead, Write};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

pub type JobId = u64;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RouteOptions {
    pub optimizer_enabled: Option<bool>,
    pub fanout_enabled: Option<bool>,
    pub max_passes: Option<i32>,
    pub job_timeout_seconds: Option<u64>,
    pub deterministic: bool,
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
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    Pong { version: String },
    Ok,
    Submitted { job: JobId },
    Jobs { jobs: Vec<JobInfo> },
    Job { job: JobInfo },
    Result { job: JobInfo, ses: Vec<u8> },
    Subscribed { job: JobInfo },
    Event { event: Event },
    Error { message: String },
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
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BoardView {
    pub layer_count: i32,
    pub items: Vec<ItemView>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ItemView {
    pub id: i32,
    pub kind: String,
    pub nets: Vec<i32>,
    pub fixed: bool,
    #[serde(flatten)]
    pub geometry: Geometry,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "geometry", rename_all = "snake_case")]
pub enum Geometry {
    Trace {
        layer: i32,
        width: i32,
        corners: Vec<[f64; 2]>,
    },
    Via {
        center: [i32; 2],
        padstack: i32,
    },
    Pin {
        component: i32,
        pin: usize,
    },
    Other,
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
