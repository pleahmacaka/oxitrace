mod diagnosis;
mod render;
mod return_path;
mod routing;
mod session;
mod views;

use std::collections::{BTreeMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use oxitrace_analytics::{AnalyticsSink, JobRecord, NullSink};
use oxitrace_board::command::{BoardDiff, ItemSnapshot};
use oxitrace_board::facade::BasicBoard;
use oxitrace_protocol::{Event, EventKind, JobId, JobInfo, JobState, Phase, RouteOptions};
use oxitrace_router::net_incompletes::incomplete_count;
use oxitrace_router::pipeline::{JobControl, RoutePhase};

pub use diagnosis::unrouted_connections;
pub use return_path::{DEFAULT_RETURN_VIA_DISTANCE_MM, check_return_path, si_nets};
pub use routing::{
    LoadedBoard, SessionWriter, apply_route_options, apply_settings, diff_pairs,
    has_json_extension, route_with,
};
pub use session::{Session, SessionHandle, Sessions, session_request};
pub use views::{board_view, diff_view, item_view, metrics, zone_island_summaries};

#[derive(Clone, Debug)]
pub struct SchedulerConfig {
    pub max_concurrent_jobs: usize,
    pub event_capacity: usize,
    pub snapshot_interval: u32,
    pub keep_finished: usize,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        SchedulerConfig {
            max_concurrent_jobs: 2,
            event_capacity: 4096,
            snapshot_interval: 10,
            keep_finished: 64,
        }
    }
}

pub struct Scheduler {
    shared: Arc<Shared>,
    workers: Vec<JoinHandle<()>>,
}

struct Shared {
    config: SchedulerConfig,
    analytics: Arc<dyn AnalyticsSink>,
    queue: Mutex<Queue>,
    queue_ready: Condvar,
}

#[derive(Default)]
struct Queue {
    next_id: JobId,
    jobs: BTreeMap<JobId, Arc<Job>>,
    pending: VecDeque<Arc<Job>>,
    shutdown: bool,
}

pub type Task = Box<dyn FnOnce(&JobHandle) -> Result<JobOutput, String> + Send>;

#[derive(Default)]
pub struct JobOutput {
    pub stop_reason: Option<String>,
    pub ses: Option<Vec<u8>>,
}

#[derive(Clone)]
pub struct JobHandle(Arc<Job>);

impl JobHandle {
    pub fn control(&self) -> Arc<dyn JobControl> {
        Arc::new(Control {
            job: Arc::clone(&self.0),
            base: Mutex::new(None),
            checkpoints: AtomicU32::new(0),
            last_progress: Mutex::new(Instant::now()),
        })
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.cancel.load(Ordering::SeqCst)
    }
}

struct Job {
    task: Mutex<Option<Task>>,
    snapshot_interval: u32,
    status: Mutex<JobStatus>,
    changed: Condvar,
    cancel: AtomicBool,
    pause: AtomicBool,
    subscribers: AtomicUsize,
    snapshot_requested: AtomicBool,
}

struct JobStatus {
    info: JobInfo,
    ses: Option<Vec<u8>>,
    events: VecDeque<Event>,
    capacity: usize,
    next_seq: u64,
    chain_start: Option<u64>,
}

impl JobStatus {
    fn push(&mut self, kind: EventKind) -> u64 {
        let seq = self.next_seq;
        self.next_seq += 1;
        self.events.push_back(Event {
            seq,
            job: self.info.id,
            kind,
        });

        if self.events.len() > self.capacity {
            self.events.pop_front();
        }

        seq
    }

    fn set_state(&mut self, state: JobState) {
        self.info.state = state;
        self.push(EventKind::JobState { state });
    }
}

impl Job {
    fn lock(&self) -> MutexGuard<'_, JobStatus> {
        self.status.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn update(&self, change: impl FnOnce(&mut JobStatus)) {
        change(&mut self.lock());
        self.changed.notify_all();
    }
}

impl Scheduler {
    pub fn new(config: SchedulerConfig) -> Scheduler {
        Scheduler::with_analytics(config, Arc::new(NullSink))
    }

