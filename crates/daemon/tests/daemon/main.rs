use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use oxitrace_daemon::{Client, Endpoint, serve};
use std::collections::BTreeSet;

use oxitrace_protocol::{
    BoardView, DiffView, EditCommand, EventKind, ExportFormat, Geometry, ItemView, JobId, JobState,
    Request, Response, RouteOptions, SessionOp,
};
use oxitrace_scheduler::{LoadedBoard, SchedulerConfig};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../vendor/freerouting/fixtures")
        .join(name)
}

struct Daemon {
    endpoint: Endpoint,
    thread: Option<JoinHandle<()>>,
}

impl Daemon {
    fn start(endpoint: Endpoint) -> Daemon {
        let served = endpoint.clone();
        let thread = std::thread::spawn(move || {
            serve(&[served], SchedulerConfig::default()).expect("daemon serves");
        });
        let deadline = Instant::now() + Duration::from_secs(10);

        loop {
            let pong = Client::connect(&endpoint).and_then(|mut c| c.request(&Request::Ping));

            if matches!(pong, Ok(Response::Pong { .. })) {
                break;
            }

            assert!(Instant::now() < deadline, "daemon did not answer");
            std::thread::sleep(Duration::from_millis(20));
        }

        Daemon {
            endpoint,
            thread: Some(thread),
        }
    }

