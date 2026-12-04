use std::time::{Duration, Instant};

use oxitrace_analytics::{JsonlSink, read_records};
use oxitrace_protocol::{
    EditCommand, ExportFormat, JobState, Response, RouteOptions, SessionId, SessionOp,
};
use oxitrace_scheduler::{Scheduler, SchedulerConfig, Sessions, session_request};

use crate::fixture;

fn open(sessions: &Sessions, name: &str) -> SessionId {
    let dsn = std::fs::read(fixture(name)).expect("fixture exists");
    let options = RouteOptions {
        deterministic: true,
        ..RouteOptions::default()
    };
    let (handle, summary) = sessions
        .load(name.to_string(), dsn, options)
        .expect("fixture loads");
    assert!(summary.nets > 0);
    assert!(summary.metrics.unrouted > 0);

    handle.id
}

fn unrouted(scheduler: &Scheduler, sessions: &Sessions, id: SessionId) -> i32 {
    match session_request(scheduler, sessions, id, SessionOp::Metrics) {
        Response::Metrics { metrics } => metrics.unrouted,
        other => panic!("unexpected {other:?}"),
    }
}

fn edit(
    scheduler: &Scheduler,
    sessions: &Sessions,
    id: SessionId,
    command: EditCommand,
) -> Response {
    session_request(scheduler, sessions, id, SessionOp::Edit { command })
}

#[test]
fn session_routes_nets_with_undo_and_redo() {
    let scheduler = Scheduler::new(SchedulerConfig::default());
    let sessions = Sessions::default();
    let id = open(&sessions, "routing-without-vias.dsn");
    let before = unrouted(&scheduler, &sessions, id);

    let Response::Items { items, .. } = session_request(
        &scheduler,
        &sessions,
        id,
        SessionOp::Query {
            net: None,
            area: None,
            limit: Some(500),
        },
    ) else {
        panic!("items are listed");
    };
    let net = items
        .iter()
        .find(|i| i.kind == "Pin" && !i.nets.is_empty())
        .map(|i| i.nets[0].clone())
        .expect("a pin with a net");

    let Response::Routed {
        unrouted: after,
        diff,
        ..
    } = session_request(
        &scheduler,
        &sessions,
        id,
        SessionOp::RouteNet { net: net.clone() },
    )
    else {
        panic!("net is routed");
    };
    assert!(after < before, "{after} >= {before}");
    assert!(diff.added > 0);

    assert!(matches!(
        edit(&scheduler, &sessions, id, EditCommand::Undo),
        Response::Edited { unrouted, .. } if unrouted == before
    ));
    assert!(matches!(
        edit(&scheduler, &sessions, id, EditCommand::Redo),
        Response::Edited { unrouted, .. } if unrouted == after
    ));
    assert!(matches!(
        edit(&scheduler, &sessions, id, EditCommand::Redo),
        Response::Error { .. }
    ));

    let Response::Components { components, .. } = session_request(
        &scheduler,
        &sessions,
        id,
        SessionOp::Components { limit: None },
    ) else {
        panic!("components are listed");
    };
    let component = components
        .iter()
        .find(|c| !c.fixed)
        .expect("a movable component");
    let [x, y] = component.location.expect("placed");
    let moved = edit(
        &scheduler,
        &sessions,
        id,
        EditCommand::MoveComponent {
            component: component.name.clone(),
            to: [x + 1000, y],
            rotation: 0.0,
            flip: false,
        },
    );
    assert!(matches!(moved, Response::Edited { diff, .. } if diff.changed > 0));

    let Response::File { name, bytes } = session_request(
        &scheduler,
        &sessions,
        id,
        SessionOp::Export {
            format: ExportFormat::Kicad,
        },
    ) else {
        panic!("KiCad export expected");
    };
    let text = String::from_utf8(bytes).expect("utf-8 session");

    assert!(name.ends_with(".json"), "{name}");
    assert!(text.contains("\"traces\"") && text.contains("\"vias\""));

    let Response::File { bytes, .. } = session_request(
        &scheduler,
        &sessions,
        id,
        SessionOp::Render {
            width: 200,
            height: 100,
        },
    ) else {
        panic!("preview renders");
    };
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");

    assert!(matches!(
        session_request(&scheduler, &sessions, id, SessionOp::Close),
        Response::Ok
    ));
    assert!(matches!(
        session_request(&scheduler, &sessions, id, SessionOp::Metrics),
        Response::Error { .. }
    ));
}

#[test]
fn session_autoroute_job_lands_in_the_session_and_is_recorded() {
    let dir = std::env::temp_dir().join(format!("oxt-analytics-test-{}", std::process::id()));
    let sink = JsonlSink::new(&dir).expect("data dir");
    let path = sink.path().to_path_buf();
    let scheduler = Scheduler::with_analytics(
        SchedulerConfig {
            keep_finished: 1,
            ..SchedulerConfig::default()
        },
        std::sync::Arc::new(sink),
    );
    let sessions = Sessions::default();
    let id = open(&sessions, "routing-without-vias.dsn");

    let mut jobs = Vec::new();

    for _ in 0..2 {
        let options = RouteOptions {
            deterministic: true,
            ..RouteOptions::default()
        };
        let Response::Submitted { job } =
            session_request(&scheduler, &sessions, id, SessionOp::Autoroute { options })
        else {
            panic!("autoroute is submitted");
        };
        assert_eq!(
            scheduler.wait(job).expect("job exists").state,
            JobState::Completed
        );
        jobs.push(job);
    }

    assert_eq!(unrouted(&scheduler, &sessions, id), 0);

    let deadline = Instant::now() + Duration::from_secs(5);

    while scheduler.jobs().len() > 1 {
        assert!(Instant::now() < deadline, "finished jobs are not pruned");
        std::thread::sleep(Duration::from_millis(10));
    }

    let records = read_records(&path).expect("records read");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(records.len(), 2);
    assert_eq!(records[0].job, jobs[0]);
    assert_eq!(records[0].state, "completed");
    assert_eq!(records[1].unrouted, Some(0));
}
