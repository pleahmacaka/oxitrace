use std::path::PathBuf;
use std::time::{Duration, Instant};

use axum::body::{Body, to_bytes};
use axum::http::{Request as HttpRequest, StatusCode};
use oxitrace_daemon::{Client, Endpoint, serve};
use oxitrace_protocol::{Request, Response, RouteOptions};
use oxitrace_scheduler::{LoadedBoard, SchedulerConfig};
use serde_json::Value;
use tower::ServiceExt;

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../vendor/freerouting/fixtures")
        .join(name)
}

struct Daemon(Endpoint, Option<std::thread::JoinHandle<()>>);

impl Daemon {
    fn start() -> Daemon {
        let endpoint = Endpoint::Local(format!("oxt-api-test-{}", std::process::id()));
        let served = endpoint.clone();
        let thread = std::thread::spawn(move || {
            serve(&[served], SchedulerConfig::default()).expect("daemon serves");
        });
        let deadline = Instant::now() + Duration::from_secs(10);

        while !matches!(
            Client::connect(&endpoint).and_then(|mut c| c.request(&Request::Ping)),
            Ok(Response::Pong { .. })
        ) {
            assert!(Instant::now() < deadline, "daemon did not answer");
            std::thread::sleep(Duration::from_millis(20));
        }

        Daemon(endpoint, Some(thread))
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = Client::connect(&self.0).and_then(|mut c| c.request(&Request::Shutdown));

        if let Some(thread) = self.1.take() {
            let _ = thread.join();
        }
    }
}

async fn send(app: &axum::Router, method: &str, uri: &str, body: Vec<u8>) -> (StatusCode, Vec<u8>) {
    let request = HttpRequest::builder()
        .method(method)
        .uri(uri)
        .body(Body::from(body))
        .expect("request builds");
    let response = app.clone().oneshot(request).await.expect("router answers");
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("body reads");

    (status, bytes.to_vec())
}

fn json(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).expect("json body")
}

#[tokio::test(flavor = "multi_thread")]
async fn submit_status_and_result_over_rest() {
    let daemon = Daemon::start();
    let app = oxitrace_api::router(daemon.0.clone());
    let name = "routing-without-vias.dsn";
    let dsn = std::fs::read(fixture(name)).expect("fixture exists");

    let (status, body) = send(
        &app,
        "POST",
        &format!("/api/v1/jobs?name={name}&deterministic=true"),
        dsn.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let job = json(&body)["job"].as_u64().expect("job id");

    let deadline = Instant::now() + Duration::from_secs(120);

    loop {
        let (status, body) = send(&app, "GET", &format!("/api/v1/jobs/{job}"), Vec::new()).await;
        assert_eq!(status, StatusCode::OK);

        if json(&body)["state"] == "completed" {
            break;
        }

        assert!(Instant::now() < deadline, "job did not finish");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let (status, ses) = send(
        &app,
        "GET",
        &format!("/api/v1/jobs/{job}/result"),
        Vec::new(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let options = RouteOptions {
        deterministic: true,
        ..RouteOptions::default()
    };
    let mut direct = LoadedBoard::load(&dsn, name, &options).expect("fixture loads");
    direct.route(None);
    assert_eq!(ses, direct.ses().expect("ses writes"));

    let (status, body) = send(&app, "GET", "/api/v1/jobs", Vec::new()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json(&body).as_array().expect("job list").len(), 1);

    let (status, _) = send(&app, "GET", "/api/v1/jobs/999", Vec::new()).await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, _) = send(&app, "POST", "/api/v1/jobs", Vec::new()).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}