    fn local() -> Daemon {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!(
            "oxt-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        );

        Daemon::start(Endpoint::Local(name))
    }

    fn client(&self) -> Client {
        Client::connect(&self.endpoint).expect("client connects")
    }

    fn call(&self, request: &Request) -> Response {
        self.client().request(request).expect("daemon answers")
    }

    fn submit(&self, name: &str, options: RouteOptions) -> JobId {
        let request = Request::Submit {
            file_name: name.to_string(),
            dsn: std::fs::read(fixture(name)).expect("fixture exists"),
            options,
        };

        match self.call(&request) {
            Response::Submitted { job } => job,
            other => panic!("unexpected {other:?}"),
        }
    }

    fn subscribe(&self, job: JobId) -> Client {
        let mut client = self.client();

        match client.request(&Request::Subscribe { job }) {
            Ok(Response::Subscribed { .. }) => client,
            other => panic!("unexpected {other:?}"),
        }
    }

    fn state(&self, job: JobId) -> JobState {
        match self.call(&Request::Status { job }) {
            Response::Job { job } => job.state,
            other => panic!("unexpected {other:?}"),
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = Client::connect(&self.endpoint).and_then(|mut c| c.request(&Request::Shutdown));

        if let Some(thread) = self.thread.take() {
            thread.join().expect("daemon thread ends");
        }
    }
}

fn deterministic() -> RouteOptions {
    RouteOptions {
        deterministic: true,
        ..RouteOptions::default()
    }
}

fn drain(client: &mut Client) -> Vec<EventKind> {
    let mut events = Vec::new();

    while let Some(response) = client.receive().expect("event stream reads") {
        if let Response::Event { event } = response {
            events.push(event.kind);
        }
    }

    events
}

#[test]
fn submitted_job_result_matches_one_shot_routing() {
    let name = "routing-without-vias.dsn";
    let daemon = Daemon::local();
    let job = daemon.submit(name, deterministic());
    drain(&mut daemon.subscribe(job));
    assert_eq!(daemon.state(job), JobState::Completed);

    let Response::Result { ses, .. } = daemon.call(&Request::Result { job }) else {
        panic!("job has a result");
    };
    let bytes = std::fs::read(fixture(name)).expect("fixture exists");
    let mut direct = LoadedBoard::load(&bytes, name, &deterministic()).expect("fixture loads");
    direct.route(None);
    assert_eq!(ses, direct.ses().expect("ses writes"));

    let Response::Jobs { jobs } = daemon.call(&Request::Jobs) else {
        panic!("jobs are listed");
    };
    assert_eq!(jobs.iter().map(|j| j.id).collect::<Vec<_>>(), vec![job]);
}

#[test]
fn running_job_streams_events_and_cancels() {
    let daemon = Daemon::local();
    let job = daemon.submit(
        "Issue283-UnconnectedTracesUnderPads/Natural_Tone_Preamp.dsn",
        RouteOptions::default(),
    );
    let mut events = daemon.subscribe(job);
    let mut seen = Vec::new();

    while let Some(response) = events.receive().expect("event stream reads") {
        let Response::Event { event } = response else {
            continue;
        };
        let started = matches!(event.kind, EventKind::PassStarted { .. });
        seen.push(event.kind);

        if started {
            break;
        }
    }

    let Response::Job { .. } = daemon.call(&Request::Cancel { job }) else {
        panic!("cancel answers with the job");
    };
    seen.extend(drain(&mut events));

    let first_board_event = seen
        .iter()
        .find(|e| matches!(e, EventKind::Snapshot { .. } | EventKind::Diff { .. }));
    assert!(matches!(
        first_board_event,
        Some(EventKind::Snapshot { .. })
    ));
    assert!(matches!(
        seen.last(),
        Some(EventKind::JobState {
            state: JobState::Cancelled
        })
    ));
    assert_eq!(daemon.state(job), JobState::Cancelled);
}

#[test]
fn unknown_job_is_an_error() {
    let daemon = Daemon::local();

    assert!(matches!(
        daemon.call(&Request::Status { job: 99 }),
        Response::Error { .. }
    ));
}

#[test]
fn daemon_answers_over_tcp() {
    let addr = TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .expect("free port");
    let daemon = Daemon::start(Endpoint::Tcp(addr));

    assert!(matches!(daemon.call(&Request::Ping), Response::Pong { .. }));
}

fn session_call(daemon: &Daemon, session: u64, op: SessionOp) -> Response {
    daemon.call(&Request::Session { session, op })
}

fn view(daemon: &Daemon, session: u64) -> BoardView {
    match session_call(daemon, session, SessionOp::View) {
        Response::Board { board } => board,
        other => panic!("unexpected {other:?}"),
    }
}

fn apply_changes(board: &mut BoardView, changes: &DiffView) {
    let removed: BTreeSet<i32> = changes
        .removed
        .iter()
        .chain(changes.changed.iter().map(|i| &i.id))
        .copied()
        .collect();
    board.items.retain(|i| !removed.contains(&i.id));
    board.items.extend(changes.added.iter().cloned());
    board.items.extend(changes.changed.iter().cloned());
    board.items.sort_by_key(|i| std::cmp::Reverse(i.id));
}

fn edit(daemon: &Daemon, session: u64, board: &mut BoardView, command: EditCommand) -> Response {
    let response = session_call(daemon, session, SessionOp::Edit { command });

    if let Response::Edited { changes, .. } = &response {
        apply_changes(board, changes);
        let mut fresh = view(daemon, session);
        fresh.items.sort_by_key(|i| std::cmp::Reverse(i.id));
        assert_eq!(board.items, fresh.items, "edit diff matches a fresh view");
    }

    response
}

#[test]
fn session_edits_report_diffs_that_match_fresh_views() {
    let daemon = Daemon::local();
    let name = "Issue159-setonix_2hp-pcb.dsn";
    let request = Request::SessionLoad {
        file_name: name.to_string(),
        dsn: std::fs::read(fixture(name)).expect("fixture exists"),
        options: deterministic(),
    };
    let Response::Session { session, .. } = daemon.call(&request) else {
        panic!("session loads");
    };
    let mut board = view(&daemon, session);
    board.items.sort_by_key(|i| std::cmp::Reverse(i.id));

    let pins: Vec<&ItemView> = board.items.iter().filter(|i| i.kind == "Pin").collect();
    let pair = pins.iter().enumerate().find_map(|(n, a)| {
        pins[n + 1..]
            .iter()
            .find(|b| !a.nets.is_empty() && a.nets.first() == b.nets.first())
            .map(|b| (centre(a), centre(b)))
    });
    let (from, to) = pair.expect("two pins of one net");

    let routed = edit(
        &daemon,
        session,
        &mut board,
        EditCommand::RouteSegment { from, to, layer: 0 },
    );
    let Response::Edited { route, diff, .. } = &routed else {
        panic!("route segment applies: {routed:?}");
    };
    assert!(route.is_some() && diff.added > 0);

    let Response::Components { components, .. } =
        session_call(&daemon, session, SessionOp::Components { limit: None })
    else {
        panic!("components are listed");
    };
    let moved = components.iter().filter(|c| !c.fixed).find_map(|c| {
        let [x, y] = c.location?;
        let response = edit(
            &daemon,
            session,
            &mut board,
            EditCommand::MoveComponent {
                component: c.name.clone(),
                to: [x, y],
                rotation: 90.0,
                flip: false,
            },
        );

        matches!(response, Response::Edited { .. }).then_some(())
    });
    assert!(moved.is_some(), "a component rotates in place");

    for command in [EditCommand::Undo, EditCommand::Undo, EditCommand::Redo] {
        let response = edit(&daemon, session, &mut board, command);
        assert!(matches!(response, Response::Edited { .. }), "{response:?}");
    }

    let exported = session_call(
        &daemon,
        session,
        SessionOp::Export {
            format: ExportFormat::Ses,
        },
    );
    let Response::File { bytes, .. } = exported else {
        panic!("session exports SES");
    };
    assert!(String::from_utf8_lossy(&bytes).contains("(wire"));
}

fn centre(item: &ItemView) -> [i32; 2] {
    let Geometry::Shapes { shapes } = &item.geometry else {
        panic!("pins have shapes");
    };
    let points = &shapes[0].points;
    let n = points.len() as i64;
    let (x, y) = points.iter().fold((0i64, 0i64), |(x, y), p| {
        (x + i64::from(p[0]), y + i64::from(p[1]))
    });

    [(x / n) as i32, (y / n) as i32]
}
