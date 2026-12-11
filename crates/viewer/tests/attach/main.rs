use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use oxitrace_daemon::{Client, Endpoint, serve};
use oxitrace_protocol::{
    BoardView, DiffView, Event, EventKind, Geometry, ItemView, JobId, JobInfo, JobState, Request,
    Response, RouteOptions, SessionId, SessionOp,
};
use oxitrace_scheduler::SchedulerConfig;
use oxitrace_viewer::Target;
use oxitrace_viewer::attach::{Attachment, BoardModel, Connection, Step, ViewState};

const BOARD: &str = "Cross-class-clearance-garland.dsn";

struct Daemon {
    endpoint: Endpoint,
    thread: Option<JoinHandle<()>>,
}

impl Daemon {
    fn start() -> Daemon {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let endpoint = Endpoint::Local(format!(
            "oxt-viewer-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let served = endpoint.clone();
        let thread = std::thread::spawn(move || {
            serve(&[served], SchedulerConfig::default()).expect("daemon serves");
        });
        let daemon = Daemon {
            endpoint,
            thread: Some(thread),
        };

        wait("daemon answers", || {
            matches!(
                Client::connect(&daemon.endpoint).and_then(|mut c| c.request(&Request::Ping)),
                Ok(Response::Pong { .. })
            )
        });

        daemon
    }

    fn call(&self, request: &Request) -> Response {
        Client::connect(&self.endpoint)
            .and_then(|mut c| c.request(request))
            .expect("daemon answers")
    }

    fn job(&self, request: Request) -> JobInfo {
        match self.call(&request) {
            Response::Job { job } => job,
            other => panic!("unexpected {other:?}"),
        }
    }

    fn state(&self, job: JobId) -> JobState {
        self.job(Request::Status { job }).state
    }

    fn session(&self, session: SessionId, op: SessionOp) -> Response {
        self.call(&Request::Session { session, op })
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = Client::connect(&self.endpoint).and_then(|mut c| c.request(&Request::Shutdown));

        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(120);

    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn load_session(daemon: &Daemon) -> SessionId {
    let dsn = std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../vendor/freerouting/fixtures")
            .join(BOARD),
    )
    .expect("fixture exists");
    let request = Request::SessionLoad {
        file_name: BOARD.to_string(),
        dsn,
        options: RouteOptions {
            deterministic: true,
            ..RouteOptions::default()
        },
    };

    match daemon.call(&request) {
        Response::Session { session, .. } => session,
        other => panic!("unexpected {other:?}"),
    }
}

fn fresh_board(daemon: &Daemon, session: SessionId) -> BoardModel {
    match daemon.session(session, SessionOp::View) {
        Response::Board { board } => BoardModel::from_view(board),
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn attach_detach_and_reattach_follow_a_running_job() {
    let daemon = Daemon::start();
    let session = load_session(&daemon);
    let initial = fresh_board(&daemon, session);
    assert!(!initial.layers.is_empty());
    assert!(!initial.outline.is_empty());
    assert!(
        initial
            .items
            .values()
            .any(|i| matches!(&i.geometry, Geometry::Shapes { shapes } if !shapes.is_empty()))
    );

    let Response::Submitted { job } = daemon.session(
        session,
        SessionOp::Autoroute {
            options: RouteOptions {
                deterministic: true,
                ..RouteOptions::default()
            },
        },
    ) else {
        panic!("autoroute is submitted");
    };
    daemon.job(Request::Pause { job });
    wait("job pauses at its first pass", || {
        daemon.state(job) == JobState::Paused
    });

    let first = Attachment::start(daemon.endpoint.clone(), Target::Job(job));
    wait("first viewer attaches", || {
        first.state().connection == Connection::Attached
    });
    daemon.job(Request::Resume { job });
    wait("first viewer receives the board", || {
        let state = first.state();

        state.board.is_some() && state.job.as_ref().is_some_and(|j| j.pass >= 3)
    });
    daemon.job(Request::Pause { job });
    wait("job pauses mid-run", || {
        daemon.state(job) == JobState::Paused
    });
    assert!(!first.state().stale);
    drop(first);

    let second = Attachment::start(daemon.endpoint.clone(), Target::Job(job));
    wait("second viewer attaches", || {
        second.state().connection == Connection::Attached
    });
    daemon.job(Request::Resume { job });
    wait("job finishes", || daemon.state(job).is_finished());
    wait("second viewer sees the end of the stream", || {
        second.state().connection == Connection::Ended
    });

    let state = second.state().clone();
    assert_eq!(daemon.state(job), JobState::Completed);
    assert_eq!(state.resyncs, 0);
    assert!(!state.stale);

    let reconstructed = state.board.expect("second viewer has a board");
    let fresh = fresh_board(&daemon, session);
    assert_ne!(fresh.items, initial.items, "autoroute changed the board");
    assert_eq!(*reconstructed, fresh);
}

fn item(id: i32) -> ItemView {
    ItemView {
        id,
        kind: "PolylineTrace".to_string(),
        nets: vec![1],
        fixed: false,
        component: None,
        geometry: Geometry::Trace {
            layer: 0,
            width: 10,
            corners: vec![[0, 0], [id, id]],
        },
    }
}

fn event(seq: u64, kind: EventKind) -> Event {
    Event { seq, job: 1, kind }
}

fn snapshot(seq: u64, ids: &[i32]) -> Event {
    event(
        seq,
        EventKind::Snapshot {
            board: BoardView {
                layers: vec!["F.Cu".to_string()],
                bounds: [0, 0, 100, 100],
                outline: Vec::new(),
                items: ids.iter().map(|&id| item(id)).collect(),
                net_names: Vec::new(),
                ..BoardView::default()
            },
        },
    )
}

fn added(seq: u64, id: i32) -> Event {
    event(
        seq,
        EventKind::Diff {
            diff: DiffView {
                added: vec![item(id)],
                ..DiffView::default()
            },
        },
    )
}

fn ids(state: &ViewState) -> Vec<i32> {
    state
        .board
        .as_ref()
        .map(|b| b.items.keys().copied().collect())
        .unwrap_or_default()
}

#[test]
fn a_sequence_gap_drops_diffs_until_the_next_snapshot() {
    let mut state = ViewState::new(Target::Job(1));

    assert_eq!(state.apply(added(1, 9)), Step::Continue);
    assert!(
        state.board.is_none(),
        "diffs before the first snapshot are ignored"
    );

    assert_eq!(state.apply(snapshot(2, &[1, 2])), Step::Continue);
    assert_eq!(state.apply(added(3, 3)), Step::Continue);
    assert_eq!(ids(&state), [1, 2, 3]);

    assert_eq!(state.apply(added(6, 4)), Step::Resync);
    assert!(state.stale);
    assert_eq!(state.resyncs, 1);
    assert_eq!(state.apply(added(7, 5)), Step::Continue);
    assert_eq!(ids(&state), [1, 2, 3], "stale diffs are not applied");

    assert_eq!(state.apply(snapshot(9, &[1, 2, 3, 4, 5])), Step::Continue);
    assert!(!state.stale);
    assert_eq!(state.apply(added(10, 6)), Step::Continue);
    assert_eq!(ids(&state), [1, 2, 3, 4, 5, 6]);
}
