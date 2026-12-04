use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use oxitrace_daemon::{Client, Endpoint, serve};
use oxitrace_protocol::{EventKind, JobId, JobState, Request, Response, RouteOptions};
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
