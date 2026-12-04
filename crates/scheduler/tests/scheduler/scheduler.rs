use oxitrace_protocol::{EventKind, JobState, RouteOptions};
use oxitrace_scheduler::{Scheduler, SchedulerConfig};

use crate::{fixture, load};

fn deterministic() -> RouteOptions {
    RouteOptions {
        deterministic: true,
        ..RouteOptions::default()
    }
}

#[test]
fn job_result_matches_direct_routing() {
    let name = "routing-without-vias.dsn";
    let dsn = std::fs::read(fixture(name)).expect("fixture exists");
    let scheduler = Scheduler::new(SchedulerConfig::default());

    let id = scheduler.submit(name.to_string(), dsn, deterministic());
    let info = scheduler.wait(id).expect("job exists");
    assert_eq!(info.state, JobState::Completed);

    let (_, ses) = scheduler.result(id).expect("job exists");
    let mut direct = load(name);
    direct.settings.deterministic = true;
    direct.route(None);
    assert_eq!(ses, Some(direct.ses().expect("ses writes")));
}

#[test]
fn queued_job_can_be_cancelled() {
    let name = "routing-without-vias.dsn";
    let dsn = std::fs::read(fixture(name)).expect("fixture exists");
    let scheduler = Scheduler::new(SchedulerConfig {
        max_concurrent_jobs: 1,
        ..SchedulerConfig::default()
    });

    let first = scheduler.submit(name.to_string(), dsn.clone(), deterministic());
    scheduler.pause(first, true);

    while scheduler.info(first).map(|i| i.state) != Some(JobState::Paused) {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }

    let second = scheduler.submit(name.to_string(), dsn, deterministic());
    let info = scheduler.cancel(second).expect("job exists");
    assert_eq!(info.state, JobState::Cancelled);

    scheduler.pause(first, false);
    assert_eq!(
        scheduler.wait(first).map(|i| i.state),
        Some(JobState::Completed)
    );

    let states: Vec<JobState> = scheduler
        .subscribe(second)
        .expect("job exists")
        .filter_map(|e| match e.kind {
            EventKind::JobState { state } => Some(state),
            _ => None,
        })
        .collect();
    assert!(states.is_empty() || states.last() == Some(&JobState::Cancelled));
}

#[test]
fn unknown_job_is_none() {
    let scheduler = Scheduler::new(SchedulerConfig::default());

    assert!(scheduler.info(42).is_none());
    assert!(scheduler.cancel(42).is_none());
    assert!(scheduler.subscribe(42).is_none());
}