    pub fn with_analytics(config: SchedulerConfig, analytics: Arc<dyn AnalyticsSink>) -> Scheduler {
        let shared = Arc::new(Shared {
            config,
            analytics,
            queue: Mutex::new(Queue {
                next_id: 1,
                ..Queue::default()
            }),
            queue_ready: Condvar::new(),
        });
        let workers = (0..shared.config.max_concurrent_jobs.max(1))
            .map(|_| {
                let shared = Arc::clone(&shared);

                std::thread::spawn(move || worker(&shared))
            })
            .collect();

        Scheduler { shared, workers }
    }

    pub fn submit(&self, file_name: String, dsn: Vec<u8>, options: RouteOptions) -> JobId {
        let name = file_name.clone();

        self.submit_task(
            name,
            Box::new(move |handle: &JobHandle| {
                let mut loaded = LoadedBoard::load(&dsn, &file_name, &options)?;
                let pairs = diff_pairs(&loaded.board, &options)?;
                let summary = route_with(
                    &mut loaded.board,
                    &loaded.settings,
                    Some(handle.control()),
                    &pairs,
                    options.pair_skew_mm,
                );

                Ok(JobOutput {
                    stop_reason: summary.stop_reason.map(|r| format!("{r:?}")),
                    ses: Some(loaded.result()?),
                })
            }),
        )
    }

    pub fn submit_task(&self, name: String, task: Task) -> JobId {
        let mut queue = self.shared.lock_queue();
        let id = queue.next_id;
        queue.next_id += 1;

        let mut status = JobStatus {
            info: JobInfo {
                id,
                name,
                state: JobState::Queued,
                phase: None,
                pass: 0,
                unrouted: None,
                stop_reason: None,
                error: None,
            },
            ses: None,
            events: VecDeque::new(),
            capacity: self.shared.config.event_capacity.max(16),
            next_seq: 0,
            chain_start: None,
        };
        status.push(EventKind::JobState {
            state: JobState::Queued,
        });

        let job = Arc::new(Job {
            task: Mutex::new(Some(task)),
            snapshot_interval: self.shared.config.snapshot_interval.max(1),
            status: Mutex::new(status),
            changed: Condvar::new(),
            cancel: AtomicBool::new(false),
            pause: AtomicBool::new(false),
            subscribers: AtomicUsize::new(0),
            snapshot_requested: AtomicBool::new(false),
        });
        queue.jobs.insert(id, Arc::clone(&job));
        queue.pending.push_back(job);
        self.shared.queue_ready.notify_one();

        id
    }

    pub fn jobs(&self) -> Vec<JobInfo> {
        let jobs: Vec<Arc<Job>> = self.shared.lock_queue().jobs.values().cloned().collect();

        jobs.iter().map(|j| j.lock().info.clone()).collect()
    }

    pub fn info(&self, id: JobId) -> Option<JobInfo> {
        Some(self.job(id)?.lock().info.clone())
    }

    pub fn cancel(&self, id: JobId) -> Option<JobInfo> {
        let job = self.job(id)?;
        job.cancel.store(true, Ordering::SeqCst);
        job.update(|s| {
            if s.info.state == JobState::Queued {
                s.set_state(JobState::Cancelled);
            }
        });

        Some(job.lock().info.clone())
    }

    pub fn pause(&self, id: JobId, paused: bool) -> Option<JobInfo> {
        let job = self.job(id)?;
        job.pause.store(paused, Ordering::SeqCst);
        job.changed.notify_all();

        Some(job.lock().info.clone())
    }

    pub fn result(&self, id: JobId) -> Option<(JobInfo, Option<Vec<u8>>)> {
        let job = self.job(id)?;
        let status = job.lock();

        Some((status.info.clone(), status.ses.clone()))
    }

    pub fn wait(&self, id: JobId) -> Option<JobInfo> {
        let job = self.job(id)?;
        let mut status = job.lock();

        while !status.info.state.is_finished() {
            status = job.changed.wait(status).unwrap_or_else(|e| e.into_inner());
        }

        Some(status.info.clone())
    }

