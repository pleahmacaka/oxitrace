use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use oxitrace_protocol::transport::{Client, Endpoint};
use oxitrace_protocol::{
    BoardView, DiffView, Event, EventKind, ItemView, JobId, JobInfo, JobState, OverlayView, Phase,
    Request, Response, SessionId, SessionOp,
};

const LOG_LIMIT: usize = 200;

const RETRY: Duration = Duration::from_millis(500);

const SESSION_REFRESH: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Job(JobId),
    Session(SessionId),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Connection {
    Connecting,
    Attached,
    Ended,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoardModel {
    pub layers: Vec<String>,
    pub bounds: [i32; 4],
    pub outline: Vec<Vec<[i32; 2]>>,
    pub items: BTreeMap<i32, ItemView>,
    pub net_names: Vec<String>,
    pub overlay: OverlayView,
}

impl BoardModel {
    pub fn from_view(board: BoardView) -> BoardModel {
        BoardModel {
            layers: board.layers,
            bounds: board.bounds,
            outline: board.outline,
            items: board.items.into_iter().map(|i| (i.id, i)).collect(),
            net_names: board.net_names,
            overlay: board.overlay,
        }
    }

    pub fn net_name(&self, net: i32) -> Option<&str> {
        usize::try_from(net)
            .ok()
            .and_then(|n| self.net_names.get(n))
            .map(String::as_str)
            .filter(|name| !name.is_empty())
    }

    pub fn apply(&mut self, diff: DiffView) {
        for id in diff.removed {
            self.items.remove(&id);
        }

        for item in diff.added.into_iter().chain(diff.changed) {
            self.items.insert(item.id, item);
        }

        if let Some(overlay) = diff.overlay {
            self.overlay = overlay;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Continue,
    Resync,
}

#[derive(Clone, Debug)]
pub struct ViewState {
    pub target: Target,
    pub connection: Connection,
    pub board: Option<Arc<BoardModel>>,
    pub job: Option<JobInfo>,
    pub vias: Option<usize>,
    pub log: VecDeque<String>,
    pub last_seq: Option<u64>,
    pub stale: bool,
    pub resyncs: u32,
    pub revision: u64,
}

impl ViewState {
    pub fn new(target: Target) -> ViewState {
        ViewState {
            target,
            connection: Connection::Connecting,
            board: None,
            job: None,
            vias: None,
            log: VecDeque::new(),
            last_seq: None,
            stale: true,
            resyncs: 0,
            revision: 0,
        }
    }

    pub fn begin_attach(&mut self, job: JobInfo) {
        self.job = Some(job);
        self.connection = Connection::Attached;
        self.last_seq = None;
        self.stale = true;
        self.revision += 1;
    }

    pub fn apply(&mut self, event: Event) -> Step {
        self.revision += 1;
        let gap = self.last_seq.is_some_and(|last| event.seq > last + 1);
        self.last_seq = Some(event.seq);

        if gap {
            self.stale = true;
        }

        match event.kind {
            EventKind::Snapshot { board } => {
                self.board = Some(Arc::new(BoardModel::from_view(board)));
                self.stale = false;
            }
            EventKind::Diff { .. } if self.stale => {}
            EventKind::Diff { diff } => {
                if let Some(board) = &mut self.board {
                    Arc::make_mut(board).apply(diff);
                }
            }
            EventKind::JobState { state } => {
                if let Some(job) = &mut self.job {
                    job.state = state;
                }

                self.push_log(format!("Job {}", state_label(state).to_lowercase()));
            }
            EventKind::PassStarted {
                phase,
                pass,
                unrouted,
            } => {
                if let Some(job) = &mut self.job {
                    job.phase = Some(phase);
                    job.pass = pass;
                    job.unrouted = Some(unrouted);
                }

                self.push_log(format!(
                    "{} pass {pass}, {} unrouted",
                    phase_label(phase),
                    group(unrouted as i64)
                ));
            }
            EventKind::Metrics { unrouted, vias, .. } => {
                if let Some(job) = &mut self.job {
                    job.unrouted = Some(unrouted);
                }

                self.vias = Some(vias);
            }
            EventKind::Log { message } => self.push_log(message),
        }

        if gap && self.stale {
            self.resyncs += 1;

            return Step::Resync;
        }

        Step::Continue
    }

    fn push_log(&mut self, line: String) {
        if self.log.len() == LOG_LIMIT {
            self.log.pop_front();
        }

        self.log.push_back(line);
    }
}

pub fn state_label(state: JobState) -> &'static str {
    match state {
        JobState::Queued => "Queued",
        JobState::Running => "Running",
        JobState::Paused => "Paused",
        JobState::Completed => "Completed",
        JobState::Failed => "Failed",
        JobState::Cancelled => "Cancelled",
    }
}

pub fn phase_label(phase: Phase) -> &'static str {
    match phase {
        Phase::Autoroute => "Autoroute",
        Phase::Optimize => "Optimize",
        Phase::Done => "Done",
    }
}

pub fn connection_label(connection: Connection) -> &'static str {
    match connection {
        Connection::Connecting => "Connecting",
        Connection::Attached => "Connected",
        Connection::Ended => "Disconnected",
        Connection::Failed => "Connection failed",
    }
}