    pub fn subscribe(&self, id: JobId) -> Option<Subscription> {
        let job = self.job(id)?;
        let status = job.lock();
        let next_seq = status.chain_start.unwrap_or(status.next_seq);
        let needs_snapshot = status.chain_start.is_none();
        drop(status);

        job.subscribers.fetch_add(1, Ordering::SeqCst);

        if needs_snapshot {
            job.snapshot_requested.store(true, Ordering::SeqCst);
        }

        Some(Subscription {
            job,
            next_seq,
            needs_snapshot,
        })
    }

    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        let jobs: Vec<Arc<Job>> = {
            let mut queue = self.shared.lock_queue();
            queue.shutdown = true;

            queue.jobs.values().cloned().collect()
        };
        self.shared.queue_ready.notify_all();

        for job in jobs {
            job.cancel.store(true, Ordering::SeqCst);
            job.update(|s| {
                if s.info.state == JobState::Queued {
                    s.set_state(JobState::Cancelled);
                }
            });
        }

        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }

    fn job(&self, id: JobId) -> Option<Arc<Job>> {
        self.shared.lock_queue().jobs.get(&id).cloned()
    }
}

impl Drop for Scheduler {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Shared {
    fn lock_queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn prune_finished(&self) {
        let mut queue = self.lock_queue();
        let finished: Vec<JobId> = queue
            .jobs
            .iter()
            .filter(|(_, j)| j.lock().info.state.is_finished())
            .map(|(id, _)| *id)
            .collect();
        let excess = finished.len().saturating_sub(self.config.keep_finished);

        for id in &finished[..excess] {
            queue.jobs.remove(id);
        }
    }
}

fn worker(shared: &Shared) {
    loop {
        let job = {
            let mut queue = shared.lock_queue();

            loop {
                if queue.shutdown {
                    return;
                }

                if let Some(job) = queue.pending.pop_front() {
                    break job;
                }

                queue = shared
                    .queue_ready
                    .wait(queue)
                    .unwrap_or_else(|e| e.into_inner());
            }
        };

        if !job.cancel.load(Ordering::SeqCst) {
            run_job(shared, &job);
        }

        shared.prune_finished();
    }
}

fn run_job(shared: &Shared, job: &Arc<Job>) {
    let Some(task) = job.task.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    job.update(|s| s.set_state(JobState::Running));

    let started = Instant::now();
    let handle = JobHandle(Arc::clone(job));
    let outcome = catch_unwind(AssertUnwindSafe(|| task(&handle)));

    let mut status = job.lock();
    let s = &mut *status;

    match outcome {
        Ok(Ok(output)) => {
            s.ses = output.ses;
            s.info.stop_reason = output.stop_reason;

            let state = if job.cancel.load(Ordering::SeqCst) {
                JobState::Cancelled
            } else {
                JobState::Completed
            };
            s.set_state(state);
        }
        Ok(Err(message)) => fail(s, message),
        Err(_) => fail(s, "router panicked".to_string()),
    }

    let info = &s.info;
    let started_unix_seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
        .saturating_sub(started.elapsed().as_secs());
    shared.analytics.record(&JobRecord {
        job: info.id,
        name: info.name.clone(),
        state: format!("{:?}", info.state).to_lowercase(),
        started_unix_seconds,
        duration_seconds: started.elapsed().as_secs_f64(),
        passes: info.pass,
        unrouted: info.unrouted,
        stop_reason: info.stop_reason.clone(),
        failure: info.error.clone(),
    });
    drop(status);

    shared.prune_finished();
    job.changed.notify_all();
}

fn fail(status: &mut JobStatus, message: String) {
    status.push(EventKind::Log {
        message: message.clone(),
    });
    status.info.error = Some(message);
    status.set_state(JobState::Failed);
}

const PROGRESS_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

struct Control {
    job: Arc<Job>,
    base: Mutex<Option<ItemSnapshot>>,
    checkpoints: AtomicU32,
    last_progress: Mutex<Instant>,
}

impl Control {
    fn wait_while_paused(&self) {
        let job = &self.job;

        if !job.pause.load(Ordering::SeqCst) || job.cancel.load(Ordering::SeqCst) {
            return;
        }

        let mut status = job.lock();
        status.set_state(JobState::Paused);
        job.changed.notify_all();

        while job.pause.load(Ordering::SeqCst) && !job.cancel.load(Ordering::SeqCst) {
            status = job.changed.wait(status).unwrap_or_else(|e| e.into_inner());
        }

        status.set_state(JobState::Running);
        job.changed.notify_all();
    }

    fn board_event(&self, board: &BasicBoard, done: bool) -> Option<EventKind> {
        if done {
            self.job.snapshot_requested.store(true, Ordering::SeqCst);
        } else if self.job.subscribers.load(Ordering::SeqCst) == 0 {
            self.base
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();

            return None;
        }

        let snapshot = ItemSnapshot::of(board);
        let count = self.checkpoints.load(Ordering::SeqCst);
        let requested = self.job.snapshot_requested.swap(false, Ordering::SeqCst);
        let previous = self
            .base
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(snapshot.clone());

        match previous {
            Some(base) if !requested && !count.is_multiple_of(self.job.snapshot_interval) => {
                let diff = BoardDiff::between(&base, &snapshot);

                (!diff.is_empty()).then(|| EventKind::Diff {
                    diff: diff_view(board, &diff),
                })
            }
            _ => Some(EventKind::Snapshot {
                board: board_view(board, &snapshot),
            }),
        }
    }
}

impl JobControl for Control {
    fn cancel_requested(&self) -> bool {
        self.job.cancel.load(Ordering::SeqCst)
    }

    fn progress(&self, board: &BasicBoard) {
        if self.job.subscribers.load(Ordering::SeqCst) == 0 {
            return;
        }

        {
            let mut last = self
                .last_progress
                .lock()
                .unwrap_or_else(PoisonError::into_inner);

            if last.elapsed() < PROGRESS_INTERVAL {
                return;
            }

            *last = Instant::now();
        }

        let Some(event) = self.board_event(board, false) else {
            return;
        };

        let snapshot = matches!(event, EventKind::Snapshot { .. });

        self.job.update(|s| {
            let seq = s.push(event);

            if snapshot {
                s.chain_start = Some(seq);
            }
        });
    }

    fn checkpoint(&self, board: &BasicBoard, phase: RoutePhase, pass: i32) {
        self.wait_while_paused();

        let phase = match phase {
            RoutePhase::Autoroute => Phase::Autoroute,
            RoutePhase::Optimize => Phase::Optimize,
            RoutePhase::Done => Phase::Done,
        };
        let unrouted = incomplete_count(board);
        let board_event = self.board_event(board, phase == Phase::Done);
        let metrics = metrics(board);
        self.checkpoints.fetch_add(1, Ordering::SeqCst);

        self.job.update(|s| {
            s.info.phase = Some(phase);
            s.info.pass = pass;
            s.info.unrouted = Some(unrouted);

            if phase != Phase::Done {
                s.push(EventKind::PassStarted {
                    phase,
                    pass,
                    unrouted,
                });
            }

            match board_event {
                Some(event @ EventKind::Snapshot { .. }) => {
                    let seq = s.push(event);
                    s.chain_start = Some(seq);
                }
                Some(event) => {
                    s.push(event);
                }
                None if self
                    .base
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .is_none() =>
                {
                    s.chain_start = None
                }
                None => {}
            }

            s.push(metrics);
        });
    }
}

pub struct Subscription {
    job: Arc<Job>,
    next_seq: u64,
    needs_snapshot: bool,
}

impl Iterator for Subscription {
    type Item = Event;

    fn next(&mut self) -> Option<Event> {
        let job = Arc::clone(&self.job);
        let mut status = job.lock();

        loop {
            let front = status.events.front().map_or(status.next_seq, |e| e.seq);

            if self.next_seq < front {
                self.next_seq = front;
                self.needs_snapshot = true;
                job.snapshot_requested.store(true, Ordering::SeqCst);
            }

            if let Some(event) = status.events.get((self.next_seq - front) as usize) {
                self.next_seq += 1;

                match event.kind {
                    EventKind::Diff { .. } if self.needs_snapshot => continue,
                    EventKind::Snapshot { .. } => self.needs_snapshot = false,
                    _ => {}
                }

                return Some(event.clone());
            }

            if status.info.state.is_finished() {
                return None;
            }

            status = job.changed.wait(status).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.job.subscribers.fetch_sub(1, Ordering::SeqCst);
    }
}