pub fn group(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();

    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }

        out.push(c);
    }

    if value < 0 {
        out.insert(0, '-');
    }

    out
}

pub struct Attachment {
    state: Arc<Mutex<ViewState>>,
    stop: Arc<AtomicBool>,
    endpoint: Endpoint,
    target: Target,
}

impl Attachment {
    pub fn start(endpoint: Endpoint, target: Target) -> Attachment {
        let state = Arc::new(Mutex::new(ViewState::new(target)));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            endpoint: endpoint.clone(),
            state: Arc::clone(&state),
            stop: Arc::clone(&stop),
        };

        thread::spawn(move || match target {
            Target::Job(job) => worker.follow_job(job),
            Target::Session(session) => worker.follow_session(session),
        });

        Attachment {
            state,
            stop,
            endpoint,
            target,
        }
    }

    pub fn cancel_job(&self) {
        let Target::Job(job) = self.target else {
            return;
        };
        let endpoint = self.endpoint.clone();
        let state = Arc::clone(&self.state);

        thread::spawn(move || {
            let outcome = Client::connect(&endpoint)
                .map_err(|e| e.to_string())
                .and_then(|mut client| {
                    client
                        .request(&Request::Cancel { job })
                        .map_err(|e| e.to_string())
                });
            let mut state = lock(&state);

            match outcome {
                Ok(Response::Error { message }) | Err(message) => state.push_log(message),
                Ok(_) => state.push_log("Stop requested".to_string()),
            }

            state.revision += 1;
        });
    }

    pub fn state(&self) -> MutexGuard<'_, ViewState> {
        lock(&self.state)
    }

    pub fn shared(&self) -> Arc<Mutex<ViewState>> {
        Arc::clone(&self.state)
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn lock(state: &Mutex<ViewState>) -> MutexGuard<'_, ViewState> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

struct Worker {
    endpoint: Endpoint,
    state: Arc<Mutex<ViewState>>,
    stop: Arc<AtomicBool>,
}

impl Worker {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn set_connection(&self, connection: Connection) {
        let mut state = lock(&self.state);
        state.connection = connection;
        state.revision += 1;
    }

    fn fail(&self, message: String) {
        let mut state = lock(&self.state);
        state.connection = Connection::Failed;
        state.push_log(message);
        state.revision += 1;
    }

    fn follow_job(&self, job: JobId) {
        while !self.stopped() {
            let Ok(mut client) = Client::connect(&self.endpoint) else {
                self.set_connection(Connection::Failed);
                thread::sleep(RETRY);
                continue;
            };

            match client.request(&Request::Subscribe { job }) {
                Ok(Response::Subscribed { job }) => lock(&self.state).begin_attach(job),
                Ok(Response::Error { message }) => return self.fail(message),
                _ => {
                    self.set_connection(Connection::Failed);
                    thread::sleep(RETRY);
                    continue;
                }
            }

            loop {
                if self.stopped() {
                    return;
                }

                match client.receive() {
                    Ok(Some(Response::Event { event })) => {
                        if lock(&self.state).apply(event) == Step::Resync {
                            break;
                        }
                    }
                    Ok(Some(_)) => {}
                    Ok(None) => return self.set_connection(Connection::Ended),
                    Err(_) => {
                        self.set_connection(Connection::Failed);
                        thread::sleep(RETRY);
                        break;
                    }
                }
            }
        }
    }

    fn follow_session(&self, session: SessionId) {
        let request = Request::Session {
            session,
            op: SessionOp::View,
        };

        while !self.stopped() {
            let Ok(mut client) = Client::connect(&self.endpoint) else {
                self.set_connection(Connection::Failed);
                thread::sleep(RETRY);
                continue;
            };

            while !self.stopped() {
                match client.request(&request) {
                    Ok(Response::Board { board }) => {
                        let model = BoardModel::from_view(board);
                        let mut state = lock(&self.state);

                        if state.board.as_deref() != Some(&model) || state.stale {
                            state.board = Some(Arc::new(model));
                            state.connection = Connection::Attached;
                            state.stale = false;
                            state.revision += 1;
                        }
                    }
                    Ok(Response::Error { message }) => return self.fail(message),
                    _ => {
                        self.set_connection(Connection::Failed);
                        thread::sleep(RETRY);
                        break;
                    }
                }

                thread::sleep(SESSION_REFRESH);
            }
        }
    }
}
